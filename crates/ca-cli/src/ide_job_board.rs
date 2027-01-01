//! The jobs of the folder (see docs/jobs.md), for the IDE's Jobs view and the window's job bar: each with its goal,
//! status and steps, the steps editable. The work is `job.rs`'s and `ca_agent::job`'s; the steps are the plan's file,
//! so an edit here is an edit of that file and the session that works on the job reads it at its next `plan` call.
//!
//! One of the IDE's areas (see `ide_ext`). Every reply says again the `id` its request carried. A job is
//! `{version, id, goal, status, plan, skills, createdAt, updatedAt, session, note, steps: [{number, title, status}],
//! line}`.
//!
//! - `job_list` [T] → `job_list{jobs}`, the last changed first.
//! - `job_get{id}` [T] → `job_get{id, job}` or `{id, error}`.
//! - `job_new{goal}` [T] → `job_new{job}` or `{error}`: a job that is planned, taken up by `job_resume`.
//! - `job_step{id, number, title?, status?}` [T] → `job_step{id, number, job}` or `{id, number, error}`: the person's
//!   edit of one step's words and/or status (`todo`, `doing`, `blocked`, `done`), written into the plan's file.
//! - `job_cancel{id, why?}` [T] → `job_cancel{id, job}` or `{id, error}`. A turn that is running is not stopped by it
//!   (Stop does that); the job is not brought back by the session's end.
//! - `job_attach{id}` [Q] → `job_attach{id, text | error}`: this session works on the job (its plan is carried on).
//!   `job_resume{id}` [Q] → the same, and the job's goal, steps left and skills are the next turn.
//!
//! `tasks{job}` is the job this session works on (as `job_get`'s `job`), or null.

use serde_json::{Value, json};

use ca_agent::job::Store;

use crate::ide_ext::{Area, Ctx, Rule, Shared, send};

/// The job this session works on: kept here, so that `tasks` reads one file and not the folder's.
#[derive(Default)]
struct Attached(std::sync::Mutex<Option<String>>);

impl Attached {
    fn get(&self) -> Option<String> {
        self.0.lock().ok().and_then(|g| g.clone())
    }
    fn set(&self, id: Option<String>) {
        if let Ok(mut g) = self.0.lock() {
            *g = id;
        }
    }
}

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("job_list", Rule::Turn),
        ("job_get", Rule::Turn),
        ("job_new", Rule::Turn),
        ("job_step", Rule::Turn),
        ("job_cancel", Rule::Turn),
        ("job_attach", Rule::Queue),
        ("job_resume", Rule::Queue),
    ];

    /// The session's job is another one (a new session, another folder): none is attached yet.
    fn start(sh: &Shared) {
        sh.kept.of::<Attached>().set(None);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        // Files are read and written: off the driver's loop.
        let (sh, m) = (sh.clone(), m.clone());
        tokio::spawn(async move {
            let store = Store::at(sh.workspace.root());
            let work = {
                let (store, m, plan) = (store.clone(), m.clone(), sh.plan.clone());
                tokio::task::spawn_blocking(move || answer(&store, &m, &plan))
            };
            if let Ok(reply) = work.await {
                send(&sh.out, reply);
            }
            send(&sh.out, crate::ide::tasks(&sh));
        });
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        let kind = crate::ide_ext::kind(m);
        let id = m["id"].as_str().unwrap_or("").trim().to_string();
        let done = match crate::job::attach(ctx.p, &id, None, kind == "job_resume") {
            Ok(said) if kind == "job_resume" => {
                let store = Store::at(ctx.p.agent.ctx.workspace.root());
                match store.get(&id).and_then(|j| store.steps(&j).map(|s| (j, s))) {
                    Ok((j, steps)) => {
                        ctx.p.said_next = Some(ca_agent::job::resume_prompt(&j, &steps));
                        Ok(said)
                    }
                    Err(e) => Err(e),
                }
            }
            other => other,
        };
        if done.is_ok() {
            ctx.sh.kept.of::<Attached>().set(Some(id.clone()));
        }
        send(
            &ctx.sh.out,
            match done {
                Ok(text) => json!({"type": kind, "id": id, "text": text}),
                Err(e) => json!({"type": kind, "id": id, "error": e}),
            },
        );
        send(&ctx.sh.out, crate::ide::tasks(ctx.sh));
        true
    }

    fn tasks(sh: &Shared, v: &mut Value) {
        let store = Store::at(sh.workspace.root());
        let mine = sh.kept.of::<Attached>().get().and_then(|id| store.get(&id).ok());
        v["job"] = mine.map_or(Value::Null, |j| crate::job::view(&store, &j));
    }
}

/// The reply to one request that needs no session.
fn answer(store: &Store, m: &Value, plan: &ca_tools::plan::PlanBook) -> Value {
    let kind = crate::ide_ext::kind(m);
    let text = |k: &str| m[k].as_str().unwrap_or("").trim().to_string();
    let id = text("id");
    let shown = |r: Result<ca_agent::job::Job, String>, mut v: Value| {
        match r {
            Ok(j) => v["job"] = crate::job::view(store, &j),
            Err(e) => v["error"] = json!(e),
        }
        v
    };
    match kind {
        "job_list" => {
            let jobs: Vec<Value> = store.list().iter().map(|j| crate::job::view(store, j)).collect();
            json!({"type": "job_list", "jobs": jobs})
        }
        "job_get" => shown(store.get(&id), json!({"type": "job_get", "id": id})),
        "job_new" => {
            shown(store.create(&text("goal"), None, ca_agent::job::Status::Planned), json!({"type": "job_new"}))
        }
        "job_cancel" => {
            let why = text("why");
            shown(
                store.cancel(&id, Some(why.as_str()).filter(|w| !w.is_empty())),
                json!({"type": "job_cancel", "id": id}),
            )
        }
        _ => {
            let number = m["number"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            let (title, status) = (m["title"].as_str(), m["status"].as_str());
            let base = json!({"type": "job_step", "id": id, "number": number});
            match store.set_step(&id, number, title, status).and_then(|_| store.get(&id)) {
                r @ Ok(_) => {
                    // The session that works on this plan reads the person's edit now, so that its plan, its bar and
                    // its next write are the file's (and the file is not kept beside as `.edited.md`).
                    if let (Some(f), Ok(j)) = (plan.file(), store.get(&id))
                        && f.rel().is_some_and(|r| Some(r.as_str()) == j.plan.as_deref())
                    {
                        let _ = f.reload_if_changed(plan);
                    }
                    shown(r, base)
                }
                Err(e) => shown(Err(e), base),
            }
        }
    }
}
