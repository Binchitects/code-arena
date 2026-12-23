//! What keeps the store through damage: dated snapshots of it, a check of it once a day, and the salvage of one that
//! cannot be read into a new one.
//!
//! Every open store holds a shared lock on `<file>.lock`. A salvage takes that lock alone, so it never moves the files
//! from under a program that has them open.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, params_from_iter, types::Value};

use crate::{Result, SessionError, Store};

/// Snapshots kept: the newest ones.
const KEPT: usize = 3;
/// The age at which the newest snapshot is made again.
const EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
/// The tables whose rows a salvage copies. The search index is not copied: it is made again from the messages.
const TABLES: &[&str] = &[
    "sessions",
    "messages",
    "compactions",
    "results",
    "drafts",
    "kept",
    "imports",
    "undo_turns",
    "undo_copies",
    "undo_left",
];

/// `path` with `end` after its whole name (`sessions.db` + `.lock`).
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(end);
    path.with_file_name(name)
}

/// The folder the snapshots of the store at `path` are in.
pub fn snapshots(path: &Path) -> PathBuf {
    path.with_file_name("backups")
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn lock_file(path: &Path) -> Option<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(beside(path, ".lock")).ok()
}

/// The lock an open store holds (none where the file system has no locks). Waits while a salvage runs.
pub(crate) fn shared(path: &Path) -> Option<File> {
    let f = lock_file(path)?;
    f.lock_shared().ok()?;
    Some(f)
}

/// The store's files to oneself, while the answer is held: `None` when a program has the store open.
pub fn alone(path: &Path) -> Option<File> {
    let f = lock_file(path)?;
    // A program just started holds its parent's locks until it has become itself, so one refusal is not an answer.
    for _ in 0..20 {
        if f.try_lock().is_ok() {
            return Some(f);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

/// Whether the error says the file itself is damaged.
pub(crate) fn damaged(e: &SessionError) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(e, SessionError::Sql(rusqlite::Error::SqliteFailure(f, _)) if matches!(f.code, DatabaseCorrupt | NotADatabase))
}

/// Writes down that the store at `path` was found damaged: the next open that has it alone salvages it.
pub(crate) fn mark_damaged(path: &Path) {
    let _ = std::fs::write(beside(path, ".damaged"), "");
}

pub(crate) fn marked(path: &Path) -> bool {
    beside(path, ".damaged").exists()
}

/// What the last salvage said, for the person: kept until [`heard`].
pub fn recovered(path: &Path) -> Option<String> {
    std::fs::read_to_string(beside(path, ".recovered")).ok()
}

pub fn heard(path: &Path) {
    let _ = std::fs::remove_file(beside(path, ".recovered"));
}

/// Whether SQLite's quick check passes. An error that says the file is damaged is a no; another is given.
fn sound(path: &Path) -> Result<bool> {
    let check = || -> Result<bool> {
        let db = Connection::open(path)?;
        db.busy_timeout(crate::BUSY_WAIT)?;
        let word: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        Ok(word == "ok")
    };
    match check() {
        Err(e) if damaged(&e) => Ok(false),
        other => other,
    }
}

/// A consistent copy of the store at `path`, written to `to` (which is replaced): safe while others write.
pub fn snapshot_to(path: &Path, to: &Path) -> Result<()> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(crate::BUSY_WAIT)?;
    copy_into(&db, to)
}

/// `VACUUM INTO` a file beside `to`, flushed and put in its place.
pub(crate) fn copy_into(db: &Connection, to: &Path) -> Result<()> {
    let file = |e: std::io::Error| SessionError::File(e.to_string());
    let tmp = beside(to, ".tmp");
    let _ = std::fs::remove_file(&tmp);
    let name = tmp.to_str().ok_or_else(|| SessionError::File("a path that is not UTF-8".into()))?;
    db.execute("VACUUM INTO ?1", [name])?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(file)?;
    }
    OpenOptions::new().write(true).open(&tmp).and_then(|f| f.sync_all()).map_err(file)?;
    std::fs::rename(&tmp, to).map_err(file)?;
    if let Some(dir) = to.parent() {
        ca_core::durable::sync_dir(dir);
    }
    Ok(())
}

/// The snapshots of the store, newest first.
fn all(path: &Path) -> Vec<PathBuf> {
    let prefix = format!("{}-", stem(path));
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(snapshots(path))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix) && name.ends_with(".db")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, p)| p).collect()
}

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S%.3f").to_string()
}

/// The daily care of the store: when its newest snapshot is a day old (or there is none), it is checked and, when it
/// passes, copied; the snapshots past [`KEPT`] are removed. A store that does not pass is marked for salvage and no
/// snapshot is touched. A store of another version is left alone. Slow for a large store: run it off any face.
pub fn maintain(path: &Path) -> Result<()> {
    let fresh = |p: &PathBuf| {
        std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < EVERY))
    };
    if !path.is_file() || all(path).first().is_some_and(fresh) {
        return Ok(());
    }
    let dir = snapshots(path);
    crate::private_folder(&dir).map_err(|e| SessionError::File(e.to_string()))?;
    // One program at a time.
    let Some(_one) = alone(&dir.join(stem(path))) else { return Ok(()) };
    let _open = shared(path);
    let version: i64 = Connection::open(path)?.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version != crate::SCHEMA {
        return Ok(());
    }
    if !sound(path)? {
        mark_damaged(path);
        return Ok(());
    }
    snapshot_to(path, &dir.join(format!("{}-{}.db", stem(path), stamp())))?;
    for old in all(path).into_iter().skip(KEPT) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// Puts in place a salvaged store a program that died left ready, its old files already moved away.
pub(crate) fn finish(path: &Path) {
    let ready = beside(path, ".salvage");
    if !path.exists()
        && ready.exists()
        && let Some(_alone) = alone(path)
        && !path.exists()
    {
        let _ = std::fs::rename(&ready, path);
    }
}

/// Salvages the store at `path` when it is damaged and no program has it open: what can be read of it goes into a new
/// store, what cannot is taken from the newest snapshot that opens, and the damaged files are moved together into a
/// folder of their own beside it. `false`: nothing was done, a program has it open.
pub(crate) fn salvage(path: &Path) -> Result<bool> {
    let Some(_alone) = alone(path) else { return Ok(false) };
    // Looked at again now that it is ours: another program may have salvaged it meanwhile.
    if path.exists() && sound(path)? {
        let _ = std::fs::remove_file(beside(path, ".damaged"));
        return Ok(true);
    }
    let file = |e: std::io::Error| SessionError::File(e.to_string());
    let tmp = beside(path, ".salvage.tmp");
    let _ = std::fs::remove_file(&tmp);
    let (mut filled, mut whole) = (None, false);
    {
        let new = Store::begin(&tmp)?;
        if let Ok(old) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
            whole = copy_rows(&old, &new)?;
        }
        if !whole {
            for snap in all(path) {
                let Ok(old) = Connection::open_with_flags(&snap, OpenFlags::SQLITE_OPEN_READ_ONLY) else { continue };
                if old.query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0)).is_ok() {
                    copy_rows(&old, &new)?;
                    filled = Some(snap);
                    break;
                }
            }
        }
        settle(&new)?;
    }
    let ready = beside(path, ".salvage");
    std::fs::rename(&tmp, &ready).map_err(file)?;
    let aside = path.with_file_name(format!("damaged-{}", stamp()));
    crate::private_folder(&aside).map_err(file)?;
    // The store last: while it is in its place, a program that dies here finds it damaged again.
    for end in ["-wal", "-shm", ""] {
        let from = beside(path, end);
        match std::fs::rename(&from, aside.join(from.file_name().unwrap_or_default())) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(file(e)),
            _ => {}
        }
    }
    std::fs::rename(&ready, path).map_err(file)?;
    ca_core::durable::sync_dir(&aside);
    if let Some(dir) = path.parent() {
        ca_core::durable::sync_dir(dir);
    }
    let _ = std::fs::remove_file(beside(path, ".damaged"));
    let said = format!(
        "The session store was damaged. What could be read of it was saved into a new one{}. The damaged files are kept in {}.",
        match (&filled, whole) {
            (_, true) => String::new(),
            (Some(s), _) => format!(", and what could not was taken from the snapshot {}", s.display()),
            (None, _) => "; some of it could not be read, and there was no snapshot to take it from".into(),
        },
        aside.display()
    );
    let _ = ca_core::durable::write_private(&beside(path, ".recovered"), said.as_bytes());
    Ok(true)
}

/// Copies every row that can be read and is not there yet. Whether all of `old` was read.
fn copy_rows(old: &Connection, new: &Connection) -> Result<bool> {
    let mut whole = true;
    for table in TABLES {
        let columns = |db: &Connection| -> rusqlite::Result<Vec<String>> {
            db.prepare("SELECT name FROM pragma_table_info(?1)")?.query_map([table], |r| r.get(0))?.collect()
        };
        let Ok(there) = columns(old) else {
            whole = false;
            continue;
        };
        let cols: Vec<String> = columns(new)?.into_iter().filter(|c| there.contains(c)).collect();
        if cols.is_empty() {
            continue;
        }
        let list = cols.join(", ");
        let marks = vec!["?"; cols.len()].join(", ");
        let mut put = new.prepare(&format!("INSERT OR IGNORE INTO {table} ({list}) VALUES ({marks})"))?;
        // Rows in order up to the first damaged page; if one is met, from the end back to it as well, and each
        // session's own rows by the index, which goes round it.
        let mut take = |sql: &str, of: Option<&str>| -> Result<bool> {
            let Ok(mut q) = old.prepare(sql) else { return Ok(false) };
            let Ok(mut rows) = q.query(params_from_iter(of)) else { return Ok(false) };
            loop {
                match rows.next() {
                    Ok(Some(r)) => {
                        let values: rusqlite::Result<Vec<Value>> = (0..cols.len()).map(|i| r.get(i)).collect();
                        match values {
                            // A value that no longer fits its column is left out with its row.
                            Ok(v) => drop(put.execute(params_from_iter(v))),
                            Err(_) => return Ok(false),
                        }
                    }
                    Ok(None) => return Ok(true),
                    Err(_) => return Ok(false),
                }
            }
        };
        let from = format!("SELECT {list} FROM {table}");
        if take(&from, None)? {
            continue;
        }
        whole = false;
        take(&format!("{from} ORDER BY 1 DESC, 2 DESC"), None)?;
        if matches!(*table, "messages" | "compactions" | "results" | "drafts" | "kept") {
            let ids: Vec<String> = new
                .prepare("SELECT id FROM sessions")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in ids {
                take(&format!("{from} WHERE session = ?1"), Some(&id))?;
            }
        }
    }
    Ok(whole)
}

/// Makes the counts of each session agree with the messages that are there (a new message takes the next place), and
/// the search index of them.
fn settle(db: &Connection) -> Result<()> {
    db.execute_batch(
        "UPDATE sessions SET
           messages = COALESCE((SELECT MAX(seq) + 1 FROM messages WHERE session = sessions.id), 0),
           turns = COALESCE((SELECT MAX(turn) FROM messages WHERE session = sessions.id), 0);
         DELETE FROM messages_text;",
    )?;
    let mut read = db.prepare("SELECT session, seq, body FROM messages")?;
    let mut put = db.prepare("INSERT INTO messages_text (text, session, seq) VALUES (?1, ?2, ?3)")?;
    let mut rows = read.query([])?;
    while let Some(r) = rows.next()? {
        let (session, seq, body): (String, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        if let Ok(m) = serde_json::from_str::<ca_llm::Message>(&body)
            && !m.content.is_empty()
        {
            put.execute(rusqlite::params![m.content, session, seq])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;

    fn filled(path: &Path, messages: usize) -> String {
        let s = Store::open(path).expect("open");
        let id = s.create("/p", "m", "ask").expect("session");
        for n in 0..messages {
            s.append(&id, &Message::user(format!("needle {n} {}", "x".repeat(2000))), true).expect("append");
        }
        id
    }

    fn moved_aside(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .expect("dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("damaged-")))
            .collect()
    }

    #[test]
    fn a_file_that_is_no_database_is_kept_and_the_snapshot_put_in_its_place() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        let id = filled(&path, 3);
        maintain(&path).expect("maintain");
        assert_eq!(all(&path).len(), 1);
        for end in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(beside(&path, end));
        }
        std::fs::write(&path, vec![7u8; 8192]).expect("damage");
        let s = Store::open(&path).expect("recovered");
        assert_eq!(s.summary(&id).expect("session").messages, 3);
        s.append(&id, &Message::user("after"), true).expect("append goes on");
        let aside = moved_aside(d.path());
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].join("sessions.db")).expect("kept"), vec![7u8; 8192]);
        assert!(recovered(&path).is_some_and(|w| w.contains("snapshot")), "{:?}", recovered(&path));
        heard(&path);
        assert!(recovered(&path).is_none());
    }

    #[test]
    fn a_damaged_page_is_found_by_the_daily_check_and_the_rest_is_salvaged() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        let id = filled(&path, 200);
        {
            let db = Connection::open(&path).expect("open");
            db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).expect("checkpoint");
        }
        let mut bytes = std::fs::read(&path).expect("read");
        let at = bytes.len() / 2 / 4096 * 4096;
        bytes[at..at + 3 * 4096].fill(0xA5);
        std::fs::write(&path, bytes).expect("damage");
        maintain(&path).expect("maintain");
        assert!(marked(&path), "the check finds it");
        assert!(all(&path).is_empty(), "a damaged store is not taken as a snapshot");
        let s = Store::open(&path).expect("salvaged");
        assert!(sound(&path).expect("check"));
        assert_eq!(s.summary(&id).expect("session").messages, 200, "the end of it was read too");
        assert_eq!(moved_aside(d.path()).len(), 1);
        assert!(!marked(&path));
    }

    #[test]
    fn what_a_session_keeps_beside_its_messages_is_salvaged_too() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        let id = filled(&path, 1);
        Store::open(&path).expect("open").set_kept(&id, "draft", Some("half a thought")).expect("kept");
        mark_damaged(&path);
        {
            let old = Connection::open(&path).expect("open");
            let new = Store::begin(&d.path().join("new.db")).expect("new");
            assert!(copy_rows(&old, &new).expect("copy"));
            let kept: String = new.query_row("SELECT value FROM kept", [], |r| r.get(0)).expect("copied");
            assert_eq!(kept, "half a thought");
        }
    }

    #[test]
    fn a_store_a_program_has_open_is_not_moved() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        filled(&path, 1);
        let _open = Store::open(&path).expect("open");
        assert!(!salvage(&path).expect("salvage"));
        assert!(alone(&path).is_none());
    }

    #[test]
    fn only_the_newest_snapshots_are_kept() {
        let d = tempfile::tempdir().expect("dir");
        let path = d.path().join("sessions.db");
        filled(&path, 1);
        let old = std::time::SystemTime::now() - EVERY - EVERY;
        for _ in 0..5 {
            maintain(&path).expect("maintain");
            for p in all(&path) {
                File::options().write(true).open(p).and_then(|f| f.set_modified(old)).expect("aged");
            }
        }
        assert_eq!(all(&path).len(), KEPT);
    }
}
