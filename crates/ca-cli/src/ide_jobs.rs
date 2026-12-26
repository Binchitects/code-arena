//! Every job the IDE follows, in one list: the agent's commands, the tasks and runs of the folder, the debug
//! sessions, the sub-agents, the schedules' runs, the Arena agents' runs it started and the loops, each as a
//! `ca_core::job::Job`. Each kind keeps its own store; this area only reads them (it keeps no list of its own), and
//! a stop goes to each store's own.
//!
//! The stores that end with the IDE and are not on disk already keep each job's record in the data folder's
//! `jobs/` as it begins and as it ends (the sub-agents, from `ide_agents`; the Arena runs, here): one file per job,
//! with the process that ran it. A record still running whose process has ended reads interrupted, and is written so
//! when a driver starts. The schedules' runs have records of their own (`schedules.rs`).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.
//!
//! Messages, all answered while a turn runs too:
//! - `jobs` [T]: answered by `jobs{items}`, every job (newest first) as `{id, kind, title, scope: {mode, folder,
//!   edits}, state, owner, started_ms, ended_ms, result, question,
//!   elsewhere?}` (`elsewhere`: another Code Arena that is open runs it). `kind` is shell | task | debug | sub-agent |
//!   schedule | arena | loop; `state` running | waiting | completed | failed | interrupted | stopped.
//! - `job_stop{id}` [T]: the job stopped by its own store; answered by `job_stop{id, text | error}`, then `jobs`.
//!   Arena has no way to stop a run (it goes on there); a schedule's run is stopped whichever process runs it, as
//!   the Automation view's Stop does (`schedule_stop`).
//! - `job_answer{id, ask, answer: yes | no}` [T]: the question a job at work waits on answered (a background task's
//!   or a loop's run's: nobody watches them, so a call that would ask waits on the job's row, and the job reads
//!   `waiting` with its `question` (Laya's reading of a command on its second line), the call's `arguments` as the
//!   turn's question shows them, of an edit its first lines as `change` (`line 12`, `-old`, `+new`), and that
//!   question's number, `ask`, which the answer names: a late or repeated answer never settles the question after it). Yes lets that one call run; no ends the job there, as failed,
//!   with the reason (no later call of it runs). There is no "always": an answer here never widens the mode.
//!   Answered by `job_answer{id, text | error}`, then `jobs`, which is also sent as a job begins and ends waiting,
//!   as a task ends and as a loop's run is counted, listed as the driver has the session then. Of the lists sent,
//!   none read before the last one sent comes after it.
//!   A schedule's run that ended waiting for a decision (it could not ask) reads `waiting` with `ask` 1 once its
//!   record names the calls it waits on whole: yes takes it up in a new run of the schedule, as its session, in the
//!   mode and the folder it ran in, with the first of those calls allowed once (`-p --resume --allow-once`), and the
//!   run answered reads completed ("allowed once"); no reads it failed, not allowed. The reply comes as the new run
//!   begins, a `notice` as it ends. An Arena run's question is answered in Arena (its run's `link`).
//! - `job_open{id}` [T]: where the job is shown, answered by `job_open{id, kind, …}` with one of `job` (the
//!   agent's command: `job_output{id}`), `terminal`, `debug_session`, `agent_task` (`agent_task{id}`), `log` (a
//!   schedule run's output), `arena_run` (`arena_agent_run_get{run}`) or `loop`; or `job_open{id, error}`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ca_agent::{Answer, Approver, Question};
use ca_core::job::{Job, Kind, State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::ide_phone::question::{From, Whole};
use crate::schedules::{self, Outcome, Proc};

/// This area in the driver.
pub struct Here;

/// Whether this driver has written its records of those before it (once for its life).
#[derive(Default)]
struct Swept(AtomicBool);

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("jobs", Rule::Turn), ("job_stop", Rule::Turn), ("job_answer", Rule::Turn), ("job_open", Rule::Turn)];

    fn start(sh: &Shared) {
        if sh.kept.of::<Swept>().0.swap(true, Ordering::SeqCst) {
            return;
        }
        let dir = sh.paths.jobs_dir();
        tokio::task::spawn_blocking(move || sweep(&dir));
        crate::backup::timed::watch(&sh.paths, &sh.notices);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, m) = (sh.clone(), m.clone());
        let id = m["id"].as_str().unwrap_or("").to_string();
        match kind(&m) {
            "jobs" => {
                tokio::task::spawn_blocking(move || tell(&sh));
            }
            "job_stop" => {
                tokio::task::spawn_blocking(move || {
                    let reply = match stop(&sh, &id) {
                        Ok(text) => json!({"type": "job_stop", "id": id, "text": text}),
                        Err(e) => json!({"type": "job_stop", "id": id, "error": e}),
                    };
                    send(&sh.out, reply);
                    tell(&sh);
                });
            }
            "job_answer" if matches!(Job::own_id(&id), Some((Kind::Schedule, _))) => {
                // A schedule's run ended waiting: a yes takes it up in a run of its own, which goes on till it ends.
                let ok = m["ask"].as_u64() == Some(SCHEDULE_ASK);
                let said = m["answer"].as_str().unwrap_or("").to_string();
                tokio::task::spawn_blocking(move || {
                    let own = id.split_once(':').map_or("", |(_, own)| own);
                    let (name, run) = own.split_once('/').unwrap_or((own, ""));
                    let answered = |r: Result<String, String>| {
                        send(
                            &sh.out,
                            match r {
                                Ok(text) => json!({"type": "job_answer", "id": id, "text": text}),
                                Err(e) => json!({"type": "job_answer", "id": id, "error": e}),
                            },
                        );
                        changed(&sh);
                    };
                    if !ok {
                        return answered(Err("Say which question: its ask, as the job's row has it.".into()));
                    }
                    crate::ide_automation::answer_run(&sh, name, run, &said, answered);
                    changed(&sh);
                });
            }
            "job_answer" => {
                let reply = match answer(&sh, &id, m["ask"].as_u64(), m["answer"].as_str().unwrap_or("")) {
                    Ok(text) => json!({"type": "job_answer", "id": id, "text": text}),
                    Err(e) => json!({"type": "job_answer", "id": id, "error": e}),
                };
                // For those who know the question by its number alone (a phone that was told it).
                if reply["error"].is_null() {
                    let (ask, said) = (&m["ask"], &m["answer"]);
                    send(&sh.out, json!({"type": "answered", "id": ask, "job": id, "answer": said}));
                }
                // The list follows from the job, as its waiting ends.
                send(&sh.out, reply);
            }
            "job_open" => {
                tokio::task::spawn_blocking(move || send(&sh.out, open(&sh, &id)));
            }
            _ => return false,
        }
        true
    }
}

/// Now, in milliseconds since 1970.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The `jobs` reply.
fn message(sh: &Shared) -> Value {
    json!({"type": "jobs", "items": list(sh)})
}

/// The `jobs` lists in the order they were asked for: each is read on a thread of its own, so one read earlier may
/// be ready later, and it is then not sent, as a list read after it was.
#[derive(Default)]
struct Lists {
    next: std::sync::atomic::AtomicU64,
    sent: std::sync::Mutex<u64>,
}

impl Lists {
    /// The number of a list about to be read.
    fn take(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// List `n`, read: sent unless one read after it was sent already.
    fn send(&self, n: u64, out: &tokio::sync::broadcast::Sender<String>, v: Value) {
        let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
        if n > *sent {
            *sent = n;
            send(out, v);
        }
    }
}

/// The list read now and sent to the faces, unless one read after it was sent first.
fn tell(sh: &Shared) {
    let lists = sh.kept.of::<Lists>();
    let n = lists.take();
    let v = message(sh);
    lists.send(n, &sh.out, v);
}

/// Every job, newest first: each store's own, read as it is now, and waiting while a question of its waits.
pub fn list(sh: &Shared) -> Vec<Job> {
    let mut all = shell_jobs(sh);
    all.extend(crate::ide_tasks::jobs(sh));
    all.extend(crate::ide_dap::jobs(sh));
    all.extend(crate::ide_agents::jobs(sh));
    all.extend(crate::ide_goal::loop_jobs(sh));
    all.extend(schedule_jobs(&sh.paths.config));
    let asks = sh.kept.of::<crate::ide::Asks>();
    for j in all.iter_mut().filter(|j| !j.state.ended()) {
        if let Some((ask, q)) = asks.question(&j.id) {
            (j.state, j.question, j.ask, j.arguments) =
                (State::Waiting, Some(q.question), Some(ask), Some(q.arguments));
            j.change = q.change;
        }
    }
    merged(all, recorded(&sh.paths.jobs_dir()))
}

/// The faces told every job again, as the driver has them now: asked of the driver as a face asks, since the
/// `Shared` a job was given is the session's as it was then (its mode, its session, its folder).
pub fn changed(sh: &Shared) {
    sh.post(json!({"type": "jobs"}));
}

/// `job_answer`: job `id`'s question `ask` answered yes or no. What was done, or why not.
fn answer(sh: &Shared, id: &str, ask: Option<u64>, said: &str) -> Result<String, String> {
    let a = match said {
        "yes" => Answer::Yes,
        "no" => Answer::No,
        _ => return Err("Answer yes or no.".into()),
    };
    let asks = sh.kept.of::<crate::ide::Asks>();
    let Some(ask) = ask else { return Err("Say which question: its ask, as the job's row has it.".into()) };
    let question = asks.settle_job(id, ask, a).ok_or_else(|| {
        match asks.question(id) {
            Some(_) => "That question was answered: the job waits on another now.",
            None => "That job waits for no answer.",
        }
        .to_string()
    })?;
    Ok(match a {
        Answer::Yes => format!("Allowed once: {question}"),
        _ => format!("Not allowed: {question}. Its run ends there, as failed."),
    })
}

/// What a job's waiting is told to: its question as it begins to wait, `None` as it ends.
pub type Told = Box<dyn Fn(Option<&str>) + Send + Sync>;

/// Who a job that nobody watches asks (a background task of the person's, a loop's run): its question waits on
/// the job's row until `job_answer` settles it, and the job reads waiting meanwhile. Yes lets that one call run
/// (never "always": the mode is not widened); no ends the job, as failed, with the reason that `denied` gives.
struct JobAsker {
    job: String,
    sh: Shared,
    told: Told,
    denied: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<String>>>,
}

/// The asker of job `job` (its id, `loop:2`), and where the reason comes when the person says no: the job then
/// ends with it.
pub fn asker(sh: &Shared, job: String, told: Told) -> crate::loops::Asker {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let a = JobAsker { job, sh: sh.clone(), told, denied: std::sync::Mutex::new(Some(tx)) };
    (Arc::new(a), rx)
}

/// Who the runs of the session's loops ask: each run's question waits on its loop's row (`loop:N`), and the row is
/// told again as each run is counted.
pub fn loop_asking(sh: &Shared) -> crate::loops::Asking {
    let (sh, ran) = (sh.clone(), sh.clone());
    crate::loops::Asking {
        ask: Arc::new(move |id| asker(&sh, format!("{}:{id}", Kind::Loop.name()), Box::new(|_| {}))),
        ran: Arc::new(move |_| changed(&ran)),
    }
}

/// A job's question while it waits: let go however its waiting ends (answered, or the job stopped meanwhile).
struct Waiting<'a> {
    asker: &'a JobAsker,
    id: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.asker.sh.kept.of::<crate::ide::Asks>().forget(self.id);
        (self.asker.told)(None);
        changed(&self.asker.sh);
    }
}

/// The most lines of an edit's change a job's row shows: its list is sent again with every change of a job.
const SHOWN_CHANGE: usize = 12;

/// A job's question as its row shows it: whole, since what is allowed is the call itself, not its first line; and
/// Laya's reading on a line of its own, when there is one, as it may be why the call asks.
fn shown_question(q: &Question<'_>) -> String {
    let laya = q.risk.map(|r| format!("\n{}", r.line())).unwrap_or_default();
    format!("{} {}{laya}", q.title, q.subject)
}

#[async_trait::async_trait]
impl Approver for JobAsker {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        // What it was asked with goes beside it, as the turn's card shows it (an edit's content).
        let question = format!("{} {}", q.title, q.subject);
        let asked = crate::ide::JobQuestion {
            job: self.job.clone(),
            question: shown_question(q),
            arguments: crate::ide::shown_arguments(q.arguments),
            change: crate::chat::asked_change(q, SHOWN_CHANGE),
        };
        let phones = self.sh.kept.of::<crate::ide_phone::Phones>();
        let whole = Whole::of(q, From::Job(self.job.clone()), phones.on());
        let (id, rx) = self.sh.kept.of::<crate::ide::Asks>().put(Some(asked), whole);
        let waiting = Waiting { asker: self, id };
        let told = crate::ide_notify::job_waits(&self.sh);
        (self.told)(Some(&question));
        changed(&self.sh);
        let said = rx.await.unwrap_or(Answer::No);
        drop((waiting, told));
        if said == Answer::Yes {
            return Some(Answer::Yes);
        }
        if let Some(tx) = self.denied.lock().ok().and_then(|mut d| d.take()) {
            let _ = tx.send(format!("You did not allow it: {question}"));
        }
        // Its run ends here, at the question: no later call of the same message runs (an edit the mode allows
        // would, before the run saw the no). The one who asked drops the run from where it waits.
        std::future::pending::<()>().await;
        Some(Answer::No)
    }
}

/// What the stores hold, and the records of those they no longer hold (an IDE before this one ran them), newest
/// first.
fn merged(mut all: Vec<Job>, records: Vec<Job>) -> Vec<Job> {
    for r in records {
        if !all.iter().any(|j| j.id == r.id) {
            all.push(r);
        }
    }
    all.sort_by_key(|j| std::cmp::Reverse(j.started_ms));
    all
}

/// The agent's commands of the session (`shell:N`).
fn shell_jobs(sh: &Shared) -> Vec<Job> {
    let Some(jobs) = &sh.jobs else { return vec![] };
    jobs.list()
        .into_iter()
        .map(|i| {
            let (state, result) = match i.exit {
                _ if i.running => (State::Running, i.background.then(|| "in the background".to_string())),
                _ if i.stopped => (State::Stopped, None),
                Some(0) => (State::Completed, None),
                Some(c) => (State::Failed, Some(format!("exit code {c}"))),
                None => (State::Failed, Some("ended without an exit code".to_string())),
            };
            let mut j = Job::new(Kind::Shell, &i.id.to_string(), i.command.clone(), state);
            let mode = mode_of(&i.owner, &sh.mode_now(), |name| crate::ide_agents::mode_of_apart(sh, name));
            j.scope = ca_core::job::Scope { mode, folder: sh.folder.clone(), edits: true };
            j.owner = Some(sh.session.clone());
            (j.started_ms, j.ended_ms, j.result) = (Some(i.started_ms), i.ended_ms, result);
            j
        })
        .collect()
}

/// The mode a command runs in, by whose it is: the person's task's own (`apart` gives it by the task's name), else
/// the session's.
fn mode_of(owner: &ca_tools::Owner, session: &str, apart: impl FnOnce(&str) -> Option<String>) -> String {
    match owner {
        ca_tools::Owner::Apart(name) => apart(name),
        _ => None,
    }
    .unwrap_or_else(|| session.to_string())
}

/// The schedules' kept runs (`schedule:NAME/RUN`): a run marked running whose processes have all ended was
/// interrupted.
fn schedule_jobs(config: &Path) -> Vec<Job> {
    let Ok(all) = schedules::load(config) else { return vec![] };
    let now = schedules::now();
    let mut jobs = Vec::new();
    for s in &all {
        for r in schedules::runs(config, &s.name) {
            jobs.push(schedule_job(s, &r, now));
        }
    }
    jobs
}

fn schedule_job(s: &schedules::Schedule, r: &schedules::Run, now: i64) -> Job {
    let (state, result) = match r.outcome {
        Outcome::Running if r.live(now) => (State::Running, None),
        Outcome::Running | Outcome::Interrupted => (State::Interrupted, None),
        Outcome::Ok => (State::Completed, None),
        Outcome::Failed { .. } => (State::Failed, Some(r.words(now))),
        Outcome::Stopped => (State::Stopped, None),
        Outcome::Waiting => (State::Waiting, Some(r.words(now))),
        // Its question answered: yes took it up in a run of its own, no ended it.
        Outcome::Allowed => (State::Completed, Some(r.words(now))),
        Outcome::Denied => (State::Failed, Some(format!("You did not allow it: {}", first_call(r)))),
    };
    let mut j = Job::new(Kind::Schedule, &format!("{}/{}", s.name, r.id), s.name.clone(), state);
    // As the schedule was when the run began: it may have been changed since.
    let mode = r.mode.clone().unwrap_or_else(|| s.mode.clone());
    let folder = r.folder.as_ref().unwrap_or(&s.folder).display().to_string();
    j.scope = ca_core::job::Scope { edits: mode != "plan", mode, folder };
    j.owner = r.session.clone();
    j.started_ms = u64::try_from(r.started).ok().map(|t| t * 1000);
    j.ended_ms = r.ended.and_then(|t| u64::try_from(t).ok()).map(|t| t * 1000);
    j.result = result;
    if r.outcome == Outcome::Waiting {
        // It can be answered here once it names the calls it waits on whole: Allow once lets the first run, so the
        // row shows that one whole (a command's every line), as a turn's question does.
        j.question = match r.calls.split_first() {
            Some((call, rest)) => Some(waits_on(call, rest)),
            None => r.question.clone(),
        };
        j.ask = (!r.calls.is_empty()).then_some(SCHEDULE_ASK);
    }
    j
}

/// What a schedule's run waits on, as its row asks it: the call Allow once lets run, whole, and those after it.
fn waits_on(call: &str, rest: &[String]) -> String {
    let mut q = format!("It could not ask, so this waits for a decision: {call}");
    if !rest.is_empty() {
        let after: Vec<String> = rest.iter().map(|c| schedules::shown_call(c)).collect();
        let wait = if rest.len() == 1 { "waits" } else { "wait" };
        q.push_str(&format!("\n{} more {wait} after it: {}", rest.len(), after.join("; ")));
    }
    q
}

/// The number of the question a schedule's run waits on: a run waits once (a yes takes it up in a run of its own).
const SCHEDULE_ASK: u64 = 1;

/// The first call a schedule's run waits on, as a line shows it.
fn first_call(r: &schedules::Run) -> String {
    r.calls.first().map(|c| schedules::shown_call(c)).unwrap_or_default()
}

/// `job_stop`: the job stopped by its own store. What it said, or why it was not.
fn stop(sh: &Shared, id: &str) -> Result<String, String> {
    let Some(job) = list(sh).into_iter().find(|j| j.id == id) else {
        return Err("There is no such job.".into());
    };
    if let Some(why) = unstoppable(&job) {
        return Err(why);
    }
    let Some((kind, own)) = Job::own_id(id) else { return Err("There is no such job.".into()) };
    match kind {
        Kind::Shell => {
            let n = own.parse::<u32>().map_err(|_| "There is no such job.".to_string())?;
            match sh.jobs.as_ref().is_some_and(|j| j.stop(n)) {
                true => Ok(format!("Stopped {}.", job.title)),
                false => Err("That job has ended already.".into()),
            }
        }
        Kind::Task => {
            crate::ide_tasks::stop(sh, own);
            Ok(format!("Stopped the task {own}."))
        }
        Kind::Debug => match own.split_once(':') {
            Some(("run", name)) => {
                crate::ide_dap::run::stop(sh, &json!({"terminal": crate::ide_dap::run::terminal_of(sh, name)}));
                Ok(format!("Stopped {name}."))
            }
            Some(("session", s)) if sh.kept.of::<crate::ide_dap::session::Sessions>().stop(s) => {
                Ok(format!("Stopped the debug session {}.", job.title))
            }
            _ => Err("That job has ended already.".into()),
        },
        Kind::SubAgent => crate::ide_agents::stop_job(sh, own),
        Kind::Loop => {
            // The loops are the session's: stopped between turns, as the Loops form stops one.
            let n = own.parse::<u32>().map_err(|_| "There is no such job.".to_string())?;
            sh.post(json!({"type": "loop_stop", "id": n}));
            Ok(format!("Stopping loop {n}."))
        }
        Kind::Schedule => {
            let (name, run) = own.split_once('/').ok_or_else(|| "There is no such job.".to_string())?;
            crate::ide_automation::stop_one(&sh.paths.config, name, Some(run)).map(|said| format!("{said}."))
        }
        Kind::Arena => Err("Arena has no way to stop a run from here: it goes on in Arena.".into()),
    }
}

/// Why the job is not stopped, when it is not: it has ended, or it is a schedule's run that ended waiting for a
/// decision (its record says so until the person answers it; nothing of it runs).
fn unstoppable(job: &Job) -> Option<String> {
    if job.state.ended() {
        return Some("That job has ended already.".into());
    }
    (job.kind == Kind::Schedule && job.state == State::Waiting)
        .then(|| format!("{}'s run waits for a decision: nothing of it runs to be stopped.", job.title))
}

/// `job_open`: where the job is shown.
fn open(sh: &Shared, id: &str) -> Value {
    let no = |e: &str| json!({"type": "job_open", "id": id, "error": e});
    let Some((kind, own)) = Job::own_id(id) else { return no("There is no such job.") };
    let mut v = json!({"type": "job_open", "id": id, "kind": kind});
    let (key, at) = match kind {
        Kind::Shell => ("job", own.parse::<u64>().map(Value::from).unwrap_or_default()),
        Kind::Task => ("terminal", json!(crate::ide_tasks::terminal_of(sh, own))),
        Kind::Debug => match own.split_once(':') {
            Some(("run", name)) => ("terminal", json!(crate::ide_dap::run::terminal_of(sh, name))),
            Some(("session", s)) => ("debug_session", json!(s)),
            _ => return no("There is no such job."),
        },
        Kind::SubAgent => ("agent_task", json!(own.split_once('/').map_or(own, |(_, call)| call))),
        Kind::Schedule => {
            let (name, run) = own.split_once('/').unwrap_or((own, ""));
            let found = schedules::runs(&sh.paths.config, name).into_iter().find(|r| r.id == run);
            ("log", json!(found.map(|r| r.log.display().to_string())))
        }
        Kind::Arena => ("arena_run", json!(own)),
        Kind::Loop => ("loop", own.parse::<u64>().map(Value::from).unwrap_or_default()),
    };
    if at.is_null() {
        return no("There is nothing of that job's to show now.");
    }
    v[key] = at;
    v
}

// Records

/// The most records kept: the oldest that ended go first.
const MOST_RECORDS: usize = 200;

/// A job's record: the job as it was last told, and the process that ran it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    job: Job,
    runner: Proc,
}

/// The file a job's record is kept in: its id, as hex (ids hold `/` and `:`).
fn file_of(dir: &Path, id: &str) -> PathBuf {
    let hex: String = id.bytes().map(|b| format!("{b:02x}")).collect();
    dir.join(format!("{hex}.json"))
}

/// A job's record written, as run by this process (through a temporary file, then renamed over it).
pub fn keep(dir: &Path, job: &Job) {
    write(dir, &Record { job: job.clone(), runner: Proc::of(std::process::id()) });
}

fn write(dir: &Path, r: &Record) {
    let f = file_of(dir, &r.job.id);
    let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
    let Ok(text) = serde_json::to_string(r) else { return };
    let _ = std::fs::create_dir_all(dir);
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &f).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn records(dir: &Path) -> Vec<Record> {
    let Ok(d) = std::fs::read_dir(dir) else { return vec![] };
    d.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect()
}

/// What a job that its runner left at work says: the IDE ended first.
fn interrupted(job: &mut Job) {
    job.state = State::Interrupted;
    job.question = None;
    job.result = Some(match job.kind {
        Kind::Arena => "The IDE that followed it closed: it may go on in Arena.".into(),
        _ => "The IDE that ran it closed before it ended.".into(),
    });
}

/// The records, as they read now: one at work whose runner has ended was interrupted.
fn recorded(dir: &Path) -> Vec<Job> {
    records(dir)
        .into_iter()
        .map(|mut r| {
            if !r.job.state.ended() && r.runner.alive() == Some(false) {
                interrupted(&mut r.job);
            }
            r.job.elsewhere = !r.job.state.ended() && r.runner != Proc::of(std::process::id());
            r.job
        })
        .collect()
}

/// When a driver starts: the records at work whose runner has ended, or cannot be told to run, written interrupted, and
/// the oldest past the most let go.
fn sweep(dir: &Path) {
    let mut all = records(dir);
    let now = now_ms();
    for r in all.iter_mut() {
        if !r.job.state.ended() && r.runner.alive() != Some(true) {
            interrupted(&mut r.job);
            r.job.ended_ms = Some(now);
            write(dir, r);
        }
    }
    all.sort_by_key(|r| std::cmp::Reverse(r.job.ended_ms.or(r.job.started_ms)));
    for r in all.iter().filter(|r| r.job.state.ended()).skip(MOST_RECORDS) {
        let _ = std::fs::remove_file(file_of(dir, &r.job.id));
    }
}

/// An Arena agent's run started from the IDE: its record, at work.
pub fn arena_started(dir: &Path, owner: &str, agent: &str, run: &str, text: &str) {
    let title = if text.trim().is_empty() { agent.to_string() } else { format!("{agent}: {}", text.trim()) };
    let mut j = Job::new(Kind::Arena, run, title.chars().take(120).collect::<String>(), State::Running);
    j.owner = Some(owner.to_string());
    j.started_ms = Some(now_ms());
    keep(dir, &j);
}

/// An Arena run as it was read: its record, when the IDE started it, brought up to date (`status`: Arena's
/// running | waiting | done | failed | stopped). Whether it changed.
pub fn arena_seen(dir: &Path, run: &str, status: &str, said: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(file_of(dir, &format!("arena:{run}"))) else { return false };
    let Ok(mut r) = serde_json::from_str::<Record>(&text) else { return false };
    let state = match status {
        "done" => State::Completed,
        "failed" => State::Failed,
        "stopped" => State::Stopped,
        "waiting" => State::Waiting,
        _ => State::Running,
    };
    if r.job.state == state {
        return false;
    }
    r.job.state = state;
    r.job.question = (state == State::Waiting).then(|| said.to_string());
    r.job.result = (state != State::Waiting).then(|| said.to_string());
    // Seen at work again after an IDE before this one left it interrupted: it has not ended.
    r.job.ended_ms = state.ended().then(now_ms);
    r.runner = Proc::of(std::process::id());
    write(dir, &r);
    true
}

/// An Arena run the IDE started that it no longer follows (Arena cannot be asked how it goes): its record, while at
/// work, is interrupted, with why. Whether it changed.
pub fn arena_let_go(dir: &Path, run: &str, why: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(file_of(dir, &format!("arena:{run}"))) else { return false };
    let Ok(mut r) = serde_json::from_str::<Record>(&text) else { return false };
    if r.job.state.ended() {
        return false;
    }
    r.job.state = State::Interrupted;
    r.job.question = None;
    r.job.result = Some(why.to_string());
    r.job.ended_ms = Some(now_ms());
    write(dir, &r);
    true
}

/// How long after it began an Arena run whose record an IDE before this one left (at work, or interrupted as that
/// IDE closed) is followed again when a driver starts: one older is left as it reads.
const FOLLOW_AGAIN_MS: u64 = 24 * 3600 * 1000;

/// The Arena runs an IDE started whose end it has not seen, begun within FOLLOW_AGAIN_MS: to be followed again. Those
/// an IDE that runs still follows (another window) are its own.
pub fn arena_unended(dir: &Path) -> Vec<String> {
    let now = now_ms();
    records(dir)
        .into_iter()
        .filter(|r| {
            r.job.kind == Kind::Arena && matches!(r.job.state, State::Running | State::Waiting | State::Interrupted)
        })
        .filter(|r| r.runner.alive() != Some(true))
        .filter(|r| r.job.started_ms.is_some_and(|b| now.saturating_sub(b) < FOLLOW_AGAIN_MS))
        .filter_map(|r| Job::own_id(&r.job.id).map(|(_, own)| own.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jobs_list_read_before_the_last_one_sent_is_not_sent_after_it() {
        let (out, mut rx) = tokio::sync::broadcast::channel(8);
        let lists = Lists::default();
        let (first, second) = (lists.take(), lists.take());
        lists.send(second, &out, json!({"n": 2}));
        lists.send(first, &out, json!({"n": 1}));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(r#"{"n":2}"#));
        assert!(rx.try_recv().is_err(), "the older list is not sent after the newer");
        let third = lists.take();
        lists.send(third, &out, json!({"n": 3}));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(r#"{"n":3}"#));
    }

    #[test]
    fn a_jobs_question_says_laya_s_reading_on_a_line_of_its_own() {
        let args = json!({"command": "rm -rf build"});
        let mut q = Question::new("run_shell", "rm -rf build", "Run this command?", &args);
        assert_eq!(shown_question(&q), "Run this command? rm -rf build");
        q.risk = Some(ca_agent::Risk { destructive: 0.9, outside: 0.0, network: 0.1 });
        assert_eq!(
            shown_question(&q),
            "Run this command? rm -rf build\nLaya: destructive 90%, outside the workspace 0%, network 10%"
        );
    }

    fn job(kind: Kind, own: &str, state: State, started: u64) -> Job {
        let mut j = Job::new(kind, own, own, state);
        j.started_ms = Some(started);
        j
    }

    /// A process that has ended: a child waited for (which closes its input, and so ends it).
    fn gone() -> Proc {
        let mut c = schedules::waiting_child();
        let p = Proc::of(c.id());
        assert!(p.start.is_some(), "{p:?}");
        c.wait().expect("ends");
        p
    }

    #[test]
    fn a_record_left_at_work_by_an_ide_that_ended_is_interrupted_and_one_of_a_running_ide_is_not() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("jobs");
        let gone = gone();
        let mine = Proc::of(std::process::id());
        let at_work = |own: &str, runner: &Proc| Record {
            job: job(Kind::SubAgent, own, State::Running, 1),
            runner: runner.clone(),
        };
        write(&dir, &at_work("s/left", &gone));
        write(&dir, &at_work("s/alive", &mine));
        write(&dir, &Record { job: job(Kind::SubAgent, "s/done", State::Completed, 2), runner: gone.clone() });
        write(&dir, &Record { job: job(Kind::Arena, "r1", State::Waiting, 3), runner: gone });
        let state = |all: &[Job], id: &str| all.iter().find(|j| j.id == id).map(|j| j.state);
        // Read before any driver swept: told apart already.
        let read = recorded(&dir);
        assert_eq!(state(&read, "sub-agent:s/left"), Some(State::Interrupted));
        assert_eq!(state(&read, "sub-agent:s/alive"), Some(State::Running));
        assert_eq!(state(&read, "sub-agent:s/done"), Some(State::Completed));
        // A driver starts: what was left is written interrupted, with when it was found so.
        sweep(&dir);
        let after: Vec<Record> = records(&dir);
        let left = after.iter().find(|r| r.job.id == "sub-agent:s/left").expect("kept");
        assert_eq!(left.job.state, State::Interrupted);
        assert!(left.job.ended_ms.is_some());
        let arena = after.iter().find(|r| r.job.id == "arena:r1").expect("kept");
        assert_eq!((arena.job.state, arena.job.question.as_deref()), (State::Interrupted, None));
        assert!(arena.job.result.as_deref().is_some_and(|r| r.contains("go on in Arena")), "{:?}", arena.job.result);
        assert_eq!(after.iter().find(|r| r.job.id == "sub-agent:s/alive").map(|r| r.job.state), Some(State::Running));
    }

    #[test]
    fn an_arena_run_the_ide_started_is_kept_as_arena_tells_it_and_across_an_ide_that_ended() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path();
        let read = |dir: &Path| recorded(dir).into_iter().find(|j| j.id == "arena:r7").expect("kept");
        arena_seen(dir, "r0", "done", "not the IDE's");
        assert!(records(dir).is_empty(), "a run the IDE did not start has no record");
        arena_started(dir, "s1", "Triage", "r7", " the new issues ");
        let j = read(dir);
        assert_eq!(
            (j.title.as_str(), j.state, j.owner.as_deref()),
            ("Triage: the new issues", State::Running, Some("s1"))
        );
        arena_seen(dir, "r7", "waiting", "Triage waits for its owner's approval in Arena.");
        let j = read(dir);
        assert_eq!(
            (j.state, j.question.as_deref()),
            (State::Waiting, Some("Triage waits for its owner's approval in Arena."))
        );
        // The IDE that followed it ended: left interrupted, then seen at work again by the next one.
        let mut r = records(dir).pop().expect("one");
        r.runner = gone();
        write(dir, &r);
        sweep(dir);
        assert_eq!(read(dir).state, State::Interrupted);
        arena_seen(dir, "r7", "running", "Triage is still running in Arena (run r7).");
        let j = read(dir);
        assert_eq!((j.state, j.ended_ms, j.question.as_deref()), (State::Running, None, None));
        arena_seen(dir, "r7", "done", "Triage is done: 3 issues labelled");
        let j = read(dir);
        assert_eq!((j.state, j.result.as_deref()), (State::Completed, Some("Triage is done: 3 issues labelled")));
        assert!(j.ended_ms.is_some());
    }

    #[test]
    fn arena_runs_are_followed_again_only_when_no_running_ide_follows_them_and_within_a_day() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path();
        let now = now_ms();
        let at_work = |own: &str, runner: Proc, started: u64| Record {
            job: job(Kind::Arena, own, State::Running, started),
            runner,
        };
        write(dir, &at_work("live", Proc::of(std::process::id()), now));
        write(dir, &at_work("left", gone(), now - 3600 * 1000));
        write(dir, &at_work("old", gone(), now - FOLLOW_AGAIN_MS - 1000));
        write(dir, &Record { job: job(Kind::Arena, "done", State::Completed, now), runner: gone() });
        assert_eq!(arena_unended(dir), ["left"], "another window follows `live`");
    }

    #[test]
    fn an_arena_run_let_go_reads_interrupted_with_why_and_an_ended_one_is_left() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path();
        arena_started(dir, "s1", "Triage", "r7", "");
        arena_seen(dir, "r7", "waiting", "Triage waits for its owner's approval in Arena.");
        assert!(arena_let_go(dir, "r7", "Arena could not be asked: it may go on there."));
        let j = recorded(dir).pop().expect("kept");
        assert_eq!(
            (j.state, j.question.as_deref(), j.result.as_deref()),
            (State::Interrupted, None, Some("Arena could not be asked: it may go on there."))
        );
        assert!(j.ended_ms.is_some());
        arena_seen(dir, "r7", "done", "Triage is done");
        assert!(!arena_let_go(dir, "r7", "gone"), "it had ended");
        assert_eq!(recorded(dir).pop().map(|j| j.state), Some(State::Completed));
        assert!(!arena_let_go(dir, "r8", "gone"), "not the IDE's");
    }

    #[test]
    fn a_command_of_a_task_of_yours_is_in_the_tasks_mode_and_the_sessions_in_the_sessions() {
        use ca_tools::Owner;
        let task = |name: &str| (name == "task yours-1").then(|| "plan".to_string());
        assert_eq!(mode_of(&Owner::Apart("task yours-1".into()), "yolo", task), "plan");
        assert_eq!(mode_of(&Owner::Session(Some(3)), "yolo", task), "yolo");
        assert_eq!(mode_of(&Owner::Turn(3), "yolo", task), "yolo");
        // Work apart the book does not know (a loop's run): the session's.
        assert_eq!(mode_of(&Owner::Apart("loop 1".into()), "yolo", task), "yolo");
    }

    #[test]
    fn a_job_its_store_holds_is_listed_once_and_the_newest_first() {
        let held = vec![job(Kind::SubAgent, "s/a", State::Running, 5), job(Kind::Shell, "1", State::Completed, 9)];
        let records =
            vec![job(Kind::SubAgent, "s/a", State::Interrupted, 5), job(Kind::SubAgent, "s/b", State::Failed, 7)];
        let all = merged(held, records);
        let ids: Vec<(&str, State)> = all.iter().map(|j| (j.id.as_str(), j.state)).collect();
        assert_eq!(
            ids,
            [("shell:1", State::Completed), ("sub-agent:s/b", State::Failed), ("sub-agent:s/a", State::Running)]
        );
    }

    #[test]
    fn the_oldest_ended_records_are_let_go() {
        let d = tempfile::tempdir().expect("temp");
        let mine = Proc::of(std::process::id());
        for i in 0..MOST_RECORDS + 3 {
            let mut j = job(Kind::SubAgent, &format!("s/{i}"), State::Completed, i as u64);
            j.ended_ms = Some(i as u64);
            write(d.path(), &Record { job: j, runner: mine.clone() });
        }
        sweep(d.path());
        let left = records(d.path());
        assert_eq!(left.len(), MOST_RECORDS);
        assert!(!left.iter().any(|r| r.job.id == "sub-agent:s/0" || r.job.id == "sub-agent:s/2"));
    }

    #[test]
    fn a_schedules_run_is_a_job_with_its_outcome() {
        let s = schedules::Schedule {
            name: "nightly".into(),
            prompt: "p".into(),
            folder: PathBuf::from("/w"),
            every: 86400,
            at: None,
            cron: None,
            mode: "auto-edit".into(),
            model: None,
            added: 0,
            off: false,
            ext: Default::default(),
            last: None,
        };
        let run = |outcome| schedules::Run {
            id: "20261129-090000.000".into(),
            runner: Proc { pid: u32::MAX, start: Some(1) },
            pid: None,
            started: 100,
            ended: Some(160),
            outcome,
            session: Some("s9".into()),
            log: PathBuf::from("/l.log"),
            question: None,
            mode: None,
            folder: None,
            calls: vec![],
            taken_up: None,
            attempt: None,
            dry: false,
            stats: None,
            acted: vec![],
            tools: vec![],
            answer: None,
            cut: false,
        };
        let j = schedule_job(&s, &run(Outcome::Failed { code: Some(2) }), 200);
        assert_eq!((j.id.as_str(), j.state), ("schedule:nightly/20261129-090000.000", State::Failed));
        assert_eq!(j.result.as_deref(), Some("failed (exit code 2)"));
        assert_eq!((j.started_ms, j.ended_ms, j.owner.as_deref()), (Some(100_000), Some(160_000), Some("s9")));
        assert_eq!(j.scope, ca_core::job::Scope { mode: "auto-edit".into(), folder: "/w".into(), edits: true });
        let before =
            schedules::Run { mode: Some("plan".into()), folder: Some(PathBuf::from("/before")), ..run(Outcome::Ok) };
        assert_eq!(
            schedule_job(&s, &before, 200).scope,
            ca_core::job::Scope { mode: "plan".into(), folder: "/before".into(), edits: false },
            "a run's scope is the one it ran with, though its schedule was changed since"
        );
        assert_eq!(schedule_job(&s, &run(Outcome::Ok), 200).state, State::Completed);
        assert_eq!(schedule_job(&s, &run(Outcome::Stopped), 200).state, State::Stopped);
        let waiting = schedules::Run { question: Some("Allow write_file x.txt?".into()), ..run(Outcome::Waiting) };
        let j = schedule_job(&s, &waiting, 200);
        assert_eq!((j.state, j.result.as_deref()), (State::Waiting, Some("waiting for a decision")));
        assert_eq!(j.question.as_deref(), Some("Allow write_file x.txt?"), "what it waits to be told");
        assert_eq!(j.ask, None, "its record does not name its call whole: it is not answered here");
        // Named whole, it is answered here: Allow once lets the first of its calls run.
        let calls = vec!["run_shell echo ok\nrm -rf build".to_string(), "write_file x.txt".to_string()];
        let named = schedules::Run { calls: calls.clone(), ..waiting.clone() };
        let k = schedule_job(&s, &named, 200);
        assert_eq!(k.ask, Some(SCHEDULE_ASK));
        assert_eq!(
            k.question.as_deref(),
            Some(
                "It could not ask, so this waits for a decision: run_shell echo ok\nrm -rf build\n\
                 1 more waits after it: write_file x.txt"
            ),
            "what Allow once lets run, every line of it"
        );
        let allowed = schedules::Run { taken_up: Some("R2".into()), ..run(Outcome::Allowed) };
        let k = schedule_job(&s, &allowed, 200);
        assert_eq!(
            (k.state, k.result.as_deref(), k.ask),
            (State::Completed, Some("allowed once (run R2 goes on)"), None)
        );
        let denied = schedules::Run { calls, question: Some("Allow?".into()), ..run(Outcome::Denied) };
        let k = schedule_job(&s, &denied, 200);
        assert_eq!((k.state, k.result.as_deref()), (State::Failed, Some("You did not allow it: run_shell echo ok")));
        assert_eq!(k.question, None, "it waits no more");
        assert_eq!(
            unstoppable(&j).as_deref(),
            Some("nightly's run waits for a decision: nothing of it runs to be stopped."),
            "not stopped, and not said to be not running"
        );
        assert_eq!(
            unstoppable(&schedule_job(&s, &run(Outcome::Ok), 200)).as_deref(),
            Some("That job has ended already.")
        );
        assert_eq!(schedule_job(&s, &run(Outcome::Running), 200).state, State::Interrupted, "its runner is gone");
    }
}
