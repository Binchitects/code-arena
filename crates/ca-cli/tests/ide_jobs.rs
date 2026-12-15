//! Every kind of job in one list against the program as people run it: the agent's command in the background, a
//! task of tasks.json, the person's background tasks and a schedule's run each appear once with one id; a stop goes
//! to each one's own store; and once the IDE is killed and started again, the tasks that completed, failed, were
//! stopped and were cut short are told apart.

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

thread_local! {
    /// The messages passed over, for [`event`] (the test runs on one thread).
    static PASSED: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
            PASSED.with_borrow_mut(|p| p.push(v));
        }
    }
}

/// What happens of itself, said once: it may have come before the reply that was waited for first.
async fn event(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    match PASSED.with_borrow(|p| p.iter().find(|v| is(v)).cloned()) {
        Some(v) => v,
        None => until(page, is).await,
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// The jobs as the driver lists them now.
async fn jobs(page: &mut Page) -> Vec<Value> {
    say(page, json!({"type": "jobs"})).await;
    until(page, |v| v["type"] == "jobs").await["items"].as_array().cloned().unwrap_or_default()
}

/// The one job of `kind` whose title has `words` in it, and how many there are.
fn the(all: &[Value], kind: &str, words: &str) -> (Value, usize) {
    let found: Vec<&Value> =
        all.iter().filter(|j| j["kind"] == kind && j["title"].as_str().is_some_and(|t| t.contains(words))).collect();
    (found.first().map(|j| (*j).clone()).unwrap_or(Value::Null), found.len())
}

/// What the person's last message in a request said.
fn last_persons(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let Some(m) = messages.iter().rev().find(|m| m["role"] == "user") else { return String::new() };
    match &m["content"] {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// A model that starts a command in the background when asked to do the work (once: it is done when the command's
/// result comes back), keeps a task that holds waiting,
/// refuses one that breaks, and says "Done." to anything else.
struct Model;

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let asked = last_persons(&body);
        let stream = |event: Value| {
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
        };
        let answered = body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["role"] == "tool");
        if asked.contains("do the work") && !answered {
            let call = json!([{"index": 0, "id": "c1", "function": {"name": "run_shell",
                "arguments": json!({"command": "sleep 40", "background": true}).to_string()}}]);
            return stream(json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}));
        }
        if asked.contains("Break") {
            return wiremock::ResponseTemplate::new(400)
                .set_body_string("{\"error\": {\"message\": \"no such model\"}}");
        }
        let done = stream(json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}));
        if asked.contains("Hold") { done.set_delay(Duration::from_secs(300)) } else { done }
    }
}

/// The person's background task, started; its id.
async fn task(page: &mut Page, prompt: &str) -> String {
    say(page, json!({"type": "agent_task_new", "prompt": prompt, "edits": false})).await;
    let started = until(page, |v| v["type"] == "agent_task_new").await;
    assert_eq!(started["error"], Value::Null, "{started}");
    started["id"].as_str().expect("id").to_string()
}

/// A schedule's lock, held (until what this gives is dropped) as a process running it holds it.
fn hold(f: &Path) -> impl Sized + use<> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    let file = open.open(f).expect("lock file");
    nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusiveNonblock).expect("held")
}

/// `job_open{id}`, and what it was answered.
async fn open(page: &mut Page, id: &str) -> Value {
    say(page, json!({"type": "job_open", "id": id})).await;
    until(page, |v| v["type"] == "job_open" && v["id"] == id).await
}

/// `job_stop{id}`, and what it was answered.
async fn stop(page: &mut Page, id: &str) -> Value {
    say(page, json!({"type": "job_stop", "id": id})).await;
    until(page, |v| v["type"] == "job_stop" && v["id"] == id).await
}

/// Waits for the task's `agent` event that says it is `status`.
async fn task_is(page: &mut Page, id: &str, status: &str) {
    event(page, |v| v["type"] == "agent" && v["id"] == id && v["status"] == status).await;
}

#[tokio::test]
async fn every_kind_of_job_is_listed_once_stopped_by_its_own_store_and_told_apart_after_a_restart() {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "yolo", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    std::fs::create_dir_all(root.join(".vscode")).expect(".vscode");
    let tasks = json!({"version": "2.0.0", "tasks": [{"label": "serve", "type": "shell", "command": "sleep 40"}]});
    std::fs::write(root.join(".vscode/tasks.json"), tasks.to_string()).expect("tasks.json");
    // A schedule (off, so that it is not run meanwhile) with one run that ended well, as its runner records it.
    let schedule = json!([{"name": "nightly", "prompt": "Read the notes.", "folder": root, "every": 86400,
                           "mode": "plan", "added": 0, "off": true},
                          {"name": "hourly", "prompt": "Read the drafts.", "folder": root, "every": 3600,
                           "mode": "plan", "added": 0, "off": true}]);
    std::fs::write(config.join("schedules.json"), schedule.to_string()).expect("schedules");
    let runs = config.join("schedules").join("nightly");
    std::fs::create_dir_all(&runs).expect("runs");
    let run = json!({"id": "20261129-090000.000", "runner": {"pid": 1, "start": null}, "started": 1_764_406_800_i64,
                     "ended": 1_764_406_860_i64, "outcome": {"state": "ok"}, "session": "sched-1",
                     "log": runs.join("20261129-090000.000.log")});
    std::fs::write(runs.join("20261129-090000.000.json"), run.to_string()).expect("run");
    // Another schedule's run at work in a process of its own (this one), which holds its lock.
    let held = hold(&config.join("schedules").join("hourly.lock"));
    let hourly = config.join("schedules").join("hourly");
    std::fs::create_dir_all(&hourly).expect("runs");
    let run = json!({"id": "20261129-100000.000", "runner": {"pid": std::process::id(), "start": null},
                     "started": 1_764_410_400_i64, "outcome": {"state": "running"},
                     "log": hourly.join("20261129-100000.000.log")});
    std::fs::write(hourly.join("20261129-100000.000.json"), run.to_string()).expect("run");
    // An Arena agent's run an IDE (this process) started and follows: its record, as that IDE keeps it.
    let jobs_dir = data.join("jobs");
    std::fs::create_dir_all(&jobs_dir).expect("jobs");
    let hex: String = "arena:r9".bytes().map(|b| format!("{b:02x}")).collect();
    let arena = json!({"id": "arena:r9", "kind": "arena", "title": "Triage", "state": "running", "owner": "s0",
                       "started_ms": 1, "runner": {"pid": std::process::id(), "start": null}});
    std::fs::write(jobs_dir.join(format!("{hex}.json")), arena.to_string()).expect("arena");

    let (mut child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    // The agent's command in the background, the folder's task, and the person's tasks: each ends its own way.
    say(page, json!({"type": "send", "text": "do the work"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    say(page, json!({"type": "task_run", "label": "serve"})).await;
    let serve_terminal =
        until(page, |v| v["type"] == "task_started" && v["label"] == "serve").await["terminal"].clone();
    let done = task(page, "Tidy the notes.").await;
    task_is(page, &done, "done").await;
    let broke = task(page, "Break the notes.").await;
    task_is(page, &broke, "failed").await;
    task(page, "Hold the notes.").await;
    let stopped = task(page, "Hold the drafts.").await;
    say(page, json!({"type": "loop_add", "every": "1h", "prompt": "Read the notes.", "edits": false})).await;
    let added = until(page, |v| v["type"] == "loop_add").await;
    assert_eq!(added["id"], 1, "{added}");

    let all = jobs(page).await;
    let (shell, n) = the(&all, "shell", "sleep 40");
    assert_eq!((n, &shell["state"], &shell["result"]), (1, &json!("running"), &json!("in the background")), "{all:?}");
    let (serve, n) = the(&all, "task", "serve");
    assert_eq!((n, serve["id"].as_str(), &serve["state"]), (1, Some("task:serve"), &json!("running")), "{all:?}");
    for (words, state) in [("Tidy", "completed"), ("Break", "failed"), ("Hold the notes", "running")] {
        let (j, n) = the(&all, "sub-agent", words);
        assert_eq!((n, j["state"].as_str()), (1, Some(state)), "{words}: {all:?}");
        assert_eq!(j["scope"]["mode"], "plan", "a task that only reads works in plan mode: {j}");
    }
    let (nightly, n) = the(&all, "schedule", "nightly");
    assert_eq!((n, nightly["id"].as_str()), (1, Some("schedule:nightly/20261129-090000.000")), "{all:?}");
    assert_eq!((&nightly["state"], &nightly["owner"]), (&json!("completed"), &json!("sched-1")));
    let mut ids: Vec<&str> = all.iter().filter_map(|j| j["id"].as_str()).collect();
    ids.sort_unstable();
    let had = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), had, "one id for each job: {ids:?}");

    // Each stop goes to its own store, and the list then says so.
    let said = stop(page, shell["id"].as_str().expect("id")).await;
    assert!(said["error"].is_null(), "{said}");
    event(page, |v| v["type"] == "tasks" && v["jobs"][0]["status"] == "stopped").await;
    let said = stop(page, "task:serve").await;
    assert!(said["error"].is_null(), "{said}");
    event(page, |v| v["type"] == "task_ended" && v["label"] == "serve").await;
    let said = stop(page, the(&all, "sub-agent", "Hold the drafts").0["id"].as_str().expect("id")).await;
    assert!(said["error"].is_null(), "{said}");
    task_is(page, &stopped, "stopped").await;
    let (lp, n) = the(&all, "loop", "Read the notes");
    assert_eq!((n, lp["id"].as_str(), &lp["state"]), (1, Some("loop:1"), &json!("running")), "{all:?}");
    // The loop is the session's, stopped between turns: its own reply may come before or after this one's.
    say(page, json!({"type": "job_stop", "id": "loop:1"})).await;
    let (mut said, mut gone) = (Value::Null, Value::Null);
    while said.is_null() || gone.is_null() {
        let m = until(page, |v| (v["type"] == "job_stop" && v["id"] == "loop:1") || v["type"] == "loop_stop").await;
        if m["type"] == "job_stop" { said = m } else { gone = m }
    }
    assert!(said["error"].is_null(), "{said}");
    assert_eq!((&gone["id"], &gone["error"]), (&json!(1), &Value::Null), "{gone}");
    let said = stop(page, nightly["id"].as_str().expect("id")).await;
    assert_eq!(said["error"], "That job has ended already.", "{said}");
    // A schedule's run at work is stopped by its schedule's own stop. Its runner gone (its lock let go), with no
    // session begun yet, it is recorded stopped by the stop itself.
    let (run, n) = the(&all, "schedule", "hourly");
    assert_eq!((n, &run["state"]), (1, &json!("running")), "{all:?}");
    drop(held);
    let said = stop(page, run["id"].as_str().expect("id")).await;
    assert_eq!(said["text"], "Stopped hourly.", "{said}");
    let log = open(page, run["id"].as_str().expect("id")).await;
    assert_eq!(log["log"], hourly.join("20261129-100000.000.log").display().to_string(), "{log}");
    let (r9, n) = the(&all, "arena", "Triage");
    assert_eq!((n, r9["id"].as_str(), &r9["state"]), (1, Some("arena:r9"), &json!("running")), "{all:?}");
    let said = stop(page, "arena:r9").await;
    assert_eq!(said["error"], "Arena has no way to stop a run from here: it goes on in Arena.", "{said}");
    assert_eq!(open(page, "arena:r9").await["arena_run"], "r9");
    assert_eq!(open(page, "task:serve").await["terminal"], serve_terminal);
    assert_eq!(open(page, shell["id"].as_str().expect("id")).await["job"], 1);
    let all = jobs(page).await;
    for (kind, words, state) in [
        ("shell", "sleep 40", "stopped"),
        ("task", "serve", "stopped"),
        ("sub-agent", "Hold the drafts", "stopped"),
        ("schedule", "hourly", "stopped"),
    ] {
        assert_eq!(the(&all, kind, words).0["state"], state, "{kind} {words}: {all:?}");
    }
    assert_eq!(the(&all, "loop", "Read the notes").1, 0, "a loop stopped is gone from its store: {all:?}");
    let opened = open(page, the(&all, "sub-agent", "Tidy").0["id"].as_str().expect("id")).await;
    assert_eq!(opened["agent_task"], done.as_str(), "{opened}");

    // The IDE killed while a task is at work, and started again on the same data.
    let _ = child.0.kill();
    let _ = child.0.wait();
    let session = the(&all, "sub-agent", "Tidy").0["owner"].as_str().expect("owner").to_string();
    jobs_after(home.path(), &root, &gateway.uri(), &session).await;
}

/// The jobs a new IDE lists on the same data, the four ends of the person's tasks told apart in it, once the
/// session they were begun in is taken up again and another task is begun there.
async fn jobs_after(home: &Path, root: &Path, gateway: &str, session: &str) {
    PASSED.with_borrow_mut(Vec::clear);
    let (_child, mut page) = ide(home, root, gateway).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    // The session taken up again: a task begun in it now gives none of the ids kept from the IDE before.
    say(page, json!({"type": "session_resume", "id": session})).await;
    until(page, |v| v["type"] == "state" && v["session"] == session).await;
    let sorted = task(page, "Sort the notes.").await;
    task_is(page, &sorted, "done").await;
    let all = jobs(page).await;
    assert_eq!(the(&all, "sub-agent", "Sort").0["state"], "completed", "{all:?}");
    for (words, state) in
        [("Tidy", "completed"), ("Break", "failed"), ("Hold the drafts", "stopped"), ("Hold the notes", "interrupted")]
    {
        let (j, n) = the(&all, "sub-agent", words);
        assert_eq!((n, j["state"].as_str()), (1, Some(state)), "{words}: {all:?}");
    }
    let (held, _) = the(&all, "sub-agent", "Hold the notes");
    assert!(held["ended_ms"].as_u64().is_some(), "{held}");
    assert_eq!(the(&all, "schedule", "nightly").0["state"], "completed", "{all:?}");
}
