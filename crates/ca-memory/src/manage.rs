//! The model's own management of memory: `memory_edit` lists what is remembered with an id for each, and updates or
//! forgets an entry. One tool, three actions, to hold the size of the tool list.
//!
//! What the model may change, and no more: the memories it kept itself in this session (its Arena ids are noted when it
//! keeps them), the bullets of the project's `.remember/` files, and the lines of the memory files on this machine.
//! A memory of the project that is the person's own and not pinned may be changed too (a correction in a later
//! session). What is about the person, what is pinned and the company's are the person's: the answer
//! is "pinned or older: ask the person". An update in Arena keeps the new text first and forgets the old after (a
//! failed keep forgets nothing). An id is the thing it names: when the line changed since the list, the answer is
//! "changed, list again".
//!
//! Ids: an Arena id as it is; `L:<8 hex>` for a line of a file on this machine; `R:<file>:<8 hex>` for a bullet of
//! `.remember/<file>`; the hex is a hash of the entry's words.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::{Memory, local, project, typed};

/// The most entries a listing gives, and the most characters of each one's text.
const MOST: usize = 30;
const TEXT_CHARS: usize = 160;
/// The longest memory an update may make (the IDE's limit too).
const MAX_TEXT: usize = 500;
/// How long a call waits for Arena.
const LIMIT: Duration = Duration::from_secs(8);

pub const PINNED_OR_OLDER: &str =
    "pinned or older: ask the person (they change it with /memory, or in Memory in Arena).";
pub const CHANGED: &str =
    "changed, list again: that entry is not there as it was (memory_edit list gives the ids now).";

/// One remembered thing, as the listing shows it.
#[derive(Debug, Clone)]
struct Row {
    id: String,
    scope: String,
    kind: String,
    age: String,
    text: String,
}

pub(crate) struct MemoryEdit {
    pub memory: Arc<Memory>,
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn cut(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= TEXT_CHARS {
        t
    } else {
        format!("{}…", t.chars().take(TEXT_CHARS - 1).collect::<String>())
    }
}

impl Memory {
    /// Everything remembered, with ids: Arena's as it listed them, the files' lines, the bullets of `.remember/`.
    fn rows(&self) -> Vec<Row> {
        let today = self.today();
        let mut rows: Vec<Row> = Vec::new();
        if let Ok(st) = self.state.lock() {
            for m in &st.listed {
                let kind = if m.pinned { format!("{}, pinned", m.kind) } else { m.kind.clone() };
                rows.push(Row {
                    id: m.id.clone(),
                    scope: m.scope.clone(),
                    kind,
                    age: "-".into(),
                    text: m.text.clone(),
                });
            }
        }
        for (id, person, text) in self.files.with_ids() {
            let scope = if person { "person" } else { "project" };
            if rows.iter().any(|r| r.scope == scope && r.text == text) {
                continue;
            }
            rows.push(Row { id: format!("L:{id}"), scope: scope.into(), kind: "-".into(), age: "-".into(), text });
        }
        if self.project_memory() {
            for b in project::bullets(&self.root.join(project::FOLDER)) {
                let age = b.updated.as_deref().and_then(|u| typed::age_of(u, today)).unwrap_or_else(|| "-".into());
                rows.push(Row {
                    id: format!("R:{}:{}", b.file, b.id),
                    scope: "remember".into(),
                    kind: "-".into(),
                    age,
                    text: b.text,
                });
            }
        }
        rows
    }

    /// The listing the model reads: up to [`MOST`] entries, the ones that bear on `query` first when it is given.
    fn listing(&self, query: Option<&str>, scope: Option<&str>) -> String {
        let mut rows: Vec<Row> = self.rows().into_iter().filter(|r| scope.is_none_or(|s| r.scope == s)).collect();
        let total = rows.len();
        if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
            let texts: Vec<String> = rows.iter().map(|r| r.text.clone()).collect();
            let order = local::rank_texts(q, &texts, self.today());
            rows = order.into_iter().map(|i| rows[i].clone()).collect();
        }
        if rows.is_empty() {
            return "Nothing remembered matches.".into();
        }
        // The rows are a share of the window too: at most 4 times what a message's recall may carry.
        let room = self.limits().recall().saturating_mul(4);
        let mut body = String::new();
        let mut shown = 0;
        for r in rows.iter().take(MOST) {
            let row = format!("{} | {} | {} | {} | {}\n", r.id, r.scope, r.kind, r.age, cut(&r.text));
            if shown > 0 && body.len() + row.len() > room {
                break;
            }
            body.push_str(&row);
            shown += 1;
        }
        let of = if query.is_some() { rows.len() } else { total };
        let mut out = format!(
            "{shown} of {of} (id | scope | kind | age | text); change one with memory_edit update or forget and its id:\n"
        );
        out.push_str(&body);
        if shown < of {
            out.push_str(&format!("… {} more: narrow with query or scope.\n", of - shown));
        }
        out
    }

    /// Whether the model kept the memory `key` (`L:<hash>`) in this session.
    fn made_here(&self, key: &str) -> bool {
        self.state.lock().is_ok_and(|s| s.made.iter().any(|i| i == key))
    }

    fn note_made(&self, key: &str) {
        if let Ok(mut s) = self.state.lock()
            && !s.made.iter().any(|i| i == key)
        {
            s.made.push(key.to_string());
        }
    }

    /// An Arena memory the model may change: one it kept in this session, not pinned and not the company's.
    ///
    /// For the person (`person`): any of their own, pinned or not, but never the company's.
    fn changeable(&self, id: &str, person: bool) -> Result<ca_arena::memory::Memory, String> {
        let st = self.state.lock().map_err(|_| CHANGED.to_string())?;
        let Some(m) = st.listed.iter().find(|m| m.id == id).cloned() else { return Err(CHANGED.into()) };
        if person {
            return if m.scope == "company" || !m.mine {
                Err("That is the company's, or not yours: only Arena's admins change it.".into())
            } else if m.pinned {
                // A new memory cannot carry the pin: it is changed where it is pinned.
                Err("That is pinned, and a changed memory would lose its pin: change it in Memory in Arena.".into())
            } else {
                Ok(m)
            };
        }
        // The model's own of this session, or a memory of this project that is the person's own and not pinned (a
        // correction in a later session is the commonest one); what is about the person, pinned or the company's is not.
        let ours = st.made.iter().any(|i| i == id) || (m.scope == "project" && m.mine);
        if m.pinned || m.scope == "company" || !ours {
            return Err(PINNED_OR_OLDER.into());
        }
        Ok(m)
    }

    /// What Arena's memory is after `old` was replaced by `new` (or only forgotten): the session's list, its note of what
    /// the model kept, and the list kept for a start without Arena.
    fn replaced(&self, old: &str, new: Option<ca_arena::memory::Memory>) {
        if let Ok(mut st) = self.state.lock() {
            let at = st.listed.iter().position(|m| m.id == old);
            if let Some(at) = at {
                st.listed.remove(at);
            }
            st.made.retain(|i| i != old);
            // An id Arena gave back for a memory that was listed already is not one the model made.
            if let Some(n) = &new
                && !st.listed.iter().any(|m| m.id == n.id)
            {
                st.listed.insert(at.unwrap_or(0), n.clone());
                st.made.push(n.id.clone());
            }
        }
        let mut cache = local::Cache::read(&self.files.cache);
        if !cache.memories.is_empty() {
            cache.memories.retain(|m| m.id != old);
            if let Some(n) = new {
                cache.memories.insert(0, n);
            }
            cache.write(&self.files.cache);
        }
    }

    async fn update_in_arena(&self, id: &str, text: &str, person: bool) -> Result<String, String> {
        let m = self.changeable(id, person)?;
        let Some(arena) = self.arena().filter(|_| self.online()) else {
            return Err("Arena is not answering: nothing was changed.".into());
        };
        let project = (m.scope == "project").then(|| m.project.clone().unwrap_or_else(|| self.project_key.clone()));
        // The new text is kept first; only a kept new text lets the old one go.
        let kept =
            match tokio::time::timeout(LIMIT, arena.keep_memory(text, &m.scope, &m.kind, project.as_deref())).await {
                Ok(Ok(k)) => k,
                Ok(Err(e)) if ca_arena::memory::denied(&e) => {
                    self.deny();
                    return Err(crate::DENIED.into());
                }
                Ok(Err(e)) => return Err(format!("Arena did not keep the new text, so nothing was changed: {e}")),
                Err(_) => return Err("Arena did not answer in time, so nothing was changed.".into()),
            };
        if kept.id == id {
            return Ok("Already says that.".into());
        }
        let new_id = kept.id.clone();
        let forgot = tokio::time::timeout(LIMIT, arena.forget_memory(id)).await;
        match forgot {
            Ok(Ok(_)) => {
                self.replaced(id, Some(kept));
                Ok(format!("Updated in Arena (new id {new_id})."))
            }
            _ => {
                // Both are there now: the new one is the model's to change, the old one is told to the person.
                if let Ok(mut st) = self.state.lock()
                    && !st.listed.iter().any(|m| m.id == kept.id)
                {
                    st.listed.insert(0, kept);
                    st.made.push(new_id.clone());
                }
                Err(format!(
                    "Kept the new text (id {new_id}) but could not remove the old one ({id}): ask the person to forget it."
                ))
            }
        }
    }

    async fn forget_in_arena(&self, id: &str) -> Result<String, String> {
        let m = self.changeable(id, false)?;
        let Some(arena) = self.arena().filter(|_| self.online()) else {
            return Err("Arena is not answering: nothing was changed.".into());
        };
        match tokio::time::timeout(LIMIT, arena.forget_memory(id)).await {
            Ok(Ok(_)) => {
                self.replaced(id, None);
                Ok(format!("Forgot: {}", cut(&m.text)))
            }
            Ok(Err(e)) if ca_arena::memory::denied(&e) => {
                self.deny();
                Err(crate::DENIED.into())
            }
            Ok(Err(e)) => Err(format!("Arena did not forget it: {e}")),
            Err(_) => Err("Arena did not answer in time: nothing was changed.".into()),
        }
    }
}

impl Memory {
    /// The person's own change of one memory by its id (the IDE's `memory_update`): any of theirs, pinned or not, in
    /// Arena (the new text kept before the old is forgotten), in the files here, or in `.remember/`. Not the company's.
    pub async fn update_by_person(&self, id: &str, text: &str) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Say what it should read.".into());
        }
        if self.denied() {
            return Err(crate::DENIED.into());
        }
        if id.starts_with("R:") {
            let change = bullet_change(self, id, Some(text), false)?;
            local::write_atomic(&change.file, &change.after).map_err(|e| e.to_string())?;
            return Ok(format!("Updated: {}", cut(&change.old)));
        }
        if let Some(hash) = id.strip_prefix("L:") {
            return match self.files.rewrite_line(hash, Some(text)).map_err(|e| e.to_string())? {
                Some((_, old)) => Ok(format!("Updated: {}", cut(&old))),
                None => Err(CHANGED.into()),
            };
        }
        self.update_in_arena(id, text, true).await
    }
}

/// A change to a bullet of `.remember/`: its file's text after, and where. The checkpoint and the write are the caller's.
struct BulletChange {
    file: PathBuf,
    after: String,
    old: String,
}

fn bullet_change(m: &Memory, id: &str, new: Option<&str>, model: bool) -> Result<BulletChange, String> {
    if !m.project_memory() {
        return Err("The project's long memory is off (the setting memory.project): nothing was changed.".into());
    }
    let (file, hash) =
        id.strip_prefix("R:").and_then(|r| r.rsplit_once(':')).ok_or("That is not an id memory_edit list gave.")?;
    let path = project::file_of(&m.root, Some(file)).map_err(|_| CHANGED.to_string())?;
    // MEMORY.md's prose is the person's (the model's own notes are in the topic files).
    if model && path.file_name().is_some_and(|n| n == project::MAIN) {
        return Err(format!(
            "{} is the person's own text: ask them to change it (they edit it, or use /memory).",
            project::MAIN
        ));
    }
    let text = std::fs::read_to_string(&path).map_err(|_| CHANGED.to_string())?;
    let (mut after, old) = project::replace_bullet_in(&text, hash, new).ok_or_else(|| CHANGED.to_string())?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name != project::MAIN {
        after = typed::touch(&after, &name, None, m.today(), false);
    }
    Ok(BulletChange { file: path, after, old })
}

fn write_bullet(m: &Memory, change: BulletChange, ctx: &Context, mut o: Output, said: String) -> Output {
    ctx.checkpoints.before_write(&change.file, &ctx.owner);
    if let Err(e) = local::write_atomic(&change.file, &change.after) {
        return Output::error(e.to_string());
    }
    ctx.checkpoints.wrote(&change.file);
    o.wrote.push(change.file.clone());
    // MEMORY.md's index follows when it has one.
    let folder = m.root.join(project::FOLDER);
    let main = folder.join(project::MAIN);
    if change.file != main {
        let now = std::fs::read_to_string(&main).ok();
        if let Some(index) = typed::refreshed(&folder, now.as_deref(), false) {
            ctx.checkpoints.before_write(&main, &ctx.owner);
            if local::write_atomic(&main, &index).is_ok() {
                ctx.checkpoints.wrote(&main);
                o.wrote.push(main);
            }
        }
    }
    o.text = said;
    o
}

#[async_trait::async_trait]
impl Tool for MemoryEdit {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "memory_edit".into(),
            description: "Fix or remove a memory: list (what is remembered, an id each; query narrows it), update (id, text: its new words) or forget (id). What you kept in this session, the project's memories (not pinned), its .remember/ bullets and this machine's memory lines can be changed; what is about the person, pinned or the company's is theirs (they use /memory). If a memory is wrong or outdated, update it, do not add a second. Never secrets.".into(),
            parameters: json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["list", "update", "forget"]},
                "id": {"type": "string", "description": "An id from list (update, forget)."},
                "text": {"type": "string", "description": "update: the memory as it should read, one or two sentences."},
                "query": {"type": "string", "description": "list: words the memories bear on."},
                "scope": {"type": "string", "enum": ["person", "project", "company", "remember"], "description": "list: only this scope (remember: the project's .remember/ files)."}
            }, "required": ["action"]}),
        }
    }

    /// Changes memory, so it asks as an edit does (the tool's `list` too: one kind for the tool).
    fn kind(&self) -> Kind {
        Kind::Edit
    }

    fn subject(&self, a: &Value) -> String {
        format!("{} {}", s(a, "action").unwrap_or_default(), s(a, "id").unwrap_or_default()).trim().to_string()
    }

    async fn run(&self, a: Value, ctx: &Context) -> Output {
        let m = &self.memory;
        if m.denied() {
            return Output::error(crate::DENIED);
        }
        let action = s(&a, "action").unwrap_or_default();
        if action == "list" {
            return Output::ok(m.listing(s(&a, "query"), s(&a, "scope")));
        }
        if !matches!(action, "update" | "forget") {
            return Output::error("action is list, update or forget.");
        }
        let id = s(&a, "id").unwrap_or_default().trim();
        if id.is_empty() {
            return Output::error("Give the id memory_edit list showed.");
        }
        let text = s(&a, "text").unwrap_or_default().trim();
        if action == "update" {
            if text.is_empty() {
                return Output::error("Give the new text.");
            }
            if text.chars().count() > MAX_TEXT {
                return Output::error(format!("A memory is at most {MAX_TEXT} characters."));
            }
            if let Some(why) = crate::guard::refusal(text) {
                return Output::error(why);
            }
        }
        let new = (action == "update").then_some(text);
        if id.starts_with("R:") {
            return match bullet_change(m, id, new, true) {
                Ok(change) => {
                    let said = match new {
                        Some(_) => format!("Updated in {}.", ctx.workspace.display(&change.file)),
                        None => format!("Forgot: {}", cut(&change.old)),
                    };
                    write_bullet(m, change, ctx, Output::ok(""), said)
                }
                Err(e) => Output::error(e),
            };
        }
        if let Some(hash) = id.strip_prefix("L:") {
            // A line of a file here is the model's to change only when it kept that line in this session.
            if !m.made_here(id) {
                return Output::error(PINNED_OR_OLDER);
            }
            return match m.files.rewrite_line(hash, new) {
                Ok(Some((_, old))) => Output::ok(match new {
                    Some(t) => {
                        m.note_made(&format!("L:{}", local::id_of(t)));
                        "Updated on this machine.".to_string()
                    }
                    None => format!("Forgot: {}", cut(&old)),
                }),
                Ok(None) => Output::error(CHANGED),
                Err(e) => Output::error(e.to_string()),
            };
        }
        let done = match new {
            Some(t) => m.update_in_arena(id, t, false).await,
            None => m.forget_in_arena(id).await,
        };
        match done {
            Ok(t) => Output::ok(t),
            Err(e) => Output::error(e),
        }
    }
}
