//! `code-arena mcp serve -C FOLDER`: this program as an MCP server on its standard input and output, so that another
//! agent can give it a task (`docs/mcp-serve.md`). One tool, `run_task`, whose only argument is the task's words.
//!
//! What a task may do is settled before the first message comes: the folder, the mode (plan, unless the person started
//! this with `--mode`) and the model are the command line's, and the mode is locked for every session. A caller can
//! name none of them, no answer of its client is an "always", and what it wrote is not taken for the person's words:
//! an `@file` in it sends nothing by itself, and a `/NAME` runs no skill.
//!
//! Each call is a session of its own, kept in the store as any other, on a thread of its own (a turn needs a deep
//! stack). The caller's cancel, the input's end and a signal all end the work, its commands with it. A question goes to
//! the person through the client where that can ask (`elicitation`), for a while at most; elsewhere it is refused with
//! words, so that no task waits for somebody who is not there.

mod asks;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::bail;
use ca_agent::{Call, Events, Mode, Refused};
use ca_settings::env::MCP_SERVED;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::acp_serve::wire::{self, Line, Out, Reply};
use crate::app::App;
use crate::session::{self, Opts, Prepared, Resume};
use crate::ui::Ui;
use asks::Asks;

/// The tool's name.
const TOOL: &str = "run_task";
/// The most tasks at once where nothing is changed. Where files may be, one: two would write over each other's work.
const MOST_READING: usize = 4;
/// How often a caller that asked for progress is told that the task goes on: many clients give up on a call that says
/// nothing for a minute.
const STILL: Duration = Duration::from_secs(15);
/// How long the tasks are given to end when the process does.
const END_WAIT: Duration = Duration::from_secs(10);
const STACK: usize = 8 * 1024 * 1024;

static SERVING: AtomicBool = AtomicBool::new(false);

/// What a server started as a program is given in its environment while this process serves tasks: one that is this
/// program again serves nothing, or an agent whose settings name this server would call itself without end.
pub fn mark() -> Option<(String, Option<String>)> {
    SERVING.load(Ordering::Relaxed).then(|| (MCP_SERVED.to_string(), Some("1".to_string())))
}

/// The variables a provider's app is started with, the mark among them.
fn app_env(mut own: Vec<(String, String)>) -> Vec<(String, String)> {
    own.push((MCP_SERVED.to_string(), "1".to_string()));
    own
}

/// `code-arena mcp serve`, on the process's own input and output.
pub async fn run(app: &App, opts: Opts) -> anyhow::Result<i32> {
    let (opts, mode) = settled(opts)?;
    let work = Work { app: app.clone(), opts, mode, nested: app.settings.env().get(MCP_SERVED).is_some() };
    SERVING.store(true, Ordering::Relaxed);
    ca_session::live::set_face(crate::overview::face::SERVED);
    let (input, output) = crate::remote_face::take_stdio()?;
    let mut signals = crate::run::stop_signals().ok();
    let (tx, mut lines) = mpsc::unbounded_channel();
    std::thread::spawn(move || wire::read(std::io::BufReader::with_capacity(64 * 1024, input), wire::MOST_LINE, tx));
    let (out, mut written) = Out::new(output);
    let mut server = Server { work: Arc::new(work), out: out.clone(), client: None, running: HashMap::new() };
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
            _ = written.recv() => break 0,
            Some(sig) = signal => break 128 + sig,
        }
    };
    server.end().await;
    out.end();
    let _ = tokio::time::timeout(wire::LAST_LINES, written.recv()).await;
    Ok(code)
}

/// What every task is worked on with, settled as the process starts.
struct Work {
    app: App,
    opts: Opts,
    mode: Mode,
    /// This server was started by a task of another: it takes none.
    nested: bool,
}

/// The options every session is made with, and the mode, from the command line alone.
fn settled(opts: Opts) -> anyhow::Result<(Opts, Mode)> {
    // Asked for, never guessed: the client starts this in a folder of its own choice, the home folder often.
    let Some(folder) = &opts.cwd else {
        bail!("name the folder the tasks may work in: code-arena mcp serve -C FOLDER");
    };
    let folder = std::path::absolute(folder)?;
    if !folder.is_dir() {
        bail!("there is no folder {}", folder.display());
    }
    let word = opts.mode.as_deref().unwrap_or("plan");
    let Some(mode) = Mode::parse(word) else {
        bail!("--mode {word}: the modes are ask, auto-edit, plan and yolo");
    };
    let add_dirs = opts.add_dirs.iter().map(std::path::absolute).collect::<Result<Vec<PathBuf>, _>>()?;
    Ok((Opts { cwd: Some(folder), add_dirs, mode: Some(mode.name().into()), ..opts }, mode))
}

/// The most tasks at once in a mode.
fn most(mode: Mode) -> usize {
    if mode == Mode::Plan { MOST_READING } else { 1 }
}

/// The one tool, as the client is told of it.
fn tool(mode: Mode) -> Value {
    let may = match mode {
        Mode::Plan => "It reads and answers or plans; it changes nothing.",
        Mode::Ask => "Edits and commands ask a person first.",
        Mode::AutoEdit => "It edits files; commands ask a person first.",
        Mode::Yolo => "It edits files and runs commands.",
    };
    json!({
        "name": TOOL,
        "title": "Give Code Arena a task",
        "description": format!(
            "Gives a coding agent a task in the one project folder its person chose, and returns its answer. {may} \
             Each call is a new conversation: say everything it needs to know."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {"task": {"type": "string", "description": "What to do or find out, in full."}},
            "required": ["task"],
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": mode == Mode::Plan, "destructiveHint": mode != Mode::Plan,
            "idempotentHint": false, "openWorldHint": true,
        },
    })
}

/// What the client said of itself.
#[derive(Clone, Copy)]
struct Client {
    /// It can put a form to its person.
    asks: bool,
}

struct Running {
    stop: watch::Sender<bool>,
    /// Its work is over, though its session may still be let go of: another task may begin.
    over: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

/// A call's answer: the work is over before the caller hears it, so that its next call finds the place free.
struct Ending {
    reply: Reply,
    over: Arc<AtomicBool>,
}

impl Ending {
    fn ok(self, result: Value) {
        self.over.store(true, Ordering::SeqCst);
        self.reply.ok(result);
    }

    fn none(self) {
        self.over.store(true, Ordering::SeqCst);
        self.reply.none();
    }
}

struct Server {
    work: Arc<Work>,
    out: Out,
    client: Option<Client>,
    /// The calls at work, by their request's id as it was written.
    running: HashMap<String, Running>,
}

impl Server {
    fn take(&mut self, line: Line) {
        match line {
            Line::Bad { id, code, why } => self.out.error(&id, code, &why),
            Line::Answer { id, result } => self.out.answered(&id, result),
            Line::Notice { method, params } => {
                if method == "notifications/cancelled"
                    && let Some(r) = self.running.get(&params["requestId"].to_string())
                {
                    let _ = r.stop.send(true);
                }
            }
            Line::Request { id, method, params } => {
                let reply = Reply::new(&self.out, id.clone());
                self.request(&id, &method, &params, reply);
            }
        }
    }

    fn request(&mut self, id: &Value, method: &str, params: &Value, reply: Reply) {
        match method {
            "ping" => return reply.ok(json!({})),
            "initialize" => {
                self.client = Some(client(params));
                return reply.ok(self.hello(params));
            }
            _ => {}
        }
        let Some(client) = self.client else {
            return reply.error(wire::INVALID_REQUEST, "The first request is initialize.");
        };
        match method {
            "tools/list" => {
                let tools = if self.work.nested { vec![] } else { vec![tool(self.work.mode)] };
                reply.ok(json!({"tools": tools}));
            }
            "tools/call" => self.call(id, params, client, reply),
            other => reply.error(wire::NO_METHOD, &format!("Code Arena does not answer {other:?}.")),
        }
    }

    fn hello(&self, params: &Value) -> Value {
        let theirs = params["protocolVersion"].as_str().unwrap_or_default();
        let version = ca_mcp::SUPPORTED.iter().find(|v| **v == theirs).copied().unwrap_or(ca_mcp::LATEST);
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "code-arena", "title": ca_core::PRODUCT, "version": ca_core::VERSION},
        })
    }

    fn call(&mut self, id: &Value, params: &Value, client: Client, reply: Reply) {
        if self.work.nested {
            return reply.ok(failed(
                "This server was started by a task of Code Arena's own: it takes none, so that no agent calls itself.",
            ));
        }
        let name = params["name"].as_str().unwrap_or_default();
        if name != TOOL {
            return reply.error(wire::INVALID_PARAMS, &format!("There is no tool {name:?}: the one tool is {TOOL}."));
        }
        let given = params["arguments"].as_object();
        // Told, not passed over: a caller that asks for a folder or a mode must not believe it got it.
        if let Some(other) = given.into_iter().flatten().map(|(k, _)| k).find(|k| *k != "task") {
            return reply.error(
                wire::INVALID_PARAMS,
                &format!(
                    "{TOOL} takes task alone, not {other:?}: the folder, the mode and the model are set by the person who \
                     started this server."
                ),
            );
        }
        let task = given.and_then(|a| a.get("task")).and_then(Value::as_str).map(str::trim).unwrap_or_default();
        if task.is_empty() {
            return reply.error(wire::INVALID_PARAMS, "task says what to do, in words.");
        }
        self.running.retain(|_, r| !r.thread.is_finished());
        let key = id.to_string();
        if self.running.contains_key(&key) {
            return reply.error(wire::INVALID_REQUEST, "A call with that id is at work already.");
        }
        let most = most(self.work.mode);
        if self.running.values().filter(|r| !r.over.load(Ordering::SeqCst)).count() >= most {
            let why = if most == 1 {
                "Another task is at work, and one that may change files works alone: call again once it has ended."
                    .to_string()
            } else {
                format!("{most} tasks are at work, the most there may be: call again once one has ended.")
            };
            return reply.ok(failed(&why));
        }
        let (stop, stopped) = watch::channel(false);
        let over = Arc::new(AtomicBool::new(false));
        let ending = Ending { reply, over: over.clone() };
        let progress = Progress::new(self.out.clone(), params["_meta"]["progressToken"].clone());
        let (work, out, task) = (self.work.clone(), self.out.clone(), task.to_string());
        let runtime = tokio::runtime::Handle::current();
        let thread = std::thread::Builder::new()
            .name("mcp-task".into())
            .stack_size(STACK)
            .spawn(move || runtime.block_on(work_on(&work, client, out, &task, progress, stopped, ending)));
        match thread {
            Ok(thread) => {
                self.running.insert(key, Running { stop, over, thread });
            }
            // The reply went with the thread that was not made, and is answered as it is dropped.
            Err(e) => eprintln!("The task's thread could not start: {e}"),
        }
    }

    /// Every task told to end, and waited for a while.
    async fn end(&mut self) {
        for r in self.running.values() {
            let _ = r.stop.send(true);
        }
        let end = Instant::now() + END_WAIT;
        while self.running.values().any(|r| !r.thread.is_finished()) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        session::let_go_all();
    }
}

fn client(params: &Value) -> Client {
    let form = match params["capabilities"]["elicitation"].as_object() {
        // An empty one says that it shows forms; one that names its kinds must name them.
        Some(e) => e.is_empty() || e.contains_key("form"),
        None => false,
    };
    Client { asks: form }
}

/// A result that says only why nothing came of the call: the caller's model reads it.
fn failed(why: &str) -> Value {
    json!({"content": [{"type": "text", "text": why}], "isError": true})
}

/// `notifications/progress` for a call that asked for it.
struct Progress {
    out: Out,
    token: Value,
    said: u64,
}

impl Progress {
    fn new(out: Out, token: Value) -> Progress {
        Progress { out, token, said: 0 }
    }

    /// A number that only grows, as the protocol wants it: how much is left nobody knows.
    fn say(&mut self, words: &str) {
        if self.token.is_null() {
            return;
        }
        self.said += 1;
        let params = json!({"progressToken": self.token, "progress": self.said, "message": words});
        self.out.notify("notifications/progress", params);
    }
}

/// A turn's calls, by their tools' names, on their way to the progress.
struct Tells(mpsc::UnboundedSender<String>);

impl Events for Tells {
    fn tool_start(&mut self, call: &Call<'_>) {
        let _ = self.0.send(call.name.to_string());
    }

    fn notice(&mut self, text: &str) {
        eprintln!("{text}");
    }
}

/// Resolves once the task is to end.
async fn ends(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// The turn worked on to its end, its calls told as they start; `None` when it was stopped. What it began last is told
/// too where it ends in the same moment, and always before the answer.
async fn followed<T>(
    turn: impl Future<Output = T>,
    stop: &mut watch::Receiver<bool>,
    calls: &mut mpsc::UnboundedReceiver<String>,
    progress: &mut Progress,
) -> Option<T> {
    let mut still = tokio::time::interval_at(tokio::time::Instant::now() + STILL, STILL);
    tokio::pin!(turn);
    let ended = loop {
        tokio::select! {
            biased;
            () = ends(stop) => return None,
            t = &mut turn => break t,
            Some(name) = calls.recv() => progress.say(&name),
            _ = still.tick() => progress.say("still at work"),
        }
    };
    while let Ok(name) = calls.try_recv() {
        progress.say(&name);
    }
    Some(ended)
}

/// One call: a session made for it, its task worked on, its answer given.
async fn work_on(
    work: &Work,
    client: Client,
    out: Out,
    task: &str,
    mut progress: Progress,
    mut stop: watch::Receiver<bool>,
    ending: Ending,
) {
    let mut app = work.app.clone();
    let said = Ui::capture();
    app.ui = said.ui;
    let asks = Arc::new(Asks::new(out, client.asks));
    // With somebody to ask, the agent is told so and offered its questions; else it is told that nobody answers.
    let opts = Opts { interactive: client.asks, ..work.opts.clone() };
    let made = tokio::select! {
        biased;
        () = ends(&mut stop) => return ending.none(),
        made = session::prepare(&mut app, &opts, asks.clone(), Resume::New) => made,
    };
    for line in said.lines() {
        eprintln!("{line}");
    }
    let mut p = match made {
        Ok(p) => p,
        Err(e) => {
            let mut why = crate::format_error(&e);
            if app.edition() == ca_settings::Edition::None {
                why = "Code Arena is not signed in: its person runs code-arena login in a terminal.".into();
            }
            eprintln!("{why}");
            return ending.ok(failed(&why));
        }
    };
    asks.are_of(&p.session);
    hold(&mut p, work.mode);
    let began = Instant::now();
    let (tx, mut calls) = mpsc::unbounded_channel();
    let mut tells = Tells(tx);
    let ended = {
        let turn = turn(&mut p, &app, said.ui, task, &mut tells);
        followed(turn, &mut stop, &mut calls, &mut progress).await
    };
    if ended.is_none() {
        // As Ctrl+C in the terminal: the calls it left get their result, and what the answer got to is kept.
        p.agent.close_open_calls();
        p.agent.keep_cut_answer();
    }
    keep(&app, &p, ended.as_ref(), began.elapsed());
    match &ended {
        None => ending.none(),
        Some(t) => ending.ok(result(&mut p, t)),
    }
    session::say_notices(&p.notices, said.ui);
    for line in said.lines() {
        eprintln!("{line}");
    }
    if let Some(s) = &p.sync {
        s.end_turn().await;
        s.flush(Duration::from_secs(5)).await;
    }
    crate::servers::close(&p.servers, Duration::from_secs(2)).await;
}

/// The session held to what the person started this with.
fn hold(p: &mut Prepared, mode: Mode) {
    let now = p.agent.policy.mode();
    if p.agent.policy.mode_locked().is_none() {
        p.agent.policy.lock_mode(mode, "The mode is the one code-arena mcp serve was started with.".into());
    } else if now.stricter(mode) != now {
        // A managed settings file holds a looser one than the caller was told of: the stricter of the two is kept.
        p.agent.policy.force(mode);
        p.agent.note(format!("(Code Arena: this session is in {} mode: {})", mode.name(), mode.allows()));
    }
    // A call ends with its answer: no command is left running behind it.
    p.agent.ctx.jobs = None;
    // A model that is away is waited for as long as `agent.outageWait` says, not without end: a caller that gave up
    // without a word would hold the one place for good.
    p.agent.persist = Some(false);
    // The person named a folder to the caller, not the chats they had in it, nor what is on their screen.
    let theirs = |t: &Arc<dyn ca_tools::Tool>| !["search_sessions", ca_tools::screen::NAME].contains(&&*t.def().name);
    p.agent.tools.retain(theirs);
    p.agent.deferred.retain(theirs);
    // A provider's app that is the chat's source may have this server among its own.
    p.agent.apps.env = Some(app_env(ca_agent::apps::own_env()));
    crate::session::apps_to_crew(p);
}

type Turned = Result<ca_agent::TurnOutcome, String>;

async fn turn(p: &mut Prepared, app: &App, ui: Ui, task: &str, tells: &mut Tells) -> Turned {
    crate::projects::settled(p).await;
    if let Some(why) = crate::projects::refusal(p) {
        return Err(format!("{why} {}", crate::projects::UNATTENDED));
    }
    crate::ide_memory::apply(&p.memory, &app.settings, p.agent.window.size);
    session::begin_message_turn(p, ui, task).await;
    // Another agent's words, not the person's: its `@files` are not sent.
    p.agent.persons_part = Some(String::new());
    p.agent.turn(task, tells).await.map_err(|e| e.to_string())
}

/// How the turn ended and what it used, kept with the session as a run's is.
fn keep(app: &App, p: &Prepared, turned: Option<&Turned>, took: Duration) {
    session::keep_window(app, p);
    let Ok(store) = p.store.lock() else { return };
    let ended = match turned {
        Some(Ok(_)) => session::Ended::Ok,
        Some(Err(e)) => session::Ended::Failed(e),
        None => session::Ended::Stopped,
    };
    let request = session::end_turn(&store, &p.session, ended);
    let tokens = turned.and_then(|t| t.as_ref().ok()).map(|o| o.usage).unwrap_or_default();
    let mut used = session::usage_kept(&tokens, took, &p.agent.model);
    ca_llm::metrics::take(&p.session).put(&mut used);
    session::keep_cost(p, &mut used);
    session::keep_usage(&store, &p.session, request, &used);
}

/// What the caller is given: the answer in words, with what was left out of the work, and the same as data.
fn result(p: &mut Prepared, turned: &Turned) -> Value {
    let mut refused: Vec<Refused> = match turned {
        Ok(o) => o.refused.clone(),
        Err(_) => std::mem::take(&mut p.agent.refused),
    };
    refused.extend(p.crew.lock().ok().and_then(|c| c.as_ref().map(|c| c.take_refused())).unwrap_or_default());
    let plan = p.agent.ctx.plan.get();
    // A plan lives beside the answer, which often only points at it.
    let plan = (!plan.is_empty()).then(|| session::render_plan(&plan, Ui::new(false, true)));
    said(turned, &refused, plan.as_deref(), &p.session)
}

fn said(turned: &Turned, refused: &[Refused], plan: Option<&str>, session: &str) -> Value {
    let (mut text, status) = match turned {
        Err(why) => (why.clone(), "failed"),
        Ok(o) => {
            let status = match () {
                () if !refused.is_empty() => "needs_decision",
                () if o.unfinished.is_some() => "unfinished",
                () => "completed",
            };
            (o.answer.trim().to_string(), status)
        }
    };
    if let Some(plan) = plan {
        text.push_str(&format!("\n\nThe plan:\n{plan}"));
    }
    if let Ok(o) = turned
        && let Some(why) = &o.unfinished
    {
        text.push_str(&format!("\n\nThe task is not done: {why}."));
    }
    if !refused.is_empty() {
        text.push_str("\n\nNot run, since each needs a person's yes and nobody could be asked:");
        for r in refused {
            text.push_str(&format!("\n- {} {}", r.tool, r.subject));
        }
    }
    let not_run: Vec<Value> = refused.iter().map(|r| json!({"tool": r.tool, "subject": r.subject})).collect();
    json!({
        "content": [{"type": "text", "text": text.trim()}],
        "structuredContent": {"status": status, "session": session, "not_run": not_run},
        "isError": turned.is_err(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(cwd: Option<PathBuf>, mode: Option<&str>) -> Opts {
        Opts {
            cwd,
            add_dirs: vec![],
            mode: mode.map(String::from),
            model: None,
            thinking: None,
            interactive: true,
            carry_plan: false,
            modelless: false,
            kept_account: false,
        }
    }

    #[tokio::test]
    async fn a_call_begun_as_the_turn_ends_is_told_all_the_same() {
        #[derive(Clone, Default)]
        struct Kept(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Kept {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("kept").extend(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let kept = Kept::default();
        let (out, mut written) = Out::new(kept.clone());
        let mut progress = Progress::new(out.clone(), json!("p"));
        let (tx, mut calls) = mpsc::unbounded_channel();
        let (stops, mut stop) = watch::channel(false);
        // Never waits: it is over the first time it is looked at.
        let turn = async move {
            let _ = (tx.send("read_file".to_string()), tx.send("write_file".to_string()));
            7
        };
        assert_eq!(followed(turn, &mut stop, &mut calls, &mut progress).await, Some(7));
        stops.send(true).expect("heard");
        assert_eq!(followed(async { 7 }, &mut stop, &mut calls, &mut progress).await, None);
        out.end();
        written.recv().await;
        let told = String::from_utf8(kept.0.lock().expect("kept").clone()).expect("text");
        let names: Vec<Value> = told.lines().map(|l| serde_json::from_str::<Value>(l).expect("json")).collect();
        let names: Vec<&str> = names.iter().filter_map(|v| v["params"]["message"].as_str()).collect();
        assert_eq!(names, ["read_file", "write_file"]);
    }

    #[test]
    fn a_client_can_ask_only_where_it_says_that_it_shows_forms() {
        let of = |e: Value| client(&json!({"capabilities": e})).asks;
        assert!(of(json!({"elicitation": {}})) && of(json!({"elicitation": {"form": {}, "url": {}}})));
        assert!(!of(json!({"elicitation": {"url": {}}})) && !of(json!({})) && !of(Value::Null));
    }

    #[test]
    fn the_folder_is_named_and_the_mode_is_plan_unless_the_person_says_another() {
        let dir = tempfile::tempdir().expect("dir");
        let of = |cwd: Option<PathBuf>, mode| settled(opts(cwd, mode));
        assert!(of(None, None).err().expect("refused").to_string().contains("-C FOLDER"));
        assert!(of(Some(dir.path().join("none")), None).is_err());
        assert!(of(Some(dir.path().into()), Some("free")).is_err());
        let (plan, mode) = of(Some(dir.path().into()), None).expect("made");
        assert_eq!((mode, plan.mode.as_deref(), most(mode)), (Mode::Plan, Some("plan"), MOST_READING));
        assert_eq!(tool(mode)["annotations"]["readOnlyHint"], true);
        let (_, mode) = of(Some(dir.path().into()), Some("auto-edit")).expect("made");
        assert_eq!((mode, most(mode)), (Mode::AutoEdit, 1));
        assert_eq!(tool(mode)["annotations"]["readOnlyHint"], false);
    }

    #[test]
    fn a_result_says_what_was_not_run_and_what_is_left() {
        let r = Refused { tool: "run_shell".into(), subject: "cargo test".into(), title: "Run this command?".into() };
        let o = ca_agent::TurnOutcome {
            answer: "I looked.".into(),
            unfinished: Some("two steps are open".into()),
            ..Default::default()
        };
        let v = said(&Ok(o), &[r], Some("1. Look"), "s-1");
        let text = v["content"][0]["text"].as_str().expect("text");
        for part in ["I looked.", "The plan:\n1. Look", "not done: two steps are open.", "- run_shell cargo test"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(v["structuredContent"]["status"], "needs_decision");
        assert_eq!(
            (&v["isError"], &v["structuredContent"]["not_run"][0]["tool"]),
            (&json!(false), &json!("run_shell"))
        );
        let v = said(&Err("no model".into()), &[], None, "s-1");
        assert_eq!((&v["isError"], &v["structuredContent"]["status"]), (&json!(true), &json!("failed")));
    }
}
