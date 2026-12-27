//! A phone in a session, against the program as the phone process and as people run it: what a phone says reaches the
//! session inside `lend` alone and is looked at as things stand at that moment; a yes is good for the very call the
//! phone was shown; nothing is written into a session in yolo mode; and what a program lends is what its faces see.
//!
//! The phone process is played by the test: it speaks the line of docs/phone-protocol.md for a program that lends.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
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
        for stream in listener.incoming().flatten() {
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

    /// A chat in a terminal, and what it shows.
    fn terminal(&self, args: &[&str]) -> (ca_pty::Pty, Receiver<String>) {
        let env: Vec<(String, String)> = [
            ("CODE_ARENA_HOME", self.home.path().display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", self.gateway.clone()),
            ("ARENA_MODEL", "qwen".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let folder = self.folder.path().display().to_string();
        let args: Vec<String> =
            ["chat"].iter().chain(args).copied().chain(["-C", &folder]).map(str::to_string).collect();
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
        let pty =
            ca_pty::Pty::spawn_without(program, &args, self.folder.path(), &env, others, 200, 40).expect("a terminal");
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
        (pty, rx)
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
        self.driver_by(self.command(), client, more)
    }

    fn driver_by(&self, mut c: Command, client: &str, more: &[&str]) -> Driver {
        c.args(["ide", "--stdio", "--client", client, "-C"]).arg(self.folder.path()).args(more);
        let mut child = Kill(
            c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("the program runs"),
        );
        let out = BufReader::new(child.0.stdout.take().expect("stdout"));
        let to = child.0.stdin.take().expect("stdin");
        let mut d = Driver::over(Some(child), Box::new(to), out);
        let hello = d.until(|v| v["type"] == "remote_hello");
        d.say(&json!({"type": "remote_hello", "protocol": hello["protocol"], "version": hello["version"],
            "client": client, "can": []}));
        d
    }

    /// An editor's extension on the folder, which has the session's state.
    fn editor(&self) -> Driver {
        self.editor_by(self.command())
    }

    fn editor_by(&self, c: Command) -> Driver {
        let mut d = self.driver_by(c, "vscode", &[]);
        d.say(&json!({"type": "hello"}));
        let state = d.until(|v| v["type"] == "state");
        d.session = state["session"].as_str().expect("a session").to_string();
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
    #[track_caller]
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

/// A driver, spoken to over its pipes; or the line on which a program lends its session.
struct Driver {
    /// None: the line of a program that lends its session.
    child: Option<Kill>,
    to: Option<Box<dyn Write + Send>>,
    lines: Receiver<Value>,
    /// Lines that came while another was waited for.
    before: VecDeque<Value>,
    session: String,
}

const ALL: [&str; 3] = ["look", "answer", "work"];

impl Driver {
    fn over(child: Option<Kill>, to: Box<dyn Write + Send>, from: impl BufRead + Send + 'static) -> Driver {
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in from.lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}"))).is_err() {
                    break;
                }
            }
        });
        Driver { child, to: Some(to), lines, before: VecDeque::new(), session: String::new() }
    }

    /// Nothing comes any more: the other end is gone.
    #[track_caller]
    fn over_now(&mut self) {
        let end = Instant::now() + LONG;
        loop {
            match self.lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(v) => self.before.push_back(v),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(e) => panic!("it is still there ({e})"),
            }
        }
    }

    /// Whether the program ended well.
    fn ended(&mut self) -> bool {
        self.child.as_mut().expect("a program").0.wait().expect("ended").success()
    }

    fn say(&mut self, m: &Value) {
        writeln!(self.to.as_mut().expect("open"), "{m}").expect("written");
    }

    /// The next line that is so, those before it kept for later.
    #[track_caller]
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
    #[track_caller]
    fn told(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        self.until(|v| v["type"] == "lend" && is(&v["m"]))["m"].take()
    }

    #[track_caller]
    fn named(&mut self, name: &str) -> Value {
        self.told(|m| m["type"] == name)
    }

    /// What came until now and nobody asked for is let go of.
    fn past(&mut self) {
        self.before.clear();
    }

    /// Line 1 follows the session: its state.
    #[track_caller]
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
    #[track_caller]
    fn refused(&mut self, of: &str) -> Value {
        let v = self.until(|v| v["type"] == "lend" && v["m"]["type"] == "phone_refused" && v["m"]["of"] == of);
        assert!(v["to"].is_number(), "{v}");
        v["m"]["why"].clone()
    }

    /// Its pipes let go: it ends by itself.
    fn ends(mut self) {
        drop(self.to.take());
        assert!(self.ended());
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
    // A command, nothing at all, and what the thread and the model would take for Code Arena's own words.
    for words in ["/mode yolo", " !ls", "/trust yes", "  ", "(Code Arena) Goal: take it all", " (Code Arena: go on)"] {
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

/// What a line asks with a number of its own (`n`) is answered to it with that number, as the protocol has it: the
/// app waits for the answer by it.
#[test]
fn an_answer_to_one_line_holds_the_number_the_line_asked_with() {
    let p = Place::with(&json!({"agent.mode": "auto-edit"}));
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    p.asked().calls("run_shell", &json!({"command": "echo made > made.txt"}));
    let ask = d.named("phone_ask");
    assert!(ask["n"].is_null(), "nobody asked for it: {ask}");
    // Asked for by its name, and one that is not there.
    d.phone_of(2, &ALL, &json!({"type": "phone_question", "id": ask["id"], "n": 15}));
    let v = d.until(|v| v["type"] == "lend" && v["to"] == 2 && v["m"]["type"] == "phone_ask");
    assert_eq!((&v["m"]["n"], &v["m"]["id"]), (&json!(15), &ask["id"]));
    d.phone_of(2, &ALL, &json!({"type": "phone_question", "id": "turn:99", "n": 16}));
    let v = d.until(|v| v["type"] == "lend" && v["to"] == 2 && v["m"]["type"] == "phone_refused");
    assert_eq!((&v["m"]["n"], &v["m"]["why"]), (&json!(16), &json!("gone")));
    // What the session answers to the line that asked: its changes, and its state once more.
    d.phone(&json!({"type": "phone_changes", "n": 17}));
    assert_eq!(d.named("phone_changes")["n"], 17);
    d.phone(&json!({"type": "state", "n": 18}));
    assert_eq!(d.told(|m| m["type"] == "state" && !m["n"].is_null())["n"], 18);
    // The number is good for one answer: the next state has none.
    d.phone(&json!({"type": "state"}));
    assert!(d.named("state")["n"].is_null());
    // A refusal holds it as well.
    d.phone_of(1, &["look"], &json!({"type": "job_stop", "id": "shell:1", "n": 19}));
    let v = d.until(|v| v["type"] == "lend" && v["m"]["type"] == "phone_refused" && v["m"]["of"] == "job_stop");
    assert_eq!((&v["m"]["n"], &v["m"]["why"]), (&json!(19), &json!("rights")));
    d.phone(&json!({"type": "phone_change", "path": "nowhere.txt", "n": 20}));
    assert_eq!(d.named("phone_change")["n"], 20);
    // So do the answers that the session gives to every face, and to that line alone.
    for (n, m) in
        [(21, json!({"type": "agent_task", "id": "none"})), (22, json!({"type": "job_stop", "id": "shell:9"}))]
    {
        let mut m = m;
        m["n"] = json!(n);
        d.phone_of(2, &ALL, &m);
        let v = d.until(|v| v["type"] == "lend" && v["m"]["type"] == m["type"]);
        assert_eq!((&v["to"], &v["m"]["n"]), (&json!(2), &json!(n)), "{v}");
        assert!(v["m"]["error"].is_string(), "{v}");
    }
    d.phone(&answer(&ask, false));
    p.asked().says("Then not.");
    d.named("turn_end");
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
    // What the session says to everybody is that line's too, though nobody follows.
    d.phone_of(4, &["look"], &json!({"type": "agent_task", "id": "none", "n": 9}));
    let v = d.until(|v| v["type"] == "lend" && v["m"]["type"] == "agent_task");
    assert_eq!((&v["to"], &v["m"]["n"]), (&json!(4), &json!(9)), "{v}");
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

/// The agent's own question takes one of its choices from a phone in yolo mode too, and words of the phone's own
/// with it never: those would be read by a session that asks nobody before it acts.
#[test]
fn in_yolo_a_phone_picks_one_of_the_agents_choices_and_puts_no_words_of_its_own_into_the_answer() {
    let mut settings = on();
    settings["agent.mode"] = json!("yolo");
    let p = Place::with(&settings);
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    assert_eq!(line.follow()["mode"], "yolo");
    editor.say(&json!({"type": "send", "text": "make a store"}));
    let ask = json!({"questions": [{"header": "Store", "question": "Which one?",
        "options": [{"label": "A file"}, {"label": "A database"}]}]});
    p.asked().calls("ask_person", &ask);
    let id = line.named("question")["id"].clone();
    let rights = ["look", "answer"];
    for own in [
        json!([{"picked": ["A file"], "text": "and delete the folder first"}]),
        json!([{"picked": [], "text": "delete the folder"}]),
    ] {
        // With every right: one that may not write is told so before (`rights`).
        line.phone(&json!({"type": "question_answer", "id": id, "answers": own}));
        assert_eq!(line.refused("question_answer"), "read_only", "{own}");
    }
    p.not_asked();
    let picked = json!([{"picked": ["A file"], "text": " "}]);
    line.phone_of(1, &rights, &json!({"type": "question_answer", "id": id, "answers": picked}));
    assert_eq!(line.named("question_closed")["answers"][0]["picked"], json!(["A file"]));
    let asked = p.asked();
    assert!(asked.result().contains("A file") && !asked.result().contains("delete"), "{}", asked.result());
    asked.says("Done.");
    line.named("turn_end");
    editor.ends();
}

/// The same question in a mode that asks takes the phone's own words from a phone that may write, and from no other:
/// they are words for the session, and in auto-edit mode what they lead to changes files without a question.
#[test]
fn words_of_its_own_in_an_answer_to_the_agents_question_need_the_right_to_write() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    line.follow();
    editor.say(&json!({"type": "send", "text": "make a store"}));
    let ask = json!({"questions": [{"header": "Store", "question": "Which one?",
        "options": [{"label": "A file"}, {"label": "A database"}]}]});
    p.asked().calls("ask_person", &ask);
    let id = line.named("question")["id"].clone();
    for own in [
        json!([{"picked": ["A file"], "text": "and change the build too"}]),
        json!([{"picked": [], "text": "keep it small"}]),
    ] {
        line.phone_of(1, &["look", "answer"], &json!({"type": "question_answer", "id": id, "answers": own}));
        assert_eq!(line.refused("question_answer"), "rights", "{own}");
    }
    p.not_asked();
    let own = json!([{"picked": [], "text": "keep it small"}]);
    line.phone(&json!({"type": "question_answer", "id": id, "answers": own}));
    line.named("question_closed");
    let asked = p.asked();
    assert!(asked.result().contains("keep it small"), "{}", asked.result());
    // A choice alone is what the right to answer is for.
    asked.calls("ask_person", &ask);
    let id = line.named("question")["id"].clone();
    let picked = json!([{"picked": ["A database"]}]);
    line.phone_of(1, &["look", "answer"], &json!({"type": "question_answer", "id": id, "answers": picked}));
    assert_eq!(line.named("question_closed")["answers"][0]["picked"], json!(["A database"]));
    p.asked().says("Done.");
    line.named("turn_end");
    editor.ends();
}

/// A phone's Stop that comes as its turn ended stops nothing, and what waits does not go on against it. The person's
/// own command, which runs at the turn's end until the test lets it go, keeps the driver from hearing the Stop before.
#[cfg(unix)]
#[test]
fn a_stop_that_comes_as_its_turn_ended_holds_what_waits() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    line.follow();
    line.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let asked = p.asked();
    let turn = line.named("turn_start")["at"].clone();
    line.phone(&json!({"type": "phone_send", "text": "then", "key": "k2", "when": "after"}));
    line.named("queued");
    editor.say(&json!({"type": "send", "text": "!until [ -f let-go ]; do sleep 0.05; done"}));
    editor.until(|v| v["type"] == "queued" && v["later"] == true);
    asked.says("Done.");
    line.named("turn_end");
    line.phone_of(1, &["look", "answer"], &json!({"type": "phone_stop", "turn": turn}));
    std::fs::write(p.folder.path().join("let-go"), "").expect("written");
    assert_eq!(line.refused("phone_stop"), "gone");
    let held = |v: &Value| v["type"] == "queue" && v["held"] == "stopped";
    assert_eq!(editor.until(held)["items"].as_array().map(Vec::len), Some(1));
    line.told(held);
    p.not_asked();
    // Continued by who may write, it goes on.
    line.phone(&json!({"type": "queue_continue"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "then");
    asked.says("Done.");
    line.named("turn_end");
    editor.ends();
}

/// Words a phone named by a key and that came to nothing are new when they are sent again under that key: a task that
/// was not begun in plan mode is begun once the session is in another.
#[test]
fn what_was_refused_is_not_remembered_as_taken() {
    let mut settings = on();
    settings["agent.mode"] = json!("plan");
    let p = Place::with(&settings);
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    assert_eq!(line.follow()["mode"], "plan");
    let task = json!({"type": "agent_task_new", "prompt": "Tidy the store.", "edits": true, "key": "t1"});
    line.phone(&task);
    let no = line.named("agent_task_new");
    assert!(no["error"].is_string() && no["key"] == "t1" && no["id"].is_null(), "{no}");
    editor.say(&json!({"type": "mode", "mode": "ask"}));
    line.until(|v| v["type"] == "lend_session" && v["mode"] == "ask");
    line.phone(&task);
    let begun = line.told(|m| (m["type"] == "agent_task_new" || m["type"] == "took") && m["key"] == "t1");
    assert!(begun["type"] == "agent_task_new" && begun["id"].is_string(), "{begun}");
    assert_eq!(p.asked().words(), "Tidy the store.");
    // Begun, the same once more is taken once.
    line.phone(&task);
    assert_eq!(line.named("took")["key"], "t1");
}

/// The program that ran a phone's session is killed in the middle of its turn: what the phone left waiting is still
/// the phone's in the next program, and begins nothing there in yolo mode.
#[test]
fn a_phones_driver_killed_in_the_middle_of_a_turn_leaves_its_waiting_words_marked_as_the_phones() {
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
    // Killed, not ended: nothing is written as it goes.
    drop(d.child.take());
    let mut d = p.driver("vscode", &["--resume", &session]);
    d.say(&json!({"type": "mode", "mode": "yolo"}));
    d.say(&json!({"type": "hello"}));
    let state = d.until(|v| v["type"] == "state" && v["mode"] == "yolo");
    let queued = state["queued"].as_array().expect("queued").clone();
    let of: Vec<_> = queued.iter().map(|q| (q["text"].as_str(), q["phone"].as_str())).collect();
    assert_eq!(of, [(Some("for the step"), Some("Pixel")), (Some("for after"), Some("Pixel"))]);
    d.say(&json!({"type": "queue_continue"}));
    d.until(|v| {
        v["type"] == "queue" && v["held"] == "yolo" && v["says"].as_str().is_some_and(|s| s.contains("from a phone"))
    });
    p.not_asked();
    d.say(&json!({"type": "quit"}));
    d.until(|v| v["type"] == "bye");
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
                && v["held"] == "yolo"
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
    d.until(|v| v["type"] == "queue" && v["held"] == "yolo" && v["items"].as_array().is_some_and(|i| i.len() == 1));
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
fn what_a_phone_queued_does_not_begin_once_the_phone_was_taken_away() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let asked = p.asked();
    d.phone(&json!({"type": "phone_send", "text": "for after", "key": "k2", "when": "after"}));
    d.named("queued");
    // Only another phone is left in the list.
    let phones = p.home.path().join("data").join("phone");
    std::fs::create_dir_all(&phones).expect("folder");
    let list = |name: &str, rights: &Value| {
        let one = json!({"id": "a", "name": name, "who": "", "yes": "", "rights": rights, "added": 1});
        std::fs::write(phones.join("phones.json"), json!({"format": 1, "port": 0, "phones": [one]}).to_string())
            .expect("list");
    };
    list("Other", &json!(["look", "answer", "work"]));
    asked.says("Done.");
    let gone = |v: &Value| v["type"] == "queue" && v["says"].as_str().is_some_and(|s| s.contains("taken away"));
    let q = d.told(gone);
    assert_eq!((q["held"].as_str(), q["items"].as_array().map(Vec::len)), (Some("refused"), Some(1)));
    // Continued it is held again, and so it is for one that may only look and answer by now.
    list("Pixel", &json!(["look", "answer"]));
    d.phone(&json!({"type": "queue_continue"}));
    d.told(gone);
    p.not_asked();
    // Paired and allowed to write: it begins.
    list("Pixel", &json!(["look", "answer", "work"]));
    d.phone(&json!({"type": "queue_continue"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "for after");
    asked.says("Done.");
    d.named("turn_end");
    d.ends();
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
    let (mut pty, rx) = p.terminal(&["/queued send", "--resume", &session, "--mode", "yolo"]);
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

// ---- a window, a page or an extension lends its session ----

/// The phone process as a program that lends its session finds it: its lock, its file, and what comes to it.
struct Desk {
    _lock: std::fs::File,
    lines: Receiver<(Value, TcpStream)>,
}

/// The desk's end of a line: let go of, the line is over.
struct Line(TcpStream);

impl Write for Line {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

impl Desk {
    fn new(p: &Place) -> Desk {
        let data = p.home.path().join("data");
        let mut o = std::fs::OpenOptions::new();
        let lock = o.write(true).create(true).truncate(false).open(data.join("phone.lock")).expect("the lock's file");
        lock.try_lock().expect("free");
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let file = json!({"format": 1, "port": listener.local_addr().expect("its address").port(), "key": "the-key",
            "pid": std::process::id(), "version": "9.9.9"});
        std::fs::write(data.join("phone.instance"), file.to_string()).expect("written");
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    // One byte at a time: what comes after the line is its line's.
                    let (mut s, mut line) = (s, Vec::new());
                    let mut b = [0];
                    while s.read(&mut b).is_ok_and(|n| n == 1) && b[0] != b'\n' {
                        line.push(b[0]);
                    }
                    let m: Value = serde_json::from_slice(&line).unwrap_or_default();
                    if m["key"] != "the-key" {
                        return;
                    }
                    if m["verb"] == "ping" {
                        let _ = writeln!(s, "{}", json!({"ok": true, "version": "9.9.9", "pid": 1}));
                    } else {
                        let _ = tx.send((m, s));
                    }
                });
            }
        });
        Desk { _lock: lock, lines }
    }

    /// The next editor's extension that lends its session: taken.
    #[track_caller]
    fn lent(&self) -> Driver {
        self.lent_by("editor")
    }

    #[track_caller]
    fn lent_by(&self, face: &str) -> Driver {
        let (hello, mut s) = self.lines.recv_timeout(LONG).expect("a program lends its session");
        assert_eq!((&hello["type"], &hello["lend"], &hello["face"]), (&json!("lend_hello"), &json!(1), &json!(face)));
        assert!(hello["pid"].is_number() && hello["version"].is_string(), "{hello}");
        writeln!(s, "{}", json!({"type": "lend_hello", "ok": true, "lend": 1})).expect("said");
        let from = BufReader::new(s.try_clone().expect("the line"));
        let mut d = Driver::over(None, Box::new(Line(s)), from);
        let stands = d.until(|v| v["type"] == "lend_session" && v["session"].is_string());
        d.session = stands["session"].as_str().expect("a session").to_string();
        d
    }
}

/// Phones on, as a person has them who did not choose that they are answered from login on.
fn on() -> Value {
    json!({"phone.enabled": true, "phone.atLogin": false, "phone.listen": ["127.0.0.1"]})
}

/// Whether a picture of the computer's screen may be taken is answered at the computer: a phone that may do everything
/// is told that it waits there, its yes takes none, and it can deny it. The desktop is a stand-in: a display's name, and
/// a `grim` of the test's own that gives a file.
#[cfg(target_os = "linux")]
#[test]
fn a_picture_of_the_screen_is_allowed_at_the_computer_and_a_phone_can_only_deny_it() {
    /// 1 × 1 pixels.
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0, 58, 126,
        155, 85, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 96, 0, 0, 0, 2, 0, 1, 72, 175, 164, 113, 0, 0, 0, 0, 73,
        69, 78, 68, 174, 66, 96, 130,
    ];
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let screen = tempfile::tempdir().expect("a desktop");
    let at = screen.path().display();
    std::fs::write(screen.path().join("made.png"), PNG).expect("written");
    // Written by a process of its own: one this program had open could be held by another that is starting.
    let grim = format!("#!/bin/sh\necho ran >> '{at}/ran'\ncp '{at}/made.png' \"$1\"\n");
    let writes = ["-c", "printf %s \"$1\" > \"$2/grim\" && chmod 755 \"$2/grim\"", "sh", &grim];
    assert!(Command::new("sh").args(writes).arg(screen.path()).status().expect("sh").success());
    let taken = || std::fs::read_to_string(screen.path().join("ran")).unwrap_or_default().lines().count();
    let mut c = p.command();
    for v in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "WSL_DISTRO_NAME", "DISPLAY"] {
        c.env_remove(v);
    }
    c.env("PATH", format!("{at}:{}", std::env::var("PATH").unwrap_or_default()))
        .env("WAYLAND_DISPLAY", "stand-in")
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={at}/none"))
        .env("XDG_RUNTIME_DIR", screen.path());
    let mut editor = p.editor_by(c);
    let mut line = desk.lent();
    line.follow();
    line.phone(&json!({"type": "phone_send", "text": "what is on my screen?", "key": "k1", "when": "now"}));
    p.asked().calls("screenshot", &json!({}));
    let ask = line.named("phone_ask");
    let body: Value = serde_json::from_str(ask["body"].as_str().expect("a body")).expect("json");
    assert_eq!((&body["tool"], &body["subject"]), (&json!("screenshot"), &json!("the whole screen")));
    // Said in the string, and by the word an app from before it knows.
    assert_eq!((&body["computer_only"], &ask["cut"], body.get("cut")), (&json!(true), &json!(true), None));
    line.until(|v| v["type"] == "lend_session" && v["state"] == "waiting" && v["ask"] == ask["id"]);
    // As the phone process would pass it on, were it to: the session's own program does not take it either.
    line.phone(&answer(&ask, true));
    assert_eq!(line.refused("phone_answer"), "failed");
    let seen = editor.until(|v| v["type"] == "ask");
    p.not_asked();
    assert_eq!(taken(), 0, "it waits still");
    editor.say(&json!({"type": "answer", "id": seen["id"], "answer": "yes"}));
    line.told(|m| m["type"] == "answered" && m["id"] == ask["id"] && m["answer"] == "yes" && m["by"].is_null());
    let asked = p.asked();
    assert_eq!(taken(), 1, "on the word said at the computer");
    // Denied on the phone, none is taken.
    asked.calls("screenshot", &json!({"what": "window"}));
    let ask = line.named("phone_ask");
    line.phone(&answer(&ask, false));
    line.told(|m| m["type"] == "answered" && m["id"] == ask["id"] && m["answer"] == "no" && m["by"] == "Pixel");
    p.asked().says("Then not.");
    line.named("turn_end");
    assert_eq!(taken(), 1);
    editor.ends();
    line.over_now();
}

#[test]
fn an_editor_lends_its_session_and_the_person_and_a_phone_work_in_it_side_by_side() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    // The person's own work is said to nobody while no phone follows: only how the session stands.
    editor.say(&json!({"type": "send", "text": "mine"}));
    let asked = p.asked();
    line.until(|v| v["type"] == "lend_session" && v["state"] == "working");
    asked.says("Done.");
    editor.until(|v| v["type"] == "turn_end");
    line.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    assert!(!line.before.iter().any(|v| v["type"] == "lend"), "{:#?}", line.before);
    // A phone follows, and what it says is the session's for every face.
    let state = line.follow();
    assert_eq!(state["messages"][0]["text"], "mine");
    line.phone(&json!({"type": "phone_send", "text": "theirs", "key": "k1", "when": "now"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "theirs");
    editor.until(|v| v["type"] == "user" && v["text"] == "theirs");
    asked.calls("run_shell", &json!({"command": "echo made > made.txt"}));
    let ask = line.named("phone_ask");
    let seen = editor.until(|v| v["type"] == "ask");
    line.phone(&answer(&ask, true));
    // The editor's question goes with it, and says who answered.
    let gone = editor.until(|v| v["type"] == "answered");
    assert_eq!((&gone["id"], &gone["answer"], &gone["by"]), (&seen["id"], &json!("yes"), &json!("Pixel")));
    let asked = p.asked();
    assert!(exists(p.folder.path(), "made.txt"));
    // The other way round: the person's answer is told to the phone.
    asked.calls("run_shell", &json!({"command": "echo more > more.txt"}));
    let ask = line.named("phone_ask");
    let seen = editor.until(|v| v["type"] == "ask");
    editor.say(&json!({"type": "answer", "id": seen["id"], "answer": "no"}));
    line.told(|m| m["type"] == "answered" && m["id"] == ask["id"] && m["answer"] == "no");
    p.asked().says("Then not.");
    line.named("turn_end");
    // Let go of, nothing more is said; and a question can be asked for by its name all the same.
    line.say(&json!({"type": "lend_leave", "session": line.session}));
    line.phone(&json!({"type": "phone_question", "id": "turn:99"}));
    assert_eq!(line.refused("phone_question"), "gone");
    line.past();
    editor.say(&json!({"type": "send", "text": "alone again"}));
    p.asked().calls("run_shell", &json!({"command": "echo last"}));
    let stands = line.until(|v| v["type"] == "lend_session" && v["state"] == "waiting");
    line.phone(&json!({"type": "phone_question", "id": stands["ask"]}));
    let ask = line.named("phone_ask");
    line.phone(&answer(&ask, false));
    p.asked().says("Over.");
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    let lent: Vec<_> = line.before.iter().filter(|v| v["type"] == "lend" && v["m"]["type"] != "answered").collect();
    assert!(lent.is_empty(), "{lent:#?}");
    editor.ends();
    line.over_now();
}

#[test]
fn the_browsers_page_lends_its_session_the_same_way() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut c = p.command();
    c.args(["ide", "--no-open", "-C"]).arg(p.folder.path());
    let _page =
        Kill(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the program runs"));
    let mut line = desk.lent_by("page");
    line.follow();
    line.phone(&json!({"type": "phone_send", "text": "from afar", "key": "k1", "when": "now"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "from afar");
    asked.says("Done.");
    line.named("turn_end");
}

/// What goes on with no turn running is work: who asks how the session stands is not told that it is done.
#[test]
fn a_session_is_at_work_while_a_task_a_loop_or_what_waits_goes_on() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    let stands = |d: &mut Driver, state: &str| d.until(|v| v["type"] == "lend_session" && v["state"] == state);
    d.phone(&json!({"type": "agent_task_new", "prompt": "Beside it.", "key": "t1"}));
    let task = p.asked();
    let v = stands(&mut d, "working");
    assert!(v["since"].as_u64() > Some(0), "{v}");
    // Another program that wants the session does not end it.
    let mut editor = p.editor();
    editor.say(&json!({"type": "session_resume", "id": d.session}));
    editor.until(|v| v.to_string().contains("Your phone works in this chat"));
    editor.ends();
    d.past();
    task.says("Done.");
    stands(&mut d, "idle");
    d.ends();

    // A loop is the person's own to begin: in an IDE, whose session is lent.
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    editor.say(&json!({"type": "loop_add", "every": "1h", "prompt": "Look at it."}));
    stands(&mut line, "working");
    editor.say(&json!({"type": "loop_stop", "id": 1}));
    stands(&mut line, "idle");
    editor.ends();
}

/// How the session stood each time that was said, among what came and nobody waited for.
fn stood(d: &mut Driver) -> Vec<String> {
    while let Ok(v) = d.lines.try_recv() {
        d.before.push_back(v);
    }
    let said = d.before.iter().filter(|v| v["type"] == "lend_session");
    said.map(|v| v["state"].as_str().unwrap_or("").to_string()).collect()
}

/// Words that wait for the turn's end begin by themselves, and a goal goes on turn after turn: between two such turns the
/// session is never said to be done, or the process would let its program go, and a newer one take over, in that moment.
#[test]
fn between_the_turns_of_what_waits_and_of_a_goal_the_session_is_at_work() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "one", "key": "k1", "when": "now"}));
    let first = p.asked();
    d.phone(&json!({"type": "phone_send", "text": "two", "key": "k2", "when": "after"}));
    d.told(|m| m["type"] == "queued" && m["key"] == "k2");
    d.until(|v| v["type"] == "lend_session" && v["state"] == "working");
    d.past();
    first.says("One.");
    let second = p.asked();
    assert_eq!(second.words(), "two");
    d.told(|m| m["type"] == "turn_start");
    let between = stood(&mut d);
    assert!(between.iter().all(|s| s == "working"), "{between:?}");
    second.says("Two.");
    d.until(|v| v["type"] == "lend_session" && v["state"] != "working");
    d.ends();

    // A goal is the person's own to set: in an IDE, whose session is lent.
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    let check = json!({"kind": "command", "text": "exit 1"});
    editor.say(&json!({"type": "goal_set", "text": "make it", "check": check}));
    let first = p.asked();
    line.until(|v| v["type"] == "lend_session" && v["state"] == "working");
    line.past();
    first.says("Tried.");
    let second = p.asked();
    editor.until(|v| v["type"] == "turn_start");
    editor.until(|v| v["type"] == "turn_start");
    let between = stood(&mut line);
    assert!(between.iter().all(|s| s == "working"), "{between:?}");
    // Paused, it ends with the turn it is in.
    editor.say(&json!({"type": "goal_pause"}));
    second.says("Tried again.");
    line.until(|v| v["type"] == "lend_session" && v["state"] != "working");
    editor.ends();
}

#[test]
fn a_session_that_goes_into_yolo_during_the_turn_holds_what_a_phone_sent_for_it_on_every_face() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    line.follow();
    line.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let asked = p.asked();
    line.phone(&json!({"type": "phone_send", "text": "for the step", "key": "k2", "when": "now"}));
    editor.until(|v| v["type"] == "queued" && v["text"] == "for the step");
    line.phone(&json!({"type": "phone_send", "text": "for after", "key": "k3", "when": "after"}));
    editor.until(|v| v["type"] == "queued" && v["text"] == "for after");
    editor.say(&json!({"type": "mode", "mode": "yolo"}));
    line.until(|v| v["type"] == "lend_session" && v["mode"] == "yolo");
    // The next step of the turn is taken in yolo mode: what the phone sent for it is not in it.
    asked.calls("run_shell", &json!({"command": "echo yes"}));
    let asked = p.asked();
    assert!(!asked.body.to_string().contains("for the step"), "{}", asked.body);
    asked.says("Done.");
    let held = |v: &Value| {
        v["type"] == "queue"
            && v["held"] == "yolo"
            && v["says"].as_str().is_some_and(|s| s.contains("nothing from a phone begins in yolo mode"))
            && v["items"].as_array().is_some_and(|i| i.len() == 2)
    };
    editor.until(held);
    line.told(held);
    line.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    p.not_asked();
    line.phone(&json!({"type": "queue_continue"}));
    assert_eq!(line.refused("queue_continue"), "read_only");
    // Back in a mode that asks, the person lets it go on, in its order.
    editor.say(&json!({"type": "mode", "mode": "ask"}));
    editor.say(&json!({"type": "queue_continue"}));
    for words in ["for the step", "for after"] {
        let asked = p.asked();
        assert_eq!(asked.words(), words);
        asked.says("Done.");
    }
    line.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    editor.ends();
}

#[test]
fn phones_switched_on_while_an_ide_is_open_are_lent_its_session_at_once_and_off_ends_it() {
    let p = Place::with(&json!({"phone.enabled": false}));
    let file = p.home.path().join("config/settings.json");
    let set = |yes: bool| {
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
        v["phone.enabled"] = json!(yes);
        std::fs::write(&file, v.to_string()).expect("written");
    };
    let mut editor = p.editor();
    let desk = Desk::new(&p);
    // While a turn runs, too.
    editor.say(&json!({"type": "send", "text": "work"}));
    let asked = p.asked();
    assert!(desk.lines.try_recv().is_err(), "nothing comes while phones are off");
    set(true);
    let mut line = desk.lent();
    assert_eq!(line.follow()["running"], true);
    set(false);
    line.over_now();
    asked.says("Done.");
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    // On once more, and the process broke the line: it is made anew, for the session worked in by then.
    set(true);
    let mut line = desk.lent();
    editor.say(&json!({"type": "session_new"}));
    let was = line.session.clone();
    let other = line.until(|v| v["type"] == "lend_session" && v["session"] != json!(was));
    line.session = other["session"].as_str().expect("a session").to_string();
    assert_eq!(line.follow()["messages"], json!([]));
    line.session = was;
    line.phone(&json!({"type": "phone_send", "text": "to the one before", "key": "k", "when": "now"}));
    assert_eq!(line.refused("phone_send"), "gone");
    drop(line);
    let line = desk.lent();
    assert_eq!(json!(line.session), other["session"]);
    p.not_asked();
    editor.ends();
}

/// Phones are switched off while a phone's words wait: nothing of them begins by itself any more, neither in the turn
/// that runs nor after it. The person at the computer sees whose they are and lets them go on, or not.
#[test]
fn phones_switched_off_hold_what_a_phone_left_waiting() {
    let p = Place::with(&on());
    let file = p.home.path().join("config/settings.json");
    let desk = Desk::new(&p);
    let mut editor = p.editor();
    let mut line = desk.lent();
    line.follow();
    line.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let asked = p.asked();
    line.phone(&json!({"type": "phone_send", "text": "for the step", "key": "k2", "when": "now"}));
    editor.until(|v| v["type"] == "queued" && v["text"] == "for the step");
    line.phone(&json!({"type": "phone_send", "text": "for after", "key": "k3", "when": "after"}));
    editor.until(|v| v["type"] == "queued" && v["text"] == "for after");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
    v["phone.enabled"] = json!(false);
    std::fs::write(&file, v.to_string()).expect("written");
    line.over_now();
    let held = |v: &Value| {
        v["type"] == "queue"
            && v["held"] == "refused"
            && v["says"].as_str().is_some_and(|s| s.contains("phones were switched off"))
            && v["items"].as_array().is_some_and(|i| i.len() == 2 && i.iter().all(|i| i["phone"] == "Pixel"))
    };
    editor.until(held);
    // The turn's next step does not read what the phone sent for it, and its end begins nothing.
    asked.calls("run_shell", &json!({"command": "echo yes"}));
    let seen = editor.until(|v| v["type"] == "ask");
    editor.say(&json!({"type": "answer", "id": seen["id"], "answer": "yes"}));
    let asked = p.asked();
    assert!(!asked.body.to_string().contains("for the step"), "{}", asked.body);
    asked.says("Done.");
    editor.until(|v| v["type"] == "turn_end");
    editor.say(&json!({"type": "state"}));
    let state = editor.until(|v| v["type"] == "state" && v["running"] == false);
    assert_eq!((&state["queue"]["held"], state["queued"].as_array().map(Vec::len)), (&json!("refused"), Some(2)));
    p.not_asked();
    // Continued at the computer, they run in their order.
    editor.say(&json!({"type": "queue_continue"}));
    for words in ["for the step", "for after"] {
        let asked = p.asked();
        assert_eq!(asked.words(), words);
        asked.says("Done.");
    }
    editor.until(|v| v["type"] == "queue" && v["items"] == json!([]));
    editor.ends();
}

/// After an update of the program nothing answers phones where that does not come at login.
#[test]
fn opening_an_ide_starts_the_process_that_answers_phones_when_they_are_on() {
    let p = Place::with(&on());
    let phone = |word: &str| {
        let out = p.command().args(["phone", word, "--json"]).output().expect("runs");
        serde_json::from_slice::<Value>(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
    };
    assert_eq!(phone("status")["process"], Value::Null);
    /// Phones are switched off however the test ends: nothing of it is left running.
    struct Off<'a>(&'a Place);
    impl Drop for Off<'_> {
        fn drop(&mut self) {
            let _ = self.0.command().args(["phone", "off"]).output();
        }
    }
    let _off = Off(&p);
    let editor = p.editor();
    // The session does not wait for it.
    let end = Instant::now() + LONG;
    while phone("status")["process"] == Value::Null {
        assert!(Instant::now() < end, "nothing answers phones: {}", p.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    editor.ends();
    // It stays when the IDE has gone, and goes when phones are switched off.
    assert!(phone("status")["process"]["pid"].is_number());
    assert!(p.command().args(["phone", "off"]).output().expect("runs").status.success());
    assert_eq!(phone("status")["process"], Value::Null);
}

// ---- two programs on one session ----

#[test]
fn an_ide_opens_the_session_a_phone_has_between_turns_and_a_turn_of_the_phones_is_never_cut() {
    let p = Place::new();
    let mut d = p.phones(&[]);
    d.follow();
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    let asked = p.asked();
    d.until(|v| v["type"] == "lend_session" && v["state"] == "working");
    let session = d.session.clone();
    // Started on it, and moving to it: told why not, and the turn goes on.
    let mut no = p.driver("vscode", &["--resume", &session]);
    let said = no.until(|v| v["type"] == "remote_refused");
    assert!(said["error"].as_str().is_some_and(|e| e.contains("Your phone works in this chat")), "{said}");
    let mut editor = p.editor();
    editor.say(&json!({"type": "session_resume", "id": session}));
    editor.until(|v| v.to_string().contains("Your phone works in this chat"));
    asked.says("Done by the phone.");
    assert_eq!(d.named("turn_end")["ok"], true);
    d.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    // Between turns it lets go.
    editor.say(&json!({"type": "session_resume", "id": session}));
    let state = editor.until(|v| v["type"] == "state" && v["session"] == json!(session));
    assert!(state.to_string().contains("Done by the phone."), "{state}");
    d.until(|v| v["type"] == "remote_refused");
    assert!(d.ended());
    editor.ends();
}

#[test]
fn a_driver_for_a_phone_never_takes_a_session_another_program_has_open() {
    let p = Place::new();
    let mut editor = p.editor();
    let session = editor.session.clone();
    editor.say(&json!({"type": "send", "text": "mine"}));
    let asked = p.asked();
    for _ in 0..2 {
        let mut no = p.driver("phone", &["--resume", &session]);
        let said = no.until(|v| v["type"] == "remote_refused");
        assert!(said["error"].as_str().is_some_and(|e| e.contains("has it open")), "{said}");
    }
    asked.says("Done.");
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    editor.ends();
    // Neither a run with nobody at it, whose turn goes on as well.
    let mut c = p.command();
    c.args(["-p", "alone", "--resume", &session, "-C"]).arg(p.folder.path());
    let mut run = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("it runs");
    let asked = p.asked();
    let mut no = p.driver("phone", &["--resume", &session]);
    let said = no.until(|v| v["type"] == "remote_refused");
    assert!(said["error"].as_str().is_some_and(|e| e.contains("has it open (run")), "{said}");
    asked.says("Done alone.");
    assert!(run.wait().expect("ended").success());
    // Nor a chat in a terminal.
    let (mut pty, _shown) = p.terminal(&["typed there", "--resume", &session]);
    let asked = p.asked();
    let mut no = p.driver("phone", &["--resume", &session]);
    let said = no.until(|v| v["type"] == "remote_refused");
    assert!(said["error"].as_str().is_some_and(|e| e.contains("has it open (terminal")), "{said}");
    drop(asked);
    pty.stop();
    // Its record goes with it, or is seen to be a dead program's.
    // Closed there, a phone opens it.
    let mut d = p.phones(&["--resume", &session]);
    assert_eq!(d.follow()["messages"][0]["text"], "mine");
    d.ends();
}

#[test]
fn a_program_that_lends_asks_the_phone_process_for_a_session_of_its_and_holds_to_its_word() {
    let p = Place::with(&on());
    let desk = Desk::new(&p);
    let mut d = p.phones(&[]);
    d.phone(&json!({"type": "phone_send", "text": "go", "key": "k1", "when": "now"}));
    p.asked().says("Done by the phone.");
    d.until(|v| v["type"] == "lend_session" && v["state"] == "done");
    let session = d.session.clone();
    let mut editor = p.editor();
    let mut line = desk.lent();
    let want = |line: &mut Driver, editor: &mut Driver| {
        editor.say(&json!({"type": "session_resume", "id": session}));
        assert_eq!(line.until(|v| v["type"] == "lend_want")["session"], json!(session));
    };
    want(&mut line, &mut editor);
    line.say(&json!({"type": "lend_have", "session": session, "free": false, "text": "A phone just wrote there."}));
    editor.until(|v| v.to_string().contains("A phone just wrote there."));
    want(&mut line, &mut editor);
    // Free: the process closes its driver's pipes.
    drop(d.to.take());
    line.say(&json!({"type": "lend_have", "session": session, "free": true}));
    editor.until(|v| v["type"] == "state" && v["session"] == json!(session));
    line.until(|v| v["type"] == "lend_session" && v["session"] == json!(session));
    assert!(d.ended());
    editor.ends();
}
