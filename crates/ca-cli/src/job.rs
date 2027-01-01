//! Jobs in the terminal and in a session (see docs/jobs.md and `ca_agent::job`): `code-arena job list | show ID |
//! resume ID | cancel ID | new GOAL`, a session attached to a job (a resumed one, a headless run whose job file has an
//! id, or one the IDE made), and the job's line above the chat's prompt.
//!
//! A session attached to a job follows it: each change of the plan says the plan's file, the steps' state and the
//! skills loaded to the job's file, so that the file is always what `job show` reads.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use ca_agent::job::{self, Job, JobStep, Status, Store};
use serde_json::{Value, json};

use crate::session::Prepared;

/// The job this process works on: set by `job resume` and by a job file's `id`.
struct Want {
    /// Taken up again (`job resume`): it runs now.
    resume: bool,
    id: String,
    /// The goal, for a job the id of which is new (a job file's prompt).
    goal: Option<String>,
}

static WANT: OnceLock<Want> = OnceLock::new();
/// Where the attached session's job is kept, for a run that is ended from outside.
static ATTACHED: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

/// This run works on job `id`; with `goal`, the job is made when it is not there.
pub fn want(id: &str, goal: Option<&str>) {
    let _ = WANT.set(Want { resume: false, id: id.to_string(), goal: goal.map(str::to_string) });
}

/// This run takes job `id` up again.
pub fn want_resume(id: &str) {
    let _ = WANT.set(Want { resume: true, id: id.to_string(), goal: None });
}

/// The folder whose `.code-arena/jobs` are meant: the nearest one above `cwd` that has jobs, else `cwd` itself.
pub fn root_of(cwd: Option<&Path>) -> PathBuf {
    let start = cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    start.ancestors().find(|d| d.join(job::DIR).is_dir()).map_or(start.clone(), Path::to_path_buf)
}

/// A job as the faces show it: its file's keys and its steps, read from the plan's file now.
pub fn view(store: &Store, job: &Job) -> Value {
    let steps = store.steps(job).unwrap_or_default();
    let mut v = serde_json::to_value(job).unwrap_or_else(|_| json!({}));
    v["steps"] = json!(steps);
    v["line"] = json!(job::line(job, &steps));
    v
}

/// What `job` said or decided: an exit code, or a prompt for the session that takes the job up.
pub enum Done {
    Code(i32),
    Resume(String),
}

pub fn command(cwd: Option<&Path>, args: &[String], terminal: bool) -> anyhow::Result<Done> {
    let store = Store::at(&root_of(cwd));
    let json = args.iter().any(|a| a == "--json");
    let words: Vec<&String> = args.iter().filter(|a| *a != "--json").collect();
    let usage = "job: list, show ID, resume ID, cancel ID [WHY…], new GOAL… (--json for list and show)";
    let Some(what) = words.first().map(|s| s.as_str()) else { anyhow::bail!(usage) };
    let id = words.get(1).map(|s| s.as_str());
    let need = || id.ok_or_else(|| anyhow::anyhow!(usage));
    match what {
        "list" | "ls" => {
            let all = store.list();
            if json {
                let v: Vec<Value> = all.iter().map(|j| view(&store, j)).collect();
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else if all.is_empty() {
                println!("No jobs here. `code-arena job new GOAL` makes one; `-p --job-file` with an id records one.");
            } else {
                for j in &all {
                    println!("{}", job::line(j, &store.steps(j).unwrap_or_default()));
                }
            }
            Ok(Done::Code(0))
        }
        "show" => {
            let j = store.get(need()?).map_err(anyhow::Error::msg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&view(&store, &j))?);
            } else {
                println!("{}", show_text(&store, &j));
            }
            Ok(Done::Code(0))
        }
        "cancel" => {
            let why = words.get(2..).map(|w| w.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
            let j = store.cancel(need()?, why.as_deref().filter(|w| !w.is_empty())).map_err(anyhow::Error::msg)?;
            println!("Job {} is cancelled.", j.id);
            Ok(Done::Code(0))
        }
        "new" => {
            let goal =
                words.get(1..).map(|w| w.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
            let j = store.create(&goal, None, Status::Planned).map_err(anyhow::Error::msg)?;
            println!("Job {} made. Take it up with: code-arena job resume {}", j.id, j.id);
            Ok(Done::Code(0))
        }
        "resume" => {
            let j = store.get(need()?).map_err(anyhow::Error::msg)?;
            let steps = store.steps(&j).map_err(anyhow::Error::msg)?;
            if j.status == Status::Done && steps.iter().all(|s| s.status == ca_tools::plan::DONE) {
                anyhow::bail!("job {} is done: every step is. Set a step back to todo to go on.", j.id);
            }
            want_resume(&j.id);
            let _ = terminal;
            Ok(Done::Resume(job::resume_prompt(&j, &steps)))
        }
        _ => anyhow::bail!(usage),
    }
}

/// `job show`, as text.
pub fn show_text(store: &Store, j: &Job) -> String {
    let steps = store.steps(j).unwrap_or_default();
    let done = steps.iter().filter(|s| s.status == ca_tools::plan::DONE).count();
    let mut out = format!("job {}  {}\ngoal: {}\n", j.id, j.status.word(), j.goal);
    if let Some(n) = &j.note {
        out.push_str(&format!("note: {n}\n"));
    }
    out.push_str(&format!(
        "created {}, changed {}\nsession: {}\nplan: {}\nskills: {}\n",
        j.created_at,
        j.updated_at,
        j.session.as_deref().unwrap_or("none yet"),
        j.plan.as_deref().unwrap_or("none yet"),
        if j.skills.is_empty() { "none".to_string() } else { j.skills.join(", ") }
    ));
    if steps.is_empty() {
        out.push_str("steps: none yet\n");
    } else {
        out.push_str(&format!("steps ({done} of {} done):\n", steps.len()));
        for s in &steps {
            out.push_str(&format!("  [{}] {}. {}\n", mark(s), s.number, s.title));
        }
    }
    out.trim_end().to_string()
}

fn mark(s: &JobStep) -> char {
    match s.status.as_str() {
        ca_tools::plan::DONE => 'x',
        ca_tools::plan::DOING => '/',
        ca_tools::plan::BLOCKED => '!',
        _ => ' ',
    }
}

/// The names of the skills the session loaded.
fn skills_of(record: &ca_agent::skill_record::SkillRecord) -> Vec<String> {
    record.list().into_iter().map(|i| i.name).collect()
}

/// Attaches the session to the job this process wants (if any): the plan of the job is carried on, its skills are
/// loaded again, and from now the job follows the session. Says what it did.
pub fn attach_wanted(p: &mut Prepared) -> Option<Result<String, String>> {
    let w = WANT.get()?;
    Some(attach(p, &w.id, w.goal.as_deref(), w.resume))
}

/// Attaches `p` to job `id` (made from `goal` when it is not there and a goal is given).
pub fn attach(p: &mut Prepared, id: &str, goal: Option<&str>, resume: bool) -> Result<String, String> {
    let root = p.agent.ctx.workspace.root().to_path_buf();
    let store = Store::at(&root);
    let j = match (store.get(id), goal) {
        (Ok(j), _) => j,
        (Err(_), Some(g)) if !store.path(id).exists() => store.create(g, Some(id), Status::Running)?,
        (Err(e), _) => return Err(e),
    };
    let have = p.agent.ctx.plan.get();
    if !have.is_empty() && j.plan.is_some() && have.file != j.plan {
        return Err(format!("This session has a plan of its own: take job {} up in a new session.", j.id));
    }
    let mut said = format!("Job {}: {}", j.id, j.goal.lines().next().unwrap_or(""));
    if p.agent.ctx.plan.get().is_empty()
        && let Some(plan) = store.plan(&j)?
    {
        let (done, total) = (plan.done(), plan.steps.len());
        // The plan's file is the person's as it is: read before anything is written over it (else their version of it
        // is kept beside as `.edited.md`), then the plan is kept as any change of it is.
        let book = &p.agent.ctx.plan;
        book.load(plan);
        if let Some(f) = book.file() {
            let _ = f.ensure(book);
        }
        book.set(book.get());
        said.push_str(&format!(", {done} of {total} steps done"));
    }
    load_skills(p, &j);
    // Another job that this session worked on is let go: it is no longer followed.
    if let Some(old) = p.job.clone().filter(|o| *o != j.id) {
        let _ = store.update(&old, |o| {
            if o.session.as_deref() == Some(p.session.as_str()) {
                o.session = None;
            }
        });
    }
    if resume {
        // The session is there now: the job runs (a job that was blocked or over is taken up).
        store
            .update(&j.id, |j| {
                j.status = Status::Running;
                j.note = None;
            })
            .map_err(|e| e.to_string())?;
    }
    p.job = Some(j.id.clone());
    if let Ok(mut a) = ATTACHED.lock() {
        *a = Some((root.clone(), j.id.clone()));
    }
    let (id, session, record) = (j.id.clone(), p.session.clone(), p.skill_record.clone());
    p.agent.ctx.plan.watch(Arc::new(move |plan| {
        let store = Store::at(&root);
        // Only while the job is this session's: another job taken up since is the one followed.
        if store.get(&id).is_ok_and(|j| j.session.as_deref().is_none_or(|s| s == session)) {
            let _ = store.follow(&id, plan.file.as_deref(), Some(&session), &skills_of(&record));
        }
    }));
    follow(p);
    Ok(said)
}

/// A job's skills are loaded into the session again, as the person's `/name` would: their instructions are in the
/// session and in the record, which a compaction keeps. A skill that runs in a sub-agent, or is gone, is left to the
/// model (the prompt names every one).
fn load_skills(p: &mut Prepared, j: &Job) {
    if j.skills.is_empty() {
        return;
    }
    let library = ca_agent::library::load(&p.sources);
    let now = ca_agent::library::system_clock();
    for name in &j.skills {
        if library.skills.iter().any(|s| &s.name == name && !s.forks())
            && let Some(text) = library.slash_recorded(&format!("/{name}"), &p.skill_record, now)
        {
            p.agent.note(format!(
                "(Code Arena: the skill {name} was in use for the job {}; it is loaded again.)\n\n{text}",
                j.id
            ));
        }
    }
}

/// Says the session's state to the job's file now (the plan's file, its session, its skills, its status).
pub fn follow(p: &Prepared) -> Option<Job> {
    let id = p.job.as_deref()?;
    let rel = p.agent.ctx.plan.get().file;
    Store::at(p.agent.ctx.workspace.root())
        .follow(id, rel.as_deref(), Some(&p.session), &skills_of(&p.skill_record))
        .ok()
}

/// The job's line above the chat's prompt, when the session is attached to one.
pub fn status_line(p: &Prepared) -> Option<String> {
    let j = follow(p)?;
    let store = Store::at(p.agent.ctx.workspace.root());
    Some(job::line(&j, &store.steps(&j).unwrap_or_default()))
}

/// A headless run is over: how it ended is the job's status. A completed run whose plan has steps left is blocked,
/// not done; a run that failed is failed; a limit or a question is blocked (a job that can be resumed).
pub fn ended(p: &Prepared, reason: &str) {
    let Some(j) = follow(p) else { return };
    let store = Store::at(p.agent.ctx.workspace.root());
    let steps = store.steps(&j).unwrap_or_default();
    let left = steps.iter().filter(|s| s.status != ca_tools::plan::DONE).count();
    let (status, note) = outcome(reason, left, steps.len());
    if j.status.over() && j.status != Status::Done {
        return;
    }
    let _ = store.update(&j.id, |j| {
        j.status = status;
        j.note = note;
    });
}

/// The status a run that ended for `reason`, with `left` steps not done, gives its job.
pub fn outcome(reason: &str, left: usize, total: usize) -> (Status, Option<String>) {
    match reason {
        "completed" if left == 0 => (Status::Done, None),
        // The conversation was left: done when the plan is, else it waits to be taken up again.
        "closed" if total > 0 && left == 0 => (Status::Done, None),
        "completed" => (Status::Blocked, Some(format!("the run ended with {left} steps not done"))),
        "error" | "unsaved" => (Status::Failed, Some(format!("the run ended: {reason}"))),
        other => (Status::Blocked, Some(format!("the run ended: {other}"))),
    }
}

/// A run ended from outside (its time, a signal) has no `Prepared` left to ask: the job it was attached to is
/// blocked, with why.
pub fn ended_outside(reason: &str) {
    let Some((root, id)) = ATTACHED.lock().ok().and_then(|a| a.clone()) else { return };
    let store = Store::at(&root);
    if store.get(&id).is_ok_and(|j| !j.status.over()) {
        let _ = store.update(&id, |j| {
            j.status = Status::Blocked;
            j.note = Some(format!("the run ended: {reason}"));
        });
    }
}

#[cfg(test)]
mod tests;
