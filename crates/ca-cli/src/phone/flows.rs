//! The schedules and the person's Arena agents on a phone: their list with the last runs (`phone_flows`), one run now
//! (`phone_flow_run`) or stopped (`phone_flow_stop`), a run's output (`phone_log`), and the question of a schedule's run
//! that ended waiting, which has no driver: its string is made here and its answer taken here.
//!
//! A schedule's run that is begun here runs in this process, as the window's do: while one goes on the process is at
//! work ([`at_work`]) and makes no room for a newer program. When the process ends all the same, its runs are stopped
//! and recorded ([`over`]).
//!
//! All of it waits for files or for Arena: none is called on the desk's own thread.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ca_arena::{ArenaClient, ArenaError, Feature};
use ca_core::Paths;
use ca_phone::wire::limits::{BODY, PAGE};
use ca_phone::wire::names::ID;
use ca_phone::wire::{code, shape};
use ca_settings::{Connection, Env};
use serde_json::{Value, json};

use super::list::{self, stood};
use super::passes::Refused;
use crate::ide_phone::question as asks;
use crate::overview;
use crate::schedules::{self, Outcome, Run, Schedule, When};

const SCHEDULE: &str = "schedule:";
const ARENA: &str = "arena:";
/// The last runs said of each schedule, and the longest piece of an output.
const RUNS: usize = 20;
const LOG: u64 = 64 * 1024;
/// How long Arena has to name its agents: the schedules wait for it no longer.
const ARENA_WITHIN: Duration = Duration::from_secs(8);
/// How often an agent's run is asked for, and how often in a row Arena may be out of reach.
const ASKS_EVERY: Duration = Duration::from_secs(5);
const UNREACHED: u32 = 100;

const NOT_KEPT: &str = "That run is not kept any more.";
const NO_SUCH: &str = "There is no such schedule any more.";
const CLOSING: &str = "Phones are being switched off on the computer: nothing begins now.";
const NO_PATH: &str = "This program's own path is not known.";

/// The runs begun here that go on.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

pub fn at_work() -> bool {
    RUNNING.load(Ordering::SeqCst) > 0
}

/// The process ends: what it began is stopped, and its end recorded.
pub fn over() {
    if at_work() {
        schedules::stop_runs(Duration::from_secs(3));
    }
}

/// A run counted from before it begins.
struct Goes;

impl Goes {
    fn new() -> Goes {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Goes
    }
}

impl Drop for Goes {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A sentence: begun with a capital, ended with a stop.
fn words(text: &str) -> String {
    let mut c = text.trim().chars();
    let mut text: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    if !text.ends_with(['.', '!', '?', ')']) {
        text.push('.');
    }
    text
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The person's Arena, as this computer reaches it; none when it is signed in to none.
fn arena(paths: &Paths) -> Option<ArenaClient> {
    let c = Connection::load(&paths.credentials_file(), &Env::from_process()).ok()?;
    let url = c.url.as_ref().filter(|_| c.signed_in())?;
    ArenaClient::new(url, c.api_key.clone(), c.ca.as_deref()).ok()
}

// The list.

/// `phone_flows`.
pub async fn listed(paths: Paths) -> Value {
    let here = paths.clone();
    let own = tokio::task::spawn_blocking(move || schedules_of(&here, now()));
    let agents = async {
        let Some(arena) = arena(&paths) else { return Ok(Vec::new()) };
        tokio::time::timeout(ARENA_WITHIN, agents_of(&paths, &arena))
            .await
            .unwrap_or_else(|_| Err("Arena did not answer in time: its agents are not shown.".into()))
    };
    let (own, agents) = tokio::join!(own, agents);
    let mut errors = Vec::new();
    let mut flows = own.ok().unwrap_or_else(|| Err("The schedules could not be read.".into())).unwrap_or_else(|e| {
        errors.push(e);
        Vec::new()
    });
    match agents {
        Ok(a) => flows.extend(a),
        Err(e) => errors.push(e),
    }
    let error = (!errors.is_empty()).then(|| errors.join(" "));
    json!({"type": "phone_flows", "flows": flows, "error": error})
}

fn schedules_of(paths: &Paths, now: i64) -> Result<Vec<Value>, String> {
    let all = schedules::load(&paths.config).map_err(|e| words(&format!("The schedules could not be read: {e:#}")))?;
    let mut room = PAGE;
    let mut out = Vec::new();
    for s in all {
        let kept = schedules::runs(&paths.config, &s.name);
        let mut runs: Vec<Value> = kept.iter().rev().filter_map(|r| run_of(&s, r, now)).take(RUNS).collect();
        // Many schedules: the oldest runs of the later ones are left out before the line is too long.
        while !runs.is_empty() && json!(runs).to_string().len() > room {
            runs.pop();
        }
        room -= json!(runs).to_string().len().min(room);
        let next = s.next();
        out.push(json!({
            "id": format!("{SCHEDULE}{}", s.name), "kind": "schedule", "name": s.name,
            "folder": overview::shown(&s.folder.display().to_string()), "when": s.timing(),
            "next": (!s.off && next != i64::MAX).then_some(next * 1000), "on": !s.off,
            "running": kept.last().is_some_and(|r| r.live(now)), "runs": runs,
        }));
    }
    Ok(out)
}

fn run_of(s: &Schedule, r: &Run, now: i64) -> Option<Value> {
    Some(json!({
        "run": r.id, "state": stood(r, now)?, "started": r.started * 1000, "ended": r.ended.map(|t| t * 1000),
        "session": r.session, "ask": question_of(&s.name, r),
    }))
}

async fn agents_of(paths: &Paths, arena: &ArenaClient) -> Result<Vec<Value>, String> {
    // It stands over schedules that are all well: what is missing is said first.
    let no = |e: &str| format!("Arena's agents are not shown. {}", words(e));
    crate::automation::usable(paths, arena, Feature::AutomationAgents).await.map_err(|e| no(&e))?;
    let all = arena.agents().await.map_err(|e| no(&e.to_string()))?;
    let runs = list::arena_runs(&paths.jobs_dir());
    let of = |name: &str| runs.iter().any(|t| t == name || t.strip_prefix(name).is_some_and(|r| r.starts_with(": ")));
    let one = |a: &ca_arena::automation::Agent| {
        json!({"id": format!("{ARENA}{}", a.id), "kind": "arena", "name": a.name, "when": a.trigger, "on": a.enabled,
            "running": of(&a.name)})
    };
    Ok(all.iter().map(one).collect())
}

// One run now, or stopped.

/// `phone_flow_run`: `said` hears that it runs, or why not, once.
pub fn run(paths: Paths, m: &Value, said: impl FnOnce(Value) + Send + 'static) {
    let id = m["id"].as_str().unwrap_or("").to_string();
    let text = m["text"].as_str().unwrap_or("").trim().to_string();
    let answer = {
        let id = id.clone();
        move |r: Result<String, String>| match r {
            Ok(run) => json!({"type": "phone_flow_run", "id": id, "run": run}),
            Err(e) => json!({"type": "phone_flow_run", "id": id, "error": words(&e)}),
        }
    };
    if let Some(agent) = id.strip_prefix(ARENA).map(str::to_string) {
        tokio::spawn(async move {
            let Some(arena) = arena(&paths) else {
                return said(answer(Err("This computer is signed in to no Arena.".into())));
            };
            match arena.run_agent(&agent, (!text.is_empty()).then_some(&text), &[]).await {
                Ok(run) => {
                    said(answer(Ok(run.clone())));
                    seen_through(paths, arena, agent, run, text).await;
                }
                Err(e) => said(answer(Err(format!("Arena did not start it: {e}")))),
            }
        });
        return;
    }
    let Some(name) = id.strip_prefix(SCHEDULE).map(str::to_string) else { return said(answer(Err(NO_SUCH.into()))) };
    if !text.is_empty() {
        return said(answer(Err("A schedule runs with its own words alone.".into())));
    }
    started(&paths, name, When::Now, move |r| said(answer(r)));
}

/// A run of a schedule's begun in this process, on a thread that waits for its end. `said` hears its id once it runs, or
/// why it does not.
fn started(paths: &Paths, name: String, when: When, said: impl FnOnce(Result<String, String>) + Send + 'static) {
    let config = paths.config.clone();
    let goes = Goes::new();
    // Should the thread not start, its phone hears nothing and asks again: the count is given back all the same.
    let begun = std::thread::Builder::new().name("phone-run".into()).spawn(move || {
        let _goes = goes;
        let mut said = Some(said);
        let end: Result<(), String> = match (schedules::asked(), crate::own::path()) {
            (Some(_), _) => Err(CLOSING.into()),
            (_, None) => Err(NO_PATH.into()),
            (None, Some(exe)) => {
                let began = || {
                    if let Some(said) = said.take() {
                        said(Ok(schedules::last(&config, &name).map(|r| r.id).unwrap_or_default()));
                    }
                };
                match schedules::run(&config, &exe, &name, when, began) {
                    Ok(Some(r)) => Err(format!("{name} could not begin: {}", r.words(now()))),
                    Ok(None) => Err(format!("{name} is running now")),
                    Err(e) => Err(format!("{e:#}")),
                }
            }
        };
        if let (Some(said), Err(why)) = (said, end) {
            said(Err(why));
        }
    });
    if let Err(e) = begun {
        crate::log::line(&format!("a schedule's run could not be begun for a phone: {e}"));
    }
}

/// An agent's run, kept among the jobs and followed to its end there. Arena runs it: this process may end meanwhile, and
/// a window follows it on.
async fn seen_through(paths: Paths, arena: ArenaClient, agent: String, run: String, text: String) {
    let dir = paths.jobs_dir();
    let name = arena.agents().await.ok().and_then(|all| all.into_iter().find(|a| a.id == agent)).map(|a| a.name);
    crate::ide_jobs::arena_started(&dir, "", &name.unwrap_or(agent), &run, &text);
    let mut unreached = 0;
    loop {
        match arena.agent_run(&run).await {
            Ok(r) => {
                unreached = 0;
                crate::ide_jobs::arena_seen(&dir, &r.id, &r.status, &crate::automation::told(&r));
                if r.ended() {
                    return;
                }
            }
            Err(
                ArenaError::Net(_) | ArenaError::Parse { .. } | ArenaError::Status { status: 408 | 429 | 500.., .. },
            ) => {
                unreached += 1;
            }
            // Asking again does not help: the run is gone, or not the person's to read.
            Err(_) => unreached = UNREACHED,
        }
        if unreached >= UNREACHED {
            crate::ide_jobs::arena_let_go(&dir, &run, "Arena does not say how it goes: it may go on there.");
            return;
        }
        tokio::time::sleep(ASKS_EVERY).await;
    }
}

/// `phone_flow_stop`. It waits until the run's end is recorded.
pub fn stop(paths: &Paths, m: &Value) -> Value {
    let id = m["id"].as_str().unwrap_or("");
    let said = match id.strip_prefix(SCHEDULE) {
        None if id.starts_with(ARENA) => Err("Arena has no way to stop a run from here.".into()),
        None => Err(NO_SUCH.into()),
        Some(name) => crate::ide_automation::stop_one(&paths.config, name, m["run"].as_str()),
    };
    match said {
        Ok(said) => json!({"type": "phone_flow_stop", "id": id, "said": words(&said)}),
        Err(e) => json!({"type": "phone_flow_stop", "id": id, "error": words(&e)}),
    }
}

/// `phone_log`: a run's output from byte `after` on, found by the run's own record, never by a path made of what was
/// asked. It ends where a letter does, unless the run is over.
pub fn log(paths: &Paths, m: &Value) -> Value {
    use std::io::{Read as _, Seek as _};
    let (id, run) = (m["id"].as_str().unwrap_or(""), m["run"].as_str().unwrap_or(""));
    let no = |e: &str| json!({"type": "phone_log", "id": id, "run": run, "error": e});
    let Some((_, r)) = id.strip_prefix(SCHEDULE).and_then(|name| kept(paths, name, run)) else { return no(NOT_KEPT) };
    let ended = !r.live(now());
    let said = |text: &str, at: u64, cut: bool| json!({"type": "phone_log", "id": id, "run": run, "text": text, "at": at, "cut": cut, "ended": ended});
    // Not written yet, or gone.
    let Ok(mut f) = std::fs::File::open(&r.log) else { return said("", 0, false) };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    // Shorter than what was read of it: it was written again.
    let from = m["after"].as_u64().filter(|a| *a <= size).unwrap_or(0);
    let start = from.max(size.saturating_sub(LOG));
    let mut bytes = Vec::new();
    if f.seek(std::io::SeekFrom::Start(start)).is_err() || f.take(size - start).read_to_end(&mut bytes).is_err() {
        return no("Its output could not be read.");
    }
    let (text, read) = piece(&bytes, start > from, ended);
    said(&text, start + read as u64, start > from)
}

/// The text of a piece of an output and where it ends there: from the first whole letter where its start was cut, to
/// the last whole one where more is to come.
fn piece(bytes: &[u8], cut: bool, ended: bool) -> (String, usize) {
    let from = if cut { bytes.iter().take_while(|b| (**b & 0xc0) == 0x80).count() } else { 0 };
    let end = match std::str::from_utf8(&bytes[from..]) {
        Err(e) if !ended && e.error_len().is_none() => from + e.valid_up_to(),
        _ => bytes.len(),
    };
    (String::from_utf8_lossy(&bytes[from..end]).into_owned(), end)
}

/// A schedule's run that is kept.
fn kept(paths: &Paths, name: &str, run: &str) -> Option<(Schedule, Run)> {
    // Only a schedule's own name names its runs' folder.
    let s = schedules::load(&paths.config).ok()?.into_iter().find(|s| s.name == name)?;
    let r = schedules::runs(&paths.config, name).into_iter().find(|r| r.id == run)?;
    Some((s, r))
}

// A run's question.

/// The question of a run that waits for a yes, by the name a phone knows it under; none for one that cannot be answered
/// from there.
pub fn question_of(name: &str, r: &Run) -> Option<String> {
    let id = format!("run:{name}:{}:1", r.id);
    (r.outcome == Outcome::Waiting && r.session.is_some() && !r.calls.is_empty() && id.len() <= ID).then_some(id)
}

/// The schedule and the run a question names.
fn names(id: &str) -> Option<(&str, &str)> {
    // A schedule's name may hold `:` itself; a run's does not.
    let (rest, number) = id.strip_prefix("run:")?.rsplit_once(':')?;
    rest.rsplit_once(':').filter(|_| number == "1")
}

pub fn is_question(id: &str) -> bool {
    id.starts_with("run:")
}

/// The session whose schedule's run waits for an answer: another turn in it would come between the two.
pub fn waits_in(paths: &Paths, session: &str) -> bool {
    schedules::load(&paths.config).unwrap_or_default().iter().any(|s| {
        let last = schedules::last(&paths.config, &s.name);
        last.is_some_and(|r| r.outcome == Outcome::Waiting && r.session.as_deref() == Some(session))
    })
}

fn gone() -> Refused {
    Refused { why: "gone", text: "That run does not wait for an answer any more.".into() }
}

/// The run that question `id` of `session` is about, while it waits.
fn waiting(paths: &Paths, session: &str, id: &str) -> Result<(Schedule, Run), Refused> {
    let (name, run) = names(id).ok_or_else(gone)?;
    let (s, r) = kept(paths, name, run).ok_or_else(gone)?;
    let its = r.session.as_deref() == Some(session) && question_of(name, &r).as_deref() == Some(id);
    if its { Ok((s, r)) } else { Err(gone()) }
}

/// The question as a phone is asked it: `phone_ask`.
pub fn question(paths: &Paths, session: &str, id: &str) -> Result<Value, Refused> {
    let (s, r) = waiting(paths, session, id)?;
    let call = r.calls.first().map(String::as_str).unwrap_or_default();
    let (tool, subject) = call.split_once(' ').unwrap_or((call, ""));
    let store = overview::store(&paths.data).ok();
    let title = store.as_ref().and_then(|t| t.summary(session).ok()).map(|s| s.title);
    let given = store.as_ref().and_then(|t| given(t, session, tool, subject));
    // What is allowed is the tool with its subject, once. The rest of the call is the run's to say anew.
    let words = if given.as_ref().is_some_and(|g| g.as_object().is_some_and(|o| o.len() > 1)) {
        format!(
            "{} waits for this. It is allowed once, for what is named here. The run goes on and calls it anew: the rest \
             may be other than what it said the last time.",
            s.name
        )
    } else {
        format!("{} waits for this. It is allowed once, and the run goes on.", s.name)
    };
    let folder = r.folder.as_ref().unwrap_or(&s.folder).display().to_string();
    let mut body = json!({
        "v": 1, "id": id, "session": session,
        "computer": shape::cut(&crate::account::machine_name(), code::NAME), "folder": folder,
        "from": "run", "task": s.name, "tool": tool, "subject": subject, "title": words,
        "arguments": given.unwrap_or_else(|| json!({})), "background": true,
        "asked": r.ended.unwrap_or(r.started) * 1000,
    });
    if let Some(title) = title {
        body["chat"] = json!(title);
    }
    let here = asks::computer_only(tool);
    if here {
        body["computer_only"] = json!(true);
    }
    let cut = body.to_string().len() > BODY;
    if cut {
        body["cut"] = json!(true);
        body["arguments"] = json!({});
        // JSON writes a letter with six at most.
        body["subject"] = json!(shape::cut(subject, BODY / 8));
    }
    Ok(json!({"type": "phone_ask", "session": session, "id": id, "body": body.to_string(),
        "cut": (cut || here).then_some(true)}))
}

/// The arguments of the call that waits, as the run's session keeps them.
fn given(store: &ca_session::Store, session: &str, tool: &str, subject: &str) -> Option<Value> {
    let page = store.page(session, 1, None).ok()?;
    let calls = page.messages.iter().rev().flat_map(|m| m.message.tool_calls.iter().rev());
    calls
        .filter(|c| c.name == tool)
        .filter_map(|c| serde_json::from_str::<Value>(&c.arguments).ok())
        .find(|a| a.as_object().is_some_and(|o| o.values().any(|v| v.as_str().is_some_and(|v| v == subject))))
}

/// The answer to a run's question, found good: a yes takes the run up again in this process, a no ends it. `said` hears
/// once what became of it. It is refused while the process ends, and while the run's session is open somewhere: two would
/// write it.
pub fn answer(
    paths: Paths,
    session: String,
    id: String,
    yes: bool,
    said: impl FnOnce(Result<(), Refused>) + Send + 'static,
) {
    let run = move || {
        let failed = |text: &str| Refused { why: "failed", text: words(text) };
        if schedules::asked().is_some() {
            return said(Err(failed(CLOSING)));
        }
        let (s, r) = match waiting(&paths, &session, &id) {
            Ok(it) => it,
            Err(e) => return said(Err(e)),
        };
        let tool = r.calls.first().map_or("", |c| c.split(' ').next().unwrap_or_default());
        if yes && asks::computer_only(tool) {
            return said(Err(asks::at_the_computer()));
        }
        if list::live(&paths, &session) {
            let text = "That run's session is open on the computer: close it there, or answer it there.";
            return said(Err(failed(text)));
        }
        // What was found to have changed meanwhile is gone; the rest may be answered again.
        let (at, name) = (paths.clone(), s.name.clone());
        let why = move |e: String| match waiting(&at, &session, &id) {
            Ok(_) => failed(&e),
            Err(gone) => gone,
        };
        if yes {
            started(&paths, name, When::Again(r.id), move |r| said(r.map(drop).map_err(why)));
        } else {
            said(schedules::deny(&paths.config, &name, &r.id).map(drop).map_err(|e| why(format!("{e:#}"))));
        }
    };
    if let Err(e) = std::thread::Builder::new().name("phone-answer".into()).spawn(run) {
        crate::log::line(&format!("a phone's answer to a schedule's run was not taken: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_of_an_output_begins_and_ends_with_a_whole_letter() {
        let all = "añb".as_bytes();
        assert_eq!(piece(all, false, false), ("añb".into(), 4));
        assert_eq!(piece(&all[..2], false, false), ("a".into(), 1), "the rest of it is to come");
        assert_eq!(piece(&all[2..], true, false), ("b".into(), 2));
        // Of a run that is over nothing more comes, and bytes that are no text hold up nothing.
        assert_eq!(piece(&all[..2], false, true), ("a\u{fffd}".into(), 2));
        assert_eq!(piece(b"a\xffb", false, false), ("a\u{fffd}b".into(), 3));
        assert_eq!(piece(b"", false, false), (String::new(), 0));
    }

    #[test]
    fn a_question_names_its_schedule_and_its_run_and_nothing_else_is_one() {
        assert_eq!(names("run:notes:20261226-044028.047:1"), Some(("notes", "20261226-044028.047")));
        assert_eq!(names("run:at 9:00:r1:1"), Some(("at 9:00", "r1")));
        for id in ["run:notes:r1:2", "run:notes:r1", "p7", "run:", "run:1"] {
            assert_eq!(names(id), None, "{id}");
        }
    }

    #[test]
    fn a_sentence_is_one() {
        assert_eq!(words("notes is running now"), "Notes is running now.");
        assert_eq!(words("Is it?"), "Is it?");
        assert_eq!(words(""), ".");
    }
}
