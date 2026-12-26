//! A phone in a session, against the program as the phone process and as people run it: what a phone says reaches the
//! session inside `lend` alone and is looked at as things stand at that moment; a yes is good for the very call the
//! phone was shown; nothing is written into a session in yolo mode; and what a program lends is what its faces see.
//!
//! The phone process is played by the test: it speaks the line of docs/phone-protocol.md for a program that lends.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ca_phone::wire::texts;
use serde_json::{Value, json};

/// The longest anything is waited for.
const LONG: Duration = Duration::from_secs(60);

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ---- a model the test answers for ----

/// A request to the model, answered when the test says what.
struct Asked {
    body: Value,
    answer: Sender<String>,
}

impl Asked {
    /// The last words of the person in it.
    fn words(&self) -> String {
        let all = self.body["messages"].as_array().cloned().unwrap_or_default();
        let last = all.iter().rev().find(|m| m["role"] == "user").expect("a question");
        match &last["content"] {
            Value::String(s) => s.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect(),
        }
    }

    /// What the last call gave.
    fn result(&self) -> String {
        let all = self.body["messages"].as_array().cloned().unwrap_or_default();
        let last = all.iter().rev().find(|m| m["role"] == "tool").expect("a call's result");
        last["content"].as_str().map_or_else(|| last["content"].to_string(), str::to_string)
    }

    fn says(self, words: &str) {
        let event = json!({"choices": [{"delta": {"content": words}, "finish_reason": "stop"}]});
        let _ = self.answer.send(format!("data: {event}\n\ndata: [DONE]\n\n"));
    }

    fn calls(self, tool: &str, arguments: &Value) {
        let call = json!({"index": 0, "id": "c1", "function": {"name": tool, "arguments": arguments.to_string()}});
        let event = json!({"choices": [{"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]});
        let _ = self.answer.send(format!("data: {event}\n\ndata: [DONE]\n\n"));
    }
}

fn model() -> (String, Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                let mut length = 0;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                if r.read_exact(&mut body).is_err() {
                    return;
                }
                let (code, kind, text) = if line.contains("/v1/models") {
                    (200, "application/json", json!({"data": [{"id": "qwen"}]}).to_string())
                } else if line.contains("/chat/completions") {
                    let (answer, said) = channel();
                    let body = serde_json::from_slice(&body).unwrap_or_default();
                    if tx.send(Asked { body, answer }).is_err() {
                        return;
                    }
                    let Ok(text) = said.recv() else { return };
                    (200, "text/event-stream", text)
                } else {
                    (404, "application/json", "{}".into())
                };
                let mut s = r.into_inner();
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
            });
        }
    });
    (url, rx)
}

// ---- a home, a folder, and programs in them ----

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: String,
    model: Receiver<Asked>,
}

impl Place {
    fn new() -> Place {
        Place::with(&json!({}))
    }

    /// `more`: the person's settings beside those every test has.
    fn with(more: &Value) -> Place {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "memory.autoCapture": false, "tools.sandbox": "off", "plan.secondReading": false, "agent.mode": "ask"});
        for (k, v) in more.as_object().expect("settings") {
            settings[k] = v.clone();
        }
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
        let folder = tempfile::tempdir().expect("folder");
        let root = std::fs::canonicalize(folder.path()).expect("real");
        let data = home.path().join("data");
        std::fs::create_dir_all(&data).expect("data");
        let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
        std::fs::write(data.join("trust.json"), trust).expect("trust");
        let (gateway, model) = model();
        Place { home, folder, gateway, model }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", self.home.path())
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env_remove("ARENA_MCP_URL")
            .env_remove("CODE_ARENA_MODE")
            .env("ARENA_URL", "http://127.0.0.1:9")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", &self.gateway)
            .env("ARENA_MODEL", "qwen");
        c
    }

    /// A driver over its own pipes, its hello said and heard.
    fn driver(&self, client: &str, more: &[&str]) -> Driver {
        let mut c = self.command();
        c.args(["ide", "--stdio", "--client", client, "-C"]).arg(self.folder.path()).args(more);
        let mut child = Kill(
            c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("the program runs"),
        );
        let out = BufReader::new(child.0.stdout.take().expect("stdout"));
        let to = child.0.stdin.take();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in out.lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}"))).is_err() {
                    break;
                }
            }
        });
        let mut d = Driver { child, to, lines, before: VecDeque::new(), session: String::new() };
        let hello = d.until(|v| v["type"] == "remote_hello");
        d.say(&json!({"type": "remote_hello", "protocol": hello["protocol"], "version": hello["version"],
            "client": client, "can": []}));
        d
    }

    /// A driver as the phone process starts one, and a phone that follows its session.
    fn phones(&self, more: &[&str]) -> Driver {
        let mut d = self.driver("phone", more);
        let stands = d.until(|v| v["type"] == "lend_session" && v["session"].is_string());
        d.session = stands["session"].as_str().expect("a session").to_string();
        d
    }

    /// The next request to the model.
    fn asked(&self) -> Asked {
        self.model.recv_timeout(LONG).expect("the model is asked")
    }

    fn not_asked(&self) {
        if let Ok(a) = self.model.try_recv() {
            panic!("the model was asked: {}", a.words());
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.home.path().join("data/logs/code-arena.log")).unwrap_or_default()
    }
}

/// A driver, spoken to over its pipes.
struct Driver {
    child: Kill,
    to: Option<ChildStdin>,
    lines: Receiver<Value>,
    /// Lines that came while another was waited for.
    before: VecDeque<Value>,
    session: String,
}

const ALL: [&str; 3] = ["look", "answer", "work"];

impl Driver {
    fn say(&mut self, m: &Value) {
        writeln!(self.to.as_mut().expect("open"), "{m}").expect("written");
    }

    /// The next line that is so, those before it kept for later.
    fn until(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        if let Some(at) = self.before.iter().position(&is) {
            return self.before.remove(at).expect("there");
        }
        let end = Instant::now() + LONG;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(v) if is(&v) => return v,
                Ok(v) => self.before.push_back(v),
                Err(e) => panic!("it never came ({e}); there came: {:#?}", self.before),
            }
        }
    }

    /// The next message a phone would be told that is so.
    fn told(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        self.until(|v| v["type"] == "lend" && is(&v["m"]))["m"].take()
    }

    fn named(&mut self, name: &str) -> Value {
        self.told(|m| m["type"] == name)
    }

    /// What came until now and nobody asked for is let go of.
    fn past(&mut self) {
        self.before.clear();
    }

    /// Line 1 follows the session: its state.
    fn follow(&mut self) -> Value {
        let m = json!({"type": "lend_follow", "session": self.session, "to": 1});
        self.say(&m);
        let v = self.until(|v| v["type"] == "lend" && v["m"]["type"] == "state");
        assert_eq!((&v["to"], &v["session"]), (&json!(1), &json!(self.session)));
        v["m"].clone()
    }

    /// A phone of `rights` on line `line` says `m`.
    fn phone_of(&mut self, line: u64, rights: &[&str], m: &Value) {
        let m = json!({"type": "lend", "session": self.session, "m": m,
            "from": {"line": line, "name": "Pixel", "rights": rights}});
        self.say(&m);
    }

    fn phone(&mut self, m: &Value) {
        self.phone_of(1, &ALL, m);
    }

    /// Why a message was refused: the refusal alone goes to the line that said it.
    fn refused(&mut self, of: &str) -> Value {
        let v = self.until(|v| v["type"] == "lend" && v["m"]["type"] == "phone_refused" && v["m"]["of"] == of);
        assert!(v["to"].is_number(), "{v}");
        v["m"]["why"].clone()
    }

    /// Its pipes let go: it ends by itself.
    fn ends(mut self) {
        drop(self.to.take());
        assert!(self.child.0.wait().expect("ended").success());
    }
}

/// The answer the phone process says once it checked a yes (or passes on a no).
fn answer(ask: &Value, yes: bool) -> Value {
    let of: String = texts::of_body(ask["body"].as_str().expect("a body")).iter().map(|b| format!("{b:02x}")).collect();
    json!({"type": "phone_answer", "id": ask["id"], "yes": yes, "of": of, "by": "Pixel"})
}

fn exists(folder: &Path, name: &str) -> bool {
    folder.join(name).exists()
}

// ---- what a phone says ----

#[test]
fn a_phone_sends_words_allows_one_call_and_reads_what_came_of_it() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    // Nothing of the session is said before a phone follows it: only how it stands.
    d.phone(&json!({"type": "phone_send", "text": "make it", "key": "k1", "when": "now"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "make it");
    let v = d.until(|v| v["type"] == "lend_session" && v["state"] == "working");
    assert!(v["since"].as_u64() > Some(0) && v["mode"] == "ask", "{v}");
    assert!(!d.before.iter().any(|v| v["type"] == "lend"), "{:#?}", d.before);
    // One that follows in the middle of a turn has the turn so far.
    let state = d.follow();
    assert_eq!((&state["running"], &state["mode"]), (&json!(true), &json!("ask")));
    assert_eq!(state["messages"], json!([]), "what runs is no part of the thread yet");
    assert_eq!(d.named("user")["text"], "make it");
    assert_eq!(d.named("turn_start")["at"], state["turn_started_at"]);
    asked.calls("run_shell", &json!({"command": "echo made > made.txt"}));
    let ask = d.named("phone_ask");
    let body: Value = serde_json::from_str(ask["body"].as_str().expect("a body")).expect("json");
    assert_eq!((&body["id"], &body["tool"]), (&ask["id"], &json!("run_shell")));
    assert_eq!(body["arguments"], json!({"command": "echo made > made.txt"}), "the call whole");
    assert_eq!((&body["session"], &body["from"]), (&json!(d.session), &json!("turn")));
    d.until(|v| v["type"] == "lend_session" && v["state"] == "waiting" && v["ask"] == ask["id"]);
    assert!(!exists(p.folder.path(), "made.txt"), "nothing runs before the yes");
    d.phone(&answer(&ask, true));
    let said = d.named("answered");
    assert_eq!((&said["id"], &said["answer"], &said["by"]), (&ask["id"], &json!("yes"), &json!("Pixel")));
    let asked = p.asked();
    assert!(exists(p.folder.path(), "made.txt"));
    // The same yes once more is a yes to nothing.
    d.phone(&answer(&ask, true));
    assert_eq!(d.refused("phone_answer"), "gone");
    asked.says("Made.");
    assert_eq!(d.named("turn_end")["ok"], true);
    d.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    // The thread is a page's now.
    let state = d.follow();
    assert_eq!(state["running"], false);
    let all = state["messages"].as_array().expect("messages");
    assert_eq!((&all[0]["text"], &all[all.len() - 1]["text"]), (&json!("make it"), &json!("Made.")));
    d.ends();
}

#[test]
fn a_yes_for_another_question_or_from_before_a_restart_or_without_the_right_lets_nothing_run() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    p.asked().calls("run_shell", &json!({"command": "echo one > one.txt"}));
    let first = d.named("phone_ask");
    // Right by its name and wrong by what it is a yes to.
    let mut wrong = answer(&first, true);
    wrong["of"] = json!("0".repeat(64));
    d.phone(&wrong);
    assert_eq!(d.refused("phone_answer"), "changed");
    let mut other = answer(&first, true);
    other["id"] = json!("turn:99");
    d.phone(&other);
    assert_eq!(d.refused("phone_answer"), "gone");
    d.phone_of(2, &["look"], &answer(&first, true));
    assert_eq!(d.refused("phone_answer"), "rights");
    // The shape a phone itself says it in has no place here: it was not checked.
    d.phone(&json!({"type": "phone_answer", "id": first["id"], "answer": "yes"}));
    assert_eq!(d.refused("phone_answer"), "wrong");
    d.phone(&json!({"type": "answer", "id": 1, "answer": "always"}));
    assert_eq!(d.refused("answer"), "unknown");
    let session = d.session.clone();
    let before = answer(&first, true);
    d.ends();
    // The number begins again with the program, and so does what it stands for.
    let mut d = p.phones(&["--resume", &session]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "again", "key": "k2", "when": "now"}));
    p.asked().calls("run_shell", &json!({"command": "echo two > two.txt"}));
    let second = d.named("phone_ask");
    assert_eq!(first["id"], second["id"], "the same name");
    d.phone(&before);
    assert_eq!(d.refused("phone_answer"), "changed");
    d.phone(&answer(&second, false));
    assert_eq!(d.named("answered")["answer"], "no");
    let asked = p.asked();
    assert!(!asked.result().contains("two\n"), "{}", asked.result());
    asked.says("Then not.");
    d.named("turn_end");
    assert!(!exists(p.folder.path(), "one.txt") && !exists(p.folder.path(), "two.txt"));
    d.ends();
}

#[test]
fn commands_and_words_without_the_right_are_refused_and_the_same_words_are_taken_once() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    for words in ["/mode yolo", " !ls", "/trust yes", "  "] {
        d.phone(&json!({"type": "phone_send", "text": words, "key": words, "when": "now"}));
        assert_eq!(d.refused("phone_send"), "words", "{words}");
        d.phone(&json!({"type": "phone_send", "text": words, "key": words, "when": "after"}));
        assert_eq!(d.refused("phone_send"), "words", "{words}");
    }
    for rights in [&["look"][..], &["look", "answer"]] {
        d.phone_of(1, rights, &json!({"type": "phone_send", "text": "hi", "key": "k", "when": "now"}));
        assert_eq!(d.refused("phone_send"), "rights");
    }
    p.not_asked();
    let send = json!({"type": "phone_send", "text": "once", "key": "k1", "when": "now"});
    d.phone(&send);
    let asked = p.asked();
    d.phone(&send);
    assert_eq!(d.named("took")["key"], "k1");
    // Waiting words are said twice as little.
    let after = json!({"type": "phone_send", "text": "then", "key": "k2", "when": "after"});
    d.phone(&after);
    assert_eq!(d.named("queued")["key"], "k2");
    d.phone(&after);
    assert_eq!(d.named("took")["key"], "k2");
    d.phone(&json!({"type": "queue_edit", "id": 1, "text": "!rm x"}));
    assert_eq!(d.refused("queue_edit"), "words", "nor put in by a change");
    asked.says("One.");
    let asked = p.asked();
    assert_eq!(asked.words(), "then");
    asked.says("Two.");
    d.named("turn_end");
    d.named("turn_end");
    d.follow();
    p.not_asked();
    d.ends();
}

#[test]
fn a_stop_stops_the_turn_it_names_and_no_other() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "one", "key": "k1", "when": "now"}));
    let first = p.asked();
    let one = d.named("turn_start")["at"].clone();
    first.says("One.");
    d.named("turn_end");
    d.phone(&json!({"type": "phone_stop", "turn": one}));
    assert_eq!(d.refused("phone_stop"), "gone", "at rest");
    d.phone(&json!({"type": "phone_send", "text": "two", "key": "k2", "when": "now"}));
    let _second = p.asked();
    let two = d.named("turn_start")["at"].clone();
    d.phone(&json!({"type": "phone_stop", "turn": one}));
    assert_eq!(d.refused("phone_stop"), "gone", "another turn runs");
    // What waits is held by the Stop, as by the person's own.
    d.phone(&json!({"type": "phone_send", "text": "three", "key": "k3", "when": "after"}));
    d.named("queued");
    d.phone(&json!({"type": "phone_stop", "turn": two}));
    assert_eq!(d.named("turn_end")["stopped"], true);
    assert_eq!(d.told(|m| m["type"] == "queue" && !m["held"].is_null())["held"], "stopped");
    d.follow();
    p.not_asked();
    d.ends();
}

#[test]
fn a_phone_reads_what_the_session_changed_a_part_at_a_time() {
    let p = Place::with(&json!({"agent.mode": "auto-edit"}));
    std::fs::write(p.folder.path().join("a.txt"), "one\ntwo\nthree\n").expect("written");
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    p.asked().calls("write_file", &json!({"path": "b.txt", "content": "x".repeat(99) + "\n"}));
    p.asked().calls("write_file", &json!({"path": ".env", "content": "KEY=hidden-words\n"}));
    p.asked().says("Done.");
    d.named("turn_end");
    d.phone_of(1, &["look"], &json!({"type": "phone_changes"}));
    let told = d.named("phone_changes");
    let files = told["files"].as_array().expect("files");
    let b = files.iter().find(|f| f["path"] == "b.txt").unwrap_or_else(|| panic!("{told}"));
    assert_eq!((&b["added"], &b["created"]), (&json!(1), &json!(true)));
    d.phone(&json!({"type": "phone_change", "path": "b.txt"}));
    let told = d.named("phone_change");
    assert_eq!(told["lines"], json!([["+", 0, 1, "x".repeat(99)]]));
    assert!(told["next"].is_null());
    d.phone(&json!({"type": "phone_change", "path": "a.txt"}));
    assert!(d.named("phone_change")["error"].is_string());
    if files.iter().any(|f| f["path"] == ".env") {
        d.phone(&json!({"type": "phone_change", "path": ".env"}));
        let told = d.named("phone_change");
        assert!(told["error"].is_string() && !told.to_string().contains("hidden-words"), "{told}");
    }
    d.ends();
}

#[test]
fn a_line_that_follows_no_session_here_asks_for_a_question_and_answers_it() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    p.asked().calls("run_shell", &json!({"command": "echo one > one.txt"}));
    let id = d.until(|v| v["type"] == "lend_session" && !v["ask"].is_null())["ask"].clone();
    d.phone_of(4, &["look"], &json!({"type": "phone_question", "id": "turn:77"}));
    assert_eq!(d.refused("phone_question"), "gone");
    d.phone_of(4, &["look"], &json!({"type": "phone_question", "id": id}));
    let ask = d.until(|v| v["type"] == "lend" && v["to"] == 4 && v["m"]["type"] == "phone_ask")["m"].take();
    d.phone_of(4, &["look", "answer"], &answer(&ask, true));
    let said = d.until(|v| v["type"] == "lend" && v["m"]["type"] == "answered");
    assert_eq!((&said["to"], &said["m"]["answer"]), (&json!(4), &json!("yes")));
    p.asked().says("Made.");
    d.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    assert!(exists(p.folder.path(), "one.txt"));
    d.ends();
}

#[test]
fn only_the_phone_process_reaches_a_session_this_way_and_only_with_what_is_in_the_list() {
    let p = Place::new();
    // The editor's program says the same lines: they are names nobody knows, or the driver's own.
    let mut d = p.driver("vscode", &[]);
    d.say(&json!({"type": "hello"}));
    let session = d.until(|v| v["type"] == "state")["session"].clone();
    for name in ["lend", "_lend"] {
        d.say(&json!({"type": name, "session": session, "m": {"type": "phone_send", "text": "x", "key": "k", "when": "now"},
            "from": {"line": 1, "name": "Pixel", "rights": ALL}}));
        d.say(&json!({"type": format!("{name}_follow"), "session": session, "to": 1}));
    }
    // Nor can it say of its own words that a phone sent them.
    d.say(&json!({"type": "send", "text": "mine", "_phone": "Pixel"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "mine");
    asked.says("Yes.");
    d.until(|v| v["type"] == "turn_end");
    d.say(&json!({"type": "hello"}));
    d.until(|v| v["type"] == "state");
    assert!(!d.before.iter().any(|v| v["type"] == "lend" || v["type"] == "phone_refused"), "{:#?}", d.before);
    p.not_asked();
    d.say(&json!({"type": "quit"}));
    d.until(|v| v["type"] == "bye");
    // The phone process's own pipe takes the three lines and nothing else.
    let mut d = p.phones(&[]);
    d.say(&json!({"type": "mode", "mode": "yolo"}));
    d.say(&json!({"type": "_lend", "session": d.session, "m": {"type": "phone_send"}}));
    assert_eq!(d.follow()["mode"], "ask");
    let log = p.log();
    for name in ["mode", "_lend"] {
        assert!(log.contains(&format!("a message this client may not send was dropped: {name}\n")), "{log}");
    }
    d.past();
    d.ends();
}

#[test]
fn a_yolo_session_is_read_and_stopped_but_nothing_is_written_into_it() {
    let p = Place::with(&json!({"agent.mode": "yolo"}));
    let mut d = p.phones(&[]);
    assert_eq!(d.follow()["mode"], "yolo");
    for m in [
        json!({"type": "phone_send", "text": "hi", "key": "k1", "when": "now"}),
        json!({"type": "phone_send", "text": "hi", "key": "k2", "when": "after"}),
        json!({"type": "queue_edit", "id": 1, "text": "hi"}),
        json!({"type": "queue_now", "id": 1}),
        json!({"type": "queue_continue"}),
        json!({"type": "agent_task_new", "prompt": "hi", "key": "k3"}),
    ] {
        d.phone(&m);
        assert_eq!(d.refused(m["type"].as_str().expect("a name")), "read_only", "{m}");
    }
    d.phone(&json!({"type": "jobs"}));
    assert_eq!(d.named("jobs")["items"], json!([]));
    p.not_asked();
    d.ends();
}

// ---- the mode changes while a phone's words wait ----

#[test]
fn what_a_phone_queued_in_ask_is_held_once_the_session_is_in_yolo_and_the_mark_outlives_the_program() {
    // A phone queued two messages, one for the running turn's next step and one for after the work, and the program
    // ended before either was read.
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let _asked = p.asked();
    d.phone(&json!({"type": "phone_send", "text": "for the step", "key": "k2", "when": "now"}));
    d.named("queued");
    d.phone(&json!({"type": "phone_send", "text": "for after", "key": "k3", "when": "after"}));
    d.named("queued");
    let session = d.session.clone();
    d.ends();
    // The person opens it in yolo mode: both are there, held, with whose they are.
    let mut d = p.driver("vscode", &["--resume", &session]);
    d.say(&json!({"type": "mode", "mode": "yolo"}));
    d.say(&json!({"type": "hello"}));
    let state = d.until(|v| v["type"] == "state" && v["mode"] == "yolo");
    let queued = state["queued"].as_array().expect("queued").clone();
    let of: Vec<_> = queued.iter().map(|q| (q["text"].as_str(), q["phone"].as_str())).collect();
    assert_eq!(of, [(Some("for the step"), Some("Pixel")), (Some("for after"), Some("Pixel"))]);
    // Continued, it is held again, now for that.
    for m in [json!({"type": "queue_continue"}), json!({"type": "queue_now", "id": queued[1]["id"]})] {
        d.say(&m);
        let q = d.until(|v| {
            v["type"] == "queue"
                && v["held"] == "refused"
                && v["says"].as_str().is_some_and(|s| s.contains("from a phone"))
        });
        assert_eq!(q["items"].as_array().map(Vec::len), Some(2));
    }
    p.not_asked();
    // Its words changed here are the person's own: they run. A page cannot say that they are a phone's, nor the
    // other way round.
    let id = &queued[0]["id"];
    d.say(&json!({"type": "queue_move", "id": id, "before": queued[1]["id"]}));
    d.say(&json!({"type": "queue_edit", "id": id, "text": "my own", "_phone": "Pixel"}));
    d.say(&json!({"type": "queue_continue"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "my own");
    asked.says("Done.");
    d.until(|v| v["type"] == "turn_end");
    // The other one is held as its turn comes, and runs once the person chose a mode that asks and continued.
    d.until(|v| v["type"] == "queue" && v["held"] == "refused" && v["items"].as_array().is_some_and(|i| i.len() == 1));
    p.not_asked();
    d.say(&json!({"type": "mode", "mode": "ask"}));
    d.say(&json!({"type": "queue_continue"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "for after");
    asked.says("Done.");
    d.until(|v| v["type"] == "turn_end");
    d.say(&json!({"type": "quit"}));
    d.until(|v| v["type"] == "bye");
}

#[test]
fn a_terminal_holds_what_a_phone_queued_when_it_is_in_yolo() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let _asked = p.asked();
    d.phone(&json!({"type": "phone_send", "text": "for after", "key": "k3", "when": "after"}));
    d.named("queued");
    let session = d.session.clone();
    d.ends();
    let env: Vec<(String, String)> = [
        ("CODE_ARENA_HOME", p.home.path().display().to_string()),
        ("NO_COLOR", "1".into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("ARENA_URL", "http://127.0.0.1:9".into()),
        ("ARENA_API_KEY", "sk-test-only".into()),
        ("ARENA_PROJECT", "p-test".into()),
        ("ARENA_GATEWAY_URL", p.gateway.clone()),
        ("ARENA_MODEL", "qwen".into()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    let folder = p.folder.path().display().to_string();
    let args = ["chat", "/queued send", "--resume", &session, "--mode", "yolo", "-C", &folder].map(str::to_string);
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let mut pty =
        ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &env, others, 200, 40).expect("a terminal");
    let mut reader = pty.reader().expect("reader");
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    let (mut shown, end) = (String::new(), Instant::now() + LONG);
    // Its words may be broken over two lines.
    while !shown.split_whitespace().collect::<Vec<_>>().join(" ").contains("nothing from a phone begins in yolo mode") {
        assert!(Instant::now() < end, "{shown}");
        if let Ok(part) = rx.recv_timeout(Duration::from_millis(200)) {
            shown.push_str(&part);
        }
    }
    p.not_asked();
    pty.stop();
}
