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
//!   run's: "running", "ok", "failed (exit code N)", "failed (did not start)", "interrupted", "stopped" or "waiting
//!   for a decision", and `last_question` what a run that waits is waiting to be told (the calls it could not ask
//!   about). When
//!   `schedules.json` cannot be read, `schedules` is empty and `error` says why (a `notice` says it too), and no
//!   change is saved over it.
//! - `schedule_save{name, every, at?, mode, folder, prompt, model?}` [T]: `every` is "30m", "2h", "1d" or seconds.
//!   A `notice{text, of, key, error?}` (what was added, or why not), then `automation`.
//! - `schedule_run{name}` [T]: `automation` at once (it is running), then, when its run ends, a `notice` (how it
//!   ended and where its output is) and `automation` again.
//! - `schedule_stop{name}` [T]: its run stopped, whichever process runs it (`schedules::stop`): once its end is
//!   recorded (or it was asked and runs still), a `notice` saying so, or why it could not be, and `automation`.
//! - `schedule_on{name, on}`, `schedule_remove{name}` [T]: a `notice` when it cannot be, and `automation`.
//! - `arena_agents{key?}` [T]: `arena_agents{key, agents: [{id, name, description, enabled, mine, owner, trigger}],
//!   error?}`; `error` says why there are none to show (not signed in, an Arena without them).
//! - `arena_agent_run{id, text}` [T]: `arena_agent_run{key, id, run}` (the run's id), or with `error`.
//! - `arena_agent_run_get{run}` [T]: `arena_agent_run_get{key, run, workflow, status, ended, waiting, error, answer,
//!   told, steps: [{name, kind, status, output, error}]}`, or `{run, error}` when it cannot be read.
//! - `arena_tasks{key?}` [T]: `arena_tasks{key, tasks: [{id, name, prompt, cron, time_zone, when, enabled, running,
//!   next_words, last_status, last_words, last_link}], error?}`.
//! - `arena_task_run{id, name?}` [T]: a `notice` (started, running already, or why not), then `arena_tasks`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ca_arena::automation::{Agent, AgentRun, Started, Task};
use ca_arena::{ArenaClient, Feature};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::schedules::{self, New, Schedule};

/// How often the due schedules are looked for while the driver runs.
const TICK: Duration = Duration::from_secs(60);

/// Said when no Arena is signed in to.
/// How long the IDE, as it ends, waits for the runs it started to have stopped and been recorded.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// Why no run begins once the IDE ends.
const CLOSING: &str = "Code Arena is closing: no schedule runs now.";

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
        ("arena_agents", Rule::Turn),
        ("arena_agent_run", Rule::Turn),
        ("arena_agent_run_get", Rule::Turn),
        ("arena_tasks", Rule::Turn),
        ("arena_task_run", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        // The IDE ends: the runs it started stop with it, those of the system's timer go on (`stop_runs`).
        crate::ide_trust::on_stop(&sh.kept, "ide_automation", |_, why| {
            if why == crate::ide_trust::Why::Quit {
                schedules::stop_runs(STOP_WAIT);
            }
        });
        if cfg!(test) || sh.kept.of::<Ticking>().0.swap(true, Ordering::SeqCst) {
            return;
        }
        let (config, out) = (sh.paths.config.clone(), sh.out.clone());
        let Ok(exe) = std::env::current_exe() else { return };
        tokio::spawn(async move {
            // Runs left marked running by a process that ended are recorded interrupted.
            let c = config.clone();
            let _ = tokio::task::spawn_blocking(move || schedules::sweep(&c)).await;
            loop {
                tokio::time::sleep(TICK).await;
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
        match kind(m) {
            "automation" => {
                let v = listed(&config, Some(&sh.folder), &key);
                if let Some(e) = v["error"].as_str() {
                    send(&sh.out, notice("schedule_list", &Value::Null, Err(e.to_string())));
                }
                send(&sh.out, v);
            }
            "schedule_save" => {
                let said = saved(&config, m);
                send(&sh.out, notice("schedule_save", &key, said));
                send(&sh.out, listed(&config, Some(&sh.folder), &Value::Null));
            }
            "schedule_on" | "schedule_remove" => {
                let said = if kind(m) == "schedule_on" {
                    set_on(&config, &name, m["on"].as_bool().unwrap_or(true))
                } else {
                    removed(&config, &name)
                };
                if said.is_err() {
                    send(&sh.out, notice(kind(m), &key, said));
                }
                send(&sh.out, listed(&config, Some(&sh.folder), &Value::Null));
            }
            "schedule_run" => {
                let (out, folder) = (sh.out.clone(), sh.folder.clone());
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
            "schedule_stop" => {
                let (out, folder) = (sh.out.clone(), sh.folder.clone());
                tokio::task::spawn_blocking(move || {
                    send(&out, notice("schedule_stop", &key, stop_one(&config, &name, None)));
                    send(&out, listed(&config, Some(&folder), &Value::Null));
                });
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
                tokio::spawn(async move {
                    let v = match arena {
                        None => json!({"type": "arena_agent_run", "id": id, "error": NO_ARENA}),
                        Some(a) => started(&a, &id, &text).await,
                    };
                    if let Some(run) = v["run"].as_str() {
                        crate::ide_jobs::arena_started(&sh.paths.jobs_dir(), &sh.session, &id, run, &text);
                    }
                    send(&sh.out, keyed(v, &key));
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
                                let told = crate::automation::told(&r);
                                crate::ide_jobs::arena_seen(&sh.paths.jobs_dir(), &r.id, &r.status, &told);
                                run_of(&r)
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
    let timing = match &s.at {
        Some(at) if s.every >= 86_400 => format!("every {every} at {at}"),
        _ => format!("every {every}"),
    };
    json!({
        "name": s.name,
        "prompt": s.prompt,
        "folder": s.folder.to_string_lossy(),
        "every": s.every,
        "every_words": every,
        "timing": timing,
        "at": s.at,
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
    })
}

/// The `automation` reply; with `error` when the schedules cannot be read.
fn listed(config: &Path, folder: Option<&str>, key: &Value) -> Value {
    match schedules::load(config) {
        Ok(all) => {
            let all: Vec<Value> = all.iter().map(schedule_of).collect();
            keyed(json!({"type": "automation", "folder": folder, "schedules": all}), key)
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

/// A new schedule kept, from `schedule_save`: what was added, or why not.
fn saved(config: &Path, m: &Value) -> Result<String, String> {
    let every = match &m["every"] {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => schedules::interval(s),
        _ => None,
    }
    .ok_or("How often: every 30m, 2h, 1d.")?;
    let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let mut all = loaded(config)?;
    let s = schedules::checked(
        &all,
        New {
            name: text("name"),
            prompt: text("prompt"),
            folder: PathBuf::from(text("folder")),
            every,
            at: m["at"].as_str().map(str::to_string),
            mode: text("mode"),
            model: m["model"].as_str().map(str::to_string),
        },
    )
    .map_err(|e| capital(&format!("{e:#}")))?;
    let said = format!(
        "Schedule {} added: it runs {}, next {}",
        s.name,
        schedule_of(&s)["timing"].as_str().unwrap_or(""),
        words(s.next())
    );
    all.push(s);
    schedules::save(config, &all).map_err(|e| e.to_string())?;
    Ok(said)
}

/// A schedule turned on or off.
fn set_on(config: &Path, name: &str, on: bool) -> Result<String, String> {
    let mut all = loaded(config)?;
    let s = all.iter_mut().find(|s| s.name == name).ok_or_else(|| format!("There is no schedule {name}"))?;
    s.off = !on;
    schedules::save(config, &all).map_err(|e| e.to_string())?;
    Ok(format!("{name} is {}", if on { "on" } else { "off" }))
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
    for s in all.into_iter().filter(|s| s.due(t)) {
        // The IDE ends: none begins.
        if schedules::asked().is_some() {
            break;
        }
        match schedules::run(config, exe, &s.name, schedules::When::Due, || {}) {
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

/// A run as it stands: the `arena_agent_run_get` reply.
fn run_of(r: &AgentRun) -> Value {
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
        "steps": steps,
    })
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
    use super::*;
    use ca_core::Secret;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn save_msg(folder: &Path, name: &str, every: &str) -> Value {
        json!({"type": "schedule_save", "name": name, "every": every, "at": "09:00", "mode": "plan",
               "folder": folder.to_string_lossy(), "prompt": "Run the tests."})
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
        let r = run_of(&a.agent_run("r1").await.expect("run"));
        assert_eq!((r["ended"].clone(), r["answer"].clone()), (json!(true), json!("Looks right.")));
        assert_eq!(r["steps"][0]["name"], json!("Read"));
        assert!(r["told"].as_str().is_some_and(|t| t.starts_with("Reviewer is done")));
        let none = agents_listed(&ca_core::Paths::under(Path::new("/tmp/no-home")), None).await;
        assert_eq!(none["error"], json!(NO_ARENA));
    }
}
