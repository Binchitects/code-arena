//! The debugger behind `debug_test` (`ca_agent::debugger`): one test or program started under debugpy or gdb, with no
//! window, moved and looked at by the helper's one tool.
//!
//! The adapters and their sessions are those of the window's debugger (`ide_dap`). The command is one program with its
//! arguments, never a shell's line: `python …`, `pytest …`, or a built program. It starts in a trusted folder only. The
//! adapter, and with it the program, runs in the sandbox of the agent's commands. It ends with the call: after [`STOPS`] stops, [`RUNS`] of running, or
//! [`WHOLE`] in all; and with everything it started, on every way out ([`kill_all`] at the end of the process).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use ca_agent::debugger::{Ask, DebugTest, Debugger, Debugging, LEAST_WINDOW, Move};
use ca_agent::task::Crew;
use ca_settings::{Settings, schema};
use ca_tools::{Context, Tool};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;
use tokio::time::Instant;

use crate::app::App;
use crate::ide_dap::adapters::{self, Versions};
use crate::ide_dap::session::{self, Launch, Session, Sessions};
use crate::ide_dap::{debuggee_env, passed_env, run};

/// The most stops of one call.
const STOPS: usize = 40;
/// How long the program may run between two stops, and in one call.
const RUN: Duration = Duration::from_secs(30);
const RUNS: Duration = Duration::from_secs(120);
/// How long a call holds the program at all, the helper's thinking and all.
const WHOLE: Duration = Duration::from_secs(900);
/// How long the debugger may take over an answer.
const ANSWER: Duration = Duration::from_secs(10);
/// The most characters of a value, and of the program's last output.
const VALUE: usize = 200;
const OUTPUT: usize = 400;

/// The session that sees its own messages: every request carries it.
const CLIENT: &str = "agent";

/// Every program under the debugger, for the end of the process.
static ALL: Mutex<Vec<Weak<Program>>> = Mutex::new(Vec::new());

/// The ends under way: a call that is over does not wait for its program's, the end of the process does.
static ENDING: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Every program ended when this returns (some five seconds at most).
pub fn kill_all() {
    let all: Vec<_> = ALL.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    let ends: Vec<_> =
        all.into_iter().filter_map(|w| w.upgrade()).map(|p| std::thread::spawn(move || p.end_now())).collect();
    let under_way = std::mem::take(&mut *ENDING.lock().unwrap_or_else(|e| e.into_inner()));
    ends.into_iter().chain(under_way).for_each(|t| drop(t.join()));
}

/// [`end_all`] beside the caller, waited for by [`kill_all`].
fn end_beside(p: &Program) {
    let (sessions, id, pid) = (p.sessions.clone(), p.session.id.clone(), p.session.pid());
    let below = p.below.clone();
    let mut ending = ENDING.lock().unwrap_or_else(|e| e.into_inner());
    ending.retain(|t| !t.is_finished());
    ending.push(std::thread::spawn(move || end_all(&sessions, &id, pid, &below)));
}

/// The tool, where the setting asks for it and the window has room for its helper.
pub fn offered(app: &App, crew: &Arc<Mutex<Option<Crew>>>, window: u64) -> Option<Arc<dyn Tool>> {
    (app.settings.bool(&schema::DEBUGGER) && window >= LEAST_WINDOW).then(|| {
        let debugger = Arc::new(Here {
            settings: app.settings.clone(),
            data: app.paths.data.clone(),
            sessions: Arc::default(),
            versions: Arc::default(),
            run: RUN,
        });
        Arc::new(DebugTest { debugger, crew: crew.clone() }) as Arc<dyn Tool>
    })
}

/// The debug adapters it could use here, for `code-arena doctor`.
pub fn found(app: &App, root: &Path) -> String {
    let look = |id: &str| find(&app.settings, &app.paths.data, root, id, &Versions::default()).ok();
    let one = |f: adapters::Found| format!("{}{}", f.id, f.version.map(|v| format!(" {v}")).unwrap_or_default());
    let here: Vec<String> = ["debugpy", "gdb"].into_iter().filter_map(look).map(one).collect();
    let on = match (app.settings.bool(&schema::DEBUGGER), crate::ide_trust::trusted(&app.paths.data, root)) {
        (false, _) => " (tools.debugger is off)",
        (_, false) => " (none starts here: the folder is not trusted)",
        _ => "",
    };
    format!("debuggers {}{on}", if here.is_empty() { "none installed".into() } else { here.join(", ") })
}

/// An adapter for the folder; one the setting names by a port runs outside the sandbox, and is not used.
fn find(s: &Settings, data: &Path, root: &Path, id: &str, v: &Versions) -> Result<adapters::Found, String> {
    let (env, home) = (passed_env(), dirs::home_dir());
    let trusted = crate::ide_trust::trusted(data, root);
    let look = adapters::Look { root, data, home: home.as_deref(), env: &env, trusted };
    let own = s.ide("debugAdapters", None);
    let found = adapters::find(id, own.get(id).filter(|v| !v.is_null()), &look, v)
        .map_err(|e| format!("{e} {}", adapters::install(id, data)))?;
    match found.port {
        Some(_) => Err(format!("{id} is set to a port of its own, where no sandbox holds it")),
        None => Ok(found),
    }
}

struct Here {
    settings: Settings,
    data: PathBuf,
    sessions: Arc<Sessions>,
    versions: Arc<Versions>,
    run: Duration,
}

/// A path as a debugger is told it and says it: Windows' own long form, which a resolved one has, is another file to it,
/// and no stop set there would be reached.
fn told(path: &Path) -> PathBuf {
    PathBuf::from(crate::ide_files::plain(&path.to_string_lossy()))
}

/// The adapter a command is debugged with and its launch: one program, no shell.
fn launch_of(command: &str, cwd: &Path) -> Result<(&'static str, Map<String, Value>), String> {
    let cwd = &told(cwd);
    if command.contains(['|', '&', ';', '<', '>', '`', '\n']) || command.contains("$(") {
        return Err("test_command is one program with its arguments: no pipes, no redirections, no shell".into());
    }
    let words = run::words(command);
    let Some((first, rest)) = words.split_first() else { return Err("test_command is empty".into()) };
    let name = Path::new(first).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let python = |module: Option<&str>, program: Option<&str>, args: &[String], with: Option<&str>| {
        let mut c = json!({"request": "launch", "type": "debugpy", "console": "internalConsole", "subProcess": false,
            "justMyCode": true, "redirectOutput": true, "cwd": cwd.display().to_string(), "args": args});
        if let Some(m) = module {
            c["module"] = json!(m);
        }
        if let Some(p) = program {
            c["program"] = json!(cwd.join(p).display().to_string());
        }
        if let Some(p) = with {
            c["python"] = json!([p]);
        }
        ("debugpy", c.as_object().cloned().unwrap_or_default())
    };
    let bare = !first.contains(['/', '\\']);
    if matches!(name, "pytest" | "py.test") && bare {
        return Ok(python(Some("pytest"), None, rest, None));
    }
    if name == "py" || name.strip_prefix("python").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        // One named by its path is the one that runs; a bare name is the adapter's, the project's own first.
        let with = (!bare).then(|| cwd.join(first).display().to_string());
        return match rest {
            [m, module, args @ ..] if m == "-m" => Ok(python(Some(module), None, args, with.as_deref())),
            [program, args @ ..] if !program.starts_with('-') => Ok(python(None, Some(program), args, with.as_deref())),
            _ => Err("python is given a file, or -m and a module".into()),
        };
    }
    let program = cwd.join(first);
    if bare && !program.is_file() {
        return Err(format!(
            "{first} is not debugged here: give python with a file or -m, pytest, or the path of a built program (a test's own binary, not the tool that builds it)"
        ));
    }
    if !program.is_file() {
        return Err(format!("{first} is not there"));
    }
    let c = json!({"request": "launch", "type": "gdb", "program": program.display().to_string(), "args": rest,
        "cwd": cwd.display().to_string()});
    Ok(("gdb", c.as_object().cloned().unwrap_or_default()))
}

#[async_trait::async_trait]
impl Debugger for Here {
    async fn start(&self, ask: &Ask, ctx: &Context) -> Result<(Arc<dyn Debugging>, String), String> {
        if !crate::ide_trust::trusted(&self.data, ctx.workspace.root()) {
            return Err("the folder is not trusted, and the debugger runs its code: the person can trust it with /trust in the chat, `code-arena trust` or in the window. Use run_shell instead".into());
        }
        let (id, configuration) = launch_of(&ask.command, ctx.workspace.cwd())?;
        let started = self.started(id, &configuration, ask, ctx).await;
        // Where its sandbox could not be made for a socket that went just then, nothing of it ran.
        let started =
            if matches!(started, Err((_, true))) { self.started(id, &configuration, ask, ctx).await } else { started };
        started.map(|(program, seen)| (program as Arc<dyn Debugging>, seen)).map_err(|(why, _)| why)
    }
}

impl Here {
    /// The adapter started, and the program run in it to its first stop. `Err` says why not, and whether the adapter never
    /// ran ([`never_ran`](ca_tools::sandbox::never_ran)).
    async fn started(
        &self,
        id: &'static str,
        configuration: &Map<String, Value>,
        ask: &Ask,
        ctx: &Context,
    ) -> Result<(Arc<Program>, String), (String, bool)> {
        let ran = |why: String| (why, false);
        let (settings, data, versions) = (self.settings.clone(), self.data.clone(), self.versions.clone());
        let (root, c) = (ctx.workspace.root().to_path_buf(), ctx.clone());
        let opened = tokio::task::spawn_blocking(move || {
            let mut found = find(&settings, &data, &root, id, &versions)?;
            let (program, args) = c.command(&found.program.display().to_string(), &found.args);
            found.program = PathBuf::from(program);
            found.args = args;
            let conn = session::open(&found, c.workspace.cwd(), &debuggee_env()).map_err(|e| e.to_string())?;
            Ok::<_, String>((conn, found.args))
        });
        let (conn, args) = opened.await.map_err(|_| ran("it could not be started".into()))?.map_err(ran)?;
        let launch = Launch {
            name: "debug_test".into(),
            adapter: id.into(),
            kind: id.into(),
            configuration: configuration.clone(),
            client: Some(CLIENT.into()),
            root: ctx.workspace.cwd().to_path_buf(),
            ..Launch::default()
        };
        let (out, rx) = broadcast::channel(4096);
        let session = self.sessions.begin(launch, conn, None, out).map_err(ran)?;
        let program = Program::new(session, rx, self.sessions.clone(), ask, ctx, self.run);
        match program.begin(id, configuration.clone(), ask).await {
            Ok(seen) => Ok((program, seen)),
            Err(why) => {
                let words = program.session.last_words().unwrap_or_default();
                program.end();
                let hint = if why.to_lowercase().contains("ptrace") && ctx.sandbox.is_some() {
                    " The sandbox its commands run in does not let one program trace another here."
                } else {
                    ""
                };
                Err((format!("{why}{hint}"), ca_tools::sandbox::never_ran(&args, Some(1), &words)))
            }
        }
    }
}

/// What is known of the program.
struct State {
    rx: broadcast::Receiver<String>,
    seq: i64,
    initialized: bool,
    /// Where it is stopped: the event's body.
    stopped: Option<Value>,
    ended: bool,
    exit_code: Option<i64>,
    output: String,
    stops: usize,
    ran: Duration,
    /// Responses that came while another was waited for.
    answers: BTreeMap<i64, Value>,
}

/// A program under the debugger.
struct Program {
    session: Arc<Session>,
    sessions: Arc<Sessions>,
    state: tokio::sync::Mutex<State>,
    show: Vec<String>,
    root: PathBuf,
    run: Duration,
    /// What ran under the debugger when it was last seen.
    below: Arc<Mutex<Vec<Proc>>>,
}

impl Drop for Program {
    fn drop(&mut self) {
        end_beside(self);
    }
}

/// The session stopped, and whatever of the program's outlived it: what runs under the debugger now, and what was seen
/// there before (a debugger that died leaves it to nobody).
fn end_all(sessions: &Sessions, id: &str, pid: Option<u32>, seen: &Mutex<Vec<Proc>>) {
    let mut left = std::mem::take(&mut *seen.lock().unwrap_or_else(|e| e.into_inner()));
    left.extend(pid.map(below).unwrap_or_default());
    sessions.stop(id);
    if left.is_empty() {
        return;
    }
    // Still the same one: a number is given again.
    let now = processes();
    left.iter().filter(|p| now.iter().any(|n| n.pid == p.pid && n.began == p.began)).for_each(|p| kill(p.pid));
}

/// A process, with when it began as the system says it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Proc {
    pid: u32,
    parent: u32,
    began: String,
}

/// The processes of this computer: of /proc where it is, else as `ps` says them (Unix).
fn processes() -> Vec<Proc> {
    if !cfg!(unix) {
        return vec![];
    }
    let of_stat = |e: std::fs::DirEntry| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        // Its name, in brackets, may hold spaces and brackets.
        let after: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        Some(Proc { pid, parent: after.get(1)?.parse().ok()?, began: after.get(19)?.to_string() })
    };
    if cfg!(target_os = "linux") {
        return std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(of_stat).collect();
    }
    let out = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid=,lstart="]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let of_line = |l: &str| {
        let mut w = l.split_whitespace();
        let (pid, parent) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
        Some(Proc { pid, parent, began: w.collect::<Vec<_>>().join(" ") })
    };
    text.lines().filter_map(of_line).collect()
}

/// Every process under one.
fn below(pid: u32) -> Vec<Proc> {
    let all = processes();
    let (mut parents, mut found, mut at) = (vec![pid], Vec::new(), 0);
    while at < parents.len() && found.len() < 10_000 {
        for p in
            all.iter().filter(|p| p.parent == parents[at] && !parents.contains(&p.pid)).cloned().collect::<Vec<_>>()
        {
            parents.push(p.pid);
            found.push(p);
        }
        at += 1;
    }
    found
}

fn kill(pid: u32) {
    #[cfg(unix)]
    let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL);
    #[cfg(not(unix))]
    let _ = pid;
}

fn cut(text: &str, most: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= most { one } else { one.chars().take(most).collect::<String>() + "…" }
}

impl Program {
    fn new(
        session: Arc<Session>,
        rx: broadcast::Receiver<String>,
        sessions: Arc<Sessions>,
        ask: &Ask,
        ctx: &Context,
        run: Duration,
    ) -> Arc<Program> {
        let p = Arc::new(Program {
            session,
            sessions,
            state: tokio::sync::Mutex::new(State {
                rx,
                seq: 0,
                initialized: false,
                stopped: None,
                ended: false,
                exit_code: None,
                output: String::new(),
                stops: 0,
                ran: Duration::ZERO,
                answers: BTreeMap::new(),
            }),
            show: ask.show.clone(),
            root: ctx.workspace.root().to_path_buf(),
            run,
            below: Arc::default(),
        });
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&p));
        drop(all);
        let me = Arc::downgrade(&p);
        tokio::spawn(async move {
            tokio::time::sleep(WHOLE).await;
            if let Some(p) = me.upgrade() {
                p.end();
            }
        });
        p
    }

    fn end_now(&self) {
        end_all(&self.sessions, &self.session.id, self.session.pid(), &self.below);
    }

    fn send(&self, st: &mut State, command: &str, arguments: Value) -> i64 {
        st.seq += 1;
        let m = json!({"seq": st.seq, "type": "request", "command": command, "arguments": arguments});
        self.session.window_said(Some(CLIENT), m);
        st.seq
    }

    /// Takes in what the debugger says until `done`, or the time is up (false).
    async fn until(&self, st: &mut State, until: Instant, done: impl Fn(&State) -> bool) -> bool {
        while !done(st) {
            let text = match tokio::time::timeout_at(until, st.rx.recv()).await {
                Ok(Ok(t)) => t,
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(_)) => {
                    st.ended = true;
                    return done(st);
                }
                Err(_) => return false,
            };
            let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
            if v["type"] == "debug_state" && v["state"] == "ended" {
                st.ended = true;
                st.stopped = None;
                if let Some(e) = v["error"].as_str() {
                    st.output.push_str(e);
                }
                continue;
            }
            let m = &v["msg"];
            if m["type"] == "response" {
                if let Some(n) = m["request_seq"].as_i64() {
                    st.answers.insert(n, m.clone());
                }
                continue;
            }
            match m["event"].as_str() {
                Some("initialized") => st.initialized = true,
                Some("stopped") => st.stopped = Some(m["body"].clone()),
                Some("continued") => st.stopped = None,
                Some("exited") => st.exit_code = m["body"]["exitCode"].as_i64(),
                Some("terminated") => {
                    st.ended = true;
                    st.stopped = None;
                }
                Some("output") if m["body"]["category"] != "telemetry" => {
                    st.output.push_str(m["body"]["output"].as_str().unwrap_or(""));
                    if st.output.len() > 64 * 1024 {
                        let from = st.output.len() - 8 * 1024;
                        let from = (from..st.output.len()).find(|i| st.output.is_char_boundary(*i)).unwrap_or(0);
                        st.output.drain(..from);
                    }
                }
                _ => {}
            }
        }
        true
    }

    async fn ask(&self, st: &mut State, command: &str, arguments: Value) -> Result<Value, String> {
        let n = self.send(st, command, arguments);
        self.answer(st, n, command, Instant::now() + ANSWER).await
    }

    async fn answer(&self, st: &mut State, n: i64, command: &str, until: Instant) -> Result<Value, String> {
        if !self.until(st, until, |st| st.answers.contains_key(&n) || st.ended).await {
            return Err(format!("the debugger did not answer {command} in time"));
        }
        let Some(mut m) = st.answers.remove(&n) else { return Err(ended(st)) };
        if m["success"] == true {
            return Ok(m["body"].take());
        }
        let said = m["body"]["error"]["format"].as_str().or(m["message"].as_str()).unwrap_or("it was refused");
        Err(cut(said, 500))
    }

    /// The debugger's handshake, and the program run to its first stop.
    async fn begin(&self, adapter: &str, configuration: Map<String, Value>, ask: &Ask) -> Result<String, String> {
        let st = &mut *self.state.lock().await;
        let hello =
            json!({"clientID": "code-arena", "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path"});
        self.ask(st, "initialize", hello).await?;
        let launched = self.send(st, "launch", Value::Object(configuration));
        let ready = |st: &State| st.initialized || st.ended || st.answers.contains_key(&launched);
        if !self.until(st, Instant::now() + self.run, ready).await {
            return Err("the debugger did not get the program ready in time".into());
        }
        if !st.initialized {
            self.answer(st, launched, "launch", Instant::now() + ANSWER).await?;
            if !self.until(st, Instant::now() + ANSWER, |st| st.initialized || st.ended).await || st.ended {
                return Err(ended(st));
            }
        }
        let mut notes = Vec::new();
        let mut files: BTreeMap<&PathBuf, Vec<usize>> = BTreeMap::new();
        for (f, l) in &ask.stop_at {
            files.entry(f).or_default().push(*l);
        }
        for (file, lines) in files {
            let points: Vec<Value> = lines.iter().map(|l| json!({"line": l})).collect();
            let source = json!({"path": told(file).display().to_string()});
            let set = self.ask(st, "setBreakpoints", json!({"source": source, "breakpoints": points})).await?;
            for (l, b) in lines.iter().zip(set["breakpoints"].as_array().into_iter().flatten()) {
                if b["verified"] != true {
                    let why = b["message"].as_str().map(|m| format!(" ({})", cut(m, 120))).unwrap_or_default();
                    notes.push(format!("{}:{l} is no line it is sure to stop at{why}", self.shown(file)));
                }
            }
        }
        if adapter == "debugpy" {
            let _ = self.ask(st, "setExceptionBreakpoints", json!({"filters": ["uncaught", "userUnhandled"]})).await;
        }
        self.ask(st, "configurationDone", json!({})).await?;
        let refused = |st: &State| st.answers.get(&launched).is_some_and(|m| m["success"] != true);
        let began = Instant::now();
        let stopped = self.until(st, began + self.run, |st| st.stopped.is_some() || st.ended || refused(st)).await;
        st.ran += began.elapsed();
        if refused(st) {
            self.answer(st, launched, "launch", Instant::now() + ANSWER).await?;
        }
        let mut seen = if stopped { self.seen(st).await } else { self.halted(st).await };
        for n in notes {
            seen.push_str(&format!("\n({n})"));
        }
        Ok(seen)
    }

    fn shown(&self, file: &Path) -> String {
        ca_workspace::name_below(&self.root, file).unwrap_or_else(|| file.display().to_string())
    }

    /// The program ran too long: held where it is, or ended.
    async fn halted(&self, st: &mut State) -> String {
        let threads = self.ask(st, "threads", json!({})).await.unwrap_or_default();
        let thread = threads["threads"][0]["id"].as_i64().unwrap_or(1);
        let _ = self.ask(st, "pause", json!({"threadId": thread})).await;
        self.until(st, Instant::now() + Duration::from_secs(3), |st| st.stopped.is_some() || st.ended).await;
        if st.stopped.is_none() && !st.ended {
            self.end();
            st.ended = true;
            return format!("It ran {} s without stopping and could not be held: it was ended.", self.run.as_secs());
        }
        format!("It ran {} s without reaching a stop, and was held there.\n{}", self.run.as_secs(), self.seen(st).await)
    }

    /// Where the program is, and what was asked to be shown.
    async fn seen(&self, st: &mut State) -> String {
        let Some(stop) = st.stopped.clone() else { return ended(st) };
        st.stops += 1;
        if let Some(pid) = self.session.pid()
            && let Ok(now) = tokio::task::spawn_blocking(move || below(pid)).await
        {
            *self.below.lock().unwrap_or_else(|e| e.into_inner()) = now;
        }
        let frames = self.frames(st, &stop, 1).await;
        let Some(top) = frames.first() else { return "It stopped where no source is known.".into() };
        let why = stop["text"].as_str().or(stop["description"].as_str()).filter(|_| stop["reason"] == "exception");
        let why = why.map(|w| format!("{}: {}", stop["reason"].as_str().unwrap_or(""), cut(w, VALUE)));
        let mut out = format!(
            "Stopped ({}) at {}",
            why.unwrap_or_else(|| stop["reason"].as_str().unwrap_or("a stop").to_string()),
            self.place(top)
        );
        if let Some(line) = code(top) {
            out.push_str(&format!("\n  {line}"));
        }
        for e in &self.show {
            let value = self.value(st, top, e).await.unwrap_or_else(|why| format!("not known: {why}"));
            out.push_str(&format!("\n{e} = {value}"));
        }
        out
    }

    async fn frames(&self, st: &mut State, stop: &Value, most: usize) -> Vec<Value> {
        let thread = stop["threadId"].as_i64().unwrap_or(1);
        let args = json!({"threadId": thread, "startFrame": 0, "levels": most});
        let body = self.ask(st, "stackTrace", args).await.unwrap_or_default();
        body["stackFrames"].as_array().cloned().unwrap_or_default().into_iter().take(most).collect()
    }

    fn place(&self, frame: &Value) -> String {
        let file = frame["source"]["path"].as_str().map(|p| self.shown(Path::new(p))).unwrap_or_else(|| "?".into());
        format!("{file}:{} in {}", frame["line"], cut(frame["name"].as_str().unwrap_or("?"), 80))
    }

    async fn value(&self, st: &mut State, frame: &Value, expression: &str) -> Result<String, String> {
        let args = json!({"expression": expression, "frameId": frame["id"], "context": "watch"});
        let body = self.ask(st, "evaluate", args).await.map_err(|e| cut(&e, VALUE))?;
        let mut value = cut(body["result"].as_str().unwrap_or(""), VALUE);
        // A value of several parts, whose own text says nothing of them (gdb's structures).
        let reference = body["variablesReference"].as_i64().unwrap_or(0);
        if reference > 0 && value.len() < 60 {
            let parts = self.ask(st, "variables", json!({"variablesReference": reference})).await.unwrap_or_default();
            let one = |v: &Value| Some(format!("{}: {}", v["name"].as_str()?, cut(v["value"].as_str()?, 60)));
            let all: Vec<String> = parts["variables"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(one)
                .filter(|p| !p.starts_with("special variables") && !p.starts_with("function variables"))
                .take(8)
                .collect();
            if !all.is_empty() {
                value = cut(&format!("{value} {{{}}}", all.join(", ")), VALUE * 2);
            }
        }
        Ok(value)
    }
}

/// The line of source a frame is at.
fn code(frame: &Value) -> Option<String> {
    let path = Path::new(frame["source"]["path"].as_str()?);
    if std::fs::metadata(path).ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().nth(frame["line"].as_u64()?.checked_sub(1)? as usize)?;
    Some(cut(line, VALUE))
}

fn ended(st: &State) -> String {
    let code = match st.exit_code {
        // The session says -1 for a debugger that ended without telling how the program did.
        Some(-1) => " (with no exit code: it or the debugger was cut short)".to_string(),
        Some(c) => format!(" (exit code {c})"),
        None => String::new(),
    };
    let said = st.output.trim();
    let from = said.char_indices().rev().nth(OUTPUT - 1).map_or(0, |(i, _)| i);
    let last = if said.is_empty() { String::new() } else { format!(" Its last output:\n{}", &said[from..]) };
    format!("The program ended{code}.{last}")
}

#[async_trait::async_trait]
impl Debugging for Program {
    async fn go(&self, m: Move) -> Result<String, String> {
        let st = &mut *self.state.lock().await;
        // What came since is heard first.
        self.until(st, Instant::now(), |_| false).await;
        let Some(stop) = st.stopped.clone() else { return Err(ended(st)) };
        let command = match &m {
            Move::Stack => {
                let frames = self.frames(st, &stop, 12).await;
                return Ok(frames.iter().map(|f| self.place(f)).collect::<Vec<_>>().join("\n"));
            }
            Move::Eval(e) => {
                let frames = self.frames(st, &stop, 1).await;
                let top = frames.first().ok_or("no source is known here")?;
                return self.value(st, top, e).await.map(|v| format!("{e} = {v}"));
            }
            Move::Continue => "continue",
            Move::Next => "next",
            Move::In => "stepIn",
            Move::Out => "stepOut",
        };
        if st.stops >= STOPS || st.ran >= RUNS {
            self.end();
            st.ended = true;
            st.stopped = None;
            return Err(format!(
                "The limit of this call is reached ({STOPS} stops, or {} s of running): the program was ended. Report what you have.",
                RUNS.as_secs()
            ));
        }
        st.stopped = None;
        let began = Instant::now();
        let n = self.send(st, command, json!({"threadId": stop["threadId"].as_i64().unwrap_or(1)}));
        let refused = |st: &State| st.answers.get(&n).is_some_and(|m| m["success"] != true);
        let stopped = self.until(st, began + self.run, |st| st.stopped.is_some() || st.ended || refused(st)).await;
        st.ran += began.elapsed();
        if refused(st) {
            st.stopped = Some(stop);
            return Err(self.answer(st, n, command, Instant::now()).await.err().unwrap_or_default());
        }
        st.answers.remove(&n);
        Ok(if stopped { self.seen(st).await } else { self.halted(st).await })
    }

    fn end(&self) {
        end_beside(self);
    }
}

#[cfg(test)]
#[path = "agent_debugger/tests.rs"]
mod tests;
