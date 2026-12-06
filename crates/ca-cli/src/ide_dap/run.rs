//! Run Without Debugging (Ctrl+F5): a launch configuration run as a plain program, in a terminal of its own.
//!
//! - `run_start{name, inputs?, context?, allow?}` [T] runs the configuration `name`: its preLaunchTask first
//!   (waited for: a failure stops it), then its program, then its postDebugTask once the program ended. It is
//!   answered with `run_started{name, terminal, command, replaces}` (the terminal's id, the command as the person
//!   reads it, and the ended terminal of its last run that the new one takes the place of), then
//!   `run_ended{name, terminal, code}`; or `run_needs{name, inputs}` (the inputs to ask for, launch.json's then its
//!   tasks', sent again with `inputs: {id: answer}`), `run_untrusted{name, commands}` (the folder is not trusted:
//!   what would run, sent again with `allow: true` once the person says so) or `run_failed{name, error}` (with
//!   the `terminal` it runs in, when it runs already). `context` is the editor's `{file, line, selected}`, as for
//!   `task_run`.
//! - `run_stop{terminal}` [T] ends the program of a run (`run_stop{terminal, name}`, then its `run_ended`), or
//!   says `run_stop{terminal, error}` for a terminal that is no run's.
//!
//! How each type runs ([`plain`]), as the old Code Arena ran them: coreclr's program (a .dll through dotnet),
//! node's runtime and program, python's (and debugpy's) interpreter with the program or module, go run (go test,
//! or the built program itself, by its mode), cargo run for CodeLLDB's `cargo`, and the native program of cppdbg,
//! lldb, lldb-dap and gdb. An attach is refused: attaching needs the debugger.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use super::configs::{self, Unready};
use crate::ide_ext::{Shared, send};
use crate::ide_tasks::{self, Arg, Book, Context};

/// A configuration as a plain program: what runs, with what, where, and the variables laid over the terminal's
/// own (none: taken away).
#[derive(Clone, Debug, PartialEq)]
pub struct Plain {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, Option<String>)>,
}

impl Plain {
    /// The command, as the person reads it (and a shell would).
    pub fn line(&self) -> String {
        let q = |v: &str| ide_tasks::quoted(&Arg { value: v.to_string(), quoting: None });
        let mut s = q(&self.program);
        for a in &self.args {
            s.push(' ');
            s.push_str(&q(a));
        }
        s
    }

    /// What the terminal starts: the program itself, or `env` with the variables before it.
    pub fn command(&self) -> (PathBuf, Vec<String>) {
        if self.env.is_empty() {
            return (PathBuf::from(&self.program), self.args.clone());
        }
        // `env`'s options come before the variables it sets.
        let mut with = Vec::new();
        for (k, _) in self.env.iter().filter(|(_, v)| v.is_none()) {
            with.extend(["-u".to_string(), k.clone()]);
        }
        for (k, v) in &self.env {
            if let Some(v) = v {
                with.push(format!("{k}={v}"));
            }
        }
        with.push(self.program.clone());
        with.extend(self.args.iter().cloned());
        (PathBuf::from("env"), with)
    }
}

/// The words of a value: an array's strings (numbers and the rest as written), a string as one word.
fn strings(v: Option<&Value>) -> Vec<String> {
    let word = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        v => Some(v.to_string()),
    };
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(word).collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// The words of a command line as a shell splits them: by spaces, '…' and "…" keeping theirs.
pub fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut any, mut quote) = (Vec::new(), String::new(), false, None);
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => word.push(ch),
            None if ch == '\'' || ch == '"' => (quote, any) = (Some(ch), true),
            None if ch.is_whitespace() => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            None => word.push(ch),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

/// The variables a configuration sets: its `env` (an object; null takes one away) and cppdbg's `environment`
/// (`[{name, value}]`). The keys Code Arena reads are never passed.
fn env_of(c: &Map<String, Value>) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut set = |k: &str, v: &Value| {
        if k.is_empty() || k.contains('=') || crate::ide_vars::NEVER.contains(&k) {
            return;
        }
        let v = match v {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            v => Some(v.to_string()),
        };
        out.retain(|(name, _)| name != k);
        out.push((k.to_string(), v));
    };
    if let Some(env) = c.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            set(k, v);
        }
    }
    for e in c.get("environment").and_then(Value::as_array).into_iter().flatten() {
        if let Some(name) = e["name"].as_str() {
            set(name, if e["value"].is_null() { &Value::Null } else { &e["value"] });
        }
    }
    out
}

/// How a configuration runs without its debugger, by its type; why not, for an attach or a type not known here.
/// `root` is the folder a relative `cwd` is under.
pub fn plain(c: &Map<String, Value>, root: &Path) -> Result<Plain, String> {
    let s = |k: &str| c.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    if s("request") == Some("attach") {
        return Err("attaching needs the debugger.".into());
    }
    let mut cwd = match s("cwd") {
        Some(dir) => root.join(dir),
        None => root.to_path_buf(),
    };
    let args = strings(c.get("args"));
    let program = s("program");
    let env = env_of(c);
    // The configuration's own program: one named without a folder is the cwd's when it is there, one with a
    // folder is under the cwd; a runtime (dotnet, node, python3, go, cargo) is always the PATH's.
    let own = |named: &str, cwd: &Path| -> String {
        let p = Path::new(named);
        if p.is_absolute() {
            named.to_string()
        } else if named.contains('/') || named.contains('\\') || cwd.join(named).is_file() {
            cwd.join(named).display().to_string()
        } else {
            named.to_string()
        }
    };
    let none = |why: &str| Err(why.to_string());
    let kind = s("type").unwrap_or("");
    let (program, args) = match kind {
        "coreclr" | "clr" => match program {
            None => return none("it names no program."),
            Some(p) if p.to_ascii_lowercase().ends_with(".dll") => {
                ("dotnet".to_string(), [vec![p.to_string()], args].concat())
            }
            Some(p) => (own(p, &cwd), args),
        },
        "node" | "pwa-node" => {
            let runtime = s("runtimeExecutable").unwrap_or("node").to_string();
            let runtime_args = strings(c.get("runtimeArgs"));
            if program.is_none() && runtime_args.is_empty() {
                return none("it names no program.");
            }
            (runtime, [runtime_args, program.map(str::to_string).into_iter().collect(), args].concat())
        }
        "python" | "debugpy" => {
            let mut python = strings(c.get("python"));
            if python.is_empty() {
                python = vec![s("pythonPath").map(str::to_string).unwrap_or_else(|| python_of(root))];
            }
            let mut before: Vec<String> = python.split_off(1);
            before.extend(strings(c.get("pythonArgs")));
            match (s("module"), program) {
                (Some(m), _) => (python.remove(0), [before, vec!["-m".into(), m.into()], args].concat()),
                (None, Some(p)) => (python.remove(0), [before, vec![p.into()], args].concat()),
                (None, None) => return none("it names neither a program nor a module."),
            }
        }
        "go" => {
            let Some(program) = program else { return none("it names no program.") };
            let flags = match c.get("buildFlags") {
                Some(Value::Array(_)) => strings(c.get("buildFlags")),
                Some(Value::String(f)) => words(f),
                _ => Vec::new(),
            };
            // A package's folder: go run . from it, as Go's extension runs it there.
            let mut package = program.to_string();
            let folder = cwd.join(program);
            if folder.is_dir() {
                if s("cwd").is_none() {
                    cwd = folder.clone();
                }
                if folder == cwd || program == "." {
                    package = ".".into();
                }
            }
            match s("mode").unwrap_or("auto") {
                "exec" => (own(program, &cwd), args),
                "test" => {
                    let rest = if args.is_empty() { Vec::new() } else { [vec!["-args".to_string()], args].concat() };
                    ("go".into(), [vec!["test".to_string()], flags, vec![package], rest].concat())
                }
                "debug" | "auto" => ("go".into(), [vec!["run".to_string()], flags, vec![package], args].concat()),
                mode => return Err(format!("its mode {mode} needs the debugger.")),
            }
        }
        "lldb" if c.get("cargo").is_some_and(Value::is_object) => {
            let mut cargo = strings(c.get("cargo").and_then(|o| o.get("args")));
            if cargo.first().is_none_or(|a| a == "build") {
                cargo = [vec!["run".to_string()], cargo.into_iter().skip(1).collect()].concat();
            }
            let rest = if args.is_empty() { Vec::new() } else { [vec!["--".to_string()], args].concat() };
            ("cargo".into(), [cargo, rest].concat())
        }
        "cppdbg" | "cppvsdbg" | "lldb" | "lldb-dap" | "gdb" => match program.or(s("target")) {
            Some(p) => (own(p, &cwd), args),
            None => return none("it names no program."),
        },
        "" => return none("a configuration without a type runs only with its debugger."),
        other => return Err(format!("a {other} configuration runs only with its debugger, not here yet.")),
    };
    Ok(Plain { program, args, cwd, env })
}

/// The Python a configuration that names none runs with: the project's virtual environment's, else python3.
fn python_of(root: &Path) -> String {
    let bin = if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" };
    [".venv", "venv"]
        .iter()
        .map(|v| root.join(v).join(bin))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| if cfg!(windows) { "python".into() } else { "python3".into() })
}

// ---------------------------------------------------------------------------------------------------------------
// Runs

/// A configuration's last run in this folder.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Run {
    /// None while its preLaunchTask runs.
    terminal: Option<u64>,
    running: bool,
    /// Its exit code, once it ended with one; and whether it ended before its program began (its preLaunchTask
    /// failed).
    code: Option<i64>,
    failed: bool,
    /// When it began and ended (milliseconds since 1970).
    began_ms: u64,
    ended_ms: Option<u64>,
}

/// The folder's runs, by configuration name.
#[derive(Default)]
struct Runs(Mutex<HashMap<String, Run>>);

impl Runs {
    fn all(&self) -> std::sync::MutexGuard<'_, HashMap<String, Run>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The run of `name` started (its preLaunchTask first), unless it runs already: then its terminal (none
    /// while it is starting). `Ok` gives the ended terminal of its last run.
    fn claim(&self, name: &str) -> Result<Option<u64>, Option<u64>> {
        let mut all = self.all();
        match all.get(name).copied() {
            Some(r) if r.running => Err(r.terminal),
            was => {
                all.insert(
                    name.to_string(),
                    Run { running: true, began_ms: crate::ide_jobs::now_ms(), ..Run::default() },
                );
                Ok(was.and_then(|r| r.terminal))
            }
        }
    }

    fn set(&self, name: &str, run: Run) {
        self.all().insert(name.to_string(), run);
    }

    /// The run of `name` as it stands (as a new one when there is none).
    fn get(&self, name: &str) -> Run {
        self.all().get(name).copied().unwrap_or_default()
    }

    /// The run whose program runs in `terminal`.
    fn of_terminal(&self, terminal: u64) -> Option<String> {
        self.all().iter().find(|(_, r)| r.running && r.terminal == Some(terminal)).map(|(n, _)| n.clone())
    }
}

fn runs(sh: &Shared) -> std::sync::Arc<Runs> {
    sh.side.kept.of::<Runs>()
}

/// The folder's configurations' last runs, as jobs (`debug:run:NAME`).
pub fn jobs(sh: &Shared) -> Vec<ca_core::job::Job> {
    let all = runs(sh).all().clone();
    let folder = sh.workspace.root().display().to_string();
    all.into_iter().map(|(name, r)| job_of(&name, &r, &folder)).collect()
}

fn job_of(name: &str, r: &Run, folder: &str) -> ca_core::job::Job {
    use ca_core::job::{Job, Kind, State};
    let (state, result) = match r.code {
        _ if r.running => (State::Running, None),
        _ if r.failed => (State::Failed, Some("its preLaunchTask failed".to_string())),
        Some(0) => (State::Completed, None),
        Some(c) => (State::Failed, Some(format!("exit code {c}"))),
        // Its terminal closed: Stop, or the tab closed.
        None => (State::Stopped, None),
    };
    let mut j = Job::new(Kind::Debug, &format!("run:{name}"), name, state);
    j.scope.folder = folder.to_string();
    j.started_ms = Some(r.began_ms);
    (j.ended_ms, j.result) = (r.ended_ms, result);
    j
}

/// The terminal a configuration's run runs in, or ran in last.
pub fn terminal_of(sh: &Shared, name: &str) -> Option<u64> {
    runs(sh).all().get(name).and_then(|r| r.terminal)
}

/// Every run's program ended: the folder's trust was taken back, or the IDE ends.
pub fn stop_all(sh: &Shared) {
    let terminals: Vec<u64> = runs(sh).all().values().filter(|r| r.running).filter_map(|r| r.terminal).collect();
    for terminal in terminals {
        stop(sh, &json!({"terminal": terminal}));
    }
}

/// `run_stop{terminal}`: the run's terminal closed (its program ends), the tab left with what it showed.
pub fn stop(sh: &Shared, m: &Value) {
    let terminal = m["terminal"].as_u64().unwrap_or(0);
    let Some(name) = runs(sh).of_terminal(terminal) else {
        let error = "There is no such run's terminal.";
        send(&sh.out, json!({"type": "run_stop", "terminal": m["terminal"], "error": error}));
        return;
    };
    sh.side.handle(&json!({"type": "term_close", "id": terminal}));
    send(&sh.out, json!({"type": "run_stop", "terminal": terminal, "name": name}));
}

/// What a start needs, read off the loop.
enum Ready {
    /// Ready to run: the program, the tasks around it, what their variables read.
    Go { plain: Plain, book: Book, cx: Box<Context>, before: Option<String>, after: Option<String> },
    /// A message to send back instead (needs, untrusted, failed).
    Answer(Value),
}

/// Whether `name` can start now, and what it starts.
fn ready(sh: &Shared, name: &str, m: &Value) -> Ready {
    let (data, root) = (&sh.paths.data, sh.workspace.root());
    let failed = |error: String| Ready::Answer(json!({"type": "run_failed", "name": name, "error": error}));
    let build = ide_tasks::build_of(data, root);
    let launch = configs::load(root, &build);
    let Some(config) = launch.find(name) else {
        if launch.compounds.iter().any(|c| c.name == name) {
            return failed(format!("'{name}' is a compound: each of its configurations is run."));
        }
        return failed(format!("There is no configuration '{name}'."));
    };
    let cannot = |e: String| format!("'{name}' cannot run without debugging: {e}");
    // Refused as written, before anything is asked or run.
    let raw = match plain(&config.configuration, root) {
        Ok(p) => p,
        Err(e) => return failed(cannot(e)),
    };
    let book = ide_tasks::load(root, &build);
    let task = |key: &str| config.configuration.get(key).and_then(Value::as_str).filter(|t| !t.is_empty());
    let (before, after) = (task("preLaunchTask"), task("postDebugTask"));
    let mut chains: Vec<Vec<String>> = Vec::new();
    for label in [before, after].into_iter().flatten() {
        if book.find(label).is_none() {
            return failed(format!("Could not find the task '{label}'."));
        }
        match ide_tasks::order(&book.tasks, label) {
            Ok(chain) => chains.push(chain),
            Err(e) => return failed(e),
        }
    }
    if !crate::ide_trust::trusted(data, root) && m["allow"] != true {
        let lines = |chain: &Vec<String>| -> Vec<String> {
            chain.iter().filter_map(|l| book.find(l)).map(ide_tasks::line).collect()
        };
        let mut commands: Vec<String> = Vec::new();
        if before.is_some() {
            commands.extend(lines(&chains[0]));
        }
        commands.push(raw.line());
        if after.is_some() {
            commands.extend(lines(chains.last().expect("the postDebugTask's")));
        }
        return Ready::Answer(json!({"type": "run_untrusted", "name": name, "commands": commands}));
    }
    let given = m["inputs"].as_object().cloned().unwrap_or_default();
    let cx = Context::of(sh, build, given.clone(), &m["context"]);
    let resolved = match cx.expand(|vars| configs::resolve(&launch, name, vars)) {
        Ok(c) => c,
        Err(Unready::Needs(mut inputs)) => {
            for i in &mut inputs {
                if i["type"] == "pickProcess" {
                    i["options"] = json!(super::pick_options(&super::processes()));
                }
            }
            return Ready::Answer(json!({"type": "run_needs", "name": name, "inputs": inputs}));
        }
        Err(Unready::Error(e)) => return failed(e),
    };
    let all: Vec<String> = chains.concat();
    match ide_tasks::needs(&book, &all, &given) {
        Ok(n) if !n.is_empty() => {
            return Ready::Answer(json!({"type": "run_needs", "name": name, "inputs": n}));
        }
        Ok(_) => {}
        Err(e) => return failed(e),
    }
    let plain = match plain(&resolved, root) {
        Ok(p) => p,
        Err(e) => return failed(cannot(e)),
    };
    if !plain.cwd.is_dir() {
        return failed(cannot(format!("its cwd {} is not a folder.", plain.cwd.display())));
    }
    let own = |t: Option<&str>| t.map(str::to_string);
    Ready::Go { plain, book, cx: Box::new(cx), before: own(before), after: own(after) }
}

/// `run_start`: whether the configuration can run, its preLaunchTask, its program, then its postDebugTask.
pub async fn start(sh: Shared, m: Value) {
    let name = m["name"].as_str().unwrap_or("").to_string();
    if name.is_empty() {
        send(&sh.out, json!({"type": "run_failed", "name": name, "error": "No configuration was named."}));
        return;
    }
    let got = {
        let (sh, name, m) = (sh.clone(), name.clone(), m.clone());
        tokio::task::spawn_blocking(move || ready(&sh, &name, &m)).await
    };
    let Ok(got) = got else { return };
    let (plain, book, cx, before, after) = match got {
        Ready::Answer(v) => return send(&sh.out, v),
        Ready::Go { plain, book, cx, before, after } => (plain, book, *cx, before, after),
    };
    let r = runs(&sh);
    let replaces = match r.claim(&name) {
        Ok(was) => was,
        Err(terminal) => {
            let error = format!("'{name}' is already running.");
            send(&sh.out, json!({"type": "run_failed", "name": name, "error": error, "terminal": terminal}));
            return;
        }
    };
    if let Some(label) = &before
        && let Err(e) = ide_tasks::run_for(&sh, book.clone(), cx.clone(), label).await
    {
        let ended_ms = Some(crate::ide_jobs::now_ms());
        r.set(&name, Run { terminal: replaces, running: false, failed: true, ended_ms, ..r.get(&name) });
        send(&sh.out, json!({"type": "run_failed", "name": name, "error": e}));
        return;
    }
    let mut rx = sh.out.subscribe();
    let (program, args) = plain.command();
    let terminal = sh.side.term_start(&name, "run", &program, &args, &plain.cwd);
    r.set(&name, Run { terminal: Some(terminal), ..r.get(&name) });
    let started = json!({"type": "run_started", "name": name, "terminal": terminal, "command": plain.line(),
        "replaces": replaces});
    send(&sh.out, started);
    let code = ide_tasks::ended(&sh, &mut rx, terminal).await;
    let ended_ms = Some(crate::ide_jobs::now_ms());
    r.set(&name, Run { terminal: Some(terminal), running: false, code, ended_ms, ..r.get(&name) });
    send(&sh.out, json!({"type": "run_ended", "name": name, "terminal": terminal, "code": code}));
    if let Some(label) = after {
        // Nobody waits on it: its own terminal says how it went.
        let _ = ide_tasks::run_for(&sh, book, cx, &label).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: Value, root: &Path) -> Result<Plain, String> {
        plain(c.as_object().expect("an object"), root)
    }

    fn line(c: Value) -> String {
        run(c, Path::new("/w")).map(|p| p.line()).unwrap_or_else(|e| format!("refused: {e}"))
    }

    #[test]
    fn an_attach_and_an_unknown_type_are_refused_with_the_reason() {
        assert_eq!(line(json!({"type": "python", "request": "attach"})), "refused: attaching needs the debugger.");
        assert_eq!(
            line(json!({"type": "php", "request": "launch"})),
            "refused: a php configuration runs only with its debugger, not here yet."
        );
        assert_eq!(line(json!({"type": "node", "request": "launch"})), "refused: it names no program.");
        let remote = json!({"type": "go", "program": ".", "mode": "remote"});
        assert_eq!(line(remote), "refused: its mode remote needs the debugger.");
    }

    #[test]
    fn each_type_runs_as_its_own_command_line() {
        assert_eq!(line(json!({"type": "coreclr", "program": "/w/bin/a.dll", "args": ["x"]})), "dotnet /w/bin/a.dll x");
        assert_eq!(line(json!({"type": "coreclr", "program": "/w/bin/a"})), "/w/bin/a");
        assert_eq!(
            line(json!({"type": "node", "program": "/w/main.js", "runtimeArgs": ["--inspect=0"], "args": ["a b"]})),
            "node --inspect=0 /w/main.js 'a b'"
        );
        let npm = json!({"type": "pwa-node", "runtimeExecutable": "npm", "runtimeArgs": ["run", "dev"]});
        assert_eq!(line(npm), "npm run dev");
        let python = if cfg!(windows) { "python" } else { "python3" };
        assert_eq!(line(json!({"type": "debugpy", "module": "app", "args": ["-v"]})), format!("{python} -m app -v"));
        assert_eq!(
            line(json!({"type": "python", "program": "/w/a.py", "python": ["/usr/bin/python3", "-X", "dev"],
                "pythonArgs": ["-O"]})),
            "/usr/bin/python3 -X dev -O /w/a.py"
        );
        let tags = json!({"type": "go", "program": "/w/cmd/x", "buildFlags": "-tags 'a b'"});
        assert_eq!(line(tags), "go run -tags 'a b' /w/cmd/x");
        let test = json!({"type": "go", "program": "/w/x", "mode": "test", "args": ["-v"]});
        assert_eq!(line(test), "go test /w/x -args -v");
        assert_eq!(line(json!({"type": "go", "program": "/w/bin/x", "mode": "exec"})), "/w/bin/x");
        assert_eq!(
            line(json!({"type": "lldb", "cargo": {"args": ["build", "--bin=x"]}, "args": ["y"]})),
            "cargo run --bin=x -- y"
        );
        assert_eq!(line(json!({"type": "lldb", "cargo": {}})), "cargo run");
        // A program with a folder is under the cwd, joined as the system joins paths (quoted where that puts a
        // backslash in it, as any argument with one is).
        let under = Path::new("/w").join("build/app").display().to_string();
        let under = ide_tasks::quoted(&Arg { value: under, quoting: None });
        assert_eq!(line(json!({"type": "cppdbg", "program": "build/app"})), under);
        assert_eq!(line(json!({"type": "gdb", "target": "/w/a.out"})), "/w/a.out");
    }

    #[test]
    fn the_cwd_and_a_program_without_a_folder_are_read_from_the_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("sub")).expect("sub");
        std::fs::write(root.join("sub/tool"), "").expect("tool");
        let p = run(json!({"type": "cppdbg", "program": "tool", "cwd": "sub"}), root).expect("runs");
        assert_eq!((p.program, p.cwd), (root.join("sub").join("tool").display().to_string(), root.join("sub")));
        // One not in the cwd is the PATH's.
        assert_eq!(run(json!({"type": "cppdbg", "program": "ls"}), root).expect("runs").program, "ls");
        // A Go package's folder runs from there, as go run .
        let go = run(json!({"type": "go", "program": "sub"}), root).expect("runs");
        assert_eq!((go.line(), go.cwd), ("go run .".to_string(), root.join("sub")));
        // The project's virtual environment's Python, when there is one.
        let bin = if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" };
        std::fs::create_dir_all(root.join(".venv").join(bin).parent().expect("bin")).expect("venv");
        std::fs::write(root.join(".venv").join(bin), "").expect("python");
        let py = run(json!({"type": "python", "program": "a.py"}), root).expect("runs");
        assert_eq!(py.program, root.join(".venv").join(bin).display().to_string());
    }

    #[test]
    fn its_variables_are_set_over_the_terminals_and_the_keys_never_pass() {
        let c = json!({"type": "cppdbg", "program": "/bin/app", "args": ["a"],
            "env": {"A": "1", "GONE": null, "N": 2, "ARENA_API_KEY": "fake"},
            "environment": [{"name": "B", "value": "x y"}, {"name": "OPENAI_API_KEY", "value": "fake"}]});
        let p = run(c, Path::new("/w")).expect("runs");
        assert_eq!(
            p.env,
            vec![
                ("A".to_string(), Some("1".to_string())),
                ("GONE".into(), None),
                ("N".into(), Some("2".into())),
                ("B".into(), Some("x y".into()))
            ]
        );
        let (program, args) = p.command();
        assert_eq!(program, PathBuf::from("env"));
        assert_eq!(args, ["-u", "GONE", "A=1", "N=2", "B=x y", "/bin/app", "a"]);
        // The line the person reads is the program's own.
        assert_eq!(p.line(), "/bin/app a");
        let bare = run(json!({"type": "gdb", "program": "/bin/app"}), Path::new("/w")).expect("runs");
        assert_eq!(bare.command(), (PathBuf::from("/bin/app"), Vec::new()));
    }

    #[test]
    fn a_command_line_is_split_as_a_shell_splits_it() {
        assert_eq!(words(r#" -tags 'a b' -x="c d"  '' e"#), ["-tags", "a b", "-x=c d", "", "e"]);
    }

    #[test]
    fn a_runs_job_says_how_it_ended() {
        use ca_core::job::State;
        let at = |r: Run| {
            let j = job_of("app", &r, "/w");
            (j.state, j.result)
        };
        assert_eq!(job_of("app", &Run::default(), "/w").id, "debug:run:app");
        assert_eq!(at(Run { running: true, ..Run::default() }), (State::Running, None));
        assert_eq!(at(Run { code: Some(0), ..Run::default() }), (State::Completed, None));
        assert_eq!(at(Run { code: Some(3), ..Run::default() }), (State::Failed, Some("exit code 3".into())));
        assert_eq!(
            at(Run { failed: true, ..Run::default() }),
            (State::Failed, Some("its preLaunchTask failed".into()))
        );
        assert_eq!(at(Run { terminal: Some(7), ..Run::default() }), (State::Stopped, None), "its terminal was closed");
    }

    #[test]
    fn a_run_is_claimed_once_until_it_ends() {
        let r = Runs::default();
        assert_eq!(r.claim("app"), Ok(None));
        assert_eq!(r.claim("app"), Err(None), "starting: its preLaunchTask runs");
        r.set("app", Run { terminal: Some(7), running: true, ..Run::default() });
        assert_eq!(r.claim("app"), Err(Some(7)));
        assert_eq!(r.of_terminal(7).as_deref(), Some("app"));
        r.set("app", Run { terminal: Some(7), running: false, ..Run::default() });
        assert_eq!(r.of_terminal(7), None);
        assert_eq!(r.claim("app"), Ok(Some(7)), "the ended terminal it takes the place of");
    }
}
