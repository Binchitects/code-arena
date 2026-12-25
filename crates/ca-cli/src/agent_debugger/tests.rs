//! The debugger behind `debug_test`, played by a small debug adapter in Python that "runs" a file by its lines; and,
//! where gdb 14 and a C compiler are, the real one. Unix only; skipped, and said to be, where python3 is not.
#![cfg(unix)]

use super::*;

const ADAPTER: &str = r##"
import json, os, subprocess, sys, time
seq = 0; at = 0; points = []; lines = []; child = None; launch = None
def send(m):
    global seq; seq += 1
    b = json.dumps(dict(m, seq=seq)).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b); sys.stdout.buffer.flush()
def event(e, **b): send({"type": "event", "event": e, "body": b})
def answer(m, ok=True, **b): send({"type": "response", "request_seq": m["seq"], "command": m["command"], "success": ok, "body": b, "message": b.get("why", "")})
def run(step=False):
    global at
    while at < len(lines):
        at += 1; l = lines[at - 1]
        if l == "forever": return
        if l == "die": os._exit(4)
        if at in points: return event("stopped", reason="breakpoint", threadId=1)
        if step: return event("stopped", reason="step", threadId=1)
    event("output", category="stdout", output="all done\n"); event("exited", exitCode=5); event("terminated")
while True:
    n = 0
    while True:
        l = sys.stdin.buffer.readline()
        if not l: sys.exit(0)
        if l == b"\r\n": break
        n = int(l.split(b":")[1])
    m = json.loads(sys.stdin.buffer.read(n)); c = m["command"]; a = m.get("arguments") or {}
    if c == "initialize": answer(m)
    elif c == "launch":
        launch = m
        if not os.path.exists(a["program"]): answer(m, False, why="no such program: ptrace: Operation not permitted"); continue
        lines = open(a["program"]).read().split("\n")[:-1]
        child = subprocess.Popen(["sleep", "300"], start_new_session=True, stdin=-3, stdout=-3, stderr=-3); open("child", "w").write(str(child.pid))
        event("initialized")
    elif c == "setBreakpoints":
        points = [b["line"] for b in a["breakpoints"]]
        answer(m, breakpoints=[{"verified": lines[p - 1] != "# note"} for p in points])
    elif c == "configurationDone": answer(m); answer(launch); run()
    elif c == "continue": answer(m); run()
    elif c in ("next", "stepIn", "stepOut"): answer(m); run(True)
    elif c == "threads": answer(m, threads=[{"id": 1, "name": "main"}])
    elif c == "pause": answer(m); event("stopped", reason="pause", threadId=1)
    elif c == "stackTrace": answer(m, stackFrames=[{"id": 7, "name": "main", "line": at, "source": {"path": launch["arguments"]["program"]}}])
    elif c == "evaluate":
        if a["expression"] == "gone": answer(m, False, why="name 'gone' is not defined")
        else: answer(m, result="%s@%d" % (a["expression"], at))
    elif c == "disconnect": answer(m); sys.exit(0)
    else: answer(m, c != "terminate")
"##;

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    ctx: Context,
    here: Here,
}

fn have(program: &str) -> bool {
    let here = std::process::Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success());
    if !here {
        eprintln!("{program} is not here: skipped");
    }
    here
}

fn world(run: Duration, fake: bool) -> World {
    let dir = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(dir.path()).expect("real");
    std::fs::write(root.join("adapter.py"), ADAPTER).expect("write");
    let command = json!({"command": ["python3", root.join("adapter.py").display().to_string()]});
    let settings = if fake { json!({"debugAdapters": {"debugpy": command}}) } else { json!({}) };
    std::fs::write(root.join("settings.json"), settings.to_string()).expect("write");
    let settings = Settings::load(&root.join("settings.json"), None, Default::default());
    let ws = ca_workspace::Workspace::open(&root, &[]).expect("workspace");
    let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
    crate::ide_trust::set(&root.join(".data"), &root, true, false).expect("trusted");
    let here = Here { settings, data: root.join(".data"), sessions: Arc::default(), versions: Arc::default(), run };
    World { _dir: dir, root, ctx, here }
}

impl World {
    async fn start(&self, text: &str, stops: &[usize]) -> Result<(Arc<dyn Debugging>, String), String> {
        std::fs::write(self.root.join("a.py"), text).expect("write");
        let ask = Ask {
            command: "python a.py".into(),
            stop_at: stops.iter().map(|l| (self.root.join("a.py"), *l)).collect(),
            show: vec!["x".into(), "gone".into()],
        };
        self.here.start(&ask, &self.ctx).await
    }

    /// What the program started, gone within a few seconds.
    async fn all_gone(&self) {
        let pid: u32 = std::fs::read_to_string(self.root.join("child")).expect("child").parse().expect("pid");
        let until = Instant::now() + Duration::from_secs(15);
        // One killed and not yet reaped is gone too.
        let zombie = || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z "));
        let there = || processes().iter().any(|p| p.pid == pid) && !zombie();
        while there() {
            assert!(Instant::now() < until, "{pid} is still there");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // The count follows the process: its end is read by a thread of its own.
        while self.here.sessions.running() > 0 {
            assert!(Instant::now() < until, "a session is still counted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_shows_the_values_steps_and_ends_with_all_it_started() {
    if !have("python3") {
        return;
    }
    let w = world(Duration::from_secs(20), true);
    let (p, seen) = w.start("one\ntwo\n# note\nfour\n", &[2, 3]).await.expect("started");
    assert_eq!(
        seen,
        "Stopped (breakpoint) at a.py:2 in main\n  two\nx = x@2\ngone = not known: name 'gone' is not defined\n(a.py:3 is no line it is sure to stop at)"
    );
    assert_eq!(p.go(Move::Eval("y + 1".into())).await.as_deref(), Ok("y + 1 = y + 1@2"));
    assert_eq!(p.go(Move::Stack).await.as_deref(), Ok("a.py:2 in main"));
    assert!(p.go(Move::Continue).await.expect("on").starts_with("Stopped (breakpoint) at a.py:3"));
    assert!(p.go(Move::Next).await.expect("on").starts_with("Stopped (step) at a.py:4"));
    let end = p.go(Move::Continue).await.expect("ended");
    assert_eq!(end, "The program ended (exit code 5). Its last output:\nall done");
    assert!(p.go(Move::Next).await.expect_err("over").starts_with("The program ended"));
    // Let go of unended, as a turn that is stopped does.
    let (p, _) = w.start("one\ntwo\n", &[1]).await.expect("started");
    drop(p);
    w.all_gone().await;
}

/// A debugger whose sandbox could not be made for a socket that went just then never ran: it is started once more.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_debugger_whose_sandbox_could_not_be_made_is_started_once_more() {
    use ca_tools::sandbox::fake::{sandbox_that_fails_once, starts};
    if !have("python3") {
        return;
    }
    let mut w = world(Duration::from_secs(20), true);
    let d = tempfile::tempdir().expect("temp");
    w.ctx.sandbox = Some(Arc::new(sandbox_that_fails_once(d.path())));
    let (_p, seen) = w.start("one\ntwo\n", &[1]).await.expect("started");
    assert!(seen.starts_with("Stopped (breakpoint) at a.py:1"), "{seen}");
    assert_eq!(starts(d.path()), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_in_a_folder_that_is_not_trusted() {
    let w = world(Duration::from_secs(20), true);
    crate::ide_trust::set(&w.root.join(".data"), &w.root, false, false).expect("kept");
    let why = w.start("one\n", &[1]).await.map(|(_, s)| s).expect_err("refused");
    assert!(why.contains("not trusted"), "{why}");
    assert!(!w.root.join("child").exists() && w.here.sessions.running() == 0);
}

/// Exit drops nothing, so each place that ends the process ends what was started first.
#[test]
fn wherever_the_process_ends_on_a_signal_what_the_agent_started_is_ended() {
    for (name, text) in [
        ("main.rs", include_str!("../main.rs")),
        ("ide.rs", include_str!("../ide.rs")),
        ("remote_face.rs", include_str!("../remote_face.rs")),
    ] {
        let lines: Vec<&str> = text.lines().collect();
        let ends: Vec<usize> = (0..lines.len()).filter(|n| lines[*n].contains("process::exit(128 +")).collect();
        assert!(!ends.is_empty(), "{name}");
        for n in ends {
            assert!(lines[n.saturating_sub(3)..n].iter().any(|l| l.contains("end_started();")), "{name}:{}", n + 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_never_stops_is_held_and_the_limit_of_stops_ends_it() {
    if !have("python3") {
        return;
    }
    let w = world(Duration::from_millis(1500), true);
    let (p, seen) = w.start("one\nforever\nlast\n", &[3]).await.expect("started");
    assert!(seen.contains("without reaching a stop, and was held there.\nStopped (pause) at a.py:2"), "{seen}");
    p.end();
    w.all_gone().await;
    let (p, _) = w.start(&"line\n".repeat(100), &[1]).await.expect("started");
    for n in 2..=STOPS {
        p.go(Move::Next).await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    assert!(p.go(Move::Next).await.expect_err("limit").contains("limit of this call"));
    w.all_gone().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_debugger_that_dies_or_refuses_says_so_and_nothing_is_left() {
    if !have("python3") {
        return;
    }
    let w = world(Duration::from_secs(20), true);
    let (p, _) = w.start("one\ntwo\ndie\n", &[1]).await.expect("started");
    let end = p.go(Move::Continue).await.expect("ended");
    assert!(end.starts_with("The program ended") && end.contains("the debugger was cut short"), "{end}");
    // The end of the process right after a call waits for the end of its program.
    drop(p);
    assert!(!ENDING.lock().expect("lock").is_empty(), "kept, to be waited for");
    w.all_gone().await;
    let ask = Ask { command: "python gone.py".into(), stop_at: vec![(w.root.join("a.py"), 1)], show: vec![] };
    let why = w.here.start(&ask, &w.ctx).await.map(|(_, s)| s).expect_err("refused");
    assert!(why.contains("ptrace: Operation not permitted"), "{why}");
}

#[test]
fn a_command_is_one_program_python_or_one_that_is_built() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("prog"), "x").expect("write");
    let of = |c: &str| launch_of(c, d.path());
    let (id, c) = of("python3 -m pytest 'tests/a b.py::t' -x").expect("python");
    assert_eq!((id, &c["module"], &c["args"]), ("debugpy", &json!("pytest"), &json!(["tests/a b.py::t", "-x"])));
    assert!(!c.contains_key("python"));
    let (_, c) = of(".venv/bin/python a.py 1").expect("python");
    assert_eq!(c["python"], json!([d.path().join(".venv/bin/python").display().to_string()]));
    // Not in Windows' long form, where no stop would be reached.
    let (_, c) = launch_of("python a.py", Path::new(r"\\?\C:\work")).expect("python");
    assert_eq!(c["cwd"], r"C:\work");
    assert!(c["program"].as_str().is_some_and(|p| p.starts_with(r"C:\work")), "{c:?}");
    assert_eq!(of("pytest -k one").expect("pytest").1["module"], "pytest");
    let (id, c) = of("./prog --a").expect("built");
    assert_eq!((id, &c["args"]), ("gdb", &json!(["--a"])));
    for (c, why) in [
        ("cargo test one", "not debugged here"),
        ("./gone", "is not there"),
        ("python a.py | cat", "no pipes"),
        ("python a.py; id", "no pipes"),
        ("python -c 1", "a file, or -m"),
        ("", "empty"),
    ] {
        assert!(of(c).expect_err(c).contains(why), "{c}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_real_gdb_shows_a_built_programs_values() {
    if !have("gdb") || !have("cc") {
        eprintln!("gdb or cc is not installed: skipped");
        return;
    }
    let w = world(Duration::from_secs(60), false);
    let source = "struct p { int x; int y; };\nint add(int a, int b) {\n  int sum = a + b;\n  return sum;\n}\nint main(void) {\n  struct p q = {3, 4};\n  return add(q.x, q.y);\n}\n";
    std::fs::write(w.root.join("a.c"), source).expect("write");
    let built = std::process::Command::new("cc")
        .args(["-g", "-O0", "-o", "prog", "a.c"])
        .current_dir(&w.root)
        .status()
        .expect("cc");
    assert!(built.success());
    let ask = Ask {
        command: "./prog".into(),
        stop_at: vec![(w.root.join("a.c"), 4)],
        show: vec!["sum".into(), "a + b".into()],
    };
    let (p, seen) = match w.here.start(&ask, &w.ctx).await {
        Ok(s) => s,
        Err(why) => {
            eprintln!("gdb cannot debug here ({why}): skipped");
            return;
        }
    };
    assert!(seen.starts_with("Stopped (breakpoint) at a.c:4 in add"), "{seen}");
    assert!(seen.contains("\nsum = 7") && seen.contains("\na + b = 7"), "{seen}");
    assert!(p.go(Move::Out).await.expect("out").contains("in main"));
    let end = p.go(Move::Continue).await.expect("end");
    assert!(end.starts_with("The program ended (exit code 7)"), "{end}");
}
