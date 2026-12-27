//! `code-arena ide`: the session in a window of its own. The server (ca-server) serves the page and its live stream;
//! this drives the session from what the page sends, and sends the page what the turn does: the answer as it is
//! written, each tool call, the questions it asks (a card in the thread), and how the turn ended.
//!
//! This is the driver's one loop and its own messages (the session's state, a turn, its questions, the model,
//! the mode, a setting). Everything else the IDE asks is an area's, in a file of its own: `ide_ext` says how an
//! area joins the loop, and what becomes of a message that comes while a turn runs.
//!
//! `quit` (the window's Exit, its close, a face that ends the IDE) and the faces' messages ending both end the
//! driver as a handshake: the turn is stopped as Stop stops it, what the session and the areas started is stopped,
//! what Arena lacks of the session is sent, then `bye` says the window may go.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ca_agent::{Answer, Approver, Call, Events, Question};
use ca_tools::Output;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::app::App;
use crate::ide_chat::replay::Replay;
use crate::ide_chat::times::{Times, TurnTimes};
use crate::ide_ext::{self, Ctx, Driver, Kept, Later, Rule, Sent, Shared, TurnEnd, send};
use crate::ide_files::Side;
use crate::ide_phone::question::{From, Whole};
use crate::ide_phone::{self, Phones};
use crate::phone::passes::Refused;
use crate::session::{self, Opts, Prepared, Resume};

/// The driver's own messages, each with what becomes of it while a turn runs (`ide_ext`'s turn rules). Those
/// answered at once are the turn's own (`answer`, `stop`, `skip`, a message sent meanwhile) and what needs the
/// session's handles only.
pub const MESSAGES: &[(&str, Rule)] = &[
    ("hello", Rule::Turn),
    ("state", Rule::Turn),
    ("send", Rule::Turn),
    ("answer", Rule::Turn),
    ("stop", Rule::Turn),
    ("skip", Rule::Turn),
    ("quit", Rule::Turn),
    ("stop_job", Rule::Turn),
    ("job_output", Rule::Turn),
    ("themes", Rule::Turn),
    ("keep_view_state", Rule::Turn),
    ("workbench_mode", Rule::Turn),
    ("older", Rule::Turn),
    ("context", Rule::Latest),
    ("model", Rule::Queue),
    ("thinking", Rule::Queue),
    ("team", Rule::Queue),
    ("mode", Rule::Turn),
    ("set_setting", Rule::Queue),
    ("compact", Rule::Refuse("compact the conversation")),
    ("rewind", Rule::Refuse("go back to an earlier question")),
    ("again", Rule::Refuse("ask again")),
];

/// The licence this program is offered under, and its text (the About box).
const LICENSE_NAME: &str = "MIT";
const LICENSE_TEXT: &str = include_str!("../../../LICENSE");

/// What one tool result shows in the page at most.
const SHOWN_RESULT: usize = 4000;

/// The questions that wait for the person: the turn's, shown as cards in the thread and settled by `answer{id}`,
/// and those of the jobs at work beside it (a background task's, a loop's run's), each with its job's id and
/// settled by `job_answer{id}` (`ide_jobs`). A turn's end lets go of its own questions, not the jobs'.
#[derive(Default)]
pub(crate) struct Asks {
    waiting: Mutex<HashMap<u64, Waits>>,
    next: AtomicU64,
    /// The oldest that waits, by the name a phone knows it by.
    first: tokio::sync::watch::Sender<Option<String>>,
}

/// A question that waits: where its answer goes, and for a job's, the job and what it asks.
struct Waits {
    tx: oneshot::Sender<Answer>,
    job: Option<JobQuestion>,
    /// What is asked, with nothing left out: for a phone, which allows that and nothing else.
    whole: Arc<Whole>,
}

/// What a job waits to be told: the job's id, its question (with Laya's reading of a command), and the arguments
/// of the call, as the turn's card shows them.
#[derive(Clone)]
pub(crate) struct JobQuestion {
    pub job: String,
    pub question: String,
    pub arguments: Value,
    /// Of an edit, the first lines it would change.
    pub change: Vec<String>,
}

impl Asks {
    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Waits>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The next question's number: one count for every sort of question, so that no two have the same.
    fn number(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// A question put, the turn's or a job's: its number, and where its answer comes.
    pub(crate) fn put(&self, job: Option<JobQuestion>, whole: Arc<Whole>) -> (u64, oneshot::Receiver<Answer>) {
        let id = self.number();
        let (tx, rx) = oneshot::channel();
        self.held().insert(id, Waits { tx, job, whole });
        self.changed();
        (id, rx)
    }

    /// Another question may be the oldest that waits now: who watches is told when it is.
    fn changed(&self) {
        let held = self.held();
        let first = held.iter().min_by_key(|(n, _)| **n).map(|(n, w)| w.whole.id(*n));
        self.first.send_if_modified(|was| {
            let other = *was != first;
            if other {
                *was = first;
            }
            other
        });
    }

    pub(crate) fn watch(&self) -> tokio::sync::watch::Receiver<Option<String>> {
        self.first.subscribe()
    }

    /// The question that waits by the name a phone knows it by, and its number.
    pub(crate) fn whole(&self, id: &str) -> Option<(u64, Arc<Whole>)> {
        let n = id.rsplit_once(':')?.1.parse().ok()?;
        self.held().get(&n).filter(|w| w.whole.id(n) == id).map(|w| (n, w.whole.clone()))
    }

    /// The jobs' questions that wait, the oldest first: each by its number and the name a phone knows it by.
    pub(crate) fn jobs(&self) -> Vec<(u64, String)> {
        let held = self.held();
        let mut all: Vec<_> = held.iter().filter(|(_, w)| w.job.is_some()).map(|(n, w)| (*n, w.whole.id(*n))).collect();
        all.sort_unstable();
        all
    }

    /// A phone's answer to the question it knows as `id`, whose string had the SHA-256 `of`: taken when that is the
    /// question that waits under this name now, looked at and settled in one step. Its number, and its job's id.
    pub(crate) fn answered(&self, id: &str, yes: bool, of: &str) -> Result<(u64, Option<String>), Refused> {
        let gone = || Refused::new("gone", "It is not asked any more.");
        let n = id.rsplit_once(':').and_then(|(_, n)| n.parse().ok()).ok_or_else(gone)?;
        let mut held = self.held();
        let w = held.get(&n).filter(|w| w.whole.id(n) == id).ok_or_else(gone)?;
        match w.whole.was_told() {
            Some(told) if told.of == of => {
                if yes && w.whole.computer_only() {
                    return Err(crate::ide_phone::question::at_the_computer());
                }
                if yes && told.cut {
                    return Err(Refused::new(
                        "too_long",
                        "The phone was not shown all of it: allow it on the computer.",
                    ));
                }
            }
            _ => return Err(Refused::new("changed", "Another question waits by that name now.")),
        }
        let w = held.remove(&n).ok_or_else(gone)?;
        drop(held);
        self.changed();
        w.tx.send(if yes { Answer::Yes } else { Answer::No }).map_err(|_| gone())?;
        Ok((n, w.job.map(|q| q.job)))
    }

    /// The turn's question `id` answered; false when none of the turn's waits by that number.
    fn settle(&self, id: u64, answer: Answer) -> bool {
        let mut held = self.held();
        if held.get(&id).is_none_or(|w| w.job.is_some()) {
            return false;
        }
        let w = held.remove(&id);
        drop(held);
        self.changed();
        w.is_some_and(|w| w.tx.send(answer).is_ok())
    }

    /// Job `job`'s question `id` answered: what it asked. None when the job waits on no question by that number (a
    /// late or repeated answer), so it never settles a later question of the same job.
    pub(crate) fn settle_job(&self, job: &str, id: u64, answer: Answer) -> Option<String> {
        let mut held = self.held();
        if !held.get(&id).is_some_and(|w| w.job.as_ref().is_some_and(|q| q.job == job)) {
            return None;
        }
        let w = held.remove(&id)?;
        drop(held);
        self.changed();
        w.tx.send(answer).ok()?;
        w.job.map(|q| q.question)
    }

    /// Question `id` let go: its asking ended another way.
    pub(crate) fn forget(&self, id: u64) {
        self.held().remove(&id);
        self.changed();
    }

    /// The turn's questions let go (each reads no); the jobs' wait on.
    fn end_turn(&self) {
        self.held().retain(|_, w| w.job.is_some());
        self.changed();
    }

    /// What job `job` waits to be told while it waits, and the question's number to answer it by.
    pub(crate) fn question(&self, job: &str) -> Option<(u64, JobQuestion)> {
        self.held().iter().find_map(|(id, w)| w.job.as_ref().filter(|q| q.job == job).map(|q| (*id, q.clone())))
    }
}

/// The turn's questions, as cards in the page's thread; the first page to answer decides.
struct PageApprover {
    out: broadcast::Sender<String>,
    asks: Arc<Asks>,
    /// The agent's own questions, answered by `question_answer` (`ide_question`).
    questions: Arc<crate::ide_question::Questions>,
    /// The running turn's clock: the time a question waits is the person's.
    times: Arc<TurnTimes>,
    /// Tells a person who is away that a question waits.
    notices: Arc<crate::ide_notify::Notices>,
    phones: Arc<Phones>,
}

#[async_trait::async_trait]
impl Approver for PageApprover {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let (id, rx) = self.asks.put(None, Whole::of(q, From::Turn, self.phones.on()));
        // The running turn's own question (not a background sub-agent's): its time is the person's.
        let turns = crate::ide_chat::times::turns_own();
        if turns {
            self.times.ask(std::time::Instant::now(), true);
        }
        send(&self.out, ask_message(id, q));
        let _told = self.notices.waits();
        let mut taken_back = TakenBack { approver: self, id, why: q.withdrawn, answered: false, turns };
        // A turn stopped (its questions dropped) answers no.
        let answer = rx.await.unwrap_or(Answer::No);
        taken_back.answered = true;
        Some(answer)
    }

    async fn question(&self, q: &ca_agent::ask_person::Asking<'_>) -> ca_agent::ask_person::Reply {
        let id = self.asks.number();
        let _told = self.notices.waits();
        let _asking = self.phones.asking();
        self.questions.ask(id, q, &self.out, &self.times).await
    }

    fn shows_questions(&self) -> bool {
        true
    }
}

/// A card that waits: taken back when the mode changed to one that refuses its call (its asking dropped with why),
/// closed in every face with that reason. A turn stopped closes its cards at its end, as before.
struct TakenBack<'a> {
    approver: &'a PageApprover,
    id: u64,
    why: Option<&'a std::sync::OnceLock<String>>,
    answered: bool,
    /// The running turn's own question: its wait ends with it, however it ends.
    turns: bool,
}

impl Drop for TakenBack<'_> {
    fn drop(&mut self) {
        if self.turns {
            self.approver.times.ask(std::time::Instant::now(), false);
        }
        if self.answered {
            return;
        }
        if let Some(why) = self.why.and_then(|w| w.get()) {
            self.approver.asks.forget(self.id);
            send(&self.approver.out, json!({"type": "answered", "id": self.id, "answer": "mode", "why": why}));
        }
    }
}

/// What the session is working through: its plan, its goal, its jobs (the bars above the box), and what the
/// areas add. From the session's handles, so it is said while a turn runs too.
pub(crate) fn tasks(sh: &Shared) -> Value {
    let plan = sh.plan.get();
    let goals = sh.goals.get();
    let jobs: Vec<Value> = sh
        .jobs
        .as_ref()
        .map(|j| j.list())
        .unwrap_or_default()
        .into_iter()
        .map(|j| {
            let status = if j.running {
                "running"
            } else if j.stopped {
                "stopped"
            } else {
                "ended"
            };
            json!({"id": j.id, "command": j.command, "running": j.running, "exit": j.exit, "background": j.background,
                   "status": status, "started_ms": j.started_ms, "ended_ms": j.ended_ms})
        })
        .collect();
    let mut v = json!({
        "type": "tasks",
        "plan": if plan.steps.is_empty() { Value::Null } else { serde_json::to_value(&plan).unwrap_or(Value::Null) },
        "goal": goals.current.as_ref().map(|g| json!({"text": g.text, "status": g.status, "turns": g.turns})),
        "waiting": goals.next.len(),
        "jobs": jobs,
    });
    ide_ext::tasks(sh, &mut v);
    v
}

/// What the turn does, as the page reads it.
struct PageEvents {
    out: broadcast::Sender<String>,
    /// The session's handles, for the bars (none while the conversation is compacted: nothing of theirs changes).
    tasks: Option<Shared>,
    /// Since when the model thinks (none: it does not now), and how long it thought before in this step.
    thinking: Option<std::time::Instant>,
    thought_ms: u64,
    /// How full the window is after the step that ends next: said with its `step_end`.
    window: Option<Value>,
    /// The turn's clock, told when a call runs (none with no session's handles).
    times: Option<Arc<TurnTimes>>,
    /// How long each tool's calls ran in the turn, for the Metrics view's slowest tools.
    tool_times: crate::ide_metrics::ToolTimes,
    /// What the turn has written so far and how fast, for the live line (said only for the session's own turn: not
    /// for a compaction's summary).
    live: crate::ide_metrics::Live,
    says_live: bool,
    /// Who decided each call that has not ended ([`said_by`]), said with its end.
    decided: HashMap<String, Value>,
}

impl PageEvents {
    fn new(out: broadcast::Sender<String>, tasks: Option<Shared>) -> Self {
        let times = tasks.as_ref().map(|sh| sh.kept.of::<TurnTimes>());
        let has_session = tasks.is_some();
        PageEvents {
            out,
            tasks,
            thinking: None,
            thought_ms: 0,
            window: None,
            times,
            tool_times: Default::default(),
            live: Default::default(),
            says_live: has_session,
            decided: HashMap::new(),
        }
    }

    /// A call began (`true`) or ended: the turn's clock is told.
    fn call_runs(&self, on: bool) {
        if let Some(t) = &self.times {
            t.call(std::time::Instant::now(), on);
        }
    }

    /// The model's thinking gave way (to its words, a call, the step's or the turn's end): the faces are told how
    /// long it thought in this step in all (each step has its own thinking block), and whether it was cut short (Skip
    /// thinking, or the turn stopped).
    fn thought_ends(&mut self, stopped: bool) {
        if let Some(since) = self.thinking.take() {
            self.thought_ms += since.elapsed().as_millis() as u64;
            let skipped = self.tasks.as_ref().is_some_and(|sh| sh.skip.asked());
            send(&self.out, json!({"type": "thought", "ms": self.thought_ms, "cut_short": skipped || stopped}));
        }
    }

    /// Words of the answer or of its thinking came: the live line is said when it is time.
    fn written(&mut self, delta: &str) {
        if !self.says_live {
            return;
        }
        if let Some(line) = self.live.words(std::time::Instant::now(), delta.chars().count()) {
            send(&self.out, line);
        }
    }

    /// The writing stopped (a call, a question, the step's end): the live line's speed ends.
    fn stopped_writing(&mut self) {
        if let Some(line) = self.live.pause() {
            send(&self.out, line);
        }
    }

    /// How a call ended, kept for the thread a face asks for again in this run.
    fn keep(&self, id: &str, fact: Fact) {
        if let Some(sh) = &self.tasks {
            sh.kept.of::<CallFacts>().keep(&sh.session, id, fact);
        }
    }

    /// Who decided a call that ends: put in its end, and kept as [`PageEvents::keep`] keeps how it ended.
    fn say_decided(&mut self, id: &str, end: &mut Value) {
        let Some(said) = self.decided.remove(id) else { return };
        if let Some(sh) = &self.tasks {
            sh.kept.of::<CallFacts>().keep_decided(&sh.session, id, &said);
        }
        end["by"] = said;
    }

    /// What a call was asked about as it was said, kept for the thread a face asks for again (and, at the turn's
    /// end, with its result).
    fn said_subject(&self, call: &Call<'_>) {
        if let Some(sh) = &self.tasks {
            sh.kept.of::<CallFacts>().keep_subject(&sh.session, call.id, call.subject);
        }
    }

    /// The same for a question, which may be about a tool a `run_code` program called under the program's call's
    /// id: kept only where nothing is kept for that id yet (a call asked about before it starts).
    fn asked_subject(&self, call: &Call<'_>) {
        if let Some(sh) = &self.tasks {
            sh.kept.of::<CallFacts>().keep_subject_first(&sh.session, call.id, call.subject);
        }
    }
}

/// What a turn used as the faces show it under its answer, and as the session keeps it: the tokens read (and how
/// many of them from the cache) and written, how long it took (`ms`, of which the calls ran `tools_ms` and the
/// person was waited for `wait_ms`; the rest is the model's) and on which model. Its cost is added when the
/// person wrote the model's price (`session::keep_cost`). A turn stopped or failed says its time and no tokens.
fn usage(u: &ca_llm::Usage, ms: u64, times: &Times, model: &str) -> Value {
    json!({"prompt": u.prompt, "cached": u.cached, "completion": u.completion, "ms": ms,
           "tools_ms": times.tools.as_millis() as u64, "wait_ms": times.wait.as_millis() as u64, "model": model})
}

/// What one argument of a call shows in the page at most (a file written whole is long).
const SHOWN_ARGUMENT: usize = 8000;

/// A result as the page shows it: its start, and whether the rest was cut.
/// The lines that mark text from outside are the model's alone: without them a server's rows are shown as a table still.
fn shown_result(text: &str) -> (String, bool) {
    let text = ca_tools::untrusted::bare(text);
    (text.chars().take(SHOWN_RESULT).collect(), text.chars().count() > SHOWN_RESULT)
}

/// A call's arguments as the page shows them: each text's start, a longer one ending in "…".
pub(crate) fn shown_arguments(v: &Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > SHOWN_ARGUMENT => {
            Value::String(s.chars().take(SHOWN_ARGUMENT).chain(std::iter::once('…')).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(shown_arguments).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), shown_arguments(v))).collect()),
        other => other.clone(),
    }
}

/// The question the page shows as a card: the call, its first line, what "always" would spare (null: it asks every
/// time), Laya's reading (null: none), and how a command waits; for an edit also what it would change (`change`),
/// worked out from the whole of its arguments.
fn ask_message(id: u64, q: &Question<'_>) -> Value {
    let mut v = json!({"type": "ask", "id": id, "tool": q.tool, "subject": q.subject, "title": q.title,
           "arguments": shown_arguments(q.arguments), "always": q.always, "risk": q.risk,
           "timeless": q.timeless, "background": q.background});
    if let Some(change) = crate::ask_change::told(q, q.workspace) {
        v["change"] = change;
    }
    v
}

/// A call as the page is told of it: its id, its name, what it is about and what it was asked with.
fn said_call(kind: &str, call: &Call<'_>) -> Value {
    json!({"type": kind, "id": call.id, "name": call.name, "subject": call.subject,
           "arguments": shown_arguments(call.arguments)})
}

/// How a call ended: whether it gave a result, how long it ran, and the faces' word for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fact {
    ok: bool,
    ms: u64,
    status: &'static str,
    /// How a run_code call ran (or would have): safe or full, as its arguments said once the person's default was
    /// put in. `None` for every other call.
    safe: Option<bool>,
}

/// Whether a call is a run_code call that runs safe, as the arguments it ran with (the person's default put in) say.
fn ran_safe_as(call: &Call<'_>) -> Option<bool> {
    (call.name == ca_agent::code_mode::RUN_CODE).then(|| call.arguments["safe"].as_bool()).flatten()
}

/// Who let a call run or refused it, as the faces and the lines of `--output stream-json` are told: a fixed word, and
/// the words a person reads.
pub(crate) fn said_by(d: &ca_agent::Decided) -> Value {
    json!({"word": d.word(), "words": d.line()})
}

/// How the calls of this run ended, and what each was asked about, by session and call id. The session's store keeps
/// a call's arguments and its result's text only, so a thread read back after a start says of a call only that it
/// has a result; what it was about is kept with its result at the turn's end when its arguments alone do not say it
/// (a browser call's page address, put in when it was asked).
/// What [`CallFacts::keep_kept`] adds to a result at its turn's end is kept too.
#[derive(Default)]
struct CallFacts {
    ended: Mutex<HashMap<(String, String), Fact>>,
    subjects: Mutex<HashMap<(String, String), String>>,
    /// Who decided each ([`said_by`]).
    decided: Mutex<HashMap<(String, String), Value>>,
}

impl CallFacts {
    /// The most calls remembered: past it the oldest run's are forgotten with the rest.
    const MOST: usize = 4000;

    fn put<T>(map: &Mutex<HashMap<(String, String), T>>, session: &str, id: &str, value: T) {
        if let Ok(mut all) = map.lock() {
            if all.len() >= Self::MOST {
                all.clear();
            }
            all.insert((session.to_string(), id.to_string()), value);
        }
    }

    fn keep(&self, session: &str, id: &str, fact: Fact) {
        Self::put(&self.ended, session, id, fact);
    }

    fn of(&self, session: &str, id: &str) -> Option<Fact> {
        self.ended.lock().ok().and_then(|all| all.get(&(session.to_string(), id.to_string())).copied())
    }

    fn keep_decided(&self, session: &str, id: &str, said: &Value) {
        Self::put(&self.decided, session, id, said.clone());
    }

    fn decided(&self, session: &str, id: &str) -> Option<Value> {
        self.decided.lock().ok().and_then(|all| all.get(&(session.to_string(), id.to_string())).cloned())
    }

    fn keep_subject(&self, session: &str, id: &str, subject: &str) {
        Self::put(&self.subjects, session, id, subject.to_string());
    }

    /// As [`Self::keep_subject`], where none is kept for the call yet: a question asked under a call's id that is not
    /// about the call itself (a tool a `run_code` program called) leaves the call's own.
    fn keep_subject_first(&self, session: &str, id: &str, subject: &str) {
        let kept = self.subjects.lock().is_ok_and(|all| all.contains_key(&(session.to_string(), id.to_string())));
        if !kept {
            self.keep_subject(session, id, subject);
        }
    }

    fn subject(&self, session: &str, id: &str) -> Option<String> {
        self.subjects.lock().ok().and_then(|all| all.get(&(session.to_string(), id.to_string())).cloned())
    }

    /// The turn ended: how each of its run_code calls ran (`details.safe`), and how each call that did not end well
    /// ended (`details.status`: refused, denied or failed), are kept with the call's result in the session, so that a
    /// thread read back after a start draws it as it was drawn live.
    fn keep_kept(sh: &Shared, store: &Mutex<ca_session::Store>) {
        if let Ok(store) = store.lock() {
            sh.kept.of::<CallFacts>().keep_in(&sh.session, &store);
        }
    }

    /// What [`CallFacts::keep_kept`] keeps, of `session`'s last page in `store`.
    fn keep_in(&self, session: &str, store: &ca_session::Store) {
        let Ok(page) = store.page(session, 1, None) else { return };
        for m in &page.messages {
            let Some(fact) = m.message.tool_call_id.as_deref().and_then(|id| self.of(session, id)) else { continue };
            let mut fields = serde_json::Map::new();
            if let Some(safe) = fact.safe {
                fields.insert("safe".into(), json!(safe));
            }
            if !fact.ok {
                fields.insert("status".into(), json!(fact.status));
                fields.insert("ms".into(), json!(fact.ms));
            }
            if !fields.is_empty() {
                let _ = store.merge_details(session, m.seq, &fields);
            }
        }
    }
}

/// A kept call as it is read with the session's tools: its name and arguments mended, and what they say it is about.
fn read_call(call: &ca_llm::ToolCall, tools: &[ToolOf], schemas: &[(String, Value)]) -> Read {
    match ca_agent::mend::mend(&call.name, &call.arguments, schemas) {
        Ok(m) => {
            let subject =
                tools.iter().find(|(n, _, _)| *n == m.name).map(|(_, _, t)| t.subject(&m.args)).unwrap_or_default();
            Read { name: m.name, arguments: m.args, subject }
        }
        Err(_) => Read {
            name: call.name.clone(),
            arguments: ca_agent::mend::parse_args(&call.arguments, &mut vec![]).unwrap_or(Value::Null),
            subject: String::new(),
        },
    }
}

/// A kept step's calls with what each was asked about, where that is known: from its result's details in the
/// session, else from this run; else what its arguments say stays.
fn add_subjects(
    calls: &mut [Value],
    after: &[ca_session::Stored],
    details: &HashMap<i64, Value>,
    of_run: &dyn Fn(&str) -> Option<String>,
) {
    for c in calls {
        let id = c["id"].as_str().unwrap_or("").to_string();
        let result = after.iter().find(|m| m.message.tool_call_id.as_deref() == Some(id.as_str()));
        let kept = result.and_then(|r| details.get(&r.seq)).and_then(|d| d["subject"].as_str().map(str::to_string));
        // A run_code call's is its program, marked as it was asked: one without the mark was a tool its program
        // called (kept so before that was told apart). Only its program is taken: the mark kept_calls put, as it
        // ran, stays.
        use ca_agent::code_mode::{FULL_MARK, RUN_CODE, SAFE_MARK, without_mark};
        let code = c["name"] == RUN_CODE;
        let its_own = |s: &String| !code || s.starts_with(SAFE_MARK) || s.starts_with(FULL_MARK);
        let Some(subject) = kept.filter(its_own).or_else(|| of_run(&id).filter(its_own)) else { continue };
        if code {
            let shown = c["subject"].as_str().unwrap_or("");
            let mark = [SAFE_MARK, FULL_MARK].into_iter().find(|m| shown.starts_with(m)).unwrap_or("");
            c["subject"] = json!(format!("{mark}{}", without_mark(&subject)));
        } else {
            c["subject"] = json!(subject);
        }
    }
}

/// A kept step's calls with who decided each (`by`), where that is known: as the session kept it with the call's
/// result at its turn's end, else from this run. A session of an older version says nothing of it.
fn add_decided(
    calls: &mut [Value],
    after: &[ca_session::Stored],
    details: &HashMap<i64, Value>,
    of_run: &dyn Fn(&str) -> Option<Value>,
) {
    for c in calls {
        let id = c["id"].as_str().unwrap_or("");
        let result = after.iter().find(|m| m.message.tool_call_id.as_deref() == Some(id));
        let kept = result
            .and_then(|r| details.get(&r.seq))
            .filter(|d| d["by"].is_string() && d["by_words"].is_string())
            .map(|d| json!({"word": d["by"], "words": d["by_words"]}));
        if let Some(said) = kept.or_else(|| of_run(id)) {
            c["by"] = said;
        }
    }
}

/// The turn ended: what each of its calls was asked about is kept with its result, where its arguments alone would
/// not say it again.
fn keep_subjects(sh: &Shared, store: &Mutex<ca_session::Store>) {
    let (facts, tools) = (sh.kept.of::<CallFacts>(), sh.kept.of::<Tools>().all());
    if let Ok(store) = store.lock() {
        keep_subjects_in(&store, &sh.session, &facts, &tools);
    }
}

fn keep_subjects_in(store: &ca_session::Store, session: &str, facts: &CallFacts, tools: &[ToolOf]) {
    let schemas: Vec<(String, Value)> = tools.iter().map(|(n, s, _)| (n.clone(), s.clone())).collect();
    let Ok(page) = store.page(session, 1, None) else { return };
    for (at, m) in page.messages.iter().enumerate() {
        for call in &m.message.tool_calls {
            let Some(said) = facts.subject(session, &call.id) else { continue };
            if read_call(call, tools, &schemas).subject == said {
                continue;
            }
            let result =
                page.messages[at + 1..].iter().find(|r| r.message.tool_call_id.as_deref() == Some(call.id.as_str()));
            if let Some(r) = result {
                let mut fields = serde_json::Map::new();
                fields.insert("subject".into(), json!(said));
                let _ = store.merge_details(session, r.seq, &fields);
            }
        }
    }
}

/// A call as it ran: its tool's name, what it was asked with and what it is about (the model's own words for the
/// first two are mended before a call runs).
struct Read {
    name: String,
    arguments: Value,
    subject: String,
}

/// Whether a `run_shell` command ended well, as its result's head says (`ca_tools::shell`): "Exit code 0" did,
/// another code, a signal or its time limit did not; none for a result with no such head (a job started, which ran
/// well as a call).
fn shell_ended_well(content: &str) -> Option<bool> {
    let head = content.lines().next().unwrap_or("");
    if let Some(code) = head.strip_prefix(ca_tools::EXIT_CODE) {
        return Some(code.split(':').next().map(str::trim) == Some("0"));
    }
    (head == "Ended by a signal" || head.starts_with("Stopped after ")).then_some(false)
}

/// The calls of a kept answer's step, as the faces show them: each with what it was asked with, its result's start
/// (the message after it that answers its id) and, for a call of this run, how it ended. `details` are the kept
/// messages' (by their place in the session).
fn kept_calls(
    step: &ca_llm::Message,
    after: &[ca_session::Stored],
    read: &dyn Fn(&ca_llm::ToolCall) -> Read,
    fact: &dyn Fn(&str) -> Option<Fact>,
    details: &HashMap<i64, Value>,
) -> Vec<Value> {
    step.tool_calls
        .iter()
        .map(|call| {
            let Read { name, mut arguments, mut subject } = read(call);
            let kept = after.iter().find(|m| {
                m.message.role == ca_llm::Role::Tool && m.message.tool_call_id.as_deref() == Some(call.id.as_str())
            });
            let result = kept.map(|m| &m.message);
            // A run_code call is marked as it ran, as this run or the session kept it (refused, denied or failed
            // too; a hook may have changed `safe`), before what the model asked; for a session kept before that
            // was, and a call without `safe` (the person's default ran it), safe only where its result's last line
            // says.
            if name == ca_agent::code_mode::RUN_CODE {
                use ca_agent::code_mode::{FULL_MARK, SAFE_MARK, ran_safe, without_mark};
                let asked = arguments["safe"].as_bool();
                let known = fact(&call.id)
                    .and_then(|f| f.safe)
                    .or_else(|| kept.and_then(|m| details.get(&m.seq)).and_then(|d| d["safe"].as_bool()));
                let ran = known.or(asked).or_else(|| result.is_some_and(|r| ran_safe(&r.content)).then_some(true));
                // The subject already has the mark the model asked for: only that one is taken off.
                let program = if asked.is_some() { without_mark(&subject) } else { subject.as_str() };
                subject = match ran {
                    Some(true) => format!("{SAFE_MARK}{program}"),
                    Some(false) => format!("{FULL_MARK}{program}"),
                    None => program.to_string(),
                };
                if let (Some(safe), Some(args)) = (known, arguments.as_object_mut()) {
                    args.insert("safe".into(), json!(safe));
                }
            }
            let mut v = json!({
                "id": call.id,
                "name": name,
                "subject": subject,
                "arguments": shown_arguments(&arguments),
                "done": result.is_some(),
            });
            if let Some(r) = result {
                let (text, cut) = shown_result(&r.content);
                v["text"] = json!(text);
                v["cut"] = json!(cut);
                let made = crate::ide_media::made(&r.content);
                if !made.is_empty() {
                    v["media"] = json!(made);
                }
                // How it ended as the session kept it at its turn's end ([`CallFacts::keep_kept`]): only a call that
                // did not end well says.
                let kept_end = kept
                    .and_then(|m| details.get(&m.seq))
                    .filter(|d| matches!(d["status"].as_str(), Some("denied" | "failed")));
                if let Some(f) = fact(&call.id) {
                    v["ok"] = json!(f.ok);
                    v["ms"] = json!(f.ms);
                    v["status"] = json!(f.status);
                } else if let Some(d) = kept_end {
                    v["ok"] = json!(false);
                    v["ms"] = json!(d["ms"].as_u64().unwrap_or(0));
                    v["status"] = d["status"].clone();
                } else if r.content.starts_with(ca_agent::SAID_NO) {
                    v["ok"] = json!(false);
                    v["status"] = json!("denied");
                } else if r.content.starts_with(ca_agent::NOT_ENDED) {
                    // Its turn was stopped, or Code Arena closed, before it ended: not a call that ran well.
                    v["ok"] = json!(false);
                    v["status"] = json!("skipped");
                } else if name == "run_shell"
                    && let Some(ok) = shell_ended_well(&r.content)
                {
                    // A command read back after a restart: how it ended is the head its result begins with.
                    v["ok"] = json!(ok);
                    v["status"] = json!(if ok { "done" } else { "failed" });
                }
            }
            v
        })
        .collect()
}
impl Events for PageEvents {
    fn text(&mut self, delta: &str) {
        self.thought_ends(false);
        send(&self.out, json!({"type": "text", "delta": delta}));
        self.written(delta);
    }
    fn reasoning(&mut self, delta: &str) {
        self.thinking.get_or_insert_with(std::time::Instant::now);
        send(&self.out, json!({"type": "reasoning", "delta": delta}));
        self.written(delta);
    }
    fn notice(&mut self, text: &str) {
        // A message sent meanwhile, read at this step: `took_in` first, and the notice marked with its number.
        let mut v = json!({"type": "notice", "text": text});
        if let Some(id) = self.tasks.as_ref().and_then(|sh| crate::ide_chat::queue::read(sh, text)) {
            v["took_in"] = json!(id);
        }
        send(&self.out, v);
    }
    fn tool_waiting(&mut self, call: &Call<'_>) {
        self.thought_ends(false);
        self.stopped_writing();
        self.asked_subject(call);
        send(&self.out, said_call("tool_waiting", call));
    }
    fn tool_decided(&mut self, call: &Call<'_>, decided: &ca_agent::Decided) {
        self.decided.insert(call.id.to_string(), said_by(decided));
    }
    fn tool_files(&mut self, call: &Call<'_>, files: &[ca_tools::Touched]) {
        if let Some(sh) = &self.tasks {
            crate::ide_diffs::Diffs::files(sh, call, files);
        }
    }
    fn tool_start(&mut self, call: &Call<'_>) {
        self.thought_ends(false);
        self.stopped_writing();
        self.call_runs(true);
        self.said_subject(call);
        if let Some(sh) = &self.tasks {
            crate::ide_diffs::Diffs::begin(sh, call);
        }
        send(&self.out, said_call("tool_start", call));
    }
    fn tool_end(&mut self, call: &Call<'_>, output: &Output, took: std::time::Duration) {
        self.call_runs(false);
        let (text, cut) = shown_result(&output.text);
        let (ok, ms) = (!output.is_error, took.as_millis() as u64);
        let status = if ok { "done" } else { "failed" };
        self.keep(call.id, Fact { ok, ms, status, safe: ran_safe_as(call) });
        self.tool_times.add(call.name, ms);
        let mut m = json!({"type": "tool_end", "id": call.id, "name": call.name, "subject": call.subject, "ok": ok,
                           "text": text, "cut": cut, "ms": ms, "status": status});
        // What it made, found in its whole result: the result is cut for the window, the files' names are not.
        let made = crate::ide_media::made(&output.text);
        if !made.is_empty() {
            m["media"] = json!(made);
        }
        if let Some(sh) = &self.tasks {
            for (field, value) in crate::ide_diffs::Diffs::end(sh, call, output) {
                m[field] = value;
            }
        }
        self.say_decided(call.id, &mut m);
        send(&self.out, m);
        // The plan, a goal's check or a job changed with it: the bars are told at once.
        if matches!(
            call.name,
            "plan" | "run_steps" | "checklist_check" | "goal_check" | "run_shell" | "command_output" | "stop_command"
        ) && let Some(sh) = &self.tasks
        {
            send(&self.out, tasks(sh));
        }
    }
    fn tool_not_run(&mut self, call: &Call<'_>, why: &str, denied: bool) {
        if let Some(sh) = &self.tasks {
            crate::ide_diffs::Diffs::not_run(sh, call);
        }
        // A call that never began ends all the same: the faces show it with why it did not run.
        let (text, cut) = shown_result(why);
        let status = if denied { "denied" } else { "failed" };
        self.keep(call.id, Fact { ok: false, ms: 0, status, safe: ran_safe_as(call) });
        self.said_subject(call);
        let mut m = said_call("tool_end", call);
        for (key, value) in [("ok", json!(false)), ("text", json!(text)), ("cut", json!(cut)), ("ms", json!(0))] {
            m[key] = value;
        }
        m["status"] = json!(status);
        self.say_decided(call.id, &mut m);
        send(&self.out, m);
    }
    fn tool_progress(&mut self, id: &str, progress: f64, total: Option<f64>, message: &str) {
        send(
            &self.out,
            json!({"type": "tool_progress", "id": id, "progress": progress, "total": total, "message": message}),
        );
    }
    fn step_window(&mut self, used: u64, size: u64, compact_at: Option<u64>) {
        let mut w = json!({"used": used, "size": size, "compact_at": compact_at});
        // Whose window it is: the model that answers, whichever is chosen meanwhile.
        if let Some(sh) = &self.tasks {
            for k in ["model", "from"] {
                w[k] = sh.was.context[k].clone();
            }
        }
        self.window = Some(w);
    }
    fn steps_compacted(&mut self, summary: &str, steps: usize) {
        send(&self.out, json!({"type": "steps_compacted", "summary": summary, "steps": steps}));
    }
    fn step_end(&mut self) {
        self.thought_ends(false);
        self.stopped_writing();
        // The next step thinks from nothing: its block says its own time, not the turn's.
        self.thought_ms = 0;
        let mut v = json!({"type": "step_end"});
        if let Some(w) = self.window.take() {
            v["context"] = w;
        }
        send(&self.out, v);
    }
}

/// The manual's Code Arena page in the Arena signed in to (the help links to it); none without an Arena.
fn manual(arena: Option<&str>) -> Value {
    arena.map(|url| json!(format!("{}/help/code-arena", url.trim_end_matches('/')))).unwrap_or(Value::Null)
}

/// What this edition does not have, each with why: the commands and the settings that need Farzan Arena.
fn locked(edition: ca_settings::Edition) -> Value {
    let names = crate::edition::NEEDS_ARENA.iter().filter_map(|c| Some((*c, crate::edition::locked(edition, c)?)));
    let settings = crate::edition::SETTINGS_NEED_ARENA
        .iter()
        .filter_map(|k| Some((*k, crate::edition::setting_locked(edition, k)?)));
    Value::Object(names.chain(settings).map(|(name, why)| (name.to_string(), json!(why))).collect())
}

/// What a kept request is shown with beyond its words: what was kept with it when it was sent (its `details`: the
/// words as typed, its quote, the files sent with it, the skill it ran), whether it is a note of Code Arena's own,
/// and whether it was sent while an answer was written and read at its next step (a request that is not the first
/// of its turn).
fn question_details(v: &mut Value, first: bool, details: Option<&Value>) {
    let note = session::is_note(v["text"].as_str().unwrap_or(""));
    if let Some(o) = details.and_then(Value::as_object) {
        for (k, f) in o {
            if !matches!(k.as_str(), "role" | "text" | "turn" | "q" | "tools") {
                v[k] = f.clone();
            }
        }
    }
    if note {
        v["note"] = json!(true);
        let shown = crate::pr_watch::shown(v["text"].as_str().unwrap_or("")).into_owned();
        v["text"] = json!(shown);
    } else if !first {
        v["taken_in"] = json!(true);
    }
}

/// The skill a request ran: its name, when what the model was sent is a skill's instructions for `/NAME`.
fn skill_of(typed: &str, message: &str) -> Option<String> {
    let name = typed.strip_prefix('/')?.split_whitespace().next()?;
    message.starts_with(&format!("Use the skill {name}:")).then(|| name.to_string())
}

/// The session's tools, as a kept call is read with them (its name and arguments mended, what it is about): taken
/// at each `state` and at each turn's start, so a page of the thread asked for while a turn holds the session is
/// read the same.
#[derive(Default)]
struct Tools(Mutex<Vec<ToolOf>>);

/// A tool by its name, with its parameters' schema.
type ToolOf = (String, Value, Arc<dyn ca_tools::Tool>);

impl Tools {
    fn take_from(&self, p: &Prepared) {
        let all = p
            .agent
            .tools
            .iter()
            .chain(p.agent.deferred.iter())
            .map(|t| {
                let d = t.def();
                (d.name, d.parameters, t.clone())
            })
            .collect();
        if let Ok(mut g) = self.0.lock() {
            *g = all;
        }
    }

    fn all(&self) -> Vec<ToolOf> {
        self.0.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

/// The turns a page of the thread holds at most (the last ones in `state`, those before in `older`).
const PAGE_TURNS: i64 = 30;

/// A page of the session's thread as the faces draw it: the messages of the turns before `before_turn` (the last
/// ones when none), with how many turns come before them and the first turn they hold.
#[cfg(test)]
fn thread_page(
    store: &ca_session::Store,
    session: &str,
    before_turn: Option<i64>,
    tools: &[ToolOf],
    facts: &CallFacts,
    of_run: &dyn Fn(&str) -> Option<Value>,
) -> (Vec<Value>, i64, i64) {
    let (messages, earlier, first, _) = thread_page_told(store, session, before_turn, tools, facts, of_run);
    (messages, earlier, first)
}

/// [`thread_page`], and how many of the page's messages could not be read (left out, never changed in the store).
fn thread_page_told(
    store: &ca_session::Store,
    session: &str,
    before_turn: Option<i64>,
    tools: &[ToolOf],
    facts: &CallFacts,
    of_run: &dyn Fn(&str) -> Option<Value>,
) -> (Vec<Value>, i64, i64, usize) {
    thread_page_of(store, session, PAGE_TURNS, before_turn, tools, facts, of_run)
}

/// A page of at most `turns` turns of any session's thread, from the store alone: with no driver that runs it, a call's
/// name, end and change are told as they were kept, and its subject where that was. Then how many turns come before the
/// page, the turn it begins with, and how many messages could not be read. For a phone (`phone/threads.rs`).
#[allow(dead_code)]
pub(crate) fn kept_page(
    store: &ca_session::Store,
    session: &str,
    turns: i64,
    before_turn: Option<i64>,
) -> (Vec<Value>, i64, i64, usize) {
    thread_page_of(store, session, turns, before_turn, &[], &CallFacts::default(), &|_| None)
}

fn thread_page_of(
    store: &ca_session::Store,
    session: &str,
    turns: i64,
    before_turn: Option<i64>,
    tools: &[ToolOf],
    facts: &CallFacts,
    of_run: &dyn Fn(&str) -> Option<Value>,
) -> (Vec<Value>, i64, i64, usize) {
    let questions = session::questions_in(store, session).unwrap_or_default();
    let numbers: HashMap<i64, usize> = questions.iter().map(|(n, seq, _)| (*seq, *n)).collect();
    let schemas: Vec<(String, Value)> = tools.iter().map(|(n, s, _)| (n.clone(), s.clone())).collect();
    let read = |call: &ca_llm::ToolCall| read_call(call, tools, &schemas);
    let fact = |id: &str| facts.of(session, id);
    let subject_of_run = |id: &str| facts.subject(session, id);
    let decided_in_run = |id: &str| facts.decided(session, id);
    let Ok(page) = store.page(session, turns, before_turn) else { return (Vec::new(), 0, 1, 0) };
    let from = page.messages.first().map_or(0, |m| m.seq);
    let used = store.usages(session, from).unwrap_or_default();
    let rated = store.ratings(session, from).unwrap_or_default();
    let details = page.messages.first().and_then(|m| store.details(session, m.seq).ok()).unwrap_or_default();
    let (seqs, mut messages): (Vec<i64>, Vec<Value>) = page
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| !matches!(m.message.role, ca_llm::Role::System))
        .map(|(at, m)| {
            let mut v = json!({
                "role": m.message.role,
                "text": m.message.content,
                "tools": m.message.tool_calls.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
                "turn": m.turn,
                "q": numbers.get(&m.seq),
            });
            if let Some(r) = m.message.reasoning.as_deref().filter(|r| !r.is_empty()) {
                v["reasoning"] = json!(r);
            }
            if let Some(u) = used.get(&m.seq) {
                v["usage"] = u.clone();
            }
            if let Some(r) = rated.get(&m.seq) {
                v["rating"] = r.clone();
            }
            // Each call with what the session kept of it, beside their names (which stay as they were).
            if !m.message.tool_calls.is_empty() {
                let after = &page.messages[at + 1..];
                let mut calls = kept_calls(&m.message, after, &read, &fact, &details);
                add_subjects(&mut calls, after, &details, &subject_of_run);
                add_decided(&mut calls, after, &details, &decided_in_run);
                crate::ide_diffs::add_kept(&mut calls, after, &details, of_run);
                v["tool_calls"] = json!(calls);
            }
            if m.message.role == ca_llm::Role::User {
                let first = at == 0 || page.messages[at - 1].turn != m.turn;
                question_details(&mut v, first, details.get(&m.seq));
                // A note's turn that is no question (a job's end, a goal's next turn) is part of the answer of the
                // question before it (0: before the first).
                if v["note"] == true && v["q"].is_null() {
                    v["within"] = json!(questions.partition_point(|(_, seq, _)| *seq < m.seq));
                }
            }
            (m.seq, v)
        })
        .unzip();
    turn_ends_last(&mut messages);
    // What the latest compaction covers, and its mark.
    if let Ok(Some((through, summary))) = store.last_compaction(session) {
        let after_q = crate::ide_chat::compaction::after_q(&numbers, through);
        let mark = crate::ide_chat::compaction::Mark { through, after_q, summary };
        crate::ide_chat::compaction::mark(&mut messages, &seqs, &mark, before_turn.is_none());
    }
    (messages, page.turns_before, page.first_turn, page.skipped)
}

/// How each turn ended (`ended`, `error`), kept with its request, said with the turn's last message instead: where
/// the faces draw it. The time of a turn the model said nothing in, kept with its request too (`usage`), goes with
/// it.
fn turn_ends_last(messages: &mut [Value]) {
    for i in 0..messages.len() {
        let Some(ended) = messages[i].as_object_mut().and_then(|o| o.remove("ended")) else { continue };
        let error = messages[i].as_object_mut().and_then(|o| o.remove("error"));
        let used = if messages[i]["role"] == "user" {
            messages[i].as_object_mut().and_then(|o| o.remove("usage"))
        } else {
            None
        };
        let turn = messages[i]["turn"].clone();
        let last = (i..messages.len()).take_while(|&j| messages[j]["turn"] == turn).last().unwrap_or(i);
        messages[last]["ended"] = ended;
        if let Some(e) = error.filter(|e| !e.is_null()) {
            messages[last]["error"] = e;
        }
        if let Some(u) = used {
            match (i..=last).rev().find(|&j| messages[j]["role"] == "assistant") {
                Some(j) if messages[j].get("usage").is_none() => messages[j]["usage"] = u,
                Some(_) => {}
                None => messages[last]["usage"] = u,
            }
        }
    }
}

/// The folder's look kept last, written off the loop; why it was not, said.
fn write_look(sh: &Shared) {
    let (kept, out) = (sh.kept.clone(), sh.out.clone());
    tokio::task::spawn_blocking(move || {
        if let Err(e) = crate::ide_view_state::write_kept(&kept) {
            ide_ext::say(&out, &e);
        }
    });
}

/// What was said of the messages a session kept that could not be read: by session, how many (said again only when
/// more are found).
#[derive(Default)]
struct Unreadable(Mutex<HashMap<String, usize>>);

/// Says once, in plain words, that some of a session's messages could not be shown (they are kept as they were).
fn told_unreadable(sh: &Shared, session: &str, skipped: usize) {
    if skipped == 0 {
        return;
    }
    let kept = sh.kept.of::<Unreadable>();
    let Ok(mut said) = kept.0.lock() else { return };
    if said.get(session).is_some_and(|n| *n >= skipped) {
        return;
    }
    said.insert(session.to_string(), skipped);
    let words = if skipped == 1 {
        "1 message of this session could not be shown: the rest is. It is still kept as it was.".to_string()
    } else {
        format!(
            "{skipped} messages of this session could not be shown: the rest are. They are still kept as they were."
        )
    };
    ide_ext::say(&sh.out, &words);
}

/// The answer to `older` when the earlier turns could not be read: no messages, and why (the page may ask again).
fn older_failed(before: Option<i64>) -> Value {
    json!({"type": "older", "messages": [], "error": "The earlier messages could not be read just now.",
           "before_turn": before})
}

/// An earlier page of the thread (`older{before_turn}`), read off the loop: `older{messages, earlier, first_turn,
/// before_turn}`.
/// A reply with `error` instead carries no messages: the page lets go and may ask again.
fn older(sh: &Shared, m: &Value) {
    let (sh, before) = (sh.clone(), m["before_turn"].as_i64());
    tokio::task::spawn_blocking(move || {
        let tools = sh.kept.of::<Tools>().all();
        let facts = sh.kept.of::<CallFacts>();
        let Ok(store) = sh.store.lock() else {
            // The page waits for its answer: a failed one lets it ask again.
            send(&sh.out, older_failed(before));
            return;
        };
        let of_run = |id: &str| crate::ide_diffs::Diffs::of(&sh, &sh.session, id);
        let (messages, earlier, first, skipped) =
            thread_page_told(&store, &sh.session, before, &tools, &facts, &of_run);
        drop(store);
        told_unreadable(&sh, &sh.session, skipped);
        send(
            &sh.out,
            json!({"type": "older", "messages": messages, "earlier": earlier, "first_turn": first,
                   "before_turn": before}),
        );
    });
}

/// The session as a page that just connected needs it: who and where, and its last turns.
pub(crate) fn state(p: &Prepared, app: &App, sh: &Shared, running: bool) -> Value {
    let tools = sh.kept.of::<Tools>();
    tools.take_from(p);
    let facts = sh.kept.of::<CallFacts>();
    let (messages, earlier, first_turn, skipped) = p
        .store
        .lock()
        .ok()
        .map(|s| {
            let of_run = |id: &str| crate::ide_diffs::Diffs::of(sh, &p.session, id);
            thread_page_told(&s, &p.session, None, &tools.all(), &facts, &of_run)
        })
        .unwrap_or((Vec::new(), 0, 1, 0));
    told_unreadable(sh, &p.session, skipped);
    let mut v = json!({
        "type": "state",
        "session": p.session,
        "folder": p.folder,
        "root": p.agent.ctx.workspace.root().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        "terminals": cfg!(unix),
        // The terminals' shell by its name, for their tabs ("bash", "zsh").
        "shell": crate::ide_files::default_shell_name(app.settings.env().get("SHELL")),
        "branch": ca_agent::instructions::git_branch(p.agent.ctx.workspace.root()),
        "theme": theme(app),
        "model": p.agent.model,
        "mode": p.agent.policy.mode().name(),
        "task_modes": crate::ide_agents::modes(p.agent.policy.mode()),
        "thinking": thinking_name(&p.agent.thinking),
        "team": p.team.is_some(),
        "models": sh.models.as_slice(),
        "context": context(p),
        "edition": app.edition().name(),
        "version": ca_core::VERSION,
        // The About box: the licence, the source, where the log is kept, and the help's link to the manual.
        "license": LICENSE_NAME,
        "license_text": LICENSE_TEXT,
        "source": ca_core::SOURCE,
        "log": crate::log::path().map(|f| f.display().to_string()),
        "manual": manual(app.connection.url.as_deref()),
        "locked": locked(app.edition()),
        "running": running,
        "messages": messages,
        // How many turns come before those, for 'Show earlier' (`older{before_turn: first_turn}`).
        "earlier": earlier,
        "first_turn": first_turn,
    });
    // When the running turn began, so a face that comes while it runs counts its time from there, and the driver's
    // clock now (`now`), so the face counts the time since on its own clock.
    if running && let Some(at) = sh.kept.of::<TurnTimes>().began_at() {
        v["turn_started_at"] = json!(at);
        v["now"] = json!(crate::ide_jobs::now_ms());
    }
    crate::ide_view_state::put(&sh.kept, &app.paths.data, p.agent.ctx.workspace.root(), &mut v);
    ide_ext::state(sh, Some(p), &mut v);
    v
}

pub fn thinking_name(t: &ca_llm::Thinking) -> String {
    match t {
        ca_llm::Thinking::Default => "default".into(),
        ca_llm::Thinking::Off => "off".into(),
        ca_llm::Thinking::Level(l) => l.clone(),
    }
}

/// How full the window is: the ring in the status line.
fn context(p: &Prepared) -> Value {
    crate::ide_chat::context::window(p)
}

/// What fills the next request, by kind and its biggest messages: the Context panel.
fn context_detail(p: &Prepared) -> Value {
    let b = p.agent.context_breakdown();
    let w = &p.agent.window;
    let kinds = [
        ("Instructions", b.system),
        ("Tools", b.tools),
        ("Your messages", b.you),
        ("Answers", b.answers),
        ("Tool results", b.tool_results),
        ("Notes", b.notes),
    ];
    let mut v = json!({
        "type": "context_detail",
        "context": context(p),
        "kinds": kinds.iter().map(|(k, c)| json!({"kind": k, "tokens": w.tokens(*c)})).collect::<Vec<_>>(),
        "biggest": b.biggest.iter().map(|(at, role, chars, start)| json!({"at": at, "role": role, "tokens": w.tokens(*chars), "start": start})).collect::<Vec<_>>(),
    });
    crate::ide_chat::context::detail(p, &mut v);
    v
}

/// A setting changed from the page: checked as the schema says (its kind, where it may be set, the edition's
/// locks), kept in the person's settings.json or one of the project's two (`layer`), for every language or in one
/// language's own block (`language`), and read again. `null` takes it out (its default). The session takes what
/// bears on its permissions at once (`session::settings_changed`, also for a file changed meanwhile): the file, and
/// what to tell the person when a change could not take effect.
pub fn keep_setting(
    app: &mut App,
    p: &mut Prepared,
    key: &str,
    value: &Value,
    layer: ca_settings::Layer,
    language: Option<&str>,
) -> Result<(PathBuf, Option<String>), String> {
    keep_setting_as(app, p, key, value, layer, language, false)
}

/// As [`keep_setting`]; `mode_kept`: the session's mode is not taken from the file (agent.mode set while a turn ran,
/// in force since).
fn keep_setting_as(
    app: &mut App,
    p: &mut Prepared,
    key: &str,
    value: &Value,
    layer: ca_settings::Layer,
    language: Option<&str>,
    mode_kept: bool,
) -> Result<(PathBuf, Option<String>), String> {
    let root = p.agent.ctx.workspace.root().to_path_buf();
    let Some(setting) = ca_settings::schema::find(key) else {
        return Err(format!("there is no setting {key}"));
    };
    if let Some(why) = crate::edition::setting_locked(app.edition(), key) {
        return Err(why);
    }
    if let Some(why) = app.settings.managed_lock(key) {
        return Err(why);
    }
    if layer != ca_settings::Layer::User && !setting.for_project() {
        return Err(format!("{key} is yours alone: a project's settings cannot set it"));
    }
    if let Some(id) = language {
        if !setting.for_language() {
            return Err(format!("{key} cannot be set for one language"));
        }
        if !crate::ide_settings::language_id(id) {
            return Err(format!("{id} is no language's id"));
        }
    }
    if !value.is_null() && !setting.accepts(value) {
        return Err(format!("{key} does not take {value}"));
    }
    let files = crate::ide_settings::Files::of(&app.paths, &root);
    let file = files.layer(layer).to_path_buf();
    let done = if value.is_null() {
        ca_settings::settings::forget_for(&file, language, key)
    } else {
        ca_settings::settings::keep_for(&file, language, key, value)
    };
    done.map_err(|e| match e.to_string() {
        said if said.contains(&file.display().to_string()) => said,
        said => format!("{}: {said}", file.display()),
    })?;
    let now = files.read(&app.settings);
    let before = std::mem::replace(&mut app.settings, now);
    Ok((file, session::settings_changed(p, app, &before, Some(layer), mode_kept)))
}

/// The colour theme chosen (`workbench.colorTheme`; empty: the system's light or dark).
fn theme(app: &App) -> String {
    app.settings.string(&ca_settings::schema::COLOR_THEME).unwrap_or_default()
}

/// What the status line shows, without the thread (after a turn, or a change: the page keeps its thread).
pub(crate) fn status(p: &Prepared, sh: &Shared) -> Value {
    let mut v = json!({"type": "status", "model": p.agent.model, "mode": p.agent.policy.mode().name(),
           "task_modes": crate::ide_agents::modes(p.agent.policy.mode()),
           "thinking": thinking_name(&p.agent.thinking), "team": p.team.is_some(), "context": context(p), "running": false,
           "branch": ca_agent::instructions::git_branch(p.agent.ctx.workspace.root())});
    ide_ext::status(sh, Some(p), &mut v);
    v
}

/// On a `set_setting` of agent.mode kept for the turn's end: the mode it put in force at once.
const MODE_LIVE: &str = "_mode_live";
/// And the mode in force before it, for a write that fails at the turn's end.
const MODE_WAS: &str = "_mode_was";

/// agent.mode set from Settings while a turn runs: refused as `keep_setting` would refuse it, before anything is in
/// force (it is the person's own, for every language, one of the setting's words or none for its default). The mode
/// to put in force at once; none where a flag or the environment sets the mode for this run, as the file's value
/// does not change it then.
fn mode_set_meanwhile(m: &Value, sh: &Shared) -> Result<Option<ca_agent::Mode>, String> {
    use ca_settings::schema::MODE;
    let key = MODE.key;
    if let Some(why) = crate::edition::setting_locked(sh.edition, key) {
        return Err(why);
    }
    if let Some(why) = sh.settings.managed_lock(key) {
        return Err(why);
    }
    if matches!(m["where"].as_str(), Some("project" | "workspace")) {
        return Err(format!("{key} is yours alone: a project's settings cannot set it"));
    }
    if m["lang"].is_string() {
        return Err(format!("{key} cannot be set for one language"));
    }
    let value = if m["value"].is_null() { MODE.default_value() } else { m["value"].clone() };
    if !MODE.accepts(&value) {
        return Err(format!("{key} does not take {value}"));
    }
    if matches!(
        sh.settings.resolve(&MODE).1,
        ca_settings::settings::Source::Flag | ca_settings::settings::Source::Env(_)
    ) {
        return Ok(None);
    }
    Ok(value.as_str().and_then(ca_agent::Mode::parse))
}

/// The mode chosen while a turn runs: in force from the turn's next call, in the crew and the sub-agents at work too (a
/// question that waits is decided again), for this session only. Every face is told by a `status` as the turn's
/// own: the model and the thinking as last chosen (one chosen meanwhile waits in `later` for the turn's end), the rest
/// as the turn began, and the window is left out (each step says it, and whose it is).
fn mode_now(sh: &Shared, out: &broadcast::Sender<String>, mode: ca_agent::Mode, later: &ide_ext::Later) {
    if let Some(why) = sh.mode.as_ref().and_then(|l| l.locked()) {
        send(out, json!({"type": "setting_refused", "key": ca_settings::schema::MODE.key, "error": why}));
        return;
    }
    // Before it is in force, so that no step of the turn reads in it what a phone sent in the one before.
    if mode == ca_agent::Mode::Yolo {
        crate::ide_chat::queue::in_yolo(sh);
    }
    if let Some(live) = &sh.mode {
        live.set(mode);
    }
    if let Ok(mut c) = sh.crew.lock()
        && let Some(c) = c.as_mut()
    {
        c.policy.set_mode(mode);
    }
    let model = later.latest("model").and_then(|m| m["model"].as_str()).filter(|n| !n.is_empty());
    let thinking =
        later.latest("thinking").map(|m| thinking_name(&ca_llm::Thinking::parse(m["level"].as_str().unwrap_or(""))));
    let team = later.latest("team").map(|m| m["on"] == true).unwrap_or(sh.was.team);
    let mut v = json!({"type": "status", "model": model.unwrap_or(&sh.was.model), "mode": mode.name(),
           "task_modes": crate::ide_agents::modes(mode), "thinking": thinking.unwrap_or_else(|| sh.was.thinking.clone()),
           "team": team, "running": true});
    ide_ext::status(sh, None, &mut v);
    send(out, v);
}

/// A browser in app mode (a window of its own, its own profile): `browser.executable`, else the first Chrome,
/// Chromium, Edge or Brave found (`ca_tools::browser::candidates`, the list the agent's browser and the diagrams
/// take theirs from); else the system's way to open an address.
fn open(url: &str, data: &Path, executable: Option<&str>) -> String {
    let profile = data.join("ide-profile");
    let app_args = |b: &str| {
        (
            b.to_string(),
            vec![format!("--app={url}"), format!("--user-data-dir={}", profile.display()), "--no-first-run".into()],
        )
    };
    let found = match executable.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => ca_tools::browser::find(Some(e)).into_iter().collect(),
        None => ca_tools::browser::candidates(std::env::var_os("PATH").as_deref()),
    };
    let mut tries: Vec<(String, Vec<String>)> = found.iter().map(|b| app_args(&b.to_string_lossy())).collect();
    if cfg!(target_os = "macos") {
        tries.push(("open".into(), vec![url.into()]));
    } else if cfg!(windows) {
        // Through the system's App Paths, which know a browser installed where it was not looked for.
        for b in ["msedge", "chrome", "brave"] {
            tries.push((
                "cmd".into(),
                vec!["/C".into(), "start".into(), String::new(), b.into(), format!("--app={url}")],
            ));
        }
        tries.push(("cmd".into(), vec!["/C".into(), "start".into(), String::new(), url.into()]));
    } else {
        tries.push(("xdg-open".into(), vec![url.into()]));
    }
    for (program, args) in tries {
        let started = std::process::Command::new(&program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if started.is_ok() {
            return program.rsplit(['/', '\\']).next().unwrap_or(&program).to_string();
        }
    }
    String::new()
}

/// Where the address is kept for this run (only the person may read it): a launcher reads it.
fn keep_address(data: &Path, url: &str) -> Option<PathBuf> {
    let file = data.join("ide.json");
    std::fs::create_dir_all(data).ok()?;
    let text = json!({"url": url, "pid": std::process::id()}).to_string();
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::remove_file(&file);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).ok()?;
        f.write_all(text.as_bytes()).ok()?;
    }
    #[cfg(not(unix))]
    std::fs::write(&file, text).ok()?;
    Some(file)
}

/// `--connect`: the relay to Arena's Code Studio, dialled in the background while the IDE runs, as "FOLDER on
/// MACHINE" with the folder's id kept beside its view state.
fn connect_studio(app: &App, local: ca_server::relay::Local, root: &Path) {
    let (Some(url), Some(key)) = (&app.connection.url, &app.connection.api_key) else { return };
    let id = ca_server::relay::kept_id(&crate::ide_view_state::file_of(&app.paths.data, root).with_extension("studio"));
    let folder = root.file_name().map_or_else(|| root.to_string_lossy(), |n| n.to_string_lossy());
    let name = format!("{folder} on {}", crate::account::machine_name());
    let (project, branch) = ca_server::relay::git_facts(root);
    let dial = ca_server::relay::Dial::new(url, key.expose(), &id, &name, project, branch);
    let ui = app.ui;
    let say: ca_server::relay::Say = Arc::new(move |t: &str| ui.say(t));
    tokio::spawn(ca_server::relay::run(dial, local, say));
}

/// Where the IDE is shown: the native window (its messages in-process), or a browser (its page and its WebSocket).
pub enum Face {
    Native {
        from_ui: mpsc::UnboundedReceiver<ca_server::FromPage>,
        to_ui: broadcast::Sender<String>,
    },
    /// `connect`: the folder in Arena's Code Studio too, through the relay.
    Browser {
        port: u16,
        open: bool,
        connect: bool,
    },
}

pub struct IdeArgs {
    pub opts: Opts,
    pub resume: Resume,
    pub face: Face,
}

/// Where the driver's messages come from, and the questions a turn waits on.
struct Wires {
    /// From the faces.
    from_page: mpsc::UnboundedReceiver<ca_server::FromPage>,
    /// From the driver itself (an area's background work: `Shared::post`).
    own: mpsc::UnboundedReceiver<Value>,
    pending: Arc<Asks>,
    jobs: JobWires,
    /// The faces said the IDE ends (`quit`), or are gone: no turn begins any more, and the loop ends.
    quit: bool,
}

/// The session's jobs as the loop hears them: those with no time limit that ended (the model carries on from
/// them) and every job's end (the bars are told). Heard again when the session has other jobs.
struct JobWires {
    of: Option<Arc<ca_tools::jobs::Jobs>>,
    ended: mpsc::UnboundedReceiver<ca_tools::jobs::Ended>,
    ends: mpsc::UnboundedReceiver<u32>,
}

impl JobWires {
    fn new(jobs: &Option<Arc<ca_tools::jobs::Jobs>>) -> Self {
        let mut w = JobWires { of: None, ended: mpsc::unbounded_channel().1, ends: mpsc::unbounded_channel().1 };
        w.follow(jobs);
        w
    }

    /// Listens to the session's jobs, when they are others than those listened to.
    fn follow(&mut self, jobs: &Option<Arc<ca_tools::jobs::Jobs>>) {
        let same = match (&self.of, jobs) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if same {
            return;
        }
        self.of = jobs.clone();
        if let Some(j) = jobs {
            (self.ended, self.ends) = (j.listen(), j.ends());
        }
    }
}

/// A job with no time limit ended: the bars are told, the thread says so ("Job 2 ended with exit code 0."), and
/// the model carries on from it in a turn of its own, unless the person stopped it (Stop is their word).
fn job_ended(sh: &Shared, said_next: &mut Option<String>, j: &ca_tools::jobs::Ended) {
    send(&sh.out, tasks(sh));
    ide_ext::say(&sh.out, &format!("Job {} {}.", j.id, crate::chat::job_end(j)));
    if j.stopped {
        return;
    }
    let note = crate::chat::job_words(j);
    *said_next = Some(match said_next.take() {
        Some(before) => format!("{before}\n\n{note}"),
        None => note,
    });
}

/// The last `n` lines of a job's output, for the jobs bar.
fn last_lines(text: &str, n: usize) -> &str {
    let body = text.strip_suffix('\n').unwrap_or(text);
    match body.rmatch_indices('\n').nth(n.saturating_sub(1)) {
        Some((at, _)) if n > 0 => &text[at + 1..],
        _ if n == 0 => "",
        _ => text,
    }
}

/// Who started a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// The person sent it.
    Typed,
    /// The person sent it while a turn ran, too late for that turn to read. The faces showed it as `queued`
    /// then; it is said again as the question (`user{late}`), so that its answer is one of its own.
    Late,
    /// The session says it itself (`said_next`): a plan's review, a goal's next turn.
    Carried,
}

impl How {
    /// The session's own turn (a plan's review, a goal's next turn): it begins with what the plan has open. What
    /// the person sent, in time or late, does not.
    fn by_itself(self) -> bool {
        self == How::Carried
    }
}

/// What the session runs next by itself, when nothing waits to be answered: first what the person sent too late
/// for the last turn to read, then what the session says next (`said_next`).
fn next_turn(said_next: &mut Option<String>, inbox: &Mutex<Vec<String>>) -> Option<(String, How)> {
    let late: Vec<String> = inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    if !late.is_empty() {
        return Some((late.join("\n"), How::Late));
    }
    said_next.take().map(|text| (text, How::Carried))
}

/// Stop ends the chain, and so does a turn that failed: after either the session does not carry on by itself
/// (what it had to say next is dropped), so nothing runs on against the person's word or a model out of reach.
/// What the person sent meanwhile still runs.
fn chain_ends(end: &TurnEnd, said_next: &mut Option<String>) {
    if end.stopped || end.error.is_some() {
        *said_next = None;
    }
}

/// The driver's own messages that need the session's handles only: answered whether a turn runs or not.
/// `false`: not one of them.
fn own_shared(sh: &Shared, m: &Value) -> bool {
    match ide_ext::kind(m) {
        "stop_job" => {
            if let Some(j) = &sh.jobs {
                j.stop(m["id"].as_u64().unwrap_or(0) as u32);
            }
            send(&sh.out, tasks(sh));
        }
        // The end of a job's output, its last 200 lines, for the bar that shows it open.
        "job_output" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let text = sh.jobs.as_ref().and_then(|j| j.output(id as u32, 64_000)).unwrap_or_default();
            send(&sh.out, json!({"type": "job_output", "id": id, "text": last_lines(&text, 200)}));
        }
        // The look is held at once and written off the loop: a slow disk holds no turn.
        "keep_view_state" => {
            match crate::ide_view_state::keep(&sh.kept, &sh.paths.data, sh.workspace.root(), &m["state"]) {
                Ok(()) => write_look(sh),
                Err(e) => ide_ext::say(&sh.out, &format!("The layout was not kept: {e}")),
            }
        }
        // Workflow or Coding mode, chosen in a face: every face is told (the turn, the jobs and the tabs go on).
        "workbench_mode" => {
            match crate::ide_view_state::switch(&sh.kept, &sh.paths.data, sh.workspace.root(), &m["mode"]) {
                Ok((told, unkept)) => {
                    send(&sh.out, told);
                    match unkept {
                        Some(e) => ide_ext::say(&sh.out, &e),
                        None => write_look(sh),
                    }
                }
                Err(e) => ide_ext::say(&sh.out, &e),
            }
        }
        // The themes' folders are read off the loop: a turn is not kept waiting for them.
        "themes" => {
            let dirs = crate::ide_themes::folders(&sh.paths.config, sh.home.as_deref(), sh.workspace.root());
            let out = sh.out.clone();
            tokio::task::spawn_blocking(move || {
                send(&out, json!({"type": "themes", "items": crate::ide_themes::all(&dirs)}));
            });
        }
        "older" => older(sh, m),
        _ => return false,
    }
    true
}

/// What became of a message of the driver's own that needs the session.
enum Own {
    /// It is an area's.
    Not,
    Done,
    /// A turn is to run with it (`again`).
    Turn(Box<Sent>),
}

/// The driver's own messages that need the session, answered between turns.
async fn own_idle(m: &Value, p: &mut Prepared, app: &mut App, sh: &Shared) -> Own {
    let out = &sh.out;
    match ide_ext::kind(m) {
        "model" => {
            if let Some(name) = m["model"].as_str().filter(|n| !n.is_empty()) {
                // Chosen by the person, again or anew: what its server did with pictures is found out with the next.
                p.agent.gateway.ask_pictures_anew(name);
                session::change_model(app, p, name);
                send(out, status(p, sh));
                // The menu no longer says what is not known any more.
                crate::ide_chat::pickers::tell_sight(sh);
                // One the list does not name: it may be there since.
                if !p.listed.iter().any(|m| m.id == name) {
                    sh.post(json!({"type": "_models"}));
                }
            }
        }
        "thinking" => {
            p.agent.thinking = ca_llm::Thinking::parse(m["level"].as_str().unwrap_or(""));
            session::fit_unreached(p);
            send(out, status(p, sh));
        }
        // Team mode on or off for this session (`agent.teamMode` is where it starts).
        "team" => {
            let on = m["on"].as_bool().unwrap_or(p.team.is_none());
            p.team = on.then(|| app.settings.integer(&ca_settings::schema::TEAM_AGENTS).clamp(1, 16) as usize);
            send(out, status(p, sh));
        }
        "mode" => {
            if let Some(mode) = m["mode"].as_str().and_then(ca_agent::Mode::parse) {
                if let Some(why) = p.agent.policy.mode_locked() {
                    send(out, json!({"type": "setting_refused", "key": ca_settings::schema::MODE.key, "error": why}));
                } else {
                    session::set_mode(p, mode);
                }
                send(out, status(p, sh));
            }
        }
        "context" => send(out, context_detail(p)),
        "set_setting" => {
            let key = m["key"].as_str().unwrap_or("");
            // Whose it is: the person's (the default), the project's own file, or VS Code's beside it.
            let layer = match m["where"].as_str() {
                Some("project") => ca_settings::Layer::Project,
                Some("workspace") => ca_settings::Layer::Workspace,
                _ => ca_settings::Layer::User,
            };
            // agent.mode set while the turn ran was in force at once, and the mode may have changed again since (the
            // pill): writing the file now does not take the session's mode back, not even for a moment. A write that
            // fails takes back the mode it put in force, unless another was chosen since.
            let live = m[MODE_LIVE].as_str().map(|set| (set.to_string(), p.agent.policy.mode()));
            let kept = keep_setting_as(app, p, key, &m["value"], layer, m["lang"].as_str(), live.is_some());
            if let Some((set, now)) = live {
                let was = m[MODE_WAS].as_str().and_then(ca_agent::Mode::parse);
                let mode = match was {
                    Some(was) if kept.is_err() && now.name() == set => was,
                    _ => now,
                };
                session::set_mode(p, mode);
            }
            match kept {
                Ok((file, said)) => {
                    let mut kept = json!({"type": "setting_kept", "key": key, "value": m["value"], "file": crate::ide_files::person_path(&file)});
                    for echoed in ["lang", "where"] {
                        if m[echoed].is_string() {
                            kept[echoed] = m[echoed].clone();
                        }
                    }
                    send(out, kept);
                    // Every setting as it is now, for the window's parts that read them.
                    crate::ide_settings::kept(sh, &app.settings);
                    if key == ca_settings::schema::COLOR_THEME.key {
                        send(out, json!({"type": "theme", "theme": theme(app)}));
                    }
                    // The session took what bears on its permissions.
                    if let Some(said) = said {
                        ide_ext::say(out, &said);
                    }
                    send(out, status(p, sh));
                }
                Err(e) => send(out, json!({"type": "setting_refused", "key": key, "error": e})),
            }
        }
        "compact" => {
            send(out, crate::ide_chat::compaction::compacting(m));
            let mut events = PageEvents::new(out.clone(), None);
            let done = p.agent.compact_with(&mut events, true, m["instructions"].as_str()).await;
            let said = match &done {
                Ok(Some(_)) => "Compacted: the model reads a summary of the earlier part from now on.".to_string(),
                Ok(None) => "Nothing older to summarize.".to_string(),
                Err(e) => format!("The model gave no summary ({e}): the conversation is as it was."),
            };
            ide_ext::say(out, &said);
            send(out, crate::ide_chat::compaction::compacted(p, m, &done));
            send(out, context_detail(p));
            send(out, status(p, sh));
        }
        // Back to before question q: the conversation, the files, or both; again: then that question once more (in
        // new words when it has `text`), the files put back only when `files` is not false.
        "rewind" | "again" => {
            let again = m["type"] == "again";
            // Asking again ends in a request to the models: with Arena's models and no project nothing is sent, and
            // nothing is rewound first either (the conversation and the files are cut before the request is made).
            if again {
                crate::projects::settled(p).await;
                if let Some(why) = crate::projects::refusal(p) {
                    send(out, json!({"type": "refused", "of": "again", "reason": why}));
                    send(out, json!({"type": "project_needed", "text": why}));
                    ide_ext::say(out, &why);
                    return Own::Done;
                }
            }
            let q = m["q"].as_u64().unwrap_or(0) as usize;
            let what = m["what"].as_str().unwrap_or("both");
            let (code, chat) = if again { (m["files"] != false, true) } else { (what != "chat", what != "code") };
            // The question as it was asked, read before the conversation is cut there.
            let asked = if again { crate::ide_chat::rewind::asked_as(p, q) } else { None };
            match session::rewind_to(p, q, code, chat, crate::ide_chat::rewind::changed(m)) {
                Ok(r) => {
                    send(out, state(p, app, sh, false));
                    send(out, crate::ide_chat::rewind::rewound(m, code, chat));
                    let mut said = vec![format!("Back to before: {}", r.text)];
                    said.extend(crate::ide_chat::rewind::files_said(&r));
                    ide_ext::say(out, &said.join(" "));
                    if again && let Some(sent) = crate::ide_chat::rewind::again(m, asked) {
                        return Own::Turn(Box::new(sent));
                    }
                }
                Err(e) => ide_ext::say(out, &e.to_string()),
            }
        }
        _ => return Own::Not,
    }
    Own::Done
}

/// After a handler had the session in its hands: its handles are taken again, and when the session or the folder
/// is another, the faces get it whole and the areas' background work begins for it.
fn settled(sh: &mut Shared, p: &Prepared, app: &App, drv: &Driver, side: &Arc<Side>) {
    let another = sh.session != p.session || !Arc::ptr_eq(&sh.side, side);
    let was = std::mem::replace(sh, Shared::of(p, app, drv, side));
    if was.session != sh.session {
        crate::ide_chat::queue::moved(&was, sh);
        ide_phone::moved(&was);
    }
    if another {
        send(&drv.out, state(p, app, sh, false));
        send(&drv.out, tasks(sh));
        ide_ext::start(sh);
    }
}

/// After a signal, how long the native window has to send `quit` before the session is told it itself.
const STOP_ASKED_QUIT: std::time::Duration = std::time::Duration::from_secs(5);
/// After a signal, how long the native IDE has to end before the process is ended: past the window's wait for `bye`
/// and the wait for the session after it (15 s).
const STOP_ASKED_END: std::time::Duration = std::time::Duration::from_secs(25);

/// What a window opens: what it was asked to, unless a phone works in it just now; a new session then, and why.
async fn phones_have(app: &App, opts: &Opts, resume: session::Resume) -> (session::Resume, Option<String>) {
    let id = match &resume {
        session::Resume::Id(id) => Some(id.clone()),
        session::Resume::Latest => crate::remote_face::latest(app, opts),
        _ => None,
    };
    let Some(id) = id else { return (resume, None) };
    match crate::phone::lend::line::yields_here(&app.paths.data, &id).await {
        Ok(()) => (resume, None),
        Err(why) => (session::Resume::New, Some(why)),
    }
}

pub async fn run(app: &mut App, args: IdeArgs) -> anyhow::Result<i32> {
    let ui = app.ui;
    // The face's messages in, the session's out: the same for the native window and a browser's page.
    let native = matches!(args.face, Face::Native { .. });
    let (from_page, out, served, studio, writers) = match args.face {
        Face::Native { from_ui, to_ui } => (from_ui, to_ui, None, None, None),
        Face::Browser { port, open, connect } => {
            if connect && (app.connection.url.is_none() || app.connection.api_key.is_none()) {
                anyhow::bail!("Code Studio is Arena's: sign in first, code-arena login --url https://YOUR-ARENA");
            }
            if connect {
                crate::screen::in_studio();
            }
            let s = ca_server::start(port, ca_server::built_page()).await?;
            (s.from_page, s.to_pages, Some((s.url, open)), connect.then_some(s.local), Some(s.writers))
        }
    };
    ca_session::live::set_face(match (native, crate::remote_face::serving()) {
        (true, false) => crate::overview::face::WINDOW,
        (true, true) if crate::remote_face::editor() => crate::overview::face::EDITOR,
        (true, true) if crate::remote_face::quiet() => crate::overview::face::PET,
        (true, true) if crate::remote_face::phone() => crate::overview::face::PHONE,
        (true, true) => crate::overview::face::REMOTE,
        (false, _) => crate::overview::face::BROWSER,
    });
    let kept = Kept::default();
    let pending = kept.of::<Asks>();
    let approver: Arc<dyn ca_agent::Approver> = Arc::new(PageApprover {
        out: out.clone(),
        asks: pending.clone(),
        questions: kept.of(),
        times: kept.of::<TurnTimes>(),
        notices: kept.of(),
        phones: kept.of(),
    });
    let opts = Opts { interactive: true, modelless: true, kept_account: true, ..args.opts.clone() };
    // A window that cannot have the session it was opened on says why in a new one: it has no other place to say it.
    let (resume, not_opened) = if native && !crate::remote_face::serving() {
        phones_have(app, &opts, args.resume).await
    } else {
        (args.resume, None)
    };
    let mut p = session::prepare(app, &opts, approver.clone(), resume).await?;
    if let (Some(why), Ok(mut n)) = (not_opened, p.notices.lock()) {
        n.push((true, format!("The session was not opened, and a new one began. {why}")));
    }
    let inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    p.agent.inbox = Some(inbox.clone());
    let side = crate::ide_files::Side::new(
        p.agent.ctx.workspace.clone(),
        p.agent.ctx.checkpoints.clone(),
        out.clone(),
        app.settings.env().get("SHELL"),
        &app.paths.data,
    );
    let mut side = Arc::new(side);
    if !crate::remote_face::quiet() {
        side.start_watching();
    }
    ui.say(&format!("{} {} · {} · {}", ui.bold(ca_core::PRODUCT), ca_core::VERSION, p.agent.model, ui.dim(&p.folder)));
    if let Some((url, open_it)) = &served {
        // The page's key is in its address: never in the log.
        if let Some((_, key)) = url.split_once("?k=") {
            crate::log::hide(key);
        }
        let kept = keep_address(&app.paths.data, url);
        ui.say(&format!("The IDE: {url}"));
        if let Some(f) = kept {
            ui.say(&ui.dim(&format!("(the address is kept in {}; Ctrl+C stops the IDE)", f.display())));
        }
        if *open_it {
            match open(url, &app.paths.data, app.settings.string(&ca_settings::schema::BROWSER_EXECUTABLE).as_deref()) {
                b if b.is_empty() => ui.say(&ui.yellow("No browser could be opened here: open the address above.")),
                b => ui.say(&ui.dim(&format!("Opened with {b}."))),
            }
        }
    }
    if let Some(local) = studio {
        connect_studio(app, local, p.agent.ctx.workspace.root());
    }
    // The models the pickers offer: as they were kept (the gateway's, and the providers' of one's own), asked again
    // in the background once the faces have the session.
    let models = crate::ide_banners::offered(&p);
    let (post, own) = mpsc::unbounded_channel();
    let jobs = JobWires::new(&p.agent.ctx.jobs);
    let mut w = Wires { from_page, own, pending, jobs, quit: false };
    let mut drv = Driver {
        out: out.clone(),
        post,
        approver,
        inbox,
        opts,
        models,
        arena: app.arena().ok(),
        later: Later::default(),
        kept,
    };
    drv.kept.of::<crate::ide_chat::pickers::Infos>().set(p.listed.clone());
    // Asked to stop (Ctrl+C, a TERM or a HUP): the IDE ends as `quit` ends it, what it started stopped first; asked
    // again, at once. The native window is told first: it keeps its unsaved text aside and sends `quit` itself, then
    // goes at `bye` (one it did not ask for would not close it). A window that cannot act (frozen, or the message
    // lost) does not keep the process: the session is told `quit` a while later itself (a second is not read), and
    // the process ends later still, on a thread of its own, whatever the window and this runtime do.
    if let Ok(mut asked) = crate::run::stop_signals() {
        let (post, out) = (drv.post.clone(), out.clone());
        tokio::spawn(async move {
            let Some(first) = asked.recv().await else { return };
            // A driver of a window across a link quits at once: its window would not hear `stop_asked` in time (a
            // TERM there is the host going; a take-over is a USR1, `remote_face`'s).
            if native && !crate::remote_face::serving() {
                send(&out, json!({"type": "stop_asked"}));
                std::thread::spawn(move || {
                    std::thread::sleep(STOP_ASKED_END);
                    crate::end_started();
                    crate::session::let_go_all();
                    std::process::exit(128 + first);
                });
                tokio::select! {
                    again = asked.recv() => if let Some(sig) = again {
                        crate::end_started();
                        crate::session::let_go_all();
                        std::process::exit(128 + sig)
                    },
                    _ = tokio::time::sleep(STOP_ASKED_QUIT) => {
                        let _ = post.send(json!({"type": "quit"}));
                    }
                }
            } else {
                let _ = post.send(json!({"type": "quit"}));
            }
            if let Some(sig) = asked.recv().await {
                crate::end_started();
                crate::session::let_go_all();
                std::process::exit(128 + sig);
            }
        });
    }
    let mut sh = Shared::of(&p, app, &drv, &side);
    crate::ide_chat::queue::take_up(&sh);
    ide_ext::start(&sh);
    crate::ide_banners::ask_account(app, &drv);
    loop {
        // What waits for the turn's end, and what the session would carry on with, is not begun once the IDE ends.
        if w.quit {
            break;
        }
        w.jobs.follow(&p.agent.ctx.jobs);
        // What waited for a turn to end comes first, in the order it was asked; then what the session runs next
        // by itself; then what the faces say; and when they say nothing, the next of the queue. Last, so that one taken
        // back, moved or held a moment ago is.
        if p.agent.policy.mode() == ca_agent::Mode::Yolo {
            crate::ide_chat::queue::in_yolo(&sh);
        }
        // Which face said it (none: the driver's own), for a reply that is that face's alone.
        let mut face = None;
        let mut of_queue = false;
        let msg = if let Some(m) = drv.later.next() {
            m
        } else if let Some((text, how)) = next_turn(&mut p.said_next, &drv.inbox) {
            let mut sent = Sent::new(&Value::Null, text, false);
            if how == How::Late {
                sent.fields.insert("queued".into(), json!(crate::ide_chat::queue::unread(&sh)));
            }
            turn(&mut w, &mut p, app, &mut drv, &mut side, &mut sh, sent, how).await;
            continue;
        } else {
            let next = crate::ide_chat::queue::ready(&sh, crate::ide_banners::hinders(app, &p, &sh));
            if !next {
                crate::ide_notify::rests(&sh);
            }
            tokio::select! {
                biased;
                m = w.from_page.recv() => match m {
                    Some((f, m)) => match ide_phone::of_face(f, m) {
                        Some(m) => {
                            face = Some(f);
                            m
                        }
                        None => continue,
                    },
                    None => break,
                },
                Some(m) = w.own.recv() => m,
                Some(j) = w.jobs.ended.recv() => {
                    job_ended(&sh, &mut p.said_next, &j);
                    continue;
                }
                Some(_) = w.jobs.ends.recv() => {
                    send(&out, tasks(&sh));
                    continue;
                }
                () = std::future::ready(()), if next => match crate::ide_chat::queue::begin(&sh) {
                    Some(m) => {
                        of_queue = true;
                        m
                    }
                    None => continue,
                },
            }
        };
        let mut msg = msg;
        // A phone's word, made the driver's own as things stand now.
        if ide_phone::lent(&msg) {
            let Some((f, m)) = ide_phone::word(&sh, &w.pending, &msg, false) else { continue };
            (face, msg) = (Some(f), m);
        }
        // Why a message of the queue was not sent after all.
        let mut refused = None;
        crate::ide_root::seen(&sh, face, &mut msg);
        crate::ide_notify::seen(&sh, face, &msg);
        if side.handle(&msg) {
            continue;
        }
        let name = ide_ext::kind(&msg);
        match ide_ext::rule(name) {
            None | Some(Rule::Side) => {}
            Some(Rule::Turn) => match name {
                // The state a face asked for is its own: the others have theirs (a session switched, an account
                // changed or messages synced in are the driver's own ask, and every face's).
                "hello" | "state" => {
                    ide_ext::send_to(&out, face, state(&p, app, &sh, false));
                    ide_ext::send_to(&out, face, tasks(&sh));
                    crate::ide_left::greet(&out, face, &sh);
                }
                // A phone's, which waited whole for a turn that ended in yolo mode: the queue has it, and is held.
                "send" if msg[ide_phone::PHONE].is_string() && p.agent.policy.mode() == ca_agent::Mode::Yolo => {
                    if let Some(text) = crate::ide_chat::queue::due(&sh, &msg) {
                        crate::ide_chat::queue::after(&sh, &msg, text);
                    }
                }
                // For the queue, which waits: after what is in it. With nothing in it there is nothing to wait for.
                "send" if msg["when"] == "after" && msg["late"] != true && crate::ide_chat::queue::takes(&sh, &msg) => {
                    let text = msg["text"].as_str().unwrap_or("").trim().to_string();
                    if !text.is_empty() {
                        crate::ide_chat::queue::after(&sh, &msg, text);
                    }
                }
                "send" => {
                    // One that waited for the turn's end goes with its words as they are now, or not at all.
                    let text = if msg["late"] == true {
                        let Some(t) = crate::ide_chat::queue::due(&sh, &msg) else { continue };
                        // It waits no more, though a command the session does not know gets no question.
                        if msg["queued"].is_u64() {
                            crate::ide_chat::queue::said(&sh, None);
                        }
                        t.trim().to_string()
                    } else {
                        msg["text"].as_str().unwrap_or("").trim().to_string()
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let mut sent = Sent::new(&msg, text, false);
                    // It waited for a turn to end, and the faces showed it as `queued` then.
                    if msg["late"] == true {
                        sent.fields.insert("late".into(), json!(true));
                        if let Some(id) = msg["queued"].as_u64() {
                            sent.fields.insert("queued".into(), json!([id]));
                        }
                    }
                    ide_ext::shape(&sh, &mut sent);
                    if !sent.done {
                        let mut ctx = Ctx { app: &mut *app, p: &mut p, side: &mut side, drv: &mut drv, sh: &sh };
                        ide_ext::command(&mut ctx, &mut sent).await;
                        settled(&mut sh, &p, app, &drv, &side);
                    }
                    if sent.done {
                        if !sent.took {
                            crate::screen::back(&sh, &sent.msg);
                            ide_ext::took(&out, &msg);
                        }
                    } else {
                        refused = turn(&mut w, &mut p, app, &mut drv, &mut side, &mut sh, sent, How::Typed).await;
                    }
                }
                // Between turns the mode is the session's own to change (while one runs, `during` sets it live).
                "mode" => {
                    own_idle(&msg, &mut p, app, &sh).await;
                    settled(&mut sh, &p, app, &drv, &side);
                }
                "quit" => w.quit = true,
                // A running turn's alone: there is none.
                "answer" | "skip" => {}
                // Pressed as the turn ended: what was queued does not go on against it.
                "stop" => crate::ide_chat::queue::stop(&sh),
                _ => {
                    if !own_shared(&sh, &msg) {
                        ide_ext::shared(&sh, &msg);
                    }
                }
            },
            Some(Rule::Queue | Rule::Latest | Rule::Refuse(_)) => {
                let own = own_idle(&msg, &mut p, app, &sh).await;
                if matches!(own, Own::Not) {
                    let mut ctx = Ctx { app: &mut *app, p: &mut p, side: &mut side, drv: &mut drv, sh: &sh };
                    ide_ext::idle(&mut ctx, &msg).await;
                }
                settled(&mut sh, &p, app, &drv, &side);
                if let Own::Turn(sent) = own {
                    let mut sent = *sent;
                    ide_ext::shape(&sh, &mut sent);
                    if !sent.done {
                        // Another model or thinking for this answer only: what was in force comes back after it.
                        let was = (p.agent.model.clone(), p.agent.thinking.clone());
                        let (model, thinking) = crate::ide_chat::rewind::for_once(&sent.msg);
                        if let Some(m) = model.filter(|m| *m != was.0) {
                            session::work_with(app, &mut p, &m);
                        }
                        if let Some(t) = thinking {
                            p.agent.thinking = t;
                            session::fit_unreached(&mut p);
                        }
                        // While it is written the faces show whose answer it is, in that one's window.
                        let once = (&p.agent.model, &p.agent.thinking) != (&was.0, &was.1);
                        if once {
                            sh = Shared::of(&p, app, &drv, &side);
                            send(&drv.out, status(&p, &sh));
                        }
                        turn(&mut w, &mut p, app, &mut drv, &mut side, &mut sh, sent, How::Typed).await;
                        if once {
                            if p.agent.model != was.0 {
                                session::work_with(app, &mut p, &was.0);
                            }
                            // As it was, and not as it would be fitted.
                            p.agent.thinking = was.1;
                            session::refresh_crew(&mut p, ui);
                            sh = Shared::of(&p, app, &drv, &side);
                            send(&drv.out, status(&p, &sh));
                        }
                    }
                }
            }
        }
        if of_queue {
            crate::ide_chat::queue::ran(&sh, refused);
        }
    }
    // The window goes: a launch from now on opens its own rather than be sent to it (`instance`).
    crate::instance::leaving(&app.paths.data);
    shutdown(&p, &sh).await;
    // `bye` reaches the pages before the process ends.
    if let Some(w) = writers {
        w.ended(std::time::Duration::from_secs(1)).await;
    }
    Ok(0)
}

/// The IDE ends (`quit`, or the faces are gone), the turn stopped already: what the session and the areas started
/// is stopped and has ended (the person's background tasks, the jobs, the tasks, the language and debug servers,
/// the kernels, the schedule runs begun here), what Arena lacks of the session goes (a few seconds at most), then
/// the faces are told `bye`. A save or a backup sent before `quit` was answered before it was read: they come in
/// order, and are answered at once. The look kept and the schedules' changes, made off the loop, are made by then.
async fn shutdown(p: &Prepared, sh: &Shared) {
    // The person's tasks first: one still at work could start a command after the jobs are stopped.
    crate::ide_agents::stop_yours(sh, std::time::Duration::from_secs(5)).await;
    if let Some(j) = &p.agent.ctx.jobs {
        j.stop_all();
    }
    p.agent.ctx.browser.shut().await;
    let areas = sh.clone();
    let _ = tokio::task::spawn_blocking(move || crate::ide_trust::stop_all(&areas, crate::ide_trust::Why::Quit)).await;
    // The look kept last is on disk before `bye` (one being written is waited for).
    let kept = sh.kept.clone();
    let _ = tokio::task::spawn_blocking(move || crate::ide_view_state::write_kept(&kept)).await;
    if let Some(s) = &p.sync {
        s.flush(std::time::Duration::from_secs(5)).await;
    }
    // The sessions the MCP servers keep are ended (HTTP's DELETE), two seconds at most.
    crate::servers::close(&p.servers, std::time::Duration::from_secs(2)).await;
    send(&sh.out, json!({"type": "bye"}));
}

/// A message that came while a turn runs: answered now, kept for the turn's end or refused, by its rule.
/// `true`: the person stopped the turn.
fn during(m: &Value, sh: &Shared, drv: &mut Driver, pending: &Asks) -> bool {
    if sh.side.handle(m) {
        return false;
    }
    // agent.mode set from Settings: in force at once, as the pill's choice is; its file is written at the turn's end.
    // One the file would not take is refused now, and changes nothing.
    if ide_ext::kind(m) == "set_setting" && m["key"] == ca_settings::schema::MODE.key {
        let mut kept = m.clone();
        match mode_set_meanwhile(m, sh) {
            Err(e) => {
                send(&drv.out, json!({"type": "setting_refused", "key": m["key"], "error": e}));
                return false;
            }
            Ok(Some(mode)) => {
                kept[MODE_WAS] = json!(sh.mode_now());
                kept[MODE_LIVE] = json!(mode.name());
                mode_now(sh, &drv.out, mode, &drv.later);
            }
            Ok(None) => {}
        }
        ide_ext::meanwhile(&kept, &mut drv.later, &drv.out);
        return false;
    }
    let goal = ide_ext::kind(m) == "goal_set" && !drv.later.full() && crate::ide_goal::begins(&sh.goals.get(), m);
    if !ide_ext::meanwhile(m, &mut drv.later, &drv.out) {
        if goal {
            sh.kept.of::<crate::ide_question::Questions>().goal_comes(&drv.out);
        }
        return false;
    }
    let out = &drv.out;
    match ide_ext::kind(m) {
        "mode" => {
            if let Some(mode) = m["mode"].as_str().and_then(ca_agent::Mode::parse) {
                mode_now(sh, out, mode, &drv.later);
            }
        }
        "answer" => {
            let id = m["id"].as_u64().unwrap_or(0);
            let answer = match m["answer"].as_str().unwrap_or("") {
                "yes" => Answer::Yes,
                "always" => Answer::Always,
                _ => Answer::No,
            };
            if pending.settle(id, answer) {
                send(out, json!({"type": "answered", "id": id, "answer": m["answer"]}));
            }
        }
        "stop" => return true,
        "skip" => {
            sh.skip.ask();
        }
        // Sent meanwhile: the turn reads it at its next step. A command (`/name`) is not words for the running
        // turn to read: it waits whole for the turn's end and runs then, as in the terminal (and so does what an
        // area says must wait). The faces show either as `queued`; the one that waits is said again as the
        // question when its own turn begins (`user{late}`).
        "send" => {
            let text = m["text"].as_str().unwrap_or("").trim().to_string();
            // `/mode X` typed is in force at once, as the pill's choice is: it waits for no turn's end.
            if let Some(mode) = text.strip_prefix("/mode ").map(str::trim).and_then(ca_agent::Mode::parse) {
                mode_now(sh, out, mode, &drv.later);
                send(out, json!({"type": "notice", "text": format!("The mode is {}.", sh.mode_now())}));
                ide_ext::took(out, m);
                return false;
            }
            // So is `/queued`, which is about what waits now.
            if crate::ide_chat::queue::command(sh, &text) {
                ide_ext::took(out, m);
                return false;
            }
            // And a picture of the screen, which may be of what the turn does.
            if let Some(rest) = crate::screen::is_ours(&text, &sh.sources) {
                crate::screen::in_driver(sh, m, rest);
                ide_ext::took(out, m);
                return false;
            }
            if !text.is_empty() && m["when"] == "after" {
                crate::ide_chat::queue::after(sh, m, text);
            } else if !text.is_empty() {
                let mut sent = Sent::new(m, text, true);
                sent.later = sent.model.starts_with('/');
                ide_ext::shape(sh, &mut sent);
                if sent.later {
                    let mut kept = m.clone();
                    kept["late"] = json!(true);
                    if !drv.later.full() {
                        crate::ide_chat::queue::wait(sh, &mut sent, true);
                        kept["queued"] = sent.fields["id"].clone();
                    }
                    if ide_ext::defer(&kept, &mut drv.later, out, false) {
                        send(out, sent.with_fields(json!({"type": "queued", "text": sent.shown, "later": true})));
                    }
                } else if !sent.done {
                    crate::ide_chat::queue::wait(sh, &mut sent, false);
                    send(out, sent.with_fields(json!({"type": "queued", "text": sent.shown})));
                } else {
                    ide_ext::took(out, m);
                }
            }
        }
        _ => {
            if !own_shared(sh, m) {
                ide_ext::shared(sh, m);
            }
        }
    }
    false
}

/// One turn, and what the faces say while it runs: answers to its questions, Stop, messages sent meanwhile. Why it did
/// not begin, when it did not.
#[allow(clippy::too_many_arguments)]
async fn turn(
    w: &mut Wires,
    p: &mut Prepared,
    app: &mut App,
    drv: &mut Driver,
    side: &mut Arc<Side>,
    sh: &mut Shared,
    mut sent: Sent,
    how: How,
) -> Option<String> {
    let ui = p.ui;
    let out = drv.out.clone();
    // With Farzan: nothing goes to Arena's models or to Arena until the session is in a project. The words go back to
    // the box, and the faces open the project picker.
    crate::projects::settled(p).await;
    if let Some(why) = crate::projects::refusal(p) {
        send(&out, json!({"type": "refused", "of": "send", "key": sent.msg["key"], "reason": why}));
        send(&out, json!({"type": "project_needed", "text": why}));
        ide_ext::say(&out, &why);
        crate::ide_pr_watch::not_begun(sh, &sent.model, "Pick the project first.");
        sh.kept.of::<Phones>().forget(&sent.msg["key"]);
        crate::screen::back(sh, &sent.msg);
        return Some(why);
    }
    // `/NAME words`: a command or a skill of the project's or yours (`/one /two words`: each of them).
    let command = how == How::Typed && sent.model.starts_with('/');
    // Mentions are read of what the person typed: not of the lines, the page or the files that go with it, whose
    // words are not theirs. A command's own text is its author's, and names files as a message does.
    let mut typed = sent.shown.clone();
    let message = if command {
        let library = ca_agent::library::load(&p.sources);
        if let Some(words) = crate::ide_chat::library::words_of(&library, &sent.shown) {
            typed = words;
        }
        match crate::ide_chat::library::expand_recorded(
            &library,
            &sent.model,
            &p.skill_record,
            ca_agent::library::system_clock(),
        ) {
            Some(expanded) => expanded,
            None => {
                let name = sent.model.split_whitespace().next().unwrap_or(&sent.model);
                let why = format!("No command or skill {name}.");
                ide_ext::say(&out, &why);
                // What was sent with it went nowhere: a face that holds it may give it back.
                crate::screen::back(sh, &sent.msg);
                ide_ext::took(&out, &sent.msg);
                return Some(why);
            }
        }
    } else {
        // Asked again: what the model reads is what `/NAME` was made then, and its forked skill runs once more.
        if how == How::Typed && sent.msg["type"] == "again" {
            ca_agent::library::load(&p.sources).ask_again(&sent.model, &p.skill_record);
        }
        sent.model.clone()
    };
    let typed = (!how.by_itself()).then_some(typed);
    // The question's number (a goal's start is one); any other note's turn (as the session keeps its words) is no
    // question, but part of the answer of the last one (`within`, 0: before the first).
    let asked = session::questions(p).map(|qs| qs.len()).unwrap_or(0);
    let note = session::is_note(&message);
    let q = session::begins_question(&message).then_some(asked + 1);
    if how == How::Typed
        && let Some(skill) = skill_of(&sent.model, &message)
    {
        sent.fields.insert("skill".into(), json!(skill));
    }
    if note {
        sent.fields.insert("note".into(), json!(true));
    }
    // A face that comes while the turn runs is shown the thread before it, then the turn so far said again: both
    // made from what is taken now and kept from here on (the session itself is the turn's until it ends).
    let mut replay = Replay::new(&out);
    let mut cut_shown = false;
    let mut user = match how {
        How::Typed => sent.with_fields(json!({"type": "user", "text": sent.shown, "q": q})),
        How::Carried => json!({"type": "user", "text": sent.shown, "q": q, "carried": true}),
        // The faces showed it as `queued` when it was sent. It is the question of this turn all the same: without
        // it they would write this answer on as the end of the last one.
        How::Late => sent.with_fields(json!({"type": "user", "text": sent.shown, "q": q, "late": true})),
    };
    if note {
        user["note"] = json!(true);
        user["text"] = json!(crate::pr_watch::shown(&sent.shown));
    }
    if q.is_none() {
        user["within"] = json!(asked);
    }
    send(&out, user);
    crate::ide_chat::queue::turn_begins(sh, q.unwrap_or(asked));
    // A call the last turn left open (Code Arena closed during it) gets its result first, so the request is kept
    // where it is counted to be.
    p.agent.close_open_calls();
    // Where the request will be kept, to keep its details beside it once the turn has written it.
    let at = p.store.lock().ok().and_then(|s| s.summary(&p.session).ok()).map(|s| s.messages);
    // The turn's clock: from its start as the faces are told it (`at`, so a face that comes later counts from it too)
    // to its end as they are told it.
    let clock = std::time::Instant::now();
    let began_at = crate::ide_jobs::now_ms();
    let times = sh.kept.of::<TurnTimes>();
    times.begin(clock, began_at);
    send(&out, json!({"type": "turn_start", "at": began_at}));
    let before = state(p, app, sh, true);
    let mut ctx = Ctx { app: &mut *app, p: &mut *p, side: &mut *side, drv: &mut *drv, sh: &*sh };
    ide_ext::before_turn(&mut ctx, typed.as_deref().unwrap_or(&message)).await;
    // By the message itself: what was typed is only `/resolve`.
    let again = how == How::Typed && sent.msg["type"] == "again";
    crate::ide_resolve::before(&mut ctx, &message, again).await;
    session::begin_message_turn(p, ui, &message).await;
    // A turn while a goal is worked on takes no more steps than its budget left; any other runs until it ends.
    crate::goals::budget_turn(p);
    // The session as the turn begins: what answers meanwhile reads this.
    *sh = Shared::of(p, app, drv, side);
    let started = std::time::Instant::now();
    let model = p.agent.model.clone();
    let jobs = p.agent.ctx.jobs.clone();
    let mut events = PageEvents::new(out.clone(), Some(sh.clone()));
    let result = {
        p.agent.attached = std::mem::take(&mut sent.attached);
        // A plan's review, a goal's next turn: the session's own turn begins with what the plan has open.
        p.agent.by_itself = how.by_itself();
        p.agent.persons_part =
            session::persons_part(&mut p.said_words, &p.goals.get(), &message, how.by_itself()).or(typed);
        let running = crate::ide_chat::times::own(p.agent.turn(&message, &mut events));
        tokio::pin!(running);
        loop {
            // Which face said it (none: the driver's own).
            let (face, m) = tokio::select! {
                r = &mut running => break Some(r),
                m = w.from_page.recv() => match m {
                    Some((f, m)) => match ide_phone::of_face(f, m) {
                        Some(m) => (Some(f), m),
                        None => continue,
                    },
                    // The faces are gone: the IDE ends, the turn first.
                    None => {
                        w.quit = true;
                        break None;
                    }
                },
                Some(m) = w.own.recv() => (None, m),
                () = replay.next(), if !replay.closed => continue,
                // A job's end: the bars are told now; one with no time limit is carried on from after the turn.
                Some(_) = w.jobs.ends.recv() => {
                    send(&out, tasks(sh));
                    continue;
                }
            };
            let (mut face, mut m) = (face, m);
            if ide_phone::lent(&m) {
                let Some((f, own)) = ide_phone::word(sh, &w.pending, &m, true) else { continue };
                (face, m) = (Some(f), own);
            }
            crate::ide_root::seen(sh, face, &mut m);
            crate::ide_notify::seen(sh, face, &m);
            // `state{running: true}` with the thread before the turn, then the turn so far, in one go: the face that
            // asked (every face, at the driver's own ask) draws its thread again from them (one that saw the turn as
            // well, so none shows it twice); the others go on with the thread they have.
            if matches!(ide_ext::kind(&m), "hello" | "state") {
                let mut v = before.clone();
                // The mode as it is now: it may have changed since the turn began.
                if let Some(mode) = sh.mode.as_ref().map(|l| l.get()) {
                    v["mode"] = json!(mode.name());
                    v["task_modes"] = crate::ide_agents::modes(mode);
                }
                crate::ide_view_state::put(&sh.kept, &sh.paths.data, sh.workspace.root(), &mut v);
                crate::ide_chat::queue::put(sh, &mut v);
                cut_shown |= show_running(&out, face, sh, &mut replay, v);
                continue;
            }
            // The IDE ends: the turn is stopped as Stop stops it, and no other begins.
            if ide_ext::kind(&m) == "quit" {
                w.quit = true;
                break None;
            }
            if during(&m, sh, drv, &w.pending) {
                break None;
            }
        }
    };
    w.pending.end_turn();
    // Stopped: the calls it left running or waiting get their result now, kept beside them, and what the answer it
    // was writing got to is kept as its answer.
    if result.is_none() {
        p.agent.close_open_calls();
        p.agent.keep_cut_answer();
    }
    if let Some(at) = at {
        keep_details(p, at, &sent);
    }
    // How it ended, kept with its request. The IDE ending during it is not the person's Stop.
    let error = match &result {
        Some(Err(e)) => e.to_string(),
        _ => String::new(),
    };
    let ended = match &result {
        Some(Ok(_)) => session::Ended::Ok,
        Some(Err(_)) => session::Ended::Failed(&error),
        None if w.quit => session::Ended::Interrupted,
        None => session::Ended::Stopped,
    };
    // Its request (none: never kept, as a hook blocked it): what it used is kept by it.
    let request = p.store.lock().ok().and_then(|store| session::end_turn(&store, &p.session, ended));
    events.thought_ends(result.is_none());
    crate::ide_diffs::Diffs::keep(sh, &p.store);
    CallFacts::keep_kept(sh, &p.store);
    keep_subjects(sh, &p.store);
    let took = started.elapsed();
    let done = match &result {
        Some(Ok(o)) => Some(o),
        _ => None,
    };
    // The goal's check after the turn, while a goal is worked on. The turn's spend is counted on a goal the person
    // paused or cancelled while it ran, before the bars are told.
    let check = crate::goals::GoalCheck::of(p, done, took);
    send(&out, tasks(sh));
    let mut end =
        TurnEnd { message, outcome: None, stopped: false, error: None, took, carried: how == How::Carried, goal: None };
    // The goal's check is the turn's last part: the faces see it running, and Stop reaches it. The turn's changes are
    // committed before it (`git.autoCommit`), as in the terminal.
    if done.is_some() && check.is_some() {
        let mut ctx = Ctx { app: &mut *app, p: &mut *p, side: &mut *side, drv: &mut *drv, sh: &*sh };
        crate::ide_chat::builtins::commit_turn(&mut ctx, done).await;
    }
    end.goal = check_goal(w, p, app, drv, sh, check, &mut end.stopped, &mut cut_shown).await;
    // What the turn used, its time however it ended: kept on its last answer (on its request when the model said
    // nothing), so its footer is shown again after a reload.
    let now = std::time::Instant::now();
    let ms = now.saturating_duration_since(clock).as_millis() as u64;
    let spent = times.end(now);
    let tokens = match &result {
        Some(Ok(o)) => o.usage,
        _ => ca_llm::Usage::default(),
    };
    let mut used = usage(&tokens, ms, &spent, &model);
    ca_llm::metrics::take(&p.session).put(&mut used);
    session::keep_cost(p, &mut used);
    events.tool_times.put(&mut used);
    if let Ok(store) = p.store.lock() {
        session::keep_usage(&store, &p.session, request, &used);
    }
    match result {
        Some(Ok(o)) => {
            send(
                &out,
                json!({"type": "turn_end", "ok": true, "ms": ms, "steps": o.steps, "tool_calls": o.tool_calls,
                       "model": model, "usage": used}),
            );
            end.outcome = Some(o);
        }
        Some(Err(e)) => {
            send(
                &out,
                json!({"type": "turn_end", "ok": false, "ms": ms, "model": model, "error": e.to_string(),
                       "usage": used}),
            );
            end.error = Some(e.to_string());
        }
        None => {
            if let Some(j) = &jobs
                && let Some(t) = j.current_turn()
            {
                j.stop_turn(t);
            }
            send(
                &out,
                json!({"type": "turn_end", "ok": false, "ms": ms, "model": model, "stopped": true, "usage": used}),
            );
            end.stopped = true;
        }
    }
    ide_ext::after_turn(&mut Ctx { app: &mut *app, p: &mut *p, side: &mut *side, drv: &mut *drv, sh: &*sh }, &end)
        .await;
    chain_ends(&end, &mut p.said_next);
    let queue = crate::ide_chat::queue::turn_ends(sh, end.stopped, end.error.is_some());
    let goes_on = queue || p.said_next.is_some() || drv.inbox.lock().is_ok_and(|q| !q.is_empty());
    crate::ide_notify::ended(sh, &end, goes_on);
    // A review dropped with the chain takes its words with it.
    if p.said_next.is_none() {
        p.said_words = None;
    }
    session::keep_window(app, p);
    settled(sh, p, app, drv, side);
    send(&out, status(p, sh));
    // A face was shown the turn without its start (too long to keep): the whole thread now that it is kept.
    if cut_shown {
        send(&out, state(p, app, sh, false));
    }
    None
}

/// What a face that comes while the turn runs (`hello`, or `state` asked again) is sent, to it alone (every face, at
/// the driver's own ask): `thread`, the thread as it stands (`state{running: true}`), then what `replay` kept since it
/// listened, said again, then what waits and the bars. Whether some of what was kept was dropped (the whole thread is
/// sent again once the turn ends).
fn show_running(
    out: &broadcast::Sender<String>,
    face: Option<u64>,
    sh: &Shared,
    replay: &mut Replay,
    thread: Value,
) -> bool {
    replay.drain();
    let mut thread = thread;
    // The thread was taken as the turn began: the driver's clock is said as it is now.
    if thread.get("turn_started_at").is_some() {
        thread["now"] = json!(crate::ide_jobs::now_ms());
    }
    ide_ext::send_to(out, face, thread);
    for said in replay.kept.said() {
        ide_ext::send_to(out, face, said);
    }
    // What waits now: the turn so far says what was sent, not what was changed or taken back since.
    crate::ide_chat::queue::said(sh, None);
    ide_ext::send_to(out, face, tasks(sh));
    crate::ide_left::greet(out, face, sh);
    replay.kept.cut()
}

/// The goal's check after a turn, while a goal is worked on, before `turn_end` (the faces show the turn running) and
/// with the faces read as the turn reads them: Stop and `quit` (or the faces gone) stop it, the turn's spend counted
/// and the goal paused (`stopped` set: the chain ends, as after a turn stopped); the goal's Pause or Cancel (answered
/// at once, as while the turn ran) ends it, the turn counted and the goal left as the person left it; an answer
/// reaches the question its sub-agent asks, and the sub-agent's own Stop reaches it. A face that comes meanwhile is
/// shown the thread, then what the check said since it began (a question its sub-agent waits on among it);
/// `cut_shown` is set when some of that was dropped. What it said (`None`: no goal was worked on).
///
/// The turn's changes are committed before it (`git.autoCommit`, or only proposed with `git.autoCommit.review`), as in
/// the terminal, and the faces are not read while that runs (its grouping is a model call): what they say then waits,
/// and is read here. A Stop pressed meanwhile stops the check once the commit is made; the commit itself is not cut
/// short, as `git apply --cached` and `git commit` cut apart would leave the index half staged.
#[allow(clippy::too_many_arguments)]
async fn check_goal(
    w: &mut Wires,
    p: &mut Prepared,
    app: &App,
    drv: &mut Driver,
    sh: &Shared,
    check: Option<crate::goals::GoalCheck>,
    stopped: &mut bool,
    cut_shown: &mut bool,
) -> Option<String> {
    let check = check?;
    let out = drv.out.clone();
    // Listened to before the check says anything.
    let mut replay = Replay::new(&out);
    let checked = {
        let wait_said = |t: &str| ide_ext::say(&out, t);
        let running = crate::ide_chat::times::own(check.run_saying(&wait_said));
        tokio::pin!(running);
        loop {
            let (face, m) = tokio::select! {
                said = &mut running => break Some(Some(said)),
                m = w.from_page.recv() => match m {
                    Some((f, m)) => match ide_phone::of_face(f, m) {
                        Some(m) => (Some(f), m),
                        None => continue,
                    },
                    None => {
                        w.quit = true;
                        break None;
                    }
                },
                Some(m) = w.own.recv() => (None, m),
                () = replay.next(), if !replay.closed => continue,
                Some(_) = w.jobs.ends.recv() => {
                    send(&out, tasks(sh));
                    continue;
                }
            };
            let (mut face, mut m) = (face, m);
            if ide_phone::lent(&m) {
                let Some((f, own)) = ide_phone::word(sh, &w.pending, &m, true) else { continue };
                (face, m) = (Some(f), own);
            }
            crate::ide_root::seen(sh, face, &mut m);
            crate::ide_notify::seen(sh, face, &m);
            // The turn is kept: a face that comes now is shown the thread as it is, the turn still running, and what
            // the check said since.
            if matches!(ide_ext::kind(&m), "hello" | "state") {
                *cut_shown |= show_running(&out, face, sh, &mut replay, state(p, app, sh, true));
                continue;
            }
            if ide_ext::kind(&m) == "quit" {
                w.quit = true;
                break None;
            }
            if during(&m, sh, drv, &w.pending) {
                break None;
            }
            // Paused, cancelled or set aside meanwhile: the check has nothing left to decide.
            if check.moot() {
                break Some(None);
            }
        }
    };
    // A question its sub-agent asked is let go with it.
    w.pending.end_turn();
    Some(match checked {
        Some(Some(said)) => said,
        // The turn's spend is counted all the same; the goal stays as the person left it.
        Some(None) => check.stopped(),
        // The person's Stop, like a turn's, ends the chain and stops the commands with no time limit the turn (its
        // check among it) started.
        None => {
            *stopped = true;
            if let Some(j) = &p.agent.ctx.jobs
                && let Some(t) = j.current_turn()
            {
                j.stop_turn(t);
            }
            check.stopped()
        }
    })
}

/// Keeps with the request the turn wrote at `at` what it was sent with (the areas' fields) and the words as typed,
/// for a page that connects later. Nothing when it was not written there (the turn was blocked before it began).
fn keep_details(p: &Prepared, at: i64, sent: &Sent) {
    let Ok(store) = p.store.lock() else { return };
    let Ok(page) = store.page(&p.session, 1, None) else { return };
    let written = page.messages.iter().any(|m| m.seq == at && m.message.role == ca_llm::Role::User);
    let mut fields = sent.fields.clone();
    // The key a face asked with answers only that send; a note is told by its words; the numbers it waited under
    // are the run's.
    for k in ["note", "key", "id", "queued"] {
        fields.remove(k);
    }
    if sent.shown != page.messages.iter().find(|m| m.seq == at).map(|m| m.message.content.as_str()).unwrap_or("") {
        fields.insert("typed".into(), json!(sent.shown));
    }
    if written && !fields.is_empty() {
        let _ = store.merge_details(&p.session, at, &fields);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_page_that_could_not_be_read_is_still_answered_so_the_page_stops_waiting() {
        let v = older_failed(Some(7));
        assert_eq!(
            (v["type"].clone(), v["before_turn"].clone(), v["messages"].clone()),
            (json!("older"), json!(7), json!([]))
        );
        assert!(v["error"].as_str().is_some_and(|e| !e.is_empty()));
    }

    #[test]
    fn a_jobs_question_is_settled_only_by_its_own_jobs_answer() {
        let asks = Asks::default();
        let q = |job: &str| JobQuestion {
            job: job.into(),
            question: format!("Run it? {job}"),
            arguments: json!({}),
            change: vec![],
        };
        let args = json!({});
        let whole = |from| Whole::of(&Question::new("run_shell", "ls", "Run it?", &args), from, false);
        let job = "sub-agent:s1/yours-1";
        let (task, mut task_rx) = asks.put(Some(q(job)), whole(From::Job(job.into())));
        let (turns, mut turn_rx) = asks.put(None, whole(From::Turn));
        // The turn's answer (an "always" among them) does not reach a job's question.
        assert!(!asks.settle(task, Answer::Always), "a turn's answer, by a job's number");
        assert_eq!(task_rx.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        // Another job's answer, by this question's number, settles nothing either.
        assert_eq!(asks.settle_job("loop:1", task, Answer::Yes), None, "another job's answer");
        assert_eq!(asks.question("sub-agent:s1/yours-1").map(|(n, _)| n), Some(task), "it waits on");
        // Nor does a job's answer reach the turn's question.
        assert_eq!(asks.settle_job("sub-agent:s1/yours-1", turns, Answer::Yes), None, "the turn's, as a job's");
        assert_eq!(turn_rx.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        // The turn's end lets its own go, and the job's waits on until its own answer.
        asks.end_turn();
        assert!(turn_rx.try_recv().is_err());
        assert_eq!(
            asks.settle_job("sub-agent:s1/yours-1", task, Answer::Yes).as_deref(),
            Some("Run it? sub-agent:s1/yours-1")
        );
        assert_eq!(task_rx.try_recv(), Ok(Answer::Yes));
    }

    #[test]
    fn a_phones_answer_settles_the_question_it_was_shown_and_no_other() {
        let asks = Asks::default();
        let place = crate::ide_phone::question::Place { session: "s", folder: "/w", chat: None, computer: "PC" };
        let ask = |command: &str, from| {
            Whole::of(&Question::new("run_shell", command, "Run it?", &json!({"command": command})), from, false)
        };
        let why = |r: Result<(u64, Option<String>), Refused>| r.expect_err("not taken").why;
        let job = JobQuestion { job: "loop:2".into(), question: "?".into(), arguments: json!({}), change: vec![] };
        let (n, mut rx) = asks.put(Some(job), ask("ls", From::Job("loop:2".into())));
        let id = format!("job:loop:2:{n}");
        assert_eq!(asks.watch().borrow().as_deref(), Some(id.as_str()));
        // Nobody was told what it asks yet, so no answer is one to it.
        assert_eq!(why(asks.answered(&id, true, "")), "changed");
        let (_, whole) = asks.whole(&id).expect("it waits");
        let of = whole.told(n, &place, None).of.clone();
        for other in [format!("turn:{n}"), format!("job:loop:3:{n}"), format!("job:loop:2:{}", n + 1), "7".into()] {
            assert!(asks.whole(&other).is_none());
            assert_eq!(why(asks.answered(&other, true, &of)), "gone", "{other}");
        }
        assert!(rx.try_recv().is_err(), "it waits still");
        assert_eq!(asks.answered(&id, true, &of), Ok((n, Some("loop:2".into()))));
        assert_eq!(rx.try_recv(), Ok(Answer::Yes), "once, never always");
        assert_eq!(why(asks.answered(&id, true, &of)), "gone");
        assert_eq!(*asks.watch().borrow(), None);
        // One the phone was not shown whole can be denied there, and nothing else.
        let (n, mut rx) = asks.put(None, ask(&"x".repeat(300 * 1024), From::Turn));
        let id = format!("turn:{n}");
        let of = asks.whole(&id).expect("it waits").1.told(n, &place, None).of.clone();
        assert_eq!(why(asks.answered(&id, true, &of)), "too_long");
        assert_eq!(asks.answered(&id, false, &of), Ok((n, None)));
        assert_eq!(rx.try_recv(), Ok(Answer::No));
        // A picture of the screen, the turn's or a sub-agent's: a phone's yes leaves it waiting for the computer's.
        for of_job in [false, true] {
            let job = JobQuestion { job: "task:1".into(), question: "?".into(), arguments: json!({}), change: vec![] };
            let from = if of_job { From::Job("task:1".into()) } else { From::Turn };
            let args = json!({});
            let whole = Whole::of(&Question::new("screenshot", "the whole screen", "Take it?", &args), from, false);
            let (n, mut rx) = asks.put(of_job.then_some(job), whole);
            let id = asks.watch().borrow().clone().expect("it waits");
            let of = asks.whole(&id).expect("it waits").1.told(n, &place, None).of.clone();
            assert_eq!(why(asks.answered(&id, true, &of)), "failed");
            assert_eq!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty), "it waits still");
            if of_job {
                assert!(asks.settle_job("task:1", n, Answer::Yes).is_some());
            } else {
                assert!(asks.settle(n, Answer::Yes));
            }
            assert_eq!(rx.try_recv(), Ok(Answer::Yes), "the computer's own");
        }
    }

    #[test]
    fn a_long_turns_own_compaction_is_marked_in_its_page_between_the_two_steps_it_falls_between() {
        use ca_agent::Recorder;
        use ca_llm::{Message, ToolCall};
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(ca_session::Store::open(&dir.path().join("s.db")).expect("store")));
        let session = store.lock().expect("lock").create("/w", "qwen", "yolo").expect("session");
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        // A turn of three steps as the agent keeps it: each an answer with its call, then the call's result.
        r.record(&Message::user("longturn"), true);
        let step = |r: &mut crate::session::StoreRecorder, s: usize| {
            let id = format!("lt-{s}");
            let mut answer = Message::assistant(format!("Step {s}."));
            answer.tool_calls = vec![ToolCall { id: id.clone(), name: "run_shell".into(), arguments: "{}".into() }];
            r.record(&answer, false);
            r.record(&Message::tool(id, "ok"), false);
        };
        (1..=3).for_each(|s| step(&mut r, s));
        // Its first two steps summarized, the last kept as it was (its answer and its result): as the agent says it,
        // the compaction covers through the second step's result, a call's message within the turn.
        r.compacted("So far: steps 1 and 2.", 2);
        step(&mut r, 4);
        r.record(&Message::assistant("Step 5."), false);
        let s = store.lock().expect("lock");
        let (page, _, _) = thread_page(&s, &session, None, &[], &CallFacts::default(), &|_| None);
        // The same page for a phone, read with no driver.
        assert_eq!(kept_page(&s, &session, 10, None).0, page);
        let shape: Vec<String> = page
            .iter()
            .map(|m| match m["role"].as_str() {
                Some("mark") => format!("mark after {}", m["after_q"]),
                Some(role) => format!("{role} {}", m["text"].as_str().unwrap_or("")),
                None => "?".into(),
            })
            .collect();
        let want = [
            "user longturn",
            "assistant Step 1.",
            "tool ok",
            "assistant Step 2.",
            "tool ok",
            "mark after 1",
            "assistant Step 3.",
            "tool ok",
            "assistant Step 4.",
            "tool ok",
            "assistant Step 5.",
        ];
        assert_eq!(shape, want);
        // What it covers is marked so, the turn's question with it; nothing after the mark is.
        let mark = shape.iter().position(|m| m.starts_with("mark")).expect("a mark");
        assert!(page[..mark].iter().all(|m| m["covered"] == true));
        assert!(page[mark + 1..].iter().all(|m| m["covered"].is_null()));
        // Asked for one turn of two, it holds the last and says how many come before, and where to ask on from.
        drop(s);
        r.record(&Message::user("and now?"), true);
        r.record(&Message::assistant("Done."), false);
        let s = store.lock().expect("lock");
        let (last, earlier, first, unread) = kept_page(&s, &session, 1, None);
        assert_eq!((last.len(), earlier, first, unread), (2, 1, 2, 0), "{last:?}");
        let (before, earlier, first, _) = kept_page(&s, &session, 1, Some(first));
        assert_eq!((before.len(), earlier, first), (page.len(), 0, 1));
    }

    /// A run_code call read back is drawn as it ran. Without `safe` in its arguments (the person's default ran it),
    /// it is marked as the session kept how it ran, or as this run did: a refused safe call, and a safe one whose
    /// result a hook's words or a note follow, are safe; a default-full one is full. A call kept before that was
    /// is safe only where its result's last line is a safe run's, and else has no mark.
    #[test]
    fn a_run_code_call_read_back_says_safe_only_where_it_ran_safe() {
        use ca_agent::Recorder;
        use ca_llm::{Message, ToolCall};
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(ca_session::Store::open(&dir.path().join("s.db")).expect("store")));
        let session = store.lock().expect("lock").create("/w", "qwen", "ask").expect("session");
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        r.record(&Message::user("count"), true);
        let calls = [
            ("old", r#"{"code":"print(1)"}"#, "1\n[ok]"),
            ("unsaid-full", r#"{"code":"print(2)"}"#, "2\n[ok]"),
            ("unsaid-safe", r#"{"code":"print(3)"}"#, "3\n[ok]\n[safe: no network, no tools; writes only in /s/work]"),
            ("full", r#"{"code":"print(4)","safe":false}"#, "4\n[ok]"),
            (
                "safe",
                r#"{"code":"print(5)","safe":true}"#,
                "5\n[ok]\n[safe: no network, no tools; writes only in /s/work]",
            ),
            // A full run whose program prints a safe run's last line: its status still follows.
            ("forged", r#"{"code":"print(6)"}"#, "[safe: no network, no tools; writes only in /x]\n[ok]"),
            ("kept-full", r#"{"code":"print(7)"}"#, "7\n[ok]"),
            (
                "kept-safe-hooked",
                r#"{"code":"print(8)"}"#,
                "8\n[ok]\n[safe: no network, no tools; writes only in /s/work]\n(A hook of the person's says: x)",
            ),
            (
                "refused-safe",
                r#"{"code":"print(9)"}"#,
                "A safe run needs a sandbox, and there is none here. Nothing was run.",
            ),
            ("this-run-full", r#"{"code":"print(10)"}"#, "10\n[ok]"),
            // A hook made the model's safe call a full one, and the other way round.
            ("hooked-full", r#"{"code":"print(11)","safe":true}"#, "11\n[ok]"),
            (
                "hooked-safe",
                r#"{"code":"print(12)","safe":false}"#,
                "12\n[ok]\n[safe: no network, no tools; writes only in /s/work]",
            ),
            ("this-run-hooked-full", r#"{"code":"[safe] print(13)","safe":true}"#, "13\n[ok]"),
        ];
        let kept: HashMap<&str, bool> = [
            ("kept-full", false),
            ("kept-safe-hooked", true),
            ("refused-safe", true),
            ("forged", false),
            ("hooked-full", false),
            ("hooked-safe", true),
        ]
        .into();
        for (id, args, result) in calls {
            let mut answer = Message::assistant("");
            answer.tool_calls = vec![ToolCall { id: id.into(), name: "run_code".into(), arguments: args.into() }];
            r.record(&answer, false);
            let seq = r.record(&Message::tool(id.to_string(), result), false).expect("kept");
            if let Some(safe) = kept.get(id) {
                let mut fields = serde_json::Map::new();
                fields.insert("safe".into(), json!(safe));
                store.lock().expect("lock").merge_details(&session, seq, &fields).expect("details");
            }
        }
        let facts = CallFacts::default();
        facts.keep(&session, "this-run-full", Fact { ok: true, ms: 1, status: "done", safe: Some(false) });
        facts.keep(&session, "this-run-hooked-full", Fact { ok: true, ms: 1, status: "done", safe: Some(false) });
        let t: Arc<dyn ca_tools::Tool> = Arc::new(ca_agent::code_mode::RunCode::default());
        let d = t.def();
        let tools: Vec<ToolOf> = vec![(d.name, d.parameters, t)];
        let s = store.lock().expect("lock");
        let (page, _, _) = thread_page(&s, &session, None, &tools, &facts, &|_| None);
        let subjects: Vec<(String, String)> = page
            .iter()
            .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
            .map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["subject"].as_str().unwrap_or("").to_string()))
            .collect();
        let want = [
            ("old", "print(1)"),
            ("unsaid-full", "print(2)"),
            ("unsaid-safe", "[safe] print(3)"),
            ("full", "[full] print(4)"),
            ("safe", "[safe] print(5)"),
            ("forged", "[full] print(6)"),
            ("kept-full", "[full] print(7)"),
            ("kept-safe-hooked", "[safe] print(8)"),
            ("refused-safe", "[safe] print(9)"),
            ("this-run-full", "[full] print(10)"),
            ("hooked-full", "[full] print(11)"),
            ("hooked-safe", "[safe] print(12)"),
            ("this-run-hooked-full", "[full] [safe] print(13)"),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(subjects, want);
        // Its arguments say how it ran too.
        let safe_of = |id: &str| {
            page.iter()
                .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
                .find(|c| c["id"] == id)
                .map(|c| c["arguments"]["safe"].clone())
        };
        assert_eq!(safe_of("hooked-full"), Some(json!(false)));
        assert_eq!(safe_of("hooked-safe"), Some(json!(true)));
    }

    /// A call refused (by plan mode, a rule, a safe run with no sandbox), denied by the person or failed is drawn so
    /// after a start too, as its turn's end kept it, whatever the tool; one that ran well is done, and a call of this
    /// run is drawn as this run saw it.
    #[test]
    fn a_call_that_did_not_end_well_reads_back_as_it_ended() {
        use ca_agent::Recorder;
        use ca_llm::{Message, ToolCall};
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(ca_session::Store::open(&dir.path().join("s.db")).expect("store")));
        let session = store.lock().expect("lock").create("/w", "qwen", "plan").expect("session");
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        r.record(&Message::user("go"), true);
        let calls = [
            ("plan-full", "run_code", r#"{"code":"print(1)","safe":false}"#, "plan mode: nothing is changed", "denied"),
            ("no-sandbox", "run_code", r#"{"code":"print(2)","safe":true}"#, "A safe run needs a sandbox", "denied"),
            ("ruled", "read_file", r#"{"path":".env"}"#, "a kept rule refuses it (read_file(.env*))", "denied"),
            ("broke", "read_file", r#"{"path":"gone.txt"}"#, "No such file: gone.txt", "failed"),
            ("fine", "read_file", r#"{"path":"a.txt"}"#, "hello", "done"),
        ];
        let live = CallFacts::default();
        for (id, name, args, result, status) in calls {
            let mut answer = Message::assistant("");
            answer.tool_calls = vec![ToolCall { id: id.into(), name: name.into(), arguments: args.into() }];
            r.record(&answer, false);
            r.record(&Message::tool(id.to_string(), result), false).expect("kept");
            let safe = (name == "run_code").then(|| args.contains("true"));
            live.keep(&session, id, Fact { ok: status == "done", ms: if id == "broke" { 7 } else { 0 }, status, safe });
        }
        live.keep_in(&session, &store.lock().expect("lock"));
        let tools: Vec<ToolOf> = ca_tools::builtin()
            .into_iter()
            .chain([Arc::new(ca_agent::code_mode::RunCode::default()) as Arc<dyn ca_tools::Tool>])
            .map(|t| {
                let d = t.def();
                (d.name, d.parameters, t)
            })
            .collect();
        let s = store.lock().expect("lock");
        let drawn = |facts: &CallFacts| -> Vec<(String, Value, Value)> {
            let (page, _, _) = thread_page(&s, &session, None, &tools, facts, &|_| None);
            page.iter()
                .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
                .map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["ok"].clone(), c["status"].clone()))
                .collect()
        };
        let (page, _, _) = thread_page(&s, &session, None, &tools, &CallFacts::default(), &|_| None);
        let ms: Vec<Value> = page
            .iter()
            .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
            .map(|c| c["ms"].clone())
            .collect();
        assert_eq!(ms, [json!(0), json!(0), json!(0), json!(7), Value::Null], "how long each ran, as kept");
        let want = |fine: (Value, Value)| {
            vec![
                ("plan-full".to_string(), json!(false), json!("denied")),
                ("no-sandbox".to_string(), json!(false), json!("denied")),
                ("ruled".to_string(), json!(false), json!("denied")),
                ("broke".to_string(), json!(false), json!("failed")),
                ("fine".to_string(), fine.0, fine.1),
            ]
        };
        assert_eq!(drawn(&CallFacts::default()), want((Value::Null, Value::Null)), "after a start");
        assert_eq!(drawn(&live), want((json!(true), json!("done"))), "as this run saw them");
    }

    #[test]
    fn a_turn_says_its_live_line_and_its_slowest_tools_and_a_compaction_says_no_live_line() {
        let drain = |rx: &mut broadcast::Receiver<String>| {
            let mut got = Vec::new();
            while let Ok(l) = rx.try_recv() {
                got.push(serde_json::from_str::<Value>(&l).expect("json"));
            }
            got
        };
        let (out, mut rx) = broadcast::channel(64);
        let mut ev = PageEvents::new(out.clone(), None);
        ev.text(&"a".repeat(400));
        assert!(drain(&mut rx).iter().all(|v| v["type"] != "live"), "a summary is no turn: no live line");
        // As the session's own turn (it has handles; here only the flag, which they set).
        let mut ev = PageEvents::new(out, None);
        ev.says_live = true;
        ev.text(&"a".repeat(400));
        let live: Vec<Value> = drain(&mut rx).into_iter().filter(|v| v["type"] == "live").collect();
        assert_eq!((live.len(), live[0]["tokens"].as_u64(), live[0]["approx"].as_bool()), (1, Some(100), Some(true)));
        // A call's end keeps its time under its tool's name; two reads and a command.
        let args = json!({});
        for (name, ms) in [("read_file", 40_u64), ("run_shell", 5000), ("read_file", 60)] {
            let call = Call { id: "c", name, subject: "s", arguments: &args };
            ev.tool_start(&call);
            ev.tool_end(&call, &Output::ok("fine"), std::time::Duration::from_millis(ms));
        }
        let mut used = json!({"ms": 6000});
        ev.tool_times.put(&mut used);
        assert_eq!(
            used["slow_tools"],
            json!([{"tool": "run_shell", "ms": 5000, "calls": 1}, {"tool": "read_file", "ms": 100, "calls": 2}])
        );
        assert!(!used.to_string().contains("\"s\""), "no call's subject: {used}");
    }

    /// A call's end says who decided it, whether it ran or not; one nobody told of (a provider's app's) says nothing.
    #[test]
    fn a_calls_end_says_who_decided_it() {
        use ca_agent::policy::why::Ground;
        let (out, mut rx) = broadcast::channel(64);
        let mut ev = PageEvents::new(out, None);
        let args = json!({});
        let call = |id| Call { id, name: "run_shell", subject: "make", arguments: &args };
        ev.tool_decided(&call("a"), &ca_agent::Decided::runs(Ground::SetToAllow));
        ev.tool_start(&call("a"));
        ev.tool_end(&call("a"), &Output::ok("fine"), std::time::Duration::ZERO);
        ev.tool_decided(&call("b"), &ca_agent::Decided::refused(Ground::PlanMode, "no"));
        ev.tool_not_run(&call("b"), "no", true);
        ev.tool_start(&call("c"));
        ev.tool_end(&call("c"), &Output::ok("fine"), std::time::Duration::ZERO);
        let mut ends = Vec::new();
        while let Ok(l) = rx.try_recv() {
            let v: Value = serde_json::from_str(&l).expect("json");
            assert!(v["type"] == "tool_end" || v.get("by").is_none(), "{v}");
            if v["type"] == "tool_end" {
                ends.push((v["id"].clone(), v["by"].clone()));
            }
        }
        let said = |word: &str, words: &str| json!({"word": word, "words": words});
        assert_eq!(
            ends,
            [
                (json!("a"), said("set-to-allow", "your setting for this tool (Allow)")),
                (json!("b"), said("plan-mode", "plan mode")),
                (json!("c"), Value::Null),
            ]
        );
    }

    /// Read back, a call says who decided it as the session kept it with its result, else as this run knows it; a
    /// session of an older version says nothing.
    #[test]
    fn a_thread_read_back_says_who_decided_its_calls_where_that_is_known() {
        use ca_llm::{Message, ToolCall};
        let s = ca_session::Store::in_memory().expect("store");
        let session = s.create("/w", "m", "ask").expect("create");
        s.append(&session, &Message::user("go"), true).expect("asked");
        let mut m = Message::assistant("");
        let call = |id: &str| ToolCall { id: id.into(), name: "run_shell".into(), arguments: "{}".into() };
        m.tool_calls = ["kept", "this-run", "older"].map(call).into();
        s.append(&session, &m, false).expect("calls");
        for id in ["kept", "this-run", "older"] {
            let seq = s.append(&session, &Message::tool(id, "ok"), false).expect("result");
            if id == "kept" {
                let fields = json!({"by": "always", "by_words": "your \"always\" in this session"});
                s.merge_details(&session, seq, fields.as_object().expect("fields")).expect("details");
            }
        }
        let facts = CallFacts::default();
        for id in ["kept", "this-run"] {
            facts.keep_decided(&session, id, &json!({"word": "mode", "words": "yolo mode"}));
        }
        let decided = |facts: &CallFacts| -> Vec<Value> {
            let (page, _, _) = thread_page(&s, &session, None, &[], facts, &|_| None);
            page.iter()
                .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
                .map(|c| c["by"]["words"].clone())
                .collect()
        };
        let always = json!("your \"always\" in this session");
        assert_eq!(decided(&facts), [always.clone(), json!("yolo mode"), Value::Null]);
        assert_eq!(decided(&CallFacts::default()), [always, Value::Null, Value::Null], "after a start");
    }

    #[test]
    fn each_step_is_told_how_long_it_thought_itself_not_the_turn_so_far() {
        use std::time::{Duration, Instant};
        let (out, mut rx) = broadcast::channel(16);
        let mut ev = PageEvents::new(out, None);
        let mut thought = |ev: &mut PageEvents, ago: u64, then: &dyn Fn(&mut PageEvents)| {
            ev.thinking = Some(Instant::now() - Duration::from_millis(ago));
            then(ev);
            loop {
                let v: Value = serde_json::from_str(&rx.try_recv().expect("a message")).expect("json");
                if v["type"] == "thought" {
                    return v["ms"].as_u64().expect("ms");
                }
            }
        };
        // The first step thinks 3 s, then writes; thinking again in the same step goes on from there.
        let first = thought(&mut ev, 3_000, &|ev| ev.text("Looking."));
        assert!((3_000..4_000).contains(&first), "{first}");
        let again = thought(&mut ev, 1_000, &|ev| ev.step_end());
        assert!((4_000..5_000).contains(&again), "{again}: the step's thinking in all");
        // The next step thinks 1 s: told 1 s, not the turn's 5 s.
        let second = thought(&mut ev, 1_000, &|ev| ev.text("Done."));
        assert!((1_000..2_000).contains(&second), "{second}");
    }

    #[test]
    fn how_a_turn_ended_is_said_with_its_last_message_not_its_request() {
        let mut messages = vec![
            json!({"role": "user", "turn": 1, "ended": "failed", "error": "no model"}),
            json!({"role": "user", "turn": 2, "ended": "stopped", "error": null}),
            json!({"role": "assistant", "turn": 2}),
            json!({"role": "tool", "turn": 2}),
            json!({"role": "user", "turn": 3}),
        ];
        turn_ends_last(&mut messages);
        assert_eq!(messages[0], json!({"role": "user", "turn": 1, "ended": "failed", "error": "no model"}));
        assert_eq!(messages[1], json!({"role": "user", "turn": 2}));
        assert_eq!(messages[2], json!({"role": "assistant", "turn": 2}));
        assert_eq!(messages[3], json!({"role": "tool", "turn": 2, "ended": "stopped"}));
        assert_eq!(messages[4], json!({"role": "user", "turn": 3}));
        // The time of a turn stopped before the model said anything goes with how it ended.
        let mut quick = vec![
            json!({"role": "user", "text": "three", "turn": 3, "ended": "stopped", "usage": {"ms": 900}}),
            json!({"role": "user", "text": "four", "turn": 4, "ended": "stopped", "usage": {"ms": 800}}),
            json!({"role": "assistant", "text": "Half", "turn": 4, "tools": ["read_file"]}),
            json!({"role": "tool", "text": "result", "turn": 4}),
        ];
        turn_ends_last(&mut quick);
        assert_eq!((&quick[0]["ended"], &quick[0]["usage"]), (&json!("stopped"), &json!({"ms": 900})));
        assert_eq!(quick[1].get("usage"), None);
        assert_eq!((&quick[2]["usage"], &quick[3]["ended"]), (&json!({"ms": 800}), &json!("stopped")));
    }

    #[test]
    fn a_kept_request_is_shown_with_its_details_as_a_note_or_as_read_meanwhile() {
        let kept = json!({"typed": "explain", "quote": "the part", "text": "not this", "skill": "review"});
        let mut v = json!({"role": "user", "text": "@a.rs\n…\nexplain", "turn": 2, "q": 3});
        question_details(&mut v, true, Some(&kept));
        assert_eq!(v["typed"], "explain");
        assert_eq!(v["quote"], "the part");
        assert_eq!(v["skill"], "review");
        assert_eq!(v["text"], "@a.rs\n…\nexplain", "the words the model read stay");
        assert!(v.get("taken_in").is_none() && v.get("note").is_none());
        // The second request of a turn was read at its next step; a note of Code Arena's is said as such.
        let mut v = json!({"role": "user", "text": "and the tests", "turn": 2});
        question_details(&mut v, false, None);
        assert_eq!(v["taken_in"], true);
        let mut v = json!({"role": "user", "text": "(Code Arena: loop 2's run 1 (x) reports:\nok)", "turn": 2});
        question_details(&mut v, false, None);
        assert_eq!((v["note"].clone(), v.get("taken_in")), (json!(true), None));
    }

    #[test]
    fn a_notes_turn_is_no_question_but_says_the_question_it_is_part_of_and_a_goals_start_is_one() {
        let s = ca_session::Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        for (text, first) in [
            ("(Code Arena: job 1 `make` ended. The end of its output:)", true),
            ("the job's step", false),
            ("(Code Arena) Goal: make it pass", true),
            ("a step", false),
            ("(Code Arena) Goal (turn 2): make it pass", true),
            ("another step", false),
            ("question 2", true),
            ("answer 2", false),
            ("(Code Arena: job 2 `make` ended. The end of its output:)", true),
            ("the job's step", false),
        ] {
            let m = if first { ca_llm::Message::user(text) } else { ca_llm::Message::assistant(text) };
            s.append(&id, &m, first).expect("kept");
        }
        let (page, _, _) = thread_page(&s, &id, None, &[], &CallFacts::default(), &|_| None);
        let users: Vec<(Value, Value, Value)> = page
            .iter()
            .filter(|m| m["role"] == "user")
            .map(|m| (m["q"].clone(), m["note"].clone(), m["within"].clone()))
            .collect();
        assert_eq!(
            users,
            [
                (Value::Null, json!(true), json!(0)),
                (json!(1), json!(true), Value::Null),
                (Value::Null, json!(true), json!(1)),
                (json!(2), Value::Null, Value::Null),
                (Value::Null, json!(true), json!(2)),
            ]
        );
    }

    #[test]
    fn a_skill_is_named_only_when_the_model_was_given_its_instructions() {
        assert_eq!(skill_of("/review the parser", "Use the skill review: follow…"), Some("review".into()));
        assert_eq!(skill_of("/explain it", "Explain this: it"), None);
        assert_eq!(skill_of("review", "Use the skill review: follow…"), None);
    }

    #[tokio::test]
    async fn a_kept_browser_call_shows_the_address_it_was_asked_about_after_a_reload_and_a_resume() {
        use ca_agent::Recorder;
        use ca_llm::{Message, ToolCall};
        use ca_tools::browser::{Browsers, fake::Fake};
        let fake = Fake::start().await;
        let b = Arc::new(Browsers::at(&fake.url()));
        ca_tools::browser::screen::person_go(&b, Some("https://example.com/cart"), None).await.expect("go");
        // Its navigation's events read before the call is asked about.
        fake.answer("Echo.sync", json!({}));
        let live = b.running().await.expect("live");
        live.cdp.call(None, "Echo.sync", json!({}), ca_tools::browser::LIMIT).await.expect("sync");
        drop(live);
        let tools: Vec<ToolOf> = ca_tools::browser::tools(&b, None)
            .into_iter()
            .map(|t| {
                let d = t.def();
                (d.name, d.parameters, t)
            })
            .collect();
        let click = tools.iter().find(|(n, _, _)| n == "browser_click").map(|(_, _, t)| t.clone()).expect("click");
        // Asked about as the turn asks: its page's address put in, which the model's own arguments do not hold.
        let said = click.subject(&click.given(json!({"x": 5, "y": 5})));
        assert_eq!(said, "https://example.com/cart");
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(ca_session::Store::open(&dir.path().join("s.db")).expect("store")));
        let session = store.lock().expect("lock").create("/w", "qwen", "ask").expect("session");
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        r.record(&Message::user("buy it"), true);
        let mut answer = Message::assistant("Clicking.");
        answer.tool_calls =
            vec![ToolCall { id: "bc".into(), name: "browser_click".into(), arguments: r#"{"x":5,"y":5}"#.into() }];
        r.record(&answer, false);
        r.record(&Message::tool("bc".to_string(), "Clicked the point 5, 5."), false);
        let subject = |facts: &CallFacts| {
            let s = store.lock().expect("lock");
            let (page, _, _) = thread_page(&s, &session, None, &tools, facts, &|_| None);
            page.iter().find_map(|m| m["tool_calls"].get(0).map(|c| c["subject"].clone())).expect("the call")
        };
        // Read from its arguments alone, it is about no page.
        assert_eq!(subject(&CallFacts::default()), "");
        // A face reloaded in this run: as it was said.
        let facts = CallFacts::default();
        facts.keep_subject(&session, "bc", &said);
        assert_eq!(subject(&facts), said.as_str());
        // The turn ended and the session was resumed by another run: kept with its result.
        keep_subjects_in(&store.lock().expect("lock"), &session, &facts, &tools);
        assert_eq!(subject(&CallFacts::default()), said.as_str());
        drop(fake);
    }

    #[test]
    fn a_run_code_call_keeps_its_own_subject_when_a_tool_its_program_called_was_asked_about() {
        use ca_agent::Recorder;
        use ca_agent::code_mode::FULL_MARK;
        use ca_llm::{Message, ToolCall};
        let rc: Arc<dyn ca_tools::Tool> = Arc::new(ca_agent::code_mode::RunCode::default());
        let d = rc.def();
        let tools: Vec<ToolOf> = vec![(d.name, d.parameters, rc.clone())];
        let args = r#"{"code":"import arena\narena.local.write_file(path='notes.txt', content='x')","safe":false}"#;
        let said = rc.subject(&serde_json::from_str(args).expect("json"));
        assert!(said.starts_with(FULL_MARK), "{said}");
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(ca_session::Store::open(&dir.path().join("s.db")).expect("store")));
        let session = store.lock().expect("lock").create("/w", "qwen", "ask").expect("session");
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        r.record(&Message::user("write the notes"), true);
        let mut answer = Message::assistant("Writing.");
        answer.tool_calls = vec![ToolCall { id: "rc".into(), name: "run_code".into(), arguments: args.into() }];
        r.record(&answer, false);
        r.record(&Message::tool("rc".to_string(), "Wrote notes.txt."), false);
        let subject = |facts: &CallFacts| {
            let s = store.lock().expect("lock");
            let (page, _, _) = thread_page(&s, &session, None, &tools, facts, &|_| None);
            page.iter().find_map(|m| m["tool_calls"].get(0).map(|c| c["subject"].clone())).expect("the call")
        };
        // As the turn tells it: the run starts, then its program's write is asked about under the run's id.
        let facts = CallFacts::default();
        facts.keep_subject(&session, "rc", &said);
        facts.keep_subject_first(&session, "rc", "notes.txt");
        assert_eq!(subject(&facts), said.as_str());
        keep_subjects_in(&store.lock().expect("lock"), &session, &facts, &tools);
        assert_eq!(subject(&CallFacts::default()), said.as_str());
        // A session kept before this was told apart, with the program's tool's subject: its own is shown.
        let stale = CallFacts::default();
        stale.keep_subject(&session, "rc", "notes.txt");
        keep_subjects_in(&store.lock().expect("lock"), &session, &stale, &tools);
        assert_eq!(subject(&CallFacts::default()), said.as_str());
        assert_eq!(subject(&stale), said.as_str());
    }

    #[test]
    fn a_run_code_call_of_this_run_read_back_keeps_the_mark_it_ran_with_not_the_one_asked() {
        use ca_agent::code_mode::{FULL_MARK, SAFE_MARK, without_mark};
        let rc: Arc<dyn ca_tools::Tool> = Arc::new(ca_agent::code_mode::RunCode::default());
        let d = rc.def();
        let tools: Vec<ToolOf> = vec![(d.name, d.parameters, rc.clone())];
        let schemas: Vec<(String, Value)> = tools.iter().map(|(n, s, _)| (n.clone(), s.clone())).collect();
        let args = r#"{"code":"print(1)","safe":false}"#;
        let asked = rc.subject(&serde_json::from_str(args).expect("json"));
        assert!(asked.starts_with(FULL_MARK), "{asked}");
        let message = |v: Value| -> ca_llm::Message { serde_json::from_value(v).expect("a message") };
        let step =
            message(json!({"role": "assistant", "tool_calls": [{"id": "rc", "name": "run_code", "arguments": args}]}));
        let after = [ca_session::Stored {
            seq: 2,
            turn: 1,
            message: message(json!({"role": "tool", "tool_call_id": "rc", "content": "1"})),
        }];
        let read = |c: &ca_llm::ToolCall| read_call(c, &tools, &schemas);
        // A hook made it safe: it ran safe, though the model asked for a full run, and this run kept the subject asked.
        let fact = |id: &str| (id == "rc").then_some(Fact { ok: true, ms: 3, status: "done", safe: Some(true) });
        let mut calls = kept_calls(&step, &after, &read, &fact, &HashMap::new());
        let ran = format!("{SAFE_MARK}{}", without_mark(&asked));
        assert_eq!(calls[0]["subject"], ran.as_str());
        let of_run = |id: &str| (id == "rc").then(|| asked.clone());
        add_subjects(&mut calls, &after, &HashMap::new(), &of_run);
        assert_eq!(calls[0]["subject"], ran.as_str(), "the mark it ran with stays");
        // Kept with its result (the program as asked): the same.
        let details = HashMap::from([(2, json!({"subject": asked, "safe": true}))]);
        let mut calls = kept_calls(&step, &after, &read, &|_| None, &details);
        add_subjects(&mut calls, &after, &details, &|_| None);
        assert_eq!(calls[0]["subject"], ran.as_str());
    }

    #[test]
    fn a_kept_call_carries_its_arguments_its_results_start_and_how_it_ended_in_this_run() {
        let message = |v: Value| -> ca_llm::Message { serde_json::from_value(v).expect("a message") };
        let stored = |m: ca_llm::Message| ca_session::Stored { seq: 0, turn: 1, message: m };
        let step = message(json!({"role": "assistant", "tool_calls": [
            {"id": "a", "name": "read_file", "arguments": "{\"path\":\"src/a.rs\"}"},
            {"id": "b", "name": "run_shell", "arguments": "{\"command\":\"rm -rf x\"}"},
            {"id": "c", "name": "grep", "arguments": "{\"pattern\":\"x\"}"},
            {"id": "d", "name": "write_file", "arguments": "{\"path\":\"b.rs\"}"},
        ]}));
        let said_no = format!("{}.", ca_agent::SAID_NO);
        let after = [
            stored(message(json!({"role": "tool", "tool_call_id": "a",
                "content": format!("{}\n(Saved image/png as /p/.code-arena/media/d-1.png: …)", "x".repeat(SHOWN_RESULT))}))),
            stored(message(json!({"role": "tool", "tool_call_id": "b", "content": said_no}))),
            stored(message(json!({"role": "tool", "tool_call_id": "d", "content": ca_agent::NOT_ENDED}))),
        ];
        let read = |c: &ca_llm::ToolCall| Read {
            name: c.name.clone(),
            arguments: serde_json::from_str(&c.arguments).unwrap_or(Value::Null),
            subject: "s".into(),
        };
        let fact = |id: &str| (id == "a").then_some(Fact { ok: true, ms: 12, status: "done", safe: None });
        let calls = kept_calls(&step, &after, &read, &fact, &HashMap::new());
        assert_eq!(calls[0]["arguments"]["path"], "src/a.rs");
        assert_eq!((&calls[0]["done"], &calls[0]["cut"], &calls[0]["ms"]), (&json!(true), &json!(true), &json!(12)));
        assert_eq!(calls[0]["text"].as_str().map(|t| t.chars().count()), Some(SHOWN_RESULT));
        assert_eq!(calls[0]["media"], json!([".code-arena/media/d-1.png"]), "found past the cut");
        assert!(calls[1].get("media").is_none());
        // Said no to, though not in this run: the result's words say it.
        assert_eq!((&calls[1]["ok"], &calls[1]["status"]), (&json!(false), &json!("denied")));
        // No result: it did not run, and says nothing of how it ended.
        assert_eq!(calls[2]["done"], false);
        assert!(calls[2].get("ok").is_none() && calls[2].get("text").is_none());
        // Its turn was stopped before it ended: it has a result, but did not run as asked.
        assert_eq!(
            (&calls[3]["done"], &calls[3]["ok"], &calls[3]["status"]),
            (&json!(true), &json!(false), &json!("skipped"))
        );
    }

    #[test]
    fn a_command_read_back_with_no_fact_of_this_run_says_how_it_ended_by_its_results_head() {
        let message = |v: Value| -> ca_llm::Message { serde_json::from_value(v).expect("a message") };
        let stored = |m: ca_llm::Message| ca_session::Stored { seq: 0, turn: 1, message: m };
        let step = message(json!({"role": "assistant", "tool_calls": [
            {"id": "a", "name": "run_shell", "arguments": "{\"command\":\"cargo test\"}"},
            {"id": "b", "name": "run_shell", "arguments": "{\"command\":\"ls\"}"},
            {"id": "c", "name": "run_shell", "arguments": "{\"command\":\"sleep 900\"}"},
            {"id": "d", "name": "run_shell", "arguments": "{\"command\":\"make\",\"no_time_limit\":true}"},
            {"id": "e", "name": "read_file", "arguments": "{\"path\":\"Exit code 1\"}"},
        ]}));
        let result =
            |id: &str, content: &str| stored(message(json!({"role": "tool", "tool_call_id": id, "content": content})));
        let after = [
            result("a", "Exit code 101\nerror: test failed"),
            result("b", "Exit code 0\nsrc"),
            result("c", "Stopped after 600 s (its limit). Give a longer timeout (at most 600), or run it in parts.\n"),
            result(
                "d",
                "Job 3 runs with no time limit. You are told when it ends, with its exit code and the end of its output.",
            ),
            result("e", "Exit code 1\n(a file's first line)"),
        ];
        let read = |c: &ca_llm::ToolCall| Read {
            name: c.name.clone(),
            arguments: serde_json::from_str(&c.arguments).unwrap_or(Value::Null),
            subject: "s".into(),
        };
        let calls = kept_calls(&step, &after, &read, &|_| None, &HashMap::new());
        let ended = |n: usize| (calls[n]["ok"].clone(), calls[n]["status"].clone());
        assert_eq!(ended(0), (json!(false), json!("failed")), "a failed command stays failed after a restart");
        assert_eq!(ended(1), (json!(true), json!("done")));
        assert_eq!(ended(2), (json!(false), json!("failed")), "stopped at its time limit");
        // A job started ran well as a call; a read whose file says the words is no command.
        assert!(calls[3].get("ok").is_none() && calls[4].get("ok").is_none());
        assert_eq!(shell_ended_well("Exit code 137: killed by SIGKILL\n"), Some(false));
        assert_eq!(shell_ended_well("Ended by a signal\n(no output)"), Some(false));
    }

    #[test]
    fn a_servers_marked_rows_are_shown_as_it_gave_them() {
        let rows = r#"[{"name": "b"}, {"name": "a"}]"#;
        assert_eq!(shown_result(&ca_tools::untrusted::wrap(rows)), (rows.to_string(), false));
        let long = ca_tools::untrusted::wrap(&"y".repeat(SHOWN_RESULT));
        assert_eq!(shown_result(&long), ("y".repeat(SHOWN_RESULT), false), "the markers take none of its room");
    }

    #[test]
    fn a_calls_long_argument_is_shown_by_its_start_and_the_rest_as_it_is() {
        let long = "y".repeat(SHOWN_ARGUMENT + 1);
        let v = shown_arguments(&json!({"content": long, "n": 3, "list": ["a"]}));
        assert!(v["content"].as_str().is_some_and(|s| s.ends_with('…') && s.chars().count() == SHOWN_ARGUMENT + 1));
        assert_eq!((&v["n"], &v["list"]), (&json!(3), &json!(["a"])));
    }

    #[test]
    fn a_question_says_its_title_what_always_spares_and_lays_reading() {
        let args = json!({"command": "rm -rf ../build", "timeout": 0});
        let q = Question {
            tool: "run_shell",
            subject: "[no time limit] rm -rf ../build",
            title: "Run this command?",
            arguments: &args,
            always: None,
            risk: Some(ca_agent::Risk { destructive: 0.96, outside: 0.93, network: 0.03 }),
            timeless: true,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        };
        let m = ask_message(4, &q);
        assert_eq!((&m["type"], &m["id"], &m["tool"]), (&json!("ask"), &json!(4), &json!("run_shell")));
        assert_eq!(
            (&m["title"], &m["always"], &m["timeless"]),
            (&json!("Run this command?"), &json!(null), &json!(true))
        );
        assert_eq!(m["risk"], json!({"destructive": 0.96, "outside": 0.93, "network": 0.03}));
        assert_eq!(m["arguments"]["command"], "rm -rf ../build");
        assert!(m.get("change").is_none(), "no edit: as before");
        let long =
            json!({"path": "a", "old_string": "a", "new_string": format!("{}\nend", "y".repeat(SHOWN_ARGUMENT))});
        let edit = ask_message(6, &Question { tool: "edit_file", subject: "a", arguments: &long, ..q });
        assert!(!edit["arguments"]["new_string"].as_str().expect("text").contains("end"));
        assert_eq!(edit["change"][0]["lines"][2][3], "end", "from the whole of it");
        let q =
            Question { always: Some("Always for this session: no more questions about file edits."), risk: None, ..q };
        let m = ask_message(5, &q);
        assert_eq!((m["risk"].is_null(), m["always"].as_str().is_some()), (true, true));
    }

    #[test]
    fn the_session_runs_what_came_too_late_first_then_what_it_says_next_itself() {
        let inbox = Mutex::new(vec!["and the tests".to_string(), "then commit".to_string()]);
        let mut said = Some("Goal (turn 2): make it pass".to_string());
        // What the person sent while the last turn wrote its last words, as one message of its own.
        assert_eq!(next_turn(&mut said, &inbox), Some(("and the tests\nthen commit".into(), How::Late)));
        assert!(inbox.lock().expect("lock").is_empty(), "taken out: the turn's first step does not read it again");
        assert!(said.is_some(), "what the session says next waits its turn");
        assert_eq!(next_turn(&mut said, &inbox), Some(("Goal (turn 2): make it pass".into(), How::Carried)));
        assert!(How::Carried.by_itself() && !How::Late.by_itself() && !How::Typed.by_itself());
        assert_eq!(next_turn(&mut said, &inbox), None, "then the faces are listened to again");
    }

    #[test]
    fn a_turn_stopped_or_failed_ends_the_chain_but_not_what_the_person_sent_meanwhile() {
        let end = |stopped: bool, error: Option<&str>| TurnEnd {
            message: "Goal (turn 2): make it pass".into(),
            outcome: None,
            stopped,
            error: error.map(str::to_string),
            took: std::time::Duration::from_secs(1),
            carried: true,
            goal: None,
        };
        let next = || Some("Goal (turn 3): make it pass".to_string());
        let mut said = next();
        chain_ends(&end(false, None), &mut said);
        assert!(said.is_some(), "a turn that ended by itself carries on");
        chain_ends(&end(false, Some("the gateway is out of reach")), &mut said);
        assert_eq!(said, None, "not on against a model that does not answer");
        let inbox = Mutex::new(vec!["no, the other file".to_string()]);
        let mut said = next();
        chain_ends(&end(true, None), &mut said);
        assert_eq!(next_turn(&mut said, &inbox), Some(("no, the other file".into(), How::Late)));
        assert_eq!(next_turn(&mut said, &inbox), None, "the session says nothing more by itself");
    }

    #[test]
    fn a_jobs_output_is_shown_by_its_last_lines() {
        assert_eq!(last_lines("a\nb\nc\n", 2), "b\nc\n");
        assert_eq!(last_lines("a\nb\nc", 2), "b\nc");
        assert_eq!(last_lines("a\nb\n", 5), "a\nb\n");
        assert_eq!(last_lines("", 200), "");
        assert_eq!(last_lines("a\nb", 0), "");
    }

    #[test]
    fn the_about_boxs_fields_and_what_this_edition_locks() {
        assert_eq!(manual(Some("https://arena.example/")), json!("https://arena.example/help/code-arena"));
        assert_eq!(manual(None), Value::Null);
        assert!(LICENSE_TEXT.starts_with("MIT License"), "the licence's own text");
        let standalone = locked(ca_settings::Edition::Standalone);
        assert!(standalone["/web"].as_str().is_some_and(|why| why.contains("managed edition")), "{standalone}");
        assert!(standalone["arena.syncChats"].as_str().is_some_and(|why| why.contains("Farzan Arena")));
        assert_eq!(locked(ca_settings::Edition::Managed), json!({}));
    }
}
