//! What the agent's files held before it wrote them, kept with the session so that `/rewind` works after a restart.
//! Which file, whose copy and in what order is in three tables; the content is in files of their own in `undo/` beside
//! the store, which only their owner reads. A copy's file is written whole, under another name first, and named by a
//! row only then: a crash leaves the copy there or not there, and at worst a file no row names, which is cleaned up.
//!
//! The copies follow the session: a fork takes them, a conversation cut back leaves those of the turns cut to the turn
//! before them (the files still hold what those turns wrote), and a session deleted takes them with it, whoever
//! deletes it (a trigger: a build that knows nothing of these tables too).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OptionalExtension, params};

use crate::{Result, Store, now, private_folder};

/// The owner of a copy that work no turn owns took.
pub const APART: i64 = -1;
/// The owner of the text a file was accepted as.
pub const ACCEPTED: i64 = -2;

/// The most bytes of copies one session keeps: past it a new copy is not kept until older turns' go.
pub const SESSION_MOST: u64 = 256 * 1024 * 1024;

/// Added within the schema's version, as the store opens (`slot` is the turn's place in the session, [`APART`] or
/// [`ACCEPTED`]; `gone` says why there is no content).
pub(crate) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS undo_turns (session TEXT NOT NULL, turn INTEGER NOT NULL, PRIMARY KEY (session, turn))
  WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS undo_copies (
  session TEXT NOT NULL, slot INTEGER NOT NULL, path TEXT NOT NULL, place INTEGER NOT NULL,
  came INTEGER NOT NULL DEFAULT 0, over INTEGER NOT NULL DEFAULT 0,
  file TEXT, len INTEGER, hash INTEGER, gone TEXT, PRIMARY KEY (session, slot, path)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS undo_copies_by_file ON undo_copies(file) WHERE file IS NOT NULL;
CREATE TABLE IF NOT EXISTS undo_left (
  session TEXT NOT NULL, path TEXT NOT NULL, len INTEGER, hash INTEGER, PRIMARY KEY (session, path)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS undo_goes_with_its_session AFTER DELETE ON sessions BEGIN
  DELETE FROM undo_turns WHERE session = OLD.id;
  DELETE FROM undo_copies WHERE session = OLD.id;
  DELETE FROM undo_left WHERE session = OLD.id;
END;";

/// What a copy says the file held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoBefore {
    NotThere,
    /// Its content is the file by this name ([`undo_file`]).
    File {
        name: String,
        len: i64,
        hash: i64,
    },
    /// No content is kept, and the word its taker gave for why.
    Not(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoCopy {
    pub slot: i64,
    pub path: String,
    pub place: i64,
    /// What the copy knows of changes that are not the agent's (`came`: it holds one; `over`: one was written over).
    pub came: bool,
    pub over: bool,
    pub before: UndoBefore,
}

/// All a session keeps, no content read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Undo {
    pub turns: Vec<i64>,
    pub copies: Vec<UndoCopy>,
    /// The length and the hash of what the agent left in each file (none: it is not there).
    pub left: Vec<(String, Option<(i64, i64)>)>,
}

/// What a copy is given with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoGiven<'a> {
    NotThere,
    Bytes { bytes: &'a [u8], hash: i64 },
    Not(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoChange<'a> {
    Turn(i64),
    NoTurn(i64),
    Copy { slot: i64, path: String, place: i64, came: bool, over: bool, before: UndoGiven<'a> },
    Theirs { slot: i64, path: String, came: bool, over: bool },
    NoCopy { slot: i64, path: String },
    Left { path: String, stamp: Option<(i64, i64)> },
    NoLeft { path: String },
}

/// How much is kept, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoPolicy {
    /// A file no row names goes after this long: a younger one may be another process's, its row not there yet.
    pub orphan_after: Duration,
    /// The copies of a session not used for this long go.
    pub unused_after: Duration,
    /// The most bytes of all sessions together: past it those of the sessions used longest ago go.
    pub most_bytes: u64,
}

impl Default for UndoPolicy {
    fn default() -> Self {
        UndoPolicy {
            orphan_after: Duration::from_secs(24 * 3600),
            unused_after: Duration::from_secs(30 * 24 * 3600),
            most_bytes: 1024 * 1024 * 1024,
        }
    }
}

/// What a cleaning did: the sessions whose copies went, and the files taken away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub sessions: usize,
    pub files: usize,
    pub bytes: u64,
}

/// Whether a file's name is one given here: `SESSION-uHASH-LENGTH.copy`, or that and `.tmp` and a number while it is
/// written. Nothing else in the folder is ever touched.
fn is_undo_name(name: &str) -> bool {
    let Some((stem, tail)) = name.split_once(".copy") else { return false };
    let number = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '-');
    if !(tail.is_empty() || tail.strip_prefix(".tmp").is_some_and(number)) {
        return false;
    }
    let Some((session, content)) = stem.rsplit_once("-u") else { return false };
    let Some((hash, len)) = content.split_once('-') else { return false };
    plain(session)
        && hash.len() == 16
        && hash.chars().all(|c| c.is_ascii_hexdigit())
        && !len.is_empty()
        && len.chars().all(|c| c.is_ascii_digit())
}

/// The file a copy's content is in, by its name, in [`Store::undo_folder`]: read with no store in hand.
pub fn undo_file(folder: &Path, name: &str) -> Option<PathBuf> {
    is_undo_name(name).then(|| folder.join(name))
}

/// A session's id that can be the start of a file's name.
fn plain(session: &str) -> bool {
    !session.is_empty() && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Writes the copy whole under another name, then gives it its own.
fn write_copy(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let to = dir.join(name);
    // The same content kept already (another turn's copy): that file serves.
    if std::fs::metadata(&to).is_ok_and(|m| m.len() == bytes.len() as u64)
        && std::fs::read(&to).is_ok_and(|was| was == bytes)
    {
        // It may be one an older version did not flush.
        std::fs::OpenOptions::new().write(true).open(&to)?.sync_all()?;
        ca_core::durable::sync_dir(dir);
        return Ok(());
    }
    private_folder(dir)?;
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = dir.join(format!("{name}.tmp{}-{n}", std::process::id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    // On the disk, its folder too, before the row that names it: it is what a rewind has once the file is written.
    let made = open
        .open(&temp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&temp, &to))
        .map(|()| ca_core::durable::sync_dir(dir));
    if made.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    made
}

/// The copies of the turns from `seq` on are those of the last turn before it, or of work apart when there is none; of
/// two copies of one file the earlier stays, and knows what the other did. Gives the files no longer named there.
pub(crate) fn fold(db: &Connection, id: &str, seq: i64) -> Result<Vec<String>> {
    let any: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM undo_turns WHERE session = ?1 AND turn >= ?2)
             OR EXISTS (SELECT 1 FROM undo_copies WHERE session = ?1 AND slot >= ?2)",
        params![id, seq],
        |r| r.get(0),
    )?;
    if !any {
        return Ok(vec![]);
    }
    let before: Option<i64> =
        db.query_row("SELECT MAX(turn) FROM undo_turns WHERE session = ?1 AND turn < ?2", params![id, seq], |r| {
            r.get(0)
        })?;
    let into = before.unwrap_or(APART);
    let mut kept: BTreeMap<String, UndoCopy> = BTreeMap::new();
    let mut dropped = Vec::new();
    let mut all = copies(db, id, "AND (slot = ?2 OR slot >= ?3)", &[&into, &seq])?;
    all.sort_by_key(|c| c.place);
    for c in all {
        match kept.get_mut(&c.path) {
            None => {
                kept.insert(c.path.clone(), c);
            }
            Some(first) => {
                first.over |= c.came || c.over;
                if let UndoBefore::File { name, .. } = c.before {
                    dropped.push(name);
                }
            }
        }
    }
    db.execute("DELETE FROM undo_copies WHERE session = ?1 AND (slot = ?2 OR slot >= ?3)", params![id, into, seq])?;
    db.execute("DELETE FROM undo_turns WHERE session = ?1 AND turn >= ?2", params![id, seq])?;
    for c in kept.into_values() {
        insert(db, id, &UndoCopy { slot: into, ..c })?;
    }
    Ok(dropped)
}

fn insert(db: &Connection, id: &str, c: &UndoCopy) -> Result<()> {
    let (file, len, hash, gone) = match &c.before {
        UndoBefore::NotThere => (None, None, None, None),
        UndoBefore::File { name, len, hash } => (Some(name), Some(len), Some(hash), None),
        UndoBefore::Not(why) => (None, None, None, Some(why)),
    };
    db.execute(
        "INSERT OR REPLACE INTO undo_copies (session, slot, path, place, came, over, file, len, hash, gone)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![id, c.slot, c.path, c.place, c.came, c.over, file, len, hash, gone],
    )?;
    Ok(())
}

/// The session's copies that `and` chooses (`?2` on are `more`).
fn copies(db: &Connection, id: &str, and: &str, more: &[&dyn rusqlite::ToSql]) -> Result<Vec<UndoCopy>> {
    let mut q = db.prepare(&format!(
        "SELECT slot, path, place, came, over, file, len, hash, gone FROM undo_copies WHERE session = ?1 {and}"
    ))?;
    let mut given: Vec<&dyn rusqlite::ToSql> = vec![&id];
    given.extend(more);
    let rows = q.query_map(given.as_slice(), |r| {
        let (file, gone): (Option<String>, Option<String>) = (r.get(5)?, r.get(8)?);
        let before = match (file, gone) {
            (Some(name), _) => UndoBefore::File {
                name,
                len: r.get::<_, Option<i64>>(6)?.unwrap_or(-1),
                hash: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
            },
            (None, Some(why)) => UndoBefore::Not(why),
            (None, None) => UndoBefore::NotThere,
        };
        Ok(UndoCopy { slot: r.get(0)?, path: r.get(1)?, place: r.get(2)?, came: r.get(3)?, over: r.get(4)?, before })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The files the copies `and` chooses are in.
fn files_of(db: &Connection, id: &str, and: &str, more: &[&dyn rusqlite::ToSql]) -> Result<Vec<String>> {
    let all = copies(db, id, and, more)?;
    let name = |c: UndoCopy| if let UndoBefore::File { name, .. } = c.before { Some(name) } else { None };
    Ok(all.into_iter().filter_map(name).collect())
}

/// A fork's copies: the session's, those of the turns it did not take left to the turn before them.
pub(crate) fn forked(db: &Connection, from: &str, new: &str, cut: i64) -> Result<()> {
    db.execute(
        "INSERT INTO undo_turns (session, turn) SELECT ?2, turn FROM undo_turns WHERE session = ?1",
        params![from, new],
    )?;
    db.execute(
        "INSERT INTO undo_copies (session, slot, path, place, came, over, file, len, hash, gone)
           SELECT ?2, slot, path, place, came, over, file, len, hash, gone FROM undo_copies WHERE session = ?1",
        params![from, new],
    )?;
    db.execute(
        "INSERT INTO undo_left (session, path, len, hash) SELECT ?2, path, len, hash FROM undo_left WHERE session = ?1",
        params![from, new],
    )?;
    // The files are the first session's too: none is let go.
    fold(db, new, cut).map(|_| ())
}

impl Store {
    /// Where the copies' content is: `undo/` beside the store's file (none for a store in memory).
    pub fn undo_folder(&self) -> Option<PathBuf> {
        let db = self.db.path().filter(|p| !p.is_empty())?;
        Some(Path::new(db).parent()?.join("undo"))
    }

    /// What the session keeps, no content read. Turns the conversation no longer has (cut back by a build that knows
    /// nothing of these copies) are left to the turn before them first.
    pub fn undo(&self, id: &str) -> Result<Undo> {
        let cut: Option<i64> = self
            .db
            .query_row(
                "SELECT messages FROM sessions s WHERE id = ?1
                   AND EXISTS (SELECT 1 FROM undo_turns WHERE session = s.id AND turn >= s.messages)",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(cut) = cut {
            let dropped = self.write(|db| fold(db, id, cut))?;
            self.let_go_undo(dropped);
        }
        let left = {
            let mut q = self.db.prepare("SELECT path, len, hash FROM undo_left WHERE session = ?1")?;
            q.query_map([id], |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.zip(r.get::<_, Option<i64>>(2)?))))?
                .collect::<rusqlite::Result<_>>()?
        };
        Ok(Undo { turns: self.undo_turns(id)?, copies: copies(&self.db, id, "", &[])?, left })
    }

    /// The places of the turns the session keeps copies for.
    pub fn undo_turns(&self, id: &str) -> Result<Vec<i64>> {
        let mut q = self.db.prepare("SELECT turn FROM undo_turns WHERE session = ?1 ORDER BY turn")?;
        Ok(q.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes these changes, all or none. A copy whose content cannot be written (a full disk, a folder that takes no
    /// file, the session's share used up) is taken without it, so that a later run says it is not there.
    pub fn undo_save(&self, id: &str, changes: &[UndoChange<'_>]) -> Result<()> {
        let folder = self.undo_folder().filter(|_| plain(id));
        let mut written = Vec::new();
        let mut rows: Vec<Option<UndoBefore>> = Vec::with_capacity(changes.len());
        for c in changes {
            let UndoChange::Copy { before, .. } = c else {
                rows.push(None);
                continue;
            };
            rows.push(Some(match before {
                UndoGiven::NotThere => UndoBefore::NotThere,
                UndoGiven::Not(why) => UndoBefore::Not((*why).to_string()),
                UndoGiven::Bytes { bytes, hash } => {
                    let name = format!("{id}-u{:016x}-{}.copy", *hash as u64, bytes.len());
                    let room = self.undo_bytes(id)? + bytes.len() as u64 <= SESSION_MOST;
                    match &folder {
                        Some(_) if !room => UndoBefore::Not("big".into()),
                        Some(dir) if write_copy(dir, &name, bytes).is_ok() => {
                            written.push(name.clone());
                            UndoBefore::File { name, len: bytes.len() as i64, hash: *hash }
                        }
                        _ => UndoBefore::Not("gone".into()),
                    }
                }
            }));
        }
        let saved = self.write(|db| {
            let mut dropped = Vec::new();
            for (c, before) in changes.iter().zip(&rows) {
                match c {
                    UndoChange::Turn(t) => {
                        db.execute("INSERT OR IGNORE INTO undo_turns (session, turn) VALUES (?1, ?2)", params![id, t])?;
                    }
                    UndoChange::NoTurn(t) => {
                        dropped.extend(files_of(db, id, "AND slot = ?2", &[t])?);
                        db.execute("DELETE FROM undo_copies WHERE session = ?1 AND slot = ?2", params![id, t])?;
                        db.execute("DELETE FROM undo_turns WHERE session = ?1 AND turn = ?2", params![id, t])?;
                    }
                    UndoChange::Copy { slot, path, place, came, over, .. } => {
                        dropped.extend(files_of(db, id, "AND slot = ?2 AND path = ?3", &[slot, path])?);
                        if *slot >= 0 {
                            db.execute(
                                "INSERT OR IGNORE INTO undo_turns (session, turn) VALUES (?1, ?2)",
                                params![id, slot],
                            )?;
                        }
                        let before = before.clone().unwrap_or(UndoBefore::Not("gone".into()));
                        let c = UndoCopy { slot: *slot, path: path.clone(), place: *place, came: *came, over: *over, before };
                        insert(db, id, &c)?;
                    }
                    UndoChange::Theirs { slot, path, came, over } => {
                        db.execute(
                            "UPDATE undo_copies SET came = ?4, over = ?5 WHERE session = ?1 AND slot = ?2 AND path = ?3",
                            params![id, slot, path, came, over],
                        )?;
                    }
                    UndoChange::NoCopy { slot, path } => {
                        dropped.extend(files_of(db, id, "AND slot = ?2 AND path = ?3", &[slot, path])?);
                        db.execute(
                            "DELETE FROM undo_copies WHERE session = ?1 AND slot = ?2 AND path = ?3",
                            params![id, slot, path],
                        )?;
                    }
                    UndoChange::Left { path, stamp } => {
                        db.execute(
                            "INSERT OR REPLACE INTO undo_left (session, path, len, hash) VALUES (?1, ?2, ?3, ?4)",
                            params![id, path, stamp.map(|s| s.0), stamp.map(|s| s.1)],
                        )?;
                    }
                    UndoChange::NoLeft { path } => {
                        db.execute("DELETE FROM undo_left WHERE session = ?1 AND path = ?2", params![id, path])?;
                    }
                }
            }
            Ok(dropped)
        });
        // Files no row names now go: those of rows that went, and those of a change that was not taken.
        match saved {
            Ok(dropped) => {
                self.let_go_undo(dropped);
                // A file that was there before its row was could be cleaned up in between, by another process: its row
                // keeps it now, so it is written again.
                for (c, row) in changes.iter().zip(&rows) {
                    if let UndoChange::Copy { before: UndoGiven::Bytes { bytes, .. }, .. } = c
                        && let (Some(dir), Some(UndoBefore::File { name, .. })) = (&folder, row)
                        && !dir.join(name).exists()
                    {
                        let _ = write_copy(dir, name, bytes);
                    }
                }
                Ok(())
            }
            Err(e) => {
                self.let_go_undo(written);
                Err(e)
            }
        }
    }

    /// The bytes of the copies the session keeps, one shared by several turns counted once.
    fn undo_bytes(&self, id: &str) -> Result<u64> {
        let n: i64 = self.db.query_row(
            "SELECT COALESCE(SUM(len), 0) FROM (SELECT DISTINCT file, len FROM undo_copies
               WHERE session = ?1 AND file IS NOT NULL)",
            [id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// Takes away the files of these no row names any more (a fork's row may): how many, and their bytes. With the
    /// write lock held, a part of them at a time, so that no process gives one a row between the look and the end of it.
    pub(crate) fn let_go_undo(&self, names: Vec<String>) -> (usize, u64) {
        let (mut files, mut bytes) = (0, 0);
        let Some(folder) = self.undo_folder() else { return (0, 0) };
        let names: Vec<String> = names.into_iter().collect::<HashSet<_>>().into_iter().collect();
        for part in names.chunks(100) {
            // Without the lock nothing goes: the next cleaning finds them.
            let _ = self.write(|db| {
                for name in part {
                    let named: bool =
                        db.query_row("SELECT EXISTS (SELECT 1 FROM undo_copies WHERE file = ?1)", [name], |r| {
                            r.get(0)
                        })?;
                    let Some(path) = undo_file(&folder, name).filter(|_| !named) else { continue };
                    let len = std::fs::metadata(&path).map_or(0, |m| m.len());
                    if std::fs::remove_file(path).is_ok() {
                        files += 1;
                        bytes += len;
                    }
                }
                Ok(())
            });
        }
        (files, bytes)
    }

    /// Cleans up as `policy` says, `at` being the time in milliseconds (the clock's, but for a test).
    pub fn clean_undo(&self, policy: &UndoPolicy, at: i64) -> Result<UndoReport> {
        let mut report = UndoReport::default();
        let Some(folder) = self.undo_folder() else { return Ok(report) };
        let ms = |d: Duration| d.as_millis() as i64;
        // Each session's last use (0: it is not there any more), the one used longest ago first.
        let sessions: Vec<(String, i64)> = {
            let mut q = self.db.prepare(
                "SELECT u.session, COALESCE(s.updated, 0) FROM (SELECT session FROM undo_turns
                   UNION SELECT session FROM undo_copies UNION SELECT session FROM undo_left) u
                 LEFT JOIN sessions s ON s.id = u.session ORDER BY 2",
            )?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
        };
        // The files as the file system has them: a link, or a name not given here, is left alone.
        let mut on_disk: HashMap<String, (u64, i64)> = HashMap::new();
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
            if is_undo_name(&name) && meta.is_file() {
                let written = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
                on_disk.insert(name, (meta.len(), written.map_or(at, |d| d.as_millis() as i64)));
            }
        }
        // Only what a session keeps counts: a file no row names goes by its age below, and pushes no session's out.
        let named: HashSet<String> = {
            let mut q = self.db.prepare("SELECT DISTINCT file FROM undo_copies WHERE file IS NOT NULL")?;
            q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        let mut total: u64 = on_disk.iter().filter(|(name, _)| named.contains(*name)).map(|(_, f)| f.0).sum();
        for (id, used) in sessions {
            if at - used < ms(policy.unused_after) && total <= policy.most_bytes {
                break;
            }
            // The rows first: a crash between leaves files no row names.
            let dropped = self.write(|db| {
                let dropped = files_of(db, &id, "", &[])?;
                for table in ["undo_turns", "undo_copies", "undo_left"] {
                    db.execute(&format!("DELETE FROM {table} WHERE session = ?1"), [&id])?;
                }
                Ok(dropped)
            })?;
            let (files, bytes) = self.let_go_undo(dropped);
            total = total.saturating_sub(bytes);
            report.sessions += 1;
            report.files += files;
            report.bytes += bytes;
        }
        let old: Vec<String> = on_disk
            .into_iter()
            .filter(|(_, (_, written))| at - written >= ms(policy.orphan_after))
            .map(|(name, _)| name)
            .collect();
        let (files, bytes) = self.let_go_undo(old);
        report.files += files;
        report.bytes += bytes;
        Ok(report)
    }

    /// [`Store::clean_undo`] by the clock, with the policy in force.
    pub fn sweep_undo(&self) -> Result<UndoReport> {
        self.clean_undo(&UndoPolicy::default(), now())
    }
}

#[cfg(test)]
mod tests {
    use ca_llm::Message;

    use super::*;

    const DAY: i64 = 24 * 3600 * 1000;

    fn store(d: &Path) -> Store {
        Store::open(&d.join("sessions.db")).expect("store")
    }

    /// A session with `turns` questions, each answered: they are at 0, 2, 4.
    fn session(s: &Store, turns: i64) -> String {
        let id = s.create("/w", "m", "ask").expect("session");
        for n in 0..turns {
            assert_eq!(s.append(&id, &Message::user("q"), true).expect("asked"), n * 2);
            s.append(&id, &Message::assistant("a"), false).expect("answered");
        }
        id
    }

    fn copy<'a>(slot: i64, path: &str, place: i64, bytes: &'a [u8]) -> UndoChange<'a> {
        let hash = bytes.iter().map(|b| i64::from(*b)).sum();
        let before = UndoGiven::Bytes { bytes, hash };
        UndoChange::Copy { slot, path: path.into(), place, came: false, over: false, before }
    }

    /// Each copy as `slot path content`, in order.
    fn kept(s: &Store, id: &str) -> Vec<String> {
        let mut all: Vec<String> = s
            .undo(id)
            .expect("undo")
            .copies
            .into_iter()
            .map(|c| {
                let what = match c.before {
                    UndoBefore::NotThere => "(not there)".into(),
                    UndoBefore::Not(why) => format!("({why})"),
                    UndoBefore::File { name, .. } => {
                        let folder = s.undo_folder().expect("a folder");
                        std::fs::read_to_string(undo_file(&folder, &name).expect("its place")).expect("its content")
                    }
                };
                format!("{} {} {what}{}", c.slot, c.path, if c.over { " over" } else { "" })
            })
            .collect();
        all.sort();
        all
    }

    fn files(d: &Path) -> usize {
        std::fs::read_dir(d.join("undo"))
            .map_or(0, |r| r.flatten().filter(|e| is_undo_name(&e.file_name().to_string_lossy())).count())
    }

    #[test]
    fn copies_are_there_when_the_store_is_opened_again_and_only_their_owner_reads_them() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 1);
        s.undo_save(&id, &[UndoChange::Turn(0)]).expect("begun");
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"one")]).expect("kept");
        let made = UndoChange::Copy {
            slot: 0,
            path: "/w/made".into(),
            place: 1,
            came: true,
            over: false,
            before: UndoGiven::NotThere,
        };
        s.undo_save(&id, &[made, UndoChange::Left { path: "/w/a".into(), stamp: Some((3, -7)) }]).expect("kept");
        s.undo_save(&id, &[UndoChange::Left { path: "/w/made".into(), stamp: None }]).expect("kept");
        drop(s);
        let s = store(d.path());
        assert_eq!(kept(&s, &id), ["0 /w/a one", "0 /w/made (not there)"]);
        let u = s.undo(&id).expect("undo");
        assert_eq!(u.turns, [0]);
        assert_eq!(u.left, [("/w/a".to_string(), Some((3, -7))), ("/w/made".to_string(), None)]);
        assert!(u.copies.iter().any(|c| c.came));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode(&d.path().join("undo")), 0o700);
            for f in std::fs::read_dir(d.path().join("undo")).expect("dir") {
                assert_eq!(mode(&f.expect("file").path()), 0o600);
            }
        }
    }

    #[test]
    fn a_turns_copies_go_with_it_and_a_content_two_turns_share_stays_for_the_other() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 3);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"same"), copy(2, "/w/b", 1, b"same"), copy(2, "/w/c", 2, b"other")])
            .expect("kept");
        assert_eq!(files(d.path()), 2);
        s.undo_save(&id, &[UndoChange::NoTurn(2)]).expect("gone");
        assert_eq!((kept(&s, &id), files(d.path())), (vec!["0 /w/a same".to_string()], 1));
        s.undo_save(&id, &[UndoChange::NoCopy { slot: 0, path: "/w/a".into() }]).expect("gone");
        assert_eq!((s.undo(&id).expect("undo").turns, files(d.path())), (vec![0], 0));
    }

    #[test]
    fn a_conversation_cut_back_leaves_the_copies_to_the_turn_before() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 3);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0"), copy(2, "/w/a", 1, b"a1"), copy(4, "/w/b", 2, b"b0")])
            .expect("kept");
        s.truncate(&id, 2).expect("cut");
        assert_eq!(kept(&s, &id), ["0 /w/a a0", "0 /w/b b0"]);
        assert_eq!((s.undo_turns(&id).expect("turns"), files(d.path())), (vec![0], 2), "a1 is let go");
        s.truncate(&id, 0).expect("cut");
        assert_eq!(kept(&s, &id), ["-1 /w/a a0", "-1 /w/b b0"]);
        assert!(s.undo_turns(&id).expect("turns").is_empty());
    }

    #[test]
    fn a_cut_by_a_build_that_knows_nothing_of_the_copies_is_made_good_when_they_are_read() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 2);
        let theirs = UndoChange::Theirs { slot: 2, path: "/w/a".into(), came: true, over: false };
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0"), copy(2, "/w/a", 1, b"a1"), theirs]).expect("kept");
        s.db.execute("DELETE FROM messages WHERE session = ?1 AND seq >= 2", [&id]).expect("cut");
        s.db.execute("UPDATE sessions SET messages = 2, turns = 1 WHERE id = ?1", [&id]).expect("cut");
        assert_eq!(kept(&s, &id), ["0 /w/a a0 over"]);
    }

    #[test]
    fn a_fork_has_copies_of_its_own_and_their_content_stays_while_one_of_the_two_names_it() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 2);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0"), copy(2, "/w/b", 1, b"b0")]).expect("kept");
        s.undo_save(&id, &[UndoChange::Left { path: "/w/a".into(), stamp: Some((1, 1)) }]).expect("left");
        let whole = s.fork(&id, None).expect("fork");
        let part = s.fork(&id, Some(2)).expect("fork");
        assert_eq!(kept(&s, &whole), ["0 /w/a a0", "2 /w/b b0"]);
        assert_eq!(kept(&s, &part), ["0 /w/a a0", "0 /w/b b0"]);
        assert_eq!(s.undo(&part).expect("undo").left.len(), 1);
        s.undo_save(&id, &[UndoChange::NoTurn(0), UndoChange::NoTurn(2)]).expect("gone");
        assert_eq!(kept(&s, &whole).len(), 2, "its content is there still");
    }

    #[test]
    fn a_session_deleted_takes_its_copies_with_it() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 1);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0"), UndoChange::Left { path: "/w/a".into(), stamp: None }])
            .expect("kept");
        s.db.execute("DELETE FROM sessions WHERE id = ?1", [&id]).expect("deleted");
        assert_eq!(s.undo(&id).expect("undo"), Undo::default());
        s.clean_undo(&UndoPolicy::default(), now() + 2 * DAY).expect("clean");
        assert_eq!(files(d.path()), 0);
    }

    #[test]
    fn copies_go_by_age_and_past_the_size_those_of_the_session_used_longest_ago() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let ids: Vec<String> = (0..3).map(|_| session(&s, 1)).collect();
        for (n, id) in ids.iter().enumerate() {
            s.undo_save(id, &[copy(0, "/w/a", 0, &[b'0' + n as u8; 100])]).expect("kept");
            s.db.execute("UPDATE sessions SET updated = ?2 WHERE id = ?1", params![id, now() + n as i64 * 10 * DAY])
                .expect("used");
        }
        let mine = d.path().join("undo/notes.copy");
        std::fs::write(&mine, "mine").expect("a file of the person's");
        assert_eq!(s.clean_undo(&UndoPolicy::default(), now()).expect("clean"), UndoReport::default());
        let small = UndoPolicy { most_bytes: 250, ..UndoPolicy::default() };
        let r = s.clean_undo(&small, now()).expect("clean");
        assert_eq!((r, kept(&s, &ids[0]).len()), (UndoReport { sessions: 1, files: 1, bytes: 100 }, 0));
        let r = s.clean_undo(&UndoPolicy::default(), now() + 41 * DAY).expect("clean");
        assert_eq!((r.sessions, kept(&s, &ids[1]).len(), kept(&s, &ids[2]).len()), (1, 0, 1));
        assert!(mine.exists());
    }

    #[test]
    fn a_file_no_row_names_pushes_no_sessions_copies_out() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 1);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0")]).expect("kept");
        std::fs::write(d.path().join("undo/gone-u0000000000000001-900.copy"), [0u8; 900]).expect("w");
        let small = UndoPolicy { most_bytes: 500, ..UndoPolicy::default() };
        assert_eq!(s.clean_undo(&small, now()).expect("clean").sessions, 0);
        assert_eq!(kept(&s, &id), ["0 /w/a a0"]);
    }

    #[test]
    fn a_file_left_by_a_crash_goes_once_it_is_a_day_old() {
        let d = tempfile::tempdir().expect("temp");
        let s = store(d.path());
        let id = session(&s, 1);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0")]).expect("kept");
        let half = d.path().join(format!("undo/{id}-u0000000000000001-9.copy.tmp77-3"));
        std::fs::write(&half, "half").expect("w");
        s.clean_undo(&UndoPolicy::default(), now()).expect("clean");
        assert!(half.exists(), "it may be another process's, at work now");
        s.clean_undo(&UndoPolicy::default(), now() + 2 * DAY).expect("clean");
        assert!(!half.exists());
        assert_eq!(kept(&s, &id), ["0 /w/a a0"]);
    }

    #[test]
    fn a_copy_that_cannot_be_written_is_known_to_be_missing_and_nothing_fails() {
        let d = tempfile::tempdir().expect("temp");
        // A file where the folder would be: no copy can be written, on any system and whoever runs this.
        std::fs::write(d.path().join("undo"), "in the way").expect("w");
        let s = store(d.path());
        let id = session(&s, 1);
        s.undo_save(&id, &[copy(0, "/w/a", 0, b"a0")]).expect("taken without its content");
        assert_eq!(kept(&s, &id), ["0 /w/a (gone)"]);
        let memory = Store::in_memory().expect("store");
        let id = session(&memory, 1);
        memory.undo_save(&id, &[copy(0, "/w/a", 0, b"a0")]).expect("a store in memory has no folder");
        assert_eq!(kept(&memory, &id), ["0 /w/a (gone)"]);
    }

    #[test]
    fn only_the_names_given_here_are_copies() {
        assert!(is_undo_name("20261126-091530-3f2a1c-u00000000000000ff-12.copy"));
        assert!(is_undo_name("s-u00000000000000ff-12.copy.tmp12-4"));
        for no in [
            "notes.copy",
            "s-uff-12.copy",
            "s-u00000000000000ff-.copy",
            "../s-u00000000000000ff-1.copy",
            "-u00000000000000ff-1.copy",
            "s-u00000000000000ff-1.copy.txt",
        ] {
            assert!(!is_undo_name(no), "{no}");
        }
    }
}
