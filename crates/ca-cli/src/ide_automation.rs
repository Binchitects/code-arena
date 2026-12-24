//! The Automation view's side of the driver: this machine's schedules, and the person's agents and scheduled
//! tasks in Arena.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn). The schedules are `schedules.rs`'s, as `code-arena
//! schedule` keeps them; those due run while the driver runs (each minute it looks), as well as by the system's timer
//! once `code-arena schedule install` set it. The agents and tasks are Arena's (8.1 on), as `/arena-agents` and
//! `/arena-tasks` have them.
//!
//! Messages, all answered while a turn runs too:
//! - `automation{key?}` [T]: answered by `automation{key, folder, schedules: [{name, prompt, folder, every,
//!   every_words, timing, at, mode, model, on, running, next, next_words, last_run, last_words, last_status,
//!   last_question}]}`.
//!   Dates are seconds since 1970 with their local words ("2026-11-28 09:00"); `folder` is the session's, where a
//!   new schedule runs unless another is given (null when the due ones' run sent it). `last_status` is the newest
//!   run's: "running", "ok", "failed (exit code N)", "failed (did not start)", "interrupted", "stopped", "allowed
//!   once (run ID goes on)", "failed (not allowed)" or "waiting for a decision", and `last_question` what a run that
//!   waits is waiting to be told (the calls it could not ask about). When
//!   `schedules.json` cannot be read, `schedules` is empty and `error` says why (a `notice` says it too), and no
//!   change is saved over it.
//! - `schedule_save{name, every, at?, mode, folder, prompt, model?, edit?}` [T]: `every` is "30m", "2h", "1d" or
//!   seconds. With `edit: true` it changes the schedule of that name (its name stays; when it was added, whether it
//!   is off and, unless `model` is given, its model are kept), else it adds one, refused when the name is taken. A
//!   `notice{text, of, key, error?}` (what was added or changed, or why not), then `automation`.
//! - `schedule_run{name}` [T]: `automation` at once (it is running), then, when its run ends, a `notice` (how it
//!   ended and where its output is) and `automation` again.
//! - `schedule_stop{name}` [T]: its run stopped, whichever process runs it (`schedules::stop`): once its end is
//!   recorded (or it was asked and runs still), a `notice` saying so, or why it could not be, and `automation`.
//! - `schedule_on{name, on}`, `schedule_remove{name}` [T]: a `notice` when it cannot be, and `automation`.
//! - `schedule_log{name, run, after?}` [T]: a run's output (`run` is its id, as its job's id ends), from byte `after`
//!   on (from its start without it), the last [`MOST_LOG`] bytes at most: `schedule_log{name, run, text, at, cut,
//!   ended}`, where `at` is where the text ends (the next `after`), `cut` that what came before the text was left
//!   out, and `ended` that the run has ended and all of its output was read; or `{name, run, error}`. Every reply
//!   says back the `after` it was asked with.
//! - `kept_runs{key?}` [T]: the runs of `-p --keep-going`: `kept_runs{key, runs: [{id, prompt, folder, session, state,
//!   alive, log}]}`, where `state` is in words, `log` the file its output goes to once its terminal is gone (null while
//!   there is none).
//! - `kept_stop{id}` [T]: it is asked to stop, or, dead, not started again: a `notice`, then `kept_runs`, and once more
//!   when it is over.
//! - `kept_log{id}` [T]: the last [`MOST_LOG`] bytes of that file: `kept_log{id, text}`, or `{id, error}`.
//! - `arena_agents{key?}` [T]: `arena_agents{key, agents: [{id, name, description, enabled, mine, owner, trigger}],
//!   error?}`; `error` says why there are none to show (not signed in, an Arena without them).
//! - `arena_agent_run{id, text, name?}` [T]: `arena_agent_run{key, id, run}` (the run's id), or with `error`. `name`,
//!   the agent's, is its job's title (else its id). The driver then follows the run till it ends, however long, as it
//!   follows each it started (those an IDE before it did not see end too, begun within a day): each change is kept in
//!   its job's record, and `jobs` is sent as where it stands changes.
//! - `arena_agent_run_get{run}` [T]: `arena_agent_run_get{key, run, workflow, status, ended, waiting, error, answer,
//!   told, link, steps: [{name, kind, status, output, error}]}`, or `{run, error}` when it cannot be read. `link` is
//!   the run's page in Arena: Arena has no way to stop a run or answer what it waits on from here, so both are done
//!   there.
//! - `arena_tasks{key?}` [T]: `arena_tasks{key, tasks: [{id, name, prompt, cron, time_zone, when, enabled, running,
//!   next_words, last_status, last_words, last_link}], error?}`.
//! - `arena_task_run{id, name?}` [T]: a `notice` (started, running already, or why not), then `arena_tasks`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ca_arena::automation::{Agent, AgentRun, Started, Task};
use ca_arena::{ArenaClient, Feature};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Kept, Rule, Shared, kind, send};
use crate::schedules::{self, New, Schedule};

// The form's fields and replies (see its own header): the messages `schedule_history`, `schedule_words`,
// `schedule_trigger` and `schedule_confirm`.
#[path = "ide_schedule_form.rs"]
mod form;

/// How often the due schedules are looked for while the driver runs: each minute, on the minute (a second after, so
/// that the minute a cron names has begun), not a minute after the driver started. Its time is met at that look: a
/// cron's minute is kept to within a second while the IDE is open; the system's timer, which looks every 5 minutes,
/// is the fallback with it closed, up to 5 minutes late.
const TICK: Duration = Duration::from_secs(60);

/// How long until the next look: to a second past the next whole minute of `now` (seconds since 1970).
fn until_next_look(now: i64, sub_second_ms: u32) -> Duration {
    let into = (now.rem_euclid(60)) as u64 * 1000 + u64::from(sub_second_ms);
    Duration::from_millis(if into < 1000 { 1000 - into } else { 61_000 - into })
}

/// Said when no Arena is signed in to.
/// How long the IDE, as it ends, waits for the runs it started to have stopped and been recorded.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Why no run begins once the IDE ends.
const CLOSING: &str = "Code Arena is closing: no schedule runs now.";

/// The changes to the schedules' file a face asked for (saved, turned on or off, removed) and the lists it asked for,
/// in the order they came: made off the driver's loop (a slow disk holds no turn) one at a time, each read where the
/// one before left it, and the IDE's end waits for those still waiting ([`drain`]).
#[derive(Default)]
struct Changes {
    waiting: Mutex<VecDeque<Box<dyn FnOnce() + Send>>>,
    /// Held while the waiting ones are made: by one worker at a time.
    making: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A change (or a list) put after those waiting.
fn queue(kept: &Kept, change: impl FnOnce() + Send + 'static) -> Arc<Changes> {
    let c = kept.of::<Changes>();
    lock(&c.waiting).push_back(Box::new(change));
    c
}

/// A change (or a list) made after those waiting, off the loop.
fn change(kept: &Kept, change: impl FnOnce() + Send + 'static) {
    let c = queue(kept, change);
    tokio::task::spawn_blocking(move || drain(&c));
}

/// The waiting changes made, in the order they came (one being made by another worker is waited for).
fn drain(c: &Changes) {
    let _one = lock(&c.making);
    loop {
        // Let go of before it is made: one asked for meanwhile is queued after it.
        let next = lock(&c.waiting).pop_front();
        let Some(change) = next else { return };
        change();
    }
}

const NO_ARENA: &str = "Sign in to Arena to see your agents and scheduled tasks there.";

/// This area in the driver.
pub struct Here;

/// Whether the due schedules are looked for already (once for the driver's life, whatever session it has).
#[derive(Default)]
struct Ticking(AtomicBool);

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("automation", Rule::Turn),
        ("schedule_save", Rule::Turn),
        ("schedule_run", Rule::Turn),
        ("schedule_stop", Rule::Turn),
        ("schedule_on", Rule::Turn),
        ("schedule_remove", Rule::Turn),
        ("schedule_log", Rule::Turn),
        ("schedule_history", Rule::Turn),
        ("schedule_words", Rule::Turn),
        ("schedule_trigger", Rule::Turn),
        ("schedule_confirm", Rule::Turn),
        ("kept_runs", Rule::Turn),
        ("kept_stop", Rule::Turn),
        ("kept_log", Rule::Turn),
        ("arena_agents", Rule::Turn),
        ("arena_agent_run", Rule::Turn),
        ("arena_agent_run_get", Rule::Turn),
        ("arena_tasks", Rule::Turn),
        ("arena_task_run", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        // The IDE ends: the changes asked for before are made, and the runs it started stop with it, those of the
        // system's timer go on (`stop_runs`).
        crate::ide_trust::on_stop(&sh.kept, "ide_automation", |sh, why| {
            if why == crate::ide_trust::Why::Quit {
                drain(&sh.kept.of::<Changes>());
                schedules::stop_runs(STOP_WAIT);
            }
        });
        if cfg!(test) || sh.kept.of::<Ticking>().0.swap(true, Ordering::SeqCst) {
            return;
        }
        // The Arena runs an IDE before this one started and did not see end are followed again.
        if let Some(a) = sh.arena.clone() {
            let sh = sh.clone();
            tokio::spawn(async move {
                let dir = sh.paths.jobs_dir();
                let runs = tokio::task::spawn_blocking(move || crate::ide_jobs::arena_unended(&dir)).await;
                for run in runs.unwrap_or_default() {
                    tokio::spawn(follow(sh.clone(), a.clone(), run));
                }
            });
        }
        let (config, out) = (sh.paths.config.clone(), sh.out.clone());
        let Ok(exe) = std::env::current_exe() else { return };
        RESIDENT.store(true, Ordering::SeqCst);
        tokio::spawn(async move {
            // Runs left marked running by a process that ended are recorded interrupted.
            let c = config.clone();
            let _ = tokio::task::spawn_blocking(move || schedules::sweep(&c)).await;
            loop {
                let t = chrono::Utc::now();
                tokio::time::sleep(
                    until_next_look(t.timestamp(), t.timestamp_subsec_millis()).min(TICK + Duration::from_secs(1)),
                )
                .await;
                let (c, e) = (config.clone(), exe.clone());
                // One look at a time: the next waits for this one's runs to end.
                let (ran, failed) = tokio::task::spawn_blocking(move || run_due(&c, &e)).await.unwrap_or_default();
                for e in failed {
                    send(&out, notice("schedule_run", &Value::Null, Err(e)));
                }
                if ran > 0 {
                    send(&out, listed(&config, None, &Value::Null));
                }
            }
        });
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let config = sh.paths.config.clone();
        let key = m["key"].clone();
        let name = m["name"].as_str().unwrap_or("").to_string();
        let (out, folder) = (sh.out.clone(), sh.folder.clone());
        match kind(m) {
            "automation" => {
                // Read and sent between changes: the last list sent is never older than one sent before it.
                change(&sh.kept, move || {
                    let v = listed(&config, Some(&folder), &key);
                    if let Some(e) = v["error"].as_str() {
                        send(&out, notice("schedule_list", &Value::Null, Err(e.to_string())));
                    }
                    send(&out, v);
                });
            }
            "schedule_save" => {
                let m = m.clone();
                change(&sh.kept, move || {
                    let said = saved(&config, &m);
                    send(&out, notice("schedule_save", &key, said));
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "schedule_on" | "schedule_remove" => {
                let (what, on) = (kind(m).to_string(), m["on"].as_bool().unwrap_or(true));
                change(&sh.kept, move || {
                    let said = if what == "schedule_on" { set_on(&config, &name, on) } else { removed(&config, &name) };
                    if said.is_err() {
                        send(&out, notice(&what, &key, said));
                    }
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "schedule_run" => {
                let Ok(exe) = std::env::current_exe() else {
                    send(&out, notice("schedule_run", &key, Err("This program's own path is not known.".into())));
                    return true;
                };
                tokio::task::spawn_blocking(move || {
                    let said = run_one(&config, &exe, &name, || {
                        send(&out, listed(&config, Some(&folder), &Value::Null));
                    });
                    send(&out, notice("schedule_run", &key, said));
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "schedule_history" => {
                tokio::task::spawn_blocking(move || send(&out, keyed(form::history_of(&config, &name), &key)));
            }
            "schedule_words" => {
                let v = form::words_of(m);
                send(&out, keyed(v, &key));
            }
            "schedule_trigger" => {
                let Ok(exe) = std::env::current_exe() else {
                    send(&out, notice("schedule_trigger", &key, Err("This program's own path is not known.".into())));
                    return true;
                };
                tokio::task::spawn_blocking(move || {
                    let said = schedules::signal(&config, &name)
                        .map(|()| format!("Signalled {name}: it runs at once if it can"))
                        .map_err(|e| capital(&format!("{e:#}")));
                    let ok = said.is_ok();
                    send(&out, notice("schedule_trigger", &key, said));
                    if ok {
                        run_due(&config, &exe);
                    }
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "schedule_confirm" => {
                change(&sh.kept, move || {
                    let said = schedules::confirm(&config, &name)
                        .map(|s| format!("{} is confirmed: its runs are real from now on", s.name))
                        .map_err(|e| capital(&format!("{e:#}")));
                    send(&out, notice("schedule_confirm", &key, said));
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "schedule_log" => {
                let run = m["run"].as_str().unwrap_or("").to_string();
                let after = m["after"].as_u64();
                tokio::task::spawn_blocking(move || send(&out, log_of(&config, &name, &run, after)));
            }
            "schedule_stop" => {
                tokio::task::spawn_blocking(move || {
                    send(&out, notice("schedule_stop", &key, stop_one(&config, &name, None)));
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
            }
            "kept_runs" => {
                let data = sh.paths.data.clone();
                tokio::task::spawn_blocking(move || send(&out, keyed(kept_runs(&data), &key)));
            }
            "kept_stop" => {
                let (data, id) = (sh.paths.data.clone(), m["id"].as_str().unwrap_or("").to_string());
                tokio::task::spawn_blocking(move || {
                    let said = crate::keep_going::stop(&data, &id).ok_or("That run is over.".to_string());
                    send(&out, notice("schedule_kept_stop", &key, said));
                    let runs = |v: &Value| v["runs"].as_array().is_some_and(|a| a.iter().any(|r| r["id"] == *id));
                    let now = kept_runs(&data);
                    let still = runs(&now);
                    send(&out, now);
                    // It ends a moment later: the view is told, as nothing else tells it.
                    if still && crate::keep_going::over_within(&data, &id, STOPS_WITHIN) {
                        send(&out, kept_runs(&data));
                    }
                });
            }
            "kept_log" => {
                let (data, id) = (sh.paths.data.clone(), m["id"].as_str().unwrap_or("").to_string());
                tokio::task::spawn_blocking(move || send(&out, keyed(kept_log(&data, &id), &key)));
            }
            "arena_agents" | "arena_tasks" => {
                let (out, paths, arena, k) = (sh.out.clone(), sh.paths.clone(), sh.arena.clone(), kind(m).to_string());
                tokio::spawn(async move {
                    let v = if k == "arena_agents" {
                        agents_listed(&paths, arena.as_ref()).await
                    } else {
                        tasks_listed(&paths, arena.as_ref()).await
                    };
                    send(&out, keyed(v, &key));
                });
            }
            "arena_agent_run" => {
                let (sh, arena) = (sh.clone(), sh.arena.clone());
                let (id, text) =
                    (m["id"].as_str().unwrap_or("").to_string(), m["text"].as_str().unwrap_or("").to_string());
                let agent = agent_title(m);
                tokio::spawn(async move {
                    let v = match &arena {
                        None => json!({"type": "arena_agent_run", "id": id, "error": NO_ARENA}),
                        Some(a) => started(a, &id, &text).await,
                    };
                    let run = v["run"].as_str().map(str::to_string);
                    if let Some(run) = &run {
                        crate::ide_jobs::arena_started(&sh.paths.jobs_dir(), &sh.session, &agent, run, &text);
                    }
                    send(&sh.out, keyed(v, &key));
                    if let (Some(run), Some(a)) = (run, arena) {
                        tokio::spawn(follow(sh, a, run));
                    }
                });
            }
            "arena_agent_run_get" => {
                let (sh, arena) = (sh.clone(), sh.arena.clone());
                let run = m["run"].as_str().unwrap_or("").to_string();
                tokio::spawn(async move {
                    let v = match arena {
                        None => json!({"type": "arena_agent_run_get", "run": run, "error": NO_ARENA}),
                        Some(a) => match a.agent_run(&run).await {
                            Ok(r) => {
                                // The face that asked asks for the jobs again when where it stands changed.
                                seen(&sh, &r);
                                run_of(&r, a.base())
                            }
                            Err(e) => json!({"type": "arena_agent_run_get", "run": run, "error": e.to_string()}),
                        },
                    };
                    send(&sh.out, keyed(v, &key));
                });
            }
            "arena_task_run" => {
                let (out, paths, arena) = (sh.out.clone(), sh.paths.clone(), sh.arena.clone());
                let id = m["id"].as_str().unwrap_or("").to_string();
                let name = if name.is_empty() { "The task".to_string() } else { name };
                tokio::spawn(async move {
                    let said = match &arena {
                        None => Err(NO_ARENA.to_string()),
                        Some(a) => match a.run_scheduled(&id).await {
                            Ok(Started::Started) => {
                                Ok(format!("{name} runs now in Arena: its answer comes to you there."))
                            }
                            Ok(Started::Running(w)) => Err(w),
                            Err(e) => Err(e.to_string()),
                        },
                    };
                    send(&out, notice("arena_task_run", &key, said));
                    send(&out, tasks_listed(&paths, arena.as_ref()).await);
                });
            }
            _ => return false,
        }
        true
    }
}

/// The key of the message answered, put in its reply.
fn keyed(mut v: Value, key: &Value) -> Value {
    if !key.is_null() {
        v["key"] = key.clone();
    }
    v
}

/// A sentence begun with a capital (the shell's errors begin small).
fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What a change said, as a corner bubble's `notice`: a sentence ended with a stop.
fn notice(of: &str, key: &Value, said: Result<String, String>) -> Value {
    let (text, error) = match said {
        Ok(t) => (t, false),
        Err(e) => (e, true),
    };
    let mut text = text.trim().to_string();
    if !text.ends_with(['.', '!', '?', ')']) {
        text.push('.');
    }
    keyed(json!({"type": "notice", "text": text, "of": of, "error": error}), key)
}

/// A time (seconds since 1970) in local words: "2026-11-28 09:00".
fn words(t: i64) -> String {
    if t == i64::MAX {
        return "never".to_string();
    }
    chrono::DateTime::from_timestamp(t, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// An Arena time ("2026-11-27T05:30:00Z") in local words, or as it came when it is not one.
fn iso_words(t: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(t)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| t.to_string())
}

/// One schedule, as the view shows it.
fn schedule_of(s: &Schedule) -> Value {
    let every = schedules::interval_words(s.every);
    let timing = match (&s.cron, &s.at) {
        (Some(_), _) => s.timing(),
        _ if s.every == 0 => s.timing(),
        (_, Some(at)) if s.every >= 86_400 => format!("every {every} at {at}"),
        _ => format!("every {every}"),
    };
    let mut v = json!({
        "name": s.name,
        "prompt": s.prompt,
        "folder": s.folder.to_string_lossy(),
        "every": s.every,
        "every_words": every,
        "timing": timing,
        "at": s.at,
        "cron": s.cron,
        "mode": s.mode,
        "model": s.model,
        "on": !s.off,
        "running": s.running(schedules::now()),
        "next": s.next(),
        "next_words": words(s.next()),
        "last_run": s.last_run(),
        "last_words": s.last_run().map(words),
        "last_status": s.status(schedules::now()),
        "last_question": s.last.as_ref().and_then(|r| r.question.clone()),
    });
    if let (Some(o), Value::Object(f)) = (v.as_object_mut(), form::fields(s)) {
        o.extend(f);
    }
    v
}

/// Whether this process looks for the due schedules each minute (the IDE's own scheduler, running).
static RESIDENT: AtomicBool = AtomicBool::new(false);

fn resident() -> bool {
    RESIDENT.load(Ordering::SeqCst)
}

/// The `automation` reply; with `error` when the schedules cannot be read.
fn listed(config: &Path, folder: Option<&str>, key: &Value) -> Value {
    match schedules::load(config) {
        Ok(all) => {
            let all: Vec<Value> = all.iter().map(schedule_of).collect();
            keyed(
                json!({"type": "automation", "folder": folder, "schedules": all, "resident": resident(), "schedule_2_1": true}),
                key,
            )
        }
        Err(e) => keyed(
            json!({"type": "automation", "folder": folder, "schedules": [], "error": capital(&format!("{e:#}"))}),
            key,
        ),
    }
}

/// The schedules, or why they cannot be read, as a notice says it.
fn loaded(config: &Path) -> Result<Vec<Schedule>, String> {
    schedules::load(config).map_err(|e| capital(&format!("{e:#}")))
}

/// A new schedule kept, or one changed (`edit`), from `schedule_save`: what was added or changed, or why not.
fn saved(config: &Path, m: &Value) -> Result<String, String> {
    let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let edit = m["edit"].as_bool() == Some(true);
    let mut all = loaded(config)?;
    let name = text("name");
    // The form's conditions, triggers and actions; none when it names none (a change then keeps those it has).
    let was = all.iter().find(|s| edit && s.name == name.trim()).map(|s| &s.ext);
    let ext = form::ext_of(m, was)?;
    let only_triggers = ext.as_ref().is_some_and(|e| !e.triggers.is_empty())
        || (ext.is_none()
            && edit
            && all.iter().find(|s| s.name == name.trim()).is_some_and(|s| !s.ext.triggers.is_empty()));
    // A timing in plain words ("every weekday at 9") is read as the cron it stands for.
    let said_cron = match m["when"].as_str().map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => Some(schedules::words::parse(w)?.cron),
        None => None,
    };
    // A cron in `cron` stands for the interval; a change that does not say one (the IDE's form has no cron field)
    // and keeps the interval it had (a cron's is a minute) keeps the cron it has.
    let cron = match (&said_cron, &m["cron"]) {
        (Some(c), _) => Some(c.clone()),
        (None, Value::String(c)) if !c.trim().is_empty() => Some(c.clone()),
        (None, Value::Null) if edit => {
            all.iter().find(|s| s.name == name.trim()).and_then(|s| s.cron.clone()).filter(|_| {
                m["every"].as_u64() == Some(60) || m["every"].as_str().and_then(schedules::interval) == Some(60)
            })
        }
        _ => None,
    };
    let every = if cron.is_some() {
        60
    } else {
        let every = match &m["every"] {
            Value::Number(n) => n.as_u64(),
            Value::String(s) if s.trim().is_empty() || s.trim() == "0" => Some(0),
            Value::String(s) => schedules::interval(s),
            Value::Null => Some(0),
            _ => None,
        };
        match every {
            // No time of its own: only its triggers start it.
            Some(0) if only_triggers => 0,
            Some(e) if e > 0 => e,
            _ => return Err("How often: every 30m, 2h, 1d, a cron: 0 9 * * 1-5, plain words like \"every weekday at 9\", or a trigger.".into()),
        }
    };
    // A change that does not say its model keeps the one it has (the IDE's form has none to say).
    let model = match &m["model"] {
        Value::Null if edit => all.iter().find(|s| s.name == name.trim()).and_then(|s| s.model.clone()),
        v => v.as_str().map(str::to_string),
    };
    let s = schedules::checked(
        &all,
        New {
            name,
            prompt: text("prompt"),
            folder: PathBuf::from(text("folder")),
            every,
            at: if cron.is_some() { None } else { m["at"].as_str().map(str::to_string) },
            cron,
            mode: text("mode"),
            model,
            ext,
        },
        edit,
    )
    .map_err(|e| capital(&format!("{e:#}")))?;
    let when = if s.every == 0 && s.cron.is_none() {
        "when a trigger is met".to_string()
    } else {
        format!("next {}", words(s.next()))
    };
    let said = format!(
        "Schedule {} {}: it runs {}, {when}",
        s.name,
        if edit { "changed" } else { "added" },
        schedule_of(&s)["timing"].as_str().unwrap_or(""),
    );
    // A change takes the place of the schedule it changes, where it was in the list.
    match all.iter().position(|x| x.name == s.name) {
        Some(i) => all[i] = s,
        None => all.push(s),
    }
    schedules::save(config, &all).map_err(|e| e.to_string())?;
    Ok(said)
}

/// A schedule turned on or off.
fn set_on(config: &Path, name: &str, on: bool) -> Result<String, String> {
    schedules::turn(config, name, on).map_err(|e| capital(&format!("{e:#}")))?;
    Ok(format!("{name} is {}", if on { "on" } else { "off" }))
}

/// The most of a run's output one `schedule_log` reply holds: its last part, when there is more.
const MOST_LOG: u64 = 64 * 1024;

/// How long a run kept going that was asked to stop is watched for its end, for the view's sake.
const STOPS_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

/// The `schedule_log` reply: the output of the schedule's run `run` from byte `after` on (its last MOST_LOG bytes at
/// most), found through the run's own record (never a path made of what was asked), cut where a character ends.
fn log_of(config: &Path, name: &str, run: &str, after: Option<u64>) -> Value {
    use std::io::{Read as _, Seek as _};
    // Every reply says where it was asked from: the view takes only one to what it asked last.
    let no = |e: &str| json!({"type": "schedule_log", "name": name, "run": run, "after": after, "error": e});
    // Only a schedule's own name names its runs' folder.
    if !schedules::load(config).is_ok_and(|all| all.iter().any(|s| s.name == name)) {
        return no("That run is not kept any more.");
    }
    let Some(r) = schedules::runs(config, name).into_iter().find(|r| r.id == run) else {
        return no("That run is not kept any more.");
    };
    let ended = !r.live(schedules::now());
    let Ok(mut f) = std::fs::File::open(&r.log) else {
        // Not written yet (its run is about to begin), or gone.
        return json!({"type": "schedule_log", "name": name, "run": run, "after": after, "text": "", "at": 0,
                      "cut": false, "ended": ended});
    };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    // A log shorter than what was read of it was written again: read from its start.
    let from = after.filter(|a| *a <= size).unwrap_or(0);
    let start = from.max(size.saturating_sub(MOST_LOG));
    let mut bytes = Vec::new();
    if f.seek(std::io::SeekFrom::Start(start)).is_err() || f.take(size - start).read_to_end(&mut bytes).is_err() {
        return no("Its output could not be read.");
    }
    let (text, end) = text_of(&bytes, start > from, ended);
    json!({"type": "schedule_log", "name": name, "run": run, "after": after, "text": text, "at": start + end as u64,
           "cut": start > from, "ended": ended})
}

/// The `kept_runs` reply.
fn kept_runs(data: &Path) -> Value {
    let one = |g: &crate::keep_going::Going| {
        let log = crate::keep_going::log_file(g);
        json!({
            "id": g.record.id,
            "prompt": g.record.asked.prompt,
            "folder": g.record.asked.folder.display().to_string(),
            "session": g.record.carried.session,
            "state": crate::keep_going::state_words(g),
            "alive": g.alive,
            "log": log.is_file().then(|| log.display().to_string()),
        })
    };
    let runs: Vec<Value> = crate::keep_going::all(data).iter().map(one).collect();
    json!({"type": "kept_runs", "runs": runs})
}

/// The `kept_log` reply: the end of the run's output, found by the run's id among those there are, never by a path made
/// of what was asked.
fn kept_log(data: &Path, id: &str) -> Value {
    use std::io::{Read as _, Seek as _};
    let no = |e: &str| json!({"type": "kept_log", "id": id, "error": e});
    let Some(g) = crate::keep_going::all(data).into_iter().find(|g| g.record.id == id) else {
        return no("That run is over.");
    };
    let Ok(mut f) = std::fs::File::open(crate::keep_going::log_file(&g)) else {
        return no("Its output is in the terminal it was started in.");
    };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = size.saturating_sub(MOST_LOG);
    let mut bytes = Vec::new();
    if f.seek(std::io::SeekFrom::Start(start)).is_err() || f.take(MOST_LOG).read_to_end(&mut bytes).is_err() {
        return no("Its output could not be read.");
    }
    json!({"type": "kept_log", "id": id, "text": text_of(&bytes, start > 0, true).0})
}

/// What of a log's bytes read is said, and where what is said of them ends. Begun inside a character (its first part
/// left out, `cut`): from the next one. Ended inside one while its run goes on: up to it, the rest read next time;
/// once its run ended nothing more comes, and the part of a character is said as one that cannot be read.
fn text_of(bytes: &[u8], cut: bool, ended: bool) -> (String, usize) {
    let skip = if cut { bytes.iter().take_while(|b| (**b & 0xC0) == 0x80).count() } else { 0 };
    let end = match std::str::from_utf8(&bytes[skip..]) {
        Err(e) if !ended && e.error_len().is_none() => skip + e.valid_up_to(),
        _ => bytes.len(),
    };
    (String::from_utf8_lossy(&bytes[skip..end]).into_owned(), end)
}

/// What an Arena agent's run started from the IDE is called among the jobs: the agent's name, else its id.
fn agent_title(m: &Value) -> String {
    let id = m["id"].as_str().unwrap_or("");
    m["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(id).trim().to_string()
}

/// A schedule removed.
fn removed(config: &Path, name: &str) -> Result<String, String> {
    let mut all = loaded(config)?;
    let before = all.len();
    all.retain(|s| s.name != name);
    if all.len() == before {
        return Err(format!("There is no schedule {name}"));
    }
    schedules::save(config, &all).map_err(|e| e.to_string())?;
    Ok(format!("Removed {name}"))
}

/// Runs one now (it blocks until its run ends), unless another process runs it; `began` once it is recorded
/// running. How it ended.
fn run_one(config: &Path, exe: &Path, name: &str, began: impl FnOnce()) -> Result<String, String> {
    if schedules::asked().is_some() {
        return Err(CLOSING.into());
    }
    let s =
        loaded(config)?.into_iter().find(|s| s.name == name).ok_or_else(|| format!("There is no schedule {name}"))?;
    let r = schedules::run(config, exe, &s.name, schedules::When::Now, began)
        .map_err(|e| capital(&format!("{e:#}")))?
        .ok_or_else(|| format!("{name} is running now"))?;
    ended(name, &r)
}

/// How a run that ran ended, as its notice says it.
fn ended(name: &str, r: &schedules::Run) -> Result<String, String> {
    let (said, log) = (r.words(schedules::now()), r.log.display());
    match r.outcome {
        schedules::Outcome::Ok => Ok(format!("{name} ran: ok (its output: {log})")),
        schedules::Outcome::Stopped => Ok(format!("{name} was stopped (its output: {log})")),
        schedules::Outcome::Waiting => {
            Err(format!("{name}: {said}. {} (its output: {log})", r.question.as_deref().unwrap_or_default()))
        }
        _ => Err(format!("{name}: {said} (its output: {log})")),
    }
}

/// `job_answer` for the schedule's run `run`, which ended waiting for a decision: yes (`said`) takes it up in a run
/// of its own, as its session, in the mode and the folder it ran in, with the first call it waits on allowed once
/// (it blocks until that run ends); no records it denied, and nothing more of it runs. Refused when the run's session
/// is the one worked in here. `answered` with what was done (once that run's session says it goes on), or why not; a `notice` as the run ends, and `automation` as it begins and ends.
pub(crate) fn answer_run(
    sh: &Shared,
    name: &str,
    run: &str,
    said: &str,
    answered: impl FnOnce(Result<String, String>),
) {
    let (config, out, folder) = (&sh.paths.config, &sh.out, sh.folder.as_str());
    // Only a run of the schedule's that is kept is answered (the face names it).
    let Some(waited) = schedules::runs(config, name).into_iter().find(|r| r.id == run) else {
        return answered(Err(format!("That run of {name} is not kept any more.")));
    };
    let call = waited.calls.first().map(|c| schedules::shown_call(c)).unwrap_or_default();
    match said {
        "no" => {
            answered(
                schedules::deny(config, name, run)
                    .map(|_| format!("Not allowed: {call}. {name}'s run ends there, as failed."))
                    .map_err(|e| capital(&format!("{e:#}"))),
            );
            send(out, listed(config, Some(folder), &Value::Null));
        }
        "yes" => {
            if schedules::asked().is_some() {
                return answered(Err(CLOSING.into()));
            }
            // Two processes would write the session: the driver's turns and the run's.
            if waited.session.as_deref() == Some(sh.session.as_str()) {
                return answered(Err("That run's session is open here: open another session, then allow it.".into()));
            }
            let Ok(exe) = std::env::current_exe() else {
                return answered(Err("This program's own path is not known.".into()));
            };
            let mut answered = Some(answered);
            let again = schedules::When::Again(run.to_string());
            let r = schedules::run(config, &exe, name, again, || {
                if let Some(a) = answered.take() {
                    a(Ok(format!("Allowed once: {call}. {name} goes on, as the same session.")));
                }
                send(out, listed(config, Some(folder), &Value::Null));
            });
            let why = match r {
                // Its session never said it went on: the run answered waits still.
                Ok(Some(r)) if answered.is_some() => {
                    format!(
                        "{name} could not go on: {}. Its run waits still: answer it again.",
                        r.words(schedules::now())
                    )
                }
                Ok(Some(r)) => {
                    send(out, notice("schedule_run", &Value::Null, ended(name, &r)));
                    send(out, listed(config, Some(folder), &Value::Null));
                    return;
                }
                Ok(None) => format!("{name} is running now: answer once that run ends"),
                Err(e) => capital(&format!("{e:#}")),
            };
            match answered.take() {
                Some(a) => {
                    a(Err(why));
                    send(out, listed(config, Some(folder), &Value::Null));
                }
                // It had begun: how it ended could not be recorded.
                None => send(out, notice("schedule_run", &Value::Null, Err(why))),
            }
        }
        _ => answered(Err("Answer yes or no.".into())),
    }
}

/// The schedule's run stopped (`id`, or whichever runs), whichever process runs it; it blocks until its end is
/// recorded, [`schedules::STOP_WAIT`] at most. What it said, or why it could not be.
pub(crate) fn stop_one(config: &Path, name: &str, id: Option<&str>) -> Result<String, String> {
    let r = schedules::stop(config, name, id, schedules::STOP_WAIT).map_err(|e| capital(&format!("{e:#}")))?;
    Ok(match r.outcome {
        schedules::Outcome::Running => format!("{name} was asked to stop, and runs still"),
        schedules::Outcome::Stopped => format!("Stopped {name}"),
        // It ended another way just before it was stopped.
        _ => format!("{name} had ended: {}", r.words(schedules::now())),
    })
}

/// Runs those due now, each looked at again under its lock (the system's timer or another window may run it, or
/// have just run it). How many ran, and why each that could not be run was not (its lock or its record could not be
/// written). Runs left marked running by a process that ended are recorded interrupted first, so that they do not
/// hold their schedules back (where a process cannot be told from a later one, for STALE_SECS). A list that cannot
/// be read runs nothing; the Automation view says why.
fn run_due(config: &Path, exe: &Path) -> (usize, Vec<String>) {
    schedules::sweep(config);
    let Ok(all) = schedules::load(config) else { return (0, Vec::new()) };
    let t = schedules::now();
    let (mut ran, mut failed) = (0, Vec::new());
    for (s, how) in all.into_iter().filter_map(|s| schedules::look(config, &s, t).map(|w| (s, w))) {
        // The IDE ends: none begins.
        if schedules::asked().is_some() {
            break;
        }
        match schedules::run(config, exe, &s.name, how, || {}) {
            Ok(Some(_)) => ran += 1,
            Ok(None) => {}
            Err(e) => failed.push(format!("{} could not run: {}", s.name, capital(&format!("{e:#}")))),
        }
    }
    (ran, failed)
}

/// One agent, as the view shows it.
fn agent_of(a: &Agent) -> Value {
    json!({"id": a.id, "name": a.name, "description": a.description, "enabled": a.enabled, "mine": a.mine,
           "owner": a.owner, "trigger": a.trigger})
}

/// The `arena_agents` reply: the agents, or why there are none to show.
async fn agents_listed(paths: &ca_core::Paths, arena: Option<&ArenaClient>) -> Value {
    let got = async {
        let a = arena.ok_or(NO_ARENA.to_string())?;
        crate::automation::usable(paths, a, Feature::AutomationAgents).await?;
        a.agents().await.map_err(|e| e.to_string())
    };
    match got.await {
        Ok(list) => json!({"type": "arena_agents", "agents": list.iter().map(agent_of).collect::<Vec<_>>()}),
        Err(e) => json!({"type": "arena_agents", "agents": [], "error": e}),
    }
}

/// An agent started with what it is given: the `arena_agent_run` reply.
async fn started(arena: &ArenaClient, id: &str, text: &str) -> Value {
    let text = text.trim();
    match arena.run_agent(id, (!text.is_empty()).then_some(text), &[]).await {
        Ok(run) => json!({"type": "arena_agent_run", "id": id, "run": run}),
        Err(e) => json!({"type": "arena_agent_run", "id": id, "error": e.to_string()}),
    }
}

/// A run as it stands, in the Arena at `base`: the `arena_agent_run_get` reply. `link` is its page there, where it is
/// stopped or what it waits on answered (Arena has no way to do either from here).
fn run_of(r: &AgentRun, base: &str) -> Value {
    let steps: Vec<Value> = r
        .steps
        .iter()
        .map(|s| json!({"name": s.name, "kind": s.kind, "status": s.status, "output": s.output, "error": s.error}))
        .collect();
    json!({
        "type": "arena_agent_run_get",
        "run": r.id,
        "workflow": r.workflow,
        "status": r.status,
        "ended": r.ended(),
        "waiting": r.status == "waiting",
        "error": r.error,
        "answer": r.answer(),
        "told": crate::automation::told(r),
        "link": r.page(base),
        "steps": steps,
    })
}

/// An Arena run as it was read, kept in its job's record. Whether where it stands changed.
fn seen(sh: &Shared, r: &AgentRun) -> bool {
    let told = crate::automation::told(r);
    crate::ide_jobs::arena_seen(&sh.paths.jobs_dir(), &r.id, &r.status, &told)
}

/// How often a run the IDE started is asked for while it goes on; less often once it has gone on FOLLOW_LONG, or
/// while it waits for its owner's answer in Arena (which may take hours).
const FOLLOW_EVERY: Duration = Duration::from_secs(2);
const FOLLOW_SLOW: Duration = Duration::from_secs(30);
const FOLLOW_LONG: Duration = Duration::from_secs(600);
/// How many asks in a row may fail to reach Arena (FOLLOW_SLOW apart: ten minutes) before a run is no longer followed.
const MOST_UNREACHED: u32 = 20;

/// How long after a run followed for `followed` is asked for again.
fn follow_in(followed: Duration, waiting: bool) -> Duration {
    if waiting || followed >= FOLLOW_LONG { FOLLOW_SLOW } else { FOLLOW_EVERY }
}

/// Whether Arena's answer means asking again will not help (the run is gone, or not the person's to read). Too many
/// asks, one that took too long, and a page that is not Arena's (a proxy's while it restarts) pass.
fn lasting(e: &ca_arena::ArenaError) -> bool {
    match e {
        ca_arena::ArenaError::Net(_) | ca_arena::ArenaError::Parse { .. } => false,
        ca_arena::ArenaError::Status { status, .. } => *status < 500 && !matches!(status, 408 | 429),
        _ => true,
    }
}

/// A run no longer followed: its record says so (it may go on in Arena), and the faces are told.
fn let_go(sh: &Shared, run: &str, why: String) {
    if crate::ide_jobs::arena_let_go(&sh.paths.jobs_dir(), run, &format!("{why}: it may go on there.")) {
        crate::ide_jobs::changed(sh);
    }
}

/// An Arena agent's run the IDE started, followed till it ends, however long it goes on (and while it waits for its
/// owner there): each change of where it stands kept in its job's record, and the faces told the jobs again. Several
/// are followed at once, one task each; it ends with the driver, or once Arena cannot be asked. (A face shows the
/// steps of the one opened by asking for it, `arena_agent_run_get`.)
async fn follow(sh: Shared, arena: ArenaClient, run: String) {
    let began = std::time::Instant::now();
    let (mut unreached, mut waiting) = (0, false);
    loop {
        match arena.agent_run(&run).await {
            Ok(r) => {
                unreached = 0;
                waiting = r.status == "waiting";
                if seen(&sh, &r) {
                    crate::ide_jobs::changed(&sh);
                }
                if r.ended() {
                    return;
                }
            }
            Err(e) if lasting(&e) => return let_go(&sh, &run, format!("Arena would not say how it goes ({e})")),
            Err(_) => {
                unreached += 1;
                if unreached >= MOST_UNREACHED {
                    return let_go(&sh, &run, "Arena could not be asked for ten minutes".into());
                }
            }
        }
        // Arena out of reach (a network that drops a while): asked less often meanwhile.
        tokio::time::sleep(follow_in(began.elapsed(), waiting || unreached > 0)).await;
    }
}

/// One scheduled task, as the view shows it.
fn task_of(t: &Task) -> Value {
    let when = if t.trigger.as_deref().is_some_and(|x| x != "schedule") {
        format!("on {} events", t.trigger.clone().unwrap_or_default())
    } else {
        format!("{} {}", t.cron, t.time_zone.clone().unwrap_or_default()).trim().to_string()
    };
    let last = t.last_run.as_ref();
    json!({
        "id": t.id,
        "name": t.name,
        "prompt": t.prompt,
        "cron": t.cron,
        "time_zone": t.time_zone,
        "when": when,
        "enabled": t.enabled,
        "running": t.running,
        "next_words": t.next_runs.first().map(|n| iso_words(n)),
        "last_status": last.map(|r| r.status.clone()),
        "last_words": last.and_then(|r| r.finished_at.as_deref().or(r.started_at.as_deref())).map(iso_words),
        "last_link": last.and_then(|r| r.link.clone()),
    })
}

/// The `arena_tasks` reply: the tasks, or why there are none to show.
async fn tasks_listed(paths: &ca_core::Paths, arena: Option<&ArenaClient>) -> Value {
    let got = async {
        let a = arena.ok_or(NO_ARENA.to_string())?;
        crate::automation::usable(paths, a, Feature::AutomationScheduled).await?;
        a.scheduled().await.map_err(|e| e.to_string())
    };
    match got.await {
        Ok(list) => json!({"type": "arena_tasks", "tasks": list.iter().map(task_of).collect::<Vec<_>>()}),
        Err(e) => json!({"type": "arena_tasks", "tasks": [], "error": e}),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_resident_scheduler_looks_a_second_past_each_minute() {
        let m = 1_700_000_000 - 1_700_000_000 % 60;
        assert_eq!(super::until_next_look(m, 0).as_millis(), 1_000);
        assert_eq!(super::until_next_look(m, 1_000).as_millis(), 60_000);
        assert_eq!(super::until_next_look(m + 30, 0).as_millis(), 31_000);
        assert_eq!(super::until_next_look(m + 59, 500).as_millis(), 1_500);
        assert_eq!(super::until_next_look(-1, 0).as_millis(), 2_000, "before 1970 too");
    }

    use super::*;
    use ca_core::Secret;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn save_msg(folder: &Path, name: &str, every: &str) -> Value {
        json!({"type": "schedule_save", "name": name, "every": every, "at": "09:00", "mode": "plan",
               "folder": folder.to_string_lossy(), "prompt": "Run the tests."})
    }

    #[test]
    fn the_runs_kept_going_are_listed_read_and_stopped() {
        use crate::keep_going::record::{Asked, Record, run_lock};
        let d = tempfile::tempdir().expect("dir");
        assert_eq!(kept_runs(d.path())["runs"], json!([]));
        let asked: Asked = serde_json::from_value(json!({
            "prompt": "tidy up", "folder": "/w", "output": "text", "resume": "new"
        }))
        .expect("asked");
        let new = || {
            let (dir, record) = Record::new(d.path(), asked.clone()).expect("new");
            record.write(&dir).expect("kept");
            (dir, record.id)
        };
        let ((dir, works), (_, dead)) = (new(), new());
        let lock = run_lock(&dir).expect("lock").expect("free");
        let v = kept_runs(d.path());
        let of = |id: &str| v["runs"].as_array().expect("runs").iter().find(|r| r["id"] == id).expect("there").clone();
        assert_eq!((of(&works)["alive"].clone(), of(&dead)["alive"].clone()), (json!(true), json!(false)));
        assert_eq!((of(&works)["prompt"].as_str(), of(&works)["log"].is_null()), (Some("tidy up"), true));
        assert!(of(&dead)["state"].as_str().is_some_and(|s| s.starts_with("died")));
        assert!(kept_log(d.path(), &works)["error"].as_str().is_some_and(|e| e.contains("terminal")));
        std::fs::write(dir.with_extension("log"), format!("{}the end", "x".repeat(MOST_LOG as usize))).expect("log");
        let text = kept_log(d.path(), &works)["text"].as_str().expect("text").to_string();
        assert!(text.ends_with("the end") && text.len() as u64 == MOST_LOG);
        assert!(kept_log(d.path(), "../x")["error"].is_string());
        assert!(crate::keep_going::stop(d.path(), &dead).is_some_and(|s| s.contains("not started again")));
        assert_eq!(kept_runs(d.path())["runs"].as_array().map(Vec::len), Some(1));
        let short = std::time::Duration::from_millis(1);
        assert!(crate::keep_going::over_within(d.path(), &dead, short));
        assert!(crate::keep_going::stop(d.path(), &works).is_some_and(|s| s.contains("asked to stop")));
        assert_eq!(kept_runs(d.path())["runs"][0]["state"], "was asked to stop");
        assert!(!crate::keep_going::over_within(d.path(), &works, short), "it is at work still");
        drop(lock);
    }

    /// Changes asked for one after another are made in that order, however many workers wait to make them, and the
    /// IDE's end makes those still waiting before it says `bye`.
    #[test]
    fn the_schedules_changes_are_made_in_the_order_they_came_and_the_ides_end_waits_for_them() {
        let kept = Kept::default();
        let made = Arc::new(Mutex::new(Vec::new()));
        let c = kept.of::<Changes>();
        // A change being made (a slow disk): those asked for meanwhile wait, each with a worker of its own.
        let first = lock(&c.making);
        let workers: Vec<_> = (0..5)
            .map(|n| {
                let made = made.clone();
                let c = queue(&kept, move || lock(&made).push(n));
                std::thread::spawn(move || drain(&c))
            })
            .collect();
        drop(first);
        for w in workers {
            w.join().expect("made");
        }
        assert_eq!(*lock(&made), [0, 1, 2, 3, 4]);
        // Asked for and not yet made when the IDE ends: made by its end.
        for n in 5..7 {
            let made = made.clone();
            queue(&kept, move || lock(&made).push(n));
        }
        drain(&kept.of::<Changes>());
        assert_eq!(*lock(&made), [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn a_schedule_is_saved_listed_turned_off_and_removed() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        let said = saved(c, &save_msg(work.path(), "nightly", "1d")).expect("saved");
        assert!(said.starts_with("Schedule nightly added: it runs every 1d at 09:00, next "), "{said}");
        assert!(
            saved(c, &save_msg(work.path(), "nightly", "1d"))
                .expect_err("twice")
                .starts_with("There is a schedule nightly already")
        );
        assert!(saved(c, &save_msg(work.path(), "x", "often")).expect_err("every").contains("How often"));
        let v = listed(c, Some("/w"), &json!(7));
        assert_eq!((v["key"].clone(), v["folder"].clone()), (json!(7), json!("/w")));
        let s = &v["schedules"][0];
        assert_eq!(
            (s["name"].as_str(), s["timing"].as_str(), s["on"].as_bool()),
            (Some("nightly"), Some("every 1d at 09:00"), Some(true))
        );
        assert!(s["next_words"].as_str().is_some_and(|w| w.ends_with("09:00")));
        assert!(s["last_status"].is_null() && !s["running"].as_bool().unwrap_or(true));
        set_on(c, "nightly", false).expect("off");
        assert_eq!(listed(c, None, &Value::Null)["schedules"][0]["on"], json!(false));
        assert!(set_on(c, "nope", true).is_err());
        removed(c, "nightly").expect("removed");
        assert_eq!(listed(c, None, &Value::Null)["schedules"], json!([]));
        assert!(removed(c, "nightly").is_err());
    }

    #[test]
    fn a_schedule_run_marks_it_running_then_says_how_it_ended() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        saved(c, &save_msg(work.path(), "once", "2h")).expect("saved");
        let mut seen = None;
        // No such program: its run fails, as one whose process could not start.
        let said = run_one(c, Path::new("/no/such/code-arena"), "once", || {
            seen = Some(listed(c, None, &Value::Null)["schedules"][0]["running"].clone());
        });
        assert_eq!(seen, Some(json!(true)), "running while it runs");
        assert!(said.expect_err("failed").starts_with("once: failed (did not start) (its output: "));
        let s = &listed(c, None, &Value::Null)["schedules"][0];
        assert_eq!(s["last_status"], json!("failed (did not start)"));
        assert!(s["last_words"].as_str().is_some() && s["running"] == json!(false));
        assert!(run_one(c, Path::new("/x"), "nope", || {}).is_err());
        let n = notice("schedule_run", &json!("k"), Err("once failed".into()));
        assert_eq!(
            n,
            json!({"type": "notice", "text": "once failed.", "of": "schedule_run", "error": true, "key": "k"})
        );
    }

    #[test]
    fn a_cron_schedule_is_saved_shown_and_kept_by_a_change_that_does_not_name_one() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        let mut m = save_msg(work.path(), "weekdays", "1d");
        m["cron"] = json!("0 9 * * 1-5");
        let said = saved(c, &m).expect("added");
        assert!(said.contains("cron \"0 9 * * 1-5\""), "{said}");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!(
            (v["cron"].clone(), v["timing"].clone(), v["at"].clone()),
            (json!("0 9 * * 1-5"), json!("cron \"0 9 * * 1-5\""), json!(null))
        );
        // The form's change names no cron and its interval is the cron's minute: the cron stays.
        let mut edit = save_msg(work.path(), "weekdays", "1m");
        edit["edit"] = json!(true);
        edit["mode"] = json!("auto-edit");
        saved(c, &edit).expect("changed");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!((v["cron"].clone(), v["mode"].clone()), (json!("0 9 * * 1-5"), json!("auto-edit")));
        // An interval in the change makes it an interval schedule again.
        edit["every"] = json!("2h");
        saved(c, &edit).expect("interval");
        assert_eq!(listed(c, None, &Value::Null)["schedules"][0]["cron"], json!(null));
        // A bad cron says its field.
        let mut bad = save_msg(work.path(), "bad", "1d");
        bad["cron"] = json!("0 24 * * *");
        assert!(saved(c, &bad).expect_err("bad").contains("Cron field 2 (hour)"));
    }

    #[test]
    fn what_2_1_added_is_saved_listed_and_kept_by_a_change_that_names_only_the_older_fields() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        let mut m = save_msg(work.path(), "careful", "1d");
        m["tools"] = json!(["read_file", "grep"]);
        m["power"] = json!("ac");
        m["idle"] = json!("10m");
        m["windows"] = json!(["mon-fri 09:00-17:00"]);
        m["holidays"] = json!(["2026-12-25"]);
        m["if_unmet"] = json!("wait");
        m["actions"] = json!(["success:pr", "always:chat"]);
        m["triggers"] = json!(["ci:.ci/result"]);
        saved(c, &m).expect("added");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!(v["tools"], json!(["read_file", "grep"]));
        assert_eq!(
            (v["power"].clone(), v["idle"].clone(), v["if_unmet"].clone()),
            (json!("ac"), json!(600), json!("wait"))
        );
        assert_eq!(
            (v["windows"].clone(), v["holidays"].clone()),
            (json!(["mon-fri 09:00-17:00"]), json!(["2026-12-25"]))
        );
        let said: Vec<&str> =
            v["actions"].as_array().expect("actions").iter().filter_map(|a| a["text"].as_str()).collect();
        assert_eq!(said, ["success:pr", "always:chat"], "the mark for 2.0 programs is not shown");
        // A form of 2.0 changes a field it knows and names none of the new ones: they stay.
        let mut edit = save_msg(work.path(), "careful", "1d");
        edit["edit"] = json!(true);
        edit["retries"] = json!(2);
        saved(c, &edit).expect("changed");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!(
            (v["retries"].clone(), v["tools"].clone(), v["power"].clone()),
            (json!(2), json!(["read_file", "grep"]), json!("ac"))
        );
        assert_eq!(v["actions"].as_array().map(Vec::len), Some(2), "its actions and triggers stay too");
        // A form that names them clears them.
        edit["tools"] = json!([]);
        edit["power"] = json!("");
        edit["windows"] = json!([]);
        saved(c, &edit).expect("cleared");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!(
            (v["tools"].clone(), v["power"].clone(), v["windows"].clone(), v["idle"].clone()),
            (json!([]), json!(""), json!([]), json!(600))
        );
        // A field that cannot be read is said.
        let mut bad = save_msg(work.path(), "bad", "1d");
        bad["power"] = json!("solar");
        assert!(saved(c, &bad).expect_err("bad").contains("Power is ac or battery"));
        bad["power"] = json!("");
        bad["windows"] = json!(["someday"]);
        assert!(saved(c, &bad).expect_err("bad").contains("indow is days and hours"));
    }

    #[test]
    fn a_confirmed_dry_first_schedule_can_have_its_dry_first_unticked_and_a_driver_without_2_1_is_told_apart() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        let mut m = save_msg(work.path(), "dry", "1d");
        m["dry_first"] = json!(true);
        saved(c, &m).expect("added");
        let mut all = schedules::load(c).expect("loaded");
        all[0].ext.confirmed = true;
        schedules::save(c, &all).expect("saved");
        // A change that keeps it: the confirmation stays. One that unticks it: no confirmation is left to refuse it.
        let mut keep = save_msg(work.path(), "dry", "1d");
        keep["edit"] = json!(true);
        keep["dry_first"] = json!(true);
        keep["retries"] = json!(1);
        saved(c, &keep).expect("kept");
        assert_eq!(listed(c, None, &Value::Null)["schedules"][0]["confirmed"], json!(true));
        let mut off = save_msg(work.path(), "dry", "1d");
        off["edit"] = json!(true);
        off["dry_first"] = json!(false);
        saved(c, &off).expect("unticked");
        let v = listed(c, None, &Value::Null)["schedules"][0].clone();
        assert_eq!((v["dry_first"].clone(), v["confirmed"].clone()), (json!(false), json!(false)));
        // The list says it knows what 2.1 added: a page of 2.1 over a driver of 2.0 does not see this and offers none.
        assert_eq!(listed(c, None, &Value::Null)["schedule_2_1"], json!(true));
    }

    #[test]
    fn a_schedule_is_changed_in_place_keeping_its_name_its_runs_whether_it_is_off_and_its_model() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let other = tempfile::tempdir().expect("other");
        let c = config.path();
        saved(c, &save_msg(work.path(), "nightly", "1d")).expect("saved");
        saved(c, &save_msg(work.path(), "later", "2h")).expect("saved");
        let mut all = schedules::load(c).expect("load");
        // Set from the command line: a model the IDE's form does not show, and off.
        (all[0].model, all[0].off, all[0].added) = (Some("qwen-large".into()), true, 1000);
        schedules::save(c, &all).expect("save");
        let mut m = save_msg(other.path(), "nightly", "45m");
        (m["mode"], m["prompt"], m["edit"]) = (json!("auto-edit"), json!("Tidy the notes."), json!(true));
        let said = saved(c, &m).expect("changed");
        assert!(said.starts_with("Schedule nightly changed: it runs every 45m, next "), "{said}");
        let all = schedules::load(c).expect("load");
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["nightly", "later"], "changed where it was, and no second one");
        let s = &all[0];
        assert_eq!((s.every, s.mode.as_str(), s.prompt.as_str()), (2700, "auto-edit", "Tidy the notes."));
        assert_eq!(s.folder, std::fs::canonicalize(other.path()).expect("real"));
        assert_eq!((s.model.as_deref(), s.off, s.added), (Some("qwen-large"), true, 1000));
        // Adding over a name taken is refused still, and a change needs its schedule.
        assert!(saved(c, &save_msg(work.path(), "nightly", "2h")).expect_err("taken").contains("already"));
        let mut ghost = save_msg(work.path(), "ghost", "2h");
        ghost["edit"] = json!(true);
        assert_eq!(saved(c, &ghost).expect_err("none"), "There is no schedule ghost");
        assert_eq!(schedules::load(c).expect("load").len(), 2);
    }

    #[test]
    fn a_runs_output_is_read_on_from_where_it_was_left_and_only_through_its_record() {
        use std::io::Write as _;
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        saved(c, &save_msg(work.path(), "once", "2h")).expect("saved");
        run_one(c, Path::new("/no/such/code-arena"), "once", || {}).expect_err("did not start");
        let r = schedules::runs(c, "once").pop().expect("a run");
        let real = std::fs::canonicalize(work.path()).expect("real");
        assert_eq!((r.mode.as_deref(), r.folder.as_ref()), (Some("plan"), Some(&real)), "the scope it ran with");
        let size = std::fs::metadata(&r.log).expect("log").len();
        let v = log_of(c, "once", &r.id, None);
        assert!(v["text"].as_str().is_some_and(|t| t.contains("did not start")), "{v}");
        assert_eq!((v["at"].as_u64(), v["cut"].clone(), v["ended"].clone()), (Some(size), json!(false), json!(true)));
        let append =
            |b: &[u8]| std::fs::OpenOptions::new().append(true).open(&r.log).expect("log").write_all(b).expect("write");
        // While its run goes on, a character cut at the end is left for the next read.
        assert_eq!(text_of(b"m\xc3\xa1s\n\xc3", false, false), ("m\u{e1}s\n".to_string(), 5));
        assert_eq!(text_of(b"\xa9ok", true, false), ("ok".to_string(), 3), "begun at a whole character");
        // Its run ended (as this one has): nothing more comes, so all of it is said, and it reads ended.
        append(b"m\xc3\xa1s\n\xc3");
        let v = log_of(c, "once", &r.id, Some(size));
        assert_eq!((v["text"].as_str(), v["at"].as_u64()), (Some("m\u{e1}s\n\u{fffd}"), Some(size + 6)), "{v}");
        assert_eq!(v["after"].as_u64(), Some(size), "where it was asked from, said back");
        assert_eq!(v["ended"], json!(true), "all of it was read");
        // A long output: its last part, from a whole character.
        append("a\u{e9}".repeat(MOST_LOG as usize).as_bytes());
        let v = log_of(c, "once", &r.id, Some(0));
        let text = v["text"].as_str().expect("text");
        assert!(text.len() as u64 <= MOST_LOG && text.ends_with("a\u{e9}"), "{}", text.len());
        assert!(!text.contains('\u{fffd}'), "begun at a whole character");
        assert_eq!(v["cut"], json!(true));
        // Only a run's record says where its output is.
        for (name, run) in
            [("once", "../../schedules"), ("nope", r.id.as_str()), ("once", ""), ("../schedules/once", r.id.as_str())]
        {
            assert!(log_of(c, name, run, None)["error"].is_string(), "{name} {run}");
        }
        let gone = log_of(c, "once", "20000101-000000.000", Some(42));
        assert!(
            gone["error"].is_string() && gone["after"] == json!(42),
            "an error says where it was asked from: {gone}"
        );
    }

    #[test]
    fn an_arena_run_is_called_by_its_agents_name_among_the_jobs() {
        assert_eq!(agent_title(&json!({"id": "a1", "name": " Reviewer "})), "Reviewer");
        assert_eq!(agent_title(&json!({"id": "a1", "name": " "})), "a1", "no name said: its id");
        assert_eq!(agent_title(&json!({"id": "a1"})), "a1");
    }

    #[test]
    fn only_those_due_and_on_run_when_the_driver_looks() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        for name in ["due", "off", "later"] {
            saved(c, &save_msg(work.path(), name, "2h")).expect("saved");
        }
        let mut all = schedules::load(c).expect("load");
        for s in &mut all {
            s.added -= if s.name == "later" { 60 } else { 3 * 3600 };
            s.off = s.name == "off";
        }
        schedules::save(c, &all).expect("save");
        assert_eq!(run_due(c, Path::new("/no/such/code-arena")), (1, Vec::new()));
        let after = schedules::load(c).expect("load");
        let status = |n: &str| after.iter().find(|s| s.name == n).and_then(|s| s.status(schedules::now()));
        assert_eq!(status("due").as_deref(), Some("failed (did not start)"));
        assert_eq!((status("off"), status("later")), (None, None));
        assert_eq!(run_due(c, Path::new("/no/such/code-arena")).0, 0, "it ran just now: not due again");
    }

    #[test]
    fn a_due_schedule_that_cannot_be_run_says_why() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        saved(c, &save_msg(work.path(), "nightly", "2h")).expect("saved");
        let mut all = schedules::load(c).expect("load");
        all[0].added -= 3 * 3600;
        schedules::save(c, &all).expect("save");
        // A file where its runs' folder goes: its run cannot be recorded.
        let runs = schedules::runs_folder(c, "nightly");
        std::fs::create_dir_all(runs.parent().expect("schedules")).expect("schedules");
        std::fs::write(&runs, "").expect("in the way");
        let (ran, failed) = run_due(c, Path::new("/no/such/code-arena"));
        assert_eq!((ran, failed.len()), (0, 1), "{failed:?}");
        assert!(failed[0].starts_with("nightly could not run: "), "{failed:?}");
    }

    #[test]
    fn a_list_that_cannot_be_read_is_said_and_no_change_is_saved_over_it() {
        let (config, work) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("work"));
        let c = config.path();
        std::fs::write(schedules::file(c), "[{").expect("write");
        let v = listed(c, None, &Value::Null);
        assert_eq!(v["schedules"], json!([]));
        assert!(v["error"].as_str().is_some_and(|e| e.contains("schedules.json cannot be read")), "{v}");
        for said in [
            saved(c, &save_msg(work.path(), "nightly", "1d")),
            set_on(c, "nightly", false),
            removed(c, "nightly"),
            run_one(c, Path::new("/no/such/code-arena"), "nightly", || panic!("not run")),
        ] {
            assert!(said.expect_err("refused").contains("schedules.json cannot be read"));
        }
        assert_eq!(std::fs::read_to_string(schedules::file(c)).expect("kept"), "[{");
        assert_eq!(run_due(c, Path::new("/no/such/code-arena")), (0, Vec::new()));
    }

    #[tokio::test]
    async fn an_agent_is_run_with_what_it_is_given_and_its_steps_followed() {
        let s = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/agents/a1/run"))
            .and(body_json(json!({"text": "look at !12", "fields": null})))
            .respond_with(ResponseTemplate::new(202).set_body_json(json!({"id": "r1"})))
            .mount(&s)
            .await;
        Mock::given(path("/api/code-arena/agents/runs/r1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "r1", "workflow": "Reviewer", "status": "done",
                "steps": [{"kind": "llm", "name": "Read", "status": "done", "output": "Looks right."}]
            })))
            .mount(&s)
            .await;
        let a = ArenaClient::new(&s.uri(), Some(Secret::new("sk-fake")), None).expect("client");
        let v = started(&a, "a1", " look at !12 ").await;
        assert_eq!(v, json!({"type": "arena_agent_run", "id": "a1", "run": "r1"}));
        let r = run_of(&a.agent_run("r1").await.expect("run"), a.base());
        assert_eq!((r["ended"].clone(), r["answer"].clone()), (json!(true), json!("Looks right.")));
        assert_eq!(r["steps"][0]["name"], json!("Read"));
        assert!(r["told"].as_str().is_some_and(|t| t.starts_with("Reviewer is done")));
        // Arena says no agent for it: its link is Agent Studio's page.
        assert_eq!(r["link"], json!(format!("{}/studio", s.uri())));
        let none = agents_listed(&ca_core::Paths::under(Path::new("/tmp/no-home")), None).await;
        assert_eq!(none["error"], json!(NO_ARENA));
    }

    #[test]
    fn a_run_is_followed_past_ten_minutes_and_while_it_waits_less_often() {
        assert_eq!(follow_in(Duration::from_secs(5), false), FOLLOW_EVERY);
        assert_eq!(follow_in(Duration::from_secs(5), true), FOLLOW_SLOW, "it waits on its owner in Arena");
        assert_eq!(follow_in(Duration::from_secs(11 * 60), false), FOLLOW_SLOW);
        assert_eq!(follow_in(Duration::from_secs(48 * 3600), false), FOLLOW_SLOW, "still asked, however long");
        let net = ca_arena::ArenaError::Status { status: 503, code: None, message: "busy".into() };
        let gone = ca_arena::ArenaError::Status { status: 404, code: None, message: "no such run".into() };
        assert!(!lasting(&net) && lasting(&gone));
        for status in [408, 429] {
            assert!(
                !lasting(&ca_arena::ArenaError::Status { status, code: None, message: "later".into() }),
                "{status}"
            );
        }
        let page = ca_arena::ArenaError::Parse { path: "/runs/r1".into(), message: "not JSON".into() };
        assert!(!lasting(&page), "a proxy's page while Arena restarts");
    }
}
