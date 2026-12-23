//! A checkpoint per turn: what each file the turn's tools wrote held before the turn first wrote it (or that it
//! was not there). `/rewind` puts the files back from them. The last 50 turns are kept, in memory, and with the
//! session on the disk where a store is given ([`Checkpoints::keep_in`]), so that they are there after a restart; not on
//! the disk: what may hold a secret, and what is too big ([`Why`]). What shell commands change is not covered: only
//! the files the agent's own tools write are.
//!
//! What work no turn owns wrote (a background task, a loop's run) is kept apart: a rewind of a turn leaves it,
//! but it is among the agent's changes. Each copy is kept in the order it was taken, so that what a file held first
//! is the earliest copy of it, whoever took that; a rewind that puts back a file a turn wrote before work apart did
//! takes that work's later edit of it back too (a file goes back whole), and forgets its copy.
//!
//! What the agent left in each file is known too (its length and hash), so that a rewind can tell a file changed since
//! by the person (or a command) and leave it, unless it is told to put that back as well ([`Changed`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

mod keep;
mod passing;
mod restore;

pub use keep::{
    Change, Given, Keep, Loaded, MOST_KEPT, Slot, Stamp, Stored, StoredCopy, Theirs, Why, may_hold_secrets,
};
pub use passing::{RestorePassing, Since};

/// How many turns keep their checkpoint.
const KEPT: usize = 50;

/// The copies. Two locks: `order` is held through a whole change, its writing to the store with it, so that the
/// store is told of the changes in the order they were made; `inner` only while the maps are read or changed, never
/// while the store is waited for (a face may hold the store while it asks for a preview).
#[derive(Debug, Default)]
pub struct Checkpoints {
    order: Mutex<()>,
    inner: Mutex<Inner>,
    keep: OnceLock<Keeper>,
    /// The folders the files are in, to tell a link put on a file's way since (see [`stay_in`](Self::stay_in)).
    within: OnceLock<ca_workspace::Workspace>,
}

struct Keeper(Arc<dyn Keep>);

impl std::fmt::Debug for Keeper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keeper")
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// By the question's place: each file as it was before that turn wrote it.
    turns: BTreeMap<i64, Taken>,
    /// The plan's steps in the order they began in this run: each file as it was before that step wrote it.
    steps: Vec<(u32, Taken)>,
    /// Each file as it was before work no turn owns first wrote it.
    apart: Taken,
    /// The place of the next copy a turn or work apart takes: the earliest is what a file held first.
    next: u64,
    /// What a file the person accepted the agent's changes to is compared with from then on: as it was when
    /// accepted (or the text accepted of it). The turns and the steps keep their own copies, for `/rewind` and
    /// `/plan undo`.
    accepted: BTreeMap<PathBuf, Was>,
    /// What each file held once the agent had written it (`None`: it was not there).
    left: BTreeMap<PathBuf, Option<Stamp>>,
    /// The checks that passed in this run, and what was written since each.
    marks: Vec<passing::Mark>,
}

/// What a file held.
#[derive(Debug, Clone)]
enum Was {
    NotThere,
    Here(Arc<Vec<u8>>),
    /// In the session's store, by this name; read only when it is wanted.
    Disk(String, Stamp),
    Not(Why),
}

/// A file as it was before something wrote it.
#[derive(Debug, Clone)]
struct Copy {
    /// Its place among all those taken.
    at: u64,
    theirs: Theirs,
    was: Was,
}

type Taken = BTreeMap<PathBuf, Copy>;

/// What a rewind does with a file changed since the agent wrote it, by the person or a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    /// It is left as it is.
    Keep,
    /// It goes back too: the change is lost.
    PutBack,
}

/// What a rewind of the code did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub put_back: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    /// Left as they are: they were changed since the agent wrote them.
    pub kept: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

/// What a rewind would do with a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Would {
    pub path: PathBuf,
    /// Taken away: a turn made it.
    pub removed: bool,
    /// Changed since the agent wrote it (not said of one that cannot be put back).
    pub changed: bool,
    /// It cannot be put back, and why.
    pub lost: Option<Why>,
}

/// A file a rewind reaches: what it goes back to, and what is known of others' changes to it.
struct Reached {
    path: PathBuf,
    was: Was,
    /// The agent wrote over a change that is not its own.
    over: bool,
    /// What the agent left, when that is known.
    left: Option<Option<Stamp>>,
}

impl Checkpoints {
    /// The copies are kept in this store from now on, and those it has are the session's again. Only what each file is
    /// called is read; its content when it is put back.
    pub fn keep_in(&self, keep: Arc<dyn Keep>) {
        let Ok(_order) = self.order.lock() else { return };
        // What the store has is not known: nothing is written to it either, since this run's copies, counted from the
        // start again, would be taken for the earliest. They are in memory only.
        let Some(loaded) = keep.load() else { return };
        if self.keep.set(Keeper(keep)).is_err() {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return };
        for t in loaded.turns {
            g.turns.entry(t).or_default();
        }
        for c in loaded.copies {
            g.next = g.next.max(c.place + 1);
            let was = match c.before {
                Stored::NotThere => Was::NotThere,
                Stored::Kept(name, stamp) => Was::Disk(name, stamp),
                Stored::Not(why) => Was::Not(why),
            };
            let copy = Copy { at: c.place, theirs: c.theirs, was };
            match c.slot {
                Slot::Turn(t) => {
                    g.turns.entry(t).or_default().entry(c.path).or_insert(copy);
                }
                Slot::Apart => {
                    g.apart.entry(c.path).or_insert(copy);
                }
                Slot::Accepted => {
                    g.accepted.entry(c.path).or_insert(copy.was);
                }
            }
        }
        for (p, stamp) in loaded.left {
            g.left.entry(p).or_insert(stamp);
        }
    }

    /// The files are this workspace's. A file goes back only to where it was: when a folder on its way is a link now (a
    /// command may have put it there), what is written would land somewhere else, outside the workspace too.
    pub fn stay_in(&self, workspace: &ca_workspace::Workspace) {
        let _ = self.within.set(workspace.clone());
    }

    /// Whether a folder on the way to the file, below the workspace's, is a link.
    fn through_a_link(&self, path: &Path) -> bool {
        let Some(ws) = self.within.get() else { return false };
        let mut tops = ws.allowed();
        tops.push(ws.root().to_path_buf());
        // Those folders' own links are resolved already.
        let top = tops.into_iter().filter(|t| path.starts_with(t)).min_by_key(|t| t.components().count());
        top.is_some_and(|top| {
            path.ancestors()
                .skip(1)
                .take_while(|p| *p != top)
                .any(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()))
        })
    }

    /// The path a file is known by: where it is, its links followed, so that a link found there later is a change since.
    fn place(&self, path: &Path) -> PathBuf {
        let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        if link {
            return std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        }
        if self.through_a_link(path)
            && let (Some(dir), Some(name)) = (path.parent(), path.file_name())
            && let Ok(dir) = std::fs::canonicalize(dir)
        {
            return dir.join(name);
        }
        path.to_path_buf()
    }

    fn save(&self, changes: &[Change<'_>]) {
        if let Some(k) = self.keep.get().filter(|_| !changes.is_empty()) {
            k.0.save(changes);
        }
    }

    /// A turn begins: its question is at `seq` in the session.
    pub fn begin(&self, seq: i64) {
        let Ok(_order) = self.order.lock() else { return };
        let mut changes = vec![Change::Turn(seq)];
        if let Ok(mut g) = self.inner.lock() {
            g.turns.entry(seq).or_default();
            while g.turns.len() > KEPT {
                let first = *g.turns.keys().next().unwrap_or(&seq);
                g.turns.remove(&first);
                changes.push(Change::NoTurn(first));
            }
        }
        self.save(&changes);
    }

    /// Before a tool writes `path` for `owner`: what it holds now is kept, once per turn and once per plan step, or
    /// once for work no turn owns. [`wrote`](Self::wrote) follows it once the tool has written.
    pub fn before_write(&self, path: &Path, owner: &crate::Owner) {
        let Ok(_order) = self.order.lock() else { return };
        let path = &*self.place(path);
        let before = match read_file(path) {
            Ok(b) => Was::Here(Arc::new(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Was::NotThere,
            // There and not read: never taken for a file that was not there, which a rewind takes away.
            Err(_) => Was::Not(Why::Gone),
        };
        let slot = owner.turn().map_or(Slot::Apart, Slot::Turn);
        let Ok(mut g) = self.inner.lock() else { return };
        let foreign = g.left.get(path).is_some_and(|l| stamp_of(&before).is_some_and(|now| now != *l));
        let at = g.next;
        g.next += 1;
        if slot != Slot::Apart
            && let Some((_, step)) = g.steps.last_mut()
        {
            take(step, path, at, foreign, &before);
        }
        if slot != Slot::Apart {
            passing::wrote(&mut g.marks, path, at, foreign, &before);
        }
        let files = match slot {
            Slot::Turn(t) => g.turns.entry(t).or_default(),
            _ => &mut g.apart,
        };
        let (new, theirs) = take(files, path, at, foreign, &before);
        drop(g);
        if new {
            self.save(&[Change::Copy { slot, path, place: at, theirs, before: given(path, &before) }]);
        } else if foreign {
            self.save(&[Change::Theirs { slot, path, theirs }]);
        }
    }

    /// The agent has written `path` (or a hook of the person's did, right after it): what it holds now is what the
    /// agent left, and a file that holds something else later was changed by someone else.
    pub fn wrote(&self, path: &Path) {
        let Ok(_order) = self.order.lock() else { return };
        let path = &*self.place(path);
        let now = match read_file(path) {
            Ok(b) => Was::Here(Arc::new(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Was::NotThere,
            Err(_) => return,
        };
        let stamp = stamp_of(&now).unwrap_or_default();
        {
            let Ok(mut g) = self.inner.lock() else { return };
            if !g.wrote(path) {
                return;
            }
            g.left.insert(path.to_path_buf(), stamp);
        }
        self.save(&[left(path, &now)]);
    }

    /// Whether the file holds what the agent left in it: what a hook then makes of it is the agent's work still, which
    /// [`wrote`](Self::wrote) says; one that someone changed meanwhile is not.
    pub fn as_left(&self, path: &Path) -> bool {
        let path = self.place(path);
        let left = self.inner.lock().ok().and_then(|g| g.left.get(&path).copied());
        left.is_some_and(|l| holds(&path, l) == Some(true))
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
    /// steps undone and what was done; `None` when that step has not begun in this run. A step with a file that was
    /// kept, or not put back, can be undone once more.
    pub fn undo_step(&self, number: u32, changed: Changed) -> Option<(Vec<u32>, Restored)> {
        let _order = self.order.lock().ok()?;
        let (undone, reached) = {
            let g = self.inner.lock().ok()?;
            let at = g.steps.iter().position(|(n, _)| *n == number)?;
            let undone: Vec<u32> = g.steps[at..].iter().map(|(n, _)| *n).collect();
            (undone, reached(g.steps[at..].iter().map(|(_, files)| files), None, &g.left))
        };
        let (r, now) = self.go_back(&reached, changed);
        let stays = r.stays();
        if let Ok(mut g) = self.inner.lock() {
            for (n, files) in &mut g.steps {
                if undone.contains(n) {
                    files.retain(|p, _| stays.contains(p));
                }
            }
            g.steps.retain(|(n, files)| !undone.contains(n) || !files.is_empty());
            // The files are no longer what the marks know of.
            g.marks.clear();
        }
        self.settled(&reached, &stays, &now, vec![]);
        Some((undone, r))
    }

    /// Whether the turn at `seq` has a checkpoint.
    pub fn has(&self, seq: i64) -> bool {
        self.inner.lock().map(|g| g.turns.contains_key(&seq)).unwrap_or(false)
    }

    /// Each file the turn at `seq` wrote, its sub-agents' writes among them, as it was before the first of those writes.
    pub fn before_turn(&self, seq: i64) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let files = self.inner.lock().ok().and_then(|g| g.turns.get(&seq).cloned()).unwrap_or_default();
        files.into_iter().filter_map(|(p, c)| Some((p, self.bytes(&c.was).ok()?))).collect()
    }

    /// The files the agent wrote in this session, those of [`originals`](Self::originals), nothing read.
    pub fn written(&self) -> Vec<PathBuf> {
        let Ok(g) = self.inner.lock() else { return vec![] };
        g.turns
            .values()
            .chain(std::iter::once(&g.apart))
            .flat_map(BTreeMap::keys)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// Each file the agent wrote in this session, as it was before the first of those writes (`None`: it was not
    /// there): what the agent's changes are compared with. One whose copy is not there is left out.
    pub fn originals(&self) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let all: Vec<(PathBuf, Was)> = {
            let Ok(g) = self.inner.lock() else { return vec![] };
            // The earliest copy of a file wins, a turn's or work apart's: later ones hold what was already changed.
            let first = earliest(g.turns.values().chain(std::iter::once(&g.apart)));
            first
                .into_iter()
                .map(|(p, c)| {
                    let was = g.accepted.get(&p).cloned().unwrap_or(c.was);
                    (p, was)
                })
                .collect()
        };
        all.into_iter().filter_map(|(p, was)| Some((p, self.bytes(&was).ok()?))).collect()
    }

    /// What the agent's changes to `path` are compared with, its content not read; `None` when the agent wrote no such
    /// file in this session.
    fn first(&self, path: &Path) -> Option<Was> {
        let g = self.inner.lock().ok()?;
        let of = g.turns.values().chain(std::iter::once(&g.apart)).filter_map(|t| t.get(path));
        let first = of.min_by_key(|c| c.at)?;
        Some(g.accepted.get(path).unwrap_or(&first.was).clone())
    }

    /// What the agent's changes to `path` are compared with; `None` when the agent wrote no such file in this session,
    /// or its copy is not there.
    pub fn original(&self, path: &Path) -> Option<Option<Vec<u8>>> {
        self.bytes(&self.first(path)?).ok()
    }

    /// The agent's changes to `path` compared from now on with `bytes` (`None`: as a file that was not there), as
    /// when only a part of them was accepted. False when the agent wrote no such file in this session.
    pub fn set_original(&self, path: &Path, bytes: Option<Vec<u8>>) -> bool {
        let Ok(_order) = self.order.lock() else { return false };
        let was = bytes.map_or(Was::NotThere, |b| Was::Here(Arc::new(b)));
        {
            let Ok(mut g) = self.inner.lock() else { return false };
            if !g.wrote(path) {
                return false;
            }
            g.accepted.insert(path.to_path_buf(), was.clone());
        }
        self.save(&[Change::Copy {
            slot: Slot::Accepted,
            path,
            place: 0,
            theirs: Theirs::default(),
            before: given(path, &was),
        }]);
        true
    }

    /// The agent's changes to `path` kept: it is compared from now on with what it holds now, so it is no longer
    /// a change until the agent writes it again.
    pub fn accept(&self, path: &Path) -> bool {
        self.set_original(path, std::fs::read(path).ok())
    }

    /// Every change the agent made kept (see [`accept`](Self::accept)).
    pub fn accept_all(&self) {
        for p in self.written() {
            self.accept(&p);
        }
    }

    /// The agent's changes to `path` undone: the file as it was (or as it was accepted), removed when the agent
    /// made it. `None` when the agent wrote no such file in this session.
    pub fn revert(&self, path: &Path) -> Option<Restored> {
        let was = self.first(path)?;
        let _order = self.order.lock().ok()?;
        let reached = Reached { path: path.to_path_buf(), was, over: false, left: None };
        // The person looks at the change they take back, whoever made it.
        let (r, now) = self.go_back(std::slice::from_ref(&reached), Changed::PutBack);
        for (p, now) in &now {
            if let Ok(mut g) = self.inner.lock() {
                g.marks.clear();
                g.left.insert(p.to_path_buf(), stamp_of(now).unwrap_or_default());
            }
            self.save(&[left(p, now)]);
        }
        Some(r)
    }

    /// The files that would change going back to before the turn at `seq`: each with whether it would be
    /// removed (a turn made it). See [`would`](Self::would), which looks at each file too.
    pub fn preview(&self, seq: i64) -> Vec<(PathBuf, bool)> {
        let Ok(g) = self.inner.lock() else { return vec![] };
        let first = earliest(g.turns.range(seq..).map(|(_, files)| files));
        first.into_iter().map(|(p, c)| (p, matches!(c.was, Was::NotThere))).collect()
    }

    /// What going back to before the turn at `seq` would do with each file, as the files are now: one that is already
    /// as it was is left out.
    pub fn would(&self, seq: i64) -> Vec<Would> {
        let reached = {
            let Ok(g) = self.inner.lock() else { return vec![] };
            g.reached_by(seq)
        };
        reached
            .into_iter()
            .filter(|r| !already(r))
            .map(|r| {
                let lost = self.lost(&r.was);
                Would {
                    removed: matches!(r.was, Was::NotThere),
                    changed: lost.is_none() && (r.changed() || self.through_a_link(&r.path)),
                    lost,
                    path: r.path,
                }
            })
            .collect()
    }

    /// Why a copy cannot be put back, as far as is known without reading it.
    fn lost(&self, was: &Was) -> Option<Why> {
        match was {
            Was::Not(why) => Some(*why),
            Was::Disk(name, s) if !self.keep.get().is_some_and(|k| k.0.there(name, s.len)) => Some(Why::Gone),
            _ => None,
        }
    }

    /// Puts every file back as it was before the turn at `seq`, whoever changed it since; the checkpoints of that turn
    /// and those after it go.
    pub fn rewind(&self, seq: i64) -> Restored {
        self.rewind_with(seq, Changed::PutBack)
    }

    /// [`rewind`](Self::rewind), with a choice about the files changed since the agent wrote them. The copies of a file
    /// that was kept, or that could not be put back, stay, so that it can be asked again; they go only once the
    /// files are back, so a crash in the middle is a rewind to ask once more.
    pub fn rewind_with(&self, seq: i64, changed: Changed) -> Restored {
        let Ok(_order) = self.order.lock() else { return Restored::default() };
        let reached = {
            let Ok(g) = self.inner.lock() else { return Restored::default() };
            g.reached_by(seq)
        };
        let (r, now) = self.go_back(&reached, changed);
        let stays = r.stays();
        let mut dropped: Vec<(Slot, PathBuf)> = Vec::new();
        let mut ended: Vec<i64> = Vec::new();
        if let Ok(mut g) = self.inner.lock() {
            g.marks.clear();
            let first = earliest(g.turns.range(seq..).map(|(_, files)| files));
            for (t, files) in g.turns.range_mut(seq..) {
                files.retain(|p, _| {
                    let stay = stays.contains(p);
                    if !stay {
                        dropped.push((Slot::Turn(*t), p.clone()));
                    }
                    stay
                });
            }
            if stays.is_empty() {
                ended = g.turns.range(seq..).map(|(t, _)| *t).collect();
                for t in &ended {
                    g.turns.remove(t);
                }
            }
            // Work apart that first wrote a file after those turns did: the file goes back to before its edit too, so
            // its copy, of a text the file no longer holds, goes.
            g.apart.retain(|p, c| {
                let stay = stays.contains(p) || first.get(p).is_none_or(|t| c.at < t.at);
                if !stay {
                    dropped.push((Slot::Apart, p.clone()));
                }
                stay
            });
        }
        let mut changes: Vec<Change<'_>> =
            dropped.iter().map(|(slot, path)| Change::NoCopy { slot: *slot, path }).collect();
        changes.extend(ended.into_iter().map(Change::NoTurn));
        self.settled(&reached, &stays, &now, changes);
        r
    }

    /// The conversation was cut: these are the turns it still has. What the others wrote is there all the same, so
    /// their copies are the turn's before them (going back to before that one undoes them too), or work's apart when
    /// there is none. The store does the same with its own as it cuts the conversation.
    pub fn keep_turns(&self, still: impl Fn(i64) -> bool) {
        let Ok(mut g) = self.inner.lock() else { return };
        let gone: Vec<i64> = g.turns.keys().copied().filter(|t| !still(*t)).collect();
        for t in gone {
            let Some(files) = g.turns.remove(&t) else { continue };
            let before = g.turns.range(..t).next_back().map(|(k, _)| *k);
            let into = match before {
                Some(k) => g.turns.entry(k).or_default(),
                None => &mut g.apart,
            };
            for (p, c) in files {
                match into.remove(&p) {
                    Some(other) => into.insert(p, joined(other, c)),
                    None => into.insert(p, c),
                };
            }
        }
    }

    /// Each file reached put back, unless it is as it was, or was changed and is to be kept: what was done, and what
    /// each file put back holds now.
    fn go_back<'a>(&self, reached: &'a [Reached], changed: Changed) -> (Restored, Vec<(&'a Path, Was)>) {
        let mut r = Restored::default();
        let mut now = Vec::new();
        for f in reached {
            if self.lost(&f.was).is_none() && self.through_a_link(&f.path) {
                if changed == Changed::Keep {
                    r.kept.push(f.path.clone());
                } else {
                    let why = "a folder on its way is a link now, so it would be written somewhere else";
                    r.failed.push((f.path.clone(), why.to_string()));
                }
                continue;
            }
            if already(f) {
                now.push((f.path.as_path(), f.was.clone()));
                continue;
            }
            // One that cannot go back is said to be so, whoever changed it.
            if changed == Changed::Keep && self.lost(&f.was).is_none() && f.changed() {
                r.kept.push(f.path.clone());
                continue;
            }
            let bytes = match self.bytes(&f.was) {
                Ok(b) => b,
                Err(why) => {
                    r.failed.push((f.path.clone(), why.words().to_string()));
                    continue;
                }
            };
            match bytes {
                Some(bytes) => match restore::write_whole(&f.path, &bytes) {
                    Ok(()) => {
                        r.put_back.push(f.path.clone());
                        now.push((f.path.as_path(), Was::Here(Arc::new(bytes))));
                    }
                    Err(e) => r.failed.push((f.path.clone(), e.to_string())),
                },
                None => match std::fs::remove_file(&f.path) {
                    Ok(()) => {
                        r.removed.push(f.path.clone());
                        now.push((f.path.as_path(), Was::NotThere));
                    }
                    Err(e) => r.failed.push((f.path.clone(), e.to_string())),
                },
            }
        }
        (r, now)
    }

    /// After files were put back: what was accepted of them is undone with them, and what they hold is known; said to
    /// the store with `changes`.
    fn settled(&self, reached: &[Reached], stays: &BTreeSet<PathBuf>, now: &[(&Path, Was)], changes: Vec<Change<'_>>) {
        let mut changes = changes;
        if let Ok(mut g) = self.inner.lock() {
            for f in reached.iter().filter(|f| !stays.contains(&f.path)) {
                if g.accepted.remove(&f.path).is_some() {
                    changes.push(Change::NoCopy { slot: Slot::Accepted, path: &f.path });
                }
            }
            for (p, was) in now {
                g.left.insert(p.to_path_buf(), stamp_of(was).unwrap_or_default());
                changes.push(left(p, was));
            }
        }
        self.save(&changes);
    }

    /// What a file held, read (`None`: it was not there), or why it is not known.
    fn bytes(&self, was: &Was) -> Result<Option<Vec<u8>>, Why> {
        match was {
            Was::NotThere => Ok(None),
            Was::Here(b) => Ok(Some(b.as_ref().clone())),
            Was::Not(why) => Err(*why),
            // Only what was put there is put back: a copy that is cut or changed is none.
            Was::Disk(name, stamp) => {
                let read = self.keep.get().and_then(|k| k.0.read(name)).filter(|b| Stamp::of(b) == *stamp);
                read.map(Some).ok_or(Why::Gone)
            }
        }
    }
}

impl Inner {
    /// Whether the agent wrote the file in this session.
    fn wrote(&self, path: &Path) -> bool {
        self.turns.values().any(|t| t.contains_key(path)) || self.apart.contains_key(path)
    }

    fn reached_by(&self, seq: i64) -> Vec<Reached> {
        reached(self.turns.range(seq..).map(|(_, files)| files), Some(&self.apart), &self.left)
    }
}

impl Reached {
    /// Whether the file was changed since the agent wrote it; what cannot be told is taken for a change.
    fn changed(&self) -> bool {
        self.over || !self.left.as_ref().is_some_and(|l| holds(&self.path, *l).unwrap_or(true))
    }
}

impl Restored {
    /// The files that are not back: kept, or failed.
    fn stays(&self) -> BTreeSet<PathBuf> {
        self.kept.iter().chain(self.failed.iter().map(|(p, _)| p)).cloned().collect()
    }
}

/// The files these copies are of, each to go back to its earliest. `apart`: work apart's copies, for the changes of
/// others that work wrote over since.
fn reached<'a>(
    all: impl Iterator<Item = &'a Taken> + Clone,
    apart: Option<&'a Taken>,
    left: &BTreeMap<PathBuf, Option<Stamp>>,
) -> Vec<Reached> {
    earliest(all.clone())
        .into_iter()
        .map(|(path, first)| {
            // A later copy that found the file changed holds a change that going back past it loses.
            let mut copies = all.clone().chain(apart).filter_map(|t| t.get(&path));
            let over = copies.any(|c| c.at >= first.at && (c.theirs.over || (c.theirs.came && c.at > first.at)))
                || apart.and_then(|a| a.get(&path)).is_some_and(|c| c.theirs.over);
            let left = left.get(&path).copied();
            Reached { was: first.was, over, left, path }
        })
        .collect()
}

/// The copy of a file taken among `files`, unless one is there: whether it was, and what it knows of others' changes.
fn take(files: &mut Taken, path: &Path, at: u64, foreign: bool, before: &Was) -> (bool, Theirs) {
    if let Some(c) = files.get_mut(path) {
        c.theirs.over |= foreign;
        return (false, c.theirs);
    }
    let theirs = Theirs { came: foreign, over: false };
    files.insert(path.to_path_buf(), Copy { at, theirs, was: before.clone() });
    (true, theirs)
}

/// Two copies of one file as one: the earlier, which knows what the later one does.
fn joined(a: Copy, b: Copy) -> Copy {
    let (mut first, later) = if a.at <= b.at { (a, b) } else { (b, a) };
    first.theirs.over |= later.theirs.came || later.theirs.over;
    first
}

/// Each file's earliest copy among `all`.
fn earliest<'a>(all: impl Iterator<Item = &'a Taken>) -> Taken {
    let mut first: BTreeMap<&PathBuf, &Copy> = BTreeMap::new();
    for files in all {
        for (p, copy) in files {
            if first.get(p).is_none_or(|t| copy.at < t.at) {
                first.insert(p, copy);
            }
        }
    }
    first.into_iter().map(|(p, c)| (p.clone(), c.clone())).collect()
}

/// The stamp of what a file held (`Some(None)`: it was not there); `None` when that is not known.
fn stamp_of(was: &Was) -> Option<Option<Stamp>> {
    match was {
        Was::NotThere => Some(None),
        Was::Here(b) => Some(Some(Stamp::of(b))),
        Was::Disk(_, s) => Some(Some(*s)),
        Was::Not(_) => None,
    }
}

/// A file's bytes. Only a file is read: a pipe put in its place would be waited for without end.
fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("it is not a file"));
    }
    std::fs::read(path)
}

/// Whether the file holds what the stamp says now; `None` when it cannot be read. A link in its place is not the file,
/// whatever it leads to.
fn holds(path: &Path, stamp: Option<Stamp>) -> Option<bool> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(stamp.is_none()),
        Err(_) => return None,
    };
    let Some(stamp) = stamp else { return Some(false) };
    // A file of another length is another text, however long it has become: it is not read.
    if !meta.is_file() || meta.len() != stamp.len {
        return Some(false);
    }
    Some(Stamp::of(&std::fs::read(path).ok()?) == stamp)
}

/// Whether the file is as it was already.
fn already(r: &Reached) -> bool {
    stamp_of(&r.was).is_some_and(|s| holds(&r.path, s) == Some(true))
}

/// A copy as the store is given it: never one that may hold a secret, nor one too big.
fn given<'a>(path: &Path, was: &'a Was) -> Given<'a> {
    match was {
        Was::NotThere => Given::NotThere,
        Was::Here(b) if b.len() > MOST_KEPT => Given::Not(Why::Big),
        Was::Here(b) if may_hold_secrets(path, b) => Given::Not(Why::Secret),
        Was::Here(b) => Given::Bytes(b, Stamp::of(b)),
        Was::Disk(..) => Given::Not(Why::Gone),
        Was::Not(why) => Given::Not(*why),
    }
}

/// What the agent left, for the store: the hash of a file that may hold a secret is not written down either.
fn left<'a>(path: &'a Path, now: &Was) -> Change<'a> {
    match (now, stamp_of(now)) {
        (Was::Here(b), _) if may_hold_secrets(path, b) => Change::NoLeft { path },
        (_, Some(stamp)) => Change::Left { path, stamp },
        (_, None) => Change::NoLeft { path },
    }
}

#[cfg(test)]
mod tests;
