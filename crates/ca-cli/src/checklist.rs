//! Checklists in a session: `/checklist` turns one of the person's (or the repository's) on in the session's chat in
//! Arena, the model goes through it and ticks each item with `checklist_check`, and the web chat shows the same ticks.

use std::sync::Arc;

use ca_arena::checklists::{self, Checklist, INSTRUCTIONS, Run};
use ca_llm::ToolDef;
use ca_sync::ChatSync;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::session::Prepared;

/// `checklist_check`: the model ticks an item of the checklist on in this session.
pub struct CheckTool {
    pub sync: Arc<ChatSync>,
}

#[async_trait::async_trait]
impl Tool for CheckTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "checklist_check".into(),
            description: "Ticks an item of the checklist the person turned on in this session (or takes the tick back), with how it was done or checked.".into(),
            parameters: json!({"type": "object", "properties": {
                "item": {"type": "integer", "description": "The item's number (1 is the first)."},
                "done": {"type": "boolean", "description": "false takes the tick back (default true)."},
                "note": {"type": "string", "description": "How it was done or checked, or why it does not apply: short, concrete."}
            }, "required": ["item", "note"]}),
        }
    }
    /// A tick changes the chat's run in Arena, which the web chat shows: it asks as a server's tool that writes does,
    /// and is refused in plan mode.
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    fn subject(&self, args: &Value) -> String {
        let item = args.get("item").and_then(Value::as_u64).unwrap_or(0);
        let done = if args.get("done").and_then(Value::as_bool) == Some(false) { "untick" } else { "tick" };
        format!("{done} item {item}")
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let Some(chat) = self.sync.chat_id() else {
            return Output::error("No checklist is on in this session (the person turns one on with /checklist).");
        };
        let item = args.get("item").and_then(Value::as_u64).unwrap_or(0) as u32;
        let done = args.get("done").and_then(Value::as_bool) != Some(false);
        let note = args.get("note").and_then(Value::as_str);
        match self.sync.arena().tick(&chat, item, done, note, "model").await {
            Ok(Some(run)) => {
                keep(&ctx.plan, Some(&run));
                Output::ok(run.text())
            }
            Ok(None) => {
                keep(&ctx.plan, None);
                Output::error("No checklist is on in this session (the person turns one on with /checklist).")
            }
            Err(e) => Output::error(e.to_string()),
        }
    }
}

/// What Arena said of the checklist on, kept beside the plan: the model's reminders, its compactions and the bars
/// read it there (none: it is off).
pub fn keep(book: &ca_tools::plan::PlanBook, run: Option<&Run>) {
    book.set_checklist(run.map(|r| {
        ca_tools::plan::Checklist {
            name: r.name.clone(),
            items: r
                .items
                .iter()
                .map(|i| ca_tools::plan::ChecklistItem { number: i.number, text: i.text.clone(), done: i.done })
                .collect(),
        }
    }));
}

fn pick<'a>(lists: &'a [Checklist], which: &str) -> Option<&'a Checklist> {
    match which.parse::<usize>() {
        Ok(n) if (1..=lists.len()).contains(&n) => lists.get(n - 1),
        _ => lists.iter().find(|c| c.name.eq_ignore_ascii_case(which)),
    }
}

/// `/checklist`: none, the one on and the person's checklists; `NAME` or `N` turns one on; `off`; `tick N`, `untick N`;
/// `new NAME: item; item`, `edit N: item; item`, `delete N` (on an Arena that has them). The text to show.
pub async fn command(rest: &str, p: &mut Prepared) -> String {
    let Some(sync) = p.sync.clone() else {
        return SIGN_IN.into();
    };
    let arena = sync.arena().clone();
    let root = p.agent.ctx.workspace.root().to_path_buf();
    let (word, more) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    let result: Result<String, String> = async {
        let e = |e: ca_arena::ArenaError| e.to_string();
        match word.to_ascii_lowercase().as_str() {
            "" => {
                let lists = arena.checklists().await.map_err(e)?;
                let on = match sync.chat_id() {
                    Some(c) => arena.checklist_run(&c).await.map_err(e)?,
                    None => None,
                };
                let repo = checklists::repo_checklists(&root);
                let mut t = match on {
                    Some(r) => r.text(),
                    None => "No checklist is on in this session.".into(),
                };
                if lists.is_empty() {
                    t.push_str("\nYou have no checklists yet: /checklist new NAME: an item; another (or Arena's Workspace → Checklists).");
                } else {
                    let names: Vec<String> = lists.iter().enumerate().map(|(i, c)| format!("{}. {}", i + 1, c.name)).collect();
                    t.push_str(&format!("\nYours: {} (/checklist N or NAME turns one on; edit N: items; delete N).", names.join(", ")));
                }
                if !repo.is_empty() {
                    let names: Vec<&str> = repo.iter().map(|c| c.name.as_str()).collect();
                    t.push_str(&format!("\nThe repository's (.code-arena/checklists): {} (/checklist NAME turns one on).", names.join(", ")));
                }
                Ok(t)
            }
            "off" => {
                if let Some(c) = sync.chat_id() {
                    arena.stop_checklist(&c).await.map_err(e)?;
                }
                keep(&p.agent.ctx.plan, None);
                Ok("The checklist is off.".into())
            }
            w @ ("tick" | "untick") => {
                let n: u32 = more.parse().map_err(|_| format!("/checklist {w} N: the item's number."))?;
                let chat = sync.chat_id().ok_or("No checklist is on in this session.")?;
                let run = arena.tick(&chat, n, w == "tick", None, "person").await.map_err(e)?;
                keep(&p.agent.ctx.plan, run.as_ref());
                match run {
                    Some(r) => Ok(r.text()),
                    None => Err("No checklist is on in this session.".into()),
                }
            }
            "new" => {
                let (name, items) = checklists::split_list(more).ok_or("/checklist new NAME: an item; another; a third")?;
                arena.save_checklist(None, &name, &items).await.map_err(e)?;
                Ok(format!("Your checklist {name} is kept in Arena ({} items): /checklist {name} turns it on.", items.len()))
            }
            "edit" => {
                let (which, items) = checklists::split_list(more).ok_or("/checklist edit N: an item; another")?;
                let lists = arena.checklists().await.map_err(e)?;
                let c = pick(&lists, &which).ok_or(format!("You have no checklist {which}: /checklist lists yours."))?;
                arena.save_checklist(Some(&c.id), &c.name, &items).await.map_err(e)?;
                Ok(format!("{} has {} items now.", c.name, items.len()))
            }
            "delete" => {
                let lists = arena.checklists().await.map_err(e)?;
                let c = pick(&lists, more).ok_or(format!("You have no checklist {more}: /checklist lists yours."))?;
                arena.delete_checklist(&c.id).await.map_err(e)?;
                Ok(format!("{} is deleted.", c.name))
            }
            _ => {
                let which = rest.trim();
                let lists = arena.checklists().await.map_err(e)?;
                let chosen: Checklist = match pick(&lists, which) {
                    Some(c) => c.clone(),
                    None => repo_as_mine(&arena, &lists, &root, which).await?,
                };
                let run = turn_on(p, &chosen.id).await?;
                Ok(format!("{}\nThe model goes through it, and ticks each item as it does it.", run.text()))
            }
        }
    }
    .await;
    match result {
        Ok(t) | Err(t) => t,
    }
}

/// Why there are no checklists: the session is not kept in Arena.
pub const SIGN_IN: &str =
    "Checklists are kept in Arena: sign in to it first (code-arena login), so this session is kept in a chat there.";

/// The repository's checklist of that name, kept as one of the person's of that name (made, or its items made the
/// repository's), so that Arena can turn it on.
pub async fn repo_as_mine(
    arena: &ca_arena::ArenaClient,
    lists: &[Checklist],
    root: &std::path::Path,
    name: &str,
) -> Result<Checklist, String> {
    let repo = checklists::repo_checklists(root);
    let r = repo
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
        .ok_or(format!("You have no checklist named {name}: /checklist lists yours."))?;
    let id = lists.iter().find(|c| c.name.eq_ignore_ascii_case(&r.name)).map(|c| c.id.clone());
    arena.save_checklist(id.as_deref(), &r.name, &r.items).await.map_err(|e| e.to_string())
}

/// Turns one of the person's checklists on in the session's chat (made in Arena first, when the session has none
/// there yet), and tells the model what to do with it.
pub async fn turn_on(p: &mut Prepared, id: &str) -> Result<Run, String> {
    let sync = p.sync.clone().ok_or(SIGN_IN)?;
    let chat = sync
        .ensure_chat()
        .await
        .ok_or("This session has no chat in Arena yet: say something first, then turn the checklist on.")?;
    let run: Run =
        sync.arena().start_checklist(&chat, id).await.map_err(|e| e.to_string())?.ok_or("Arena did not turn it on.")?;
    keep(&p.agent.ctx.plan, Some(&run));
    p.agent.note(format!("(Code Arena: {INSTRUCTIONS})\n\n{}", run.text()));
    Ok(run)
}

/// A resumed session whose chat has a checklist on: the model is told again.
pub async fn remind(p: &mut Prepared) {
    let Some(sync) = p.sync.clone() else { return };
    let Some(chat) = sync.chat_id() else { return };
    if let Ok(Some(run)) = sync.arena().checklist_run(&chat).await {
        keep(&p.agent.ctx.plan, Some(&run));
        p.agent.note(format!("(Code Arena: {INSTRUCTIONS})\n\n{}", run.text()));
    }
}
