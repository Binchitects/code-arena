//! A session on a host that may go on after its window: a file of this computer's (`remote-kept/HASH.hold`, its owner's
//! alone) has the key it is taken up with, for a window that crashed, or was closed while the link was down. A window
//! opened on that host offers it; nothing takes it up unasked. While the window that has the session is there it holds
//! the lock beside the file, and no other window reads it.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// How often a window writes again until when its session would go on.
const EVERY: Duration = Duration::from_secs(60);

/// What takes a session up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub host: String,
    pub folder: Option<String>,
    pub session: String,
    pub key: String,
    /// It has ended by itself after this (milliseconds since 1970), if its window went as it was written.
    pub until: i64,
}

fn file(data: &Path, host: &str, session: &str) -> PathBuf {
    super::stops::file(data, host, session).with_extension("hold")
}

/// The lock of the window that has a session. Let go by name: a program being started has the file open for a moment.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The lock beside `file`, when no window has it.
fn lock_of(file: &Path) -> Option<Lock> {
    let f = File::options().create(true).truncate(false).write(true).open(file.with_extension("window")).ok()?;
    f.try_lock().ok().map(|()| Lock(f))
}

fn read(file: &Path) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// The session this window has, as it is kept.
#[derive(Default)]
pub struct Mine(Option<(Kept, Instant, Lock)>);

impl Mine {
    /// The session `session` on `host` that a window which is no more left, taken as this window's from now on: its
    /// key, and no other window reads it while this one is there. Two windows shown the same key would take the session
    /// from each other for as long as both are open.
    pub fn take(data: &Path, host: &str, session: &str) -> Option<(Mine, String)> {
        let f = file(data, host, session);
        // Looked for first: the lock's file is made by asking for it.
        read(&f)?;
        let lock = lock_of(&f)?;
        // Read again: it is nobody else's to change from here on.
        match read(&f).filter(|k| super::stops::now() < k.until && k.host == host && k.session == session) {
            Some(k) => {
                let key = k.key.clone();
                Some((Mine(Some((k, Instant::now(), lock))), key))
            }
            None => {
                let _ = std::fs::remove_file(&f);
                drop(lock);
                let _ = std::fs::remove_file(f.with_extension("window"));
                None
            }
        }
    }

    /// `now` is kept: at once when it is another than before, else once in a while.
    pub fn keep(&mut self, data: &Path, now: Kept) {
        let same = |k: &Kept| (&k.host, &k.session) == (&now.host, &now.session);
        if self.0.as_ref().is_some_and(|(k, ..)| !same(k)) {
            self.done(data);
        }
        let to = file(data, &now.host, &now.session);
        let lock = match self.0.take() {
            Some((k, at, lock)) if (&k.key, &k.folder) == (&now.key, &now.folder) && at.elapsed() < EVERY => {
                self.0 = Some((k, at, lock));
                return;
            }
            Some((.., lock)) => lock,
            None => {
                let _ = std::fs::create_dir_all(data.join("remote-kept"));
                // Another window has it: it is that one's to keep.
                let Some(lock) = lock_of(&to) else { return };
                lock
            }
        };
        let new = to.with_extension(format!("{}.new", std::process::id()));
        let wrote = crate::remote::write_private(&new, serde_json::to_string(&now).unwrap_or_default().as_bytes())
            .and_then(|()| std::fs::rename(&new, &to));
        if let Err(e) = wrote {
            crate::log::line(&format!("the session on {} could not be kept for a later window: {e}", now.host));
        }
        self.0 = Some((now, Instant::now(), lock));
    }

    /// The session has ended, or is not this window's any more.
    pub fn done(&mut self, data: &Path) {
        if let Some((k, _, lock)) = self.0.take() {
            let f = file(data, &k.host, &k.session);
            let _ = std::fs::remove_file(&f);
            drop(lock);
            let _ = std::fs::remove_file(f.with_extension("window"));
        }
    }
}

/// Those on `host` that a window which is no more left, and that may go on still; what is out of date is taken away.
pub fn on(data: &Path, host: &str) -> Vec<Kept> {
    let files = std::fs::read_dir(data.join("remote-kept")).into_iter().flatten().flatten().map(|e| e.path());
    let mut out = Vec::new();
    for f in files.filter(|f| f.extension().is_some_and(|x| x == "hold")) {
        let Some(lock) = lock_of(&f) else { continue };
        match read(&f).filter(|k| super::stops::now() < k.until) {
            Some(k) if k.host == host => out.push(k),
            Some(_) => {}
            None => {
                let _ = std::fs::remove_file(&f);
                drop(lock);
                let _ = std::fs::remove_file(f.with_extension("window"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(session: &str, minutes: i64) -> Kept {
        let until = super::super::stops::now() + minutes * 60_000;
        Kept { host: "dev@box".into(), folder: Some("/work".into()), session: session.into(), key: "k".into(), until }
    }

    #[test]
    fn a_session_is_offered_once_its_window_is_no_more_and_until_it_has_ended_by_itself() {
        let data = tempfile::tempdir().expect("data");
        let mut mine = Mine::default();
        mine.keep(data.path(), kept("s1", 60));
        assert_eq!(on(data.path(), "dev@box"), [], "its window is there");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let f = file(data.path(), "dev@box", "s1");
            assert_eq!(std::fs::metadata(f).expect("kept").permissions().mode() & 0o777, 0o600);
        }
        // Another window of the same session keeps nothing over it.
        let mut other = Mine::default();
        other.keep(data.path(), Kept { key: "not mine".into(), ..kept("s1", 60) });
        assert!(other.0.is_none());
        // The window crashed: the system lets its lock go.
        drop(mine);
        let all = on(data.path(), "dev@box");
        assert_eq!(all.iter().map(|k| (k.session.as_str(), k.key.as_str())).collect::<Vec<_>>(), [("s1", "k")]);
        assert_eq!(on(data.path(), "box"), [], "another host");
        // One whose time is past is taken away, with its lock.
        let mut late = Mine::default();
        late.keep(data.path(), kept("s2", -1));
        drop(late);
        assert_eq!(on(data.path(), "dev@box").len(), 1);
        assert!(!file(data.path(), "dev@box", "s2").exists());
    }

    #[test]
    fn a_session_left_is_taken_by_one_window_and_is_no_other_windows_while_that_one_is_there() {
        let data = tempfile::tempdir().expect("data");
        assert!(Mine::take(data.path(), "dev@box", "s1").is_none(), "none was left");
        assert_eq!(std::fs::read_dir(data.path().join("remote-kept")).into_iter().flatten().count(), 0);
        let mut left = Mine::default();
        left.keep(data.path(), kept("s1", 60));
        assert!(Mine::take(data.path(), "dev@box", "s1").is_none(), "its window is there");
        drop(left);
        let (mut mine, key) = Mine::take(data.path(), "dev@box", "s1").expect("left");
        assert_eq!(key, "k");
        assert!(Mine::take(data.path(), "dev@box", "s1").is_none(), "another window took it");
        assert_eq!(on(data.path(), "dev@box"), [], "and it is offered to none");
        // The host gave it another key: kept in place of the one before, by the window that has it.
        mine.keep(data.path(), Kept { key: "k2".into(), ..kept("s1", 60) });
        drop(mine);
        assert_eq!(Mine::take(data.path(), "dev@box", "s1").expect("left").1, "k2");
        // One whose time is past is nobody's, and is taken away.
        let mut late = Mine::default();
        late.keep(data.path(), kept("s2", -1));
        drop(late);
        assert!(Mine::take(data.path(), "dev@box", "s2").is_none());
        assert!(!file(data.path(), "dev@box", "s2").exists());
    }

    #[test]
    fn the_window_keeps_the_session_it_has_now_and_nothing_once_it_ended() {
        let data = tempfile::tempdir().expect("data");
        let mut mine = Mine::default();
        mine.keep(data.path(), kept("s1", 60));
        mine.keep(data.path(), kept("s2", 60));
        assert!(!file(data.path(), "dev@box", "s1").exists());
        mine.keep(data.path(), Kept { key: "k2".into(), ..kept("s2", 60) });
        assert_eq!(read(&file(data.path(), "dev@box", "s2")).expect("kept").key, "k2");
        mine.done(data.path());
        assert_eq!(std::fs::read_dir(data.path().join("remote-kept")).expect("dir").count(), 0);
    }
}
