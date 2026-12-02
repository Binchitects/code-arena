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
<p id="out"></p>
<p id="api"></p>
<a href="/two">Two</a>
<script>window.clicks = 0; document.addEventListener('mousedown', () => window.clicks++); console.log('ready');</script>
</body></html>"#;

/// A page, its second page and an answer, served on this machine until dropped.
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

async fn call(b: &Arc<Browsers>, ctx: &Context, name: &str, args: Value) -> crate::Output {
    let t = super::tools(b, None).into_iter().find(|t| t.def().name == name).expect("tool");
    let args = t.given(args);
    let o = t.run(args, ctx).await;
    assert!(!o.is_error, "{name}: {}", o.text);
    o
}

/// The uid a snapshot gives the first line that has these words.
fn uid(snapshot: &str, words: &str) -> String {
    let line = snapshot.lines().find(|l| l.contains(words)).unwrap_or_else(|| panic!("no {words} in:\n{snapshot}"));
    line.trim().trim_start_matches("uid=").split(' ').next().unwrap_or("").to_string()
}

#[tokio::test]
async fn the_tools_drive_a_real_chrome() {
    let Some(program) = find(None) else {
        eprintln!("skipped: no Chrome, Chromium, Edge or Brave is installed here");
        return;
    };
    eprintln!("driving {}", program.display());
    let (port, server) = serve().await;
    let home = format!("http://localhost:{port}/");
    let profile = tempfile::tempdir().expect("temp");
    let b = Arc::new(Browsers::new(Config { profile: profile.path().join("profile"), ..Config::default() }));
    let (dir, mut ctx) = crate::testing::context();
    ctx.browser = b.clone();

    let o = call(&b, &ctx, "browser_open", json!({"url": home})).await;
    assert!(o.text.starts_with(&format!("Page 1 is at {home} (\"Shop\").")), "{}", o.text);
    assert!(o.text.contains("headless"), "{}", o.text);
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
    let n: u64 = api.lines().nth(1).and_then(|l| l.trim_start_matches('#').split(' ').next()?.parse().ok()).expect(&api);
    let r = call(&b, &ctx, "browser_request", json!({"n": n})).await.text;
    assert!(r.contains("Status: 200") && r.contains(r#"{"ok":true}"#), "{r}");
    assert_eq!(call(&b, &ctx, "browser_eval", json!({"function": "() => document.title"})).await.text, "\"Shop\"");
    call(&b, &ctx, "browser_type", json!({"text": " more", "uid": email})).await;
    let value = call(&b, &ctx, "browser_eval", json!({"function": "() => email.value"})).await.text;
    assert_eq!(value, "\"a@b.c more\"");
    call(&b, &ctx, "browser_press", json!({"key": "Control+a"})).await;
    call(&b, &ctx, "browser_press", json!({"key": "Backspace"})).await;
    assert_eq!(call(&b, &ctx, "browser_eval", json!({"function": "() => email.value"})).await.text, "\"\"");
    let shot = call(&b, &ctx, "browser_screenshot", json!({})).await;
    let png = std::fs::read(&shot.wrote[0]).expect("png");
    assert_eq!(&png[1..4], b"PNG");
    assert!(shot.text.contains(", 1280×"), "{}", shot.text);
    let element = call(&b, &ctx, "browser_screenshot", json!({"uid": go})).await;
    assert!(!element.text.contains(", 1280×"), "{}", element.text);

    call(&b, &ctx, "browser_emulate", json!({"viewport": {"width": 390, "height": 844, "mobile": true}, "color_scheme": "dark"})).await;
    let seen = call(&b, &ctx, "browser_eval", json!({"function": "() => [innerWidth, matchMedia('(prefers-color-scheme: dark)').matches]"})).await;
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
    let before: u64 = call(&b, &ctx, "browser_eval", json!({"function": "() => window.clicks"})).await.text.parse().expect("n");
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
        let f = tokio::time::timeout(Duration::from_secs(10), frames.recv()).await.expect("a frame there").expect("frame");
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
    assert!(t.text.contains("Largest contentful paint: ") && t.text.contains(" after the navigation began ("), "{}", t.text);
    assert!(t.text.contains("First contentful paint: ") && t.text.contains("Cumulative layout shift:"), "{}", t.text);
    eprintln!("{}", t.text);

    call(&b, &ctx, "browser_open", json!({"url": format!("{home}two"), "new_page": true})).await;
    let pages = call(&b, &ctx, "browser_pages", json!({})).await.text;
    assert!(pages.contains("1. ") && pages.contains("2. ") && pages.contains("(current)"), "{pages}");
    call(&b, &ctx, "browser_close", json!({})).await;
    let last = call(&b, &ctx, "browser_close", json!({})).await;
    assert!(last.text.contains("the browser is closed too"), "{}", last.text);
    // Its DevTools port is shut once the last page is closed: Chrome is gone (killed, it leaves its port file).
    let ws = std::fs::read_to_string(profile.path().join("profile/DevToolsActivePort")).expect("port file");
    let (port, _) = super::launch::active_port(&ws).expect("port");
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err(), "Chrome still listens on {port}");
    server.abort();
    drop(dir);
}

#[tokio::test]
async fn a_cast_in_place_of_one_not_drawn_and_after_an_address_that_did_not_load_still_gets_frames() {
    if find(None).is_none() {
        eprintln!("skipped: no Chrome, Chromium, Edge or Brave is installed here");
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
    super::screen::person_go(&b, Some(&format!("{home}two")), None).await.expect("two");
    // Frames of the page that did not load are drawn; one of the page after it comes.
    let got = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let f = frames.recv().await.expect("frame");
            if f.url.ends_with("/two") {
                return f;
            }
            cast.drawn(f.seq);
        }
    })
    .await;
    assert!(got.is_ok(), "no frame after the page that did not load");
    drop(cast);
    b.shut().await;
    server.abort();
}
