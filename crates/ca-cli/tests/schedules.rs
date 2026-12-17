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
    // Looking for due schedules records it; its session is kept, to be opened.
    ok(code_arena(home.path()).args(["schedule", "due"]).output().expect("runs"));
    let after = runs(home.path(), "slow");
    assert_eq!((after.len(), after[0]["outcome"].clone()), (1, json!({"state": "interrupted"})));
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
