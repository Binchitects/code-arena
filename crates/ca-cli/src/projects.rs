//! Projects and assistants, from Arena (the managed edition): `/projects` and `/project` put the session's chat in
//! one of the person's projects (its goals and tasks then the model's to keep true to the work, with `project_plan`,
//! `project_goal` and `project_task`, on an Arena that has project work); `/assistant` works as one of theirs.
//!
//! Signed in to Farzan (Arena) on an Arena that has projects, a session on Arena's models needs a project before
//! anything is asked of them or sent to Arena ([`start`]): the one picked for the session, else the one last picked
//! in its folder (both kept in the data folder's `arena-projects.json`, never in a project's files), else
//! `arena.project`. Until then the gateway asks none of Arena's models, the chat sync makes no chat, and each face
//! refuses the message with [`NEEDED`] and asks for one ([`refusal`]). The person's own providers' models need none.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ca_arena::projects::Work;
use ca_llm::ToolDef;
use ca_sync::ChatSync;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::session::Prepared;

/// Said while a session on Arena's models has no Farzan project.
pub const NEEDED: &str = "Pick a Farzan project for this session first: nothing is asked of Arena's models or sent to Arena until it is in one. /projects lists yours, /project N puts it in one (remembered for this folder), /project new NAME makes one. A session on one of your own providers' models needs none.";

/// Said too to a run nobody watches (`-p`, a schedule's).
pub const UNATTENDED: &str = "A run nobody watches takes the project last picked in its folder (code-arena chat there, then /project N), else arena.project (ARENA_PROJECT), by its id.";

/// A Farzan project picked for sessions: its id and name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chosen {
    pub id: String,
    pub name: String,
}

/// The session's Farzan project, and whether it needs one.
#[derive(Debug, Clone, Default)]
pub struct Choice {
    /// Signed in to Farzan, on an Arena that has projects (or not known not to): a session on its models needs one.
    pub needed: bool,
    pub chosen: Option<Chosen>,
    /// Where the choices are kept: the data folder.
    pub data: PathBuf,
    /// Arena, to list and make projects with when the session has no chat sync (kept here only).
    pub arena: Option<ca_arena::ArenaClient>,
    /// Arena asked whether the project the session took at its start is one of the person's: true once it answered
    /// (or could not); none when nothing is asked ([`settled`]).
    pub checked: Option<tokio::sync::watch::Receiver<bool>>,
    /// Counts the choices made, so that a check answered after another choice leaves that one be.
    pub made: Arc<std::sync::atomic::AtomicU64>,
}

/// How long the check of a project kept (or set) waits for Arena, as each of its calls at a session's start does.
const CHECK_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// The choices kept: by session, and the last one picked in each folder.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    #[serde(default)]
    sessions: BTreeMap<String, Chosen>,
    #[serde(default)]
    folders: BTreeMap<String, Chosen>,
}

fn kept_file(data: &Path) -> PathBuf {
    data.join("arena-projects.json")
}

fn read_kept(data: &Path) -> Kept {
    std::fs::read_to_string(kept_file(data)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The session's project, else its folder's last.
pub fn remembered(data: &Path, session: &str, folder: &str) -> Option<Chosen> {
    let mut k = read_kept(data);
    k.sessions.remove(session).or_else(|| k.folders.remove(folder))
}

/// The session's project as kept (none: it was never put in one here).
pub fn of_session(data: &Path, session: &str) -> Option<Chosen> {
    read_kept(data).sessions.remove(session)
}

/// The session put in a project, which its folder's next sessions take too; none: neither is in one.
pub fn remember(data: &Path, session: &str, folder: &str, chosen: Option<&Chosen>) {
    let mut k = read_kept(data);
    match chosen {
        Some(c) => {
            k.sessions.insert(session.to_string(), c.clone());
            k.folders.insert(folder.to_string(), c.clone());
        }
        None => {
            k.sessions.remove(session);
            k.folders.remove(folder);
        }
    }
    let file = kept_file(data);
    let _ = std::fs::create_dir_all(data);
    let part = file.with_extension("json.part");
    if std::fs::write(&part, serde_json::to_string_pretty(&k).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&part, &file);
    }
}

/// Whether a session here on Arena's models needs a Farzan project: signed in to Farzan, on an Arena not known to
/// lack projects (or to keep them from the person).
pub fn needed(app: &crate::app::App) -> bool {
    if app.edition() != ca_settings::Edition::Managed {
        return false;
    }
    let Ok(arena) = app.arena() else { return false };
    let kept = ca_arena::Kept::read(&ca_arena::Kept::file(&app.paths.servers_dir(), arena.base()));
    !kept.is_some_and(|k| {
        matches!(
            k.capabilities.state(ca_arena::Feature::Projects),
            ca_arena::State::Absent | ca_arena::State::Off(_) | ca_arena::State::Denied(_)
        )
    })
}

/// At a session's start: its project (its own, else its folder's last, else `arena.project`), or, when it needs one
/// and has none, Arena's models and its chat held until one is picked.
pub fn start(p: &mut Prepared, app: &crate::app::App) {
    let needed = needed(app);
    p.project = Choice {
        needed,
        chosen: None,
        data: app.paths.data.clone(),
        arena: if needed { app.arena().ok() } else { None },
        ..Choice::default()
    };
    if !needed {
        return;
    }
    let chosen = kept_or_set(app, &p.session, &p.folder);
    if let Some(sync) = &p.sync {
        let gateway = p.agent.gateway.clone();
        sync.hold_while(Some(Arc::new(move |model: &str| gateway.held_for(model))));
    }
    // An Arena whose projects are not known yet is asked in the background (as the chat sync asks it): one without
    // them, or that keeps them from the person, lets the session go on without one.
    if chosen.is_none()
        && let (Some(arena), Ok(rt)) = (p.project.arena.clone(), tokio::runtime::Handle::try_current())
    {
        let (gateway, file) = (p.agent.gateway.clone(), ca_arena::Kept::file(&app.paths.servers_dir(), arena.base()));
        rt.spawn(async move {
            if let Ok(caps) = arena.capabilities_kept(&file).await
                && !matches!(caps.state(ca_arena::Feature::Projects), ca_arena::State::On | ca_arena::State::Unknown(_))
            {
                gateway.hold(None);
            }
        });
    }
    set(p, chosen.clone());
    if let Some(c) = chosen {
        check(p, c);
    }
}

/// The project a session of this folder is to be in: its own, else the folder's last, else `arena.project` (by its id),
/// else on a host that of the window's computer.
pub fn kept_or_set(app: &crate::app::App, session: &str, folder: &str) -> Option<Chosen> {
    remembered(&app.paths.data, session, folder).or_else(|| {
        let set = app.settings.string(&ca_settings::schema::ARENA_PROJECT).map(|id| id.trim().to_string());
        let id = set.filter(|id| !id.is_empty()).or_else(crate::remote_face::given_project)?;
        Some(Chosen { name: id.clone(), id })
    })
}

/// A project kept for the session, or set, may be gone (deleted on the web), mistyped or named instead of given by its
/// id: Arena is asked for the person's projects at the start, and Arena's models are held, with what is wrong said,
/// when it lists some and none of that id. A message waits for the answer [`CHECK_WAIT`] at most ([`settled`]); an
/// Arena that does not answer, was silent a moment ago or lists none leaves the project as it is, as before.
fn check(p: &mut Prepared, c: Chosen) {
    let (Some(arena), Ok(rt)) = (p.project.arena.clone(), tokio::runtime::Handle::try_current()) else { return };
    if arena.silent() {
        return;
    }
    let gateway = p.agent.gateway.clone();
    let (made, now) = (p.project.made.clone(), p.project.made.load(std::sync::atomic::Ordering::SeqCst));
    let (done, checked) = tokio::sync::watch::channel(false);
    p.project.checked = Some(checked);
    rt.spawn(async move {
        let said = arena.within(CHECK_WAIT, arena.projects(None)).await;
        if made.load(std::sync::atomic::Ordering::SeqCst) == now
            && let Some(Ok(listed)) = said
            && let Some(why) = not_listed(&c, &listed.projects)
        {
            gateway.hold(Some(why));
        }
        let _ = done.send(true);
    });
}

/// Why a project is none of these (the person's, as Arena lists them), or none when it is one.
fn not_listed(c: &Chosen, listed: &[ca_arena::projects::Project]) -> Option<String> {
    if listed.is_empty() || listed.iter().any(|x| x.id == c.id) {
        return None;
    }
    let named = listed
        .iter()
        .find(|x| x.name.eq_ignore_ascii_case(&c.id))
        .map(|x| format!(" (it is the name of the project {}, whose id is {})", x.name, x.id))
        .unwrap_or_else(|| " (deleted, or never yours)".into());
    Some(format!("{} is not the id of one of your Farzan projects in Arena{named}. {NEEDED}", c.id))
}

/// Waits for Arena's word on the session's project, when it is asked (see [`check`]): [`CHECK_WAIT`] at most, after
/// which the project stands as it is.
pub async fn settled(p: &Prepared) {
    let Some(mut checked) = p.project.checked.clone() else { return };
    let _ = tokio::time::timeout(CHECK_WAIT, checked.wait_for(|done| *done)).await;
}

/// The same for work that is no session (a review of a pull request): Arena's models held on `gateway` unless the
/// folder has a project, or needs none. Arena is waited for [`CHECK_WAIT`] at most, and one that does not answer
/// leaves it as it is known here.
pub async fn hold_alone(app: &crate::app::App, gateway: &ca_llm::Gateway, folder: &str) {
    if !needed(app) {
        return;
    }
    let arena = app.arena().ok();
    let why = match (kept_or_set(app, "", folder), arena) {
        (Some(c), Some(arena)) => match arena.within(CHECK_WAIT, arena.projects(None)).await {
            Some(Ok(listed)) => not_listed(&c, &listed.projects),
            _ => None,
        },
        (Some(_), None) => None,
        (None, Some(arena)) => {
            let file = ca_arena::Kept::file(&app.paths.servers_dir(), arena.base());
            let known = arena.within(CHECK_WAIT, arena.capabilities_kept(&file)).await;
            let without = known.is_some_and(|k| {
                k.is_ok_and(|c| {
                    !matches!(c.state(ca_arena::Feature::Projects), ca_arena::State::On | ca_arena::State::Unknown(_))
                })
            });
            (!without).then(|| NEEDED.to_string())
        }
        (None, None) => Some(NEEDED.to_string()),
    };
    gateway.hold(why);
}

/// Whether a session on `model` is on Arena's models (not one of the person's own providers').
pub fn on_arenas_models(gateway: &ca_llm::Gateway, model: &str) -> bool {
    gateway.has_arena()
        && !crate::remote_way::there::providers_alone()
        && !gateway.providers().any(|pr| model.strip_prefix(pr.name.as_str()).is_some_and(|m| m.starts_with(':')))
}

/// The session's project from now on: Arena's models held while it needs one and has none, its chat made in it.
fn set(p: &mut Prepared, chosen: Option<Chosen>) {
    p.project.made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    p.agent.gateway.hold((p.project.needed && chosen.is_none()).then(|| NEEDED.to_string()));
    if let Some(sync) = &p.sync {
        sync.put_in_on_make(chosen.as_ref().map(|c| c.id.clone()));
    }
    p.agent.tags.retain(|t| !t.starts_with("project:"));
    if let Some(c) = &chosen {
        p.agent.tags.push(format!("project:{}", c.id));
    }
    p.project.chosen = chosen;
}

/// Why the session's next message is not sent: it is on Arena's models and needs a project it has not.
pub fn refusal(p: &Prepared) -> Option<String> {
    // A provider's app is the person's own source, not Arena's models: the project rule is not its.
    let providers = p.agent.gateway.providers().map(|g| g.name.as_str());
    if p.agent.apps.source(&p.agent.model, providers).is_some() {
        return None;
    }
    p.agent.gateway.held_for(&p.agent.model)
}

/// Arena, to list and make projects with: the chat sync's, else the session's own.
fn arena_of(p: &Prepared) -> Option<ca_arena::ArenaClient> {
    p.sync.as_ref().map(|s| s.arena().clone()).or_else(|| p.project.arena.clone())
}

/// One of the project's functions, called in Arena.
pub struct ProjectTool {
    sync: Arc<ChatSync>,
    name: &'static str,
}

fn def_of(name: &str) -> ToolDef {
    let (description, parameters) = match name {
        "project_plan" => (
            "The project's plan as it is now: its goals with their states and tasks, by id.",
            json!({"type": "object", "properties": {}}),
        ),
        "project_goal" => (
            "Adds a goal of the project (no id), or changes one (its id): its title, state, description, due date. Keep each goal to an aim the person set out.",
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "The goal's id, to change it; leave out to add one."},
                "title": {"type": "string", "description": "What it is, in a line (1 to 200 characters)."},
                "status": {"type": "string", "enum": ["planned", "doing", "done", "dropped"]},
                "description": {"type": "string", "description": "More on it: what done means, how it is checked."},
                "due": {"type": "string", "description": "When it is due, 2026-12-31."}
            }}),
        ),
        _ => (
            "Adds a task of the project (no id), under a goal or not, or changes one (its id): its title, its goal, done or not.",
            json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "The task's id, to change it; leave out to add one."},
                "title": {"type": "string", "description": "What to do, in a line (1 to 300 characters)."},
                "goal": {"type": "string", "description": "The id of the goal it is part of."},
                "done": {"type": "boolean", "description": "true when it is done; false when it is not after all."}
            }}),
        ),
    };
    ToolDef { name: name.into(), description: description.into(), parameters }
}

/// What a call of one of the project's functions is: reading its plan only reads; adding or changing a goal or a task
/// changes what the project's people share, so it asks as a server's tool that writes does (not in auto-edit, which
/// spares only file edits) and is refused in plan mode.
fn kind_of(name: &str) -> Kind {
    if name == "project_plan" { Kind::Read } else { Kind::Shell }
}

/// What a call is about, as its question says it: the goal's or task's title (its id when it has none given), and the
/// state or done it is given.
fn subject_of(a: &Value) -> String {
    let s = |k: &str| a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let what = s("title").map(str::to_string).or_else(|| s("id").map(|id| format!("#{id}"))).unwrap_or_default();
    let mut given: Vec<&str> = s("status").into_iter().collect();
    match a.get("done").and_then(Value::as_bool) {
        Some(true) => given.push("done"),
        Some(false) => given.push("not done"),
        None => {}
    }
    if given.is_empty() { what } else { format!("{what} ({})", given.join(", ")) }
}

#[async_trait::async_trait]
impl Tool for ProjectTool {
    fn def(&self) -> ToolDef {
        def_of(self.name)
    }
    fn kind(&self) -> Kind {
        kind_of(self.name)
    }
    fn subject(&self, a: &Value) -> String {
        subject_of(a)
    }
    fn group(&self) -> String {
        "Arena's project".into()
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let Some(chat) = self.sync.chat_id() else { return Output::error("This session has no chat in Arena yet.") };
        match self.sync.arena().project_call(&chat, self.name, &args).await {
            Ok((t, false)) => Output::ok(t),
            Ok((t, true)) => Output::error(t),
            Err(e) => Output::error(e.to_string()),
        }
    }
}

/// The project the session's chat is in: its tools offered and its instructions told (on an Arena that has them).
pub async fn take_up(p: &mut Prepared, said: bool) -> Option<Work> {
    let sync = p.sync.clone()?;
    let chat = sync.chat_id()?;
    let work = sync.arena().project_work(&chat).await.ok().flatten();
    p.agent.tools.retain(|t| t.group() != "Arena's project");
    // Those a small window holds back are in the listed ones.
    p.agent.deferred.retain(|t| t.group() != "Arena's project");
    crate::session::fit_tool_set(&mut p.agent, &mut p.held);
    if let Some(w) = &work {
        for f in &w.functions {
            let name: &'static str = match f.as_str() {
                "project_plan" => "project_plan",
                "project_goal" => "project_goal",
                "project_task" => "project_task",
                _ => continue,
            };
            p.agent.tools.push(Arc::new(ProjectTool { sync: sync.clone(), name }));
        }
        if said || !w.instructions.is_empty() {
            p.agent.note(format!("(Code Arena: {})", w.instructions));
        }
        p.agent.tags = vec![format!("chat:{chat}"), format!("project:{}", w.project.id)];
        // A chat Arena keeps in a project: the session is in it here too.
        if p.project.chosen.as_ref().is_none_or(|c| c.id != w.project.id) {
            let chosen = Chosen { id: w.project.id.clone(), name: w.project.name.clone() };
            remember(&p.project.data.clone(), &p.session.clone(), &p.folder.clone(), Some(&chosen));
            set(p, Some(chosen));
        }
    } else {
        p.agent.tags = vec![format!("chat:{chat}")];
        p.agent.tags.extend(p.project.chosen.as_ref().map(|c| format!("project:{}", c.id)));
    }
    work
}

/// `/project new NAME [: DESCRIPTION]`: a project of the person's in Arena with this repository in it, and this session
/// in it.
async fn make(p: &mut Prepared, arena: &ca_arena::ArenaClient, key: &str, words: &str) -> String {
    make_global(p, arena, key, words, false).await.unwrap_or_else(|e| e)
}

/// As `/project new`, and global when asked: what is said of it, or (as an error) why Arena did not make it.
pub async fn make_global(
    p: &mut Prepared,
    arena: &ca_arena::ArenaClient,
    key: &str,
    words: &str,
    global: bool,
) -> Result<String, String> {
    let (name, description) = match words.split_once(':') {
        Some((n, d)) => (n.trim(), Some(d.trim()).filter(|d| !d.is_empty())),
        None => (words, None),
    };
    let repo = ca_arena::projects::repository_of(key);
    let id = match arena
        .make_project_for(name, description, repo.as_ref().map(|(a, b)| (a.as_str(), b.as_str())), global)
        .await
    {
        Ok(id) => id,
        Err(e) => return Err(format!("Arena did not make it: {e}")),
    };
    let made = format!(
        "Made the project {name}{} in Arena.",
        repo.as_ref().map(|(path, _)| format!(" with {path} in it")).unwrap_or_default()
    );
    Ok(match put_in(p, Some((&id, name))).await {
        Ok(said) => format!("{made} {said}"),
        Err(e) => format!("{made} This session could not go in it: {e}"),
    })
}

/// A project as its page has it, in lines.
fn shown(v: &ca_arena::projects::ProjectView) -> String {
    let mut out = vec![format!(
        "{}{}{}",
        v.name,
        v.status.as_ref().map(|s| format!(" ({s})")).unwrap_or_default(),
        v.due_on.as_ref().map(|d| format!(", due {d}")).unwrap_or_default()
    )];
    if let Some(d) = v.description.as_ref().filter(|d| !d.is_empty()) {
        out.push(format!("  {d}"));
    }
    let repos: Vec<String> =
        v.repositories.iter().filter_map(|r| r.get("path").and_then(Value::as_str).map(str::to_string)).collect();
    if !repos.is_empty() {
        out.push(format!("  Repositories: {}", repos.join(", ")));
    }
    if !v.members.is_empty() {
        out.push(format!("  {} people in it, you as {}", v.members.len(), v.role.clone().unwrap_or_default()));
    }
    out.push(format!("  Goals ({}):", v.goals.len()));
    for g in &v.goals {
        let done = g.status.as_deref() == Some("done");
        out.push(format!("    {} {}", if done { "✓" } else { "○" }, g.title));
        for t in v.tasks.iter().filter(|t| t.goal_id.as_deref() == Some(g.id.as_str())) {
            out.push(task_line(t));
        }
    }
    let loose: Vec<String> = v.tasks.iter().filter(|t| t.goal_id.is_none()).map(task_line).collect();
    if !loose.is_empty() {
        out.push("  Tasks of no goal:".into());
        out.extend(loose);
    }
    out.join("\n")
}

fn task_line(t: &ca_arena::projects::ViewTask) -> String {
    format!(
        "      {} {}{}",
        if t.done { "✓" } else { "·" },
        t.title,
        t.assignee.as_ref().map(|a| format!(" ({a})")).unwrap_or_default()
    )
}

/// `/projects`, `/project`, `/project N|NAME`, `/project off`.
pub async fn command(name: &str, rest: &str, p: &mut Prepared) -> String {
    let Some(arena) = arena_of(p) else { return "Projects are Arena's: sign in to it first.".into() };
    let key = ca_memory::keys::project_key(p.agent.ctx.workspace.root());
    if name == "/project"
        && let Some(words) = rest.strip_prefix("new ").map(str::trim).filter(|w| !w.is_empty())
    {
        return make(p, &arena, &key, words).await;
    }
    let chat = p.sync.as_ref().and_then(|s| s.chat_id());
    if name == "/project" && rest == "show" {
        let id = match &chat {
            Some(chat) => match arena.project_work(chat).await {
                Ok(w) => w.map(|w| w.project.id),
                Err(e) => return e.to_string(),
            },
            None => p.project.chosen.as_ref().map(|c| c.id.clone()),
        };
        return match id {
            Some(id) => match arena.project_view(&id).await {
                Ok(v) => shown(&v),
                Err(e) => e.to_string(),
            },
            None => "This session is in no project: /projects lists them, /project new NAME makes one.".into(),
        };
    }
    let list = match arena.projects(Some(&key)).await {
        Ok(l) => l.projects,
        Err(e) => return e.to_string(),
    };
    if name == "/projects" || (name == "/project" && rest.is_empty()) {
        let current = match &chat {
            Some(c) => arena.project_work(c).await.ok().flatten().map(|w| w.project.name),
            None => None,
        }
        .or_else(|| p.project.chosen.as_ref().map(|c| c.name.clone()));
        let mut out = vec![match &current {
            Some(n) => format!("This session is in the project {n}."),
            None => "This session is in no project.".into(),
        }];
        for (i, pr) in list.iter().enumerate() {
            out.push(format!(
                "{:>3}. {}{}",
                i + 1,
                pr.name,
                pr.description.as_ref().map(|d| format!(": {d}")).unwrap_or_default()
            ));
        }
        out.push("/project N puts it in one; /project off in none.".into());
        return out.join("\n");
    }
    let chosen = if rest == "off" || rest == "none" {
        None
    } else {
        match rest.parse::<usize>() {
            Ok(n) if (1..=list.len()).contains(&n) => Some(list[n - 1].clone()),
            _ => match list.iter().find(|x| x.name.eq_ignore_ascii_case(rest)) {
                Some(x) => Some(x.clone()),
                None => return format!("No project {rest}: /projects lists them."),
            },
        }
    };
    put_in(p, chosen.as_ref().map(|c| (c.id.as_str(), c.name.as_str()))).await.unwrap_or_else(|e| e)
}

/// The session put in this project (its id and name), or in none, and its folder's next sessions with it: its chat
/// in Arena now, or made in it with its first message. What is said of it, or why it could not.
pub async fn put_in(p: &mut Prepared, chosen: Option<(&str, &str)>) -> Result<String, String> {
    let chosen = chosen.map(|(id, name)| Chosen { id: id.to_string(), name: name.to_string() });
    let chat = p.sync.as_ref().and_then(|s| s.chat_id());
    if let (Some(sync), Some(chat)) = (&p.sync, &chat) {
        sync.arena().move_chat(chat, chosen.as_ref().map(|c| c.id.as_str())).await.map_err(|e| e.to_string())?;
    }
    remember(&p.project.data.clone(), &p.session.clone(), &p.folder.clone(), chosen.as_ref());
    set(p, chosen.clone());
    let work = if chat.is_some() { take_up(p, true).await } else { None };
    Ok(match (chosen, work) {
        (None, _) if p.project.needed => {
            "This session is in no project now: Arena's models are asked nothing until it is in one (/projects).".into()
        }
        (None, _) => "This session is in no project now.".into(),
        (Some(c), Some(w)) if !w.functions.is_empty() => {
            format!(
                "This session is in {} now: the model keeps its goals and tasks ({}).",
                c.name,
                w.functions.join(", ")
            )
        }
        (Some(c), _) if chat.is_none() && p.sync.is_some() => {
            format!("This session is in {} now: its chat in Arena is made in it with the first message.", c.name)
        }
        (Some(c), _) => format!("This session is in {} now.", c.name),
    })
}

type Tools = Vec<Arc<dyn Tool>>;

/// The tools kept, and Arena's of other groups than these; Code Arena's own and other servers' are always kept.
fn outside_groups(tools: Tools, groups: &[String]) -> (Tools, Tools) {
    let (aside, keep): (Tools, Tools) =
        tools.into_iter().partition(|t| t.arena_tool().is_some_and(|g| !groups.contains(&g)));
    (keep, aside)
}

/// An assistant's tool groups: Arena's tools of other groups set aside (with `/tools`' own), the last assistant's put
/// back first; `None` puts them all back. How many were put back.
pub fn tool_groups(p: &mut Prepared, groups: Option<&Vec<String>>) -> usize {
    let names = std::mem::take(&mut p.assistant_off);
    let (back, keep): (Vec<_>, Vec<_>) = p.disabled.drain(..).partition(|t| names.contains(&t.def().name));
    p.disabled = keep;
    let n = back.len();
    p.agent.tools.extend(back);
    if let Some(groups) = groups {
        set_aside(p, groups);
    }
    // One set aside is not taken for one the model loaded when it is put back.
    crate::session::fit_tool_set(&mut p.agent, &mut p.held);
    n
}

fn set_aside(p: &mut Prepared, groups: &[String]) {
    let (tools, aside) = outside_groups(std::mem::take(&mut p.agent.tools), groups);
    p.agent.tools = tools;
    let (deferred, aside_later) = outside_groups(std::mem::take(&mut p.agent.deferred), groups);
    p.agent.deferred = deferred;
    for t in aside.into_iter().chain(aside_later) {
        p.assistant_off.push(t.def().name);
        p.disabled.push(t);
    }
}

/// `/assistant`: the person's assistants; `/assistant N|NAME` works as one (its instructions, model, thinking and
/// skills) from the next message; `/assistant off` as Code Arena's own again.
pub async fn assistant(rest: &str, p: &mut Prepared) -> String {
    let Some(sync) = p.sync.clone() else { return "Assistants are Arena's: sign in to it first.".into() };
    let list = match sync.arena().assistants().await {
        Ok(l) => l,
        Err(e) => return e.to_string(),
    };
    if rest.is_empty() {
        if list.is_empty() {
            return "You have no assistants in Arena (Chat → Assistants makes one).".into();
        }
        let mut out: Vec<String> = list
            .iter()
            .enumerate()
            .map(|(i, a)| {
                format!(
                    "{:>3}. {}{}",
                    i + 1,
                    a.name,
                    a.description.as_ref().map(|d| format!(": {d}")).unwrap_or_default()
                )
            })
            .collect();
        out.push("/assistant N works as one; /assistant off as Code Arena's own.".into());
        return out.join("\n");
    }
    if rest == "off" || rest == "none" {
        return own_again(p);
    }
    let chosen = match rest.parse::<usize>() {
        Ok(n) if (1..=list.len()).contains(&n) => list[n - 1].clone(),
        _ => match list.iter().find(|a| a.name.eq_ignore_ascii_case(rest)) {
            Some(a) => a.clone(),
            None => return format!("No assistant {rest}: /assistant lists them."),
        },
    };
    work_as(p, &sync, &chosen)
}

/// Code Arena's own again, with all of Arena's tools an assistant set aside: what is said of it.
pub fn own_again(p: &mut Prepared) -> String {
    let back = tool_groups(p, None);
    p.agent.note("(Code Arena: the person stopped the assistant: work as Code Arena's own from now on.)".into());
    if back > 0 {
        format!("Working as Code Arena's own again, with all of Arena's tools ({back} back).")
    } else {
        "Working as Code Arena's own again.".into()
    }
}

/// The session works as this assistant from the next message (its instructions, tools, model, thinking and
/// skills): what is said of it.
pub fn work_as(p: &mut Prepared, sync: &ca_sync::ChatSync, chosen: &ca_arena::projects::Assistant) -> String {
    let mut said = vec![format!("Working as {}.", chosen.name)];
    if let Some(groups) = &chosen.tools {
        tool_groups(p, Some(groups));
        said.push(if groups.is_empty() {
            "It uses none of Arena's tools.".to_string()
        } else {
            format!("Arena's tools it uses: {}.", groups.join(", "))
        });
    } else {
        tool_groups(p, None);
    }
    if let Some(m) = chosen.model.clone().filter(|m| !m.is_empty()) {
        p.agent.model = m.clone();
        p.defaulted = false;
        sync.set_model(&m);
        said.push(format!("The model is {m}."));
    }
    if let Some(t) = chosen.thinking.clone().filter(|t| !t.is_empty()) {
        p.agent.thinking = ca_llm::Thinking::parse(&t);
        crate::session::fit_unreached(p);
    }
    let skills: Vec<String> = match &chosen.skills {
        Some(Value::Array(a)) => {
            a.iter().filter_map(|x| x.as_str().or_else(|| x["name"].as_str())).map(str::to_string).collect()
        }
        _ => vec![],
    };
    p.agent.note(format!(
        "(Code Arena: from now on, work as the person's assistant \"{}\".{}{})",
        chosen.name,
        chosen.instructions.as_ref().map(|i| format!(" Its instructions:\n{i}\n")).unwrap_or_default(),
        if skills.is_empty() {
            String::new()
        } else {
            format!(" The skills it uses: {} (load them with skill).", skills.join(", "))
        }
    ));
    said.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_picked_is_the_sessions_and_its_folders_next_and_none_forgets_both() {
        let d = tempfile::tempdir().expect("temp");
        let pay = Chosen { id: "p-1".into(), name: "Payments".into() };
        assert_eq!(remembered(d.path(), "s1", "/w"), None);
        remember(d.path(), "s1", "/w", Some(&pay));
        assert_eq!(remembered(d.path(), "s1", "/w"), Some(pay.clone()));
        assert_eq!(remembered(d.path(), "s2", "/w"), Some(pay.clone()), "the folder's next session");
        assert_eq!(remembered(d.path(), "s2", "/other"), None);
        let docs = Chosen { id: "p-2".into(), name: "Docs".into() };
        remember(d.path(), "s2", "/w", Some(&docs));
        assert_eq!(remembered(d.path(), "s1", "/w"), Some(pay), "a session keeps its own");
        assert_eq!(of_session(d.path(), "s3"), None);
        remember(d.path(), "s2", "/w", None);
        assert_eq!(remembered(d.path(), "s2", "/w"), None);
    }

    struct Fake(&'static str, Option<&'static str>);
    #[async_trait::async_trait]
    impl Tool for Fake {
        fn def(&self) -> ToolDef {
            ToolDef { name: self.0.into(), description: String::new(), parameters: json!({}) }
        }
        fn kind(&self) -> Kind {
            Kind::Read
        }
        fn subject(&self, _args: &Value) -> String {
            String::new()
        }
        async fn run(&self, _args: Value, _ctx: &Context) -> Output {
            Output::ok("")
        }
        fn arena_tool(&self) -> Option<String> {
            self.1.map(str::to_string)
        }
    }

    #[test]
    fn the_projects_and_the_checklists_writes_ask_and_plan_mode_refuses_them_and_reading_does_neither() {
        use ca_agent::policy::Policy;
        use ca_agent::{Decision, Mode, Rules};
        let arena = ca_arena::ArenaClient::new("http://127.0.0.1:9", None, None).expect("arena");
        let store = Arc::new(std::sync::Mutex::new(ca_session::Store::in_memory().expect("store")));
        let notice: ca_sync::Notice = Arc::new(|_, _| {});
        let sync = ChatSync::new(arena, store, "s".into(), "/w".into(), None, "m".into(), notice);
        let tool = |name| ProjectTool { sync: sync.clone(), name };
        let tick = crate::checklist::CheckTool { sync: sync.clone() };
        let task = json!({"id": "t7", "done": true});
        let decide = |mode, t: &dyn Tool, args: &Value| {
            Policy::new(mode, Rules::default()).decide(&t.def().name, t.kind(), &t.subject(args))
        };
        for writes in [&tool("project_goal") as &dyn Tool, &tool("project_task"), &tick] {
            let name = writes.def().name;
            assert_eq!(decide(Mode::Ask, writes, &task), Decision::Ask, "{name}");
            assert_eq!(decide(Mode::AutoEdit, writes, &task), Decision::Ask, "{name}: no file edit");
            assert!(matches!(decide(Mode::Plan, writes, &task), Decision::Refuse(_)), "{name}");
            assert_eq!(decide(Mode::Yolo, writes, &task), Decision::Run, "{name}");
        }
        let plan = tool("project_plan");
        assert_eq!(plan.kind(), Kind::Read);
        assert_eq!(decide(Mode::Plan, &plan, &json!({})), Decision::Run, "reading the plan stays a read");
        assert_eq!(tool("project_task").subject(&task), "#t7 (done)");
        assert_eq!(subject_of(&json!({"title": "Ship it", "status": "doing"})), "Ship it (doing)");
        let title = ca_agent::policy::title("project_task", tool("project_task").kind());
        assert_eq!(title, "Allow project_task to run with these arguments?");
    }

    #[test]
    fn an_assistants_groups_keep_its_arena_tools_and_all_others() {
        let tools: Tools = vec![
            Arc::new(Fake("read_file", None)),
            Arc::new(Fake("mcp__arena__web_search", Some("web"))),
            Arc::new(Fake("mcp__arena__run_python", Some("python"))),
            Arc::new(Fake("mcp__mine__thing", None)),
        ];
        let (keep, aside) = outside_groups(tools, &["web".to_string()]);
        let names = |t: &Tools| t.iter().map(|x| x.def().name).collect::<Vec<_>>();
        assert_eq!(names(&keep), ["read_file", "mcp__arena__web_search", "mcp__mine__thing"]);
        assert_eq!(names(&aside), ["mcp__arena__run_python"]);
        let (keep, aside) = outside_groups(keep, &[]);
        assert_eq!(
            (names(&keep), names(&aside)),
            (vec!["read_file".to_string(), "mcp__mine__thing".to_string()], vec!["mcp__arena__web_search".to_string()])
        );
        assert_eq!(
            ca_arena::projects::repository_of("gitlab.corp/payments/api"),
            Some(("payments/api".into(), "gitlab.corp".into()))
        );
        assert_eq!(ca_arena::projects::repository_of("local/abc123"), None);
    }
}
