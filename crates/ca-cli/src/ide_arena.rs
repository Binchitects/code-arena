//! Arena's side of a session in the IDE: the assistants it may work as, and the projects its chat may count to.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `assistants` -> `assistants{items: [{id, name, description, model, mine}] | null, current: {id, name} | null,
//!   problem}`: answered while a turn runs too. `items` is null while nothing is signed in to Arena, and `problem`
//!   says why the list is not there.
//! - `assistant_set{id | null}`: the session works as that assistant from the next message (its instructions,
//!   tools, model, thinking and skills), or as Code Arena's own; refused while a turn runs. What is said of it is a
//!   `notice{of: "assistant_set", text, error}`, and `assistants` is said again.
//! - `projects{scope: mine | global | all, query}` -> `projects{scope, query, items: [{id, name, description,
//!   global, archived, role, mine, goals, goals_done, spent, budget}] | null, current: {id, name} | null,
//!   suggested, problem, can_create, can_global}`: the projects the person sees that are in the scope and have
//!   every word of the query, the one the session's chat counts to, and the one this folder's repository is in
//!   (`suggested`, an id). Answered while a turn runs too.
//! - `project_set{id | "none"}`, `project_new{name, global}`: kept for the turn's end. What is said of it is a
//!   `notice{of, text, error}` (with Arena's words when it refused), and `projects` is said again.
//! - `project_view{id, window: 24h | 7d | 30d | 90d | all}` -> `project_view{id, window, url, project, report,
//!   problem, report_problem}`: a project's page for its tab (its people, repositories, items, chats and sessions,
//!   goals and tasks: `page_json`) and its numbers over the window (`report_json`). Answered while a turn runs too.
//! - `project_export{id, format: pdf | xlsx | csv, window, to}`: the report for the window saved as a file, at `to`
//!   or (empty) in the Downloads folder under a name not taken; `notice{of: "project_export", id, format, path,
//!   text, error}`. Answered while a turn runs too.
//! - `project_put_session{id, on}`: the session's chat put in that project, or (on false) taken out of it when it is
//!   in it; kept for the turn's end. `notice{of: "project_put_session", id, text, error}`, then `projects` again.
//! - `state.project` and `status.project`: `{needed, held, current: {id, name} | null}`, said when the session is
//!   at rest. `needed`: signed in to Arena on an Arena that has projects, so a session on Arena's models needs one;
//!   `held`: the session's next message would be refused for want of one (the model counts: one of the person's own
//!   providers' needs none); `current`: the project the session counts to. The `projects` said after a project was
//!   set or made carries `held` too. A face without the field takes it that no project is asked for.
//! - `/assistant [N | NAME | none]`, `/projects`, `/project [show | N | NAME | none | new NAME]`: as in the
//!   terminal, between turns.

use std::sync::{Arc, Mutex};

use ca_arena::ArenaClient;
use ca_arena::projects::{Assistant, ProjectRow};
use ca_sync::ChatSync;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Ctx, Kept, Rule, Sent, Shared, kind, say, send};

/// This area in the driver.
pub struct Here;

/// Said when nothing is signed in to Arena.
const SIGNED_OUT_ASSISTANTS: &str = "Sign in to Arena to work as one of your assistants.";
const SIGNED_OUT_PROJECTS: &str = "Sign in to Arena to see your projects and put this session in one.";

/// Arena, to list and make projects with: the chat sync's, else the session's or the window's own (a session kept
/// here only is put in a project all the same).
fn arena_of(ctx: &Ctx<'_>) -> Result<ArenaClient, String> {
    ctx.p
        .sync
        .as_ref()
        .map(|s| s.arena().clone())
        .or_else(|| ctx.p.project.arena.clone())
        .or_else(|| ctx.sh.arena.clone())
        .ok_or_else(|| SIGNED_OUT_PROJECTS.to_string())
}

/// The assistant a session works as: the session's id, the assistant's id and name.
#[derive(Default)]
struct Working(Mutex<Option<(String, String, String)>>);

impl Working {
    /// The assistant the session works as; none when it was another session's.
    fn of(&self, session: &str) -> Option<(String, String)> {
        let w = self.0.lock().ok()?;
        w.as_ref().filter(|(s, _, _)| s == session).map(|(_, id, name)| (id.clone(), name.clone()))
    }

    fn set(&self, session: &str, assistant: Option<&Assistant>) {
        if let Ok(mut w) = self.0.lock() {
            *w = assistant.map(|a| (session.to_string(), a.id.clone(), a.name.clone()));
        }
    }
}

/// What a request of the area needs, copied off the session so it may be answered away from the driver's loop.
#[derive(Clone)]
struct Asked {
    out: broadcast::Sender<String>,
    arena: Option<ArenaClient>,
    sync: Option<Arc<ChatSync>>,
    kept: Kept,
    session: String,
    /// This folder's repository, as Arena keys it.
    key: String,
    /// The Farzan project the session was put in here (its chat may not be made yet).
    chosen: Option<crate::projects::Chosen>,
}

impl Asked {
    fn of(sh: &Shared) -> Asked {
        Asked {
            out: sh.out.clone(),
            arena: sh.arena.clone().or_else(|| sh.sync.as_ref().map(|s| s.arena().clone())),
            sync: sh.sync.clone(),
            kept: sh.kept.clone(),
            session: sh.session.clone(),
            key: ca_memory::keys::project_key(sh.workspace.root()),
            chosen: crate::projects::of_session(&sh.paths.data, &sh.session),
        }
    }
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("assistants", Rule::Turn),
        ("assistant_set", Rule::Refuse("work as another assistant")),
        ("projects", Rule::Turn),
        ("project_set", Rule::Queue),
        ("project_new", Rule::Queue),
        ("project_view", Rule::Turn),
        ("project_export", Rule::Turn),
        ("project_put_session", Rule::Queue),
    ];

    /// The lists: asked of Arena away from the driver's loop, then said.
    fn shared(sh: &Shared, m: &Value) -> bool {
        let asked = Asked::of(sh);
        match kind(m) {
            "assistants" => {
                tokio::spawn(async move { send(&asked.out, assistants_reply(&asked).await.0) });
            }
            "projects" => {
                let (scope, query) = scope_and_query(m);
                tokio::spawn(async move { send(&asked.out, projects_reply(&asked, &scope, &query).await) });
            }
            "project_view" => {
                let (id, window) = (m["id"].as_str().unwrap_or("").to_string(), window_of(m));
                tokio::spawn(async move { send(&asked.out, view_reply(&asked, &id, window).await) });
            }
            "project_export" => {
                let id = m["id"].as_str().unwrap_or("").to_string();
                let format = match m["format"].as_str() {
                    Some("pdf") => "pdf",
                    Some("xlsx") => "xlsx",
                    _ => "csv",
                };
                let (window, to) = (window_of(m), m["to"].as_str().unwrap_or("").trim().to_string());
                tokio::spawn(async move {
                    let said = export(&asked, &id, format, window, &to).await;
                    let error = said.is_err();
                    let (path, text) = match said {
                        Ok(path) => (path.clone(), format!("The report is saved in {path}.")),
                        Err(e) => (String::new(), e),
                    };
                    send(
                        &asked.out,
                        json!({"type": "notice", "of": "project_export", "id": id, "format": format,
                                            "path": path, "text": text, "error": error}),
                    );
                });
            }
            _ => return false,
        }
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        let out = ctx.sh.out.clone();
        match kind(m) {
            "assistant_set" => {
                let id = m["id"].as_str().filter(|i| !i.is_empty() && *i != "none");
                let (said, error) = match set_assistant(ctx, id).await {
                    Ok(said) => (said, false),
                    Err(e) => (e, true),
                };
                notice(&out, "assistant_set", &said, error);
                send(&out, assistants_reply(&Asked::of(ctx.sh)).await.0);
            }
            "project_set" => {
                let id = m["id"].as_str().filter(|i| !i.is_empty() && *i != "none");
                let said = set_project(ctx, id).await;
                tell_project(ctx, "project_set", said).await;
            }
            "project_put_session" => {
                let id = m["id"].as_str().unwrap_or("").to_string();
                let said = match (m["on"].as_bool().unwrap_or(true), id.is_empty()) {
                    (_, true) => Err("Name the project.".to_string()),
                    (true, false) => set_project(ctx, Some(&id)).await,
                    (false, false) => take_out(ctx, &id).await,
                };
                let error = said.is_err();
                send(
                    &out,
                    json!({"type": "notice", "of": "project_put_session", "id": id,
                                  "text": said.unwrap_or_else(|e| e), "error": error}),
                );
                send(&out, projects_after_a_change(ctx).await);
            }
            "project_new" => {
                let name = m["name"].as_str().unwrap_or("").trim().to_string();
                let said = if name.is_empty() {
                    Err("Name the project.".to_string())
                } else {
                    new_project(ctx, &name, m["global"].as_bool().unwrap_or(false)).await
                };
                tell_project(ctx, "project_new", said).await;
            }
            _ => return false,
        }
        true
    }

    fn state(_sh: &Shared, p: Option<&crate::session::Prepared>, v: &mut Value) {
        if let Some(p) = p {
            v["project"] = project_field(p);
        }
    }

    fn status(_sh: &Shared, p: Option<&crate::session::Prepared>, v: &mut Value) {
        if let Some(p) = p {
            v["project"] = project_field(p);
        }
    }

    /// `/assistant`, `/projects` and `/project`, as in the terminal.
    async fn command(ctx: &mut Ctx<'_>, sent: &mut Sent) {
        let text = sent.model.trim().to_string();
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((&text, ""));
        let rest = rest.trim();
        let out = ctx.sh.out.clone();
        match name {
            "/assistant" if rest.is_empty() => say(&out, &crate::projects::assistant("", ctx.p).await),
            "/assistant" => {
                let said = match chosen_assistant(ctx, rest).await {
                    Ok(id) => set_assistant(ctx, id.as_deref()).await,
                    Err(e) => Err(e),
                };
                let error = said.is_err();
                notice(&out, "assistant_set", &said.unwrap_or_else(|e| e), error);
                send(&out, assistants_reply(&Asked::of(ctx.sh)).await.0);
            }
            "/projects" => say(&out, &crate::projects::command(name, rest, ctx.p).await),
            "/project" if rest.is_empty() || rest == "show" => {
                say(&out, &crate::projects::command(name, rest, ctx.p).await)
            }
            "/project" => match rest.strip_prefix("new ").map(str::trim).filter(|w| !w.is_empty()) {
                Some(words) => {
                    let said = new_project(ctx, words, false).await;
                    tell_project(ctx, "project_new", said).await;
                }
                None => {
                    let said = match chosen_project(ctx, rest).await {
                        Ok(chosen) => set_project(ctx, chosen.as_deref()).await,
                        Err(e) => Err(e),
                    };
                    tell_project(ctx, "project_set", said).await;
                }
            },
            _ => return,
        }
        sent.done = true;
    }
}

/// A line of the area's: kept apart from the thread by the faces that show it as a bubble (`of`).
fn notice(out: &broadcast::Sender<String>, of: &str, text: &str, error: bool) {
    send(out, json!({"type": "notice", "of": of, "text": text, "error": error}));
}

/// What putting the session in a project said, then the projects again.
async fn tell_project(ctx: &mut Ctx<'_>, of: &str, said: Result<String, String>) {
    let out = ctx.sh.out.clone();
    let error = said.is_err();
    notice(&out, of, &said.unwrap_or_else(|e| e), error);
    send(&out, projects_after_a_change(ctx).await);
}

/// The projects said after one was set, made or put in: with whether the session's next message would be held.
async fn projects_after_a_change(ctx: &Ctx<'_>) -> Value {
    let mut v = projects_reply(&Asked::of(ctx.sh), "all", "").await;
    v["held"] = json!(crate::projects::refusal(ctx.p).is_some());
    v
}

/// What `state` and `status` say of the session's project: whether it needs one, whether its next message would be
/// held for want of one, and the one it counts to.
fn project_field(p: &crate::session::Prepared) -> Value {
    let current = p.project.chosen.as_ref().map(|c| (c.id.as_str(), c.name.as_str()));
    project_json(p.project.needed, crate::projects::refusal(p).is_some(), current)
}

fn project_json(needed: bool, held: bool, current: Option<(&str, &str)>) -> Value {
    json!({"needed": needed, "held": held, "current": current.map(|(id, name)| json!({"id": id, "name": name}))})
}

/// The scope and the query a `projects` asks for.
fn scope_and_query(m: &Value) -> (String, String) {
    let scope = match m["scope"].as_str() {
        Some(s @ ("mine" | "global")) => s.to_string(),
        _ => "all".to_string(),
    };
    (scope, m["query"].as_str().unwrap_or("").trim().to_string())
}

/// One of a list, as `/project` and `/assistant` name it: its number (from 1) or its name (any case).
fn choose<'a, T>(list: &'a [T], words: &str, name_of: impl Fn(&T) -> &str) -> Option<&'a T> {
    match words.parse::<usize>() {
        Ok(n) if (1..=list.len()).contains(&n) => Some(&list[n - 1]),
        _ => list.iter().find(|x| name_of(x).eq_ignore_ascii_case(words)),
    }
}

/// The `assistants` reply, and the list it was made of.
async fn assistants_reply(asked: &Asked) -> (Value, Vec<Assistant>) {
    let current = asked.kept.of::<Working>().of(&asked.session).map(|(id, name)| json!({"id": id, "name": name}));
    let Some(arena) = &asked.arena else {
        return (
            json!({"type": "assistants", "items": null, "current": null, "problem": SIGNED_OUT_ASSISTANTS}),
            vec![],
        );
    };
    match arena.assistants().await {
        Ok(list) => {
            let items: Vec<Value> = list
                .iter()
                .map(|a| {
                    json!({"id": a.id, "name": a.name, "description": a.description, "model": a.model,
                           "mine": a.mine})
                })
                .collect();
            (json!({"type": "assistants", "items": items, "current": current, "problem": null}), list)
        }
        Err(e) => (
            json!({"type": "assistants", "items": [], "current": current, "problem": format!("Arena did not list them: {e}")}),
            vec![],
        ),
    }
}

/// The assistant named by `/assistant`: its id, or none for Code Arena's own.
async fn chosen_assistant(ctx: &mut Ctx<'_>, words: &str) -> Result<Option<String>, String> {
    if matches!(words, "none" | "off") {
        return Ok(None);
    }
    let (_, list) = assistants_reply(&Asked::of(ctx.sh)).await;
    choose(&list, words, |a| &a.name)
        .map(|a| Some(a.id.clone()))
        .ok_or_else(|| format!("No assistant {words}: /assistant lists them."))
}

/// The session works as this assistant (by its id), or as Code Arena's own: what is said of it. The faces are told
/// the model and thinking it works with now (`status`).
async fn set_assistant(ctx: &mut Ctx<'_>, id: Option<&str>) -> Result<String, String> {
    let Some(sync) = ctx.p.sync.clone() else { return Err(SIGNED_OUT_ASSISTANTS.into()) };
    let working = ctx.sh.kept.of::<Working>();
    let session = ctx.p.session.clone();
    let said = match id {
        None => {
            working.set(&session, None);
            crate::projects::own_again(ctx.p)
        }
        Some(id) => {
            let list = sync.arena().assistants().await.map_err(|e| format!("Arena did not list them: {e}"))?;
            let chosen = list.iter().find(|a| a.id == id).ok_or("That assistant is not among yours any more.")?;
            let said = crate::projects::work_as(ctx.p, &sync, chosen);
            working.set(&session, Some(chosen));
            if let Ok(store) = ctx.p.store.lock() {
                let _ = store.set_model(&ctx.p.session, &ctx.p.agent.model, ctx.p.agent.policy.mode().name());
            }
            said
        }
    };
    send(&ctx.sh.out, crate::ide::status(ctx.p, ctx.sh));
    Ok(said)
}

/// The project named by `/project`: its id, or none for no project.
async fn chosen_project(ctx: &mut Ctx<'_>, words: &str) -> Result<Option<String>, String> {
    if matches!(words, "none" | "off") {
        return Ok(None);
    }
    let asked = Asked::of(ctx.sh);
    let Some(arena) = &asked.arena else { return Err(SIGNED_OUT_PROJECTS.into()) };
    let list = arena.projects(Some(&asked.key)).await.map_err(|e| e.to_string())?.projects;
    choose(&list, words, |p| &p.name)
        .map(|p| Some(p.id.clone()))
        .ok_or_else(|| format!("No project {words}: /projects lists them."))
}

/// The session's chat put in this project (by its id), or in none: what is said of it.
async fn set_project(ctx: &mut Ctx<'_>, id: Option<&str>) -> Result<String, String> {
    let arena = arena_of(ctx)?;
    let Some(id) = id else { return crate::projects::put_in(ctx.p, None).await };
    let key = ca_memory::keys::project_key(ctx.p.agent.ctx.workspace.root());
    let list = arena.projects(Some(&key)).await.map_err(|e| e.to_string())?.projects;
    let name = list
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.name.clone())
        .ok_or("That project is not one you may put a session in (it may be archived, or you only see it).")?;
    crate::projects::put_in(ctx.p, Some((id, &name))).await
}

/// The session's chat taken out of this project: only when it is in it (another project's tab takes nothing out).
async fn take_out(ctx: &mut Ctx<'_>, id: &str) -> Result<String, String> {
    let arena = arena_of(ctx)?;
    let work = match ctx.p.sync.as_ref().and_then(|s| s.chat_id()) {
        Some(chat) => arena.project_work(&chat).await.map_err(|e| e.to_string())?.map(|w| w.project.id),
        None => ctx.p.project.chosen.as_ref().map(|c| c.id.clone()),
    };
    if work.is_none_or(|w| w != id) {
        return Err("This session is not in that project.".into());
    }
    crate::projects::put_in(ctx.p, None).await
}

/// A project of the person's made, with this folder's repository and this session in it.
async fn new_project(ctx: &mut Ctx<'_>, words: &str, global: bool) -> Result<String, String> {
    let arena = arena_of(ctx)?;
    let key = ca_memory::keys::project_key(ctx.p.agent.ctx.workspace.root());
    crate::projects::make_global(ctx.p, &arena, &key, words, global).await
}

/// A project as the view lists it.
fn row_json(r: &ProjectRow) -> Value {
    json!({
        "id": r.id, "name": r.name, "description": r.description, "global": r.global,
        "archived": r.status.as_deref().is_some_and(|s| s != "active"), "role": r.role, "mine": r.mine,
        "goals": r.goals, "goals_done": r.goals_done, "spent": r.spent_this_month, "budget": r.monthly_budget,
    })
}

/// Whether a project is in the scope and has every word of the query in its name or description (any case).
fn in_view(r: &ProjectRow, scope: &str, query: &str) -> bool {
    let scoped = match scope {
        "mine" => r.mine,
        "global" => r.global,
        _ => true,
    };
    let hay = format!("{} {}", r.name, r.description.as_deref().unwrap_or("")).to_lowercase();
    scoped && query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
}

/// The `projects` reply for a scope and a query.
async fn projects_reply(asked: &Asked, scope: &str, query: &str) -> Value {
    let mut v = json!({"type": "projects", "scope": scope, "query": query, "items": null, "current": null,
                       "suggested": null, "problem": null, "can_create": false, "can_global": false});
    let Some(arena) = &asked.arena else {
        v["problem"] = json!(SIGNED_OUT_PROJECTS);
        return v;
    };
    let chat = asked.sync.as_ref().and_then(|s| s.chat_id());
    let (rows, open, may, work) =
        tokio::join!(arena.project_rows(), arena.projects(Some(&asked.key)), arena.may_make(), async {
            match &chat {
                Some(c) => arena.project_work(c).await.ok().flatten(),
                None => None,
            }
        });
    // An Arena whose Projects page cannot be read with the key lists those a session may be put in.
    let rows = match (rows, &open) {
        (Ok(rows), _) => Ok(rows),
        (Err(_), Ok(open)) => Ok(open
            .projects
            .iter()
            .map(|p| ProjectRow {
                id: p.id.clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                global: p.global,
                status: Some("active".into()),
                mine: !p.global,
                ..ProjectRow::default()
            })
            .collect()),
        (Err(e), Err(_)) => Err(e),
    };
    match rows {
        Ok(rows) => {
            v["items"] = rows.iter().filter(|r| in_view(r, scope, query)).map(row_json).collect::<Vec<_>>().into();
        }
        Err(e) => {
            v["items"] = json!([]);
            v["problem"] = json!(format!("Arena did not list them: {e}"));
        }
    }
    if let Ok(open) = &open {
        v["suggested"] = open.suggested.clone().unwrap_or(Value::Null);
    }
    let may = may.unwrap_or(ca_arena::projects::May { create: true, global: false });
    v["can_create"] = json!(may.create);
    v["can_global"] = json!(may.create && may.global);
    if let Some(w) = work {
        v["current"] = json!({"id": w.project.id, "name": w.project.name});
    } else if let Some(c) = &asked.chosen {
        v["current"] = json!({"id": c.id, "name": c.name});
    }
    v
}

/// The time window a project's tab asks for: the last day, week, month or three months, or all time (30 days when
/// it says none it knows).
fn window_of(m: &Value) -> &'static str {
    match m["window"].as_str() {
        Some("24h") => "24h",
        Some("7d") => "7d",
        Some("90d") => "90d",
        Some("all") => "all",
        _ => "30d",
    }
}

/// A window as the query Arena's report takes: `from` and `to` as ISO times ending now; all time says none.
fn window_query(window: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let hours = match window {
        "24h" => 24,
        "7d" => 7 * 24,
        "90d" => 90 * 24,
        "all" => return String::new(),
        _ => 30 * 24,
    };
    let at = |t: chrono::DateTime<chrono::Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    format!("from={}&to={}", at(now - chrono::Duration::hours(hours)), at(now))
}

/// The `project_view` reply: the page and the numbers, asked of Arena at once.
async fn view_reply(asked: &Asked, id: &str, window: &str) -> Value {
    let mut v = json!({"type": "project_view", "id": id, "window": window, "url": null, "project": null,
                       "report": null, "problem": null, "report_problem": null});
    let Some(arena) = &asked.arena else {
        v["problem"] = json!(SIGNED_OUT_PROJECTS);
        return v;
    };
    v["url"] = json!(format!("{}/projects/{id}", arena.base()));
    let query = window_query(window, chrono::Utc::now());
    let (page, report) = tokio::join!(arena.project_page(id), arena.project_report(id, &query));
    let chat = asked.sync.as_ref().and_then(|s| s.chat_id());
    match page {
        Ok(page) => v["project"] = page_json(&page, arena.base(), chat.as_deref()),
        Err(e) => v["problem"] = json!(format!("Arena did not show the project: {e}")),
    }
    match report {
        Ok(report) => v["report"] = report_json(&report),
        Err(e) => v["report_problem"] = json!(format!("Arena did not give its numbers: {e}")),
    }
    v
}

/// A project's page as its tab draws it: its words and settings, its people, what is in it (a room opens in Arena,
/// at `url`; the session's own chat is `now`), and its goals each with its tasks, then the tasks of no goal.
fn page_json(p: &Value, base: &str, chat: Option<&str>) -> Value {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let task = |t: &Value| {
        json!({"id": t["id"], "title": text(&t["title"]), "done": t["done"] == true,
                                  "assignee": t["assignee"].as_str()})
    };
    let tasks = list(&p["tasks"]);
    let goals: Vec<Value> = list(&p["goals"])
        .iter()
        .map(|g| {
            let of: Vec<Value> =
                tasks.iter().filter(|t| t["goalId"] == g["id"] && !g["id"].is_null()).map(task).collect();
            json!({"id": g["id"], "title": text(&g["title"]), "status": g["status"].as_str().unwrap_or("planned"),
                   "due_on": g["dueOn"].as_str(), "tasks": of})
        })
        .collect();
    let goal_ids: Vec<Value> = list(&p["goals"]).iter().map(|g| g["id"].clone()).collect();
    let loose: Vec<Value> =
        tasks.iter().filter(|t| t["goalId"].is_null() || !goal_ids.contains(&t["goalId"])).map(task).collect();
    let chats: Vec<Value> = list(&p["chats"])
        .iter()
        .map(|c| {
            let kind = c["kind"].as_str().unwrap_or("chat");
            let id = text(&c["id"]);
            json!({"id": id, "title": text(&c["title"]), "kind": kind, "mine": c["mine"] == true,
                   "place": c["place"].as_str(), "now": chat == Some(id.as_str()),
                   "url": (kind == "room").then(|| format!("{base}/chat/{id}"))})
        })
        .collect();
    json!({
        "name": text(&p["name"]), "description": text(&p["description"]),
        "status": p["status"].as_str().unwrap_or("active"), "role": p["role"].as_str().unwrap_or("viewer"),
        "owner": p["isOwner"] == true || p["role"] == "owner", "global": p["global"] == true,
        "owner_name": p["owner"].as_str(), "starts_on": p["startsOn"].as_str(), "due_on": p["dueOn"].as_str(),
        "budget": p["monthlyBudget"].as_f64(), "alert_percent": p["alertPercent"].as_f64(),
        "stop_at_budget": p["stopAtBudget"] == true,
        "members": list(&p["members"]).iter().map(|m| json!({"name": text(&m["name"]),
            "role": m["role"].as_str().unwrap_or("viewer"), "email": m["email"].as_str(),
            "group": !m["groupId"].is_null()})).collect::<Vec<_>>(),
        "repositories": list(&p["repositories"]).iter().map(|r| match r["host"].as_str() {
            Some(h) if !h.is_empty() => format!("{h}/{}", text(&r["path"])),
            _ => text(&r["path"]),
        }).collect::<Vec<_>>(),
        "items": list(&p["items"]).iter().map(|i| json!({"kind": i["kind"].as_str().unwrap_or("app"),
            "name": text(&i["name"])})).collect::<Vec<_>>(),
        "chats": chats,
        "others": list(&p["otherChats"]).iter().map(|o| json!({"person": text(&o["person"]),
            "count": o["count"].as_u64().unwrap_or(0)})).collect::<Vec<_>>(),
        "goals": goals, "tasks": loose,
    })
}

/// A project's numbers over a window as its Overview draws them: money in dollars, times in seconds, and the
/// tasks counted with their steps (as Arena's page counts them).
fn report_json(r: &Value) -> Value {
    let (t, g) = (&r["totals"], &r["progress"]);
    let n = |v: &Value| v.as_f64().unwrap_or(0.0);
    let uses = |v: &Value| {
        v.as_array()
            .map(|a| {
                a.iter()
                    .map(|u| {
                        let tokens = if u["tokens"].is_number() {
                            n(&u["tokens"])
                        } else {
                            n(&u["input"]) + n(&u["cached"]) + n(&u["output"])
                        };
                        json!({"name": u["name"].as_str().unwrap_or(""), "requests": n(&u["requests"]),
                               "tokens": tokens, "cost": n(&u["cost"])})
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let budget = r["budget"].is_object().then(|| {
        let b = &r["budget"];
        json!({"monthly": n(&b["monthly"]), "spent": n(&b["spent"]), "percent": n(&b["percent"]),
               "alert": n(&b["alertPercent"])})
    });
    json!({
        "cost": n(&t["cost"]), "input": n(&t["input"]), "cached": n(&t["cached"]), "output": n(&t["output"]),
        "requests": n(&t["requests"]), "people": n(&t["people"]), "messages": n(&t["messages"]),
        "active": n(&t["activeSeconds"]), "agent": n(&t["agentSeconds"]), "waiting": n(&t["waitingSeconds"]),
        "goals": n(&g["goals"]), "goals_done": n(&g["goalsDone"]),
        "tasks": n(&g["tasks"]) + n(&g["steps"]), "tasks_done": n(&g["tasksDone"]) + n(&g["stepsDone"]),
        "tasks_in_range": n(&g["tasksDoneInRange"]),
        "merged": r["merged"].as_array().map_or(0, Vec::len),
        "models": uses(&r["models"]), "surfaces": uses(&r["surfaces"]), "people_rows": uses(&r["people"]),
        "people_hidden": r["peopleHidden"] == true, "budget": budget,
    })
}

/// The report for a window saved as a file: at `to`, or in the Downloads folder (the home folder without one)
/// under a name not taken. Its path.
async fn export(asked: &Asked, id: &str, format: &str, window: &str, to: &str) -> Result<String, String> {
    let Some(arena) = &asked.arena else { return Err(SIGNED_OUT_PROJECTS.into()) };
    let bytes = arena
        .project_export(id, format, &window_query(window, chrono::Utc::now()))
        .await
        .map_err(|e| format!("Arena did not export the report: {e}"))?;
    let path = if to.is_empty() {
        let dir = dirs::download_dir().or_else(dirs::home_dir).ok_or("There is no Downloads folder to save it in.")?;
        free_name(&dir, &format!("project-report-{window}"), format, |p| p.exists())
    } else {
        std::path::PathBuf::from(to)
    };
    std::fs::write(&path, bytes).map_err(|e| format!("The report could not be saved in {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// A file's name in a folder that is not taken: `stem.ext`, else `stem (2).ext`, `stem (3).ext`…
fn free_name(
    dir: &std::path::Path,
    stem: &str,
    ext: &str,
    taken: impl Fn(&std::path::Path) -> bool,
) -> std::path::PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !taken(&first) {
        return first;
    }
    (2..).map(|n| dir.join(format!("{stem} ({n}).{ext}"))).find(|p| !taken(p)).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, mine: bool, global: bool) -> ProjectRow {
        ProjectRow {
            id: name.to_lowercase(),
            name: name.into(),
            description: Some("The new API".into()),
            mine,
            global,
            ..ProjectRow::default()
        }
    }

    #[test]
    fn the_project_field_says_what_is_needed_held_and_chosen() {
        assert_eq!(project_json(true, true, None), json!({"needed": true, "held": true, "current": null}));
        assert_eq!(
            project_json(true, false, Some(("p1", "Payments"))),
            json!({"needed": true, "held": false, "current": {"id": "p1", "name": "Payments"}})
        );
    }

    #[test]
    fn a_project_is_in_the_view_by_its_scope_and_every_word_asked() {
        let (own, everyone) = (row("Payments", true, false), row("Handbook", false, true));
        assert!(in_view(&own, "mine", "") && !in_view(&everyone, "mine", ""));
        assert!(in_view(&everyone, "global", "") && !in_view(&own, "global", ""));
        assert!(in_view(&own, "all", "pay api") && !in_view(&own, "all", "pay web"));
    }

    #[test]
    fn one_is_chosen_by_its_number_or_its_name_in_any_case() {
        let list = [row("Payments", true, false), row("Handbook", false, true)];
        assert_eq!(choose(&list, "2", |r| &r.name).map(|r| r.id.as_str()), Some("handbook"));
        assert_eq!(choose(&list, "payments", |r| &r.name).map(|r| r.id.as_str()), Some("payments"));
        assert!(choose(&list, "3", |r| &r.name).is_none());
    }

    #[test]
    fn the_scope_asked_is_mine_global_or_all() {
        assert_eq!(scope_and_query(&json!({"scope": "mine", "query": " pay "})), ("mine".into(), "pay".into()));
        assert_eq!(scope_and_query(&json!({"scope": "else"})), ("all".into(), String::new()));
    }

    #[test]
    fn an_assistant_kept_is_the_sessions_it_was_chosen_in_only() {
        let w = Working::default();
        let a = Assistant {
            id: "a1".into(),
            name: "Reviewer".into(),
            description: None,
            instructions: None,
            model: None,
            thinking: None,
            skills: None,
            tools: None,
            mine: true,
        };
        w.set("s1", Some(&a));
        assert_eq!(w.of("s1"), Some(("a1".into(), "Reviewer".into())));
        assert_eq!(w.of("s2"), None);
    }

    #[test]
    fn an_archived_project_is_said_so_with_its_goals_and_spend() {
        let r = ProjectRow { status: Some("archived".into()), goals: 4, goals_done: 1, ..row("Payments", true, false) };
        let v = row_json(&r);
        assert_eq!((v["archived"].clone(), v["goals_done"].clone()), (json!(true), json!(1)));
    }

    #[test]
    fn a_window_is_a_day_to_three_months_ending_now_or_all_time() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-28T12:00:00Z").expect("a time").to_utc();
        assert_eq!(window_query("7d", now), "from=2026-11-21T12:00:00.000Z&to=2026-11-28T12:00:00.000Z");
        assert_eq!(window_query("all", now), "");
        assert_eq!(window_of(&json!({"window": "24h"})), "24h");
        assert_eq!(window_of(&json!({"window": "forever"})), "30d");
    }

    #[test]
    fn a_page_puts_each_task_under_its_goal_marks_the_sessions_chat_and_links_rooms() {
        let page = json!({"name": "Payments", "isOwner": true, "role": "owner", "status": "active",
            "repositories": [{"path": "team/pay", "host": "git.example.com"}],
            "members": [{"name": "Ana", "role": "owner", "email": "ana@example.com", "groupId": null}],
            "chats": [{"id": "c1", "title": "Fix it", "kind": "session", "mine": true},
                      {"id": "r1", "title": "Standup", "kind": "room", "mine": false}],
            "goals": [{"id": "g1", "title": "Ship", "status": "doing"}],
            "tasks": [{"id": "t1", "title": "Tests", "goalId": "g1", "done": true},
                      {"id": "t2", "title": "Docs", "goalId": null, "done": false}]});
        let v = page_json(&page, "https://arena.example.com", Some("c1"));
        assert_eq!(v["goals"][0]["tasks"][0]["title"], "Tests");
        assert_eq!(v["tasks"].as_array().map(Vec::len), Some(1));
        assert_eq!((v["chats"][0]["now"].clone(), v["chats"][1]["now"].clone()), (json!(true), json!(false)));
        assert_eq!(v["chats"][1]["url"], "https://arena.example.com/chat/r1");
        assert_eq!(v["repositories"][0], "git.example.com/team/pay");
        assert_eq!((v["owner"].clone(), v["members"][0]["group"].clone()), (json!(true), json!(false)));
    }

    #[test]
    fn a_report_counts_tokens_and_tasks_with_their_steps() {
        let r = json!({"totals": {"cost": 1.5, "input": 10, "cached": 5, "output": 2, "requests": 3},
            "progress": {"goals": 2, "goalsDone": 1, "tasks": 3, "tasksDone": 1, "steps": 2, "stepsDone": 2},
            "people": [{"name": "Ana", "requests": 3, "input": 10, "cached": 5, "output": 2, "cost": 1.5}],
            "merged": [{}], "budget": null});
        let v = report_json(&r);
        assert_eq!((v["tasks"].clone(), v["tasks_done"].clone()), (json!(5.0), json!(3.0)));
        assert_eq!(v["people_rows"][0]["tokens"], json!(17.0));
        assert_eq!((v["merged"].clone(), v["budget"].clone()), (json!(1), Value::Null));
    }

    #[test]
    fn an_export_takes_a_name_not_taken() {
        let dir = std::path::Path::new("/d");
        let taken = |p: &std::path::Path| p.ends_with("r.csv") || p.ends_with("r (2).csv");
        assert_eq!(free_name(dir, "r", "csv", taken), dir.join("r (3).csv"));
        assert_eq!(free_name(dir, "r", "pdf", taken), dir.join("r.pdf"));
    }
}
