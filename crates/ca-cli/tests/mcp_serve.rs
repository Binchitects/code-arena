//! `code-arena mcp serve` as another agent starts it: the program itself, spoken to by a scripted MCP client, with a
//! mock server for the model. Every line of the standard output is read as a message of the protocol.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Long past what anything here takes: a wait this long is a failure, never a pace.
const WAIT: Duration = Duration::from_secs(90);

enum Reply {
    Say(&'static str),
    Call(&'static str, Value),
    /// An answer that does not come while the test runs.
    Never,
}

struct Model(Box<dyn Fn(&Value) -> Reply + Send + Sync>);

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let (event, late) = match (self.0)(&last) {
            Reply::Say(t) => (json!({"choices": [{"delta": {"content": t}, "finish_reason": "stop"}]}), false),
            Reply::Call(name, args) => {
                let call =
                    json!([{"index": 0, "id": "call_1", "function": {"name": name, "arguments": args.to_string()}}]);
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

fn writes() -> impl Fn(&Value) -> Reply + Send + Sync {
    calls_once("write_file", json!({"path": "made.txt", "content": "hi\n"}))
}

async fn sent(gw: &MockServer) -> String {
    let all = gw.received_requests().await.unwrap_or_default();
    let chats = all.iter().filter(|r| r.url.path() == "/v1/chat/completions");
    chats.map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect::<Vec<_>>().join("\n")
}

struct Place {
    home: tempfile::TempDir,
    _folder: tempfile::TempDir,
    root: PathBuf,
}

fn place(more: Value) -> Place {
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

fn program(at: &Place) -> Command {
    let host_home = at.home.path().join("host-home");
    std::fs::create_dir_all(&host_home).expect("host home");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", at.home.path()).env("HOME", &host_home).env("USERPROFILE", &host_home);
    c.env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_CA_CERT", "SSL_CERT_FILE", "CODE_ARENA_MCP_SERVED"] {
        c.env_remove(v);
    }
    c
}

/// `mcp serve` on the place's folder, signed in to the model at `gateway`.
fn serving(at: &Place, gateway: &str) -> Command {
    let mut c = program(at);
    c.env("ARENA_MODEL", "qwen").env("ARENA_PROJECT", "p-test").env("ARENA_URL", "https://arena.example");
    c.env("ARENA_API_KEY", "sk-test-only").env("ARENA_GATEWAY_URL", gateway);
    c.args(["mcp", "serve", "-C"]).arg(&at.root);
    c
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Value>,
    said: Arc<Mutex<String>>,
    next: u64,
    seen: Vec<Value>,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    /// Started on the place's folder, and `initialize` answered.
    fn begun(at: &Place, gateway: &str, more: &[&str], can: Value) -> Client {
        let mut c = serving(at, gateway);
        c.args(more);
        Client::over(c, can)
    }

    fn managed(at: &Place, gateway: &str, settings: &std::path::Path) -> Client {
        let mut c = serving(at, gateway);
        c.env("CODE_ARENA_MANAGED_SETTINGS", settings);
        Client::over(c, json!({}))
    }

    fn over(mut c: Command, can: Value) -> Client {
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().expect("runs");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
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
        let mut c = Client { child, stdin, lines, said, next: 0, seen: vec![] };
        let hello = c.ask(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": can, "clientInfo": {"name": "t", "version": "1"}}),
        );
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18", "{hello}");
        c.line(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        c
    }

    fn line(&mut self, v: &Value) {
        let stdin = self.stdin.as_mut().expect("open");
        writeln!(stdin, "{v}").expect("write");
        stdin.flush().expect("flush");
    }

    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.line(&json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
        self.next
    }

    fn until(&mut self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        // For all of it: a task that never ends says that it goes on, again and again.
        let end = std::time::Instant::now() + WAIT;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let v = self.lines.recv_timeout(left).unwrap_or_else(|e| {
                let said = self.said.lock().map(|s| s.clone()).unwrap_or_default();
                panic!("no {what} ({e}); read: {:#?}; stderr: {said}", self.seen)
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

    fn begin(&mut self, task: &str) -> u64 {
        self.send(
            "tools/call",
            json!({"name": "run_task", "arguments": {"task": task}, "_meta": {"progressToken": "p"}}),
        )
    }

    fn task(&mut self, task: &str) -> Value {
        let id = self.begin(task);
        self.answer(id)["result"].clone()
    }

    /// The form put to the client's person.
    fn form(&mut self) -> Value {
        self.until("form", |v| v["method"] == "elicitation/create")
    }

    fn fill(&mut self, form: &Value, result: Value) {
        self.line(&json!({"jsonrpc": "2.0", "id": form["id"], "result": result}));
    }

    fn ended(&mut self) -> Option<i32> {
        let end = std::time::Instant::now() + WAIT;
        while std::time::Instant::now() < end {
            if let Some(s) = self.child.try_wait().expect("wait") {
                return s.code();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it still runs");
    }
}

fn text(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_answered_in_plan_mode_and_the_caller_can_name_no_other() {
    let at = place(json!({"agent.mode": "yolo"}));
    let gw = model(writes()).await;
    let mut c = Client::begun(&at, &gw.uri(), &[], json!({}));
    let tools = c.ask("tools/list", json!({}));
    let tool = &tools["result"]["tools"][0];
    assert_eq!((&tool["name"], &tool["annotations"]["readOnlyHint"]), (&json!("run_task"), &json!(true)), "{tools}");
    assert!(!tools.to_string().contains(at.root.file_name().and_then(|n| n.to_str()).expect("name")), "{tools}");
    for more in [json!({"mode": "yolo"}), json!({"folder": "/"}), json!({"model": "x"})] {
        let mut args = json!({"task": "write"});
        args.as_object_mut().expect("object").extend(more.as_object().cloned().expect("object"));
        let v = c.ask("tools/call", json!({"name": "run_task", "arguments": args}));
        assert_eq!(v["error"]["code"], -32602, "{v}");
    }
    let r = c.task("write made.txt");
    assert_eq!((&r["isError"], text(&r)), (&json!(false), "Done."), "{r}");
    assert!(r["structuredContent"]["session"].as_str().is_some_and(|s| !s.is_empty()), "{r}");
    assert!(!at.root.join("made.txt").exists());
    assert!(sent(&gw).await.contains("plan mode: nothing is changed"));
    assert_eq!(c.ask("ping", json!({}))["result"], json!({}));
    drop(c.stdin.take());
    assert_eq!(c.ended(), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_asks_is_refused_with_words_where_the_client_shows_no_form() {
    let at = place(json!({}));
    let gw = model(writes()).await;
    let mut c = Client::begun(&at, &gw.uri(), &["--mode", "ask"], json!({}));
    let r = c.task("write made.txt");
    assert!(text(&r).starts_with("Done.") && text(&r).contains("- write_file made.txt"), "{r}");
    assert_eq!(r["structuredContent"]["status"], "needs_decision");
    assert!(!at.root.join("made.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_goes_to_the_clients_person_and_a_yes_is_for_one_call_only() {
    let at = place(json!({}));
    let gw = model(writes()).await;
    let mut c = Client::begun(&at, &gw.uri(), &["--mode", "ask"], json!({"elicitation": {}}));
    let id = c.begin("write made.txt");
    let form = c.form();
    let words = form["params"]["message"].as_str().expect("message");
    assert!(words.contains("made.txt") && words.contains("hi"), "{form}");
    assert_eq!(form["params"]["requestedSchema"]["properties"]["answer"]["enum"], json!(["no", "yes"]));
    c.fill(&form, json!({"action": "decline"}));
    let r = c.answer(id);
    assert_eq!(r["result"]["structuredContent"]["status"], "completed", "{r}");
    assert!(!at.root.join("made.txt").exists());
    let id = c.begin("write made.txt");
    let form = c.form();
    c.fill(&form, json!({"action": "accept", "content": {"answer": "yes"}}));
    c.answer(id);
    assert!(at.root.join("made.txt").exists());
    assert!(c.seen.iter().any(|v| v["method"] == "notifications/progress" && v["params"]["progressToken"] == "p"));
    // The next task asks again.
    let id = c.begin("write made.txt");
    let form = c.form();
    c.fill(&form, json!({"action": "cancel"}));
    c.answer(id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_form_that_nobody_waits_for_any_more_is_taken_back() {
    let at = place(json!({}));
    let gw = model(writes()).await;
    let mut c = Client::begun(&at, &gw.uri(), &["--mode", "ask"], json!({"elicitation": {}}));
    let id = c.begin("write made.txt");
    let form = c.form();
    c.line(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}}));
    let back = c.until("notice", |v| v["method"] == "notifications/cancelled");
    assert_eq!(back["params"]["requestId"], form["id"]);
    // A yes that comes all the same is for nothing.
    c.fill(&form, json!({"action": "accept", "content": {"answer": "yes"}}));
    assert_eq!(c.ask("ping", json!({}))["result"], json!({}));
    drop(c.stdin.take());
    assert_eq!(c.ended(), Some(0));
    assert!(!at.root.join("made.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_in_the_list_of_sessions_and_one_cut_off_is_not_taken_up_by_itself() {
    let at = place(json!({}));
    let gw = model(writes()).await;
    let listed = || {
        let out = program(&at).args(["sessions", "--json"]).output().expect("runs");
        let v: Value = serde_json::from_slice(&out.stdout).expect("json");
        assert_eq!(v["sessions"].as_array().map(Vec::len), Some(1), "{v}");
        v["sessions"][0].clone()
    };
    let mut c = Client::begun(&at, &gw.uri(), &["--mode", "ask"], json!({"elicitation": {}}));
    c.begin("write made.txt");
    c.form();
    let one = listed();
    let open = json!({"pid": c.child.id(), "face": "served task"});
    assert_eq!((&one["state"], &one["open"]), (&json!("waiting"), &open), "{one}");
    // Killed, as a machine that goes down does: the timer takes up runs with --keep-going, and no task of another's.
    c.child.kill().expect("killed");
    c.child.wait().expect("ended");
    assert_eq!(listed()["state"], "interrupted");
    let before = sent(&gw).await;
    let mut due = program(&at);
    due.env("ARENA_MODEL", "qwen").env("ARENA_PROJECT", "p-test").env("ARENA_URL", "https://arena.example");
    due.env("ARENA_API_KEY", "sk-test-only").env("ARENA_GATEWAY_URL", gw.uri());
    let due = due.args(["schedule", "due"]).output().expect("runs");
    assert!(due.status.success(), "{}", String::from_utf8_lossy(&due.stderr));
    assert_eq!((sent(&gw).await, &listed()["state"]), (before, &json!("interrupted")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_ends_with_an_error_when_the_model_stays_away_past_the_outages_wait() {
    let at = place(json!({"agent.persistence": true, "agent.outageWait": 1}));
    let gw = MockServer::start().await;
    // Asked again at once, so that the test waits for nothing but the end of the wait.
    let away = ResponseTemplate::new(503).insert_header("retry-after", "0");
    Mock::given(path("/v1/chat/completions")).respond_with(away).mount(&gw).await;
    let mut c = Client::begun(&at, &gw.uri(), &[], json!({}));
    let r = c.task("hello");
    assert_eq!((&r["isError"], &r["structuredContent"]["status"]), (&json!(true), &json!("failed")), "{r}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_not_offered_the_chats_the_person_had_in_the_folder() {
    let at = place(json!({}));
    let gw = model(|_| Reply::Say("Here.")).await;
    let mut c = Client::begun(&at, &gw.uri(), &[], json!({}));
    c.task("hello");
    let sent = sent(&gw).await;
    assert!(sent.contains("session_search") && !sent.contains("search_sessions"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_ends_the_work_and_is_not_answered_and_the_next_task_runs() {
    let at = place(json!({}));
    let gw =
        model(|last| if last.to_string().contains("wait for ever") { Reply::Never } else { Reply::Say("Here.") }).await;
    let mut c = Client::begun(&at, &gw.uri(), &["--mode", "auto-edit"], json!({}));
    let id = c.begin("wait for ever");
    let end = std::time::Instant::now() + WAIT;
    while !sent(&gw).await.contains("wait for ever") {
        assert!(std::time::Instant::now() < end, "the model was never asked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Where files may change, one task works at a time.
    let other = c.task("hello");
    assert!(other["isError"] == true && text(&other).contains("Another task is at work"), "{other}");
    c.line(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}}));
    let r = loop {
        assert!(std::time::Instant::now() < end, "the first task did not end");
        let r = c.task("hello");
        if r["isError"] == false {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(text(&r), "Here.");
    assert!(!c.seen.iter().any(|v| v["id"] == id && v.get("method").is_none()), "a call taken back is not answered");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_caller_writes_is_not_the_persons_a_file_it_mentions_is_not_sent() {
    let at = place(json!({}));
    std::fs::write(at.root.join("notes.txt"), "the-notes-words").expect("write");
    let gw = model(|_| Reply::Say("Seen.")).await;
    let mut c = Client::begun(&at, &gw.uri(), &[], json!({}));
    c.task("read @notes.txt");
    let sent = sent(&gw).await;
    assert!(sent.contains("read @notes.txt") && !sent.contains("the-notes-words"));
}

/// The program is an MCP server of its own settings here, and its task calls it: that one takes no task.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_started_by_a_served_task_has_no_tool_to_call_itself_with() {
    let at = place(json!({}));
    let mut c = program(&at);
    c.env("CODE_ARENA_MCP_SERVED", "1").args(["mcp", "serve", "-C"]).arg(&at.root);
    let mut c = Client::over(c, json!({}));
    assert_eq!(c.ask("tools/list", json!({}))["result"]["tools"], json!([]));
    let r = c.task("anything");
    assert!(r["isError"] == true && text(&r).contains("no agent calls itself"), "{r}");
    drop(c.stdin.take());
    assert_eq!(c.ended(), Some(0));

    let me = json!({"me": {"command": env!("CARGO_BIN_EXE_code-arena"), "args": ["mcp", "serve", "-C", at.root]}});
    let at = place(json!({"mcpServers": me}));
    let gw = model(|_| Reply::Say("Alone.")).await;
    let mut c = Client::begun(&at, &gw.uri(), &[], json!({}));
    assert_eq!(text(&c.task("hello")), "Alone.");
    assert!(!sent(&gw).await.contains("mcp__me__run_task"));
}

#[test]
fn it_does_not_start_without_a_folder() {
    let at = place(json!({}));
    let out = program(&at).args(["mcp", "serve"]).stdin(Stdio::null()).output().expect("runs");
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("-C FOLDER"));
}

#[test]
fn a_tracker_is_written_to_the_settings_as_any_server_and_the_rest_stays() {
    let at = place(json!({}));
    let file = at.home.path().join("config").join("settings.json");
    std::fs::write(&file, "{\n  // mine\n  \"mcpServers\": {\"own\": {\"command\": \"x\"}}\n}\n").expect("write");
    let add = |args: &[&str]| program(&at).args(["mcp", "add"]).args(args).output().expect("runs");
    let out = add(&["linear"]);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success() && said.contains("code-arena mcp login linear"), "{said}");
    assert!(add(&["jira", "--name", "issues"]).status.success());
    let text = std::fs::read_to_string(&file).expect("read");
    for part in ["// mine", "\"own\"", "https://mcp.linear.app/mcp", "\"issues\"", "https://mcp.atlassian.com/v2/mcp"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!add(&["jira", "--name", "own"]).status.success());
    // A file that cannot be read whole is left alone.
    std::fs::write(&file, "{ oops").expect("write");
    assert!(!add(&["jira"]).status.success());
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "{ oops");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_looser_mode_the_managed_settings_hold_does_not_loosen_what_the_caller_was_told() {
    let at = place(json!({}));
    let managed = at.home.path().join("managed.json");
    std::fs::write(&managed, json!({"agent.mode": "auto-edit"}).to_string()).expect("write");
    let gw = model(writes()).await;
    let mut c = Client::managed(&at, &gw.uri(), &managed);
    c.task("write made.txt");
    assert!(!at.root.join("made.txt").exists());
    assert!(sent(&gw).await.contains("this session is in plan mode"));
}
