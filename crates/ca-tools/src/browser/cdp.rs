//! The Chrome DevTools Protocol, over the pipe Chrome is started with (`--remote-debugging-pipe`) or a WebSocket (its
//! port, and the tests' fake browser): each request has an id and its answer is matched to it, events
//! go to whoever listens ([`Cdp::events`]), and every call has a deadline of its own. One connection reaches the
//! whole browser; a page's commands carry the session id its target was attached with (flattened sessions). One
//! listener is given every event, none missed ([`Cdp::feed`]): what is known of the pages.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// The most bytes one message may be: a full page's screenshot or a large response body comes as one.
const MOST_MESSAGE: usize = 256 << 20;

/// How many events wait for a slow listener before it is told it missed some.
const EVENTS_KEPT: usize = 4096;

/// An event the browser sent: its method, its parameters, and the session it came from (none: the browser's own).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub method: String,
    pub params: Value,
    pub session: Option<String>,
    /// Its number: the browser's events are counted from 1 as they come.
    pub seq: u64,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// The events counted so far, and the listener given each of them.
#[derive(Default)]
struct Fed {
    seq: u64,
    to: Option<mpsc::UnboundedSender<Arc<Event>>>,
}

type Feed = Arc<Mutex<Fed>>;

/// A connection to a browser's DevTools endpoint. Dropped, the connection is closed.
pub struct Cdp {
    out: mpsc::UnboundedSender<Message>,
    waiting: Waiting,
    next: AtomicU64,
    events: broadcast::Sender<Arc<Event>>,
    feed: Feed,
    closed: Arc<AtomicBool>,
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Cdp {
    /// Connects to a `ws://` DevTools address.
    pub async fn connect(url: &str, limit: Duration) -> Result<Cdp, String> {
        let config = WebSocketConfig::default().max_message_size(Some(MOST_MESSAGE)).max_frame_size(Some(MOST_MESSAGE));
        let connecting = tokio_tungstenite::connect_async_with_config(url, Some(config), true);
        let (ws, _) = tokio::time::timeout(limit, connecting)
            .await
            .map_err(|_| format!("the browser did not answer at {url} within {}s", limit.as_secs()))?
            .map_err(|e| format!("could not connect to the browser at {url}: {e}"))?;
        let (mut sink, mut stream) = ws.split();
        let (out, mut outgoing) = mpsc::unbounded_channel::<Message>();
        let waiting: Waiting = Arc::default();
        let (events, _) = broadcast::channel(EVENTS_KEPT);
        let feed = Feed::default();
        let closed = Arc::new(AtomicBool::new(false));
        tokio::spawn(async move {
            while let Some(m) = outgoing.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        {
            let (waiting, events, feed, closed) = (waiting.clone(), events.clone(), feed.clone(), closed.clone());
            tokio::spawn(async move {
                while let Some(m) = stream.next().await {
                    let text = match m {
                        Ok(Message::Text(t)) => t.to_string(),
                        Ok(Message::Binary(b)) => String::from_utf8_lossy(&b).into_owned(),
                        Ok(Message::Close(_)) | Err(_) => break,
                        Ok(_) => continue,
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    take(v, &waiting, &events, &feed);
                }
                ended(&waiting, &closed);
            });
        }
        Ok(Cdp { out, waiting, next: AtomicU64::new(1), events, feed, closed })
    }

    /// Speaks over the pipe a browser started with `--remote-debugging-pipe` reads (`to`) and writes (`from`): each
    /// message a JSON text ended by a NUL. A thread of its own reads it and another writes it, as they block.
    pub fn over_pipe(from: std::io::PipeReader, to: std::io::PipeWriter) -> Cdp {
        let (out, mut outgoing) = mpsc::unbounded_channel::<Message>();
        let waiting: Waiting = Arc::default();
        let (events, _) = broadcast::channel(EVENTS_KEPT);
        let feed = Feed::default();
        let closed = Arc::new(AtomicBool::new(false));
        let _ = std::thread::Builder::new().name("browser-pipe-out".into()).spawn(move || {
            use std::io::Write;
            let mut to = std::io::BufWriter::new(to);
            while let Some(m) = outgoing.blocking_recv() {
                let Message::Text(t) = m else { continue };
                let sent = to.write_all(t.as_bytes()).and_then(|_| to.write_all(b"\0")).and_then(|_| to.flush());
                if sent.is_err() {
                    break;
                }
            }
        });
        {
            let (waiting, events, feed, closed) = (waiting.clone(), events.clone(), feed.clone(), closed.clone());
            let _ = std::thread::Builder::new().name("browser-pipe-in".into()).spawn(move || {
                use std::io::{BufRead, Read};
                let mut from = std::io::BufReader::with_capacity(1 << 16, from);
                let mut message = Vec::new();
                loop {
                    message.clear();
                    // A message past the most one may be is not kept whole: the rest of it up to its NUL is passed.
                    let read = (&mut from).take(MOST_MESSAGE as u64).read_until(0, &mut message);
                    match read {
                        Ok(0) | Err(_) => break,
                        Ok(_) if message.last() != Some(&0) => {
                            if from.skip_until(0).map_or(true, |n| n == 0) {
                                break;
                            }
                        }
                        Ok(_) => {
                            message.pop();
                            if let Ok(v) = serde_json::from_slice::<Value>(&message) {
                                take(v, &waiting, &events, &feed);
                            }
                        }
                    }
                }
                ended(&waiting, &closed);
            });
        }
        Cdp { out, waiting, next: AtomicU64::new(1), events, feed, closed }
    }

    /// Calls a method and waits at most `limit` for its answer. `session`: a page's (none: the browser's own).
    pub async fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut m = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            m["sessionId"] = json!(s);
        }
        let (tx, rx) = oneshot::channel();
        {
            // Under the lock [`ended`] fails the waiting calls under: a call is failed there, or sees the close.
            let mut waiting = held(&self.waiting);
            if self.is_closed() {
                return Err("the browser closed".into());
            }
            waiting.insert(id, tx);
        }
        if self.out.send(Message::text(m.to_string())).is_err() {
            held(&self.waiting).remove(&id);
            return Err("the browser closed".into());
        }
        match tokio::time::timeout(limit, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("the browser closed".into()),
            Err(_) => {
                held(&self.waiting).remove(&id);
                Err(format!("{method} had no answer within {}s", limit.as_secs_f32()))
            }
        }
    }

    /// Sends a method without waiting for its answer (an acknowledgement, a key the person pressed).
    pub fn tell(&self, session: Option<&str>, method: &str, params: Value) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut m = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            m["sessionId"] = json!(s);
        }
        let _ = self.out.send(Message::text(m.to_string()));
    }

    /// The events from now on, for a listener that may fall behind and be told it missed some.
    pub fn events(&self) -> broadcast::Receiver<Arc<Event>> {
        self.events.subscribe()
    }

    /// Every event from now on, none missed however far behind it is read (in place of the one given before), and
    /// the number of the last one before them.
    pub fn feed(&self) -> (mpsc::UnboundedReceiver<Arc<Event>>, u64) {
        let (to, from) = mpsc::unbounded_channel();
        let mut f = held(&self.feed);
        f.to = Some(to);
        (from, f.seq)
    }

    /// The number of the last event the browser sent: every event before an answer that came is counted.
    pub fn sent(&self) -> u64 {
        held(&self.feed).seq
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// How many calls wait for their answers (for the tests).
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        held(&self.waiting).len()
    }
}

/// The connection ended: every call waiting is told, and those after fail at once.
fn ended(waiting: &Waiting, closed: &AtomicBool) {
    let mut waiting = held(waiting);
    closed.store(true, Ordering::SeqCst);
    for (_, w) in waiting.drain() {
        let _ = w.send(Err("the browser closed".into()));
    }
}

/// A message from the browser: an answer to the call of its id, or an event (counted, given to the feed, then to
/// the others).
fn take(v: Value, waiting: &Waiting, events: &broadcast::Sender<Arc<Event>>, feed: &Feed) {
    if let Some(id) = v["id"].as_u64() {
        let Some(w) = held(waiting).remove(&id) else { return };
        let r = match v.get("error") {
            Some(e) => Err(e["message"].as_str().map(str::to_string).unwrap_or_else(|| e.to_string())),
            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = w.send(r);
        return;
    }
    if let Some(method) = v["method"].as_str() {
        let session = v["sessionId"].as_str().map(str::to_string);
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        let e = {
            let mut f = held(feed);
            f.seq += 1;
            let e = Arc::new(Event { method: method.to_string(), params, session, seq: f.seq });
            if let Some(to) = &f.to {
                let _ = to.send(e.clone());
            }
            e
        };
        let _ = events.send(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::fake::Fake;

    #[tokio::test]
    async fn answers_are_matched_by_id_and_events_are_broadcast() {
        let fake = Fake::start().await;
        let cdp = Cdp::connect(&fake.url(), Duration::from_secs(5)).await.expect("connect");
        let mut events = cdp.events();
        // Two calls at once: the fake answers the second first, each gets its own answer.
        fake.hold("Slow.first");
        let (a, b) = tokio::join!(cdp.call(None, "Slow.first", json!({"n": 1}), Duration::from_secs(5)), async {
            let r = cdp.call(None, "Echo.second", json!({"n": 2}), Duration::from_secs(5)).await;
            fake.release("Slow.first");
            r
        });
        assert_eq!(a.expect("a")["echo"]["n"], 1);
        assert_eq!(b.expect("b")["echo"]["n"], 2);
        fake.event(json!({"method": "Page.loadEventFired", "params": {"timestamp": 1}, "sessionId": "S1"}));
        let e = events.recv().await.expect("event");
        assert_eq!((e.method.as_str(), e.session.as_deref()), ("Page.loadEventFired", Some("S1")));
    }

    #[tokio::test]
    async fn the_feed_misses_no_event_and_every_event_before_an_answer_is_counted() {
        let fake = Fake::start().await;
        let cdp = Cdp::connect(&fake.url(), Duration::from_secs(5)).await.expect("connect");
        let mut behind = cdp.events();
        let (mut feed, before) = cdp.feed();
        assert_eq!(before, 0);
        let many = EVENTS_KEPT + 10;
        for i in 0..many {
            fake.event(json!({"method": "Runtime.consoleAPICalled", "params": {"n": i}, "sessionId": "S1"}));
        }
        cdp.call(None, "Echo.after", json!({}), Duration::from_secs(5)).await.expect("answer");
        assert_eq!(cdp.sent(), many as u64);
        for i in 0..many {
            let e = feed.recv().await.expect("event");
            assert_eq!((e.seq, e.params["n"].as_u64()), (i as u64 + 1, Some(i as u64)));
        }
        // A listener that fell behind is told so.
        assert!(matches!(behind.recv().await, Err(broadcast::error::RecvError::Lagged(_))));
    }

    #[tokio::test]
    async fn a_call_past_its_deadline_fails_and_is_forgotten_and_an_error_is_its_message() {
        let fake = Fake::start().await;
        let cdp = Cdp::connect(&fake.url(), Duration::from_secs(5)).await.expect("connect");
        fake.hold("Slow.never");
        let r = cdp.call(None, "Slow.never", json!({}), Duration::from_millis(50)).await;
        assert!(r.is_err_and(|e| e.contains("Slow.never had no answer")));
        assert_eq!(cdp.waiting(), 0);
        let r = cdp.call(None, "Fail.now", json!({}), Duration::from_secs(5)).await;
        assert_eq!(r, Err("Fail.now failed".to_string()));
    }

    #[tokio::test]
    async fn a_call_made_as_the_browser_goes_fails_at_once() {
        // Its pipe ends while the call is made: the call is failed with the others, or sees the close.
        for _ in 0..500 {
            let (from, theirs) = std::io::pipe().expect("pipe");
            let (_read, to) = std::io::pipe().expect("pipe");
            let cdp = Cdp::over_pipe(from, to);
            drop(theirs);
            let call = cdp.call(None, "Browser.getVersion", json!({}), Duration::from_secs(30));
            let r = tokio::time::timeout(Duration::from_secs(30), call).await;
            assert_eq!(r, Ok(Err("the browser closed".to_string())));
        }
    }

    #[tokio::test]
    async fn calls_waiting_when_the_browser_goes_fail_at_once() {
        let fake = Fake::start().await;
        let cdp = Cdp::connect(&fake.url(), Duration::from_secs(5)).await.expect("connect");
        fake.hold("Slow.never");
        let call = cdp.call(None, "Slow.never", json!({}), Duration::from_secs(30));
        let (r, _) = tokio::join!(call, async { fake.close() });
        assert_eq!(r, Err("the browser closed".to_string()));
        assert!(cdp.is_closed());
    }
}
