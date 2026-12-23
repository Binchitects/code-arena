//! The copies `/rewind` puts back, kept with the session: `ca_tools`' checkpoints given the session's store
//! (`ca_session`'s `undo.rs`), which know nothing of each other. A store that cannot be written changes nothing for
//! the run: its copies are in memory all the same.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use ca_session::{ACCEPTED, APART, Store, UndoBefore, UndoChange, UndoGiven};
use ca_tools::checkpoints::{Change, Checkpoints, Given, Keep, Loaded, Slot, Stamp, Stored, StoredCopy, Theirs, Why};

/// The session's copies in its store. The store is held weakly: a set of copies that outlives the session (a view
/// of it) does not keep the store open.
struct InStore {
    store: Weak<Mutex<Store>>,
    session: String,
    /// Where the copies' content is: read with no lock on the store, which a face may hold while it asks for a preview.
    folder: Option<PathBuf>,
}

impl InStore {
    fn file(&self, name: &str) -> Option<PathBuf> {
        ca_session::undo_file(self.folder.as_deref()?, name)
    }
}

/// The session's copies are kept in its store from now on, and those it has are there again.
pub fn keep(checkpoints: &Checkpoints, store: &Arc<Mutex<Store>>, session: &str) {
    let folder = store.lock().ok().and_then(|s| s.undo_folder());
    checkpoints.keep_in(Arc::new(InStore { store: Arc::downgrade(store), session: session.to_string(), folder }));
}

/// After the conversation was cut (a rewind, or the web's chat went another way): the copies follow, as the store's
/// have already.
pub fn cut(checkpoints: &Checkpoints, store: &Store, session: &str) {
    let Ok(messages) = store.summary(session).map(|s| s.messages) else { return };
    let kept = store.undo_turns(session).unwrap_or_default();
    // Where the store could not be told of the turns, the conversation's length alone says which are gone.
    checkpoints.keep_turns(|t| t < messages && (kept.is_empty() || kept.contains(&t)));
}

/// What was kept too long, or is too much, is let go: at most once a day, on a thread of its own with the store opened
/// again there, so that no start waits for it.
pub fn sweep(data: &Path) {
    let marker = data.join("undo").join(".swept");
    let day = std::time::Duration::from_secs(24 * 3600);
    let fresh = std::fs::metadata(&marker).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < day));
    if fresh || !marker.parent().is_some_and(Path::is_dir) {
        return;
    }
    let db = data.join("sessions.db");
    let _ = std::thread::Builder::new().name("undo-sweep".into()).spawn(move || {
        // Marked once it is done: a program that ends in the middle leaves it to the next.
        if Store::open(&db).is_ok_and(|s| s.sweep_undo().is_ok()) {
            let _ = std::fs::write(&marker, "");
        }
    });
}

fn number(slot: Slot) -> i64 {
    match slot {
        Slot::Turn(t) => t,
        Slot::Apart => APART,
        Slot::Accepted => ACCEPTED,
    }
}

fn slot(number: i64) -> Slot {
    match number {
        APART => Slot::Apart,
        ACCEPTED => Slot::Accepted,
        t => Slot::Turn(t),
    }
}

fn word(why: Why) -> &'static str {
    match why {
        Why::Secret => "secret",
        Why::Big => "big",
        Why::Gone => "gone",
    }
}

fn why(word: &str) -> Why {
    match word {
        "secret" => Why::Secret,
        "big" => Why::Big,
        _ => Why::Gone,
    }
}

/// The path as the store has it; none for one that is no Unicode, which would come back as another file's: its copy is
/// in memory only.
fn path(p: &Path) -> Option<String> {
    p.to_str().map(str::to_string)
}

fn stored(s: Stamp) -> (i64, i64) {
    (s.len as i64, s.hash as i64)
}

fn stamp((len, hash): (i64, i64)) -> Stamp {
    Stamp { len: len as u64, hash: hash as u64 }
}

impl Keep for InStore {
    fn load(&self) -> Option<Loaded> {
        let store = self.store.upgrade()?;
        let u = store.lock().ok()?.undo(&self.session).ok()?;
        let copy = |c: ca_session::UndoCopy| StoredCopy {
            slot: slot(c.slot),
            path: PathBuf::from(c.path),
            place: c.place.max(0) as u64,
            theirs: Theirs { came: c.came, over: c.over },
            before: match c.before {
                UndoBefore::NotThere => Stored::NotThere,
                UndoBefore::File { name, len, hash } => Stored::Kept(name, stamp((len, hash))),
                UndoBefore::Not(w) => Stored::Not(why(&w)),
            },
        };
        Some(Loaded {
            turns: u.turns,
            copies: u.copies.into_iter().map(copy).collect(),
            left: u.left.into_iter().map(|(p, s)| (PathBuf::from(p), s.map(stamp))).collect(),
        })
    }

    fn save(&self, changes: &[Change<'_>]) {
        let told: Vec<UndoChange<'_>> = changes
            .iter()
            .filter_map(|c| {
                Some(match c {
                    Change::Turn(t) => UndoChange::Turn(*t),
                    Change::NoTurn(t) => UndoChange::NoTurn(*t),
                    Change::Copy { slot, path: p, place, theirs, before } => UndoChange::Copy {
                        slot: number(*slot),
                        path: path(p)?,
                        place: *place as i64,
                        came: theirs.came,
                        over: theirs.over,
                        before: match before {
                            Given::NotThere => UndoGiven::NotThere,
                            Given::Bytes(bytes, s) => UndoGiven::Bytes { bytes, hash: s.hash as i64 },
                            Given::Not(why) => UndoGiven::Not(word(*why)),
                        },
                    },
                    Change::Theirs { slot, path: p, theirs } => {
                        UndoChange::Theirs { slot: number(*slot), path: path(p)?, came: theirs.came, over: theirs.over }
                    }
                    Change::NoCopy { slot, path: p } => UndoChange::NoCopy { slot: number(*slot), path: path(p)? },
                    Change::Left { path: p, stamp } => UndoChange::Left { path: path(p)?, stamp: stamp.map(stored) },
                    Change::NoLeft { path: p } => UndoChange::NoLeft { path: path(p)? },
                })
            })
            .collect();
        // Not kept (a full disk, a folder that is read only): the turn goes on, its undo in memory for this run.
        if let Some(store) = self.store.upgrade()
            && let Ok(store) = store.lock()
        {
            let _ = store.undo_save(&self.session, &told);
        }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.file(name)?).ok()
    }

    fn there(&self, name: &str, len: u64) -> bool {
        self.file(name).and_then(|f| std::fs::metadata(f).ok()).is_some_and(|m| m.len() == len)
    }
}
