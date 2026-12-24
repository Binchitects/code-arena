//! The PET's characters. A pack is a folder, or the same as one zip file, with a `pet.json` and the pictures it names;
//! it is checked and drawn in a process of this program's own ([`CHILD`]), and every face shows only the strips of
//! frames written there. Nothing of a pack runs, none of its words go to the model, and none comes from a project.
//!
//! What is fixed so far is what the others build on: the names, the messages' shapes and [`state`]. No character is
//! known yet, so [`find`] gives none and the PET is as it was.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub mod state;

/// The pack format this version reads; a higher one is refused.
pub const FORMAT: u32 = 1;
/// The first argument this program is run with to check or draw a pack.
pub const CHILD: &str = "__bake-pet";

/// The folders packs are looked for in, after the ones built in. The first pack with an id has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders {
    /// The person's own: `<config>/pets`, then `~/.code-arena/pets`.
    pub yours: Vec<PathBuf>,
    /// The ones brought in: `<data>/pets`.
    pub installed: PathBuf,
    /// The strips drawn and kept: `<data>/pets-made`.
    pub made: PathBuf,
}

/// Where a pack is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    BuiltIn,
    Yours,
    Installed,
}

/// A pack found, with what the picker shows of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub id: String,
    pub from: From,
    /// Its folder; none for one built in.
    pub at: Option<PathBuf>,
    /// An item of the `pets` message (docs/editor-protocol.md), its `error` said where it cannot be used.
    pub item: serde_json::Value,
}

/// Why a pack is refused: the file, and the words for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub file: String,
    pub why: String,
}

/// What a strip is asked for: a state of a pack at a size, in the person's colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub id: String,
    pub state: state::State,
    /// A frame's height in the screen's own pixels.
    pub px: u32,
    /// The pack's part of `pet.colors` (`{"look": "night", "skin": "#…"}`), or null.
    pub colors: serde_json::Value,
}

/// How a strip is played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Play {
    Loop,
    /// Once, then its last frame stays.
    Once,
    /// Played, then some seconds of rest.
    Rest,
}

/// One state's frames side by side in one PNG written by us.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    /// The state it shows: the one asked for, or what it falls back to.
    pub shown: state::State,
    pub png: Vec<u8>,
    /// The PNG's SHA-256, in hexadecimal.
    pub hash: String,
    /// A frame's width and height.
    pub cell: (u32, u32),
    /// How long each frame stays, in milliseconds: as many as there are frames.
    pub ms: Vec<u32>,
    pub play: Play,
    /// The frame shown where nothing is to move.
    pub still: usize,
}

/// Every pack there is, the ones built in first.
pub fn find(folders: &Folders) -> Vec<Found> {
    let _ = folders;
    Vec::new()
}

/// A folder or a `.capet` file read as a pack: the page shown before it is brought in, or every fault of it.
pub fn check(path: &Path) -> Result<serde_json::Value, Vec<Fault>> {
    Err(vec![Fault { file: path.display().to_string(), why: "This version reads no packs yet.".into() }])
}

/// The strip asked for, from the ones kept or drawn now by `program` (this program) run again.
pub fn strip(folders: &Folders, program: &Path, asked: &Asked) -> Result<Strip, Fault> {
    let _ = (folders, program);
    Err(Fault { file: asked.id.clone(), why: "There is no such character.".into() })
}

/// This program run again as [`CHILD`]: its exit code.
pub fn child(args: &[OsString]) -> i32 {
    let _ = args;
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_character_is_known_yet_and_a_pack_is_refused_with_words() {
        let dir = tempfile::tempdir().expect("a folder");
        let folders = Folders { yours: vec![dir.path().into()], ..Folders::default() };
        assert_eq!(find(&folders), []);
        let faults = check(dir.path()).expect_err("no pack is read");
        assert!(!faults[0].why.is_empty());
    }
}
