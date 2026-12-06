//! A page the tools drive: its target and session, the lock its calls take one at a time, and what the browser told
//! of it, kept as it comes (its address and title, its console, its requests, a dialog waiting, the uids of its last
//! snapshot).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

use serde_json::Value;

/// The most console lines and requests a page keeps: the oldest go first.
pub const MOST_KEPT: usize = 1000;
/// The most characters a console line, a request's address or what it sent is kept with (its middle cut out), so
/// what a page keeps is bounded by size too.
pub const MOST_TEXT: usize = 16 * 1024;

fn kept(text: String) -> String {
    if text.len() <= MOST_TEXT { text } else { crate::text::cut_middle(&text, MOST_TEXT) }
}

/// A console line, an error thrown, or what the browser logged.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub n: u64,
    /// log, info, warning, error, debug (what the page called), or the browser's level.
    pub level: String,
    pub text: String,
    /// Where it was said: the script's address and line, when known.
    pub at: String,
    /// The navigation it came in (see [`State::nav`]).
    pub nav: u64,
}

/// A request the page made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Request {
    /// Its number, as the tools say it.
    pub n: u64,
    /// The browser's id for it.
    pub id: String,
    pub method: String,
    pub url: String,
    /// Document, Script, XHR, Fetch, Image...
    pub kind: String,
    pub status: Option<u64>,
    pub status_text: String,
    pub mime: String,
    /// The bytes it took on the wire.
    pub size: Option<u64>,
    pub failed: Option<String>,
    pub done: bool,
    pub nav: u64,
    pub request_headers: Value,
    pub response_headers: Value,
    pub post: Option<String>,
}

/// A node a snapshot named: its id in the page's document, and how the snapshot said it (`button "Sign up"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uid {
    pub node: i64,
    pub label: String,
}

/// A dialog (alert, confirm, prompt, beforeunload) the page waits on.
#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub kind: String,
    pub message: String,
}

/// What is known of a page.
#[derive(Debug, Default)]
pub struct State {
    pub url: String,
    pub title: String,
    /// How many times its main frame went to another document: what a uid, a console line and a request belong to.
    pub nav: u64,
    /// Its load event came since its last navigation.
    pub loaded: bool,
    pub console: VecDeque<Line>,
    pub lines: u64,
    pub requests: VecDeque<Request>,
    pub asked: u64,
    pub dialog: Option<Dialog>,
    /// The last snapshot's uids, to the nodes they name; and the navigation it was taken in.
    pub uids: HashMap<String, Uid>,
    pub uids_nav: u64,
    /// A performance trace records.
    pub tracing: bool,
    /// The files of this machine (`file:` addresses, whole) its document asked for or showed in a frame since they
    /// were last looked at ([`State::files`]): a file page can load a file outside the workspace's folders as a
    /// script or a picture, which the tools that read the page would then hand over.
    files: HashSet<String>,
    /// Why its document is not read: it loaded a file outside the workspace's folders, or more files than are kept
    /// to be looked at.
    pub outside: Option<String>,
    /// What its document loaded before it was attached to was not seen (a page another opened): until it goes to
    /// another document, a page that is not on the web is not read.
    pub unseen: bool,
}

/// What is said of a document that asked for more files than are kept to be looked at.
pub const TOO_MANY_FILES: &str = "The page loaded more files than can be looked at: a page that is not on the web is \
     read only when each file it loaded is known to be inside the folders this workspace allows. Go to it again \
     (browser_navigate) once it loads fewer.";

impl State {
    pub fn said(&mut self, level: &str, text: String, at: String) {
        self.lines += 1;
        let line = Line { n: self.lines, level: level.to_string(), text: kept(text), at: kept(at), nav: self.nav };
        self.console.push_back(line);
        while self.console.len() > MOST_KEPT {
            self.console.pop_front();
        }
    }

    /// An address the document loaded: kept to be looked at when it is a file of this machine.
    fn loaded(&mut self, url: &str) {
        // Its query and fragment say nothing of which file it is (a `?` of the path is written `%3F`).
        let u = url.trim_start().split(['?', '#']).next().unwrap_or("");
        let file =
            ["file:", "view-source:"].iter().any(|p| u.get(..p.len()).is_some_and(|h| h.eq_ignore_ascii_case(p)));
        if !file || self.outside.is_some() || self.files.contains(u) {
            return;
        }
        if self.files.len() >= MOST_KEPT {
            self.outside = Some(TOO_MANY_FILES.into());
            self.files.clear();
            return;
        }
        self.files.insert(u.to_string());
    }

    /// The files its document loaded since they were last looked at, and the navigation they belong to.
    pub fn files(&mut self) -> (Vec<String>, u64) {
        (self.files.drain().collect(), self.nav)
    }

    fn request(&mut self, id: &str) -> Option<&mut Request> {
        self.requests.iter_mut().rev().find(|r| r.id == id)
    }

    /// An event of this page's, taken in. `true`: what the faces show of it (its address, its title) changed.
    pub fn take(&mut self, method: &str, p: &Value) -> bool {
        match method {
            "Page.frameNavigated" if p["frame"]["parentId"].is_null() => {
                self.url = p["frame"]["url"].as_str().unwrap_or("").to_string();
                self.nav += 1;
                self.loaded = false;
                self.uids.clear();
                self.files.clear();
                self.outside = None;
                self.unseen = false;
                return true;
            }
            // A frame inside it went to an address (an iframe, an object).
            "Page.frameNavigated" => {
                for u in [p["frame"]["url"].as_str(), p["frame"]["unreachableUrl"].as_str()].into_iter().flatten() {
                    self.loaded(u);
                }
            }
            "Page.navigatedWithinDocument" => {
                self.url = p["url"].as_str().unwrap_or(&self.url).to_string();
                return true;
            }
            "Page.loadEventFired" => self.loaded = true,
            "Page.javascriptDialogOpening" => {
                self.dialog = Some(Dialog {
                    kind: p["type"].as_str().unwrap_or("alert").to_string(),
                    message: p["message"].as_str().unwrap_or("").to_string(),
                })
            }
            "Page.javascriptDialogClosed" => self.dialog = None,
            "Runtime.consoleAPICalled" => {
                let text = p["args"].as_array().map(|a| a.iter().map(shown).collect::<Vec<_>>().join(" "));
                let level = match p["type"].as_str().unwrap_or("log") {
                    "warning" => "warning",
                    "error" | "assert" => "error",
                    "debug" => "debug",
                    "info" => "info",
                    _ => "log",
                };
                self.said(level, text.unwrap_or_default(), place(&p["stackTrace"]["callFrames"][0]));
            }
            "Runtime.exceptionThrown" => {
                let d = &p["exceptionDetails"];
                let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("error");
                let at = match d["url"].as_str() {
                    Some(u) if !u.is_empty() => format!("{u}:{}", d["lineNumber"].as_u64().unwrap_or(0) + 1),
                    _ => place(&d["stackTrace"]["callFrames"][0]),
                };
                self.said("error", text.to_string(), at);
            }
            "Log.entryAdded" => {
                let e = &p["entry"];
                let level = e["level"].as_str().unwrap_or("info").replace("verbose", "debug");
                let at = e["url"].as_str().unwrap_or("").to_string();
                self.said(&level, e["text"].as_str().unwrap_or("").to_string(), at);
            }
            "Network.requestWillBeSent" => {
                let id = p["requestId"].as_str().unwrap_or("").to_string();
                let r = &p["request"];
                // Whole: what is kept of it below has its secrets hidden and its middle cut.
                self.loaded(r["url"].as_str().unwrap_or(""));
                // A redirect is the same id again: the hop before it ends there.
                if let Some(before) = self.request(&id).filter(|_| !p["redirectResponse"].is_null()) {
                    before.status = p["redirectResponse"]["status"].as_u64();
                    before.done = true;
                    before.id = format!("{id}-redirected");
                }
                self.asked += 1;
                self.requests.push_back(Request {
                    n: self.asked,
                    id,
                    method: r["method"].as_str().unwrap_or("GET").to_string(),
                    // Its secrets hidden as it is taken in, before it is cut (a cut JSON body no longer reads).
                    url: kept(super::secrets::address(r["url"].as_str().unwrap_or(""))),
                    kind: p["type"].as_str().unwrap_or("Other").to_string(),
                    nav: self.nav,
                    request_headers: r["headers"].clone(),
                    post: r["postData"]
                        .as_str()
                        .map(|b| kept(super::secrets::body(b, &super::secrets::content_type(&r["headers"])))),
                    ..Request::default()
                });
                while self.requests.len() > MOST_KEPT {
                    self.requests.pop_front();
                }
            }
            "Network.responseReceived" => {
                if let Some(r) = self.request(p["requestId"].as_str().unwrap_or("")) {
                    let res = &p["response"];
                    r.status = res["status"].as_u64();
                    r.status_text = res["statusText"].as_str().unwrap_or("").to_string();
                    r.mime = res["mimeType"].as_str().unwrap_or("").to_string();
                    r.response_headers = res["headers"].clone();
                }
            }
            "Network.loadingFinished" => {
                if let Some(r) = self.request(p["requestId"].as_str().unwrap_or("")) {
                    r.size = p["encodedDataLength"].as_f64().map(|n| n as u64);
                    r.done = true;
                }
            }
            "Network.loadingFailed" => {
                if let Some(r) = self.request(p["requestId"].as_str().unwrap_or("")) {
                    r.failed = Some(p["errorText"].as_str().unwrap_or("failed").to_string());
                    r.done = true;
                }
            }
            _ => {}
        }
        false
    }
}

/// A value the page logged, as the console shows it.
fn shown(o: &Value) -> String {
    match &o["value"] {
        Value::String(s) => s.clone(),
        Value::Null if o.get("value").is_none() => o["unserializableValue"]
            .as_str()
            .or(o["description"].as_str())
            .unwrap_or(o["type"].as_str().unwrap_or(""))
            .to_string(),
        v => v.to_string(),
    }
}

fn place(frame: &Value) -> String {
    match frame["url"].as_str() {
        Some(u) if !u.is_empty() => format!("{u}:{}", frame["lineNumber"].as_u64().unwrap_or(0) + 1),
        _ => String::new(),
    }
}

/// A page: its target, the session its commands carry, the lock its calls take, and what is known of it.
pub struct Page {
    pub target: String,
    pub session: String,
    /// Held by a call for as long as it acts on the page, so two calls (reads run side by side) never interleave.
    pub lock: tokio::sync::Mutex<()>,
    pub state: Mutex<State>,
}

impl Page {
    pub fn new(target: &str, session: &str, url: &str) -> Page {
        Page {
            target: target.to_string(),
            session: session.to_string(),
            lock: tokio::sync::Mutex::new(()),
            state: Mutex::new(State { url: url.to_string(), ..State::default() }),
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn url(&self) -> String {
        self.state().url.clone()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_navigation_forgets_the_uids_and_counts_and_the_console_and_requests_are_kept() {
        let mut s = State::default();
        s.uids.insert("e1".into(), Uid { node: 5, label: "button".into() });
        assert!(s.take("Page.frameNavigated", &json!({"frame": {"id": "F", "url": "http://localhost:3000/"}})));
        assert_eq!((s.url.as_str(), s.nav, s.uids.len()), ("http://localhost:3000/", 1, 0));
        // A frame inside the page is not the page going elsewhere.
        assert!(!s.take("Page.frameNavigated", &json!({"frame": {"id": "G", "parentId": "F", "url": "about:blank"}})));
        assert_eq!(s.nav, 1);
        s.take(
            "Runtime.consoleAPICalled",
            &json!({"type": "warning", "args": [{"type": "string", "value": "low"}, {"type": "number", "value": 3}],
                    "stackTrace": {"callFrames": [{"url": "http://localhost:3000/app.js", "lineNumber": 9}]}}),
        );
        s.take(
            "Runtime.exceptionThrown",
            &json!({"exceptionDetails": {"text": "Uncaught", "exception": {"description": "TypeError: x is undefined"},
                    "url": "http://localhost:3000/app.js", "lineNumber": 1}}),
        );
        let lines: Vec<(&str, &str, &str)> =
            s.console.iter().map(|l| (l.level.as_str(), l.text.as_str(), l.at.as_str())).collect();
        assert_eq!(
            lines,
            [
                ("warning", "low 3", "http://localhost:3000/app.js:10"),
                ("error", "TypeError: x is undefined", "http://localhost:3000/app.js:2")
            ]
        );
        s.take(
            "Network.requestWillBeSent",
            &json!({"requestId": "1", "type": "Fetch",
            "request": {"method": "POST", "url": "http://localhost:3000/api", "headers": {}, "postData": "{}"}}),
        );
        s.take(
            "Network.responseReceived",
            &json!({"requestId": "1",
            "response": {"status": 500, "statusText": "Server Error", "mimeType": "application/json", "headers": {}}}),
        );
        s.take("Network.loadingFinished", &json!({"requestId": "1", "encodedDataLength": 120.0}));
        let r = &s.requests[0];
        assert_eq!((r.n, r.status, r.size, r.done, r.post.as_deref()), (1, Some(500), Some(120), true, Some("{}")));
    }

    #[test]
    fn the_files_a_document_loads_are_kept_whole_until_looked_at_and_forgotten_with_it() {
        let mut s = State::default();
        s.take("Page.frameNavigated", &json!({"frame": {"id": "F", "url": "file:///w/page.html"}}));
        let asked = |s: &mut State, url: &str| {
            s.take(
                "Network.requestWillBeSent",
                &json!({"requestId": url, "type": "Script", "request": {"method": "GET", "url": url, "headers": {}}}),
            )
        };
        asked(&mut s, "file:///home/me/.env?token=placeholder-t");
        asked(&mut s, "FILE:///w/app.js#x");
        asked(&mut s, "file:///w/app.js");
        asked(&mut s, "http://localhost:3000/api");
        s.take(
            "Page.frameNavigated",
            &json!({"frame": {"id": "G", "parentId": "F", "url": "view-source:file:///etc/x"}}),
        );
        let (mut files, nav) = s.files();
        files.sort();
        // Whole (not as the requests are kept, with their secrets hidden), once each, and only files.
        assert_eq!(
            files,
            ["FILE:///w/app.js", "file:///home/me/.env", "file:///w/app.js", "view-source:file:///etc/x"]
        );
        assert_eq!(nav, 1);
        assert!(s.files().0.is_empty(), "looked at once");
        // More than are kept: the document is not read.
        for i in 0..=MOST_KEPT {
            asked(&mut s, &format!("file:///w/{i}.png"));
        }
        assert_eq!(s.outside.as_deref(), Some(TOO_MANY_FILES));
        // Another document: what the one before loaded is forgotten, and one another page opened is seen from then.
        s.unseen = true;
        asked(&mut s, "file:///home/me/.env");
        s.take("Page.frameNavigated", &json!({"frame": {"id": "F", "url": "file:///w/two.html"}}));
        assert!(s.outside.is_none() && !s.unseen && s.files().0.is_empty());
    }

    #[test]
    fn what_is_kept_is_bounded() {
        let mut s = State::default();
        for i in 0..(MOST_KEPT + 5) {
            s.said("log", format!("{i}"), String::new());
        }
        assert_eq!(s.console.len(), MOST_KEPT);
        assert_eq!(s.console.front().map(|l| l.text.as_str()), Some("5"));
        // And by size: a long line, address or body is kept cut, a body's secret hidden before it is.
        s.said("log", "x".repeat(10 * MOST_TEXT), String::new());
        assert!(s.console.back().is_some_and(|l| l.text.chars().count() <= MOST_TEXT + 64));
        let sent = format!(r#"{{"password": "placeholder-r", "blob": "{}"}}"#, "y".repeat(4 * MOST_TEXT));
        s.take(
            "Network.requestWillBeSent",
            &json!({"requestId": "9", "type": "Fetch", "request": {"method": "POST",
                    "url": format!("http://localhost:3000/api?token=placeholder-s&q={}", "z".repeat(2 * MOST_TEXT)),
                    "headers": {"Content-Type": "application/json"}, "postData": sent}}),
        );
        let r = s.requests.back().expect("kept");
        let post = r.post.as_deref().unwrap_or("");
        assert!(post.chars().count() <= MOST_TEXT + 64 && post.contains("(hidden)"), "{}", &post[..80]);
        assert!(r.url.chars().count() <= MOST_TEXT + 64 && r.url.contains("token=(hidden)"));
        assert!(!post.contains("placeholder-") && !r.url.contains("placeholder-"));
    }
}
