//! The Automation view: what runs on its own, as the old Code Arena's has it, in four sections.
//!
//! - **Runs**: every run of what runs on its own, as the driver's `jobs` lists them (`jobs.rs` keeps the list):
//!   the schedules' runs, the Arena agents' runs started here, the background tasks and the loops. Those at work
//!   first, then the newest that ended. Each says what it is and where it stands ("Schedule · failed · 5 min ago"),
//!   how it went or what it does now, what it waits to be told, and its scope ("mode auto-edit · may change files ·
//!   in /w"); while the pointer is on it, Stop (while it runs), Open Log (a schedule's run: its output under it, read
//!   on as it grows), Open Session (the session a schedule's run ran as), Show Steps (an Arena run, followed step by
//!   step) and Open (a background task, in the Tasks view). The list is asked for again while one runs. A run that
//!   waits on a question the driver can put to it (a background task's or a loop's call beyond its mode, a
//!   schedule's run that could not ask) shows Allow once and Deny under it. An Arena run goes on in Arena whatever is
//!   done here, and is followed however long it runs: its steps say so, with Open in Arena, where it is stopped or
//!   what it waits on answered (Arena offers neither from here).
//! - **Schedules here**: a prompt Code Arena runs in a folder every so often, as a session of its own. Each shows
//!   its name (struck through while it is off), how often, "mode plan · next 2026-11-28 09:00", its folder, its
//!   prompt and "Last 2026-11-28 08:00: ok"; while the pointer is on it, Run it now (Stop while it runs), Edit…,
//!   Turn off (or on) and Remove. **New schedule** (the section's +) opens a form: its name, how often (every 30
//!   minutes to every 7 days), the time of day for a day's, its mode, its folder and what it does; Edit… opens the
//!   same form on a schedule (its name stays). A note says they run while this IDE is open, and with it closed once
//!   `code-arena schedule install` set the system's timer.
//!   First in it are the runs of `-p --keep-going`, which work on when their terminal closes: how each stands, where
//!   its output goes, and Stop.
//! - **Agents in Arena**: the person's Agent Studio agents and those shared with them. Run opens a form for what it
//!   is given, which says it runs in Arena with the agent's own access; the run is then a row of Runs, opened.
//! - **Scheduled tasks in Arena**: each with its cron, its last run and its next, and Run it now in Arena.
//!
//! The session's side is the driver's `ide_automation.rs` and `ide_jobs.rs`; what a change said comes as a corner
//! bubble.

use std::time::Duration;

use floem::action::exec_after;
use floem::event::EventListener;
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{CursorStyle, FlexWrap, Position, TextOverflow};
use floem::views::{
    Decorators, container, dyn_container, dyn_stack, empty, h_stack, h_stack_from_iter, label, scroll, stack, v_stack,
};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::automation_opts::{self as opts, Fields, Timing, Values};
use crate::icons::icon;
use crate::jobs::{Job, Jobs};
use crate::layers::{self, Place};
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::form::{self, Form};
use crate::widgets::tip::tooltip;
use crate::widgets::{MONO_FONT, Theme, action, bold, button, caps, dialog, line, toast};

/// Whether the view is in the window.
pub const READY: bool = true;

/// The command that asks for everything again.
const REFRESH: &str = "codeArena.automation.refresh";
/// "New Schedule…".
const NEW: &str = "codeArena.automation.newSchedule";

/// How often a schedule may run, as the form offers it: its value for the driver, and its words.
pub const EVERY: [(&str, &str); 7] = [
    ("30m", "30 minutes"),
    ("1h", "1 hour"),
    ("2h", "2 hours"),
    ("6h", "6 hours"),
    ("12h", "12 hours"),
    ("1d", "1 day"),
    ("7d", "7 days"),
];

/// The modes a schedule runs in: its value, its words, and what it means.
const MODES: [(&str, &str, &str); 4] = [
    ("plan", "Reads only", "It reads and says what it found or would do; it changes nothing."),
    ("ask", "Asks first", "Nobody is there to allow a change: each one is refused."),
    ("auto-edit", "Edits files", "It changes files in its folder; its commands are refused."),
    ("yolo", "Does anything", "Every change and command is allowed. Only for a folder you can lose."),
];

/// The note under the schedules.
const NOTE: &str = "Schedules start on the minute while this IDE is open. With it closed they run only once \
                    `code-arena schedule install` has set up a timer of the system's, which looks every 5 minutes, \
                    so a run may start up to 5 minutes late.";

/// How often the agent's run opened is asked for while it goes on, however long; less often once it has been
/// followed FOLLOW_LONG, and while it waits for its owner's answer in Arena (which may take hours).
const EVERY_RUN: Duration = Duration::from_secs(2);
const EVERY_RUN_SLOW: Duration = Duration::from_secs(30);
const FOLLOW_LONG: Duration = Duration::from_secs(600);

/// The kinds of job the Runs list shows: those that run on their own.
const KINDS: [&str; 4] = ["schedule", "arena", "sub-agent", "loop"];
/// How many runs that ended the list shows, under those at work.
const MOST_ENDED: usize = 20;
/// How often the jobs are asked for again while the view is shown and a run of the list is at work; less often once
/// it has read running for LONG_RUN_MS (where processes are not looked at, a run left marked running by an IDE that
/// was killed reads running for hours).
const EVERY_JOBS: Duration = Duration::from_secs(2);
const EVERY_JOBS_LONG: Duration = Duration::from_secs(30);
const LONG_RUN_MS: u64 = 10 * 60 * 1000;
/// How often a schedule's run that goes on is asked for what it wrote since, while its output is shown; less often
/// once QUIET_READS reads in a row brought nothing.
const EVERY_LOG: Duration = Duration::from_secs(1);
const EVERY_LOG_QUIET: Duration = Duration::from_secs(10);
const QUIET_READS: u32 = 30;
/// How much of a run's output is kept to show: its last part.
const MOST_TAIL: usize = 8 * 1024;
/// How many lines of a run's output are seen at once under its row; the rest of what is kept is scrolled to.
const MOST_SHOWN: f32 = 16.0;

/// A schedule, as the driver lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Sched {
    pub name: String,
    pub prompt: String,
    pub folder: String,
    /// "every 2h", "every 1d at 09:00".
    pub timing: String,
    /// How often, in seconds and as the driver takes it again ("2h", "45m"), and its time of day.
    pub every: u64,
    pub every_words: String,
    pub at: Option<String>,
    pub mode: String,
    pub on: bool,
    pub running: bool,
    pub next_words: String,
    pub last_words: Option<String>,
    pub last_status: Option<String>,
    /// What its newest run, which ended waiting, waits to be told.
    pub last_question: Option<String>,
    /// What 2.0 added: its cron and the words for it, whether it waits for its dry run to be confirmed, its
    /// conditions and policies in words, the line its newest run ended with, and what the form edits.
    pub cron: Option<String>,
    pub cron_words: Option<String>,
    pub held: bool,
    pub notes: Vec<String>,
    pub last_summary: Option<String>,
    pub triggers: Vec<String>,
    pub actions: Vec<String>,
    pub guard: String,
    pub hours: String,
    pub only_changes: bool,
    pub retries: u32,
    pub retry_delay: u64,
    pub timeout: u64,
    pub queue: bool,
    pub catch_up_skip: bool,
    pub dry_first: bool,
    /// What 2.1 added: its tool list, idle time (seconds), power ("", "ac" or "battery"), calendar windows and holidays,
    /// and whether a run the machine is not ready for waits.
    pub tools: Vec<String>,
    pub idle: u64,
    pub power: String,
    pub windows: Vec<String>,
    pub holidays: Vec<String>,
    pub if_unmet_wait: bool,
}

impl Sched {
    pub fn of(v: &Value) -> Sched {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Sched {
            name: s("name"),
            prompt: s("prompt"),
            folder: s("folder"),
            timing: s("timing"),
            every: v["every"].as_u64().unwrap_or(0),
            every_words: s("every_words"),
            at: v["at"].as_str().map(str::to_string),
            mode: s("mode"),
            on: v["on"].as_bool().unwrap_or(true),
            running: v["running"].as_bool().unwrap_or(false),
            next_words: s("next_words"),
            last_words: v["last_words"].as_str().map(str::to_string),
            last_status: v["last_status"].as_str().map(str::to_string),
            last_question: v["last_question"].as_str().map(str::to_string),
            cron: v["cron"].as_str().map(str::to_string),
            cron_words: v["cron_words"].as_str().map(str::to_string),
            held: v["held"].as_bool().unwrap_or(false),
            notes: strings(&v["notes"]),
            last_summary: v["last_summary"].as_str().map(str::to_string),
            triggers: v["triggers"]
                .as_array()
                .map(|a| a.iter().filter_map(|t| t["text"].as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            actions: v["actions"]
                .as_array()
                .map(|a| a.iter().filter_map(|t| t["text"].as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            guard: s("guard"),
            hours: s("hours"),
            only_changes: v["only_if_changes"].as_bool().unwrap_or(false),
            retries: v["retries"].as_u64().unwrap_or(0) as u32,
            retry_delay: v["retry_delay"].as_u64().unwrap_or(0),
            timeout: v["timeout"].as_u64().unwrap_or(0),
            queue: v["overlap"].as_str() == Some("queue"),
            catch_up_skip: v["catch_up"].as_str() == Some("skip"),
            dry_first: v["dry_first"].as_bool().unwrap_or(false),
            tools: strings(&v["tools"]),
            idle: v["idle"].as_u64().unwrap_or(0),
            power: s("power"),
            windows: strings(&v["windows"]),
            holidays: strings(&v["holidays"]),
            if_unmet_wait: v["if_unmet"].as_str() == Some("wait"),
        }
    }

    /// Its timing in words: a cron's own words ("every weekday at 09:00") when it has them.
    pub fn when_words(&self) -> String {
        self.cron_words.clone().unwrap_or_else(|| self.timing.clone())
    }

    /// "only if `test -f x` exits 0 · on a new tag": its conditions, triggers and actions in words, one line.
    pub fn notes_line(&self) -> String {
        self.notes.join(" \u{b7} ")
    }

    /// Whether its newest run went badly: it failed, or was cut short (drawn alike).
    pub fn went_badly(&self) -> bool {
        !self.running && self.last_status.as_deref().is_some_and(|x| x.starts_with("failed") || x == "interrupted")
    }

    /// Whether its newest run ended waiting for a decision.
    pub fn waits(&self) -> bool {
        !self.running && self.last_status.as_deref().is_some_and(|x| x.starts_with("waiting"))
    }

    /// How often, its time of day and its mode, as the form shows them to change it: as it has them (an interval the
    /// form does not offer too), and no time of day when it has none, so that a change sends none back.
    pub fn form_fields(&self) -> (String, String, &'static str) {
        let every = if self.every_words.is_empty() || (self.every == 0 && !self.triggers.is_empty()) {
            "1d".to_string()
        } else {
            self.every_words.clone()
        };
        let mode = MODES.iter().find(|m| m.0 == self.mode).map_or("plan", |m| m.0);
        (every, self.at.clone().unwrap_or_default(), mode)
    }

    /// Whether it runs at a time of day with the interval chosen in the form: one of a day or more. Of the form's
    /// own intervals those of days end in "d"; its own interval may be one the form does not offer ("36h").
    pub fn by_day(own: Option<&Sched>, every: &str) -> bool {
        own.filter(|s| s.every_words == every).map_or_else(|| every.ends_with('d'), |s| s.every >= 86_400)
    }

    /// Its first action: Stop while it runs, else Run now. Its codicon, its tip and what it sends.
    pub fn first_act(&self) -> (&'static str, &'static str, Value) {
        if self.running {
            ("debug-stop", "Stop it", json!({"type": "schedule_stop", "name": self.name}))
        } else {
            ("play", "Run it now", json!({"type": "schedule_run", "name": self.name}))
        }
    }

    /// "mode plan · next 2026-11-28 09:00" (no next while it is off).
    pub fn mode_line(&self) -> String {
        if self.on && !self.next_words.is_empty() {
            format!("mode {} \u{b7} next {}", self.mode, self.next_words)
        } else {
            format!("mode {} \u{b7} off", self.mode)
        }
    }

    /// "Last 2026-11-28 08:00: ok", "Running now…", or "Not run yet".
    pub fn last_line(&self) -> String {
        if self.running {
            return "Running now\u{2026}".into();
        }
        match (&self.last_words, &self.last_status) {
            (Some(w), Some(s)) => format!("Last {w}: {s}"),
            (Some(w), None) => format!("Last {w}"),
            _ => "Not run yet".into(),
        }
    }
}

/// An agent in Arena.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub mine: bool,
    pub owner: String,
}

impl Agent {
    pub fn of(v: &Value) -> Agent {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Agent {
            id: s("id"),
            name: s("name"),
            description: s("description"),
            enabled: v["enabled"].as_bool().unwrap_or(true),
            mine: v["mine"].as_bool().unwrap_or(true),
            owner: s("owner"),
        }
    }

    /// What is said under its name: its description, whose it is when it is shared, and whether it is off.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if !self.description.is_empty() {
            parts.push(self.description.clone());
        }
        if !self.mine {
            parts.push(format!("Shared by {}", if self.owner.is_empty() { "someone" } else { &self.owner }));
        }
        if !self.enabled {
            parts.push("Off".into());
        }
        parts.join(" \u{b7} ")
    }
}

/// A run of `-p --keep-going`, which works on when its terminal closes: seen and stopped here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeptRun {
    pub id: String,
    /// Its prompt's first line.
    pub prompt: String,
    pub folder: String,
    pub state: String,
    pub alive: bool,
    /// The file its output goes to once its terminal is gone.
    pub log: Option<String>,
}

impl KeptRun {
    pub fn of(v: &Value) -> KeptRun {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        KeptRun {
            id: s("id"),
            prompt: s("prompt").lines().next().unwrap_or("").to_string(),
            folder: s("folder"),
            state: s("state"),
            alive: v["alive"].as_bool().unwrap_or(false),
            log: v["log"].as_str().map(str::to_string),
        }
    }

    /// What its button says: a dead one is kept from being started again.
    pub fn stop_words(&self) -> &'static str {
        if self.alive { "Stop it" } else { "Do not start it again" }
    }
}

/// A scheduled task in Arena.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Task {
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// Its cron and time zone, or the events it runs on.
    pub when: String,
    pub enabled: bool,
    pub running: bool,
    pub next_words: Option<String>,
    pub last_status: Option<String>,
    pub last_words: Option<String>,
}

impl Task {
    pub fn of(v: &Value) -> Task {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let o = |k: &str| v[k].as_str().filter(|x| !x.is_empty()).map(str::to_string);
        Task {
            id: s("id"),
            name: s("name"),
            prompt: s("prompt"),
            when: s("when"),
            enabled: v["enabled"].as_bool().unwrap_or(true),
            running: v["running"].as_bool().unwrap_or(false),
            next_words: o("next_words"),
            last_status: o("last_status"),
            last_words: o("last_words"),
        }
    }

    /// "0 9 * * * Asia/Tehran · last run done 2026-11-27 09:00 · next 2026-11-28 09:00".
    pub fn line(&self) -> String {
        let mut s = self.when.clone();
        if self.running {
            s.push_str(" \u{b7} running now");
        } else if let Some(st) = &self.last_status {
            s.push_str(&format!(" \u{b7} last run {st}"));
            if let Some(w) = &self.last_words {
                s.push_str(&format!(" {w}"));
            }
        }
        if !self.enabled {
            s.push_str(" \u{b7} off");
        } else if let Some(n) = &self.next_words {
            s.push_str(&format!(" \u{b7} next {n}"));
        }
        s
    }
}

/// One step of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Step {
    pub name: String,
    pub status: String,
    /// Its output, or its error when it failed.
    pub said: String,
    pub failed: bool,
}

/// An agent's run, followed here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub agent: String,
    pub run: String,
    pub status: String,
    pub ended: bool,
    pub waiting: bool,
    /// How it ended, in a line (once it ended or waits).
    pub told: String,
    pub error: Option<String>,
    pub steps: Vec<Step>,
    /// Its page in Arena, where it is stopped or what it waits on answered (Arena offers neither from here).
    pub link: Option<String>,
    /// How many times it was asked for.
    pub asked: u32,
    /// The next ask is set to go a while later: one chain of asks, whatever replies come (a row closed and opened
    /// again, a reply to an ask sent before).
    pub next: bool,
}

impl Run {
    /// An `arena_agent_run_get` reply taken into the run followed.
    pub fn took(&mut self, v: &Value) {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        if let Some(e) = v["error"].as_str().filter(|_| v["status"].is_null()) {
            self.error = Some(e.to_string());
            self.ended = true;
            return;
        }
        self.status = s("status");
        self.ended = v["ended"].as_bool().unwrap_or(false);
        self.waiting = v["waiting"].as_bool().unwrap_or(false);
        self.told = s("told");
        self.link = v["link"].as_str().filter(|l| !l.is_empty()).map(str::to_string).or(self.link.take());
        self.steps = v["steps"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|st| {
                        let error = st["error"].as_str().filter(|e| !e.is_empty());
                        Step {
                            name: st["name"].as_str().or(st["kind"].as_str()).unwrap_or("Step").to_string(),
                            status: st["status"].as_str().unwrap_or("").to_string(),
                            said: error.or(st["output"].as_str()).unwrap_or("").trim().to_string(),
                            failed: error.is_some(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    /// Whether to ask for it again: it goes on (it runs, or waits for its owner in Arena), however long.
    pub fn again(&self) -> bool {
        !self.ended && self.error.is_none()
    }

    /// How long after it is asked for again: less often while it waits, and once it has been followed long.
    pub fn every(&self) -> Duration {
        let followed = EVERY_RUN * self.asked;
        if self.waiting || followed >= FOLLOW_LONG { EVERY_RUN_SLOW } else { EVERY_RUN }
    }

    /// Whether the reply just taken in sets the next ask going: it goes on, and none is set to go already.
    pub fn arm(&mut self) -> bool {
        let go = self.again() && !self.next;
        self.next |= go;
        go
    }

    /// Whether the ask that was set to go goes now (once), while it goes on.
    pub fn fire(&mut self) -> bool {
        let go = std::mem::take(&mut self.next) && self.again();
        self.asked += u32::from(go);
        go
    }

    /// Its line over the steps: "Reviewer: running… It goes on in Arena …", what it waits on, or how it ended.
    pub fn head(&self) -> String {
        if let Some(e) = &self.error {
            return format!("{}: {e}", self.agent);
        }
        if self.ended {
            return self.told.clone();
        }
        if self.waiting {
            return format!("{} Open in Arena to answer it.", self.told);
        }
        format!(
            "{}: {}\u{2026} It goes on in Arena whatever is done here: Open in Arena to stop it.",
            self.agent,
            if self.status.is_empty() { "starting" } else { &self.status }
        )
    }
}

/// A step's codicon by its status.
pub fn step_icon(status: &str) -> &'static str {
    match status {
        "done" | "ok" | "succeeded" => "pass",
        "failed" | "error" => "error",
        "running" => "loading",
        "skipped" | "stopped" => "circle-slash",
        _ => "circle-large",
    }
}

/// What a new schedule sends, from the form's fields, or a change of the schedule of that name (`edit`); why not,
/// when a field is missing or wrong. `at`: its time of day, for an interval of a day or more only (empty: none).
pub fn save_message(
    name: &str,
    every: &str,
    at: Option<&str>,
    mode: &str,
    folder: &str,
    prompt: &str,
    edit: bool,
) -> Result<Value, &'static str> {
    if name.trim().is_empty() {
        return Err("Give the schedule a name.");
    }
    if prompt.trim().is_empty() {
        return Err("Say what it does.");
    }
    if folder.trim().is_empty() {
        return Err("Say the folder it runs in.");
    }
    let at = at.map(str::trim).filter(|a| !a.is_empty());
    if at.is_some_and(|a| !is_hhmm(a)) {
        return Err("The time of day is like 09:00.");
    }
    let mut m = json!({"type": "schedule_save", "name": name.trim(), "every": every, "mode": mode,
                       "folder": folder.trim(), "prompt": prompt.trim()});
    if let Some(at) = at {
        m["at"] = json!(at);
    }
    if edit {
        m["edit"] = json!(true);
    }
    Ok(m)
}

/// Whether a job is at work: it runs, or waits to be told something.
pub fn at_work(j: &Job) -> bool {
    j.state == "running" || j.state == "waiting"
}

/// The runs the Runs list shows, from the jobs as the driver lists them (newest first): every one at work, then
/// the newest MOST_ENDED that ended.
pub fn runs_of(all: &[Job]) -> Vec<Job> {
    let (mut shown, ended): (Vec<&Job>, Vec<&Job>) =
        all.iter().filter(|j| KINDS.contains(&j.kind.as_str())).partition(|j| at_work(j));
    shown.extend(ended.into_iter().take(MOST_ENDED));
    shown.into_iter().cloned().collect()
}

/// How long after the jobs are to be asked for again (the view shown): while a schedule's run or a background task
/// is at work, whose end nothing else tells this view; less often for one that has read running long. An Arena run
/// is told by its own asks (Show Steps), a loop by the turns it runs (`turn_end`), and either may read running for
/// hours: asking for them would never stop.
pub fn next_ask(all: &[Job], now_ms: u64) -> Option<Duration> {
    all.iter()
        .filter(|j| matches!(j.kind.as_str(), "schedule" | "sub-agent") && j.state == "running")
        .map(|j| match j.started_ms {
            Some(b) if now_ms.saturating_sub(b) > LONG_RUN_MS => EVERY_JOBS_LONG,
            _ => EVERY_JOBS,
        })
        .min()
}

/// Whether a schedule is read as running whose run the jobs no longer say is: it was read before its run ended.
pub fn behind(schedules: &[Sched], all: &[Job]) -> bool {
    schedules
        .iter()
        .any(|s| s.running && !all.iter().any(|j| j.kind == "schedule" && j.title == s.name && j.state == "running"))
}

/// Whether the schedules are asked for again, by a jobs reply that finds them `behind` (`lagging`: one that did was
/// asked about already): once for each time they lag, so a reply of theirs, which asks for the jobs, never makes a
/// loop of asks when the two say otherwise for longer.
pub fn reread(lagging: &mut bool, behind: bool) -> bool {
    let go = behind && !*lagging;
    *lagging = behind;
    go
}

/// The question asked before a run's session is opened when the run worked in another folder than the one open
/// (`here`): Open Session works in the session's own folder.
pub fn elsewhere(j: &Job, here: &str) -> Option<String> {
    let bare = |f: &str| f.trim_end_matches(['/', '\\']).to_string();
    (!j.folder.is_empty() && !here.is_empty() && bare(&j.folder) != bare(here))
        .then(|| format!("Open Session works in {}", j.folder))
}

/// What a run's row offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Stop,
    /// A schedule's run: its output, under its row.
    Log,
    /// An Arena run: its steps, under its row.
    Steps,
    /// The session a schedule's run ran as.
    Session,
    /// A background task, in the Tasks view.
    Open,
}

impl Act {
    /// Its codicon and its tip.
    pub fn looks(self) -> (&'static str, &'static str) {
        match self {
            Act::Stop => ("debug-stop", "Stop"),
            Act::Log => ("output", "Open Log"),
            Act::Steps => ("list-tree", "Show Steps"),
            Act::Session => ("comment-discussion", "Open Session"),
            Act::Open => ("go-to-file", "Open"),
        }
    }
}

/// What a run's row offers: Stop while it is at work (not an Arena run, which goes on in Arena whatever is done
/// here, nor a schedule's run that waits for a decision, of which nothing runs), and the way to what it did: a
/// schedule's run's session only once nothing of it runs (its `code-arena -p` writes it till then).
pub fn acts_of(j: &Job) -> Vec<Act> {
    let mut acts = Vec::new();
    if at_work(j) && j.kind != "arena" && !(j.kind == "schedule" && j.state == "waiting") {
        acts.push(Act::Stop);
    }
    match j.kind.as_str() {
        "schedule" => {
            acts.push(Act::Log);
            if j.owner.is_some() && j.state != "running" {
                acts.push(Act::Session);
            }
        }
        "arena" => acts.push(Act::Steps),
        "sub-agent" => acts.push(Act::Open),
        _ => {}
    }
    acts
}

/// How a run went or goes, as its row says it under where it stands: none while it waits on a question its row
/// shows (a task's "Waits for you: …" says the question again).
pub fn result_line(j: &Job) -> Option<String> {
    let asks = j.state == "waiting" && j.question.as_deref().is_some_and(|q| !q.is_empty());
    j.result.clone().filter(|r| !r.is_empty() && !asks)
}

/// The most lines of what a call that waits was asked with that its row shows, and the most characters of each.
const ASKED_LINES: usize = 12;
const ASKED_LINE: usize = 200;

/// What the call a run waits on was asked with, as its row shows it under the question (the chat's card shows it
/// too): of an edit the lines it would change, as the driver has them; else each argument by its name, a text on the
/// lines after it, the first ASKED_LINES lines in all. None when it does not wait, or the driver gave none.
pub fn asked_with(j: &Job) -> Option<String> {
    if j.state != "waiting" || j.arguments.is_null() {
        return None;
    }
    if !j.change.is_empty() {
        return Some(j.change.join("\n"));
    }
    let a = crate::agent::calls::asked(&j.arguments);
    let mut lines: Vec<String> = a.short.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    for (k, text) in &a.code {
        lines.push(format!("{k}:"));
        lines.extend(text.lines().map(|l| format!("  {l}")));
    }
    lines.extend(a.rest.iter().flat_map(|r| r.lines().map(str::to_string)));
    let more = lines.len().saturating_sub(ASKED_LINES);
    lines.truncate(ASKED_LINES);
    for l in lines.iter_mut().filter(|l| l.chars().count() > ASKED_LINE) {
        *l = l.chars().take(ASKED_LINE).chain(std::iter::once('…')).collect();
    }
    if more > 0 {
        lines.push(format!("… {more} more lines"));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// What answers the question a run waits on, yes (Allow once) or no, when it can be answered here: it waits, and the
/// driver gave its question's number (an Arena run's is answered in Arena). A late answer names a question that was
/// answered already, and settles nothing.
pub fn answer_message(j: &Job, yes: bool) -> Option<Value> {
    let ask = j.ask.filter(|_| j.state == "waiting")?;
    Some(json!({"type": "job_answer", "id": j.id, "ask": ask, "answer": if yes { "yes" } else { "no" }}))
}

/// A time (milliseconds since 1970) as a row says it, in local time: "09:00" on the day of `now_ms`, else
/// "2026-11-28 09:00". A time, not a time ago: a row is drawn again only when its job changes.
pub fn clock(ms: u64, now_ms: u64) -> String {
    use chrono::{Local, TimeZone};
    let at = |ms: u64| Local.timestamp_millis_opt(ms as i64).single();
    match (at(ms), at(now_ms)) {
        (Some(t), Some(now)) if t.date_naive() == now.date_naive() => t.format("%H:%M").to_string(),
        (Some(t), _) => t.format("%Y-%m-%d %H:%M").to_string(),
        _ => String::new(),
    }
}

/// What a run is and where it stands: "Schedule · failed · 09:02", "Background task · running since 09:00".
pub fn state_line(j: &Job, now_ms: u64) -> String {
    let kind = match j.kind.as_str() {
        "shell" => "Command",
        "task" => "Task",
        "debug" => "Debug session",
        "schedule" => "Schedule",
        "arena" => "Arena agent",
        "sub-agent" => "Background task",
        "loop" => "Loop",
        k => k,
    };
    let state = match j.state.as_str() {
        "waiting" => "waiting for a decision",
        "completed" => "done",
        s => s,
    };
    let when = match (j.started_ms, j.ended_ms) {
        (_, Some(e)) => format!(" \u{b7} {}", clock(e, now_ms)),
        (Some(b), None) if j.state == "running" => format!(" since {}", clock(b, now_ms)),
        _ => String::new(),
    };
    format!("{kind} \u{b7} {state}{when}")
}

/// What a run may do: "mode auto-edit · may change files · in /w"; an Arena run's is Arena's.
pub fn scope_line(j: &Job) -> String {
    if j.kind == "arena" {
        return "In Arena, with the agent's own tools and access".into();
    }
    let mut parts = Vec::new();
    if !j.mode.is_empty() {
        parts.push(format!("mode {}", j.mode));
    }
    parts.push(if j.edits { "may change files" } else { "changes no file" }.to_string());
    if !j.folder.is_empty() {
        parts.push(format!("in {}", j.folder));
    }
    parts.join(" \u{b7} ")
}

/// A run's codicon by where it stands.
pub fn state_icon(state: &str) -> &'static str {
    match state {
        "running" => "loading",
        "waiting" => "question",
        "completed" => "pass",
        "failed" => "error",
        "interrupted" => "warning",
        "stopped" => "circle-slash",
        _ => "circle-large",
    }
}

/// A schedule's run's output as its row shows it: its last part, read on as it grows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tail {
    /// The run's job id: `schedule:NAME/RUN`.
    pub id: String,
    pub text: String,
    /// Where what was read of its log ends: where the next read begins.
    pub at: u64,
    /// Its first part is not shown.
    pub cut: bool,
    /// The run has ended and all it wrote was read.
    pub ended: bool,
    pub error: Option<String>,
    /// What it wrote since was asked for, and not told yet: one ask at a time.
    pub asked: bool,
    /// How many reads in a row brought nothing, while it goes on.
    pub quiet: u32,
}

impl Tail {
    pub fn of(id: &str) -> Tail {
        Tail { id: id.to_string(), ..Tail::default() }
    }

    /// Its schedule's name and its run's id.
    fn parts(&self) -> Option<(&str, &str)> {
        self.id.strip_prefix("schedule:")?.split_once('/')
    }

    /// Whether a reply of this run's is to what was asked last: from where what was read ends (a reply to an ask
    /// before it, of a row closed and opened again, is not taken in twice).
    pub fn fits(&self, m: &Value) -> bool {
        self.is(m) && m["after"].as_u64().unwrap_or(0) == self.at
    }

    /// The ask for what it wrote since what was read.
    pub fn ask(&self) -> Option<Value> {
        let (name, run) = self.parts()?;
        Some(json!({"type": "schedule_log", "name": name, "run": run, "after": self.at}))
    }

    /// Whether a `schedule_log` reply is of this run.
    pub fn is(&self, m: &Value) -> bool {
        self.parts().is_some_and(|(name, run)| m["name"] == name && m["run"] == run)
    }

    /// A `schedule_log` reply taken in: its text put at the end, the oldest let go past MOST_TAIL (from a line's
    /// start).
    pub fn took(&mut self, m: &Value) {
        if let Some(e) = m["error"].as_str() {
            (self.error, self.ended) = (Some(e.to_string()), true);
            return;
        }
        // What came between was left out: what is shown no longer leads on to it.
        if m["cut"].as_bool() == Some(true) {
            self.text.clear();
            self.cut = true;
        }
        self.text.push_str(m["text"].as_str().unwrap_or(""));
        if self.text.len() > MOST_TAIL {
            let mut from = self.text.len() - MOST_TAIL;
            while !self.text.is_char_boundary(from) {
                from += 1;
            }
            if let Some(nl) = self.text[from..].find('\n') {
                from += nl + 1;
            }
            self.text.drain(..from);
            self.cut = true;
        }
        let text = m["text"].as_str().unwrap_or("");
        self.quiet = if text.is_empty() { self.quiet.saturating_add(1) } else { 0 };
        self.at = m["at"].as_u64().unwrap_or(self.at);
        self.ended = m["ended"].as_bool().unwrap_or(false);
    }

    /// How long after it is asked again for what it wrote since: less often once it has written nothing for a while.
    pub fn next_in(&self) -> Duration {
        if self.quiet < QUIET_READS { EVERY_LOG } else { EVERY_LOG_QUIET }
    }

    /// What its row shows of it: all that is kept, scrolled through.
    pub fn shown(&self) -> &str {
        self.text.trim_end_matches('\n')
    }

    /// What is said over its output: why there is none, or that its first part is left out (and how to have it all).
    pub fn note(&self) -> Option<String> {
        if let Some(e) = &self.error {
            return Some(e.clone());
        }
        let (name, run) = self.parts()?;
        if self.cut {
            return Some(format!("Its first part is left out: `code-arena schedule logs {name} {run}` writes it all."));
        }
        (self.ended && self.text.trim().is_empty()).then(|| "It wrote nothing.".to_string())
    }
}

/// "09:00".
fn is_hhmm(at: &str) -> bool {
    at.split_once(':').is_some_and(|(h, m)| {
        h.len() <= 2 && m.len() == 2 && h.parse::<u32>().is_ok_and(|h| h < 24) && m.parse::<u32>().is_ok_and(|m| m < 60)
    })
}

/// The strings of a JSON array.
fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// A list from Arena: its items, or why there are none to show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub error: Option<String>,
}

/// The view's state in a window.
#[derive(Clone, Copy)]
struct Auto {
    schedules: RwSignal<Option<Vec<Sched>>>,
    kept: RwSignal<Vec<KeptRun>>,
    /// The session's folder, where a new schedule runs unless another is said.
    folder: RwSignal<String>,
    agents: RwSignal<Option<Listed<Agent>>>,
    tasks: RwSignal<Option<Listed<Task>>>,
    /// Which sections are open: Runs, Schedules here, Agents in Arena, Scheduled tasks in Arena.
    open: [RwSignal<bool>; 4],
    /// The run of the Runs list opened (its job id): its output or its steps shown under it.
    opened: RwSignal<Option<String>>,
    /// The opened Arena run, as it was last read.
    run: RwSignal<Option<Run>>,
    /// The opened schedule's run's output.
    tail: RwSignal<Option<Tail>>,
    /// Whether the jobs are to be asked for again (one at a time).
    asking: RwSignal<bool>,
    /// How many of the view are drawn: the jobs are asked for again only while one is.
    views: RwSignal<u32>,
    /// The schedules were asked for again as the jobs found them behind (see [`reread`]).
    lagging: RwSignal<bool>,
    form: Form,
    /// The schedule the form changes; none while it adds one.
    editing: RwSignal<Option<Sched>>,
    name: RwSignal<String>,
    every: RwSignal<String>,
    at: RwSignal<String>,
    mode: RwSignal<&'static str>,
    dir: RwSignal<String>,
    prompt: RwSignal<String>,
    /// How its time is said, what that means (the driver's preview), and the cron.
    timing: RwSignal<Timing>,
    words: RwSignal<String>,
    cron: RwSignal<String>,
    preview: RwSignal<String>,
    /// Counts the previews asked for: only the last one asked, a moment after typing stopped, is sent.
    asked: RwSignal<u32>,
    /// The second form: conditions, triggers, actions and policies.
    more: Form,
    guard: RwSignal<String>,
    hours: RwSignal<String>,
    only_changes: RwSignal<bool>,
    retries: RwSignal<String>,
    retry_delay: RwSignal<String>,
    timeout: RwSignal<String>,
    queue: RwSignal<bool>,
    catch_up_skip: RwSignal<bool>,
    dry_first: RwSignal<bool>,
    tools: RwSignal<String>,
    idle: RwSignal<String>,
    power: RwSignal<&'static str>,
    windows: RwSignal<String>,
    holidays: RwSignal<String>,
    if_unmet_wait: RwSignal<bool>,
    ci: RwSignal<String>,
    issue: RwSignal<String>,
    pr: RwSignal<bool>,
    chat: RwSignal<bool>,
    commit: RwSignal<bool>,
    tag: RwSignal<bool>,
    signal: RwSignal<bool>,
    files: RwSignal<String>,
    after: RwSignal<String>,
    run_ok: RwSignal<String>,
    run_fail: RwSignal<String>,
    write: RwSignal<String>,
    notify: RwSignal<&'static str>,
    hook: RwSignal<String>,
    /// The triggers and actions the fields are not for, kept as they are.
    rest: RwSignal<(Vec<String>, Vec<String>)>,
    /// A schedule's history, as words, and whose.
    hist: Form,
    hist_name: RwSignal<String>,
    hist_text: RwSignal<String>,
    /// The form for what an agent is given, and the agent it runs.
    give: Form,
    given: RwSignal<String>,
    agent: RwSignal<Option<Agent>>,
}

impl crate::ext::State for Auto {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Auto {
            schedules: s.create_rw_signal(None),
            kept: s.create_rw_signal(Vec::new()),
            folder: s.create_rw_signal(String::new()),
            agents: s.create_rw_signal(None),
            tasks: s.create_rw_signal(None),
            open: [
                s.create_rw_signal(true),
                s.create_rw_signal(true),
                s.create_rw_signal(true),
                s.create_rw_signal(true),
            ],
            opened: s.create_rw_signal(None),
            run: s.create_rw_signal(None),
            tail: s.create_rw_signal(None),
            asking: s.create_rw_signal(false),
            views: s.create_rw_signal(0),
            lagging: s.create_rw_signal(false),
            form: Form::new(ui),
            editing: s.create_rw_signal(None),
            name: s.create_rw_signal(String::new()),
            every: s.create_rw_signal("1d".to_string()),
            at: s.create_rw_signal("09:00".to_string()),
            mode: s.create_rw_signal("plan"),
            dir: s.create_rw_signal(String::new()),
            prompt: s.create_rw_signal(String::new()),
            timing: s.create_rw_signal(Timing::Words),
            words: s.create_rw_signal("every weekday at 9".to_string()),
            cron: s.create_rw_signal(String::new()),
            preview: s.create_rw_signal(String::new()),
            asked: s.create_rw_signal(0),
            more: Form::new(ui),
            guard: s.create_rw_signal(String::new()),
            hours: s.create_rw_signal(String::new()),
            only_changes: s.create_rw_signal(false),
            retries: s.create_rw_signal("0".to_string()),
            retry_delay: s.create_rw_signal(String::new()),
            timeout: s.create_rw_signal(String::new()),
            queue: s.create_rw_signal(false),
            catch_up_skip: s.create_rw_signal(false),
            dry_first: s.create_rw_signal(false),
            tools: s.create_rw_signal(String::new()),
            idle: s.create_rw_signal(String::new()),
            power: s.create_rw_signal("any"),
            windows: s.create_rw_signal(String::new()),
            holidays: s.create_rw_signal(String::new()),
            if_unmet_wait: s.create_rw_signal(false),
            ci: s.create_rw_signal(String::new()),
            issue: s.create_rw_signal(String::new()),
            pr: s.create_rw_signal(false),
            chat: s.create_rw_signal(false),
            commit: s.create_rw_signal(false),
            tag: s.create_rw_signal(false),
            signal: s.create_rw_signal(false),
            files: s.create_rw_signal(String::new()),
            after: s.create_rw_signal(String::new()),
            run_ok: s.create_rw_signal(String::new()),
            run_fail: s.create_rw_signal(String::new()),
            write: s.create_rw_signal(String::new()),
            notify: s.create_rw_signal("none"),
            hook: s.create_rw_signal(String::new()),
            rest: s.create_rw_signal((Vec::new(), Vec::new())),
            hist: Form::new(ui),
            hist_name: s.create_rw_signal(String::new()),
            hist_text: s.create_rw_signal(String::new()),
            give: Form::new(ui),
            given: s.create_rw_signal(String::new()),
            agent: s.create_rw_signal(None),
        }
    }
}

fn state(ui: Ui) -> Auto {
    ui.state::<Auto>()
}

/// Everything asked for again.
fn refresh(send: &Send) {
    send(json!({"type": "jobs"}));
    send(json!({"type": "automation"}));
    send(json!({"type": "kept_runs"}));
    send(json!({"type": "arena_agents"}));
    send(json!({"type": "arena_tasks"}));
}

/// The form's fields as a new schedule begins with them.
fn afresh(st: Auto) {
    st.editing.set(None);
    st.name.set(String::new());
    st.prompt.set(String::new());
    st.every.set("1d".into());
    st.at.set("09:00".into());
    st.mode.set("plan");
    st.timing.set(Timing::Words);
    st.words.set("every weekday at 9".into());
    st.cron.set(String::new());
    st.preview.set(String::new());
    set_options(st, &Sched::default());
}

/// The second form's fields as a schedule has them (a new one: none of them set).
fn set_options(st: Auto, s: &Sched) {
    let f = Fields::of(&s.triggers, &s.actions);
    st.guard.set(s.guard.clone());
    st.hours.set(s.hours.clone());
    st.only_changes.set(s.only_changes);
    st.retries.set(s.retries.to_string());
    st.retry_delay.set(opts::seconds_words(s.retry_delay));
    st.timeout.set(opts::seconds_words(s.timeout));
    st.queue.set(s.queue);
    st.catch_up_skip.set(s.catch_up_skip);
    st.dry_first.set(s.dry_first);
    st.tools.set(s.tools.join(", "));
    st.idle.set(opts::seconds_words(s.idle));
    st.power.set(match s.power.as_str() {
        "ac" => "ac",
        "battery" => "battery",
        _ => "any",
    });
    st.windows.set(s.windows.join("; "));
    st.holidays.set(s.holidays.join(", "));
    st.if_unmet_wait.set(s.if_unmet_wait);
    st.ci.set(f.ci);
    st.issue.set(f.issue);
    st.pr.set(f.pr);
    st.chat.set(f.chat);
    st.commit.set(f.commit);
    st.tag.set(f.tag);
    st.signal.set(f.signal);
    st.files.set(f.files);
    st.after.set(f.after);
    st.run_ok.set(f.run_ok);
    st.run_fail.set(f.run_fail);
    st.write.set(f.write);
    st.notify.set(f.notify);
    st.hook.set(f.hook);
    st.rest.set((f.rest_triggers, f.rest_actions));
}

/// What the forms hold besides the basics, as the driver is told it.
fn values(st: Auto) -> Values {
    let (rest_triggers, rest_actions) = st.rest.get_untracked();
    Values {
        timing: st.timing.get_untracked(),
        words: st.words.get_untracked(),
        cron: st.cron.get_untracked(),
        guard: st.guard.get_untracked(),
        hours: st.hours.get_untracked(),
        only_changes: st.only_changes.get_untracked(),
        retries: st.retries.get_untracked(),
        retry_delay: st.retry_delay.get_untracked(),
        timeout: st.timeout.get_untracked(),
        queue: st.queue.get_untracked(),
        catch_up_skip: st.catch_up_skip.get_untracked(),
        dry_first: st.dry_first.get_untracked(),
        tools: st.tools.get_untracked(),
        idle: st.idle.get_untracked(),
        power: st.power.get_untracked(),
        windows: st.windows.get_untracked(),
        holidays: st.holidays.get_untracked(),
        if_unmet_wait: st.if_unmet_wait.get_untracked(),
        fields: Fields {
            commit: st.commit.get_untracked(),
            tag: st.tag.get_untracked(),
            signal: st.signal.get_untracked(),
            files: st.files.get_untracked(),
            after: st.after.get_untracked(),
            ci: st.ci.get_untracked(),
            issue: st.issue.get_untracked(),
            pr: st.pr.get_untracked(),
            chat: st.chat.get_untracked(),
            run_ok: st.run_ok.get_untracked(),
            run_fail: st.run_fail.get_untracked(),
            write: st.write.get_untracked(),
            notify: st.notify.get_untracked(),
            hook: st.hook.get_untracked(),
            rest_triggers,
            rest_actions,
        },
    }
}

/// Asks the driver what the time typed means, once typing has stopped for a moment.
fn ask_preview(ui: Ui, send: &Send) {
    let st = state(ui);
    let n = st.asked.get_untracked() + 1;
    st.asked.set(n);
    let send = send.clone();
    exec_after(Duration::from_millis(300), move |_| {
        if st.asked.try_get_untracked() != Some(n) {
            return;
        }
        let m = match st.timing.get_untracked() {
            Timing::Words if !st.words.get_untracked().trim().is_empty() => {
                json!({"type": "schedule_words", "text": st.words.get_untracked().trim()})
            }
            Timing::Cron if !st.cron.get_untracked().trim().is_empty() => {
                json!({"type": "schedule_words", "cron": st.cron.get_untracked().trim()})
            }
            Timing::Every => json!({"type": "schedule_words", "every": st.every.get_untracked(),
                                    "at": st.at.get_untracked()}),
            _ => {
                st.preview.set(String::new());
                return;
            }
        };
        send(m);
    });
}

/// The New schedule form opened, its folder the session's.
fn new_schedule(ui: Ui) {
    let st = state(ui);
    // After a change of one: begun afresh.
    if st.editing.with_untracked(Option::is_some) {
        st.form.close();
        afresh(st);
    }
    // Opened afresh, it offers the session's folder now (another may have been opened since).
    let folder = st.folder.get_untracked();
    if !st.form.open.get_untracked() && !folder.is_empty() && st.dir.with_untracked(|d| *d != folder) {
        st.dir.set(folder);
    }
    st.form.show(None);
}

/// The form opened on a schedule, to change it: its fields as it has them.
fn edit_schedule(ui: Ui, s: &Sched) {
    let st = state(ui);
    let (every, at, mode) = s.form_fields();
    st.editing.set(Some(s.clone()));
    st.name.set(s.name.clone());
    st.every.set(every);
    st.at.set(at);
    st.mode.set(mode);
    st.dir.set(s.folder.clone());
    st.prompt.set(s.prompt.clone());
    st.timing.set(match (&s.cron, s.every) {
        (Some(_), _) => Timing::Cron,
        (None, 0) => Timing::Triggers,
        _ => Timing::Every,
    });
    st.cron.set(s.cron.clone().unwrap_or_default());
    st.words.set(s.cron_words.clone().unwrap_or_default());
    st.preview.set(String::new());
    set_options(st, s);
    st.form.show(None);
}

/// The schedule typed sent; the form closes when the driver says it was added.
fn save(ui: Ui, send: &Send) {
    let st = state(ui);
    let editing = st.editing.get_untracked();
    let (every, at) = (st.every.get_untracked(), st.at.get_untracked());
    let m = save_message(
        editing.as_ref().map_or(&st.name.get_untracked(), |s| &s.name),
        &every,
        Sched::by_day(editing.as_ref(), &every).then_some(at.as_str()),
        st.mode.get_untracked(),
        &st.dir.get_untracked(),
        &st.prompt.get_untracked(),
        editing.is_some(),
    );
    let v = values(st);
    match m {
        Ok(_) if v.problem().is_some() => {
            toast::error(ui, v.problem().unwrap_or(""));
        }
        Ok(mut m) => {
            v.put(&mut m);
            send(m);
        }
        Err(why) => {
            toast::error(ui, why);
        }
    }
}

/// The agent run with what it is given.
fn run_agent(ui: Ui, send: &Send) {
    let st = state(ui);
    let Some(a) = st.agent.get_untracked() else { return };
    send(json!({"type": "arena_agent_run", "id": a.id, "name": a.name, "text": st.given.get_untracked().trim()}));
    st.given.set(String::new());
    st.give.close();
}

/// Removes one, once the person said so.
fn remove(ui: Ui, send: &Send, name: &str) {
    let (send, n) = (send.clone(), name.to_string());
    dialog::ask(&format!("Remove the schedule \u{201c}{name}\u{201d}?"))
        .detail("It does not run again. Its last output stays in the config folder's schedules folder.")
        .kind(dialog::Kind::Warning)
        .button("Remove")
        .destructive()
        .open(ui, move |a| {
            if a.yes() {
                send(json!({"type": "schedule_remove", "name": n}));
            }
        });
}

/// Wrapped words, in the description's colour.
fn desc(t: Theme, words: impl Fn() -> String + 'static) -> impl IntoView {
    label(words).style(move |s| {
        s.font_size(12.0)
            .line_height(1.4)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .max_width_full()
    })
}

/// A section's head, as VS Code's: its chevron, its title in capitals, and its actions at the right.
fn head(ui: Ui, title: &'static str, open: RwSignal<bool>, acts: AnyView) -> impl IntoView {
    let t = ui.colors;
    let over = create_rw_signal(false);
    h_stack((
        container(dyn_container(move || open.get(), |o| icon(if o { "chevron-down" } else { "chevron-right" }, 16.0)))
            .style(|s| s.flex_shrink(0.0_f32)),
        label(move || title.to_uppercase()).style(|s| bold(caps(s)).flex_grow(1.0_f32).min_width(0.0)),
        container(acts).style(move |s| s.flex_shrink(0.0_f32).apply_if(!over.get() || !open.get(), |s| s.hide())),
    ))
    .on_click_stop(move |_| open.update(|o| *o = !*o))
    .on_event_cont(EventListener::PointerEnter, move |_| over.set(true))
    .on_event_cont(EventListener::PointerLeave, move |_| over.set(false))
    .style(move |s| {
        let c = t.get();
        line(s, c.section_border, 't')
            .width_full()
            .height(crate::widgets::look::ROW)
            .flex_shrink(0.0_f32)
            .items_center()
            .gap(2.0)
            .padding_left(2.0)
            .padding_right(8.0)
            .background(c.section_bg)
            .color(c.section_fg)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
    })
}

/// An action with its tooltip.
fn act(t: Theme, name: &'static str, tip: &'static str, on: impl Fn() + 'static) -> AnyView {
    tooltip(action(t, name, on), move || label(move || tip)).into_any()
}

/// A row's name, struck through while it is off (and dimmed).
fn name_of(t: Theme, name: String, off: bool) -> impl IntoView {
    stack((
        label(move || name.clone()).style(move |s| {
            let c = t.get();
            s.font_size(13.0)
                .line_height(1.4)
                .color(if off { c.desc } else { c.fg })
                .text_overflow(TextOverflow::Ellipsis)
        }),
        empty().style(move |s| {
            s.position(Position::Absolute)
                .inset_left(0.0)
                .inset_right(0.0)
                .inset_top(9.0)
                .height(1.0)
                .background(t.get().desc)
                .apply_if(!off, |s| s.hide())
        }),
    ))
    .style(|s| s.min_width(0.0).flex_shrink(1.0_f32))
}

/// A row of a section: a codicon, its name with its actions while the pointer is on it, and its lines under.
fn item(t: Theme, glyph: &'static str, top: AnyView, acts: Vec<AnyView>, lines: Vec<AnyView>) -> impl IntoView {
    let over = create_rw_signal(false);
    let acts = h_stack_from_iter(acts).style(move |s| s.flex_shrink(0.0_f32).apply_if(!over.get(), |s| s.hide()));
    let top = h_stack((top, empty().style(|s| s.flex_grow(1.0_f32)), acts))
        .style(|s| s.width_full().min_width(0.0).items_center().min_height(crate::widgets::look::ROW));
    let body = v_stack((top, floem::views::v_stack_from_iter(lines).style(|s| s.gap(1.0).width_full().min_width(0.0))))
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    h_stack((icon(glyph, 16.0).style(move |s| s.color(t.get().icon).margin_top(3.0).flex_shrink(0.0_f32)), body))
        .on_event_cont(EventListener::PointerEnter, move |_| over.set(true))
        .on_event_cont(EventListener::PointerLeave, move |_| over.set(false))
        .style(move |s| {
            s.gap(6.0)
                .width_full()
                .items_start()
                .padding_left(20.0)
                .padding_right(8.0)
                .padding_vert(3.0)
                .hover(|s| s.background(t.get().list_hover))
        })
}

/// A schedule's row.
fn schedule_row(ui: Ui, send: Send, s: Sched) -> AnyView {
    let t = ui.colors;
    let (n2, n3) = (s.name.clone(), s.name.clone());
    let (s1, s2, s3) = (send.clone(), send.clone(), send);
    let on = s.on;
    let (glyph1, tip1, first) = s.first_act();
    let edited = s.clone();
    let (s4, s5, s6) = (s1.clone(), s1.clone(), s1.clone());
    let (n4, n5, n6) = (s.name.clone(), s.name.clone(), s.name.clone());
    let mut acts = vec![act(t, glyph1, tip1, move || s1(first.clone()))];
    if s.held {
        acts.push(act(t, "check", "Confirm its dry run", move || s4(json!({"type": "schedule_confirm", "name": n4}))));
    }
    if s.triggers.iter().any(|x| x == "signal") {
        acts.push(act(t, "zap", "Signal it", move || s5(json!({"type": "schedule_trigger", "name": n5}))));
    }
    acts.extend([
        act(t, "history", "History", move || {
            let st = state(ui);
            st.hist_name.set(n6.clone());
            st.hist_text.set("Reading its history\u{2026}".into());
            st.hist.show(None);
            s6(json!({"type": "schedule_history", "name": n6}));
        }),
        act(t, "edit", "Edit\u{2026}", move || edit_schedule(ui, &edited)),
        if on {
            act(t, "circle-slash", "Pause", move || s2(json!({"type": "schedule_on", "name": n2, "on": false})))
        } else {
            act(t, "pass", "Resume", move || s2(json!({"type": "schedule_on", "name": n2, "on": true})))
        },
        act(t, "trash", "Remove", move || remove(ui, &s3, &n3)),
    ]);
    let (timing, mode, prompt, last, folder) =
        (s.when_words(), s.mode_line(), s.prompt.clone(), s.last_line(), s.folder.clone());
    let (notes, summary) = (s.notes_line(), s.last_summary.clone().unwrap_or_default());
    let (no_notes, no_summary) = (notes.is_empty(), summary.is_empty());
    let (badly, waits) = (s.went_badly(), s.waits());
    let question = s.last_question.clone().filter(|_| waits);
    let no_question = question.is_none();
    let lines = vec![
        desc(t, move || timing.clone()).into_any(),
        desc(t, move || mode.clone()).into_any(),
        desc(t, move || format!("In {folder}")).into_any(),
        desc(t, move || notes.clone())
            .style(move |s| s.text_overflow(TextOverflow::Wrap).min_width(0.0).apply_if(no_notes, |s| s.hide()))
            .into_any(),
        label(move || prompt.clone())
            .style(move |s| {
                s.font_size(12.0).line_height(1.4).color(t.get().fg).text_overflow(TextOverflow::Wrap).min_width(0.0)
            })
            .into_any(),
        label(move || last.clone())
            .style(move |s| {
                let c = t.get();
                let tone = if badly {
                    c.error
                } else if waits {
                    c.warning
                } else {
                    c.desc
                };
                s.font_size(12.0).line_height(1.4).color(tone).min_width(0.0)
            })
            .into_any(),
        desc(t, move || format!("\u{201c}{summary}\u{201d}"))
            .style(move |s| s.text_overflow(TextOverflow::Wrap).min_width(0.0).apply_if(no_summary, |s| s.hide()))
            .into_any(),
        label(move || question.clone().unwrap_or_default())
            .style(move |s| {
                s.font_size(12.0)
                    .line_height(1.4)
                    .color(t.get().desc)
                    .text_overflow(TextOverflow::Wrap)
                    .min_width(0.0)
                    .apply_if(no_question, |s| s.hide())
            })
            .into_any(),
    ];
    let glyph = if s.running { "loading" } else { "calendar" };
    item(t, glyph, name_of(t, s.name.clone(), !on).into_any(), acts, lines).into_any()
}

/// A kept-going run's row.
fn kept_row(ui: Ui, send: Send, r: KeptRun) -> AnyView {
    let t = ui.colors;
    let (id, stops) = (r.id.clone(), r.stop_words());
    let acts = vec![act(t, "debug-stop", stops, move || send(json!({"type": "kept_stop", "id": id})))];
    let (state, folder) = (format!("Kept going: {}", r.state), format!("In {}", r.folder));
    let mut lines = vec![desc(t, move || state.clone()).into_any(), desc(t, move || folder.clone()).into_any()];
    if let Some(log) = r.log.clone() {
        lines.push(
            desc(t, move || format!("Its output: {log}"))
                .style(|s| s.text_overflow(TextOverflow::Wrap).min_width(0.0))
                .into_any(),
        );
    }
    let name = if r.prompt.is_empty() { r.id.clone() } else { r.prompt.clone() };
    item(t, if r.alive { "loading" } else { "warning" }, name_of(t, name, !r.alive).into_any(), acts, lines).into_any()
}

/// An agent's row.
fn agent_row(ui: Ui, a: Agent) -> AnyView {
    let t = ui.colors;
    let st = state(ui);
    let line = a.line();
    let no_line = line.is_empty();
    let shown = a.clone();
    let acts = vec![act(t, "play", "Run…", move || {
        if st.agent.with_untracked(|x| x.as_ref() != Some(&shown)) {
            st.agent.set(Some(shown.clone()));
        }
        st.give.show(None);
    })];
    let lines = vec![desc(t, move || line.clone()).style(move |s| s.apply_if(no_line, |s| s.hide())).into_any()];
    item(t, "hubot", name_of(t, a.name.clone(), !a.enabled).into_any(), acts, lines).into_any()
}

/// A scheduled task's row.
fn task_row(ui: Ui, send: Send, k: Task) -> AnyView {
    let t = ui.colors;
    let (id, name) = (k.id.clone(), k.name.clone());
    let acts = vec![act(t, "play", "Run it now in Arena", move || {
        send(json!({"type": "arena_task_run", "id": id, "name": name}))
    })];
    let (line, prompt) = (k.line(), k.prompt.clone());
    let no_prompt = prompt.is_empty();
    let lines = vec![
        desc(t, move || line.clone()).into_any(),
        label(move || prompt.clone())
            .style(move |s| {
                s.font_size(12.0)
                    .line_height(1.4)
                    .color(t.get().fg)
                    .text_overflow(TextOverflow::Wrap)
                    .min_width(0.0)
                    .apply_if(no_prompt, |s| s.hide())
            })
            .into_any(),
    ];
    let glyph = if k.running { "loading" } else { "history" };
    item(t, glyph, name_of(t, k.name.clone(), !k.enabled).into_any(), acts, lines).into_any()
}

/// The run followed: its head line, Open in Arena (where it is stopped or answered), and its steps.
fn run_view(ui: Ui) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let head = create_memo(move |_| st.run.with(|r| r.as_ref().map(Run::head)));
    let steps = create_memo(move |_| st.run.with(|r| r.as_ref().map(|r| r.steps.clone()).unwrap_or_default()));
    let link = create_memo(move |_| st.run.with(|r| r.as_ref().and_then(|r| r.link.clone())));
    let arena = container(act(t, "link-external", "Open in Arena", move || {
        if let Some(l) = link.get_untracked() {
            crate::citations::browse(&l);
        }
    }))
    .style(move |s| s.flex_shrink(0.0_f32).apply_if(link.with(Option::is_none), |s| s.hide()));
    let close = act(t, "close", "Close", move || close_run(ui));
    let top = h_stack((
        label(move || head.get().unwrap_or_default()).style(move |s| {
            s.font_size(12.0)
                .line_height(1.4)
                .color(t.get().fg)
                .text_overflow(TextOverflow::Wrap)
                .min_width(0.0)
                .flex_grow(1.0_f32)
                .flex_basis(0.0)
        }),
        arena,
        close,
    ))
    .style(|s| s.gap(4.0).items_start().width_full());
    let list = dyn_stack(
        move || steps.get().into_iter().enumerate().collect::<Vec<_>>(),
        |(i, s): &(usize, Step)| (*i, s.clone()),
        move |(_, s)| {
            let (name, said, failed) = (s.name.clone(), s.said.clone(), s.failed);
            let quiet = said.is_empty();
            h_stack((
                icon(step_icon(&s.status), 14.0).style(move |st| {
                    let c = t.get();
                    st.margin_top(2.0).flex_shrink(0.0_f32).color(if failed { c.error } else { c.icon })
                }),
                v_stack((
                    label(move || name.clone()).style(|s| s.font_size(12.0).line_height(1.4)),
                    desc(t, move || said.chars().take(400).collect()).style(move |s| s.apply_if(quiet, |s| s.hide())),
                ))
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
            ))
            .style(|s| s.gap(6.0).items_start().width_full())
        },
    )
    .style(|s| s.flex_col().gap(4.0).width_full());
    v_stack((top, list)).style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .margin_left(20.0)
            .margin_right(8.0)
            .margin_vert(4.0)
            .padding(8.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_LG)
            .border_color(c.widget_border)
            .apply_if(head.get().is_none(), |s| s.hide())
    })
}

/// The opened run closed.
fn close_run(ui: Ui) {
    let st = state(ui);
    st.opened.set(None);
    st.run.set(None);
    st.tail.set(None);
}

/// A run of the list opened (or closed, when it is): an Arena run's steps followed under it, a schedule's run's
/// output read under it.
fn toggle(ui: Ui, send: &Send, j: &Job) {
    let st = state(ui);
    if st.opened.with_untracked(|o| o.as_deref() == Some(&j.id)) {
        close_run(ui);
        return;
    }
    let own = j.id.split_once(':').map_or("", |(_, own)| own).to_string();
    st.opened.set(Some(j.id.clone()));
    match j.kind.as_str() {
        "arena" => {
            st.tail.set(None);
            st.run.set(Some(Run { agent: j.title.clone(), run: own.clone(), ..Run::default() }));
            send(json!({"type": "arena_agent_run_get", "run": own}));
        }
        "schedule" => {
            st.run.set(None);
            let mut tail = Tail::of(&j.id);
            if let Some(ask) = tail.ask() {
                send(ask);
                tail.asked = true;
            }
            st.tail.set(Some(tail));
        }
        _ => {}
    }
}

/// A run shown from another window (the PET's Open): the Automation view on screen, its Runs open, and the run's row
/// opened, as a press on it opens it (left open when it is already).
pub fn show_run(ui: Ui, send: &Send, j: &Job) {
    ui.reveal(View::Automation);
    let st = state(ui);
    if !st.open[0].get_untracked() {
        st.open[0].set(true);
    }
    if st.opened.with_untracked(|o| o.as_deref() != Some(&j.id)) {
        toggle(ui, send, j);
    }
}

/// What a run's action does.
fn act_on(ui: Ui, send: &Send, j: &Job, a: Act) {
    match a {
        Act::Stop => send(json!({"type": "job_stop", "id": j.id})),
        Act::Log | Act::Steps => toggle(ui, send, j),
        Act::Session => {
            let Some(s) = j.owner.clone() else { return };
            match elsewhere(j, &state(ui).folder.get_untracked()) {
                None => crate::sessions::resume(ui, send, &s),
                Some(q) => {
                    let send = send.clone();
                    dialog::ask(&q)
                        .detail("Code Arena then works in that folder, in the mode it works in now.")
                        .button("Open Session")
                        .open(ui, move |a| {
                            if a.yes() {
                                crate::sessions::resume(ui, &send, &s);
                            }
                        });
                }
            }
        }
        Act::Open => send(json!({"type": "job_open", "id": j.id})),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A run's row, as its job is listed now, and what it shows under it while it is opened.
fn run_row(ui: Ui, send: Send, id: String) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let jobs = ui.state::<Jobs>();
    let job = {
        let id = id.clone();
        create_memo(move |_| jobs.items.with(|all| all.iter().find(|j| j.id == id).cloned()))
    };
    let row = {
        let send = send.clone();
        dyn_container(
            move || job.get(),
            move |j| match j {
                Some(j) => run_item(ui, send.clone(), j),
                None => empty().into_any(),
            },
        )
        .style(|s| s.width_full())
    };
    let open = create_memo(move |_| st.opened.with(|o| o.as_deref() == Some(id.as_str())));
    let under = dyn_container(
        move || open.get().then(|| job.with_untracked(|j| j.as_ref().map(|j| j.kind.clone()))).flatten(),
        move |kind| match kind.as_deref() {
            Some("arena") => run_view(ui).into_any(),
            Some("schedule") => log_view(ui).into_any(),
            _ => empty().into_any(),
        },
    )
    .style(|s| s.width_full());
    v_stack((row, under)).style(move |s| s.width_full().color(t.get().side_fg))
}

/// A run's own row: where it stands, what it is, how it went, what it waits for, its scope, and its actions.
fn run_item(ui: Ui, send: Send, j: Job) -> AnyView {
    let t = ui.colors;
    let acts = acts_of(&j)
        .into_iter()
        .map(|a| {
            let (glyph, tip) = a.looks();
            let (send, j) = (send.clone(), j.clone());
            act(t, glyph, tip, move || act_on(ui, &send, &j, a))
        })
        .collect();
    let (stand, scope) = (state_line(&j, now_ms()), scope_line(&j));
    let (badly, waits) = (j.state == "failed" || j.state == "interrupted", j.state == "waiting");
    let (result, question) = (result_line(&j).unwrap_or_default(), j.question.clone().unwrap_or_default());
    let (no_result, no_question) = (result.is_empty(), question.is_empty());
    let asked = asked_with(&j);
    let no_asked = asked.is_none();
    let asked = asked.unwrap_or_default();
    let lines = vec![
        label(move || stand.clone())
            .style(move |s| {
                let c = t.get();
                let tone = if badly {
                    c.error
                } else if waits {
                    c.warning
                } else {
                    c.desc
                };
                s.font_size(12.0).line_height(1.4).color(tone).min_width(0.0)
            })
            .into_any(),
        desc(t, move || result.clone()).style(move |s| s.apply_if(no_result, |s| s.hide())).into_any(),
        desc(t, move || question.clone()).style(move |s| s.apply_if(no_question, |s| s.hide())).into_any(),
        desc(t, move || asked.clone())
            .style(move |s| s.font_family(MONO_FONT.clone()).apply_if(no_asked, |s| s.hide()))
            .into_any(),
        answers(t, &send, &j),
        desc(t, move || scope.clone()).into_any(),
    ];
    let opens = matches!(j.kind.as_str(), "schedule" | "arena");
    let (title, glyph) = (j.title.clone(), state_icon(&j.state));
    item(t, glyph, name_of(t, title, false).into_any(), acts, lines)
        .on_click_stop(move |_| {
            if opens {
                toggle(ui, &send, &j);
            }
        })
        .style(move |s| s.apply_if(opens, |s| s.cursor(CursorStyle::Pointer)))
        .into_any()
}

/// Allow once and Deny under the question a run waits on, where it can be answered here (a background task's, a
/// loop's run's, a schedule's run's): the driver says which with its question's number. None else.
fn answers(t: Theme, send: &Send, j: &Job) -> AnyView {
    let (Some(yes), Some(no)) = (answer_message(j, true), answer_message(j, false)) else {
        return empty().into_any();
    };
    let (s1, s2) = (send.clone(), send.clone());
    h_stack((button(t, "Allow once", true, move || s1(yes.clone())), button(t, "Deny", false, move || s2(no.clone()))))
        .style(|s| s.gap(8.0).margin_vert(3.0))
        .into_any()
}

/// The opened schedule's run's output: its last part, kept at its end as it grows.
fn log_view(ui: Ui) -> impl IntoView {
    let (t, st) = (ui.colors, state(ui));
    let text = create_memo(move |_| st.tail.with(|x| x.as_ref().map(|x| x.shown().to_string()).unwrap_or_default()));
    let note = create_memo(move |_| st.tail.with(|x| x.as_ref().and_then(Tail::note)));
    let close = act(t, "close", "Close", move || close_run(ui));
    let top = h_stack((
        desc(t, move || note.get().unwrap_or_default()).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0)),
        close,
    ))
    .style(|s| s.gap(4.0).items_start().width_full());
    // Its height once laid out (wrapped to the view): the scroll goes to its end only then, as it knows it.
    let tall = create_rw_signal(0.0_f64);
    let words = label(move || text.get())
        .on_resize(move |r| {
            if (tall.get_untracked() - r.height()).abs() >= 1.0 {
                tall.set(r.height());
            }
        })
        .style(move |s| {
            s.font_family(MONO_FONT.clone())
                .font_size(12.0)
                .line_height(1.4)
                .color(t.get().fg)
                .text_overflow(TextOverflow::Wrap)
                .min_width(0.0)
                .width_full()
        });
    // All that is kept, MOST_SHOWN lines of it seen at once and kept at its end as it grows.
    let out = scroll(words)
        .scroll_to_percent(move || {
            tall.track();
            100.0
        })
        .style(move |s| {
            s.width_full().max_height(MOST_SHOWN * 12.0 * 1.4).apply_if(text.with(String::is_empty), |s| s.hide())
        });
    v_stack((top, out)).style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .margin_left(20.0)
            .margin_right(8.0)
            .margin_vert(4.0)
            .padding(8.0)
            .min_width(0.0)
            .border(1.0)
            .border_radius(crate::widgets::look::R_LG)
            .border_color(c.widget_border)
    })
}

/// What a section from Arena shows while it has nothing to list.
fn waiting_or(t: Theme, said: impl Fn() -> Option<String> + 'static) -> impl IntoView {
    let said = create_memo(move |_| said());
    desc(t, move || said.get().unwrap_or_default()).style(move |s| {
        s.padding_left(22.0).padding_right(8.0).padding_vert(4.0).apply_if(said.get().is_none(), |s| s.hide())
    })
}

/// Another window that shows the runs (the PET) has them followed as this view does while it is shown: asked for
/// again while one is at work. `on` false once it is gone.
pub fn watching(ui: Ui, on: bool) {
    state(ui).views.update(|n| *n = if on { *n + 1 } else { n.saturating_sub(1) });
}

/// The view's own content.
pub fn view(ui: Ui, send: Send) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    st.views.update(|n| *n += 1);
    send(json!({"type": "jobs"}));
    send(json!({"type": "kept_runs"}));
    if st.schedules.with_untracked(Option::is_none) {
        send(json!({"type": "automation"}));
    }
    if st.agents.with_untracked(Option::is_none) {
        send(json!({"type": "arena_agents"}));
    }
    if st.tasks.with_untracked(Option::is_none) {
        send(json!({"type": "arena_tasks"}));
    }
    let [o0, o1, o2, o3] = st.open;

    let runs = {
        let send = send.clone();
        let jobs = ui.state::<Jobs>();
        let ids =
            create_memo(move |_| jobs.items.with(|all| runs_of(all).into_iter().map(|j| j.id).collect::<Vec<_>>()));
        dyn_stack(move || ids.get(), Clone::clone, move |id| run_row(ui, send.clone(), id))
            .style(|s| s.flex_col().width_full())
    };
    let no_runs = {
        let jobs = ui.state::<Jobs>();
        create_memo(move |_| jobs.items.with(|all| !all.iter().any(|j| KINDS.contains(&j.kind.as_str()))))
    };
    let runs_body = v_stack((
        runs,
        desc(t, || {
            "Nothing has run yet: a schedule's runs, Arena agents run from here, background tasks and loops show here."
                .into()
        })
        .style(move |s| {
            s.padding_left(22.0).padding_right(8.0).padding_vert(4.0).apply_if(!no_runs.get(), |s| s.hide())
        }),
    ))
    .style(move |s| s.width_full().apply_if(!o0.get(), |s| s.hide()));
    let again = send.clone();
    let runs_head = head(ui, "Runs", o0, act(t, "refresh", "Refresh", move || again(json!({"type": "jobs"}))));

    let schedules = {
        let send = send.clone();
        let rows = create_memo(move |_| st.schedules.get().unwrap_or_default());
        dyn_stack(move || rows.get(), Clone::clone, move |s| schedule_row(ui, send.clone(), s))
            .style(|s| s.flex_col().width_full())
    };
    let none = create_memo(move |_| st.schedules.with(|s| s.as_ref().is_some_and(Vec::is_empty)));
    let kept = {
        let send = send.clone();
        let rows = create_memo(move |_| st.kept.get());
        dyn_stack(move || rows.get(), Clone::clone, move |r| kept_row(ui, send.clone(), r))
            .style(|s| s.flex_col().width_full())
    };
    let sched_body = v_stack((
        kept,
        schedules,
        desc(t, || "No schedules yet.".into()).style(move |s| s.padding_left(22.0).apply_if(!none.get(), |s| s.hide())),
        container(crate::widgets::button(t, "New Schedule\u{2026}", true, move || new_schedule(ui)))
            .style(|s| s.padding_left(22.0).padding_top(6.0)),
        desc(t, || NOTE.into()).style(|s| s.padding_left(22.0).padding_right(8.0).padding_vert(6.0)),
    ))
    .style(move |s| s.width_full().apply_if(!o1.get(), |s| s.hide()));
    let sched_head = head(ui, "Schedules here", o1, act(t, "add", "New Schedule\u{2026}", move || new_schedule(ui)));

    let agents = {
        let rows = create_memo(move |_| st.agents.with(|a| a.as_ref().map(|a| a.items.clone()).unwrap_or_default()));
        dyn_stack(move || rows.get(), Clone::clone, move |a| agent_row(ui, a)).style(|s| s.flex_col().width_full())
    };
    let agents_said = waiting_or(t, move || {
        st.agents.with(|a| match a {
            None => None,
            Some(a) if a.error.is_some() => a.error.clone(),
            Some(a) if a.items.is_empty() => Some("You have no agents in Arena yet (Agent Studio makes them).".into()),
            Some(_) => None,
        })
    });
    let agents_body = v_stack((agents, agents_said)).style(move |s| s.width_full().apply_if(!o2.get(), |s| s.hide()));
    let again = send.clone();
    let agents_head =
        head(ui, "Agents in Arena", o2, act(t, "refresh", "Refresh", move || again(json!({"type": "arena_agents"}))));

    let tasks = {
        let send = send.clone();
        let rows = create_memo(move |_| st.tasks.with(|a| a.as_ref().map(|a| a.items.clone()).unwrap_or_default()));
        dyn_stack(move || rows.get(), Clone::clone, move |k| task_row(ui, send.clone(), k))
            .style(|s| s.flex_col().width_full())
    };
    let tasks_said = waiting_or(t, move || {
        st.tasks.with(|a| match a {
            None => None,
            Some(a) if a.error.is_some() => a.error.clone(),
            Some(a) if a.items.is_empty() => Some("You have no scheduled tasks in Arena yet.".into()),
            Some(_) => None,
        })
    });
    let tasks_body = v_stack((tasks, tasks_said)).style(move |s| s.width_full().apply_if(!o3.get(), |s| s.hide()));
    let again = send.clone();
    let tasks_head = head(
        ui,
        "Scheduled tasks in Arena",
        o3,
        act(t, "refresh", "Refresh", move || again(json!({"type": "arena_tasks"}))),
    );

    scroll(
        v_stack((runs_head, runs_body, sched_head, sched_body, agents_head, agents_body, tasks_head, tasks_body))
            .style(|s| s.width_full().min_width(0.0).padding_bottom(10.0)),
    )
    .on_cleanup(move || st.views.update(|n| *n = n.saturating_sub(1)))
    .style(move |s| s.size_full().min_height(0.0).color(t.get().side_fg))
    .into_any()
}

/// The New schedule form over the window.
fn schedule_form(ui: Ui, send: Send) -> AnyView {
    let (t, st) = (ui.colors, state(ui));
    let f = st.form;
    let go = {
        let send = send.clone();
        move || save(ui, &send)
    };
    let name = f.named(ui, "Name", f.input(ui, st.name, "nightly-tests", go.clone()));
    let name = container(name).style(move |s| s.width_full().apply_if(st.editing.with(Option::is_some), |s| s.hide()));
    let name = name.into_any();
    let chips = h_stack_from_iter(EVERY.iter().map(|&(value, words)| {
        label(move || words)
            .on_click_stop(move |_| {
                if st.every.with_untracked(|e| e != value) {
                    st.every.set(value.to_string());
                }
            })
            .style(move |s| {
                let c = t.get();
                let on = st.every.with(|e| e == value);
                s.padding_horiz(8.0)
                    .padding_vert(3.0)
                    .border(1.0)
                    .border_radius(crate::widgets::look::R_MD)
                    .font_size(12.0)
                    .selectable(false)
                    .cursor(CursorStyle::Pointer)
                    .border_color(if on { c.focus } else { c.input_border })
                    .background(if on { c.button_bg } else { c.input_bg })
                    .color(if on { c.button_fg } else { c.input_fg })
            })
    }))
    .style(|s| s.gap(4.0).flex_wrap(FlexWrap::Wrap));
    let every_on = move || st.timing.get() == Timing::Every;
    let every = container(f.named(ui, "Every", chips.into_any()))
        .style(move |s| s.width_full().apply_if(!every_on(), |s| s.hide()))
        .into_any();
    let daily = create_memo(move |_| st.editing.with(|own| st.every.with(|e| Sched::by_day(own.as_ref(), e))));
    let at = container(f.named(ui, "At", f.input(ui, st.at, "09:00", go.clone())))
        .style(move |s| s.width_full().apply_if(!daily.get() || !every_on(), |s| s.hide()))
        .into_any();
    // When: in plain words (read by the driver, which shows what it makes of them), every so often, a cron, or only
    // when a trigger is met.
    let kinds = floem::views::v_stack_from_iter(
        [
            (
                Timing::Words,
                "In words",
                "Like \u{201c}every weekday at 9\u{201d} or \u{201c}every monday and friday at 18:30\u{201d}.",
            ),
            (Timing::Every, "Every so often", "An interval, and for a day or more a time of day."),
            (Timing::Cron, "A cron", "Five fields in local time: minute hour day month weekday."),
            (Timing::Triggers, "Only on triggers", "No time of its own: a trigger of the second form starts it."),
        ]
        .into_iter()
        .map(|(k, words, hint)| f.radio(ui, st.timing, k, words, hint)),
    )
    .style(|s| s.gap(6.0));
    let when_send = send.clone();
    let typed_words = f.input(ui, st.words, "every weekday at 9", go.clone());
    let typed_cron = f.input(ui, st.cron, "0 9 * * 1-5", go.clone());
    floem::reactive::create_effect(move |_| {
        st.words.track();
        st.cron.track();
        st.timing.track();
        st.every.track();
        st.at.track();
        ask_preview(ui, &when_send);
    });
    let words_field = container(typed_words)
        .style(move |s| s.width_full().apply_if(st.timing.get() != Timing::Words, |s| s.hide()))
        .into_any();
    let cron_field = container(typed_cron)
        .style(move |s| s.width_full().apply_if(st.timing.get() != Timing::Cron, |s| s.hide()))
        .into_any();
    let said = desc(ui.colors, move || st.preview.get())
        .style(move |s| {
            s.apply_if(st.timing.get() == Timing::Triggers || st.preview.with(String::is_empty), |s| s.hide())
        })
        .into_any();
    let when = f.named(
        ui,
        "When",
        v_stack((kinds, words_field, cron_field, said)).style(|s| s.gap(8.0).width_full()).into_any(),
    );
    let modes = floem::views::v_stack_from_iter(
        MODES.iter().map(|&(value, words, hint)| f.radio(ui, st.mode, value, words, hint)),
    )
    .style(|s| s.gap(6.0));
    let mode = f.named(ui, "Mode", modes.into_any());
    let dir = f.named(ui, "Folder", f.input(ui, st.dir, "The folder it runs in", go.clone()));
    let prompt = f.named(
        ui,
        "What to do",
        f.input(ui, st.prompt, "Run the tests; if one fails, find why and say so.", go.clone()),
    );
    let ready = move || st.name.with(|n| !n.trim().is_empty()) && st.prompt.with(|p| !p.trim().is_empty());
    let buttons = form::buttons(vec![
        form::button(ui, || "Cancel".into(), false, || true, move || f.close()),
        form::button(ui, || "Conditions, Triggers, Actions\u{2026}".into(), false, || true, move || st.more.show(None)),
        form::button(
            ui,
            move || if st.editing.with(Option::is_some) { "Save the Changes" } else { "Add the Schedule" }.into(),
            true,
            ready,
            go,
        ),
    ]);
    f.host(
        ui,
        move || st.editing.with(|e| e.as_ref().map_or("New Schedule".into(), |s| format!("Edit Schedule {}", s.name))),
        || {
            "A prompt Code Arena runs on its own in a folder, as a session of its own (synced to Arena as any is): \
             what it may do is its mode's, in that folder."
                .into()
        },
        vec![name, when, every, at, mode, dir, prompt],
        buttons,
    )
}

/// The second form of a schedule: what must hold for a run, what else starts it, what follows a run and how a run
/// that goes wrong or overlaps is handled. Its fields are kept in the window's state and sent with the first form's.
fn more_form(ui: Ui, send: Send) -> AnyView {
    let st = state(ui);
    let f = st.more;
    let go = {
        let send = send.clone();
        move || save(ui, &send)
    };
    let text = |name: &'static str, sig: RwSignal<String>, hint: &'static str| {
        f.named(ui, name, f.input(ui, sig, hint, go.clone()))
    };
    let notify = floem::views::v_stack_from_iter(
        [
            ("none", "No message", ""),
            ("failure", "When it fails", ""),
            ("success", "When it succeeds", ""),
            ("always", "Each time it ends", "A message on the desktop, where the system has a tool for it."),
        ]
        .into_iter()
        .map(|(v, w, h)| f.radio(ui, st.notify, v, w, h)),
    )
    .style(|s| s.gap(6.0));
    let power = floem::views::v_stack_from_iter(
        [("any", "Any", ""), ("ac", "Plugged in", ""), ("battery", "On battery", "")]
            .into_iter()
            .map(|(v, w, h)| f.radio(ui, st.power, v, w, h)),
    )
    .style(|s| s.gap(6.0))
    .into_any();
    let fields = vec![
        text("Only run if this command succeeds", st.guard, "test -f build.lock"),
        f.checkbox(
            ui,
            st.only_changes,
            "Only when the folder has changes",
            "Looked at with git before any model is asked.",
        ),
        text("Only between these hours", st.hours, "09:00-17:30"),
        text("Only in these days and hours (; between)", st.windows, "mon-fri 09:00-17:30; sat"),
        text("Never on these days (dates, commas)", st.holidays, "2026-12-25, 03-21, 2027-03-20..2027-03-24"),
        f.named(ui, "Only on this power", power),
        text("Only when the keyboard and mouse were idle", st.idle, "10m"),
        f.checkbox(
            ui,
            st.if_unmet_wait,
            "A run the machine is not ready for waits",
            "Otherwise it is skipped. Not known counts as not ready: nothing runs silently.",
        ),
        text("Its runs may use only these tools", st.tools, "read_file, grep, list_dir"),
        text("Also run when this CI result file changes", st.ci, ".ci/result"),
        text("Also run when an open issue gets this label (your gh or glab)", st.issue, "agent"),
        f.checkbox(ui, st.commit, "Also run on a new commit", ""),
        f.checkbox(ui, st.tag, "Also run on a new tag", ""),
        f.checkbox(
            ui,
            st.signal,
            "Also run when I signal it",
            "The row's Signal button, or code-arena schedule trigger NAME.",
        ),
        text("Also run when a file changes in", st.files, "src/**/*.rs"),
        text("Also run after this schedule ends", st.after, "nightly"),
        text("On success, run the schedule", st.run_ok, "report"),
        text("On failure, run the schedule", st.run_fail, "alert"),
        text("Write the answer to the file", st.write, "notes/answer.md"),
        f.named(ui, "Tell me on the desktop", notify.into_any()),
        text("Post to this web address", st.hook, "https://hooks.example.com/x"),
        f.checkbox(
            ui,
            st.pr,
            "When it succeeds, open a draft pull request",
            "Through your own gh or glab, for the folder's pushed branch. Not available where neither is installed.",
        ),
        f.checkbox(
            ui,
            st.chat,
            "Post each run to a chat in Arena",
            "In the project the folder's chats are in; with none picked, nothing is sent.",
        ),
        text("Tries again", st.retries, "0"),
        text("Wait between tries", st.retry_delay, "5m"),
        text("Stop a run after", st.timeout, "30m"),
        f.checkbox(ui, st.queue, "A time that comes while it runs waits for it", "Otherwise that run is skipped."),
        f.checkbox(
            ui,
            st.catch_up_skip,
            "A time that passed while nothing ran it is not run",
            "Otherwise it runs once, late.",
        ),
        f.checkbox(ui, st.dry_first, "Its first run is a dry run I confirm", "Plan mode; confirm it from its row."),
    ];
    let buttons = form::buttons(vec![
        form::button(ui, || "Back".into(), false, || true, move || f.close()),
        form::button(
            ui,
            move || if st.editing.with(Option::is_some) { "Save the Changes" } else { "Add the Schedule" }.into(),
            true,
            || true,
            go,
        ),
    ]);
    f.host(
        ui,
        || "Conditions, Triggers and Actions".into(),
        || {
            "What must hold for a run, what else starts it, and what follows it. A web address is posted to only when your permission rules allow its host (web_fetch(domain:\u{2026})): nobody is there to ask."
                .into()
        },
        fields,
        buttons,
    )
}

/// A schedule's history: its runs with what each came to.
fn history_form(ui: Ui) -> AnyView {
    let (t, st) = (ui.colors, state(ui));
    let f = st.hist;
    let body = scroll(label(move || st.hist_text.get()).style(move |s| {
        s.font_size(12.0)
            .line_height(1.5)
            .color(t.get().fg)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .width_full()
    }))
    .style(|s| s.width_full().max_height(320.0));
    let buttons = form::buttons(vec![form::button(ui, || "Close".into(), true, || true, move || f.close())]);
    f.host(
        ui,
        move || format!("History of {}", st.hist_name.get()),
        || "The runs it kept, with the time, tokens, speed, cost and files each came to.".into(),
        vec![body.into_any()],
        buttons,
    )
}

/// The form for what an agent is given.
fn give_form(ui: Ui, send: Send) -> AnyView {
    let st = state(ui);
    let f = st.give;
    let go = move || run_agent(ui, &send);
    let given =
        f.named(ui, "What it is given", f.input(ui, st.given, "A text for the agent (it may need none)", go.clone()));
    let buttons = form::buttons(vec![
        form::button(ui, || "Cancel".into(), false, || true, move || f.close()),
        form::button(ui, || "Run".into(), true, || true, go),
    ]);
    f.host(
        ui,
        move || st.agent.with(|a| a.as_ref().map(|a| format!("Run {}", a.name)).unwrap_or_default()),
        move || {
            st.agent.with(|a| {
                a.as_ref()
                    .map(|a| {
                        let scope = "It runs in Arena, with the agent's own tools and access (none of this machine's); \
                                     how it goes is shown under Runs, step by step.";
                        if a.description.is_empty() { scope.to_string() } else { format!("{} {scope}", a.description) }
                    })
                    .unwrap_or_default()
            })
        },
        vec![given],
        buttons,
    )
}

/// The actions in its title: none of its own (Refresh is the title menu's).
pub fn actions(_ui: Ui, _send: Send) -> Option<floem::AnyView> {
    None
}

/// What it adds to the window's registries, once at start: Refresh in its title, New Schedule…, and its forms.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::menus::{Menu, item};
    add(command(REFRESH, "Automation", "Refresh", |_, send| refresh(send)).hidden());
    add(command(NEW, "Automation", "New Schedule\u{2026}", |ui, _| new_schedule(ui)));
    crate::menus::add(Menu::ViewTitle(View::Automation), item(NEW).icon("add").group("navigation").order(1));
    crate::menus::add(Menu::ViewTitle(View::Automation), item(REFRESH).icon("refresh").group("navigation").order(2));
    layers::add(Place::Over, "automation.schedule", 30, |ui, send| schedule_form(ui, send));
    layers::add(Place::Over, "automation.more", 31, |ui, send| more_form(ui, send));
    layers::add(Place::Over, "automation.history", 31, |ui, _| history_form(ui));
    layers::add(Place::Over, "automation.give", 30, |ui, send| give_form(ui, send));
}

/// The next ask for the run followed, while it goes on (the one set to go: see [`Run::arm`]).
fn follow(ui: Ui, send: Send, run: String, after: Duration) {
    exec_after(after, move |_| {
        let st = state(ui);
        if !st.run.try_with_untracked(|r| r.and_then(Option::as_ref).is_some_and(|r| r.run == run && r.next)) {
            return;
        }
        let mut go = false;
        st.run.update(|r| {
            if let Some(r) = r {
                go = r.fire();
            }
        });
        if go {
            send(json!({"type": "arena_agent_run_get", "run": run}));
        }
    });
}

/// A list from Arena, read.
fn listed<T>(m: &Value, key: &str, of: impl Fn(&Value) -> T) -> Listed<T> {
    Listed {
        items: m[key].as_array().map(|a| a.iter().map(of).collect()).unwrap_or_default(),
        error: m["error"].as_str().map(str::to_string),
    }
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str().unwrap_or("") {
        // Asked for again a while later, while a run of the list is at work (one ask at a time). Left to the parts
        // after it (`jobs.rs` keeps the list).
        "jobs" => {
            if st.views.get_untracked() == 0 {
                return false;
            }
            let all = crate::jobs::listed(m);
            // A schedule's run ended since its schedule was read: its line says so too.
            let lags = st.schedules.with_untracked(|s| s.as_ref().is_some_and(|s| behind(s, &all)));
            let mut lagging = st.lagging.get_untracked();
            if reread(&mut lagging, lags) {
                send(json!({"type": "automation"}));
                st.lagging.set(true);
            } else if lagging != st.lagging.get_untracked() {
                st.lagging.set(lagging);
            }
            if !st.asking.get_untracked()
                && let Some(after) = next_ask(&all, now_ms())
            {
                st.asking.set(true);
                let send = send.clone();
                exec_after(after, move |_| {
                    if st.asking.try_get_untracked().is_some() {
                        st.asking.set(false);
                        if st.views.get_untracked() > 0 {
                            send(json!({"type": "jobs"}));
                        }
                    }
                });
            }
            false
        }
        "schedule_words" => {
            st.preview.set(opts::preview_text(m));
            true
        }
        "schedule_history" => {
            if st.hist_name.with_untracked(|n| m["name"].as_str() == Some(n.as_str())) {
                st.hist_text.set(opts::history_text(m));
            }
            true
        }
        "schedule_log" => {
            if !st.tail.with_untracked(|x| x.as_ref().is_some_and(|x| x.fits(m))) {
                return true;
            }
            let was = st.tail.with_untracked(|x| x.as_ref().is_some_and(|x| x.ended));
            st.tail.update(|x| {
                if let Some(x) = x {
                    x.took(m);
                    x.asked = false;
                }
            });
            match st.tail.with_untracked(|x| x.as_ref().map(|x| (x.ended, x.id.clone()))) {
                // It ended: its row says how.
                Some((true, _)) if !was => send(json!({"type": "jobs"})),
                Some((false, id)) => {
                    let send = send.clone();
                    let after = st.tail.with_untracked(|x| x.as_ref().map_or(EVERY_LOG, Tail::next_in));
                    exec_after(after, move |_| {
                        if !st.tail.try_with_untracked(|x| x.is_some()) {
                            return;
                        }
                        let mut ask = None;
                        st.tail.update(|x| {
                            if let Some(x) = x.as_mut().filter(|x| x.id == id && !x.asked) {
                                ask = x.ask();
                                x.asked = ask.is_some();
                            }
                        });
                        if let Some(ask) = ask {
                            send(ask);
                        }
                    });
                }
                _ => {}
            }
            true
        }
        "job_stop" | "job_answer" => {
            match m["error"].as_str() {
                Some(e) => toast::error(ui, e),
                None => toast::info(ui, m["text"].as_str().unwrap_or("")),
            };
            true
        }
        "job_open" => {
            match (m["error"].as_str(), m["agent_task"].as_str()) {
                (Some(e), _) => {
                    toast::error(ui, e);
                }
                (None, Some(task)) => crate::tasks_panel::open(ui, send, task, None),
                _ => {}
            }
            true
        }
        "turn_end" => {
            // A background task may have begun or ended in it.
            if st.views.get_untracked() > 0 {
                send(json!({"type": "jobs"}));
            }
            false
        }
        "kept_runs" => {
            let got: Vec<KeptRun> =
                m["runs"].as_array().map(|a| a.iter().map(KeptRun::of).collect()).unwrap_or_default();
            if st.kept.with_untracked(|k| *k != got) {
                st.kept.set(got);
            }
            true
        }
        "automation" => {
            let got: Vec<Sched> =
                m["schedules"].as_array().map(|a| a.iter().map(Sched::of).collect()).unwrap_or_default();
            if st.schedules.with_untracked(|s| s.as_ref() != Some(&got)) {
                st.schedules.set(Some(got));
            }
            if let Some(f) = m["folder"].as_str()
                && st.folder.with_untracked(|x| x != f)
            {
                st.folder.set(f.to_string());
            }
            // A schedule's run may have begun or ended.
            if st.views.get_untracked() > 0 {
                send(json!({"type": "jobs"}));
            }
            true
        }
        "arena_agents" => {
            let got = listed(m, "agents", Agent::of);
            if st.agents.with_untracked(|a| a.as_ref() != Some(&got)) {
                st.agents.set(Some(got));
            }
            true
        }
        "arena_tasks" => {
            let got = listed(m, "tasks", Task::of);
            if st.tasks.with_untracked(|a| a.as_ref() != Some(&got)) {
                st.tasks.set(Some(got));
            }
            true
        }
        "arena_agent_run" => {
            match (m["run"].as_str(), m["error"].as_str()) {
                // Started: its row opened, its steps followed under it.
                (Some(run), _) => {
                    let agent = st.agent.with_untracked(|a| a.as_ref().map(|a| a.name.clone())).unwrap_or_default();
                    st.opened.set(Some(format!("arena:{run}")));
                    st.tail.set(None);
                    st.run.set(Some(Run { agent, run: run.to_string(), ..Run::default() }));
                    st.open[0].set(true);
                    send(json!({"type": "jobs"}));
                    send(json!({"type": "arena_agent_run_get", "run": run}));
                }
                (None, e) => {
                    toast::error(ui, e.unwrap_or("The agent did not start."));
                }
            }
            true
        }
        "arena_agent_run_get" => {
            let run = m["run"].as_str().unwrap_or("").to_string();
            // A reply for a run no longer followed is dropped.
            if !st.run.with_untracked(|r| r.as_ref().is_some_and(|r| r.run == run)) {
                return true;
            }
            let was = st.run.with_untracked(|r| r.as_ref().map(|r| (r.status.clone(), r.ended)));
            let mut again = None;
            st.run.update(|r| {
                if let Some(r) = r {
                    r.took(m);
                    again = r.arm().then(|| r.every());
                }
            });
            // Where it stands changed: its row says so.
            if st.run.with_untracked(|r| r.as_ref().map(|r| (r.status.clone(), r.ended))) != was {
                send(json!({"type": "jobs"}));
            }
            if let Some(after) = again {
                follow(ui, send.clone(), run, after);
            }
            true
        }
        // What a change said: a corner bubble, not a line in the chat.
        "notice" if m["of"].as_str().is_some_and(|o| o.starts_with("schedule_") || o == "arena_task_run") => {
            let text = m["text"].as_str().unwrap_or("");
            if m["error"].as_bool() == Some(true) {
                toast::error(ui, text);
            } else {
                toast::info(ui, text);
                if m["of"] == "schedule_save" {
                    st.form.close();
                    afresh(st);
                }
            }
            true
        }
        // Another session, or the window come again: the schedules may have run meanwhile.
        "state" => {
            send(json!({"type": "automation"}));
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_says_its_mode_next_and_last_run() {
        let mut s = Sched::of(&json!({"name": "nightly", "timing": "every 1d at 09:00", "mode": "plan", "on": true,
            "next_words": "2026-11-29 09:00", "last_words": "2026-11-28 09:00", "last_status": "ok"}));
        assert_eq!(s.mode_line(), "mode plan \u{b7} next 2026-11-29 09:00");
        assert_eq!(s.last_line(), "Last 2026-11-28 09:00: ok");
        s.on = false;
        assert_eq!(s.mode_line(), "mode plan \u{b7} off");
        s.running = true;
        assert_eq!(s.last_line(), "Running now\u{2026}");
        assert_eq!(Sched::of(&json!({"name": "x"})).last_line(), "Not run yet");
    }

    #[test]
    fn a_running_schedule_offers_stop_and_an_interrupted_one_is_drawn_as_failed() {
        let mut s = Sched::of(&json!({"name": "nightly", "running": true, "last_status": "running"}));
        assert_eq!(s.first_act(), ("debug-stop", "Stop it", json!({"type": "schedule_stop", "name": "nightly"})));
        assert!(!s.went_badly() && !s.waits());
        s.running = false;
        assert_eq!(s.first_act(), ("play", "Run it now", json!({"type": "schedule_run", "name": "nightly"})));
        for (status, badly, waits) in [
            ("interrupted", true, false),
            ("failed (exit code 1)", true, false),
            ("stopped", false, false),
            ("ok", false, false),
            ("waiting for a decision", false, true),
        ] {
            s.last_status = Some(status.into());
            assert_eq!((s.went_badly(), s.waits()), (badly, waits), "{status}");
        }
        let w = Sched::of(&json!({"name": "n", "last_status": "waiting for a decision",
            "last_question": "It could not ask, so these wait for a decision: write_file x.txt."}));
        assert_eq!(
            w.last_question.as_deref(),
            Some("It could not ask, so these wait for a decision: write_file x.txt.")
        );
    }

    #[test]
    fn a_new_schedule_needs_its_fields_and_a_time_only_for_a_day() {
        let m = save_message(" n ", "1d", Some("09:00"), "plan", "/w", " go ", false).expect("ok");
        assert_eq!(
            m,
            json!({"type": "schedule_save", "name": "n", "every": "1d", "mode": "plan", "folder": "/w", "prompt": "go", "at": "09:00"})
        );
        assert!(Sched::by_day(None, "1d") && Sched::by_day(None, "7d") && !Sched::by_day(None, "2h"));
        assert!(save_message("", "2h", None, "plan", "/w", "go", false).is_err());
        assert!(save_message("n", "2h", None, "plan", "/w", " ", false).is_err());
        assert!(save_message("n", "2h", None, "plan", "", "go", false).is_err());
        assert!(save_message("n", "1d", Some("9:5"), "plan", "/w", "go", false).is_err());
        assert!(save_message("n", "7d", Some(""), "plan", "/w", "go", false).expect("no time")["at"].is_null());
    }

    #[test]
    fn a_change_says_it_is_one_and_keeps_an_interval_the_form_does_not_offer() {
        let s = Sched::of(&json!({"name": "n", "every_words": "45m", "at": null, "mode": "auto-edit"}));
        assert_eq!((s.every_words.as_str(), s.at.as_deref()), ("45m", None));
        let day = Sched::of(&json!({"name": "d", "every_words": "1d", "mode": "yolo"}));
        assert_eq!(day.form_fields(), ("1d".to_string(), String::new(), "yolo"), "no time of day put in");
        let nine = Sched::of(&json!({"name": "d", "every_words": "45m", "at": "09:30", "mode": "fast"}));
        assert_eq!(nine.form_fields(), ("45m".to_string(), "09:30".to_string(), "plan"));
        // A day's schedule with no time of day, changed: still none (the form's At is left empty for it).
        let d = save_message("d", "1d", Some(""), "plan", "/w", "go", true).expect("ok");
        assert!(d["at"].is_null(), "{d}");
        // A day and a half at 09:00: its time of day is shown and sent back, though its interval ends in "h".
        let long = Sched::of(&json!({"name": "l", "every": 129_600, "every_words": "36h", "at": "09:00"}));
        assert!(Sched::by_day(Some(&long), "36h") && !Sched::by_day(Some(&long), "2h"));
        assert!(!Sched::by_day(Some(&s), "45m"), "45 minutes has no time of day");
        let (every, at, _) = long.form_fields();
        let l = save_message(
            "l",
            &every,
            Sched::by_day(Some(&long), &every).then_some(at.as_str()),
            "plan",
            "/w",
            "go",
            true,
        )
        .expect("ok");
        assert_eq!((l["every"].as_str(), l["at"].as_str()), (Some("36h"), Some("09:00")), "{l}");
        let m = save_message("n", &s.every_words, None, "auto-edit", "/w", "go", true).expect("ok");
        assert_eq!(
            m,
            json!({"type": "schedule_save", "name": "n", "every": "45m", "mode": "auto-edit", "folder": "/w",
                   "prompt": "go", "edit": true})
        );
    }

    fn job(kind: &str, state: &str) -> Job {
        Job {
            id: format!("{kind}:{state}"),
            kind: kind.into(),
            title: "T".into(),
            state: state.into(),
            ..Job::default()
        }
    }

    #[test]
    fn a_run_shown_from_the_pet_is_opened_in_its_row_and_left_open_when_it_is() {
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let st = state(ui);
        st.open[0].set(false);
        let run = Job { id: "arena:r1".into(), ..job("arena", "waiting") };
        show_run(ui, &send, &run);
        assert!(st.open[0].get_untracked(), "Runs open");
        assert_eq!(st.opened.get_untracked().as_deref(), Some("arena:r1"));
        assert_eq!(*asked.borrow(), vec![json!({"type": "arena_agent_run_get", "run": "r1"})], "its steps read");
        // Shown again: still open (a press on its row would close it).
        show_run(ui, &send, &run);
        assert_eq!(st.opened.get_untracked().as_deref(), Some("arena:r1"));
        assert_eq!(asked.borrow().len(), 1);
    }

    #[test]
    fn the_runs_are_those_that_run_on_their_own_at_work_first_then_the_newest_that_ended() {
        let mut all = vec![job("shell", "running"), job("schedule", "completed"), job("task", "failed")];
        all.extend((0..MOST_ENDED + 5).map(|i| Job { id: format!("loop:{i}"), ..job("loop", "stopped") }));
        all.push(job("arena", "waiting"));
        all.push(job("sub-agent", "running"));
        let ids: Vec<String> = runs_of(&all).into_iter().map(|j| j.id).collect();
        assert_eq!(ids[..3], ["arena:waiting", "sub-agent:running", "schedule:completed"]);
        assert_eq!(ids.len(), 2 + MOST_ENDED, "every one at work, and the newest that ended");
        assert!(!ids.iter().any(|i| i.starts_with("shell:") || i.starts_with("task:")), "the coding jobs stay theirs");
        let now = 1_764_400_000_000;
        assert_eq!(next_ask(&[job("schedule", "running")], now), Some(EVERY_JOBS));
        assert_eq!(next_ask(&[job("sub-agent", "running")], now), Some(EVERY_JOBS));
        for quiet in
            [job("arena", "running"), job("loop", "running"), job("shell", "running"), job("schedule", "waiting")]
        {
            assert_eq!(
                next_ask(std::slice::from_ref(&quiet), now),
                None,
                "{} {}: nothing to learn by asking",
                quiet.kind,
                quiet.state
            );
        }
        // One that has read running long (as one left marked running does where processes are not looked at): asked
        // about less often, unless another has just begun.
        let long = Job { started_ms: Some(now - LONG_RUN_MS - 1), ..job("schedule", "running") };
        assert_eq!(next_ask(std::slice::from_ref(&long), now), Some(EVERY_JOBS_LONG));
        let new = Job { id: "sub-agent:new".into(), started_ms: Some(now - 1000), ..job("sub-agent", "running") };
        assert_eq!(next_ask(&[long, new], now), Some(EVERY_JOBS));
    }

    #[test]
    fn a_run_offers_stop_only_where_stopping_does_something_and_the_way_to_what_it_did() {
        let with = |j: Job, owner: Option<&str>| Job { owner: owner.map(str::to_string), ..j };
        assert_eq!(acts_of(&with(job("schedule", "running"), None)), [Act::Stop, Act::Log]);
        assert_eq!(
            acts_of(&with(job("schedule", "running"), Some("s1"))),
            [Act::Stop, Act::Log],
            "its session is written by its run till it ends"
        );
        assert_eq!(acts_of(&with(job("schedule", "waiting"), Some("s1"))), [Act::Log, Act::Session]);
        assert_eq!(acts_of(&with(job("schedule", "failed"), Some("s1"))), [Act::Log, Act::Session]);
        assert_eq!(acts_of(&job("schedule", "waiting")), [Act::Log], "nothing of it runs");
        assert_eq!(acts_of(&job("arena", "running")), [Act::Steps], "Arena has no stop");
        assert_eq!(acts_of(&job("sub-agent", "running")), [Act::Stop, Act::Open]);
        assert_eq!(acts_of(&job("loop", "running")), [Act::Stop]);
        assert_eq!(acts_of(&job("loop", "interrupted")), []);
    }

    #[test]
    fn a_run_that_waits_on_a_question_asked_here_is_answered_by_its_number() {
        let task = Job { ask: Some(3), ..job("sub-agent", "waiting") };
        assert_eq!(
            answer_message(&task, true),
            Some(json!({"type": "job_answer", "id": "sub-agent:waiting", "ask": 3, "answer": "yes"}))
        );
        assert_eq!(answer_message(&task, false).map(|m| m["answer"].clone()), Some(json!("no")));
        let schedule = Job { ask: Some(1), ..job("schedule", "waiting") };
        assert_eq!(answer_message(&schedule, true).map(|m| m["ask"].clone()), Some(json!(1)));
        assert_eq!(answer_message(&job("arena", "waiting"), true), None, "answered in Arena");
        assert_eq!(answer_message(&Job { ask: Some(1), ..job("schedule", "completed") }, true), None, "answered");
        // Its row says the question once.
        let said = |r: &str| Some(r.to_string());
        let waits = Job { result: said("Waits for you: Allow it?"), question: said("Allow it?"), ..task };
        assert_eq!(result_line(&waits), None);
        let done = Job { result: said("Done."), question: None, ..job("sub-agent", "completed") };
        assert_eq!(result_line(&done).as_deref(), Some("Done."));
    }

    #[test]
    fn a_run_that_waits_shows_what_its_call_was_asked_with_its_first_lines() {
        let text: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let edit = Job {
            arguments: json!({"path": "notes.md", "content": text}),
            ask: Some(2),
            ..job("sub-agent", "waiting")
        };
        let shown = asked_with(&edit).expect("shown");
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines[..3], ["path: notes.md", "content:", "  line 1"]);
        assert_eq!(lines.len(), ASKED_LINES + 1);
        assert_eq!(lines[ASKED_LINES], "… 10 more lines");
        let change = vec!["line 3".to_string(), "-old".into(), "+new".into()];
        let by_line = Job { arguments: json!({"edits": [{"at": "3"}]}), change, ..job("sub-agent", "waiting") };
        assert_eq!(asked_with(&by_line).as_deref(), Some("line 3\n-old\n+new"), "no JSON");
        let minified = Job { arguments: json!({"content": "x".repeat(5000)}), ..job("sub-agent", "waiting") };
        let shown = asked_with(&minified).expect("shown");
        assert_eq!(shown, format!("content:\n  {}…", "x".repeat(ASKED_LINE - 2)), "a long line is cut");
        let short = Job { arguments: json!({"command": "ls"}), ..job("sub-agent", "waiting") };
        assert_eq!(asked_with(&short).as_deref(), Some("command: ls"));
        assert_eq!(asked_with(&Job { state: "completed".into(), ..edit }), None, "it waits no more");
        assert_eq!(asked_with(&job("schedule", "waiting")), None, "none given");
    }

    #[test]
    fn a_run_says_what_it_is_where_it_stands_and_what_it_may_do() {
        let now = 1_764_400_000_000;
        let mut j = Job { mode: "auto-edit".into(), edits: true, folder: "/w".into(), ..job("schedule", "failed") };
        (j.started_ms, j.ended_ms) = (Some(now - 60_000), Some(now));
        assert_eq!(state_line(&j, now), format!("Schedule \u{b7} failed \u{b7} {}", clock(now, now)));
        assert_eq!(clock(now, now).len(), "09:00".len(), "the day's time alone, the same day");
        assert_eq!(clock(now - 3 * 86_400_000, now).len(), "2026-11-28 09:00".len(), "with its day, another day");
        assert_eq!(scope_line(&j), "mode auto-edit \u{b7} may change files \u{b7} in /w");
        let r = Job { started_ms: Some(now), mode: "plan".into(), ..job("sub-agent", "running") };
        assert_eq!(state_line(&r, now), format!("Background task \u{b7} running since {}", clock(now, now)));
        assert_eq!(scope_line(&r), "mode plan \u{b7} changes no file");
        assert_eq!(state_line(&job("arena", "waiting"), 0), "Arena agent \u{b7} waiting for a decision");
        assert_eq!(scope_line(&job("arena", "running")), "In Arena, with the agent's own tools and access");
        assert_eq!(state_line(&job("schedule", "completed"), 0), "Schedule \u{b7} done");
        assert_eq!((state_icon("interrupted"), state_icon("waiting")), ("warning", "question"));
    }

    #[test]
    fn a_runs_output_is_read_on_from_where_it_was_left_and_only_its_last_part_kept() {
        let mut t = Tail::of("schedule:nightly/20261129-090000.000");
        assert_eq!(
            t.ask(),
            Some(json!({"type": "schedule_log", "name": "nightly", "run": "20261129-090000.000", "after": 0}))
        );
        let reply = |text: &str, at: u64, cut: bool, ended: bool| {
            json!({"type": "schedule_log", "name": "nightly", "run": "20261129-090000.000", "text": text, "at": at,
                   "cut": cut, "ended": ended})
        };
        assert!(t.is(&reply("", 0, false, false)) && !t.is(&json!({"name": "nightly", "run": "other"})));
        let asked_from = |after: u64| json!({"name": "nightly", "run": "20261129-090000.000", "after": after});
        assert!(t.fits(&asked_from(0)) && !t.fits(&asked_from(10)), "a reply to what was asked last only");
        t.took(&reply("Building.\n", 10, false, false));
        t.took(&reply("Built.\n", 17, false, true));
        assert_eq!((t.text.as_str(), t.at, t.ended, t.note()), ("Building.\nBuilt.\n", 17, true, None));
        assert_eq!(t.shown(), "Building.\nBuilt.");
        let mut many = Tail::of("schedule:n/r");
        let lines: Vec<String> = (1..=40).map(|i| format!("Step {i}.")).collect();
        many.took(&json!({"name": "n", "run": "r", "text": lines.join("\n"), "at": 9, "cut": false, "ended": true}));
        assert_eq!(many.shown(), lines.join("\n"), "all that is kept, to scroll through");
        assert_eq!(many.note(), None, "nothing of it is left out");
        assert_eq!(t.ask().expect("ask")["after"], json!(17));
        // More than it keeps: the last part, from a line's start.
        let long = "a line of the output\n".repeat(MOST_TAIL / 10);
        t.took(&reply(&long, 17 + long.len() as u64, false, false));
        assert!(t.text.len() <= MOST_TAIL && t.text.starts_with("a line") && t.cut);
        assert!(t.note().is_some_and(|n| n.contains("code-arena schedule logs nightly 20261129-090000.000")));
        // What came between was left out by the driver: what is shown begins again.
        t.took(&reply("later\n", 99_999, true, false));
        assert_eq!((t.text.as_str(), t.cut), ("later\n", true));
        let mut quiet = Tail::of("schedule:n/r");
        quiet.took(&json!({"name": "n", "run": "r", "text": "", "at": 0, "cut": false, "ended": true}));
        assert_eq!(quiet.note().as_deref(), Some("It wrote nothing."));
        quiet.took(&json!({"name": "n", "run": "r", "error": "That run is not kept any more."}));
        assert_eq!(quiet.note().as_deref(), Some("That run is not kept any more."));
        // An error of a run some of whose output was read: taken, as the driver says where it was asked from.
        assert!(t.at > 0);
        let gone = json!({"type": "schedule_log", "name": "nightly", "run": "20261129-090000.000", "after": t.at,
                          "error": "That run is not kept any more."});
        assert!(t.fits(&gone), "{gone}");
        // Asked less often once it has written nothing for a while; at once again when it writes.
        let mut idle = Tail::of("schedule:n/r");
        let read = |text: &str| json!({"name": "n", "run": "r", "text": text, "at": 1, "cut": false, "ended": false});
        idle.took(&read("x"));
        for _ in 0..QUIET_READS {
            assert_eq!(idle.next_in(), EVERY_LOG);
            idle.took(&read(""));
        }
        assert_eq!(idle.next_in(), EVERY_LOG_QUIET);
        idle.took(&read("y"));
        assert_eq!(idle.next_in(), EVERY_LOG);
    }

    #[test]
    fn agents_and_tasks_say_whose_and_when() {
        let a = Agent::of(
            &json!({"id": "a", "name": "Reviewer", "description": "Reviews an MR.", "enabled": false, "mine": false, "owner": "Sara"}),
        );
        assert_eq!(a.line(), "Reviews an MR. \u{b7} Shared by Sara \u{b7} Off");
        let k = Task::of(&json!({"id": "t", "name": "Morning", "when": "0 9 * * * Asia/Tehran", "enabled": true,
            "next_words": "2026-11-28 09:00", "last_status": "done", "last_words": "2026-11-27 09:00"}));
        assert_eq!(
            k.line(),
            "0 9 * * * Asia/Tehran \u{b7} last run done 2026-11-27 09:00 \u{b7} next 2026-11-28 09:00"
        );
    }

    #[test]
    fn a_run_is_followed_until_it_ends_however_long_and_while_it_waits_less_often() {
        let mut r = Run { agent: "Reviewer".into(), run: "r1".into(), ..Run::default() };
        assert!(r.again());
        assert_eq!(r.every(), EVERY_RUN);
        let goes_on = " It goes on in Arena whatever is done here: Open in Arena to stop it.";
        assert_eq!(r.head(), format!("Reviewer: starting\u{2026}{goes_on}"));
        let page = "https://arena.example/studio/a1?run=r1";
        r.took(&json!({"run": "r1", "status": "running", "ended": false, "link": page, "steps": [
            {"name": "Read", "status": "done", "output": "Looks right."}, {"kind": "llm", "status": "failed", "error": "No key"}]}));
        assert_eq!(r.head(), format!("Reviewer: running\u{2026}{goes_on}"));
        assert_eq!(r.link.as_deref(), Some(page), "where it is stopped");
        assert_eq!(
            r.steps[1],
            Step { name: "llm".into(), status: "failed".into(), said: "No key".into(), failed: true }
        );
        assert_eq!(step_icon(&r.steps[0].status), "pass");
        // It waits for its owner in Arena: followed still, less often, and answered there.
        let told = "Reviewer waits for its owner's approval in Arena (Agent Studio \u{2192} its runs).";
        r.took(&json!({"run": "r1", "status": "waiting", "ended": false, "waiting": true, "told": told, "steps": []}));
        assert!(r.again());
        assert_eq!(r.every(), EVERY_RUN_SLOW);
        assert_eq!(r.head(), format!("{told} Open in Arena to answer it."));
        assert_eq!(r.link.as_deref(), Some(page), "kept from the reply before");
        r.took(&json!({"run": "r1", "status": "done", "ended": true, "told": "Reviewer is done: Looks right.", "steps": []}));
        assert!(!r.again());
        assert_eq!(r.head(), "Reviewer is done: Looks right.");
        let mut gone = Run { agent: "A".into(), ..Run::default() };
        gone.took(&json!({"run": "r1", "error": "Not found"}));
        assert!(!gone.again() && gone.head() == "A: Not found");
        // Followed past ten minutes, less often.
        let long = Run { agent: "A".into(), asked: 1000, ..Run::default() };
        assert!(long.again());
        assert_eq!(long.every(), EVERY_RUN_SLOW);
        assert_eq!(Run { asked: 299, ..Run::default() }.every(), EVERY_RUN);
    }

    #[test]
    fn a_run_followed_is_asked_for_by_one_chain_of_asks() {
        let mut r = Run { agent: "A".into(), run: "r1".into(), ..Run::default() };
        // Two replies come (the row closed and opened again while an ask was out): one next ask is set going.
        assert!(r.arm());
        assert!(!r.arm(), "one is set to go already");
        // The timer of an earlier chain and that of this one: only one asks.
        assert!(r.fire());
        assert!(!r.fire(), "the other finds none set to go");
        assert_eq!(r.asked, 1);
        assert!(r.arm() && r.fire());
        // Once it ended, none is set going.
        r.took(&json!({"run": "r1", "status": "done", "ended": true, "told": "Done.", "steps": []}));
        assert!(!r.arm() && !r.fire());
        assert_eq!(r.asked, 2);
    }

    #[test]
    fn a_schedule_read_as_running_is_read_again_once_its_run_has_ended() {
        let running = Sched { name: "T".into(), running: true, ..Sched::default() };
        assert!(!behind(std::slice::from_ref(&running), &[job("schedule", "running")]), "it runs still");
        assert!(behind(std::slice::from_ref(&running), &[job("schedule", "completed")]));
        assert!(behind(std::slice::from_ref(&running), &[]));
        assert!(!behind(&[Sched { running: false, ..running }], &[]), "read as it is");
        // Asked once for each time it lags: the two saying otherwise for longer make no loop of asks.
        let mut lagging = false;
        assert!(reread(&mut lagging, true));
        assert!(!reread(&mut lagging, true), "asked about already");
        assert!(!reread(&mut lagging, false));
        assert!(reread(&mut lagging, true), "it lags again");
    }

    #[test]
    fn opening_a_runs_session_in_another_folder_is_asked_first() {
        let j = Job { folder: "/other".into(), owner: Some("s1".into()), ..job("schedule", "failed") };
        assert_eq!(elsewhere(&j, "/w").as_deref(), Some("Open Session works in /other"));
        assert_eq!(elsewhere(&j, "/other/"), None, "the folder open");
        assert_eq!(elsewhere(&job("schedule", "failed"), "/w"), None, "no folder said: as before");
    }
    #[test]
    fn a_schedule_of_2_0_reads_its_time_in_words_its_conditions_triggers_and_what_follows_a_run() {
        let s = Sched::of(&json!({"name": "n", "timing": "cron \"0 9 * * 1-5\"", "cron": "0 9 * * 1-5",
            "cron_words": "every weekday at 09:00", "held": true, "notes": ["only 09:00-17:00", "on signal"],
            "last_summary": "Two files", "triggers": [{"text": "signal", "words": "it is signalled"}],
            "actions": [{"text": "failure:notify", "words": "when it fails, tell me"}], "guard": "test -f x",
            "hours": "09:00-17:00", "only_if_changes": true, "retries": 2, "retry_delay": 300, "timeout": 1800,
            "overlap": "queue", "catch_up": "skip", "dry_first": true}));
        assert_eq!(s.when_words(), "every weekday at 09:00");
        assert_eq!(s.notes_line(), "only 09:00-17:00 \u{b7} on signal");
        assert!(s.held && s.queue && s.catch_up_skip && s.dry_first && s.only_changes);
        assert_eq!(
            (s.triggers.as_slice(), s.actions.as_slice()),
            (&["signal".to_string()][..], &["failure:notify".to_string()][..])
        );
        assert_eq!((s.retries, s.retry_delay, s.timeout, s.guard.as_str()), (2, 300, 1800, "test -f x"));
        // One of before 2.0, and one with no time of its own.
        let old = Sched::of(&json!({"name": "o", "timing": "every 2h", "every": 7200, "every_words": "2h"}));
        assert_eq!((old.when_words().as_str(), old.notes_line().as_str(), old.held), ("every 2h", "", false));
        let triggers = Sched::of(&json!({"name": "t", "timing": "on triggers", "every": 0, "every_words": "0d",
            "triggers": [{"text": "signal"}]}));
        assert_eq!(triggers.form_fields().0, "1d", "an interval it does not have is not offered as 0d");
    }

    #[test]
    fn a_run_kept_going_shows_its_first_line_and_a_dead_one_is_only_kept_from_starting_again() {
        let r = KeptRun::of(&json!({"id": "run-1", "prompt": "tidy up\nall", "folder": "/w", "state": "runs",
                                    "alive": true, "log": null}));
        assert_eq!((r.prompt.as_str(), r.stop_words(), r.log.clone()), ("tidy up", "Stop it", None));
        assert_eq!(KeptRun::of(&json!({"id": "run-2"})).stop_words(), "Do not start it again");
    }

    #[test]
    fn what_2_1_added_to_a_schedule_is_read_and_a_schedule_without_it_reads_as_before() {
        let s = Sched::of(&json!({"name": "n", "timing": "every 2h", "every": 7200, "every_words": "2h",
            "tools": ["read_file", "grep"], "idle": 600, "power": "battery", "windows": ["mon-fri 09:00-17:00"],
            "holidays": ["2026-12-25"], "if_unmet": "wait"}));
        assert_eq!(s.tools, ["read_file", "grep"]);
        assert_eq!((s.idle, s.power.as_str(), s.if_unmet_wait), (600, "battery", true));
        assert_eq!(
            (s.windows.as_slice(), s.holidays.as_slice()),
            (&["mon-fri 09:00-17:00".to_string()][..], &["2026-12-25".to_string()][..])
        );
        let old = Sched::of(&json!({"name": "o", "timing": "every 2h", "every": 7200, "every_words": "2h"}));
        assert!(old.tools.is_empty() && old.idle == 0 && old.power.is_empty() && !old.if_unmet_wait);
    }
}
