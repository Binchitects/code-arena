//! Where the copies outlive the run: what a session's store is told of each change ([`Keep`]), and which copies never
//! go to a disk (what may hold a secret, and what is too big).

use std::path::{Path, PathBuf};

/// The biggest copy kept on disk; a bigger one is in memory, for this run.
pub const MOST_KEPT: usize = 32 * 1024 * 1024;

/// What a file held, in short: its length and its hash (FNV-1a, 64 bits), the same in every build, since the store
/// keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub hash: u64,
}

impl Stamp {
    pub fn of(bytes: &[u8]) -> Stamp {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        Stamp { len: bytes.len() as u64, hash: h }
    }
}

/// Whose copy it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    /// The turn's whose question is at this place of the session.
    Turn(i64),
    /// Work's that no turn owns.
    Apart,
    /// What the person accepted the file as.
    Accepted,
}

/// Why no copy of a file is there to put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// It may hold a secret: its copy was in memory only, in the run that took it.
    Secret,
    /// It was too big, or the session's copies were too many: in memory only as well.
    Big,
    /// It could not be read, or its copy is not on the disk any more.
    Gone,
}

impl Why {
    /// The words a person reads after the file's name.
    pub fn words(self) -> &'static str {
        match self {
            Why::Secret => {
                "it may hold secrets, so its copy was never put on the disk and went with the run that took it"
            }
            Why::Big => "it was too big for its copy to be kept on the disk",
            Why::Gone => "its copy is not kept any more",
        }
    }
}

/// What a copy on the disk says the file held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stored {
    /// It was not there.
    NotThere,
    /// The copy by this name, of this content.
    Kept(String, Stamp),
    Not(Why),
}

/// A copy as the store has it, its content not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCopy {
    pub slot: Slot,
    pub path: PathBuf,
    /// Its place among all the copies taken.
    pub place: u64,
    pub theirs: Theirs,
    pub before: Stored,
}

/// The changes of someone else's a copy knows of: found when the agent wrote the file again, which wrote over them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Theirs {
    /// The file was not as the agent had left it when this copy was taken: the copy holds that change.
    pub came: bool,
    /// The file was changed after this copy, and the agent then wrote over that: no copy holds the change alone.
    pub over: bool,
}

/// What a session has on the disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub turns: Vec<i64>,
    pub copies: Vec<StoredCopy>,
    /// What the agent left in each file it wrote (`None`: it is not there).
    pub left: Vec<(PathBuf, Option<Stamp>)>,
}

/// What a copy is given to the store with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Given<'a> {
    NotThere,
    Bytes(&'a [u8], Stamp),
    Not(Why),
}

/// One change of the copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change<'a> {
    /// A turn began.
    Turn(i64),
    /// A turn's copies go.
    NoTurn(i64),
    /// A copy taken (in place of the one of that owner and file).
    Copy { slot: Slot, path: &'a Path, place: u64, theirs: Theirs, before: Given<'a> },
    /// A copy knows of more of someone else's changes.
    Theirs { slot: Slot, path: &'a Path, theirs: Theirs },
    /// A copy goes.
    NoCopy { slot: Slot, path: &'a Path },
    /// What the agent left in a file.
    Left { path: &'a Path, stamp: Option<Stamp> },
    /// What the agent left is not known any more (or may not be written down).
    NoLeft { path: &'a Path },
}

/// The store the copies are kept in, for one session. None of it fails a turn: what could not be kept is in memory for
/// the run, and that is all.
pub trait Keep: Send + Sync {
    /// What the session has, with no content read; `None` when it could not be read.
    fn load(&self) -> Option<Loaded>;
    /// All of these or none, on the disk before it returns.
    fn save(&self, changes: &[Change<'_>]);
    /// A copy's bytes, as they are on the disk (whoever asks compares them with the copy's stamp).
    fn read(&self, name: &str) -> Option<Vec<u8>>;
    /// Whether a copy's bytes are there, not read.
    fn there(&self, name: &str, len: u64) -> bool;
}

/// Whether a file may hold a secret, by its name or by what it holds: its copy is never put on the disk. Wide on
/// purpose: a file taken for one wrongly loses only its undo after a restart.
pub fn may_hold_secrets(path: &Path, bytes: &[u8]) -> bool {
    use crate::code_index::parse;
    let shown = path.to_string_lossy().replace('\\', "/");
    if crate::text::holds_secrets(&shown) || parse::secret_name(&shown) {
        return true;
    }
    let holds = |b: &[u8]| parse::secret_text(&String::from_utf8_lossy(b));
    // UTF-16's text is found without its zero bytes.
    if bytes.contains(&0) {
        holds(&bytes.iter().copied().filter(|b| *b != 0).collect::<Vec<u8>>())
    } else {
        holds(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_may_hold_a_secret_is_known_by_its_name_and_by_its_text() {
        for p in ["/w/.env", "/w/.env.local", "/w/server.pem", "/w/.npmrc", "/w/config/credentials.json"] {
            assert!(may_hold_secrets(Path::new(p), b""), "{p}");
        }
        assert!(!may_hold_secrets(Path::new("/w/src/main.rs"), b"fn main() {}"));
        // Put together here, so that no scanner takes this file for one that holds a key.
        let key = format!("token = \"{}{}\"", "gh", "p_0123456789abcdefghijABCDEFGHIJ0123456789");
        assert!(may_hold_secrets(Path::new("/w/notes.txt"), key.as_bytes()));
        let wide: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(may_hold_secrets(Path::new("/w/notes.txt"), &wide), "UTF-16");
    }

    #[test]
    fn a_stamp_is_the_same_in_every_build() {
        assert_eq!(Stamp::of(b""), Stamp { len: 0, hash: 0xcbf2_9ce4_8422_2325 });
        assert_eq!(Stamp::of(b"a"), Stamp { len: 1, hash: 0xaf63_dc4c_8601_ec8c });
    }
}
