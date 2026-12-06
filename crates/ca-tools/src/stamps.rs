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
        let seen = files.entry(path.to_path_buf()).or_insert(Seen { mtime, len, spans: vec![], all: false });
        if (seen.mtime, seen.len) != (mtime, len) {
            *seen = Seen { mtime, len, spans: vec![], all: false };
        }
        if total == 0 {
            seen.all = true;
            return;
        }
        seen.spans.push((first, last));
        seen.spans.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in seen.spans.drain(..) {
            match merged.last_mut() {
                Some(m) if a <= m.1 + 1 => m.1 = m.1.max(b),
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
            files.insert(path.to_path_buf(), Seen { mtime, len, spans: vec![], all: true });
        } else if let Some(seen) = files.get_mut(path) {
            *seen = Seen { mtime, len, spans: vec![], all: false };
        }
    }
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
}
