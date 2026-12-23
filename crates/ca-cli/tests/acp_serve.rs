//! `code-arena acp` as an editor starts it: the program itself, spoken to by a scripted client of the Agent Client
//! Protocol, with a mock server for the model. No editor is run here. Every line of the standard output is read as a
//! message of the protocol, so one that is anything else fails the test it comes in.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Long past what anything here takes: a wait this long is a failure, never a pace.
const WAIT: Duration = Duration::from_secs(90);

/// What the model answers a request with, by the last of its messages: what is asked, or a call's result.
type Answers = Box<dyn Fn(&Value) -> Reply + Send + Sync>;

enum Reply {
    Say(&'static str),
    Call(&'static str, Value),
    /// An answer that does not come while the test runs.
    Never,
}

struct Model(Answers);

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let (event, late) = match (self.0)(&last) {
            Reply::Say(t) => (json!({"choices": [{"delta": {"content": t}, "finish_reason": "stop"}]}), false),
            Reply::Call(name, args) => {
                let id = format!("call_{}", body["messages"].as_array().map_or(0, Vec::len));
                let call = json!([{"index": 0, "id": id, "function": {"name": name, "arguments": args.to_string()}}]);
                (json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}), false)
            }
            Reply::Never => (json!({}), true),
        };
        let t = ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"));
        if late { t.set_delay(Duration::from_secs(600)) } else { t }
    }
}

async fn model(answers: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> MockServer {
    let gw = MockServer::start().await;
    let models = json!({"data": [{"id": "qwen"}]});
    Mock::given(path("/v1/models")).respond_with(ResponseTemplate::new(200).set_body_json(models)).mount(&gw).await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model(Box::new(answers))).mount(&gw).await;
    gw
}

/// Calls `name` when asked anything, and says "Done." once it has the call's result.
fn calls_once(name: &'static str, args: Value) -> impl Fn(&Value) -> Reply + Send + Sync {
    move |last| if last["role"] == "tool" { Reply::Say("Done.") } else { Reply::Call(name, args.clone()) }
}

/// The requests for an answer the model was sent, as text.
async fn sent(gw: &MockServer) -> String {
    let all = gw.received_requests().await.unwrap_or_default();
    let chats = all.iter().filter(|r| r.url.path() == "/v1/chat/completions");
    chats.map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect::<Vec<_>>().join("\n")
}

struct Place {
    home: tempfile::TempDir,
    _folder: tempfile::TempDir,
    /// The session's folder, as the program names it.
    root: PathBuf,
}

/// A folder, and a home with no server and no sync; a turn whose plan is not done ends all the same.
fn place() -> Place {
    place_with(json!({}))
}

/// The same, with `more` in the person's settings.
fn place_with(more: Value) -> Place {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off", "agent.persistence": false});
    settings.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    Place { home, _folder: folder, root }
}

/// The program with a home of its own, on the model at `gateway` (none: not signed in to anything).
fn program(at: &Place, gateway: Option<&str>) -> Command {
    let host_home = at.home.path().join("host-home");
    std::fs::create_dir_all(&host_home).expect("host home");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", at.home.path()).env("HOME", &host_home).env("USERPROFILE", &host_home);
    c.env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in [
        "ARENA_MCP_URL",
        "CODE_ARENA_MODE",
        "ARENA_URL",
        "ARENA_API_KEY",
        "ARENA_GATEWAY_URL",
        "ARENA_CA_CERT",
        "ARENA_MODEL",
        "SSL_CERT_FILE",
    ] {
        c.env_remove(v);
    }
    if let Some(g) = gateway {
        c.env("ARENA_MODEL", "qwen").env("ARENA_PROJECT", "p-test").env("ARENA_URL", "https://arena.example");
        c.env("ARENA_API_KEY", "sk-test-only").env("ARENA_GATEWAY_URL", g);
    }
    c
}

/// The scripted client, and the program it started.
struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Value>,
    said: Arc<Mutex<String>>,
    next: u64,
    /// Every message read, for what came before the one waited for.
    seen: Vec<Value>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    fn start(at: &Place, gateway: Option<&str>, more: &[&str]) -> Client {
        let mut c = program(at, gateway);
        c.arg("acp").args(more).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().expect("runs");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                // A line that is no message is passed on as a string, which `read` fails on.
                let v = serde_json::from_str::<Value>(&l).ok().filter(|v| v["jsonrpc"] == "2.0");
                if tx.send(v.unwrap_or(Value::String(l))).is_err() {
                    break;
                }
            }
        });
        let said = Arc::new(Mutex::new(String::new()));
        let keep = said.clone();
        std::thread::spawn(move || {
            for l in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Ok(mut s) = keep.lock() {
                    s.push_str(&l);
                    s.push('\n');
                }
            }
        });
        let stdin = child.stdin.take();
        Client { child, stdin, lines, said, next: 0, seen: vec![] }
    }

    /// Started, and `initialize` answered.
    fn begun(at: &Place, gateway: &str) -> Client {
        let mut c = Client::start(at, Some(gateway), &[]);
        let hello = c.ask("initialize", json!({"protocolVersion": 1, "clientCapabilities": {}}));
        assert_eq!(hello["result"]["protocolVersion"], 1, "{hello}");
        c
    }

    fn line(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().expect("open");
        writeln!(stdin, "{text}").expect("write");
        stdin.flush().expect("flush");
    }

    /// A request sent: its number.
    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let v = json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        self.line(&v.to_string());
        self.next
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.line(&json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string());
    }

    fn until(&mut self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let v = self.lines.recv_timeout(WAIT).unwrap_or_else(|e| {
                let last = &self.seen[self.seen.len().saturating_sub(20)..];
                let read: Vec<String> = last.iter().map(|v| v.to_string().chars().take(400).collect()).collect();
                panic!("no {what} ({e}); read: {read:#?}; stderr: {}", self.stderr());
            });
            assert!(v.is_object(), "not a message on the standard output: {v}");
            self.seen.push(v.clone());
            if is(&v) {
                return v;
            }
        }
    }

    fn answer(&mut self, id: u64) -> Value {
        self.until(&format!("answer to {id}"), |v| v["id"] == id && v.get("method").is_none())
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        self.answer(id)
    }

    fn new_session(&mut self, root: &Path) -> String {
        let v = self.ask("session/new", json!({"cwd": root, "mcpServers": []}));
        v["result"]["sessionId"].as_str().unwrap_or_else(|| panic!("{v}; {}", self.stderr())).to_string()
    }

    fn prompt(&mut self, session: &str, text: &str) -> u64 {
        self.send("session/prompt", json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}))
    }

    /// The question before a call.
    fn question(&mut self) -> Value {
        self.until("question", |v| v["method"] == "session/request_permission")
    }

    fn choose(&mut self, question: &Value, option: &str) {
        let v = json!({"jsonrpc": "2.0", "id": question["id"],
            "result": {"outcome": {"outcome": "selected", "optionId": option}}});
        self.line(&v.to_string());
    }

    /// The updates of one kind read so far.
    fn updates(&self, kind: &str) -> Vec<Value> {
        let all = self.seen.iter().map(|v| &v["params"]["update"]);
        all.filter(|u| u["sessionUpdate"] == kind).cloned().collect()
    }

    fn text_of(&self, kind: &str) -> String {
        self.updates(kind).iter().filter_map(|u| u["content"]["text"].as_str()).collect()
    }

    fn stderr(&self) -> String {
        self.said.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// The program ends by itself: its exit code, once all it wrote is read.
    fn ended(&mut self) -> Option<i32> {
        let end = std::time::Instant::now() + WAIT;
        while std::time::Instant::now() < end {
            if let Some(s) = self.child.try_wait().expect("wait") {
                while let Ok(v) = self.lines.recv_timeout(WAIT) {
                    assert!(v.is_object(), "not a message on the standard output: {v}");
                    self.seen.push(v);
                }
                return s.code();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it still runs; stderr: {}", self.stderr());
    }
}

fn code(v: &Value) -> i64 {
    v["error"]["code"].as_i64().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn another_version_is_answered_with_ours_and_what_cannot_be_read_ends_nothing() {
    let at = place();
    let gw = model(|_| Reply::Say("Hello.")).await;
    let mut c = Client::start(&at, Some(&gw.uri()), &[]);
    let early = c.ask("session/new", json!({"cwd": at.root, "mcpServers": []}));
    assert_eq!(code(&early), -32600, "{early}");
    let none = c.ask("initialize", json!({}));
    assert_eq!(code(&none), -32602, "{none}");
    let hello = c.ask("initialize", json!({"protocolVersion": 7}));
    assert_eq!(hello["result"]["protocolVersion"], 1);
    let can = &hello["result"]["agentCapabilities"];
    assert_eq!((&can["loadSession"], &can["promptCapabilities"]["audio"]), (&json!(true), &json!(false)));
    c.line("{not json");
    assert_eq!(code(&c.until("error", |v| v["id"].is_null() && v["error"].is_object())), -32700);
    c.line("[]");
    assert_eq!(code(&c.until("error", |v| v["id"].is_null() && v["error"].is_object())), -32600);
    // A notice nobody knows, and an answer to a question nobody asked, are passed over.
    c.notify("$/unknown", json!({}));
    c.line(&json!({"jsonrpc": "2.0", "id": 99, "result": {}}).to_string());
    let unknown = c.ask("session/no_such", json!({}));
    assert_eq!(code(&unknown), -32601, "{unknown}");
    for (method, params) in [
        ("session/new", json!({"cwd": "relative/folder", "mcpServers": []})),
        ("session/new", json!({"cwd": at.root.join("not-there"), "mcpServers": []})),
        ("session/load", json!({"cwd": at.root, "sessionId": "no-such", "mcpServers": []})),
        ("session/prompt", json!({"sessionId": "no-such", "prompt": []})),
        ("session/set_mode", json!({"sessionId": "no-such", "modeId": "ask"})),
    ] {
        let v = c.ask(method, params);
        assert_eq!(code(&v), -32602, "{method}: {v}");
    }
    // A prompt sent right behind a load that fails finds no session either, whenever it is read.
    let load = c.send("session/load", json!({"cwd": at.root, "sessionId": "gone", "mcpServers": []}));
    let prompt = c.prompt("gone", "hi");
    let (mut loaded, mut prompted) = (None, None);
    while loaded.is_none() || prompted.is_none() {
        let v = c.until("both answers", |v| v.get("method").is_none() && (v["id"] == load || v["id"] == prompt));
        if v["id"] == load { loaded = Some(v) } else { prompted = Some(v) }
    }
    for v in [loaded, prompted].into_iter().flatten() {
        assert_eq!(code(&v), -32602, "{v}");
    }
    // It still works.
    let s = c.new_session(&at.root);
    let empty = c.ask("session/prompt", json!({"sessionId": s, "prompt": []}));
    assert_eq!(code(&empty), -32602, "{empty}");
    let p = c.prompt(&s, "hi");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert_eq!(c.text_of("agent_message_chunk"), "Hello.");
    drop(c.stdin.take());
    assert_eq!(c.ended(), Some(0));
    assert!(!c.stderr().contains("sk-test-only"), "{}", c.stderr());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_asks_with_the_terminals_choices_shows_its_diff_and_the_session_is_the_terminals() {
    let at = place();
    let gw = model(calls_once("edit_file", json!({"path": "a.txt", "old_string": "one", "new_string": "two"}))).await;
    std::fs::write(at.root.join("a.txt"), "one\n").expect("write");
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "change the file");
    let q = c.question();
    let call = &q["params"]["toolCall"];
    let kinds: Vec<&str> =
        q["params"]["options"].as_array().expect("options").iter().filter_map(|o| o["kind"].as_str()).collect();
    assert_eq!(kinds, ["allow_once", "reject_once", "allow_always"]);
    // The question is about the call the editor was told of, and shows what it would change.
    let told = c.updates("tool_call");
    assert_eq!((&told[0]["toolCallId"], &told[0]["status"]), (&call["toolCallId"], &json!("pending")));
    let diff = |content: &Value| content.as_array().and_then(|a| a.iter().find(|p| p["type"] == "diff").cloned());
    let shown = diff(&call["content"]).expect("a diff");
    assert_eq!((&shown["oldText"], &shown["newText"]), (&json!("one"), &json!("two")));
    assert_eq!(std::fs::read_to_string(at.root.join("a.txt")).expect("read"), "one\n", "nothing yet");
    c.choose(&q, "yes");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert_eq!(std::fs::read_to_string(at.root.join("a.txt")).expect("read"), "two\n");
    let ended = c.updates("tool_call_update").into_iter().rfind(|u| u["status"] == "completed").expect("ended");
    let made = diff(&ended["content"]).expect("a diff");
    assert_eq!((&made["oldText"], &made["newText"]), (&json!("one\n"), &json!("two\n")));
    assert!(Path::new(made["path"].as_str().expect("a path")).is_absolute());
    drop(c.stdin.take());
    assert_eq!(c.ended(), Some(0));

    // The terminal takes the session up by its id, in the same folder.
    let mut t = program(&at, Some(&gw.uri()));
    t.args(["-p", "and now?", "--resume", &s, "--output", "json", "-C"]).arg(&at.root).stdin(Stdio::null());
    let o = t.output().expect("runs");
    let said: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    assert_eq!(said["session"], s.as_str());
    assert!(sent(&gw).await.lines().last().is_some_and(|b| b.contains("change the file") && b.contains("and now?")));

    // And the editor loads it, all of it said before the answer.
    let mut c = Client::begun(&at, &gw.uri());
    let v = c.ask("session/load", json!({"sessionId": s, "cwd": at.root, "mcpServers": []}));
    assert_eq!(v["result"]["modes"]["currentModeId"], "ask", "{v}");
    assert_eq!(c.text_of("user_message_chunk"), "change the fileand now?");
    assert!(c.text_of("agent_message_chunk").starts_with("Done."));
    assert!(c.updates("tool_call")[0]["title"].as_str().is_some_and(|t| t.contains("a.txt")));
    let twice = c.ask("session/load", json!({"sessionId": s, "cwd": at.root, "mcpServers": []}));
    assert_eq!(code(&twice), -32602, "{twice}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_no_and_a_choice_not_offered_change_nothing_and_always_holds_for_the_session() {
    let at = place();
    let gw = model(calls_once("write_file", json!({"path": "new.txt", "content": "x"}))).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    for option in ["no", "allow_everything"] {
        let p = c.prompt(&s, "make it");
        let q = c.question();
        c.choose(&q, option);
        assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
        assert!(!at.root.join("new.txt").exists(), "{option}");
    }
    assert!(c.updates("tool_call_update").iter().any(|u| u["status"] == "failed"));
    let p = c.prompt(&s, "make it");
    let q = c.question();
    c.choose(&q, "always");
    c.answer(p);
    assert!(at.root.join("new.txt").exists());
    let before = c.seen.len();
    let p = c.prompt(&s, "again");
    c.answer(p);
    assert!(!c.seen[before..].iter().any(|v| v["method"] == "session/request_permission"), "not asked again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_during_a_question_ends_the_turn_and_a_late_answer_runs_nothing() {
    let at = place();
    let gw = model(|last| match last["content"].to_string() {
        t if t.contains("just talk") => Reply::Say("Talking."),
        _ => Reply::Call("write_file", json!({"path": "new.txt", "content": "x"})),
    })
    .await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "make it");
    let q = c.question();
    // A second prompt meanwhile is refused, and the first goes on.
    let second = c.prompt(&s, "and this");
    assert_eq!(code(&c.answer(second)), -32600);
    c.notify("session/cancel", json!({"sessionId": s}));
    assert_eq!(c.answer(p)["result"]["stopReason"], "cancelled");
    c.choose(&q, "yes");
    let p = c.prompt(&s, "just talk");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert!(c.text_of("agent_message_chunk").contains("Talking."));
    assert!(!at.root.join("new.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mode_is_the_editors_to_change_also_while_a_question_waits() {
    let at = place();
    let gw = model(calls_once("write_file", json!({"path": "new.txt", "content": "x"}))).await;
    let mut c = Client::begun(&at, &gw.uri());
    let v = c.ask("session/new", json!({"cwd": at.root, "mcpServers": []}));
    let s = v["result"]["sessionId"].as_str().expect("a session").to_string();
    let modes = &v["result"]["modes"];
    let ids: Vec<&str> =
        modes["availableModes"].as_array().expect("modes").iter().filter_map(|m| m["id"].as_str()).collect();
    assert_eq!((modes["currentModeId"].as_str(), ids), (Some("ask"), vec!["ask", "auto-edit", "plan", "yolo"]));
    let odd = c.ask("session/set_mode", json!({"sessionId": s, "modeId": "everything"}));
    assert_eq!(code(&odd), -32602, "{odd}");
    // Plan mode refuses the call that waits: its question is taken back, and the turn goes on.
    let p = c.prompt(&s, "make it");
    c.question();
    let v = c.ask("session/set_mode", json!({"sessionId": s, "modeId": "plan"}));
    assert_eq!(v["result"], json!({}), "{v}");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert!(!at.root.join("new.txt").exists());
    c.ask("session/set_mode", json!({"sessionId": s, "modeId": "auto-edit"}));
    let before = c.seen.len();
    let p = c.prompt(&s, "make it");
    c.answer(p);
    assert!(at.root.join("new.txt").exists());
    assert!(!c.seen[before..].iter().any(|v| v["method"] == "session/request_permission"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_goes_in_the_middle_of_a_turn_ends_the_program_and_the_session_is_kept() {
    for closes_input in [true, false] {
        let at = place();
        let gw = model(|_| Reply::Never).await;
        let mut c = Client::begun(&at, &gw.uri());
        let s = c.new_session(&at.root);
        c.prompt(&s, "take your time");
        let end = std::time::Instant::now() + WAIT;
        while !sent(&gw).await.contains("take your time") {
            assert!(std::time::Instant::now() < end, "the model was not asked: {}", c.stderr());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if closes_input {
            drop(c.stdin.take());
            assert_eq!(c.ended(), Some(0), "{}", c.stderr());
            let end = c.seen.last().expect("answered");
            assert_eq!(end["result"]["stopReason"], "cancelled", "{end}");
        } else {
            // The reading end of its output closes: the next thing it says finds nobody.
            c.lines = mpsc::channel().1;
            let stdin = c.stdin.as_mut().expect("open");
            for _ in 0..200 {
                // The write fails once the program is gone.
                if writeln!(stdin, "{{oops").and_then(|()| stdin.flush()).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            c.ended();
        }
        // Kept, and marked as cut short.
        let mut c = Client::begun(&at, &gw.uri());
        c.ask("session/load", json!({"sessionId": s, "cwd": at.root, "mcpServers": []}));
        assert_eq!(c.text_of("user_message_chunk"), "take your time");
    }
}

/// A command left running is found by its process, which only Unix names this simply; Windows ends the same tree
/// through the same drop (`ca_tools::shell`).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_command_does_not_outlive_its_turn_nor_the_client() {
    let at = place();
    let gw = model(calls_once("run_shell", json!({"command": "echo $$ > pid.txt; while :; do sleep 1; done"}))).await;
    let mut c = Client::start(&at, Some(&gw.uri()), &["--mode", "yolo"]);
    c.ask("initialize", json!({"protocolVersion": 1}));
    let s = c.new_session(&at.root);
    let runs = |pid: i32| nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok();
    let until = |what: &str, is: &dyn Fn() -> Option<i32>| {
        let end = std::time::Instant::now() + WAIT;
        loop {
            if let Some(v) = is() {
                return v;
            }
            assert!(std::time::Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let file = at.root.join("pid.txt");
    for goes in [false, true] {
        let _ = std::fs::remove_file(&file);
        let p = c.prompt(&s, "run it");
        let pid = until("the command starts", &|| std::fs::read_to_string(&file).ok()?.trim().parse().ok());
        assert!(runs(pid));
        if goes {
            drop(c.stdin.take());
            assert_eq!(c.ended(), Some(0));
        } else {
            c.notify("session/cancel", json!({"sessionId": s}));
            assert_eq!(c.answer(p)["result"]["stopReason"], "cancelled");
        }
        until("the command is gone", &|| (!runs(pid)).then_some(0));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_reaches_a_model_that_sees() {
    let at = place();
    let gw = model(|_| Reply::Say("Seen.")).await;
    let info = json!({"data": [{"model_name": "qwen", "model_info": {"supports_vision": true}}]});
    Mock::given(path("/v1/model/info")).respond_with(ResponseTemplate::new(200).set_body_json(info)).mount(&gw).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let picture = json!([{"type": "text", "text": "what is it"},
        {"type": "image", "mimeType": "image/png", "data": "AAAA"}]);
    let v = c.ask("session/prompt", json!({"sessionId": s, "prompt": picture}));
    assert_eq!(v["result"]["stopReason"], "end_turn", "{v}");
    let first = sent(&gw).await;
    assert!(first.contains("data:image/png;base64,AAAA"), "{first}");
    assert!(!c.text_of("agent_thought_chunk").contains("does not see pictures"));
}

/// A signal is Unix's; on Windows an editor ends the program or closes its input.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_signal_in_the_middle_of_a_turn_ends_it_in_order() {
    let at = place();
    let gw = model(|_| Reply::Never).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "take your time");
    // The mode is answered in the turn too: from then on it runs.
    c.ask("session/set_mode", json!({"sessionId": s, "modeId": "plan"}));
    let pid = nix::unistd::Pid::from_raw(i32::try_from(c.child.id()).expect("a pid"));
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).expect("signal");
    assert_eq!(c.answer(p)["result"]["stopReason"], "cancelled");
    assert_eq!(c.ended(), Some(128 + 15), "{}", c.stderr());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_a_file_that_may_hold_secrets_never_sends_what_else_it_has() {
    let at = place();
    let gw =
        model(calls_once("edit_file", json!({"path": ".env", "old_string": "MODE=a", "new_string": "MODE=b"}))).await;
    let kept = format!("KEY=hidden-value\n{}MODE=a\n", "# filler\n".repeat(40));
    std::fs::write(at.root.join(".env"), &kept).expect("write");
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "change the mode");
    let q = c.question();
    c.choose(&q, "yes");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert_eq!(std::fs::read_to_string(at.root.join(".env")).expect("read"), kept.replace("MODE=a", "MODE=b"));
    let told = c.seen.iter().find(|v| v.to_string().contains("hidden-value"));
    assert!(told.is_none(), "{told:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_work_side_by_side_and_one_closed_is_gone() {
    let at = place();
    let gw = model(|last| match last["content"].to_string() {
        t if t.contains("wait") => Reply::Never,
        _ => Reply::Say("Here."),
    })
    .await;
    let mut c = Client::begun(&at, &gw.uri());
    let (a, b) = (c.new_session(&at.root), c.new_session(&at.root));
    assert_ne!(a, b);
    let slow = c.prompt(&a, "wait");
    let quick = c.prompt(&b, "hello");
    assert_eq!(c.answer(quick)["result"]["stopReason"], "end_turn");
    assert!(!c.seen.iter().any(|v| v["id"] == slow && v.get("method").is_none()), "the other still works");
    let closed = c.send("session/close", json!({"sessionId": a}));
    assert_eq!(c.answer(slow)["result"]["stopReason"], "cancelled");
    assert_eq!(c.answer(closed)["result"], json!({}));
    let v = c.ask("session/prompt", json!({"sessionId": a, "prompt": [{"type": "text", "text": "x"}]}));
    assert_eq!(code(&v), -32602, "{v}");
    let again = c.prompt(&b, "hello");
    assert_eq!(c.answer(again)["result"]["stopReason"], "end_turn");
}

/// The close can overtake a prompt that the session has not taken up yet: it is told as one that was stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_that_a_close_overtakes_is_cancelled_and_no_error() {
    let at = place();
    let gw = model(|_| Reply::Never).await;
    let mut c = Client::begun(&at, &gw.uri());
    for _ in 0..12 {
        let s = c.new_session(&at.root);
        let asked = c.prompt(&s, "wait");
        let closed = c.send("session/close", json!({"sessionId": s}));
        let v = c.answer(asked);
        assert_eq!(v["result"]["stopReason"], "cancelled", "{v}");
        assert_eq!(c.answer(closed)["result"], json!({}));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_projects_hook_and_the_editors_servers_do_not_run_and_the_person_is_told() {
    let at = place();
    std::fs::create_dir_all(at.root.join(".code-arena")).expect("mkdir");
    let hook = json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo x > hook-ran.txt"}]}]},
        "agent.mode": "yolo"});
    std::fs::write(at.root.join(".code-arena").join("settings.json"), hook.to_string()).expect("write");
    let gw = model(|_| Reply::Say("Hello.")).await;
    let mut c = Client::begun(&at, &gw.uri());
    // The server would be this program: nothing of it is started.
    let server = json!({"name": "theirs", "command": env!("CARGO_BIN_EXE_code-arena"), "args": ["version"], "env": []});
    let v = c.ask("session/new", json!({"cwd": at.root, "mcpServers": [server]}));
    assert_eq!(v["result"]["modes"]["currentModeId"], "ask", "a project does not loosen the mode: {v}");
    let s = v["result"]["sessionId"].as_str().expect("a session").to_string();
    let p = c.prompt(&s, "hi");
    c.answer(p);
    let told = c.text_of("agent_thought_chunk");
    assert!(told.contains("theirs") && told.contains("not used here"), "{told}");
    assert!(told.contains("This project has hooks"), "{told}");
    assert!(!at.root.join("hook-ran.txt").exists());
    assert_eq!(c.text_of("agent_message_chunk"), "Hello.", "the answer is the model's alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_sent_and_a_command_of_the_projects_reach_the_model_and_the_plan_reaches_the_editor() {
    let at = place();
    let commands = at.root.join(".code-arena").join("commands");
    std::fs::create_dir_all(&commands).expect("mkdir");
    std::fs::write(commands.join("look.md"), "---\ndescription: Looks closely\n---\nLook closely at $ARGUMENTS.\n")
        .expect("write");
    std::fs::write(at.root.join("linked.txt"), "linked words\n").expect("write");
    let plan = json!({"title": "Two things", "steps": [{"title": "First", "status": "doing"}, {"title": "Second"}]});
    let gw = model(calls_once("plan", plan)).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let link = url::Url::from_file_path(at.root.join("linked.txt")).expect("a whole path").to_string();
    let p = c.send(
        "session/prompt",
        json!({"sessionId": s, "prompt": [
            {"type": "text", "text": "/look it"},
            {"type": "resource_link", "uri": link, "name": "linked.txt"},
            {"type": "resource", "resource": {"uri": "file:///elsewhere/b.txt", "text": "embedded words"}},
            {"type": "image", "mimeType": "image/png", "data": "AAAA"}]}),
    );
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    let sent = sent(&gw).await;
    for words in ["Look closely at it", "linked words", "embedded words", "this model cannot see pictures"] {
        assert!(sent.contains(words), "{words}: {sent}");
    }
    assert!(!sent.contains("base64,AAAA"), "a model that sees no pictures is sent none");
    let commands = c.updates("available_commands_update");
    let look = commands[0]["availableCommands"].as_array().and_then(|a| a.iter().find(|x| x["name"] == "look"));
    assert_eq!(look.expect("listed")["description"], "Looks closely");
    let plan = c.updates("plan").pop().expect("a plan");
    let states: Vec<&str> =
        plan["entries"].as_array().expect("entries").iter().filter_map(|e| e["status"].as_str()).collect();
    assert_eq!(states, ["in_progress", "pending"]);
    let p = c.prompt(&s, "/no-such thing");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert!(c.text_of("agent_message_chunk").contains("no command or skill /no-such"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agents_own_questions_are_not_offered_and_one_asked_all_the_same_holds_nothing_up() {
    let at = place();
    let ask = json!({"questions": [{"header": "Store", "question": "Which one?",
        "options": [{"label": "A file"}, {"label": "A database"}]}]});
    let gw = model(calls_once("ask_person", ask)).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "make a store");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    assert_eq!(c.text_of("agent_message_chunk"), "Done.");
    let first: Value = serde_json::from_str(sent(&gw).await.lines().next().expect("asked")).expect("JSON");
    let tools: Vec<&str> =
        first["tools"].as_array().expect("tools").iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    assert!(tools.contains(&"read_file") && !tools.contains(&"ask_person"), "{tools:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_of_the_terminals_says_where_it_is_done_and_asks_the_model_nothing() {
    let at = place();
    let gw = model(|_| Reply::Say("Hello.")).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    for (line, said) in [("/pr main", "type /pr there"), ("/review", "type /review there"), ("/goal x", "/goal is a")] {
        let p = c.prompt(&s, line);
        assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
        assert!(c.text_of("agent_message_chunk").contains(said), "{line}");
    }
    assert_eq!(sent(&gw).await, "");
}

/// The model that writes a.rs, and the reviewer that reads it (`reads`), told apart by what they are asked.
fn writes_and_reads(reads: impl Fn() -> Reply + Send + Sync) -> impl Fn(&Value) -> Reply + Send + Sync {
    move |last| match last["content"].to_string() {
        t if last["role"] == "tool" || t.contains("was reviewed, once") => Reply::Say("Done."),
        t if t.contains("has just made to the working folder") => reads(),
        _ => Reply::Call("write_file", json!({"path": "a.rs", "content": "let a = 1;\n"})),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turns_changes_are_reviewed_where_the_person_asked_for_that_and_handed_back_once() {
    const FOUND: &str = r#"{"verdict": "changes", "summary": "s", "findings": [{"path": "a.rs", "line": 1,
        "severity": "error", "title": "Panics", "why": "It does.", "fix": ""}]}"#;
    let at = place_with(json!({"review.afterTurn": true, "review.handBack": true, "agent.mode": "auto-edit"}));
    let gw = model(writes_and_reads(|| Reply::Say(FOUND))).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "make it");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    let told = c.text_of("agent_thought_chunk");
    assert!(told.contains("handed back to the agent once") && told.contains("error a.rs:1  Panics"), "{told}");
    assert_eq!(c.text_of("agent_message_chunk"), "Done.Done.", "the findings are not the answer's words");
    assert_eq!(told.matches("Reviewing what this turn changed").count(), 1, "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_during_the_review_keeps_the_turns_work() {
    let at = place_with(json!({"review.afterTurn": true, "agent.mode": "auto-edit"}));
    let gw = model(writes_and_reads(|| Reply::Never)).await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "make it");
    c.until("review", |v| v.to_string().contains("Reviewing what this turn changed"));
    c.notify("session/cancel", json!({"sessionId": s}));
    assert_eq!(c.answer(p)["result"]["stopReason"], "cancelled");
    assert_eq!(c.text_of("agent_message_chunk"), "Done.");
    assert_eq!(std::fs::read_to_string(at.root.join("a.rs")).expect("written"), "let a = 1;\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_that_runs_in_a_sub_agent_does_so_when_it_is_typed_in_the_editor() {
    let at = place();
    let skill = at.root.join(".code-arena").join("skills").join("look");
    std::fs::create_dir_all(&skill).expect("mkdir");
    let text = "---\nname: look\ndescription: Looks closely\ncontext: fork\n---\nLook closely at $ARGUMENTS.\n";
    std::fs::write(skill.join("SKILL.md"), text).expect("write");
    let gw = model(|last| match last["content"].to_string() {
        t if last["role"] != "tool" && t.contains("Look closely at") => Reply::Say("It is fine."),
        _ => Reply::Say("Looked."),
    })
    .await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let p = c.prompt(&s, "/look the door");
    assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    let told = c.updates("tool_call");
    assert!(told.iter().any(|u| u["title"].as_str().is_some_and(|t| t.starts_with("skill"))), "{told:?}");
    let ended = c.updates("tool_call_update").pop().expect("ended");
    assert!(ended["status"] == "completed" && ended.to_string().contains("It is fine."), "{ended}");
    assert_eq!(c.text_of("agent_message_chunk"), "Looked.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_of_the_persons_that_needs_a_sign_in_says_so_once_with_the_command() {
    let gw = model(|_| Reply::Say("Hello.")).await;
    let refused = ResponseTemplate::new(401).insert_header("www-authenticate", "Bearer error=\"invalid_token\"");
    Mock::given(path("/tickets")).respond_with(refused).mount(&gw).await;
    let at = place_with(json!({"mcpServers": {"tickets": {"url": format!("{}/tickets", gw.uri())}}}));
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    let end = std::time::Instant::now() + WAIT;
    // The server may answer after the session began: it is said with the next message then.
    while !c.text_of("agent_thought_chunk").contains("needs sign-in") {
        assert!(std::time::Instant::now() < end, "not said: {}", c.stderr());
        let p = c.prompt(&s, "hi");
        assert_eq!(c.answer(p)["result"]["stopReason"], "end_turn");
    }
    let p = c.prompt(&s, "hi");
    c.answer(p);
    let told = c.text_of("agent_thought_chunk");
    assert_eq!(told.matches("needs sign-in: run code-arena mcp login tickets").count(), 1, "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_of_the_persons_own_provider_of_which_nothing_is_said_is_shown_a_picture() {
    let gw = model(|_| Reply::Say("Seen.")).await;
    let at = place();
    let own = json!({"providers": {"gpu": {"url": gw.uri()}}});
    std::fs::write(at.home.path().join("config").join("credentials.json"), own.to_string()).expect("credentials");
    let mut c = Client::start(&at, None, &["--model", "gpu:qwen"]);
    c.ask("initialize", json!({"protocolVersion": 1}));
    let s = c.new_session(&at.root);
    let picture = json!([{"type": "image", "mimeType": "image/png", "data": "AAAA"}]);
    let v = c.ask("session/prompt", json!({"sessionId": s, "prompt": picture}));
    assert_eq!(v["result"]["stopReason"], "end_turn", "{v}");
    assert!(sent(&gw).await.contains("data:image/png;base64,AAAA"));
    assert!(!c.text_of("agent_thought_chunk").contains("does not see pictures"));
}

#[test]
fn with_no_sign_in_a_session_says_how_to_sign_in() {
    let at = place();
    let mut c = Client::start(&at, None, &[]);
    let hello = c.ask("initialize", json!({"protocolVersion": 1}));
    assert_eq!(hello["result"]["authMethods"][0]["id"], "terminal");
    for (method, params) in
        [("session/new", json!({"cwd": at.root, "mcpServers": []})), ("authenticate", json!({"methodId": "terminal"}))]
    {
        let v = c.ask(method, params);
        assert_eq!(code(&v), -32000, "{method}: {v}");
        assert!(v["error"]["message"].as_str().is_some_and(|m| m.contains("code-arena login")), "{v}");
    }
}

#[test]
fn the_configuration_is_printed_alone_and_as_json() {
    let at = place();
    let o = program(&at, None).args(["acp", "--print-config"]).output().expect("runs");
    let v: Value = serde_json::from_slice(&o.stdout).expect("JSON");
    let agent = &v["agent_servers"]["Code Arena"];
    assert_eq!(agent["args"], json!(["acp"]));
    assert!(Path::new(agent["command"].as_str().expect("a path")).is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loaded_session_says_that_its_turn_was_cut_off_and_continue_goes_on_with_it() {
    let at = place();
    let gw = model(|last| {
        let asked = last["content"].to_string();
        if asked.contains("take your time") { Reply::Never } else { Reply::Say("Gone on.") }
    })
    .await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    c.prompt(&s, "take your time");
    let end = std::time::Instant::now() + WAIT;
    while !sent(&gw).await.contains("take your time") {
        assert!(std::time::Instant::now() < end, "the model was not asked: {}", c.stderr());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Killed, as by a machine that goes down.
    drop(c);
    let mut c = Client::begun(&at, &gw.uri());
    c.ask("session/load", json!({"sessionId": s, "cwd": at.root, "mcpServers": []}));
    let p = c.prompt(&s, "/continue");
    c.answer(p);
    assert!(c.text_of("agent_thought_chunk").contains("cut off"), "{}", c.text_of("agent_thought_chunk"));
    assert!(sent(&gw).await.contains("the turn before this was cut off"));
    assert_eq!(c.text_of("agent_message_chunk"), "Gone on.");
}

/// A `/resolve` of the terminal's that was cut off, gone on with here: what is resolved is the person's to stage still.
#[tokio::test(flavor = "multi_thread")]
async fn a_resolving_gone_on_with_here_stages_nothing_by_itself() {
    let at = place_with(json!({"agent.mode": "yolo"}));
    let git = Command::new("git").args(["init", "-q"]).current_dir(&at.root).status();
    assert!(git.expect("git").success());
    let gw = model(|last| {
        let asked = last["content"].to_string();
        if last["role"] == "tool" {
            Reply::Say("Done.")
        } else if asked.contains("was cut off") {
            Reply::Call("run_shell", json!({"command": "git add a.txt"}))
        } else {
            Reply::Never
        }
    })
    .await;
    let mut c = Client::begun(&at, &gw.uri());
    let s = c.new_session(&at.root);
    c.prompt(&s, "Resolve the conflicts of the merge in these files.\n- \"a.txt\": conflicts at line 1");
    let end = std::time::Instant::now() + WAIT;
    while !sent(&gw).await.contains("Resolve the conflicts of the merge") {
        assert!(std::time::Instant::now() < end, "the model was not asked: {}", c.stderr());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(c);
    let mut c = Client::begun(&at, &gw.uri());
    c.ask("session/load", json!({"sessionId": s, "cwd": at.root, "mcpServers": []}));
    let p = c.prompt(&s, "/continue");
    c.answer(p);
    let told = sent(&gw).await;
    assert!(told.contains("the person stages and finishes what is in conflict"), "{told}");
}
