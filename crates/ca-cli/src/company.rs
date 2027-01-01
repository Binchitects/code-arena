//! The company's memory in the terminal: `code-arena memory` (what is remembered, with where each shared memory stands),
//! `memory share ID… [--tag T]`, `memory shared`, `memory unshare ID`; what a session reads of it; what `doctor` says.
//! The rules are `ca_memory::company`'s; the server is Arena's (and is not built yet when this is written: see
//! docs/company-memory.md).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, bail};
use ca_arena::ArenaClient;
use ca_arena::company_memory::{Mode, Policy};
use ca_memory::company::{self, Block, NOT_YET, Own, Switches};
use ca_settings::schema;

use crate::app::App;

/// How long a session's start waits for the company's memory.
const START_WAIT: Duration = Duration::from_secs(3);

pub fn switches(app: &App) -> Switches {
    Switches {
        share: app.settings.bool(&schema::MEMORY_COMPANY_SHARE),
        project: app.settings.bool(&schema::MEMORY_COMPANY_PROJECT),
        read: app.settings.bool(&schema::MEMORY_COMPANY_READ),
    }
}

/// What the session's prompt carries of the company's memory: none when reading is off, there is no Arena, Arena has no
/// company memory, its policy is off, or it did not answer in time (the cache, when it is fresh enough, is used).
pub async fn for_session(app: &App, arena: Option<&ArenaClient>, project: &str) -> Block {
    let Some(arena) = arena else { return Block::default() };
    if !switches(app).read || crate::bench::on() {
        return Block::default();
    }
    let fetched =
        tokio::time::timeout(START_WAIT, company::fetch(arena, &app.paths.data, project, company::TTL_SECS)).await;
    match fetched {
        Ok(Ok(got)) if got.mode.is_some_and(|m| m != Mode::Off) => {
            let budget = app.settings.integer(&schema::MEMORY_COMPANY_CHARS).max(0) as usize;
            company::block(&company::newest_first(got.items), budget)
        }
        _ => Block::default(),
    }
}

fn project_of(app: &App, cwd: &Path) -> (ca_memory::Memory, String) {
    let arena = if app.connection.signed_in() { app.arena().ok() } else { None };
    let m = ca_memory::Memory::new(arena, cwd, &app.paths.config, &app.paths.data, app.home.as_deref());
    let key = m.project_key.clone();
    (m, key)
}

const USAGE: &str = "code-arena memory [share ID… [--tag TAG]… | shared | unshare ID]";

/// `code-arena memory …`.
pub async fn command(app: &App, cwd: Option<&Path>, args: &[String]) -> anyhow::Result<i32> {
    let cwd = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let (m, project) = project_of(app, &cwd);
    let sw = switches(app);
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    let said = match sub {
        "" => list(app, &m, sw).await,
        "shared" => shared(&m).await,
        "share" => share(&m, sw, &project, rest).await?,
        "unshare" => unshare(&m, rest).await?,
        _ => bail!("{USAGE}"),
    };
    println!("{said}");
    Ok(0)
}

/// The arena and its policy, or why there is none.
async fn policy(m: &ca_memory::Memory) -> Result<(ArenaClient, Policy), String> {
    let Some(arena) = m.arena() else {
        return Err(
            "Not signed in to an Arena: the company's memory is Arena's (code-arena login --url https://YOUR-ARENA)."
                .into(),
        );
    };
    match arena.company_policy().await {
        Ok(Some(p)) => Ok((arena.clone(), p)),
        Ok(None) => Err(NOT_YET.into()),
        Err(e) => Err(format!("Arena did not give the company's policy: {e}")),
    }
}

async fn start(m: &ca_memory::Memory) {
    let _ = m.start(&|_| ()).await;
}

async fn list(app: &App, m: &ca_memory::Memory, sw: Switches) -> String {
    start(m).await;
    let states = match m.arena() {
        Some(a) => match a.company_mine().await {
            Ok(Some(mine)) => company::states_of(&mine),
            _ => Default::default(),
        },
        None => Default::default(),
    };
    let items = m.items();
    if items.is_empty() {
        return "Nothing is remembered yet.".into();
    }
    let mut out: Vec<String> = Vec::new();
    for i in &items {
        let id = i.id.clone().unwrap_or_default();
        let shared = states.get(&id).map(|s| format!(", shared: {}", s.name())).unwrap_or_default();
        let text: String = i.text.chars().take(200).collect();
        out.push(format!("  {id}  {text}  ({}{shared})", i.scope));
    }
    out.push(String::new());
    out.push(status_line(app, sw));
    out.join("\n")
}

/// One line on where sharing stands here, for the listing and `doctor`.
pub fn status_line(app: &App, sw: Switches) -> String {
    let _ = app;
    format!(
        "Company memory: sharing {}, this project {}, reading {} (memory.company.*).",
        if sw.share { "on" } else { "off" },
        if sw.project { "opted in" } else { "not opted in" },
        if sw.read { "on" } else { "off" }
    )
}

async fn shared(m: &ca_memory::Memory) -> String {
    let (arena, _) = match policy(m).await {
        Ok(p) => p,
        Err(e) => return e,
    };
    match arena.company_mine().await {
        Ok(Some(mine)) if mine.is_empty() => "You have shared nothing with the company.".into(),
        Ok(Some(mine)) => mine
            .iter()
            .map(|i| {
                let text: String = i.text.chars().take(160).collect();
                format!("  {}  {}  ({}, {})", i.id, text, i.scope, i.state.name())
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(None) => NOT_YET.into(),
        Err(e) => format!("Arena did not give your shared memories: {e}"),
    }
}

async fn share(m: &ca_memory::Memory, sw: Switches, project: &str, args: &[String]) -> anyhow::Result<String> {
    let (mut ids, mut tags) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--tag" => tags.push(it.next().context("--tag takes a tag")?.clone()),
            _ => ids.push(a.clone()),
        }
    }
    if ids.is_empty() {
        bail!("code-arena memory share ID… [--tag TAG]…: the ids `code-arena memory` lists.");
    }
    // Settings first: with sharing off nothing is asked of the server at all.
    if let Some(why) = company::switch_refusal(sw) {
        return Ok(why);
    }
    let (arena, policy) = match policy(m).await {
        Ok(p) => p,
        Err(e) => return Ok(e),
    };
    start(m).await;
    let items = m.items();
    let mut out = Vec::new();
    for id in &ids {
        let Some(i) = items.iter().find(|i| i.id.as_deref() == Some(id.as_str())) else {
            out.push(format!("{id}: no such memory (code-arena memory lists them)."));
            continue;
        };
        if !i.own {
            out.push(format!("{id}: not yours to share."));
            continue;
        }
        let own = Own { id: id.clone(), text: i.text.clone(), scope: i.scope.clone(), kind: i.kind.clone() };
        out.push(company::share_one(&arena, &policy, sw, &own, project, &tags).await);
    }
    Ok(out.join("\n"))
}

async fn unshare(m: &ca_memory::Memory, args: &[String]) -> anyhow::Result<String> {
    let [id] = args else { bail!("code-arena memory unshare ID: an id `memory shared` lists.") };
    let (arena, _) = match policy(m).await {
        Ok(p) => p,
        Err(e) => return Ok(e),
    };
    Ok(match arena.company_unshare(id).await {
        Ok(Some(true)) => format!("{id}: taken back."),
        Ok(Some(false)) => format!("{id}: none of yours has that id."),
        Ok(None) => NOT_YET.into(),
        Err(e) => format!("{id}: {e}"),
    })
}

/// What `doctor` says of the company's memory, beneath its Arena lines.
pub async fn doctor(app: &App, arena: &ArenaClient, project: &str) -> Vec<String> {
    let sw = switches(app);
    let mut out = vec![status_line(app, sw)];
    match arena.company_policy().await {
        Ok(Some(p)) => {
            out.push(format!(
                "policy: {}; scopes {}; you may {}share, your agents {}",
                p.mode.name(),
                if p.scopes.is_empty() { "none".into() } else { p.scopes.join(", ") },
                if p.you.share { "" } else { "not " },
                if p.you.agent_share { "may too" } else { "may not" }
            ));
            if p.mode != Mode::Off
                && let Ok(got) = company::fetch(arena, &app.paths.data, project, company::TTL_SECS).await
            {
                out.push(format!(
                    "approved items for this project: {}{}",
                    got.items.len(),
                    if got.cached { " (kept a short while on this machine)" } else { "" }
                ));
            }
            if let Ok(Some(mine)) = arena.company_mine().await {
                let count = |s: ca_arena::company_memory::State| mine.iter().filter(|m| m.state == s).count();
                use ca_arena::company_memory::State as S;
                out.push(format!(
                    "yours: {} private, {} proposed, {} approved, {} rejected",
                    count(S::Private),
                    count(S::Proposed),
                    count(S::Approved),
                    count(S::Rejected)
                ));
            }
        }
        Ok(None) => out.push(NOT_YET.to_string()),
        Err(e) => out.push(format!("policy could not be read: {e}")),
    }
    out.into_iter().map(|l| format!("  company   {l}")).collect()
}
