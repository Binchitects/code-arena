//! Schedules: a prompt Code Arena runs on its own, in a folder, as a session of its own (`code-arena -p`, kept with a
//! chat in Arena as any session is): every so often, or every day (or days) at a time. Kept in the config folder's
//! `schedules.json`; run by `code-arena schedule due`, which a timer of the system's calls (`code-arena schedule
//! install`: a systemd user timer, a launchd agent, or a Task Scheduler task).
//!
//! Each run holds `schedules/NAME.lock` while it lasts, so one process at a time runs a schedule (the IDE's windows,
//! the system's timer, Run now), and has a record of its own, `schedules/NAME/RUN_ID.json`, with its output beside it
//! in `RUN_ID.log`: its processes, when it started and ended, how it ended and its session.
//!
//! A schedule may name a cron (`--cron "0 9 * * 1-5"`; the parser and its rules are in `schedules/cron.rs`) in place of
//! `--every`/`--at`: five fields, local time. The timer calls `schedule due` every 5 minutes (it does not wake each
//! minute), so a cron's time is met at that look: the schedule runs at the first look at or after it, up to about 5
//! minutes late, once however many of its times passed meanwhile (the computer off, asleep). Its record has `cron`
//! and `every: 60`; a program before this one reads `every` only, so it would run such a schedule at every look.
//!
//! Since 2.0 a schedule may also carry conditions (a guard command, changes in the folder, hours), a retry, a run time
//! limit, an overlap and a catch-up policy, a dry first run the person confirms, and variables in its prompt (see
//! [`Ext`], `schedules/conditions.rs` and `schedules/templates.rs`). They are optional fields, so a file from before
//! reads as it did. A program from before them would ignore them and run the schedule without them, so a schedule
//! that uses any is written with `off: true` and its real state in `paused`: that program leaves it alone, and this
//! one reads `paused` in its place. (A program from before that saves the list drops these fields: change schedules
//! with one version of the program.)
//!
//! `code-arena schedule on NAME` and `off NAME` turn one on and off (off, it is not run when due); `logs NAME [RUN]`
//! writes the output of its newest run (or of the run of that id) out, and says which run that is.
//!
//! A run may be given a text from outside: the issue it starts from (`schedules/issues.rs`) or data a script passes
//! (`schedule run NAME --data FILE`); see `schedules/given.rs`.
//!
//! A run is stopped (`code-arena schedule stop NAME`, the IDE's Stop) by leaving `RUN_ID.stop` beside its record and
//! sending a TERM to its `code-arena -p`'s group: whichever process runs it records it stopped when its `-p` ends,
//! and the one that stops it does so itself when that process has gone.

pub mod actions;
pub mod conditions;
pub mod cron;
pub mod given;
pub mod history;
pub mod issues;
pub mod templates;
pub mod triggers;
pub mod words;

use templates::Timing;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub name: String,
    pub prompt: String,
    pub folder: PathBuf,
    /// How often, in seconds (at least a minute).
    pub every: u64,
    /// For a day or more: the time of day it runs at (local, `09:00`).
    #[serde(default)]
    pub at: Option<String>,
    /// A cron instead of `every`: five fields (minute hour day-of-month month day-of-week), local time, like
    /// `0 9 * * 1-5`. Then `every` is 60, the least spacing; the system's timer delivers it (see `install`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// plan (reads only), ask (each change refused: nobody is there to allow it), auto-edit or yolo.
    pub mode: String,
    #[serde(default)]
    pub model: Option<String>,
    /// Seconds since 1970.
    pub added: i64,
    /// Turned off: kept, but not run when due (it may still be run by hand).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// What 2.0 added: conditions, retries, policies. All optional.
    #[serde(default, flatten)]
    pub ext: Ext,
    /// Its newest run, read from its records (`schedules/NAME/`), never from this file: a run writes only its own
    /// record, so it cannot undo a change made to the list meanwhile.
    #[serde(skip)]
    pub last: Option<Run>,
}

/// What a schedule does when a run is due while the one before it runs still.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Overlap {
    /// The new run is not made (it is due again at its next time).
    #[default]
    Skip,
    /// It waits (up to [`QUEUE_WAIT`], less than the timer's gap) for the earlier run to end, then runs.
    Queue,
    /// A policy a newer program wrote: this one does not run the schedule.
    #[serde(other)]
    Unknown,
}

/// What a due run does when a condition on the machine (power, idleness) does not hold or cannot be told.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IfUnmet {
    /// It is not made, and the schedule goes on at its next time.
    #[default]
    Skip,
    /// It is not made yet: it stays due and is looked at again at the next look.
    Wait,
    /// A policy a newer program wrote: this one does not run the schedule.
    #[serde(other)]
    Unknown,
}

/// What a schedule does when its time passed unnoticed (the computer off or asleep).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatchUp {
    /// It runs once, late, however many of its times passed.
    #[default]
    Once,
    /// A time passed more than [`LATE_AFTER`] ago is not run: it waits for its next.
    Skip,
    /// A policy a newer program wrote: this one does not run the schedule.
    #[serde(other)]
    Unknown,
}

/// Why a due run is not made, and whether it waits for the next look (a condition on the machine, with `ifUnmet:
/// wait`) instead of being given up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unmet {
    why: String,
    waits: bool,
}

/// A run that was not made, and why: `schedules/NAME.skip`. It counts as the schedule's last time, so it goes on from
/// there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skip {
    pub at: i64,
    pub why: String,
}

/// What 2.0 added to a schedule. Every field is optional and left out of the file when it is not set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ext {
    /// A command that must exit 0 for a due run to be made (run through the shell, in the folder, 60 seconds at most):
    /// a cheap look before any model is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<String>,
    /// Run only when the folder has changes (git).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_if_changes: bool,
    /// Run only inside these hours, `09:00-17:30` (local; `22:00-06:00` spans midnight).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<String>,
    /// How many more times a failed run is tried.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub retries: u32,
    /// Seconds between a failed run and its retry.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub retry_delay: u64,
    /// Seconds a run may last: a run that lasts longer is stopped and fails with exit code 124.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub timeout: u64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub overlap: Overlap,
    #[serde(default, skip_serializing_if = "is_default")]
    pub catch_up: CatchUp,
    /// Its first run is a dry run (plan mode, whatever its mode is); it is not run again until the person confirms
    /// (`schedule confirm NAME`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry_first: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirmed: bool,
    /// What starts it besides its time: `files:GLOB`, `git:commit`, `git:tag`, `after:NAME`, `signal` (see
    /// `schedules/triggers.rs`). A schedule with these and no time (`every` 0) runs only when one is met.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triggers: Vec<String>,
    /// What it does after a run ends (see `schedules/actions.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<actions::Action>,
    /// What 2.1 added, all optional. Only these tools may run in its runs (names; `*` stands for any characters): any
    /// other is refused in the run's permission layer, whatever its mode. Empty: not limited, as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Run only when the machine has had no keyboard or mouse input for this many seconds (where the system tells it;
    /// else when its load is low).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub idle: u64,
    /// Run only on AC power, or only on battery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<conditions::Power>,
    /// Calendar windows, `mon-fri 09:00-17:30`: it runs only inside one of them (none: any time).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<String>,
    /// Days it does not run, `2026-12-25`, `03-21` (every year) or `2027-03-20..2027-03-24`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holidays: Vec<String>,
    /// What a due run does when the machine's power or idleness is not as asked, or not known: `skip` (default) does
    /// not make it and goes on at its next time; `wait` leaves it due, to be looked at again at the next look.
    #[serde(default, skip_serializing_if = "is_default")]
    pub if_unmet: IfUnmet,
    /// How many issues start a run in an hour at most (the trigger `issue:LABEL`; 0: [`issues::HOURLY`]).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub issues_per_hour: u32,
    /// From when a label counts that a change of the schedule gave it ([`issues::since`]).
    #[serde(default, skip_serializing_if = "is_default")]
    pub issues_since: std::collections::BTreeMap<String, i64>,
    /// Read from a file written with `off: true` for programs from before 2.0: whether it is really off.
    #[serde(default, skip_serializing)]
    pub paused: Option<bool>,
    /// The run most lately not made, read from `schedules/NAME.skip`, never from `schedules.json`.
    #[serde(skip)]
    pub skipped: Option<Skip>,
    /// A run that is due and waits for the machine (`ifUnmet: wait`), and why, read from `schedules/NAME.wait`
    /// (only a look of the last quarter hour), never from `schedules.json`.
    #[serde(skip)]
    pub waiting: Option<Skip>,
    /// A 2.0 program saved the list and dropped this schedule's 2.1 settings (its tool list, its conditions) but left the
    /// mark it was given: it is not run until it is changed and saved again, since it would run without them.
    #[serde(skip)]
    pub downgraded: bool,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// The most actions a schedule may have after its runs.
pub const MAX_ACTIONS: usize = 8;

/// The most calendar windows, or tools, a schedule may list.
pub const MAX_LISTED: usize = 32;

/// The most holidays a schedule may list.
pub const MAX_HOLIDAYS: usize = 400;

/// The most retries a schedule may have.
pub const MAX_RETRIES: u32 = 10;

/// The longest a retry's delay or a run's time limit may be (a day).
pub const MAX_SECS: u64 = 86_400;

/// How long a queued run waits for the one before it: less than the timer's 5 minutes, so that the next look finds
/// this one ended.
pub const QUEUE_WAIT: std::time::Duration = std::time::Duration::from_secs(240);

/// With catch-up `skip`, a run due more than this long ago (two looks of the timer) is not made.
pub const LATE_AFTER: i64 = 600;

impl Ext {
    /// Whether it sets anything a program from before 2.0 would ignore.
    fn any(&self) -> bool {
        Ext { paused: None, skipped: None, waiting: None, ..self.clone() } != Ext::default()
    }

    /// Whether it sets anything 2.0 would ignore or not hold to: the 2.1 settings.
    fn uses_21(&self) -> bool {
        !self.tools.is_empty()
            || self.idle > 0
            || self.power.is_some()
            || !self.windows.is_empty()
            || !self.holidays.is_empty()
            || self.if_unmet != IfUnmet::Skip
    }

    /// Whether this program knows every policy it names.
    fn understood(&self) -> bool {
        self.overlap != Overlap::Unknown
            && self.catch_up != CatchUp::Unknown
            && !self.downgraded
            && self.if_unmet != IfUnmet::Unknown
            && self.power != Some(conditions::Power::Unknown)
            && self.triggers.iter().all(|t| triggers::Trigger::parse(t).is_ok())
            && self.actions.iter().all(|a| a.checked().is_ok())
    }

    /// Why it cannot be, when it cannot.
    pub fn checked(&self) -> anyhow::Result<()> {
        if self.guard.as_deref().is_some_and(|g| g.trim().is_empty()) {
            bail!("the guard command is empty");
        }
        if let Some(h) = &self.hours {
            conditions::Hours::parse(h).map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        for w in &self.windows {
            conditions::Window::parse(w).map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        for h in &self.holidays {
            conditions::Holiday::parse(h).map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        if self.windows.len() > MAX_LISTED || self.holidays.len() > MAX_HOLIDAYS || self.tools.len() > MAX_LISTED {
            bail!("a schedule has {MAX_LISTED} windows or tools and {MAX_HOLIDAYS} holidays at most");
        }
        if self.idle != 0 && !(60..=MAX_SECS).contains(&self.idle) {
            bail!("the idle time is a minute to a day: 10m, 1h");
        }
        for t in &self.tools {
            if t.trim().is_empty() || t.chars().any(|c| c.is_whitespace() || c == ',' || c.is_control()) {
                bail!("a tool in the list is a name like read_file or mcp__docs__*, not {t:?}");
            }
        }
        if self.retries > MAX_RETRIES {
            bail!("a schedule is retried {MAX_RETRIES} times at most");
        }
        if self.issues_per_hour > issues::MOST_HOURLY {
            bail!("{} issues an hour start a schedule at most", issues::MOST_HOURLY);
        }
        if self.retry_delay > MAX_SECS || self.timeout > MAX_SECS {
            bail!("the delay between tries and the run time limit are a day at most");
        }
        if !self.understood() {
            bail!("the overlap policy is skip or queue, the catch-up policy once or skip");
        }
        if self.confirmed && !self.dry_first {
            bail!("only a schedule with a dry first run is confirmed");
        }
        triggers::checked(&self.triggers).map_err(|e| anyhow::anyhow!("{e}"))?;
        if self.actions.len() > MAX_ACTIONS {
            bail!("a schedule has {MAX_ACTIONS} actions at most");
        }
        for a in &self.actions {
            a.checked().map_err(|e| anyhow::anyhow!("{e}"))?;
        }
        Ok(())
    }

    /// The conditions in words ("only if `test -f x`; only when the folder has changes; only 09:00-17:00"), or none.
    pub fn notes(&self) -> Vec<String> {
        let mut n = Vec::new();
        if let Some(g) = &self.guard {
            n.push(format!("only if `{g}` exits 0"));
        }
        if self.only_if_changes {
            n.push("only with changes".into());
        }
        if let Some(h) = &self.hours {
            n.push(format!("only {h}"));
        }
        if !self.windows.is_empty() {
            n.push(format!("only {}", self.windows.join("; ")));
        }
        if !self.holidays.is_empty() {
            n.push(format!("not on {} holiday(s)", self.holidays.len()));
        }
        if let Some(p) = self.power {
            n.push(format!("only on {}", if p == conditions::Power::Battery { "battery" } else { "AC power" }));
        }
        if self.idle > 0 {
            n.push(format!("only when idle {}", interval_words(self.idle)));
        }
        if self.if_unmet == IfUnmet::Wait {
            n.push("waits for the machine".into());
        }
        if !self.tools.is_empty() {
            n.push(format!("tools: {}", self.tools.join(", ")));
        }
        if self.retries > 0 {
            n.push(format!("{} retries", self.retries));
        }
        if self.timeout > 0 {
            n.push(format!("limit {}", interval_words(self.timeout)));
        }
        if self.overlap == Overlap::Queue {
            n.push("queues".into());
        }
        if self.catch_up == CatchUp::Skip {
            n.push("no catch-up".into());
        }
        if self.dry_first {
            n.push(if self.confirmed { "confirmed".into() } else { "dry first run".into() });
        }
        for t in &self.triggers {
            n.push(format!("on {t}"));
        }
        if self.issues_per_hour > 0 {
            n.push(format!("{} issues an hour at most", self.issues_per_hour));
        }
        for a in &self.actions {
            n.push(format!("then {}", a.text()));
        }
        if self.downgraded {
            n.push("its 2.1 settings were lost by an older program: change it and save it again".into());
        } else if !self.understood() {
            n.push("needs a newer Code Arena".into());
        }
        n
    }
}

/// Where a run's `-p`, left by a runner that ended, cannot be told from a later process given its id (Windows, where
/// processes are not looked at; macOS, where no start time is kept), it is taken to run for this long after its run
/// started, and then to have ended: its schedule is held back no longer than this. A run's lock is what keeps a
/// second run from starting beside one whose runner runs. On Windows a run's record also reads running for this long
/// only (one that runs longer reads interrupted, though its lock keeps it from being run again meanwhile).
const STALE_SECS: i64 = 6 * 3600;

/// A wait is shown for this long after the look that made it (three looks of the timer).
const WAITING_FRESH: i64 = 900;

/// How many runs of a schedule are kept (their records and their logs); older ones are removed.
const KEEP: usize = 20;

/// A process of a run's: its id, and when it started (Linux: clock ticks since boot), which tells it from a later
/// process given the same id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proc {
    pub pid: u32,
    #[serde(default)]
    pub start: Option<u64>,
}

impl Proc {
    pub fn of(pid: u32) -> Proc {
        Proc { pid, start: started_at(pid) }
    }

    /// Whether it runs still; None where this system's processes are not looked at.
    pub fn alive(&self) -> Option<bool> {
        alive(self)
    }

    /// Whether it may run still, its run started `since`: it runs, told from a later process given its id by its
    /// start time; where it cannot be told, for STALE_SECS after its run started.
    fn may_run(&self, since: i64, now: i64) -> bool {
        match self.alive() {
            Some(true) if self.start.is_some() => true,
            Some(false) => false,
            _ => now - since < STALE_SECS,
        }
    }
}

/// The process's state and start time, from `/proc/PID/stat` (fields 3 and 22, counted after the name in brackets,
/// which may hold spaces and brackets of its own).
#[cfg(target_os = "linux")]
fn stat(pid: u32) -> Option<(char, u64)> {
    let t = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = t.get(t.rfind(')')? + 1..)?.split_whitespace();
    let state = f.next()?.chars().next()?;
    Some((state, f.nth(18)?.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn started_at(pid: u32) -> Option<u64> {
    stat(pid).map(|(_, start)| start)
}

#[cfg(not(target_os = "linux"))]
fn started_at(_pid: u32) -> Option<u64> {
    None
}

/// A process that ended but was not waited for (a zombie: its parent is gone and nobody reaps it, as in a container
/// whose first process does not) has ended; one with the same id but another start time is another process.
#[cfg(target_os = "linux")]
fn alive(p: &Proc) -> Option<bool> {
    Some(
        stat(p.pid)
            .is_some_and(|(state, start)| !matches!(state, 'Z' | 'X' | 'x') && p.start.is_none_or(|s| s == start)),
    )
}

/// Without a start time to compare, a later process given the same id reads as this one.
#[cfg(all(unix, not(target_os = "linux")))]
fn alive(p: &Proc) -> Option<bool> {
    use nix::errno::Errno;
    let Ok(pid) = i32::try_from(p.pid) else { return Some(false) };
    if pid <= 0 {
        return Some(false);
    }
    Some(matches!(nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None), Ok(()) | Err(Errno::EPERM)))
}

#[cfg(not(unix))]
fn alive(_p: &Proc) -> Option<bool> {
    None
}

/// How a run ended, or that it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Outcome {
    Running,
    Ok,
    /// Its exit code; none when it could not start.
    Failed {
        code: Option<i32>,
    },
    /// Ended by a signal, or its runner ended before it could say how it went.
    Interrupted,
    /// Stopped by the person.
    Stopped,
    /// It ended having refused calls because it could not ask (`-p`'s exit code [`crate::run::NEEDS_DECISION`]):
    /// they wait for the person's decision, its record's `question` says which.
    Waiting,
    /// It ended waiting, and the person allowed the first call it waits on once: the run its record's `taken_up`
    /// names took its session up again with that call allowed ([`run`] with an [`Again`]).
    Allowed,
    /// It ended waiting, and the person did not allow the call it waits on: nothing more of it runs.
    Denied,
}

/// One run of a schedule: `schedules/NAME/RUN_ID.json`, written by the process that runs it (which holds the
/// schedule's lock meanwhile).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    /// The process that runs it and writes how it ended: `code-arena schedule run` or `due`, or the IDE.
    pub runner: Proc,
    /// The `code-arena -p` it started, the leader of a process group of its own; none until it started.
    #[serde(default)]
    pub pid: Option<Proc>,
    /// Seconds since 1970.
    pub started: i64,
    #[serde(default)]
    pub ended: Option<i64>,
    pub outcome: Outcome,
    /// The session it runs as, once it said.
    #[serde(default)]
    pub session: Option<String>,
    /// Its output.
    pub log: PathBuf,
    /// What it waits to be told, when it ended waiting: the calls it could not ask about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// The mode and the folder it ran in, as its schedule had them when it began (a schedule may be changed since);
    /// none in a record written before runs kept them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// The calls it waits on, when it ended waiting, each as `-p --allow-once` takes it: its tool, a space, and its
    /// whole subject (`question` cuts them to a line).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<String>,
    /// Allowed: the run that took it up again. A run that takes one up: the run it takes up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_up: Option<String>,
    /// A schedule with retries: which try this run is (1 is the first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    /// A dry run: the first run of a schedule whose first run is to be confirmed, made in plan mode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dry: bool,
    /// What it came to: time, tokens, speed, cost, files changed and a line (see `schedules/history.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<history::Stats>,
    /// What its schedule's actions did after it, one line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acted: Vec<String>,
    /// The tools it was limited to as its schedule's tool list had them when it began (a change since widens nothing,
    /// for a run that waits for a decision too); none: not limited.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Its answer (the model's last words), for the actions: never written to the record.
    #[serde(skip)]
    pub answer: Option<String>,
    /// Interrupted by something other than the person: the computer went down or the program died while it ran. It
    /// is taken up once ([`When::Resume`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl Run {
    /// Whether it may be at work still: marked running, and its runner or its `code-arena -p` runs (a runner that
    /// was killed leaves its `-p` on). Where processes are not looked at, marked running less than STALE_SECS ago.
    /// A process that cannot be told from a later one given its id is taken to be it here; a run it holds back is
    /// settled under its lock, after STALE_SECS.
    pub fn live(&self, now: i64) -> bool {
        self.outcome == Outcome::Running
            && [Some(&self.runner), self.pid.as_ref()]
                .into_iter()
                .flatten()
                .any(|p| p.alive().unwrap_or(now - self.started < STALE_SECS))
    }

    /// "ok", "failed (exit code 2)", "failed (did not start)", "interrupted", "stopped", "waiting for a decision",
    /// "allowed once (run ID goes on)", "failed (not allowed)" or "running"; one marked running whose processes have
    /// all ended was interrupted.
    pub fn words(&self, now: i64) -> String {
        match self.outcome {
            Outcome::Running if self.live(now) => "running".into(),
            Outcome::Running | Outcome::Interrupted => "interrupted".into(),
            Outcome::Ok => "ok".into(),
            Outcome::Failed { code: Some(c) } => format!("failed (exit code {c})"),
            Outcome::Failed { code: None } => "failed (did not start)".into(),
            Outcome::Stopped => "stopped".into(),
            Outcome::Waiting => "waiting for a decision".into(),
            Outcome::Allowed => match &self.taken_up {
                Some(by) => format!("allowed once (run {by} goes on)"),
                None => "allowed once".into(),
            },
            Outcome::Denied => "failed (not allowed)".into(),
        }
    }
}

/// "90s", "30m", "2h", "1d": an interval in seconds.
pub fn interval(text: &str) -> Option<u64> {
    let t = text.trim();
    let (n, unit) = t.split_at(t.find(|c: char| !c.is_ascii_digit())?);
    let n: u64 = n.parse().ok()?;
    let secs = match unit {
        "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        "d" => n * 86_400,
        _ => return None,
    };
    (secs > 0).then_some(secs)
}

pub fn interval_words(secs: u64) -> String {
    match secs {
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn hhmm(at: &str) -> Option<(u32, u32)> {
    let (h, m) = at.split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

impl Schedule {
    /// A run of its, unless it started before it was added: a schedule removed leaves its runs, and one added later
    /// under its name begins without them.
    fn since_added(&self, r: Option<Run>) -> Option<Run> {
        r.filter(|r| r.started >= self.added)
    }

    /// When its newest run started.
    pub fn last_run(&self) -> Option<i64> {
        self.last.as_ref().map(|r| r.started)
    }

    /// How its newest run went ("ok", "interrupted", …), or none before its first.
    pub fn status(&self, now: i64) -> Option<String> {
        self.last.as_ref().map(|r| r.words(now))
    }

    /// Where its next time is counted from: its newest run or the newest time it was not run (a condition did not
    /// hold, a time passed), or when it was added.
    fn counted_from(&self) -> i64 {
        self.last_run().max(self.ext.skipped.as_ref().map(|k| k.at)).unwrap_or(self.added)
    }

    /// When it runs next (seconds since 1970): from its last run (or when it was added) every so often; for a day or
    /// more at its time of day.
    pub fn next(&self) -> i64 {
        use chrono::{Local, TimeZone, Timelike};
        let from = self.counted_from();
        // Only triggers: no time of its own.
        if self.every == 0 && self.cron.is_none() {
            return i64::MAX;
        }
        if let Some(text) = &self.cron {
            // A cron that cannot be read, or never comes (a hand-edited file), is never due.
            return cron::Cron::parse(text).ok().and_then(|c| c.next_after(from, &cron::Local)).unwrap_or(i64::MAX);
        }
        let mut next = from + self.every as i64;
        if let Some((h, m)) = self.at.as_deref().and_then(hhmm)
            && self.every >= 86_400
            && let Some(t) = Local.timestamp_opt(next, 0).single()
            && let Some(at) = t.with_hour(h).and_then(|t| t.with_minute(m)).and_then(|t| t.with_second(0))
        {
            next = at.timestamp();
            // Its time that day is before the interval ends: the day after.
            if next < from + self.every as i64 - 3600 {
                next += 86_400;
            }
        }
        next
    }

    pub fn due(&self, now: i64) -> bool {
        self.runnable() && (!self.running(now) || self.ext.overlap == Overlap::Queue) && self.next() <= now
    }

    /// Whether the timer may run it at all: on, every policy of its understood, and not held for a confirmation.
    fn runnable(&self) -> bool {
        !self.off && self.ext.understood() && !self.held()
    }

    /// Whether it waits for the person: its dry first run was made and is not confirmed.
    pub fn held(&self) -> bool {
        self.ext.dry_first && !self.ext.confirmed && self.last.as_ref().is_some_and(|r| r.dry)
    }

    /// Whether a program from before 2.0 would run it wrongly: it sets what that program ignores, or its prompt names
    /// variables that program would send as they stand.
    fn newer(&self) -> bool {
        self.ext.any() || templates::uses_variables(&self.prompt)
    }

    /// Why a due run is not to be made, when a condition of the schedule does not hold at `at` (the system's readings).
    #[cfg(test)]
    fn unmet(&self, at: i64) -> Option<String> {
        self.unmet_with(at, &conditions::System).map(|u| u.why)
    }

    /// What the machine does (its power, its idleness) may change in a minute: with `ifUnmet: wait` the run is looked
    /// at again, not dropped.
    fn machine_unmet(&self, machine: &dyn conditions::Machine) -> Option<Unmet> {
        let waits = self.ext.if_unmet == IfUnmet::Wait;
        if let Some(p) = self.ext.power
            && let Some(why) = conditions::power_unmet(p, machine)
        {
            return Some(Unmet { why, waits });
        }
        if self.ext.idle > 0
            && let Some(why) = conditions::idle_unmet(self.ext.idle, machine)
        {
            return Some(Unmet { why, waits });
        }
        None
    }

    /// As `unmet`, with the machine's readings given. The cheap, pure conditions come first (hours,
    /// calendar), then what is read from the machine, then the folder's changes and the guard command, so a command
    /// is not run outside the hours.
    fn unmet_with(&self, at: i64, machine: &dyn conditions::Machine) -> Option<Unmet> {
        let skip = |why: String| Some(Unmet { why, waits: false });
        if let Some(h) = &self.ext.hours {
            match conditions::Hours::parse(h) {
                Ok(w) if !w.holds_at(at) => return skip(format!("outside its hours {h}")),
                Ok(_) => {}
                Err(e) => return skip(e),
            }
        }
        if !self.ext.windows.is_empty() || !self.ext.holidays.is_empty() {
            match conditions::local_of(at) {
                Some(local) => {
                    if let Some(why) = conditions::calendar_unmet(&self.ext.windows, &self.ext.holidays, local) {
                        return skip(why);
                    }
                }
                None => return skip("the time of day cannot be told".into()),
            }
        }
        if let Some(u) = self.machine_unmet(machine) {
            return Some(u);
        }
        if self.ext.only_if_changes {
            match conditions::has_changes(&self.folder) {
                Ok(true) => {}
                Ok(false) => return skip("the folder has no changes".into()),
                Err(e) => return skip(e),
            }
        }
        if let Some(g) = &self.ext.guard {
            return conditions::guard(g, &self.folder, conditions::GUARD_LIMIT).err().and_then(skip);
        }
        None
    }

    /// Whether its newest run is at work still.
    pub fn running(&self, now: i64) -> bool {
        self.last.as_ref().is_some_and(|r| r.live(now))
    }

    /// How often, in words: "every 2h at 09:00", or `cron "0 9 * * 1-5"`.
    pub fn timing(&self) -> String {
        match &self.cron {
            Some(c) => format!("cron \"{c}\""),
            None if self.every == 0 => "on triggers".to_string(),
            None => format!(
                "every {}{}",
                interval_words(self.every),
                self.at.as_ref().map(|a| format!(" at {a}")).unwrap_or_default()
            ),
        }
    }

    pub fn line(&self) -> String {
        let when = if self.next() == i64::MAX {
            "never".to_string()
        } else {
            chrono::DateTime::from_timestamp(self.next(), 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default()
        };
        let when = if self.off {
            "off".to_string()
        } else if self.next() == i64::MAX && self.ext.triggers.is_empty() {
            "next never".to_string()
        } else if self.next() == i64::MAX && self.every == 0 {
            "waits for a trigger".to_string()
        } else if self.held() {
            "waits for `schedule confirm`".to_string()
        } else {
            format!("next {when}")
        };
        let mut notes = self.ext.notes();
        if let Some(k) = &self.ext.skipped {
            notes.push(format!("last time not run: {}", k.why));
        }
        if let Some(k) = &self.ext.waiting {
            notes.push(format!("waiting: {}", k.why));
        }
        let when = if notes.is_empty() { when } else { format!("{when}; {}", notes.join("; ")) };
        format!(
            "{}  {}  {}  in {}  ({}; {when}): {}",
            self.name,
            self.timing(),
            self.mode,
            self.folder.display(),
            self.status(now()).unwrap_or_else(|| "not run yet".into()),
            self.prompt.chars().take(80).collect::<String>()
        )
    }
}

pub fn file(config: &Path) -> PathBuf {
    config.join("schedules.json")
}

/// The schedules, each with its newest run. A file that cannot be read is an error, never an empty list: it is left
/// as it is (a copy kept beside it as `schedules.json.bad`, unless one is there already), and nothing is saved over
/// it until it is fixed or removed.
pub fn load(config: &Path) -> anyhow::Result<Vec<Schedule>> {
    let f = file(config);
    let text = match std::fs::read_to_string(&f) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("{} cannot be read", f.display())),
    };
    let mut all: Vec<Schedule> = match serde_json::from_str(&text) {
        Ok(all) => all,
        Err(e) => {
            let bad = f.with_extension("json.bad");
            if !bad.exists() {
                let _ = std::fs::write(&bad, &text);
            }
            bail!(
                "{} cannot be read ({e}): none of its schedules run, and no change is saved over it, until it is fixed or removed (a copy is kept as {})",
                f.display(),
                bad.display()
            );
        }
    };
    for s in &mut all {
        s.last = s.since_added(last(config, &s.name));
        // The mark that keeps a 2.0 program from running a schedule without its 2.1 settings is not the person's. One
        // that comes back without them was saved by a 2.0 program, which dropped them: it is held until it is saved again.
        let marked = s.ext.actions.iter().any(actions::Action::is_mark);
        s.ext.actions.retain(|a| !a.is_mark());
        s.ext.downgraded = marked && !s.ext.uses_21();
        // Written off for programs from before 2.0; what it really is is `paused`.
        if let Some(p) = s.ext.paused.take() {
            s.off = p;
        }
        s.ext.skipped = skip_read(config, &s.name).filter(|k| k.at >= s.added);
        let t = now();
        s.ext.waiting = wait_read(config, &s.name).filter(|k| k.at >= s.added && t - k.at < WAITING_FRESH);
        s.ext.waiting = s.ext.waiting.take().or_else(|| issues::said(config, s, t));
    }
    Ok(all)
}

/// The list written (through a temporary file of this process's own, then renamed over it); refused while the file
/// there cannot be read, so a change never wipes what it held.
pub fn save(config: &Path, all: &[Schedule]) -> anyhow::Result<()> {
    std::fs::create_dir_all(config)?;
    let f = file(config);
    if let Ok(t) = std::fs::read_to_string(&f)
        && serde_json::from_str::<Vec<Schedule>>(&t).is_err()
    {
        load(config)?;
    }
    // On the disk: a torn list would be every schedule lost.
    ca_core::durable::write(&f, json(all)?.as_bytes())?;
    Ok(())
}

/// The list as it is written: a schedule that sets what a program from before 2.0 would ignore is written `off`, its
/// real state in `paused`, so that program does not run it without those settings.
fn json(all: &[Schedule]) -> anyhow::Result<String> {
    let mut v = serde_json::to_value(all)?;
    for (s, v) in all.iter().zip(v.as_array_mut().into_iter().flatten()) {
        if s.newer()
            && let Some(o) = v.as_object_mut()
        {
            o.insert("off".into(), true.into());
            o.insert("paused".into(), s.off.into());
        }
        // 2.0 reads `paused` and would run the schedule without what 2.1 added (its tool list, its conditions): an action
        // it cannot know makes it leave the schedule alone ("needs a newer Code Arena"). This program takes it out again.
        if (s.ext.uses_21() || s.ext.downgraded)
            && let Some(o) = v.as_object_mut()
        {
            let list = o.entry("actions").or_insert_with(|| serde_json::json!([]));
            if let Some(list) = list.as_array_mut() {
                list.push(actions::mark());
            }
        }
    }
    Ok(serde_json::to_string_pretty(&v)?)
}

/// `schedules/NAME.skip`: the run most lately not made.
fn skip_file(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(format!("{name}.skip"))
}

/// What a due run that is not to be made leaves behind: a skip (it counts as the schedule's last time) or, for a
/// machine that is not ready with `ifUnmet: wait`, a wait (it stays due). Whether the run is not to be made. With
/// nothing unmet, a wait left before is gone.
fn unmet_noted(config: &Path, name: &str, at: i64, unmet: Option<Unmet>) -> bool {
    match unmet {
        Some(Unmet { why, waits: true }) => wait_write(config, name, at, &why),
        Some(Unmet { why, waits: false }) => skip_write(config, name, at, &why),
        None => {
            let _ = std::fs::remove_file(wait_file(config, name));
            return false;
        }
    }
    true
}

/// `schedules/NAME.wait`: a run that is due and waits for the machine (what `ifUnmet: wait` leaves), and why. It does
/// not count as the schedule's last time.
fn wait_file(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(format!("{name}.wait"))
}

fn wait_write(config: &Path, name: &str, at: i64, why: &str) {
    let _ = std::fs::create_dir_all(config.join("schedules"));
    let text = serde_json::to_vec(&Skip { at, why: why.to_string() }).unwrap_or_default();
    let _ = std::fs::write(wait_file(config, name), text);
}

fn wait_read(config: &Path, name: &str) -> Option<Skip> {
    serde_json::from_slice(&std::fs::read(wait_file(config, name)).ok()?).ok()
}

fn skip_read(config: &Path, name: &str) -> Option<Skip> {
    serde_json::from_str(&std::fs::read_to_string(skip_file(config, name)).ok()?).ok()
}

/// A run not made, recorded as the schedule's last time: it goes on from `at`.
fn skip_write(config: &Path, name: &str, at: i64, why: &str) {
    let f = skip_file(config, name);
    let _ = std::fs::create_dir_all(config.join("schedules"));
    let tmp = f.with_extension(format!("skip.{}.tmp", std::process::id()));
    if let Ok(text) = serde_json::to_string(&Skip { at, why: why.to_string() })
        && std::fs::write(&tmp, text).is_ok()
    {
        let _ = std::fs::rename(tmp, f);
    }
}

pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What a new schedule needs, as `code-arena schedule add` and the IDE's New schedule take it.
pub struct New {
    pub name: String,
    pub prompt: String,
    pub folder: PathBuf,
    pub every: u64,
    pub at: Option<String>,
    /// A cron (`0 9 * * 1-5`) in place of `every` and `at`: they must then be left out (`every` 0 or 60).
    pub cron: Option<String>,
    /// Empty: plan, the safe default.
    pub mode: String,
    pub model: Option<String>,
    /// Conditions and policies; none when changing a schedule: it keeps the ones it has.
    pub ext: Option<Ext>,
}

/// A new schedule checked against those there are: its name (its runs' folder's name too), how often, its time of
/// day, its mode, what it does and its folder. Why not, when it cannot be. With `editing`, it is a change of the
/// schedule of that name, which must be there: it keeps when it was added (so its runs stay its own, and when it
/// runs next follows from its last run) and whether it is off. A schedule's name is never changed: its runs' folder
/// and its lock are named after it.
pub fn checked(all: &[Schedule], n: New, editing: bool) -> anyhow::Result<Schedule> {
    let name = n.name.trim();
    if name.is_empty() {
        bail!("a schedule needs a name");
    }
    // Not `….lock` or `….skip` either: its runs' folder would be another's lock or mark.
    if name.starts_with('.')
        || name.ends_with(".lock")
        || name.ends_with(".skip")
        || name.ends_with(".wait")
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        bail!("a schedule's name has no / or \\, does not start with a dot and does not end in .lock, .skip or .wait");
    }
    let was = all.iter().find(|s| s.name == name);
    // The triggers it will have: those given, or those it keeps.
    let has_triggers = match (&n.ext, was) {
        (Some(e), _) => !e.triggers.is_empty(),
        (None, Some(w)) => !w.ext.triggers.is_empty(),
        (None, None) => false,
    };
    let at = n.at.map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
    let cron = n.cron.map(|c| c.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|c| !c.is_empty());
    let every = if let Some(text) = &cron {
        if at.is_some() || !matches!(n.every, 0 | 60) {
            bail!("a cron replaces the interval and the time of day: give it alone");
        }
        let c = cron::Cron::parse(text).map_err(|e| anyhow::anyhow!("{e}"))?;
        if c.next_after(now(), &cron::Local).is_none() {
            bail!("the cron {text:?} never comes (a day of the month the month does not have?)");
        }
        60
    } else if n.every == 0 && has_triggers && at.is_none() {
        // Only triggers: it has no time of its own.
        0
    } else {
        if n.every < 60 {
            bail!("a schedule runs at most every minute");
        }
        if at.as_deref().is_some_and(|a| hhmm(a).is_none()) {
            bail!("the time of day is like 09:00");
        }
        n.every
    };
    let mode = if n.mode.trim().is_empty() { "plan".to_string() } else { n.mode.clone() };
    if ca_agent::Mode::parse(&mode).is_none() {
        bail!("the mode is plan, ask, auto-edit or yolo");
    }
    let prompt = n.prompt.trim();
    if prompt.is_empty() {
        bail!("what it does: the prompt");
    }
    let folder = std::fs::canonicalize(&n.folder).with_context(|| format!("the folder {}", n.folder.display()))?;
    match (was, editing) {
        (Some(_), false) => bail!("there is a schedule {name} already: remove it first, or change it"),
        (None, true) => bail!("there is no schedule {name}"),
        _ => {}
    }
    // A new one has what it was given; a change that gives none keeps what it has (its confirmation too).
    let mut ext = match (n.ext, was) {
        (Some(e), Some(w)) => Ext { confirmed: e.confirmed || (w.ext.confirmed && e.dry_first), ..e },
        (Some(e), None) => e,
        (None, Some(w)) => w.ext.clone(),
        (None, None) => Ext::default(),
    };
    ext.checked()?;
    issues::since(&mut ext, was);
    follows_itself(all, name, &ext)?;
    Ok(Schedule {
        name: name.to_string(),
        prompt: prompt.to_string(),
        folder,
        every,
        at,
        cron,
        mode,
        model: n.model.filter(|m| !m.trim().is_empty()),
        added: was.map_or_else(now, |w| w.added),
        off: was.is_some_and(|w| w.off),
        ext: Ext {
            skipped: was.and_then(|w| w.ext.skipped.clone()),
            waiting: was.and_then(|w| w.ext.waiting.clone()),
            paused: None,
            ..ext
        },
        last: was.and_then(|w| w.last.clone()),
    })
}

/// Refuses triggers and actions that would make schedules start one another for ever: `after:b` on `a` and `after:a`
/// on `b`, or a chain of them, and an action that runs the schedule itself.
fn follows_itself(all: &[Schedule], name: &str, ext: &Ext) -> anyhow::Result<()> {
    let follows = |ext: &Ext| -> Vec<String> {
        let mut v: Vec<String> = ext
            .triggers
            .iter()
            .filter_map(|t| match triggers::Trigger::parse(t) {
                Ok(triggers::Trigger::After(n)) => Some(n),
                _ => None,
            })
            .collect();
        v.extend(ext.actions.iter().filter(|a| a.kind == actions::Kind::Run).map(|a| a.arg.clone()));
        v
    };
    let mut seen: Vec<String> = Vec::new();
    let mut todo = follows(ext);
    while let Some(n) = todo.pop() {
        if n == name {
            bail!(
                "{name} would start itself again through {}: a schedule that follows one that follows it is refused",
                seen.last().map_or("itself", String::as_str)
            );
        }
        if seen.contains(&n) {
            continue;
        }
        if let Some(o) = all.iter().find(|s| s.name == n) {
            todo.extend(follows(&o.ext));
        }
        seen.push(n);
    }
    Ok(())
}

/// A schedule turned on or off, and the list saved. The schedule as it now is.
pub fn turn(config: &Path, name: &str, on: bool) -> anyhow::Result<Schedule> {
    let mut all = load(config)?;
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("there is no schedule {name}"))?;
    s.off = !on;
    let s = s.clone();
    save(config, &all)?;
    Ok(s)
}

/// A schedule whose first run was a dry run is confirmed: from now on its runs are real. Refused when it asked for no
/// dry run, or has not made it yet (there would be nothing the person had seen).
pub fn confirm(config: &Path, name: &str) -> anyhow::Result<Schedule> {
    let mut all = load(config)?;
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("there is no schedule {name}"))?;
    if !s.ext.dry_first {
        bail!("{name} asked for no dry first run: there is nothing to confirm");
    }
    if s.ext.confirmed {
        bail!("{name} is confirmed already");
    }
    if !s.last.as_ref().is_some_and(|r| r.dry) {
        bail!(
            "{name} has not made its dry run yet: run it first (code-arena schedule run {name}), read its output, then confirm"
        );
    }
    s.ext.confirmed = true;
    let s = s.clone();
    save(config, &all)?;
    Ok(s)
}

/// "30s", "5m", "2h", "1d", or "0": seconds.
fn seconds(text: &str) -> Option<u64> {
    if text.trim() == "0" { Some(0) } else { interval(text) }
}

/// A schedule's runs: their records and their logs.
pub fn runs_folder(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(name)
}

/// The lock a run of the schedule holds: `schedules/NAME.lock`. The file stays; only its lock comes and goes.
fn lock_file(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(format!("{name}.lock"))
}

/// A schedule's lock, held: no other process runs it meanwhile. The system lets it go when the process ends,
/// however it ends. The `code-arena -p` a run starts does not hold it (this program opens its files so that they
/// are not passed on), so a lock that is free says the runner has ended, not that its `-p` has.
pub struct Claim {
    #[cfg(unix)]
    _held: nix::fcntl::Flock<std::fs::File>,
    #[cfg(not(unix))]
    _held: std::fs::File,
}

/// The schedule's lock, when no other process holds it.
pub fn claim(config: &Path, name: &str) -> anyhow::Result<Option<Claim>> {
    let path = lock_file(config, name);
    std::fs::create_dir_all(path.parent().unwrap_or(config))?;
    claim_file(&path)
}

/// The lock that file is, when no other process holds it (`keep_going` has locks of its own). Its folder is there.
pub fn claim_file(path: &Path) -> anyhow::Result<Option<Claim>> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use nix::fcntl::{Flock, FlockArg};
        let f = open.open(path).with_context(|| format!("{}", path.display()))?;
        match Flock::lock(f, FlockArg::LockExclusiveNonblock) {
            Ok(held) => Ok(Some(Claim { _held: held })),
            Err((_, nix::errno::Errno::EWOULDBLOCK)) => Ok(None),
            Err((_, e)) => Err(anyhow::Error::from(e).context(format!("the lock {}", path.display()))),
        }
    }
    #[cfg(not(unix))]
    {
        // Opened shared with nobody: while it is open, another process's open of it fails (a sharing violation).
        use std::os::windows::fs::OpenOptionsExt;
        const SHARING_VIOLATION: i32 = 32;
        match open.share_mode(0).open(path) {
            Ok(held) => Ok(Some(Claim { _held: held })),
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
            Err(e) => Err(anyhow::Error::from(e).context(format!("the lock {}", path.display()))),
        }
    }
}

/// The schedule's lock, once the process that holds it lets it go, waited for `within` at most: looked at every
/// CLAIM_EVERY (the same on every system; a lock cannot be waited for on Windows).
fn claim_within(config: &Path, name: &str, within: std::time::Duration) -> anyhow::Result<Option<Claim>> {
    let by = std::time::Instant::now() + within;
    loop {
        if let Some(held) = claim(config, name)? {
            return Ok(Some(held));
        }
        let left = by.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(left.min(CLAIM_EVERY));
    }
}

/// How often [`claim_within`] looks at a lock it waits for.
const CLAIM_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// The records of a schedule's runs, oldest first (a run's id begins with when it started).
fn records(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    all.sort();
    all
}

/// A schedule's newest run.
pub fn last(config: &Path, name: &str) -> Option<Run> {
    let newest = records(&runs_folder(config, name)).pop()?;
    serde_json::from_str(&std::fs::read_to_string(newest).ok()?).ok()
}

/// The schedule whose run runs as `session` and may be at work still: its `code-arena -p` writes that session till
/// it ends, so nothing else may take it up meanwhile. Only a schedule's newest run can be at work.
pub fn running_as(config: &Path, session: &str) -> Option<String> {
    let now = now();
    load(config)
        .ok()?
        .into_iter()
        .map(|s| s.name)
        .find(|name| last(config, name).is_some_and(|r| r.session.as_deref() == Some(session) && r.live(now)))
}

/// A run's record, by its id.
fn read(dir: &Path, id: &str) -> Option<Run> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{id}.json"))).ok()?).ok()
}

/// A schedule's runs that are kept, oldest first.
pub fn runs(config: &Path, name: &str) -> Vec<Run> {
    records(&runs_folder(config, name))
        .into_iter()
        .filter_map(|f| serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok())
        .collect()
}

/// A run's record written (through a temporary file, then renamed over it).
fn record(dir: &Path, r: &Run) -> anyhow::Result<()> {
    let f = dir.join(format!("{}.json", r.id));
    // On the disk: after a power cut this record is what says that the run is to be taken up.
    ca_core::durable::write_private(&f, serde_json::to_string_pretty(r)?.as_bytes())?;
    Ok(())
}

/// A run marked running found while its schedule's lock is held, so its runner has ended: if its `code-arena -p`
/// may run on, it is at work still (true); otherwise it is recorded interrupted (stopped, when it was asked to
/// stop), ended when this found it.
fn settle(config: &Path, name: &str, r: &Run) -> bool {
    let t = now();
    if r.pid.as_ref().is_some_and(|p| p.may_run(r.started, t)) {
        return true;
    }
    let dir = runs_folder(config, name);
    let outcome = if stop_asked(&dir, &r.id) { Outcome::Stopped } else { Outcome::Interrupted };
    // Nobody stopped it, and whoever ran it is gone without a word.
    let cut = outcome == Outcome::Interrupted;
    if record(&dir, &Run { outcome, cut, ended: Some(t), ..r.clone() }).is_ok() {
        let _ = std::fs::remove_file(stop_file(&dir, &r.id));
    }
    false
}

/// What asks a run to stop: `RUN_ID.stop` beside its record, left by the process that stops it.
fn stop_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.stop"))
}

/// Whether the person asked the run to stop.
fn stop_asked(dir: &Path, id: &str) -> bool {
    stop_file(dir, id).exists()
}

/// Runs marked running whose runner has ended, and whose `code-arena -p` has too, recorded interrupted: when the
/// driver starts and at each `schedule due`. Those of a schedule removed and added again too: its new runs begin
/// beside them.
pub fn sweep(config: &Path) {
    let Ok(all) = load(config) else { return };
    let running = |name: &str| last(config, name).filter(|r| r.outcome == Outcome::Running);
    for s in all.iter().filter(|s| running(&s.name).is_some()) {
        if let Ok(Some(_held)) = claim(config, &s.name)
            && let Some(r) = running(&s.name)
        {
            settle(config, &s.name, &r);
        }
    }
}

/// The oldest runs past the last KEEP removed, records and logs.
fn prune(dir: &Path) {
    let all = records(dir);
    for f in &all[..all.len().saturating_sub(KEEP)] {
        let _ = std::fs::remove_file(f.with_extension("log"));
        let _ = std::fs::remove_file(f.with_extension("stop"));
        let _ = std::fs::remove_file(f.with_extension(given::KEPT));
        let _ = std::fs::remove_file(f);
    }
}

/// A new run's id: when it starts (UTC, to the millisecond: `20261129-090000.123`), so that they sort as they ran;
/// a millisecond after the newest one's when that is later (runs that begin within the same millisecond, a clock set
/// back), so that each is new and sorts after those before it.
fn run_id(dir: &Path) -> String {
    const AS: &str = "%Y%m%d-%H%M%S%.3f";
    let newest = records(dir)
        .pop()
        .and_then(|f| chrono::NaiveDateTime::parse_from_str(&f.file_stem()?.to_string_lossy(), AS).ok())
        .map(|t| t.and_utc().timestamp_millis());
    let ms = chrono::Utc::now().timestamp_millis().max(newest.map_or(i64::MIN, |n| n + 1));
    chrono::DateTime::from_timestamp_millis(ms).unwrap_or_default().format(AS).to_string()
}

/// Whether a run is one the timer found due (made only while it is due still), one asked for now, or one that takes
/// up the run of that id, which waits for a decision, the person having allowed its call once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Due,
    /// A trigger of its was met (`schedule trigger NAME`, a file, a commit, another schedule's end): the words say
    /// which. Looked at again under its lock, so that two processes start one run.
    Triggered(String),
    /// An issue with a label it starts from was found (`schedules/issues.rs`): looked at again under its lock, so that
    /// it starts one run.
    Issue(Box<issues::Found>),
    Now,
    /// Asked for now, with data a script passes to it.
    Data(given::Given),
    Again(String),
    /// Takes up the run of this id, which was cut off: its session where it said one, its prompt again where not.
    Resume(String),
}

/// How long after it began a run that was cut off is still taken up: past this its work is taken for stale.
const TAKE_UP_WITHIN: i64 = 7 * 86_400;

/// The schedule's newest run, when it was cut off and is to be taken up: once (a take-up that is cut off too is left
/// alone, so that a run that brings the computer down is not made over and over), not one too old, not where the
/// schedule does not catch up, and not a dry run.
fn cut_run(config: &Path, s: &Schedule, now: i64) -> Option<Run> {
    let r = s.last.as_ref().filter(|r| r.outcome == Outcome::Interrupted && r.cut && !r.dry)?;
    if !s.runnable() || s.ext.catch_up == CatchUp::Skip || now - r.started > TAKE_UP_WITHIN {
        return None;
    }
    let dir = runs_folder(config, &s.name);
    let took_up_one = r.taken_up.as_deref().and_then(|id| read(&dir, id)).is_some_and(|before| before.cut);
    (!took_up_one && !gone_on_with(config, r)).then(|| r.clone())
}

/// Whether the person has the run's session open, or went on with it since: it is theirs then.
fn gone_on_with(config: &Path, r: &Run) -> bool {
    let Some(session) = r.session.as_deref() else { return false };
    let Some(data) = history::data_dir(config) else { return false };
    let Ok(store) = ca_session::Store::open(&data.join("sessions.db")) else { return false };
    let Ok(of) = store.summary(session) else { return false };
    crate::session::cut_off::held_elsewhere(&store, session) || r.ended.is_some_and(|t| of.updated > (t + 1) * 1000)
}

/// Whether the computer is shutting down, or the person logging out, which ends every program with a TERM as a person
/// who stops one does. Told on Linux, by its service managers ([`crate::keep_going::going_down`]).
fn going_down() -> bool {
    let stopping = |args: &[&str]| {
        std::process::Command::new("systemctl")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "stopping")
    };
    cfg!(target_os = "linux") && (stopping(&["is-system-running"]) || stopping(&["--user", "is-system-running"]))
}

/// Whether a run ended by `signal` was interrupted rather than stopped by the person, by the rule of a run that is kept
/// going ([`crate::keep_going::only_interrupted`]): a HUP always; a TERM where it cannot be told from the machine's, or
/// while the machine goes down; Ctrl+C never. The TERM of an IDE that ends is the person's stop (`by_ide`).
fn interrupted_only(signal: i32, by_ide: bool, down: bool) -> bool {
    match signal {
        INT => false,
        HUP => true,
        _ => down || (!by_ide && !cfg!(target_os = "linux")),
    }
}

/// Whether the person's timers run from the start of the computer, without their login. Taken to, where it cannot be
/// told.
#[cfg(unix)]
fn lingers() -> bool {
    use std::os::unix::fs::MetadataExt as _;
    // This process's own entry is its user's.
    let Ok(me) = std::fs::metadata("/proc/self") else { return true };
    std::process::Command::new("loginctl")
        .args(["show-user", &me.uid().to_string(), "--property=Linger", "--value"])
        .stderr(std::process::Stdio::null())
        .output()
        .map_or(true, |o| String::from_utf8_lossy(&o.stdout).trim() != "no")
}

#[cfg(not(unix))]
fn lingers() -> bool {
    true
}

/// What is said where no timer of the system's would take anything up after a restart, or only once the person has
/// logged in; none where one would from the start.
pub fn timer_words(home: Option<&Path>) -> Option<String> {
    let home = home?;
    let installed = if cfg!(windows) {
        std::process::Command::new("schtasks")
            .args(["/Query", "/TN", "Code Arena schedules"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    } else if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents/dev.code-arena.schedules.plist").exists()
    } else {
        home.join(".config/systemd/user/timers.target.wants/code-arena-schedules.timer").exists()
    };
    if !installed {
        return Some(
            "No system timer is installed: if this computer restarts or loses power, nothing takes a run up again \
             until `code-arena schedule due` is run. `code-arena schedule install` sets the timer up."
                .into(),
        );
    }
    if cfg!(any(windows, target_os = "macos")) {
        return Some("After a restart the system timer takes runs up once you have logged in, not before.".into());
    }
    (!lingers()).then(|| {
        "After a restart the system timer takes runs up once you have logged in, not before (`loginctl enable-linger` \
         runs it from the start)."
            .into()
    })
}

/// A run that ended waiting for a decision, as it is taken up: its record, its session, and the call allowed once
/// (the first it waits on, whole).
struct Waited {
    run: Run,
    session: String,
    call: String,
}

/// Why a run's question cannot be answered, when it cannot: it is not kept, or it does not wait (it was answered).
fn waiting(dir: &Path, name: &str, id: &str) -> anyhow::Result<Waited> {
    let Some(run) = read(dir, id) else { bail!("that run of {name} is not kept any more") };
    if run.outcome != Outcome::Waiting {
        bail!("that run of {name} waits for no decision now: {}", run.words(now()));
    }
    let Some(session) = run.session.clone() else { bail!("that run of {name} said no session to take up again") };
    let Some(call) = run.calls.first().cloned() else {
        bail!("that run of {name} does not name the call it waits on whole: run it again")
    };
    Ok(Waited { run, session, call })
}

/// The person did not allow the call the run `id` waits on: it is recorded denied (under the schedule's lock, so
/// that it is not taken up meanwhile), and nothing more of it runs. Its record; refused when it does not wait, or
/// while another run of the schedule holds the lock.
pub fn deny(config: &Path, name: &str, id: &str) -> anyhow::Result<Run> {
    if !load(config)?.iter().any(|s| s.name == name) {
        bail!("no schedule {name}");
    }
    let Some(_held) = claim(config, name)? else { bail!("{name} is running now: answer once that run ends") };
    let dir = runs_folder(config, name);
    let w = waiting(&dir, name, id)?;
    let r = Run { outcome: Outcome::Denied, ..w.run };
    record(&dir, &r)?;
    Ok(r)
}

/// What asks this process's runs to stop. From the command line: Ctrl+C, a TERM, its terminal closed (on Windows
/// Ctrl+C or Ctrl+Break). Its `code-arena -p` leads a group of its own, out of their reach, so its runner, which
/// waits for it, passes them on to that group. In the IDE: the IDE ending ([`stop_runs`]). The command line runs one
/// schedule at a time, the IDE several: each `-p` this process started is followed, and none another process did.
struct Stop {
    /// The signal that asked it.
    asked: Option<i32>,
    /// The `-p`s running now.
    pids: Vec<u32>,
    /// The runs begun in this process whose end is not recorded yet.
    runs: usize,
    /// The IDE that started them ends: its TERM is the person's stop.
    by_ide: bool,
}

/// Ctrl+C: the person's own, whatever the computer does.
const INT: i32 = 2;

/// A terminal closed, a connection dropped or a session ended.
const HUP: i32 = 1;

/// The signal a run is stopped with (on Windows its processes are ended).
const TERM: i32 = 15;

/// The signal that ends what did not stop (a run past its time limit that ignored the TERM).
const KILL: i32 = 9;

/// The exit code a run that lasted past its time limit fails with, as `timeout(1)` gives it.
pub const TIMED_OUT: i32 = 124;

static STOP: std::sync::Mutex<Stop> =
    std::sync::Mutex::new(Stop { asked: None, pids: Vec::new(), runs: 0, by_ide: false });

/// Told each time a run's end is recorded.
static RECORDED: std::sync::Condvar = std::sync::Condvar::new();

fn asking() -> std::sync::MutexGuard<'static, Stop> {
    STOP.lock().unwrap_or_else(|e| e.into_inner())
}

/// The signal that asked this process to stop, once one did: no run begins after it.
pub(crate) fn asked() -> Option<i32> {
    asking().asked
}

/// From now on, what asks this process to stop is passed on to the `-p` it runs, and no new run begins. Listened for
/// on the runtime this is called on (none: not listened for).
fn listen() -> std::io::Result<()> {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return Ok(()) };
    #[cfg(unix)]
    for sig in [nix::sys::signal::Signal::SIGINT, nix::sys::signal::Signal::SIGTERM, nix::sys::signal::Signal::SIGHUP] {
        let mut heard = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::from_raw(sig as i32))?;
        rt.spawn(async move {
            while heard.recv().await.is_some() {
                stopped_by(sig as i32);
            }
        });
    }
    #[cfg(windows)]
    {
        // Ctrl+C's number; Ctrl+Break is taken as it.
        const INT: i32 = 2;
        let (mut c, mut b) = (tokio::signal::windows::ctrl_c()?, tokio::signal::windows::ctrl_break()?);
        rt.spawn(async move {
            while c.recv().await.is_some() {
                stopped_by(INT);
            }
        });
        rt.spawn(async move {
            while b.recv().await.is_some() {
                stopped_by(INT);
            }
        });
    }
    Ok(())
}

/// Asked to stop by `sig`: the `-p`s running now are too.
fn stopped_by(sig: i32) {
    let mut s = asking();
    s.asked = Some(sig);
    for pid in &s.pids {
        end_group(*pid, sig);
    }
}

/// The IDE ends (the person's Decision 1): each `-p` it started is asked to stop with a TERM to its group, no run
/// begins after, and the ends of its runs are waited for to be recorded (interrupted), `within` at most. The runs of
/// other processes (the system's timer, `schedule run`) are not followed here, and go on.
pub fn stop_runs(within: std::time::Duration) {
    asking().by_ide = true;
    stopped_by(TERM);
    let s = asking();
    let _ = RECORDED.wait_timeout_while(s, within, |s| s.runs > 0);
}

/// A run begun in this process, counted until its end is recorded (or could not be).
struct Begun;

impl Begun {
    fn new() -> Begun {
        asking().runs += 1;
        Begun
    }
}

impl Drop for Begun {
    fn drop(&mut self) {
        asking().runs -= 1;
        RECORDED.notify_all();
    }
}

/// A started `-p` followed while it runs: asked to stop at once when this process was asked before it began.
fn follow(pid: u32) {
    let mut s = asking();
    s.pids.push(pid);
    if let Some(sig) = s.asked {
        end_group(pid, sig);
    }
}

/// The `-p` ended (and was waited for): no longer followed. Whether this process was asked to stop meanwhile.
fn unfollow(pid: u32) -> bool {
    let mut s = asking();
    s.pids.retain(|p| *p != pid);
    s.asked.is_some()
}

/// `sig` sent to the process group `pid` leads; on Windows its processes ended (Task Manager's End task, as
/// `taskkill` does it), since a new console process group takes no Ctrl+C.
fn end_group(pid: u32, sig: i32) {
    #[cfg(unix)]
    if let (Ok(pid), Ok(sig)) = (i32::try_from(pid), nix::sys::signal::Signal::try_from(sig)) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), sig);
    }
    #[cfg(windows)]
    {
        let _ = sig;
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// A process of its own group (on Windows, a new console process group): stopping a run reaches what it started.
pub(crate) fn own_group(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        std::os::windows::process::CommandExt::creation_flags(cmd, CREATE_NEW_PROCESS_GROUP);
    }
}

/// How a schedule that is looked at starts, if it does: by its time ([`When::Due`]), or because a trigger of its is
/// met ([`When::Triggered`], its words). A trigger is looked at only when the schedule could run (on, not held for its
/// confirmation, not running unless it queues).
pub fn look(config: &Path, s: &Schedule, t: i64) -> Option<When> {
    if s.due(t) {
        return Some(When::Due);
    }
    if let Some(r) = cut_run(config, s, t) {
        return Some(When::Resume(r.id));
    }
    if s.ext.triggers.is_empty() || !s.runnable() || (s.running(t) && s.ext.overlap != Overlap::Queue) {
        return None;
    }
    let met = triggers::met(config, s, t).map(When::Triggered);
    met.or_else(|| issues::met(config, s, t).map(|f| When::Issue(Box::new(f))))
}

/// Leaves a signal for the schedule: its `signal` trigger is met at the next look. Refused when it has none.
pub fn signal(config: &Path, name: &str) -> anyhow::Result<()> {
    let all = load(config)?;
    let s = all.iter().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("no schedule {name}"))?;
    if !s.ext.triggers.iter().any(|t| t == "signal") {
        bail!("{name} has no `signal` trigger: add one with `--on signal`");
    }
    triggers::signal(config, name)?;
    Ok(())
}

/// Runs it, in its folder, as its own session, unless another process runs it now (or, for `When::Due`, it is no
/// longer due when its lock is held): its record is `schedules/NAME/RUN_ID.json`, its output `RUN_ID.log` beside
/// it, and the last KEEP runs are kept. `began` once it is recorded running. Its record, when it ran.
///
/// `When::Again(RUN)` takes up the run RUN that ended waiting for a decision, the person having allowed the first
/// call it waits on once: a new run, as that run's session, in the mode and the folder it ran in (never the
/// schedule's as it is now: a change since widens nothing), told to go on with `--resume SESSION --allow-once CALL`.
/// RUN is recorded allowed, and taken up by this one, once that `-p` says its session goes on, and `began` is called
/// then: a `-p` that does not start leaves RUN waiting, to be answered again. It is refused when RUN no longer waits.
pub fn run(config: &Path, exe: &Path, name: &str, when: When, began: impl FnOnce()) -> anyhow::Result<Option<Run>> {
    let find = || -> anyhow::Result<Schedule> {
        load(config)?.into_iter().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("no schedule {name}"))
    };
    // Looked for before its lock is taken, so that a name that is no schedule's leaves no lock behind.
    let first = find()?;
    // A run due while the one before it runs still waits for it, when its schedule queues them.
    let mut queued = false;
    let _held = match claim(config, name)? {
        Some(held) => held,
        None if matches!(when, When::Due | When::Triggered(_) | When::Issue(_))
            && first.ext.overlap == Overlap::Queue =>
        {
            match claim_within(config, name, QUEUE_WAIT)? {
                Some(held) => {
                    queued = true;
                    held
                }
                None => return Ok(None),
            }
        }
        None => return Ok(None),
    };
    let mut s = find()?;
    // Its newest record, though it began before the schedule was added: a `-p` of a schedule removed and added again
    // may run on, and the new one is not run beside it.
    if let Some(r) = last(config, name).filter(|r| r.outcome == Outcome::Running) {
        if settle(config, name, &r) {
            return Ok(None);
        }
        s.last = s.since_added(last(config, name));
    }
    let t = now();
    if matches!(when, When::Due | When::Triggered(_)) {
        // A run that waited its turn is due still: the earlier run ended, which put its next time ahead.
        if matches!(when, When::Triggered(_)) {
            // A run that waits for the machine leaves its trigger unspent.
            if let Some(Unmet { why, waits: true }) = s.machine_unmet(&conditions::System) {
                wait_write(config, name, t, &why);
                return Ok(None);
            }
            // Its trigger, looked at again: spent by the one that starts the run.
            if !s.runnable()
                || (s.running(t) && s.ext.overlap != Overlap::Queue)
                || triggers::take(config, &s, t).is_none()
            {
                return Ok(None);
            }
        } else if queued {
            if !s.runnable() {
                return Ok(None);
            }
        } else if !s.due(t) {
            return Ok(None);
        } else if s.ext.catch_up == CatchUp::Skip && t - s.next() > LATE_AFTER {
            skip_write(config, name, t, "its time passed while nothing ran it, and it does not catch up");
            return Ok(None);
        }
        if unmet_noted(config, name, t, s.unmet_with(t, &conditions::System)) {
            return Ok(None);
        }
    }
    // Looked at again under the lock, so that two processes take it up once. A condition that does not hold now
    // leaves it for a later look.
    let cut = match &when {
        When::Resume(id) => {
            let Some(r) =
                cut_run(config, &s, t).filter(|r| r.id == *id && s.unmet_with(t, &conditions::System).is_none())
            else {
                return Ok(None);
            };
            Some(r)
        }
        _ => None,
    };
    let given = match &when {
        When::Issue(f) => match issues::take(config, &s, f, t)? {
            Some(g) => Some(g),
            None => return Ok(None),
        },
        When::Data(g) => Some(g.clone()),
        // What the run cut off was given, for the one that takes it up.
        When::Resume(id) => given::kept(&runs_folder(config, name), id)?,
        _ => None,
    };
    let dir = runs_folder(config, name);
    // Read under the lock, so that an answer given twice takes it up once.
    let waited = match &when {
        When::Again(id) => Some(waiting(&dir, name, id)?),
        _ => None,
    };
    std::fs::create_dir_all(&dir)?;
    // Before it is confirmed, a schedule that asked for a dry first run runs in plan mode, however it is run.
    let dry = waited.is_none() && s.ext.dry_first && !s.ext.confirmed;
    let tries = if waited.is_some() { 1 } else { 1 + s.ext.retries.min(MAX_RETRIES) };
    let mut began = Some(began);
    let mut begin = || {
        if let Some(b) = began.take() {
            b();
        }
    };
    let mut done = None;
    for n in 1..=tries {
        if n > 1 {
            // Waits its delay; not for a program asked to stop, or a schedule turned off or removed meanwhile.
            let end = std::time::Instant::now() + std::time::Duration::from_secs(s.ext.retry_delay);
            while std::time::Instant::now() < end && asked().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            match find() {
                Ok(fresh) if asked().is_none() && !fresh.off => s = Schedule { last: s.last.clone(), ..fresh },
                _ => break,
            }
        }
        let r = attempt(config, exe, &s, &dir, (waited.as_ref(), cut.as_ref()), (n, dry, given.as_ref()), &mut begin)?;
        let retry = matches!(r.outcome, Outcome::Failed { .. });
        done = Some(r);
        if !retry {
            break;
        }
        s.last = done.clone();
    }
    // What its own run changed is no trigger of its; then what its schedule does after a run.
    if let Some(r) = done.as_mut() {
        triggers::settle(config, &s, now());
        if matches!(r.outcome, Outcome::Ok | Outcome::Failed { .. } | Outcome::Denied) && !s.ext.actions.is_empty() {
            let said = actions::perform(&actions::After { config, exe, schedule: &s, run: r });
            if !said.is_empty() {
                use std::io::Write as _;
                if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(&r.log) {
                    let _ = writeln!(log, "\nAfter the run:\n  {}", said.join("\n  "));
                }
                r.acted = said;
                let _ = record(&dir, r);
            }
        }
    }
    prune(&dir);
    // A program asked to stop ends now.
    if let Some(r) = done.as_ref().filter(|r| !r.dry && asked().is_none()) {
        tell(config, r, t);
    }
    Ok(done)
}

/// A notice to the person of how a run ended (`push`), its tries together since `began`; none of one that was stopped.
fn tell(config: &Path, r: &Run, began: i64) {
    use crate::push::What;
    let what = match r.outcome {
        Outcome::Ok => What::Done,
        Outcome::Failed { .. } | Outcome::Denied => What::Failed,
        Outcome::Waiting => What::Waits,
        _ => return,
    };
    let settings = ca_settings::Settings::load(&config.join("settings.json"), None, ca_settings::Env::from_process());
    let sender = crate::push::Sender::of(&settings, config, r.folder.as_deref().unwrap_or(Path::new("")), false);
    let took = std::time::Duration::from_secs((r.ended.unwrap_or_else(now) - began).max(0) as u64);
    let _ = crate::push::tell_last(sender, Some(what), took);
}

/// One run of `s`, recorded: its record is written running and again when it ends. `try` is which try it is (1 is the
/// first), whether it is a dry run, and what it is given besides its prompt.
fn attempt(
    config: &Path,
    exe: &Path,
    s: &Schedule,
    dir: &Path,
    (waited, cut): (Option<&Waited>, Option<&Run>),
    (n, dry, given): (u32, bool, Option<&given::Given>),
    begin: &mut dyn FnMut(),
) -> anyhow::Result<Run> {
    let id = run_id(dir);
    // Its words, with the variables of its prompt filled in (the output of the run before it, when it names it).
    let prompt = if templates::uses_variables(&s.prompt) {
        let previous = last(config, &s.name).and_then(|p| templates::summary(&std::fs::read_to_string(p.log).ok()?));
        templates::expand(&s.prompt, &templates::Context { folder: &s.folder, now: chrono::Local::now(), previous })
    } else {
        s.prompt.clone()
    };
    // After them: no name in it is a variable.
    let prompt = given.map_or(prompt.clone(), |g| g.after(&prompt));
    // A run taken up keeps the mode, folder and tools it began with: a change since widens nothing.
    let before_it = waited.map(|w| &w.run).or(cut);
    let mode = match (before_it, dry) {
        (Some(run), _) => run.mode.clone().unwrap_or_else(|| s.mode.clone()),
        (None, true) => "plan".to_string(),
        (None, false) => s.mode.clone(),
    };
    let mut r = Run {
        runner: Proc::of(std::process::id()),
        pid: None,
        started: now(),
        ended: None,
        outcome: Outcome::Running,
        // One cut off with nothing in its session begins again from its prompt.
        session: waited
            .map(|w| w.session.clone())
            .or_else(|| cut.and_then(|r| r.session.clone()).filter(|s| !history::is_empty(config, s))),
        log: dir.join(format!("{id}.log")),
        question: None,
        mode: Some(mode),
        folder: Some(before_it.and_then(|r| r.folder.clone()).unwrap_or_else(|| s.folder.clone())),
        calls: vec![],
        taken_up: before_it.map(|r| r.id.clone()),
        attempt: (s.ext.retries > 0).then_some(n),
        dry,
        stats: None,
        acted: vec![],
        tools: before_it.map_or_else(|| s.ext.tools.clone(), |r| r.tools.clone()),
        answer: None,
        cut: false,
        id,
    };
    let _begun = Begun::new();
    // Before its record: one that is cut off before it said its session is taken up with it.
    if let Some(g) = given {
        g.keep(dir, &r.id)?;
    }
    record(dir, &r)?;
    if let Some(g) = given {
        let _ = std::fs::write(&r.log, format!("{}\n\n", g.why));
    }
    if waited.is_none() && n == 1 {
        begin();
    }
    // Recorded running: from here on, whatever happens, how it ended is recorded.
    let (again, mut allowed) = (waited.map(|w| w.call.as_str()), waited);
    let goes_on = |r: &Run| {
        // Its session goes on: the run it takes up is answered.
        if let Some(w) = allowed.take() {
            let _ = record(dir, &Run { outcome: Outcome::Allowed, taken_up: Some(r.id.clone()), ..w.run.clone() });
            begin();
        }
    };
    let folder = r.folder.clone().unwrap_or_else(|| s.folder.clone());
    let before = history::snapshot(&folder);
    r.outcome = started(exe, s, &prompt, dir, &mut r, again, goes_on).unwrap_or(Outcome::Failed { code: None });
    r.ended = Some(now());
    r.stats = Some(finished_stats(
        config,
        &r,
        before.zip(history::snapshot(&folder)).map(|(b, a)| history::changed(&folder, &b, &a)),
    ));
    record(dir, &r)?;
    let _ = std::fs::remove_file(stop_file(dir, &r.id));
    // Only one that was cut off is taken up with what it was given.
    if !r.cut {
        given::forget(dir, &r.id);
    }
    Ok(r)
}

/// What a run that ended came to: its own result line's numbers, those of its session in the store where they are
/// kept (more exact: its cost and its speed), the files it changed and its summary line.
fn finished_stats(config: &Path, r: &Run, files: Option<u32>) -> history::Stats {
    let mut st = r.stats.clone().unwrap_or_default();
    if let Some((prompt, cached, completion, cost, tok_s)) =
        r.session.as_deref().and_then(|s| history::of_session(config, s))
    {
        // A run that takes a session up again adds to the turns of the runs before it: only its own result line counts.
        if r.taken_up.is_none() {
            (st.prompt, st.cached, st.completion) = (prompt, cached, completion);
            st.cost = cost.map(history::Num);
            st.tok_s = tok_s.map(history::Num);
        }
    }
    st.took_ms = st.took_ms.or(r.ended.map(|e| ((e - r.started).max(0) as u64) * 1000));
    st.files = files;
    st.summary = history::summary_line(r.answer.as_deref(), &r.log);
    st
}

/// How long [`stop`] waits for the process that runs a run to record its end.
pub const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The person stops the schedule's run (`id`, or whichever runs): it is asked to stop (`RUN_ID.stop`), and its
/// `code-arena -p`'s group is sent a TERM. The process that runs it records it stopped once its `-p` has ended, and
/// lets its lock go; this waits for that, `within` at most (on every system). When that process has gone, its `-p`
/// is stopped and the run recorded stopped here; a `-p` that cannot be told from a later process given its id (where
/// no start time is known, however long ago it started) is not signalled, the run is not recorded stopped, and it is
/// said. The run's record as it then stands: still running when its runner has
/// not recorded its end within `within`.
pub fn stop(config: &Path, name: &str, id: Option<&str>, within: std::time::Duration) -> anyhow::Result<Run> {
    if !load(config)?.iter().any(|s| s.name == name) {
        bail!("no schedule {name}");
    }
    let dir = runs_folder(config, name);
    let r = last(config, name)
        .filter(|r| id.is_none_or(|id| r.id == id) && r.live(now()))
        .ok_or_else(|| anyhow::anyhow!("{name} is not running"))?;
    std::fs::write(stop_file(&dir, &r.id), "")?;
    // Read again once asked: a `-p` started since has its pid recorded, or finds this asking.
    let r = read(&dir, &r.id).unwrap_or(r);
    let mut held = claim(config, name)?;
    if held.is_none() {
        // Its runner holds the lock, and has not waited for its `-p` yet: that pid is that process still. Unless it is
        // seen to have ended, or its runner has (another holds the lock a moment: a sweep, a stop, a run looking).
        if let Some(p) = r.pid.as_ref().filter(|p| p.alive() != Some(false) && r.runner.alive() != Some(false)) {
            end_group(p.pid, TERM);
        }
        held = claim_within(config, name, within)?;
    }
    let Some(_held) = held else { return Ok(read(&dir, &r.id).unwrap_or(r)) };
    let r = read(&dir, &r.id).unwrap_or(r);
    if r.outcome != Outcome::Running {
        // Its runner recorded how it ended (and took the asking away, unless it ended before it was asked).
        let _ = std::fs::remove_file(stop_file(&dir, &r.id));
        return Ok(r);
    }
    // Its runner has gone: its `-p`, if it runs on, is stopped here.
    if let Some(p) = &r.pid {
        let untold = || {
            let _ = std::fs::remove_file(stop_file(&dir, &r.id));
            anyhow::anyhow!(
                "{name}'s session (process {}) cannot be told here from another process given its id, so it was not stopped",
                p.pid
            )
        };
        match (p.alive(), p.start.is_some()) {
            (Some(true), true) => end_group(p.pid, TERM),
            (Some(false), _) => {}
            // A process of that id runs, maybe another: it is not signalled, and the run is not said to be stopped.
            (Some(true), false) => return Err(untold()),
            // Processes are not looked at here (Windows): taken to run for STALE_SECS, then to have ended.
            (None, _) if p.may_run(r.started, now()) => return Err(untold()),
            (None, _) => {}
        }
    }
    let r = Run { outcome: Outcome::Stopped, ended: Some(now()), ..r };
    record(&dir, &r)?;
    let _ = std::fs::remove_file(stop_file(&dir, &r.id));
    Ok(r)
}

/// Its `code-arena -p` started, followed to its end (its pid and its session added to its record as they come). How
/// it ended; an error when its log could not be opened (so it did not start). In the mode and the folder its record
/// has; `again`, the call allowed once, as its session taken up again (`-p --resume`), told to go on. `session` once
/// the `-p` has said its session.
fn started(
    exe: &Path,
    s: &Schedule,
    prompt: &str,
    dir: &Path,
    r: &mut Run,
    again: Option<&str>,
    mut session: impl FnMut(&Run),
) -> std::io::Result<Outcome> {
    use std::io::Write as _;
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(&r.log)?;
    let mut cmd = std::process::Command::new(exe);
    let (folder, mode) = (r.folder.as_ref().unwrap_or(&s.folder), r.mode.as_deref().unwrap_or(&s.mode));
    cmd.arg("-C").arg(folder).arg("--mode").arg(mode);
    let feeds = again.is_none() && r.session.is_none() && given::is_given(prompt);
    match (again, &r.session) {
        (Some(call), Some(session)) => {
            cmd.arg("-p").arg(AGAIN).arg("--resume").arg(session).arg("--allow-once").arg(call);
        }
        (None, Some(session)) => {
            cmd.arg("-p").arg(CUT_OFF).arg("--resume").arg(session);
        }
        // What was given goes on its input, not among its arguments.
        _ => {
            cmd.arg("-p").arg(if feeds { "-" } else { prompt });
        }
    }
    if let Some(m) = &s.model {
        cmd.arg("--model").arg(m);
    }
    // The tools it may use; any other is refused in the run's permission layer.
    if !r.tools.is_empty() {
        cmd.arg("--only-tools").arg(r.tools.join(","));
    }
    // What the run came to is told by the schedule, which knows its tries (`push`).
    cmd.arg("--no-notice");
    // Its events come as lines, the first with its session; they are written to its log as words.
    cmd.arg("--output").arg("stream-json");
    cmd.stdin(if feeds { std::process::Stdio::piped() } else { std::process::Stdio::null() });
    cmd.stdout(std::process::Stdio::piped()).stderr(log.try_clone()?);
    own_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = writeln!(log, "{} did not start: {e}", exe.display());
            return Ok(Outcome::Failed { code: None });
        }
    };
    given::feed(&mut child, prompt);
    r.pid = Some(Proc::of(child.id()));
    let _ = record(dir, r);
    follow(child.id());
    // Stopped before its pid was recorded: the one that stopped it could not reach it.
    if stop_asked(dir, &r.id) {
        end_group(child.id(), TERM);
    }
    // A run time limit: past it the run is asked to stop, and ended if it does not.
    let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (done, limit) = std::sync::mpsc::channel::<()>();
    let watcher = (s.ext.timeout > 0).then(|| {
        let (pid, flag, secs) = (child.id(), timed_out.clone(), s.ext.timeout);
        std::thread::spawn(move || {
            use std::sync::mpsc::RecvTimeoutError::Timeout;
            if limit.recv_timeout(std::time::Duration::from_secs(secs)) == Err(Timeout) {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                end_group(pid, TERM);
                if limit.recv_timeout(std::time::Duration::from_secs(10)) == Err(Timeout) {
                    end_group(pid, KILL);
                }
            }
        })
    });
    let mut waiting = Vec::new();
    if let Some(out) = child.stdout.take() {
        let (calls, result) = told_all(out, &mut log, |said| {
            r.session = Some(said.to_string());
            let _ = record(dir, r);
            session(r);
        });
        waiting = calls;
        if let Some(v) = result {
            r.answer = v["result"].as_str().filter(|t| !t.is_empty()).map(str::to_string);
            let n = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
            r.stats = Some(history::Stats {
                took_ms: v["duration_ms"].as_u64(),
                prompt: n("input_tokens"),
                cached: n("cached_tokens"),
                completion: n("output_tokens"),
                ..history::Stats::default()
            });
        }
    }
    let ended = child.wait();
    drop(done);
    if let Some(w) = watcher {
        let _ = w.join();
    }
    let asked = unfollow(child.id());
    // The computer going down stops it as a person would: told apart, so that it is taken up after.
    let (by_signal, by_ide) = {
        let s = asking();
        (s.asked, s.by_ide)
    };
    let timed_out = timed_out.load(std::sync::atomic::Ordering::SeqCst);
    if timed_out {
        let _ = writeln!(log, "\nStopped: it ran longer than its time limit of {}.", interval_words(s.ext.timeout));
    }
    Ok(match ended.ok().map(|st| st.code()) {
        // Stopped by the person, however it then ended.
        _ if stop_asked(dir, &r.id) => Outcome::Stopped,
        // Asked to stop, however it then ended.
        _ if asked => {
            r.cut = by_signal.is_some_and(|s| interrupted_only(s, by_ide, going_down()));
            Outcome::Interrupted
        }
        // Past its time limit, as `timeout` says it.
        _ if timed_out => Outcome::Failed { code: Some(TIMED_OUT) },
        Some(Some(0)) => Outcome::Ok,
        Some(Some(crate::run::NEEDS_DECISION)) => {
            r.question = Some(question(&waiting));
            r.calls = waiting;
            Outcome::Waiting
        }
        // It heard the computer's TERM, or a HUP, before this process did.
        Some(Some(code)) if matches!(code - 128, TERM | HUP) && interrupted_only(code - 128, false, going_down()) => {
            r.cut = true;
            Outcome::Interrupted
        }
        Some(Some(code)) => Outcome::Failed { code: Some(code) },
        // Ended by a signal nobody here sent.
        _ => {
            r.cut = true;
            Outcome::Interrupted
        }
    })
}

/// What a run that takes up one that waited is told (after `-p --allow-once`'s own word on the call allowed).
const AGAIN: &str = "Go on.";

/// What a run that takes up one that was cut off is told.
const CUT_OFF: &str = "(Code Arena: the turn before this was cut off: the computer or the program stopped while this \
                       scheduled run was at work. Calls it made may have taken effect, in part too: look before you \
                       make one of them again. Go on with the task.)";

/// A call as a line shows it: its tool and the first line of its subject, 100 characters of it at most.
pub fn shown_call(call: &str) -> String {
    let (tool, subject) = call.split_once(' ').unwrap_or((call, ""));
    let subject: String = subject.lines().next().unwrap_or("").chars().take(100).collect();
    format!("{tool} {subject}").trim_end().to_string()
}

/// What a run that ended waiting waits to be told: the calls it could not ask about (as `told` gives them).
fn question(calls: &[String]) -> String {
    if calls.is_empty() {
        return "It could not ask, so a call waits for a decision.".into();
    }
    let shown: Vec<String> = calls.iter().map(|c| shown_call(c)).collect();
    format!("It could not ask, so these wait for a decision: {}.", shown.join("; "))
}

/// A run's events (`--output stream-json`'s lines) written to its log as `-p` shows them: its words, each call
/// with the first line of its result, its notices and its error. `session` with the session's id once it is said.
/// A line that is not an event (an error said before the run began) is written as it is. The calls that wait for a
/// decision, each as its tool and its whole subject.
#[cfg(test)]
fn told(out: impl std::io::Read, log: &mut impl std::io::Write, session: impl FnMut(&str)) -> Vec<String> {
    told_all(out, log, session).0
}

/// [`told`], and the run's `result` event as it came (its answer, its usage and how long it took), when there was one.
fn told_all(
    out: impl std::io::Read,
    log: &mut impl std::io::Write,
    mut session: impl FnMut(&str),
) -> (Vec<String>, Option<serde_json::Value>) {
    use std::io::BufRead as _;
    let mut at_start = true;
    let mut calls = Vec::new();
    let mut result = None;
    for line in std::io::BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            let _ = writeln!(log, "{}{line}", if at_start { "" } else { "\n" });
            at_start = true;
            continue;
        };
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let first = |t: String, n: usize| t.lines().next().unwrap_or("").chars().take(n).collect::<String>();
        let said = match v["type"].as_str().unwrap_or("") {
            "start" => {
                session(&s("session"));
                continue;
            }
            "text" => {
                let t = s("text");
                let _ = write!(log, "{t}");
                if !t.is_empty() {
                    at_start = t.ends_with('\n');
                }
                continue;
            }
            "notice" => s("text"),
            "tool_end" => format!("● {} {}\n  └ {}", s("name"), first(s("subject"), 100), first(s("output"), 160)),
            "result" => {
                result = Some(v.clone());
                let mut said = vec![];
                // An error before the session (not signed in) is on stderr, which is this log already.
                if v["is_error"].as_bool() == Some(true) && !v["session"].is_null() {
                    said.push(s("result"));
                }
                if let Some(waiting) = v["needs_decision"].as_array().filter(|w| !w.is_empty()) {
                    said.push(format!(
                        "Waiting for a decision: this run could not ask, so {} call(s) were not run:",
                        waiting.len()
                    ));
                    for w in waiting {
                        // Whole, as `--allow-once` must name it; a line of the log shows its first line.
                        let call =
                            format!("{} {}", w["tool"].as_str().unwrap_or(""), w["subject"].as_str().unwrap_or(""));
                        said.push(format!("  {}", shown_call(&call)));
                        calls.push(call);
                    }
                }
                if said.is_empty() {
                    continue;
                }
                said.join("\n")
            }
            _ => continue,
        };
        let _ = writeln!(log, "{}{said}", if at_start { "" } else { "\n" });
        at_start = true;
    }
    (calls, result)
}

/// `code-arena schedule …`.
/// `data`: the data folder, where the runs that are kept going have their records (`keep_going`).
pub fn command(
    (config, data): (&Path, &Path),
    home: Option<&Path>,
    cwd: &Path,
    args: &[String],
) -> anyhow::Result<i32> {
    use std::io::Write as _;
    let exe = std::env::current_exe().context("this program's own path")?;
    let usage = "code-arena schedule add NAME (--every 2h [--at 09:00] | --cron \"0 9 * * 1-5\" | --template T) [--mode plan|ask|auto-edit|yolo] [--model M] [-C FOLDER] [--only-if COMMAND] [--only-if-changes] [--between 09:00-17:00] [--window \"mon-fri 09:00-17:00\"]… [--holiday 2026-12-25]… [--power ac|battery] [--idle 10m] [--if-unmet skip|wait] [--tools read_file,grep,…] [--retries N] [--retry-delay 5m] [--timeout 30m] [--overlap skip|queue] [--catch-up once|skip] [--dry-first] [--issues-per-hour N] [--on TRIGGER]… [--then WHEN:ACTION[:ARG]]… PROMPT…; --when \"every weekday at 9\" instead of --every/--cron; triggers are files:GLOB, git:commit, git:tag, after:NAME, ci:FILE, issue:LABEL, signal; actions are success|failure|always:run:NAME, prompt:TEXT, write:FILE, notify, webhook:URL, pr[:TITLE], chat; trigger NAME; history NAME [--json]; when WORDS…; templates; confirm NAME; list; run NAME [--data FILE]; stop NAME (or the id of a run kept going, as list shows it); on NAME; off NAME; logs NAME [RUN]; remove NAME; due; install; uninstall";
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] => {
            let all = load(config)?;
            let kept = crate::keep_going::all(data);
            if all.is_empty() && kept.is_empty() {
                println!("No schedules yet. {usage}");
            }
            for s in all {
                println!("{}", s.line());
            }
            for k in &kept {
                println!("{}", crate::keep_going::line(k));
            }
            Ok(0)
        }
        ["add", name, rest @ ..] => {
            let mut every = None;
            let mut at = None;
            let mut cron = None;
            let mut mode = None;
            let mut model = None;
            let mut folder = cwd.to_path_buf();
            let mut prompt = Vec::new();
            let mut ext = Ext::default();
            let mut template = None;
            let mut i = 0;
            while i < rest.len() {
                let next = |i: usize| {
                    rest.get(i + 1).map(|s| s.to_string()).ok_or_else(|| anyhow::anyhow!("{} needs a value", rest[i]))
                };
                match rest[i] {
                    "--every" => {
                        every =
                            Some(interval(&next(i)?).ok_or_else(|| anyhow::anyhow!("--every takes 90s, 30m, 2h, 1d"))?);
                        i += 1;
                    }
                    "--cron" => {
                        let c = next(i)?;
                        cron::Cron::parse(&c).map_err(|e| anyhow::anyhow!("--cron: {e}"))?;
                        cron = Some(c);
                        i += 1;
                    }
                    "--at" => {
                        let a = next(i)?;
                        if hhmm(&a).is_none() {
                            bail!("--at takes a time of day: 09:00");
                        }
                        at = Some(a);
                        i += 1;
                    }
                    "--mode" => {
                        let m = next(i)?;
                        if ca_agent::Mode::parse(&m).is_none() {
                            bail!("--mode is plan, ask, auto-edit or yolo");
                        }
                        mode = Some(m);
                        i += 1;
                    }
                    "--only-if" => {
                        ext.guard = Some(next(i)?);
                        i += 1;
                    }
                    "--only-if-changes" => ext.only_if_changes = true,
                    "--between" => {
                        ext.hours = Some(next(i)?);
                        i += 1;
                    }
                    "--window" => {
                        let w = next(i)?;
                        conditions::Window::parse(&w).map_err(|e| anyhow::anyhow!("--window: {e}"))?;
                        ext.windows.push(w);
                        i += 1;
                    }
                    "--holiday" => {
                        let h = next(i)?;
                        conditions::Holiday::parse(&h).map_err(|e| anyhow::anyhow!("--holiday: {e}"))?;
                        ext.holidays.push(h);
                        i += 1;
                    }
                    "--power" => {
                        ext.power = Some(
                            conditions::Power::parse(&next(i)?)
                                .ok_or_else(|| anyhow::anyhow!("--power is ac or battery"))?,
                        );
                        i += 1;
                    }
                    "--idle" => {
                        ext.idle = seconds(&next(i)?).ok_or_else(|| anyhow::anyhow!("--idle takes 10m, 1h"))?;
                        i += 1;
                    }
                    "--if-unmet" => {
                        ext.if_unmet = match next(i)?.as_str() {
                            "skip" => IfUnmet::Skip,
                            "wait" => IfUnmet::Wait,
                            _ => bail!("--if-unmet is skip or wait"),
                        };
                        i += 1;
                    }
                    "--tools" => {
                        ext.tools
                            .extend(next(i)?.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string));
                        i += 1;
                    }
                    "--retries" => {
                        ext.retries = next(i)?.parse().map_err(|_| anyhow::anyhow!("--retries takes a number"))?;
                        i += 1;
                    }
                    "--retry-delay" => {
                        ext.retry_delay =
                            seconds(&next(i)?).ok_or_else(|| anyhow::anyhow!("--retry-delay takes 30s, 5m, 1h"))?;
                        i += 1;
                    }
                    "--timeout" => {
                        ext.timeout =
                            seconds(&next(i)?).ok_or_else(|| anyhow::anyhow!("--timeout takes 30s, 5m, 1h"))?;
                        i += 1;
                    }
                    "--overlap" => {
                        ext.overlap = match next(i)?.as_str() {
                            "skip" => Overlap::Skip,
                            "queue" => Overlap::Queue,
                            _ => bail!("--overlap is skip or queue"),
                        };
                        i += 1;
                    }
                    "--catch-up" => {
                        ext.catch_up = match next(i)?.as_str() {
                            "once" => CatchUp::Once,
                            "skip" => CatchUp::Skip,
                            _ => bail!("--catch-up is once or skip"),
                        };
                        i += 1;
                    }
                    "--dry-first" => ext.dry_first = true,
                    "--issues-per-hour" => {
                        let n = next(i)?.parse().ok().filter(|n| (1..=issues::MOST_HOURLY).contains(n));
                        ext.issues_per_hour = n.ok_or_else(|| {
                            anyhow::anyhow!("--issues-per-hour takes a number from 1 to {}", issues::MOST_HOURLY)
                        })?;
                        i += 1;
                    }
                    "--on" => {
                        let t = next(i)?;
                        triggers::Trigger::parse(&t).map_err(|e| anyhow::anyhow!("--on: {e}"))?;
                        ext.triggers.push(t);
                        i += 1;
                    }
                    "--then" => {
                        ext.actions
                            .push(actions::Action::parse(&next(i)?).map_err(|e| anyhow::anyhow!("--then: {e}"))?);
                        i += 1;
                    }
                    "--when" => {
                        cron = Some(words::parse(&next(i)?).map_err(|e| anyhow::anyhow!("--when: {e}"))?.cron);
                        i += 1;
                    }
                    "--template" => {
                        let t = next(i)?;
                        template = Some(templates::find(&t).ok_or_else(|| {
                            let names: Vec<&str> = templates::TEMPLATES.iter().map(|t| t.name).collect();
                            anyhow::anyhow!("no template {t}; the templates: {}", names.join(", "))
                        })?);
                        i += 1;
                    }
                    "--model" => {
                        model = Some(next(i)?);
                        i += 1;
                    }
                    "-C" | "--cd" => {
                        folder = PathBuf::from(next(i)?);
                        i += 1;
                    }
                    w => prompt.push(w),
                }
                i += 1;
            }
            if cron.is_some() && (every.is_some() || at.is_some()) {
                bail!("--cron stands for --every and --at: give it alone");
            }
            let mut prompt = prompt.join(" ");
            // A template gives what the person did not: its timing, its mode, its condition; its prompt comes first.
            if let Some(t) = template {
                if every.is_none() && cron.is_none() && at.is_none() {
                    let Timing::Cron(c) = t.timing;
                    cron = Some(c.to_string());
                }
                mode = mode.or_else(|| Some(t.mode.to_string()));
                ext.only_if_changes |= t.only_if_changes;
                prompt = if prompt.is_empty() { t.prompt.to_string() } else { format!("{}\n\n{prompt}", t.prompt) };
            }
            let Some(every) = every.or(cron.as_ref().map(|_| 60)).or((!ext.triggers.is_empty()).then_some(0)) else {
                bail!("how often: --every 2h, --cron \"0 9 * * 1-5\", --when \"every weekday at 9\", or --on a trigger")
            };
            if prompt.is_empty() {
                bail!("what it does: the prompt, after the options");
            }
            let mut all = load(config)?;
            let s = checked(
                &all,
                New {
                    name: name.to_string(),
                    prompt,
                    folder,
                    every,
                    at,
                    cron,
                    mode: mode.unwrap_or_default(),
                    model,
                    ext: Some(ext),
                },
                false,
            )?;
            println!("Added: {}", s.line());
            let (dry, issues) = (s.ext.dry_first, issues::added(&s));
            all.push(s);
            save(config, &all)?;
            if let Some(said) = issues {
                println!("{said}");
            }
            if dry {
                println!(
                    "Its first run is a dry run (plan mode): run it with `code-arena schedule run {name}` or let the timer, read its output with `logs {name}`, then `code-arena schedule confirm {name}` lets it run for real."
                );
            }
            println!(
                "It runs when `code-arena schedule due` runs: `code-arena schedule install` sets a timer of the system's for it."
            );
            if let Some(words) = timer_words(home) {
                println!("{words}");
            }
            Ok(0)
        }
        ["templates"] => {
            for t in &templates::TEMPLATES {
                let Timing::Cron(c) = t.timing;
                println!("{}  cron \"{c}\"  {}  {}", t.name, t.mode, t.about);
            }
            println!(
                "Start one with `code-arena schedule add NAME --template T [-C FOLDER]`. Prompts may name {}.",
                templates::VARIABLES.iter().map(|v| format!("{{{v}}}")).collect::<Vec<_>>().join(", ")
            );
            Ok(0)
        }
        ["trigger", name] => {
            signal(config, name)?;
            // Not left to the next look of a timer: a `due` of its own starts the run now, apart from this command.
            let mut cmd = std::process::Command::new(&exe);
            cmd.args(["schedule", "due", ONLY_SCHEDULES])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            own_group(&mut cmd);
            match cmd.spawn() {
                Ok(_) => println!("Signalled {name}: it starts now if it can (see `code-arena schedule logs {name}`)."),
                Err(e) => println!("Signalled {name}: it starts at the next look of the IDE or the timer ({e})."),
            }
            Ok(0)
        }
        ["history", name, rest @ ..] if rest.len() <= 1 && rest.first().is_none_or(|a| *a == "--json") => {
            let s = load(config)?
                .into_iter()
                .find(|s| s.name == *name)
                .ok_or_else(|| anyhow::anyhow!("no schedule {name}"))?;
            let kept: Vec<Run> = runs(config, name).into_iter().filter(|r| r.started >= s.added).collect();
            if rest.is_empty() {
                print!("{}", history::render(name, &kept, now()));
            } else {
                println!("{}", history::json(&kept, now()));
            }
            Ok(0)
        }
        ["when", text @ ..] if !text.is_empty() => {
            let said = words::parse(&text.join(" ")).map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("{}  (cron \"{}\")", said.words, said.cron);
            for t in words::next_times(&said.cron, now(), 3).map_err(|e| anyhow::anyhow!("{e}"))? {
                println!(
                    "  next: {}",
                    chrono::DateTime::from_timestamp(t, 0)
                        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default()
                );
            }
            Ok(0)
        }
        ["confirm", name] => {
            let s = confirm(config, name)?;
            println!("Confirmed: {}", s.line());
            Ok(0)
        }
        [on @ ("on" | "off"), name] => {
            let s = turn(config, name, *on == "on")?;
            println!("{}: {}", if s.off { "Off" } else { "On" }, s.line());
            if s.off {
                println!("It does not run when due; `code-arena schedule run {name}` runs it still.");
            }
            Ok(0)
        }
        ["logs", name, run @ ..] if run.len() <= 1 => {
            let s = load(config)?
                .into_iter()
                .find(|s| s.name == *name)
                .ok_or_else(|| anyhow::anyhow!("no schedule {name}"))?;
            let kept: Vec<Run> = runs(config, name).into_iter().filter(|r| r.started >= s.added).collect();
            let r = match run.first() {
                None => kept.last().ok_or_else(|| anyhow::anyhow!("{name} has not run yet"))?,
                Some(id) => kept.iter().find(|r| r.id == *id).ok_or_else(|| {
                    let ids: Vec<&str> = kept.iter().map(|r| r.id.as_str()).collect();
                    anyhow::anyhow!("{name} has no run {id}; the runs kept: {}", ids.join(", "))
                })?,
            };
            // Which run it is, apart from its output (which may be piped on).
            eprintln!("{name}, run {} ({}): {}", r.id, r.words(now()), r.log.display());
            let mut log = std::fs::File::open(&r.log).with_context(|| format!("its output {}", r.log.display()))?;
            std::io::copy(&mut log, &mut std::io::stdout().lock())?;
            Ok(0)
        }
        ["remove", name] => {
            let mut all = load(config)?;
            let before = all.len();
            all.retain(|s| s.name != *name);
            if all.len() == before {
                bail!("no schedule {name}");
            }
            save(config, &all)?;
            println!("Removed {name}.");
            Ok(0)
        }
        ["run", name, data @ ..] if matches!(data, [] | ["--data", _]) => {
            let when = match data {
                [_, file] => When::Data(given::data(file)?),
                _ => When::Now,
            };
            listen().context("listening for Ctrl+C")?;
            let Some(r) = run(config, &exe, name, when, || {})? else { bail!("{name} is running now") };
            // Its terminal may be gone (closed: what asked it to stop).
            let _ = writeln!(std::io::stdout(), "{name}: {} (its output: {})", r.words(now()), r.log.display());
            if let Some(sig) = asked() {
                return Ok(128 + sig);
            }
            Ok(match r.outcome {
                Outcome::Ok => 0,
                Outcome::Failed { code: Some(c) } if c != 0 => c,
                Outcome::Waiting => crate::run::NEEDS_DECISION,
                _ => 1,
            })
        }
        ["stop", id] if load(config)?.iter().all(|s| s.name != *id) && crate::keep_going::is_id(id) => {
            let said = crate::keep_going::stop(data, id).ok_or_else(|| anyhow::anyhow!("no run {id} is kept going"))?;
            println!("{said}");
            Ok(0)
        }
        ["stop", name] => {
            let r = stop(config, name, None, STOP_WAIT)?;
            if r.outcome == Outcome::Running {
                println!("{name} was asked to stop, and runs still (its output: {}).", r.log.display());
                return Ok(1);
            }
            println!("{name}: {} (its output: {})", r.words(now()), r.log.display());
            Ok(0)
        }
        ["due", rest @ ..] if rest.is_empty() || rest == [ONLY_SCHEDULES] => {
            listen().context("listening for Ctrl+C")?;
            let mut going: Vec<(String, std::process::Child)> = Vec::new();
            loop {
                // The runs that died with their parent (the machine went down): each is given one, beside the schedules.
                if rest.is_empty() {
                    going.extend(take_up_dead(data, &exe));
                }
                let looked = due(config, &exe);
                if going.is_empty() {
                    looked?;
                    break;
                }
                if let Err(e) = looked {
                    eprintln!("{e:#}");
                }
                // The system's timer calls this again once it has ended, not before. So while a run it took up goes
                // on, which may be for days, it looks at the schedules itself, as often as the timer would.
                wait_for(data, &mut going, DUE_EVERY);
                if going.is_empty() {
                    break;
                }
            }
            Ok(asked().map_or(0, |sig| 128 + sig))
        }
        ["install"] => install(home, &exe),
        ["uninstall"] => uninstall(home),
        _ => {
            eprintln!("{usage}");
            Ok(2)
        }
    }
}

/// With `due`: the schedules alone. What a trigger starts is no timer of the person's, so it takes up no run that died.
const ONLY_SCHEDULES: &str = "--only-schedules";

/// How often the system's timer calls `schedule due`.
const DUE_EVERY: std::time::Duration = std::time::Duration::from_secs(300);

/// The runs that are kept going and died with their parent, each given one of its own: their ids, and those parents.
fn take_up_dead(data: &Path, exe: &Path) -> Vec<(String, std::process::Child)> {
    let mut going = Vec::new();
    for g in crate::keep_going::dead(data) {
        if asked().is_some() {
            break;
        }
        match crate::keep_going::give_parent(&g, exe) {
            Ok(child) => {
                // Asked to stop, this process passes it on; on Windows that would end the parent before it could say
                // that the run was stopped, so it is asked in its own way there (`wait_for`).
                if !cfg!(windows) {
                    follow(child.id());
                }
                let log = crate::keep_going::log_file(&g);
                println!("{}: it died, and is taken up again (its output: {}).", g.record.id, log.display());
                going.push((g.record.id, child));
            }
            Err(e) => eprintln!("{}: {e:#}", g.record.id),
        }
    }
    going
}

/// Waits until the runs taken up have ended, `most` at most: those that go on are left in `going`.
fn wait_for(data: &Path, going: &mut Vec<(String, std::process::Child)>, most: std::time::Duration) {
    let by = std::time::Instant::now() + most;
    let mut told = false;
    while !going.is_empty() && std::time::Instant::now() < by {
        if cfg!(windows) && !told && asked().is_some() {
            told = true;
            for (id, _) in going.iter() {
                let _ = crate::keep_going::stop(data, id);
            }
        }
        going.retain_mut(|(_, c)| {
            let runs = matches!(c.try_wait(), Ok(None));
            if !runs {
                unfollow(c.id());
            }
            runs
        });
        std::thread::sleep(CLAIM_EVERY);
    }
}

/// The schedules that are due now, run one after the other.
fn due(config: &Path, exe: &Path) -> anyhow::Result<()> {
    use std::io::Write as _;
    sweep(config);
    let settings = ca_settings::Settings::load(&config.join("settings.json"), None, ca_settings::Env::from_process());
    crate::push::send_kept(&settings, config);
    let t = now();
    let mut ran = 0;
    for (s, how) in load(config)?.into_iter().filter_map(|s| look(config, &s, t).map(|w| (s, w))) {
        // Asked to stop: none of the others begins.
        if asked().is_some() {
            break;
        }
        match run(config, exe, &s.name, how, || {}) {
            Ok(Some(_)) => ran += 1,
            // Not run because a condition did not hold, or its time passed: said.
            Ok(None) => {
                if let Some(k) = skip_read(config, &s.name).filter(|k| k.at >= t) {
                    println!("{}: not run: {}.", s.name, k.why);
                } else if let Some(k) = wait_read(config, &s.name).filter(|k| k.at >= t) {
                    println!("{}: waiting: {}.", s.name, k.why);
                }
            }
            Err(e) => eprintln!("{}: {e:#}", s.name),
        }
    }
    for s in load(config)?.iter().filter(|s| !s.off) {
        if let Some(k) = issues::said(config, s, t).filter(|k| k.at >= t) {
            println!("{}: {}.", s.name, k.why);
        }
    }
    if ran > 0 {
        let _ = writeln!(std::io::stdout(), "{ran} schedule(s) ran.");
    }
    Ok(())
}

/// A timer of the system's that runs `code-arena schedule due` every 5 minutes. On Linux and macOS its files are
/// written and the command that starts it said; on Windows Task Scheduler makes the task.
fn install(home: Option<&Path>, exe: &Path) -> anyhow::Result<i32> {
    let exe = exe.display().to_string();
    if cfg!(windows) {
        let ok = std::process::Command::new("schtasks")
            .args([
                "/Create",
                "/F",
                "/SC",
                "MINUTE",
                "/MO",
                "5",
                "/TN",
                "Code Arena schedules",
                "/TR",
                &format!("\"{exe}\" schedule due"),
            ])
            .status()
            .is_ok_and(|s| s.success());
        println!(
            "{}",
            if ok {
                "Task Scheduler runs \"code-arena schedule due\" every 5 minutes (task \"Code Arena schedules\")."
            } else {
                "schtasks did not make the task."
            }
        );
        return Ok(if ok { 0 } else { 1 });
    }
    let home = home.ok_or_else(|| anyhow::anyhow!("no home folder to write the timer into"))?;
    if cfg!(target_os = "macos") {
        let plist = home.join("Library/LaunchAgents/dev.code-arena.schedules.plist");
        std::fs::create_dir_all(plist.parent().unwrap_or(home))?;
        let esc = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        std::fs::write(
            &plist,
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>Label</key><string>dev.code-arena.schedules</string>\n  <key>ProgramArguments</key><array><string>{esc}</string><string>schedule</string><string>due</string></array>\n  <key>StartInterval</key><integer>300</integer>\n</dict></plist>\n"
            ),
        )?;
        println!("Written {}. Load it: launchctl load {}", plist.display(), plist.display());
        return Ok(0);
    }
    let units = home.join(".config/systemd/user");
    std::fs::create_dir_all(&units)?;
    std::fs::write(
        units.join("code-arena-schedules.service"),
        format!(
            "[Unit]\nDescription=Code Arena's schedules: those due now\n\n[Service]\nType=oneshot\nExecStart=\"{exe}\" schedule due\n"
        ),
    )?;
    std::fs::write(
        units.join("code-arena-schedules.timer"),
        "[Unit]\nDescription=Code Arena's schedules, every 5 minutes\n\n[Timer]\nOnBootSec=2min\nOnUnitActiveSec=5min\n\n[Install]\nWantedBy=timers.target\n",
    )?;
    println!(
        "Written {0}/code-arena-schedules.timer and .service. Start it: systemctl --user daemon-reload && systemctl --user enable --now code-arena-schedules.timer",
        units.display()
    );
    Ok(0)
}

fn uninstall(home: Option<&Path>) -> anyhow::Result<i32> {
    if cfg!(windows) {
        let ok = std::process::Command::new("schtasks")
            .args(["/Delete", "/F", "/TN", "Code Arena schedules"])
            .status()
            .is_ok_and(|s| s.success());
        return Ok(if ok { 0 } else { 1 });
    }
    let home = home.ok_or_else(|| anyhow::anyhow!("no home folder"))?;
    for f in [
        home.join("Library/LaunchAgents/dev.code-arena.schedules.plist"),
        home.join(".config/systemd/user/code-arena-schedules.timer"),
        home.join(".config/systemd/user/code-arena-schedules.service"),
    ] {
        if f.exists() {
            std::fs::remove_file(&f)?;
            println!("Removed {}.", f.display());
        }
    }
    println!("On Linux, stop it too: systemctl --user disable --now code-arena-schedules.timer");
    Ok(0)
}

#[cfg(test)]
mod second;

#[cfg(test)]
mod tests {
    use super::*;

    fn s(every: u64, at: Option<&str>, added: i64) -> Schedule {
        Schedule {
            name: "n".into(),
            prompt: "p".into(),
            folder: "/r".into(),
            every,
            at: at.map(str::to_string),
            cron: None,
            mode: "plan".into(),
            model: None,
            added,
            off: false,
            ext: Ext::default(),
            last: None,
        }
    }

    /// A run marked running since `started`, by `runner`, its `-p` not started.
    fn running(runner: Proc, started: i64, log: PathBuf) -> Run {
        Run {
            id: "r".into(),
            runner,
            pid: None,
            started,
            ended: None,
            outcome: Outcome::Running,
            session: None,
            log,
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
        }
    }

    /// No process has this id.
    const GONE: Proc = Proc { pid: u32::MAX, start: None };

    #[test]
    fn an_older_file_without_off_still_loads_and_off_is_never_due() {
        let old = r#"[{"name":"n","prompt":"p","folder":"/r","every":3600,"mode":"plan","added":1000}]"#;
        let all: Vec<Schedule> = serde_json::from_str(old).expect("old file");
        assert!(!all[0].off);
        assert!(!serde_json::to_string(&all[0]).expect("json").contains("off"), "on is not written");
        let mut x = all[0].clone();
        x.off = true;
        assert!(!x.due(1000 + 7200));
    }

    #[test]
    fn a_new_one_is_checked() {
        let dir = tempfile::tempdir().expect("dir");
        let n = |name: &str, every: u64, at: Option<&str>, mode: &str, prompt: &str| New {
            name: name.into(),
            prompt: prompt.into(),
            folder: dir.path().into(),
            every,
            at: at.map(str::to_string),
            cron: None,
            mode: mode.into(),
            model: None,
            ext: None,
        };
        let ok = checked(&[], n(" nightly ", 86_400, Some("09:00"), "plan", " tests "), false).expect("ok");
        assert_eq!((ok.name.as_str(), ok.prompt.as_str(), ok.at.as_deref()), ("nightly", "tests", Some("09:00")));
        for (bad, why) in [
            (n("", 3600, None, "plan", "p"), "name"),
            (n("../x", 3600, None, "plan", "p"), "/"),
            (n(".x", 3600, None, "plan", "p"), "dot"),
            (n("x.lock", 3600, None, "plan", "p"), ".lock"),
            (n("x", 30, None, "plan", "p"), "minute"),
            (n("x", 86_400, Some("25:00"), "plan", "p"), "09:00"),
            (n("x", 3600, None, "fast", "p"), "mode"),
            (n("x", 3600, None, "plan", " "), "prompt"),
        ] {
            let e = checked(&[], bad, false).expect_err(why).to_string();
            assert!(e.contains(why), "{e}");
        }
        assert!(
            checked(&[ok], n("nightly", 3600, None, "plan", "p"), false)
                .expect_err("twice")
                .to_string()
                .contains("already")
        );
    }

    #[test]
    fn a_change_keeps_when_it_was_added_and_whether_it_is_off_and_needs_the_schedule_there() {
        let dir = tempfile::tempdir().expect("dir");
        let n = |name: &str, every: u64, mode: &str| New {
            name: name.into(),
            prompt: "Look again.".into(),
            folder: dir.path().into(),
            every,
            at: None,
            cron: None,
            mode: mode.into(),
            model: None,
            ext: None,
        };
        let was = Schedule { off: true, folder: dir.path().into(), ..s(86_400, Some("09:00"), 1000) };
        let all = [was.clone()];
        let changed = checked(&all, n("n", 7200, "auto-edit"), true).expect("changed");
        assert_eq!((changed.every, changed.mode.as_str(), changed.at.as_deref()), (7200, "auto-edit", None));
        assert_eq!((changed.added, changed.off), (1000, true), "its runs stay its own, and it stays off");
        assert!(checked(&all, n("other", 7200, "plan"), true).expect_err("none").to_string().contains("no schedule"));
        assert!(checked(&all, n("n", 30, "plan"), true).expect_err("checked").to_string().contains("minute"));
        let config = tempfile::tempdir().expect("config");
        save(config.path(), &all).expect("save");
        assert!(!turn(config.path(), "n", true).expect("on").off);
        assert!(!load(config.path()).expect("load")[0].off, "saved");
        assert!(turn(config.path(), "n", false).expect("off").off);
        assert!(turn(config.path(), "x", true).expect_err("none").to_string().contains("no schedule x"));
    }

    #[test]
    fn a_cron_is_kept_beside_the_interval_and_an_older_file_has_none() {
        let old = r#"[{"name":"n","prompt":"p","folder":"/r","every":3600,"at":"09:00","mode":"plan","added":1000}]"#;
        let all: Vec<Schedule> = serde_json::from_str(old).expect("old file");
        assert_eq!(all[0].cron, None);
        assert!(!serde_json::to_string(&all[0]).expect("json").contains("cron"), "none is not written");
        assert_eq!(all[0].timing(), "every 1h at 09:00");

        let dir = tempfile::tempdir().expect("dir");
        let n = |every: u64, at: Option<&str>, cron: Option<&str>| New {
            name: "weekdays".into(),
            prompt: "Look.".into(),
            folder: dir.path().into(),
            every,
            at: at.map(str::to_string),
            cron: cron.map(str::to_string),
            mode: "plan".into(),
            model: None,
            ext: None,
        };
        let c = checked(&[], n(0, None, Some("  0  9 * *   1-5 ")), false).expect("cron");
        assert_eq!((c.every, c.cron.as_deref(), c.at.as_deref()), (60, Some("0 9 * * 1-5"), None));
        assert_eq!(c.timing(), "cron \"0 9 * * 1-5\"");
        assert!(c.line().contains("cron \"0 9 * * 1-5\"") && c.line().contains("next "), "{}", c.line());
        let json = serde_json::to_string(&c).expect("json");
        assert!(json.contains(r#""cron":"0 9 * * 1-5""#), "{json}");
        assert_eq!(serde_json::from_str::<Schedule>(&json).expect("back"), c);
        checked(&[], n(60, None, Some("*/5 * * * *")), false).expect("a minute's every is the cron's own");
        for (bad, says) in [
            (n(0, None, Some("0 25 * * *")), "cron field 2 (hour): 25 is out of 0-23"),
            (n(0, None, Some("0 9 * *")), "five fields"),
            (n(0, None, Some("0 0 31 2 *")), "never comes"),
            (n(3600, None, Some("0 9 * * *")), "alone"),
            (n(0, Some("09:00"), Some("0 9 * * *")), "alone"),
        ] {
            let e = checked(&[], bad, false).expect_err(says).to_string();
            assert!(e.contains(says), "{e}");
        }
        // An empty cron is none: the interval counts.
        assert_eq!(checked(&[], n(7200, None, Some("  ")), false).expect("interval").cron, None);
    }

    #[test]
    fn a_cron_schedule_is_due_when_a_time_of_its_came_after_its_last_run() {
        let at = |h: u32, m: u32| {
            use chrono::TimeZone as _;
            chrono::Local.with_ymd_and_hms(2026, 12, 17, h, m, 0).earliest().expect("local time").timestamp()
        };
        let c = Schedule { cron: Some("0 9 * * *".into()), every: 60, ..s(60, None, at(8, 0)) };
        assert_eq!(c.next(), at(9, 0));
        assert!(!c.due(at(8, 59)) && c.due(at(9, 0)) && c.due(at(9, 4)), "run by the timer's next look");
        // Run at 9:04 (the timer's look): the next is tomorrow's, so it is not run again at 9:05.
        let mut ran = c.clone();
        ran.last =
            Some(Run { started: at(9, 4), ..running(Proc { pid: u32::MAX, start: Some(1) }, at(9, 4), "/l".into()) });
        ran.last.as_mut().expect("run").outcome = Outcome::Ok;
        assert!(ran.next() > at(9, 4) && ran.next() - at(9, 0) >= 23 * 3600);
        assert!(!ran.due(at(9, 5)));
        // A cron that cannot be read (a file edited by hand) is never due, and does not stop the others.
        let bad = Schedule { cron: Some("nonsense".into()), ..c };
        assert_eq!(bad.next(), i64::MAX);
        assert!(!bad.due(at(23, 0)));
        assert!(bad.line().contains("cron \"nonsense\""));
        assert!(bad.line().contains("next never"), "{}", bad.line());
    }

    #[test]
    fn intervals_and_when_it_is_due() {
        assert_eq!(interval("90s"), Some(90));
        assert_eq!(interval("30m"), Some(1800));
        assert_eq!(interval("2h"), Some(7200));
        assert_eq!(interval("1d"), Some(86_400));
        assert_eq!(interval("2x"), None);
        assert_eq!(interval_words(7200), "2h");
        let x = s(3600, None, 1_000_000);
        assert!(!x.due(1_000_000 + 3599) && x.due(1_000_000 + 3600));
        // Running now: not again while its runner runs. Where processes are not looked at, unless it went quiet long
        // ago.
        let mut r = x.clone();
        r.last = Some(running(Proc::of(std::process::id()), 1_000_000, "/l".into()));
        assert!(!r.due(1_000_000 + 7200));
        assert_eq!(r.due(1_000_000 + STALE_SECS + 1), cfg!(not(unix)));
        // Its runner gone, and its -p too (or never started): it was interrupted, and it is due.
        r.last = Some(running(GONE, 1_000_000, "/l".into()));
        assert_eq!(r.due(1_000_000 + 7200), cfg!(unix));
        assert_eq!(r.status(1_000_000 + 7200).as_deref(), Some(if cfg!(unix) { "interrupted" } else { "running" }));
        // Daily at a time: the next run falls at that time.
        let d = s(86_400, Some("09:00"), 1_000_000);
        let next = chrono::DateTime::from_timestamp(d.next(), 0).expect("t").with_timezone(&chrono::Local);
        assert_eq!(next.format("%H:%M").to_string(), "09:00");
    }

    /// A schedule of `every` seconds kept in `config`, run in `folder`, added `ago` seconds ago.
    fn kept(config: &Path, folder: &Path, every: u64, ago: i64) {
        let mut x = s(every, None, now() - ago);
        x.folder = folder.to_path_buf();
        save(config, &[x]).expect("save");
    }

    #[test]
    fn each_run_has_a_record_and_a_log_and_only_the_last_ones_are_kept() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let none = Path::new("/no/such/code-arena");
        assert_eq!(run(c, none, "n", When::Due, || panic!("not due")).expect("looked"), None, "not due yet");
        assert!(records(&runs_folder(c, "n")).is_empty());
        let mut seen = None;
        for _ in 0..KEEP + 2 {
            seen = run(c, none, "n", When::Now, || {}).expect("ran");
        }
        let r = seen.expect("a run");
        assert_eq!((r.outcome, r.pid.clone(), r.ended.is_some()), (Outcome::Failed { code: None }, None, true));
        assert_eq!(r.runner, Proc::of(std::process::id()));
        assert_eq!(r.words(now()), "failed (did not start)");
        assert!(std::fs::read_to_string(&r.log).expect("log").contains("/no/such/code-arena did not start"));
        let dir = runs_folder(c, "n");
        assert_eq!(records(&dir).len(), KEEP);
        let logs = std::fs::read_dir(&dir)
            .expect("dir")
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "log"));
        assert_eq!(logs.count(), KEEP);
        let s = load(c).expect("load").remove(0);
        assert_eq!(s.last, Some(r.clone()), "the newest run is the schedule's last");
        assert_eq!((s.last_run(), s.status(now()).as_deref()), (Some(r.started), Some("failed (did not start)")));
        assert!(!std::fs::read_to_string(file(c)).expect("file").contains("failed"), "a run never writes the list");
    }

    #[test]
    fn a_schedule_whose_lock_is_held_elsewhere_is_not_run() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 7200);
        let none = Path::new("/no/such/code-arena");
        let held = claim(c, "n").expect("lock").expect("free");
        assert!(claim(c, "n").expect("lock").is_none(), "held once at a time, in one process too");
        assert_eq!(run(c, none, "n", When::Due, || panic!("held")).expect("looked"), None);
        assert_eq!(run(c, none, "n", When::Now, || panic!("held")).expect("looked"), None);
        assert!(records(&runs_folder(c, "n")).is_empty());
        drop(held);
        assert!(run(c, none, "n", When::Due, || {}).expect("ran").is_some());
        assert_eq!(run(c, none, "n", When::Due, || panic!("ran just now")).expect("looked"), None);
    }

    #[test]
    fn a_session_a_run_writes_is_known_while_the_run_may_be_at_work() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let at_work = Run { session: Some("s1".into()), ..running(Proc::of(std::process::id()), now(), dir.join("l")) };
        record(&dir, &at_work).expect("record");
        assert_eq!(running_as(c, "s1").as_deref(), Some("n"));
        assert_eq!(running_as(c, "s2"), None, "another session");
        record(&dir, &Run { outcome: Outcome::Ok, ended: Some(now()), ..at_work }).expect("record");
        assert_eq!(running_as(c, "s1"), None, "its run ended");
    }

    #[test]
    fn a_run_left_running_is_recorded_interrupted_by_the_sweep_once_nobody_holds_it() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        record(&dir, &running(GONE, now(), dir.join("r.log"))).expect("record");
        let held = claim(c, "n").expect("lock").expect("free");
        sweep(c);
        assert_eq!(last(c, "n").map(|r| r.outcome), Some(Outcome::Running), "its runner may hold the lock");
        drop(held);
        let before = now();
        sweep(c);
        let r = last(c, "n").expect("its run");
        assert_eq!(r.outcome, Outcome::Interrupted);
        assert!(r.cut, "nobody stopped it: it is to be taken up");
        assert!(r.ended.is_some_and(|t| t >= before), "ended when it was found ended: {r:?}");
        assert_eq!(load(c).expect("load")[0].status(now()).as_deref(), Some("interrupted"));
    }

    #[test]
    fn a_session_that_cannot_be_told_from_a_later_process_is_taken_to_run_for_stale_secs_only() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 2 * STALE_SECS);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        // Its `-p` runs, but with no start time to tell it from a later process given its id (as on macOS; on
        // Windows nothing is known of it), and its runner has ended.
        let mut r = running(GONE, now() - 60, dir.join("r.log"));
        r.pid = Some(Proc { pid: std::process::id(), start: None });
        record(&dir, &r).expect("record");
        sweep(c);
        assert_eq!(last(c, "n").map(|r| r.outcome), Some(Outcome::Running), "it may be at work");
        assert!(load(c).expect("load")[0].running(now()));
        assert_eq!(
            run(c, Path::new("/no/such/code-arena"), "n", When::Now, || panic!("beside it")).expect("looked"),
            None
        );
        // Begun longer ago than a run is taken to last: it ended.
        r.started = now() - STALE_SECS - 1;
        record(&dir, &r).expect("record");
        sweep(c);
        let after = last(c, "n").expect("its run");
        assert_eq!((after.outcome, after.ended.is_some()), (Outcome::Interrupted, true));
    }

    #[test]
    fn a_schedule_added_again_under_a_name_begins_without_the_runs_of_the_one_removed() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        // The one removed ran two hours ago; this one, every hour, was added just now.
        let old =
            Run { outcome: Outcome::Ok, ended: Some(now() - 7000), ..running(GONE, now() - 7200, dir.join("r.log")) };
        record(&dir, &old).expect("record");
        kept(c, folder.path(), 3600, 0);
        let s = load(c).expect("load").remove(0);
        assert_eq!((s.last.as_ref(), s.status(now())), (None, None), "not run yet");
        assert_eq!(s.next(), s.added + 3600);
        assert!(!s.due(now()));
        assert!(s.line().contains("(not run yet; "), "{}", s.line());
    }

    #[test]
    fn a_name_that_is_no_schedules_is_run_without_leaving_anything_behind() {
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        let c = &home.path().join("home/config");
        kept(c, folder.path(), 3600, 0);
        let none = Path::new("/no/such/code-arena");
        for name in ["typo", "../../x"] {
            let e = run(c, none, name, When::Now, || panic!("no such schedule")).expect_err(name);
            assert!(e.to_string().contains("no schedule"), "{e}");
        }
        assert!(!c.join("schedules").exists(), "no lock and no folder made");
        assert!(!c.parent().expect("parent").join("x.lock").exists());
    }

    #[test]
    fn a_list_that_cannot_be_read_is_kept_and_never_saved_over() {
        let config = tempfile::tempdir().expect("config");
        let c = config.path();
        let typo = r#"[{"name": "nightly", "prompt": "p",]"#;
        std::fs::write(file(c), typo).expect("write");
        let e = format!("{:#}", load(c).expect_err("unreadable"));
        assert!(e.contains("schedules.json cannot be read") && e.contains("schedules.json.bad"), "{e}");
        assert!(save(c, &[s(3600, None, 0)]).expect_err("refused").to_string().contains("cannot be read"));
        assert_eq!(std::fs::read_to_string(file(c)).expect("kept"), typo);
        assert_eq!(std::fs::read_to_string(file(c).with_extension("json.bad")).expect("copy"), typo);
        // A copy there already is not written over.
        std::fs::write(file(c), "[").expect("write");
        assert!(load(c).is_err());
        assert_eq!(std::fs::read_to_string(file(c).with_extension("json.bad")).expect("copy"), typo);
    }

    #[test]
    fn a_runs_events_are_written_to_its_log_as_words_and_its_session_is_taken() {
        let events = [
            r#"{"type":"start","session":"s1","model":"qwen"}"#,
            r#"{"type":"text","text":"Looking"}"#,
            r#"{"type":"tool_start","id":"c1","name":"read_file","subject":"notes.txt"}"#,
            r#"{"type":"tool_end","id":"c1","name":"read_file","subject":"notes.txt","is_error":false,"output":"42\nmore","ms":3}"#,
            r#"{"type":"step_end"}"#,
            r#"{"type":"text","text":"It says 42.\n"}"#,
            r#"{"type":"notice","text":"Compacted."}"#,
            r#"{"type":"result","result":"It says 42.","is_error":false,"session":"s1","needs_decision":[]}"#,
            r#"{"type":"result","result":"The gateway said no.","is_error":true,"session":"s1"}"#,
            // Said on stderr already (the log): not twice.
            r#"{"type":"result","result":"Not signed in.","is_error":true,"session":null}"#,
            r#"{"type":"result","result":"I could not.","is_error":false,"session":"s1","needs_decision":[{"tool":"write_file","subject":"x.txt","title":"Edit a file"}]}"#,
            "error: not an event",
        ];
        let (mut log, mut sessions) = (Vec::new(), Vec::new());
        let waiting = told(events.join("\n").as_bytes(), &mut log, |s| sessions.push(s.to_string()));
        assert_eq!(sessions, ["s1"]);
        assert_eq!(waiting, ["write_file x.txt"], "the calls that wait for a decision");
        assert_eq!(question(&waiting), "It could not ask, so these wait for a decision: write_file x.txt.");
        assert_eq!(
            String::from_utf8(log).expect("utf-8"),
            "Looking\n● read_file notes.txt\n  └ 42\nIt says 42.\nCompacted.\nThe gateway said no.\n\
             Waiting for a decision: this run could not ask, so 1 call(s) were not run:\n  write_file x.txt\n\
             error: not an event\n"
        );
    }

    #[test]
    fn a_call_that_waits_is_kept_whole_and_shown_by_its_first_line() {
        let command = format!("cargo test \\\n  --all {}", "x".repeat(150));
        let result = serde_json::json!({"type": "result", "result": "I could not.", "is_error": false, "session": "s1",
            "needs_decision": [{"tool": "run_shell", "subject": command, "title": "Run a command"}]});
        let waiting = told(result.to_string().as_bytes(), &mut Vec::new(), |_| {});
        assert_eq!(waiting, [format!("run_shell {command}")], "whole, as --allow-once must name it");
        assert_eq!(question(&waiting), "It could not ask, so these wait for a decision: run_shell cargo test \\.");
        let long = format!("write_file {}", "a".repeat(150));
        assert_eq!(shown_call(&long), format!("write_file {}", "a".repeat(100)));
    }

    /// A run of `n` that ended waiting on `calls`, as session `s1`, in ask mode in `folder`.
    fn waited(config: &Path, folder: &Path, id: &str, calls: &[&str]) -> Run {
        let dir = runs_folder(config, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let r = Run {
            id: id.into(),
            outcome: Outcome::Waiting,
            ended: Some(now()),
            session: Some("s1".into()),
            mode: Some("ask".into()),
            folder: Some(folder.to_path_buf()),
            calls: calls.iter().map(|c| c.to_string()).collect(),
            question: Some(question(&calls.iter().map(|c| c.to_string()).collect::<Vec<_>>())),
            ..running(GONE, now() - 60, dir.join(format!("{id}.log")))
        };
        record(&dir, &r).expect("record");
        r
    }

    /// A `code-arena` that says its session `s1` goes on, and ends.
    #[cfg(unix)]
    fn says_its_session(at: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let exe = at.join("code-arena");
        std::fs::write(&exe, "#!/bin/sh\necho '{\"type\": \"start\", \"session\": \"s1\"}'\n").expect("write");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
        exe
    }

    #[cfg(unix)]
    #[test]
    fn a_run_cut_off_is_taken_up_once_as_its_session_and_not_one_the_person_stopped() {
        use std::os::unix::fs::PermissionsExt as _;
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        // Added two hours ago, run once a day: the next of its own times is far off.
        kept(c, folder.path(), 86_400, 7200);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let stopped = Run {
            id: "20261129-080000.000".into(),
            session: Some("s1".into()),
            outcome: Outcome::Interrupted,
            ended: Some(now() - 50),
            ..running(GONE, now() - 60, dir.join("a.log"))
        };
        record(&dir, &stopped).expect("record");
        let s = || load(c).expect("load").remove(0);
        assert_eq!(look(c, &s(), now()), None, "stopped by the person: left alone");
        let cut = Run {
            id: "20261129-090000.000".into(),
            cut: true,
            mode: Some("plan".into()),
            folder: Some(folder.path().into()),
            ..stopped
        };
        record(&dir, &cut).expect("record");
        assert_eq!(look(c, &s(), now()), Some(When::Resume(cut.id.clone())));
        // The take-up is told to resume that session, in the mode the run had; it is killed too.
        let exe = folder.path().join("code-arena");
        let said = folder.path().join("asked");
        let script = format!("#!/bin/sh\necho \"$@\" > '{}'\nkill -9 $$\n", said.display());
        std::fs::write(&exe, script).expect("write");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let r = run(c, &exe, "n", When::Resume(cut.id.clone()), || {}).expect("run").expect("taken up");
        let asked = std::fs::read_to_string(&said).expect("asked");
        assert!(asked.contains("--resume s1") && asked.contains("--mode plan"), "{asked}");
        assert_eq!((r.outcome, r.cut, r.taken_up.as_deref()), (Outcome::Interrupted, true, Some(cut.id.as_str())));
        assert_eq!(look(c, &s(), now()), None, "a take-up cut off too is not made again");
        assert_eq!(run(c, &exe, "n", When::Resume(cut.id), || panic!("twice")).expect("looked"), None);
    }

    /// A session with nothing in it is none to go on with: its work was `/best`, say, whose words are no message.
    #[cfg(unix)]
    #[test]
    fn a_run_cut_off_with_nothing_in_its_session_begins_again_from_its_prompt() {
        use std::os::unix::fs::PermissionsExt as _;
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        let c = &home.path().join("config");
        std::fs::create_dir_all(home.path().join("data")).expect("mkdir");
        kept(c, folder.path(), 86_400, 7200);
        let store = ca_session::Store::open(&home.path().join("data/sessions.db")).expect("store");
        let session = store.create(&folder.path().to_string_lossy(), "m", "yolo").expect("session");
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let (exe, said) = (folder.path().join("code-arena"), folder.path().join("asked"));
        std::fs::write(&exe, format!("#!/bin/sh\necho \"$@\" > '{}'\n", said.display())).expect("write");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let prompt = load(c).expect("load").remove(0).prompt;
        let asked = |id: &str| {
            let cut = Run {
                id: id.into(),
                session: Some(session.clone()),
                outcome: Outcome::Interrupted,
                cut: true,
                // As its session was last written, or after.
                ended: Some(now() + 60),
                folder: Some(folder.path().into()),
                ..running(GONE, now() - 60, dir.join("a.log"))
            };
            record(&dir, &cut).expect("record");
            run(c, &exe, "n", When::Resume(cut.id), || {}).expect("run").expect("taken up");
            std::fs::read_to_string(&said).expect("asked")
        };
        let first = asked("20261129-080000.000");
        assert!(first.contains(&format!("-p {prompt} ")) && !first.contains("--resume"), "{first}");
        store.append(&session, &ca_llm::Message::user("hi"), true).expect("append");
        let then = asked("20991129-090000.000");
        assert!(then.contains(&format!("--resume {session}")), "{then}");
    }

    /// Cut off before it said its session: what it was given is in no session, only beside its record.
    #[cfg(unix)]
    #[test]
    fn a_run_cut_off_before_its_session_is_taken_up_with_what_it_was_given() {
        use std::os::unix::fs::PermissionsExt as _;
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 86_400, 7200);
        let (exe, said) = (folder.path().join("code-arena"), folder.path().join("asked"));
        let acts = |then: &str| {
            let script = format!("#!/bin/sh\n{{ echo \"$@\"; cat; }} > '{}'\n{then}\n", said.display());
            std::fs::write(&exe, script).expect("write");
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
        };
        acts("kill -9 $$");
        let alert = folder.path().join("alert.txt");
        std::fs::write(&alert, "the disk is full").expect("write");
        let given = given::data(&alert.to_string_lossy()).expect("read");
        let r = run(c, &exe, "n", When::Data(given), || {}).expect("run").expect("ran");
        assert!(r.cut && r.session.is_none(), "{r:?}");
        let dir = runs_folder(c, "n");
        assert!(given::kept(&dir, &r.id).expect("read").is_some());
        let again = look(c, &load(c).expect("load")[0], now()).expect("to be taken up");
        assert_eq!(again, When::Resume(r.id.clone()));
        std::fs::remove_file(&said).expect("the first one's");
        acts("exit 0");
        let r = run(c, &exe, "n", again, || {}).expect("run").expect("taken up");
        let asked = std::fs::read_to_string(&said).expect("asked");
        assert!(asked.contains("-p -") && asked.contains("the disk is full"), "{asked}");
        assert!(!asked.contains("--resume"), "{asked}");
        assert_eq!((r.outcome, given::kept(&dir, &r.id).expect("read")), (Outcome::Ok, None), "kept no longer");
    }

    #[test]
    fn a_run_that_waits_whose_session_does_not_start_again_waits_still() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let w = waited(c, folder.path(), "20261129-090000.000", &["write_file x.txt"]);
        let none = Path::new("/no/such/code-arena");
        let failed = run(c, none, "n", When::Again(w.id.clone()), || panic!("not begun")).expect("tried").expect("ran");
        assert_eq!(failed.outcome, Outcome::Failed { code: None });
        let still = read(&runs_folder(c, "n"), &w.id).expect("kept");
        assert_eq!((still.outcome, still.taken_up), (Outcome::Waiting, None), "its answer is not spent");
        assert!(waiting(&runs_folder(c, "n"), "n", &w.id).is_ok(), "to be answered again");
    }

    #[cfg(unix)]
    #[test]
    fn a_run_that_waits_is_taken_up_once_as_its_session_in_its_own_mode_and_folder() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, Path::new("/elsewhere"), 3600, 0);
        // The schedule was changed since that run: it is taken up as it ran, never wider.
        let mut all = load(c).expect("load");
        all[0].mode = "yolo".into();
        save(c, &all).expect("save");
        let w = waited(c, folder.path(), "20261129-090000.000", &["write_file x.txt", "write_file y.txt"]);
        let exe = says_its_session(folder.path());
        let mut began = false;
        let r = run(c, &exe, "n", When::Again(w.id.clone()), || began = true).expect("taken up").expect("ran");
        assert!(began, "begun once its session said it goes on");
        assert_eq!(r.outcome, Outcome::Ok);
        assert_eq!(r.session.as_deref(), Some("s1"), "the same session");
        assert_eq!((r.mode.as_deref(), r.folder.as_deref()), (Some("ask"), Some(folder.path())));
        assert_eq!(r.taken_up.as_deref(), Some(w.id.as_str()));
        let answered = read(&runs_folder(c, "n"), &w.id).expect("kept");
        assert_eq!((answered.outcome, answered.taken_up.as_deref()), (Outcome::Allowed, Some(r.id.as_str())));
        assert_eq!(answered.words(now()), format!("allowed once (run {} goes on)", r.id));
        assert_eq!(last(c, "n").map(|l| l.id), Some(r.id.clone()), "the run that takes it up is the newest");
        // Answered twice: taken up once.
        let again = run(c, &exe, "n", When::Again(w.id.clone()), || panic!("not begun")).expect_err("answered");
        assert!(again.to_string().contains("waits for no decision now"), "{again}");
        assert!(deny(c, "n", &w.id).is_err(), "nor denied after");
        assert_eq!(runs(c, "n").len(), 2);
    }

    #[test]
    fn a_run_that_waits_is_denied_once_and_one_without_its_calls_whole_is_not_taken_up() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let w = waited(c, folder.path(), "20261129-090000.000", &["write_file x.txt"]);
        let r = deny(c, "n", &w.id).expect("denied");
        assert_eq!((r.outcome, r.words(now())), (Outcome::Denied, "failed (not allowed)".to_string()));
        assert!(deny(c, "n", &w.id).is_err(), "once");
        let none = Path::new("/no/such/code-arena");
        assert!(run(c, none, "n", When::Again(w.id.clone()), || panic!("not begun")).is_err(), "nor taken up after");
        // A record written before runs kept their calls whole.
        let old = waited(c, folder.path(), "20261129-100000.000", &[]);
        let e = run(c, none, "n", When::Again(old.id), || panic!("not begun")).expect_err("not whole");
        assert!(e.to_string().contains("whole"), "{e}");
        assert_eq!(runs(c, "n").len(), 2, "no run began");
    }

    #[test]
    fn a_schedule_that_is_not_running_is_not_stopped_and_nothing_is_written() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let e = stop(c, "n", None, STOP_WAIT).expect_err("not running").to_string();
        assert_eq!(e, "n is not running");
        assert!(stop(c, "typo", None, STOP_WAIT).expect_err("no such").to_string().contains("no schedule typo"));
        run(c, Path::new("/no/such/code-arena"), "n", When::Now, || {}).expect("ran");
        let before = last(c, "n").expect("its run");
        assert!(stop(c, "n", None, STOP_WAIT).is_err(), "it has ended");
        assert_eq!(last(c, "n"), Some(before), "its record is as it was");
        let dir = runs_folder(c, "n");
        assert!(
            !std::fs::read_dir(&dir).expect("dir").flatten().any(|e| e.path().extension().is_some_and(|x| x == "stop"))
        );
    }

    /// Unix: where processes are not looked at (Windows), a session that cannot be told is not signalled.
    #[cfg(unix)]
    #[test]
    fn a_run_whose_runner_and_session_have_gone_is_recorded_stopped_by_the_one_that_stops_it() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        // Its runner's process was this one's, which lets its lock go: its runner is gone. Marked running still where
        // processes are looked at only by how long ago it began.
        let mut r = running(Proc::of(std::process::id()), now(), dir.join("r.log"));
        r.pid = Some(GONE);
        record(&dir, &r).expect("record");
        let after = stop(c, "n", None, STOP_WAIT).expect("stopped");
        assert_eq!((after.outcome, after.ended.is_some()), (Outcome::Stopped, true));
        assert_eq!(last(c, "n"), Some(after));
        assert!(!stop_asked(&dir, "r"), "the asking is gone once it is recorded");
        assert_eq!(load(c).expect("load")[0].status(now()).as_deref(), Some("stopped"));
    }

    /// Every system, Windows too, where a lock cannot be waited for: a lock let go while it is waited for is had.
    #[test]
    fn a_lock_let_go_while_it_is_waited_for_is_had_and_one_held_on_is_not() {
        let config = tempfile::tempdir().expect("config");
        let c = config.path().to_path_buf();
        let held = claim(&c, "n").expect("claim").expect("free");
        let wait = std::time::Duration::from_millis(150);
        assert!(claim_within(&c, "n", wait).expect("claim").is_none(), "held on throughout");
        let letting = std::thread::spawn(move || {
            std::thread::sleep(wait);
            drop(held);
        });
        let had = claim_within(&c, "n", STOP_WAIT).expect("claim");
        assert!(had.is_some(), "had once it is let go");
        letting.join().expect("let go");
        assert!(claim(&c, "n").expect("claim").is_none(), "held by the one that waited");
    }

    /// A sleep of its own group, as a run's `-p` is started; killed when the test ends however it ends.
    #[cfg(unix)]
    struct Session(std::process::Child);

    #[cfg(unix)]
    impl Session {
        fn start() -> Session {
            let mut c = std::process::Command::new("sleep");
            c.arg("30");
            own_group(&mut c);
            Session(c.spawn().expect("sleep"))
        }

        fn runs(&mut self) -> bool {
            self.0.try_wait().expect("wait").is_none()
        }
    }

    #[cfg(unix)]
    impl Drop for Session {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The lock held a moment by another than the run's runner (a sweep, a stop), its runner gone: the recorded pid
    /// may be another process's now, and is not signalled.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_finds_the_lock_held_but_the_runner_gone_signals_nothing() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let mut other = Session::start();
        let r = Run { pid: Some(Proc::of(other.0.id())), ..running(GONE, now(), dir.join("r.log")) };
        record(&dir, &r).expect("record");
        let _held = claim(c, "n").expect("claim").expect("free");
        let after = stop(c, "n", None, std::time::Duration::from_millis(100)).expect("asked");
        assert_eq!(after.outcome, Outcome::Running, "its end is not recorded while the lock is held");
        assert!(other.runs(), "the process of that id is not signalled");
    }

    /// Where a process is not told from a later one given its id (no start time, as on macOS), a session left by a
    /// runner that is gone is not signalled and not recorded stopped, however long ago its run began.
    #[cfg(unix)]
    #[test]
    fn a_session_that_cannot_be_told_is_not_said_to_be_stopped_however_old() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let mut other = Session::start();
        let r = Run {
            pid: Some(Proc { pid: other.0.id(), start: None }),
            ..running(GONE, now() - STALE_SECS - 1, dir.join("r.log"))
        };
        record(&dir, &r).expect("record");
        let e = stop(c, "n", None, STOP_WAIT).expect_err("not stopped").to_string();
        assert!(e.contains("cannot be told here from another process given its id, so it was not stopped"), "{e}");
        assert_ne!(last(c, "n").map(|r| r.outcome), Some(Outcome::Stopped));
        assert!(!stop_asked(&dir, "r"), "no asking is left behind");
        assert!(other.runs(), "not signalled");
    }

    #[test]
    fn a_run_asked_to_stop_whose_runner_ended_first_is_recorded_stopped_by_the_sweep() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        kept(c, folder.path(), 3600, 0);
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        record(&dir, &running(GONE, now(), dir.join("r.log"))).expect("record");
        std::fs::write(stop_file(&dir, "r"), "").expect("asked");
        sweep(c);
        assert_eq!(last(c, "n").map(|r| r.outcome), Some(Outcome::Stopped), "not interrupted: the person stopped it");
        assert!(!stop_asked(&dir, "r"));
    }

    #[test]
    fn a_run_that_waits_for_a_decision_says_so_and_what_it_waits_on() {
        let r = Run {
            outcome: Outcome::Waiting,
            ended: Some(2),
            question: Some(question(&["write_file x.txt".into()])),
            ..running(GONE, 1, "/l".into())
        };
        assert_eq!(r.words(3), "waiting for a decision");
        let json = serde_json::to_value(&r).expect("json");
        assert_eq!(json["outcome"], serde_json::json!({"state": "waiting"}));
        assert_eq!(json["question"], "It could not ask, so these wait for a decision: write_file x.txt.");
        let back: Run = serde_json::from_value(json).expect("read back");
        assert_eq!(back, r);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_runs_until_it_ends_and_one_ended_but_not_waited_for_has_ended() {
        let me = Proc::of(std::process::id());
        assert!(me.start.is_some());
        assert_eq!(me.alive(), Some(true));
        assert_eq!(Proc { start: me.start.map(|s| s + 1), ..me }.alive(), Some(false), "another process, that id");
        assert_eq!(GONE.alive(), Some(false));
        let mut child = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().expect("sh");
        let p = Proc::of(child.id());
        // Waited for without being reaped: it is left as it ended (a zombie).
        nix::sys::wait::waitid(
            nix::sys::wait::Id::Pid(nix::unistd::Pid::from_raw(child.id() as i32)),
            nix::sys::wait::WaitPidFlag::WEXITED | nix::sys::wait::WaitPidFlag::WNOWAIT,
        )
        .expect("ended");
        assert_eq!(stat(p.pid).map(|(state, _)| state), Some('Z'));
        assert_eq!(p.alive(), Some(false));
        child.wait().expect("reaped");
        assert_eq!(p.alive(), Some(false));
    }

    fn ext(f: impl FnOnce(&mut Ext)) -> Ext {
        let mut e = Ext::default();
        f(&mut e);
        e
    }

    #[test]
    fn a_schedule_without_2_0_settings_is_written_as_before_and_one_with_them_is_written_off_for_older_programs() {
        let plain = s(3600, None, 1000);
        let text = json(std::slice::from_ref(&plain)).expect("json");
        for key in ["off", "paused", "guard", "retries", "timeout", "overlap", "catchUp", "dryFirst", "confirmed"] {
            assert!(!text.contains(&format!("\"{key}\"")), "{key}: {text}");
        }
        let guarded = Schedule { ext: ext(|e| e.guard = Some("true".into())), ..s(3600, None, 1000) };
        let v: serde_json::Value =
            serde_json::from_str(&json(std::slice::from_ref(&guarded)).expect("json")).expect("v");
        assert_eq!(
            (v[0]["off"].as_bool(), v[0]["paused"].as_bool(), v[0]["guard"].as_str()),
            (Some(true), Some(false), Some("true"))
        );
        // What a program from before reads: the fields it knows only, and `off` set.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Before {
            #[serde(default)]
            off: bool,
        }
        let before: Vec<Before> = serde_json::from_value(v.clone()).expect("older program reads it");
        assert!(before[0].off, "it leaves the schedule alone");
        // Variables in the prompt count as well (an older program would send them as they stand).
        let vars = Schedule { prompt: "on {date}".into(), ..s(3600, None, 1000) };
        assert!(json(&[vars]).expect("json").contains("\"paused\""));
        // A schedule that is really off keeps that.
        let off = Schedule { off: true, ..guarded };
        let v: serde_json::Value = serde_json::from_str(&json(&[off]).expect("json")).expect("v");
        assert_eq!(v[0]["paused"].as_bool(), Some(true));
    }

    #[test]
    fn the_list_is_read_back_with_its_real_off_and_its_skip_and_a_policy_of_a_newer_program_is_not_run() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let a = Schedule {
            name: "a".into(),
            folder: folder.path().into(),
            ext: ext(|e| e.guard = Some("true".into())),
            ..s(3600, None, 1000)
        };
        let b = Schedule { name: "b".into(), off: true, ext: ext(|e| e.retries = 2), ..a.clone() };
        save(config.path(), &[a, b]).expect("save");
        skip_write(config.path(), "a", 5000, "the folder has no changes");
        skip_write(config.path(), "b", 500, "before it was added");
        let all = load(config.path()).expect("load");
        assert_eq!((all[0].off, all[1].off), (false, true));
        assert_eq!(all[0].ext.skipped.as_ref().map(|k| k.at), Some(5000));
        assert_eq!(all[1].ext.skipped, None, "a mark from before it was added is not its");
        assert_eq!(all[0].next(), 5000 + 3600, "it goes on from the time it was not run");
        // A policy this program does not know: the file reads, and the schedule is not run.
        let newer = r#"[{"name":"n","prompt":"p","folder":"/r","every":60,"mode":"plan","added":1000,"off":true,"paused":false,"overlap":"replace","catchUp":"all","triggers":["x"]}]"#;
        let all: Vec<Schedule> = serde_json::from_str(newer).expect("a newer file still reads");
        assert!(!all[0].ext.understood() && !all[0].due(i64::MAX / 2));
        assert!(all[0].line().contains("needs a newer Code Arena"), "{}", all[0].line());
        assert!(all[0].ext.checked().is_err());
    }

    #[test]
    fn a_new_schedule_is_in_plan_mode_by_default_and_what_2_0_adds_is_checked() {
        let dir = tempfile::tempdir().expect("dir");
        let n = |mode: &str, e: Option<Ext>| New {
            name: "x".into(),
            prompt: "Look.".into(),
            folder: dir.path().into(),
            every: 3600,
            at: None,
            cron: None,
            mode: mode.into(),
            model: None,
            ext: e,
        };
        assert_eq!(checked(&[], n("", None), false).expect("default").mode, "plan");
        assert_eq!(checked(&[], n("  ", None), false).expect("default").mode, "plan");
        assert!(checked(&[], n("sudo", None), false).is_err());
        for bad in [
            ext(|e| e.guard = Some("  ".into())),
            ext(|e| e.hours = Some("9-5".into())),
            ext(|e| e.retries = MAX_RETRIES + 1),
            ext(|e| e.timeout = MAX_SECS + 1),
            ext(|e| e.retry_delay = MAX_SECS + 1),
            ext(|e| e.overlap = Overlap::Unknown),
            ext(|e| e.confirmed = true),
        ] {
            assert!(checked(&[], n("plan", Some(bad.clone())), false).is_err(), "{bad:?}");
        }
        let good = ext(|e| {
            e.guard = Some("test -f x".into());
            e.hours = Some("22:00-06:00".into());
            e.retries = 3;
            e.dry_first = true;
        });
        let made = checked(&[], n("plan", Some(good.clone())), false).expect("good");
        assert_eq!(made.ext, good);
        // A change that gives none keeps what it has, including its confirmation and when it was not run.
        let was = Schedule {
            ext: Ext { confirmed: true, skipped: Some(Skip { at: 7, why: "w".into() }), ..good.clone() },
            folder: dir.path().into(),
            name: "x".into(),
            ..s(3600, None, 1000)
        };
        let kept = checked(std::slice::from_ref(&was), n("plan", None), true).expect("kept");
        assert_eq!(kept.ext, was.ext);
        // A change that gives its own keeps the confirmation while a dry first run is still asked for.
        let changed = checked(std::slice::from_ref(&was), n("plan", Some(good)), true).expect("changed");
        assert!(changed.ext.confirmed);
        let gone = checked(std::slice::from_ref(&was), n("plan", Some(Ext::default())), true).expect("changed");
        assert!(!gone.ext.confirmed && !gone.ext.dry_first);
        // The names the skip marks and the locks use are not a schedule's.
        let mut x = n("plan", None);
        x.name = "a.skip".into();
        assert!(checked(&[], x, false).is_err());
    }

    #[test]
    fn a_schedule_that_queues_is_due_while_its_run_runs_and_one_that_skips_is_not() {
        let t0 = 10_000_000;
        let run = Run { outcome: Outcome::Running, ..running(Proc::of(std::process::id()), t0, "l".into()) };
        let base = Schedule { last: Some(run), ..s(3600, None, 1000) };
        assert!(base.running(t0 + 4000));
        assert!(!base.due(t0 + 4000), "skip: not made beside the one running");
        let queue = Schedule { ext: ext(|e| e.overlap = Overlap::Queue), ..base.clone() };
        assert!(queue.due(t0 + 4000) && !queue.due(t0 + 100), "queue: made once its time has come");
    }

    #[test]
    fn a_skipped_time_counts_as_the_last_and_a_dry_run_waits_for_its_confirmation() {
        let t0 = 10_000_000;
        let mut x = s(3600, None, 1000);
        x.ext.skipped = Some(Skip { at: t0, why: "w".into() });
        assert_eq!(x.next(), t0 + 3600);
        x.last = Some(Run { started: t0 + 10, outcome: Outcome::Ok, ..running(GONE, t0 + 10, "l".into()) });
        assert_eq!(x.next(), t0 + 10 + 3600, "the newer of the two");
        let mut d = Schedule { ext: ext(|e| e.dry_first = true), ..s(3600, None, 1000) };
        assert!(!d.held() && d.due(t0), "its dry run is still to be made");
        d.last = Some(Run { dry: true, outcome: Outcome::Ok, ..running(GONE, t0, "l".into()) });
        assert!(d.held() && !d.due(t0 + 7200), "made, and it waits");
        d.ext.confirmed = true;
        assert!(!d.held() && d.due(t0 + 7200));
        assert!(d.line().contains("confirmed"));
    }

    #[test]
    fn conditions_that_do_not_hold_say_why_and_a_schedule_without_any_has_none() {
        let dir = tempfile::tempdir().expect("dir");
        let at = 1_800_000_000;
        let x = |e: Ext| Schedule { folder: dir.path().into(), ext: e, ..s(3600, None, 1000) };
        assert_eq!(x(Ext::default()).unmet(at), None);
        // A window that is not the hour of `at`, and one that is.
        use chrono::Timelike as _;
        let local = chrono::DateTime::from_timestamp(at, 0).expect("t").with_timezone(&chrono::Local);
        let (h, other) = (local.hour(), (local.hour() + 12) % 24);
        let out = x(ext(|e| e.hours = Some(format!("{other:02}:00-{other:02}:30"))));
        assert!(out.unmet(at).expect("why").starts_with("outside its hours"));
        let inside = x(ext(|e| e.hours = Some(format!("{h:02}:00-{h:02}:59"))));
        assert_eq!(inside.unmet(at), None);
        assert!(
            x(ext(|e| e.hours = Some("nonsense".into()))).unmet(at).is_some(),
            "a window that cannot be read holds nothing"
        );
        assert!(x(ext(|e| e.only_if_changes = true)).unmet(at).is_some(), "not a git folder");
        #[cfg(unix)]
        {
            assert_eq!(x(ext(|e| e.guard = Some("exit 0".into()))).unmet(at), None);
            assert!(x(ext(|e| e.guard = Some("exit 7".into()))).unmet(at).expect("why").contains("code 7"));
            // The hours are looked at first: a guard is not run outside them.
            let marker = dir.path().join("ran");
            let both = x(ext(|e| {
                e.hours = Some(format!("{other:02}:00-{other:02}:30"));
                e.guard = Some(format!("touch {}", marker.display()));
            }));
            assert!(both.unmet(at).is_some() && !marker.exists());
        }
    }

    struct Machine(conditions::PowerReading, conditions::IdleReading);
    impl conditions::Machine for Machine {
        fn power(&self) -> conditions::PowerReading {
            self.0.clone()
        }
        fn idle(&self) -> conditions::IdleReading {
            self.1.clone()
        }
    }

    #[test]
    fn the_machine_and_the_calendar_hold_a_run_back_before_the_guard_is_run_and_a_wait_is_not_a_skip() {
        use conditions::{IdleReading, Power};
        let dir = tempfile::tempdir().expect("dir");
        let config = tempfile::tempdir().expect("config");
        // 2026-12-25 12:00 UTC is a Friday, noon or the day before/after wherever the local zone is.
        let at = 1_798_200_000;
        let x = |e: Ext| Schedule { folder: dir.path().into(), ext: e, ..s(3600, None, 1000) };
        let ac = Machine(Ok(Power::Ac), IdleReading::Input(900));
        assert_eq!(x(Ext::default()).unmet_with(at, &ac), None, "no conditions, none unmet");
        let battery_only = x(ext(|e| e.power = Some(Power::Battery)));
        let u = battery_only.unmet_with(at, &ac).expect("on AC, wanted battery");
        assert!(u.why.contains("on AC power") && !u.waits, "skipped by default: {u:?}");
        let waits = x(ext(|e| {
            e.power = Some(Power::Ac);
            e.idle = 1800;
            e.if_unmet = IfUnmet::Wait;
        }));
        let u = waits.unmet_with(at, &ac).expect("used 15 minutes ago, wanted 30");
        assert!(u.waits && u.why.contains("must be idle for 30m"), "{u:?}");
        // Not known holds nothing: unmet, never run silently, and it too waits when the schedule says so.
        let unknown = Machine(Err("this system lists no power supply".into()), IdleReading::Unknown("no tool".into()));
        let u = waits.unmet_with(at, &unknown).expect("not known");
        assert!(u.waits && u.why.contains("not known"), "{u:?}");
        let u = x(ext(|e| e.idle = 600)).unmet_with(at, &unknown).expect("not known");
        assert!(!u.waits && u.why.contains("not known"), "skipped: {u:?}");
        // Machine met, nothing else set: it runs.
        assert_eq!(x(ext(|e| e.power = Some(Power::Ac))).unmet_with(at, &ac), None);
        assert_eq!(x(ext(|e| e.idle = 600)).unmet_with(at, &ac), None);
        // The calendar holds first: a holiday on the day of `at` (its local date), and a guard that would leave a mark.
        let local = conditions::local_of(at).expect("local");
        let date = local.format("%Y-%m-%d").to_string();
        #[cfg(unix)]
        {
            let marker = dir.path().join("ran");
            let held = x(ext(|e| {
                e.holidays = vec![date.clone()];
                e.guard = Some(format!("touch {}", marker.display()));
            }));
            let u = held.unmet_with(at, &ac).expect("a holiday");
            assert!(u.why.contains("holiday") && !u.waits && !marker.exists(), "{u:?}");
            let machine_first = x(ext(|e| {
                e.power = Some(Power::Battery);
                e.guard = Some(format!("touch {}", marker.display()));
            }));
            assert!(machine_first.unmet_with(at, &ac).is_some() && !marker.exists(), "the machine before the guard");
        }
        let weekday = local.format("%a").to_string().to_lowercase();
        assert_eq!(x(ext(|e| e.windows = vec![weekday.clone()])).unmet_with(at, &ac), None);
        let other = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].into_iter().find(|d| *d != weekday).expect("day");
        let u = x(ext(|e| e.windows = vec![other.into()])).unmet_with(at, &ac).expect("another day");
        assert!(u.why.contains("outside its windows") && !u.waits);
        // What a not-made run leaves: a skip counts as the last time, a wait only says why and goes with the next run.
        assert!(unmet_noted(config.path(), "n", at, Some(Unmet { why: "busy".into(), waits: false })));
        assert_eq!(skip_read(config.path(), "n").map(|k| k.why), Some("busy".to_string()));
        assert!(wait_read(config.path(), "n").is_none());
        assert!(unmet_noted(config.path(), "w", at, Some(Unmet { why: "on AC".into(), waits: true })));
        assert!(skip_read(config.path(), "w").is_none(), "a wait is not the schedule's last time");
        assert_eq!(wait_read(config.path(), "w").map(|k| (k.at, k.why)), Some((at, "on AC".to_string())));
        assert!(!unmet_noted(config.path(), "w", at + 60, None), "nothing unmet: the run is made");
        assert!(wait_read(config.path(), "w").is_none(), "and what it waited for is forgotten");
    }

    #[test]
    fn what_2_1_adds_is_checked_and_a_name_cannot_be_another_ones_wait_file() {
        let dir = tempfile::tempdir().expect("dir");
        let new = |name: &str, e: Ext| {
            checked(
                &[],
                New {
                    name: name.into(),
                    prompt: "p".into(),
                    folder: dir.path().into(),
                    every: 3600,
                    at: None,
                    cron: None,
                    mode: String::new(),
                    model: None,
                    ext: Some(e),
                },
                false,
            )
        };
        let good = ext(|e| {
            e.tools = vec!["read_file".into(), "mcp__docs__*".into()];
            e.idle = 600;
            e.power = Some(conditions::Power::Ac);
            e.windows = vec!["mon-fri 09:00-17:00".into()];
            e.holidays = vec!["2026-12-25".into(), "03-21".into()];
        });
        let s = new("n", good.clone()).expect("good");
        assert!(s.ext.notes().iter().any(|n| n.contains("only on AC power")));
        assert!(s.ext.notes().iter().any(|n| n.contains("only when idle 10m")));
        assert!(s.ext.notes().iter().any(|n| n.contains("tools: read_file, mcp__docs__*")));
        for (what, e) in [
            ("window", ext(|e| e.windows = vec!["someday".into()])),
            ("holiday", ext(|e| e.holidays = vec!["xmas".into()])),
            ("idle", ext(|e| e.idle = 5)),
            ("idle", ext(|e| e.idle = MAX_SECS + 1)),
            ("tool", ext(|e| e.tools = vec!["read file".into()])),
            ("tool", ext(|e| e.tools = vec!["a,b".into()])),
            ("policy", ext(|e| e.if_unmet = IfUnmet::Unknown)),
            ("power", ext(|e| e.power = Some(conditions::Power::Unknown))),
        ] {
            assert!(new("n", e).is_err(), "{what}");
        }
        assert!(new("n.wait", Ext::default()).is_err());
        // A policy a newer program wrote is read and the schedule is not run.
        let text = r#"[{"name":"n","prompt":"p","folder":"/","every":3600,"mode":"plan","added":1,"ifUnmet":"later","power":"solar"}]"#;
        let all: Vec<Schedule> = serde_json::from_str(text).expect("read");
        assert!(!all[0].ext.understood() && all[0].ext.notes().iter().any(|n| n.contains("newer")));
    }

    #[test]
    fn a_schedule_with_2_1_settings_is_written_so_that_a_2_0_program_does_not_run_it() {
        let config = tempfile::tempdir().expect("config");
        let dir = tempfile::tempdir().expect("dir");
        let mk = |name: &str, e: Ext| Schedule {
            name: name.into(),
            folder: dir.path().into(),
            ext: e,
            ..s(3600, None, 1000)
        };
        let plain = mk("plain", Ext::default());
        let limited = mk("limited", ext(|e| e.tools = vec!["read_file".into()]));
        let two = mk("two", ext(|e| e.retries = 2));
        save(config.path(), &[plain, limited.clone(), two]).expect("saved");
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file(config.path())).expect("file")).expect("json");
        let by = |n: &str| raw.as_array().expect("list").iter().find(|s| s["name"] == n).expect("schedule").clone();
        // 2.0 reads `paused` and would run what 2.1 wrote without its settings: so an action it cannot know is there.
        let a = by("limited");
        assert_eq!(
            (a["off"].clone(), a["paused"].clone(), a["tools"].clone()),
            (serde_json::json!(true), serde_json::json!(false), serde_json::json!(["read_file"]))
        );
        let marks: Vec<actions::Action> = serde_json::from_value(a["actions"].clone()).expect("actions");
        assert_eq!(marks.len(), 1);
        assert!(marks[0].checked().is_err(), "the rule 2.0 holds a schedule to: every action must be one it knows");
        assert!(
            by("plain").get("actions").is_none() && by("two").get("actions").is_none(),
            "only 2.1's settings need it"
        );
        // This program takes the mark out again, and writing it again does not pile them up.
        let all = load(config.path()).expect("loaded");
        let back = all.iter().find(|s| s.name == "limited").expect("limited");
        assert!(back.ext.actions.is_empty() && !back.off && back.ext.tools == ["read_file"]);
        assert!(back.ext.understood());
        save(config.path(), &all).expect("saved again");
        let again: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file(config.path())).expect("file")).expect("json");
        let n = again.as_array().expect("list").iter().find(|s| s["name"] == "limited").expect("l")["actions"]
            .as_array()
            .map(Vec::len);
        assert_eq!(n, Some(1));
        // A later program's own unknown action is kept, and is not mistaken for the mark.
        let text = r#"[{"name":"n","prompt":"p","folder":"/","every":3600,"mode":"plan","added":1,"actions":[{"on":"always","do":"teleport","arg":"x"}]}]"#;
        std::fs::write(file(config.path()), text).expect("write");
        assert_eq!(load(config.path()).expect("loaded")[0].ext.actions.len(), 1);
    }

    #[test]
    fn a_list_a_2_0_program_saved_over_the_settings_of_2_1_holds_the_schedule_instead_of_running_it_without_them() {
        let (config, dir) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("dir"));
        // What 2.0 leaves: the schedule without its tool list, and the entry it could not read written back as it knows it.
        let text = serde_json::json!([{
            "name": "n", "prompt": "p", "folder": dir.path(), "every": 3600, "mode": "plan", "added": 1,
            "off": true, "paused": false,
            "actions": [{"on": "always", "do": "unknown", "arg": "needs code-arena 2.1"}],
        }]);
        std::fs::write(file(config.path()), text.to_string()).expect("write");
        let all = load(config.path()).expect("loaded");
        assert!(all[0].ext.downgraded && all[0].ext.actions.is_empty() && !all[0].off);
        assert!(!all[0].ext.understood(), "not run");
        assert!(!all[0].due(now()), "not due, however long ago it was");
        assert!(all[0].line().contains("2.1 settings were lost"), "{}", all[0].line());
        // Saved by this program again, it is still held (and still unreadable to a 2.0 program).
        save(config.path(), &all).expect("saved");
        let again = load(config.path()).expect("loaded");
        assert!(again[0].ext.downgraded && !again[0].due(now()));
        // Changed and saved with its settings: it runs again, and the mark goes with the settings.
        let fixed = checked(
            &again,
            New {
                name: "n".into(),
                prompt: "p".into(),
                folder: dir.path().into(),
                every: 3600,
                at: None,
                cron: None,
                mode: String::new(),
                model: None,
                ext: Some(ext(|e| e.tools = vec!["read_file".into()])),
            },
            true,
        )
        .expect("changed");
        assert!(!fixed.ext.downgraded && fixed.ext.understood());
        // One with its settings and the mark is as it was written.
        let kept = [fixed];
        save(config.path(), &kept).expect("saved");
        assert!(!load(config.path()).expect("loaded")[0].ext.downgraded);
    }

    #[test]
    fn a_time_limit_ends_a_run_that_ignores_the_term_and_a_run_within_it_is_left_alone() {
        // `started` is driven with a program that ignores TERM: the limit asks, then ends it.
        #[cfg(unix)]
        {
            let (config, dir) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("dir"));
            let script = dir.path().join("fake");
            std::fs::write(&script, "#!/bin/sh\ntrap '' TERM\nwhile :; do sleep 1; done\n").expect("script");
            std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("mode");
            let x = Schedule { ext: ext(|e| e.timeout = 1), folder: dir.path().into(), ..s(3600, None, 1000) };
            let runs = runs_folder(config.path(), "n");
            std::fs::create_dir_all(&runs).expect("runs");
            let mut r = Run { log: runs.join("r.log"), ..running(Proc::of(std::process::id()), now(), "r".into()) };
            let began = std::time::Instant::now();
            let outcome = started(&script, &x, "p", &runs, &mut r, None, |_| {}).expect("started");
            assert_eq!(outcome, Outcome::Failed { code: Some(TIMED_OUT) });
            assert!(began.elapsed() < std::time::Duration::from_secs(30));
            let log = std::fs::read_to_string(&r.log).expect("log");
            assert!(log.contains("time limit of 1s"), "{log}");
            // Within the limit, and none.
            std::fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
            for secs in [0, 30] {
                let x = Schedule { ext: ext(|e| e.timeout = secs), ..x.clone() };
                let outcome = started(&script, &x, "p", &runs, &mut r, None, |_| {}).expect("started");
                assert_eq!(outcome, Outcome::Ok, "limit {secs}");
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_run_is_given_its_tool_list_whole_and_a_run_that_waits_keeps_the_list_it_began_with() {
        let (config, dir) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("dir"));
        let (script, record) = (dir.path().join("fake"), dir.path().join("args"));
        std::fs::write(
            &script,
            format!("#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\n", record.display()),
        )
        .expect("script");
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("mode");
        let x = Schedule {
            ext: ext(|e| e.tools = vec!["read_file".into(), "mcp__docs__*".into()]),
            folder: dir.path().into(),
            ..s(3600, None, 1000)
        };
        let runs = runs_folder(config.path(), "n");
        std::fs::create_dir_all(&runs).expect("runs");
        let mut r = Run {
            log: runs.join("r.log"),
            tools: x.ext.tools.clone(),
            ..running(Proc::of(std::process::id()), now(), "r".into())
        };
        started(&script, &x, "p", &runs, &mut r, None, |_| {}).expect("started");
        let args = std::fs::read_to_string(&record).expect("args");
        let args: Vec<&str> = args.lines().collect();
        let at = args.iter().position(|a| *a == "--only-tools").expect("the list is given");
        assert_eq!(args[at + 1], "read_file,mcp__docs__*", "{args:?}");
        // The schedule is changed to allow more, or nothing is listed: the run that began with the list keeps it.
        let wider = Schedule { ext: Ext::default(), ..x.clone() };
        started(&script, &wider, "p", &runs, &mut r, None, |_| {}).expect("started");
        assert!(std::fs::read_to_string(&record).expect("args").contains("--only-tools\nread_file,mcp__docs__*\n"));
        // A schedule without a list gives none to its run.
        let mut free = Run { tools: vec![], ..r.clone() };
        started(&script, &wider, "p", &runs, &mut free, None, |_| {}).expect("started");
        assert!(!std::fs::read_to_string(&record).expect("args").contains("--only-tools"));
    }

    #[test]
    fn a_run_not_made_is_recorded_beside_the_locks_and_read_back() {
        let config = tempfile::tempdir().expect("config");
        assert_eq!(skip_read(config.path(), "n"), None);
        skip_write(config.path(), "n", 42, "outside its hours 09:00-17:00");
        assert_eq!(skip_read(config.path(), "n"), Some(Skip { at: 42, why: "outside its hours 09:00-17:00".into() }));
        assert!(skip_file(config.path(), "n").ends_with("schedules/n.skip"));
    }

    #[test]
    fn a_dry_run_is_confirmed_once_it_was_made_and_not_before() {
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        let x = Schedule { folder: folder.path().into(), ext: ext(|e| e.dry_first = true), ..s(3600, None, 1000) };
        let plain = Schedule { name: "plain".into(), ..x.clone() };
        let plain = Schedule { ext: Ext::default(), ..plain };
        save(c, &[x.clone(), plain]).expect("save");
        assert!(confirm(c, "n").expect_err("no dry run yet").to_string().contains("dry run yet"));
        assert!(confirm(c, "plain").expect_err("asked for none").to_string().contains("nothing to confirm"));
        assert!(confirm(c, "none").is_err());
        let dir = runs_folder(c, "n");
        std::fs::create_dir_all(&dir).expect("dir");
        let r = Run { dry: true, outcome: Outcome::Ok, started: 2000, ..running(GONE, 2000, dir.join("r.log")) };
        record(&dir, &r).expect("record");
        assert!(load(c).expect("load")[0].held());
        let done = confirm(c, "n").expect("confirmed");
        assert!(done.ext.confirmed && !done.held());
        assert!(load(c).expect("load")[0].ext.confirmed, "saved");
        assert!(confirm(c, "n").is_err(), "once");
    }
}
