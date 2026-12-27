//! `code-arena acp`: the agent side of the Agent Client Protocol (agentclientprotocol.com, protocol version 1), for an
//! editor that speaks it: JSON-RPC 2.0, a message a line, on the standard input and output. `ca_agent::apps::acp` is
//! the other side of the same protocol; `docs/acp.md` tells how an editor is set up.
//!
//! What it answers: `initialize`, `authenticate` (signing in is done in a terminal), `session/new`, `session/load`,
//! `session/prompt`, `session/cancel`, `session/set_mode` and `session/close`. What it asks of the editor is
//! `session/request_permission` and nothing else: files are read and commands run by the agent's own tools, under the
//! session's rules, never by the editor's.
//!
//! A session is the terminal's (`session::prepare`), kept in the same store, with the same trust: a project's hooks run
//! only once they were trusted, and its settings loosen nothing. The MCP servers an editor names are left out, and the
//! person is told: they come from a file Code Arena cannot judge (a project's, as likely as the person's), and each is
//! a program to run. The person's own are in Code Arena's settings.
//!
//! The standard output is the protocol's alone (`remote_face::take_stdio`): what anything else prints goes to the
//! standard error. Several sessions may be open; each has a thread of its own, since a session's turn needs a deep
//! stack and is no task to be moved between threads. The input's end, an output nobody reads and a signal all end the
//! process in order: every turn is stopped (its commands with it), its session kept, its servers let go.

mod prompt;
mod says;
pub mod wire;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ca_agent::Mode;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::app::App;
use crate::servers::State;
use crate::session::cut_off;
use crate::session::{self, Opts, Prepared, Resume};
use crate::ui::{Capture, Ui};
use says::{Asks, Says, To};
use wire::{Line, Out, Reply};

/// The protocol's version.
const VERSION: u64 = 1;
/// The most sessions open at once: each has its own thread and MCP servers.
const MOST_SESSIONS: usize = 24;
/// How long the sessions are given to end when the process does.
const END_WAIT: Duration = Duration::from_secs(10);
/// A session's thread has the stack the program's main thread has, where sessions run otherwise.
const STACK: usize = 8 * 1024 * 1024;

const SIGN_IN: &str = "Code Arena is not signed in. In a terminal, run code-arena login --url https://YOUR-ARENA, or \
                       code-arena login --provider NAME for a provider of your own. Then try again.";

/// `--print-config`: what an editor that takes a custom agent is given.
pub fn config() -> anyhow::Result<String> {
    if let Some(why) = crate::installed::not_inside("another editor's settings") {
        anyhow::bail!("{why}");
    }
    let program = crate::ide_files::person_path(
        &crate::own::path().ok_or_else(|| anyhow::anyhow!("this program's own path is not known"))?,
    );
    let v = json!({"agent_servers": {ca_core::PRODUCT: {
        "type": "custom", "command": program, "args": ["acp"], "env": {},
    }}});
    Ok(serde_json::to_string_pretty(&v)?)
}

/// `code-arena acp`, on the process's own input and output.
pub async fn run(app: &App, opts: Opts) -> anyhow::Result<i32> {
    // Before anything is printed: from here on the standard output is the standard error.
    let (input, output) = crate::remote_face::take_stdio()?;
    let mut signals = crate::run::stop_signals().ok();
    let (tx, mut lines) = mpsc::unbounded_channel();
    // Not waited for at the end: a read of the input cannot be taken back.
    std::thread::spawn(move || wire::read(std::io::BufReader::with_capacity(64 * 1024, input), wire::MOST_LINE, tx));
    let (out, mut written) = Out::new(output);
    let mut server =
        Server { app: app.clone(), opts, out: out.clone(), begun: false, open: Arc::default(), running: vec![] };
    let code = loop {
        let signal = async {
            match signals.as_mut() {
                Some(s) => s.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            line = lines.recv() => match line {
                Some(line) => server.take(line),
                None => break 0,
            },
            // The client reads no more: nobody is there to work for.
            _ = written.recv() => break 0,
            Some(sig) = signal => break 128 + sig,
        }
    };
    server.end().await;
    out.end();
    let _ = tokio::time::timeout(wire::LAST_LINES, written.recv()).await;
    Ok(code)
}

/// What a session is told, in the order it was said.
enum Told {
    Prompt { parts: Value, reply: Reply },
    Mode { mode: String, reply: Reply },
    Cancel,
}

/// Why a session ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// It goes on.
    No,
    /// The editor closed it.
    Closed,
    /// The process ends.
    Quit,
}

/// A session as the server reaches it.
#[derive(Clone)]
struct Reach {
    told: mpsc::UnboundedSender<Told>,
    stop: Arc<watch::Sender<Stop>>,
    /// The answer to `session/close`, given once the session has ended.
    closing: Arc<Mutex<Option<Reply>>>,
}

type Open = Arc<Mutex<HashMap<String, Reach>>>;

fn held(open: &Open) -> std::sync::MutexGuard<'_, HashMap<String, Reach>> {
    open.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Server {
    app: App,
    opts: Opts,
    out: Out,
    /// `initialize` was answered.
    begun: bool,
    /// The sessions by their id, from when they are ready (one being loaded: from when it was asked for).
    open: Open,
    running: Vec<(Reach, std::thread::JoinHandle<()>)>,
}

impl Server {
    fn take(&mut self, line: Line) {
        match line {
            Line::Bad { id, code, why } => self.out.error(&id, code, &why),
            Line::Answer { id, result } => self.out.answered(&id, result),
            Line::Notice { method, params } => {
                // Any other notice is passed over, as JSON-RPC has it.
                if method == "session/cancel"
                    && let Some(s) = self.session(&params)
                {
                    let _ = s.told.send(Told::Cancel);
                }
            }
            Line::Request { id, method, params } => {
                let reply = Reply::new(&self.out, id);
                self.request(&method, params, reply);
            }
        }
    }

    fn session(&self, params: &Value) -> Option<Reach> {
        held(&self.open).get(params["sessionId"].as_str()?).cloned()
    }

    fn request(&mut self, method: &str, mut params: Value, reply: Reply) {
        if method != "initialize" && !self.begun {
            return reply.error(wire::INVALID_REQUEST, "The first request is initialize.");
        }
        match method {
            "initialize" => {
                if params["protocolVersion"].as_u64().is_none() {
                    return reply.error(wire::INVALID_PARAMS, "initialize says its protocolVersion, a number.");
                }
                self.begun = true;
                reply.ok(hello());
            }
            "authenticate" => match App::load(None) {
                Ok(app) if app.edition() != ca_settings::Edition::None => {
                    self.app = app;
                    reply.ok(json!({}));
                }
                Ok(_) => reply.error(wire::AUTH_REQUIRED, SIGN_IN),
                Err(e) => reply.error(wire::INTERNAL, &crate::format_error(&e)),
            },
            "session/new" => self.begin(&params, None, reply),
            "session/load" => match params["sessionId"].as_str() {
                Some(id) => self.begin(&params, Some(id.to_string()), reply),
                None => reply.error(wire::INVALID_PARAMS, "session/load names a sessionId."),
            },
            "session/prompt" | "session/set_mode" | "session/close" => {
                let Some(s) = self.session(&params) else {
                    return reply.error(wire::INVALID_PARAMS, NOT_OPEN);
                };
                match method {
                    "session/prompt" => {
                        let _ = s.told.send(Told::Prompt { parts: params["prompt"].take(), reply });
                    }
                    "session/set_mode" => {
                        let mode = params["modeId"].as_str().unwrap_or("").to_string();
                        let _ = s.told.send(Told::Mode { mode, reply });
                    }
                    _ => {
                        if let Some(id) = params["sessionId"].as_str() {
                            held(&self.open).remove(id);
                        }
                        if let Ok(mut c) = s.closing.lock() {
                            *c = Some(reply);
                        }
                        // It had ended by itself just now (a session that could not be loaded).
                        if s.stop.send(Stop::Closed).is_err()
                            && let Some(reply) = s.closing.lock().ok().and_then(|mut c| c.take())
                        {
                            reply.ok(json!({}));
                        }
                    }
                }
            }
            other => reply.error(wire::NO_METHOD, &format!("Code Arena does not answer {other:?}.")),
        }
    }

    /// A session begun (or the kept one `load`) in the folder the editor names, on a thread of its own.
    fn begin(&mut self, params: &Value, load: Option<String>, reply: Reply) {
        self.running.retain(|(_, t)| !t.is_finished());
        if self.running.len() >= MOST_SESSIONS {
            return reply.error(
                wire::INVALID_REQUEST,
                &format!("{MOST_SESSIONS} sessions are open, the most there may be: close one first."),
            );
        }
        let Some(cwd) = params["cwd"].as_str().map(PathBuf::from).filter(|c| c.is_absolute()) else {
            return reply.error(wire::INVALID_PARAMS, "cwd is the session's folder, as a whole path.");
        };
        if !cwd.is_dir() {
            return reply.error(wire::INVALID_PARAMS, &format!("There is no folder {}.", cwd.display()));
        }
        let (told, rx) = mpsc::unbounded_channel();
        let (stop, stopped) = watch::channel(Stop::No);
        let reach = Reach { told, stop: Arc::new(stop), closing: Arc::default() };
        if let Some(id) = &load {
            let mut open = held(&self.open);
            if open.contains_key(id) {
                return reply.error(wire::INVALID_PARAMS, "That session is open here already.");
            }
            open.insert(id.clone(), reach.clone());
        }
        let servers = params["mcpServers"].as_array().into_iter().flatten();
        let start = Start {
            app: self.app.clone(),
            opts: Opts { cwd: Some(cwd), interactive: true, ..self.opts.clone() },
            load,
            left_out: servers.map(|s| s["name"].as_str().unwrap_or("(no name)").to_string()).collect(),
            to: To { out: self.out.clone(), session: Arc::new(OnceLock::new()) },
            open: self.open.clone(),
            reach: reach.clone(),
        };
        let runtime = tokio::runtime::Handle::current();
        let thread = std::thread::Builder::new()
            .name("acp-session".into())
            .stack_size(STACK)
            .spawn(move || runtime.block_on(serve(start, rx, stopped, reply)));
        match thread {
            Ok(t) => self.running.push((reach, t)),
            // The reply went with the thread that was not made, and is answered as it is dropped.
            Err(e) => {
                eprintln!("The session's thread could not start: {e}");
                held(&self.open).retain(|_, r| !Arc::ptr_eq(&r.stop, &reach.stop));
            }
        }
    }

    /// Every session told to end, and waited for a while.
    async fn end(&mut self) {
        for (s, _) in &self.running {
            let _ = s.stop.send(Stop::Quit);
        }
        let end = Instant::now() + END_WAIT;
        while self.running.iter().any(|(_, t)| !t.is_finished()) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // One that did not end in time lets go of its session all the same.
        session::let_go_all();
    }
}

const NOT_OPEN: &str = "No session of that sessionId is open here.";

/// The session is reached no more.
fn let_out(open: &Open, reach: &Reach) {
    held(open).retain(|_, r| !Arc::ptr_eq(&r.stop, &reach.stop));
}

/// The answer to `initialize`: the version this agent speaks, whatever the client's is (one that does not speak it
/// ends the connection, as the protocol has it), and only what works.
fn hello() -> Value {
    json!({
        "protocolVersion": VERSION,
        "agentInfo": {"name": "code-arena", "title": ca_core::PRODUCT, "version": ca_core::VERSION},
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {"image": true, "audio": false, "embeddedContext": true},
            "mcpCapabilities": {"http": false, "sse": false},
            "sessionCapabilities": {"close": {}},
        },
        "authMethods": [{"id": "terminal", "name": "Sign in from a terminal", "description": SIGN_IN}],
    })
}

/// The modes a session may be put in: the terminal's, or the one the settings' managers hold it to.
fn modes(p: &Prepared) -> Value {
    let now = p.agent.policy.mode();
    let all = [
        (Mode::Ask, "Ask", "Reads run; edits and commands ask first"),
        (Mode::AutoEdit, "Auto-edit", "Reads and edits run; commands ask first"),
        (Mode::Plan, "Plan", "Reads run; anything that changes something is refused"),
        (Mode::Yolo, "Yolo", "Everything runs without asking: for a folder you can throw away"),
    ];
    let locked = p.agent.policy.mode_locked().is_some();
    let offered: Vec<Value> = all
        .iter()
        .filter(|(m, _, _)| !locked || *m == now)
        .map(|(m, name, what)| json!({"id": m.name(), "name": name, "description": what}))
        .collect();
    json!({"currentModeId": now.name(), "availableModes": offered})
}

/// What a session's thread starts from.
struct Start {
    app: App,
    opts: Opts,
    load: Option<String>,
    /// The MCP servers the editor named, which are not used.
    left_out: Vec<String>,
    to: To,
    open: Open,
    reach: Reach,
}

/// Resolves once the session is to end, with why.
async fn ends(stop: &mut watch::Receiver<Stop>) -> Stop {
    // A server that is gone wants nothing any more.
    stop.wait_for(|s| *s != Stop::No).await.map_or(Stop::Quit, |s| *s)
}

/// A session's life: made ready, its prompts answered one after another, ended.
async fn serve(start: Start, mut told: mpsc::UnboundedReceiver<Told>, mut stop: watch::Receiver<Stop>, reply: Reply) {
    let (open, reach) = (start.open.clone(), start.reach.clone());
    if let Some(mut s) = ready(start, &mut stop, reply).await {
        loop {
            let next = tokio::select! {
                biased;
                _ = ends(&mut stop) => break,
                t = told.recv() => t,
            };
            match next {
                Some(Told::Prompt { parts, reply }) => s.prompt(&parts, reply, &mut told, &mut stop).await,
                Some(Told::Mode { mode, reply }) => s.set_mode(&mode, reply),
                // No turn runs: the one it was meant for has just ended.
                Some(Told::Cancel) => {}
                None => break,
            }
        }
        s.end().await;
    }
    let_out(&open, &reach);
    // A prompt the end overtook, on a slow computer above all, was stopped and did not fail. One sent to a session
    // that could not be made ready was sent to none.
    let stopped_it = *stop.borrow() != Stop::No;
    while let Ok(t) = told.try_recv() {
        match t {
            Told::Prompt { reply, .. } if stopped_it => reply.ok(json!({"stopReason": "cancelled"})),
            Told::Prompt { reply, .. } | Told::Mode { reply, .. } => reply.error(wire::INVALID_PARAMS, NOT_OPEN),
            Told::Cancel => {}
        }
    }
    // Before the close is looked for: one asked for from here on finds nobody listening, and is answered at once.
    drop((told, stop));
    if let Some(reply) = reach.closing.lock().ok().and_then(|mut c| c.take()) {
        reply.ok(json!({}));
    }
}

struct Session {
    app: App,
    p: Prepared,
    to: To,
    asks: Arc<Asks>,
    /// What the session's commands say for a terminal: said as notices, and on the standard error.
    said: Capture,
    /// The jobs with no time limit that ended: the next prompt tells the model.
    jobs: Option<mpsc::UnboundedReceiver<ca_tools::jobs::Ended>>,
    watching: Option<tokio::task::JoinHandle<()>>,
    /// The mode the editor was last told of.
    mode: Mode,
    /// The person's MCP servers whose need of a sign-in was said, by name.
    unsigned: HashSet<String>,
}

/// The session made ready and its request answered; none when it could not be (the request is answered with why).
async fn ready(start: Start, stop: &mut watch::Receiver<Stop>, reply: Reply) -> Option<Session> {
    let Start { mut app, opts, load, left_out, to, open, reach } = start;
    if let Some(id) = &load {
        // Known by its whole id, before anything is started for it.
        let known = session::open_store(&app).and_then(|s| Ok(s.summary(id)?.id == *id));
        if !matches!(known, Ok(true)) {
            let_out(&open, &reach);
            reply.error(wire::INVALID_PARAMS, &format!("There is no session {id} on this computer."));
            return None;
        }
    }
    let said = Ui::capture();
    app.ui = said.ui;
    let asks = Arc::new(Asks::new(to.clone()));
    let resume = load.clone().map_or(Resume::New, Resume::Id);
    let made = tokio::select! {
        biased;
        _ = ends(stop) => return None,
        made = session::prepare(&mut app, &opts, asks.clone(), resume) => made,
    };
    let p = match made {
        Ok(p) => p,
        Err(e) => {
            for line in said.lines() {
                eprintln!("{line}");
            }
            let why = crate::format_error(&e);
            eprintln!("{why}");
            let_out(&open, &reach);
            if app.edition() == ca_settings::Edition::None {
                reply.error(wire::AUTH_REQUIRED, SIGN_IN);
            } else {
                reply.error(wire::INTERNAL, &why);
            }
            return None;
        }
    };
    if !left_out.is_empty() {
        said.ui.say(&format!(
            "The MCP servers the editor names are not used here ({}): add the ones you want to Code Arena's own \
             settings (mcpServers).",
            left_out.join(", ")
        ));
    }
    let _ = to.session.set(p.session.clone());
    let _ = asks.workspace.set(p.agent.ctx.workspace.clone());
    let mode = p.agent.policy.mode();
    let mut answer = json!({"modes": modes(&p)});
    if load.is_some() {
        // The whole session is said before the request is answered, as the protocol has it.
        let again = p
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("the session's store"))
            .and_then(|store| says::again(&to, &store, &p.session, &p.agent.ctx.workspace));
        if let Err(e) = again {
            let_out(&open, &reach);
            reply.error(wire::INTERNAL, &crate::format_error(&e));
            return None;
        }
    } else {
        answer["sessionId"] = json!(p.session);
        // Reached by its id before the editor knows it.
        held(&open).insert(p.session.clone(), reach.clone());
    }
    reply.ok(answer);
    let s = Session {
        jobs: p.agent.ctx.jobs.as_ref().map(|j| j.listen()),
        watching: session::watch_arena_settings(&app, &p.notices),
        app,
        p,
        to,
        asks,
        said,
        mode,
        unsigned: HashSet::new(),
    };
    s.say_commands();
    s.say_left();
    let plan = s.p.agent.ctx.plan.get();
    if !plan.is_empty() {
        s.to.plan(&plan);
    }
    Some(s)
}

/// How a turn ended.
enum Turned {
    Ended(Result<ca_agent::TurnOutcome, String>),
    /// Nothing was asked of the model, and why: said as the answer.
    Held(String),
    Cancelled,
    /// The session ends.
    Quit,
}

impl Session {
    /// The commands and skills a `/` runs here: the person's and the project's (the terminal's own are its own).
    fn say_commands(&self) {
        let library = ca_agent::library::load(&self.p.sources);
        let one = |name: &str, what: &str, hint: &str| {
            let what: String = what.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            let mut v = json!({"name": name, "description": if what.is_empty() { name.to_string() } else { what }});
            if !hint.is_empty() {
                v["input"] = json!({"hint": hint});
            }
            v
        };
        let mut all: Vec<Value> =
            library.commands.iter().map(|c| one(&c.name, &c.description, &c.argument_hint)).collect();
        for k in library.skills.iter().filter(|k| k.user_invocable) {
            if !library.commands.iter().any(|c| c.name == k.name) {
                all.push(one(&k.name, &k.description, &k.argument_hint));
            }
        }
        if !library.commands.iter().any(|c| c.name == "continue") && self.cut_off() {
            all.push(one("continue", "Go on with the turn that was cut off", ""));
        }
        self.to.update(json!({"sessionUpdate": "available_commands_update", "availableCommands": all}));
    }

    /// Whether the session's last turn is one Code Arena ended during.
    fn cut_off(&self) -> bool {
        self.p.store.lock().is_ok_and(|s| cut_off::last_turn_was(&s, &self.p.session))
    }

    /// A session taken up says that its last turn was cut off, and which commands from before may run still.
    fn say_left(&self) {
        if self.cut_off() {
            self.to.notice(CUT_OFF);
        }
        let jobs = self.p.store.lock().map(|s| session::left::jobs_left(&s, &self.p.session)).unwrap_or_default();
        if let Some(said) = session::left::jobs_words(&jobs) {
            self.to.notice(&said);
        }
    }

    /// What waited to be said to the person, said.
    fn say_waiting(&mut self) {
        session::say_notices(&self.p.notices, self.said.ui);
        let mut lines = self.said.lines();
        // A server may say that it needs a sign-in long after the session began, and again once a sign-in ended.
        for s in self.p.servers.iter() {
            let State::NeedsSignIn(what) = s.state() else {
                self.unsigned.remove(&s.name);
                continue;
            };
            if self.unsigned.insert(s.name.clone()) && !lines.iter().any(|l| l.contains(&what)) {
                lines.push(format!("{} {what}", s.title));
            }
        }
        for line in lines {
            eprintln!("{line}");
            self.to.notice(&line);
        }
    }

    /// Whether the model is shown a prompt's pictures: one of Arena's when its list says that it sees, a provider's of
    /// the person's own unless its list says that it does not (a refusal is seen to by the turn).
    fn sees(&self, model: &str) -> bool {
        let gateway = &self.p.agent.gateway;
        let of_arena = self.app.arena().is_ok() && !gateway.is_providers(model);
        gateway.sees_pictures(model).unwrap_or(!of_arena)
    }

    fn set_mode(&mut self, word: &str, reply: Reply) {
        match allowed_mode(&self.p.agent.policy, word) {
            Ok(mode) => {
                session::set_mode(&mut self.p, mode);
                self.mode = mode;
                reply.ok(json!({}));
            }
            Err(why) => reply.error(wire::INVALID_PARAMS, &why),
        }
    }

    /// The words as the model is given them: a command or a skill filled in. `Err`: what is answered instead.
    fn worded(&self, words: &str) -> Result<String, String> {
        let line = words.trim();
        let name = line.split_whitespace().next().unwrap_or("");
        // A path (`/usr/bin`) is no command.
        if !name.starts_with('/') || name[1..].contains('/') || name.len() == 1 {
            return Ok(words.to_string());
        }
        ca_agent::library::load(&self.p.sources)
            .slash_recorded(line, &self.p.skill_record, ca_agent::library::system_clock())
            .ok_or_else(|| not_here(line, &self.p.session))
    }

    async fn prompt(
        &mut self,
        parts: &Value,
        reply: Reply,
        told: &mut mpsc::UnboundedReceiver<Told>,
        stop: &mut watch::Receiver<Stop>,
    ) {
        // The models as they were listed beside the last turn.
        if let Some(said) = session::take_look(&self.app, &mut self.p) {
            self.to.notice(&said);
        }
        let model = self.p.agent.model.clone();
        let with = prompt::With {
            workspace: &self.p.agent.ctx.workspace,
            sees: self.sees(&model),
            chars: self.p.agent.window.mention_chars(),
        };
        let asked = match prompt::read(parts, &with) {
            Ok(a) => a,
            Err(why) => return reply.error(wire::INVALID_PARAMS, &why),
        };
        self.say_waiting();
        if asked.unseen {
            self.to.notice(&format!("{model} does not see pictures: it is told that there is one."));
        }
        let worded = self.worded(&asked.words);
        // `/continue`, unless the person or the project has a command of that name.
        let message = if asked.words.trim() == "/continue" && worded.is_err() {
            if self.cut_off() { Ok(cut_off::words(&self.p).await) } else { Err(cut_off::NONE.to_string()) }
        } else {
            worded
        };
        let message = match message {
            Ok(m) => m,
            Err(why) => {
                self.to.words(&why);
                return reply.ok(json!({"stopReason": "end_turn"}));
            }
        };
        // The terminal carries on by itself when a job ends; here the editor begins every turn, so it is told now.
        while let Some(j) = self.jobs.as_mut().and_then(|j| j.try_recv().ok()) {
            self.p.agent.note(crate::chat::job_words(&j));
        }
        let mut says = Says::new(
            self.to.clone(),
            self.p.agent.ctx.workspace.clone(),
            self.asks.waiting.clone(),
            self.p.agent.ctx.plan.clone(),
        );
        // A `/resolve` begun in another face and cut off is held here too, where it is gone on with.
        let conflicts = crate::conflicts::Desk::default();
        conflicts.before(&mut self.p, &message).await;
        let live = self.p.agent.policy.live().cloned();
        let policy = self.p.agent.policy.clone();
        let started = Instant::now();
        let turned = {
            let turn = turn(&mut self.p, &self.app, self.said.ui, &message, asked.attached, &mut says);
            tokio::pin!(turn);
            loop {
                tokio::select! {
                    biased;
                    _ = ends(stop) => break Turned::Quit,
                    t = told.recv() => match t {
                        Some(Told::Cancel) => break Turned::Cancelled,
                        Some(Told::Prompt { reply, .. }) => reply.error(
                            wire::INVALID_REQUEST,
                            "This session is still answering: cancel that first, or wait for its end.",
                        ),
                        // It holds from the turn's next call, as in the terminal.
                        Some(Told::Mode { mode, reply }) => match allowed_mode(&policy, &mode) {
                            Ok(mode) => {
                                if let Some(l) = &live {
                                    l.set(mode);
                                }
                                self.mode = mode;
                                reply.ok(json!({}));
                            }
                            Err(why) => reply.error(wire::INVALID_PARAMS, &why),
                        },
                        None => break Turned::Quit,
                    },
                    t = &mut turn => break t,
                }
            }
        };
        if matches!(turned, Turned::Cancelled | Turned::Quit) {
            // As Ctrl+C in the terminal: the commands it started with no time limit stop too, the calls it left get
            // their result, and what the answer got to is kept.
            if let Some(j) = &self.p.agent.ctx.jobs
                && let Some(t) = j.current_turn()
            {
                j.stop_turn(t);
            }
            self.p.agent.close_open_calls();
            self.p.agent.keep_cut_answer();
            says.stopped();
        }
        self.keep(&asked.words, &message, &turned, started.elapsed());
        if let Some(said) = conflicts.after(&mut self.p).await {
            self.to.notice(&said);
        }
        self.say_waiting();
        let mode = self.p.agent.policy.mode();
        if mode != self.mode {
            self.mode = mode;
            self.to.update(json!({"sessionUpdate": "current_mode_update", "currentModeId": mode.name()}));
        }
        match turned {
            Turned::Ended(Ok(o)) => {
                if let Some(why) = o.unfinished {
                    self.to.notice(&format!("The task is not done: {why}."));
                }
                reply.ok(json!({"stopReason": "end_turn"}));
            }
            Turned::Ended(Err(why)) => reply.error(wire::INTERNAL, &why),
            Turned::Held(why) => {
                self.to.words(&why);
                reply.ok(json!({"stopReason": "end_turn"}));
            }
            Turned::Cancelled | Turned::Quit => reply.ok(json!({"stopReason": "cancelled"})),
        }
    }

    /// How the turn ended and what it used, kept with the session as the terminal keeps it.
    fn keep(&mut self, words: &str, message: &str, turned: &Turned, took: Duration) {
        let p = &mut self.p;
        let ended = match turned {
            Turned::Held(_) => return,
            Turned::Ended(Ok(_)) => session::Ended::Ok,
            Turned::Ended(Err(e)) => session::Ended::Failed(e),
            Turned::Cancelled => session::Ended::Stopped,
            Turned::Quit => session::Ended::Interrupted,
        };
        let outcome = if let Turned::Ended(Ok(o)) = turned { Some(o) } else { None };
        if let Ok(store) = p.store.lock() {
            let request = session::end_turn(&store, &p.session, ended);
            // The words as they were typed, for a thread read back: the request has its files' text too.
            if let Some(at) = request {
                let mut fields = serde_json::Map::new();
                fields.insert("typed".into(), json!(words.trim()));
                let _ = store.merge_details(&p.session, at, &fields);
            }
            let tokens = outcome.map(|o| o.usage).unwrap_or_default();
            let mut used = session::usage_kept(&tokens, took, &p.agent.model);
            session::keep_cost(p, &mut used);
            session::keep_usage(&store, &p.session, request, &used);
        }
        if let Some(s) = &p.sync {
            s.end_turn_soon();
        }
        session::keep_window(&self.app, p);
        if let Some(o) = outcome {
            p.nudge = o.steps >= 8;
            let notices = p.notices.clone();
            crate::ide_memory::capture_after(p, message, o, move |line| {
                if let Ok(mut n) = notices.lock() {
                    n.push((false, line));
                }
            });
        }
    }

    /// The session let go of, as the terminal's is when it ends.
    async fn end(self) {
        if let Some(j) = &self.p.agent.ctx.jobs {
            j.stop_all();
        }
        if let Some(w) = self.watching {
            w.abort();
        }
        if let Some(s) = &self.p.sync {
            s.end_turn().await;
            s.flush(Duration::from_secs(5)).await;
        }
        crate::servers::close(&self.p.servers, Duration::from_secs(2)).await;
    }
}

/// Said as a session whose last turn was cut off is loaded.
const CUT_OFF: &str = "The last turn was cut off: Code Arena ended before it did, and calls it made may be half done. \
                       /continue goes on with it; nothing runs until you ask.";

/// What a `/NAME` that is no command or skill is answered: for one of the terminal's own, where it is done instead.
fn not_here(line: &str, session: &str) -> String {
    let (name, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(n, r)| (n, r.trim()));
    match name {
        "/pr" => "A pull request is not opened from this editor: you are shown what goes where before anything is \
                  sent, and the editor has no place for that. Nothing was done. In a terminal, run code-arena chat in \
                  this folder and type /pr there."
            .into(),
        "/review" => "The reviewer is not started from this editor. In a terminal, run code-arena chat in this folder \
                      and type /review there. To have what each turn changed reviewed, here too, turn on \
                      review.afterTurn in your settings."
            .into(),
        "/docs" => "The docs are not looked through from this editor. In a terminal, run code-arena docs --changed in \
                    this folder, or code-arena chat and type /docs check there."
            .into(),
        "/mcp" => {
            let server = match rest.split_once(char::is_whitespace) {
                Some(("login", server)) => server.trim(),
                _ => "NAME",
            };
            format!(
                "Your MCP servers are seen to in a terminal. {} signs in to one of them there, and it joins this \
                 session by itself then. /mcp in code-arena chat lists them all.",
                crate::mcp_auth::command::to_run(server, None)
            )
        }
        "/coverage" => {
            "Coverage is not measured from this editor, since it runs the whole test suite. In a terminal, run \
                        code-arena coverage --changed in this folder: it says which of the branch's changed lines the \
                        tests do not run."
                .into()
        }
        "/trust" => {
            "This folder is trusted, or not, in a terminal: code-arena trust there lets its language servers and \
                     the project's own tools start, code-arena trust --revoke takes it back, and /trust in code-arena \
                     chat shows how it stands. It counts here from the next session."
                .into()
        }
        "/best" | "/upgrade" | "/test-strength" => crate::aside::elsewhere(name).unwrap_or_default().into(),
        "/mode" => "The mode is changed with the editor's own choice of modes, also while a turn runs.".into(),
        _ if crate::ide_chat::builtins::BUILTINS.iter().any(|c| c.name == name) => format!(
            "{name} is a command of the terminal's own, and is not in the editor. Run code-arena chat in this folder \
             for it (code-arena --resume {session} for this session, once it is closed here)."
        ),
        _ => format!(
            "There is no command or skill {name} here. The terminal's own commands (code-arena chat, /help) are not \
             in the editor."
        ),
    }
}

/// The mode `word` names, when the session may be put in it; else why not.
fn allowed_mode(policy: &ca_agent::policy::Policy, word: &str) -> Result<Mode, String> {
    // Only the ids that were offered: `Mode::parse` takes other spellings too.
    let mode = Mode::parse(word).filter(|m| m.name() == word);
    let mode =
        mode.ok_or_else(|| format!("There is no mode {word:?}: the modes are ask, auto-edit, plan and yolo."))?;
    match policy.mode_locked() {
        Some(why) if mode != policy.mode() => Err(why.to_string()),
        _ => Ok(mode),
    }
}

/// One turn, from the message to its end. Dropped, it stops where it is, its commands with it.
async fn turn(
    p: &mut Prepared,
    app: &App,
    ui: Ui,
    message: &str,
    attached: ca_agent::Attached,
    says: &mut Says,
) -> Turned {
    // With Farzan: nothing goes to Arena's models or to Arena until the session is in a project.
    crate::projects::settled(p).await;
    if let Some(why) = crate::projects::refusal(p) {
        return Turned::Held(format!(
            "{why} In a terminal, run code-arena chat in this folder and pick one with /projects; then begin a new \
             session here."
        ));
    }
    p.memory.end_capture();
    session::look_again(app, p);
    crate::ide_memory::apply(&p.memory, &app.settings, p.agent.window.size);
    session::begin_message_turn(p, ui, message).await;
    // A goal of the terminal's is not worked on here: the turn is the person's message, and runs until it ends.
    (p.agent.step_budget, p.agent.goal_left) = (None, None);
    p.agent.by_itself = false;
    p.agent.persons_part = None;
    p.agent.attached = attached;
    Turned::Ended(p.agent.turn(message, says).await.map_err(|e| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_names_this_program_and_its_command() {
        let v: Value = serde_json::from_str(&config().expect("made")).expect("JSON");
        let agent = &v["agent_servers"]["Code Arena"];
        assert_eq!(agent["args"], json!(["acp"]));
        assert!(std::path::Path::new(agent["command"].as_str().expect("a path")).is_absolute());
    }

    #[test]
    fn a_command_of_the_terminals_is_answered_with_where_it_is_done() {
        for (line, said) in [
            ("/pr main draft", "Nothing was done"),
            ("/review main", "review.afterTurn"),
            ("/docs check", "code-arena docs --changed"),
            ("/best 3 fix it", "Nothing was started"),
            ("/upgrade serde", "code-arena upgrade"),
            ("/trust yes", "code-arena trust --revoke"),
            ("/test-strength", "code-arena test-strength"),
            ("/mcp login tickets", "code-arena mcp login tickets signs in"),
            ("/mcp", "code-arena mcp login NAME signs in"),
            ("/goal make it work", "/goal is a command of the terminal's own"),
        ] {
            let answer = not_here(line, "s-1");
            assert!(answer.contains(said) && answer.contains("code-arena chat"), "{line}: {answer}");
        }
        assert!(not_here("/mode yolo", "s-1").contains("choice of modes"));
        assert!(not_here("/no-such thing", "s-1").starts_with("There is no command or skill /no-such here."));
    }

    #[test]
    fn a_mode_is_taken_by_the_id_it_was_offered_with_and_a_held_one_is_kept() {
        let mut policy = ca_agent::policy::Policy::new(Mode::Ask, Default::default());
        assert_eq!(allowed_mode(&policy, "auto-edit"), Ok(Mode::AutoEdit));
        assert!(allowed_mode(&policy, "auto").is_err() && allowed_mode(&policy, "").is_err());
        policy.lock_mode(Mode::Plan, "held by the managers".into());
        assert_eq!(allowed_mode(&policy, "yolo"), Err("held by the managers".to_string()));
        assert_eq!(allowed_mode(&policy, "plan"), Ok(Mode::Plan));
    }
}
