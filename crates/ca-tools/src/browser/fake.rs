//! A fake browser for the tests: a DevTools WebSocket on a port of its own that answers as Chrome does for the
//! methods the tools call (pages and their sessions, navigation and its events, the accessibility tree, a picture,
//! a trace as a stream), logs every call (a test may wait for the ones it expects), and lets a test hold an answer
//! back, add an answer of its own, or send an event. `Echo.*` answers its parameters; `Fail.*` fails.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;

/// A one-pixel PNG.
pub const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d,
    0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

/// A call the fake was sent.
#[derive(Debug, Clone)]
pub struct Called {
    pub method: String,
    pub params: Value,
    pub session: Option<String>,
}

#[derive(Default)]
struct State {
    calls: Vec<Called>,
    /// How many calls came: told each time one does.
    counted: watch::Sender<usize>,
    held: HashSet<String>,
    waiting: Vec<(u64, Option<String>, String, Value)>,
    answers: HashMap<String, Value>,
    /// Methods that fail, whatever they are asked.
    refused: HashSet<String>,
    clients: Vec<mpsc::UnboundedSender<Message>>,
    next: u64,
    /// The pages: target id, session id, url, title, and history (urls) with the place in it.
    pages: Vec<FakePage>,
}

#[derive(Clone, Debug)]
struct FakePage {
    target: String,
    session: Option<String>,
    url: String,
    history: Vec<String>,
    at: usize,
}

/// The fake browser. Dropped, it stops answering.
#[derive(Clone)]
pub struct Fake {
    port: u16,
    state: Arc<Mutex<State>>,
}

fn held(s: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

impl Fake {
    pub async fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let state: Arc<Mutex<State>> = Arc::default();
        {
            let mut s = held(&state);
            s.pages.push(FakePage {
                target: "T0".into(),
                session: None,
                url: "about:blank".into(),
                history: vec!["about:blank".into()],
                at: 0,
            });
        }
        let st = state.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let st = st.clone();
                tokio::spawn(async move {
                    let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else { return };
                    let (mut sink, mut stream) = ws.split();
                    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
                    held(&st).clients.push(tx.clone());
                    tokio::spawn(async move {
                        while let Some(m) = rx.recv().await {
                            let close = matches!(m, Message::Close(_));
                            if sink.send(m).await.is_err() || close {
                                break;
                            }
                        }
                        let _ = sink.close().await;
                    });
                    while let Some(Ok(m)) = stream.next().await {
                        let Ok(text) = m.to_text() else { continue };
                        let Ok(v) = serde_json::from_str::<Value>(text) else { continue };
                        let sends = answer(&st, &v);
                        for s in sends {
                            let _ = tx.send(Message::text(s.to_string()));
                        }
                    }
                });
            }
        });
        Fake { port, state }
    }

    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/devtools/browser/fake", self.port)
    }

    /// Answers to this method wait until [`Fake::release`].
    pub fn hold(&self, method: &str) {
        held(&self.state).held.insert(method.to_string());
    }

    /// Its answers held back are given: the one [`Fake::answer`] set for it, else its parameters.
    pub fn release(&self, method: &str) {
        let (waiting, clients, set) = {
            let mut s = held(&self.state);
            s.held.remove(method);
            let (now, later): (Vec<_>, Vec<_>) = s.waiting.drain(..).partition(|(_, _, m, _)| m == method);
            s.waiting = later;
            (now, s.clients.clone(), s.answers.get(method).cloned())
        };
        for (id, session, m, params) in waiting {
            let result = set.clone().unwrap_or_else(|| json!({"echo": params, "method": m}));
            let mut a = json!({"id": id, "result": result});
            if let Some(s) = session {
                a["sessionId"] = json!(s);
            }
            for c in &clients {
                let _ = c.send(Message::text(a.to_string()));
            }
        }
    }

    /// Its answers held back are given as they would have been, with the events they bring.
    pub fn pass(&self, method: &str) {
        let (sends, clients) = {
            let mut s = held(&self.state);
            s.held.remove(method);
            let (now, later): (Vec<_>, Vec<_>) = s.waiting.drain(..).partition(|(_, _, m, _)| m == method);
            s.waiting = later;
            let sends: Vec<Value> =
                now.into_iter().flat_map(|(id, session, m, params)| respond(&mut s, id, m, params, session)).collect();
            (sends, s.clients.clone())
        };
        for a in sends {
            for c in &clients {
                let _ = c.send(Message::text(a.to_string()));
            }
        }
    }

    /// This method fails from now on.
    pub fn refuse(&self, method: &str) {
        held(&self.state).refused.insert(method.to_string());
    }

    /// This method answers with this result from now on.
    pub fn answer(&self, method: &str, result: Value) {
        held(&self.state).answers.insert(method.to_string(), result);
    }

    /// Sends a message to every connection.
    pub fn event(&self, v: Value) {
        for c in held(&self.state).clients.iter() {
            let _ = c.send(Message::text(v.to_string()));
        }
    }

    /// A page another opened (`window.open`) at this address, already loaded when it is told of: its target.
    pub fn opened(&self, opener: &str, url: &str) -> String {
        let target = {
            let mut s = held(&self.state);
            s.next += 1;
            let target = format!("T{}", s.next);
            s.pages.push(FakePage {
                target: target.clone(),
                session: None,
                url: url.to_string(),
                history: vec![url.to_string()],
                at: 0,
            });
            target
        };
        self.event(json!({"method": "Target.targetCreated", "params": {"targetInfo": {"targetId": target,
                          "type": "page", "url": url, "openerId": opener}}}));
        target
    }

    /// The connections closed.
    pub fn close(&self) {
        for c in held(&self.state).clients.drain(..) {
            let _ = c.send(Message::Close(None));
        }
    }

    /// Every call so far.
    pub fn calls(&self) -> Vec<Called> {
        held(&self.state).calls.clone()
    }

    /// The calls so far once they are as a test expects (a call sent without an answer, as the person's input is,
    /// is seen when it comes).
    pub async fn until(&self, expected: impl Fn(&[Called]) -> bool) -> Vec<Called> {
        let mut counted = held(&self.state).counted.subscribe();
        loop {
            {
                let s = held(&self.state);
                if expected(&s.calls) {
                    return s.calls.clone();
                }
            }
            counted.changed().await.expect("the fake runs");
        }
    }

    /// The calls of this method.
    pub fn of(&self, method: &str) -> Vec<Value> {
        self.calls().into_iter().filter(|c| c.method == method).map(|c| c.params).collect()
    }

    /// The session of the page at this url.
    pub fn session_at(&self, url: &str) -> Option<String> {
        held(&self.state).pages.iter().find(|p| p.url == url).and_then(|p| p.session.clone())
    }
}

/// What the fake says to a message: its answer, then the events it brings.
fn answer(st: &Mutex<State>, v: &Value) -> Vec<Value> {
    let id = v["id"].as_u64().unwrap_or(0);
    let method = v["method"].as_str().unwrap_or("").to_string();
    let params = v["params"].clone();
    let session = v["sessionId"].as_str().map(str::to_string);
    let mut s = held(st);
    s.calls.push(Called { method: method.clone(), params: params.clone(), session: session.clone() });
    s.counted.send_replace(s.calls.len());
    if s.held.contains(&method) {
        s.waiting.push((id, session, method, params));
        return vec![];
    }
    respond(&mut s, id, method, params, session)
}

/// The fake's answer to a call, then the events it brings.
fn respond(s: &mut State, id: u64, method: String, params: Value, session: Option<String>) -> Vec<Value> {
    let mut events: Vec<Value> = vec![];
    let ev = |m: &str, p: Value, sess: &Option<String>| {
        let mut e = json!({"method": m, "params": p});
        if let Some(x) = sess {
            e["sessionId"] = json!(x);
        }
        e
    };
    let page_of = |s: &State, sess: &Option<String>| s.pages.iter().position(|p| p.session == *sess);
    let result: Result<Value, String> = if s.refused.contains(&method) {
        Err(format!("{method} is not taken"))
    } else if let Some(a) = s.answers.get(&method) {
        Ok(a.clone())
    } else if method.starts_with("Echo.") {
        Ok(json!({"echo": params}))
    } else if method.starts_with("Fail.") {
        Err(format!("{method} failed"))
    } else {
        match method.as_str() {
            "Target.getTargets" => Ok(json!({"targetInfos": s.pages.iter().map(|p| json!({
                "targetId": p.target, "type": "page", "url": p.url, "title": "", "attached": p.session.is_some()
            })).collect::<Vec<_>>()})),
            "Target.createTarget" => {
                s.next += 1;
                let target = format!("T{}", s.next);
                let url = params["url"].as_str().unwrap_or("about:blank").to_string();
                s.pages.push(FakePage {
                    target: target.clone(),
                    session: None,
                    url: url.clone(),
                    history: vec![url],
                    at: 0,
                });
                Ok(json!({"targetId": target}))
            }
            "Target.attachToTarget" => {
                s.next += 1;
                let session = format!("S{}", s.next);
                let t = params["targetId"].as_str().unwrap_or("");
                match s.pages.iter_mut().find(|p| p.target == t) {
                    Some(p) => {
                        p.session = Some(session.clone());
                        Ok(json!({"sessionId": session}))
                    }
                    None => Err("No target with given id found".into()),
                }
            }
            "Target.closeTarget" => {
                let t = params["targetId"].as_str().unwrap_or("").to_string();
                s.pages.retain(|p| p.target != t);
                events.push(ev("Target.targetDestroyed", json!({"targetId": t}), &None));
                Ok(json!({"success": true}))
            }
            "Page.navigate" | "Page.reload" | "Page.navigateToHistoryEntry" => match page_of(s, &session) {
                Some(i) => {
                    let p = &mut s.pages[i];
                    match method.as_str() {
                        "Page.navigate" => {
                            let url = params["url"].as_str().unwrap_or("").to_string();
                            p.history.truncate(p.at + 1);
                            p.history.push(url);
                            p.at = p.history.len() - 1;
                        }
                        "Page.navigateToHistoryEntry" => {
                            p.at = params["entryId"].as_u64().unwrap_or(0) as usize;
                        }
                        _ => {}
                    }
                    p.url = p.history[p.at].clone();
                    let url = p.url.clone();
                    if url.contains("refused") {
                        Ok(json!({"frameId": "F", "errorText": "net::ERR_CONNECTION_REFUSED"}))
                    } else {
                        let target = p.target.clone();
                        events.push(ev("Page.frameNavigated", json!({"frame": {"id": "F", "url": url}}), &session));
                        events.push(ev(
                            "Network.requestWillBeSent",
                            json!({"requestId": format!("R{}", s.calls.len()), "type": "Document",
                                   "request": {"method": "GET", "url": url, "headers": {}}}),
                            &session,
                        ));
                        events.push(ev(
                            "Network.responseReceived",
                            json!({"requestId": format!("R{}", s.calls.len()), "type": "Document",
                                   "response": {"status": 200, "statusText": "OK", "mimeType": "text/html", "headers": {}}}),
                            &session,
                        ));
                        events.push(ev(
                            "Network.loadingFinished",
                            json!({"requestId": format!("R{}", s.calls.len()), "encodedDataLength": 1234.0}),
                            &session,
                        ));
                        events.push(ev(
                            "Target.targetInfoChanged",
                            json!({"targetInfo": {"targetId": target, "type": "page", "url": url, "title": "Fake page"}}),
                            &None,
                        ));
                        events.push(ev("Page.loadEventFired", json!({"timestamp": 1.0}), &session));
                        Ok(json!({"frameId": "F", "loaderId": "L"}))
                    }
                }
                None => Err("no page".into()),
            },
            "Page.getFrameTree" => match page_of(s, &session) {
                Some(i) => Ok(json!({"frameTree": {"frame": {"id": "F", "url": s.pages[i].url}, "childFrames": []}})),
                None => Err("no page".into()),
            },
            "Page.getNavigationHistory" => match page_of(s, &session) {
                Some(i) => {
                    let p = &s.pages[i];
                    Ok(json!({"currentIndex": p.at, "entries": p.history.iter().enumerate()
                        .map(|(i, u)| json!({"id": i, "url": u, "title": ""})).collect::<Vec<_>>()}))
                }
                None => Err("no page".into()),
            },
            "Page.captureScreenshot" => Ok(json!({"data": base64::engine::general_purpose::STANDARD.encode(PNG)})),
            "Page.getLayoutMetrics" => Ok(json!({"cssContentSize": {"x": 0, "y": 0, "width": 800, "height": 2000},
                "cssLayoutViewport": {"clientWidth": 800, "clientHeight": 600}})),
            "Accessibility.getFullAXTree" => Ok(json!({"nodes": [
                {"nodeId": "1", "ignored": false, "role": {"value": "RootWebArea"}, "name": {"value": "Fake page"},
                 "childIds": ["2"], "backendDOMNodeId": 1},
                {"nodeId": "2", "ignored": true, "role": {"value": "generic"}, "childIds": ["3", "4", "5"], "parentId": "1",
                 "backendDOMNodeId": 2},
                {"nodeId": "3", "ignored": false, "role": {"value": "heading"}, "name": {"value": "Welcome"},
                 "properties": [{"name": "level", "value": {"value": 1}}], "childIds": ["6"], "parentId": "2",
                 "backendDOMNodeId": 3},
                {"nodeId": "4", "ignored": false, "role": {"value": "textbox"}, "name": {"value": "Email"},
                 "value": {"value": ""}, "properties": [{"name": "focusable", "value": {"value": true}}],
                 "childIds": [], "parentId": "2", "backendDOMNodeId": 4},
                {"nodeId": "5", "ignored": false, "role": {"value": "button"}, "name": {"value": "Sign up"},
                 "childIds": ["7"], "parentId": "2", "backendDOMNodeId": 5},
                {"nodeId": "6", "ignored": false, "role": {"value": "StaticText"}, "name": {"value": "Welcome"},
                 "childIds": [], "parentId": "3", "backendDOMNodeId": 6},
                {"nodeId": "7", "ignored": false, "role": {"value": "StaticText"}, "name": {"value": "Sign up"},
                 "childIds": [], "parentId": "5", "backendDOMNodeId": 7}
            ]})),
            "DOM.getContentQuads" => Ok(json!({"quads": [[10, 20, 50, 20, 50, 40, 10, 40]]})),
            "DOM.getBoxModel" => {
                Ok(json!({"model": {"content": [10, 20, 50, 20, 50, 40, 10, 40], "width": 40, "height": 20}}))
            }
            "DOM.resolveNode" => {
                Ok(json!({"object": {"type": "object", "objectId": format!("O{}", params["backendNodeId"])}}))
            }
            "Runtime.evaluate" => {
                let e = params["expression"].as_str().unwrap_or("");
                if e.contains("throw") {
                    Ok(json!({"result": {"type": "object"}, "exceptionDetails": {"text": "Uncaught",
                        "exception": {"description": "Error: boom"}}}))
                } else {
                    Ok(json!({"result": {"type": "number", "value": 42}}))
                }
            }
            "Runtime.callFunctionOn" => Ok(json!({"result": {"type": "string", "value": "ok"}})),
            "Page.startScreencast" | "Page.screencastFrameAck" => {
                let n = s
                    .calls
                    .iter()
                    .filter(|c| c.method == "Page.startScreencast" || c.method == "Page.screencastFrameAck")
                    .count();
                let url = page_of(s, &session).map(|i| s.pages[i].url.clone()).unwrap_or_default();
                events.push(ev(
                    "Page.screencastFrame",
                    json!({"data": base64::engine::general_purpose::STANDARD.encode(PNG), "sessionId": n,
                           "metadata": {"offsetTop": 10.0, "pageScaleFactor": 1.0, "deviceWidth": 800.0,
                                        "deviceHeight": 600.0, "scrollOffsetX": 0.0, "scrollOffsetY": 0.0, "url": url}}),
                    &session,
                ));
                Ok(json!({}))
            }
            "Network.getResponseBody" => Ok(json!({"body": "{\"ok\":true}", "base64Encoded": false})),
            "Tracing.end" => {
                events.push(ev(
                    "Tracing.tracingComplete",
                    json!({"stream": "H1", "dataLossOccurred": false}),
                    &session,
                ));
                Ok(json!({}))
            }
            "IO.read" => {
                let n = s.calls.iter().filter(|c| c.method == "IO.read").count();
                Ok(if n == 1 {
                    json!({"data": crate::browser::trace::TRACE, "eof": false})
                } else {
                    json!({"data": "", "eof": true})
                })
            }
            _ => Ok(json!({})),
        }
    };
    let mut out = vec![match result {
        Ok(r) => json!({"id": id, "result": r}),
        Err(e) => json!({"id": id, "error": {"code": -32000, "message": e}}),
    }];
    if let Some(x) = &session {
        out[0]["sessionId"] = json!(x);
    }
    out.extend(events);
    out
}
