//! The backlog (the `backlog` tool): a longer task list than the plan, kept in a file of the project
//! (`.code-arena/backlog/<list>.json`), so that it outlives a session, is found again by a resumed one and is shared
//! with the sub-agents (they hold the same [`Handle`]). The plan is the verified steps of the job at hand; the backlog
//! is what is to be done, who is at it and what waits for what.
//!
//! The rules: at most one task in progress for each owner; a task with open blockers is not completed; a task never
//! waits (even by way of others) for itself; tasks completed more than a week ago are dropped when the list is read.
//! A write takes the list's lock file, reads the list again, changes it and writes it by a temporary file renamed
//! over it, so two writers never lose each other's work. A lock older than ten seconds is a dead writer's: taken over.
//! Time and the wait for the lock are given, never read in the rules.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Context, Kind, Output, Tool};

/// The tool's name. It changes the shared list although it is of [`Kind::Read`] (it never asks), so a crew
/// that may only read leaves it out.
pub const NAME: &str = "backlog";
pub const PENDING: &str = "pending";
pub const IN_PROGRESS: &str = "in_progress";
pub const COMPLETED: &str = "completed";
const STATES: [&str; 3] = [PENDING, IN_PROGRESS, COMPLETED];

/// What the refusal to complete a task that waits says to the agent alone: a face that shows the person a refusal leaves
/// it out ([`for_a_person`]).
const FOR_THE_AGENT: &str =
    ", or say in notes that this one is done and waits; do not remove blockedBy to get past this";

/// A refusal of the list's as a person is told it.
pub fn for_a_person(refusal: &str) -> String {
    refusal.replace(FOR_THE_AGENT, "")
}

/// The tasks a list holds at most.
pub const MOST_TASKS: usize = 500;
/// The tasks one call adds at most.
const MOST_ADDED: usize = 50;
const SUBJECT_CHARS: usize = 200;
const TEXT_CHARS: usize = 1_000;
const OWNER_CHARS: usize = 60;
const FORM_CHARS: usize = 80;
const MOST_BLOCKERS: usize = 50;
/// A completed task is dropped when the list is read, this many seconds after it was last changed (a week).
pub const KEEP_COMPLETED: i64 = 7 * 24 * 3600;
/// A lock older than this many seconds is a dead writer's.
pub const STALE_LOCK: i64 = 10;
/// The tries at the lock before it is given up on (a thousand and the wait between them make about two seconds).
const LOCK_TRIES: u32 = 2_000;
/// The characters of a list's name kept in its file's name.
const NAME_CHARS: usize = 64;
/// What the listing a call returns holds at most, in characters, whatever the window.
const MOST_CHARS: usize = 8_000;
const LEAST_CHARS: usize = 1_500;
/// The most lists of a project that are named.
pub const MOST_LISTS: usize = 50;

/// The time as seconds since 1970, which the rules are given.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
/// What waits between two tries at the lock.
pub type Pause = Arc<dyn Fn() + Send + Sync>;

fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    })
}

fn sleep_a_little() -> Pause {
    Arc::new(|| std::thread::sleep(std::time::Duration::from_millis(1)))
}

/// A list's name as a file name: letters, digits, `-`, `_` and `.` kept, the rest a `-`; never starting with a dot.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' })
        .take(NAME_CHARS)
        .collect();
    let s = s.trim_start_matches('.').to_string();
    if s.is_empty() { "main".into() } else { s }
}

/// The list a session uses: the one the setting (or the environment, by the setting's variable) names, else the
/// session's own, so that a resumed session finds it again.
pub fn list_id(named: Option<&str>, session: &str) -> String {
    match named.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => clean_name(n),
        None => clean_name(&format!("s-{session}")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: u64,
    pub subject: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_form: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Seconds since 1970.
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub updated: i64,
}

/// The file of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub version: u32,
    /// The id the next task gets: an id is never given twice.
    pub next_id: u64,
    #[serde(default)]
    pub tasks: Vec<Task>,
}

impl Default for File {
    fn default() -> Self {
        File { version: 1, next_id: 1, tasks: vec![] }
    }
}

fn cut(s: &str, most: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= most { s.to_string() } else { s.chars().take(most).collect() }
}

/// An id as the model writes it: a number, `"3"` or `"#3"`.
fn id_of(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

fn ids_of(v: &Value) -> Result<Vec<u64>, String> {
    let list: Vec<Value> = match v {
        Value::Array(a) => a.clone(),
        Value::Null => vec![],
        one => vec![one.clone()],
    };
    let mut out: Vec<u64> = Vec::new();
    for x in &list {
        let id = id_of(x).ok_or_else(|| format!("blockedBy holds task numbers: {x} is not one"))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    if out.len() > MOST_BLOCKERS {
        return Err(format!("a task waits for at most {MOST_BLOCKERS} others"));
    }
    Ok(out)
}

/// A status as the model writes it, as the list's own.
fn status_of(s: &str) -> Option<&'static str> {
    Some(match s.trim().to_ascii_lowercase().as_str() {
        "pending" | "todo" | "to do" | "open" | "not_started" => PENDING,
        "in_progress" | "in progress" | "doing" | "active" | "started" => IN_PROGRESS,
        "completed" | "complete" | "done" | "finished" => COMPLETED,
        _ => return None,
    })
}

fn owner_of(v: &Value) -> Option<String> {
    v.as_str().map(|s| cut(s, OWNER_CHARS)).filter(|s| !s.is_empty())
}

impl File {
    fn find(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// The tasks `task` waits for that are not completed (a task that is no more is not waited for).
    fn open_blockers(&self, task: &Task) -> Vec<u64> {
        task.blocked_by.iter().copied().filter(|b| self.find(*b).is_some_and(|t| t.status != COMPLETED)).collect()
    }

    /// Whether `from` waits for `target`, by way of others or not.
    fn waits_for(&self, from: u64, target: u64) -> bool {
        let mut seen: Vec<u64> = vec![];
        let mut stack = vec![from];
        while let Some(id) = stack.pop() {
            if id == target {
                return true;
            }
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            if let Some(t) = self.find(id) {
                stack.extend(t.blocked_by.iter().copied());
            }
        }
        false
    }

    /// Completed tasks untouched for a week are dropped, and what waited for them no longer does.
    pub fn prune(&mut self, now: i64) {
        let gone: Vec<u64> = self
            .tasks
            .iter()
            .filter(|t| t.status == COMPLETED && now.saturating_sub(t.updated) > KEEP_COMPLETED)
            .map(|t| t.id)
            .collect();
        if gone.is_empty() {
            return;
        }
        self.tasks.retain(|t| !gone.contains(&t.id));
        for t in &mut self.tasks {
            t.blocked_by.retain(|b| !gone.contains(b));
        }
    }

    /// The task now in progress for `owner`, other than `but`.
    fn doing_for(&self, owner: &Option<String>, but: u64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id != but && t.status == IN_PROGRESS && &t.owner == owner)
    }

    fn blockers_checked(&self, id: Option<u64>, blocked_by: &[u64]) -> Result<(), String> {
        for b in blocked_by {
            if Some(*b) == id {
                return Err(format!("task #{b} cannot wait for itself"));
            }
            if self.find(*b).is_none() {
                return Err(format!("blockedBy names task #{b}, which there is not (backlog list shows them)"));
            }
            if let Some(id) = id
                && self.waits_for(*b, id)
            {
                return Err(format!(
                    "task #{id} cannot wait for #{b}: #{b} already waits for it, which would be a circle"
                ));
            }
        }
        Ok(())
    }

    /// Adds tasks as the call gave them; the new ids. Nothing is added when one is refused.
    pub fn add(&mut self, items: &[Value], now: i64) -> Result<Vec<u64>, String> {
        if items.is_empty() {
            return Err("tasks is empty: give each task a subject".into());
        }
        if items.len() > MOST_ADDED {
            return Err(format!("{} tasks at once: add at most {MOST_ADDED} in a call", items.len()));
        }
        if self.tasks.len() + items.len() > MOST_TASKS {
            return Err(format!(
                "the backlog holds at most {MOST_TASKS} tasks (it has {}): remove or complete some first",
                self.tasks.len()
            ));
        }
        let mut next = self.clone();
        let mut ids = vec![];
        for (i, item) in items.iter().enumerate() {
            let o = item.as_object().ok_or_else(|| format!("task {} is not an object with a subject", i + 1))?;
            let subject = o
                .get("subject")
                .or_else(|| o.get("title"))
                .and_then(Value::as_str)
                .map(|s| cut(s, SUBJECT_CHARS))
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("task {} has no subject", i + 1))?;
            let blocked_by = ids_of(o.get("blockedBy").unwrap_or(&Value::Null))?;
            next.blockers_checked(None, &blocked_by)?;
            let id = next.next_id;
            next.next_id += 1;
            next.tasks.push(Task {
                id,
                subject,
                description: o
                    .get("description")
                    .and_then(Value::as_str)
                    .map(|s| cut(s, TEXT_CHARS))
                    .unwrap_or_default(),
                status: PENDING.into(),
                owner: o.get("owner").and_then(owner_of),
                blocked_by,
                active_form: o
                    .get("activeForm")
                    .and_then(Value::as_str)
                    .map(|s| cut(s, FORM_CHARS))
                    .filter(|s| !s.is_empty()),
                notes: None,
                created: now,
                updated: now,
            });
            ids.push(id);
        }
        *self = next;
        Ok(ids)
    }

    /// Changes task `args.id` as the call says.
    pub fn update(&mut self, args: &Value, now: i64) -> Result<u64, String> {
        let id = args.get("id").and_then(id_of).ok_or("id is missing: the number of the task to change")?;
        let was = self.find(id).cloned().ok_or_else(|| format!("there is no task #{id} (backlog list shows them)"))?;
        let mut t = was.clone();
        if let Some(v) = args.get("subject") {
            t.subject =
                v.as_str().map(|s| cut(s, SUBJECT_CHARS)).filter(|s| !s.is_empty()).ok_or("subject cannot be empty")?;
        }
        if let Some(v) = args.get("description").and_then(Value::as_str) {
            t.description = cut(v, TEXT_CHARS);
        }
        if let Some(v) = args.get("notes").and_then(Value::as_str) {
            t.notes = Some(cut(v, TEXT_CHARS)).filter(|s| !s.is_empty());
        }
        if let Some(v) = args.get("activeForm").and_then(Value::as_str) {
            t.active_form = Some(cut(v, FORM_CHARS)).filter(|s| !s.is_empty());
        }
        if let Some(v) = args.get("owner") {
            t.owner = owner_of(v);
        }
        if let Some(v) = args.get("blockedBy") {
            t.blocked_by = ids_of(v)?;
            self.blockers_checked(Some(id), &t.blocked_by)?;
        }
        if let Some(v) = args.get("status") {
            let s = v.as_str().and_then(status_of);
            t.status = s.ok_or_else(|| format!("status is one of {}", STATES.join(", ")))?.into();
        }
        // The rules of the new state, against the list as it stands.
        let mut at = self.clone();
        if let Some(slot) = at.tasks.iter_mut().find(|x| x.id == id) {
            *slot = t.clone();
        }
        if t.status == COMPLETED && was.status != COMPLETED {
            let open = at.open_blockers(&t);
            if !open.is_empty() {
                let names: Vec<String> = open
                    .iter()
                    .filter_map(|b| at.find(*b))
                    .map(|b| format!("#{} {}", b.id, cut(&b.subject, 60)))
                    .collect();
                return Err(format!(
                    "task #{id} cannot be completed while it waits for: {}. Finish those first{FOR_THE_AGENT}.",
                    names.join("; ")
                ));
            }
        }
        if t.status == IN_PROGRESS
            && let Some(other) = at.doing_for(&t.owner, id)
        {
            let who = t.owner.as_deref().map_or("no owner".to_string(), |o| format!("owner {o}"));
            return Err(format!(
                "task #{} ({}) is already in progress for {who}: complete it (or set it back to pending) first; one task at a time for each owner",
                other.id,
                cut(&other.subject, 60)
            ));
        }
        if t != was {
            t.updated = now;
        }
        if let Some(slot) = self.tasks.iter_mut().find(|x| x.id == id) {
            *slot = t;
        }
        Ok(id)
    }

    /// Takes task `id` out, and out of what waits for it.
    pub fn remove(&mut self, id: u64) -> Result<Task, String> {
        let at = self.tasks.iter().position(|t| t.id == id).ok_or_else(|| format!("there is no task #{id}"))?;
        let gone = self.tasks.remove(at);
        for t in &mut self.tasks {
            t.blocked_by.retain(|b| *b != id);
        }
        Ok(gone)
    }

    fn open(&self) -> Vec<&Task> {
        let mut open: Vec<&Task> = self.tasks.iter().filter(|t| t.status != COMPLETED).collect();
        open.sort_by_key(|t| (t.status != IN_PROGRESS, t.id));
        open
    }
}

fn line(file: &File, t: &Task) -> String {
    let mut extra: Vec<String> = vec![];
    if let Some(o) = &t.owner {
        extra.push(format!("owner {o}"));
    }
    let waits = file.open_blockers(t);
    if !waits.is_empty() {
        extra.push(format!("waits for {}", waits.iter().map(|b| format!("#{b}")).collect::<Vec<_>>().join(", ")));
    }
    let tail = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join("; ")) };
    format!("#{} [{}] {}{tail}", t.id, t.status, t.subject)
}

/// The tasks said in lines, in progress first, then pending, then completed; as many as fit in `most` characters,
/// the rest counted.
fn listing(file: &File, which: &[&Task], most: usize) -> String {
    let mut sorted: Vec<&Task> = which.to_vec();
    sorted.sort_by_key(|t| (t.status != IN_PROGRESS, t.status == COMPLETED, t.id));
    let (open, done) = (file.tasks.iter().filter(|t| t.status != COMPLETED).count(), file.tasks.len());
    let mut text = format!("Backlog: {open} open of {done}.");
    let mut shown = 0;
    for t in &sorted {
        let l = line(file, t);
        // Room for the line and, where more follow, the count of the rest.
        let reserve = if shown + 1 < sorted.len() { 60 } else { 0 };
        if shown > 0 && text.chars().count() + 1 + l.chars().count() + reserve > most {
            break;
        }
        text.push('\n');
        text.push_str(&l);
        shown += 1;
    }
    if shown < sorted.len() {
        text.push_str(&format!("\n+{} more (list with status or owner narrows it).", sorted.len() - shown));
    }
    text
}

fn detail(file: &File, t: &Task) -> String {
    let mut s = line(file, t);
    if !t.description.is_empty() {
        s.push_str(&format!("\n{}", t.description));
    }
    if let Some(a) = &t.active_form {
        s.push_str(&format!("\nActive form: {a}"));
    }
    if let Some(n) = &t.notes {
        s.push_str(&format!("\nNotes: {n}"));
    }
    if !t.blocked_by.is_empty() {
        s.push_str(&format!(
            "\nWaits for: {}",
            t.blocked_by
                .iter()
                .map(|b| match file.find(*b) {
                    Some(x) => format!("#{b} [{}] {}", x.status, cut(&x.subject, 60)),
                    None => format!("#{b} (gone)"),
                })
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    s
}

/// What a list's store needs: the folder, the list, the time and the wait.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    list: String,
    clock: Clock,
    pause: Pause,
    tries: u32,
}

static TOKENS: AtomicU64 = AtomicU64::new(0);

/// Tries at a file that is being taken away, ten milliseconds apart: two seconds at most.
const GOING_TRIES: u32 = 200;

/// A step on a file that another writer or reader may have open at that moment. Windows refuses it ("Access is
/// denied") while a file just deleted is still open somewhere, and a moment later it goes well; so there, and only
/// there (`going`), a refusal is tried again for a while. One that lasts is the folder's own, and is said.
fn patiently<T>(going: bool, mut step: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for _ in 1..GOING_TRIES {
        match step() {
            Err(e) if going && e.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            done => return done,
        }
    }
    step()
}

/// The lock held: released (if still ours) when dropped.
struct Held {
    path: PathBuf,
    token: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        if std::fs::read_to_string(&self.path).is_ok_and(|s| s.split_whitespace().next() == Some(self.token.as_str())) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Store {
    pub fn new(root: &Path, list: &str, clock: Clock, pause: Pause) -> Store {
        Store { dir: root.join(".code-arena").join("backlog"), list: clean_name(list), clock, pause, tries: LOCK_TRIES }
    }

    /// The tries at the lock before it is given up on (the wait between them is the given pause).
    pub fn tries(mut self, tries: u32) -> Store {
        self.tries = tries.max(2);
        self
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.list))
    }

    fn lock_path(&self) -> PathBuf {
        self.dir.join(format!("{}.lock", self.list))
    }

    /// The list as the file holds it (an empty one where there is no file), with what is a week old and done dropped
    /// from what is returned; nothing is written. A file that is not a list, or is of a newer version, is refused.
    pub fn read(&self) -> Result<File, String> {
        let mut f = match patiently(cfg!(windows), || std::fs::read_to_string(self.path())) {
            Ok(text) => {
                let f: File = serde_json::from_str(&text).map_err(|e| {
                    format!("the backlog file {} is not read: {e} (it is left as it is)", self.path().display())
                })?;
                if f.version != 1 {
                    return Err(format!(
                        "the backlog file {} is of version {}, which this program does not know (it is left as it is)",
                        self.path().display(),
                        f.version
                    ));
                }
                f
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => File::default(),
            Err(e) => return Err(format!("the backlog is not read: {e}")),
        };
        f.prune((self.clock)());
        Ok(f)
    }

    fn lock(&self) -> Result<Held, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("the backlog's folder is not made: {e}"))?;
        let path = self.lock_path();
        let token = format!("{}-{}", std::process::id(), TOKENS.fetch_add(1, Ordering::Relaxed));
        for attempt in 0..self.tries {
            let made =
                patiently(cfg!(windows), || std::fs::OpenOptions::new().write(true).create_new(true).open(&path));
            match made {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = write!(f, "{token} {}", (self.clock)());
                    return Ok(Held { path, token });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // A lock with no time in it was just made (its writer has not written yet): waited for a good
                    // while before it is taken for a dead writer's.
                    let at = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|s| s.split_whitespace().nth(1)?.parse::<i64>().ok());
                    let stale = match at {
                        Some(at) => (self.clock)().saturating_sub(at) > STALE_LOCK,
                        None => attempt >= self.tries / 2,
                    };
                    if stale && self.take_over(&path) {
                        continue;
                    }
                    (self.pause)();
                }
                Err(e) => return Err(format!("the backlog is not locked: {e}")),
            }
        }
        Err("the backlog is busy (another writer holds it): try again".into())
    }

    /// Moves a dead writer's lock away by a name of ours, so that of several waiters one does; whether this one did.
    fn take_over(&self, path: &Path) -> bool {
        let aside = self.dir.join(format!(
            "{}.lock.stale-{}-{}",
            self.list,
            std::process::id(),
            TOKENS.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::rename(path, &aside).is_err() {
            return false;
        }
        // What was taken may be a lock made fresh since it was read: put it back.
        let at = std::fs::read_to_string(&aside).ok().and_then(|s| s.split_whitespace().nth(1)?.parse::<i64>().ok());
        let dead = at.is_none_or(|at| (self.clock)().saturating_sub(at) > STALE_LOCK);
        if !dead && !path.exists() {
            let _ = std::fs::rename(&aside, path);
            return false;
        }
        let _ = std::fs::remove_file(&aside);
        true
    }

    /// Changes the list under its lock: read again, changed by `f`, and written (by a temporary file renamed over it)
    /// only if `f` went well and the list is other than it was. The file is made by the first change.
    pub fn change<R>(&self, f: impl FnOnce(&mut File, i64) -> Result<R, String>) -> Result<R, String> {
        let _held = self.lock()?;
        let before = self.read()?;
        let mut file = before.clone();
        let now = (self.clock)();
        let out = f(&mut file, now)?;
        if file != before {
            let text = serde_json::to_string_pretty(&file).map_err(|e| format!("the backlog is not written: {e}"))?;
            let tmp = self.dir.join(format!(
                "{}.json.{}-{}.tmp",
                self.list,
                std::process::id(),
                TOKENS.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::write(&tmp, text).map_err(|e| format!("the backlog is not written: {e}"))?;
            if let Err(e) = patiently(cfg!(windows), || std::fs::rename(&tmp, self.path())) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("the backlog is not written: {e}"));
            }
        }
        Ok(out)
    }
}

/// Where a session's backlog is, and how time and the wait go: held by the [`Context`], so that a sub-agent (which
/// holds a copy of it) works on the same list. Not bound, it is the workspace's own folder and the list `main`.
pub struct Handle {
    inner: Mutex<Bound>,
}

#[derive(Clone)]
struct Bound {
    root: Option<PathBuf>,
    list: Option<String>,
    clock: Clock,
    pause: Pause,
}

impl Default for Handle {
    fn default() -> Self {
        Handle { inner: Mutex::new(Bound { root: None, list: None, clock: system_clock(), pause: sleep_a_little() }) }
    }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let b = self.bound();
        f.debug_struct("Handle").field("root", &b.root).field("list", &b.list).finish()
    }
}

impl Handle {
    fn bound(&self) -> Bound {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn edit(&self, f: impl FnOnce(&mut Bound)) {
        f(&mut self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    }

    /// The project's folder and the list the session uses.
    pub fn bind(&self, root: &Path, list: &str) {
        self.edit(|b| {
            b.root = Some(root.to_path_buf());
            b.list = Some(clean_name(list));
        });
    }

    pub fn set_clock(&self, clock: Clock) {
        self.edit(|b| b.clock = clock);
    }

    pub fn set_pause(&self, pause: Pause) {
        self.edit(|b| b.pause = pause);
    }

    /// The list's name.
    pub fn list(&self) -> String {
        self.bound().list.unwrap_or_else(|| "main".into())
    }

    /// The store, by the workspace's root when none was bound.
    pub fn store(&self, workspace_root: &Path) -> Store {
        let b = self.bound();
        Store::new(b.root.as_deref().unwrap_or(workspace_root), b.list.as_deref().unwrap_or("main"), b.clock, b.pause)
    }

    /// The store of another list of the same project, by its name.
    pub fn store_of(&self, workspace_root: &Path, list: &str) -> Store {
        Store { list: clean_name(list), ..self.store(workspace_root) }
    }

    /// Whether the project has a list of this name: the session's own, or one kept in a file.
    pub fn has_list(&self, workspace_root: &Path, list: &str) -> bool {
        list == self.list() || (clean_name(list) == list && self.store_of(workspace_root, list).path().is_file())
    }

    /// The names of the project's lists, sorted, [`MOST_LISTS`] at most (those changed last): those kept in a file, and
    /// the session's own, which may have none yet.
    pub fn lists(&self, workspace_root: &Path) -> Vec<String> {
        let own = self.list();
        let mut found: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(self.store(workspace_root).dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.strip_suffix(".json")?.to_string();
                let at = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                Some((at, name))
            })
            // Only what a list of ours is named: another file there is not one.
            .filter(|(_, n)| clean_name(n) == *n && *n != own)
            .collect();
        // Each session has a list of its own, so there may be many: by name, a shared one would be the one left out.
        found.sort_by(|a, b| b.cmp(a));
        found.truncate(MOST_LISTS - 1);
        let mut names: Vec<String> = found.into_iter().map(|(_, n)| n).collect();
        names.push(own);
        names.sort();
        names
    }

    /// The list as it stands (a week-old completed task not in it), with its name; nothing is written.
    pub fn view(&self, workspace_root: &Path) -> Result<(String, File), String> {
        self.store(workspace_root).read().map(|f| (self.list(), f))
    }

    /// What is open of the list, for a reminder; none where nothing is, or the file cannot be read.
    pub fn summary(&self, workspace_root: &Path) -> Option<Summary> {
        let f = self.store(workspace_root).read().ok()?;
        summary_of(&f)
    }
}

/// What is open in a list, short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub done: usize,
    /// (id, status, subject), in progress first.
    pub open: Vec<(u64, String, String)>,
}

fn summary_of(f: &File) -> Option<Summary> {
    let open: Vec<(u64, String, String)> =
        f.open().iter().map(|t| (t.id, t.status.clone(), t.subject.clone())).collect();
    (!open.is_empty()).then(|| Summary { total: f.tasks.len(), done: f.tasks.len() - open.len(), open })
}

/// The open tasks of list `list` of the project at `root`, in progress first, as a note to the model that fits in
/// `max_chars` (what does not fit is counted); none where nothing is open, there is no list, or it cannot be read.
/// For the notes a session starts with and after a compaction. Reads only.
pub fn backlog_note(root: &Path, list: &str, max_chars: usize) -> Option<String> {
    let store = Store::new(root, list, system_clock(), sleep_a_little());
    let f = store.read().ok()?;
    let open = f.open();
    if open.is_empty() {
        return None;
    }
    let head = format!("(Code Arena: your backlog as it stands, {} open of {}.)", open.len(), f.tasks.len());
    if max_chars < head.chars().count() + 20 {
        return None;
    }
    let mut text = head;
    let mut shown = 0;
    for t in &open {
        let l = format!("\n- {}", line(&f, t));
        let rest = open.len() - shown - 1;
        let room = if rest > 0 { 30 } else { 0 };
        if text.chars().count() + l.chars().count() + room > max_chars {
            break;
        }
        text.push_str(&l);
        shown += 1;
    }
    if shown < open.len() {
        text.push_str(&format!("\n+{} more open.", open.len() - shown));
    }
    Some(text)
}

/// The list said as the tool's `list` says it, in `most` characters, for the terminal's `/backlog`.
pub fn said(file: &File, most: usize) -> String {
    let all: Vec<&Task> = file.tasks.iter().collect();
    listing(file, &all, most)
}

/// The `backlog` tool.
pub struct BacklogTool;

fn done_text(file: &File, said: String) -> String {
    let open = file.tasks.iter().filter(|t| t.status != COMPLETED).count();
    format!("{said}\n{open} open of {}.", file.tasks.len())
}

#[async_trait::async_trait]
impl Tool for BacklogTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "backlog".into(),
            description: "The longer task list, kept with the project, shared with sub-agents, there after a restart. op add{tasks:[{subject, description?, blockedBy?:[id], owner?, activeForm?}]}, update{id, status?, owner?, blockedBy?, subject?, description?, notes?}, list{status?, owner?}, get{id}, remove{id}. One task in_progress for each owner; a task with open blockedBy cannot be completed. The plan holds the steps of the job at hand; the backlog what is left to do.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "op": {"type": "string", "enum": ["add", "update", "list", "get", "remove"]},
                    "tasks": {"type": "array", "items": {"type": "object"}},
                    "id": {"type": "integer"},
                    "status": {"type": "string", "enum": STATES},
                    "owner": {"type": "string"},
                    "blockedBy": {"type": "array", "items": {"type": "integer"}},
                    "subject": {"type": "string"},
                    "description": {"type": "string"},
                    "notes": {"type": "string"}
                },
                "required": ["op"]
            }),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    fn subject(&self, args: &Value) -> String {
        args.get("op").and_then(Value::as_str).unwrap_or("").to_string()
    }

    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let store = ctx.backlog.store(ctx.workspace.root());
        let most = (ctx.result_chars / 2).clamp(LEAST_CHARS, MOST_CHARS);
        let op = args.get("op").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
        let done = match op.as_str() {
            "add" => {
                let items = match args.get("tasks") {
                    Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok().and_then(|v| v.as_array().cloned()),
                    Some(Value::Array(a)) => Some(a.clone()),
                    _ => None,
                };
                let Some(items) = items else {
                    return Output::error("tasks is missing: a list of {subject, ...}");
                };
                store.change(|f, now| {
                    let ids = f.add(&items, now)?;
                    let said = ids
                        .iter()
                        .filter_map(|i| f.find(*i))
                        .map(|t| format!("#{} {}", t.id, cut(&t.subject, 60)))
                        .collect::<Vec<_>>()
                        .join("; ");
                    Ok(done_text(f, format!("Added {said}.")))
                })
            }
            "update" => store.change(|f, now| {
                let id = f.update(&args, now)?;
                let t = f.find(id).cloned().ok_or("the task is gone")?;
                Ok(done_text(f, format!("Now {}", line(f, &t))))
            }),
            "remove" => {
                let Some(id) = args.get("id").and_then(id_of) else {
                    return Output::error("id is missing: the number of the task to remove");
                };
                store.change(|f, _| {
                    let gone = f.remove(id)?;
                    Ok(done_text(f, format!("Removed #{id} {}.", cut(&gone.subject, 60))))
                })
            }
            "get" => {
                let Some(id) = args.get("id").and_then(id_of) else {
                    return Output::error("id is missing: the number of the task");
                };
                store.read().and_then(|f| {
                    let t = f.find(id).ok_or_else(|| format!("there is no task #{id} (list shows them)"))?;
                    Ok(cut(&detail(&f, t), most))
                })
            }
            "list" => store.read().and_then(|f| {
                let status = match args.get("status").and_then(Value::as_str) {
                    Some(s) => Some(status_of(s).ok_or_else(|| format!("status is one of {}", STATES.join(", ")))?),
                    None => None,
                };
                let owner = args.get("owner").and_then(owner_of);
                let which: Vec<&Task> = f
                    .tasks
                    .iter()
                    .filter(|t| {
                        status.is_none_or(|s| t.status == s)
                            && owner.as_ref().is_none_or(|o| t.owner.as_ref() == Some(o))
                    })
                    .collect();
                Ok(listing(&f, &which, most))
            }),
            other => Err(format!("op is add, update, list, get or remove (not {other:?})")),
        };
        match done {
            Ok(text) => Output::ok(text),
            Err(e) => Output::error(e),
        }
    }
}

#[cfg(test)]
mod tests;
