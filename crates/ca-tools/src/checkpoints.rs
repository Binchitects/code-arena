//! A checkpoint per turn: what each file the turn's tools wrote held before the turn first wrote it (or that it
//! was not there). `/rewind` puts the files back from them. The last 50 turns are kept, in memory, for this run.
//! What work no turn owns wrote (a background task, a loop's run) is kept apart: a rewind of a turn leaves it,
//! but it is among the agent's changes. Each copy is kept in the order it was taken, so that what a file held first
//! is the earliest copy of it, whoever took that; a rewind that puts back a file a turn wrote before work apart did
//! takes that work's later edit of it back too (a file goes back whole), and forgets its copy.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many turns keep their checkpoint.
const KEPT: usize = 50;

#[derive(Debug, Default)]
pub struct Checkpoints {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    /// By the question's place: each file as it was before that turn wrote it.
    turns: BTreeMap<i64, Taken>,
    /// The plan's steps in the order they began in this run: each file as it was before that step wrote it.
    steps: Vec<(u32, Before)>,
    /// Each file as it was before work no turn owns first wrote it.
    apart: Taken,
    /// The place of the next copy a turn or work apart takes: the earliest is what a file held first.
    next: u64,
    /// What a file the person accepted the agent's changes to is compared with from then on: as it was when
    /// accepted (or the text accepted of it). The turns and the steps keep their own copies, for `/rewind` and
    /// `/plan undo`.
    accepted: Before,
}

/// Each file as it was before something wrote it (`None`: it was not there).
type Before = BTreeMap<PathBuf, Option<Vec<u8>>>;

/// Each file as it was before something wrote it, with the place of that copy among all those taken.
type Taken = BTreeMap<PathBuf, (u64, Option<Vec<u8>>)>;

/// What a rewind of the code did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub put_back: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

impl Checkpoints {
    /// A turn begins: its question is at `seq` in the session.
    pub fn begin(&self, seq: i64) {
        if let Ok(mut g) = self.inner.lock() {
            g.turns.entry(seq).or_default();
            while g.turns.len() > KEPT {
                let first = *g.turns.keys().next().unwrap_or(&seq);
                g.turns.remove(&first);
            }
        }
    }

    /// Before a tool writes `path` for `owner`: what it holds now is kept, once per turn and once per plan step, or
    /// once for work no turn owns.
    pub fn before_write(&self, path: &Path, owner: &crate::Owner) {
        let Ok(mut g) = self.inner.lock() else { return };
        let before = std::fs::read(path).ok();
        let at = g.next;
        g.next += 1;
        let Some(turn) = owner.turn() else {
            g.apart.entry(path.to_path_buf()).or_insert((at, before));
            return;
        };
        if let Some((_, step)) = g.steps.last_mut()
            && !step.contains_key(path)
        {
            step.insert(path.to_path_buf(), before.clone());
        }
        g.turns.entry(turn).or_default().entry(path.to_path_buf()).or_insert((at, before));
    }

    /// A step of the plan began: what its writes change is kept from now, for [`undo_step`](Self::undo_step).
    pub fn begin_step(&self, number: u32) {
        if let Ok(mut g) = self.inner.lock() {
            g.steps.retain(|(n, _)| *n != number);
            g.steps.push((number, BTreeMap::new()));
        }
    }

    /// The steps begun in this run, in order.
    pub fn steps(&self) -> Vec<u32> {
        self.inner.lock().map(|g| g.steps.iter().map(|(n, _)| *n).collect()).unwrap_or_default()
    }

    /// Puts the files back as they were before step `number` began, and before every step begun after it. Gives the
    /// steps undone and what was done; `None` when that step has not begun in this run.
    pub fn undo_step(&self, number: u32) -> Option<(Vec<u32>, Restored)> {
        let Ok(mut g) = self.inner.lock() else { return None };
        let at = g.steps.iter().position(|(n, _)| *n == number)?;
        let undone: Vec<(u32, Before)> = g.steps.drain(at..).collect();
        drop(g);
        let mut first_state: BTreeMap<PathBuf, Option<Vec<u8>>> = BTreeMap::new();
        for (_, files) in undone.iter().rev() {
            for (p, before) in files {
                first_state.insert(p.clone(), before.clone());
            }
        }
        // What was accepted of a file put back is undone with it.
        if let Ok(mut g) = self.inner.lock() {
            for p in first_state.keys() {
                g.accepted.remove(p);
            }
        }
        Some((undone.iter().map(|(n, _)| *n).collect(), put_back(first_state)))
    }

    /// Whether the turn at `seq` (or a later one) has a checkpoint in this run.
    pub fn has(&self, seq: i64) -> bool {
        self.inner.lock().map(|g| g.turns.contains_key(&seq)).unwrap_or(false)
    }

    /// Each file the turn at `seq` wrote, its sub-agents' writes among them, as it was before the first of those writes.
    pub fn before_turn(&self, seq: i64) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let Ok(g) = self.inner.lock() else { return vec![] };
        g.turns.get(&seq).cloned().map(bare).unwrap_or_default().into_iter().collect()
    }

    /// Each file the agent wrote in this run, as it was before the first of those writes (`None`: it was not there):
    /// what the agent's changes are compared with.
    pub fn originals(&self) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let Ok(g) = self.inner.lock() else { return vec![] };
        // The earliest copy of a file wins, a turn's or work apart's: later ones hold what was already changed.
        let mut out = bare(earliest(g.turns.values().chain(std::iter::once(&g.apart))));
        for (p, before) in out.iter_mut() {
            if let Some(kept) = g.accepted.get(p) {
                *before = kept.clone();
            }
        }
        out.into_iter().collect()
    }

    /// What the agent's changes to `path` are compared with; `None` when the agent wrote no such file in this run.
    pub fn original(&self, path: &Path) -> Option<Option<Vec<u8>>> {
        self.originals().into_iter().find(|(p, _)| p == path).map(|(_, before)| before)
    }

    /// The agent's changes to `path` compared from now on with `bytes` (`None`: as a file that was not there), as
    /// when only a part of them was accepted. False when the agent wrote no such file in this run.
    pub fn set_original(&self, path: &Path, bytes: Option<Vec<u8>>) -> bool {
        let Ok(mut g) = self.inner.lock() else { return false };
        if !g.turns.values().any(|t| t.contains_key(path)) && !g.apart.contains_key(path) {
            return false;
        }
        g.accepted.insert(path.to_path_buf(), bytes);
        true
    }

    /// The agent's changes to `path` kept: it is compared from now on with what it holds now, so it is no longer
    /// a change until the agent writes it again.
    pub fn accept(&self, path: &Path) -> bool {
        self.set_original(path, std::fs::read(path).ok())
    }

    /// Every change the agent made kept (see [`accept`](Self::accept)).
    pub fn accept_all(&self) {
        for (p, _) in self.originals() {
            self.accept(&p);
        }
    }

    /// The agent's changes to `path` undone: the file as it was (or as it was accepted), removed when the agent
    /// made it. `None` when the agent wrote no such file in this run.
    pub fn revert(&self, path: &Path) -> Option<Restored> {
        let before = self.original(path)?;
        Some(put_back(BTreeMap::from([(path.to_path_buf(), before)])))
    }

    /// The files that would change going back to before the turn at `seq`: each with whether it would be
    /// removed (a turn made it).
    pub fn preview(&self, seq: i64) -> Vec<(PathBuf, bool)> {
        let Ok(g) = self.inner.lock() else { return vec![] };
        let mut out: BTreeMap<PathBuf, bool> = BTreeMap::new();
        for (_, files) in g.turns.range(seq..).rev() {
            for (p, (_, before)) in files {
                out.insert(p.clone(), before.is_none());
            }
        }
        out.into_iter().collect()
    }

    /// Puts every file back as it was before the turn at `seq`; the checkpoints of that turn and those after it go.
    pub fn rewind(&self, seq: i64) -> Restored {
        let Ok(mut g) = self.inner.lock() else { return Restored::default() };
        // The earliest turn's "before" is what the file held before all of them.
        let taken = earliest(g.turns.range(seq..).map(|(_, files)| files));
        let later: Vec<i64> = g.turns.range(seq..).map(|(k, _)| *k).collect();
        for k in later {
            g.turns.remove(&k);
        }
        // Work apart that first wrote a file after those turns did: the file goes back to before its edit too, so its
        // copy, of a text the file no longer holds, goes.
        g.apart.retain(|p, (at, _)| taken.get(p).is_none_or(|t| *at < t.0));
        let first_state = bare(taken);
        // What was accepted of a file put back is undone with it.
        for p in first_state.keys() {
            g.accepted.remove(p);
        }
        drop(g);
        put_back(first_state)
    }
}

/// Each file's earliest copy among `all`.
fn earliest<'a>(all: impl Iterator<Item = &'a Taken>) -> Taken {
    let mut first: Taken = BTreeMap::new();
    for files in all {
        for (p, copy) in files {
            if first.get(p).is_none_or(|t| copy.0 < t.0) {
                first.insert(p.clone(), copy.clone());
            }
        }
    }
    first
}

/// The copies without their places.
fn bare(taken: Taken) -> Before {
    taken.into_iter().map(|(p, (_, before))| (p, before)).collect()
}

/// Each file as it was: written back, or removed when it was not there.
fn put_back(first_state: BTreeMap<PathBuf, Option<Vec<u8>>>) -> Restored {
    let mut r = Restored::default();
    for (p, before) in first_state {
        match before {
            Some(bytes) => match std::fs::write(&p, bytes) {
                Ok(()) => r.put_back.push(p),
                Err(e) => r.failed.push((p, e.to_string())),
            },
            None => match std::fs::remove_file(&p) {
                Ok(()) => r.removed.push(p),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => r.failed.push((p, e.to_string())),
            },
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Owner;

    /// The session's turn at `seq`.
    fn at(seq: i64) -> Owner {
        Owner::Session(Some(seq))
    }

    #[test]
    fn files_go_back_as_they_were_before_the_turn() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a.txt");
        let made = d.path().join("made.txt");
        std::fs::write(&a, "one").expect("w");
        let c = Checkpoints::default();
        c.begin(0);
        c.before_write(&a, &at(0));
        std::fs::write(&a, "two").expect("w");
        c.before_write(&a, &at(0));
        std::fs::write(&a, "three").expect("w");
        c.begin(4);
        c.before_write(&a, &at(4));
        std::fs::write(&a, "four").expect("w");
        c.before_write(&made, &at(4));
        std::fs::write(&made, "new").expect("w");
        assert_eq!(c.preview(4), vec![(a.clone(), false), (made.clone(), true)]);
        // What the changes are compared with: a.txt as before the first turn, made.txt as not there.
        assert_eq!(c.originals(), vec![(a.clone(), Some(b"one".to_vec())), (made.clone(), None)]);
        assert_eq!(c.before_turn(4), vec![(a.clone(), Some(b"three".to_vec())), (made.clone(), None)]);
        let r = c.rewind(4);
        assert_eq!(std::fs::read_to_string(&a).expect("r"), "three");
        assert!(!made.exists());
        assert_eq!((r.put_back.len(), r.removed.len()), (1, 1));
        assert!(!c.has(4) && c.has(0));
        c.rewind(0);
        assert_eq!(std::fs::read_to_string(&a).expect("r"), "one");
    }

    #[test]
    fn a_step_and_those_begun_after_it_are_undone() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a.txt");
        std::fs::write(&a, "start").expect("w");
        let c = Checkpoints::default();
        c.begin(0);
        c.begin_step(1);
        c.before_write(&a, &at(0));
        std::fs::write(&a, "step 1").expect("w");
        c.begin_step(2);
        let b = d.path().join("b.txt");
        c.before_write(&b, &at(0));
        std::fs::write(&b, "made in step 2").expect("w");
        c.before_write(&a, &at(0));
        std::fs::write(&a, "step 2").expect("w");
        assert_eq!(c.steps(), vec![1, 2]);
        let (steps, r) = c.undo_step(2).expect("begun");
        assert_eq!(steps, vec![2]);
        assert_eq!(std::fs::read_to_string(&a).expect("r"), "step 1");
        assert!(!b.exists() && r.removed.len() == 1);
        let (steps, _) = c.undo_step(1).expect("begun");
        assert_eq!(steps, vec![1]);
        assert_eq!(std::fs::read_to_string(&a).expect("r"), "start");
        assert!(c.undo_step(1).is_none());
    }

    #[test]
    fn an_accepted_file_is_compared_with_what_it_held_then_and_a_revert_puts_it_back_so() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a.txt");
        let made = d.path().join("made.txt");
        std::fs::write(&a, "one").expect("w");
        let c = Checkpoints::default();
        c.begin(0);
        c.before_write(&a, &at(0));
        std::fs::write(&a, "two").expect("w");
        c.before_write(&made, &at(0));
        std::fs::write(&made, "new").expect("w");
        assert!(c.accept(&a));
        assert_eq!(c.original(&a), Some(Some(b"two".to_vec())));
        assert!(!c.accept(&d.path().join("never.txt")), "a file the agent did not write is not accepted");
        // Written again: a change from the accepted text, which a revert goes back to.
        c.begin(2);
        c.before_write(&a, &at(2));
        std::fs::write(&a, "three").expect("w");
        let r = c.revert(&a).expect("written");
        assert_eq!((std::fs::read_to_string(&a).expect("r"), r.put_back.len()), ("two".into(), 1));
        // A file the agent made goes when reverted.
        assert_eq!(c.revert(&made).map(|r| r.removed.len()), Some(1));
        assert!(!made.exists());
        // Part accepted: compared with the text given.
        assert!(c.set_original(&a, Some(b"half".to_vec())));
        assert_eq!(c.original(&a), Some(Some(b"half".to_vec())));
        // The rewind still puts the file back as it was before the turn, and forgets what was accepted of it.
        c.rewind(0);
        assert_eq!(std::fs::read_to_string(&a).expect("r"), "one");
        assert_eq!(c.original(&a), None);
    }

    #[test]
    fn accept_all_leaves_no_change() {
        let d = tempfile::tempdir().expect("temp");
        let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
        std::fs::write(&a, "one").expect("w");
        let c = Checkpoints::default();
        c.begin(0);
        for p in [&a, &b] {
            c.before_write(p, &at(0));
            std::fs::write(p, "changed").expect("w");
        }
        c.accept_all();
        assert!(c.originals().iter().all(|(p, before)| std::fs::read(p).ok() == *before));
    }

    #[test]
    fn what_a_background_task_wrote_is_no_turns_to_rewind_but_is_among_the_changes() {
        let d = tempfile::tempdir().expect("temp");
        let (mine, its) = (d.path().join("mine.txt"), d.path().join("its.txt"));
        std::fs::write(&mine, "one").expect("w");
        let c = Checkpoints::default();
        c.begin(3);
        let task = Owner::Apart("task 1".into());
        c.before_write(&its, &task);
        std::fs::write(&its, "the task's").expect("w");
        // The turn's sub-agent writes for the turn.
        c.before_write(&mine, &Owner::Turn(3));
        std::fs::write(&mine, "two").expect("w");
        assert_eq!(c.preview(0), vec![(mine.clone(), false)]);
        assert_eq!(c.originals(), vec![(its.clone(), None), (mine.clone(), Some(b"one".to_vec()))]);
        c.rewind(0);
        assert_eq!(std::fs::read_to_string(&mine).expect("r"), "one");
        assert_eq!(std::fs::read_to_string(&its).expect("r"), "the task's", "a rewind leaves the task's edit");
        // Still a change of the agent's, to accept or revert.
        assert!(c.accept(&its));
        std::fs::write(&its, "again").expect("w");
        assert_eq!(c.revert(&its).map(|r| r.put_back.len()), Some(1));
        assert_eq!(std::fs::read_to_string(&its).expect("r"), "the task's");

        // One file both write, the task first: what it held first is the task's copy, and a rewind of the turn
        // keeps the task's edit, still a change.
        let f = d.path().join("both.txt");
        std::fs::write(&f, "A").expect("w");
        let c = Checkpoints::default();
        c.begin(5);
        c.before_write(&f, &task);
        std::fs::write(&f, "B").expect("w");
        c.before_write(&f, &at(5));
        std::fs::write(&f, "C").expect("w");
        assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
        c.rewind(5);
        assert_eq!(std::fs::read_to_string(&f).expect("r"), "B");
        assert_eq!(c.original(&f), Some(Some(b"A".to_vec())), "the task's change is the agent's still");
        c.revert(&f);
        assert_eq!(std::fs::read_to_string(&f).expect("r"), "A");

        // The turn first: the rewind puts the file back as it was before the turn, the task's later edit with it,
        // and no copy of the task's is left to show a change nobody has.
        std::fs::write(&f, "A").expect("w");
        let c = Checkpoints::default();
        c.begin(5);
        c.before_write(&f, &at(5));
        std::fs::write(&f, "B").expect("w");
        c.before_write(&f, &task);
        std::fs::write(&f, "C").expect("w");
        assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
        c.rewind(5);
        assert_eq!(std::fs::read_to_string(&f).expect("r"), "A");
        assert_eq!(c.original(&f), None, "no change is left");
        // The task writes it again: a change from what it holds now.
        c.before_write(&f, &task);
        std::fs::write(&f, "D").expect("w");
        assert_eq!(c.original(&f), Some(Some(b"A".to_vec())));
    }
}
