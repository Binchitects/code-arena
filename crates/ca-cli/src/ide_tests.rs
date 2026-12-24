//! The Tests view's side of the driver: the project's tests listed, and one or a file's run, by this program's own
//! `tests` command. Nothing runs before a face asks, so opening a folder runs nothing.
//!
//! - `tests_list{refresh?, key?}` [T] is answered with `tests{files: [{file, tests: [{id, line, name}]}], count,
//!   results: {id: result}, key}`: the last list again, or (`refresh`, or none yet) `code-arena tests --list --json`,
//!   with `tests_listing{}` said first. `error` says why there is none; `kind: "unknown"` that this program has no
//!   such command, `kind: "not_trusted"` that the folder is not trusted (a list may run the project's own tools).
//! - `tests_run{ids, key?}` [T] runs each in turn (`code-arena tests --run ID --json`), one run at a time:
//!   `tests_running{ids}`, then `tests_result{id, status, message, file, line, ms}` for each as it ends (`status` is
//!   "passed", "failed", "skipped" or "error"), then `tests_done{stopped}`. Refused with `tests_done{error, kind?}`.
//! - `tests_stop{}` [T] stops the run with all it started, as does taking the folder's trust back.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::Notify;

use crate::ide_ext::{Area, Rule, Shared, kind, send};

/// The longest a list, and one test, may take.
const LIST_LONGEST: Duration = Duration::from_secs(3 * 60);
const RUN_LONGEST: Duration = Duration::from_secs(10 * 60);
/// How long a program that is asked to stop may take.
#[cfg(unix)]
const STOP_LONGEST: Duration = Duration::from_secs(3);
/// The most of an output that is read, and of a failure's words that is kept.
const MOST_OUTPUT: u64 = 64 * 1024 * 1024;
const MOST_MESSAGE: usize = 20_000;

const UNKNOWN: &str = "This Code Arena has no command that lists tests (code-arena tests), so there are none to show.";
const NOT_TRUSTED: &str = "The project's tests are not listed or run in Restricted Mode: trust the folder first.";

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("tests_list", Rule::Turn), ("tests_run", Rule::Turn), ("tests_stop", Rule::Turn)];

    fn start(sh: &Shared) {
        let kept = sh.kept.of::<Kept>();
        let other = {
            let mut held = kept.held();
            let other = held.folder != sh.folder;
            if other {
                *held = Held { folder: sh.folder.clone(), run: held.run.take(), ..Held::default() };
            }
            other
        };
        if other {
            kept.stop();
        }
        crate::ide_trust::on_stop(&sh.kept, "ide_tests", |sh: &Shared, _| sh.kept.of::<Kept>().stop());
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let kept = sh.kept.of::<Kept>();
        let place = Place {
            root: sh.workspace.root().to_path_buf(),
            folder: sh.folder.clone(),
            trusted: crate::ide_trust::trusted(&sh.paths.data, sh.workspace.root()),
            program: Program::own(),
        };
        let out = sh.out.clone();
        let say = move |v: Value| send(&out, v);
        match kind(m) {
            "tests_list" => list(kept, place, m, say),
            "tests_run" => run(kept, place, m, say),
            "tests_stop" => kept.stop(),
            _ => return false,
        }
        true
    }
}

/// The program asked, with what goes before its `tests` word (nothing but in a test).
#[derive(Clone, Default)]
struct Program {
    path: PathBuf,
    first: Vec<OsString>,
}

impl Program {
    fn own() -> Program {
        Program { path: std::env::current_exe().unwrap_or_else(|_| "code-arena".into()), first: Vec::new() }
    }
}

/// Where the tests are, and whether they may run.
#[derive(Clone)]
struct Place {
    root: PathBuf,
    folder: String,
    trusted: bool,
    program: Program,
}

#[derive(Default)]
struct Held {
    folder: String,
    /// The list said last, as `tests` has it without its results.
    list: Option<Value>,
    results: Map<String, Value>,
    listing: bool,
    /// What stops the run going on.
    run: Option<Arc<Notify>>,
}

/// What the area keeps for the driver's life.
#[derive(Default)]
struct Kept(Mutex<Held>);

impl Kept {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&self) {
        if let Some(run) = &self.held().run {
            // Kept for a run that is between two tests: it looks before the next.
            run.notify_one();
        }
    }
}

fn with_key(mut v: Value, m: &Value) -> Value {
    if m["key"].is_string() || m["key"].is_number() {
        v["key"] = m["key"].clone();
    }
    v
}

fn no_list(why: &str, kind: Option<&str>) -> Value {
    let mut v = json!({"type": "tests", "files": [], "count": 0, "error": why});
    if let Some(k) = kind {
        v["kind"] = json!(k);
    }
    v
}

fn list(kept: Arc<Kept>, place: Place, m: &Value, say: impl Fn(Value) + Send + 'static) {
    if !place.trusted {
        return say(with_key(no_list(NOT_TRUSTED, Some("not_trusted")), m));
    }
    {
        let mut held = kept.held();
        if let Some(list) = held.list.clone().filter(|_| m["refresh"] != true) {
            let mut list = list;
            list["results"] = Value::Object(held.results.clone());
            drop(held);
            return say(with_key(list, m));
        }
        if std::mem::replace(&mut held.listing, true) {
            drop(held);
            // The one under way is said to every face.
            return say(with_key(json!({"type": "tests_listing"}), m));
        }
    }
    say(with_key(json!({"type": "tests_listing"}), m));
    let m = json!({"key": m["key"]});
    tokio::spawn(async move {
        let never = Notify::new();
        let args = ["tests", "--list", "--json"].map(OsString::from);
        let ended = ran(&place, &args, LIST_LONGEST, &never).await;
        let root = place.root.clone();
        // Many thousands of tests are read off the driver's own threads.
        let read = tokio::task::spawn_blocking(move || listed(&root, ended)).await;
        let mut reply = read.unwrap_or_else(|e| no_list(&format!("The list ended unexpectedly: {e}"), None));
        {
            let mut held = kept.held();
            held.listing = false;
            if held.folder != place.folder {
                return;
            }
            // A list that could not be made is asked for again next time.
            held.list = reply.get("error").is_none().then(|| reply.clone());
            reply["results"] = Value::Object(held.results.clone());
        }
        say(with_key(reply, &m));
    });
}

/// `tests` of what the program printed.
fn listed(root: &Path, ended: Ended) -> Value {
    let Ended { out, err, code, why } = ended;
    if let Some(why) = why {
        return no_list(&why, None);
    }
    let read = serde_json::from_str::<Value>(out.trim()).ok().filter(|v| v["tests"].is_array());
    let Some(v) = read else {
        if is_unknown(code, &err) {
            return no_list(UNKNOWN, Some("unknown"));
        }
        return no_list(&format!("The tests were not listed. {}", last_words(&err, &out)), None);
    };
    let mut files: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut count = 0;
    for t in v["tests"].as_array().into_iter().flatten() {
        let (Some(id), Some(file)) = (t["id"].as_str().filter(|i| !i.is_empty()), t["file"].as_str()) else { continue };
        let name = t["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(id);
        files.entry(inside(root, file)).or_default().push(json!({"id": id, "name": name, "line": t["line"]}));
        count += 1;
    }
    let files: Vec<Value> = files
        .into_iter()
        .map(|(file, mut tests)| {
            tests.sort_by_key(|t| t["line"].as_u64().unwrap_or(0));
            json!({"file": file, "tests": tests})
        })
        .collect();
    json!({"type": "tests", "files": files, "count": count})
}

/// A file as the window names it: below the folder, with `/`.
fn inside(root: &Path, file: &str) -> String {
    if !Path::new(file).is_absolute() {
        return file.strip_prefix("./").unwrap_or(file).to_string();
    }
    ca_workspace::name_below(root, Path::new(file)).unwrap_or_else(|| file.to_string())
}

/// Whether the program said it knows no such command, as its argument reader says it.
fn is_unknown(code: Option<i32>, err: &str) -> bool {
    code == Some(2)
        && ["unrecognized subcommand", "unexpected argument", "invalid subcommand"].iter().any(|w| err.contains(w))
}

/// The last lines a program said, for a failure of its own.
fn last_words(err: &str, out: &str) -> String {
    let said = if err.trim().is_empty() { out } else { err };
    let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines[lines.len().saturating_sub(8)..].join("\n");
    if last.is_empty() { "It said nothing.".into() } else { cut(&last) }
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MOST_MESSAGE) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

fn run(kept: Arc<Kept>, place: Place, m: &Value, say: impl Fn(Value) + Send + 'static) {
    let no = |why: &str, kind: Option<&str>| {
        let mut v = json!({"type": "tests_done", "stopped": false, "error": why});
        if let Some(k) = kind {
            v["kind"] = json!(k);
        }
        v
    };
    if !place.trusted {
        return say(with_key(no(NOT_TRUSTED, Some("not_trusted")), m));
    }
    let ids: Vec<String> =
        m["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    if ids.is_empty() {
        return say(with_key(no("No test was named.", None), m));
    }
    let stop = Arc::new(Notify::new());
    {
        let mut held = kept.held();
        if held.run.is_some() {
            drop(held);
            return say(with_key(no("Tests run already: wait for them, or stop them.", Some("busy")), m));
        }
        held.run = Some(stop.clone());
    }
    say(with_key(json!({"type": "tests_running", "ids": ids}), m));
    let m = json!({"key": m["key"]});
    tokio::spawn(async move {
        let mut done = json!({"type": "tests_done", "stopped": false});
        for id in &ids {
            let args = ["tests".into(), "--run".into(), OsString::from(id), "--json".into()];
            let ended = ran(&place, &args, RUN_LONGEST, &stop).await;
            if ended.why.as_deref() == Some(STOPPED) {
                done["stopped"] = json!(true);
                break;
            }
            let Some(result) = resulted(&place.root, id, &ended) else {
                done["error"] = json!(UNKNOWN);
                done["kind"] = json!("unknown");
                break;
            };
            let mut held = kept.held();
            if held.folder != place.folder {
                done["stopped"] = json!(true);
                break;
            }
            held.results.insert(id.clone(), result.clone());
            drop(held);
            let mut said = result;
            said["type"] = json!("tests_result");
            say(with_key(said, &m));
        }
        kept.held().run = None;
        say(with_key(done, &m));
    });
}

/// A test's result, of what the program printed: its last line that is one. None: it has no such command.
fn resulted(root: &Path, id: &str, ended: &Ended) -> Option<Value> {
    let read = ended.out.lines().rev().find_map(|l| {
        let v = serde_json::from_str::<Value>(l.trim()).ok()?;
        matches!(v["status"].as_str(), Some("passed" | "failed" | "skipped" | "error")).then_some(v)
    });
    if let Some(v) = read {
        return Some(json!({
            "id": id,
            "status": v["status"],
            "message": cut(v["message"].as_str().unwrap_or("")),
            "file": v["file"].as_str().map(|f| inside(root, f)),
            "line": v["line"],
            "ms": v["ms"],
        }));
    }
    if ended.why.is_none() && is_unknown(ended.code, &ended.err) {
        return None;
    }
    let why = ended.why.clone().unwrap_or_else(|| last_words(&ended.err, &ended.out));
    Some(json!({"id": id, "status": "error", "message": format!("The test gave no result. {why}")}))
}

const STOPPED: &str = "Stopped.";

/// No console window comes up over the IDE's own.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// How a command ended: what it printed, its exit code, or why it did not end by itself.
#[derive(Debug, Default)]
struct Ended {
    out: String,
    err: String,
    code: Option<i32>,
    why: Option<String>,
}

/// The program run in the folder until it ends, is stopped or takes too long; then what it started goes with it.
async fn ran(place: &Place, args: &[OsString], longest: Duration, stop: &Notify) -> Ended {
    let failed = |why: String| Ended { why: Some(why), ..Ended::default() };
    let mut cmd = tokio::process::Command::new(&place.program.path);
    cmd.args(&place.program.first)
        .args(args)
        .current_dir(&place.root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return failed(format!("{} did not start: {e}", place.program.path.display())),
    };
    let pid = child.id();
    let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
        return failed("Its output could not be read.".into());
    };
    let all = async {
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let (mut out, mut err) = (out.take(MOST_OUTPUT), err.take(MOST_OUTPUT));
        let _ = tokio::join!(out.read_to_end(&mut o), err.read_to_end(&mut e));
        (o, e, child.wait().await)
    };
    let ended = tokio::select! {
        r = tokio::time::timeout(longest, all) => match r {
            Ok((o, e, status)) => Ended {
                out: String::from_utf8_lossy(&o).into_owned(),
                err: String::from_utf8_lossy(&e).into_owned(),
                code: status.ok().and_then(|s| s.code()),
                why: None,
            },
            Err(_) => failed(format!("It was stopped after {} minutes.", longest.as_secs() / 60)),
        },
        () = stop.notified() => failed(STOPPED.into()),
    };
    if ended.why.is_some() {
        // Asked first: it stops the test's own processes, which are in a group of their own that only it knows.
        #[cfg(unix)]
        if let Some(group) = pid.and_then(|p| i32::try_from(p).ok()) {
            let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(group), nix::sys::signal::Signal::SIGTERM);
            let _ = tokio::time::timeout(STOP_LONGEST, child.wait()).await;
        }
        kill(pid);
    }
    ended
}

/// The whole group of a program that has not ended.
fn kill(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
    // Windows has no groups to signal: the program is still there, so what it started is found from it.
    #[cfg(windows)]
    if let Some(pid) = pid {
        let mut end = std::process::Command::new("taskkill");
        std::os::windows::process::CommandExt::creation_flags(&mut end, CREATE_NO_WINDOW);
        let _ = end
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    /// A folder with a program that stands in for `code-arena tests`: it prints `list.json` for a list and
    /// `run.txt` for a run, or says as clap does that it knows no such command.
    struct Stand {
        dir: tempfile::TempDir,
        kept: Arc<Kept>,
        place: Place,
        tx: mpsc::UnboundedSender<Value>,
        rx: mpsc::UnboundedReceiver<Value>,
    }

    impl Stand {
        fn new(how: &str) -> Stand {
            let dir = tempfile::tempdir().expect("temp");
            let program = if cfg!(windows) {
                let file = dir.path().join("stand.cmd");
                let body = match how {
                    "unknown" => "@echo error: unrecognized subcommand 'tests' 1>&2\r\n@exit /b 2\r\n",
                    "slow" => "@ping -n 60 127.0.0.1 >nul\r\n",
                    _ => {
                        "@echo x>>\"%~dp0ran.txt\"\r\n@if \"%2\"==\"--list\" (type \"%~dp0list.json\") else (type \"%~dp0run.txt\")\r\n"
                    }
                };
                std::fs::write(&file, body).expect("write");
                Program { path: file, first: vec![] }
            } else {
                let file = dir.path().join("stand.sh");
                let body = match how {
                    "unknown" => "echo \"error: unrecognized subcommand 'tests'\" >&2; exit 2",
                    "slow" => "sleep 60",
                    _ => {
                        "d=${0%/*}; echo x >> \"$d/ran.txt\"; if [ \"$2\" = --list ]; then cat \"$d/list.json\"; else cat \"$d/run.txt\"; fi"
                    }
                };
                std::fs::write(&file, body).expect("write");
                Program { path: "/bin/sh".into(), first: vec![file.into()] }
            };
            let kept = Arc::new(Kept::default());
            kept.held().folder = "/w".into();
            let place = Place { root: dir.path().to_path_buf(), folder: "/w".into(), trusted: true, program };
            let (tx, rx) = mpsc::unbounded_channel();
            Stand { dir, kept, place, tx, rx }
        }

        fn file(&self, name: &str, text: &str) {
            std::fs::write(self.dir.path().join(name), text).expect("write");
        }

        fn times(&self) -> usize {
            std::fs::read_to_string(self.dir.path().join("ran.txt")).map_or(0, |t| t.lines().count())
        }

        fn list(&self, m: Value) {
            let tx = self.tx.clone();
            list(self.kept.clone(), self.place.clone(), &m, move |v| drop(tx.send(v)));
        }

        fn run(&self, m: Value) {
            let tx = self.tx.clone();
            run(self.kept.clone(), self.place.clone(), &m, move |v| drop(tx.send(v)));
        }

        async fn next(&mut self, name: &str) -> Value {
            let v =
                tokio::time::timeout(Duration::from_secs(30), self.rx.recv()).await.expect("in time").expect("said");
            assert_eq!(v["type"], name, "{v}");
            v
        }
    }

    #[tokio::test]
    async fn the_tests_are_listed_by_file_once_and_again_only_when_asked() {
        let mut s = Stand::new("works");
        s.file(
            "list.json",
            r#"{"tests":[{"id":"b::two","file":"src/b.rs","line":9,"name":"two"},{"id":"b::one","file":"./src/b.rs","line":3,"name":"one"},{"id":"a","file":"a.rs","line":1,"name":""},{"file":"no id"}]}"#,
        );
        s.list(json!({"key": "w"}));
        assert_eq!(s.next("tests_listing").await["key"], "w");
        let v = s.next("tests").await;
        assert_eq!((&v["count"], &v["key"], &v["files"][0]["file"]), (&json!(3), &json!("w"), &json!("a.rs")));
        assert_eq!(v["files"][0]["tests"][0]["name"], "a", "no name: its id");
        assert_eq!(v["files"][1]["tests"][0]["id"], "b::one", "by line");
        s.list(json!({}));
        assert_eq!(s.next("tests").await["count"], 3);
        assert_eq!(s.times(), 1, "the list kept");
        s.list(json!({"refresh": true}));
        s.next("tests_listing").await;
        s.next("tests").await;
        assert_eq!(s.times(), 2);
    }

    #[tokio::test]
    async fn a_run_says_how_each_ended_and_the_list_keeps_it() {
        let mut s = Stand::new("works");
        s.file("list.json", r#"{"tests":[{"id":"a","file":"a.rs","line":1,"name":"a"}]}"#);
        s.file("run.txt", "Compiling\n{\"id\":\"a\",\"status\":\"failed\",\"message\":\"left 1, right 2\",\"file\":\"a.rs\",\"line\":4,\"ms\":12}\n");
        s.run(json!({"ids": ["a"]}));
        assert_eq!(s.next("tests_running").await["ids"], json!(["a"]));
        let r = s.next("tests_result").await;
        assert_eq!((&r["status"], &r["message"], &r["line"]), (&json!("failed"), &json!("left 1, right 2"), &json!(4)));
        assert_eq!(s.next("tests_done").await["stopped"], false);
        s.file("run.txt", "it fell over\n");
        s.run(json!({"ids": ["a"]}));
        s.next("tests_running").await;
        let r = s.next("tests_result").await;
        assert!(r["status"] == "error" && r["message"].as_str().is_some_and(|m| m.contains("it fell over")), "{r}");
        s.next("tests_done").await;
        s.list(json!({}));
        s.next("tests_listing").await;
        assert_eq!(s.next("tests").await["results"]["a"]["status"], "error");
        s.file("run.txt", "{\"id\":\"a\",\"status\":\"skipped\",\"message\":\"it is skipped by its own mark\"}\n");
        s.run(json!({"ids": ["a"]}));
        s.next("tests_running").await;
        let r = s.next("tests_result").await;
        assert!(r["status"] == "skipped" && r["message"] == "it is skipped by its own mark", "{r}");
        s.next("tests_done").await;
        s.run(json!({"ids": []}));
        assert!(s.next("tests_done").await["error"].is_string());
    }

    #[tokio::test]
    async fn a_program_with_no_such_command_is_said_in_words() {
        let mut s = Stand::new("unknown");
        s.list(json!({}));
        s.next("tests_listing").await;
        let v = s.next("tests").await;
        assert_eq!((&v["kind"], &v["error"]), (&json!("unknown"), &json!(UNKNOWN)));
        s.run(json!({"ids": ["a", "b"]}));
        s.next("tests_running").await;
        assert_eq!(s.next("tests_done").await["kind"], "unknown");
    }

    #[tokio::test]
    async fn nothing_runs_in_a_folder_that_is_not_trusted() {
        let mut s = Stand::new("works");
        s.place.trusted = false;
        s.list(json!({"refresh": true}));
        assert_eq!(s.next("tests").await["kind"], "not_trusted");
        s.run(json!({"ids": ["a"]}));
        assert_eq!(s.next("tests_done").await["kind"], "not_trusted");
        assert_eq!(s.times(), 0);
    }

    #[tokio::test]
    async fn a_run_is_stopped_and_another_waits_for_it() {
        let mut s = Stand::new("slow");
        s.run(json!({"ids": ["a", "b"]}));
        s.next("tests_running").await;
        s.run(json!({"ids": ["c"]}));
        assert_eq!(s.next("tests_done").await["kind"], "busy");
        s.kept.stop();
        assert_eq!(s.next("tests_done").await["stopped"], true);
        assert!(s.kept.held().run.is_none());
    }

    #[test]
    fn ten_thousand_tests_are_read_into_their_files() {
        let tests: Vec<Value> = (0..10_000)
            .map(|i| json!({"id": format!("t{i}"), "file": format!("src/f{}.rs", i % 100), "line": i, "name": format!("t{i}")}))
            .collect();
        let out = json!({"tests": tests}).to_string();
        let v = listed(Path::new("/w"), Ended { out, code: Some(0), ..Ended::default() });
        assert_eq!((v["count"].as_u64(), v["files"].as_array().map(Vec::len)), (Some(10_000), Some(100)));
    }
}
