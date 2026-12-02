//! The IDE's Browser view: the folder's browser (`ca_tools::browser`, the one the agent's browser tools drive) as the
//! person sees and uses it. Its current page is cast to the view (`ca_tools::browser::screen`), so what the agent
//! does there shows as it happens, and what the person does in the view (a click, a key, an address) goes to the
//! page.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver. Every message is answered at once, a turn
//! running or not: the browser is not the session's.
//!
//! Messages:
//! - `browser_view{on, width, height, face}` [T]: the view is shown at this size (pixels), or hidden (`on: false`).
//!   While it is shown, the current page's frames go to that face alone, as `browser_frame{seq, page, url, data,
//!   width, height}`: `data` a JPEG in base64, `width` and `height` the page's viewport in CSS pixels (a point of the
//!   picture is a point of the viewport at the same fraction of it). The next frame comes only once the face says
//!   it drew this one, `browser_drawn{seq}` [T]: a busy face is sent none, never a queue of them.
//! - `browser_input{kind, ...}` [T]: what the person did on the page, sent to it in the order done (the kinds are
//!   `ca_tools::browser::screen::person_input`'s: `mouse`, `wheel`, `key`, `text`).
//! - `browser_go{url}` or `browser_go{action}` (`back`, `forward`, `reload`) [T]: the person goes elsewhere; with a
//!   url the browser is started when none runs. What went wrong is `browser_error{text}`.
//! - `browser_select{page}` [T]: the page the view shows and the agent's tools act on.
//! - Event `browser_pages{running, pages: [{n, url, title}], current}`, each time they change; `state` gains
//!   `browser`, the same.

use std::sync::{Arc, Mutex};

use ca_tools::browser::Browsers;
use ca_tools::browser::screen::{self, Cast, Frame};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use crate::ide_ext::{Area, Rule, Shared, send, send_to};
use crate::session::Prepared;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("browser_view", Rule::Turn),
        ("browser_drawn", Rule::Turn),
        ("browser_input", Rule::Turn),
        ("browser_go", Rule::Turn),
        ("browser_select", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        sh.kept.of::<Screen>().follow(sh.browser.clone(), &sh.out);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let screen = sh.kept.of::<Screen>();
        let b = sh.browser.clone();
        match crate::ide_ext::kind(m) {
            "browser_view" => {
                if m["on"] == true {
                    let size = (m["width"].as_u64().unwrap_or(800) as u32, m["height"].as_u64().unwrap_or(600) as u32);
                    screen.show(b, &sh.out, m["face"].as_u64().unwrap_or(0), size);
                } else {
                    screen.hide();
                }
            }
            "browser_drawn" => {
                if let Some(seq) = m["seq"].as_u64() {
                    screen.drawn(seq);
                }
            }
            "browser_input" => screen.input(m.clone()),
            "browser_go" => {
                let (out, m) = (sh.out.clone(), m.clone());
                tokio::spawn(async move {
                    if let Err(e) = screen::person_go(&b, m["url"].as_str(), m["action"].as_str()).await {
                        send(&out, json!({"type": "browser_error", "text": e}));
                    }
                });
            }
            "browser_select" => {
                if let Some(n) = m["page"].as_u64()
                    && let Err(e) = b.select(n)
                {
                    send(&sh.out, json!({"type": "browser_error", "text": e}));
                }
            }
            _ => return false,
        }
        true
    }

    fn state(sh: &Shared, _p: Option<&Prepared>, v: &mut Value) {
        v["browser"] = pages(&sh.browser);
    }
}

/// The pages as the faces are told them.
fn pages(b: &Browsers) -> Value {
    let now = b.now();
    json!({
        "running": now.running,
        "pages": now.pages.iter().map(|p| json!({"n": p.n, "url": p.url, "title": p.title})).collect::<Vec<_>>(),
        "current": now.current,
    })
}

fn frame(f: &Frame) -> Value {
    json!({"type": "browser_frame", "seq": f.seq, "page": f.page, "url": f.url, "data": f.data,
           "width": f.width, "height": f.height})
}

/// The view's side of the browser, for as long as the driver runs.
#[derive(Default)]
struct Screen(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// The browser followed (the session's, which another session in another folder changes).
    browser: Option<Arc<Browsers>>,
    /// Tells the faces of each change of the pages.
    watching: Option<tokio::task::JoinHandle<()>>,
    /// What the person does, sent to the page in order.
    inputs: Option<mpsc::UnboundedSender<Value>>,
    /// The cast to the view while it is shown: its face and size, and the cast.
    shown: Option<(u64, (u32, u32), Cast)>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(w) = self.watching.take() {
            w.abort();
        }
    }
}

impl Screen {
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        match self.0.lock() {
            Ok(mut g) => f(&mut g),
            Err(e) => f(&mut e.into_inner()),
        }
    }

    /// The session's browser is this one: its pages are told the faces as they change, and a view shown follows it.
    fn follow(&self, b: Arc<Browsers>, out: &broadcast::Sender<String>) {
        self.with(|i| {
            if i.browser.as_ref().is_some_and(|was| Arc::ptr_eq(was, &b)) {
                return;
            }
            if let Some(w) = i.watching.take() {
                w.abort();
            }
            let (mut changed, watched, said) = (b.watch(), b.clone(), out.clone());
            i.watching = Some(tokio::spawn(async move {
                while changed.changed().await.is_ok() {
                    let mut v = pages(&watched);
                    v["type"] = json!("browser_pages");
                    send(&said, v);
                }
            }));
            let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
            let typed = b.clone();
            tokio::spawn(async move {
                while let Some(m) = rx.recv().await {
                    screen::person_input(&typed, &m).await;
                }
            });
            i.inputs = Some(tx);
            if let Some((face, size, _)) = i.shown.take() {
                i.shown = Some((face, size, cast(b.clone(), out, face, size)));
            }
            i.browser = Some(b);
        });
    }

    fn show(&self, b: Arc<Browsers>, out: &broadcast::Sender<String>, face: u64, size: (u32, u32)) {
        self.with(|i| {
            // The same face at the same size: the cast goes on (a frame it waits to draw is still to come).
            if i.shown.as_ref().is_some_and(|(f, s, _)| *f == face && *s == size) {
                return;
            }
            i.shown = Some((face, size, cast(b, out, face, size)));
        });
    }

    fn hide(&self) {
        self.with(|i| i.shown = None);
    }

    fn drawn(&self, seq: u64) {
        self.with(|i| {
            if let Some((_, _, c)) = &i.shown {
                c.drawn(seq);
            }
        });
    }

    fn input(&self, m: Value) {
        self.with(|i| {
            if let Some(tx) = &i.inputs {
                let _ = tx.send(m);
            }
        });
    }
}

fn cast(b: Arc<Browsers>, out: &broadcast::Sender<String>, face: u64, (w, h): (u32, u32)) -> Cast {
    let out = out.clone();
    Cast::start(b, w, h, move |f| send_to(&out, Some(face), frame(&f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_are_told_as_the_browser_has_them() {
        let b = Browsers::default();
        assert_eq!(pages(&b), json!({"running": false, "pages": [], "current": null}));
        let f = Frame {
            seq: 3,
            page: 1,
            url: "http://localhost:5173/".into(),
            data: "AAAA".into(),
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(
            frame(&f),
            json!({"type": "browser_frame", "seq": 3, "page": 1, "url": "http://localhost:5173/", "data": "AAAA",
                   "width": 800.0, "height": 600.0})
        );
    }

    #[tokio::test]
    async fn a_view_shown_and_hidden_casts_only_while_shown_and_its_face_alone_gets_the_frames() {
        let (out, mut heard) = broadcast::channel(64);
        let screen = Screen::default();
        let b = Arc::new(Browsers::default());
        screen.follow(b.clone(), &out);
        screen.show(b.clone(), &out, 7, (640, 480));
        assert!(screen.with(|i| i.shown.is_some()));
        // Shown again as it is: the same cast.
        screen.show(b.clone(), &out, 7, (640, 480));
        screen.drawn(1);
        screen.input(json!({"kind": "text", "text": "x"}));
        screen.hide();
        assert!(screen.with(|i| i.shown.is_none()));
        // No browser runs: nothing was said.
        assert!(heard.try_recv().is_err());
        // The same browser followed again changes nothing; another is followed.
        screen.follow(b.clone(), &out);
        let other = Arc::new(Browsers::default());
        screen.follow(other.clone(), &out);
        assert!(screen.with(|i| i.browser.as_ref().is_some_and(|x| Arc::ptr_eq(x, &other))));
    }

    fn heard_all(rx: &mut broadcast::Receiver<String>) -> Vec<Value> {
        std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|t| serde_json::from_str(&t).ok()).collect()
    }

    async fn until(rx: &mut broadcast::Receiver<String>, kind: &str) -> Value {
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let t = rx.recv().await.expect("a message");
                let v: Value = serde_json::from_str(&t).expect("json");
                if v["type"] == kind {
                    return v;
                }
            }
        });
        got.await.unwrap_or_else(|_| panic!("no {kind}"))
    }

    #[tokio::test]
    async fn the_person_goes_somewhere_sees_the_page_and_acts_on_it() {
        use ca_tools::browser::fake::Fake;
        let fake = Fake::start().await;
        let (out, mut heard) = broadcast::channel(256);
        let screen = Arc::new(Screen::default());
        let b = Arc::new(Browsers::at(&fake.url()));
        screen.follow(b.clone(), &out);
        // An address typed: the browser started, the page there, and every face told of the pages.
        screen::person_go(&b, Some("localhost:5173"), None).await.expect("go");
        assert_eq!(fake.of("Page.navigate").last().map(|p| p["url"].clone()), Some(json!("http://localhost:5173")));
        let p = until(&mut heard, "browser_pages").await;
        assert_eq!(p["running"], true);
        // Its navigation's events read before the view is shown (one read after would begin the cast again).
        fake.answer("Echo.sync", json!({}));
        let live = b.running().await.expect("live");
        live.cdp.call(None, "Echo.sync", json!({}), ca_tools::browser::LIMIT).await.expect("sync");
        drop(live);
        // Shown: its frames go to its face alone, the next once it drew this one.
        screen.show(b.clone(), &out, 3, (640, 480));
        let f: Value = until(&mut heard, "browser_frame").await;
        assert_eq!((f["to_face"].as_u64(), f["seq"].as_u64(), f["width"].as_f64()), (Some(3), Some(1), Some(800.0)));
        assert!(heard_all(&mut heard).iter().all(|m| m["type"] != "browser_frame"));
        screen.drawn(1);
        assert_eq!(until(&mut heard, "browser_frame").await["seq"], 2);
        // What the person does reaches the page in the order done.
        for e in ["down", "up"] {
            screen.input(json!({"kind": "mouse", "event": e, "x": 10, "y": 20}));
        }
        screen.input(json!({"kind": "text", "text": "hi"}));
        let inputs =
            |c: &[ca_tools::browser::fake::Called]| c.iter().filter(|c| c.method.starts_with("Input.")).count();
        let all = tokio::time::timeout(std::time::Duration::from_secs(5), fake.until(|c| inputs(c) >= 3))
            .await
            .expect("inputs");
        let sent: Vec<_> = all.into_iter().filter(|c| c.method.starts_with("Input.")).collect();
        let kinds: Vec<&str> = sent.iter().map(|c| c.params["type"].as_str().unwrap_or(c.method.as_str())).collect();
        assert_eq!(kinds, ["mousePressed", "mouseReleased", "Input.insertText"]);
        // Hidden: the cast stopped (at the browser too), and no more frames.
        screen.hide();
        screen.drawn(2);
        let stopped = |c: &[ca_tools::browser::fake::Called]| c.iter().any(|c| c.method == "Page.stopScreencast");
        tokio::time::timeout(std::time::Duration::from_secs(5), fake.until(stopped)).await.expect("stopped");
        assert!(heard_all(&mut heard).iter().all(|m| m["type"] != "browser_frame"));
    }
}
