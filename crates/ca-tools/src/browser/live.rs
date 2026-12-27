//! The tools against a real Chrome, when one is here (none: the test says it was skipped, and passes): a small
//! page served on this machine is opened, read, filled, clicked, measured and cast, as the agent and the person do.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::screen::{Cast, person_input};
use super::{Browsers, Config, find};
use crate::Context;

const PAGE: &str = r#"<!doctype html><html><head><meta name="viewport" content="width=device-width"><title>Shop</title></head><body>
<h1>Welcome</h1>
<label>Email <input id="email"></label>
<button id="go" onclick="document.getElementById('out').textContent = 'Hi ' + email.value; console.error('signed up ' + email.value); fetch('/api?x=1').then(r => r.text()).then(t => api.textContent = 'api ' + t)">Sign up</button>
<button id="warn" onclick="alert('Saved')">Warn</button>
<p id="out"></p>
<p id="api"></p>
<a href="/two">Two</a>
<script>window.clicks = 0; document.addEventListener('mousedown', () => window.clicks++); console.log('ready');
addEventListener('pageshow', e => window.restored = e.persisted);</script>
</body></html>"#;

/// A page that changes at every frame it draws.
const BUSY: &str = r#"<!doctype html><title>Busy</title><p id="n">0</p>
<script>let n = 0; (function f() { document.getElementById('n').textContent = ++n; requestAnimationFrame(f) })();</script>"#;

/// A page, its second page, a busy one and an answer, served on this machine until dropped.
async fn serve() -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let task = tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut asked = Vec::new();
                let mut buf = [0u8; 4096];
                while !asked.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tcp.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => asked.extend_from_slice(&buf[..n]),
                    }
                }
                let line = String::from_utf8_lossy(&asked).lines().next().unwrap_or("").to_string();
                let path = line.split(' ').nth(1).unwrap_or("/");
                let (kind, body) = match path {
                    p if p.starts_with("/api") => ("application/json", r#"{"ok":true}"#.to_string()),
                    "/two" => ("text/html", "<!doctype html><title>Two</title><h1>Second</h1>".to_string()),
                    "/busy" => ("text/html", BUSY.to_string()),
                    "/" => ("text/html", PAGE.to_string()),
                    _ => ("text/plain", String::new()),
                };
                let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tcp.write_all(head.as_bytes()).await;
                let _ = tcp.write_all(body.as_bytes()).await;
            });
        }
    });
    (port, task)
}

/// A tool's call, its answer whatever it is (an error among them: some calls are expected to be refused), without the
/// markers around the page's words.
async fn try_call(b: &Arc<Browsers>, ctx: &Context, name: &str, args: Value) -> crate::Output {
    let mut o = marked(b, ctx, name, args).await;
    o.text = crate::untrusted::bare(&o.text).into_owned();
    o
}

/// [`try_call`], as the model reads it.
async fn marked(b: &Arc<Browsers>, ctx: &Context, name: &str, args: Value) -> crate::Output {
    let t = super::tools(b, None).into_iter().find(|t| t.def().name == name).expect("tool");
    let args = t.given(args);
    t.run(args, ctx).await
}

/// A tool's call, which must not fail.
async fn call(b: &Arc<Browsers>, ctx: &Context, name: &str, args: Value) -> crate::Output {
    let o = try_call(b, ctx, name, args).await;
    assert!(!o.is_error, "{name}: {}", o.text);
    o
}

/// The browser the tests drive. None here: they say they were skipped, unless `BROWSER_TESTS_REQUIRED` is set (CI on
/// macOS, Windows and Linux x64, which have Chrome), where that fails them.
fn chrome() -> Option<std::path::PathBuf> {
    let found = find(None);
    if found.is_none() {
        assert!(
            std::env::var("BROWSER_TESTS_REQUIRED").is_err(),
            "no Chrome, Chromium, Edge or Brave is installed here, and BROWSER_TESTS_REQUIRED is set"
        );
        eprintln!("skipped: no Chrome, Chromium, Edge or Brave is installed here");
    }
    found
}

/// The uid a snapshot gives the first line that has these words.
fn uid(snapshot: &str, words: &str) -> String {
    let line = snapshot.lines().find(|l| l.contains(words)).unwrap_or_else(|| panic!("no {words} in:\n{snapshot}"));
    line.trim().trim_start_matches("uid=").split(' ').next().unwrap_or("").to_string()
}

/// One real browser at a time: two that start together on a small machine keep each other waiting.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn the_tools_drive_a_real_chrome() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let Some(program) = chrome() else { return };
    eprintln!("driving {}", program.display());
    let (port, server) = serve().await;
    let home = format!("http://localhost:{port}/");
    let profile = tempfile::tempdir().expect("temp");
    let b = Arc::new(Browsers::new(Config { profile: profile.path().join("profile"), ..Config::default() }));
    let (dir, mut ctx) = crate::testing::context();
    ctx.browser = b.clone();

    // The page's address and title are marked as text from outside; what the tool did is said after them.
    let o = marked(&b, &ctx, "browser_open", json!({"url": home})).await;
    let page = crate::untrusted::wrap(&format!("Page 1 is at {home} (\"Shop\")."));
    let own = o.text.strip_prefix(&page).unwrap_or_else(|| panic!("{}", o.text));
    assert!(!o.is_error && own.contains("\n(Started ") && own.contains("headless"), "{}", o.text);
    let snap = call(&b, &ctx, "browser_snapshot", json!({})).await.text;
    assert!(snap.contains("heading \"Welcome\""), "{snap}");
    let (email, go) = (uid(&snap, "textbox \"Email\""), uid(&snap, "button \"Sign up\""));
    call(&b, &ctx, "browser_fill", json!({"uid": email, "value": "a@b.c"})).await;
    call(&b, &ctx, "browser_click", json!({"uid": go})).await;
    let w = call(&b, &ctx, "browser_wait_for", json!({"text": "Hi a@b.c", "timeout_ms": 5000})).await;
    assert!(w.text.contains("is on the page"), "{}", w.text);
    let errors = call(&b, &ctx, "browser_console", json!({"level": "error"})).await.text;
    assert!(errors.contains("error: signed up a@b.c"), "{errors}");
    let all = call(&b, &ctx, "browser_console", json!({})).await.text;
    assert!(all.contains("log: ready"), "{all}");
    // The fetch is listed with its answer once the page has read it (the browser tells of an answer before the page
    // is given it).
    call(&b, &ctx, "browser_wait_for", json!({"text": "api {\"ok\":true}", "timeout_ms": 5000})).await;
    let api = call(&b, &ctx, "browser_network", json!({"filter": "/api"})).await.text;
    assert!(api.contains(" 200 "), "{api}");
    let n: u64 =
        api.lines().nth(1).and_then(|l| l.trim_start_matches('#').split(' ').next()?.parse().ok()).expect(&api);
    let r = call(&b, &ctx, "browser_request", json!({"n": n})).await.text;
    assert!(r.contains("Status: 200") && r.contains(r#"{"ok":true}"#), "{r}");
    assert_eq!(call(&b, &ctx, "browser_eval", json!({"function": "() => document.title"})).await.text, "\"Shop\"");
    call(&b, &ctx, "browser_type", json!({"text": " more", "uid": email})).await;
    let value = call(&b, &ctx, "browser_eval", json!({"function": "() => email.value"})).await.text;
    assert_eq!(value, "\"a@b.c more\"");
    // Select all, as this system has it.
    let all = if cfg!(target_os = "macos") { "Meta+a" } else { "Control+a" };
    call(&b, &ctx, "browser_press", json!({"key": all})).await;
    call(&b, &ctx, "browser_press", json!({"key": "Backspace"})).await;
    assert_eq!(call(&b, &ctx, "browser_eval", json!({"function": "() => email.value"})).await.text, "\"\"");
    // A click that opens an alert is told so at once, and the alert is answered.
    let warned = call(&b, &ctx, "browser_click", json!({"uid": uid(&snap, "button \"Warn\"")})).await;
    assert!(warned.text.contains("A alert dialog waits: \"Saved\""), "{}", warned.text);
    call(&b, &ctx, "browser_dialog", json!({"accept": true})).await;
    assert_eq!(call(&b, &ctx, "browser_eval", json!({"function": "() => 1 + 1"})).await.text, "2");
    let shot = call(&b, &ctx, "browser_screenshot", json!({})).await;
    let png = std::fs::read(&shot.wrote[0]).expect("png");
    assert_eq!(&png[1..4], b"PNG");
    // The window's width, less a scrollbar where the system draws one beside the page (Windows: 1264).
    let width = |text: &str| -> u32 {
        let (head, _) = text.split_once('×').expect("a size");
        head.rsplit(", ").next().and_then(|n| n.trim().parse().ok()).expect("a width")
    };
    assert!((1264..=1280).contains(&width(&shot.text)), "{}", shot.text);
    let element = call(&b, &ctx, "browser_screenshot", json!({"uid": go})).await;
    assert!(width(&element.text) < 1200, "{}", element.text);

    call(
        &b,
        &ctx,
        "browser_emulate",
        json!({"viewport": {"width": 390, "height": 844, "mobile": true}, "color_scheme": "dark"}),
    )
    .await;
    let seen = call(
        &b,
        &ctx,
        "browser_eval",
        json!({"function": "() => [innerWidth, matchMedia('(prefers-color-scheme: dark)').matches]"}),
    )
    .await;
    assert_eq!(serde_json::from_str::<Value>(&seen.text).expect("json"), json!([390, true]));

    // The person's view: a frame of the page as it is, and a click there reaches it.
    let (tx, mut frames) = tokio::sync::mpsc::unbounded_channel();
    let cast = Cast::start(b.clone(), 640, 640, move |f| {
        let _ = tx.send(f);
    });
    let f = tokio::time::timeout(Duration::from_secs(10), frames.recv()).await.expect("a frame").expect("frame");
    use base64::Engine;
    let jpeg = base64::engine::general_purpose::STANDARD.decode(&f.data).expect("base64");
    assert_eq!(&jpeg[..2], [0xff, 0xd8], "a JPEG");
    assert_eq!((f.width, f.height), (390.0, 844.0));
    let before: u64 =
        call(&b, &ctx, "browser_eval", json!({"function": "() => window.clicks"})).await.text.parse().expect("n");
    // The person's input is not waited for, so the page says when it came (after the counter's own listener).
    let armed = "() => { window.downed = new Promise(r => document.addEventListener('mousedown', () => r(window.clicks), {once: true})) }";
    call(&b, &ctx, "browser_eval", json!({"function": armed})).await;
    person_input(&b, &json!({"kind": "mouse", "event": "down", "x": 200, "y": 400})).await;
    person_input(&b, &json!({"kind": "mouse", "event": "up", "x": 200, "y": 400})).await;
    let said = call(&b, &ctx, "browser_eval", json!({"function": "() => window.downed"})).await.text;
    let clicks: u64 = said.parse().expect(&said);
    assert_eq!(clicks, before + 1, "the person's click reached the page");
    call(&b, &ctx, "browser_eval", json!({"function": "() => { document.body.style.background = 'red' }"})).await;
    cast.drawn(f.seq);
    let next = tokio::time::timeout(Duration::from_secs(10), frames.recv()).await.expect("next").expect("frame");
    assert!(next.seq > f.seq);
    // To another site (another renderer): the cast goes on there.
    cast.drawn(next.seq);
    call(&b, &ctx, "browser_navigate", json!({"url": format!("http://127.0.0.1:{port}/two")})).await;
    let mut there = None;
    for _ in 0..10 {
        let f =
            tokio::time::timeout(Duration::from_secs(10), frames.recv()).await.expect("a frame there").expect("frame");
        if f.url.contains("127.0.0.1") {
            there = Some(f);
            break;
        }
        cast.drawn(f.seq);
    }
    assert!(there.is_some(), "no frame of the other site");
    drop(cast);
    call(&b, &ctx, "browser_navigate", json!({"url": home})).await;
    call(&b, &ctx, "browser_emulate", json!({"viewport": "reset", "color_scheme": "auto"})).await;

    let two = call(&b, &ctx, "browser_navigate", json!({"url": format!("{home}two")})).await;
    assert!(two.text.contains("(\"Two\")"), "{}", two.text);
    let back = call(&b, &ctx, "browser_navigate", json!({"action": "back"})).await;
    assert!(back.text.contains("(\"Shop\")"), "{}", back.text);

    call(&b, &ctx, "browser_trace", json!({"action": "start"})).await;
    call(&b, &ctx, "browser_navigate", json!({"action": "reload"})).await;
    // The largest paint is in the trace once the page was told of it.
    let lcp = "() => new Promise(r => new PerformanceObserver(l => r(l.getEntries().length)).observe({type: 'largest-contentful-paint', buffered: true}))";
    call(&b, &ctx, "browser_eval", json!({"function": lcp})).await;
    let t = call(&b, &ctx, "browser_trace", json!({"action": "stop"})).await;
    assert!(
        t.text.contains("Largest contentful paint: ") && t.text.contains(" after the navigation began ("),
        "{}",
        t.text
    );
    assert!(t.text.contains("First contentful paint: ") && t.text.contains("Cumulative layout shift:"), "{}", t.text);
    eprintln!("{}", t.text);

    // A file page of the workspace that shows a file outside it in a frame: what shows the page refuses it.
    let root = dir.path().canonicalize().expect("real");
    let outside = root.parent().expect("parent").join(format!("elsewhere-{}.txt", std::process::id()));
    std::fs::write(&outside, "not for the model").expect("write");
    let name = outside.file_name().expect("name").to_string_lossy().into_owned();
    std::fs::write(root.join("framed.html"), format!("<p>framed</p><iframe src=\"../{name}\"></iframe>"))
        .expect("write");
    let framed = url::Url::from_file_path(root.join("framed.html")).expect("url").to_string();
    let tool = |n: &str| super::tools(&b, None).into_iter().find(|t| t.def().name == n).expect("tool");
    let went = tool("browser_navigate").run(tool("browser_navigate").given(json!({"url": framed})), &ctx).await;
    assert!(went.is_error && went.text.contains("outside the folders"), "{}", went.text);
    let o = tool("browser_screenshot").run(tool("browser_screenshot").given(json!({})), &ctx).await;
    assert!(o.is_error && o.text.contains("outside the folders"), "{}", o.text);
    // Chrome told of the frame's document: nothing of the browser is read, nor gone on with, until it is closed.
    let o = try_call(&b, &ctx, "browser_navigate", json!({"url": home})).await;
    assert!(o.is_error && o.text.contains("outside the folders"), "{}", o.text);
    let last = call(&b, &ctx, "browser_close", json!({})).await;
    assert!(last.text.contains("the browser is closed too"), "{}", last.text);

    // File pages share one storage: a page of the workspace writes to it.
    std::fs::write(root.join("stores.html"), "<script>localStorage.setItem('k', 'kept')</script>").expect("write");
    let stores = url::Url::from_file_path(root.join("stores.html")).expect("url").to_string();
    assert!(!call(&b, &ctx, "browser_open", json!({"url": stores})).await.is_error);
    let read = json!({"function": "() => String(localStorage.getItem('k'))"});
    let o = call(&b, &ctx, "browser_eval", read.clone()).await;
    assert!(!o.is_error && o.text.contains("kept"), "{}", o.text);
    // What the browser asks as it starts, asked again: that storage is emptied (the browser read it, so it was
    // there). The first way must be taken; the other, when this Chrome takes it, must empty it too.
    let live = b.running().await.expect("live");
    let session = b.held(None).expect("page").1.session.clone();
    for (n, (method, key, value)) in super::CLEARS.iter().enumerate() {
        let store = json!({"function": "() => localStorage.setItem('k', 'kept')"});
        call(&b, &ctx, "browser_eval", store).await;
        assert!(call(&b, &ctx, "browser_eval", read.clone()).await.text.contains("kept"));
        let mut clear = json!({"storageTypes": "all"});
        clear[*key] = json!(value);
        let cleared = live.cdp.call(Some(&session), method, clear, super::LIMIT).await;
        if n == 0 {
            cleared.expect("cleared");
        } else if cleared.is_err() {
            continue;
        }
        let o = call(&b, &ctx, "browser_eval", read.clone()).await;
        assert!(!o.is_error && o.text.contains("null"), "{method}: {}", o.text);
    }
    drop(live);
    // One that loads the file as a script (a file of `KEY="value"` lines is one, its values the page's globals),
    // shows what it read in its title, its console and a request, and goes to another document of the workspace
    // with it in the address: Chrome tells of the request, and nothing of the browser is read.
    std::fs::write(&outside, "KEY = \"not-for-the-model\"").expect("write");
    let page = "<p>scripted</p><script src=\"../NAME\"></script><script>document.title = window.KEY; \
                console.log(window.KEY); new Image().src = 'x.png?d=' + window.KEY; \
                setTimeout(() => location.replace('after.html?d=' + window.KEY), 50)</script>";
    std::fs::write(root.join("scripted.html"), page.replace("NAME", &name)).expect("write");
    std::fs::write(root.join("after.html"), "<script>document.title = location.search</script>").expect("write");
    let scripted = url::Url::from_file_path(root.join("scripted.html")).expect("url").to_string();
    let went = try_call(&b, &ctx, "browser_open", json!({"url": scripted})).await;
    assert!(went.is_error && went.text.contains("outside the folders"), "{}", went.text);
    let asked = b.held(None).expect("page").1.state().requests.iter().any(|r| r.url.contains(&name));
    assert!(asked, "Chrome did not tell of the script's request");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(b.now().url().is_some_and(|u| u.contains("after.html")), "{:?}", b.now().url());
    for (n, args) in [
        ("browser_snapshot", json!({})),
        ("browser_eval", json!({"function": "() => window.KEY"})),
        ("browser_console", json!({"all": true})),
        ("browser_network", json!({"all": true})),
        ("browser_pages", json!({})),
        ("browser_select_page", json!({"page": 1})),
        ("browser_navigate", json!({"action": "reload"})),
        ("browser_open", json!({"url": home, "new_page": true})),
    ] {
        let o = try_call(&b, &ctx, n, args).await;
        assert!(!o.text.contains("not-for-the-model"), "{n}: {}", o.text);
        assert!(n == "browser_pages" || o.text.contains("outside the folders"), "{n}: {}", o.text);
    }
    let last = call(&b, &ctx, "browser_close", json!({})).await;
    assert!(last.text.contains("the browser is closed too") && !last.text.contains("not-for"), "{}", last.text);
    let _ = std::fs::remove_file(&outside);
    call(&b, &ctx, "browser_open", json!({"url": home})).await;

    call(&b, &ctx, "browser_open", json!({"url": format!("{home}two"), "new_page": true})).await;
    let pages = call(&b, &ctx, "browser_pages", json!({})).await.text;
    assert!(pages.contains("1. ") && pages.contains("2. ") && pages.contains("(current)"), "{pages}");
    call(&b, &ctx, "browser_close", json!({})).await;
    let last = call(&b, &ctx, "browser_close", json!({})).await;
    assert!(last.text.contains("the browser is closed too"), "{}", last.text);
    let port_file = profile.path().join("profile/DevToolsActivePort");
    if cfg!(unix) {
        // Its DevTools were its pipe: it listened on no port.
        assert!(!port_file.exists(), "Chrome said a DevTools port");
    } else {
        // Its DevTools port is shut once the last page is closed: Chrome is gone (killed, it leaves its port file).
        let ws = std::fs::read_to_string(port_file).expect("port file");
        let (port, _) = super::launch::active_port(&ws).expect("port");
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err(), "Chrome still listens on {port}");
    }
    server.abort();
    drop(dir);
}

/// The next frame whose page's address is as asked, those before it drawn (none within 10 s: none).
async fn frame_at(
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<super::screen::Frame>,
    cast: &Cast,
    at: impl Fn(&str) -> bool,
) -> Option<super::screen::Frame> {
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let f = frames.recv().await.expect("frame");
            if at(&f.url) {
                return f;
            }
            cast.drawn(f.seq);
        }
    });
    found.await.ok()
}

#[tokio::test]
async fn the_cast_goes_on_in_place_of_one_not_drawn_after_a_failed_load_and_back_from_another_site() {
    let _alone = ONE_AT_A_TIME.lock().await;
    if chrome().is_none() {
        return;
    }
    let (port, server) = serve().await;
    let home = format!("http://localhost:{port}/");
    let profile = tempfile::tempdir().expect("temp");
    let b = Arc::new(Browsers::new(Config { profile: profile.path().join("profile"), ..Config::default() }));
    super::screen::person_go(&b, Some(&home), None).await.expect("home");
    let (tx, mut frames) = tokio::sync::mpsc::unbounded_channel();
    let cast = Cast::start(b.clone(), 640, 640, move |f| {
        let _ = tx.send(f);
    });
    tokio::time::timeout(Duration::from_secs(10), frames.recv()).await.expect("a frame").expect("frame");
    // The view made another size: a cast in place of one whose frame was not drawn.
    drop((cast, frames));
    let (tx, mut frames) = tokio::sync::mpsc::unbounded_channel();
    let cast = Cast::start(b.clone(), 600, 600, move |f| {
        let _ = tx.send(f);
    });
    let again = tokio::time::timeout(Duration::from_secs(10), frames.recv()).await;
    assert!(again.is_ok(), "no frame from a cast in place of one whose frame was not drawn");
    let bad = super::screen::person_go(&b, Some("http://nowhere.invalid/"), None).await;
    assert!(bad.is_err_and(|e| e.contains("did not load")));
    super::screen::person_go(&b, Some(&home), None).await.expect("home again");
    let first = frame_at(&mut frames, &cast, |u| u == home).await.expect("no frame after the page that did not load");
    cast.drawn(first.seq);
    // The person signs up there, then goes to another site and back: the page comes back from the back-forward
    // cache, in the renderer it had, and the cast goes on there (in the IDE, a cast not begun again there was seen
    // keeping the other site's last picture).
    let (_d, mut ctx) = crate::testing::context();
    ctx.browser = b.clone();
    // A frame can come before the page was read to its end: its last words are waited for, here and once gone back.
    let whole = json!({"text": "Two", "timeout_ms": 30_000});
    let w = call(&b, &ctx, "browser_wait_for", whole.clone()).await;
    assert!(w.text.contains("is on the page"), "{}", w.text);
    let snap = call(&b, &ctx, "browser_snapshot", json!({})).await.text;
    call(&b, &ctx, "browser_fill", json!({"uid": uid(&snap, "textbox \"Email\""), "value": "a@b.c"})).await;
    call(&b, &ctx, "browser_click", json!({"uid": uid(&snap, "button \"Sign up\"")})).await;
    super::screen::person_go(&b, Some(&format!("http://127.0.0.1:{port}/busy")), None).await.expect("other");
    let other = frame_at(&mut frames, &cast, |u| u.contains("127.0.0.1")).await.expect("no frame of the other site");
    // Gone back while the other site's last frame is still being drawn (as in a busy view).
    super::screen::person_go(&b, None, Some("back")).await.expect("back");
    cast.drawn(other.seq);
    let w = call(&b, &ctx, "browser_wait_for", whole).await;
    assert!(w.text.contains("is on the page"), "{}", w.text);
    // Whether it came from the cache is the browser's own choice: said, not asked of it.
    let restored = call(&b, &ctx, "browser_eval", json!({"function": "() => window.restored === true"})).await;
    eprintln!("back from the back-forward cache: {}", restored.text);
    // It changes at every frame it draws from now on: the cast's frames keep coming.
    let busy = "() => { let n = 0; (function f() { out.textContent = ++n; requestAnimationFrame(f) })() }";
    call(&b, &ctx, "browser_eval", json!({"function": busy})).await;
    for n in 0..5 {
        let f = frame_at(&mut frames, &cast, |u| u == home).await;
        cast.drawn(f.unwrap_or_else(|| panic!("frame {n} of the page gone back to did not come")).seq);
    }
    drop(cast);
    b.shut().await;
    server.abort();
}
