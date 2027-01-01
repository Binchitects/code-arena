//! What the agent remembers. Signed in to Arena: Arena's memory (the same as the web chat's): the person's for every
//! project, the project's by its repository's key, the company's; the session starts with its block (pinned, the
//! company's, the newest), and each message brings what matters to it. Without Arena (out of reach, not signed in):
//! the files on this machine, which go to Arena when it next answers. And the project's own long memory in the
//! repository (`.remember/`). An Arena that denies the person `feature.memory` gets nothing remembered or recalled.

pub mod auto;
pub mod company;
pub mod guard;
pub mod keys;
pub mod local;
mod manage;
pub mod project;
pub mod share;
pub mod tidy;
mod tools;
pub mod typed;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_arena::ArenaClient;
use ca_arena::memory::{self as am, Import};

pub use tools::tools;

/// How long one call waits for Arena: the model's own `recall` tool, a keep, a forget, the background fetch.
const LIMIT: Duration = Duration::from_secs(8);

/// How long a session's start waits for Arena (its files going there, and its memories): then it starts from what was
/// kept last time, and the answer, when it comes, is kept for the next start.
const LIMIT_START: Duration = Duration::from_secs(2);

/// How long the fetch that goes on after the start gave up waiting may take.
const LIMIT_BACKGROUND: Duration = Duration::from_secs(30);

/// How long the memory that comes with a person's message waits for Arena.
const LIMIT_MESSAGE: Duration = Duration::from_millis(1_500);

/// The most of Arena's note a prompt carries.
pub const NOTE_CHARS: usize = 4_000;

/// What the person, `/memory` and a tool are told when memory is denied.
pub const DENIED: &str = "Memory is off for you: Arena's admins have not given you feature.memory (Admin → Access). Nothing is remembered or recalled.";

/// How the memories found for a message start (as Arena says them).
pub const RECALL_HEADING: &str = "(Memories that may matter to this question; use them where they help. Memory is a hint from earlier work: if one names a file, function or flag, check that it still exists before relying on it:";

/// How the sections of `.remember/` found for a message start.
pub const SECTIONS_HEADING: &str = "(Sections of the project's .remember/ that may matter to this question; memory is a hint from earlier work, so check what it names before relying on it; read_file one for more:";

/// What the start says when it began from what Arena gave last time.
pub const CACHED: &str = "memory: cached (Arena did not answer in time; asked again for the next start)";

const MORE: &str = "More is remembered than is shown here: the memories that matter to each message of the person come with it, in Code Arena's note, and recall searches all of memory. Keep what a later session should know with remember.";

#[derive(Debug)]
struct State {
    /// Arena answered: memory is Arena's for this session (at the start, or later when it answered late).
    online: bool,
    denied: bool,
    /// The memories Arena gave (pinned first, newest first), or last time: `/memory` numbers them.
    listed: Vec<am::Memory>,
    /// What came with earlier messages (Arena's ids): not given again.
    given: Vec<String>,
    /// The files' lines and the sections of `.remember/` given: not given again.
    given_text: Vec<String>,
    /// The project's `.remember/` is read (the setting `memory.project`).
    project: bool,
    /// How long the last per-message recall took.
    took: Option<Duration>,
    /// What the settings and the window allow (`memory.indexChars`, `memory.recallChars`, `memory.recallCount`).
    limits: Limits,
    /// The day recall counts ages from, when it is not today's (what tests set).
    today: Option<chrono::NaiveDate>,
    /// The ids of Arena's memories the model's own tool kept in this session: the only ones it may change.
    made: Vec<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            online: false,
            denied: false,
            listed: Vec::new(),
            given: Vec::new(),
            given_text: Vec::new(),
            project: true,
            took: None,
            limits: Limits::default(),
            today: None,
            made: Vec::new(),
        }
    }
}

/// How much memory the prompt and each message may carry: the settings, and the model's window (in tokens; 0 while it
/// is not known, when the settings stand as they are).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub index_chars: usize,
    pub recall_chars: usize,
    pub recall_count: usize,
    pub window_tokens: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { index_chars: project::PROMPT_CHARS, recall_chars: 1_500, recall_count: 5, window_tokens: 0 }
    }
}

/// The characters one token of a window is taken to be, for the shares below (as the window's own estimate).
const CHARS_PER_TOKEN: f64 = 3.5;

impl Limits {
    /// A share (in thousandths) of the window, in characters.
    fn share(&self, per_thousand: u64) -> usize {
        (self.window_tokens as f64 * CHARS_PER_TOKEN * per_thousand as f64 / 1_000.0) as usize
    }

    /// What MEMORY.md may give the prompt: the setting, and at most a tenth of the window (the share never under 2,000).
    pub fn index(&self) -> usize {
        if self.window_tokens == 0 { self.index_chars } else { self.index_chars.min(self.share(100).max(2_000)) }
    }

    /// What one message's recall may carry: the setting, and at most 1% of the window (the share never under 400).
    pub fn recall(&self) -> usize {
        if self.window_tokens == 0 { self.recall_chars } else { self.recall_chars.min(self.share(10).max(400)) }
    }
}

/// One memory as the IDE lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub text: String,
    /// "person", "project" or "company".
    pub scope: String,
    /// What it is ("fact", "preference", ...), empty when it is not said.
    pub kind: String,
    pub pinned: bool,
    /// The person's own: theirs to forget.
    pub own: bool,
    /// What names it for a change (`memory_update`): Arena's id, or `L:` and a hash for a line of a file here.
    pub id: Option<String>,
    /// The day it was kept, when that is known.
    pub updated: Option<String>,
}

/// Who asks for memory: a person's message (Arena is asked when it is worth it; a short message finds only what holds all
/// its words in the files) or the model's own tool (asks all).
enum Ask {
    Message { asks: bool },
    Tool,
}

/// What Arena answered to the start's question.
enum Fetched {
    Fresh { note: Option<String>, in_note: Vec<String> },
    Denied,
    Failed,
}

pub struct Memory {
    arena: Option<ArenaClient>,
    pub project_key: String,
    pub files: local::Files,
    /// The repository's root, where `.remember/` is.
    pub root: PathBuf,
    state: Arc<Mutex<State>>,
    /// The capture after the last turn, while it runs (`auto`).
    capture: Mutex<Option<tokio::task::AbortHandle>>,
}

/// Arena's note as the prompt carries it: at most [`NOTE_CHARS`], cut on a line, with where the rest is.
pub fn capped(note: &str) -> String {
    if note.len() <= NOTE_CHARS {
        return note.to_string();
    }
    format!(
        "{}\n[… Arena's note goes on ({} characters): recall searches all of memory.]",
        project::cut_lines(note, NOTE_CHARS),
        note.len()
    )
}

impl Memory {
    pub fn new(arena: Option<ArenaClient>, folder: &Path, config: &Path, data: &Path, home: Option<&Path>) -> Self {
        let root = project::root(folder);
        Memory {
            arena,
            project_key: keys::project_key(&root),
            files: local::Files::new(config, data, home, &root),
            root,
            state: Arc::new(Mutex::new(State::default())),
            capture: Mutex::new(None),
        }
    }

    /// Arena said the person may not use memory (`feature.memory` in their denied list).
    pub fn deny(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.denied = true;
        }
    }

    pub fn denied(&self) -> bool {
        self.state.lock().map(|s| s.denied).unwrap_or(false)
    }

    /// Whether the project's `.remember/` is on (the setting `memory.project`).
    pub fn project_memory(&self) -> bool {
        self.state.lock().map(|s| s.project).unwrap_or(false)
    }

    /// Sets what the settings and the window allow (the three memory settings, and the window in tokens).
    pub fn set_limits(&self, limits: Limits) {
        if let Ok(mut s) = self.state.lock() {
            s.limits = limits;
        }
    }

    /// Fixes the day recall counts a memory's age from (for tests; it is today's otherwise).
    pub fn set_today(&self, day: Option<chrono::NaiveDate>) {
        if let Ok(mut s) = self.state.lock() {
            s.today = day;
        }
    }

    fn today(&self) -> chrono::NaiveDate {
        self.state.lock().ok().and_then(|s| s.today).unwrap_or_else(|| chrono::Local::now().date_naive())
    }

    pub fn limits(&self) -> Limits {
        self.state.lock().map(|s| s.limits).unwrap_or_default()
    }

    /// The prompt's part for the project's `.remember/`, within what the settings and the window allow.
    pub fn project_prompt(&self) -> String {
        project::for_prompt_at(&self.root, chrono::Local::now().date_naive(), self.limits().index())
    }

    pub fn online(&self) -> bool {
        self.state.lock().map(|s| s.online).unwrap_or(false)
    }

    /// Whether the project's `.remember/` is read by recall (the setting `memory.project`; on until said otherwise).
    pub fn set_project_memory(&self, on: bool) {
        if let Ok(mut s) = self.state.lock() {
            s.project = on;
        }
    }

    /// How long the last per-message recall took (to measure what memory costs a message).
    pub fn last_recall_took(&self) -> Option<Duration> {
        self.state.lock().ok().and_then(|s| s.took)
    }

    pub fn arena(&self) -> Option<&ArenaClient> {
        self.arena.as_ref()
    }

    /// The prompt's memory for this session. With Arena: the files on this machine go to it (once) and its block for
    /// this project is asked for together, for two seconds at most; Arena slow or out of reach, the session starts at
    /// once from the block kept last time (`say` says so), and the answer, when it comes, is kept for the next start.
    /// Without: the files, and the block kept last time. `say` tells the person what happened.
    pub async fn start(&self, say: &dyn Fn(String)) -> String {
        if self.denied() {
            return String::new();
        }
        let Some(arena) = self.arena.clone() else {
            return self.offline(say, false);
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(fetch(arena.clone(), self.project_key.clone(), self.files.cache.clone(), self.state.clone(), tx));
        // Another part found it silent: the start is not held for it (the answer, if it comes, is kept).
        if arena.silent() {
            return self.offline(say, true);
        }
        // Each waits its own 2 s: a slow import does not lose a list that came.
        let (_, got) = tokio::join!(
            tokio::time::timeout(LIMIT_START, self.import(&arena, say)),
            tokio::time::timeout(LIMIT_START, rx)
        );
        match got {
            Ok(Ok(Fetched::Fresh { note, in_note })) => {
                if let Ok(mut s) = self.state.lock() {
                    s.given = in_note;
                }
                note.map(|n| format!("\n# Memory\n\n{}\n\n{MORE}\n", capped(&n))).unwrap_or_default()
            }
            Ok(Ok(Fetched::Denied)) => String::new(),
            Ok(Ok(Fetched::Failed) | Err(_)) | Err(_) => self.offline(say, true),
        }
    }

    /// The prompt from what is on this machine: the files, and Arena's block as it last gave it (and its list, for
    /// `/memory`). `asked`: Arena was asked and did not answer in time.
    fn offline(&self, say: &dyn Fn(String), asked: bool) -> String {
        let kept = local::Cache::read(&self.files.cache);
        if let Ok(mut s) = self.state.lock()
            && !s.online
        {
            s.listed = kept.memories.clone();
            s.given = kept.in_note.clone();
        }
        let mut p = self.files.for_prompt();
        if let Some(k) = &kept.note {
            if asked {
                say(CACHED.into());
            }
            p.push_str(&format!("\n# Memory (as Arena last gave it)\n\n{}\n", capped(k)));
        }
        p
    }

    /// The memory files' lines, sent to Arena; the files kept beside as `.imported` once it took them.
    async fn import(&self, arena: &ArenaClient, say: &dyn Fn(String)) {
        let mut items: Vec<Import> = self
            .files
            .read(true)
            .into_iter()
            .map(|text| Import { text, scope: "person".into(), project: None })
            .collect();
        items.extend(self.files.read(false).into_iter().map(|text| Import {
            text,
            scope: "project".into(),
            project: Some(self.project_key.clone()),
        }));
        if items.is_empty() {
            return;
        }
        if let Ok(Ok((kept, _))) = tokio::time::timeout(LIMIT, arena.import_memories(&items)).await {
            self.files.imported();
            say(format!(
                "{} memories kept on this machine went to Arena ({kept} new): it keeps Code Arena's memory now, the web chat's too.",
                items.len()
            ));
        }
    }

    /// Keeps a memory: in Arena when it answered, else in the files (they go to Arena at the next start), and so when
    /// Arena fails to take it. Gives whether it was new, and where it went.
    pub async fn remember(&self, person: bool, text: &str, kind: &str) -> Result<(bool, String), String> {
        self.remember_id(person, text, kind).await.map(|(new, place, _)| (new, place))
    }

    /// [`Memory::remember`] for the model's own tool: the id Arena gave is noted, so that the model may change what it
    /// kept in this session (and nothing else of Arena's).
    pub async fn remember_as_model(&self, person: bool, text: &str, kind: &str) -> Result<(bool, String), String> {
        let (new, place, id) = self.remember_id(person, text, kind).await?;
        // Only what Arena made new: an id it gave back for a memory that was there already is not the model's.
        // A line kept in the files here has no Arena id: it is noted by its words.
        let id = id.or_else(|| new.then(|| format!("L:{}", local::id_of(text.trim()))));
        if let (true, Some(id), Ok(mut s)) = (new, id, self.state.lock())
            && !s.made.contains(&id)
        {
            s.made.push(id);
            let extra = s.made.len().saturating_sub(200);
            s.made.drain(..extra);
        }
        Ok((new, place))
    }

    async fn remember_id(
        &self,
        person: bool,
        text: &str,
        kind: &str,
    ) -> Result<(bool, String, Option<String>), String> {
        if self.denied() {
            return Err(DENIED.into());
        }
        let text = text.trim();
        if text.is_empty() {
            return Err("Say what to remember.".into());
        }
        let place = if person { "for every project" } else { "for this project" };
        let mut left = "(on this machine: it goes to Arena when Code Arena next reaches it)";
        if self.online()
            && let Some(arena) = &self.arena
        {
            let project = (!person).then_some(self.project_key.as_str());
            let scope = if person { "person" } else { "project" };
            match tokio::time::timeout(LIMIT, arena.keep_memory(text, scope, kind, project)).await {
                Ok(Ok(kept)) => {
                    let new = self.state.lock().map(|s| s.listed.iter().all(|m| m.id != kept.id)).unwrap_or(true);
                    let id = kept.id.clone();
                    if let Ok(mut s) = self.state.lock()
                        && new
                    {
                        s.listed.insert(0, kept);
                    }
                    return Ok((new, format!("{place}, in Arena"), Some(id)));
                }
                Ok(Err(e)) if am::denied(&e) => {
                    self.deny();
                    return Err(DENIED.into());
                }
                // A flaky Arena loses nothing: the file keeps it, and Arena takes it at the next start.
                Ok(Err(_)) => {
                    left = "(on this machine: Arena did not take it, it goes there when Code Arena next reaches it)"
                }
                Err(_) => {
                    left =
                        "(on this machine: Arena did not answer in time, it goes there when Code Arena next reaches it)"
                }
            }
        }
        let added = self.files.add(person, text).map_err(|e| e.to_string())?;
        Ok((added, format!("{place} {left}"), None))
    }

    /// The memories that matter to a person's message, not given already: Arena's recall (when it answered and has
    /// anything), the files' lines sharing its words, and the sections of `.remember/` that bear on it. `None` when the
    /// message is too short to ask anything of, or nothing matters. Waits for Arena 1.5 s at most.
    pub async fn recall(&self, query: &str, budget: usize) -> Option<String> {
        self.recall_timed(query, budget).await.0
    }

    /// [`Memory::recall`], and how long it took.
    pub async fn recall_timed(&self, query: &str, budget: usize) -> (Option<String>, Duration) {
        let started = Instant::now();
        let notes = self.notes(query, budget, LIMIT_MESSAGE, Ask::Message { asks: worth_asking(query) }).await;
        let took = started.elapsed();
        if let Ok(mut s) = self.state.lock() {
            s.took = Some(took);
        }
        ((!notes.is_empty()).then(|| notes.join("\n")), took)
    }

    /// What the model's `recall` tool finds: asked of Arena for up to 8 s, whatever the question's length.
    pub(crate) async fn recall_for_tool(&self, query: &str, budget: usize) -> Option<String> {
        if query.trim().is_empty() {
            return None;
        }
        let notes = self.notes(query, budget, LIMIT, Ask::Tool).await;
        // The memories without the notes' headings and their closing brackets.
        let body: Vec<String> = notes
            .iter()
            .map(|n| {
                let b = n.split_once('\n').map(|(_, b)| b).unwrap_or(n);
                b.strip_suffix(')').unwrap_or(b).to_string()
            })
            .collect();
        (!body.is_empty()).then(|| body.join("\n"))
    }

    async fn notes(&self, query: &str, budget: usize, limit: Duration, ask: Ask) -> Vec<String> {
        let (always, asks) = match ask {
            Ask::Tool => (true, true),
            Ask::Message { asks } => (false, asks),
        };
        let (denied, online, empty, besides, besides_text, project, limits) = match self.state.lock() {
            Ok(s) => (
                s.denied,
                s.online,
                s.listed.is_empty() && s.given.is_empty(),
                s.given.clone(),
                s.given_text.clone(),
                s.project,
                s.limits,
            ),
            Err(_) => return Vec::new(),
        };
        if denied {
            return Vec::new();
        }
        // What comes with a person's message is a share of the window; the model's own search asks for what it wants.
        // With the window known (the settings applied) the share is the budget, so that raising `memory.recallChars` works.
        let budget = if always {
            budget
        } else if limits.window_tokens > 0 {
            limits.recall()
        } else {
            budget.min(limits.recall())
        };
        let opts = local::Opts::at(self.today()).strict(!asks).partial(always);
        let mut notes: Vec<String> = Vec::new();
        let mut used = 0;
        // Arena has nothing to find when the session started with no memory and none came since.
        if online
            && asks
            && (always || !empty)
            && let Some(arena) = self.arena.as_ref().filter(|a| !a.silent())
            && let Ok(Ok(found)) =
                tokio::time::timeout(limit, arena.recall(query, Some(&self.project_key), &besides, budget)).await
        {
            if let Ok(mut s) = self.state.lock() {
                s.given.extend(found.memories.iter().map(|m| m.id.clone()));
            }
            if let Some(n) = found.note.filter(|n| !n.trim().is_empty()) {
                used += n.len();
                notes.push(n);
            }
        }
        let mut lines = self.files.find_at(query, &besides_text, limits.recall_count, opts);
        // What fits the budget.
        let mut room = budget.saturating_sub(used + RECALL_HEADING.len() + 2);
        if !always {
            lines.retain(|l| {
                let fits = l.len() + 3 <= room;
                if fits {
                    room -= l.len() + 3;
                }
                fits
            });
        }
        if !lines.is_empty() {
            let note = format!("{RECALL_HEADING}{})", lines.iter().map(|f| format!("\n- {f}")).collect::<String>());
            used += note.len();
            notes.push(note);
            if let Ok(mut s) = self.state.lock() {
                s.given_text.extend(lines);
            }
        }
        if project {
            let folder = self.root.join(project::FOLDER);
            let whole = std::fs::metadata(folder.join(project::MAIN))
                .map(|m| m.len() as usize <= limits.index())
                .unwrap_or(false);
            let sections =
                local::search_sections_at(&folder, whole, query, &besides_text, limits.recall_count.min(3), opts);
            let heading = SECTIONS_HEADING;
            // What fits the budget besides the rest: the first section cut to the room left when it is the only way to
            // give one at all.
            let mut room = budget.saturating_sub(used + heading.len() + 2);
            let mut given: Vec<(String, local::Found)> = Vec::new();
            for s in sections {
                let plain = s.plain();
                let fits = s.shown().len() + 3 <= room;
                let shown = if fits {
                    Some(s)
                } else if given.is_empty() {
                    s.fit(room.saturating_sub(3))
                } else {
                    None
                };
                if let Some(f) = shown {
                    room = room.saturating_sub(f.shown().len() + 3);
                    given.push((plain, f));
                }
            }
            let sections = given;
            if !sections.is_empty() {
                notes.push(format!(
                    "{heading}{})",
                    sections.iter().map(|(_, f)| format!("\n- {}", f.shown())).collect::<String>()
                ));
                if let Ok(mut s) = self.state.lock() {
                    s.given_text.extend(sections.iter().map(|(p, _)| p.clone()));
                }
            }
        }
        notes
    }

    /// What `/memory` lists, in its order: Arena's as it last gave them (this session's, or the last one's when it did
    /// not answer), then the files' lines Arena has not taken yet.
    fn entries(&self) -> Vec<(Option<String>, Item)> {
        let mut out: Vec<(Option<String>, Item)> = self
            .state
            .lock()
            .map(|s| {
                s.listed
                    .iter()
                    .map(|m| {
                        (
                            Some(m.id.clone()),
                            Item {
                                text: m.text.clone(),
                                scope: m.scope.clone(),
                                kind: m.kind.clone(),
                                pinned: m.pinned,
                                own: m.mine && m.scope != "company",
                                id: Some(m.id.clone()),
                                updated: None,
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (person, scope) in [(true, "person"), (false, "project")] {
            for text in self.files.read(person) {
                if out.iter().any(|(_, i)| i.scope == scope && i.text == text) {
                    continue;
                }
                let id = Some(format!("L:{}", local::id_of(&text)));
                out.push((
                    None,
                    Item {
                        text,
                        scope: scope.into(),
                        kind: String::new(),
                        pinned: false,
                        own: true,
                        id,
                        updated: None,
                    },
                ));
            }
        }
        out
    }

    /// What `/memory` lists: with ids for Arena's.
    pub fn listed(&self) -> Vec<(Option<String>, String, String)> {
        self.entries().into_iter().map(|(id, i)| (id, i.scope, i.text)).collect()
    }

    /// What `/memory` lists, in its order (its numbers are theirs), with what else is known of each: the IDE's
    /// Memory view shows them. The files' lines have no kind, are not pinned and are the person's own.
    pub fn items(&self) -> Vec<Item> {
        self.entries().into_iter().map(|(_, i)| i).collect()
    }

    /// Forgets the memory `/memory` lists at this place (from 1): the one forgotten. Arena not answering, a memory of
    /// Arena's is forgotten from the list kept here (it comes back when Arena answers and still has it).
    pub async fn forget(&self, number: usize) -> Result<String, String> {
        let all = self.listed();
        let (id, scope, text) = all
            .get(number.wrapping_sub(1))
            .cloned()
            .ok_or(format!("There is no memory {number}: /memory lists them."))?;
        if let Some(id) = id {
            if scope == "company" {
                return Err("That is the company's: only Arena's admins change it.".into());
            }
            if let Some(arena) = &self.arena {
                match tokio::time::timeout(LIMIT, arena.forget_memory(&id)).await {
                    Ok(Ok(_)) => {}
                    _ if !self.online() => {}
                    Ok(Err(e)) => return Err(e.to_string()),
                    Err(_) => return Err("Arena did not answer in time: try again.".into()),
                }
            }
            if let Ok(mut s) = self.state.lock() {
                s.listed.retain(|m| m.id != id);
            }
            let mut cache = local::Cache::read(&self.files.cache);
            cache.memories.retain(|m| m.id != id);
            cache.write(&self.files.cache);
        } else {
            let file = if scope == "person" { &self.files.person } else { &self.files.project };
            let body = std::fs::read_to_string(file).unwrap_or_default();
            let mut gone = false;
            let kept: Vec<&str> = body
                .lines()
                .filter(|l| {
                    if !gone && l.trim_start().strip_prefix("- ").map(str::trim) == Some(text.as_str()) {
                        gone = true;
                        return false;
                    }
                    true
                })
                .collect();
            ca_core::durable::write(file, (kept.join("\n") + "\n").as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(text)
    }
}

/// Whether a message can bear on what is remembered: three words that carry meaning, or a path or an identifier.
/// "yes", "continue" and "run the tests" cannot, and cost nothing.
fn worth_asking(query: &str) -> bool {
    local::words(query).len() >= 3 || query.split_whitespace().any(pathlike)
}

fn pathlike(token: &str) -> bool {
    let t = token.trim_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '/' | '.' | '\\' | ':')));
    if t.chars().count() < 3 {
        return false;
    }
    let inner_dot = t.split('.').filter(|p| !p.is_empty()).count() >= 2 && !t.ends_with('.');
    t.contains(['/', '\\', '_']) || t.contains("::") || inner_dot || {
        let mut prev_lower = false;
        t.chars().any(|c| {
            let hump = prev_lower && c.is_uppercase();
            prev_lower = c.is_lowercase();
            hump
        })
    }
}

/// Asks Arena for the project's memories (up to [`LIMIT`], whatever the start waits), keeps what it gave for the next
/// start and for this session, and tells the start. Runs on after the start has stopped waiting.
async fn fetch(
    arena: ArenaClient,
    key: String,
    cache: PathBuf,
    state: Arc<Mutex<State>>,
    tx: tokio::sync::oneshot::Sender<Fetched>,
) {
    let told = match tokio::time::timeout(LIMIT_BACKGROUND, arena.memories(Some(&key))).await {
        Ok(Ok(list)) => {
            let note = list.note.clone().filter(|n| !n.trim().is_empty());
            local::Cache { note: note.clone(), in_note: list.in_note.clone(), memories: list.memories.clone() }
                .write(&cache);
            if let Ok(mut s) = state.lock() {
                s.online = true;
                s.listed = list.memories;
            }
            Fetched::Fresh { note, in_note: list.in_note }
        }
        Ok(Err(e)) if am::denied(&e) => {
            if let Ok(mut s) = state.lock() {
                s.denied = true;
            }
            Fetched::Denied
        }
        _ => Fetched::Failed,
    };
    let _ = tx.send(told);
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_company;
#[cfg(test)]
mod tests_manage;
#[cfg(test)]
mod tests_recall;
#[cfg(test)]
mod tests_share;
#[cfg(test)]
mod tests_typed;
