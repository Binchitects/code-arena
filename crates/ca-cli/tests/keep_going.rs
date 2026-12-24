//! `-p --keep-going`: a run whose program is killed is started again from its session and told which call gave no
//! result; one that ends by itself or is stopped is not; its limits count over all starts; two never work at once;
//! and a run whose parent died too is found by `schedule due`.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// `run::LIMIT`.
const LIMIT: i32 = 4;

/// How long anything here is waited for: far past what it takes, on the slowest machine.
const LONG: Duration = Duration::from_secs(120);

/// A model that answers one scripted event stream per request. [`HANGS`] in it: that request is not answered while
/// the test lasts. Past its last answer every request is refused.
struct Script(Vec<String>, AtomicUsize);

const HANGS: &str = "(hangs)";

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        match self.0.get(i).map(String::as_str) {
            None => ResponseTemplate::new(400).set_body_json(
                json!({"error": {"message": format!("The test's script has no answer for request {}.", i + 1)}}),
            ),
            Some(HANGS) => ResponseTemplate::new(200).set_delay(LONG * 4),
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.to_string()),
        }
    }
}

/// An answer that read a thousand tokens and wrote a hundred.
fn sse(event: Value) -> String {
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 100}});
    format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n")
}

fn says(text: &str) -> String {
    sse(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

fn calls(id: &str, tool: &str, args: Value) -> String {
    let args = args.to_string();
    sse(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": tool,
                "arguments": args}}]}, "finish_reason": "tool_calls"}]}))
}

fn writes(id: &str, file: &str) -> String {
    calls(id, "write_file", json!({"path": file, "content": "hi\n"}))
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: MockServer,
}

/// A run at work, ended with the test however that ends.
struct Going(Option<Child>);

impl Going {
    fn pid(&self) -> u32 {
        self.0.as_ref().expect("at work").id()
    }

    /// Killed, and gone. (What it said is not read: the run it started holds its output open.)
    fn killed(mut self) {
        let mut child = self.0.take().expect("at work");
        kill(child.id());
        child.wait().expect("ended");
    }

    /// How it ended, and what it said.
    fn end(mut self) -> Output {
        let mut child = self.0.take().expect("at work");
        let by = Instant::now() + LONG;
        while child.try_wait().expect("looked at").is_none() {
            if Instant::now() > by {
                let _ = child.kill();
                let out = child.wait_with_output().expect("ended");
                panic!("the run did not end: {}", said(&out));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.wait_with_output().expect("ended")
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn said(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn result(out: &Output) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("one result object ({e}): {}", said(out)))
}

/// Killed as the system kills: nothing is told, nothing is tidied up.
#[cfg(unix)]
fn kill(pid: u32) {
    use nix::sys::signal::{Signal, kill};
    kill(nix::unistd::Pid::from_raw(pid as i32), Signal::SIGKILL).expect("killed");
}

#[cfg(not(unix))]
fn kill(pid: u32) {
    let done = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output();
    assert!(done.expect("taskkill runs").status.success(), "process {pid} was not killed");
}

impl Place {
    async fn new(answers: Vec<String>) -> Place {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let settings = json!({"models.prices": {"models": {"qwen": {"input": 1000, "output": 1000}}}});
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        let gateway = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(Script(answers, AtomicUsize::new(0)))
            .mount(&gateway)
            .await;
        Place { home, folder: tempfile::tempdir().expect("folder"), gateway }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", self.home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
        for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
            c.env_remove(v);
        }
        c.env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", self.gateway.uri())
            .env("ARENA_MODEL", "qwen")
            .env("CODE_ARENA_KEEP_GOING_PAUSE_MS", "50")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn run(&self, args: &[&str]) -> Command {
        let mut c = self.command();
        c.args(["-p", "look around", "--mode", "yolo", "--output", "json", "--keep-going"]).args(args);
        c.arg("-C").arg(self.folder.path());
        c
    }

    fn start(&self, args: &[&str]) -> Going {
        Going(Some(self.run(args).spawn().expect("starts")))
    }

    async fn asked(&self) -> Vec<String> {
        let all = self.gateway.received_requests().await.expect("kept");
        all.iter()
            .filter(|r| r.url.path() == "/v1/chat/completions")
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect()
    }

    /// Waits until the model was asked `n` times.
    async fn until_asked(&self, n: usize) {
        let by = Instant::now() + LONG;
        while self.asked().await.len() < n {
            assert!(Instant::now() < by, "the model was asked {} times, not {n}", self.asked().await.len());
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    fn records(&self) -> Vec<PathBuf> {
        let kept = self.home.path().join("data").join("kept-runs");
        let all = std::fs::read_dir(kept).into_iter().flatten().flatten().map(|e| e.path());
        all.filter(|p| p.join("run.json").exists()).collect()
    }

    /// The logs of its kept runs, one after the other.
    #[cfg(unix)]
    fn log(&self) -> String {
        let kept = std::fs::read_dir(self.home.path().join("data").join("kept-runs"));
        let files = kept.into_iter().flatten().flatten().map(|e| e.path());
        let logs = files.filter(|f| f.extension().is_some_and(|x| x == "log"));
        logs.map(|f| std::fs::read_to_string(f).unwrap_or_default()).collect()
    }

    /// The process of the run itself, as start number `start`.
    fn child(&self, start: u64) -> u32 {
        let by = Instant::now() + LONG;
        loop {
            let state = self.records().first().and_then(|d| read(&d.join("state.json")));
            if let Some(s) = state.filter(|s| s["start"] == start && s["preparing"] == false) {
                let holder: Value = serde_json::from_str(s["carried"]["holder"].as_str().expect("held")).expect("json");
                return holder["pid"].as_u64().expect("pid") as u32;
            }
            assert!(Instant::now() < by, "start {start} did not get ready");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

fn read(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

#[tokio::test]
async fn a_run_that_is_killed_goes_on_in_its_session_and_one_result_is_said() {
    let p = Place::new(vec![writes("w1", "a.txt"), HANGS.into(), says("All done.")]).await;
    let run = p.start(&[]);
    p.until_asked(2).await;
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let v = result(&out);
    assert_eq!((&v["result"], &v["exit_reason"]), (&json!("All done."), &json!("completed")), "{v}");
    // Over both starts: the request that was answered before, and the one after. The call too.
    assert_eq!((&v["steps"], &v["tool_calls"]), (&json!(2), &json!(1)), "{v}");
    let asked = p.asked().await;
    assert_eq!(asked.len(), 3);
    assert!(asked[2].contains("was cut off") && asked[2].contains("look around"), "{}", asked[2]);
    assert!(asked[2].contains("Every call it made has its result"), "{}", asked[2]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("started again"), "{}", said(&out));
    assert!(p.records().is_empty(), "nothing is left to start again");
}

#[cfg(unix)]
#[tokio::test]
async fn the_model_is_told_which_call_gave_no_result() {
    let slow = calls("s1", "run_shell", json!({"command": "touch began; sleep 300"}));
    let p = Place::new(vec![slow, says("I looked first.")]).await;
    let run = p.start(&[]);
    let by = Instant::now() + LONG;
    while !p.folder.path().join("began").exists() {
        assert!(Instant::now() < by, "the command did not begin");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let asked = p.asked().await;
    let body: Value = serde_json::from_str(&asked[1]).expect("json");
    let messages = body["messages"].as_array().expect("messages");
    let last = messages.last().expect("one")["content"].to_string();
    assert!(last.contains("run_shell touch began; sleep 300") && last.contains("may have taken effect"), "{last}");
    let answered = messages.iter().find(|m| m["tool_call_id"] == "s1").expect("the call has an answer");
    assert!(answered["content"].to_string().contains("did not end"), "{answered}");
}

/// Waits until the run is over and its record gone.
#[cfg(unix)]
async fn until_over(p: &Place) {
    let by = Instant::now() + LONG;
    while !p.records().is_empty() {
        assert!(Instant::now() < by, "the run is not over: {:?}", p.log());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The terminal it was started in is closed in the middle of a call: the call ends once, the run goes on to its end,
/// and what it says goes to its log.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_run_works_on_when_its_terminal_is_closed() {
    let slow =
        calls("c1", "run_shell", json!({"command": "echo ran >> ran.txt; touch began; sleep 4; echo end > end.txt"}));
    let p = Place::new(vec![slow, says("All done, unseen.")]).await;
    let run = p.run(&[]);
    // A shell between them, as in life: the terminal's own program ends with it, the run was started by that.
    let quoted = |s: &std::ffi::OsStr| format!("'{}'", s.to_string_lossy());
    let words: Vec<String> = std::iter::once(run.get_program()).chain(run.get_args()).map(quoted).collect();
    let env: Vec<(String, String)> = run
        .get_envs()
        .filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned())))
        .collect();
    let line = format!("{} & wait", words.join(" ").replace("'json'", "'text'"));
    let gone = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let sh = Path::new("/bin/sh");
    let mut pty =
        ca_pty::Pty::spawn_without(sh, &["-c".into(), line], p.folder.path(), &env, gone, 160, 40).expect("pty");
    let mut reader = pty.reader().expect("reader");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(&mut reader, &mut buf) {
            if n == 0 || buf[..n].is_empty() || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    let by = Instant::now() + LONG;
    while !p.folder.path().join("began").exists() {
        assert!(Instant::now() < by, "the call did not begin: {}", rx.try_iter().collect::<String>());
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    pty.stop();
    drop(pty);
    until_over(&p).await;
    let shown: String = rx.try_iter().collect();
    assert!(shown.contains("Closing this terminal does not stop the run"), "{shown}");
    assert_eq!(std::fs::read_to_string(p.folder.path().join("ran.txt")).expect("ran"), "ran\n", "once");
    assert!(p.folder.path().join("end.txt").exists(), "the call went on to its end");
    assert_eq!(p.asked().await.len(), 2, "no start again");
    assert!(p.log().contains("All done, unseen.") && !p.log().contains("started again"), "{}", p.log());
}

/// A HUP to both, their output a pipe that somebody reads still: they work on, and it goes there.
#[cfg(unix)]
#[tokio::test]
async fn a_hup_stops_neither_the_run_nor_its_parent_and_what_is_read_is_still_written_there() {
    use nix::sys::signal::{Signal, kill};
    let signal = |pid: u32| kill(nix::unistd::Pid::from_raw(pid as i32), Signal::SIGHUP).expect("signalled");
    let slow = calls("c1", "run_shell", json!({"command": "sleep 3"}));
    let p = Place::new(vec![slow, says("All done.")]).await;
    let run = p.start(&[]);
    p.until_asked(1).await;
    signal(p.child(1));
    signal(run.pid());
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(result(&out)["result"], "All done.");
    assert!(p.records().is_empty());
}

/// A connection that gave the run no terminal drops without a HUP: only its reader is gone.
#[cfg(unix)]
#[tokio::test]
async fn output_whose_reader_is_gone_goes_to_the_log_without_a_hup_too() {
    let slow = calls("c1", "run_shell", json!({"command": "sleep 4"}));
    let p = Place::new(vec![slow, says("All done.")]).await;
    let mut run = p.start(&[]);
    p.until_asked(1).await;
    drop(run.0.as_mut().expect("at work").stdout.take());
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert!(p.records().is_empty() && p.log().contains("\"All done.\""), "{}", p.log());
}

/// With the terminal went the program that read its lines of events: the rest of them is in the log.
#[cfg(unix)]
#[tokio::test]
async fn lines_nobody_reads_after_a_hup_go_to_the_log_and_a_stop_still_ends_the_run() {
    use nix::sys::signal::{Signal, kill};
    let slow = |s: u32| calls("c1", "run_shell", json!({"command": format!("sleep {s}")}));
    let p = Place::new(vec![slow(3), says("All done."), slow(100)]).await;
    let begin = || {
        let mut c = p.command();
        c.args(["-p", "look around", "--mode", "yolo", "--output", "stream-json", "--keep-going", "-C"]);
        Going(Some(c.arg(p.folder.path()).spawn().expect("starts")))
    };
    for (stops, requests) in [(false, 1), (true, 3)] {
        let mut run = begin();
        p.until_asked(requests).await;
        let child = p.child(1);
        drop(run.0.as_mut().expect("at work").stdout.take());
        for pid in [child, run.pid()] {
            kill(nix::unistd::Pid::from_raw(pid as i32), Signal::SIGHUP).expect("signalled");
        }
        if stops {
            let id = p.records()[0].file_name().expect("name").to_string_lossy().into_owned();
            let out = p.command().args(["schedule", "stop", &id]).output().expect("stop");
            assert!(out.status.success(), "{}", said(&out));
        }
        let out = run.end();
        assert_eq!(out.status.code(), Some(if stops { 143 } else { 0 }), "{}", said(&out));
        // A stop so soon after the terminal's end is the person's still: they said it by name.
        assert!(p.records().is_empty(), "{}", said(&out));
        assert!(stops || p.log().contains("\"All done.\""), "{}", p.log());
    }
    assert_eq!(p.asked().await.len(), 3);
}

#[tokio::test]
async fn a_run_is_started_again_three_times_and_then_given_up() {
    let hangs = vec![HANGS.to_string(); 4];
    let p = Place::new(hangs).await;
    let run = p.start(&[]);
    for start in 1..=4 {
        p.until_asked(start).await;
        kill(p.child(start as u64));
    }
    let out = run.end();
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    let v = result(&out);
    assert_eq!((&v["exit_reason"], &v["is_error"]), (&json!("crashed"), &json!(true)), "{v}");
    // None of the four requests was answered, and each may have cost something.
    assert!(v["cost"].as_f64().is_some_and(|c| c > 0.0) && v["cost_approx"] == true, "{v}");
    assert!(v["session"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
    assert_eq!(p.asked().await.len(), 4);
    assert!(p.records().is_empty());
}

/// The lines of such a run, as docs/stream-json.md has them: a start's own line for each start, one result, and it last.
#[tokio::test]
async fn the_lines_of_a_run_that_was_started_again_have_one_result() {
    let p = Place::new(vec![HANGS.into(), says("Done.")]).await;
    let mut c = p.command();
    c.args(["-p", "look around", "--mode", "yolo", "--output", "stream-json", "--keep-going", "-C"]);
    c.arg(p.folder.path());
    let run = Going(Some(c.spawn().expect("starts")));
    p.until_asked(1).await;
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("json")).collect();
    let of = |kind: &str| lines.iter().filter(|v| v["type"] == kind).collect::<Vec<_>>();
    let starts = of("start");
    assert_eq!((starts.len(), &starts[0]["session"]), (2, &starts[1]["session"]), "{text}");
    assert!(of("notice").iter().any(|v| v["text"].as_str().is_some_and(|t| t.contains("The run died"))), "{text}");
    assert_eq!((of("result").len(), &lines.last().expect("lines")["result"]), (1, &json!("Done.")), "{text}");
}

#[tokio::test]
async fn a_run_that_ends_by_itself_is_not_started_again() {
    // An error, a limit reached, and a plain end.
    for (answers, args, code, requests) in [
        (vec![], &[][..], 1, 1),
        (vec![writes("w1", "a.txt"), writes("w2", "b.txt")], &["--max-turns", "1"][..], LIMIT, 1),
        (vec![says("Done.")], &[][..], 0, 1),
    ] {
        let p = Place::new(answers).await;
        let out = p.start(args).end();
        assert_eq!(out.status.code(), Some(code), "{}", said(&out));
        result(&out);
        assert_eq!(p.asked().await.len(), requests, "{}", said(&out));
        assert!(p.records().is_empty());
    }
}

/// Nobody reads its result any more (`| head`): the run is over, and its task is not done again for that.
#[tokio::test]
async fn a_result_nobody_reads_is_no_crash() {
    let p = Place::new(vec![says("Done."), says("never asked")]).await;
    let mut child = p.run(&[]).spawn().expect("starts");
    drop(child.stdout.take());
    let out = Going(Some(child)).end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(p.asked().await.len(), 1, "{}", said(&out));
    assert!(p.records().is_empty());
}

/// Killed after its work, while its messages wait for an Arena that does not answer: it is over, and said by its parent.
#[tokio::test]
async fn a_run_killed_after_its_work_is_not_started_again_and_its_result_is_said() {
    use wiremock::matchers::method;
    let p = Place::new(vec![says("All done."), says("never asked")]).await;
    let arena = MockServer::start().await;
    let list = ResponseTemplate::new(200).set_body_json(json!([]));
    Mock::given(method("GET")).respond_with(list).mount(&arena).await;
    let never = ResponseTemplate::new(200).set_delay(LONG * 4);
    Mock::given(method("POST")).and(path("/api/code-arena/chats")).respond_with(never).mount(&arena).await;
    let run = Going(Some(p.run(&[]).env("ARENA_URL", arena.uri()).spawn().expect("starts")));
    let by = Instant::now() + LONG;
    let over = || p.records().first().and_then(|d| read(&d.join("state.json"))).is_some_and(|s| !s["result"].is_null());
    while !over() {
        assert!(Instant::now() < by, "its result was not written down before the last things it does");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let v = result(&out);
    assert_eq!((&v["result"], &v["exit_reason"]), (&json!("All done."), &json!("completed")), "{v}");
    assert_eq!(p.asked().await.len(), 1, "{}", said(&out));
    assert!(p.records().is_empty());
}

/// The timer has none of the terminal's variables: a mode given by one must not become the settings' wider one.
/// The run's own process takes the turns, not the parent that waits for it; and it learns from its record alone that it
/// is a benchmark, whose numbers go nowhere.
#[tokio::test]
async fn a_kept_runs_numbers_reach_the_persons_collector_once_and_a_benchmarks_do_not() {
    for benchmark in [false, true] {
        let p = Place::new(vec![says("Done.")]).await;
        let collector = MockServer::start().await;
        Mock::given(path("/v1/metrics")).respond_with(ResponseTemplate::new(200)).mount(&collector).await;
        let set = json!({"telemetry.otlp": {"url": collector.uri()}});
        std::fs::write(p.home.path().join("config").join("settings.json"), set.to_string()).expect("settings");
        let mut run = p.run(if benchmark { &["--benchmark"] } else { &[] });
        run.env("CODE_ARENA_TELEMETRY_LAST_MS", "60000").env_remove("CODE_ARENA_BENCHMARK");
        let out = Going(Some(run.spawn().expect("starts"))).end();
        assert_eq!(out.status.code(), Some(0), "{}", said(&out));
        let sent = collector.received_requests().await.expect("kept");
        if benchmark {
            assert!(sent.is_empty(), "a benchmark sends nothing");
            continue;
        }
        let body: Value = serde_json::from_slice(&sent.last().expect("sent").body).expect("JSON");
        let turns = &body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"][0];
        assert_eq!(turns["name"], "code_arena.turns", "{body}");
        assert_eq!(turns["sum"]["dataPoints"][0]["asInt"], "1", "{body}");
        let whose = |r: &Request| {
            let b: Value = serde_json::from_slice(&r.body).expect("JSON");
            b["resourceMetrics"][0]["resource"]["attributes"][2]["value"]["stringValue"].clone()
        };
        assert!(sent.iter().all(|r| whose(r) == whose(&sent[0])), "one process sends");
    }
}

#[tokio::test]
async fn the_mode_of_the_terminal_holds_for_a_start_the_timer_makes() {
    let p = Place::new(vec![HANGS.into(), writes("w1", "a.txt"), says("I could not.")]).await;
    let settings = json!({"agent.mode": "yolo"});
    std::fs::write(p.home.path().join("config").join("settings.json"), settings.to_string()).expect("settings");
    let mut c = p.command();
    c.env("CODE_ARENA_MODE", "plan").args(["-p", "look around", "--output", "json", "--keep-going", "-C"]);
    let run = Going(Some(c.arg(p.folder.path()).spawn().expect("starts")));
    p.until_asked(1).await;
    machine_down(&p, run).await;
    let out = Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts"))).end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(p.asked().await.len(), 3);
    assert!(!p.folder.path().join("a.txt").exists(), "plan mode writes nothing");
}

/// A start still too young to hold its lock when its parent died: what takes the run up waits for it.
#[tokio::test]
async fn a_start_that_was_just_beginning_is_waited_for_and_not_doubled() {
    let p = Place::new(vec![HANGS.into(), says("never asked")]).await;
    let run = p.start(&[]);
    p.until_asked(1).await;
    let dir = p.records().remove(0);
    machine_down(&p, run).await;
    let due = p.command().env("CODE_ARENA_KEEP_GOING_PAUSE_MS", "4000").args(["schedule", "due"]).spawn();
    let due = Going(Some(due.expect("starts")));
    let log = dir.with_extension("log");
    let by = Instant::now() + LONG;
    while !std::fs::read_to_string(&log).is_ok_and(|l| l.contains("started again")) {
        assert!(Instant::now() < by, "it is not taken up");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The start before it, which this test plays: it takes its lock now, and ends well.
    let lock = std::fs::OpenOptions::new().read(true).write(true).open(dir.join("child.lock"));
    let lock = lock.expect("open");
    let held = hold(lock, &dir.join("child.lock"));
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(read(&dir.join("run.json")).expect("record")["starts"], 1, "a second copy was begun");
    let mut state = read(&dir.join("state.json")).expect("state");
    state["ended"] = json!(0);
    std::fs::write(dir.join("state.json"), state.to_string()).expect("written");
    drop(held);
    let out = due.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(p.asked().await.len(), 1, "{}", std::fs::read_to_string(&log).unwrap_or_default());
}

#[cfg(unix)]
fn hold(f: std::fs::File, _file: &Path) -> impl Drop + use<> {
    nix::fcntl::Flock::lock(f, nix::fcntl::FlockArg::LockExclusive).map_err(|(_, e)| e).expect("held")
}

#[cfg(windows)]
fn hold(f: std::fs::File, file: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt as _;
    drop(f);
    std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(file).expect("held")
}

#[tokio::test]
async fn requests_and_money_are_limited_over_all_starts() {
    // The answer before the kill cost 1.1. The request that hung is counted too: as one of the two requests' steps it
    // is not (it gave none), but its price, which nobody said, is taken to be spent, and that is past the limit.
    for (args, reason, after) in [(["--max-turns", "2"], "max_turns", 1), (["--max-cost", "2"], "max_cost", 0)] {
        let p = Place::new(vec![writes("w1", "a.txt"), HANGS.into(), writes("w2", "b.txt"), says("no")]).await;
        let run = p.start(&args);
        p.until_asked(2).await;
        kill(p.child(1));
        let out = run.end();
        assert_eq!(out.status.code(), Some(LIMIT), "{args:?}: {}", said(&out));
        let v = result(&out);
        assert_eq!(v["exit_reason"], reason, "{v}");
        assert_eq!(p.asked().await.len(), 2 + after, "{args:?}: {}", said(&out));
        assert_eq!(v["steps"], json!(1 + after), "{v}");
        assert!(v["cost"].as_f64().is_some_and(|c| c > 1.1), "{v}");
        assert_eq!(v["cost_approx"], true, "{v}");
    }
}

#[tokio::test]
async fn the_time_limit_counts_over_all_starts() {
    let p = Place::new(vec![HANGS.into(), HANGS.into(), HANGS.into(), HANGS.into()]).await;
    let began = Instant::now();
    let run = p.start(&["--max-seconds", "12"]);
    p.until_asked(1).await;
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(LIMIT), "{}", said(&out));
    assert_eq!(result(&out)["exit_reason"], "max_seconds");
    assert!(began.elapsed() >= Duration::from_secs(11), "the first start's time was counted once");
    assert!(p.asked().await.len() <= 2);
}

/// The goal set by the first start is gone on with, not set anew, and its check ends the run.
#[cfg(unix)]
#[tokio::test]
async fn a_goal_is_gone_on_with_and_counts_what_the_start_that_died_used() {
    let p = Place::new(vec![writes("w1", "a.txt"), HANGS.into(), writes("w2", "done.txt"), says("Done.")]).await;
    let run = p.start(&["--goal", "make done.txt --check test -f done.txt"]);
    p.until_asked(2).await;
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let v = result(&out);
    assert_eq!((&v["exit_reason"], &v["steps"]), (&json!("completed"), &json!(3)), "{v}");
    let asked = p.asked().await;
    assert_eq!(asked.len(), 4, "{}", said(&out));
    assert!(asked[2].contains("was cut off") && asked[2].contains("make done.txt"), "{}", asked[2]);
}

/// What `code-arena sessions` says of the only session.
fn listed(p: &Place) -> Value {
    let out = p.command().args(["sessions", "--json"]).output().expect("runs");
    let v = result(&out);
    assert_eq!(v["sessions"].as_array().map(Vec::len), Some(1), "{v}");
    v["sessions"][0].clone()
}

#[tokio::test]
async fn the_list_of_sessions_shows_a_run_at_work_between_its_starts_and_as_interrupted_once_nobody_starts_it() {
    let p = Place::new(vec![HANGS.into()]).await;
    // The pause lasts as long as the test does.
    let mut c = p.run(&[]);
    c.env("CODE_ARENA_KEEP_GOING_PAUSE_MS", "600000");
    let run = Going(Some(c.spawn().expect("starts")));
    p.until_asked(1).await;
    let child = p.child(1);
    let one = listed(&p);
    assert_eq!((&one["state"], &one["open"]), (&json!("working"), &json!({"pid": child, "face": "run"})), "{one}");
    kill(child);
    let by = Instant::now() + LONG;
    while listed(&p)["open"] != json!({"pid": run.pid(), "face": "run"}) {
        assert!(Instant::now() < by, "{}", listed(&p));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(listed(&p)["state"], "working");
    run.killed();
    let one = listed(&p);
    assert_eq!((&one["state"], &one["open"]), (&json!("interrupted"), &Value::Null), "{one}");
}

#[tokio::test]
async fn a_sessions_cost_is_that_of_all_the_runs_starts() {
    let p = Place::new(vec![writes("w1", "a.txt"), HANGS.into(), writes("w2", "b.txt"), says("Done.")]).await;
    let run = p.start(&[]);
    p.until_asked(2).await;
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let (v, one) = (result(&out), listed(&p));
    assert_eq!(one["state"], "idle");
    let (said, kept) = (v["cost"].as_f64().expect("cost"), one["cost"]["by"][0]["amount"].as_f64().expect("cost"));
    // Three answers at 1.1, and what the request that hung may have cost.
    assert!(said > 3.3 && (said - kept).abs() < 1e-6, "{v} {one}");
    assert_eq!((&one["cost"]["approx"], &one["cost"]["partial"]), (&json!(true), &json!(false)), "{one}");
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// The run dies while a sub-agent works in a worktree: what is in it is not in the folder, which the start after it is
/// told once, with where it is; and what the sub-agent spent counts toward the run's limit.
#[tokio::test]
async fn a_worktree_left_by_the_start_that_died_is_found_by_the_next_and_its_money_counts() {
    let task = json!({"description": "JOB-ONE", "prompt": "Write two.txt", "isolation": "worktree"});
    let p = Place::new(vec![
        calls("t1", "task", task),
        writes("w1", "two.txt"),
        HANGS.into(),
        writes("w2", "after.txt"),
        says("(past the limit)"),
    ])
    .await;
    git(p.folder.path(), &["init", "-q"]);
    std::fs::write(p.folder.path().join("README.md"), "Files.\n").expect("write");
    git(p.folder.path(), &["add", "."]);
    let me = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    git(p.folder.path(), &[&me[..], &["commit", "-qm", "start"]].concat());
    let run = p.start(&["--max-cost", "60"]);
    p.until_asked(3).await;
    kill(p.child(1));
    p.until_asked(5).await;
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    let v = result(&out);
    assert!(v["cost"].as_f64().is_some_and(|c| c > 4.4), "{v}");
    let asked = p.asked().await;
    let told = &asked[3];
    assert!(told.contains("may have taken effect") && told.contains("- task JOB-ONE"), "{told}");
    assert!(told.contains("worktree was left with changes"), "{told}");
    assert!(told.contains("Its changes are not in the folder"), "{told}");
    assert!(!p.folder.path().join("two.txt").exists() && p.folder.path().join("after.txt").exists());
    let shown = said(&p.command().arg("worktrees").output().expect("runs"));
    assert!(shown.contains("JOB-ONE") && shown.contains("two.txt"), "{shown}");
    let tree = Path::new(shown.trim_start().lines().next().expect("its place"));
    assert!(tree.join("two.txt").exists(), "{shown}");
}

/// Each start fails before it has its session, which its parent takes for one that may do better. Of all that the
/// person hears once.
#[cfg(unix)]
#[tokio::test]
async fn a_run_that_comes_to_nothing_is_told_of_once_and_not_for_each_of_its_starts() {
    let p = Place::new(vec![HANGS.into()]).await;
    let push = MockServer::start().await;
    Mock::given(path("/topic")).respond_with(ResponseTemplate::new(200)).mount(&push).await;
    let settings = json!({"notify.afterSeconds": 0,
        "notify.push": {"url": format!("{}/topic", push.uri()), "privateHost": "127.0.0.1"}});
    std::fs::write(p.home.path().join("config").join("settings.json"), settings.to_string()).expect("settings");
    let folder = tempfile::tempdir().expect("folder");
    let run = Going(Some(
        p.command()
            .args(["-p", "go", "--output", "json", "--keep-going", "-C"])
            .arg(folder.path())
            .spawn()
            .expect("starts"),
    ));
    p.until_asked(1).await;
    let child = p.child(1);
    folder.close().expect("removed");
    kill(child);
    let out = run.end();
    assert_eq!((out.status.code(), &result(&out)["exit_reason"]), (Some(1), &json!("crashed")), "{}", said(&out));
    assert!(said(&out).contains("could not go on yet"), "{}", said(&out));
    let told = push.received_requests().await.expect("kept");
    assert_eq!(told.len(), 1, "{}", said(&out));
}

/// Both at once, as a machine that goes down takes them: the parent first, so that it starts nothing.
async fn machine_down(p: &Place, run: Going) {
    let child = p.child(1);
    run.killed();
    kill(child);
    let by = Instant::now() + LONG;
    while p.command().args(["schedule", "list"]).output().is_ok_and(|o| !said(&o).contains("died;")) {
        assert!(Instant::now() < by, "the run is not seen to have died");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_run_whose_parent_died_too_is_taken_up_by_the_timer_once() {
    let p = Place::new(vec![HANGS.into(), says("All done.")]).await;
    let run = p.start(&[]);
    p.until_asked(1).await;
    machine_down(&p, run).await;
    // Two timers at once: one of them takes it up.
    let due: Vec<Going> =
        (0..2).map(|_| Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts")))).collect();
    for d in due {
        let out = d.end();
        assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    }
    assert_eq!(p.asked().await.len(), 2);
    assert!(p.records().is_empty());
    let kept = std::fs::read_dir(p.home.path().join("data").join("kept-runs")).expect("there");
    let log = kept.flatten().map(|e| e.path()).find(|f| f.extension().is_some_and(|x| x == "log")).expect("a log");
    let log = std::fs::read_to_string(log).expect("read");
    assert!(log.contains("All done."), "{log}");
}

#[tokio::test]
async fn a_run_whose_parent_died_works_on_alone_and_is_not_doubled() {
    let p = Place::new(vec![HANGS.into(), says("never asked")]).await;
    let run = p.start(&[]);
    p.until_asked(1).await;
    let child = p.child(1);
    run.killed();
    let out = Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts"))).end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(p.asked().await.len(), 1, "no second copy");
    // The person stops it by the id the list shows.
    let list = said(&p.command().args(["schedule", "list"]).output().expect("list"));
    let id = list.split_whitespace().find(|w| w.starts_with("run-")).expect("its id").to_string();
    assert!(list.contains("kept going: runs"), "{list}");
    let out = p.command().args(["schedule", "stop", &id]).output().expect("stop");
    assert!(out.status.success(), "{}", said(&out));
    let by = Instant::now() + LONG;
    let ended = || p.records().first().and_then(|d| read(&d.join("state.json"))).is_none_or(|s| !s["ended"].is_null());
    while !ended() {
        assert!(Instant::now() < by, "process {child} did not hear the stop");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The record goes once the run's process is gone too, which on Windows may be a moment after its last word.
    let by = Instant::now() + LONG;
    loop {
        let out = Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts"))).end();
        assert_eq!(out.status.code(), Some(0), "{}", said(&out));
        if p.records().is_empty() {
            break;
        }
        assert!(Instant::now() < by, "the record stays: {:?}", p.records());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(p.asked().await.len(), 1, "a run that was stopped is not started again");
}

/// Its parent gone, a run that ends well leaves nothing behind, and is not said to be started again.
#[tokio::test]
async fn a_run_that_ended_without_its_parent_is_not_listed_as_dead() {
    let p = Place::new(vec![says("never asked")]).await;
    let run = p.start(&["--max-seconds", "600"]);
    let out = run.end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    // As its folder is when the parent died before it: the record, and the word that it ended.
    let dir = p.home.path().join("data").join("kept-runs").join("run-20260101-000000000-0");
    std::fs::create_dir_all(&dir).expect("folder");
    let asked = json!({"prompt": "x", "folder": p.folder.path(), "output": "json", "resume": "new"});
    let record = json!({"id": "run-20260101-000000000-0", "asked": asked, "starts": 1});
    std::fs::write(dir.join("run.json"), record.to_string()).expect("record");
    std::fs::write(dir.join("state.json"), json!({"start": 1, "ended": 0}).to_string()).expect("state");
    let list = said(&p.command().args(["schedule", "list"]).output().expect("list"));
    assert!(!list.contains("run-2026"), "{list}");
    assert!(!dir.exists(), "what was asked is not kept past the run");
}

#[tokio::test]
async fn a_run_somebody_took_up_since_is_let_go() {
    let p = Place::new(vec![HANGS.into(), says("Mine now."), says("never asked")]).await;
    let run = p.start(&[]);
    p.until_asked(1).await;
    let session = {
        let state = read(&p.records()[0].join("state.json")).expect("state");
        state["carried"]["session"].as_str().expect("session").to_string()
    };
    machine_down(&p, run).await;
    let mut mine = p.command();
    mine.args(["-p", "what happened?", "--output", "json", "--resume", &session, "-C"]).arg(p.folder.path());
    let out = mine.output().expect("runs");
    assert_eq!(result(&out)["result"], "Mine now.", "{}", said(&out));
    let out = Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts"))).end();
    assert_eq!(out.status.code(), Some(0), "{}", said(&out));
    assert_eq!(p.asked().await.len(), 2, "the session is the person's");
    assert!(p.records().is_empty());
}

#[tokio::test]
async fn a_call_allowed_once_is_not_allowed_again_by_a_start_after_it() {
    let p = Place::new(vec![
        writes("w1", "a.txt"),
        says("It waits for you."),
        writes("w2", "a.txt"),
        HANGS.into(),
        writes("w3", "a.txt"),
        says("It waits for you."),
    ])
    .await;
    let mut first = p.command();
    first.args(["-p", "write a.txt", "--mode", "ask", "--output", "json", "-C"]).arg(p.folder.path());
    let v = result(&first.output().expect("runs"));
    let session = v["session"].as_str().expect("session").to_string();
    let mut again = p.command();
    again.args(["-p", "go on", "--mode", "ask", "--output", "json", "--keep-going", "--resume", &session]);
    again.args(["--allow-once", "write_file a.txt", "-C"]).arg(p.folder.path());
    let run = Going(Some(again.spawn().expect("starts")));
    p.until_asked(4).await;
    assert!(p.folder.path().join("a.txt").exists(), "it ran once");
    kill(p.child(1));
    let out = run.end();
    assert_eq!(out.status.code(), Some(3), "{}", said(&out));
    assert_eq!(result(&out)["needs_decision"][0]["subject"], "a.txt");
}

#[cfg(unix)]
mod signals {
    use super::*;
    use nix::sys::signal::Signal;
    use nix::unistd::Pid;
    use std::os::unix::process::CommandExt as _;

    /// To the process, or with a negative id to its whole group.
    fn send(sig: Signal, to: i32) {
        nix::sys::signal::kill(Pid::from_raw(to), sig).expect("sent");
    }

    fn runs(pid: u32) -> bool {
        nix::sys::signal::kill(Pid::from_raw(pid as i32), None).is_ok()
    }

    /// Ctrl+C at a terminal goes to the whole group, as Ctrl+\ does; a TERM may go to the parent alone. Each ends both.
    #[tokio::test]
    async fn a_stop_ends_parent_and_run_and_nothing_starts_again() {
        for (sig, group, code) in [
            (Signal::SIGINT, true, 130),
            (Signal::SIGINT, false, 130),
            (Signal::SIGTERM, false, 143),
            (Signal::SIGQUIT, true, 131),
        ] {
            let p = Place::new(vec![HANGS.into(), says("never asked")]).await;
            let run = Going(Some(p.run(&[]).process_group(0).spawn().expect("starts")));
            p.until_asked(1).await;
            let (parent, child) = (run.pid(), p.child(1));
            send(sig, if group { -(parent as i32) } else { parent as i32 });
            let out = run.end();
            assert_eq!(out.status.code(), Some(code), "{sig} {group}: {}", said(&out));
            assert!(!runs(child), "{sig} {group}: the run works on");
            assert_eq!(p.asked().await.len(), 1);
            // Off Linux a TERM cannot be told from the machine going down: the run is kept.
            let kept = sig == Signal::SIGTERM && !cfg!(target_os = "linux");
            assert_eq!(p.records().is_empty(), !kept, "{sig} {group}");
        }
    }

    /// The person stops the run itself, not its parent.
    #[tokio::test]
    async fn a_run_stopped_by_its_own_process_is_not_started_again() {
        let p = Place::new(vec![HANGS.into(), says("never asked")]).await;
        let run = p.start(&[]);
        p.until_asked(1).await;
        send(Signal::SIGTERM, p.child(1) as i32);
        let out = run.end();
        assert_eq!(out.status.code(), Some(143), "{}", said(&out));
        assert_eq!(p.asked().await.len(), 1);
        // Off Linux a TERM cannot be told from the machine going down: the run is kept.
        assert_eq!(p.records().is_empty(), cfg!(target_os = "linux"));
    }

    /// The machine goes down: its service manager says so, and ends both with a TERM. The run is found afterwards.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_run_ended_as_the_machine_goes_down_is_gone_on_with_afterwards() {
        let p = Place::new(vec![HANGS.into(), says("All done.")]).await;
        let bin = tempfile::tempdir().expect("bin");
        let stub = bin.path().join("systemctl");
        // Written by a process of its own: a program this one has open for writing cannot be run.
        let made = Command::new("sh")
            .args(["-c", r#"printf '#!/bin/sh\necho stopping\nexit 1\n' > "$0" && chmod 755 "$0""#])
            .arg(&stub)
            .status();
        assert!(made.expect("sh").success());
        let at = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap_or_default());
        let run = Going(Some(p.run(&[]).env("PATH", at).process_group(0).spawn().expect("starts")));
        p.until_asked(1).await;
        p.child(1);
        send(Signal::SIGTERM, -(run.pid() as i32));
        let out = run.end();
        assert_eq!(out.status.code(), Some(143), "{}", said(&out));
        assert_eq!(p.records().len(), 1, "it is there to be found");
        let out = Going(Some(p.command().args(["schedule", "due"]).spawn().expect("starts"))).end();
        assert_eq!(out.status.code(), Some(0), "{}", said(&out));
        assert_eq!(p.asked().await.len(), 2);
        assert!(p.records().is_empty());
    }
}
