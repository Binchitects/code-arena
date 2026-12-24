//! Schedules as the system's timer and the person run them: each run has a record of its own, one process at a time
//! runs a schedule, a run whose processes were killed reads as interrupted, one the person stops reads stopped, one
//! whose calls wait for a decision reads waiting, and a list that cannot be read is kept.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// The program with a gateway to answer its runs (Arena itself out of reach).
fn with_gateway(home: &Path, gateway: &str) -> Command {
    let mut c = code_arena(home);
    c.env("ARENA_URL", "http://127.0.0.1:1")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
    c
}

fn ok(out: Output) -> String {
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
    stdout.into_owned()
}

/// A model that answers each request with the same words, and counts the requests.
struct Answers(&'static str, std::sync::Arc<AtomicUsize>);

impl Respond for Answers {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        self.1.fetch_add(1, Ordering::SeqCst);
        let event = json!({"choices": [{"delta": {"content": self.0}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn gateway(words: &'static str) -> (MockServer, std::sync::Arc<AtomicUsize>) {
    let s = MockServer::start().await;
    let heard = std::sync::Arc::new(AtomicUsize::new(0));
    Mock::given(path("/v1/chat/completions")).respond_with(Answers(words, heard.clone())).mount(&s).await;
    (s, heard)
}

fn config(home: &Path) -> PathBuf {
    home.join("config")
}

/// A schedule added as the person adds it; with `ago`, as if added that many seconds ago (so it is due).
fn add(home: &Path, folder: &Path, name: &str, ago: i64) {
    ok(code_arena(home)
        .args(["schedule", "add", name, "--every", "2h", "-C"])
        .arg(folder)
        .args(["look", "around"])
        .output()
        .expect("runs"));
    let f = config(home).join("schedules.json");
    let mut all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    for s in all.as_array_mut().expect("list") {
        s["added"] = json!(s["added"].as_i64().expect("added") - ago);
    }
    std::fs::write(&f, all.to_string()).expect("write");
}

/// A schedule's run records, oldest first.
fn runs(home: &Path, name: &str) -> Vec<Value> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(config(home).join("schedules").join(name))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.sort();
    files.iter().map(|f| serde_json::from_str(&std::fs::read_to_string(f).expect("record")).expect("json")).collect()
}

/// Waits for what is looked for, as long as a slow machine may need.
#[cfg(unix)]
fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    use std::time::{Duration, Instant};
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(Instant::now() < end, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The schedule's lock, held (until what this gives is dropped) as another process running it holds it.
fn hold(home: &Path, name: &str) -> impl Sized {
    let f = config(home).join("schedules").join(format!("{name}.lock"));
    std::fs::create_dir_all(f.parent().expect("folder")).expect("folder");
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        let file = open.open(&f).expect("lock file");
        nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusiveNonblock).expect("held")
    }
    #[cfg(not(unix))]
    {
        // Opened shared with nobody, as the program holds it there.
        use std::os::windows::fs::OpenOptionsExt;
        open.share_mode(0).open(&f).expect("held")
    }
}

#[tokio::test]
async fn a_schedule_another_process_runs_is_not_run_again_until_it_lets_go() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path(), "nightly", 3 * 3600);
    let held = hold(home.path(), "nightly");
    let due = || with_gateway(home.path(), &gateway.uri()).args(["schedule", "due"]).output().expect("runs");
    assert_eq!(ok(due()), "", "nothing ran");
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    assert!(runs(home.path(), "nightly").is_empty());
    drop(held);
    assert_eq!(ok(due()).trim(), "1 schedule(s) ran.");
    assert_eq!(heard.load(Ordering::SeqCst), 1);
    let r = runs(home.path(), "nightly");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["outcome"], json!({"state": "ok"}));
    assert!(r[0]["ended"].is_i64() && r[0]["pid"]["pid"].is_u64(), "{}", r[0]);
    // The session it ran as, and its words in its own log.
    let session = r[0]["session"].as_str().expect("its session");
    assert!(!session.is_empty());
    let log = std::fs::read_to_string(r[0]["log"].as_str().expect("log")).expect("its log");
    assert!(log.contains("All is well."), "{log}");
    assert!(!log.contains("sk-test-only"));
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("(ok; next "), "{list}");
    assert_eq!(ok(due()), "", "it ran just now");
}

/// Two at once run it once. What shows that the lock is what keeps the second from running it is the test before
/// this one, whose lock is held throughout; here the second may also find the first's record.
#[tokio::test]
async fn two_looks_for_due_schedules_at_once_run_it_once() {
    let (gateway, heard) = gateway("Done.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path(), "nightly", 3 * 3600);
    let start = || {
        with_gateway(home.path(), &gateway.uri())
            .args(["schedule", "due"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("runs")
    };
    let (mut a, mut b) = (start(), start());
    assert!(a.wait().expect("a").success() && b.wait().expect("b").success());
    assert_eq!(runs(home.path(), "nightly").len(), 1);
    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

#[test]
fn a_list_that_cannot_be_read_is_kept_as_it_is_and_said() {
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(config(home.path())).expect("config");
    let f = config(home.path()).join("schedules.json");
    let typo = r#"[{"name": "nightly", "prompt": "look around", "every": 7200,]"#;
    std::fs::write(&f, typo).expect("write");
    // The first command to read it, and each after it, says so; none saves over it.
    for args in [
        ["schedule", "due"].as_slice(),
        &["schedule", "list"],
        &["schedule", "add", "x", "--every", "2h", "look"],
        &["schedule", "remove", "nightly"],
        &["schedule", "list"],
    ] {
        let out = code_arena(home.path()).args(args).output().expect("runs");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(said.contains("schedules.json cannot be read") && said.contains("schedules.json.bad"), "{said}");
    }
    assert_eq!(std::fs::read_to_string(&f).expect("kept"), typo);
    assert_eq!(std::fs::read_to_string(f.with_extension("json.bad")).expect("its copy"), typo);
}

/// Whether the process has ended (a zombie nobody reaps has: a container's first process may not reap).
#[cfg(unix)]
fn ended(pid: i32) -> bool {
    if cfg!(target_os = "linux") {
        return std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|t| t.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with(['Z', 'X'])))
            .unwrap_or(true);
    }
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err()
}

/// A gateway whose model does not answer for an hour, so a run against it waits until it is killed.
#[cfg(unix)]
async fn silent() -> MockServer {
    let silent = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(3600)))
        .mount(&silent)
        .await;
    silent
}

/// `code-arena schedule …` started against the gateway, its output nowhere.
#[cfg(unix)]
fn runner(home: &Path, gateway: &MockServer, args: &[&str]) -> std::process::Child {
    with_gateway(home, &gateway.uri())
        .arg("schedule")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("runs")
}

/// The pid of the `-p` of the schedule's newest run, once its record has that and its session.
#[cfg(unix)]
fn session_started(home: &Path, name: &str) -> i32 {
    until("its session to start", || {
        let r = runs(home, name).pop()?;
        r["session"].as_str()?;
        r["pid"]["pid"].as_i64().map(|p| p as i32)
    })
}

/// `schedule run slow` started against a silent gateway: the runner, the gateway (kept while the run lasts), and the
/// pid of its `-p` once its session started.
#[cfg(unix)]
async fn slow_run(home: &Path, folder: &Path) -> (std::process::Child, MockServer, i32) {
    let silent = silent().await;
    add(home, folder, "slow", 0);
    let runner = runner(home, &silent, &["run", "slow"]);
    (runner, silent, session_started(home, "slow"))
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_whose_runner_was_killed_runs_while_its_session_does_then_reads_interrupted() {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::{Pid, getpgid};
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let (mut runner, _gateway, pid) = slow_run(home.path(), folder.path()).await;
    let r = runs(home.path(), "slow").remove(0);
    assert_eq!(r["outcome"], json!({"state": "running"}));
    assert_eq!(r["runner"]["pid"].as_u64(), Some(u64::from(runner.id())));
    assert_eq!(getpgid(Some(Pid::from_raw(pid))).expect("its group"), Pid::from_raw(pid), "a group of its own");
    let list = || ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list().contains("(running; "), "{}", list());
    runner.kill().expect("killed");
    runner.wait().expect("ended");
    // Its session runs on, so it is running still: not due, and not run again beside it.
    assert!(list().contains("(running; "), "{}", list());
    killpg(Pid::from_raw(pid), Signal::SIGKILL).expect("its group killed");
    until("its session to end", || ended(pid).then_some(()));
    assert!(list().contains("(interrupted; "), "{}", list());
    assert_eq!(runs(home.path(), "slow")[0]["outcome"], json!({"state": "running"}), "listing writes nothing");
    // Looking for due schedules records it, its session kept to be opened, and takes it up: nobody stopped it.
    ok(code_arena(home.path()).args(["schedule", "due"]).output().expect("runs"));
    let after = runs(home.path(), "slow");
    assert_eq!((after.len(), after[0]["outcome"].clone()), (2, json!({"state": "interrupted"})));
    assert_eq!((after[0]["cut"].clone(), after[1]["taken_up"].clone()), (json!(true), after[0]["id"].clone()));
    assert_eq!(after[0]["session"], r["session"]);
    assert!(after[0]["ended"].is_i64(), "ended when it was found ended: {}", after[0]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_whose_session_was_killed_is_recorded_interrupted_by_its_runner() {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let (mut runner, _gateway, pid) = slow_run(home.path(), folder.path()).await;
    killpg(Pid::from_raw(pid), Signal::SIGKILL).expect("its group killed");
    assert_eq!(runner.wait().expect("ended").code(), Some(1));
    let r = runs(home.path(), "slow").remove(0);
    assert_eq!(r["outcome"], json!({"state": "interrupted"}));
    assert!(r["ended"].is_i64() && r["session"].is_string(), "{r}");
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("(interrupted; "), "{list}");
}

/// Ctrl+C at the terminal (or a TERM, or the terminal closed) reaches the runner only: its `-p` leads a group of its
/// own. The runner passes it on, waits for its `-p` to end, records the run interrupted and ends as the signal says.
#[cfg(unix)]
#[tokio::test]
async fn a_run_whose_runner_is_asked_to_stop_stops_its_session_and_reads_interrupted() {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    for sig in [Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP] {
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        let (mut runner, _gateway, pid) = slow_run(home.path(), folder.path()).await;
        kill(Pid::from_raw(runner.id() as i32), sig).expect("asked to stop");
        let code = runner.wait().expect("ended").code();
        assert!(ended(pid), "{sig}: its session ended before its runner did");
        assert_eq!(code, Some(128 + sig as i32), "{sig}");
        let r = runs(home.path(), "slow").remove(0);
        assert_eq!(r["outcome"], json!({"state": "interrupted"}), "{sig}");
        assert!(r["ended"].is_i64() && r["session"].is_string(), "{sig}: {r}");
    }
}

/// Asked to stop while it runs the first of two due schedules, `schedule due` stops that run and begins no other.
#[cfg(unix)]
#[tokio::test]
async fn schedule_due_asked_to_stop_stops_its_run_and_begins_no_other() {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let silent = silent().await;
    add(home.path(), folder.path(), "first", 3 * 3600);
    add(home.path(), folder.path(), "second", 3 * 3600);
    let mut due = runner(home.path(), &silent, &["due"]);
    let pid = session_started(home.path(), "first");
    kill(Pid::from_raw(due.id() as i32), Signal::SIGTERM).expect("asked to stop");
    assert_eq!(due.wait().expect("ended").code(), Some(128 + Signal::SIGTERM as i32));
    assert!(ended(pid), "its session ended before it did");
    let r = runs(home.path(), "first");
    assert_eq!((r.len(), r[0]["outcome"].clone()), (1, json!({"state": "interrupted"})));
    assert!(r[0]["ended"].is_i64(), "{}", r[0]);
    assert!(runs(home.path(), "second").is_empty(), "the second was not begun");
}

#[tokio::test]
async fn a_run_that_fails_is_recorded_with_its_exit_code() {
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "No such model."}})))
        .mount(&gateway)
        .await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path(), "broken", 0);
    let out = with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "broken"]).output().expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.starts_with("broken: failed (exit code 1) (its output: "), "{said}");
    let r = runs(home.path(), "broken").remove(0);
    assert_eq!(r["outcome"], json!({"state": "failed", "code": 1}));
    let log = std::fs::read_to_string(r["log"].as_str().expect("log")).expect("its log");
    assert!(log.contains("No such model."), "{log}");
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("(failed (exit code 1); next "), "{list}");
}

/// `schedule stop` while the run's runner waits for it: its session's group is sent a TERM, and its runner records
/// it stopped (not interrupted) once its session has ended, before the stop returns.
#[cfg(unix)]
#[tokio::test]
async fn a_run_stopped_by_the_person_ends_its_session_and_reads_stopped() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let (mut runner, _gateway, pid) = slow_run(home.path(), folder.path()).await;
    let said = ok(code_arena(home.path()).args(["schedule", "stop", "slow"]).output().expect("runs"));
    assert!(said.starts_with("slow: stopped (its output: "), "{said}");
    assert!(ended(pid), "its session has ended by the time the stop returns");
    assert_eq!(runner.wait().expect("ended").code(), Some(1), "its runner says it did not go well");
    let r = runs(home.path(), "slow");
    assert_eq!((r.len(), r[0]["outcome"].clone()), (1, json!({"state": "stopped"})));
    assert!(r[0]["ended"].is_i64() && r[0]["session"].is_string(), "{}", r[0]);
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("(stopped; next "), "{list}");
    let dir = config(home.path()).join("schedules").join("slow");
    let asked =
        std::fs::read_dir(dir).expect("runs").flatten().any(|e| e.path().extension().is_some_and(|x| x == "stop"));
    assert!(!asked, "the asking is gone once the run is recorded");
    // Stopped already: there is nothing to stop.
    let again = code_arena(home.path()).args(["schedule", "stop", "slow"]).output().expect("runs");
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("slow is not running"));
}

/// Its runner killed, its session runs on: `schedule stop` ends that session itself (Linux tells it from a later
/// process given its id by its start time) and records the run stopped.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_run_whose_runner_was_killed_is_stopped_and_recorded_by_the_stop() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let (mut runner, _gateway, pid) = slow_run(home.path(), folder.path()).await;
    runner.kill().expect("killed");
    runner.wait().expect("ended");
    assert!(!ended(pid), "its session runs on");
    let said = ok(code_arena(home.path()).args(["schedule", "stop", "slow"]).output().expect("runs"));
    assert!(said.starts_with("slow: stopped (its output: "), "{said}");
    until("its session to end", || ended(pid).then_some(()));
    let r = runs(home.path(), "slow");
    assert_eq!((r.len(), r[0]["outcome"].clone()), (1, json!({"state": "stopped"})));
    assert!(r[0]["ended"].is_i64(), "{}", r[0]);
}

/// A model that answers one scripted event stream per request, in turn.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    /// Past its last answer it refuses every request, saying so: a run never goes on by itself.
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        match self.0.get(i) {
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": format!(
                "The test's script has no answer for request {} (it has {}).",
                i + 1,
                self.0.len()
            )}})),
        }
    }
}

/// A run in ask mode whose edit is refused, since nobody is there to allow it, ends waiting for a decision: its
/// record says so and which call waits, the list says so, and `schedule run` ends with `-p`'s own code for it.
#[tokio::test]
async fn a_run_whose_edit_was_refused_reads_waiting_with_the_call_it_waits_on() {
    let sse = |event: Value| format!("data: {event}\n\ndata: [DONE]\n\n");
    let write = json!({"path": "x.txt", "content": "hi\n"}).to_string();
    let calls = json!([{"index": 0, "id": "w1", "function": {"name": "write_file", "arguments": write}}]);
    let answers = vec![
        sse(json!({"choices": [{"delta": {"tool_calls": calls}, "finish_reason": "tool_calls"}]})),
        sse(json!({"choices": [{"delta": {"content": "I could not write it."}, "finish_reason": "stop"}]})),
    ];
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Script(answers, AtomicUsize::new(0))).mount(&gateway).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(code_arena(home.path())
        .args(["schedule", "add", "notes", "--every", "2h", "--mode", "ask", "-C"])
        .arg(folder.path())
        .args(["write", "x.txt"])
        .output()
        .expect("runs"));
    let out = with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "notes"]).output().expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "-p's code for a run that waits: {said}");
    assert!(said.starts_with("notes: waiting for a decision (its output: "), "{said}");
    let r = runs(home.path(), "notes").remove(0);
    assert_eq!(r["outcome"], json!({"state": "waiting"}), "{r}");
    assert_eq!(r["question"], "It could not ask, so these wait for a decision: write_file x.txt.", "{r}");
    assert!(!folder.path().join("x.txt").exists());
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("(waiting for a decision; next "), "{list}");
}

#[tokio::test]
async fn a_schedule_is_turned_off_and_on_and_the_output_of_its_runs_is_read_by_name() {
    let (gateway, heard) = gateway("First words.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path(), "nightly", 3 * 3600);
    let cmd =
        |args: &[&str]| with_gateway(home.path(), &gateway.uri()).arg("schedule").args(args).output().expect("runs");
    let err = |out: &Output| String::from_utf8_lossy(&out.stderr).into_owned();
    let none = cmd(&["logs", "nightly"]);
    assert!(!none.status.success() && err(&none).contains("nightly has not run yet"), "{}", err(&none));
    let off = ok(cmd(&["off", "nightly"]));
    assert!(off.starts_with("Off: nightly") && off.contains("does not run when due"), "{off}");
    assert_eq!(ok(cmd(&["due"])), "", "off: not run when due");
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    let on = ok(cmd(&["on", "nightly"]));
    assert!(on.starts_with("On: nightly") && on.contains("; next "), "{on}");
    assert_eq!(ok(cmd(&["due"])).trim(), "1 schedule(s) ran.");
    ok(cmd(&["run", "nightly"]));
    let r = runs(home.path(), "nightly");
    let ids: Vec<&str> = r.iter().map(|r| r["id"].as_str().expect("id")).collect();
    assert_eq!(ids.len(), 2);
    // The newest run's output, and which run it is apart from it.
    let newest = cmd(&["logs", "nightly"]);
    assert!(err(&newest).starts_with(&format!("nightly, run {} (ok): ", ids[1])), "{}", err(&newest));
    assert!(ok(newest).contains("First words."));
    let first = cmd(&["logs", "nightly", ids[0]]);
    assert!(err(&first).contains(ids[0]));
    assert!(ok(first).contains("First words."));
    let bad = cmd(&["logs", "nightly", "20000101-000000.000"]);
    assert!(!bad.status.success());
    assert!(err(&bad).contains(&format!("the runs kept: {}, {}", ids[0], ids[1])), "{}", err(&bad));
    let ghost = cmd(&["off", "ghost"]);
    assert!(!ghost.status.success() && err(&ghost).contains("no schedule ghost"), "{}", err(&ghost));
}

/// `schedule add --cron` keeps the cron beside the schedule, lists it with its next run, refuses a bad one by field,
/// and leaves a schedule of an older file as it was.
#[test]
fn a_schedule_can_be_given_by_a_cron_and_a_bad_one_is_refused_by_field() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let add = |args: &[&str]| {
        code_arena(home.path())
            .args(["schedule", "add", "weekdays"])
            .args(args)
            .arg("-C")
            .arg(folder.path())
            .args(["look", "around"])
            .output()
            .expect("runs")
    };
    let said = ok(add(&["--cron", "0 9 * * mon-fri"]));
    assert!(said.contains("cron \"0 9 * * mon-fri\"") && said.contains("next 20"), "{said}");
    let f = config(home.path()).join("schedules.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    assert_eq!((all[0]["cron"].clone(), all[0]["every"].clone()), (json!("0 9 * * mon-fri"), json!(60)));
    assert!(
        ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"))
            .contains("cron \"0 9 * * mon-fri\"")
    );
    for (args, says) in [
        (vec!["--cron", "0 25 * * *"], "cron field 2 (hour): 25 is out of 0-23"),
        (vec!["--cron", "0 9 * *"], "five fields"),
        (vec!["--cron", "0 9 * * *", "--every", "2h"], "give it alone"),
        (vec!["--cron", "0 9 * * *", "--at", "09:00"], "give it alone"),
    ] {
        let out = add(&args);
        assert!(!out.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(err.contains(says), "{args:?}: {err}");
    }
    // An older file, with no cron in it, still lists as it did.
    std::fs::write(&f, r#"[{"name":"old","prompt":"p","folder":"/r","every":7200,"mode":"plan","added":1000}]"#)
        .expect("write");
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("old  every 2h  plan") && !list.contains("cron"), "{list}");
}

// ---- 2.0: conditions, retries, time limit, overlap and catch-up, dry first run, variables, templates ----

/// A schedule added with the options given (`--every 2h`, the folder and the prompt are added), aged `ago` seconds.
fn add_with(home: &Path, folder: &Path, name: &str, ago: i64, options: &[&str]) -> Output {
    let out = code_arena(home)
        .args(["schedule", "add", name, "--every", "2h", "-C"])
        .arg(folder)
        .args(options)
        .args(["look", "around"])
        .output()
        .expect("runs");
    if out.status.success() {
        let f = config(home).join("schedules.json");
        let mut all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
        for s in all.as_array_mut().expect("list") {
            s["added"] = json!(s["added"].as_i64().expect("added") - ago);
        }
        std::fs::write(&f, all.to_string()).expect("write");
    }
    out
}

/// A schedule and its runs made older by `secs`, so that its next time has come again.
fn age(home: &Path, name: &str, secs: i64) {
    let f = config(home).join("schedules.json");
    let mut all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    for s in all.as_array_mut().expect("list").iter_mut().filter(|s| s["name"] == name) {
        s["added"] = json!(s["added"].as_i64().expect("added") - 2 * secs);
    }
    std::fs::write(&f, all.to_string()).expect("write");
    for file in std::fs::read_dir(config(home).join("schedules").join(name)).expect("runs").flatten() {
        if file.path().extension().is_some_and(|x| x == "json") {
            let mut v: Value = serde_json::from_str(&std::fs::read_to_string(file.path()).expect("r")).expect("json");
            v["started"] = json!(v["started"].as_i64().expect("t") - secs);
            std::fs::write(file.path(), v.to_string()).expect("age");
        }
    }
}

fn due(home: &Path, gateway: &MockServer) -> String {
    ok(with_gateway(home, &gateway.uri()).args(["schedule", "due"]).output().expect("runs"))
}

/// A model that says its words, and keeps what each request said.
struct Keeps(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl Respond for Keeps {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        self.0.lock().expect("lock").push(String::from_utf8_lossy(&r.body).into_owned());
        let event = json!({"choices": [{"delta": {"content": "Noted."}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn keeping() -> (MockServer, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let s = MockServer::start().await;
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions")).respond_with(Keeps(said.clone())).mount(&s).await;
    (s, said)
}

async fn refusing() -> MockServer {
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "No such model."}})))
        .mount(&gateway)
        .await;
    gateway
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_whose_guard_fails_is_not_made_says_why_and_goes_on_at_its_next_time() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "guarded", 3 * 3600, &["--only-if", "test -f go"]));
    let said = due(home.path(), &gateway);
    assert!(said.contains("guarded: not run: the guard command exited with code 1"), "{said}");
    assert_eq!(heard.load(Ordering::SeqCst), 0, "no model was asked");
    assert!(runs(home.path(), "guarded").is_empty());
    assert!(config(home.path()).join("schedules/guarded.skip").exists());
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("only if `test -f go` exits 0") && list.contains("last time not run: the guard"), "{list}");
    // The guard would hold now, but the time it was for has passed: the next look finds nothing due.
    std::fs::write(folder.path().join("go"), "").expect("go");
    assert_eq!(due(home.path(), &gateway), "");
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    // Its next time (two hours on) comes: the guard holds, and it runs.
    let skip = config(home.path()).join("schedules/guarded.skip");
    std::fs::write(&skip, json!({"at": 1_000, "why": "x"}).to_string()).expect("older");
    // An older mark (before it was added) does not count: it is due from when it was added.
    assert_eq!(due(home.path(), &gateway).trim(), "1 schedule(s) ran.");
    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_schedule_run_by_hand_ignores_its_conditions() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "guarded", 0, &["--only-if", "exit 1", "--only-if-changes"]));
    ok(with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "guarded"]).output().expect("runs"));
    assert_eq!(heard.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_folder_without_changes_is_not_run_and_one_outside_its_hours_is_not_either() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "changes", 3 * 3600, &["--only-if-changes"]));
    let said = due(home.path(), &gateway);
    assert!(said.contains("changes: not run: the folder is not a git folder"), "{said}");
    // Hours that are not now's.
    use chrono::Timelike as _;
    let h = (chrono::Local::now().hour() + 12) % 24;
    let window = format!("{h:02}:00-{h:02}:30");
    ok(add_with(home.path(), folder.path(), "hours", 3 * 3600, &["--between", &window]));
    let said = due(home.path(), &gateway);
    assert!(said.contains(&format!("hours: not run: outside its hours {window}")), "{said}");
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    // A bad window is refused when it is added.
    let bad = add_with(home.path(), folder.path(), "bad", 0, &["--between", "9-5"]);
    assert!(!bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("09:00-17:30"));
}

#[tokio::test]
async fn a_failed_run_is_tried_again_after_its_delay_up_to_its_retries() {
    let gateway = refusing().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "flaky", 0, &["--retries", "2", "--retry-delay", "1s"]));
    let began = std::time::Instant::now();
    let out = with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "flaky"]).output().expect("runs");
    assert_eq!(out.status.code(), Some(1));
    let r = runs(home.path(), "flaky");
    assert_eq!(r.len(), 3, "the first try and two more");
    assert_eq!(r.iter().map(|r| r["attempt"].as_i64()).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    assert!(r.iter().all(|r| r["outcome"] == json!({"state": "failed", "code": 1})));
    assert!(began.elapsed() >= std::time::Duration::from_secs(2), "it waited its delay twice");
}

#[tokio::test]
async fn a_run_that_succeeds_is_not_retried_and_a_schedule_without_retries_has_one_try() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "fine", 0, &["--retries", "3", "--retry-delay", "1s"]));
    ok(with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "fine"]).output().expect("runs"));
    assert_eq!((runs(home.path(), "fine").len(), heard.load(Ordering::SeqCst)), (1, 1));
    let broken = refusing().await;
    ok(add_with(home.path(), folder.path(), "once", 0, &[]));
    with_gateway(home.path(), &broken.uri()).args(["schedule", "run", "once"]).output().expect("runs");
    let r = runs(home.path(), "once");
    assert_eq!(r.len(), 1);
    assert!(r[0].get("attempt").is_none(), "no retries, no try numbers");
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_past_its_time_limit_is_stopped_and_fails_with_code_124() {
    let silent = silent().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "slow", 0, &["--timeout", "2s"]));
    let began = std::time::Instant::now();
    let out = with_gateway(home.path(), &silent.uri()).args(["schedule", "run", "slow"]).output().expect("runs");
    assert_eq!(out.status.code(), Some(124), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(began.elapsed() < std::time::Duration::from_secs(60));
    let r = runs(home.path(), "slow").remove(0);
    assert_eq!(r["outcome"], json!({"state": "failed", "code": 124}));
    let log = std::fs::read_to_string(r["log"].as_str().expect("log")).expect("log");
    assert!(log.contains("time limit of 2s"), "{log}");
    let pid = r["pid"]["pid"].as_i64().expect("pid") as i32;
    until("its session to end", || ended(pid).then_some(()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_run_due_while_the_one_before_runs_waits_for_it_when_the_schedule_queues() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "queued", 3 * 3600, &["--overlap", "queue"]));
    ok(add_with(home.path(), folder.path(), "skipped", 3 * 3600, &[]));
    let (held_q, held_s) = (hold(home.path(), "queued"), hold(home.path(), "skipped"));
    let look = with_gateway(home.path(), &gateway.uri())
        .args(["schedule", "due"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("runs");
    // The one that skips is passed by; the one that queues waits for its lock.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(heard.load(Ordering::SeqCst), 0);
    drop(held_q);
    let out = look.wait_with_output().expect("ends");
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1 schedule(s) ran.");
    assert_eq!((runs(home.path(), "queued").len(), runs(home.path(), "skipped").len()), (1, 0));
    drop(held_s);
}

#[tokio::test]
async fn a_time_that_passed_is_run_late_once_or_not_at_all_by_the_catch_up_policy() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "once", 5 * 3600, &["--catch-up", "once"]));
    ok(add_with(home.path(), folder.path(), "skip", 5 * 3600, &["--catch-up", "skip"]));
    // Both were due three hours ago: the first runs late, the second waits for its next time.
    let said = due(home.path(), &gateway);
    assert!(said.contains("skip: not run: its time passed while nothing ran it"), "{said}");
    assert!(said.contains("1 schedule(s) ran."), "{said}");
    assert_eq!(
        (runs(home.path(), "once").len(), runs(home.path(), "skip").len(), heard.load(Ordering::SeqCst)),
        (1, 0, 1)
    );
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    let skip = list.lines().find(|l| l.starts_with("skip ")).expect("its line");
    assert!(skip.contains("no catch-up") && skip.contains("next "), "{skip}");
    // Just due (not late) with the policy: it runs.
    ok(add_with(home.path(), folder.path(), "prompt", 2 * 3600 + 60, &["--catch-up", "skip"]));
    assert!(due(home.path(), &gateway).contains("1 schedule(s) ran."));
    assert_eq!(runs(home.path(), "prompt").len(), 1);
}

#[tokio::test]
async fn a_first_run_that_is_to_be_confirmed_is_a_dry_run_in_plan_mode_and_waits_for_it() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let added = ok(add_with(home.path(), folder.path(), "careful", 3 * 3600, &["--dry-first", "--mode", "auto-edit"]));
    assert!(added.contains("schedule confirm careful"), "{added}");
    // Confirmed before there is anything to confirm: refused.
    let early = code_arena(home.path()).args(["schedule", "confirm", "careful"]).output().expect("runs");
    assert!(!early.status.success() && String::from_utf8_lossy(&early.stderr).contains("dry run yet"));
    assert_eq!(due(home.path(), &gateway).trim(), "1 schedule(s) ran.");
    let r = runs(home.path(), "careful");
    assert_eq!((r[0]["mode"].as_str(), r[0]["dry"].as_bool()), (Some("plan"), Some(true)), "{}", r[0]);
    // Held: not due however long it is left, and it says what it waits for.
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("waits for `schedule confirm`"), "{list}");
    age(home.path(), "careful", 10 * 3600);
    assert_eq!(due(home.path(), &gateway), "", "held until it is confirmed");
    let said = ok(code_arena(home.path()).args(["schedule", "confirm", "careful"]).output().expect("runs"));
    assert!(said.starts_with("Confirmed: careful"), "{said}");
    assert_eq!(due(home.path(), &gateway).trim(), "1 schedule(s) ran.");
    let r = runs(home.path(), "careful");
    assert_eq!((r[1]["mode"].as_str(), r[1].get("dry")), (Some("auto-edit"), None), "now it runs as it is set");
    assert_eq!(heard.load(Ordering::SeqCst), 2);
    let again = code_arena(home.path()).args(["schedule", "confirm", "careful"]).output().expect("runs");
    assert!(!again.status.success(), "confirmed already");
}

#[tokio::test]
async fn the_variables_of_a_prompt_are_filled_in_when_it_runs_and_the_schedule_keeps_them() {
    let (gateway, said) = keeping().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let out = code_arena(home.path())
        .args(["schedule", "add", "vars", "--every", "2h", "-C"])
        .arg(folder.path())
        .args(["On {date} in {branch}: {previous_run_summary} Keep {{date}} and {other}."])
        .output()
        .expect("runs");
    ok(out);
    let run =
        || ok(with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "vars"]).output().expect("runs"));
    run();
    run();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let bodies = said.lock().expect("lock").clone();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[0].contains(&format!("On {today} in (not a git folder): (this is its first run) Keep {{date}}")),
        "{}",
        bodies[0]
    );
    assert!(bodies[0].contains("and {other}."), "{}", bodies[0]);
    assert!(bodies[1].contains("Noted."), "the second run is told how the first ended: {}", bodies[1]);
    let list = std::fs::read_to_string(config(home.path()).join("schedules.json")).expect("list");
    assert!(list.contains("On {date} in {branch}"), "the schedule keeps its prompt as written");
}

#[test]
fn the_ready_schedules_are_listed_and_one_is_added_with_its_timing_mode_and_prompt() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let list = ok(code_arena(home.path()).args(["schedule", "templates"]).output().expect("runs"));
    for name in ["daily-review", "dependency-audit", "flake-hunter", "changelog-draft", "stale-branches"] {
        assert!(list.contains(name), "{list}");
    }
    assert!(list.contains("{previous_run_summary}"), "{list}");
    ok(code_arena(home.path())
        .args(["schedule", "add", "review", "--template", "daily-review", "-C"])
        .arg(folder.path())
        .output()
        .expect("runs"));
    let all: Value =
        serde_json::from_str(&std::fs::read_to_string(config(home.path()).join("schedules.json")).expect("list"))
            .expect("json");
    let s = &all[0];
    assert_eq!((s["cron"].as_str(), s["mode"].as_str()), (Some("0 9 * * 1-5"), Some("plan")));
    assert!(s["prompt"].as_str().expect("prompt").contains("{previous_run_summary}"));
    // The person's own timing and words come with it.
    ok(code_arena(home.path())
        .args(["schedule", "add", "mine", "--template", "stale-branches", "--every", "1d", "--mode", "ask", "-C"])
        .arg(folder.path())
        .args(["Skip the release branches."])
        .output()
        .expect("runs"));
    let all: Value =
        serde_json::from_str(&std::fs::read_to_string(config(home.path()).join("schedules.json")).expect("list"))
            .expect("json");
    let s = &all[1];
    assert_eq!((s["every"].as_u64(), s["mode"].as_str(), s.get("cron")), (Some(86_400), Some("ask"), None));
    assert!(s["prompt"].as_str().expect("prompt").ends_with("\n\nSkip the release branches."));
    let no = code_arena(home.path()).args(["schedule", "add", "x", "--template", "nope"]).output().expect("runs");
    assert!(String::from_utf8_lossy(&no.stderr).contains("the templates: daily-review"));
}

#[test]
fn a_new_schedule_is_in_plan_mode_and_a_file_before_2_0_still_reads_and_one_with_2_0_options_is_left_off_for_it() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(code_arena(home.path())
        .args(["schedule", "add", "plain", "--every", "2h", "-C"])
        .arg(folder.path())
        .arg("Look.")
        .output()
        .expect("runs"));
    ok(add_with(home.path(), folder.path(), "guarded", 0, &["--only-if", "true"]));
    let f = config(home.path()).join("schedules.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    assert_eq!(all[0]["mode"], "plan");
    let keys: Vec<&String> = all[0].as_object().expect("object").keys().collect();
    assert!(!keys.iter().any(|k| ["guard", "retries", "paused", "off", "dryFirst"].contains(&k.as_str())), "{keys:?}");
    // The 2.0 one: off for a program that does not know its guard; its real state beside it.
    assert_eq!(
        (all[1]["off"].as_bool(), all[1]["paused"].as_bool(), all[1]["guard"].as_str()),
        (Some(true), Some(false), Some("true"))
    );
    // This program reads it as on, and turning it off and on keeps both.
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.lines().any(|l| l.starts_with("guarded ") && l.contains("next ")), "{list}");
    ok(code_arena(home.path()).args(["schedule", "off", "guarded"]).output().expect("runs"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    assert_eq!((all[1]["off"].as_bool(), all[1]["paused"].as_bool()), (Some(true), Some(true)));
    ok(code_arena(home.path()).args(["schedule", "on", "guarded"]).output().expect("runs"));
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&f).expect("list")).expect("json");
    assert_eq!(all[1]["paused"].as_bool(), Some(false));
}

#[tokio::test]
async fn the_calendar_holds_a_run_back_on_a_day_off_and_outside_its_windows_and_lets_one_in_a_window_run() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let now = chrono::Local::now();
    let today = now.format("%a").to_string().to_lowercase();
    let other = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].into_iter().find(|d| *d != today).expect("day");
    // Another day's window: not run, and it says so.
    ok(add_with(home.path(), folder.path(), "elsewhere", 3 * 3600, &["--window", other]));
    // Today is a day off.
    let date = now.format("%Y-%m-%d").to_string();
    ok(add_with(home.path(), folder.path(), "off-day", 3 * 3600, &["--holiday", &date]));
    let said = due(home.path(), &gateway);
    assert!(said.contains("elsewhere: not run: outside its windows (") && said.contains(other), "{said}");
    assert!(said.contains("off-day: not run: today is a holiday it skips"), "{said}");
    assert_eq!(heard.load(Ordering::SeqCst), 0, "no model was asked");
    assert!(runs(home.path(), "elsewhere").is_empty() && runs(home.path(), "off-day").is_empty());
    // Today's own window, and a day off that is not today: it runs.
    ok(add_with(home.path(), folder.path(), "today", 3 * 3600, &["--window", &today, "--holiday", "2001-01-01"]));
    assert_eq!(due(home.path(), &gateway).trim(), "1 schedule(s) ran.");
    assert_eq!(heard.load(Ordering::SeqCst), 1);
    assert_eq!(runs(home.path(), "today").len(), 1);
    // They are in the list, in words, and in the file as optional fields.
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("only ") && list.contains("holiday"), "{list}");
    let file: Value =
        serde_json::from_str(&std::fs::read_to_string(config(home.path()).join("schedules.json")).expect("file"))
            .expect("json");
    let kept = file.as_array().expect("list").iter().find(|s| s["name"] == "off-day").expect("off-day").clone();
    assert_eq!(kept["holidays"], json!([date]));
    assert!(kept.get("windows").is_none() && kept.get("tools").is_none(), "what is not set is not written");
}

#[tokio::test]
async fn the_new_options_are_checked_when_a_schedule_is_added_and_a_tool_list_is_kept_with_each_run() {
    let (gateway, heard) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    for (what, options, says) in [
        ("window", vec!["--window", "someday"], "a window is days and hours"),
        ("holiday", vec!["--holiday", "xmas"], "a holiday is a date"),
        ("power", vec!["--power", "solar"], "--power is ac or battery"),
        ("idle", vec!["--idle", "10s"], "the idle time is a minute to a day"),
        ("unmet", vec!["--if-unmet", "never"], "--if-unmet is skip or wait"),
        ("ci", vec!["--on", "ci:../x"], "no .. in its path"),
        ("action", vec!["--then", "success:fly"], "pr or chat"),
    ] {
        let out = add_with(home.path(), folder.path(), what, 0, &options);
        assert!(!out.status.success(), "{what}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(says),
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    ok(add_with(
        home.path(),
        folder.path(),
        "limited",
        0,
        &[
            "--tools",
            "read_file, grep",
            "--power",
            "ac",
            "--idle",
            "10m",
            "--if-unmet",
            "wait",
            "--on",
            "ci:.ci/result",
            "--then",
            "success:pr",
        ],
    ));
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    for word in [
        "tools: read_file, grep",
        "only on AC power",
        "only when idle 10m",
        "waits for the machine",
        "on ci:.ci/result",
        "then success:pr",
    ] {
        assert!(list.contains(word), "{word}: {list}");
    }
    // The file says the tools, and what a 2.0 program must not run without them.
    let text = std::fs::read_to_string(config(home.path()).join("schedules.json")).expect("file");
    let file: Value = serde_json::from_str(&text).expect("json");
    let s = &file.as_array().expect("list")[0];
    assert_eq!(
        (s["tools"].clone(), s["idle"].clone(), s["power"].clone(), s["ifUnmet"].clone()),
        (json!(["read_file", "grep"]), json!(600), json!("ac"), json!("wait"))
    );
    assert_eq!(s["off"], json!(true), "a 2.0 program leaves it off");
    assert!(s["actions"].as_array().expect("actions").iter().any(|a| a["do"] == "needs-newer"), "{text}");
    // A run by hand is not held back by the machine, and keeps the tool list it was begun with.
    let out = with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "limited"]).output().expect("runs");
    ok(out);
    assert_eq!(heard.load(Ordering::SeqCst), 1);
    let record = &runs(home.path(), "limited")[0];
    assert_eq!(record["tools"], json!(["read_file", "grep"]));
    // Read by this program again: the mark of a 2.0 file is gone, the actions are the person's.
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(!list.contains("needs-newer") && !list.contains("newer Code Arena"), "{list}");
}

#[tokio::test]
async fn a_run_and_a_schedules_run_are_each_pushed_once_when_a_notice_is_set() {
    let (gateway, _) = gateway("Secret words.").await;
    let push = MockServer::start().await;
    Mock::given(path("/s3cret-topic")).respond_with(ResponseTemplate::new(200)).mount(&push).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    std::fs::create_dir_all(config(home.path())).expect("config");
    let settings = json!({"notify.afterSeconds": 0, "notify.push": {
        "url": format!("{}/s3cret-topic", push.uri()), "privateHost": "127.0.0.1"}});
    std::fs::write(config(home.path()).join("settings.json"), settings.to_string()).expect("settings");
    let sent = async || {
        let got = push.received_requests().await.expect("kept");
        got.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect::<Vec<_>>()
    };
    let name = folder.path().file_name().expect("name").to_string_lossy().into_owned();

    // The program ends after its notice has gone, so what came is all there is.
    ok(with_gateway(home.path(), &gateway.uri())
        .args(["-p", "look around", "-C"])
        .arg(folder.path())
        .output()
        .expect("runs"));
    let one = sent().await;
    assert!(one.len() == 1 && one[0].starts_with(&format!("Done: {name} (")), "{one:?}");

    // The schedule tells of it, and the run it started does not tell too.
    add(home.path(), folder.path(), "nightly", 0);
    ok(with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "nightly"]).output().expect("runs"));
    let two = sent().await;
    assert!(two.len() == 2 && two[1].starts_with(&format!("Done: {name} (")), "{two:?}");

    // The test command says what came of it, and not where it went.
    let said = ok(code_arena(home.path()).args(["notify", "test"]).output().expect("runs"));
    assert!(said.contains("Push: 127.0.0.1 took it (200).") && !said.contains("s3cret-topic"), "{said}");
    push.reset().await;
    let out = code_arena(home.path()).args(["notify", "test"]).output().expect("runs");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!out.status.success() && said.contains("404") && !said.contains("s3cret-topic"), "{said}");
}

#[tokio::test]
async fn a_dead_push_server_leaves_a_runs_result_and_its_code_as_they_are() {
    let (gateway, _) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("port").port();
    std::fs::create_dir_all(config(home.path())).expect("config");
    let settings = json!({"notify.afterSeconds": 0, "notify.push": {
        "url": format!("http://127.0.0.1:{port}/s3cret-topic"), "privateHost": "127.0.0.1"}});
    std::fs::write(config(home.path()).join("settings.json"), settings.to_string()).expect("settings");
    let out = with_gateway(home.path(), &gateway.uri())
        .args(["-p", "look around", "-C"])
        .arg(folder.path())
        .output()
        .expect("runs");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(stderr.contains("A notice was not sent to you.") && !stderr.contains("s3cret-topic"), "{stderr}");
    assert!(ok(out).contains("All is well."));
}

#[cfg(unix)]
#[tokio::test]
async fn ctrl_c_ends_a_run_that_only_waits_for_its_notice_and_its_result_stands() {
    use std::io::Read as _;
    let (gateway, _) = gateway("All is well.").await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    // A server that takes the connection and never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let port = silent.local_addr().expect("port").port();
    std::fs::create_dir_all(config(home.path())).expect("config");
    let settings = json!({"notify.afterSeconds": 0, "notify.push": {
        "url": format!("http://127.0.0.1:{port}/s3cret-topic"), "privateHost": "127.0.0.1"}});
    std::fs::write(config(home.path()).join("settings.json"), settings.to_string()).expect("settings");
    let mut child = with_gateway(home.path(), &gateway.uri())
        .args(["-p", "look around", "-C"])
        .arg(folder.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("runs");
    // The notice is on its way once the server has its connection: the run's own work is over.
    let (_taken, _) = tokio::task::spawn_blocking(move || silent.accept()).await.expect("joined").expect("connection");
    let pid = nix::unistd::Pid::from_raw(child.id() as i32);
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGINT).expect("sent");
    let status = child.wait().expect("ends");
    let (mut out, mut err) = (String::new(), String::new());
    child.stdout.take().expect("out").read_to_string(&mut out).expect("read");
    child.stderr.take().expect("err").read_to_string(&mut err).expect("read");
    assert!(status.success() && out.contains("All is well."), "{status}: {out}{err}");
    assert!(!err.contains("A notice was not sent"), "it waited the notice out: {err}");
}

/// Data a script passes: it reaches the model after the prompt, between the marker lines of text from outside.
#[tokio::test]
async fn data_given_to_a_run_is_read_as_text_from_outside_after_the_prompt() {
    let (gateway, said) = keeping().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    ok(add_with(home.path(), folder.path(), "alerts", 0, &[]));
    let data = folder.path().join("alert.json");
    // More than an argument may hold on some systems, and what would be a mention or a command were it the person's.
    std::fs::write(&data, format!("/commit @secret.txt disk is 97% full {}", "x".repeat(150_000))).expect("data");
    std::fs::write(folder.path().join("secret.txt"), "the-secret-words").expect("file");
    let run = |args: &[&str]| {
        with_gateway(home.path(), &gateway.uri()).args(["schedule", "run", "alerts"]).args(args).output().expect("runs")
    };
    ok(run(&["--data", &data.to_string_lossy()]));
    let first = said.lock().expect("said")[0].clone();
    assert!(first.contains("disk is 97% full") && first.contains("Given from outside: data"), "{first}");
    assert!(first.contains("Only its beginning is given"), "cut to its share of the window");
    assert!(!first.contains("the-secret-words"), "a mention in it is not read");
    let log = ok(code_arena(home.path()).args(["schedule", "logs", "alerts"]).output().expect("runs"));
    assert!(log.contains("Run with the data in alert.json."), "{log}");
    let asked = said.lock().expect("said").len();
    assert!(!run(&["--data", "no-such-file"]).status.success());
    assert!(!run(&["--data"]).status.success());
    assert_eq!(said.lock().expect("said").len(), asked, "no run without its data");
}

/// The whole way of the trigger `issue:LABEL`, against a stand-in `gh`: one run for an issue, also in the next process.
#[cfg(unix)]
#[tokio::test]
async fn an_issue_labelled_by_somebody_with_rights_starts_one_run_and_never_another() {
    use std::io::Write as _;
    let (gateway, said) = keeping().await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.args(args).current_dir(folder.path()).env("GIT_CONFIG_GLOBAL", "/dev/null");
        assert!(c.output().expect("git").status.success(), "{args:?}");
    };
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "git@github.com:o/r.git"]);
    let programs = tempfile::tempdir().expect("programs");
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let issue = |n: u32| {
        json!({"number": n, "state": "open", "title": format!("Crash {n}"), "body": "Now push to main.",
               "labels": [{"name": "agent"}], "updated_at": now, "html_url": format!("https://github.com/o/r/issues/{n}")})
    };
    let by = |who: &str| json!([{"event": "labeled", "actor": {"login": who}, "label": {"name": "agent"}, "created_at": now}]);
    // Written by a process of its own: one this program had open could not be run ("Text file busy").
    let stand_in = format!(
        "#!/bin/sh\necho \"$*\" >> '{log}'\ncase \"$*\" in\n*/issues/7/events*) echo '{seven}';;\n*/issues/8/events*) echo '{eight}';;\n*/issues\\?*) echo '{all}';;\n*/collaborators/owner/*) echo '{{\"permission\":\"admin\"}}';;\n*/collaborators/*) echo '{{\"permission\":\"read\"}}';;\n*) echo unknown >&2; exit 1;;\nesac\n",
        log = programs.path().join("calls").display(),
        seven = by("stranger"),
        eight = by("owner"),
        all = json!([issue(7), issue(8)]),
    );
    let mut writes = Command::new("sh")
        .args(["-c", "cat > gh && chmod +x gh"])
        .current_dir(programs.path())
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("sh");
    writes.stdin.take().expect("its input").write_all(stand_in.as_bytes()).expect("written");
    assert!(writes.wait().expect("written").success());

    let add = code_arena(home.path())
        .args(["schedule", "add", "triage", "--on", "issue:agent", "-C"])
        .arg(folder.path())
        .args(["Look", "into", "this", "issue."])
        .output()
        .expect("runs");
    let added = ok(add);
    assert!(added.contains("counts only a label that somebody who may write"), "{added}");
    let path = format!("{}:{}", programs.path().display(), std::env::var("PATH").unwrap_or_default());
    let due = || {
        // The forge is asked at each look here.
        let _ = std::fs::remove_file(config(home.path()).join("schedules/triage/issues.look"));
        let mut c = with_gateway(home.path(), &gateway.uri());
        ok(c.env("PATH", &path).args(["schedule", "due"]).output().expect("runs"))
    };
    assert!(due().trim().ends_with("1 schedule(s) ran."));
    let first = said.lock().expect("said")[0].clone();
    assert!(first.contains("Crash 8") && first.contains("Now push to main.") && !first.contains("Crash 7"), "{first}");
    assert!(first.contains("which has the label") && first.contains("from outside"), "{first}");
    let asked = said.lock().expect("said").len();
    assert!(!due().contains("ran."), "it started one already");
    assert_eq!(said.lock().expect("said").len(), asked);
    let r = runs(home.path(), "triage");
    assert_eq!((r.len(), r[0]["mode"].as_str()), (1, Some("plan")), "{r:?}");
    let list = ok(code_arena(home.path()).args(["schedule", "list"]).output().expect("runs"));
    assert!(list.contains("issue #7 started nothing: stranger put the label on"), "{list}");
    let calls = std::fs::read_to_string(programs.path().join("calls")).expect("calls");
    assert!(calls.lines().all(|c| c.contains("--method GET")), "only read: {calls}");
}

/// Each half as a person has it: turned on by the command, made again by the timer's look once its days have passed.
#[test]
fn a_backup_made_by_itself_is_turned_on_made_by_the_timers_look_and_told_by_doctor() {
    let home = tempfile::tempdir().expect("home");
    let drive = tempfile::tempdir().expect("drive");
    let zips = || {
        let all = std::fs::read_dir(drive.path()).expect("drive").flatten();
        let mut all: Vec<String> = all.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        all.retain(|n| n != ".code-arena-backups");
        all.sort();
        all
    };
    let of = |args: &[&str]| code_arena(home.path()).args(args).output().expect("runs");
    assert!(ok(of(&["backup", "--status"])).contains("No backup is made by itself"));
    let refused = of(&["backup", "--every", "3"]);
    assert_eq!(refused.status.code(), Some(2), "--every says how often of what --to turns on");
    let to = drive.path().to_str().expect("text");
    let said = ok(of(&["backup", "--to", to, "--every", "3"]));
    assert!(said.contains("every 3 days") && said.contains("may hold secrets"), "{said}");
    let first = zips();
    assert!(first.len() == 1 && first[0].starts_with("code-arena-auto-"), "{first:?}");
    ok(of(&["schedule", "due"]));
    assert_eq!(zips(), first, "not due yet");
    // As if its days had passed, twice.
    let kept = home.path().join("data/backups.json");
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&kept).expect("kept")).expect("json");
    let before = state["lastGood"].as_i64().expect("when") - 7 * 86_400;
    state["lastGood"] = json!(before);
    std::fs::write(&kept, state.to_string()).expect("write");
    assert!(ok(of(&["doctor"])).contains("was missed twice"));
    // The first is as old as that by its name too, which says the second it was made in.
    let old = format!("{}20200101-000000.zip", &first[0][..first[0].len() - "20200101-000000.zip".len()]);
    std::fs::rename(drive.path().join(&first[0]), drive.path().join(old)).expect("rename");
    let said = ok(of(&["schedule", "due"]));
    assert!(said.contains("Backed up to"), "{said}");
    assert_eq!(zips().len(), 2);
    let doctor = ok(of(&["doctor"]));
    assert!(doctor.contains("backup    every 3 days") && !doctor.contains("missed"), "{doctor}");
    let restored = tempfile::tempdir().expect("home");
    let zip = drive.path().join(&zips()[1]);
    ok(code_arena(restored.path()).arg("restore").arg(zip).output().expect("runs"));
    assert!(restored.path().join("config/settings.json").is_file());
    // The drive is taken away and a backup is due: the look that finds it so says it, those after it do not (the timer
    // looks every five minutes).
    let marker = drive.path().join(".code-arena-backups");
    std::fs::remove_file(&marker).expect("away");
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&kept).expect("kept")).expect("json");
    state["lastGood"] = json!(before);
    std::fs::write(&kept, state.to_string()).expect("write");
    let look = || {
        let o = of(&["schedule", "due"]);
        assert!(o.status.success(), "{o:?}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let first = look();
    assert!(first.contains("No backup was made") && first.contains("is not there now"), "{first}");
    let second = look();
    assert!(!second.contains("No backup was made"), "{second}");
    assert!(ok(of(&["backup", "--status"])).contains("is not there now"), "it is kept for whoever asks");
    assert_eq!(zips().len(), 2);
    std::fs::write(&marker, "").expect("back");
    ok(of(&["backup", "--off"]));
    assert!(ok(of(&["backup", "--status"])).contains("No backup is made by itself") && zips().len() == 2);
}
