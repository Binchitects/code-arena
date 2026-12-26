//! The Tasks panel's side of the driver: the sub-agents a turn started, each with how it goes.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn). Before every turn it gives the session's crew a watch
//! (`ca_agent::task::Crew::watch`), which keeps each sub-agent in a book of the driver's and tells the faces of it.
//!
//! Messages:
//! - `agent_tasks` [T]: answered by `agent_tasks{items, running, most}`: the session's tasks (newest first), how
//!   many are at work and how many may work at once.
//! - `agent_task{id}` [T]: answered by `agent_task{id, …its row, prompt, tools, report, error, work}` (`work`: its
//!   steps, each a list of pieces `{kind: thinking | text | notice | tool, …}`), or `agent_task{id, error}`.
//! - `agent_task_stop{id}` [T]: the sub-agent stops where it is; answered by `agent_task_stop{id, text | error}`,
//!   and its `agent` event follows once it has.
//! - `agent_task_new{prompt, title?, assistant?, edits, key?}` [T]: a background task of the person's own, run as a
//!   sub-agent beside the session (as one of Arena's assistants, by its id, or as Code Arena's own). It reads only,
//!   or with `edits` changes files and runs commands as the session's mode allows (not in plan mode, and one such
//!   task at a time). A call that would ask waits on its job's row: the job reads waiting with its question (its
//!   `now` says it too) until `job_answer` (`ide_jobs`) allows that call once, or says no and so ends the task as
//!   failed. Answered by `agent_task_new{id, text}` once it is in the list, or `agent_task_new{error}`, each with the
//!   `key` the request gave (the PET's own, `pet:3`); its `agent` events follow, and its report reaches the agent
//!   with the person's next message.
//!
//! Event: `agent{id, call_id, title, assistant, status: working | done | failed | stopped, now, began, ms, tokens,
//! calls, model, edits, yours, mode}`, when a sub-agent begins, at each piece of its work (at most every
//! `ca_agent::task::SAY_EVERY` while it streams) and when it ends. `now` is what it is doing ("" once it ended),
//! `began` when it began (milliseconds since 1970), `ms` how long it has worked, `tokens` how full its window got,
//! `mode` the mode it works in, as its own policy says (a task of the person's, a loop's run or a plan's step is not
//! in the session's mode). `state` and `status` say `task_modes{reading, editing}`: the modes a new task would work in.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ca_agent::task::{Begun, End, Stop, SubEvent, Work};
use ca_tools::Tool;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Ctx, Rule, Shared, send};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("agent_tasks", Rule::Turn),
        ("agent_task", Rule::Turn),
        ("agent_task_stop", Rule::Turn),
        ("agent_task_new", Rule::Turn),
    ];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let book = sh.kept.of::<Book>();
        let id = m["id"].as_str().unwrap_or("");
        let reply = match crate::ide_ext::kind(m) {
            "agent_tasks" => book.with(|b| list(b, &sh.session)),
            "agent_task" => book.with(|b| detail(b, &sh.session, id)),
            "agent_task_stop" => stop_task(&book, sh.jobs.as_deref(), &sh.session, &sh.session, id),
            "agent_task_new" => {
                let mut reply = new_task(sh, m);
                // The face that asked knows its reply by the key it gave.
                if let Some(key) = m["key"].as_str() {
                    reply["key"] = json!(key);
                }
                reply
            }
            _ => return false,
        };
        send(&sh.out, reply);
        true
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        let kept = Record::of(ctx.sh);
        let watch = watch(ctx.sh.kept.of::<Book>(), ctx.sh.out.clone(), ctx.p.session.clone(), kept);
        if let Ok(mut c) = ctx.p.crew.lock()
            && let Some(crew) = c.as_mut()
        {
            crew.watch = Some(watch);
        }
    }
}

/// How many sub-agents work at once (the `task` tool's own limit).
const MOST_AT_ONCE: usize = 4;
/// The most tasks the book keeps: the oldest that ended go first.
const MOST_KEPT: usize = 200;
/// The most of a prompt, a report or a run of thinking or words kept.
const MOST_TEXT: usize = 20_000;

/// The most of a task's own name.
const MOST_TITLE: usize = 80;
/// What the ids of the person's own tasks begin with: never a model's call id.
const YOURS: &str = "yours-";

/// The sub-agents the driver heard of, in every session it ran; and who is told whether one of them works.
#[derive(Default)]
pub struct Book(Mutex<Vec<Task>>, std::sync::OnceLock<Arc<crate::ide_phone::Phones>>);

impl Book {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<Task>) -> R) -> R {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let r = f(&mut all);
        if let Some(phones) = self.1.get() {
            phones.beside(crate::ide_phone::AGENTS, all.iter().any(|t| t.status == "working"));
        }
        r
    }

    /// Whether a sub-agent works is told to `phones` from now on.
    pub(crate) fn tells(&self, phones: Arc<crate::ide_phone::Phones>) {
        let _ = self.1.set(phones);
    }
}

/// A sub-agent as the book keeps it.
pub struct Task {
    id: String,
    session: String,
    title: String,
    assistant: String,
    prompt: String,
    tools: Vec<String>,
    model: String,
    edits: bool,
    began: Instant,
    began_at: u64,
    ms: u64,
    status: &'static str,
    now: String,
    tokens: u64,
    calls: u64,
    report: String,
    error: Option<String>,
    /// Its steps, each its pieces.
    work: Vec<Vec<Value>>,
    /// Its last step's answer is complete: its calls are still that step's, its next words begin another.
    step_ended: bool,
    stop: Arc<Stop>,
    /// One of the person's own tasks, not the agent's.
    yours: bool,
    /// Its policy: the mode it works in is that policy's, while it works.
    policy: Box<ca_agent::policy::Policy>,
    /// The mode it worked in as it ended (`plan`, `auto-edit`, ...).
    mode: String,
}

impl Task {
    /// The mode it works in now (`plan`, `auto-edit`, ...): its policy's, which a session made stricter makes
    /// stricter at once; once it ended, the one it ended in.
    fn mode(&self) -> String {
        if self.status == "working" { self.policy.mode().name().to_string() } else { self.mode.clone() }
    }
}

/// Where a sub-agent's job is kept on disk as it begins and as it ends (`ide_jobs`), so that how it ended is known
/// after the IDE closed: the jobs' folder and the session's folder.
#[derive(Clone)]
struct Record {
    dir: std::path::PathBuf,
    folder: String,
}

impl Record {
    fn of(sh: &Shared) -> Record {
        Record { dir: sh.paths.jobs_dir(), folder: sh.folder.clone() }
    }

    /// The task as its job, kept.
    fn keep(&self, t: &Task) {
        crate::ide_jobs::keep(&self.dir, &job_of(t, &self.folder));
    }
}

/// A task as its job: `sub-agent:SESSION/ID`.
fn job_of(t: &Task, folder: &str) -> ca_core::job::Job {
    use ca_core::job::{Job, Kind, State};
    let state = match t.status {
        "working" => State::Running,
        "done" => State::Completed,
        "stopped" => State::Stopped,
        _ => State::Failed,
    };
    let mut j = Job::new(Kind::SubAgent, &format!("{}/{}", t.session, t.id), t.title.clone(), state);
    j.scope = ca_core::job::Scope { mode: t.mode(), folder: folder.to_string(), edits: t.edits };
    j.owner = Some(t.session.clone());
    j.started_ms = Some(t.began_at);
    if t.status != "working" {
        j.ended_ms = Some(t.began_at + t.ms);
        j.result = t.error.clone().or_else(|| (!t.report.is_empty()).then(|| report_line(&t.report)));
    } else if !t.now.is_empty() {
        j.result = Some(t.now.clone());
    }
    j
}

/// The sub-agents of every session the driver ran, as jobs.
pub(crate) fn jobs(sh: &Shared) -> Vec<ca_core::job::Job> {
    sh.kept.of::<Book>().with(|b| b.iter().map(|t| job_of(t, &sh.folder)).collect())
}

/// The mode the person's task kept as work apart `name` (`task ID`) works in, while the book has it.
pub(crate) fn mode_of_apart(sh: &Shared, name: &str) -> Option<String> {
    let id = name.strip_prefix("task ")?;
    sh.kept.of::<Book>().with(|b| b.iter().find(|t| t.id == id && t.session == sh.session).map(Task::mode))
}

/// `job_stop` of a sub-agent (`SESSION/ID`): its stop asked for. What it said, or why not.
pub(crate) fn stop_job(sh: &Shared, own: &str) -> Result<String, String> {
    let (session, id) = own.split_once('/').unwrap_or((&sh.session, own));
    let said = stop_task(&sh.kept.of::<Book>(), sh.jobs.as_deref(), &sh.session, session, id);
    match said["error"].as_str() {
        Some(e) => Err(e.to_string()),
        None => Ok(said["text"].as_str().unwrap_or("").to_string()),
    }
}

/// The watch the session's crew is given for a turn: each sub-agent's news, kept and told; its job kept on disk as
/// it begins and as it ends (not at each piece of its work).
fn watch(book: Arc<Book>, out: broadcast::Sender<String>, session: String, kept: Record) -> ca_agent::task::Watch {
    Arc::new(move |e: SubEvent| {
        let (call, turns) = match &e {
            SubEvent::Started(b) => (b.call.clone(), true),
            SubEvent::Ended { call, .. } => (call.clone(), true),
            SubEvent::Step { call, .. } => (call.clone(), false),
        };
        let event = book.with(|b| {
            let event = hear(b, &session, e);
            if turns && let Some(t) = b.iter().find(|t| t.id == call && t.session == session) {
                kept.keep(t);
            }
            event
        });
        if let Some(event) = event {
            send(&out, event);
        }
    })
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MOST_TEXT) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A sub-agent's news, put in the book; the `agent` event that tells it.
fn hear(book: &mut Vec<Task>, session: &str, e: SubEvent) -> Option<Value> {
    let call = match &e {
        SubEvent::Started(b) => b.call.clone(),
        SubEvent::Step { call, .. } | SubEvent::Ended { call, .. } => call.clone(),
    };
    match e {
        SubEvent::Started(b) => {
            // One of the person's own was put in the book as it was asked for: it keeps its name and assistant.
            let was = book.iter().position(|t| t.id == b.call && t.session == session).map(|i| book.remove(i));
            let mut t = begun(b, session);
            if let Some(was) = was.filter(|w| w.yours) {
                // What it may do is what the person said, not what its tools could (the mode refuses the rest).
                (t.title, t.assistant, t.yours, t.edits, t.began, t.began_at) =
                    (was.title, was.assistant, true, was.edits, was.began, was.began_at);
            }
            book.push(t);
            while book.len() > MOST_KEPT {
                match book.iter().position(|t| t.status != "working") {
                    Some(i) => book.remove(i),
                    None => break,
                };
            }
        }
        SubEvent::Step { work, .. } => {
            let t = book.iter_mut().find(|t| t.id == call && t.session == session)?;
            step(t, work);
        }
        SubEvent::Ended { end, .. } => {
            let t = book.iter_mut().find(|t| t.id == call && t.session == session)?;
            ended(t, end);
        }
    }
    book.iter().find(|t| t.id == call && t.session == session).map(row)
}

fn begun(b: Begun, session: &str) -> Task {
    Task {
        id: b.call,
        session: session.to_string(),
        title: b.description,
        assistant: b.name,
        prompt: cut(&b.prompt),
        tools: b.tools,
        model: b.model,
        edits: b.edits,
        began: Instant::now(),
        began_at: unix_ms(),
        ms: 0,
        status: "working",
        now: "Starting…".into(),
        tokens: 0,
        calls: 0,
        report: String::new(),
        error: None,
        work: vec![vec![]],
        step_ended: false,
        stop: b.stop,
        yours: false,
        mode: b.policy.mode().name().to_string(),
        policy: b.policy,
    }
}

/// A piece of work, put in its step: thinking and words that follow their own kind are one piece. A step's calls
/// run once its answer is complete, so the next step begins with the next thinking, words or notice.
fn step(t: &mut Task, work: Work) {
    if t.status != "working" {
        return;
    }
    t.ms = t.began.elapsed().as_millis() as u64;
    let begins = matches!(work, Work::Thinking(_) | Work::Text(_) | Work::Notice(_));
    if t.work.is_empty() || (begins && t.step_ended) {
        t.work.push(vec![]);
        t.step_ended = false;
    }
    let Some(pieces) = t.work.last_mut() else { return };
    let mut said = |kind: &str, text: String| match pieces.last_mut() {
        Some(p) if p["kind"] == kind => {
            let all = format!("{}{text}", p["text"].as_str().unwrap_or(""));
            p["text"] = json!(cut(&all));
        }
        _ => pieces.push(json!({"kind": kind, "text": cut(&text)})),
    };
    match work {
        Work::Thinking(text) => {
            said("thinking", text);
            t.now = "Thinking…".into();
        }
        Work::Text(text) => {
            said("text", text);
            t.now = "Writing…".into();
        }
        Work::Notice(text) => pieces.push(json!({"kind": "notice", "text": cut(&text)})),
        Work::ToolStart { id, name, subject } => {
            let first: String = subject.lines().next().unwrap_or("").chars().take(120).collect();
            t.now = if first.is_empty() { name.clone() } else { format!("{name} {first}") };
            pieces.push(json!({"kind": "tool", "id": id, "name": name, "subject": subject, "done": false}));
        }
        Work::ToolEnd { id, ok, text, ms } => {
            t.calls += 1;
            if let Some(p) = pieces.iter_mut().rev().find(|p| p["kind"] == "tool" && p["id"] == id.as_str()) {
                p["done"] = json!(true);
                p["ok"] = json!(ok);
                p["text"] = json!(text);
                p["ms"] = json!(ms);
            }
        }
        Work::StepEnd { tokens } => {
            t.tokens = t.tokens.max(tokens);
            t.step_ended = true;
        }
    }
}

fn ended(t: &mut Task, end: End) {
    if t.status != "working" {
        return;
    }
    t.ms = t.began.elapsed().as_millis() as u64;
    t.mode = t.mode();
    t.status = end.status;
    t.now = String::new();
    t.report = cut(&end.report);
    t.error = end.error;
    t.work.retain(|s| !s.is_empty());
}

/// A task as its row shows it, and as its `agent` event says it.
fn row(t: &Task) -> Value {
    let ms = if t.status == "working" { t.began.elapsed().as_millis() as u64 } else { t.ms };
    json!({
        "type": "agent",
        "id": t.id,
        "call_id": t.id,
        "title": t.title,
        "assistant": t.assistant,
        "status": t.status,
        "now": t.now,
        "began": t.began_at,
        "ms": ms,
        "tokens": t.tokens,
        "calls": t.calls,
        "model": t.model,
        "edits": t.edits,
        "yours": t.yours,
        "mode": t.mode(),
    })
}

/// The modes a task of the person's works in from a session in `mode`, as `state` and `status` tell the New Task
/// form: reading only, and when it may change files.
pub fn modes(mode: ca_agent::Mode) -> Value {
    json!({
        "reading": crate::loops::unattended(mode, false).name(),
        "editing": crate::loops::unattended(mode, true).name(),
    })
}

fn list(book: &[Task], session: &str) -> Value {
    let mine: Vec<&Task> = book.iter().filter(|t| t.session == session).collect();
    let items: Vec<Value> = mine
        .iter()
        .rev()
        .map(|t| {
            let mut r = row(t);
            r.as_object_mut().map(|o| o.remove("type"));
            r
        })
        .collect();
    let running = mine.iter().filter(|t| t.status == "working").count();
    json!({"type": "agent_tasks", "items": items, "running": running, "most": MOST_AT_ONCE})
}

fn detail(book: &[Task], session: &str, id: &str) -> Value {
    let Some(t) = book.iter().find(|t| t.id == id && t.session == session) else {
        return json!({"type": "agent_task", "id": id, "error": "There is no such task in this session."});
    };
    let mut v = row(t);
    v["type"] = json!("agent_task");
    v["prompt"] = json!(t.prompt);
    v["tools"] = json!(t.tools);
    v["report"] = json!(t.report);
    v["error"] = json!(t.error);
    v["work"] = json!(t.work);
    v
}

/// A task of `session` asked to stop, and the commands of the person's own task stopped with it when it is of this
/// driver's session (`own`), whose `jobs` they are: a turn's Stop does not reach them, as they are its own work.
fn stop_task(book: &Book, jobs: Option<&ca_tools::jobs::Jobs>, own: &str, session: &str, id: &str) -> Value {
    let said = book.with(|b| stop(b, session, id));
    if said.get("error").is_none()
        && session == own
        && let Some(jobs) = jobs
    {
        jobs.stop_apart(&apart(id));
    }
    said
}

/// The name of the person's task `id` as work apart: what its commands and edits are kept as.
pub(crate) fn apart(id: &str) -> String {
    format!("task {id}")
}

fn stop(book: &[Task], session: &str, id: &str) -> Value {
    match book.iter().find(|t| t.id == id && t.session == session) {
        Some(t) if t.status == "working" => {
            t.stop.ask();
            json!({"type": "agent_task_stop", "id": id, "text": format!("Stopping {}…", t.title)})
        }
        Some(_) => json!({"type": "agent_task_stop", "id": id, "error": "That task has ended already."}),
        None => json!({"type": "agent_task_stop", "id": id, "error": "There is no such task in this session."}),
    }
}

/// A task of the person's own, as they asked for it: checked, and cut to its limits.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    prompt: String,
    title: String,
    /// One of Arena's assistants, by its id.
    assistant: Option<String>,
    edits: bool,
}

fn asked_of(m: &Value) -> Result<Asked, String> {
    let prompt = m["prompt"].as_str().unwrap_or("").trim();
    if prompt.is_empty() {
        return Err("Say what the task is to do.".into());
    }
    let prompt: String = prompt.chars().take(MOST_TEXT).collect();
    let title = match m["title"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.chars().take(MOST_TITLE).collect(),
        None => {
            let first = prompt.lines().next().unwrap_or("").trim();
            match first.char_indices().nth(60) {
                Some((i, _)) => format!("{}…", first[..i].trim_end()),
                None => first.to_string(),
            }
        }
    };
    let assistant = m["assistant"].as_str().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string);
    Ok(Asked { prompt, title, assistant, edits: m["edits"] == true })
}

/// The person's own task put in the book as it was asked for, so that it is listed (and opens) before its
/// sub-agent begins, in the mode it will work in as the session's policy (`policy`) stands; or why it may not start.
fn admit(
    book: &mut Vec<Task>,
    session: &str,
    id: &str,
    asked: &Asked,
    policy: &ca_agent::policy::Policy,
) -> Result<(), String> {
    let mode = policy.mode();
    crate::loops::plan_refuses(mode, asked.edits, "a task")?;
    let mut policy = policy.clone();
    policy.force(crate::loops::unattended(mode, asked.edits));
    if asked.edits && book.iter().any(|t| t.session == session && t.yours && t.edits && t.status == "working") {
        return Err("A task of yours that may change files is at work already: one such task runs at a time.".into());
    }
    let mut t = begun(
        Begun {
            call: id.to_string(),
            name: "sub-agent".into(),
            description: asked.title.clone(),
            prompt: asked.prompt.clone(),
            tools: vec![],
            model: String::new(),
            edits: asked.edits,
            policy: Box::new(policy),
            stop: Arc::default(),
        },
        session,
    );
    t.yours = true;
    book.push(t);
    Ok(())
}

/// `agent_task_new`: the task listed, and its sub-agent begun beside the session.
fn new_task(sh: &Shared, m: &Value) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let asked = match asked_of(m) {
        Ok(a) => a,
        Err(e) => return json!({"type": "agent_task_new", "error": e}),
    };
    // The person's own task is not one of the sub-agents a message in team mode may start.
    let Some(crew) = sh.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team) else {
        return json!({"type": "agent_task_new", "error": "Sub-agents are not set up in this session."});
    };
    // The session's mode as it is now: the crew is given each change of it (`session::set_mode`).
    let mode = crew.policy.mode();
    // With when this driver began, so that one begun after it, in a session taken up again, gives no id of the
    // tasks kept from it.
    static BEGAN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let began = *BEGAN.get_or_init(crate::ide_jobs::now_ms);
    let id = format!("{YOURS}{began}-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let book = sh.kept.of::<Book>();
    if let Err(e) = book.with(|b| admit(b, &sh.session, &id, &asked, &crew.policy)) {
        return json!({"type": "agent_task_new", "error": e});
    }
    let kept = Record::of(sh);
    let r = book.with(|b| {
        let t = b.iter().find(|t| t.id == id && t.session == sh.session)?;
        kept.keep(t);
        Some(row(t))
    });
    if let Some(r) = r {
        send(&sh.out, r);
    }
    let text = format!("{} started.", asked.title);
    let run = tokio::spawn(run_own(sh.clone(), crew, id.clone(), asked, mode));
    let runs = sh.kept.of::<Runs>();
    let mut runs = runs.0.lock().unwrap_or_else(|e| e.into_inner());
    runs.retain(|r| !r.run.is_finished());
    runs.push(Run { id: id.clone(), jobs: sh.jobs.clone(), run });
    json!({"type": "agent_task_new", "id": id, "text": text})
}

/// The person's tasks begun in this driver, each with its run (`run_own`): what the IDE's end stops and waits for.
#[derive(Default)]
struct Runs(Mutex<Vec<Run>>);

struct Run {
    id: String,
    /// The jobs of the session it began in, where its commands are.
    jobs: Option<Arc<ca_tools::jobs::Jobs>>,
    run: tokio::task::JoinHandle<()>,
}

/// The IDE ends: each task of the person's still at work is stopped as its Stop stops it (what it runs with it), and
/// its run is waited for, `within` at most and then dropped, so that its commands have ended and its end is kept.
pub async fn stop_yours(sh: &Shared, within: std::time::Duration) {
    let runs = std::mem::take(&mut *sh.kept.of::<Runs>().0.lock().unwrap_or_else(|e| e.into_inner()));
    let book = sh.kept.of::<Book>();
    for r in &runs {
        let stop = book.with(|b| b.iter().find(|t| t.id == r.id && t.status == "working").map(|t| t.stop.clone()));
        if let Some(stop) = stop {
            stop.ask();
        }
        if let Some(jobs) = &r.jobs {
            jobs.stop_apart(&apart(&r.id));
        }
    }
    let end = tokio::time::Instant::now() + within;
    for mut r in runs {
        if tokio::time::timeout_at(end, &mut r.run).await.is_err() {
            r.run.abort();
            let _ = r.run.await;
            // It did not end by itself: its end is kept here.
            let kept = Record::of(sh);
            book.with(|b| {
                if let Some(t) = b.iter_mut().find(|t| t.id == r.id && t.status == "working") {
                    let error = Some("Stopped as the IDE ended.".to_string());
                    ended(t, End { status: "stopped", report: String::new(), error });
                    kept.keep(t);
                }
            });
        }
    }
}

/// The person's task at work: as their assistant (when they chose one), reading only or as far as the mode allows
/// (`loops::unattended`), its questions waiting on its job's row. Its report waits for the person's next message.
async fn run_own(sh: Shared, mut crew: ca_agent::task::Crew, id: String, asked: Asked, mode: ca_agent::Mode) {
    let book = sh.kept.of::<Book>();
    let kept = Record::of(&sh);
    let end = |status: &'static str, error: String| {
        let r = book.with(|b| {
            let t = b.iter_mut().find(|t| t.id == id && t.session == sh.session)?;
            let was = t.status;
            ended(t, End { status, report: String::new(), error: Some(error) });
            if was == "working" {
                kept.keep(t);
            }
            Some(row(t))
        });
        if let Some(r) = r {
            send(&sh.out, r);
        }
    };
    if let Some(wanted) = &asked.assistant {
        let found = match &sh.arena {
            Some(arena) => arena.assistants().await.map_err(|e| format!("Arena did not list its assistants: {e}")),
            None => Err("Sign in to Arena to work as one of its assistants.".into()),
        }
        .and_then(|list| {
            list.into_iter().find(|a| a.id == *wanted).ok_or_else(|| "Arena has no such assistant now.".to_string())
        });
        match found {
            Ok(a) => {
                if let Some(m) = a.model.filter(|m| !m.is_empty()) {
                    crew.model = m;
                }
                if let Some(t) = a.thinking.filter(|t| !t.is_empty()) {
                    crew.thinking = ca_llm::Thinking::parse(&t);
                }
                crew.system = format!(
                    "{}\n\n# You work as the person's assistant \"{}\"\n\n{}",
                    crew.system,
                    a.name,
                    a.instructions.unwrap_or_default()
                );
                book.with(|b| {
                    if let Some(t) = b.iter_mut().find(|t| t.id == id && t.session == sh.session) {
                        t.assistant = a.name.clone();
                    }
                });
            }
            Err(e) => return end("failed", e),
        }
    }
    let asked_stop = book.with(|b| b.iter().find(|t| t.id == id && t.session == sh.session).map(|t| t.stop.asked()));
    if asked_stop != Some(false) {
        return end("stopped", "Stopped by you.".into());
    }
    crew.policy.force(crate::loops::unattended(mode, asked.edits));
    let (approver, mut denied) = crate::ide_jobs::asker(&sh, job_id(&sh.session, &id), waits(&sh, &id));
    crew.approver = approver;
    crew.say = Arc::new(|_| {});
    crew.watch = Some(watch(book.clone(), sh.out.clone(), sh.session.clone(), kept.clone()));
    let mut ctx = crew.ctx.clone();
    ctx.call = Some(id.clone());
    // Its commands and edits are its own: the session's Stop and rewind leave them alone.
    ctx.owner = ca_tools::Owner::Apart(apart(&id));
    let tool = ca_agent::task::TaskTool::new(Arc::new(Mutex::new(Some(crew)))).of_the_persons_words();
    let work = tool.run(json!({"description": asked.title, "prompt": asked.prompt}), &ctx);
    tokio::pin!(work);
    let o = tokio::select! {
        biased;
        // The person said no to a call it waited on: it ends there, as failed (told first, so its own end as
        // stopped changes nothing), and so do its commands.
        Ok(why) = &mut denied => {
            end("failed", why.clone());
            let stop = book.with(|b| b.iter().find(|t| t.id == id && t.session == sh.session).map(|t| t.stop.clone()));
            if let Some(stop) = stop {
                stop.ask();
            }
            if let Some(jobs) = &sh.jobs {
                jobs.stop_apart(&apart(&id));
            }
            let _ = (&mut work).await;
            ca_tools::Output::error(why)
        }
        o = &mut work => o,
    };
    // It ended before its sub-agent began (no crew, no model): no news of it came.
    if book.with(|b| b.iter().any(|t| t.id == id && t.session == sh.session && t.status == "working")) {
        end("failed", o.text.clone());
    }
    let first = report_line(&o.text);
    if let Ok(mut q) = sh.loop_reports.lock() {
        q.push(format!("(Code Arena: your background task \"{}\" ({id}) reports:\n{})", asked.title, o.text));
    }
    if let Ok(mut q) = sh.notices.lock() {
        q.push((o.is_error, format!("Your task {} ended: {first}", asked.title)));
    }
    // The list as it ended: the last one told may have been read before (as its question was let go).
    crate::ide_jobs::changed(&sh);
}

/// The job id of `session`'s task `id`, as `job_of` makes it.
fn job_id(session: &str, id: &str) -> String {
    format!("{}:{session}/{id}", ca_core::job::Kind::SubAgent.name())
}

/// What the person's task `id` says while a call of its waits for them: its `now`, told to the faces.
fn waits(sh: &Shared, id: &str) -> crate::ide_jobs::Told {
    let (book, out, session, id) = (sh.kept.of::<Book>(), sh.out.clone(), sh.session.clone(), id.to_string());
    Box::new(move |question: Option<&str>| {
        let r = book.with(|b| {
            let t = b.iter_mut().find(|t| t.id == id && t.session == session && t.status == "working")?;
            // One line, as every `now` is: the job's `question` has it whole.
            t.now = match question {
                Some(q) => format!("Waits for you: {q}").lines().next().unwrap_or("").chars().take(120).collect(),
                None => "Working…".into(),
            };
            Some(row(t))
        });
        if let Some(r) = r {
            send(&out, r);
        }
    })
}

/// A report's first line of words, short: after the line that says who reports ("sub-agent reports (…):").
fn report_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
    if lines.peek().is_some_and(|l| l.contains(" reports (") && l.ends_with(':')) {
        lines.next();
    }
    lines.next().unwrap_or("").trim_start_matches('#').trim().chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A policy in the mode given, following no session.
    fn in_mode(mode: ca_agent::Mode) -> ca_agent::policy::Policy {
        ca_agent::policy::Policy::new(mode, ca_agent::Rules::default())
    }

    fn started(call: &str) -> SubEvent {
        SubEvent::Started(Begun {
            call: call.into(),
            name: "reviewer".into(),
            description: "Review the parser".into(),
            prompt: "Read src/parse.rs and report.".into(),
            tools: vec!["read_file".into(), "grep".into()],
            model: "qwen".into(),
            edits: false,
            policy: Box::new(in_mode(ca_agent::Mode::Plan)),
            stop: Arc::default(),
        })
    }

    fn step_of(call: &str, work: Work) -> SubEvent {
        SubEvent::Step { call: call.into(), work }
    }

    #[test]
    fn a_sub_agent_is_kept_from_its_start_to_its_end() {
        let mut b = Vec::new();
        let e = hear(&mut b, "s1", started("c1")).expect("told");
        assert_eq!(
            (e["type"].as_str(), e["status"].as_str(), e["now"].as_str()),
            (Some("agent"), Some("working"), Some("Starting…"))
        );
        assert_eq!(
            (e["title"].as_str(), e["assistant"].as_str(), e["yours"].as_bool()),
            (Some("Review the parser"), Some("reviewer"), Some(false))
        );
        hear(&mut b, "s1", step_of("c1", Work::Thinking("Let me ".into())));
        hear(&mut b, "s1", step_of("c1", Work::Thinking("look.".into())));
        // The answer is complete before its calls run.
        hear(&mut b, "s1", step_of("c1", Work::StepEnd { tokens: 3400 }));
        let e = hear(
            &mut b,
            "s1",
            step_of(
                "c1",
                Work::ToolStart { id: "r1".into(), name: "read_file".into(), subject: "src/parse.rs".into() },
            ),
        )
        .expect("told");
        assert_eq!(e["now"], "read_file src/parse.rs");
        hear(
            &mut b,
            "s1",
            step_of("c1", Work::ToolEnd { id: "r1".into(), ok: true, text: "fn parse()".into(), ms: 12 }),
        );
        hear(&mut b, "s1", step_of("c1", Work::Text("It is fine.".into())));
        let e = hear(
            &mut b,
            "s1",
            SubEvent::Ended {
                call: "c1".into(),
                end: End { status: "done", report: "It is fine.".into(), error: None },
            },
        )
        .expect("told");
        assert_eq!(
            (e["status"].as_str(), e["now"].as_str(), e["calls"].as_u64(), e["tokens"].as_u64()),
            (Some("done"), Some(""), Some(1), Some(3400))
        );
        let d = detail(&b, "s1", "c1");
        assert_eq!(d["report"], "It is fine.");
        assert_eq!(
            d["work"][0][0],
            json!({"kind": "thinking", "text": "Let me look."}),
            "thinking in a row is one piece"
        );
        assert_eq!(d["work"][0][1]["ok"], true, "a step's calls are that step's");
        assert_eq!(d["work"][1][0]["kind"], "text");
        assert_eq!(d["work"].as_array().map(Vec::len), Some(2));
        // A step after its end changes nothing.
        assert_eq!(
            hear(&mut b, "s1", step_of("c1", Work::Text("more".into()))).map(|e| e["status"].clone()),
            Some(json!("done"))
        );
        assert_eq!(detail(&b, "s1", "c1")["work"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn the_list_is_the_sessions_own_newest_first() {
        let mut b = Vec::new();
        hear(&mut b, "s1", started("c1"));
        hear(&mut b, "s2", started("c9"));
        hear(&mut b, "s1", started("c2"));
        hear(
            &mut b,
            "s1",
            SubEvent::Ended {
                call: "c1".into(),
                end: End { status: "failed", report: String::new(), error: Some("no".into()) },
            },
        );
        let l = list(&b, "s1");
        let ids: Vec<&str> = l["items"].as_array().into_iter().flatten().filter_map(|i| i["id"].as_str()).collect();
        assert_eq!(ids, ["c2", "c1"]);
        assert_eq!((l["running"].as_u64(), l["most"].as_u64()), (Some(1), Some(4)));
        assert!(l["items"][0].get("type").is_none());
        assert!(
            hear(&mut b, "s1", step_of("c9", Work::Text("x".into()))).is_none(),
            "another session's task is not this one's"
        );
        assert_eq!(detail(&b, "s1", "c9")["error"], "There is no such task in this session.");
    }

    #[test]
    fn a_task_at_work_is_stopped_once() {
        let mut b = Vec::new();
        hear(&mut b, "s1", started("c1"));
        let r = stop(&b, "s1", "c1");
        assert_eq!(r["text"], "Stopping Review the parser…");
        assert!(b[0].stop.asked());
        hear(
            &mut b,
            "s1",
            SubEvent::Ended {
                call: "c1".into(),
                end: End { status: "stopped", report: String::new(), error: Some("Stopped by you.".into()) },
            },
        );
        assert_eq!(stop(&b, "s1", "c1")["error"], "That task has ended already.");
        assert_eq!(stop(&b, "s1", "zz")["error"], "There is no such task in this session.");
    }

    #[test]
    fn a_task_of_your_own_is_asked_for_within_its_limits() {
        assert_eq!(asked_of(&json!({"prompt": "  "})), Err("Say what the task is to do.".into()));
        let a = asked_of(&json!({"prompt": "Find where the config is read.\nThen say.", "edits": true})).expect("ok");
        assert_eq!((a.title.as_str(), a.assistant, a.edits), ("Find where the config is read.", None, true));
        let long = "x".repeat(30_000);
        let a = asked_of(&json!({"prompt": long, "title": "t".repeat(100), "assistant": "a1"})).expect("ok");
        assert_eq!((a.prompt.chars().count(), a.title.chars().count()), (MOST_TEXT, MOST_TITLE));
        assert_eq!((a.assistant.as_deref(), a.edits), (Some("a1"), false));
        let a = asked_of(&json!({"prompt": "y".repeat(70)})).expect("ok");
        assert_eq!(a.title, format!("{}…", "y".repeat(60)));
    }

    #[test]
    fn a_task_of_yours_says_the_mode_it_works_in_and_the_form_is_told_the_modes_a_task_would() {
        // A yolo session's task that may change files works in auto-edit; one that reads, in plan.
        assert_eq!(modes(ca_agent::Mode::Yolo), json!({"reading": "plan", "editing": "auto-edit"}));
        assert_eq!(modes(ca_agent::Mode::Ask), json!({"reading": "plan", "editing": "ask"}));
        let mut book = Vec::new();
        let asked = Asked { title: "Tidy".into(), prompt: "Tidy it.".into(), assistant: None, edits: true };
        admit(&mut book, "s1", "yours-1", &asked, &in_mode(ca_agent::Mode::Yolo)).expect("admitted");
        assert_eq!(row(&book[0])["mode"], "auto-edit");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_a_task_of_yours_stops_its_commands_and_no_other_tasks() {
        let (book, jobs) = (Book::default(), ca_tools::jobs::Jobs::default());
        let asked = Asked { title: "Tidy".into(), prompt: "Tidy it.".into(), assistant: None, edits: false };
        book.with(|b| {
            admit(b, "s1", "yours-1", &asked, &in_mode(ca_agent::Mode::AutoEdit)).expect("admitted");
            admit(b, "s1", "yours-2", &asked, &in_mode(ca_agent::Mode::AutoEdit)).expect("admitted");
        });
        let d = tempfile::tempdir().expect("temp");
        let sleep = |id: &str| {
            let owner = ca_tools::Owner::Apart(apart(id));
            jobs.start("sleep", "sh", &["-c".into(), "sleep 30".into()], d.path(), &[], false, &owner).expect("start")
        };
        let (mine, other) = (sleep("yours-1"), sleep("yours-2"));
        // Of another session: nothing of this one's stops.
        assert!(stop_task(&book, Some(&jobs), "s1", "s2", "yours-1")["error"].is_string());
        assert!(jobs.info(mine).expect("info").running);
        assert!(stop_task(&book, Some(&jobs), "s1", "s1", "yours-1")["error"].is_null());
        assert!(jobs.wait(mine, std::time::Duration::from_secs(10)).await);
        assert!(jobs.info(mine).expect("info").stopped);
        assert!(jobs.info(other).expect("info").running, "another task's command runs on");
        // One that ended already stops nothing.
        book.with(|b| b[1].status = "done");
        assert!(stop_task(&book, Some(&jobs), "s1", "s1", "yours-2")["error"].is_string());
        assert!(jobs.info(other).expect("info").running);
        jobs.stop_all();
    }

    #[test]
    fn every_row_says_the_mode_its_sub_agent_works_in_from_its_first_event() {
        // A loop's run in a yolo session works in auto-edit, a plan's research step in plan: not the session's mode.
        let mut b = Vec::new();
        for (call, mode, name) in
            [("loop-run", ca_agent::Mode::AutoEdit, "auto-edit"), ("c1-step-1", ca_agent::Mode::Plan, "plan")]
        {
            let SubEvent::Started(mut begun) = started(call) else { unreachable!() };
            begun.policy = Box::new(in_mode(mode));
            let e = hear(&mut b, "s1", SubEvent::Started(begun)).expect("told");
            assert_eq!(e["mode"], name, "{call}");
        }
        assert_eq!(job_of(&b[0], "/w").scope.mode, "auto-edit", "and its job says it");
    }

    #[test]
    fn a_working_tasks_row_says_the_mode_in_force_now_and_an_ended_one_the_mode_it_ended_in() {
        use ca_agent::Mode;
        let live = ca_agent::LiveMode::new(Mode::Yolo);
        let mut session = in_mode(Mode::Yolo);
        session.follow(live.clone());
        let mut b = Vec::new();
        // Yours, that may change files: forced to auto-edit, made stricter by the session at once, never looser.
        let edits = Asked { prompt: "Fix it.".into(), title: "Fix".into(), assistant: None, edits: true };
        admit(&mut b, "s1", "yours-1", &edits, &session).expect("admitted");
        // The model's sub-agent: in the session's mode, whichever it is.
        let SubEvent::Started(mut begun) = started("c1") else { unreachable!() };
        begun.policy = Box::new(session.clone());
        hear(&mut b, "s1", SubEvent::Started(begun)).expect("told");
        let modes = |b: &[Task]| {
            b.iter()
                .map(|t| (row(t)["mode"].as_str().unwrap_or("").to_string(), job_of(t, "/w").scope.mode))
                .collect::<Vec<_>>()
        };
        let both = |a: &str, c: &str| vec![(a.to_string(), a.to_string()), (c.to_string(), c.to_string())];
        assert_eq!(modes(&b), both("auto-edit", "yolo"));
        live.set(Mode::Ask);
        assert_eq!(modes(&b), both("ask", "ask"));
        live.set(Mode::Yolo);
        assert_eq!(modes(&b), both("auto-edit", "yolo"));
        // Ended in plan: it says plan from then on, whatever the session's mode.
        live.set(Mode::Plan);
        hear(
            &mut b,
            "s1",
            SubEvent::Ended { call: "c1".into(), end: End { status: "done", report: "Done.".into(), error: None } },
        );
        live.set(Mode::Yolo);
        assert_eq!(modes(&b), both("auto-edit", "plan"));
    }

    #[test]
    fn one_task_of_yours_that_may_change_files_runs_at_a_time_and_none_in_plan_mode() {
        let mut b = Vec::new();
        let edits = Asked { prompt: "Fix it.".into(), title: "Fix".into(), assistant: None, edits: true };
        let reads = Asked { edits: false, ..edits.clone() };
        assert!(
            admit(&mut b, "s1", "yours-1", &edits, &in_mode(ca_agent::Mode::Plan))
                .expect_err("refused")
                .starts_with("Not in plan mode")
        );
        assert!(admit(&mut b, "s1", "yours-1", &reads, &in_mode(ca_agent::Mode::Plan)).is_ok());
        assert!(admit(&mut b, "s1", "yours-2", &edits, &in_mode(ca_agent::Mode::AutoEdit)).is_ok());
        assert!(
            admit(&mut b, "s1", "yours-3", &edits, &in_mode(ca_agent::Mode::Ask))
                .expect_err("refused")
                .contains("one such task runs at a time")
        );
        assert!(admit(&mut b, "s2", "yours-4", &edits, &in_mode(ca_agent::Mode::Ask)).is_ok());
        assert!(admit(&mut b, "s1", "yours-5", &reads, &in_mode(ca_agent::Mode::Ask)).is_ok());
        let r = row(&b[1]);
        assert_eq!(
            (r["status"].as_str(), r["yours"].as_bool(), r["edits"].as_bool()),
            (Some("working"), Some(true), Some(true))
        );
        b[1].status = "done";
        assert!(admit(&mut b, "s1", "yours-6", &edits, &in_mode(ca_agent::Mode::Ask)).is_ok());
    }

    #[test]
    fn a_task_of_yours_keeps_its_name_and_assistant_once_its_sub_agent_begins() {
        let mut b = Vec::new();
        let asked = Asked { prompt: "Read it.".into(), title: "Mine".into(), assistant: None, edits: false };
        admit(&mut b, "s1", "yours-1", &asked, &in_mode(ca_agent::Mode::Ask)).expect("ok");
        b[0].assistant = "Reviewer".into();
        let e = hear(&mut b, "s1", started("yours-1")).expect("told");
        assert_eq!(b.len(), 1);
        assert_eq!(
            (e["title"].as_str(), e["assistant"].as_str(), e["yours"].as_bool(), e["model"].as_str()),
            (Some("Mine"), Some("Reviewer"), Some(true), Some("qwen"))
        );
        // The agent's own sub-agent is not the person's.
        assert_eq!(hear(&mut b, "s1", started("c9")).expect("told")["yours"], false);
        assert_eq!(report_line("\n  Found it: src/a.rs:3\nmore"), "Found it: src/a.rs:3");
        assert_eq!(report_line("sub-agent reports (Mine, 1 steps):\n## What I found\nmore"), "What I found");
        let mut b = Vec::new();
        let reads = Asked { prompt: "Read it.".into(), title: "Mine".into(), assistant: None, edits: false };
        admit(&mut b, "s1", "yours-2", &reads, &in_mode(ca_agent::Mode::Ask)).expect("ok");
        let mut s = started("yours-2");
        if let SubEvent::Started(b) = &mut s {
            b.edits = true;
        }
        assert_eq!(hear(&mut b, "s1", s).expect("told")["edits"], false);
    }
}
