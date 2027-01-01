//! Sessions kept in one SQLite database in the data folder: every message on disk before the turn goes on, read
//! back a page of turns at a time, searched with FTS5, with compactions, results kept aside and the answer being
//! written kept as a draft. Nothing reads a whole session to show its end.

use std::path::{Path, PathBuf};

mod across;
mod desk;
mod kept;
pub mod legacy;
pub mod live;
mod recover;
mod spill;
mod undo;
pub use across::{Cost, Standing};
pub use desk::{Files, Hit, LastTurn, Stop};
pub use recover::{alone, heard, maintain, recovered, snapshot_to, snapshots};
pub use spill::{SpillPolicy, SpillReport};
pub use undo::{ACCEPTED, APART, Undo, UndoBefore, UndoChange, UndoCopy, UndoGiven, UndoPolicy, UndoReport, undo_file};

use ca_llm::Message;
use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("the session store: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("a stored message could not be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no session {0}")]
    NotFound(String),
    #[error("a kept result's file, {0}")]
    File(String),
    #[error(
        "the session store is a newer Code Arena's (its version is {found}, this one knows {known}): update this one \
         ({how}). Its files are left as they are.",
        known = SCHEMA,
        how = ca_core::inside::update_words()
    )]
    Newer { found: i64 },
    #[error("the search was stopped")]
    Stopped,
}

impl SessionError {
    /// Whether what refused a write may be gone later (a full disk, another program's lock, a disk that does not
    /// answer), so that the same write is worth asking again.
    pub fn may_pass(&self) -> bool {
        use ErrorCode::*;
        match self {
            SessionError::File(_) => true,
            SessionError::Sql(rusqlite::Error::SqliteFailure(f, _)) => matches!(
                f.code,
                DiskFull | SystemIoFailure | CannotOpen | ReadOnly | DatabaseBusy | DatabaseLocked | OutOfMemory
            ),
            _ => false,
        }
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

/// The schema's version. An older store is upgraded; a newer one is refused (`SessionError::Newer`).
const SCHEMA: i64 = 5;

const CREATE: &str = r#"
CREATE TABLE sessions (
  id TEXT PRIMARY KEY,
  folder TEXT NOT NULL,
  title TEXT NOT NULL DEFAULT '',
  model TEXT NOT NULL DEFAULT '',
  mode TEXT NOT NULL DEFAULT '',
  created INTEGER NOT NULL,
  updated INTEGER NOT NULL,
  messages INTEGER NOT NULL DEFAULT 0,
  turns INTEGER NOT NULL DEFAULT 0,
  chat TEXT,
  chat_stamp TEXT,
  chat_branch INTEGER NOT NULL DEFAULT 0,
  chat_off INTEGER NOT NULL DEFAULT 0,
  plan TEXT,
  plan_sent INTEGER NOT NULL DEFAULT 1,
  goals TEXT,
  goals_sent INTEGER NOT NULL DEFAULT 1,
  parent TEXT,
  parent_seq INTEGER,
  held TEXT,
  plan_left_off TEXT,
  plan_taken_by TEXT
);
CREATE INDEX sessions_by_folder ON sessions(folder, updated DESC);
CREATE TABLE messages (
  session TEXT NOT NULL,
  seq INTEGER NOT NULL,
  turn INTEGER NOT NULL,
  role TEXT NOT NULL,
  body TEXT NOT NULL,
  at INTEGER NOT NULL,
  arena TEXT,
  details TEXT,
  usage TEXT,
  rating TEXT,
  rating_sent TEXT,
  rating_inherited INTEGER,
  PRIMARY KEY (session, seq)
) WITHOUT ROWID;
CREATE INDEX messages_by_turn ON messages(session, turn);
CREATE VIRTUAL TABLE messages_text USING fts5(text, session UNINDEXED, seq UNINDEXED);
CREATE TABLE compactions (
  session TEXT NOT NULL,
  through INTEGER NOT NULL,
  summary TEXT NOT NULL,
  at INTEGER NOT NULL,
  sent INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (session, through)
) WITHOUT ROWID;
CREATE TABLE results (
  session TEXT NOT NULL,
  id TEXT NOT NULL,
  text TEXT NOT NULL,
  len INTEGER,
  hash INTEGER,
  file TEXT,
  PRIMARY KEY (session, id)
) WITHOUT ROWID;
CREATE INDEX results_by_text ON results(session, len, hash);
CREATE TABLE drafts (
  session TEXT PRIMARY KEY,
  content TEXT NOT NULL,
  reasoning TEXT NOT NULL,
  at INTEGER NOT NULL
);
"#;

/// From schema 1 (0.2) to 2: what keeps a session in step with its chat in Arena. Sessions are kept.
const UPGRADE_1: &str = r#"
ALTER TABLE sessions ADD COLUMN chat TEXT;
ALTER TABLE sessions ADD COLUMN chat_stamp TEXT;
ALTER TABLE sessions ADD COLUMN chat_branch INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN chat_off INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN plan TEXT;
ALTER TABLE sessions ADD COLUMN plan_sent INTEGER NOT NULL DEFAULT 1;
ALTER TABLE messages ADD COLUMN arena TEXT;
ALTER TABLE compactions ADD COLUMN sent INTEGER NOT NULL DEFAULT 0;
"#;

/// From schema 2 (0.3) to 3: the session's goals.
const UPGRADE_2: &str = r#"
ALTER TABLE sessions ADD COLUMN goals TEXT;
ALTER TABLE sessions ADD COLUMN goals_sent INTEGER NOT NULL DEFAULT 1;
"#;

/// From schema 3 (0.4's first) to 4: the session a fork was made from.
const UPGRADE_3: &str = r#"
ALTER TABLE sessions ADD COLUMN parent TEXT;
ALTER TABLE sessions ADD COLUMN parent_seq INTEGER;
"#;

/// From schema 4 to 5: what the faces show with a message beyond its words (a request's quote, the files sent with
/// it, what was typed apart from what was attached), as a JSON object of named fields.
const UPGRADE_4: &str = r#"
ALTER TABLE messages ADD COLUMN details TEXT;
"#;

/// Columns added within a schema's version: each is added to a store that lacks it when the store opens, so a store
/// of the same version made before it keeps its sessions, and a build before it (which names the columns it reads)
/// still opens the store. Table, column, and its declaration.
const ADDED: &[(&str, &str, &str)] = &[
    // What an answer's turn used, on its last message: `{prompt, cached, completion, ms, model, cost?}`.
    ("messages", "usage", "TEXT"),
    // The person's rating of an answer, on its last message: `{up, reason?, comment?, share?}`.
    ("messages", "rating", "TEXT"),
    // A result kept aside: its text's length in bytes and its hash (`text_hash`), so the same text kept again is
    // found without reading every kept text. A row without them (kept before them) is never taken for another.
    ("results", "len", "INTEGER"),
    ("results", "hash", "INTEGER"),
    // The process the session is open in (what `Store::hold` was given), so another session of the folder does not
    // offer its plan as one left.
    ("sessions", "held", "TEXT"),
    // The Arena account whose key made the session's chat (its `userName`): a chat is its account's alone, so one that
    // is not found later may be another account's, not deleted.
    ("sessions", "chat_account", "TEXT"),
    // The session whose plan this one was offered and set aside (dismissed, or carried on): not offered again.
    ("sessions", "plan_left_off", "TEXT"),
    // The rating Arena has of that answer, as it was last sent (none: none there): a rating that differs is sent.
    ("messages", "rating_sent", "TEXT"),
    // A rating a fork took with the messages, untouched since: the session it came from has it in Arena (or sends it
    // there), so the fork never does, even to a chat made after its own was deleted.
    ("messages", "rating_inherited", "INTEGER"),
    // The session that carried this one's plan on: the plan left here is that session's now, and not offered again
    // (until this session changes its plan once more).
    ("sessions", "plan_taken_by", "TEXT"),
    // A result past `SPILL_BYTES`: the file in `results/` beside the store that holds it, its row's text then a
    // line saying where it is (what a build before it reads), so the store stays small and a read of it is a page.
    ("results", "file", "TEXT"),
    // Where a session came from when it was not begun here: `dotnet 7.8.3` (the older .NET Code Arena's, brought
    // over by `code-arena import legacy`). Absent for a session begun here.
    ("sessions", "origin", "TEXT"),
    // What the session has cost so far (`Cost`), added to as each turn's use is kept: the list of all sessions shows it
    // without reading their turns.
    ("sessions", "cost", "TEXT"),
];

/// A kept result past this goes to a file of its own beside the store, not into its row.
pub const SPILL_BYTES: usize = 8 * 1024 * 1024;

/// What `add_missing` adds beside the columns: their index.
const ADDED_INDEXES: &str = "CREATE INDEX IF NOT EXISTS results_by_text ON results(session, len, hash);
-- The sessions of every folder, newest first.
CREATE INDEX IF NOT EXISTS sessions_by_time ON sessions(updated);
-- Each old session brought over, by its source (`dotnet:<file's name>`): brought over once, whatever happens to the
-- session after (a session the person deletes is not brought again).
CREATE TABLE IF NOT EXISTS imports (source TEXT PRIMARY KEY, session TEXT NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;";

/// Writes `text` to a file only its owner reads (it is a tool's output, which may hold secrets).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(text.as_bytes())
}

/// Makes the folder results are kept in, only its owner's.
fn private_folder(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    let new = !dir.is_dir();
    b.create(dir)?;
    // What is kept in a new folder is lost with it when the folder's own entry is not on the disk.
    if let Some(above) = dir.parent().filter(|_| new) {
        ca_core::durable::sync_dir(above);
    }
    Ok(())
}

/// Whether the file holds exactly `text`, read a chunk at a time.
fn same_text(path: &Path, text: &str) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut rest = text.as_bytes();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return rest.is_empty(),
            Ok(n) if rest.len() >= n && rest[..n] == buf[..n] => rest = &rest[n..],
            _ => return false,
        }
    }
}

/// A text's hash as the store keeps it (FNV-1a, 64 bits, its bits as SQLite's signed integer): the same in every
/// build, since the store keeps it.
fn text_hash(text: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h as i64
}

/// How long one try of a write waits for another process's lock.
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Tries of a write that found the store busy, after the first.
const BUSY_TRIES: u32 = 3;

/// Whether another connection's lock refused it: the same asked again may well pass.
fn busy(e: &SessionError) -> bool {
    matches!(e, SessionError::Sql(rusqlite::Error::SqliteFailure(f, _))
        if matches!(f.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked))
}

/// `f`, tried again (after a short, growing pause) while the store is busy.
fn retried<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let mut tries = 0;
    loop {
        match f() {
            Err(e) if tries < BUSY_TRIES && busy(&e) => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20 * u64::from(tries)));
            }
            done => return done,
        }
    }
}

/// `f` in one write transaction, begun as a write (`BEGIN IMMEDIATE`): another process's write is waited for before
/// anything is read, so what is read is what is written over. A transaction that read first and then asked to write
/// is refused at once ("database is locked"), the busy timeout not asked.
fn writing<T>(db: &Connection, mut f: impl FnMut(&Connection) -> Result<T>) -> Result<T> {
    retried(|| {
        let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    })
}

/// Merges these fields into the details of the message at `seq` ([`Store::merge_details`]).
fn merge_in(tx: &Connection, id: &str, seq: i64, fields: &serde_json::Map<String, serde_json::Value>) -> Result<()> {
    let was: Option<Option<String>> = tx
        .query_row("SELECT details FROM messages WHERE session = ?1 AND seq = ?2", params![id, seq], |r| r.get(0))
        .optional()?;
    let Some(was) = was else { return Ok(()) };
    let mut all = was
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    let used = all.get("usage").cloned();
    for (k, v) in fields {
        if v.is_null() {
            all.remove(k);
        } else {
            all.insert(k.clone(), v.clone());
        }
    }
    let text = (!all.is_empty()).then(|| serde_json::Value::Object(all).to_string());
    tx.execute("UPDATE messages SET details = ?3 WHERE session = ?1 AND seq = ?2", params![id, seq, text])?;
    if let Some(usage) = fields.get("usage").filter(|u| u.is_object()) {
        across::used(tx, id, used.as_ref(), usage)?;
    }
    Ok(())
}

/// The columns of `ADDED` the store lacks.
fn missing(db: &Connection) -> Result<Vec<&'static (&'static str, &'static str, &'static str)>> {
    let mut out = Vec::new();
    for added in ADDED {
        let (table, column, _) = added;
        let has: i64 =
            db.query_row("SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2", params![table, column], |r| {
                r.get(0)
            })?;
        if has == 0 {
            out.push(added);
        }
    }
    Ok(out)
}

/// Adds to the store the columns of `ADDED` it lacks, in one write transaction with the look for them: two processes
/// opening the store at once add each column once, the second finding it there.
fn add_missing(db: &Connection) -> Result<()> {
    if retried(|| missing(db))?.is_empty() {
        return retried(|| added_tables(db));
    }
    writing(db, |tx| {
        for (table, column, decl) in missing(tx)? {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
            if *column == "rating_inherited" {
                forks_keep_their_parents_ratings(tx)?;
            }
        }
        added_tables(tx)
    })
}

/// The tables and indexes added within a schema's version, where the store lacks them.
fn added_tables(db: &Connection) -> Result<()> {
    db.execute_batch(ADDED_INDEXES)?;
    db.execute_batch(kept::TABLES)?;
    Ok(db.execute_batch(undo::TABLES)?)
}

/// A fork made before ratings were sent by the sync holds its parent's ratings as they were then, shared or not, and
/// none marked as sent: each is marked as Arena having it (the parent sends it, or it was sent to the fork's chat when
/// it was given there), and one the parent has as it is, or whose parent message is gone, is the parent's (inherited),
/// as a fork made now takes it. One the parent's message holds otherwise, or not at all, is the fork's own, sent again
/// to a chat made after the fork's was deleted. None shares a chat: one the fork's own only by the look of it may be
/// the parent's, changed or taken back there since the fork, which the person never offered to share from the fork.
fn forks_keep_their_parents_ratings(db: &Connection) -> Result<()> {
    let rows: Vec<(String, i64, String, bool, Option<String>)> = {
        let mut q = db.prepare(
            "SELECT m.session, m.seq, m.rating, p.seq IS NULL, p.rating FROM messages m
               JOIN sessions s ON s.id = m.session
               LEFT JOIN messages p ON p.session = s.parent AND p.seq = m.seq
             WHERE s.parent IS NOT NULL AND m.seq < s.parent_seq AND m.rating IS NOT NULL",
        )?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    for (session, seq, rating, gone, parents) in rows {
        let inherited = gone || parents.as_ref() == Some(&rating);
        let kept = match serde_json::from_str::<serde_json::Value>(&rating) {
            Ok(mut r) if r.is_object() && (inherited || r.get("share") == Some(&serde_json::Value::Bool(true))) => {
                r["share"] = serde_json::Value::Bool(false);
                r.to_string()
            }
            _ => rating,
        };
        db.execute(
            "UPDATE messages SET rating = ?3, rating_sent = ?3, rating_inherited = CASE WHEN ?4 THEN 1 END
               WHERE session = ?1 AND seq = ?2",
            params![session, seq, kept, inherited],
        )?;
    }
    Ok(())
}

/// The most plans left a folder's sessions are looked through for one to offer.
pub const PLANS_LEFT: usize = 20;

/// A plan another session of the folder left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanLeft {
    pub session: String,
    /// When that session was last worked in (milliseconds since 1970).
    pub updated: i64,
    /// The plan, as the session keeps it (JSON).
    pub plan: String,
    /// What holds that session open (`Store::hold`), when something does or did and did not let go.
    pub held: Option<String>,
}

/// Where a session stands with its chat in Arena.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatLink {
    /// Arena's chat, once made.
    pub chat: Option<String>,
    /// The branch's stamp as last read in step: asked with it, Arena says only "unchanged".
    pub stamp: Option<String>,
    /// The session went back to before messages Arena has: what it sends next goes on a branch of its own.
    pub branch: bool,
    /// Kept apart from Arena (`/sync off`, or its chat was deleted there).
    pub off: bool,
}

/// A summary Arena does not have yet, and the Arena id of the last message it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentSummary {
    pub through: i64,
    pub text: String,
    pub up_to: String,
}

/// A session as the lists show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub id: String,
    pub folder: String,
    pub title: String,
    pub model: String,
    pub mode: String,
    pub created: i64,
    pub updated: i64,
    pub messages: i64,
    pub turns: i64,
}

/// Which turns the stats read: a folder's, a session's, those since a time (milliseconds since the epoch).
#[derive(Debug, Clone, Default)]
pub struct StatsFilter {
    pub folder: Option<String>,
    pub session: Option<String>,
    pub since: Option<i64>,
}

/// One turn's stored usage, with where it belongs and when it was written.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsage {
    pub session: String,
    pub folder: String,
    /// The session's model now; the usage's own `model` says the turn's.
    pub model: String,
    pub at: i64,
    pub usage: serde_json::Value,
}

/// A message by its place in the session (from 0, never changed by a compaction) and the turn it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub seq: i64,
    pub turn: i64,
    pub message: Message,
}

/// A page of a session: its last turns, and how many came before them.
#[derive(Debug, Clone)]
pub struct Page {
    pub messages: Vec<Stored>,
    pub first_turn: i64,
    pub turns_before: i64,
    /// How many messages of these turns could not be read (their stored text is no message): left out here, and
    /// left as they are in the store.
    pub skipped: usize,
}

/// What the model reads: the last summary, then the messages after what it covers.
#[derive(Debug, Clone)]
pub struct ModelView {
    pub summary: Option<String>,
    /// The last message the summary covers.
    pub through: Option<i64>,
    pub messages: Vec<Message>,
}

/// What a call whose result was not kept reads as, in the model's view.
const RESULT_NOT_KEPT: &str = "(This result was not kept: the message that held it could not be read.)";

/// The messages as a model provider accepts them: every tool result follows the answer that made its call, and every
/// call that something else follows has a result. A message of the web chat that could not be stored (no id, no
/// readable shape) leaves one without the other; the session's own messages are not changed, only what the model
/// reads. A result with no call before it (in its answer's own run of results) is left out; a call in the middle of
/// the conversation whose result is missing gets one that says so. Calls at the very end are left to the turn, which
/// gives them their own result when it begins. Gives the messages and how many were left out or added.
pub fn repair_pairs(messages: Vec<Message>) -> (Vec<Message>, usize) {
    use ca_llm::Role;
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    let mut changed = 0;
    // The calls of the latest answer that no result has answered yet, and where that answer is in `out`.
    let mut open: Vec<String> = Vec::new();
    let mut answered_at = 0;
    let close = |out: &mut Vec<Message>, open: &mut Vec<String>, at: usize, changed: &mut usize| {
        *changed += open.len();
        let results: Vec<Message> = open.drain(..).map(|id| Message::tool(id, RESULT_NOT_KEPT)).collect();
        out.splice(at..at, results);
    };
    for m in messages {
        if m.role == Role::Tool {
            let id = m.tool_call_id.as_deref().unwrap_or("");
            match open.iter().position(|o| o == id) {
                Some(i) if !id.is_empty() => {
                    open.remove(i);
                    out.push(m);
                    answered_at = out.len();
                }
                _ => changed += 1,
            }
            continue;
        }
        // Something other than a result: the answer before it had its chance to be answered.
        close(&mut out, &mut open, answered_at, &mut changed);
        if m.role == Role::Assistant && !m.tool_calls.is_empty() {
            open = m.tool_calls.iter().map(|c| c.id.clone()).collect();
            out.push(m);
            answered_at = out.len();
        } else {
            out.push(m);
        }
    }
    (out, changed)
}

/// What bringing an old session over came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    /// Written, under this id.
    New(String),
    /// Brought over before, as this session (which may be gone since).
    Already(String),
}

pub struct Store {
    db: Connection,
    /// Held while it is open, so that no salvage moves its files away (`recover`).
    _lock: Option<std::fs::File>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl Store {
    /// Opens the store, making or upgrading it. A damaged one that no other program has open is salvaged first
    /// (`recover`), and [`recovered`] then says what came of it. One of a newer version is refused and left alone.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        recover::finish(path);
        let lock = recover::shared(path);
        let opened = Self::begin(path);
        let salvage = match &opened {
            Ok(_) => recover::marked(path),
            Err(e) => recover::damaged(e),
        };
        if !salvage {
            return opened.map(|db| Self { db, _lock: lock });
        }
        // Closed and let go: a salvage needs the files to itself.
        let failed = opened.err();
        drop(lock);
        let done = recover::salvage(path)?;
        let lock = recover::shared(path);
        match failed {
            Some(e) if !done => Err(e),
            _ => Ok(Self { db: Self::begin(path)?, _lock: lock }),
        }
    }

    /// The connection to the store at `path`, its schema made current.
    fn begin(path: &Path) -> Result<Connection> {
        let db = Connection::open(path)?;
        // Before all else: another process may be opening the store at the same time.
        db.busy_timeout(BUSY_WAIT)?;
        let read = |db: &Connection| -> Result<i64> { Ok(db.pragma_query_value(None, "user_version", |r| r.get(0))?) };
        // Before anything that writes: a store of a newer version is not touched.
        let version = retried(|| read(&db))?;
        if !(0..=SCHEMA).contains(&version) {
            return Err(SessionError::Newer { found: version });
        }
        retried(|| Ok(db.pragma_update(None, "journal_mode", "WAL")?))?;
        // A commit is on the disk when it is done: a power cut takes back no message, result or undo row whose edits
        // and commands have happened. The last two matter on macOS, where a plain fsync stops at the drive's cache.
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "fullfsync", "ON")?;
        db.pragma_update(None, "checkpoint_fullfsync", "ON")?;
        db.pragma_update(None, "foreign_keys", "ON")?;
        if version < SCHEMA {
            // A snapshot of it as it was. The upgrade is one transaction and goes on without one.
            if version > 0 {
                let dir = recover::snapshots(path);
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                if private_folder(&dir).is_ok() {
                    let _ = recover::copy_into(&db, &dir.join(format!("{name}-before-v{SCHEMA}.db")));
                }
            }
            // Read again with the write lock: another process may have made or upgraded it meanwhile.
            writing(&db, |db| {
                let version = read(db)?;
                if version == 0 {
                    db.execute_batch(CREATE)?;
                } else if (1..SCHEMA).contains(&version) {
                    if version == 1 {
                        db.execute_batch(UPGRADE_1)?;
                    }
                    if version <= 2 {
                        db.execute_batch(UPGRADE_2)?;
                    }
                    if version <= 3 {
                        db.execute_batch(UPGRADE_3)?;
                    }
                    db.execute_batch(UPGRADE_4)?;
                } else {
                    return Ok(());
                }
                Ok(db.pragma_update(None, "user_version", SCHEMA)?)
            })?;
        }
        add_missing(&db)?;
        Ok(db)
    }

    /// The file it is kept in; none for one in memory.
    pub fn file(&self) -> Option<PathBuf> {
        self.db.path().filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    pub fn in_memory() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(CREATE)?;
        add_missing(&db)?;
        Ok(Self { db, _lock: None })
    }

    /// For tests: a store that takes no more data, as on a full disk, or takes it again.
    #[doc(hidden)]
    pub fn set_full(&self, full: bool) -> Result<()> {
        let most: i64 = if full { 1 } else { 1_073_741_823 };
        self.db.query_row(&format!("PRAGMA max_page_count = {most}"), [], |_| Ok(()))?;
        Ok(())
    }

    /// An old session (the .NET Code Arena's) written as a session of this store, in one transaction, with its own
    /// times (so that it is listed where it belongs, not as new), its compactions, its tokens and ratings. `source`
    /// names it (`dotnet:<file>`): one already brought over is not brought again, whatever became of it. It is kept
    /// apart from Arena (`chat_off`) so that bringing it over sends nothing; its model is left empty (the old one may be
    /// gone: resumed, it goes on with the model the person has now, and each answer keeps the model that wrote it); the chat it was kept with in Arena is
    /// not named in the session, and no id Arena had of its messages is kept (a reference `session:n` of the old
    /// program is not the `session:seq` of this one): the session is joined to no chat, and nothing of it is sent.
    pub fn import_legacy(&self, source: &str, folder: &str, mode: &str, s: &legacy::LegacySession) -> Result<Imported> {
        self.write(|db| {
            if let Some(id) = db
                .query_row("SELECT session FROM imports WHERE source = ?1", [source], |r| r.get::<_, String>(0))
                .optional()?
            {
                return Ok(Imported::Already(id));
            }
            // The old id when it is free (it says when the session began), else one of today's.
            let free = |db: &Connection, id: &str| -> Result<bool> {
                Ok(db.query_row("SELECT COUNT(*) FROM sessions WHERE id = ?1", [id], |r| r.get::<_, i64>(0))? == 0)
            };
            let id = if !s.id.is_empty() && free(db, &s.id)? {
                s.id.clone()
            } else {
                let mut id = insert_session(db, folder, "", mode)?;
                db.execute("DELETE FROM sessions WHERE id = ?1", [&id])?;
                while !free(db, &id)? {
                    id.push('i');
                }
                id
            };
            let title = s.messages.iter().find(|m| m.begins_turn).map(|m| title_of(&m.message.content)).unwrap_or_default();
            let origin = format!("dotnet{}", s.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default());
            let linked = false; // kept apart: no Arena chat is named, so nothing here is joined to one or sent
            db.execute(
                "INSERT INTO sessions (id, folder, title, model, mode, created, updated, chat, chat_off, origin)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
                params![id, folder, title, "", mode, s.created, s.updated, None::<String>, origin],
            )?;
            let (mut turn, mut count) = (0i64, 0i64);
            // What each turn used goes on its last answer: the sum of its requests'.
            struct Used<'a> {
                last: i64,
                list: Vec<(&'a legacy::Usage, Option<&'a str>)>,
            }
            let mut used: std::collections::BTreeMap<i64, Used> = std::collections::BTreeMap::new();
            for m in &s.messages {
                if m.begins_turn {
                    turn += 1;
                } else {
                    turn = turn.max(1);
                }
                let role = serde_json::to_value(m.message.role)?.as_str().unwrap_or("user").to_string();
                let rating = m.rating.as_ref().map(|r| r.to_string());
                let details = match m.kind.as_deref() {
                    Some("note") => Some(r#"{"note":true}"#.to_string()),
                    Some("meanwhile") => Some(r#"{"takenIn":true}"#.to_string()),
                    _ => None,
                };
                let arena = m.arena.as_ref().filter(|_| linked);
                db.execute(
                    "INSERT INTO messages (session, seq, turn, role, body, at, arena, rating, rating_sent, details)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9)",
                    params![id, count, turn, role, serde_json::to_string(&m.message)?, m.at, arena, rating, details],
                )?;
                if !m.message.content.is_empty() {
                    db.execute(
                        "INSERT INTO messages_text (text, session, seq) VALUES (?1, ?2, ?3)",
                        params![m.message.content, id, count],
                    )?;
                }
                if m.message.role == ca_llm::Role::Assistant {
                    let entry = used.entry(turn).or_insert(Used { last: count, list: Vec::new() });
                    entry.last = count;
                    if let Some(u) = &m.usage {
                        entry.list.push((u, m.model.as_deref()));
                    }
                }
                count += 1;
            }
            for u in used.values().filter(|u| !u.list.is_empty()) {
                db.execute(
                    "UPDATE messages SET usage = ?3 WHERE session = ?1 AND seq = ?2",
                    params![id, u.last, legacy::turn_usage(&u.list).to_string()],
                )?;
            }
            for (through, summary) in &s.compactions {
                db.execute(
                    "INSERT OR REPLACE INTO compactions (session, through, summary, at, sent) VALUES (?1, ?2, ?3, ?4, 1)",
                    params![id, through, summary, s.messages.get(*through as usize).map_or(s.updated, |m| m.at)],
                )?;
            }
            db.execute("UPDATE sessions SET messages = ?2, turns = ?3 WHERE id = ?1", params![id, count, turn])?;
            db.execute("INSERT INTO imports (source, session, at) VALUES (?1, ?2, ?3)", params![source, id, now()])?;
            Ok(Imported::New(id))
        })
    }

    /// The sources already brought over (`import_legacy`), whatever became of their sessions.
    pub fn imported_sources(&self) -> Result<std::collections::HashSet<String>> {
        let mut q = self.db.prepare("SELECT source FROM imports")?;
        Ok(q.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<_, _>>()?)
    }

    /// Where a session came from, when it was not begun here (`dotnet 7.8.3`).
    pub fn origin(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT origin FROM sessions WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten())
    }

    /// The sessions of the store that were brought over, with where from.
    pub fn origins(&self) -> Result<std::collections::HashMap<String, String>> {
        let mut q = self.db.prepare("SELECT id, origin FROM sessions WHERE origin IS NOT NULL")?;
        Ok(q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<std::result::Result<_, _>>()?)
    }

    /// A new session in `folder`. Its id says when it began (`20261126-091530-3f2a1c`).
    pub fn create(&self, folder: &str, model: &str, mode: &str) -> Result<String> {
        self.write(|db| insert_session(db, folder, model, mode))
    }

    /// A write, alone in its transaction (see `writing`).
    fn write<T>(&self, f: impl FnMut(&Connection) -> Result<T>) -> Result<T> {
        let done = writing(&self.db, f);
        if done.as_ref().is_err_and(recover::damaged)
            && let Some(file) = self.file()
        {
            recover::mark_damaged(&file);
        }
        done
    }

    /// One statement that writes; the rows it changed.
    fn exec(&self, sql: &str, p: impl rusqlite::Params + Copy) -> Result<usize> {
        self.write(|db| Ok(db.execute(sql, p)?))
    }

    pub fn summary(&self, id: &str) -> Result<Summary> {
        self.db
            .query_row(
                "SELECT id, folder, title, model, mode, created, updated, messages, turns FROM sessions WHERE id = ?1",
                [id],
                row_summary,
            )
            .optional()?
            .ok_or_else(|| SessionError::NotFound(id.to_string()))
    }

    /// The folder's sessions, newest first.
    pub fn list(&self, folder: &str, limit: usize) -> Result<Vec<Summary>> {
        let mut q = self.db.prepare(
            "SELECT id, folder, title, model, mode, created, updated, messages, turns FROM sessions WHERE folder = ?1 AND messages > 0 ORDER BY updated DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = q.query_map(params![folder, limit as i64], row_summary)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The folder's last session that has messages.
    pub fn latest(&self, folder: &str) -> Result<Option<Summary>> {
        Ok(self.list(folder, 1)?.into_iter().next())
    }

    /// Appends a message, on disk before this returns. A person's message begins a turn. Its place is given back.
    pub fn append(&self, id: &str, message: &Message, begins_turn: bool) -> Result<i64> {
        self.write(|db| append_in(db, id, message, begins_turn))
    }

    /// Merges these fields into what the faces show with a message (`details`): each named field takes the place of
    /// one of the same name, a null one is taken away. A message that is not there is left alone.
    pub fn merge_details(&self, id: &str, seq: i64, fields: &serde_json::Map<String, serde_json::Value>) -> Result<()> {
        self.write(|tx| merge_in(tx, id, seq, fields))
    }

    /// [`Self::merge_details`] for many messages in one write: each write waits for the disk, and the calls of a long
    /// turn are hundreds.
    pub fn merge_details_of(&self, id: &str, all: &[(i64, serde_json::Map<String, serde_json::Value>)]) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
        self.write(|tx| all.iter().try_for_each(|(seq, fields)| merge_in(tx, id, *seq, fields)))
    }

    /// What the faces show with the messages from `from` on, by their places: only those that have any.
    pub fn details(&self, id: &str, from: i64) -> Result<std::collections::HashMap<i64, serde_json::Value>> {
        let mut q = self
            .db
            .prepare("SELECT seq, details FROM messages WHERE session = ?1 AND seq >= ?2 AND details IS NOT NULL")?;
        let rows = q.query_map(params![id, from], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (seq, text) = row?;
            if let Ok(v) = serde_json::from_str(&text) {
                out.insert(seq, v);
            }
        }
        Ok(out)
    }

    /// When each message from `from` on was written, by its place, in milliseconds since the epoch.
    pub fn times(&self, id: &str, from: i64) -> Result<std::collections::HashMap<i64, i64>> {
        let mut q = self.db.prepare("SELECT seq, at FROM messages WHERE session = ?1 AND seq >= ?2")?;
        let rows = q.query_map(params![id, from], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_model(&self, id: &str, model: &str, mode: &str) -> Result<()> {
        self.exec("UPDATE sessions SET model = ?2, mode = ?3 WHERE id = ?1", params![id, model, mode])?;
        Ok(())
    }

    /// The last `turns` turns, or those before `before_turn`: a page, read by the index, whatever the session's length.
    pub fn page(&self, id: &str, turns: i64, before_turn: Option<i64>) -> Result<Page> {
        let total: i64 = self.summary(id)?.turns;
        let end = before_turn.unwrap_or(total + 1);
        let first = (end - turns).max(0);
        let mut q = self.db.prepare(
            "SELECT seq, turn, body FROM messages WHERE session = ?1 AND turn >= ?2 AND turn < ?3 ORDER BY seq",
        )?;
        let rows = q.query_map(params![id, first, end], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })?;
        let mut messages = Vec::new();
        let mut skipped = 0;
        for row in rows {
            let (seq, turn, body) = row?;
            match Message::from_stored(&body) {
                Some(message) => messages.push(Stored { seq, turn, message }),
                None => skipped += 1,
            }
        }
        Ok(Page { messages, first_turn: first.max(1), turns_before: (first - 1).max(0), skipped })
    }

    /// The latest compaction: the last message it covers and its summary (none: never compacted).
    pub fn last_compaction(&self, id: &str) -> Result<Option<(i64, String)>> {
        Ok(self
            .db
            .query_row(
                "SELECT through, summary FROM compactions WHERE session = ?1 ORDER BY through DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Every compaction, the earliest first: the last message each covers and its summary.
    pub fn compactions(&self, id: &str) -> Result<Vec<(i64, String)>> {
        let mut q = self.db.prepare("SELECT through, summary FROM compactions WHERE session = ?1 ORDER BY through")?;
        let rows = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What the model reads: the latest summary and what follows it. Reading starts at the last compaction.
    pub fn model_view(&self, id: &str) -> Result<ModelView> {
        let last = self.last_compaction(id)?;
        let from = last.as_ref().map(|(t, _)| t + 1).unwrap_or(0);
        let mut q = self.db.prepare("SELECT body FROM messages WHERE session = ?1 AND seq >= ?2 ORDER BY seq")?;
        let rows = q.query_map(params![id, from], |r| r.get::<_, String>(0))?;
        let mut messages = Vec::new();
        for b in rows {
            // A message that cannot be read is not the model's to read; the session goes on without it.
            messages.extend(Message::from_stored(&b?));
        }
        let messages = repair_pairs(messages).0;
        Ok(ModelView { through: last.as_ref().map(|(t, _)| *t), summary: last.map(|(_, s)| s), messages })
    }

    /// A compaction: the model reads `summary` in place of messages up to `through`. Every message stays.
    pub fn compact(&self, id: &str, through: i64, summary: &str) -> Result<()> {
        self.exec(
            "INSERT OR REPLACE INTO compactions (session, through, summary, at) VALUES (?1, ?2, ?3, ?4)",
            params![id, through, summary, now()],
        )?;
        Ok(())
    }

    /// A fork: a new session in the same folder with this one's messages before `before` (all of them: `None`), its
    /// summaries, results kept aside, plan, goals and the copies `/rewind` puts back. It has no chat in Arena yet (its own is made when it syncs, with
    /// all of it); the session it came from stays as it was. The new id.
    ///
    /// The ratings it takes are shown and counted as they were, but are the session's it came from: that session
    /// sends each to Arena (once, to its own chat), so the fork never sends them, and none shares the chat (the
    /// person was offered to share the other one). A rating changed in the fork is the fork's, sent to its chat.
    pub fn fork(&self, id: &str, before: Option<i64>) -> Result<String> {
        self.write(|tx| {
            let s = self.summary(id)?;
            let cut = before.unwrap_or(s.messages).clamp(0, s.messages);
            let new = insert_session(tx, &s.folder, &s.model, &s.mode)?;
            tx.execute(
                "INSERT INTO messages (session, seq, turn, role, body, at, details, usage, rating) SELECT ?2, seq, turn, role, body, at, details, usage, rating FROM messages WHERE session = ?1 AND seq < ?3",
                params![id, new, cut],
            )?;
            let rated: Vec<(i64, String)> = {
                let mut q = tx.prepare("SELECT seq, rating FROM messages WHERE session = ?1 AND rating IS NOT NULL")?;
                q.query_map([&new], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
            };
            for (seq, rating) in rated {
                let mut r: serde_json::Value = serde_json::from_str(&rating)?;
                r["share"] = serde_json::Value::Bool(false);
                tx.execute(
                    "UPDATE messages SET rating = ?3, rating_sent = ?3, rating_inherited = 1 WHERE session = ?1 AND seq = ?2",
                    params![new, seq, r.to_string()],
                )?;
            }
            tx.execute(
                "INSERT INTO messages_text (text, session, seq) SELECT text, ?2, seq FROM messages_text WHERE session = ?1 AND seq < ?3",
                params![id, new, cut],
            )?;
            tx.execute(
                "INSERT INTO compactions (session, through, summary, at) SELECT ?2, through, summary, at FROM compactions WHERE session = ?1 AND through < ?3",
                params![id, new, cut],
            )?;
            tx.execute(
                "INSERT INTO results (session, id, text, len, hash, file) SELECT ?2, id, text, len, hash, file FROM results WHERE session = ?1",
                params![id, new],
            )?;
            let turns: i64 =
                tx.query_row("SELECT COALESCE(MAX(turn), 0) FROM messages WHERE session = ?1", [&new], |r| r.get(0))?;
            let whole = cut == s.messages;
            tx.execute(
                "UPDATE sessions SET messages = ?2, turns = ?3, title = ?4, parent = ?5, parent_seq = ?6,
                   plan = CASE WHEN ?7 THEN (SELECT plan FROM sessions WHERE id = ?5) END, plan_sent = 0,
                   goals = CASE WHEN ?7 THEN (SELECT goals FROM sessions WHERE id = ?5) END, goals_sent = 0
                 WHERE id = ?1",
                params![new, cut, turns, s.title, id, cut, whole],
            )?;
            undo::forked(tx, id, &new, cut)?;
            Ok(new)
        })
    }

    /// What the turn just ended used (`{prompt, cached, completion, ms, tools_ms?, wait_ms?, model, cost?}`), kept on
    /// the model's last message after the turn's request (kept as message `request`): the answer's footer, shown
    /// again after a reload. Whether it was kept: a turn the model said nothing in (stopped at once) has no message of
    /// the model's to keep it on.
    pub fn set_usage(&self, id: &str, request: i64, usage: &serde_json::Value) -> Result<bool> {
        self.write(|db| {
            let place: Option<(i64, Option<String>)> = db
                .query_row(
                    "SELECT seq, usage FROM messages WHERE session = ?1 AND role = 'assistant' AND seq > ?2
                       ORDER BY seq DESC LIMIT 1",
                    params![id, request],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((seq, before)) = place else { return Ok(false) };
            db.execute(
                "UPDATE messages SET usage = ?3 WHERE session = ?1 AND seq = ?2",
                params![id, seq, usage.to_string()],
            )?;
            across::used(db, id, before.and_then(|b| serde_json::from_str(&b).ok()).as_ref(), usage)?;
            Ok(true)
        })
    }

    /// What the turns of messages `from` on used, by the place of the message each is kept on.
    pub fn usages(&self, id: &str, from: i64) -> Result<std::collections::HashMap<i64, serde_json::Value>> {
        let mut q = self
            .db
            .prepare("SELECT seq, usage FROM messages WHERE session = ?1 AND seq >= ?2 AND usage IS NOT NULL")?;
        let rows = q.query_map(params![id, from], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (seq, usage) = row?;
            out.insert(seq, serde_json::from_str(&usage)?);
        }
        Ok(out)
    }

    /// What every turn of the store used, for the stats: each turn's stored usage (on its last answer, or on its
    /// request when the model said nothing) with the session and folder it belongs to and when it was written.
    /// A fork's turns from before its cut are its parent's, not counted again. Oldest first.
    pub fn turn_usages(&self, filter: &StatsFilter) -> Result<Vec<TurnUsage>> {
        let mut q = self.db.prepare(
            "SELECT m.session, s.folder, s.model, m.at, m.usage, m.details FROM messages m
               JOIN sessions s ON s.id = m.session
             WHERE (m.usage IS NOT NULL OR (m.role = 'user' AND m.details LIKE '%\"usage\"%'))
               AND (s.parent IS NULL OR m.seq >= s.parent_seq)
               AND (?1 IS NULL OR s.folder = ?1) AND (?2 IS NULL OR m.session = ?2) AND m.at >= ?3
             ORDER BY m.at, m.session, m.seq",
        )?;
        let rows = q.query_map(params![filter.folder, filter.session, filter.since.unwrap_or(0)], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (session, folder, model, at, usage, details) = row?;
            // A stored usage that cannot be read is left out: a count of the rest is still right.
            let usage = usage.and_then(|u| serde_json::from_str::<serde_json::Value>(&u).ok()).or_else(|| {
                details.and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok()?.get("usage").cloned())
            });
            if let Some(usage) = usage.filter(serde_json::Value::is_object) {
                out.push(TurnUsage { session, folder, model, at, usage });
            }
        }
        Ok(out)
    }

    /// How many calls of tools the sessions made (a result message each), within the filter.
    pub fn tool_calls(&self, filter: &StatsFilter) -> Result<u64> {
        let n: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM messages m JOIN sessions s ON s.id = m.session
             WHERE m.role = 'tool' AND (s.parent IS NULL OR m.seq >= s.parent_seq)
               AND (?1 IS NULL OR s.folder = ?1) AND (?2 IS NULL OR m.session = ?2) AND m.at >= ?3",
            params![filter.folder, filter.session, filter.since.unwrap_or(0)],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// The person's rating of the answer kept as message `seq` (`{up, reason?, comment?, share?}`; none: taken
    /// back), shown again after a reload. Only a message of the model's takes one.
    /// A fork's rating changed is its own from then on.
    pub fn set_rating(&self, id: &str, seq: i64, rating: Option<&serde_json::Value>) -> Result<()> {
        self.exec(
            "UPDATE messages SET rating = ?3, rating_inherited = CASE WHEN rating IS ?3 THEN rating_inherited END
               WHERE session = ?1 AND seq = ?2 AND role = 'assistant'",
            params![id, seq, rating.map(|r| r.to_string())],
        )?;
        Ok(())
    }

    /// The person's rating of the answer kept as message `seq` (none: taken back), the only one of the messages from
    /// `from` to before `to` (none: to the end): any other there is taken back (an earlier last step of the same
    /// question's answer, before a job's end or a goal's turn went on from it). What Arena has of each stays, so the
    /// sync takes back there what is taken back here.
    pub fn set_rating_alone(
        &self,
        id: &str,
        seq: i64,
        (from, to): (i64, Option<i64>),
        rating: Option<&serde_json::Value>,
    ) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE messages SET rating = NULL, rating_inherited = NULL
                   WHERE session = ?1 AND seq >= ?2 AND seq < ?3 AND seq != ?4 AND rating IS NOT NULL",
                params![id, from, to.unwrap_or(i64::MAX), seq],
            )?;
            tx.execute(
                "UPDATE messages SET rating = ?3, rating_inherited = CASE WHEN rating IS ?3 THEN rating_inherited END
                   WHERE session = ?1 AND seq = ?2 AND role = 'assistant'",
                params![id, seq, rating.map(|r| r.to_string())],
            )?;
            Ok(())
        })
    }

    /// The model's last message from `from` to before `to` (none: to the end): where the answer to a question
    /// begun at `from` is kept, its rating with it.
    pub fn last_answer(&self, id: &str, from: i64, to: Option<i64>) -> Result<Option<i64>> {
        Ok(self.db.query_row(
            "SELECT MAX(seq) FROM messages WHERE session = ?1 AND seq >= ?2 AND seq < ?3 AND role = 'assistant'",
            params![id, from, to.unwrap_or(i64::MAX)],
            |r| r.get(0),
        )?)
    }

    /// The ratings of the answers of messages `from` on, by the place of the message each is kept on.
    pub fn ratings(&self, id: &str, from: i64) -> Result<std::collections::HashMap<i64, serde_json::Value>> {
        let mut q = self
            .db
            .prepare("SELECT seq, rating FROM messages WHERE session = ?1 AND seq >= ?2 AND rating IS NOT NULL")?;
        let rows = q.query_map(params![id, from], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (seq, rating) = row?;
            out.insert(seq, serde_json::from_str(&rating)?);
        }
        Ok(out)
    }

    /// The ratings Arena does not have as they are now, of answers it has: each answer's place, its id in Arena and
    /// the rating to send (none: taken back, to take back there too).
    pub fn ratings_unsent(&self, id: &str) -> Result<Vec<(i64, String, Option<serde_json::Value>)>> {
        let mut q = self.db.prepare(
            "SELECT seq, arena, rating FROM messages WHERE session = ?1 AND arena IS NOT NULL
               AND rating IS NOT rating_sent ORDER BY seq",
        )?;
        let rows = q.query_map(params![id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, arena, rating) = row?;
            out.push((seq, arena, rating.map(|r| serde_json::from_str(&r)).transpose()?));
        }
        Ok(out)
    }

    /// What Arena has now of the rating of the answer kept as message `seq`: the rating sent (none: none there). A
    /// rating changed while it was sent differs from it, and is sent next.
    pub fn rating_sent(&self, id: &str, seq: i64, sent: Option<&serde_json::Value>) -> Result<()> {
        self.exec(
            "UPDATE messages SET rating_sent = ?3 WHERE session = ?1 AND seq = ?2",
            params![id, seq, sent.map(|r| r.to_string())],
        )?;
        Ok(())
    }

    /// How many of the session's answers were rated up, and how many down.
    pub fn rating_counts(&self, id: &str) -> Result<(usize, usize)> {
        let mut q = self.db.prepare("SELECT rating FROM messages WHERE session = ?1 AND rating IS NOT NULL")?;
        let rows = q.query_map(params![id], |r| r.get::<_, String>(0))?;
        let (mut up, mut down) = (0, 0);
        for row in rows {
            match serde_json::from_str::<serde_json::Value>(&row?)?["up"].as_bool() {
                Some(true) => up += 1,
                Some(false) => down += 1,
                None => {}
            }
        }
        Ok((up, down))
    }

    /// The session a fork was made from, and how many of its messages it took.
    pub fn parent(&self, id: &str) -> Result<Option<(String, i64)>> {
        Ok(self
            .db
            .query_row("SELECT parent, parent_seq FROM sessions WHERE id = ?1", [id], |r| {
                Ok(r.get::<_, Option<String>>(0)?.zip(r.get::<_, Option<i64>>(1)?))
            })
            .optional()?
            .flatten())
    }

    /// The session cut back to before message `seq` (a rewind): later messages and compactions go. The copies of what
    /// the later turns wrote are the turn's before them (see `undo.rs`).
    pub fn truncate(&self, id: &str, seq: i64) -> Result<()> {
        let unnamed = self.write(|tx| {
            let sent: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE session = ?1 AND seq >= ?2 AND arena IS NOT NULL",
                params![id, seq],
                |r| r.get(0),
            )?;
            if sent > 0 {
                tx.execute("UPDATE sessions SET chat_branch = 1 WHERE id = ?1", [id])?;
            }
            tx.execute("DELETE FROM messages WHERE session = ?1 AND seq >= ?2", params![id, seq])?;
            tx.execute("DELETE FROM messages_text WHERE session = ?1 AND seq >= ?2", params![id, seq])?;
            tx.execute("DELETE FROM compactions WHERE session = ?1 AND through >= ?2", params![id, seq])?;
            let turns: i64 =
                tx.query_row("SELECT COALESCE(MAX(turn), 0) FROM messages WHERE session = ?1", [id], |r| r.get(0))?;
            tx.execute(
                "UPDATE sessions SET messages = ?2, turns = ?3, updated = ?4 WHERE id = ?1",
                params![id, seq, turns, now()],
            )?;
            undo::fold(tx, id, seq)
        })?;
        self.let_go_undo(unnamed);
        Ok(())
    }

    /// A tool result kept aside (`r1`, `r2`…), for `read_result`. The same text kept again keeps its name, so a pass
    /// over the session again stores nothing twice: it is found by its length and its hash, and only a text of both
    /// is read to be compared. One past [`SPILL_BYTES`] is kept in a file beside the store ([`Store::result_file`]).
    pub fn keep_result(&self, id: &str, text: &str) -> Result<String> {
        self.keep_result_past(id, text, SPILL_BYTES)
    }

    fn keep_result_past(&self, id: &str, text: &str, spill: usize) -> Result<String> {
        let (len, hash) = (text.len() as i64, text_hash(text));
        let folder = self.results_folder();
        // The files written, by every try of the write (it is tried again when the store is busy, and may not end).
        let written = std::cell::RefCell::new(Vec::<String>::new());
        let kept = self.write(|db| {
            let mut same = db
                .prepare_cached("SELECT id, text, file FROM results WHERE session = ?1 AND len = ?2 AND hash = ?3")?;
            let mut rows = same.query(params![id, len, hash])?;
            while let Some(r) = rows.next()? {
                let file: Option<String> = r.get(2)?;
                let found = match (&file, &folder) {
                    (Some(f), Some(dir)) => same_text(&dir.join(f), text),
                    (Some(_), None) => false,
                    (None, _) => r.get_ref(1)?.as_str().is_ok_and(|t| t == text),
                };
                if found {
                    return Ok(r.get(0)?);
                }
            }
            let n: i64 = db.query_row("SELECT COUNT(*) FROM results WHERE session = ?1", [id], |r| r.get(0))?;
            let rid = format!("r{}", n + 1);
            let spilled = folder.as_ref().filter(|_| text.len() > spill).and_then(|dir| {
                let name = format!("{id}-{rid}.txt");
                private_folder(dir).ok()?;
                written.borrow_mut().push(name.clone());
                ca_core::durable::write_private(&dir.join(&name), text.as_bytes()).ok()?;
                Some(name)
            });
            let row_text = match &spilled {
                Some(name) => format!(
                    "(A result of {} bytes, kept in the file results/{name} beside the session store: Code Arena 1.8 or later reads it.)",
                    text.len()
                ),
                None => text.to_string(),
            };
            db.execute(
                "INSERT INTO results (session, id, text, len, hash, file) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, rid, row_text, len, hash, spilled],
            )?;
            Ok(rid)
        });
        // A file no row names (a try that did not end in the store) is let go.
        if let Some(dir) = &folder {
            for name in written.into_inner() {
                let named: Result<bool> = self
                    .db
                    .query_row("SELECT EXISTS (SELECT 1 FROM results WHERE file = ?1)", [&name], |r| r.get(0))
                    .map_err(Into::into);
                if !named.unwrap_or(true) {
                    let _ = std::fs::remove_file(dir.join(&name));
                }
            }
        }
        kept
    }

    /// Where results past [`SPILL_BYTES`] are kept: `results/` beside the store's file (none for a store in memory).
    fn results_folder(&self) -> Option<PathBuf> {
        let db = self.db.path().filter(|p| !p.is_empty())?;
        Some(Path::new(db).parent()?.join("results"))
    }

    /// The file a result kept as `rid` is in, when it was past [`SPILL_BYTES`] (read it in pages, never whole).
    pub fn result_file(&self, id: &str, rid: &str) -> Result<Option<PathBuf>> {
        let name: Option<Option<String>> = self
            .db
            .query_row("SELECT file FROM results WHERE session = ?1 AND id = ?2", params![id, rid], |r| r.get(0))
            .optional()?;
        Ok(name.flatten().and_then(|n| Some(self.results_folder()?.join(n))))
    }

    /// The length in bytes of the result kept as `rid`, when the session keeps one by that name: what tells a handle
    /// a result names from one it only quotes.
    pub fn result_len(&self, id: &str, rid: &str) -> Result<Option<usize>> {
        let n: Option<i64> = self
            .db
            .query_row(
                "SELECT COALESCE(len, length(CAST(text AS BLOB))) FROM results WHERE session = ?1 AND id = ?2",
                params![id, rid],
                |r| r.get(0),
            )
            .optional()?;
        Ok(n.map(|n| n as usize))
    }

    /// The text of the result kept as `rid`, whole (from its file, when it was past [`SPILL_BYTES`]).
    pub fn result(&self, id: &str, rid: &str) -> Result<Option<String>> {
        if let Some(f) = self.result_file(id, rid)? {
            return std::fs::read_to_string(&f)
                .map(Some)
                .map_err(|e| SessionError::File(format!("{}: {e}", f.display())));
        }
        Ok(self
            .db
            .query_row("SELECT text FROM results WHERE session = ?1 AND id = ?2", params![id, rid], |r| r.get(0))
            .optional()?)
    }

    /// The answer being written, kept every few seconds; a crash leaves it to be recovered.
    pub fn draft(&self, id: &str, content: &str, reasoning: &str) -> Result<()> {
        self.exec(
            "INSERT OR REPLACE INTO drafts (session, content, reasoning, at) VALUES (?1, ?2, ?3, ?4)",
            params![id, content, reasoning, now()],
        )?;
        Ok(())
    }

    /// A draft left by a run that ended before its answer did, appended as the answer it got to.
    pub fn recover_draft(&self, id: &str) -> Result<Option<Message>> {
        self.write(|db| {
            let d: Option<(String, String)> = db
                .query_row("SELECT content, reasoning FROM drafts WHERE session = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let Some((content, reasoning)) = d else { return Ok(None) };
            let mut m = Message::assistant(format!("{content}\n\n(Code Arena closed before this answer ended.)"));
            m.reasoning = (!reasoning.is_empty()).then_some(reasoning);
            append_in(db, id, &m, false)?;
            Ok(Some(m))
        })
    }

    /// Where the session stands with its chat in Arena.
    pub fn chat_link(&self, id: &str) -> Result<ChatLink> {
        self.db
            .query_row("SELECT chat, chat_stamp, chat_branch, chat_off FROM sessions WHERE id = ?1", [id], |r| {
                Ok(ChatLink {
                    chat: r.get(0)?,
                    stamp: r.get(1)?,
                    branch: r.get::<_, i64>(2)? != 0,
                    off: r.get::<_, i64>(3)? != 0,
                })
            })
            .optional()?
            .ok_or_else(|| SessionError::NotFound(id.to_string()))
    }

    /// The session is kept with this chat from now on.
    pub fn link_chat(&self, id: &str, chat: &str) -> Result<()> {
        self.exec("UPDATE sessions SET chat = ?2, chat_off = 0 WHERE id = ?1", params![id, chat])?;
        Ok(())
    }

    /// The account the session's chat was made by (none: not known).
    pub fn chat_account(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT chat_account FROM sessions WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten())
    }

    /// The account the session's chat is of.
    pub fn set_chat_account(&self, id: &str, account: &str) -> Result<()> {
        self.exec("UPDATE sessions SET chat_account = ?2 WHERE id = ?1", params![id, account])?;
        Ok(())
    }

    /// Kept apart from Arena (or with it again).
    pub fn set_chat_off(&self, id: &str, off: bool) -> Result<()> {
        self.exec("UPDATE sessions SET chat_off = ?2 WHERE id = ?1", params![id, off as i64])?;
        Ok(())
    }

    /// The chat is gone (deleted in Arena): what the session sent there is forgotten, so it goes again to a new one,
    /// its ratings too (a fork's taken ratings were never sent there, and are not sent).
    pub fn forget_chat(&self, id: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE sessions SET chat = NULL, chat_stamp = NULL, chat_branch = 0 WHERE id = ?1", [id])?;
            tx.execute("UPDATE messages SET arena = NULL WHERE session = ?1", [id])?;
            tx.execute(
                "UPDATE messages SET rating_sent = NULL WHERE session = ?1 AND rating_inherited IS NOT 1",
                [id],
            )?;
            tx.execute("UPDATE compactions SET sent = 0 WHERE session = ?1", [id])?;
            Ok(())
        })
    }

    pub fn set_chat_stamp(&self, id: &str, stamp: Option<&str>) -> Result<()> {
        self.exec("UPDATE sessions SET chat_stamp = ?2 WHERE id = ?1", params![id, stamp])?;
        Ok(())
    }

    pub fn set_chat_branch(&self, id: &str, branch: bool) -> Result<()> {
        self.exec("UPDATE sessions SET chat_branch = ?2 WHERE id = ?1", params![id, branch as i64])?;
        Ok(())
    }

    /// The last message Arena has, and its id there.
    pub fn last_sent(&self, id: &str) -> Result<Option<(i64, String)>> {
        Ok(self
            .db
            .query_row(
                "SELECT seq, arena FROM messages WHERE session = ?1 AND arena IS NOT NULL ORDER BY seq DESC LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Arena's id for a message, when it has it.
    pub fn arena_id(&self, id: &str, seq: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT arena FROM messages WHERE session = ?1 AND seq = ?2", params![id, seq], |r| r.get(0))
            .optional()?
            .flatten())
    }

    /// The first messages Arena does not have, after the last it has, in order.
    pub fn unsent(&self, id: &str, limit: usize) -> Result<Vec<Stored>> {
        let after = self.last_sent(id)?.map(|(s, _)| s).unwrap_or(-1);
        let mut q = self.db.prepare(
            "SELECT seq, turn, body FROM messages WHERE session = ?1 AND seq > ?2 AND arena IS NULL ORDER BY seq LIMIT ?3",
        )?;
        let rows = q.query_map(params![id, after, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (seq, turn, body) = row?;
            if let Some(message) = Message::from_stored(&body) {
                out.push(Stored { seq, turn, message });
            }
        }
        Ok(out)
    }

    /// The ids of every call the session keeps, those a compaction summarized for the model among them: a new call is
    /// given an id none of them has. Read in the store, whatever the session's length.
    pub fn call_ids(&self, id: &str) -> Result<std::collections::HashSet<String>> {
        let mut q = self.db.prepare(
            "SELECT DISTINCT json_extract(c.value, '$.id') FROM messages m, json_each(m.body, '$.tool_calls') c
             WHERE m.session = ?1 AND m.role = 'assistant'",
        )?;
        let rows = q.query_map([id], |r| r.get::<_, Option<String>>(0))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.extend(row?);
        }
        Ok(out)
    }

    /// The name of the tool a call id belongs to, from the last messages before `seq` (a result's tool, for Arena).
    pub fn call_name(&self, id: &str, before: i64, call: &str) -> Result<Option<String>> {
        let mut q = self.db.prepare(
            "SELECT body FROM messages WHERE session = ?1 AND seq < ?2 AND role = 'assistant' ORDER BY seq DESC LIMIT 20",
        )?;
        let rows = q.query_map(params![id, before], |r| r.get::<_, String>(0))?;
        for b in rows {
            let Some(m) = Message::from_stored(&b?) else { continue };
            if let Some(c) = m.tool_calls.iter().find(|c| c.id == call) {
                return Ok(Some(c.name.clone()));
            }
        }
        Ok(None)
    }

    /// Arena took these messages: each place with its id there. What the session sends next follows them.
    pub fn mark_sent(&self, id: &str, sent: &[(i64, String)]) -> Result<()> {
        self.write(|tx| {
            for (seq, arena) in sent {
                tx.execute("UPDATE messages SET arena = ?3 WHERE session = ?1 AND seq = ?2", params![id, seq, arena])?;
            }
            tx.execute("UPDATE sessions SET chat_branch = 0 WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// A message the web added, kept with its id there: the next turn's model reads it.
    pub fn append_from_arena(&self, id: &str, message: &Message, arena: &str, begins_turn: bool) -> Result<i64> {
        self.write(|db| {
            let seq = append_in(db, id, message, begins_turn)?;
            db.execute("UPDATE messages SET arena = ?3 WHERE session = ?1 AND seq = ?2", params![id, seq, arena])?;
            Ok(seq)
        })
    }

    /// The last summary Arena does not have, once Arena has the message it covers up to.
    pub fn unsent_summary(&self, id: &str) -> Result<Option<UnsentSummary>> {
        Ok(self
            .db
            .query_row(
                "SELECT c.through, c.summary, m.arena FROM compactions c JOIN messages m ON m.session = c.session AND m.seq = c.through
                 WHERE c.session = ?1 AND c.sent = 0 AND m.arena IS NOT NULL ORDER BY c.through DESC LIMIT 1",
                [id],
                |r| Ok(UnsentSummary { through: r.get(0)?, text: r.get(1)?, up_to: r.get(2)? }),
            )
            .optional()?)
    }

    /// Arena has the summary up to `through` (and every one before it).
    pub fn summary_sent(&self, id: &str, through: i64) -> Result<()> {
        self.exec("UPDATE compactions SET sent = 1 WHERE session = ?1 AND through <= ?2", params![id, through])?;
        Ok(())
    }

    /// The place of the message Arena knows by this id.
    pub fn seq_by_arena(&self, id: &str, arena: &str) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row("SELECT seq FROM messages WHERE session = ?1 AND arena = ?2", params![id, arena], |r| r.get(0))
            .optional()?)
    }

    /// A summary the web's compaction wrote, kept as Arena has it already.
    pub fn compact_from_arena(&self, id: &str, through: i64, summary: &str) -> Result<()> {
        self.exec(
            "INSERT OR REPLACE INTO compactions (session, through, summary, at, sent) VALUES (?1, ?2, ?3, ?4, 1)",
            params![id, through, summary, now()],
        )?;
        Ok(())
    }

    /// The session's working plan changed (JSON; none: cleared): kept, and to be sent to Arena. A plan carried on
    /// elsewhere and changed here again is this session's own once more.
    pub fn set_plan(&self, id: &str, plan: Option<&str>) -> Result<()> {
        self.exec(
            "UPDATE sessions SET plan = ?2, plan_sent = 0, plan_taken_by = NULL, updated = ?3 WHERE id = ?1",
            params![id, plan, now()],
        )?;
        Ok(())
    }

    pub fn plan(&self, id: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT plan FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    /// The plan, when Arena does not have its latest change: `Some(None)` for a plan cleared.
    pub fn plan_unsent(&self, id: &str) -> Result<Option<Option<String>>> {
        Ok(self
            .db
            .query_row("SELECT plan FROM sessions WHERE id = ?1 AND plan_sent = 0", [id], |r| r.get(0))
            .optional()?)
    }

    pub fn plan_sent(&self, id: &str, plan: Option<&str>) -> Result<()> {
        // Only the plan that went: one changed meanwhile goes too.
        self.exec("UPDATE sessions SET plan_sent = 1 WHERE id = ?1 AND plan IS ?2", params![id, plan])?;
        Ok(())
    }

    /// The session's goals changed (JSON; none: cleared): kept, and to be sent to Arena.
    pub fn set_goals(&self, id: &str, goals: Option<&str>) -> Result<()> {
        self.exec("UPDATE sessions SET goals = ?2, goals_sent = 0 WHERE id = ?1", params![id, goals])?;
        Ok(())
    }

    pub fn goals(&self, id: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT goals FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    pub fn goals_unsent(&self, id: &str) -> Result<Option<Option<String>>> {
        Ok(self
            .db
            .query_row("SELECT goals FROM sessions WHERE id = ?1 AND goals_sent = 0", [id], |r| r.get(0))
            .optional()?)
    }

    pub fn goals_sent(&self, id: &str, goals: Option<&str>) -> Result<()> {
        self.exec("UPDATE sessions SET goals_sent = 1 WHERE id = ?1 AND goals IS ?2", params![id, goals])?;
        Ok(())
    }

    /// The plans other sessions of the folder left, the latest first (at most [`PLANS_LEFT`]), with what holds
    /// each session open, for `/plan resume` and the offer of a new session. A plan another session carried on is
    /// that session's: not left here.
    pub fn plans_left(&self, folder: &str, except: &str) -> Result<Vec<PlanLeft>> {
        let mut q = self.db.prepare(
            "SELECT id, updated, plan, held FROM sessions WHERE folder = ?1 AND id <> ?2 AND plan IS NOT NULL AND plan_taken_by IS NULL ORDER BY updated DESC LIMIT ?3",
        )?;
        let rows = q.query_map(params![folder, except, PLANS_LEFT as i64], |r| {
            Ok(PlanLeft { session: r.get(0)?, updated: r.get(1)?, plan: r.get(2)?, held: r.get(3)? })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The session is open in the process `by` (none: no longer): the process lets go of any other it held.
    pub fn hold(&self, id: &str, by: Option<&str>) -> Result<()> {
        self.write(|db| {
            if let Some(b) = by {
                db.execute("UPDATE sessions SET held = NULL WHERE held = ?1 AND id <> ?2", params![b, id])?;
            }
            db.execute("UPDATE sessions SET held = ?2 WHERE id = ?1", params![id, by])?;
            Ok(())
        })
    }

    /// What holds the session open, as [`Store::hold`] was told (none: nothing does).
    pub fn held(&self, id: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT held FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten())
    }

    /// The process `by` let go of the session (it ended, or moved to another): no longer held, unless another holds
    /// it by now.
    pub fn let_go(&self, id: &str, by: &str) -> Result<()> {
        self.exec("UPDATE sessions SET held = NULL WHERE id = ?1 AND held = ?2", params![id, by])?;
        Ok(())
    }

    /// The session whose plan this one set aside, offered as left.
    pub fn plan_left_off(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT plan_left_off FROM sessions WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    pub fn set_plan_left_off(&self, id: &str, from: &str) -> Result<()> {
        self.exec("UPDATE sessions SET plan_left_off = ?2 WHERE id = ?1", params![id, from])?;
        Ok(())
    }

    /// The plan session `from` left was carried on by session `by`: it is no longer offered as left (its row keeps
    /// it, for `from` resumed).
    pub fn plan_taken(&self, from: &str, by: &str) -> Result<()> {
        self.exec("UPDATE sessions SET plan_taken_by = ?2 WHERE id = ?1", params![from, by])?;
        Ok(())
    }

    /// The session kept with this chat, if there is one.
    pub fn by_chat(&self, chat: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT id FROM sessions WHERE chat = ?1 ORDER BY updated DESC LIMIT 1", [chat], |r| r.get(0))
            .optional()?)
    }

    /// Messages of the folder's sessions that hold every word, or a word starting with it (so a word half typed
    /// finds: "pars" finds "parser"): (session, seq, a line of the text), the best match first.
    pub fn search(&self, folder: &str, words: &str, limit: usize) -> Result<Vec<(String, i64, String)>> {
        self.search_in(folder, words, limit, Scope::All)
    }

    /// [`Store::search`] in `scope`: the sessions are chosen in the query, so the limit counts only what is wanted (the
    /// session being worked in, always the newest, cannot fill it and hide the others). The best match (bm25: terms
    /// that are rarer and a message that is shorter) first, then the newer session, then the earlier message.
    pub fn search_in(
        &self,
        folder: &str,
        words: &str,
        limit: usize,
        scope: Scope<'_>,
    ) -> Result<Vec<(String, i64, String)>> {
        let query =
            words.split_whitespace().map(|w| format!("\"{}\"*", w.replace('"', ""))).collect::<Vec<_>>().join(" ");
        if query.is_empty() {
            return Ok(vec![]);
        }
        let (clause, session) = match scope {
            Scope::All => ("", ""),
            Scope::Own(s) => ("AND t.session = ?4", s),
            Scope::Others(s) => ("AND t.session != ?4", s),
        };
        let mut q = self.db.prepare(&format!(
            "SELECT t.session, t.seq, snippet(messages_text, 0, '', '', '…', 12) FROM messages_text t JOIN sessions s ON s.id = t.session
             WHERE messages_text MATCH ?1 AND s.folder = ?2 {clause} ORDER BY bm25(messages_text), s.updated DESC, t.seq LIMIT ?3"
        ))?;
        let map = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
        let rows = if clause.is_empty() {
            q.query_map(params![query, folder, limit as i64], map)?.collect::<std::result::Result<Vec<_>, _>>()?
        } else {
            q.query_map(params![query, folder, limit as i64, session], map)?
                .collect::<std::result::Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }
}

/// Which sessions a search looks in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope<'a> {
    /// Every session of the folder.
    All,
    /// This session only.
    Own(&'a str),
    /// Every session of the folder but this one.
    Others(&'a str),
}

/// `Store::append`, inside a write transaction.
fn append_in(tx: &Connection, id: &str, message: &Message, begins_turn: bool) -> Result<i64> {
    let (messages, turns): (i64, i64) = tx
        .query_row("SELECT messages, turns FROM sessions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| SessionError::NotFound(id.to_string()))?;
    let turn = if begins_turn { turns + 1 } else { turns.max(1) };
    let role = serde_json::to_value(message.role)?.as_str().unwrap_or("user").to_string();
    let body = serde_json::to_string(message)?;
    let at = now();
    tx.execute(
        "INSERT INTO messages (session, seq, turn, role, body, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, messages, turn, role, body, at],
    )?;
    if !message.content.is_empty() {
        tx.execute(
            "INSERT INTO messages_text (text, session, seq) VALUES (?1, ?2, ?3)",
            params![message.content, id, messages],
        )?;
    }
    let title_update = if begins_turn && messages == 0 { Some(title_of(&message.content)) } else { None };
    tx.execute(
        "UPDATE sessions SET messages = ?2, turns = ?3, updated = ?4, title = COALESCE(?5, title) WHERE id = ?1",
        params![id, messages + 1, turn, at, title_update],
    )?;
    tx.execute("DELETE FROM drafts WHERE session = ?1", [id])?;
    Ok(messages)
}

/// A new session's row; its id.
fn insert_session(db: &Connection, folder: &str, model: &str, mode: &str) -> Result<String> {
    let t = chrono::Local::now();
    let id =
        format!("{}-{:06x}", t.format("%Y%m%d-%H%M%S"), (t.timestamp_subsec_nanos() ^ std::process::id()) & 0xff_ffff);
    let at = now();
    db.execute(
        "INSERT INTO sessions (id, folder, model, mode, created, updated) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![id, folder, model, mode, at],
    )?;
    Ok(id)
}

fn row_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        id: r.get(0)?,
        folder: r.get(1)?,
        title: r.get(2)?,
        model: r.get(3)?,
        mode: r.get(4)?,
        created: r.get(5)?,
        updated: r.get(6)?,
        messages: r.get(7)?,
        turns: r.get(8)?,
    })
}

/// A session's title: its first message's first line, cut at 80 characters.
fn title_of(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(79).collect::<String>())
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::ToolCall;

    fn turn(s: &Store, id: &str, n: usize) {
        s.append(id, &Message::user(format!("question {n}")), true).expect("user");
        let mut a = Message::assistant("");
        a.tool_calls.push(ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() });
        s.append(id, &a, false).expect("call");
        s.append(id, &Message::tool(format!("c{n}"), "result"), false).expect("result");
        s.append(id, &Message::assistant(format!("answer {n}")), false).expect("answer");
    }

    #[test]
    fn a_store_of_a_newer_version_is_refused_and_left_where_it_is() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        // The newer program has it open, its last commit still in the WAL.
        let newer = Connection::open(&path).expect("open");
        newer.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())).expect("wal");
        newer
            .execute_batch("CREATE TABLE later (x); INSERT INTO later VALUES (1); PRAGMA user_version = 99;")
            .expect("write");
        let e = Store::open(&path).err().expect("refused");
        assert!(matches!(e, SessionError::Newer { found: 99 }), "{e}");
        assert!(path.exists() && d.path().join("sessions.db-wal").exists());
        assert!(!d.path().join("sessions.v99.db").exists());
        let kept: i64 = newer.query_row("SELECT COUNT(*) FROM later", [], |r| r.get(0)).expect("read");
        assert_eq!(kept, 1);
    }

    #[test]
    fn every_call_id_is_read_those_a_compaction_summarized_too() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        assert!(s.call_ids(&id).expect("ids").is_empty());
        turn(&s, &id, 1);
        turn(&s, &id, 2);
        s.compact(&id, 3, "the first turn").expect("compact");
        let mut ids: Vec<String> = s.call_ids(&id).expect("ids").into_iter().collect();
        ids.sort();
        assert_eq!(ids, ["c1", "c2"]);
        // Another session's are its own.
        let other = s.create("/w", "m", "ask").expect("create");
        assert!(s.call_ids(&other).expect("ids").is_empty());
    }

    #[test]
    fn an_answers_rating_is_kept_taken_back_and_forks_with_it() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        turn(&s, &id, 2);
        assert_eq!(s.last_answer(&id, 0, Some(4)).expect("answer"), Some(3));
        assert_eq!(s.last_answer(&id, 4, None).expect("answer"), Some(7));
        assert_eq!(s.last_answer(&id, 0, Some(1)).expect("answer"), None);
        let down = serde_json::json!({"up": false, "reason": "wrong"});
        s.set_rating(&id, 3, Some(&down)).expect("rate");
        // The person's message takes none.
        s.set_rating(&id, 0, Some(&down)).expect("rate");
        assert_eq!(s.ratings(&id, 0).expect("ratings").into_iter().collect::<Vec<_>>(), [(3, down.clone())]);
        let fork = s.fork(&id, None).expect("fork");
        let taken = serde_json::json!({"up": false, "reason": "wrong", "share": false});
        assert_eq!(s.ratings(&fork, 0).expect("ratings")[&3], taken);
        s.set_rating(&id, 3, None).expect("take back");
        assert!(s.ratings(&id, 0).expect("ratings").is_empty());
    }

    #[test]
    fn a_rating_that_differs_from_what_arena_has_waits_to_be_sent_and_the_counts_say_each_side() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        turn(&s, &id, 2);
        let (up, down) = (serde_json::json!({"up": true}), serde_json::json!({"up": false, "reason": "wrong"}));
        s.set_rating(&id, 3, Some(&up)).expect("rate");
        s.set_rating(&id, 7, Some(&down)).expect("rate");
        assert_eq!(s.rating_counts(&id).expect("counts"), (1, 1));
        // Not in Arena yet: nothing to send.
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        s.mark_sent(&id, &[(3, "a3".into())]).expect("sent");
        assert_eq!(s.ratings_unsent(&id).expect("unsent"), [(3, "a3".to_string(), Some(up.clone()))]);
        s.rating_sent(&id, 3, Some(&up)).expect("sent");
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        // Changed, then taken back: what Arena has differs, and taking back is sent as none.
        s.set_rating(&id, 3, Some(&down)).expect("rate");
        assert_eq!(s.ratings_unsent(&id).expect("unsent")[0].2, Some(down.clone()));
        s.set_rating(&id, 3, None).expect("take back");
        assert_eq!(s.ratings_unsent(&id).expect("unsent"), [(3, "a3".to_string(), None)]);
        s.rating_sent(&id, 3, None).expect("sent");
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        // A rating given and taken back before it was sent is nothing to send.
        s.mark_sent(&id, &[(7, "a7".into())]).expect("sent");
        s.set_rating(&id, 7, None).expect("take back");
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        assert_eq!(s.rating_counts(&id).expect("counts"), (0, 0));
    }

    #[test]
    fn a_forks_ratings_are_the_parents_never_sent_by_it_nor_shared_until_it_changes_one() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        turn(&s, &id, 2);
        // One rating Arena has from this session, one it does not have yet: each goes from here, and only from here.
        let shared = serde_json::json!({"up": true, "share": true});
        s.set_rating(&id, 3, Some(&shared)).expect("rate");
        s.rating_sent(&id, 3, Some(&shared)).expect("sent");
        s.set_rating(&id, 7, Some(&serde_json::json!({"up": false, "share": true}))).expect("rate");
        let fork = s.fork(&id, None).expect("fork");
        s.mark_sent(&fork, &[(3, "b3".into()), (7, "b7".into())]).expect("sent");
        assert!(s.ratings_unsent(&fork).expect("unsent").is_empty(), "the fork sends none of them");
        // Shown and counted as they were, and none shares the chat.
        let kept = s.ratings(&fork, 0).expect("ratings");
        assert_eq!(kept[&3], serde_json::json!({"up": true, "share": false}));
        assert_eq!(kept[&7], serde_json::json!({"up": false, "share": false}));
        assert_eq!(s.rating_counts(&fork).expect("counts"), (1, 1));
        // Its chat deleted and made again: still not the fork's to send.
        s.forget_chat(&fork).expect("forget");
        s.mark_sent(&fork, &[(3, "c3".into()), (7, "c7".into())]).expect("sent");
        assert!(s.ratings_unsent(&fork).expect("unsent").is_empty());
        // Changed in the fork: the fork's own, sent to its chat as the person said it.
        let down = serde_json::json!({"up": false, "reason": "wrong", "share": false});
        s.set_rating(&fork, 3, Some(&down)).expect("rate");
        assert_eq!(s.ratings_unsent(&fork).expect("unsent"), [(3, "c3".to_string(), Some(down.clone()))]);
        s.rating_sent(&fork, 3, Some(&down)).expect("sent");
        s.forget_chat(&fork).expect("forget");
        s.mark_sent(&fork, &[(3, "d3".into()), (7, "d7".into())]).expect("sent");
        assert_eq!(s.ratings_unsent(&fork).expect("unsent"), [(3, "d3".to_string(), Some(down))]);
        assert_eq!(s.ratings_unsent(&id).expect("unsent"), [], "not in Arena from here yet");
    }

    /// A store at `path` as it was before ratings were sent by the sync, holding a session and a fork of it made then:
    /// the fork took the parent's ratings (shared) as they were, none marked. Since, the fork changed the rating at 7,
    /// and the parent took back the one at 11, changed the one at 15, and lost its last answer (19). The session and
    /// the fork.
    fn store_with_a_fork_from_before_the_sync(path: &Path) -> (String, String) {
        let s = Store::open(path).expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        for n in 1..=5 {
            turn(&s, &id, n);
        }
        let shared = serde_json::json!({"up": true, "share": true});
        for seq in [3, 7, 11, 15, 19] {
            s.set_rating(&id, seq, Some(&shared)).expect("rate");
        }
        let fork = s.fork(&id, None).expect("fork");
        s.db.execute(
            "UPDATE messages SET rating = (SELECT p.rating FROM messages p WHERE p.session = ?2 AND p.seq = messages.seq),
               rating_sent = NULL, rating_inherited = NULL WHERE session = ?1",
            params![fork, id],
        )
        .expect("as before");
        s.db.execute(
            "UPDATE messages SET rating = ?2 WHERE session = ?1 AND seq = 7",
            params![fork, serde_json::json!({"up": false, "share": true}).to_string()],
        )
        .expect("changed in the fork");
        s.set_rating(&id, 11, None).expect("taken back");
        s.set_rating(&id, 15, Some(&serde_json::json!({"up": false, "share": true}))).expect("changed in the parent");
        s.truncate(&id, 16).expect("parent rewound");
        s.mark_sent(&fork, &[3, 7, 11, 15, 19].map(|n| (n, format!("f{n}")))).expect("sent");
        s.mark_sent(&id, &[3, 7, 11, 15].map(|n| (n, format!("p{n}")))).expect("sent");
        s.db.execute_batch(
            "ALTER TABLE messages DROP COLUMN rating_inherited; ALTER TABLE messages DROP COLUMN rating_sent;",
        )
        .expect("the store before");
        (id, fork)
    }

    /// What the upgrade made of the fork of [`store_with_a_fork_from_before_the_sync`]: none of its ratings sent, none
    /// shared, and after its chat is deleted and made again only its own go to the new one, none shared.
    fn the_fork_keeps_its_parents_ratings(s: &Store, id: &str, fork: &str) {
        assert_eq!(s.ratings_unsent(fork).expect("unsent"), [], "the fork sends none it took");
        let kept = s.ratings(fork, 0).expect("ratings");
        let up = serde_json::json!({"up": true, "share": false});
        let down = serde_json::json!({"up": false, "share": false});
        assert_eq!(kept[&3], up, "the parent's");
        assert_eq!(kept[&7], down, "the fork's own");
        assert_eq!(kept[&11], up, "the parent's message holds none: the fork's own");
        assert_eq!(kept[&15], up, "the parent's message holds another: the fork's own");
        assert_eq!(kept[&19], up, "its parent's gone: the parent's still");
        assert_eq!(s.rating_counts(fork).expect("counts"), (4, 1));
        // The parent's own go from the parent, as before.
        assert_eq!(s.ratings_unsent(id).expect("unsent").len(), 3);
        s.forget_chat(fork).expect("forget");
        s.mark_sent(fork, &[3, 7, 11, 15, 19].map(|n| (n, format!("g{n}")))).expect("sent");
        assert_eq!(
            s.ratings_unsent(fork).expect("unsent"),
            [
                (7, "g7".to_string(), Some(down)),
                (11, "g11".to_string(), Some(up.clone())),
                (15, "g15".to_string(), Some(up))
            ],
            "only the fork's own go to its new chat, none shared"
        );
    }

    #[test]
    fn a_fork_made_before_ratings_were_synced_sends_none_it_took_and_shares_no_chat_after_the_upgrade() {
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        let (id, fork) = store_with_a_fork_from_before_the_sync(&path);
        let s = Store::open(&path).expect("upgrade");
        the_fork_keeps_its_parents_ratings(&s, &id, &fork);
        for (seq, r) in s.ratings_unsent(&fork).expect("unsent").into_iter().map(|(seq, _, r)| (seq, r)) {
            s.rating_sent(&fork, seq, r.as_ref()).expect("sent");
        }
        // Changed in the fork after the upgrade: its own, sent to its chat; opened again, it stays so.
        let down = serde_json::json!({"up": false, "share": false});
        s.set_rating(&fork, 3, Some(&down)).expect("rate");
        drop(s);
        let s = Store::open(&path).expect("opened again");
        assert_eq!(s.ratings_unsent(&fork).expect("unsent"), [(3, "g3".to_string(), Some(down))]);
    }

    #[test]
    fn two_processes_opening_a_store_from_before_the_sync_at_once_upgrade_it_once() {
        for round in 0..8 {
            let d = tempfile::tempdir().expect("temp");
            let path = d.path().join("sessions.db");
            let (id, fork) = store_with_a_fork_from_before_the_sync(&path);
            let at_once = std::sync::Barrier::new(2);
            let (at_once, path) = (&at_once, &path);
            let opened: Vec<std::result::Result<(), String>> = std::thread::scope(|t| {
                let both = [(); 2].map(|_| {
                    t.spawn(move || {
                        at_once.wait();
                        Store::open(path).map(drop).map_err(|e| e.to_string())
                    })
                });
                both.map(|h| h.join().expect("opened")).into()
            });
            assert_eq!(opened, [Ok(()), Ok(())], "round {round}: both open it");
            // Upgraded once: a second backfill would take the rating at 3, its share taken off, for the fork's own.
            let s = Store::open(path).expect("opened after");
            the_fork_keeps_its_parents_ratings(&s, &id, &fork);
        }
    }

    /// Set by the busy handler a test gives a connection: that connection waits for another's lock.
    static WAITS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    #[test]
    fn a_write_waits_for_another_process_that_commits_meanwhile_instead_of_saying_the_database_is_locked() {
        use std::sync::atomic::Ordering;
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        let mut s = Store::open(&path).expect("open");
        let id = s.create("/p", "m", "ask").expect("session");
        s.db.busy_handler(Some(|_| {
            WAITS.store(true, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(1));
            true
        }))
        .expect("handler");
        // Another process in the middle of a write.
        let other = Connection::open(&path).expect("other");
        other.execute_batch("BEGIN IMMEDIATE; UPDATE sessions SET title = 'theirs';").expect("its write");
        let append = std::thread::spawn(move || s.append(&id, &Message::user("mine"), true).map_err(|e| e.to_string()));
        while !WAITS.load(Ordering::SeqCst) && !append.is_finished() {
            std::thread::yield_now();
        }
        other.execute_batch("COMMIT;").expect("commit");
        let appended = append.join().expect("joined");
        assert_eq!(appended, Ok(0));
    }

    #[test]
    fn a_busy_store_is_tried_again_a_few_times_and_nothing_else_is() {
        let failed = |code| SessionError::Sql(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None));
        let mut calls = 0;
        let done = retried(|| {
            calls += 1;
            if calls < 3 { Err(failed(rusqlite::ffi::SQLITE_BUSY)) } else { Ok(calls) }
        });
        assert_eq!(done.expect("passes"), 3);
        for (code, tries) in [(rusqlite::ffi::SQLITE_LOCKED, 1 + BUSY_TRIES), (rusqlite::ffi::SQLITE_CONSTRAINT, 1)] {
            let mut calls = 0;
            let done: Result<()> = retried(|| {
                calls += 1;
                Err(failed(code))
            });
            assert!(done.is_err());
            assert_eq!(calls, tries, "code {code}");
        }
    }

    #[test]
    fn two_connections_writing_one_session_at_once_lose_nothing() {
        const EACH: usize = 150;
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        let id = Store::open(&path).expect("open").create("/p", "m", "ask").expect("session");
        let at_once = std::sync::Barrier::new(2);
        let (at_once, path, id) = (&at_once, &path, id.as_str());
        let failed: Vec<String> = std::thread::scope(|t| {
            let both = [0, 1].map(|who| {
                t.spawn(move || {
                    let s = Store::open(path).expect("open");
                    at_once.wait();
                    let mut failed = Vec::new();
                    for n in 0..EACH {
                        let text = format!("{who} {n}");
                        let began = std::time::Instant::now();
                        if let Err(e) = s.append(id, &Message::user(&text), false) {
                            failed.push(format!("append: {e}"));
                        }
                        if let Err(e) = s.keep_result(id, &text) {
                            failed.push(format!("keep_result: {e}"));
                        }
                        // The one that waits only looks now and then: with next to no pause between two writes it may
                        // find the store held each time, for longer than a write waits. So the pause is as long as
                        // the writes took, which on a slow or busy disk is long.
                        let ms = std::time::Duration::from_millis;
                        std::thread::sleep(began.elapsed().clamp(ms(3), ms(100)));
                    }
                    failed
                })
            });
            both.into_iter().flat_map(|h| h.join().expect("joined")).collect()
        });
        assert_eq!(failed, Vec::<String>::new());
        let s = Store::open(path).expect("open");
        assert_eq!(s.summary(id).expect("summary").messages, 2 * EACH as i64);
        assert!(s.result(id, &format!("r{}", 2 * EACH)).expect("last result").is_some());
    }

    #[test]
    fn two_processes_making_a_new_store_at_once_both_open_it() {
        for round in 0..16 {
            let d = tempfile::tempdir().expect("temp");
            let path = d.path().join("sessions.db");
            let at_once = std::sync::Barrier::new(2);
            let (at_once, path) = (&at_once, &path);
            let opened: Vec<std::result::Result<(), String>> = std::thread::scope(|t| {
                let both = [(); 2].map(|_| {
                    t.spawn(move || {
                        at_once.wait();
                        Store::open(path).map(drop).map_err(|e| e.to_string())
                    })
                });
                both.map(|h| h.join().expect("opened")).into()
            });
            assert_eq!(opened, [Ok(()), Ok(())], "round {round}");
        }
    }

    #[test]
    fn a_chat_deleted_in_arena_takes_its_ratings_with_it_so_they_go_again_to_the_next() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        let up = serde_json::json!({"up": true, "share": false});
        s.set_rating(&id, 3, Some(&up)).expect("rate");
        s.mark_sent(&id, &[(3, "a3".into())]).expect("sent");
        s.rating_sent(&id, 3, Some(&up)).expect("sent");
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        s.forget_chat(&id).expect("forget");
        // Nothing to send until the answer is in the new chat, then the rating with it.
        assert!(s.ratings_unsent(&id).expect("unsent").is_empty());
        s.mark_sent(&id, &[(3, "n3".into())]).expect("sent");
        assert_eq!(s.ratings_unsent(&id).expect("unsent"), [(3, "n3".to_string(), Some(up))]);
    }

    #[test]
    fn a_turns_usage_goes_on_its_last_answer_even_before_a_result_and_none_without_an_answer() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        // Stopped after a call: the result is the last message, the step that made the call takes the time.
        s.append(&id, &Message::user("question 2"), true).expect("user");
        let mut a = Message::assistant("");
        a.tool_calls.push(ToolCall { id: "c9".into(), name: "read_file".into(), arguments: "{}".into() });
        s.append(&id, &a, false).expect("call");
        s.append(&id, &Message::tool("c9", "result"), false).expect("result");
        assert!(s.set_usage(&id, 4, &serde_json::json!({"ms": 4000})).expect("usage"));
        assert_eq!(s.usages(&id, 0).expect("usages")[&5], serde_json::json!({"ms": 4000}));
        // Stopped before the model said anything: no answer of this turn takes it (nor the turn's before).
        let three = s.append(&id, &Message::user("question 3"), true).expect("user");
        assert!(!s.set_usage(&id, three, &serde_json::json!({"ms": 1000})).expect("usage"));
        assert_eq!(s.usages(&id, 0).expect("usages").len(), 1);
    }

    #[test]
    fn a_turns_usage_is_kept_on_its_answer_and_forks_with_it() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        let used = serde_json::json!({"prompt": 8600, "cached": 6278, "completion": 1200, "ms": 12000, "model": "m"});
        s.set_usage(&id, 0, &used).expect("usage");
        // A turn with no answer of the model's after its request takes none.
        let two = s.append(&id, &Message::user("question 2"), true).expect("user");
        s.set_usage(&id, two, &serde_json::json!({"prompt": 1})).expect("usage");
        let kept = s.usages(&id, 0).expect("usages");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[&3], used);
        let fork = s.fork(&id, None).expect("fork");
        assert_eq!(s.usages(&fork, 0).expect("usages")[&3], used);
    }

    #[test]
    fn the_stats_read_each_turns_usage_by_folder_and_time_and_count_a_forks_inherited_turns_once() {
        let s = Store::in_memory().expect("store");
        let a = s.create("/w", "m", "ask").expect("a");
        let r = s.append(&a, &Message::user("q"), true).expect("user");
        s.append(&a, &Message::assistant("a"), false).expect("assistant");
        s.set_usage(&a, r, &serde_json::json!({"ms": 4000, "completion": 10})).expect("usage");
        // A turn the model said nothing in keeps its usage with its request.
        let r2 = s.append(&a, &Message::user("q2"), true).expect("user");
        let mut f = serde_json::Map::new();
        f.insert("usage".into(), serde_json::json!({"ms": 900}));
        s.merge_details(&a, r2, &f).expect("details");
        let other = s.create("/x", "m", "ask").expect("other");
        let r3 = s.append(&other, &Message::user("q"), true).expect("user");
        s.append(&other, &Message::assistant("a"), false).expect("assistant");
        s.set_usage(&other, r3, &serde_json::json!({"ms": 1})).expect("usage");
        let all = s.turn_usages(&StatsFilter::default()).expect("all");
        assert_eq!(all.len(), 3);
        let only = s.turn_usages(&StatsFilter { folder: Some("/w".into()), ..Default::default() }).expect("folder");
        assert_eq!(only.iter().map(|t| t.usage["ms"].as_u64()).collect::<Vec<_>>(), [Some(4000), Some(900)]);
        let future = StatsFilter { since: Some(i64::MAX), ..Default::default() };
        assert!(s.turn_usages(&future).expect("since").is_empty());
        // A fork's copy of the first turn is the parent's: not counted twice.
        let fork = s.fork(&a, None).expect("fork");
        assert_eq!(s.turn_usages(&StatsFilter::default()).expect("all").len(), 3);
        assert!(s.turn_usages(&StatsFilter { session: Some(fork), ..Default::default() }).expect("fork").is_empty());
    }

    #[test]
    fn a_store_of_this_version_without_the_usage_column_gains_it_and_keeps_its_sessions() {
        let dir = std::env::temp_dir().join(format!("ca-session-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("sessions.db");
        {
            let db = Connection::open(&path).expect("db");
            db.execute_batch(&CREATE.replace("  usage TEXT,\n", "")).expect("create");
            db.pragma_update(None, "user_version", SCHEMA).expect("version");
            let has: i64 = db
                .query_row("SELECT COUNT(*) FROM pragma_table_info('messages') WHERE name = 'usage'", [], |r| r.get(0))
                .expect("columns");
            assert_eq!(has, 0, "made without the column");
        }
        let id = {
            let s = Store::open(&path).expect("open");
            let id = s.create("/w", "m", "ask").expect("create");
            turn(&s, &id, 1);
            id
        };
        let s = Store::open(&path).expect("open again");
        s.set_usage(&id, 0, &serde_json::json!({"prompt": 5})).expect("usage");
        assert_eq!(s.usages(&id, 0).expect("usages")[&3]["prompt"], 5);
        assert_eq!(s.summary(&id).expect("summary").messages, 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pages_of_turns_from_the_end() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        for n in 1..=100 {
            turn(&s, &id, n);
        }
        let sum = s.summary(&id).expect("summary");
        assert_eq!((sum.messages, sum.turns, sum.title.as_str()), (400, 100, "question 1"));
        let p = s.page(&id, 30, None).expect("page");
        assert_eq!(p.messages.len(), 120);
        assert_eq!(p.messages[0].message.content, "question 71");
        assert_eq!(p.turns_before, 70);
        let earlier = s.page(&id, 30, Some(p.first_turn)).expect("page");
        assert_eq!(earlier.messages[0].message.content, "question 41");
        assert_eq!(earlier.messages.last().expect("last").message.content, "answer 70");
    }

    fn call(id: &str) -> Message {
        let mut a = Message::assistant("");
        a.tool_calls.push(ToolCall { id: id.into(), name: "read_file".into(), arguments: "{}".into() });
        a
    }

    #[test]
    fn a_result_whose_call_was_skipped_is_not_read_by_the_model() {
        let (out, changed) = repair_pairs(vec![
            Message::user("q"),
            Message::tool("lost", "a result of a call that was not stored"),
            Message::tool("", "a result with no id"),
            Message::assistant("a"),
        ]);
        assert_eq!(changed, 2);
        assert_eq!(out.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(), ["q", "a"]);
    }

    #[test]
    fn a_call_in_the_middle_whose_result_was_skipped_gets_a_result_that_says_so_and_a_call_at_the_end_is_left() {
        let (out, changed) = repair_pairs(vec![Message::user("q1"), call("c1"), Message::user("q2"), call("c2")]);
        assert_eq!(changed, 1);
        assert_eq!(out.len(), 5);
        assert_eq!(out[2].role, ca_llm::Role::Tool);
        assert_eq!(out[2].tool_call_id.as_deref(), Some("c1"));
        assert!(out[2].content.contains("not kept"));
        assert_eq!(out[4].tool_calls[0].id, "c2", "the turn closes the last one itself");
    }

    #[test]
    fn two_calls_of_one_answer_with_one_result_skipped_get_the_other_after_the_first() {
        let mut a = call("c1");
        a.tool_calls.push(ToolCall { id: "c2".into(), name: "x".into(), arguments: "{}".into() });
        let (out, changed) = repair_pairs(vec![a, Message::tool("c1", "r1"), Message::assistant("done")]);
        assert_eq!(changed, 1);
        let ids: Vec<_> = out.iter().map(|m| m.tool_call_id.as_deref().unwrap_or("-")).collect();
        assert_eq!(ids, ["-", "c1", "c2", "-"]);
    }

    #[test]
    fn a_whole_session_is_left_as_it_is() {
        let (out, changed) =
            repair_pairs(vec![Message::user("q"), call("c"), Message::tool("c", "r"), Message::assistant("a")]);
        assert_eq!((out.len(), changed), (4, 0));
    }

    #[test]
    fn the_model_view_repairs_what_a_skipped_message_left_and_the_session_keeps_every_message() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        s.append(&id, &Message::user("q"), true).expect("user");
        // The call's own message was never stored (it could not be read), its result was.
        s.append(&id, &Message::tool("c9", "orphan"), false).expect("orphan");
        s.append(&id, &call("c1"), false).expect("call");
        s.append(&id, &Message::assistant("a"), false).expect("answer");
        let v = s.model_view(&id).expect("view");
        assert!(v.messages.iter().all(|m| m.content != "orphan"));
        assert!(v.messages.iter().any(|m| m.tool_call_id.as_deref() == Some("c1")), "the open call is answered");
        assert_eq!(s.summary(&id).expect("summary").messages, 4);
    }

    #[test]
    fn the_model_reads_from_the_last_compaction() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        for n in 1..=3 {
            turn(&s, &id, n);
        }
        s.compact(&id, 7, "## Goal\nanswer questions").expect("compact");
        let v = s.model_view(&id).expect("view");
        assert_eq!(v.summary.as_deref(), Some("## Goal\nanswer questions"));
        assert_eq!(v.messages.len(), 4);
        assert_eq!(v.messages[0].content, "question 3");
        // Every message stays for the person.
        assert_eq!(s.page(&id, 10, None).expect("page").messages.len(), 12);
    }

    #[test]
    fn a_search_ranks_and_takes_its_limit_after_the_sessions_are_chosen() {
        let s = Store::in_memory().expect("store");
        let old = s.create("/w", "m", "ask").expect("old");
        s.append(&old, &Message::user("parser notes: the parser fails on tabs, tests for the parser pending"), true)
            .expect("a");
        s.append(
            &old,
            &Message::user("one long message that mentions the parser a single time among a great many other words"),
            true,
        )
        .expect("b");
        let now = s.create("/w", "m", "ask").expect("now");
        for i in 0..60 {
            s.append(&now, &Message::user(format!("parser question {i}")), true).expect("c");
        }
        // The newest session fills the limit under the old order; here the others are chosen first.
        let others = s.search_in("/w", "parser", 50, Scope::Others(&now)).expect("others");
        assert_eq!(others.len(), 2);
        assert!(others.iter().all(|h| h.0 == old));
        assert_eq!(others[0].1, 0, "the shorter message with the word more often is first");
        assert_eq!(s.search_in("/w", "parser", 50, Scope::Own(&now)).expect("own").len(), 50);
        assert_eq!(s.search("/w", "parser", 100).expect("all").len(), 62);
        // Every word is needed, and the message with them closest in a short text comes before a longer one.
        let both = s.search_in("/w", "parser tabs", 10, Scope::All).expect("both");
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].1, 0);
    }

    #[test]
    fn search_rewind_results_and_drafts() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        s.append(&id, &Message::user("where are the parser tests"), true).expect("u");
        let hits = s.search("/w", "parser tests", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, 4);
        assert!(s.search("/other", "parser", 10).expect("search").is_empty());
        // A word half typed finds the words it starts.
        assert_eq!(s.search("/w", "pars tes", 10).expect("search").len(), 1);
        assert!(s.search("/w", "arser", 10).expect("search").is_empty());

        s.truncate(&id, 4).expect("rewind");
        assert_eq!(s.summary(&id).expect("s").messages, 4);
        assert!(s.search("/w", "parser", 10).expect("search").is_empty());

        let r = s.keep_result(&id, "a long output").expect("keep");
        assert_eq!(r, "r1");
        // The same text kept again keeps its name; another text gets the next.
        assert_eq!(s.keep_result(&id, "a long output").expect("again"), "r1");
        assert_eq!(s.keep_result(&id, "a long outpuT").expect("other"), "r2");
        assert_eq!(s.keep_result(&id, "a long output").expect("still"), "r1");
        assert_eq!(s.result(&id, "r1").expect("read").as_deref(), Some("a long output"));

        s.draft(&id, "half an ans", "").expect("draft");
        let m = s.recover_draft(&id).expect("recover").expect("there");
        assert!(m.content.starts_with("half an ans"));
        assert!(s.recover_draft(&id).expect("again").is_none());
    }

    #[test]
    fn what_arena_has_and_what_it_lacks() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        turn(&s, &id, 1);
        assert_eq!(s.chat_link(&id).expect("link"), ChatLink::default());
        s.link_chat(&id, "chat-1").expect("link");
        assert_eq!(s.unsent(&id, 10).expect("unsent").len(), 4);
        assert_eq!(s.call_name(&id, 2, "c1").expect("name").as_deref(), Some("read_file"));
        s.mark_sent(&id, &[(0, "a0".into()), (1, "a1".into())]).expect("sent");
        assert_eq!(s.last_sent(&id).expect("last"), Some((1, "a1".into())));
        assert_eq!(s.unsent(&id, 10).expect("unsent").iter().map(|m| m.seq).collect::<Vec<_>>(), vec![2, 3]);
        s.mark_sent(&id, &[(2, "a2".into()), (3, "a3".into())]).expect("sent");
        // A summary goes once Arena has what it covers.
        s.compact(&id, 3, "the summary").expect("compact");
        let u = s.unsent_summary(&id).expect("summary").expect("one");
        assert_eq!((u.through, u.up_to.as_str()), (3, "a3"));
        s.summary_sent(&id, 3).expect("sent");
        assert!(s.unsent_summary(&id).expect("summary").is_none());
        // The web's message comes in with its id.
        s.append_from_arena(&id, &Message::user("from the web"), "w4", true).expect("in");
        assert_eq!(s.last_sent(&id).expect("last"), Some((4, "w4".into())));
        // Going back to before what Arena has: the next send is a branch.
        s.truncate(&id, 4).expect("rewind");
        assert!(s.chat_link(&id).expect("link").branch);
        s.append(&id, &Message::user("another way"), true).expect("u");
        s.mark_sent(&id, &[(4, "b4".into())]).expect("sent");
        assert!(!s.chat_link(&id).expect("link").branch);
        assert_eq!(s.by_chat("chat-1").expect("by chat").as_deref(), Some(id.as_str()));
    }

    #[test]
    fn the_plan_is_kept_sent_once_and_left_for_another_session() {
        let s = Store::in_memory().expect("store");
        let a = s.create("/w", "m", "ask").expect("a");
        let b = s.create("/w", "m", "ask").expect("b");
        assert_eq!(s.plan_unsent(&a).expect("unsent"), None);
        s.set_plan(&a, Some("{\"title\":\"T\"}")).expect("set");
        assert_eq!(s.plan(&a).expect("plan").as_deref(), Some("{\"title\":\"T\"}"));
        let unsent = s.plan_unsent(&a).expect("unsent").expect("one");
        // Changed while it went: still to send.
        s.set_plan(&a, Some("{\"title\":\"T2\"}")).expect("set");
        s.plan_sent(&a, unsent.as_deref()).expect("sent");
        assert!(s.plan_unsent(&a).expect("unsent").is_some());
        s.plan_sent(&a, Some("{\"title\":\"T2\"}")).expect("sent");
        assert!(s.plan_unsent(&a).expect("unsent").is_none());
        let left = |x: &str| s.plans_left("/w", x).expect("left").into_iter().map(|l| l.session).collect::<Vec<_>>();
        assert_eq!(left(&b), vec![a.clone()]);
        assert!(left(&a).is_empty());
        // Held by a process, then by the same process's next session: the first is let go.
        let c = s.create("/w", "m", "ask").expect("c");
        s.hold(&a, Some("p1")).expect("hold");
        assert_eq!(s.plans_left("/w", &b).expect("left")[0].held.as_deref(), Some("p1"));
        s.hold(&c, Some("p1")).expect("hold");
        assert_eq!(s.plans_left("/w", &b).expect("left")[0].held, None);
        s.hold(&c, None).expect("let go");
        // Let go of by its process only: one that holds it by now keeps it.
        s.hold(&a, Some("p2")).expect("hold");
        s.let_go(&a, "p1").expect("not held by p1");
        assert_eq!(s.held(&a).expect("held").as_deref(), Some("p2"));
        assert_eq!(s.plans_left("/w", &b).expect("left")[0].held.as_deref(), Some("p2"));
        s.let_go(&a, "p2").expect("let go");
        assert_eq!(s.plans_left("/w", &b).expect("left")[0].held, None);
        // Set aside by a session: kept with it.
        assert_eq!(s.plan_left_off(&b).expect("off"), None);
        s.set_plan_left_off(&b, &a).expect("off");
        assert_eq!(s.plan_left_off(&b).expect("off"), Some(a.clone()));
        // Carried on by b: b's copy is the one left, a's no longer, even once b clears it.
        s.plan_taken(&a, &b).expect("taken");
        s.set_plan(&b, Some("{\"title\":\"T2\"}")).expect("carried");
        assert_eq!(left(&c), vec![b.clone()]);
        s.set_plan(&b, None).expect("cleared");
        assert!(left(&c).is_empty());
        assert_eq!(s.plan(&a).expect("kept").as_deref(), Some("{\"title\":\"T2\"}"), "a keeps it, for a resumed");
        // a changes its own plan again: left there once more.
        s.set_plan(&a, Some("{\"title\":\"T3\"}")).expect("set");
        assert_eq!(left(&c), vec![a.clone()]);
    }

    #[test]
    fn a_text_kept_again_is_found_by_its_length_and_hash_whatever_its_bits() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        // Enough texts that some hashes have their top bit set (a negative number as SQLite keeps it).
        let texts: Vec<String> = (0..64).map(|i| format!("é {i} — ünïcode\n{}", "x".repeat(i))).collect();
        assert!(texts.iter().any(|t| text_hash(t) < 0) && texts.iter().any(|t| text_hash(t) >= 0));
        for (i, t) in texts.iter().enumerate() {
            assert_eq!(s.keep_result(&id, t).expect("keep"), format!("r{}", i + 1));
        }
        for (i, t) in texts.iter().enumerate() {
            let r = format!("r{}", i + 1);
            assert_eq!(s.keep_result(&id, t).expect("again"), r, "the same name");
            assert_eq!(s.result_len(&id, &r).expect("len"), Some(t.len()), "bytes, not characters");
        }
        assert_eq!(s.result_len(&id, "r65").expect("none"), None);
        assert_eq!(s.result_len("other", "r1").expect("another session's"), None);
        // Another session keeps its own.
        let other = s.create("/w", "m", "ask").expect("create");
        assert_eq!(s.keep_result(&other, &texts[3]).expect("keep"), "r1");
        // A fork keeps them by their names, found again.
        let f = s.fork(&id, None).expect("fork");
        assert_eq!(s.keep_result(&f, &texts[9]).expect("forked"), "r10");
    }

    #[test]
    fn a_result_past_the_spill_size_is_kept_in_a_file_beside_the_store_and_a_fork_shares_it() {
        let d = tempfile::tempdir().expect("temp");
        let s = Store::open(&d.path().join("sessions.db")).expect("store");
        let id = s.create("/w", "m", "ask").expect("session");
        assert_eq!(s.keep_result_past(&id, "short", 10).expect("keep"), "r1");
        assert_eq!(s.result_file(&id, "r1").expect("read"), None);
        let big = "a line of the output\n".repeat(10);
        assert_eq!(s.keep_result_past(&id, &big, 10).expect("keep"), "r2");
        let file = s.result_file(&id, "r2").expect("read").expect("a file");
        // A temp folder on macOS is /var/..., which the store reports as /private/var/...: compare by their real paths.
        let real = |p: &std::path::Path| p.canonicalize().expect("real path");
        assert_eq!(real(&file), real(&d.path().join("results")).join(format!("{id}-r2.txt")));
        assert_eq!(std::fs::read_to_string(&file).expect("file"), big);
        assert_eq!(s.result(&id, "r2").expect("read").as_deref(), Some(big.as_str()));
        assert_eq!(s.result_len(&id, "r2").expect("len"), Some(big.len()));
        // What a build before the file column reads: where the text is.
        let row: String =
            s.db.query_row("SELECT text FROM results WHERE session = ?1 AND id = 'r2'", [&id], |r| r.get(0))
                .expect("row");
        assert!(row.contains(&format!("results/{id}-r2.txt")) && row.contains("1.8 or later"), "{row}");
        // The same text again keeps its name; another is kept apart.
        assert_eq!(s.keep_result_past(&id, &big, 10).expect("keep"), "r2");
        let other = format!("{big}more\n");
        assert_eq!(s.keep_result_past(&id, &other, 10).expect("keep"), "r3");
        let fork = s.fork(&id, None).expect("fork");
        assert_eq!(s.result_file(&fork, "r2").expect("read"), Some(file));
        assert_eq!(s.result(&fork, "r3").expect("read"), Some(other));
        // A store in memory keeps every result in its row.
        let m = Store::in_memory().expect("store");
        let id = m.create("/w", "m", "ask").expect("session");
        assert_eq!(m.keep_result_past(&id, &big, 10).expect("keep"), "r1");
        assert_eq!(m.result_file(&id, "r1").expect("read"), None);
        assert_eq!(m.result(&id, "r1").expect("read"), Some(big));
    }

    #[test]
    fn a_kept_result_s_file_is_the_owner_s_alone_and_a_missing_one_is_an_error() {
        let d = tempfile::tempdir().expect("temp");
        let s = Store::open(&d.path().join("sessions.db")).expect("store");
        let id = s.create("/w", "m", "ask").expect("session");
        let big = "a line of the output\n".repeat(10);
        assert_eq!(s.keep_result_past(&id, &big, 10).expect("keep"), "r1");
        let file = s.result_file(&id, "r1").expect("read").expect("a file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(file.parent().expect("folder")), 0o700);
        }
        std::fs::remove_file(&file).expect("remove");
        let e = s.result(&id, "r1").expect_err("its file is gone");
        assert!(e.to_string().contains(&format!("{id}-r1.txt")), "{e}");
    }

    #[test]
    fn a_store_opened_by_a_relative_path_keeps_its_results_folder_by_a_whole_one() {
        // SQLite names its file by its whole path, so the folder does not move with the working folder.
        let d = tempfile::tempdir_in(".").expect("temp");
        let relative = d.path().strip_prefix(std::env::current_dir().expect("cwd")).unwrap_or(d.path()).join("s.db");
        assert!(relative.is_relative(), "{}", relative.display());
        let s = Store::open(&relative).expect("store");
        let id = s.create("/w", "m", "ask").expect("session");
        assert_eq!(s.keep_result_past(&id, &"x\n".repeat(20), 10).expect("keep"), "r1");
        let file = s.result_file(&id, "r1").expect("read").expect("a file");
        assert!(file.is_absolute(), "{}", file.display());
        assert!(file.exists());
    }

    #[test]
    fn a_store_whose_results_came_before_their_hashes_keeps_them_and_finds_its_new_ones() {
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        {
            // Schema 5 as it was before results kept their length and hash.
            let db = Connection::open(&path).expect("open");
            let before = CREATE
                .replace("  len INTEGER,\n  hash INTEGER,\n", "")
                .replace("CREATE INDEX results_by_text ON results(session, len, hash);\n", "");
            assert!(!before.contains("hash"));
            db.execute_batch(&before).expect("v5");
            db.pragma_update(None, "user_version", SCHEMA).expect("version");
            db.execute("INSERT INTO results (session, id, text) VALUES ('s1', 'r1', 'old é')", []).expect("old");
        }
        let s = Store::open(&path).expect("open");
        assert_eq!(s.result("s1", "r1").expect("read").as_deref(), Some("old é"));
        assert_eq!(s.result_len("s1", "r1").expect("len"), Some("old é".len()));
        // Kept before its hash: not found by it, so kept anew under the next name.
        assert_eq!(s.keep_result("s1", "old é").expect("keep"), "r2");
        assert_eq!(s.keep_result("s1", "old é").expect("again"), "r2");
        let indexed: i64 =
            s.db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 'results_by_text'", [], |r| r.get(0))
                .expect("index");
        assert_eq!(indexed, 1);
    }

    #[test]
    fn a_0_2_store_is_upgraded_and_keeps_its_sessions() {
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        {
            let db = Connection::open(&path).expect("open");
            // Schema 1, as 0.2 made it.
            let v1 = CREATE
                .replace(",\n  chat TEXT,\n  chat_stamp TEXT,\n  chat_branch INTEGER NOT NULL DEFAULT 0,\n  chat_off INTEGER NOT NULL DEFAULT 0,\n  plan TEXT,\n  plan_sent INTEGER NOT NULL DEFAULT 1,\n  goals TEXT,\n  goals_sent INTEGER NOT NULL DEFAULT 1,\n  parent TEXT,\n  parent_seq INTEGER", "")
                .replace("  arena TEXT,\n  details TEXT,\n", "")
                .replace("  sent INTEGER NOT NULL DEFAULT 0,\n", "");
            assert!(!v1.contains("chat_off") && !v1.contains("arena TEXT") && !v1.contains("sent INTEGER"));
            db.execute_batch(&v1).expect("v1");
            db.pragma_update(None, "user_version", 1).expect("version");
            db.execute(
                "INSERT INTO sessions (id, folder, created, updated, messages, turns) VALUES ('s1', '/w', 0, 0, 0, 0)",
                [],
            )
            .expect("session");
        }
        let s = Store::open(&path).expect("upgraded");
        s.append("s1", &Message::user("still here"), true).expect("append");
        assert_eq!(s.summary("s1").expect("kept").messages, 1);
        assert_eq!(s.unsent("s1", 5).expect("unsent").len(), 1);
    }

    #[test]
    fn the_details_of_many_messages_are_kept_in_one_write() {
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join("sessions.db");
        let s = Store::open(&file).expect("store");
        let id = s.create("/f", "m", "ask").expect("session");
        let first = s.append(&id, &Message::user("go"), true).expect("asked");
        for n in 0..200 {
            s.append(&id, &Message::tool(format!("c{n}"), "ok"), false).expect("result");
        }
        s.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).expect("checkpoint");
        let fields = serde_json::json!({"began": 1, "ms": 2}).as_object().cloned().expect("fields");
        // One of them is of no message: it is left alone.
        let all: Vec<_> = (1..=201).map(|n| (first + n, fields.clone())).collect();
        s.merge_details_of(&id, &all).expect("kept");
        assert_eq!(s.details(&id, 0).expect("details").len(), 200);
        // Each write puts what it touched in the log and waits for the disk: 200 of them would be 200 pages or more.
        let log = std::fs::metadata(dir.path().join("sessions.db-wal")).expect("log").len();
        assert!(log < 100 * 4096, "{log} bytes");
    }

    #[test]
    fn a_message_keeps_its_details_merged_and_a_fork_keeps_them_too() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        let seq = s.append(&id, &Message::user("@a.rs explain"), true).expect("append");
        let fields = |v: serde_json::Value| v.as_object().cloned().expect("object");
        s.merge_details(&id, seq, &fields(serde_json::json!({"typed": "explain", "quote": "q"}))).expect("set");
        s.merge_details(&id, seq, &fields(serde_json::json!({"quote": null, "skill": "k"}))).expect("merge");
        // A message that is not there is left alone.
        s.merge_details(&id, 9, &fields(serde_json::json!({"typed": "x"}))).expect("none");
        let all = s.details(&id, 0).expect("details");
        assert_eq!(all.len(), 1);
        assert_eq!(all[&seq], serde_json::json!({"typed": "explain", "skill": "k"}));
        assert!(s.details(&id, seq + 1).expect("after").is_empty());
        s.append(&id, &Message::assistant("ok"), false).expect("answer");
        let f = s.fork(&id, None).expect("fork");
        assert_eq!(s.details(&f, 0).expect("forked")[&seq]["typed"], "explain");
    }

    #[test]
    fn a_fork_takes_the_session_or_its_start_and_leaves_it_as_it_was() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        for n in 1..=3 {
            turn(&s, &id, n);
        }
        s.compact(&id, 7, "the first two turns").expect("compact");
        s.keep_result(&id, "a long result").expect("result");
        s.set_plan(&id, Some("{\"title\":\"p\"}")).expect("plan");
        s.link_chat(&id, "chat-1").expect("chat");
        s.mark_sent(&id, &[(0, "m0".into())]).expect("sent");
        let whole = s.fork(&id, None).expect("fork");
        assert_ne!(whole, id);
        let w = s.summary(&whole).expect("summary");
        assert_eq!((w.messages, w.turns, w.title.as_str()), (12, 3, "question 1"));
        assert_eq!(s.parent(&whole).expect("parent"), Some((id.clone(), 12)));
        assert_eq!(s.parent(&id).expect("none"), None);
        let (a, b) = (s.model_view(&id).expect("view"), s.model_view(&whole).expect("view"));
        assert_eq!((a.summary, a.messages), (b.summary, b.messages));
        assert_eq!(s.result(&whole, "r1").expect("r").as_deref(), Some("a long result"));
        assert!(s.plan(&whole).expect("plan").is_some());
        assert_eq!(s.plan_unsent(&whole).expect("unsent").map(|p| p.is_some()), Some(true));
        // Its own chat, made when it syncs: all of it goes.
        assert_eq!(s.chat_link(&whole).expect("link").chat, None);
        assert_eq!(s.unsent(&whole, 100).expect("unsent").len(), 12);
        assert_eq!(s.search("/w", "question 2", 10).expect("search").iter().filter(|h| h.0 == whole).count(), 1);
        // From before the second question: the first turn only, no plan of later.
        let start = s.fork(&id, Some(4)).expect("fork");
        let st = s.summary(&start).expect("summary");
        assert_eq!((st.messages, st.turns), (4, 1));
        assert!(s.model_view(&start).expect("view").summary.is_none(), "the summary covered more");
        assert!(s.plan(&start).expect("plan").is_none());
        s.append(&start, &Message::user("another way"), true).expect("append");
        assert_eq!(s.summary(&id).expect("kept").messages, 12, "the session it came from is as it was");
        assert_eq!(s.chat_link(&id).expect("link").chat.as_deref(), Some("chat-1"));
    }

    #[test]
    fn lists_by_folder_newest_first_and_persists() {
        let d = tempfile::tempdir().expect("temp");
        let path = d.path().join("sessions.db");
        let (a, b) = {
            let s = Store::open(&path).expect("open");
            let a = s.create("/w", "m", "ask").expect("a");
            s.append(&a, &Message::user("first"), true).expect("u");
            let b = s.create("/w", "m", "ask").expect("b");
            s.append(&b, &Message::user("second"), true).expect("u");
            let _empty = s.create("/w", "m", "ask").expect("empty");
            (a, b)
        };
        let s = Store::open(&path).expect("reopen");
        let list = s.list("/w", 10).expect("list");
        assert_eq!(list.iter().map(|x| x.id.clone()).collect::<Vec<_>>(), vec![b.clone(), a]);
        assert_eq!(s.latest("/w").expect("latest").expect("one").id, b);
    }

    /// A power cut takes back nothing that was committed: each commit is flushed as it is made.
    #[test]
    fn every_commit_is_on_the_disk_when_it_is_done() {
        let d = tempfile::tempdir().expect("temp");
        let s = Store::open(&d.path().join("sessions.db")).expect("open");
        for (name, on) in [("synchronous", 2), ("fullfsync", 1), ("checkpoint_fullfsync", 1)] {
            let is: i64 = s.db.pragma_query_value(None, name, |r| r.get(0)).expect("pragma");
            assert_eq!(is, on, "{name}");
        }
    }
}
