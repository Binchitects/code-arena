//! The project's own check in the Problems view: its build, type check or linter run in the folder, what it says
//! of the folder's files read as the `check` source's problems.
//!
//! - `problems_run{key?}` [T] runs it, one at a time: `problems_running{running: true, key}` is said to every face
//!   at once (and again to a request that comes while it runs), then `problems{source: "check", items, command,
//!   exit, ran_at, timed_out, error, unparsed, key}` when it ends. In a folder that is not trusted it is answered
//!   with `problems_running{running: false, kind: "not_trusted", error, key}` and nothing runs.
//! - `problems_get{key?}` [T] says the last run's `problems` again (`ran_at` null when none ran), and
//!   `problems_running` too while one runs.
//! - The command is `codeArena.checkCommand`, else the first the folder's files call for ([`detect`]): `dotnet
//!   build`, `tsc`, `npm run lint`, `cargo check`, `go vet`, `ruff check`. None: `command` is "". It runs in the
//!   folder through the shell, for 5 minutes at most (then its whole process group is stopped: `timed_out`).
//! - Its output (both streams, escapes out) is read by MSBuild's, tsc's (plain and pretty), rustc's short, gcc's,
//!   eslint's compact, ruff's concise and go's lines, a line read by the first that reads it ([`matchers`]). Only
//!   the folder's own files are kept, errors first, 2000 at most. When none is read and the check failed, its
//!   output's last lines are `unparsed`.
//! - Taking trust away, or another folder, stops a check that runs.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::ide_ext::{Shared, send};
use crate::ide_matchers::{Lines, Locate, Matcher, Pattern, Watch, named};

/// The source its problems are said by.
pub const SOURCE: &str = "check";
/// The longest a check runs.
const LONGEST: Duration = Duration::from_secs(5 * 60);
/// The most problems said.
const MOST: usize = 2000;
/// The most lines of output said when none was read.
const TAIL: usize = 200;
/// How long the output is still read once the command has ended (a server it started may hold its pipes).
const DRAIN: Duration = Duration::from_millis(500);

/// What the check keeps for the driver's life: the folder it is for, the reply said last, and the run going on
/// (its process group once it has started).
#[derive(Default)]
struct Kept {
    folder: Mutex<String>,
    said: Mutex<Option<Value>>,
    running: Mutex<Option<Option<u32>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn keyed(mut v: Value, key: &Value) -> Value {
    if !key.is_null() {
        v["key"] = key.clone();
    }
    v
}

fn key_of(m: &Value) -> Value {
    m.get("key").filter(|k| k.is_string() || k.is_number()).cloned().unwrap_or(Value::Null)
}

/// The driver started, or the folder is another: what was said of the last one is let go, and its run stopped.
pub fn start(sh: &Shared) {
    let kept = sh.kept.of::<Kept>();
    let other = {
        let mut f = lock(&kept.folder);
        let other = *f != sh.folder;
        f.clone_from(&sh.folder);
        other
    };
    if other {
        *lock(&kept.said) = None;
        stop(&kept);
    }
    crate::ide_trust::on_stop(&sh.kept, "ide_problems", |sh: &Shared, _| stop(&sh.kept.of::<Kept>()));
}

/// The run going on, stopped: its whole process group.
fn stop(kept: &Kept) {
    if let Some(Some(pid)) = *lock(&kept.running) {
        kill(pid);
    }
}

#[cfg(unix)]
fn kill(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill(_pid: u32) {}

/// `problems_get{key?}`.
pub fn get(sh: &Shared, m: &Value) {
    let kept = sh.kept.of::<Kept>();
    let key = key_of(m);
    let said = lock(&kept.said).clone().unwrap_or_else(|| {
        json!({"type": "problems", "source": SOURCE, "items": [],
        "command": Value::Null, "exit": Value::Null, "ran_at": Value::Null})
    });
    send(&sh.out, keyed(said, &key));
    if lock(&kept.running).is_some() {
        send(&sh.out, keyed(json!({"type": "problems_running", "running": true}), &key));
    }
}

/// `problems_run{key?}`.
pub fn run(sh: &Shared, m: &Value) {
    let key = key_of(m);
    if !crate::ide_trust::trusted(&sh.paths.data, sh.workspace.root()) {
        let no = json!({"type": "problems_running", "running": false, "kind": "not_trusted",
            "error": "The project's check does not run in Restricted Mode: trust the folder to run it."});
        send(&sh.out, keyed(no, &key));
        return;
    }
    let kept = sh.kept.of::<Kept>();
    {
        let mut running = lock(&kept.running);
        if running.is_none() {
            *running = Some(None);
        } else {
            drop(running);
            send(&sh.out, keyed(json!({"type": "problems_running", "running": true}), &key));
            return;
        }
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        *lock(&kept.running) = None;
        return;
    };
    send(&sh.out, keyed(json!({"type": "problems_running", "running": true}), &key));
    let sh = sh.clone();
    let root = sh.workspace.root().to_path_buf();
    let set = crate::ide_settings::current(&sh).ide("codeArena.checkCommand", None);
    let set = set.as_str().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
    rt.spawn(async move {
        let folder = sh.folder.clone();
        let command = match set {
            Some(c) => Some(c),
            None => {
                let at = root.clone();
                tokio::task::spawn_blocking(move || detect(&at)).await.ok().flatten()
            }
        };
        let reply = match command {
            None => said(&Ran { command: String::new(), ..Ran::default() }),
            Some(command) => {
                let kept = sh.kept.of::<Kept>();
                said(&checked(&root, command, move |pid| *lock(&kept.running) = Some(pid)).await)
            }
        };
        let kept = sh.kept.of::<Kept>();
        *lock(&kept.running) = None;
        if *lock(&kept.folder) == folder {
            *lock(&kept.said) = Some(reply.clone());
            send(&sh.out, keyed(reply, &key));
        } else {
            send(&sh.out, json!({"type": "problems_running", "running": false}));
        }
    });
}

/// What a run came to.
#[derive(Debug, Default, PartialEq)]
struct Ran {
    command: String,
    items: Vec<Value>,
    exit: Option<i32>,
    timed_out: bool,
    error: String,
    unparsed: String,
}

fn said(r: &Ran) -> Value {
    json!({
        "type": "problems",
        "source": SOURCE,
        "items": r.items,
        "command": r.command,
        "exit": r.exit,
        "ran_at": chrono::Utc::now().to_rfc3339(),
        "timed_out": r.timed_out,
        "error": r.error,
        "unparsed": r.unparsed,
    })
}

/// The command run in the folder, its output read; `started` is given its process group.
async fn checked(root: &Path, command: String, started: impl FnOnce(Option<u32>)) -> Ran {
    let mut ran = Ran { command: command.clone(), ..Ran::default() };
    let mut cmd = shell(&command);
    cmd.current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            ran.error = e.to_string();
            return ran;
        }
    };
    let pid = child.id();
    started(pid);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    fn pipe(
        mut r: impl tokio::io::AsyncRead + Unpin + Send + 'static,
        tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    ) {
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = r.read(&mut buf).await {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    if let Some(out) = child.stdout.take() {
        pipe(out, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        pipe(err, tx);
    } else {
        drop(tx);
    }
    let mut read = Output::new(root);
    let ended = tokio::time::timeout(LONGEST, async {
        let status = loop {
            tokio::select! {
                Some(chunk) = rx.recv() => read.feed(&chunk),
                s = child.wait() => break s,
            }
        };
        let _ = tokio::time::timeout(DRAIN, async {
            while let Some(chunk) = rx.recv().await {
                read.feed(&chunk);
            }
        })
        .await;
        status
    })
    .await;
    match ended {
        Ok(Ok(status)) => ran.exit = Some(status.code().unwrap_or(-1)),
        Ok(Err(e)) => ran.error = e.to_string(),
        Err(_) => ran.timed_out = true,
    }
    if let Some(pid) = pid {
        kill(pid);
    }
    let (items, tail) = read.end();
    ran.items = kept_items(items, root);
    if ran.items.is_empty() && ran.exit != Some(0) {
        ran.unparsed = tail;
    }
    ran
}

#[cfg(unix)]
fn shell(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("sh");
    c.arg("-c").arg(command);
    c
}

#[cfg(not(unix))]
fn shell(command: &str) -> tokio::process::Command {
    let mut c = tokio::process::Command::new("cmd");
    c.arg("/C").arg(command);
    c
}

/// The check's output as it comes: read by the matchers, its last lines kept.
struct Output {
    watch: Watch,
    lines: Lines,
    tail: VecDeque<String>,
    carry: Vec<u8>,
}

impl Output {
    fn new(root: &Path) -> Output {
        let r = root.display().to_string();
        let watch =
            Watch::new(&matchers(), root, |b| PathBuf::from(b.replace("${workspaceFolder}", &r).replace("${cwd}", &r)))
                .first_wins();
        Output { watch, lines: Lines::default(), tail: VecDeque::new(), carry: Vec::new() }
    }

    /// Some bytes of it: its whole lines read (a character cut between two reads waits for its end).
    fn feed(&mut self, bytes: &[u8]) {
        self.carry.extend_from_slice(bytes);
        let Some(last) = self.carry.iter().rposition(|&b| b == b'\n') else { return };
        let rest = self.carry.split_off(last + 1);
        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.carry, rest)).into_owned();
        self.text(&text);
    }

    fn text(&mut self, text: &str) {
        self.watch.feed(text);
        for line in self.lines.feed(text) {
            self.keep(line);
        }
    }

    fn keep(&mut self, line: String) {
        if self.tail.len() == TAIL {
            self.tail.pop_front();
        }
        self.tail.push_back(line);
    }

    /// The output has ended: the problems read, and its last lines.
    fn end(mut self) -> (Vec<Value>, String) {
        let rest = String::from_utf8_lossy(&std::mem::take(&mut self.carry)).into_owned();
        if !rest.is_empty() {
            self.text(&rest);
        }
        self.watch.end();
        if let Some(last) = self.lines.end() {
            self.keep(last);
        }
        let tail: Vec<String> = self.tail.into_iter().collect();
        (self.watch.items(), tail.join("\n").trim_matches('\n').to_string())
    }
}

/// The lines a check's output is read by, in the order tried: the most particular first, go's (any `file:line:
/// text`) last.
fn matchers() -> Vec<Matcher> {
    let own = |regexp: &str, severity: Option<&str>, pattern: Pattern| Matcher {
        name: String::new(),
        owner: SOURCE.to_string(),
        severity: severity.map(str::to_string),
        locate: Locate::AutoDetect,
        base: "${workspaceFolder}".to_string(),
        pattern: Pattern { regexp: regexp.to_string(), ..pattern },
        then: Vec::new(),
        background: None,
    };
    let rustc = own(
        r"^(.+?):(\d+):(\d+): (error|warning|note)(?:\[(\w+)\])?: (.*)$",
        None,
        Pattern {
            file: Some(1),
            line: Some(2),
            column: Some(3),
            severity: Some(4),
            code: Some(5),
            message: Some(6),
            ..Pattern::default()
        },
    );
    let ruff = own(
        r"^(.+?):(\d+):(\d+): ([A-Z]+[0-9]+) (?:\[\*\] )?(.*)$",
        Some("warning"),
        Pattern {
            file: Some(1),
            line: Some(2),
            column: Some(3),
            code: Some(4),
            message: Some(5),
            ..Pattern::default()
        },
    );
    let mut all: Vec<Matcher> = ["$tsc", "$msCompile"].into_iter().filter_map(named).collect();
    all.push(rustc);
    all.extend(["$gcc", "$eslint-compact"].into_iter().filter_map(named));
    all.push(ruff);
    all.extend(named("$go"));
    all
}

/// The problems of the folder's own files (a path read that is outside it, or no file, is left out), the errors
/// first, cut at [`MOST`].
fn kept_items(items: Vec<Value>, root: &Path) -> Vec<Value> {
    let rank = |v: &Value| match v["severity"].as_str() {
        Some("error") => 0,
        Some("warning") => 1,
        Some("info") => 2,
        _ => 3,
    };
    let mut items: Vec<Value> = items
        .into_iter()
        .filter(|v| {
            let p = Path::new(v["path"].as_str().unwrap_or(""));
            !p.as_os_str().is_empty()
                && p.is_relative()
                && !p.components().any(|c| c == std::path::Component::ParentDir)
                && root.join(p).is_file()
        })
        .collect();
    items.sort_by_key(rank);
    items.truncate(MOST);
    items
}

/// The check the folder's files call for, the first found of: a .NET solution or project, a TypeScript project,
/// an npm `lint` script, a Cargo package, a Go module, a Python project.
pub fn detect(root: &Path) -> Option<String> {
    let has = |name: &str| root.join(name).is_file();
    let names: Vec<String> = std::fs::read_dir(root)
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let dotnet = [".sln", ".slnx", ".csproj", ".fsproj", ".vbproj"];
    if names.iter().any(|n| dotnet.iter().any(|x| n.ends_with(x))) {
        return Some("dotnet build".into());
    }
    if has("tsconfig.json") {
        return Some("npx --no-install tsc --noEmit --pretty false -p .".into());
    }
    let lint = std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|p| p["scripts"]["lint"].is_string());
    if lint {
        return Some("npm run --silent lint".into());
    }
    if has("Cargo.toml") {
        return Some("cargo check --message-format=short".into());
    }
    if has("go.mod") {
        return Some("go vet ./...".into());
    }
    if ["pyproject.toml", "ruff.toml", ".ruff.toml", "setup.py", "setup.cfg", "requirements.txt"].iter().any(|n| has(n))
    {
        return Some("ruff check --output-format=concise .".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(root: &Path, text: &str) -> Vec<(String, usize, usize, String, String, String)> {
        let mut o = Output::new(root);
        o.feed(text.as_bytes());
        o.end()
            .0
            .iter()
            .map(|v| {
                let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
                (
                    s("path"),
                    v["line"].as_u64().unwrap_or(0) as usize,
                    v["col"].as_u64().unwrap_or(0) as usize,
                    s("severity"),
                    s("code"),
                    s("message"),
                )
            })
            .collect()
    }

    fn one(text: &str) -> (String, usize, usize, String, String, String) {
        let all = read(Path::new("/w"), text);
        assert_eq!(all.len(), 1, "{text}: {all:?}");
        all.into_iter().next().unwrap_or_default()
    }

    #[test]
    fn each_tool_s_line_is_read_once() {
        let s = |x: &str| x.to_string();
        assert_eq!(
            one("src/a.rs:3:5: warning: unused variable\n"),
            (s("src/a.rs"), 3, 5, s("warning"), s(""), s("unused variable"))
        );
        assert_eq!(
            one("src/a.rs:3:5: error[E0308]: mismatched types\n"),
            (s("src/a.rs"), 3, 5, s("error"), s("E0308"), s("mismatched types"))
        );
        assert_eq!(one("a.ts(1,2): error TS2322: no\n"), (s("a.ts"), 1, 2, s("error"), s("2322"), s("no")));
        assert_eq!(one("a.ts:1:2 - error TS2322: no\n"), (s("a.ts"), 1, 2, s("error"), s("2322"), s("no")));
        assert_eq!(one("/w/App/P.cs(4,9): warning CS0168: unused [/w/App/App.csproj]\n").0, "App/P.cs",);
        assert_eq!(one("a.c:7:1: error: boom\n"), (s("a.c"), 7, 1, s("error"), s(""), s("boom")));
        assert_eq!(
            one("/w/a.js: line 2, col 3, Warning - Unexpected var (no-var)\n"),
            (s("a.js"), 2, 3, s("warning"), s("no-var"), s("Unexpected var"))
        );
        assert_eq!(
            one("x.py:1:8: F401 [*] `os` imported but unused\n"),
            (s("x.py"), 1, 8, s("warning"), s("F401"), s("`os` imported but unused"))
        );
        assert_eq!(one("vet: ./m.go:5:2: unreachable code\n").5, "unreachable code");
    }

    #[test]
    fn escapes_and_cut_characters_do_not_spoil_a_line() {
        let mut o = Output::new(Path::new("/w"));
        let line = "\x1b[31ma.c:1:2: error: \u{e9}t\u{e9}\x1b[0m\n".as_bytes();
        o.feed(&line[..18]);
        o.feed(&line[18..]);
        let (items, tail) = o.end();
        assert_eq!(items[0]["message"], "\u{e9}t\u{e9}");
        assert_eq!(tail, "a.c:1:2: error: \u{e9}t\u{e9}");
    }

    #[test]
    fn only_the_folder_s_files_are_kept_errors_first_and_at_most_2000() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("a.c"), "").expect("file");
        let item = |path: &str, severity: &str| json!({"path": path, "line": 1, "col": 1, "severity": severity});
        let items = vec![
            item("a.c", "warning"),
            item("gone.c", "error"),
            item("/etc/x.c", "error"),
            item("../a.c", "error"),
            item("a.c", "error"),
        ];
        let kept = kept_items(items, dir.path());
        let sev: Vec<&str> = kept.iter().filter_map(|v| v["severity"].as_str()).collect();
        assert_eq!(sev, ["error", "warning"]);
        let many = (0..2500).map(|_| item("a.c", "error")).collect();
        assert_eq!(kept_items(many, dir.path()).len(), MOST);
    }

    #[test]
    fn the_check_found_is_the_first_the_files_call_for() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        assert_eq!(detect(root), None);
        std::fs::write(root.join("requirements.txt"), "").expect("file");
        assert_eq!(detect(root).as_deref(), Some("ruff check --output-format=concise ."));
        std::fs::write(root.join("go.mod"), "").expect("file");
        assert_eq!(detect(root).as_deref(), Some("go vet ./..."));
        std::fs::write(root.join("Cargo.toml"), "").expect("file");
        assert_eq!(detect(root).as_deref(), Some("cargo check --message-format=short"));
        std::fs::write(root.join("package.json"), r#"{"scripts": {"build": "x"}}"#).expect("file");
        assert_eq!(detect(root).as_deref(), Some("cargo check --message-format=short"));
        std::fs::write(root.join("package.json"), r#"{"scripts": {"lint": "eslint ."}}"#).expect("file");
        assert_eq!(detect(root).as_deref(), Some("npm run --silent lint"));
        std::fs::write(root.join("tsconfig.json"), "{}").expect("file");
        assert_eq!(detect(root).as_deref(), Some("npx --no-install tsc --noEmit --pretty false -p ."));
        std::fs::write(root.join("App.csproj"), "").expect("file");
        assert_eq!(detect(root).as_deref(), Some("dotnet build"));
    }

    #[tokio::test]
    async fn a_run_reads_its_output_and_says_why_when_it_reads_none() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("a.c"), "").expect("file");
        // A check runs in the system's shell: sh, or cmd on Windows.
        let sh = |unix: &str, windows: &str| if cfg!(unix) { unix } else { windows }.to_string();
        let boom = sh("printf 'a.c:1:2: error: boom\\n' >&2; exit 1", ">&2 echo a.c:1:2: error: boom& exit 1");
        let ran = checked(dir.path(), boom, |_| {}).await;
        assert_eq!((ran.exit, ran.items.len(), ran.unparsed.as_str()), (Some(1), 1, ""));
        let ran = checked(dir.path(), sh("echo nothing to read; exit 3", "echo nothing to read& exit 3"), |_| {}).await;
        assert_eq!((ran.exit, ran.items.len(), ran.unparsed.as_str()), (Some(3), 0, "nothing to read"));
        let ran = checked(dir.path(), "echo fine".into(), |_| {}).await;
        assert_eq!((ran.exit, ran.unparsed.as_str()), (Some(0), ""));
        let said = said(&ran);
        assert_eq!((said["source"].as_str(), said["command"].as_str()), (Some("check"), Some("echo fine")));
        assert!(said["ran_at"].is_string());
    }
}
