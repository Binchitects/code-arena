//! A host whose session asks Arena and the models through the window's computer: the test is the window, and answers
//! what comes on the line's channels itself (the lines are in `src/remote_way/channels.rs`). A server stands where
//! Arena truly is: it is to hear nothing.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;

/// A certificate, as it is lent with a key.
const PEM: &str = include_str!("../../../ca-net/tests/certs/ca.pem");
const KEY: &str = "sk-lent-test-only";

/// One request of the host's: what it opened, and its whole body.
struct Asked {
    what: Value,
    body: Vec<u8>,
}

impl Asked {
    fn is(&self, to: &str, method: &str, path: &str) -> bool {
        (self.what["to"].as_str(), self.what["method"].as_str()) == (Some(to), Some(method))
            && self.what["path"].as_str().is_some_and(|p| p.starts_with(path))
    }

    fn turn(&self) -> bool {
        self.is("gateway", "POST", "/v1/chat/completions")
    }
}

/// The window's end of a line.
struct Line {
    host: Host,
    coming: HashMap<u64, Asked>,
    /// All that was asked through it, whole.
    asked: Vec<Asked>,
    /// The turn's answer begins, and its end waits for [`Line::rest`].
    halves: bool,
    /// Arena keeps chats.
    chats: bool,
    /// Every `way` line of the host's, as it was said.
    said: String,
}

fn event(v: Value) -> String {
    format!("data: {v}\n\n")
}

fn says(text: &str) -> String {
    event(json!({"choices": [{"delta": {"content": text}}]}))
}

impl Line {
    fn of(host: Host) -> Line {
        Line { host, coming: HashMap::new(), asked: Vec::new(), halves: false, chats: false, said: String::new() }
    }

    fn way(&mut self, more: Value) {
        let mut l = json!({"type": "way"});
        for (k, v) in more.as_object().into_iter().flatten() {
            l[k] = v.clone();
        }
        self.host.say(l);
    }

    fn data(&mut self, ch: u64, text: &str) {
        self.way(json!({"ch": ch, "data": STANDARD.encode(text)}));
    }

    fn answer(&mut self, ch: u64, status: u16, kind: &str, body: &str) {
        self.way(json!({"ch": ch, "head": {"status": status, "headers": [["content-type", kind]]}}));
        self.data(ch, body);
        self.way(json!({"ch": ch, "end": true}));
    }

    fn heard(&mut self, l: &Value) {
        self.said.push_str(&l.to_string());
        let ch = l["ch"].as_u64().expect("a channel");
        if l["open"].is_object() {
            let what = l["open"]["arena"].clone();
            assert!(what.is_object(), "a host asks nothing else: {l}");
            self.coming.insert(ch, Asked { what, body: Vec::new() });
        } else if let Some(d) = l["data"].as_str() {
            let bytes = STANDARD.decode(d).expect("base64");
            let n = bytes.len();
            self.coming.get_mut(&ch).expect("open").body.extend(bytes);
            self.way(json!({"ch": 0, "took": n}));
            self.way(json!({"ch": ch, "took": n.max(512)}));
        } else if l["end"] == true
            && let Some(a) = self.coming.remove(&ch)
        {
            if a.is("gateway", "GET", "/v1/models") {
                self.answer(ch, 200, "application/json", &json!({"data": [{"id": "qwen"}]}).to_string());
            } else if self.chats && a.is("arena", "GET", "/api/code-arena/chats?") {
                self.answer(ch, 200, "application/json", "[]");
            } else if a.turn() && self.halves {
                self.way(
                    json!({"ch": ch, "head": {"status": 200, "headers": [["content-type", "text/event-stream"]]}}),
                );
                self.data(ch, &says("Half of"));
            } else if a.turn() {
                self.answer(ch, 200, "text/event-stream", &format!("{}data: [DONE]\n\n", says("Through the window.")));
            } else {
                self.answer(ch, 404, "application/json", "{\"error\":\"not here\"}");
            }
            self.asked.push(a);
        }
    }

    /// The next message `is` is true of; what comes on the channels meanwhile is answered.
    fn until(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let v = self.host.next().unwrap_or_else(|| panic!("the host ended; it said: {}", self.host.said()));
            if v["type"] == "way" {
                self.heard(&v);
            } else if is(&v) {
                return v;
            }
        }
    }

    fn until_asked(&mut self, is: impl Fn(&Asked) -> bool) {
        while !self.asked.iter().any(&is) {
            let v = self.host.next().unwrap_or_else(|| panic!("the host ended; it said: {}", self.host.said()));
            if v["type"] == "way" {
                self.heard(&v);
            }
        }
    }

    fn turn(&mut self, text: &str) -> Value {
        self.host.say(json!({"type": "send", "text": text}));
        self.until(|v| v["type"] == "turn_end")
    }

    fn turns(&self) -> usize {
        self.asked.iter().filter(|a| a.turn()).count()
    }

    fn quit(&mut self) {
        self.host.say(json!({"type": "quit"}));
        self.until(|v| v["type"] == "bye");
    }
}

/// What the window lets the host ask, of an Arena at `at`.
fn door(at: &str) -> Value {
    json!({"arena": {"url": at, "gateway": format!("{at}/gw"), "mcp": format!("{at}/mcp")}, "tools": true,
           "providers": []})
}

/// The hello of a window that carries more than the session, `more` in it.
fn hello_with(more: &Value) -> Value {
    let mut ours = hello(env!("CARGO_PKG_VERSION"));
    ours["way"] = json!(true);
    for (k, v) in more.as_object().into_iter().flatten() {
        ours[k] = v.clone();
    }
    ours
}

fn up(home: &Path, folder: &Path, own: &str, more: &Value) -> (Line, Value) {
    let mut l = Line::of(start(home, folder, own, &[]));
    let theirs = l.host.next().expect("the host's hello");
    l.host.say(hello_with(more));
    l.host.say(json!({"type": "hello"}));
    l.until(|v| v["type"] == "state");
    (l, theirs)
}

/// Every file under `dir` whose text has `word` in it.
fn with_word(dir: &Path, word: &str) -> Vec<String> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, kind) = (e.path(), e.file_type().expect("kind"));
        if kind.is_dir() {
            found.extend(with_word(&p, word));
        } else if kind.is_file() && String::from_utf8_lossy(&std::fs::read(&p).unwrap_or_default()).contains(word) {
            found.push(p.display().to_string());
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_login_asks_through_the_window_and_arena_s_own_address_hears_nothing_from_it() {
    let (home, folder) = home_and_folder();
    // All that asks Arena is on.
    std::fs::write(home.path().join("config/settings.json"), "{}").expect("settings");
    let arena = MockServer::start().await;
    let more = json!({"door": door(&arena.uri()), "project": "p-test"});
    let (mut l, theirs) = up(home.path(), folder.path(), "", &more);
    assert_eq!((&theirs["way"], &theirs["own_login"]), (&json!(true), &json!(false)), "{theirs}");
    l.turn("hello there");
    let state = {
        l.host.say(json!({"type": "state"}));
        l.until(|v| v["type"] == "state")
    };
    assert!(state["messages"].to_string().contains("Through the window."), "{}", state["messages"]);
    let turn = l.asked.iter().find(|a| a.turn()).expect("the turn was asked");
    assert!(String::from_utf8_lossy(&turn.body).contains("hello there"));
    assert!(l.asked.iter().any(|a| a.is("arena", "GET", "/api/")), "Arena was asked too");
    assert!(l.asked.iter().any(|a| a.is("arena-tools", "POST", "")), "and its tools");
    // What the door is opened with stays on the host's side of it.
    for a in &l.asked {
        let h = a.what["headers"].to_string().to_ascii_lowercase();
        assert!(!h.contains("authorization") && !h.contains("bearer") && !h.contains("x-api-key"), "{h}");
    }
    let sockets = || std::fs::read_dir(home.path().join("data/door")).map_or(0, |d| d.flatten().count());
    assert_eq!(sockets(), 1, "the door of the one that runs");
    l.quit();
    while l.host.next().is_some() {}
    assert_eq!(sockets(), 0, "taken away with it");
    assert!(arena.received_requests().await.expect("kept").is_empty(), "nothing went there by itself");
    let kept = std::fs::read_to_string(home.path().join("config/credentials.json")).expect("read");
    assert_eq!(kept, "{}", "nothing is written down of it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_who_keeps_no_chats_in_arena_has_none_begun_by_a_host_that_would() {
    let chat = |a: &Asked| a.is("arena", "POST", "/api/code-arena/chats");
    for keeps in [true, false] {
        let (home, folder) = home_and_folder();
        // The host's own settings say nothing: chats are kept.
        std::fs::write(home.path().join("config/settings.json"), "{}").expect("settings");
        let arena = MockServer::start().await;
        let mut more = json!({"door": door(&arena.uri()), "project": "p-test"});
        if !keeps {
            more["chats"] = json!(false);
        }
        let mut l = Line::of(start(home.path(), folder.path(), "", &[]));
        l.chats = true;
        l.host.next().expect("the host's hello");
        l.host.say(hello_with(&more));
        l.host.say(json!({"type": "hello"}));
        l.until(|v| v["type"] == "state");
        l.turn("hello there");
        if keeps {
            l.until_asked(chat);
        }
        l.quit();
        assert_eq!((l.turns(), l.asked.iter().any(chat)), (1, keeps));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_goes_on_the_way_the_person_chooses_while_it_is_on() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let (mut l, theirs) = up(home.path(), folder.path(), &gw.uri(), &json!({"door": door("https://arena.example")}));
    assert_eq!(theirs["own_login"], true);
    // The host's own login is there, and is not what is used.
    l.turn("one");
    assert_eq!(l.turns(), 1);
    let turns = async || {
        let all = gw.received_requests().await.unwrap_or_default();
        let of = all.iter().filter(|r| r.url.path().ends_with("/chat/completions"));
        of.map(|r| r.headers["authorization"].to_str().expect("text").to_string()).collect::<Vec<_>>()
    };
    assert!(turns().await.is_empty());
    // The key lent for the host, with what trusts its Arena; then the host's own; then through the window again.
    let lent = json!({"url": "https://arena.example", "key": KEY, "gateway": gw.uri()});
    for (n, (hello, last)) in [
        (json!({"arena": lent, "ca": PEM}), Some(format!("Bearer {KEY}"))),
        (json!({}), Some("Bearer sk-test-only".to_string())),
        (json!({"door": door("https://arena.example")}), None),
    ]
    .into_iter()
    .enumerate()
    {
        let before = turns().await.len();
        l.way(json!({"ch": 0, "hello": hello}));
        l.turn(&format!("next {n}"));
        let now = turns().await;
        match last {
            Some(k) => assert_eq!((now.len(), now.last()), (before + 1, Some(&k))),
            None => assert_eq!((now.len(), l.turns()), (before, 2), "asked through the window once more"),
        }
    }
    l.quit();
    assert!(!l.host.said().contains(KEY) && !l.said.contains(KEY));
    assert_eq!(with_word(home.path(), KEY), Vec::<String>::new(), "the key is in no file of the host's");
    let certificates = with_word(home.path(), PEM);
    assert!(certificates.len() == 1 && certificates[0].contains("/data/lent-ca-"), "{certificates:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_is_to_ask_nobody_does_not_ask_with_its_own_login_either() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let (mut l, _) = up(home.path(), folder.path(), &gw.uri(), &json!({"door": {}}));
    l.host.say(json!({"type": "send", "text": "hello there"}));
    l.until(|v| ["turn_end", "error", "notice"].contains(&v["type"].as_str().unwrap_or("")));
    l.quit();
    assert_eq!(l.asked.len(), 0);
    assert!(gw.received_requests().await.expect("kept").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_cut_in_the_middle_of_an_answer_has_it_asked_again_by_the_next_and_the_question_once_in_the_thread() {
    let (home, folder) = home_and_folder();
    let arena = MockServer::start().await;
    let more = json!({"door": door(&arena.uri()), "holds": true});
    let mut l = Line::of(start(home.path(), folder.path(), "", &["--mode", "yolo"]));
    l.host.next().expect("the host's hello");
    l.host.say(hello_with(&more));
    let key = l.until(|v| v["type"] == "remote_session")["key"].as_str().expect("a key").to_string();
    l.host.say(json!({"type": "hello"}));
    let session = l.until(|v| v["type"] == "state")["session"].as_str().expect("a session").to_string();
    l.halves = true;
    l.host.say(json!({"type": "send", "text": "the question"}));
    l.until_asked(Asked::turn);
    l.until(|v| v.to_string().contains("Half of"));
    // The line goes.
    let Line { host, .. } = l;
    drop(host);
    let held = home.path().join("data/drivers");
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while !std::fs::read_dir(&held)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().extension() == Some("held".as_ref()))
    {
        assert!(std::time::Instant::now() < end, "the driver goes on without a link");
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut l = Line::of(start(home.path(), folder.path(), "", &["--resume", &session]));
    l.host.next().expect("the host's hello");
    let mut ours = hello_with(&more);
    ours["attach"] = json!({"key": key});
    l.host.say(ours);
    assert_eq!(l.until(|v| v["type"] == "remote_session")["attached"], true);
    l.until_asked(Asked::turn);
    // The turn ends with the answer that came whole.
    let state = loop {
        l.host.say(json!({"type": "state"}));
        let s = l.until(|v| v["type"] == "state");
        if s["messages"].to_string().contains("Through the window.") {
            break s;
        }
        assert!(std::time::Instant::now() < end + Duration::from_secs(60), "{}", s["messages"]);
        std::thread::sleep(Duration::from_millis(50));
    };
    let asked = state["messages"].as_array().expect("messages").iter();
    let questions = asked.filter(|m| m["role"] == "user" && m.to_string().contains("the question")).count();
    assert_eq!(questions, 1, "{}", state["messages"]);
    let body: Value = serde_json::from_slice(&l.asked.iter().rfind(|a| a.turn()).expect("one").body).expect("json");
    let told = body["messages"].as_array().expect("messages").iter();
    assert_eq!(told.filter(|m| m["role"] == "user" && m.to_string().contains("the question")).count(), 1, "{body}");
    l.quit();
    assert!(arena.received_requests().await.expect("kept").is_empty());
}

/// Who holds the line is not trusted either way: what breaks its rules loses it, and nothing of the host is read by it.
#[tokio::test(flavor = "multi_thread")]
async fn a_window_that_breaks_the_line_s_rules_loses_it() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let (mut l, _) = up(home.path(), folder.path(), &gw.uri(), &json!({}));
    // What this version does not know is refused, and the session goes on.
    l.way(json!({"ch": 1, "open": {"shell": "sh"}}));
    let v = loop {
        let v = l.host.next().expect("answered");
        if v["type"] == "way" && v["ch"] == 1 {
            break v;
        }
    };
    assert!(v["end"] == true || v["error"].as_str().is_some(), "{v}");
    l.turn("still there");
    l.way(json!({"ch": 7, "data": "AAAA"}));
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while l.host.next().is_some() {
        assert!(std::time::Instant::now() < end, "the link is there still");
    }
}
