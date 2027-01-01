//! What a run that is kept going keeps on disk, and the run's own hand on it while it works.
//!
//! A folder of its own in the data folder, `kept-runs/ID/`:
//! - `run.json`: what was asked (`-p` and its options) and what the starts before this one came to. Written by the
//!   parent alone, before each start.
//! - `state.json`: where the start that runs now stands. Written by the run alone, each time something changes that a
//!   start after it must know: its session, what it used of its limits, that the call allowed once was used, how it
//!   ended. One written by an earlier start (its `start`) is not read.
//! - `run.lock`, held by the parent, and `child.lock`, held by the run itself. The system lets go of them when their
//!   process ends, however it ends: so a run that died is told from one that works without looking at process ids, on
//!   every system, and a run whose parent died is not started a second time beside itself.
//! - `stop`: the person asked for its end (`code-arena schedule stop ID`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use ca_agent::{Call, Decided, Events};
use ca_llm::Role;
use ca_llm::money::{Meter, Money, Spent};
use ca_session::Store;
use ca_tools::Output;
use serde::{Deserialize, Serialize};

use crate::run::{OutputFormat, RunArgs};
use crate::schedules::{Claim, claim_file};
use crate::session::{Prepared, Resume};

/// How often the time a run has worked is written down: what a machine that goes down leaves uncounted.
const BEAT: Duration = Duration::from_secs(5);

/// What was asked, whole: a start after a restart of the machine has no command line to read it from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asked {
    pub prompt: String,
    /// Absolute, as the folders after it: the system's timer starts it from elsewhere.
    pub folder: PathBuf,
    #[serde(default)]
    pub add_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub thinking: Option<String>,
    pub output: OutputFormat,
    pub resume: Resume,
    #[serde(default)]
    pub carry_plan: bool,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub allow_once: Option<String>,
    #[serde(default)]
    pub only_tools: Option<Vec<String>>,
    #[serde(default)]
    pub max_turns: Option<usize>,
    #[serde(default)]
    pub max_seconds: Option<u64>,
    #[serde(default)]
    pub notice: bool,
    #[serde(default)]
    pub max_cost: Option<Money>,
    #[serde(default)]
    pub benchmark: bool,
}

impl Asked {
    /// From the command line, its prompt read (`-p -`) and its folders made absolute.
    pub fn of(a: RunArgs) -> anyhow::Result<Asked> {
        let here = std::env::current_dir()?;
        let folder = a.cwd.map_or_else(|| here.clone(), |c| here.join(c));
        Ok(Asked {
            prompt: crate::run::read_prompt(&a.prompt)?,
            folder,
            add_dirs: a.add_dirs.into_iter().map(|d| here.join(d)).collect(),
            mode: a.mode,
            model: a.model,
            thinking: a.thinking,
            output: a.output,
            resume: a.resume,
            carry_plan: a.carry_plan,
            goal: a.goal,
            allow_once: a.allow_once,
            only_tools: a.only_tools,
            max_turns: a.max_turns,
            max_seconds: a.max_seconds,
            notice: a.notice,
            max_cost: a.max_cost,
            benchmark: crate::bench::on(),
        })
    }

    /// As the run is started: the first time as it was asked, afterwards as its own session, taken up again. The call
    /// allowed once goes with it only while it was not used: once is once over all starts.
    fn args(&self, carried: &Carried, kept: Arc<Kept>) -> RunArgs {
        let resume = match &carried.session {
            Some(id) => Resume::Id(id.clone()),
            None => self.resume.clone(),
        };
        RunArgs {
            prompt: self.prompt.clone(),
            cwd: Some(self.folder.clone()),
            add_dirs: self.add_dirs.clone(),
            mode: self.mode.clone(),
            model: self.model.clone(),
            thinking: self.thinking.clone(),
            output: self.output,
            carry_plan: self.carry_plan && carried.session.is_none(),
            resume,
            goal: self.goal.clone(),
            allow_once: self.allow_once.clone().filter(|_| !carried.once_used),
            only_tools: self.only_tools.clone(),
            max_turns: self.max_turns,
            max_seconds: self.max_seconds,
            notice: self.notice,
            max_cost: self.max_cost,
            headless: Default::default(),
            kept: Some(kept),
        }
    }
}

/// What goes over from one start to the next, counted over all of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Carried {
    pub session: Option<String>,
    /// What held the session open, as the session's store has it: this run's own hold is told from another's.
    pub holder: Option<String>,
    /// How many messages the session had when the run last stood between turns. The request after them is the run's.
    pub quiet_at: i64,
    /// The task was put to the model in this session.
    pub asked: bool,
    /// The run's goal was set in the session.
    pub goal_set: bool,
    /// The call allowed once ran.
    pub once_used: bool,
    pub steps: usize,
    pub tool_calls: usize,
    pub tokens: u64,
    /// How long it worked, the pauses between its starts with it.
    pub ran_ms: u64,
    pub spent: Spent,
    /// What of that the session's turns have kept with them.
    pub on_turns: Money,
    /// What of these its goal has counted already (its turns that ended).
    pub counted: Counted,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counted {
    pub steps: usize,
    pub tokens: u64,
    pub ran_ms: u64,
    pub money: Money,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub asked: Asked,
    /// How many times it was started.
    #[serde(default)]
    pub starts: u32,
    #[serde(default)]
    pub carried: Carried,
}

/// Where a start stands (`state.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub start: u32,
    pub carried: Carried,
    /// It has no session ready yet.
    pub preparing: bool,
    /// What its requests on their way are taken to cost: the provider may have them on its bill.
    pub on_way: Money,
    /// Its exit code, once it ended as a run ends. One that died has none.
    pub ended: Option<i32>,
    /// Its result as JSON, from the end of its work until it is said: its parent says it when it could not.
    pub result: Option<serde_json::Value>,
}

/// The folder of the runs that are kept going.
pub fn root(data: &Path) -> PathBuf {
    data.join("kept-runs")
}

fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Written beside it and renamed over it, readable by the person alone: a prompt is in it.
fn write_json<T: Serialize>(dir: &Path, name: &str, v: &T) -> anyhow::Result<()> {
    let file = dir.join(name);
    // On the disk, its folder too: after a power cut an empty or an older file here would be a run that begins its
    // task anew, that is forgotten, or that takes its own turns for somebody else's.
    ca_core::durable::write_private(&file, &serde_json::to_vec(v)?).with_context(|| format!("{}", file.display()))
}

impl Record {
    /// A new one, in a folder of its own.
    pub fn new(data: &Path, asked: Asked) -> anyhow::Result<(PathBuf, Record)> {
        let root = root(data);
        std::fs::create_dir_all(&root).with_context(|| format!("{}", root.display()))?;
        for n in 0..1000 {
            let id = format!("run-{}-{n}", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f"));
            let dir = root.join(&id);
            let mut make = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
            #[cfg(not(unix))]
            let _ = &mut make;
            match make.create(&dir) {
                Ok(()) => return Ok((dir, Record { id, asked, starts: 0, carried: Carried::default() })),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(anyhow::Error::from(e).context(format!("{}", dir.display()))),
            }
        }
        bail!("no name was free for the run in {}", root.display())
    }

    pub fn read(dir: &Path) -> Option<Record> {
        read_json(&dir.join("run.json"))
    }

    pub fn write(&self, dir: &Path) -> anyhow::Result<()> {
        write_json(dir, "run.json", self)
    }

    /// The result its newest start came to and did not get to say.
    pub fn unsaid(&self, dir: &Path) -> Option<serde_json::Value> {
        read_json::<State>(&dir.join("state.json")).filter(|s| s.start == self.starts)?.result
    }

    /// What its newest start left, taken in: its exit code when it ended as a run ends.
    pub fn take_in(&mut self, dir: &Path) -> Left {
        let Some(s) = read_json::<State>(&dir.join("state.json")).filter(|s| s.start == self.starts) else {
            return Left::default();
        };
        self.carried = s.carried;
        if !s.on_way.is_zero() {
            let on_way = Spent { money: s.on_way, approx: true, priced: 1, ..Spent::default() };
            self.carried.spent = std::mem::take(&mut self.carried.spent).and(on_way);
        }
        Left { ended: s.ended, preparing: s.preparing }
    }
}

/// What the newest start of a run left (nothing: it died before it wrote a word).
#[derive(Debug, Default, PartialEq)]
pub struct Left {
    pub ended: Option<i32>,
    pub preparing: bool,
}

pub fn run_lock(dir: &Path) -> anyhow::Result<Option<Claim>> {
    claim_file(&dir.join("run.lock"))
}

pub fn child_lock(dir: &Path) -> anyhow::Result<Option<Claim>> {
    claim_file(&dir.join("child.lock"))
}

pub fn stop_file(dir: &Path) -> PathBuf {
    dir.join("stop")
}

/// How many messages the session has: the place its next one gets.
fn next_seq(store: &Store, session: &str) -> i64 {
    store.summary(session).map_or(0, |s| s.messages)
}

/// Why the run may not go on in its session any more: the person took it up since the run died, or has it open. None:
/// the session is as the run left it.
pub fn taken_by_another(store: &Store, c: &Carried) -> Option<&'static str> {
    let session = c.session.as_deref()?;
    let Ok(held) = store.held(session) else { return Some("its session is not kept any more") };
    if let Some(h) = held.filter(|h| Some(h.as_str()) != c.holder.as_deref()) {
        // Where a process cannot be looked at, whoever holds it is taken to run.
        let runs = serde_json::from_str::<crate::schedules::Proc>(&h).ok().and_then(|p| p.alive()).unwrap_or(true);
        if runs {
            return Some("its session is open in another Code Arena");
        }
    }
    let Ok(page) = store.page(session, 2, None) else { return Some("its session cannot be read") };
    // The turns since the run last stood between two: its own at most, which nobody has called ended for it.
    let mut turns: Vec<(i64, i64)> = Vec::new();
    for m in page.messages.iter().filter(|m| m.seq >= c.quiet_at && m.message.role == Role::User) {
        if turns.last().is_none_or(|(turn, _)| *turn != m.turn) {
            turns.push((m.turn, m.seq));
        }
    }
    let cut = |seq: i64| crate::session::cut_off::ended_of(store, session, seq).as_deref() == Some("interrupted");
    let more = turns.len() > 1 || page.messages.last().map_or(0, |m| m.seq + 1) < c.quiet_at;
    // (A start of the run's that died as it got its session ready had marked the turn itself: its hold says so, and
    // `Kept::prepares` said the turn over before it.)
    (more || turns.first().is_some_and(|(_, seq)| cut(*seq)))
        .then_some("its session was taken up by somebody else since")
}

/// The run's own hand on its record, from its start to its end: it holds `child.lock`.
pub struct Kept {
    dir: PathBuf,
    _lock: Claim,
    began: Instant,
    /// What came before this start.
    before: Carried,
    asked_max_turns: Option<usize>,
    state: Mutex<State>,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept").field("dir", &self.dir).finish_non_exhaustive()
    }
}

impl Kept {
    /// The run of that folder begun in this process, with what it was asked. Refused while another process is at it.
    pub fn begin(dir: &Path) -> anyhow::Result<(Arc<Kept>, RunArgs)> {
        // Somebody who looks whether it is at work (`all`) holds it for a moment.
        let by = Instant::now() + Duration::from_secs(2);
        let lock = loop {
            match child_lock(dir)? {
                Some(l) => break l,
                None if Instant::now() < by => std::thread::sleep(Duration::from_millis(20)),
                None => bail!("this run is at work in another process"),
            }
        };
        let Some(record) = Record::read(dir) else { bail!("there is no run to keep going in {}", dir.display()) };
        let state =
            State { start: record.starts, carried: record.carried.clone(), preparing: true, ..State::default() };
        let kept = Arc::new(Kept {
            dir: dir.to_path_buf(),
            _lock: lock,
            began: Instant::now(),
            before: record.carried.clone(),
            asked_max_turns: record.asked.max_turns,
            state: Mutex::new(state),
        });
        kept.save(|_| ())?;
        let beats = Arc::downgrade(&kept);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(BEAT);
                let Some(k) = beats.upgrade() else { return };
                let _ = k.save(|_| ());
            }
        });
        let args = record.asked.args(&record.carried, kept.clone());
        crate::bench::set(record.asked.benchmark);
        Ok((kept, args))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes where it stands, on disk before this returns.
    fn save(&self, change: impl FnOnce(&mut State)) -> anyhow::Result<()> {
        let mut s = self.state();
        change(&mut s);
        s.carried.ran_ms = self.before.ran_ms + self.began.elapsed().as_millis() as u64;
        write_json(&self.dir, "state.json", &*s)
    }

    /// The same, where a write that failed (a full disk) must not end the work: what is lost is a count.
    fn note(&self, change: impl FnOnce(&mut State)) {
        if let Err(e) = self.save(change) {
            crate::log::line(&format!("the state of the run was not kept: {e:#}"));
        }
    }

    /// What the starts before this one came to.
    pub fn before(&self) -> &Carried {
        &self.before
    }

    /// The task was put to the model by an earlier start: this one goes on with it.
    pub fn goes_on(&self) -> bool {
        self.before.session.is_some() && self.state().carried.asked
    }

    /// Before the session is got ready: whether the run's request is in it already, while that can be told from what
    /// this process is about to write there. The hold of the start that died is let go of, so that it is not taken
    /// for a session at work.
    pub fn prepares(&self, store: &Store) {
        let Some(session) = self.before.session.clone() else { return };
        let asked = self.before.asked
            || store.page(&session, 1, None).is_ok_and(|p| {
                p.messages.iter().any(|m| m.seq >= self.before.quiet_at && m.message.role == Role::User)
            });
        if let Some(h) = &self.before.holder {
            let _ = store.let_go(&session, h);
        }
        let seq = next_seq(store, &session);
        // Said over before this process calls it interrupted: a start that dies here leaves nothing that looks like
        // somebody else's work.
        self.note(|s| (s.carried.asked, s.carried.quiet_at) = (asked, seq));
    }

    /// The session is ready: which it is, and that the run stands before its next turn.
    pub fn prepared(&self, p: &Prepared) -> anyhow::Result<()> {
        let seq = p.store.lock().map_or(0, |s| next_seq(&s, &p.session));
        let session = p.session.clone();
        self.save(|s| {
            s.preparing = false;
            s.carried.session = Some(session);
            s.carried.holder = Some(crate::session::holder());
            s.carried.quiet_at = seq;
        })
    }

    /// The goal's turn ended and was counted on it: the run stands between turns.
    pub fn between_turns(&self, p: &Prepared) {
        let seq = p.store.lock().map_or(0, |s| next_seq(&s, &p.session));
        let ran_ms = self.before.ran_ms + self.began.elapsed().as_millis() as u64;
        self.note(|s| {
            let c = &mut s.carried;
            c.asked |= seq > c.quiet_at;
            c.quiet_at = seq;
            c.counted = Counted { steps: c.steps, tokens: c.tokens, ran_ms, money: c.spent.money };
        });
    }

    /// The goal was set in the session.
    pub fn goal_is_set(&self) {
        self.note(|s| s.carried.goal_set = true);
    }

    /// The call allowed once is about to run. False when that could not be written down: it does not run then, since
    /// a start after this one would let it run again.
    pub fn once_runs(&self) -> bool {
        self.save(|s| s.carried.once_used = true).is_ok()
    }

    /// The run's money counted from here on, over what it had spent before, and kept as it is spent.
    pub fn meters(self: &Arc<Self>, meter: &Meter) {
        let spent = &self.before.spent;
        meter.spent_before(spent);
        // The turn that was cut off kept nothing of its cost: it goes with the turn that goes on with it, so that the
        // session's cost is the run's.
        let left = spent.money.less(self.before.on_turns);
        if !left.is_zero() {
            meter.of_this_turn(Spent { money: left, ..spent.clone() });
        }
        if meter.has_prices() {
            let kept = self.clone();
            meter.keep_with(Arc::new(move |spent, on_way| {
                kept.note(|s| (s.carried.spent, s.on_way) = (spent.clone(), on_way));
            }));
        }
    }

    /// The turn's cost is in the session, with all that was spent before it.
    pub fn turn_is_kept(&self, meter: &Meter) {
        let all = meter.total().money;
        self.note(|s| s.carried.on_turns = all);
    }

    /// How long the starts before this one worked, the pauses with them.
    pub fn ran_before(&self) -> Duration {
        Duration::from_millis(self.before.ran_ms)
    }

    /// The requests `--max-turns` still allows.
    pub fn turns_left(&self) -> Option<usize> {
        self.asked_max_turns.map(|n| n.saturating_sub(self.state().carried.steps))
    }

    /// The time `--max-seconds` still allows this start.
    pub fn time_left(&self, limit: u64) -> Duration {
        Duration::from_secs(limit)
            .saturating_sub(Duration::from_millis(self.before.ran_ms))
            .saturating_sub(self.began.elapsed())
    }

    /// The run ended as a run ends, with this exit code: it is not started again.
    pub fn ends(&self, code: i32) {
        self.note(|s| (s.ended, s.result) = (Some(code), None));
    }

    /// Its work is over and came to this: written down before what a run does last (its messages sent on, its servers
    /// told), which takes seconds. `result` is what it will say as JSON (none: text, which was said as it came).
    pub fn finished(&self, code: i32, result: Option<serde_json::Value>) {
        self.note(|s| (s.ended, s.result) = (Some(code), result));
    }

    pub fn said_its_result(&self) {
        self.note(|s| s.result = None);
    }

    /// The run came to an end of its own, which is written down, so that it is not started again. Not when it was only
    /// interrupted ([`super::only_interrupted`]): the person stopped nothing, and it is gone on with afterwards.
    pub async fn ended_with(&self, result: &anyhow::Result<i32>) {
        match result {
            Ok(code) if super::only_interrupted(*code).await => {}
            Ok(code) => self.ends(*code),
            Err(_) if self.may_yet() => {}
            Err(_) => self.ends(1),
        }
    }

    /// A start after the first that failed before it had its session (the network is not up yet after the machine
    /// started): it counts as one that died, and the next may do better.
    pub fn may_yet(&self) -> bool {
        let s = self.state();
        s.start > 1 && s.preparing
    }
}

/// A turn's events, with what it used written down at each step.
pub struct Counting<'a> {
    pub inner: &'a mut dyn Events,
    pub kept: Option<&'a Kept>,
    /// The tokens of the step that ends.
    pub used: u64,
}

impl Events for Counting<'_> {
    fn text(&mut self, d: &str) {
        self.inner.text(d);
    }
    fn reasoning(&mut self, d: &str) {
        self.inner.reasoning(d);
    }
    fn notice(&mut self, t: &str) {
        self.inner.notice(t);
    }
    fn tool_waiting(&mut self, c: &Call<'_>) {
        self.inner.tool_waiting(c);
    }
    fn tool_decided(&mut self, c: &Call<'_>, d: &Decided) {
        self.inner.tool_decided(c, d);
    }
    fn tool_files(&mut self, c: &Call<'_>, files: &[ca_tools::Touched]) {
        self.inner.tool_files(c, files);
    }
    fn tool_start(&mut self, c: &Call<'_>) {
        self.inner.tool_start(c);
    }
    fn tool_end(&mut self, c: &Call<'_>, o: &Output, took: Duration) {
        if let Some(k) = self.kept {
            // Written with the next step: a count of calls ends nothing.
            k.state().carried.tool_calls += 1;
        }
        self.inner.tool_end(c, o, took);
    }
    fn tool_not_run(&mut self, c: &Call<'_>, why: &str, denied: bool) {
        self.inner.tool_not_run(c, why, denied);
    }
    fn tool_progress(&mut self, id: &str, progress: f64, total: Option<f64>, message: &str) {
        self.inner.tool_progress(id, progress, total, message);
    }
    fn step_window(&mut self, used: u64, size: u64, compact_at: Option<u64>) {
        self.used = used;
        self.inner.step_window(used, size, compact_at);
    }
    fn step_end(&mut self) {
        let used = std::mem::take(&mut self.used);
        if let Some(k) = self.kept {
            k.note(|s| {
                s.carried.asked = true;
                s.carried.steps += 1;
                s.carried.tokens += used;
            });
        }
        self.inner.step_end();
    }
    fn steps_compacted(&mut self, summary: &str, steps: usize) {
        self.inner.steps_compacted(summary, steps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;
    use serde_json::json;

    fn asked() -> Asked {
        Asked {
            prompt: "tidy up".into(),
            folder: PathBuf::from("/w"),
            add_dirs: vec![],
            mode: Some("yolo".into()),
            model: None,
            thinking: None,
            output: OutputFormat::Json,
            resume: Resume::Fork(Box::new(Resume::Latest)),
            carry_plan: true,
            goal: None,
            allow_once: Some("run_shell make".into()),
            only_tools: None,
            max_turns: Some(10),
            max_seconds: Some(60),
            notice: true,
            max_cost: Money::parse("1.5"),
            benchmark: false,
        }
    }

    #[test]
    fn a_run_is_started_again_as_its_own_session_and_its_call_allowed_once_not_twice() {
        let data = tempfile::tempdir().expect("data");
        let (dir, mut record) = Record::new(data.path(), asked()).expect("record");
        record.starts = 1;
        record.write(&dir).expect("written");
        let (kept, args) = Kept::begin(&dir).expect("begins");
        assert_eq!((&args.resume, args.allow_once.as_deref()), (&asked().resume, Some("run_shell make")));
        assert!(args.carry_plan && !kept.goes_on());
        assert_eq!(args.max_cost.map(|m| m.to_string()).as_deref(), Some("1.5"));
        assert!(Kept::begin(&dir).is_err(), "one process at a time");
        assert!(kept.once_runs());
        kept.note(|s| {
            s.carried.session = Some("s1".into());
            s.carried.asked = true;
            s.carried.steps = 4;
            s.on_way = Money::parse("0.25").expect("money");
        });
        drop(args);
        drop(kept);

        let left = record.take_in(&dir);
        assert_eq!(left, Left { ended: None, preparing: true });
        assert_eq!(record.carried.spent.known().map(|m| m.to_string()).as_deref(), Some("0.25"));
        record.starts = 2;
        record.write(&dir).expect("written");
        assert_eq!(record.clone().take_in(&dir), Left::default(), "what an earlier start wrote is read once");
        let (kept, args) = Kept::begin(&dir).expect("begins again");
        assert_eq!((&args.resume, &args.allow_once, args.carry_plan), (&Resume::Id("s1".into()), &None, false));
        assert!(kept.goes_on());
        assert_eq!(kept.turns_left(), Some(6));
    }

    #[test]
    fn the_files_a_call_would_change_are_passed_on() {
        struct Files(usize);
        impl Events for Files {
            fn tool_files(&mut self, _: &Call<'_>, files: &[ca_tools::Touched]) {
                self.0 += files.len();
            }
        }
        let mut inner = Files(0);
        let none = json!({});
        let call = Call { id: "a", name: "code_change", subject: "", arguments: &none };
        let mut counting = Counting { inner: &mut inner, kept: None, used: 0 };
        counting.tool_files(&call, &[ca_tools::Touched::new("a", "new"), ca_tools::Touched::new("b", "new")]);
        assert_eq!(inner.0, 2);
    }

    #[test]
    fn a_result_not_said_is_kept_for_the_parent_until_it_is_said_or_the_run_is_stopped() {
        let data = tempfile::tempdir().expect("data");
        let (dir, mut record) = Record::new(data.path(), asked()).expect("record");
        record.starts = 1;
        record.write(&dir).expect("written");
        let (kept, _) = Kept::begin(&dir).expect("begins");
        kept.finished(5, Some(json!({"result": "half"})));
        assert_eq!((record.take_in(&dir).ended, record.unsaid(&dir)), (Some(5), Some(json!({"result": "half"}))));
        kept.said_its_result();
        assert_eq!((record.take_in(&dir).ended, record.unsaid(&dir)), (Some(5), None));
        kept.finished(0, Some(json!({})));
        kept.ends(143);
        assert_eq!((record.take_in(&dir).ended, record.unsaid(&dir)), (Some(143), None));
    }

    #[test]
    fn the_time_a_run_worked_before_counts_toward_its_limit() {
        let data = tempfile::tempdir().expect("data");
        let (dir, mut record) = Record::new(data.path(), asked()).expect("record");
        record.carried.ran_ms = 45_000;
        record.write(&dir).expect("written");
        let (kept, _) = Kept::begin(&dir).expect("begins");
        assert!(kept.time_left(60) <= Duration::from_secs(15));
        assert_eq!(kept.time_left(40), Duration::ZERO);
    }

    #[cfg(unix)]
    #[test]
    fn a_runs_record_is_the_persons_alone_to_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let data = tempfile::tempdir().expect("data");
        let (dir, record) = Record::new(data.path(), asked()).expect("record");
        record.write(&dir).expect("written");
        let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("run.json"))), (0o700, 0o600));
    }

    /// A session with one turn, and what a run that began it after `quiet_at` messages carries.
    fn session(ended: Option<&str>) -> (Store, Carried) {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "yolo").expect("session");
        let seq = store.append(&id, &Message::user("go"), true).expect("kept");
        let mut fields = serde_json::Map::new();
        fields.insert("ended".into(), json!(ended.unwrap_or("running")));
        store.merge_details(&id, seq, &fields).expect("marked");
        store.append(&id, &Message::assistant("I look."), false).expect("kept");
        let c = Carried { session: Some(id), quiet_at: 0, ..Carried::default() };
        (store, c)
    }

    #[test]
    fn a_session_somebody_took_up_is_theirs_and_one_the_run_left_is_not() {
        let (store, mut c) = session(None);
        assert_eq!(taken_by_another(&store, &c), None, "its own turn, cut off");
        let (done, d) = session(Some("ok"));
        assert_eq!(taken_by_another(&done, &d), None, "it died after its turn");
        let (seen, s) = session(Some("interrupted"));
        assert!(taken_by_another(&seen, &s).is_some(), "somebody opened it since");
        // Marked by the run itself, which wrote down that it was past it.
        assert_eq!(taken_by_another(&seen, &Carried { quiet_at: 2, ..s }), None);

        let id = c.session.clone().expect("session");
        store.append(&id, &Message::user("and this"), true).expect("kept");
        assert!(taken_by_another(&store, &c).is_some(), "another turn after its own");
        c.quiet_at = 2;
        assert_eq!(taken_by_another(&store, &c), None);

        let me = crate::session::holder();
        store.hold(&id, Some(&me)).expect("held");
        assert!(taken_by_another(&store, &c).is_some(), "it is open in a process that runs");
        c.holder = Some(me);
        assert_eq!(taken_by_another(&store, &c), None, "the hold the run itself left");
        c.session = Some("none".into());
        assert!(taken_by_another(&store, &c).is_some(), "a session deleted");
        assert_eq!(taken_by_another(&store, &Carried::default()), None, "it had no session yet");
    }

    /// Every way a turn tells the faces something, as the trait has them: a listener that stands between passes each
    /// on, or whoever stands behind it is never told.
    #[test]
    fn a_listener_between_a_turn_and_its_face_passes_on_all_it_is_told() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let read = |f: &str| std::fs::read_to_string(crates.join(f)).expect(f).replace("\r\n", "\n");
        let names = |block: &str| -> Vec<String> {
            let of = |l: &str| l.strip_prefix("    fn ").and_then(|l| l.split('(').next()).map(str::to_string);
            block.lines().filter_map(of).collect()
        };
        let block = |text: &str, start: &str| {
            let from = text.find(start).unwrap_or_else(|| panic!("no {start}"));
            text[from..].split("\n}\n").next().unwrap_or_default().to_string()
        };
        let all = names(&block(&read("ca-agent/src/turn.rs"), "pub trait Events: Send {"));
        assert!(all.iter().any(|n| n == "tool_decided") && all.len() > 10, "{all:?}");
        for (file, start) in [
            ("ca-agent/src/call_times.rs", "impl Events for Timed<'_> {"),
            ("ca-cli/src/keep_going/record.rs", "impl Events for Counting<'_> {"),
        ] {
            let passed = block(&read(file), start);
            for name in &all {
                assert!(passed.contains(&format!(".{name}(")), "{file} does not pass {name} on");
            }
        }
    }
}
