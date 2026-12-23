//! What a running program says of the sessions it has open, for the view of all sessions: whether each works, waits
//! for the person or stands idle. Nobody else can know it: the store says a turn is open, not whether the program that
//! runs it still lives, nor that it waits for an answer.
//!
//! Each process keeps one record in `live/` beside the store, only its owner's: `PID-TIME.json` with its process, the
//! face it is worked with, when it was last written (its heartbeat) and its sessions with their states (no title, no
//! word of a session). It is written anew when a state changes and every [`BEAT`], and goes with the last session.
//!
//! A process that was killed leaves its record. Whether it lives is told by the lock it holds on `PID-TIME.lock` for as
//! long as it runs, which the system lets go of however it ends: at once, on every system, and a later process given the
//! same id holds none. Where a file system has no locks the heartbeat tells it, [`STALE`] after the end.
//!
//! None of it may stop or slow a session: what cannot be written is left out, and readers take nothing the holder waits
//! for.

use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How often a record is written again while nothing changes.
pub const BEAT: Duration = Duration::from_secs(15);
/// How old a heartbeat may be where only it tells whether the process lives.
pub const STALE: Duration = Duration::from_secs(60);
/// How long the record of a process that ended is left before a later one removes it: one just begun, which has its
/// file and not its lock yet, is never taken for it.
const LEFT: Duration = Duration::from_secs(3600);
/// The most of a record that is read: one of Code Arena's own is far smaller.
const MOST: u64 = 1 << 20;

/// What a session does, as the program that has it open says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Idle,
    Working,
    /// It asked the person something and goes on once they answer.
    Waiting,
}

/// A session a running process has open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    pub session: String,
    pub state: State,
    /// Since when it is in that state (milliseconds since 1970).
    pub since: i64,
    pub pid: u32,
    /// What the session is worked with there (`terminal`, `window`, …), as [`set_face`] was told.
    pub face: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Open {
    id: String,
    #[serde(default)]
    state: State,
    #[serde(default)]
    since: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    pid: u32,
    #[serde(default)]
    face: String,
    /// Whether the process holds the lock beside it: without one, the heartbeat tells whether it lives.
    #[serde(default)]
    locked: bool,
    beat: i64,
    #[serde(default)]
    sessions: Vec<Open>,
}

/// A session this process has open.
struct Mine {
    working: bool,
    /// The questions of its own that wait.
    asks: usize,
    told: State,
    since: i64,
}

/// This process's record in one `live/` folder.
struct Own {
    /// The files' path, without their ending.
    stem: PathBuf,
    /// Held for as long as the record is.
    lock: Option<File>,
    sessions: HashMap<String, Mine>,
}

#[derive(Default)]
struct Process {
    own: HashMap<PathBuf, Own>,
    /// The questions that wait and belong to whatever session the process has open (a terminal and a window have one).
    asks: usize,
    face: String,
    beats: bool,
}

fn process() -> MutexGuard<'static, Process> {
    static PROCESS: std::sync::LazyLock<Mutex<Process>> = std::sync::LazyLock::new(Mutex::default);
    PROCESS.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The folder the records of a store's sessions are in.
pub fn folder(store: &Path) -> PathBuf {
    store.with_file_name("live")
}

/// What this process's sessions are worked with, said in its record.
pub fn set_face(face: &str) {
    let mut p = process();
    if p.face != face {
        p.face = face.to_string();
        p.write_all();
    }
}

/// What [`set_face`] was last told.
pub fn face() -> String {
    process().face.clone()
}

/// This process has `session` open, idle until it says otherwise.
pub fn open(dir: &Path, session: &str) {
    let mut p = process();
    if !p.own.contains_key(dir) {
        let Some(own) = Own::begin(dir) else { return };
        p.own.insert(dir.to_path_buf(), own);
    }
    if !p.beats {
        p.beats = std::thread::Builder::new()
            .name("session-beat".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(BEAT);
                    process().write_all();
                }
            })
            .is_ok();
    }
    if let Some(own) = p.own.get_mut(dir) {
        let fresh = Mine { working: false, asks: 0, told: State::Idle, since: now() };
        own.sessions.entry(session.to_string()).or_insert(fresh);
    }
    p.write(dir);
}

/// This process has `session` open no more.
pub fn close(session: &str) {
    let mut p = process();
    for dir in p.of(session) {
        if let Some(own) = p.own.get_mut(&dir) {
            own.sessions.remove(session);
        }
        p.write(&dir);
    }
}

/// The process ends: its records go.
pub fn close_all() {
    for (_, own) in process().own.drain() {
        own.end();
    }
}

/// A turn of `session` runs, or runs no more. Nothing for a session this process does not have open.
pub fn working(session: &str, yes: bool) {
    process().change(Some(session), |m| m.working = yes);
}

/// Something waits for the person, in whatever session this process has open, until what this gives is dropped.
pub fn asks() -> Asking {
    let mut p = process();
    p.asks += 1;
    p.change(None, |_| {});
    Asking(None)
}

/// The same in one session of a process that has several open.
pub fn asks_in(session: &str) -> Asking {
    process().change(Some(session), |m| m.asks += 1);
    Asking(Some(session.to_string()))
}

/// Something that waits for the person.
pub struct Asking(Option<String>);

impl Drop for Asking {
    fn drop(&mut self) {
        let mut p = process();
        match &self.0 {
            Some(s) => p.change(Some(s), |m| m.asks = m.asks.saturating_sub(1)),
            None => {
                p.asks = p.asks.saturating_sub(1);
                p.change(None, |_| {});
            }
        }
    }
}

impl Process {
    /// The folders whose record holds `session`.
    fn of(&self, session: &str) -> Vec<PathBuf> {
        self.own.iter().filter(|(_, o)| o.sessions.contains_key(session)).map(|(d, _)| d.clone()).collect()
    }

    /// Changes what is known of `session` (none: of each), and writes the records whose states are others for it.
    fn change(&mut self, session: Option<&str>, f: impl Fn(&mut Mine)) {
        let asks = self.asks;
        let mut other = Vec::new();
        for (dir, own) in &mut self.own {
            for (id, m) in &mut own.sessions {
                if session.is_some_and(|s| s != id) {
                    continue;
                }
                f(m);
                let state = if m.asks + asks > 0 {
                    State::Waiting
                } else if m.working {
                    State::Working
                } else {
                    State::Idle
                };
                if state != m.told {
                    (m.told, m.since) = (state, now());
                    other.push(dir.clone());
                }
            }
        }
        other.dedup();
        for dir in other {
            self.write(&dir);
        }
    }

    fn write_all(&mut self) {
        for dir in self.own.keys().cloned().collect::<Vec<_>>() {
            self.write(&dir);
        }
    }

    /// The record of `dir` written, or taken away when it holds no session any more.
    fn write(&mut self, dir: &Path) {
        if self.own.get(dir).is_some_and(|o| o.sessions.is_empty()) {
            if let Some(own) = self.own.remove(dir) {
                own.end();
            }
            return;
        }
        if let Some(own) = self.own.get(dir) {
            own.write(&self.face);
        }
    }
}

impl Own {
    /// A record begun: its lock taken first, so that no record is ever seen without it. None where the folder cannot be
    /// made (nothing is said of the sessions then).
    fn begin(dir: &Path) -> Option<Own> {
        crate::private_folder(dir).ok()?;
        sweep(dir, now());
        let stem = dir.join(format!("{}-{:x}", std::process::id(), now()));
        let mut o = OpenOptions::new();
        o.write(true).create(true).truncate(false);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        // A reader holds it for a moment at most, and none knows of it before its record is there.
        let lock = o.open(stem.with_extension("lock")).ok().filter(|f| f.try_lock().is_ok());
        Some(Own { stem, lock, sessions: HashMap::new() })
    }

    /// Written to a file beside it and put in its place, so that a reader finds the one before or this one, whole.
    fn write(&self, face: &str) {
        let record = Record {
            pid: std::process::id(),
            face: face.to_string(),
            locked: self.lock.is_some(),
            beat: now(),
            sessions: self
                .sessions
                .iter()
                .map(|(id, m)| Open { id: id.clone(), state: m.told, since: m.since })
                .collect(),
        };
        let Ok(text) = serde_json::to_string(&record) else { return };
        let tmp = self.stem.with_extension("tmp");
        if crate::write_private(&tmp, &text).is_err()
            || std::fs::rename(&tmp, self.stem.with_extension("json")).is_err()
        {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn end(self) {
        remove(&self.stem, self.lock);
    }
}

/// A record's files removed, the lock's last: Windows removes none that is open here.
fn remove(stem: &Path, lock: Option<File>) {
    let _ = std::fs::remove_file(stem.with_extension("json"));
    let _ = std::fs::remove_file(stem.with_extension("tmp"));
    drop(lock);
    let _ = std::fs::remove_file(stem.with_extension("lock"));
}

/// Whether a lock file is held: none where that cannot be told (no such file, a file system without locks).
fn held(lock: &Path) -> Option<bool> {
    let f = OpenOptions::new().read(true).open(lock).ok()?;
    match f.try_lock_shared() {
        Ok(()) => {
            let _ = f.unlock();
            Some(false)
        }
        Err(TryLockError::WouldBlock) => Some(true),
        Err(TryLockError::Error(_)) => None,
    }
}

/// Whether the process of a record still runs.
fn runs(stem: &Path, r: &Record, now: i64) -> bool {
    let fresh = now.abs_diff(r.beat) < STALE.as_millis() as u64;
    match held(&stem.with_extension("lock")) {
        Some(true) => true,
        Some(false) if r.locked => false,
        // A record whose lock file is gone is one being taken away.
        None if r.locked && !stem.with_extension("lock").exists() => false,
        _ => fresh,
    }
}

fn record(file: &Path) -> Option<Record> {
    use std::io::Read;
    let mut text = String::new();
    File::open(file).ok()?.take(MOST).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// The stems of the files of `dir` that end so.
fn stems(dir: &Path, ending: &str) -> Vec<PathBuf> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|e| e == ending)).map(|p| p.with_extension("")).collect()
}

/// The sessions running processes have open, by the records of `dir`. A session open in two of them is there twice.
pub fn read(dir: &Path) -> Vec<Live> {
    let mut out = Vec::new();
    let mut add = |pid: u32, face: &str, sessions: Vec<Open>| {
        out.extend(sessions.into_iter().map(|o| Live {
            session: o.id,
            state: o.state,
            since: o.since,
            pid,
            face: face.to_string(),
        }));
    };
    // Its own are known without the file: some file systems let a process take its own lock again, and would let go of
    // it with the reader's. The store names its folder by its real path, which may not be the one asked for here.
    let real = std::fs::canonicalize(dir).ok();
    let own = {
        let p = process();
        let same = |d: &Path| d == dir || real.is_some() && std::fs::canonicalize(d).ok() == real;
        p.own.iter().find(|(d, _)| same(d)).and_then(|(_, own)| {
            let sessions =
                own.sessions.iter().map(|(id, m)| Open { id: id.clone(), state: m.told, since: m.since }).collect();
            add(std::process::id(), &p.face, sessions);
            own.stem.file_name().map(std::ffi::OsStr::to_owned)
        })
    };
    let now = now();
    for stem in stems(dir, "json") {
        if own.is_some() && own.as_deref() == stem.file_name() {
            continue;
        }
        if let Some(r) = record(&stem.with_extension("json"))
            && runs(&stem, &r, now)
        {
            add(r.pid, &r.face, r.sessions);
        }
    }
    out
}

/// What processes that ended a while ago left is removed.
fn sweep(dir: &Path, now: i64) {
    let old = |file: &Path| {
        std::fs::metadata(file).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > LEFT))
    };
    for stem in stems(dir, "json") {
        let file = stem.with_extension("json");
        // One that cannot be read holds nothing for anybody, once it is old.
        if old(&file) && !record(&file).is_some_and(|r| runs(&stem, &r, now)) {
            remove(&stem, None);
        }
    }
    for stem in stems(dir, "lock").into_iter().chain(stems(dir, "tmp")) {
        let lock = stem.with_extension("lock");
        let left = old(&lock) || old(&stem.with_extension("tmp"));
        if left && !stem.with_extension("json").exists() && held(&lock) != Some(true) {
            remove(&stem, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record as another process wrote it, with its lock held by what this gives (none: it holds none).
    fn other(dir: &Path, name: &str, r: &Record, holds: bool) -> Option<File> {
        crate::private_folder(dir).expect("dir");
        let stem = dir.join(name);
        std::fs::write(stem.with_extension("json"), serde_json::to_string(r).expect("json")).expect("w");
        let f = File::create(stem.with_extension("lock")).expect("lock");
        holds.then(|| {
            f.try_lock().expect("held");
            f
        })
    }

    fn one(state: State, locked: bool, beat: i64) -> Record {
        let sessions = vec![Open { id: "s".into(), state, since: 5 }];
        Record { pid: 7, face: "terminal".into(), locked, beat, sessions }
    }

    #[test]
    fn a_session_says_it_works_or_waits_and_is_gone_when_it_is_closed() {
        let d = tempfile::tempdir().expect("temp");
        let dir = folder(&d.path().join("sessions.db"));
        assert!(read(&dir).is_empty(), "no folder yet");
        let state = || read(&dir).iter().find(|l| l.session == "live-a").map(|l| l.state);
        open(&dir, "live-a");
        assert_eq!(state(), Some(State::Idle));
        working("live-a", true);
        assert_eq!(state(), Some(State::Working));
        let (one, two) = (asks_in("live-a"), asks_in("live-a"));
        assert_eq!(state(), Some(State::Waiting));
        drop(one);
        assert_eq!(state(), Some(State::Waiting), "another question waits");
        drop(two);
        assert_eq!(state(), Some(State::Working));
        // What the file says is what is known here.
        let file = stems(&dir, "json").pop().expect("a record").with_extension("json");
        let r = record(&file).expect("read");
        assert_eq!(
            (r.pid, r.sessions[0].id.as_str(), r.sessions[0].state),
            (std::process::id(), "live-a", State::Working)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&file), mode(&file.with_extension("lock"))), (0o700, 0o600, 0o600));
        }
        working("live-a", false);
        assert_eq!(state(), Some(State::Idle));
        close("live-a");
        assert!(read(&dir).is_empty());
        assert_eq!(std::fs::read_dir(&dir).expect("dir").count(), 0, "its files go with it");
        working("live-a", true);
        assert!(read(&dir).is_empty(), "a session not open here says nothing");
    }

    #[test]
    fn a_process_that_ended_is_not_running_whatever_its_record_says_and_whoever_has_its_id() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        // The id is this very process's, which runs, and the heartbeat is of this moment: the lock tells.
        let r = Record { pid: std::process::id(), ..one(State::Working, true, now()) };
        let lock = other(&dir, "7-a", &r, true);
        assert_eq!(read(&dir).len(), 1);
        drop(lock);
        assert!(read(&dir).is_empty(), "its lock went with it");
    }

    #[test]
    fn a_lock_held_is_a_process_that_runs_however_old_its_heartbeat() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        // As after a computer slept.
        let _lock = other(&dir, "7-a", &one(State::Waiting, true, 0), true);
        let all = read(&dir);
        assert_eq!((all[0].state, all[0].pid, all[0].face.as_str(), all[0].since), (State::Waiting, 7, "terminal", 5));
    }

    #[test]
    fn without_locks_the_heartbeat_tells() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        other(&dir, "7-a", &one(State::Working, false, now()), false);
        assert_eq!(read(&dir).len(), 1);
        other(&dir, "7-a", &one(State::Working, false, now() - STALE.as_millis() as i64 - 1), false);
        assert!(read(&dir).is_empty());
    }

    #[test]
    fn a_record_that_is_none_is_passed_over_and_an_unknown_field_is_not() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        crate::private_folder(&dir).expect("dir");
        std::fs::write(dir.join("x.json"), "{half").expect("w");
        std::fs::write(
            dir.join("y.json"),
            format!(r#"{{"pid":1,"beat":{},"new":[1],"sessions":[{{"id":"s","more":2}}]}}"#, now()),
        )
        .expect("w");
        assert_eq!(read(&dir).iter().map(|l| (l.session.as_str(), l.state)).collect::<Vec<_>>(), [("s", State::Idle)]);
    }

    #[test]
    fn a_heartbeat_of_no_real_time_is_no_running_process_and_stops_no_reader() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        for (n, beat) in [i64::MIN, i64::MAX].into_iter().enumerate() {
            other(&dir, &format!("7-{n}"), &one(State::Working, false, beat), false);
        }
        assert!(read(&dir).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn its_own_record_is_known_by_another_path_to_its_folder_without_its_file_being_opened() {
        let d = tempfile::tempdir().expect("temp");
        let real = d.path().join("data");
        std::fs::create_dir(&real).expect("dir");
        std::os::unix::fs::symlink(&real, d.path().join("link")).expect("link");
        let dir = folder(&real.join("sessions.db"));
        open(&dir, "live-linked");
        let file = stems(&dir, "json").pop().expect("a record").with_extension("json");
        // Another's words in the file: they are read only if the file is taken for another process's.
        std::fs::write(&file, "{}").expect("w");
        let all = read(&folder(&d.path().join("link").join("sessions.db")));
        assert_eq!(all.iter().map(|l| l.session.as_str()).collect::<Vec<_>>(), ["live-linked"]);
        close("live-linked");
    }

    #[test]
    fn what_ended_long_ago_is_swept_and_what_runs_or_just_ended_is_left() {
        let d = tempfile::tempdir().expect("temp");
        let dir = d.path().join("live");
        let past = std::time::SystemTime::now() - 2 * LEFT;
        let age = |name: &str| {
            for e in ["json", "lock"] {
                let f = OpenOptions::new().write(true).open(dir.join(name).with_extension(e)).expect("open");
                f.set_modified(past).expect("aged");
            }
        };
        other(&dir, "1-dead", &one(State::Working, true, 0), false);
        let _runs = other(&dir, "2-runs", &one(State::Idle, true, 0), true);
        other(&dir, "3-just", &one(State::Working, true, now()), false);
        age("1-dead");
        age("2-runs");
        sweep(&dir, now());
        let mut left: Vec<_> = stems(&dir, "json").iter().map(|p| p.file_name().expect("n").to_owned()).collect();
        left.sort();
        assert_eq!(left, ["2-runs", "3-just"]);
        assert!(!dir.join("1-dead.lock").exists());
    }
}
