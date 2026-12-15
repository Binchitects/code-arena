//! The IDE ends as a handshake: told `quit`, the driver stops the turn that runs, the person's background tasks, the
//! jobs and the schedule runs it started (and the commands they run), says `bye`, and the process ends; a schedule
//! run the system's timer started goes on (Decision 1). A TERM ends it the same way. Stop in the Automation view,
//! unlike quitting, ends a schedule's run whichever process runs it, and the command the run runs.
#![cfg(target_os = "linux")]

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A process of the test's, killed when the test ends however it ends.
struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn code_arena(home: &Path, gateway: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "http://127.0.0.1:1")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
    c
}

/// The IDE started on a folder with `args` before it, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str, args: &[&str]) -> (Kill, Page) {
    let mut child = code_arena(home, gateway)
        .args(["ide", "--no-open"])
        .args(args)
        .arg("-C")
        .arg(folder)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let mut said = Vec::new();
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| {
            said.push(l.clone());
            l.split("The IDE: ").nth(1).map(str::to_string)
        })
        .unwrap_or_else(|| panic!("the address: {said:?}"));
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
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// Waits for what is looked for, as long as a slow machine may need.
fn waited<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(Instant::now() < end, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether a process runs (one that ended and was not waited for yet does not).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| !rest.starts_with('Z')))
        .unwrap_or(false)
}

/// Whether a process killed already has ended, given the moment a killed process takes to go.
fn gone(pid: u32) -> bool {
    let end = Instant::now() + Duration::from_secs(2);
    while alive(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    !alive(pid)
}

/// The IDE's process ended by itself, in time.
fn ended(ide: &mut Kill) -> std::process::ExitStatus {
    waited("the IDE to end", || ide.0.try_wait().expect("waits"))
}

/// A home with no Arena tools, no chat sync and no sandbox (what is tested is the driver, not bubblewrap).
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                          "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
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

/// A model that makes the calls given for what its last message from the person says, and says "Done." to anything
/// else (and once a call has its result).
struct Model(Vec<(&'static str, Value)>);

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let done = body["messages"].as_array().is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        let persons = last_persons(&body);
        let calls = self.0.iter().find(|(asked, _)| persons.contains(asked)).map(|(_, calls)| calls);
        let event = match calls {
            Some(calls) if !done => {
                json!({"choices": [{"delta": {"tool_calls": calls}, "finish_reason": "tool_calls"}]})
            }
            _ => json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}),
        };
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn model(asked: &'static str, calls: Value) -> wiremock::MockServer {
    models(vec![(asked, calls)]).await
}

async fn models(said: Vec<(&'static str, Value)>) -> wiremock::MockServer {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model(said))
        .mount(&gateway)
        .await;
    gateway
}

/// A command that keeps its pid in `file` (in its folder), then waits.
const WAITS: &str = "echo $$ > run.pid; exec sleep 30";

/// The pid a command kept in `file` in `folder`, once it is there.
fn kept_pid(folder: &Path, file: &str) -> u32 {
    waited(&format!("the pid in {file}"), || std::fs::read_to_string(folder.join(file)).ok()?.trim().parse().ok())
}

/// The job `id` in a `jobs` message, when it has it.
fn job_in(v: &Value, id: &str) -> Option<Value> {
    (v["type"] == "jobs").then(|| v["items"].as_array()?.iter().find(|j| j["id"] == id).cloned()).flatten()
}

fn shell(id: &str, command: &str, background: bool) -> Value {
    let args = json!({"command": command, "background": background}).to_string();
    json!({"index": 0, "id": id, "function": {"name": "run_shell", "arguments": args}})
}

#[tokio::test]
async fn quit_while_a_turn_runs_stops_it_and_its_background_job_then_bye_comes_and_the_ide_ends() {
    let mut calls = vec![shell("server", "echo $$ > job.pid; exec sleep 1000", true), shell("wait", "sleep 60", false)];
    calls[1]["index"] = json!(1);
    let gateway = model("do the work", json!(calls)).await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (mut ide, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "yolo"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "do the work"})).await;
    until(page, |v| v["type"] == "tool_start" && v["id"] == "wait").await;
    let job: u32 =
        waited("the job's pid", || std::fs::read_to_string(folder.path().join("job.pid")).ok()?.trim().parse().ok());
    assert!(alive(job), "the background job runs");

    say(page, json!({"type": "quit"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["stopped"], true, "the turn is stopped as Stop stops it: {end}");
    until(page, |v| v["type"] == "bye").await;
    assert!(!alive(job), "the job's process group is gone by bye");
    assert!(ended(&mut ide).success(), "the IDE ends once it has said bye");
}

/// A schedule added as the person adds it, in yolo mode.
fn add(home: &Path, gateway: &str, folder: &Path, name: &str, prompt: &str) {
    let out = code_arena(home, gateway)
        .args(["schedule", "add", name, "--every", "2h", "--mode", "yolo", "-C"])
        .arg(folder)
        .arg(prompt)
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// A schedule's newest run record.
fn newest(home: &Path, name: &str) -> Option<Value> {
    let dir: PathBuf = home.join("config").join("schedules").join(name);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    serde_json::from_str(&std::fs::read_to_string(files.pop()?).ok()?).ok()
}

/// The pid of the `code-arena -p` a schedule's newest run started, once it is recorded.
fn run_pid(home: &Path, name: &str) -> u32 {
    waited(&format!("{name}'s run to start"), || newest(home, name)?["pid"]["pid"].as_u64().map(|p| p as u32))
}

#[tokio::test]
async fn as_the_ide_ends_the_schedule_run_it_started_stops_and_the_one_the_timer_started_goes_on() {
    let gateway = model("hold on", json!([shell("wait", WAITS, false)])).await;
    let (gateway, home, folder) = (gateway.uri(), home(), tempfile::tempdir().expect("folder"));
    let elsewhere = tempfile::tempdir().expect("folder");
    add(home.path(), &gateway, folder.path(), "mine", "hold on, mine");
    add(home.path(), &gateway, elsewhere.path(), "theirs", "hold on, theirs");
    // The system's timer runs one, as a process of its own.
    let timer = Kill(
        code_arena(home.path(), &gateway)
            .args(["schedule", "run", "theirs"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("runs"),
    );
    let theirs = run_pid(home.path(), "theirs");
    let theirs_command = kept_pid(elsewhere.path(), "run.pid");
    // Its session begun, so the session store is made before the IDE opens it.
    waited("its session", || newest(home.path(), "theirs")?["session"].as_str().map(|_| ()));
    let (mut ide, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "schedule_run", "name": "mine"})).await;
    let mine = run_pid(home.path(), "mine");
    let command = kept_pid(folder.path(), "run.pid");
    assert!(alive(mine) && alive(theirs) && alive(command));

    say(page, json!({"type": "quit"})).await;
    until(page, |v| v["type"] == "bye").await;
    assert!(!alive(mine), "the IDE's run is stopped by bye");
    assert!(gone(command), "and so is the command it ran");
    let record = newest(home.path(), "mine").expect("its record");
    assert_eq!(record["outcome"], json!({"state": "interrupted"}), "its end is recorded by bye: {record}");
    assert!(ended(&mut ide).success());
    assert!(alive(theirs) && alive(theirs_command), "the timer's run goes on");
    assert_eq!(newest(home.path(), "theirs").expect("its record")["outcome"], json!({"state": "running"}));

    // The timer's run asked to stop as Ctrl+C asks it: the command it ran too.
    let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(timer.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
    waited("the timer's run to stop", || (!alive(theirs)).then_some(()));
    assert!(gone(theirs_command), "the timer's run's command ended with it");
}

/// Stop in the Automation view ends a schedule's run whichever process runs it: one the IDE started, and one the
/// system's timer runs. Each reads stopped once the stop is told, and the timer's runner ends by itself.
#[tokio::test]
async fn stop_ends_a_schedule_run_the_ide_started_and_one_the_timer_runs_and_each_reads_stopped() {
    let gateway = model("hold on", json!([shell("wait", WAITS, false)])).await;
    let (gateway, home, folder) = (gateway.uri(), home(), tempfile::tempdir().expect("folder"));
    let elsewhere = tempfile::tempdir().expect("folder");
    add(home.path(), &gateway, folder.path(), "mine", "hold on, mine");
    add(home.path(), &gateway, elsewhere.path(), "theirs", "hold on, theirs");
    let mut timer = Kill(
        code_arena(home.path(), &gateway)
            .args(["schedule", "run", "theirs"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("runs"),
    );
    let theirs = run_pid(home.path(), "theirs");
    let theirs_command = kept_pid(elsewhere.path(), "run.pid");
    waited("its session", || newest(home.path(), "theirs")?["session"].as_str().map(|_| ()));
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "schedule_run", "name": "mine"})).await;
    let mine = run_pid(home.path(), "mine");
    let command = kept_pid(folder.path(), "run.pid");

    for (name, pid, command) in [("mine", mine, command), ("theirs", theirs, theirs_command)] {
        assert!(alive(command), "{name}'s command runs");
        say(page, json!({"type": "schedule_stop", "name": name, "key": name})).await;
        let told = until(page, |v| v["type"] == "notice" && v["of"] == "schedule_stop").await;
        assert_eq!((told["text"].as_str(), &told["error"]), (Some(format!("Stopped {name}.").as_str()), &json!(false)));
        assert!(!alive(pid), "{name}'s session has ended by the time the stop is told");
        assert!(gone(command), "and so has the command it ran");
        let record = newest(home.path(), name).expect("its record");
        assert_eq!(record["outcome"], json!({"state": "stopped"}), "{record}");
        let listed = until(page, |v| v["type"] == "automation").await;
        let row = listed["schedules"].as_array().and_then(|a| a.iter().find(|s| s["name"] == name)).cloned();
        let row = row.expect("its row");
        assert_eq!((&row["running"], &row["last_status"]), (&json!(false), &json!("stopped")), "{row}");
    }
    assert_eq!(ended(&mut timer).code(), Some(1), "the timer's runner ends once its run is stopped");
}

/// The person's background task allowed to run a command: quitting stops it, and its command, by `bye`.
#[tokio::test]
async fn quit_while_a_task_of_the_persons_runs_a_command_stops_it_and_the_command_by_bye() {
    let gateway = model("the task's work", json!([shell("work", WAITS, false)])).await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (mut ide, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "auto-edit"]).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    let session = state["session"].as_str().expect("session").to_string();
    say(page, json!({"type": "agent_task_new", "prompt": "do the task's work", "edits": true})).await;
    let started = until(page, |v| v["type"] == "agent_task_new").await;
    let id = format!("sub-agent:{session}/{}", started["id"].as_str().unwrap_or_else(|| panic!("{started}")));
    // Its command waits on its row: allowed once.
    let v = until(page, |v| job_in(v, &id).is_some_and(|j| j["state"] == "waiting")).await;
    let ask = job_in(&v, &id).and_then(|j| j["ask"].as_u64()).unwrap_or_else(|| panic!("its question: {v}"));
    say(page, json!({"type": "job_answer", "id": id, "ask": ask, "answer": "yes"})).await;
    let command = kept_pid(folder.path(), "run.pid");
    assert!(alive(command), "the task's command runs");

    say(page, json!({"type": "quit"})).await;
    until(page, |v| v["type"] == "bye").await;
    assert!(gone(command), "the task's command is gone by bye");
    assert!(ended(&mut ide).success());
}

/// A TERM ends the IDE as `quit` does: the session's background job and the schedule run it started are stopped,
/// with the run's command, and the run reads interrupted.
#[tokio::test]
async fn a_term_ends_the_ide_as_quit_does_and_what_it_started_ends_with_it() {
    let gateway = models(vec![
        ("do the work", json!([shell("server", "echo $$ > job.pid; exec sleep 1000", true)])),
        ("hold on", json!([shell("wait", WAITS, false)])),
    ])
    .await;
    let (gateway, home, folder) = (gateway.uri(), home(), tempfile::tempdir().expect("folder"));
    add(home.path(), &gateway, folder.path(), "mine", "hold on, mine");
    let (mut ide, mut page) = ide(home.path(), folder.path(), &gateway, &["--mode", "yolo"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "do the work"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let job = kept_pid(folder.path(), "job.pid");
    say(page, json!({"type": "schedule_run", "name": "mine"})).await;
    let run = run_pid(home.path(), "mine");
    let command = kept_pid(folder.path(), "run.pid");
    assert!(alive(job) && alive(run) && alive(command));

    let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(ide.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
    ended(&mut ide);
    assert!(!alive(job), "the background job ended with the IDE");
    assert!(!alive(run) && gone(command), "the schedule's run and its command too");
    let record = newest(home.path(), "mine").expect("its record");
    assert_eq!(record["outcome"], json!({"state": "interrupted"}), "{record}");
}
