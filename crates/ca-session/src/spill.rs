//! The files results past [`crate::SPILL_BYTES`] are kept in (`results/` beside the store), cleaned up by age and by
//! size. Only a file of the store's own is ever looked at: a regular file (never a link) in `results/` named
//! `SESSION-rN.txt`, as the store names them. Anything else in the folder, and anything outside it, is left alone.
//!
//! - A file no row names (a write that did not end in the store) goes once it is a day old: a younger one may be
//!   another process's, written just before its row.
//! - A file whose every row belongs to a session unused for a month goes, and so does what keeps the folder over its
//!   size, the least recently used first. The rows that named it are kept and say in words that the result is no
//!   longer on disk. A fork's rows name the file too: it goes only when every one of them has expired.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::{Result, Store};

/// How much is kept, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpillPolicy {
    /// A file no row names is let go after this long.
    pub orphan_after: Duration,
    /// A result of a session not used for this long is let go.
    pub unused_after: Duration,
    /// The folder's most bytes: past it the least recently used results are let go.
    pub most_bytes: u64,
}

impl Default for SpillPolicy {
    fn default() -> Self {
        SpillPolicy {
            orphan_after: Duration::from_secs(24 * 3600),
            unused_after: Duration::from_secs(30 * 24 * 3600),
            most_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}

/// What a cleaning did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpillReport {
    /// Files taken away, and their bytes.
    pub files: usize,
    pub bytes: u64,
    /// Results whose rows now say they are no longer on disk (the rest of `files` were named by no row).
    pub results: usize,
}

/// Whether a file's name is one the store gives: `SESSION-rN.txt`.
pub fn is_spill_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".txt") else { return false };
    let Some((session, n)) = stem.rsplit_once("-r") else { return false };
    !session.is_empty()
        && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
}

fn millis(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Store {
    /// Cleans `results/` as `policy` says, `now` being the time in milliseconds (the clock's, but for a test).
    pub fn clean_spills(&self, policy: &SpillPolicy, now: i64) -> Result<SpillReport> {
        let mut report = SpillReport::default();
        let Some(folder) = self.results_folder() else { return Ok(report) };
        // The store's own files in the folder, as the file system has them now: name, bytes, written.
        let mut files: Vec<(String, u64, i64)> = Vec::new();
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
            if is_spill_name(&name) && meta.is_file() {
                files.push((name, meta.len(), meta.modified().map_or(now, millis)));
            }
        }
        if files.is_empty() {
            return Ok(report);
        }
        // Which files rows name, and when the last of the sessions that name each was used.
        let mut named: HashMap<String, i64> = HashMap::new();
        {
            let mut q = self.db.prepare(
                "SELECT r.file, COALESCE(MAX(s.updated), 0) FROM results r LEFT JOIN sessions s ON s.id = r.session \
                 WHERE r.file IS NOT NULL GROUP BY r.file",
            )?;
            let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (file, used) = row?;
                named.insert(file, used);
            }
        }
        let (orphan_ms, unused_ms) = (policy.orphan_after.as_millis() as i64, policy.unused_after.as_millis() as i64);
        let mut kept: Vec<(String, u64, i64)> = Vec::new();
        for (name, bytes, written) in files {
            match named.get(&name) {
                None if now - written >= orphan_ms => {
                    if std::fs::remove_file(folder.join(&name)).is_ok() {
                        report.files += 1;
                        report.bytes += bytes;
                    }
                }
                None => {}
                Some(used) if now - used >= unused_ms => self.expire(&folder, &name, bytes, &mut report)?,
                Some(used) => kept.push((name, bytes, *used)),
            }
        }
        let mut total: u64 = kept.iter().map(|k| k.1).sum();
        kept.sort_by_key(|k| k.2);
        for (name, bytes, _) in kept {
            if total <= policy.most_bytes {
                break;
            }
            self.expire(&folder, &name, bytes, &mut report)?;
            total = total.saturating_sub(bytes);
        }
        Ok(report)
    }

    /// A result let go: its rows say so, then its file is taken away (a crash between leaves a file no row names,
    /// which goes with the orphans).
    fn expire(&self, folder: &Path, name: &str, bytes: u64, report: &mut SpillReport) -> Result<()> {
        let changed = self.write(|db| {
            Ok(db.execute(
                "UPDATE results SET file = NULL, text = '(A result of ' || COALESCE(len, 0) || ' bytes was taken off \
                 the disk to save space: it was kept in a file for a month or more, or the folder grew too large.)' \
                 WHERE file = ?1",
                [name],
            )?)
        })?;
        if std::fs::remove_file(folder.join(name)).is_ok() {
            report.files += 1;
            report.bytes += bytes;
            report.results += changed;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;

    const DAY: i64 = 24 * 3600 * 1000;

    fn now() -> i64 {
        millis(SystemTime::now())
    }

    /// A store with a result spilled in each of `n` sessions; the sessions' ids.
    fn spilled(d: &Path, n: usize) -> (Store, Vec<String>) {
        let s = Store::open(&d.join("sessions.db")).expect("store");
        let ids = (0..n)
            .map(|i| {
                let id = s.create("/w", "m", "ask").expect("session");
                assert_eq!(
                    s.keep_result_past(&id, &format!("{i} a line of the output\n").repeat(10), 10).expect("kept"),
                    "r1"
                );
                id
            })
            .collect();
        (s, ids)
    }

    #[test]
    fn only_the_stores_own_names_are_spill_files() {
        assert!(is_spill_name("20261126-091530-3f2a1c-r12.txt"));
        for no in ["notes.txt", "x-r.txt", "-r1.txt", "a-r1.md", "a-r1x.txt", "../a-r1.txt", "a b-r1.txt", "-r1"] {
            assert!(!is_spill_name(no), "{no}");
        }
    }

    #[test]
    fn a_result_of_a_session_unused_for_a_month_is_taken_off_the_disk_and_its_row_says_so() {
        let d = tempfile::tempdir().expect("temp");
        let (s, ids) = spilled(d.path(), 1);
        let file = s.result_file(&ids[0], "r1").expect("read").expect("file");
        let before = s.result_len(&ids[0], "r1").expect("len");
        // Used just now: nothing goes.
        assert_eq!(s.clean_spills(&SpillPolicy::default(), now()).expect("clean"), SpillReport::default());
        assert!(file.exists());
        let report = s.clean_spills(&SpillPolicy::default(), now() + 31 * DAY).expect("clean");
        assert_eq!((report.files, report.results), (1, 1));
        assert!(!file.exists());
        assert_eq!(s.result_file(&ids[0], "r1").expect("read"), None);
        let text = s.result(&ids[0], "r1").expect("read").expect("a row");
        assert!(text.contains("was taken off the disk") && text.contains(&before.expect("len").to_string()), "{text}");
        // Nothing is left to do, and the result is no error to read.
        assert_eq!(s.clean_spills(&SpillPolicy::default(), now() + 60 * DAY).expect("clean"), SpillReport::default());
    }

    #[test]
    fn a_file_no_row_names_goes_only_once_it_is_a_day_old() {
        let d = tempfile::tempdir().expect("temp");
        let (s, _) = spilled(d.path(), 1);
        let orphan = d.path().join("results/20260101-000000-abcdef-r7.txt");
        std::fs::write(&orphan, "written, its row not yet").expect("made");
        let report = s.clean_spills(&SpillPolicy::default(), now()).expect("clean");
        assert_eq!(report, SpillReport::default());
        assert!(orphan.exists(), "a fresh file may be another process's");
        let report = s.clean_spills(&SpillPolicy::default(), now() + 2 * DAY).expect("clean");
        assert_eq!((report.files, report.results), (1, 0));
        assert!(!orphan.exists());
    }

    #[test]
    fn a_file_a_fork_still_uses_stays_until_every_row_naming_it_has_expired() {
        let d = tempfile::tempdir().expect("temp");
        let (s, ids) = spilled(d.path(), 1);
        let file = s.result_file(&ids[0], "r1").expect("read").expect("file");
        let fork = s.fork(&ids[0], None).expect("fork");
        // The fork is used much later than the session it came from.
        s.db.execute("UPDATE sessions SET updated = ?2 WHERE id = ?1", params![fork, now() + 40 * DAY]).expect("used");
        let report = s.clean_spills(&SpillPolicy::default(), now() + 45 * DAY).expect("clean");
        assert_eq!(report, SpillReport::default());
        assert!(file.exists());
        assert_eq!(s.result_file(&fork, "r1").expect("read"), Some(file.clone()));
        // Once the fork is old as well, both rows say it is gone.
        let report = s.clean_spills(&SpillPolicy::default(), now() + 80 * DAY).expect("clean");
        assert_eq!((report.files, report.results), (1, 2));
        assert!(!file.exists());
        for id in [&ids[0], &fork] {
            assert!(s.result(id, "r1").expect("read").expect("row").contains("taken off the disk"));
        }
    }

    #[test]
    fn past_the_size_the_least_recently_used_go_first() {
        let d = tempfile::tempdir().expect("temp");
        let (s, ids) = spilled(d.path(), 3);
        for (i, id) in ids.iter().enumerate() {
            s.db.execute("UPDATE sessions SET updated = ?2 WHERE id = ?1", params![id, now() + i as i64 * 1000])
                .expect("used");
        }
        let one = std::fs::metadata(s.result_file(&ids[0], "r1").expect("read").expect("file")).expect("meta").len();
        let policy = SpillPolicy { most_bytes: one * 2 + one / 2, ..SpillPolicy::default() };
        let report = s.clean_spills(&policy, now() + 1000).expect("clean");
        assert_eq!((report.files, report.results), (1, 1));
        assert_eq!(s.result_file(&ids[0], "r1").expect("read"), None, "the oldest went");
        assert!(s.result_file(&ids[1], "r1").expect("read").is_some_and(|f| f.exists()));
        assert!(s.result_file(&ids[2], "r1").expect("read").is_some_and(|f| f.exists()));
    }

    #[test]
    fn nothing_that_is_not_the_stores_own_is_touched() {
        let d = tempfile::tempdir().expect("temp");
        let (s, _) = spilled(d.path(), 1);
        let folder = d.path().join("results");
        std::fs::write(folder.join("my-notes.txt"), "mine").expect("made");
        std::fs::write(folder.join("report.md"), "mine").expect("made");
        std::fs::create_dir_all(folder.join("sub")).expect("made");
        std::fs::write(folder.join("sub/20260101-000000-abcdef-r1.txt"), "mine").expect("made");
        let outside = d.path().join("elsewhere.txt");
        std::fs::write(&outside, "mine").expect("made");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, folder.join("20260101-000000-abcdef-r2.txt")).expect("link");
        let tiny = SpillPolicy { most_bytes: 0, ..SpillPolicy::default() };
        s.clean_spills(&tiny, now() + 90 * DAY).expect("clean");
        for kept in ["my-notes.txt", "report.md", "sub/20260101-000000-abcdef-r1.txt"] {
            assert!(folder.join(kept).exists(), "{kept}");
        }
        assert!(outside.exists());
        #[cfg(unix)]
        assert!(
            std::fs::symlink_metadata(folder.join("20260101-000000-abcdef-r2.txt")).is_ok(),
            "a link is not removed"
        );
        // A store in memory has no folder.
        assert_eq!(
            Store::in_memory().expect("store").clean_spills(&tiny, now()).expect("clean"),
            SpillReport::default()
        );
    }
}
