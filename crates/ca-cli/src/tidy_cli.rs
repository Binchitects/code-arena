//! `code-arena memory compact|undo` and `code-arena skill compact|merge|undo`: the memory files and the skills made
//! smaller, with a preview first. Without `--apply` the plan is printed and nothing is changed; with it a backup is
//! made before the first change, and `undo ID` puts it back byte for byte. The plan is plain code (`ca_memory::tidy`,
//! `ca_agent::skill_tidy`); a model is asked only with `--summarise`, to shorten a long entry. With `--server` Arena
//! plans and applies it for its own memories or skills (an Arena without those routes says so).

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use ca_agent::skill_tidy as skills;
use ca_arena::compact as server;
use ca_core::tidy::{Kind, Plan};
use ca_llm::{Message, Request, Thinking};
use ca_memory::tidy as memory;

use crate::app::App;
use crate::ui::Ui;

/// The words the model is given to shorten an entry.
const SHORTEN: &str = "Shorten the text the person gives you to at most half its length. Keep every fact, name, number, path, command and placeholder such as {{name}} or ${SKILL_DIR}; drop only repetition and filler. Answer with the shortened text alone: no quotes, no preface.";

#[derive(Debug, clap::Subcommand)]
pub enum MemorySub {
    /// The memory files on this machine made smaller: exact repeats dropped, near repeats merged (their sources kept
    /// in the memory folder's provenance.json), long lines shortened with --summarise. A preview unless --apply; a
    /// backup is made first.
    Compact(CompactArgs),
    /// Puts back what a compaction's backup kept (the id `compact --apply` printed).
    Undo(UndoArgs),
}

#[derive(Debug, clap::Subcommand)]
pub enum SkillSub {
    /// Your skills and the project's made smaller: overlapping ones merged, repeated paragraphs taken out of bodies
    /// (the front matter and parameters are never touched), exact copies dropped. A preview unless --apply.
    Compact(CompactArgs),
    /// As compact, but only merging overlapping skills.
    Merge(CompactArgs),
    /// Puts back what a backup kept.
    Undo(UndoArgs),
}

#[derive(Debug, Clone, clap::Args)]
pub struct CompactArgs {
    /// Make the changes (after a backup). Without it nothing is changed.
    #[arg(long)]
    pub apply: bool,
    /// Memories: all, person or project here; with --server also tag:NAME, project:NAME or ids:A,B.
    #[arg(long, default_value = "all")]
    pub scope: String,
    /// Have a model shorten the long entries (the local model or the one you chose; it is asked only for these).
    #[arg(long)]
    pub summarise: bool,
    /// Make only these changes of the preview, by their numbers (1, 2, ...).
    #[arg(long, value_delimiter = ',', value_name = "N")]
    pub only: Vec<usize>,
    /// How alike two entries must be to be merged, 0 to 1 (memories: 0.75, skills: 0.55).
    #[arg(long, value_name = "X")]
    pub near: Option<f64>,
    /// Skills: also drop the ones not used for more than this many days (only those skills-usage.json knows).
    #[arg(long, value_name = "DAYS")]
    pub drop_unused: Option<i64>,
    /// Ask the Arena you are signed in to (its own memories or skills) instead of this machine's.
    #[arg(long)]
    pub server: bool,
    /// With --server: merge, shrink or both.
    #[arg(long, default_value = "both")]
    pub mode: String,
    /// With --server: at most this many entries.
    #[arg(long, value_name = "N")]
    pub max_items: Option<u32>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, clap::Args)]
pub struct UndoArgs {
    /// The backup's id.
    pub id: String,
    /// The backup is Arena's (made by compact --server --apply).
    #[arg(long)]
    pub server: bool,
}

fn said(kind: Kind) -> &'static str {
    kind.word()
}

/// The plan as text: each change numbered, then the totals.
pub fn render(plan: &Plan, ui: Ui) -> String {
    if plan.is_empty() {
        return "Nothing to compact.".to_string();
    }
    let mut out = Vec::new();
    for (i, c) in plan.changes.iter().enumerate() {
        out.push(format!(
            "{}. {} {}  {}",
            i + 1,
            ui.bold(said(c.kind)),
            c.ids.join(", "),
            ui.dim(&format!("(saves ~{} tokens)", c.saves))
        ));
        if let Some(k) = &c.keep {
            out.push(format!("     keeps {k}"));
        }
        match &c.into {
            Some(t) => {
                let shown: String = t.chars().take(300).collect();
                let more = if t.chars().count() > 300 { " ..." } else { "" };
                out.push(format!("     becomes: {}{more}", shown.replace('\n', " / ")));
            }
            None if c.kind == Kind::Summarise => out.push("     (no text yet: --summarise asks a model for it)".into()),
            None => {}
        }
        out.push(format!("     why: {}", c.reason));
    }
    out.push(format!(
        "{} changes: ~{} tokens before, ~{} after (saves ~{}).",
        plan.changes.len(),
        plan.before,
        plan.after,
        plan.before.saturating_sub(plan.after)
    ));
    out.join("\n")
}

/// The numbers of `--only` (counted from 1) as the plan's indexes; none when all are wanted. An error names a number
/// that is no change.
fn only(args: &CompactArgs, count: usize) -> anyhow::Result<Option<Vec<usize>>> {
    if args.only.is_empty() {
        return Ok(None);
    }
    if let Some(bad) = args.only.iter().find(|n| **n == 0 || **n > count) {
        bail!("--only {bad}: the preview has {count} changes, numbered from 1");
    }
    Ok(Some(args.only.iter().map(|n| n - 1).collect()))
}

/// A model's shortening of `text`, or none when it says nothing usable.
async fn shorten(app: &App, gateway: &ca_llm::Gateway, model: &str, text: &str) -> Option<String> {
    let _ = app;
    let request = Request {
        model: model.to_string(),
        messages: vec![Message::system(SHORTEN), Message::user(text.to_string())],
        thinking: Thinking::Off,
        max_tokens: Some(1_500),
        what: Some("summary"),
        ..Default::default()
    };
    let done = gateway.complete(&request, &mut ca_llm::Quiet).await.ok()?;
    let t = done.message.content.trim().to_string();
    (!t.is_empty()).then_some(t)
}

async fn model_of(app: &App, gateway: &ca_llm::Gateway) -> anyhow::Result<String> {
    if let Some(m) = app.settings.string(&ca_settings::schema::MODEL).filter(|m| !m.is_empty()) {
        return Ok(m);
    }
    let models = gateway.models().await.context("asking which models there are")?;
    models.into_iter().next().map(|m| m.id).context("no model to ask: choose one with agent.model")
}

fn here(cwd: Option<&Path>) -> anyhow::Result<PathBuf> {
    cwd.map_or_else(std::env::current_dir, |c| Ok(c.to_path_buf())).context("the current folder")
}

fn print_or_json<T: serde::Serialize>(json: bool, value: &T, text: String) {
    if json {
        println!("{}", serde_json::to_string(value).unwrap_or_default());
    } else {
        println!("{text}");
    }
}

/// What to say of an Arena that lacks the routes, or the error itself.
fn server_error(e: ca_arena::ArenaError, what: &str) -> anyhow::Result<i32> {
    if server::not_there(&e) {
        println!("This Arena cannot compact its {what} yet (it has no compact routes). Nothing was changed.");
        return Ok(3);
    }
    Err(e.into())
}

async fn on_server(app: &App, store: server::Store, args: &CompactArgs, mode: &str) -> anyhow::Result<i32> {
    let what = if store == server::Store::Memories { "memories" } else { "skills" };
    let scope = server::Scope::parse(&args.scope)
        .with_context(|| format!("--scope {}: all, tag:NAME, project:NAME or ids:A,B", args.scope))?;
    let mode = server::Mode::parse(mode).context("--mode: merge, shrink or both")?;
    let client = app.arena()?;
    let req = server::PreviewRequest { scope, mode, max_items: args.max_items };
    let preview = match client.compact_preview(store, &req).await {
        Ok(p) => p,
        Err(e) => return server_error(e, what),
    };
    if args.json && !args.apply {
        println!(
            "{}",
            serde_json::to_string(&serde_json::json!({
                "previewId": preview.preview_id, "expiresAt": preview.expires_at,
                "changes": preview.changes.iter().map(|c| serde_json::json!({
                    "kind": c.kind, "ids": c.ids, "into": c.into.as_ref().and_then(server::Into::get),
                    "reason": c.reason, "saves": c.saves.tokens})).collect::<Vec<_>>(),
                "totals": {"before": preview.totals.before, "after": preview.totals.after},
            }))?
        );
    } else {
        let plan = Plan {
            changes: preview
                .changes
                .iter()
                .map(|c| ca_core::tidy::Change {
                    kind: match c.kind.as_str() {
                        "merge" => Kind::Merge,
                        "drop" => Kind::Drop,
                        _ => Kind::Summarise,
                    },
                    ids: c.ids.clone(),
                    keep: None,
                    into: c.into.as_ref().and_then(server::Into::get).map(str::to_string),
                    reason: c.reason.clone(),
                    saves: c.saves.tokens.max(0) as u64,
                })
                .collect(),
            before: preview.totals.before.max(0) as u64,
            after: preview.totals.after.max(0) as u64,
        };
        println!("{}", render(&plan, app.ui));
    }
    if !args.apply {
        println!("{}", app.ui.dim("Nothing was changed. --apply makes these changes; Arena keeps a backup."));
        return Ok(0);
    }
    let chosen = only(args, preview.changes.len())?;
    match client.compact_apply(store, &preview.preview_id, chosen.as_deref()).await {
        Ok(a) => {
            println!(
                "Applied {} changes. Undo: code-arena {} undo {} --server",
                a.applied,
                if store == server::Store::Memories { "memory" } else { "skill" },
                a.backup_id
            );
            Ok(0)
        }
        Err(e) => server_error(e, what),
    }
}

async fn undo_on_server(app: &App, store: server::Store, id: &str) -> anyhow::Result<i32> {
    match app.arena()?.compact_undo(store, id).await {
        Ok(u) => {
            println!("Restored {} entries from {id}.", u.restored);
            Ok(0)
        }
        Err(e) => server_error(e, if store == server::Store::Memories { "memories" } else { "skills" }),
    }
}

pub async fn memory_command(app: &App, cwd: Option<&Path>, sub: MemorySub) -> anyhow::Result<i32> {
    match sub {
        MemorySub::Undo(u) if u.server => undo_on_server(app, server::Store::Memories, &u.id).await,
        MemorySub::Undo(u) => {
            let n = memory::undo(&app.paths.data, &u.id)?;
            println!("Restored {n} file(s) from {}.", u.id);
            Ok(0)
        }
        MemorySub::Compact(a) if a.server => on_server(app, server::Store::Memories, &a, &a.mode).await,
        MemorySub::Compact(a) => {
            let scope = memory::Scope::parse(&a.scope).context("--scope: all, person or project")?;
            let m = ca_memory::Memory::new(None, &here(cwd)?, &app.paths.config, &app.paths.data, app.home.as_deref());
            let o = memory::Options { scope, near: a.near.unwrap_or(0.75), ..memory::Options::default() };
            let all = memory::lines(&m.files, scope);
            let mut plan = memory::plan_lines(&all, &o);
            if a.summarise {
                let gateway = app.gateway()?;
                let model = model_of(app, &gateway).await?;
                for i in 0..plan.changes.len() {
                    if plan.changes[i].kind != Kind::Summarise || plan.changes[i].into.is_some() {
                        continue;
                    }
                    let Some(line) = all.iter().find(|l| plan.changes[i].ids.first() == Some(&l.id)) else { continue };
                    if let Some(t) = shorten(app, &gateway, &model, &line.text).await {
                        memory::set_summary(&mut plan, &all, i, &t);
                    }
                }
            }
            print_or_json(a.json, &plan, render(&plan, app.ui));
            if !a.apply {
                println!(
                    "{}",
                    app.ui.dim("Nothing was changed. --apply makes these changes (a backup is made first).")
                );
                return Ok(0);
            }
            let chosen = only(&a, plan.changes.len())?;
            let now = ca_agent::library::system_clock();
            let done = memory::apply(&m.files, &app.paths.data, &o, &plan, chosen.as_deref(), now)?;
            for s in &done.skipped {
                println!("skipped: {s}");
            }
            if done.backup.is_empty() {
                println!("Nothing was changed.");
            } else {
                println!("Applied {} changes. Undo: code-arena memory undo {}", done.applied, done.backup);
            }
            Ok(0)
        }
    }
}

pub async fn skill_command(app: &App, cwd: Option<&Path>, sub: SkillSub) -> anyhow::Result<i32> {
    let (a, merge_only) = match sub {
        SkillSub::Undo(u) if u.server => return undo_on_server(app, server::Store::Skills, &u.id).await,
        SkillSub::Undo(u) => {
            let n = skills::undo(&app.paths.data, &u.id)?;
            println!("Restored {n} skill folder(s) from {}.", u.id);
            return Ok(0);
        }
        SkillSub::Compact(a) => (a, false),
        SkillSub::Merge(a) => (a, true),
    };
    if a.server {
        let mode = if merge_only { "merge" } else { a.mode.as_str() };
        return on_server(app, server::Store::Skills, &a, mode).await;
    }
    let cwd = here(cwd)?;
    let root = ca_memory::project::root(&cwd);
    let sources = ca_agent::library::sources(&root, &app.paths.config, app.home.as_deref(), None, &app.agents());
    let usage = ca_agent::skill_record::read_usage(&ca_agent::skill_record::usage_path(&app.paths.data));
    let docs = skills::read_docs(&sources, &usage);
    let now = ca_agent::library::system_clock();
    let o = skills::Options {
        shrink: !merge_only,
        near: a.near.unwrap_or(0.55),
        drop_unused: if merge_only { None } else { a.drop_unused },
        ..skills::Options::default()
    };
    let mut plan = skills::plan(&docs, &o, now);
    if a.summarise && !merge_only {
        let gateway = app.gateway()?;
        let model = model_of(app, &gateway).await?;
        for i in 0..plan.changes.len() {
            if plan.changes[i].kind != Kind::Summarise || plan.changes[i].into.is_some() {
                continue;
            }
            let Some(d) = docs.iter().find(|d| plan.changes[i].ids.first() == Some(&d.name)) else { continue };
            let (_, body) = skills::split(&d.text);
            if let Some(t) = shorten(app, &gateway, &model, body).await {
                skills::set_summary(&mut plan, &docs, i, &t);
            }
        }
    }
    print_or_json(a.json, &plan, render(&plan, app.ui));
    if !a.apply {
        println!("{}", app.ui.dim("Nothing was changed. --apply makes these changes (a backup is made first)."));
        return Ok(0);
    }
    let chosen = only(&a, plan.changes.len())?;
    let done = skills::apply(&docs, &app.paths.data, &plan, chosen.as_deref(), now)?;
    for s in &done.skipped {
        println!("skipped: {s}");
    }
    if done.backup.is_empty() {
        println!("Nothing was changed.");
    } else {
        println!("Applied {} changes. Undo: code-arena skill undo {}", done.applied, done.backup);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_names_each_change_its_sources_text_reason_and_tokens() {
        let plan = Plan {
            changes: vec![ca_core::tidy::Change {
                kind: Kind::Merge,
                ids: vec!["L:a".into(), "L:b".into()],
                keep: None,
                into: Some("Run tests with nextest.".into()),
                reason: "2 lines about the same thing".into(),
                saves: 9,
            }],
            before: 30,
            after: 21,
        };
        let out = render(&plan, Ui::new(false, true));
        assert!(out.contains("1. merge L:a, L:b") || out.contains("1. merge L:a, L:b "), "{out}");
        assert!(out.contains("becomes: Run tests with nextest.") && out.contains("why: 2 lines about the same thing"));
        assert!(out.contains("saves ~9 tokens") && out.contains("~30 tokens before, ~21 after (saves ~9)"), "{out}");
        assert_eq!(render(&Plan::default(), Ui::new(false, true)), "Nothing to compact.");
    }

    #[test]
    fn only_counts_from_one_and_refuses_a_number_that_is_no_change() {
        let mut a = CompactArgs {
            apply: true,
            scope: "all".into(),
            summarise: false,
            only: vec![2],
            near: None,
            drop_unused: None,
            server: false,
            mode: "both".into(),
            max_items: None,
            json: false,
        };
        assert_eq!(only(&a, 3).expect("ok"), Some(vec![1]));
        a.only = vec![4];
        assert!(only(&a, 3).is_err());
        a.only = vec![0];
        assert!(only(&a, 3).is_err());
        a.only = vec![];
        assert_eq!(only(&a, 3).expect("all"), None);
    }

    #[test]
    fn an_arena_without_the_routes_is_said_and_no_crash() {
        let e = ca_arena::ArenaError::Status { status: 404, code: None, message: "not found".into() };
        assert_eq!(server_error(e, "memories").expect("said"), 3);
        let e = ca_arena::ArenaError::Status { status: 500, code: None, message: "boom".into() };
        assert!(server_error(e, "memories").is_err());
    }
}

#[derive(clap::Parser)]
struct MemoryWords {
    #[command(subcommand)]
    what: MemorySub,
}

#[derive(clap::Parser)]
struct SkillWords {
    #[command(subcommand)]
    what: SkillSub,
}

/// `memory compact|undo ...` is the tidying; anything else is the company's (share, shared, unshare).
pub async fn memory_words(app: &App, cwd: Option<&Path>, args: &[String]) -> anyhow::Result<i32> {
    if matches!(args.first().map(String::as_str), Some("compact" | "undo")) {
        let words = std::iter::once("memory".to_string()).chain(args.iter().cloned());
        return match <MemoryWords as clap::Parser>::try_parse_from(words) {
            Ok(w) => memory_command(app, cwd, w.what).await,
            Err(e) => {
                e.print()?;
                Ok(e.exit_code())
            }
        };
    }
    crate::company::command(app, cwd, args).await
}

/// `skill compact|merge|undo ...` is the tidying; `skill off|on|list NAME [--user]` the switch.
pub async fn skill_words(app: &App, cwd: Option<&Path>, args: &[String]) -> anyhow::Result<i32> {
    if matches!(args.first().map(String::as_str), Some("compact" | "merge" | "undo")) {
        let words = std::iter::once("skill".to_string()).chain(args.iter().cloned());
        return match <SkillWords as clap::Parser>::try_parse_from(words) {
            Ok(w) => skill_command(app, cwd, w.what).await,
            Err(e) => {
                e.print()?;
                Ok(e.exit_code())
            }
        };
    }
    let user = args.iter().any(|a| a == "--user");
    let mut rest = args.iter().filter(|a| *a != "--user");
    let Some(action) = rest.next() else { anyhow::bail!("skill: off NAME, on NAME, list, compact, merge or undo ID") };
    crate::account::skill_switch(app, cwd, action, rest.next().map(String::as_str), user).map(|()| 0)
}
