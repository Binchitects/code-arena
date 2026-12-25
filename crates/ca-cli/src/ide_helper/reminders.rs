//! The person's reminders: what they asked to be told, and when. Kept in the data folder's `reminders.json`, for the
//! person and not for a folder, whichever program wrote them; written whole, under a lock (`reminders.lock`), so that two
//! programs never lose one of each other's.
//!
//! One is told once: the program that is there at its time marks it as told, under the lock, and only then says it. With
//! none there it is told by the next one that starts, as late. A model never makes one: only the person's own line does,
//! and only after they saw the time that was understood.
//!
//! [`watch`] is one thread. It sleeps without end while no reminder waits. While one does it looks at the clock on the
//! wall every [`LOOK`] at most, as a sleep of the thread may leave out the time the machine was asleep: a reminder is
//! late by at most that much after the machine wakes.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The most that wait, and the most characters of one.
pub const MOST: usize = 100;
pub const MOST_CHARS: usize = 300;
/// The longest sleep while a reminder waits.
const LOOK: Duration = Duration::from_secs(60);
/// Told this long after its time, it is said to be late.
const LATE_MS: i64 = 2 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: String,
    pub text: String,
    /// When it is due and when it was made, in milliseconds since 1970.
    pub at: i64,
    #[serde(default)]
    pub made: i64,
}

/// A reminder whose time has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub one: Reminder,
    /// How late it is said, when nobody was there at its time.
    pub late: Option<Duration>,
}

fn file(data: &Path) -> PathBuf {
    data.join("reminders.json")
}

/// Those that wait, the next one first. A file that cannot be read has none; it is not written over (`change`).
pub fn list(data: &Path) -> Vec<Reminder> {
    read(data).unwrap_or_default()
}

fn read(data: &Path) -> io::Result<Vec<Reminder>> {
    let text = match std::fs::read_to_string(file(data)) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut all: Vec<Reminder> = serde_json::from_str(&text).map_err(io::Error::other)?;
    all.sort_by_key(|r| r.at);
    Ok(all)
}

/// The list read, changed by `f` and written, one program at a time.
fn change<T>(data: &Path, f: impl FnOnce(&mut Vec<Reminder>) -> T) -> io::Result<T> {
    std::fs::create_dir_all(data)?;
    let lock =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join("reminders.lock"))?;
    // Held until it is dropped; a file system with no locks is written without one.
    match lock.lock() {
        Err(e) if e.kind() != io::ErrorKind::Unsupported => return Err(e),
        _ => {}
    }
    let mut all = read(data)?;
    let before = all.clone();
    let said = f(&mut all);
    if all != before {
        all.sort_by_key(|r| r.at);
        ca_core::durable::write_private(&file(data), &serde_json::to_vec_pretty(&all)?)?;
    }
    Ok(said)
}

/// One more, for a person who saw the time it was understood as.
pub fn add(data: &Path, text: &str, at: i64, now: i64) -> Result<Reminder, String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err("Say what to be reminded of.".into());
    }
    if text.chars().count() > MOST_CHARS {
        return Err(format!("A reminder is at most {MOST_CHARS} characters long."));
    }
    if at <= now {
        return Err("That time has passed. Say another.".into());
    }
    let one = Reminder { id: format!("r{now}-{}", std::process::id()), text, at, made: now };
    let kept = change(data, |all| {
        if all.len() >= MOST {
            return Err(format!("{MOST} reminders wait already: remove one first."));
        }
        let mut one = one;
        // Two made in the same moment by one program are still two.
        while all.iter().any(|r| r.id == one.id) {
            one.id.push('x');
        }
        all.push(one.clone());
        Ok(one)
    });
    kept.unwrap_or_else(|e| Err(format!("The reminder could not be kept: {e}")))
}

/// One taken out, by its id: what it said, or none by that id.
pub fn remove(data: &Path, id: &str) -> Result<Option<Reminder>, String> {
    change(data, |all| all.iter().position(|r| r.id == id).map(|i| all.remove(i)))
        .map_err(|e| format!("The reminders could not be written: {e}"))
}

/// Those whose time has come, taken out of the list: whoever gets them says them, and nobody else does.
fn due(data: &Path, now: i64) -> io::Result<Vec<Told>> {
    change(data, |all| {
        let (come, wait): (Vec<_>, Vec<_>) = std::mem::take(all).into_iter().partition(|r| r.at <= now);
        *all = wait;
        let late = |r: &Reminder| (now - r.at > LATE_MS).then(|| Duration::from_millis((now - r.at) as u64));
        come.into_iter().map(|one| Told { late: late(&one), one }).collect()
    })
}

/// How long to sleep: until the first is due, [`LOOK`] at most; none, without end, while none waits.
fn sleep(all: &[Reminder], now: i64) -> Option<Duration> {
    let next = all.iter().map(|r| r.at).min()?;
    Some(Duration::from_millis((next - now).max(0) as u64).min(LOOK))
}

/// Wakes the thread of [`watch`]: the list was changed.
#[derive(Clone, Default)]
pub struct Bell(Arc<(Mutex<u64>, Condvar)>);

impl Bell {
    pub fn ring(&self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.1.notify_all();
    }

    fn rung(&self) -> u64 {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Until it is rung after `seen`, or for as long as `most`.
    fn wait(&self, seen: u64, most: Option<Duration>) {
        let held = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        match most {
            Some(most) => drop(self.0.1.wait_timeout_while(held, most, |n| *n == seen)),
            None => drop(self.0.1.wait_while(held, |n| *n == seen)),
        }
    }
}

/// Tells each reminder of `data` when its time comes, to `tell`, for as long as the program runs. The bell is rung by
/// whoever changes the list in this program; it is also what a program that stays rings when another one that kept some
/// has ended.
pub fn watch(data: PathBuf, tell: impl Fn(Told) + Send + 'static) -> Bell {
    let bell = Bell::default();
    let rung = bell.clone();
    let run = move || {
        let mut failed = false;
        loop {
            let seen = rung.rung();
            let now = chrono::Utc::now().timestamp_millis();
            let all = list(&data);
            if all.iter().any(|r| r.at <= now) {
                match due(&data, now) {
                    Ok(come) => {
                        failed = false;
                        come.into_iter().for_each(&tell);
                        continue;
                    }
                    // Not marked as told, so not told: again at the next look, and said once in the log.
                    Err(e) => {
                        if !std::mem::replace(&mut failed, true) {
                            crate::log::line(&format!("a reminder could not be told: {e}"));
                        }
                        rung.wait(seen, Some(LOOK));
                        continue;
                    }
                }
            }
            rung.wait(seen, sleep(&all, now));
        }
    };
    if let Err(e) = std::thread::Builder::new().name("reminders".into()).spawn(run) {
        crate::log::line(&format!("reminders are not told: {e}"));
    }
    bell
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_reminder_is_kept_whole_told_once_by_whoever_is_there_and_late_ones_say_so() {
        let dir = tempfile::tempdir().expect("dir");
        let data = dir.path();
        assert_eq!(list(data), []);
        let tea = add(data, "  tea \n is ready ", 5_000, 1_000).expect("kept");
        assert_eq!(tea.text, "tea is ready");
        let call = add(data, "call Sara", 2_000, 1_000).expect("kept");
        assert_ne!(tea.id, call.id);
        assert_eq!(list(data).iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["call Sara", "tea is ready"]);
        assert_eq!(due(data, 1_999).expect("read"), []);
        // Two programs at its time: one of them has it.
        let both: Vec<Told> = std::thread::scope(|s| {
            let ask = || due(data, 2_000).expect("read");
            let (a, b) = (s.spawn(ask), s.spawn(ask));
            [a.join().expect("a"), b.join().expect("b")].concat()
        });
        assert_eq!(both, [Told { one: call, late: None }]);
        // Nobody was there for an hour.
        let hour = 3_600_000;
        assert_eq!(due(data, 5_000 + hour).expect("read")[0].late, Some(Duration::from_secs(3_600)));
        assert_eq!(list(data), []);
    }

    #[test]
    fn what_cannot_be_kept_is_said_and_a_file_that_is_not_understood_is_not_written_over() {
        let dir = tempfile::tempdir().expect("dir");
        let data = dir.path();
        assert!(add(data, " ", 5, 1).is_err());
        assert!(add(data, &"x".repeat(MOST_CHARS + 1), 5, 1).expect_err("long").contains("300"));
        assert!(add(data, "x", 5, 5).expect_err("past").contains("passed"));
        for n in 0..MOST {
            add(data, "x", 10_000, n as i64).expect("kept");
        }
        assert!(add(data, "one more", 10_000, 1).expect_err("full").contains("100"));
        let first = list(data)[0].id.clone();
        assert_eq!(remove(data, &first).expect("written").map(|r| r.id), Some(first.clone()));
        assert_eq!(remove(data, &first), Ok(None));
        std::fs::write(file(data), "[{\"id\": 1").expect("damaged");
        assert!(add(data, "x", 10, 1).is_err());
        assert_eq!(std::fs::read_to_string(file(data)).expect("there"), "[{\"id\": 1");
    }

    #[test]
    fn it_sleeps_without_end_while_none_waits_and_looks_at_the_clock_now_and_then_while_one_does() {
        let one = |at| Reminder { id: "a".into(), text: "x".into(), at, made: 0 };
        assert_eq!(sleep(&[], 0), None);
        assert_eq!(sleep(&[one(500_000), one(1_500)], 1_000), Some(Duration::from_millis(500)));
        assert_eq!(sleep(&[one(3_600_000)], 0), Some(LOOK));
        assert_eq!(sleep(&[one(5)], 10), Some(Duration::ZERO));
    }

    #[test]
    fn the_watch_tells_one_that_came_while_no_program_ran_and_one_made_while_it_sleeps() {
        let dir = tempfile::tempdir().expect("dir");
        let data = dir.path();
        let now = chrono::Utc::now().timestamp_millis();
        add(data, "from yesterday", now - 86_000_000, now - 86_400_000).expect("kept");
        let (tx, rx) = mpsc::channel();
        let bell = watch(data.to_path_buf(), move |t| drop(tx.send(t)));
        let had = rx.recv().expect("told");
        assert!(had.one.text == "from yesterday" && had.late.is_some_and(|l| l > Duration::from_secs(80_000)));
        // None waits: it sleeps until it is rung.
        add(data, "soon", chrono::Utc::now().timestamp_millis() + 1, now).expect("kept");
        bell.ring();
        assert_eq!(rx.recv().expect("told").one.text, "soon");
        assert_eq!(list(data), []);
    }
}
