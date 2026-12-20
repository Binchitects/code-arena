//! A long task as the real binary runs it, over a scripted model (nothing live): does the run go on until the work is
//! done, or does it end early with the work half done? Each scenario is a model that does something a real one does on
//! a big task (many steps, text where work was left, an answer cut off at its limit, a burst of 429/500/529, a stream
//! that drops, a context that fills), run with `-p` and with `-p --goal`. A test asserts what a person who left the
//! run to finish a task wants: the work is done when the run ends, or the run says plainly that it could not go on.
//! Run them all with `cargo test -p ca-cli --test long_task -- --include-ignored --nocapture --test-threads 4`: each
//! prints a `RESULT` line (scenario, mode, exit code, exit_reason, requests, tool calls, last message).
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

// ---------------------------------------------------------------------------------------------------------------
// The scripted model.

/// What the model's server does with one request.
#[derive(Clone)]
enum Reply {
    /// Events of one answer, whole.
    Events(Vec<Value>),
    /// An answer whose stream ends with no finish and no `[DONE]`: the connection closed after these events.
    Ends(Vec<Value>),
    /// An answer whose connection is reset after these events (raw server only).
    Abort(Vec<Value>),
    /// An error status, with `Retry-After` seconds when given.
    Status(u16, Option<u64>),
    /// 200 and nothing: the stream broke before it began.
    Nothing,
}

fn delta(content: &str, finish: Option<&str>) -> Value {
    json!({"choices": [{"delta": {"content": content}, "finish_reason": finish}]})
}

fn say(text: &str) -> Reply {
    Reply::Events(vec![delta(text, Some("stop"))])
}

/// An answer cut at the limit of one answer.
fn cut(text: &str) -> Reply {
    Reply::Events(vec![delta(text, Some("length"))])
}

fn call_event(id: &str, name: &str, args: &str, finish: Option<&str>) -> Value {
    json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": name, "arguments": args}}]}, "finish_reason": finish}]})
}

fn call(id: &str, name: &str, args: Value) -> Reply {
    Reply::Events(vec![call_event(id, name, &args.to_string(), Some("tool_calls"))])
}

fn write(id: &str, file: &str) -> Reply {
    call(id, "write_file", json!({"path": file, "content": format!("{file} made\n")}))
}

fn sse(events: &[Value], done: bool) -> String {
    let mut s: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    if done {
        s.push_str("data: [DONE]\n\n");
    }
    s
}

/// What the script is told with a request of the turn (not a summary, not a title).
struct Ask<'a> {
    /// The request's number among the turn's requests (a retry of a failed one is another), from 0.
    n: usize,
    #[allow(dead_code)]
    body: &'a Value,
}

type Script = Arc<dyn Fn(&Ask) -> Reply + Send + Sync>;

/// A request that asks for a summary (no tool may be called) or is the run's own (a title, say) is not the model's turn.
/// Runs the command to its end, or kills it when `limit` has passed (the same on every system: no `timeout` program).
fn run_within(mut c: Command, limit: Duration) -> std::process::Output {
    let mut child = c.spawn().expect("runs");
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let read_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let read_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait().expect("waits") {
            break s;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            break child.wait().expect("ends");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    std::process::Output {
        status,
        stdout: read_out.join().unwrap_or_default(),
        stderr: read_err.join().unwrap_or_default(),
    }
}

fn is_turn(body: &Value) -> bool {
    body["tool_choice"] != "none" && body["tools"].as_array().is_some_and(|t| !t.is_empty())
}

fn is_summary(body: &Value) -> bool {
    body["tool_choice"] == "none"
}

#[derive(Default)]
struct Seen {
    /// Every request to the model, as sent.
    all: Vec<Value>,
    /// Those that were summaries.
    summaries: usize,
    /// Those of the turn.
    turn: usize,
}

struct Model {
    script: Script,
    /// What a summary request is answered with: its reply, by the number of the summary from 0.
    summary: Arc<dyn Fn(usize) -> Reply + Send + Sync>,
    seen: Arc<Mutex<Seen>>,
}

impl Model {
    fn reply(&self, body: Value) -> Reply {
        let mut seen = self.seen.lock().expect("lock");
        seen.all.push(body.clone());
        if is_summary(&body) {
            let n = seen.summaries;
            seen.summaries += 1;
            drop(seen);
            return (self.summary)(n);
        }
        if !is_turn(&body) {
            return say("ok");
        }
        let n = seen.turn;
        seen.turn += 1;
        drop(seen);
        (self.script)(&Ask { n, body: &body })
    }
}

fn error_words(code: u16) -> &'static str {
    if code == 400 {
        "This model's maximum context length is 32768 tokens. However, your messages resulted in 40000 tokens. Please reduce the length of the messages."
    } else {
        "Overloaded"
    }
}

fn template(r: Reply) -> ResponseTemplate {
    let stream =
        |s: String| ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(s);
    match r {
        Reply::Events(e) => stream(sse(&e, true)),
        Reply::Ends(e) | Reply::Abort(e) => stream(sse(&e, false)),
        Reply::Nothing => stream(String::new()),
        Reply::Status(code, after) => {
            let t = ResponseTemplate::new(code).set_body_json(json!({"error": {"message": error_words(code)}}));
            match after {
                Some(s) => t.insert_header("retry-after", s.to_string().as_str()),
                None => t,
            }
        }
    }
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        template(self.reply(serde_json::from_slice(&r.body).unwrap_or_default()))
    }
}

/// A model server of raw sockets, for a connection that is reset mid-answer (wiremock always ends a body cleanly).
fn raw_server(model: Model) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bound");
    let addr = listener.local_addr().expect("addr");
    let model = Arc::new(model);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { continue };
            let model = model.clone();
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if c.read(&mut b).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(b[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0usize);
                let mut body = vec![0u8; len];
                let _ = c.read_exact(&mut body);
                if !head.contains("/v1/chat/completions") {
                    let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
                    return;
                }
                match model.reply(serde_json::from_slice(&body).unwrap_or_default()) {
                    Reply::Abort(e) => {
                        // A length it never keeps: the connection ends before the body does.
                        let s = sse(&e, false);
                        let _ = c.write_all(
                            format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{s}", s.len() + 4096)
                                .as_bytes(),
                        );
                        let _ = c.flush();
                    }
                    other => {
                        let (status, extra, s) = match other {
                            Reply::Events(e) => (200, "", sse(&e, true)),
                            Reply::Ends(e) => (200, "", sse(&e, false)),
                            Reply::Nothing => (200, "", String::new()),
                            Reply::Status(code, after) => (
                                code,
                                if after.is_some() { "retry-after: 1\r\n" } else { "" },
                                json!({"error": {"message": error_words(code)}}).to_string(),
                            ),
                            Reply::Abort(_) => unreachable!(),
                        };
                        let _ = c.write_all(
                            format!("HTTP/1.1 {status} X\r\ncontent-type: text/event-stream\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{s}", s.len())
                                .as_bytes(),
                        );
                    }
                }
            });
        }
    });
    format!("http://{addr}")
}

// ---------------------------------------------------------------------------------------------------------------
// The run.

/// How the run is begun.
#[derive(Clone, Copy)]
enum How {
    /// `-p`: the turn runs until the model ends it.
    Print,
    /// `-p --goal "TEXT --check CMD"`: turns go on until the check passes.
    Goal(&'static str),
}

#[derive(Default)]
struct World {
    /// The window of the context in tokens (`agent.context`), if one is set.
    window: Option<u64>,
    /// The run is served over raw sockets.
    raw: bool,
}

struct Done {
    /// `None`: the run was killed at its time limit.
    code: Option<i32>,
    json: Value,
    stderr: String,
    seen: Arc<Mutex<Seen>>,
    project: tempfile::TempDir,
}

impl Done {
    fn reason(&self) -> &str {
        self.json["exit_reason"].as_str().unwrap_or("(none)")
    }

    fn result(&self) -> &str {
        self.json["result"].as_str().unwrap_or("")
    }

    fn has(&self, file: &str) -> bool {
        self.project.path().join(file).is_file()
    }
}

const TASK: &str = "repair the lexer";

fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    std::fs::create_dir(project.path().join(".git")).expect("a repository");
    for n in 0..8 {
        let body: String =
            (1..=300).map(|i| format!("module {n} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect();
        std::fs::write(project.path().join(format!("module_{n}.rs")), body).expect("a file");
    }
    project
}

async fn run_in(name: &str, how: How, world: World, script: impl Fn(&Ask) -> Reply + Send + Sync + 'static) -> Done {
    run_with(name, how, world, script, |_| {
        say("## Next steps\n- go on\n## Goal\n- repair the lexer\n## Progress\n- worked")
    })
    .await
}

async fn run_with(
    name: &str,
    how: How,
    world: World,
    script: impl Fn(&Ask) -> Reply + Send + Sync + 'static,
    summary: impl Fn(usize) -> Reply + Send + Sync + 'static,
) -> Done {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let model = Model { script: Arc::new(script), summary: Arc::new(summary), seen: seen.clone() };
    let gateway = MockServer::start().await;
    let url = if world.raw {
        raw_server(model)
    } else {
        Mock::given(path("/v1/chat/completions")).respond_with(model).mount(&gateway).await;
        gateway.uri()
    };
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    let mut settings = json!({"mcp.coreIntelTools": false, "browser.enabled": false});
    if let Some(w) = world.window {
        settings["agent.context"] = json!(w);
    }
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let project = project();
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.args(["-p", TASK, "--mode", "yolo", "--output", "json", "-C"]).arg(project.path());
    if let How::Goal(goal) = how {
        c.args(["--goal", goal]);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", url)
        .env("ARENA_MODEL", "qwen")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = run_within(c, Duration::from_secs(420));
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let json = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok()).unwrap_or(Value::Null);
    let done = Done { code: out.status.code(), json, stderr, seen, project };
    let turn = done.seen.lock().expect("lock").turn;
    let summaries = done.seen.lock().expect("lock").summaries;
    let mode = match how {
        How::Print => "-p",
        How::Goal(_) => "goal",
    };
    let last: String = done.result().replace('\n', " ").chars().take(100).collect();
    eprintln!(
        "RESULT {name} | {mode} | exit {:?} | {} | {turn} turn requests, {summaries} summaries, {} tool calls | last: {last:?}",
        done.code,
        done.reason(),
        done.json["tool_calls"],
    );
    if done.code != Some(0) {
        let tail: Vec<&str> = done.stderr.lines().rev().take(4).collect();
        eprintln!("RESULT {name} | {mode} | stderr tail: {tail:?}");
    }
    done
}

async fn run(name: &str, how: How, script: impl Fn(&Ask) -> Reply + Send + Sync + 'static) -> Done {
    run_in(name, how, World::default(), script).await
}

fn completed(d: &Done) {
    assert_eq!(d.code, Some(0), "exit {:?}: {}\n{}", d.code, d.json, d.stderr);
    assert_eq!(d.reason(), "completed", "{}", d.json);
}

// ---------------------------------------------------------------------------------------------------------------
// (a) Many tool steps, then the answer.

const MANY: usize = 45;

fn many(a: &Ask) -> Reply {
    match a.n {
        n if n < MANY && n % 3 == 2 => {
            call(&format!("r{n}"), "read_file", json!({"path": format!("module_{}.rs", n % 8), "limit": 20}))
        }
        n if n < MANY => write(&format!("w{n}"), &format!("f_{n}.txt")),
        _ => say("All 45 steps are done."),
    }
}

#[tokio::test]
async fn a_task_of_45_tool_steps_is_worked_through_and_answered() {
    let d = run("a1 45 tool steps", How::Print, many).await;
    completed(&d);
    assert!(d.has("f_44.txt") || d.has("f_43.txt"), "the last writes were made");
    assert_eq!(d.result(), "All 45 steps are done.");
    assert!(d.json["steps"].as_u64().unwrap_or(0) > MANY as u64, "{}", d.json);
}

#[tokio::test]
async fn a_task_of_45_tool_steps_in_goal_mode_is_met_by_its_check() {
    let d = run("a2 45 tool steps", How::Goal("write f_43.txt --check test -f f_43.txt"), many).await;
    completed(&d);
    assert!(d.stderr.contains("Goal met"), "{}", d.stderr);
}

// ---------------------------------------------------------------------------------------------------------------
// (b) A turn that ends with words while the plan is not done.

/// The model plans three steps, does the first, and says it will go on, twice: as a model that tires does. When the
/// run is left to finish the task it asks it to go on, and it does steps 2 and 3.
fn tires(a: &Ask) -> Reply {
    let plan = json!({"title": "Three files", "steps": [
        {"title": "Make a.txt", "files": ["a.txt"]},
        {"title": "Make b.txt", "files": ["b.txt"]},
        {"title": "Make c.txt", "files": ["c.txt"]}]});
    match a.n {
        0 => call("p", "plan", plan),
        1 => write("w1", "a.txt"),
        2 => call("u", "plan", json!({"steps": [{"number": 1, "status": "done"}]})),
        3 => say("Step 1 is done. I will carry on with steps 2 and 3 next."),
        4 => say("Step 1 is done; steps 2 and 3 are next. Shall I go on?"),
        5 => write("w2", "b.txt"),
        6 => write("w3", "c.txt"),
        7 => call("u2", "plan", json!({"steps": [{"number": 2, "status": "done"}, {"number": 3, "status": "done"}]})),
        _ => say("All three steps are done."),
    }
}

#[tokio::test]
async fn a_run_does_not_end_with_words_while_the_plan_has_steps_open() {
    let d = run("b1 text-only, plan open", How::Print, tires).await;
    assert!(d.has("b.txt") && d.has("c.txt"), "the run ended with steps 2 and 3 not done: {}", d.json);
    assert!(d.result().ends_with("All three steps are done."), "{}", d.json);
    assert_eq!(d.code, Some(0), "{}", d.json);
}

#[tokio::test]
async fn a_goal_run_carries_on_after_a_turn_that_ended_with_words() {
    let d = run("b2 text-only, plan open", How::Goal("three files --check test -f c.txt"), tires).await;
    completed(&d);
    assert!(d.has("b.txt") && d.has("c.txt"), "{}", d.json);
}

/// No plan at all: the model says it has done "the first part" and asks whether to go on. The task was to make
/// all of f_0..f_5.
fn asks_leave(a: &Ask) -> Reply {
    match a.n {
        0..=1 => write(&format!("w{}", a.n), &format!("f_{}.txt", a.n)),
        2 => say("I made f_0 and f_1, the first part. Tell me if you want me to continue with the rest."),
        n if n < 7 => write(&format!("w{n}"), &format!("f_{}.txt", n - 1)),
        _ => say("All six files are made."),
    }
}

#[tokio::test]
async fn a_goal_run_whose_agent_asks_whether_to_go_on_is_asked_again_by_the_check() {
    let d = run("b3 asks to continue", How::Goal("six files --check test -f f_5.txt"), asks_leave).await;
    completed(&d);
    assert!(d.has("f_5.txt"), "{}", d.json);
}

// ---------------------------------------------------------------------------------------------------------------
// (c) An answer cut at its limit.

#[tokio::test]
async fn an_answer_cut_off_at_its_limit_once_is_carried_on() {
    let d = run("c1 length cut, text", How::Print, |a| match a.n {
        0 => write("w", "a.txt"),
        1 => cut("The first half of the report is "),
        _ => say("the second half."),
    })
    .await;
    completed(&d);
    assert!(d.result().contains("first half") && d.result().contains("second half."), "{}", d.json);
}

#[tokio::test]
async fn a_file_write_cut_off_at_the_limit_is_made_in_parts() {
    let d = run("c2 length cut, call", How::Print, |a| match a.n {
        0 => Reply::Events(vec![call_event(
            "w1",
            "write_file",
            "{\"path\": \"big.txt\", \"content\": \"half of it",
            Some("length"),
        )]),
        1 => call("w2", "write_file", json!({"path": "big.txt", "content": "part 1\n"})),
        2 => call("w3", "write_file", json!({"path": "big.txt", "content": "part 2\n", "append": true})),
        _ => say("big.txt is written in two parts."),
    })
    .await;
    completed(&d);
    assert_eq!(std::fs::read_to_string(d.project.path().join("big.txt")).unwrap_or_default(), "part 1\npart 2\n");
}

/// The same giant write cut off twice in the same place: the model did not take the hint.
#[tokio::test]
async fn a_write_cut_off_twice_in_the_same_place_is_not_the_end_of_the_run() {
    let d = run("c3 length cut twice, call", How::Print, |a| match a.n {
        0 | 1 => Reply::Events(vec![call_event(
            "w1",
            "write_file",
            "{\"path\": \"big.txt\", \"content\": \"half of it",
            Some("length"),
        )]),
        2 => call("w2", "write_file", json!({"path": "big.txt", "content": "short\n"})),
        _ => say("big.txt is written, short."),
    })
    .await;
    assert!(d.has("big.txt"), "the run ended at the second cut: exit {:?} {}", d.code, d.json);
    completed(&d);
}

/// An answer that is cut at its limit again and again, as a model that thinks at length is: twelve cuts, then it ends.
#[tokio::test]
async fn an_answer_cut_off_twelve_times_in_a_row_is_carried_to_its_end() {
    let d = run("c4 length cut x12, text", How::Print, |a| match a.n {
        0 => write("w", "a.txt"),
        n if n <= 12 => cut(&format!("part{n} ")),
        _ => say("END"),
    })
    .await;
    completed(&d);
    assert!(d.result().ends_with("END"), "the answer stops at its ninth part: {}", d.json);
}

#[tokio::test]
async fn an_answer_cut_off_twelve_times_in_goal_mode_is_carried_to_its_end() {
    let d = run("c5 length cut x12, text", How::Goal("a file --check test -f a.txt"), |a| match a.n {
        0 => write("w", "a.txt"),
        n if n <= 12 => cut(&format!("part{n} ")),
        _ => say("END"),
    })
    .await;
    completed(&d);
}

// ---------------------------------------------------------------------------------------------------------------
// (d) A burst of 429 / 500 / 529 in the middle of a task.

/// Ten steps, the model's server failing `burst` times (with `status`) before the sixth step, then the rest.
fn bursts(status: u16, after: Option<u64>, burst: usize) -> impl Fn(&Ask) -> Reply + Send + Sync {
    move |a| match a.n {
        n if n < 5 => write(&format!("w{n}"), &format!("f_{n}.txt")),
        n if n < 5 + burst => Reply::Status(status, after),
        n if n < 10 + burst => write(&format!("w{n}"), &format!("f_{}.txt", n - burst)),
        _ => say("Ten files are made."),
    }
}

#[tokio::test]
async fn an_overload_of_three_in_a_row_is_waited_out() {
    let d = run("d1 529 x3", How::Print, bursts(529, None, 3)).await;
    completed(&d);
    assert!(d.has("f_9.txt"), "{}", d.json);
}

#[tokio::test]
async fn a_rate_limit_of_eight_in_a_row_is_waited_out_by_a_run_nobody_watches() {
    let d = run("d2 429 x8", How::Print, bursts(429, Some(1), 8)).await;
    assert!(d.has("f_9.txt"), "the run ended in the burst: exit {:?} {}", d.code, d.json);
    completed(&d);
}

#[tokio::test]
async fn a_server_error_of_eight_in_a_row_is_waited_out_by_a_run_nobody_watches() {
    let d = run("d3 500 x8", How::Print, bursts(500, Some(1), 8)).await;
    assert!(d.has("f_9.txt"), "the run ended in the burst: exit {:?} {}", d.code, d.json);
    completed(&d);
}

#[tokio::test]
async fn an_overload_of_eight_in_a_row_is_waited_out_by_a_run_nobody_watches() {
    let d = run("d4 529 x8", How::Print, bursts(529, Some(1), 8)).await;
    assert!(d.has("f_9.txt"), "the run ended in the burst: exit {:?} {}", d.code, d.json);
    completed(&d);
}

#[tokio::test]
async fn a_gateway_that_is_away_for_eight_requests_is_waited_through() {
    let d = run("d5 503 x8", How::Print, bursts(503, Some(1), 8)).await;
    completed(&d);
    assert!(d.has("f_9.txt"), "{}", d.json);
}

#[tokio::test]
async fn a_goal_run_is_not_ended_by_a_burst_of_529() {
    let d = run("d6 529 x8", How::Goal("ten files --check test -f f_9.txt"), bursts(529, Some(1), 8)).await;
    assert!(d.has("f_9.txt"), "the goal run ended in the burst: exit {:?} {}", d.code, d.json);
    completed(&d);
}

// ---------------------------------------------------------------------------------------------------------------
// (e) A stream that drops in the middle of an answer.

#[tokio::test]
async fn a_stream_that_ends_with_no_finish_mid_answer_is_carried_on() {
    let d = run("e1 stream ends, text", How::Print, |a| match a.n {
        0 => write("w", "a.txt"),
        1 => Reply::Ends(vec![delta("The report begins and ", None)]),
        _ => say("goes on to its end."),
    })
    .await;
    completed(&d);
    assert!(d.result().contains("begins and") && d.result().contains("goes on to its end."), "{}", d.json);
}

#[tokio::test]
async fn a_connection_reset_mid_answer_is_carried_on() {
    let d = run_in("e2 reset, text", How::Print, World { raw: true, ..Default::default() }, |a| match a.n {
        0 => write("w", "a.txt"),
        1 => Reply::Abort(vec![delta("The report begins and ", None)]),
        _ => say("goes on to its end."),
    })
    .await;
    completed(&d);
    assert!(d.result().contains("goes on to its end."), "{}", d.json);
}

#[tokio::test]
async fn a_connection_reset_in_the_middle_of_a_call_is_made_again() {
    let d = run_in("e3 reset, call", How::Print, World { raw: true, ..Default::default() }, |a| match a.n {
        0 => Reply::Abort(vec![call_event("w1", "write_file", "{\"path\": \"a.txt\", \"content\": \"half", None)]),
        1 => write("w2", "a.txt"),
        _ => say("a.txt is made."),
    })
    .await;
    completed(&d);
    assert!(d.has("a.txt"), "{}", d.json);
}

#[tokio::test]
async fn a_stream_that_breaks_before_it_begins_three_times_is_tried_again() {
    let d = run("e4 empty stream x3", How::Print, |a| match a.n {
        0 => write("w", "a.txt"),
        1..=3 => Reply::Nothing,
        _ => say("Done after the breaks."),
    })
    .await;
    completed(&d);
    assert_eq!(d.result(), "Done after the breaks.");
}

/// A network that drops the stream after the first words of every answer for a while: ten answers in a row.
#[tokio::test]
async fn a_connection_that_drops_mid_answer_ten_times_in_a_row_does_not_end_the_task() {
    let d = run_in("e5 reset x10", How::Print, World { raw: true, ..Default::default() }, |a| match a.n {
        0 => write("w", "a.txt"),
        n if n <= 10 => Reply::Abort(vec![delta(&format!("bit{n} "), None)]),
        _ => say("END"),
    })
    .await;
    completed(&d);
    assert!(d.result().ends_with("END"), "{}", d.json);
}

// ---------------------------------------------------------------------------------------------------------------
// (f) A context that fills and must be compacted in the middle of the task.

const WINDOW: u64 = 16_384;
const STEPS: usize = 60;

/// Sixty steps, each with about a fortieth of the window said, the work in the plan; the answer at the end.
fn fills(a: &Ask) -> Reply {
    let words = |n: usize| {
        let mut s = format!("Step {n}.");
        let mut i = 0;
        while s.len() < (WINDOW as f64 * 3.5 / 40.0) as usize {
            s.push_str(&format!(" w{n}x{i}"));
            i += 1;
        }
        s
    };
    let (name, args) = match a.n {
        0 => ("plan", json!({"title": "Lexer", "steps": [{"title": "Repair the span arithmetic", "check": "read"}]})),
        n if n == STEPS - 1 => ("plan", json!({"steps": [{"number": 1, "status": "done"}]})),
        n if n < STEPS && n % 10 == 0 => ("write_file", json!({"path": format!("out_{n}.txt"), "content": "done\n"})),
        n if n < STEPS => ("read_file", json!({"path": format!("module_{}.rs", n % 8), "limit": 120})),
        _ => return say("The lexer is repaired."),
    };
    let call =
        json!({"index": 0, "id": format!("c{}", a.n), "function": {"name": name, "arguments": args.to_string()}});
    Reply::Events(vec![
        json!({"choices": [{"delta": {"content": words(a.n), "tool_calls": [call]}, "finish_reason": "tool_calls"}]}),
    ])
}

#[tokio::test]
async fn a_task_that_fills_the_window_is_compacted_and_finished() {
    let d = run_in("f1 compaction", How::Print, World { window: Some(WINDOW), ..Default::default() }, fills).await;
    completed(&d);
    assert!(d.result().contains("The lexer is repaired."), "{}", d.json);
    let seen = d.seen.lock().expect("lock");
    assert!(seen.summaries >= 1, "the context never needed compacting: the scenario is too small");
    // The task and the plan are still in the last request.
    let last = seen.all.iter().rev().find(|b| is_turn(b)).expect("a request").to_string();
    assert!(
        last.contains(TASK) && last.contains("Repair the span arithmetic"),
        "the task or the plan is gone after compaction"
    );
}

#[tokio::test]
async fn a_goal_run_that_fills_the_window_is_compacted_and_met() {
    let d = run_in(
        "f2 compaction",
        How::Goal("repair --check test -f out_50.txt"),
        World { window: Some(WINDOW), ..Default::default() },
        fills,
    )
    .await;
    completed(&d);
}

/// The summary request itself is refused (500) every time: the task goes on with older results cleared.
#[tokio::test]
async fn a_summary_that_cannot_be_had_does_not_end_the_task() {
    let d =
        run_with("f3 summary fails", How::Print, World { window: Some(WINDOW), ..Default::default() }, fills, |_| {
            Reply::Status(500, Some(1))
        })
        .await;
    assert!(d.has("out_50.txt"), "the run ended when it could not summarise: exit {:?} {}", d.code, d.json);
    completed(&d);
}

/// The server's own window is smaller than the one Code Arena thinks it has: at the 30th request it answers 400 with
/// the words every engine uses for it. The run compacts and asks again.
#[tokio::test]
async fn a_window_the_server_says_is_exceeded_is_compacted_for_and_the_task_goes_on() {
    let d = run_in(
        "f4 server says window exceeded",
        How::Print,
        World { window: Some(131_072), ..Default::default() },
        |a| {
            if a.n == 30 {
                return Reply::Status(400, None);
            }
            fills(a)
        },
    )
    .await;
    assert!(d.has("out_50.txt"), "the run ended at the 400: exit {:?} {}", d.code, d.json);
    completed(&d);
}
