//! The most notices in an hour, for every Code Arena of this computer together: the times they were sent at, a line
//! each, in one file of the settings folder that one process at a time reads and writes. The file has times only.

use std::io::{Read as _, Seek as _, Write as _};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// The file's name.
pub const FILE: &str = "notices-sent";

const HOUR: i64 = 3600;

/// What of the file is read: more than the times of the most an hour may be set to have.
const MOST_READ: u64 = 64 * 1024;

/// Where the file cannot be written or locked: this process's own count.
static HERE: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// The time as the file keeps it.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Whether one more may be sent at `now`; it is counted when it may.
pub fn may_send(config: &Path, most: usize, now: i64) -> bool {
    match counted(config, most, now) {
        Some(may) => may,
        None => take(&mut HERE.lock().unwrap_or_else(|e| e.into_inner()), most, now),
    }
}

/// The times of the last hour, and this one with them when there is room. A time ahead of now is a clock put back: it is
/// dropped, or it would count for ever.
fn take(times: &mut Vec<i64>, most: usize, now: i64) -> bool {
    times.retain(|t| (0..HOUR).contains(&now.saturating_sub(*t)));
    let may = times.len() < most;
    if may {
        times.push(now);
    }
    may
}

/// None: the file could not be used.
fn counted(config: &Path, most: usize, now: i64) -> Option<bool> {
    let mut o = std::fs::OpenOptions::new();
    let mut file = o.read(true).write(true).create(true).truncate(false).open(config.join(FILE)).ok()?;
    // Held for a moment by another that counts; the lock goes with the file.
    let mut tries = 0;
    while file.try_lock().is_err() {
        tries += 1;
        if tries > 40 {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // A line that is no time (a write cut short, another's words) is dropped with the next write: it does not end the
    // count for good. Every line of its own is a few bytes, so what is past the most there can be is not its own.
    let mut text = Vec::new();
    (&mut file).take(MOST_READ).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut times: Vec<i64> = text.lines().filter_map(|l| l.trim().parse().ok()).collect();
    let may = take(&mut times, most, now);
    let text: String = times.iter().map(|t| format!("{t}\n")).collect();
    file.rewind().ok()?;
    file.set_len(0).ok()?;
    file.write_all(text.as_bytes()).ok()?;
    Some(may)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_hour_has_a_most_of_them_and_the_next_hour_begins_again() {
        let d = tempfile::tempdir().expect("dir");
        assert!(may_send(d.path(), 2, 1000) && may_send(d.path(), 2, 1001));
        assert!(!may_send(d.path(), 2, 1002), "a third in the hour");
        assert!(may_send(d.path(), 2, 1000 + HOUR), "the first is an hour old");
        assert!(!may_send(d.path(), 2, 1000 + HOUR));
        let kept = std::fs::read_to_string(d.path().join(FILE)).expect("file");
        assert!(kept.lines().all(|l| l.parse::<i64>().is_ok()), "times only: {kept}");
    }

    #[test]
    fn a_clock_put_back_does_not_end_the_notices() {
        let d = tempfile::tempdir().expect("dir");
        assert!(may_send(d.path(), 1, 1_000_000));
        assert!(may_send(d.path(), 1, 5000));
    }

    #[test]
    fn a_file_that_holds_something_else_is_put_right_and_counts_on() {
        let d = tempfile::tempdir().expect("dir");
        std::fs::write(d.path().join(FILE), b"\xff\xfe\nwords\n-9223372036854775808\n9223372036854775807\n999\n")
            .expect("write");
        assert!(may_send(d.path(), 2, 1000), "one is of this hour");
        assert_eq!(std::fs::read_to_string(d.path().join(FILE)).expect("file"), "999\n1000\n");
        assert!(!may_send(d.path(), 2, 1001));
    }

    #[test]
    fn with_no_folder_to_count_in_the_process_counts_itself() {
        let d = tempfile::tempdir().expect("dir");
        let gone = d.path().join("not-there");
        let sent = (0..5).filter(|_| may_send(&gone, 3, 77_000)).count();
        assert_eq!(sent, 3);
    }
}
