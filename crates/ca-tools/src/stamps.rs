//! What the session has read of each file, so that a rewrite from memory is refused and an edit on a file that
//! changed since is said so. Shared by the session and its sub-agents (a [`crate::Context`] is cloned with it).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// How much of a file the model has seen, as the file is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// Never read in this session.
    No,
    /// Some lines of it.
    Part,
    /// All of it.
    Whole,
    /// Read, but the file is not as it was then.
    Changed,
}

#[derive(Debug, Clone)]
struct Seen {
    mtime: Option<SystemTime>,
    len: u64,
    /// Line ranges read (first, last), from 1, apart and in order.
    spans: Vec<(usize, usize)>,
    all: bool,
    /// The file's lines when they were last counted by a read; `usize::MAX` where only a write is known.
    total: usize,
}

/// The files read, by their real paths.
#[derive(Debug, Default)]
pub struct ReadStamps {
    files: Mutex<HashMap<PathBuf, Seen>>,
}

fn print(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

impl ReadStamps {
    fn files(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Seen>> {
        self.files.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lines `first..=last` of the file's `total` were read. Reads of a file as it is add up; one of a file that
    /// changed starts over.
    pub fn read(&self, path: &Path, (first, last): (usize, usize), total: usize) {
        let Some((mtime, len)) = print(path) else { return };
        let mut files = self.files();
        let seen = files.entry(path.to_path_buf()).or_insert(Seen { mtime, len, spans: vec![], all: false, total });
        if (seen.mtime, seen.len) != (mtime, len) {
            *seen = Seen { mtime, len, spans: vec![], all: false, total };
        }
        seen.total = total;
        if total == 0 {
            seen.all = true;
            return;
        }
        seen.spans.push((first, last));
        seen.spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in seen.spans.drain(..) {
            match merged.last_mut() {
                Some(m) if a <= m.1.saturating_add(1) => m.1 = m.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        seen.all = merged.first().is_some_and(|m| m.0 <= 1 && m.1 >= total);
        seen.spans = merged;
    }

    /// How much of the file has been read, as it is now.
    pub fn status(&self, path: &Path) -> Read {
        let files = self.files();
        let Some(seen) = files.get(path) else { return Read::No };
        if print(path) != Some((seen.mtime, seen.len)) {
            return Read::Changed;
        }
        if seen.all { Read::Whole } else { Read::Part }
    }

    /// The file was written by a tool: `whole` when the model knows all of it now (it wrote all of it, or read all
    /// of it before an edit), else what it had read is no longer a read of the file.
    pub fn wrote(&self, path: &Path, whole: bool) {
        let Some((mtime, len)) = print(path) else { return };
        let mut files = self.files();
        if whole {
            files.insert(path.to_path_buf(), Seen { mtime, len, spans: vec![], all: true, total: usize::MAX });
        } else if let Some(seen) = files.get_mut(path) {
            *seen = Seen { mtime, len, spans: vec![], all: false, total: usize::MAX };
        }
    }

    /// Nothing read is before the model any more (its context was started afresh): every file counts as not read.
    pub fn clear(&self) {
        self.files().clear();
    }

    /// The text of lines `first..=last` is no longer before the model: they count as read no more, but for those of
    /// them that `shown` (other reads still before it) holds. When all of them are shown still, nothing changes.
    pub fn forget(&self, path: &Path, (first, last): (usize, usize), shown: &[(usize, usize)]) {
        let mut gone = vec![(first, last)];
        for &(a, b) in shown {
            gone = gone.into_iter().flat_map(|g| without(g, (a, b))).collect();
        }
        let mut files = self.files();
        let Some(seen) = files.get_mut(path) else { return };
        if gone.is_empty() {
            return;
        }
        if seen.all && seen.spans.is_empty() {
            seen.spans = vec![(1, seen.total)];
        }
        for g in gone {
            seen.spans = seen.spans.drain(..).flat_map(|s| without(s, g)).collect();
        }
        seen.all = false;
    }
}

/// The lines of `a..=b` that are not in `from..=to`.
fn without((a, b): (usize, usize), (from, to): (usize, usize)) -> Vec<(usize, usize)> {
    if to < a || from > b {
        return vec![(a, b)];
    }
    let mut left = Vec::new();
    if from > a {
        left.push((a, from - 1));
    }
    if to < b {
        left.push((to + 1, b));
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_add_up_and_a_change_starts_over() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.txt");
        std::fs::write(&p, "1\n2\n3\n4\n").expect("write");
        let s = ReadStamps::default();
        assert_eq!(s.status(&p), Read::No);
        s.read(&p, (1, 2), 4);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (3, 4), 4);
        assert_eq!(s.status(&p), Read::Whole);
        std::fs::write(&p, "1\n2\n3\n4\n5\n").expect("write");
        assert_eq!(s.status(&p), Read::Changed);
        s.read(&p, (2, 5), 5);
        assert_eq!(s.status(&p), Read::Part, "the older read does not count for the new file");
    }

    #[test]
    fn lines_whose_text_is_gone_count_as_read_no_more_unless_another_read_shows_them() {
        let d = tempfile::tempdir().expect("temp");
        let p = d.path().join("a.txt");
        std::fs::write(&p, "1\n2\n3\n4\n").expect("write");
        let s = ReadStamps::default();
        s.read(&p, (1, 4), 4);
        s.forget(&p, (1, 2), &[(1, 4)]);
        assert_eq!(s.status(&p), Read::Whole, "shown still elsewhere");
        s.forget(&p, (2, 3), &[]);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (2, 3), 4);
        assert_eq!(s.status(&p), Read::Whole, "read again, they add up as before");
        // Written whole by the model, then its text gone.
        s.wrote(&p, true);
        s.forget(&p, (1, 1), &[]);
        assert_eq!(s.status(&p), Read::Part);
        // What is left runs to no counted end: a read after it adds to it.
        s.read(&p, (3, 3), 4);
        assert_eq!(s.status(&p), Read::Part);
        s.read(&p, (1, 1), 4);
        assert_eq!(s.status(&p), Read::Whole);
        assert_eq!(without((3, 9), (5, 6)), vec![(3, 4), (7, 9)]);
    }
}
