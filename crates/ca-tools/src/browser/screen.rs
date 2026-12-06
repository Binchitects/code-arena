//! The browser as the person sees it in the IDE's Browser view: the current page's screencast (`Page.startScreencast`,
//! pictures of it as it changes), and what the person does there (a click, a key, an address typed) sent to the page.
//!
//! A frame is sent on only once the one before it was drawn ([`Cast::drawn`]): the browser sends no next frame until
//! the last is acknowledged, and it is acknowledged only once the view drew it (and never sooner than [`LEAST_GAP`]
//! after the one before), so a busy window is sent no frames at all rather than a queue of them. The cast follows
//! the current page: another page made current, the page gone to another document (a page back from the
//! back-forward cache in its own renderer was seen sending the view nothing more of a cast begun before), or the
//! browser closed and opened again, and the cast is begun again there.
//! It holds the connection only, never the browser itself, so the browser still closes when its last page does.
//!
//! What the person does goes to the page at once, without waiting for an agent's call on it (it is not the agent's
//! call: it takes no page lock and asks nothing).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::{Browsers, Cdp, Event, LIMIT, Page};

/// The least time between two frames: at most about 15 a second, whatever the page does.
pub const LEAST_GAP: Duration = Duration::from_millis(66);

/// The largest side of a frame, in pixels: as large as the IDE draws a picture.
pub const MOST_SIDE: u32 = 1024;

/// A picture of the page, as the view draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Its number in the cast: [`Cast::drawn`] takes it.
    pub seq: u64,
    /// The page's number, and its address.
    pub page: u64,
    pub url: String,
    /// The picture: a JPEG, in base64.
    pub data: String,
    /// The page's viewport in CSS pixels, which the picture shows whole: a point of the picture is a point of the
    /// viewport at the same fraction of it.
    pub width: f64,
    pub height: f64,
}

/// The page a cast runs on: its connection and session.
type Casting = Arc<std::sync::Mutex<Option<(Arc<Cdp>, String)>>>;

fn held(c: &Casting) -> std::sync::MutexGuard<'_, Option<(Arc<Cdp>, String)>> {
    c.lock().unwrap_or_else(|e| e.into_inner())
}

/// A screencast running for a view; dropped, it stops.
pub struct Cast {
    drawn: mpsc::UnboundedSender<u64>,
    task: tokio::task::JoinHandle<()>,
    casting: Casting,
}

/// Stopped at the browser too: a cast left running with a frame not acknowledged would keep the page from sending
/// another to the next cast (the view made another size begins one).
impl Drop for Cast {
    fn drop(&mut self) {
        self.task.abort();
        if let Some((cdp, session)) = held(&self.casting).take() {
            cdp.tell(Some(&session), "Page.stopScreencast", json!({}));
        }
    }
}

/// What a cast acts on: the connection and the page's session (never the browser: see the module's text).
struct On {
    cdp: Arc<Cdp>,
    page: Arc<Page>,
    n: u64,
}

async fn current(b: &Browsers) -> Option<On> {
    let live = b.running().await?;
    let n = b.now().current?;
    let page = live.page(n)?;
    Some(On { cdp: live.cdp.clone(), page, n })
}

impl Cast {
    /// Casts the current page, frames at most `width` × `height` pixels (and [`MOST_SIDE`]), each given to `send`.
    pub fn start(
        b: Arc<Browsers>,
        width: u32,
        height: u32,
        send: impl Fn(Frame) + std::marker::Send + Sync + 'static,
    ) -> Cast {
        let (drawn, rx) = mpsc::unbounded_channel();
        let size = (width.clamp(16, MOST_SIDE), height.clamp(16, MOST_SIDE));
        let casting = Casting::default();
        let task = tokio::spawn(cast(b, size, rx, send, casting.clone()));
        Cast { drawn, task, casting }
    }

    /// The view drew the frame of this number (and so every one before it).
    pub fn drawn(&self, seq: u64) {
        let _ = self.drawn.send(seq);
    }
}

async fn cast(
    b: Arc<Browsers>,
    size: (u32, u32),
    mut drawn: mpsc::UnboundedReceiver<u64>,
    send: impl Fn(Frame) + Sync,
    casting: Casting,
) {
    let mut changed = b.watch();
    let mut seq = 0u64;
    loop {
        let Some(on) = current(&b).await else {
            if changed.changed().await.is_err() {
                return;
            }
            continue;
        };
        let mut events = on.cdp.events();
        *held(&casting) = Some((on.cdp.clone(), on.page.session.clone()));
        let started = on
            .cdp
            .call(
                Some(&on.page.session),
                "Page.startScreencast",
                json!({"format": "jpeg", "quality": 70, "maxWidth": size.0, "maxHeight": size.1, "everyNthFrame": 1}),
                LIMIT,
            )
            .await;
        if started.is_ok() {
            casting_one(&b, &on, &mut events, &mut changed, &mut drawn, &mut seq, &send).await;
            on.cdp.tell(Some(&on.page.session), "Page.stopScreencast", json!({}));
        }
        held(&casting).take();
        if started.is_err() && changed.changed().await.is_err() {
            return;
        }
    }
}

/// Frames of one page, until it is no longer the current one (or the browser closes).
async fn casting_one(
    b: &Browsers,
    on: &On,
    events: &mut tokio::sync::broadcast::Receiver<Arc<Event>>,
    changed: &mut watch::Receiver<u64>,
    drawn: &mut mpsc::UnboundedReceiver<u64>,
    seq: &mut u64,
    send: &impl Fn(Frame),
) {
    // The frames sent and not yet drawn: their numbers, and the browser's ids for them.
    let mut waiting: VecDeque<(u64, i64)> = VecDeque::new();
    let mut last_ack = Instant::now() - LEAST_GAP;
    loop {
        tokio::select! {
            c = changed.changed() => {
                let now = b.now();
                if c.is_err() || !now.running || now.current != Some(on.n) {
                    return;
                }
            }
            d = drawn.recv() => {
                let Some(d) = d else { return };
                let mut ack = None;
                while waiting.front().is_some_and(|(s, _)| *s <= d) {
                    ack = waiting.pop_front();
                }
                let Some((_, id)) = ack else { continue };
                let wait = LEAST_GAP.saturating_sub(last_ack.elapsed());
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                last_ack = Instant::now();
                on.cdp.tell(Some(&on.page.session), "Page.screencastFrameAck", json!({"sessionId": id}));
            }
            e = events.recv() => match e {
                Ok(e) if e.method == "Page.screencastFrame" && e.session.as_deref() == Some(&on.page.session) => {
                    *seq += 1;
                    let p = &e.params;
                    let m = &p["metadata"];
                    waiting.push_back((*seq, p["sessionId"].as_i64().unwrap_or(0)));
                    send(Frame {
                        seq: *seq,
                        page: on.n,
                        url: on.page.url(),
                        data: p["data"].as_str().unwrap_or("").to_string(),
                        width: m["deviceWidth"].as_f64().unwrap_or(0.0),
                        height: m["deviceHeight"].as_f64().unwrap_or(0.0),
                    });
                }
                // Another document (the page's renderer may be another: back from the cache, a crash): the cast is
                // begun again there. Kept for the page back from the back-forward cache: drives of a cross-site Back
                // without it showed the right page on both renderers once each picture had a key of its own, but in
                // none did the page come from that cache, so the freeze first seen there was not seen again either
                // way. It costs one stop and start of the cast for each document.
                Ok(e) if e.session.as_deref() == Some(&on.page.session)
                    && (e.method == "Page.frameNavigated" && e.params["frame"]["parentId"].is_null()
                        || e.method == "Inspector.targetCrashed") => return,
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            },
        }
    }
}

/// The modifiers' bits as the protocol has them, from their names.
fn modifiers(v: &Value) -> u64 {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|m| match m {
            "alt" => 1,
            "ctrl" | "control" => 2,
            "meta" => 4,
            "shift" => 8,
            _ => 0,
        })
        .sum()
}

/// What the person did in the view, sent to the current page (none open: nothing):
/// - `{kind: "mouse", event: "down" | "up" | "move", x, y, button?, clicks?, modifiers?}`, in the page's CSS pixels;
/// - `{kind: "wheel", x, y, dx, dy}`;
/// - `{kind: "key", event: "down" | "up", key, modifiers?}`, `key` as `browser_press` names it (`Enter`, `a`);
/// - `{kind: "text", text}`: typed as it is.
pub async fn person_input(b: &Browsers, m: &Value) {
    let Some(on) = current(b).await else { return };
    let s = Some(on.page.session.as_str());
    let (x, y) = (m["x"].as_f64().unwrap_or(0.0), m["y"].as_f64().unwrap_or(0.0));
    let bits = modifiers(&m["modifiers"]);
    match m["kind"].as_str().unwrap_or("") {
        "mouse" => {
            let button = m["button"].as_str().unwrap_or("left");
            let clicks = m["clicks"].as_u64().unwrap_or(1);
            let (kind, button, clicks) = match m["event"].as_str().unwrap_or("") {
                "down" => ("mousePressed", button, clicks),
                "up" => ("mouseReleased", button, clicks),
                // With the button held, as a drag or a selection is.
                _ => ("mouseMoved", m["button"].as_str().unwrap_or("none"), 0),
            };
            let mut e = super::tools::mouse(kind, x, y, button, clicks);
            e["modifiers"] = json!(bits);
            on.cdp.tell(s, "Input.dispatchMouseEvent", e);
        }
        "wheel" => on.cdp.tell(
            s,
            "Input.dispatchMouseEvent",
            json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": m["dx"].as_f64().unwrap_or(0.0),
                   "deltaY": m["dy"].as_f64().unwrap_or(0.0), "modifiers": bits}),
        ),
        "key" => {
            let Some(e) = super::tools::key_event(m["key"].as_str().unwrap_or(""), bits, m["event"] != "up") else {
                return;
            };
            on.cdp.tell(s, "Input.dispatchKeyEvent", e);
        }
        "text" => {
            if let Some(t) = m["text"].as_str().filter(|t| !t.is_empty()) {
                on.cdp.tell(s, "Input.insertText", json!({"text": t}));
            }
        }
        _ => {}
    }
}

/// The person goes somewhere in the view: an address (the browser started, and a page opened, when none is), or
/// `back`, `forward`, `reload`. What went wrong, when something did.
pub async fn person_go(b: &Browsers, url: Option<&str>, action: Option<&str>) -> Result<(), String> {
    if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) {
        let (live, page) = b.page(true).await?;
        let url = super::tools::with_scheme(url);
        let r = live.call(&page, "Page.navigate", json!({"url": url})).await?;
        return match r["errorText"].as_str().filter(|e| !e.is_empty()) {
            Some(e) => Err(format!("{url} did not load: {e}.")),
            None => Ok(()),
        };
    }
    let (live, page) = b.page(false).await?;
    match action.unwrap_or("") {
        "reload" => live.call(&page, "Page.reload", json!({})).await.map(|_| ()),
        a @ ("back" | "forward") => {
            let h = live.call(&page, "Page.getNavigationHistory", json!({})).await?;
            let at = h["currentIndex"].as_i64().unwrap_or(0) + if a == "back" { -1 } else { 1 };
            let entry = usize::try_from(at).ok().and_then(|i| h["entries"].get(i)).filter(|e| !e.is_null());
            match entry {
                Some(e) => {
                    live.call(&page, "Page.navigateToHistoryEntry", json!({"entryId": e["id"]})).await.map(|_| ())
                }
                None => Ok(()),
            }
        }
        other => Err(format!("{other} is not a way to go: back, forward or reload.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fake::Fake;

    async fn opened() -> (Fake, Arc<Browsers>) {
        let fake = Fake::start().await;
        let b = Arc::new(Browsers::at(&fake.url()));
        person_go(&b, Some("http://localhost:3000/"), None).await.expect("go");
        // Its navigation's events read before a cast begins (one read after would begin the cast again).
        settled(&fake, &b).await;
        (fake, b)
    }

    /// The events taken in so far (a call answered after them is answered after they were read).
    async fn settled(fake: &Fake, b: &Browsers) {
        fake.answer("Echo.sync", json!({}));
        b.running().await.expect("live").cdp.call(None, "Echo.sync", json!({}), LIMIT).await.expect("sync");
    }

    #[tokio::test]
    async fn a_frame_comes_only_once_the_one_before_was_drawn() {
        let (fake, b) = opened().await;
        let (tx, mut frames) = mpsc::unbounded_channel();
        let cast = Cast::start(b.clone(), 4000, 300, move |f| {
            let _ = tx.send(f);
        });
        let first = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("one");
        assert_eq!((first.seq, first.page, first.width, first.height), (1, 1, 800.0, 600.0));
        assert_eq!(first.url, "http://localhost:3000/");
        let start = &fake.of("Page.startScreencast")[0];
        assert_eq!((start["maxWidth"].as_u64(), start["maxHeight"].as_u64()), (Some(MOST_SIDE as u64), Some(300)));
        // Not drawn: no next frame, however long.
        settled(&fake, &b).await;
        assert!(tokio::time::timeout(Duration::from_millis(300), frames.recv()).await.is_err());
        assert!(fake.of("Page.screencastFrameAck").is_empty());
        // Taken before the first is drawn: its acknowledgement is after this, and the next frame's no sooner than the
        // least gap after that (measured from a later moment, a slow machine would pass less than the gap between).
        let before = Instant::now();
        cast.drawn(1);
        let second = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("two");
        assert_eq!(second.seq, 2);
        assert_eq!(fake.of("Page.screencastFrameAck")[0]["sessionId"], 1);
        // Drawn again at once: acknowledged no sooner than the least gap after the one before.
        cast.drawn(2);
        tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("three");
        assert!(before.elapsed() >= LEAST_GAP, "{:?}", before.elapsed());
        drop(cast);
    }

    #[tokio::test]
    async fn a_cast_in_place_of_another_stops_the_one_before_at_the_browser() {
        let (fake, b) = opened().await;
        let (tx, mut frames) = mpsc::unbounded_channel();
        let first = Cast::start(b.clone(), 800, 600, move |f| {
            let _ = tx.send(f);
        });
        tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("one");
        // Not drawn, and dropped: the browser is told to stop it before the next begins.
        drop(first);
        let (tx, mut frames) = mpsc::unbounded_channel();
        let _second = Cast::start(b.clone(), 640, 480, move |f| {
            let _ = tx.send(f);
        });
        tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("two");
        let casts: Vec<String> =
            fake.calls().into_iter().map(|c| c.method).filter(|m| m.contains("Screencast")).collect();
        assert_eq!(casts, ["Page.startScreencast", "Page.stopScreencast", "Page.startScreencast"]);
    }

    #[tokio::test]
    async fn the_cast_follows_the_current_page_and_holds_no_browser_open() {
        let (fake, b) = opened().await;
        let (tx, mut frames) = mpsc::unbounded_channel();
        let _cast = Cast::start(b.clone(), 800, 600, move |f| {
            let _ = tx.send(f);
        });
        let first = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("one");
        assert_eq!(first.page, 1);
        b.new_page("http://localhost:4000/").await.expect("new page");
        let next = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("two");
        assert_eq!(next.page, 2);
        settled(&fake, &b).await;
        assert!(fake.calls().iter().any(|c| c.method == "Page.stopScreencast"), "the first page's cast stopped");
        // The page goes to another document: the cast is begun again there.
        let starts = fake.of("Page.startScreencast").len();
        person_go(&b, Some("http://localhost:4001/"), None).await.expect("go");
        let after = tokio::time::timeout(Duration::from_secs(5), frames.recv()).await.expect("frame").expect("three");
        assert_eq!(after.page, 2);
        assert_eq!(fake.of("Page.startScreencast").len(), starts + 1);
        // The browser closed: the cast does not keep it.
        b.shut().await;
        assert!(!b.now().running);
        assert!(b.running().await.is_none());
    }

    #[tokio::test]
    async fn what_the_person_does_reaches_the_page_as_the_protocol_has_it() {
        let (fake, b) = opened().await;
        person_input(&b, &json!({"kind": "mouse", "event": "down", "x": 12.5, "y": 40, "clicks": 1})).await;
        person_input(&b, &json!({"kind": "mouse", "event": "up", "x": 12.5, "y": 40, "clicks": 1})).await;
        person_input(&b, &json!({"kind": "wheel", "x": 1, "y": 2, "dx": 0, "dy": 120})).await;
        // A move with the button held drags; without, it hovers.
        person_input(&b, &json!({"kind": "mouse", "event": "move", "x": 30, "y": 40, "button": "left"})).await;
        person_input(&b, &json!({"kind": "mouse", "event": "move", "x": 31, "y": 40})).await;
        person_input(&b, &json!({"kind": "key", "event": "down", "key": "a", "modifiers": ["shift"]})).await;
        person_input(&b, &json!({"kind": "key", "event": "up", "key": "a"})).await;
        person_input(&b, &json!({"kind": "text", "text": "héllo"})).await;
        settled(&fake, &b).await;
        let mouse = fake.of("Input.dispatchMouseEvent");
        assert_eq!(
            (mouse[0]["type"].as_str(), mouse[0]["x"].as_f64(), mouse[0]["buttons"].as_u64()),
            (Some("mousePressed"), Some(12.5), Some(1))
        );
        assert_eq!(mouse[1]["type"], "mouseReleased");
        assert_eq!((mouse[2]["type"].as_str(), mouse[2]["deltaY"].as_f64()), (Some("mouseWheel"), Some(120.0)));
        let moves: Vec<(&str, u64)> = mouse[3..5]
            .iter()
            .map(|m| (m["button"].as_str().unwrap_or(""), m["buttons"].as_u64().unwrap_or(9)))
            .collect();
        assert_eq!(moves, [("left", 1), ("none", 0)]);
        let keys = fake.of("Input.dispatchKeyEvent");
        assert_eq!(
            (keys[0]["type"].as_str(), keys[0]["text"].as_str(), keys[0]["modifiers"].as_u64()),
            (Some("keyDown"), Some("A"), Some(8))
        );
        assert_eq!(keys[1]["type"], "keyUp");
        assert_eq!(fake.of("Input.insertText")[0]["text"], "héllo");
        // The page's own session carries them.
        let session = fake.session_at("http://localhost:3000/");
        assert!(fake.calls().iter().filter(|c| c.method.starts_with("Input.")).all(|c| c.session == session));
        person_go(&b, None, Some("back")).await.expect("back");
        assert_eq!(fake.of("Page.navigateToHistoryEntry")[0]["entryId"], 0);
        assert!(person_go(&b, None, Some("sideways")).await.is_err());
    }

    #[tokio::test]
    async fn nothing_is_sent_when_no_page_is_open() {
        let fake = Fake::start().await;
        let b = Arc::new(Browsers::at(&fake.url()));
        person_input(&b, &json!({"kind": "text", "text": "x"})).await;
        assert!(person_go(&b, None, Some("reload")).await.is_err());
        assert!(fake.calls().is_empty());
    }
}
