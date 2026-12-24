//! A git worktree of its own for a sub-agent that changes files, so that several may work at the same time.
//!
//! It starts from the folder as it is: every file git knows or does not ignore is copied as its bytes are, what is not
//! committed and not tracked among them, and git's state there is the person's last commit. The person's index, stash,
//! branches and hooks are not touched. When the sub-agent ends, what it changed is put back into the folder
//! ([`Tree::put_back`]), whole or not at all: a file someone else changed meanwhile stops it, unless that was another
//! sub-agent and the two changes do not meet. Then nothing is written, and the worktree stays for the person.
//!
//! A worktree is in a folder of its own beside what is known of it: what each file held at the start, and a lock held
//! while its process lives, by which one that a crash left behind is told ([`left`]).
//!
//! Everything here waits for the disk and for git: [`helper`] calls it for the `task` tool on threads that may.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ca_tools::checkpoints::Checkpoints;
use serde::{Deserialize, Serialize};

pub mod apart;
mod files;
mod git;
pub(crate) mod helper;
pub mod left;
mod put_back;
#[cfg(test)]
mod tests;

use files::{Entry, Files, Found, look};
pub use git::shown;
pub use helper::left_behind;
pub use put_back::{Back, Put};

/// How the folder of a worktree is named, in the folder that holds them all.
const PREFIX: &str = "wt-";
const INFO: &str = ".info.json";
const ALIVE: &str = ".alive";
const OBJECTS: &str = ".objects";
/// It is being removed: what is left of it is nobody's.
const GONE: &str = ".gone";

/// The free bytes of the disk a folder is on; none where that is not known.
pub type Room = Arc<dyn Fn(&Path) -> Option<u64> + Send + Sync>;

/// What tells the person something, a line at a time.
pub type Say = Arc<dyn Fn(String) + Send + Sync>;

/// What a repository may hold at most to be given worktrees, and the room there must be.
#[derive(Clone)]
pub struct Limits {
    pub files: usize,
    pub bytes: u64,
    pub room: Room,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { files: 100_000, bytes: 4 << 30, room: Arc::new(ca_pty::free_room) }
    }
}

/// What is left free on the disk beside the copy: what the sub-agent builds goes there too.
const SPARE: u64 = 512 << 20;

/// What is kept on the disk of a worktree.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Info {
    /// The repository's top folder.
    root: PathBuf,
    tree: PathBuf,
    /// Its folder in the repository's `.git/worktrees`.
    git_dir: PathBuf,
    /// The work it was made for, in the model's words.
    what: String,
    /// It was made whole: a sub-agent may have worked in it.
    made: bool,
    /// What each file held at the start; none where a name could not be written.
    base: Option<Files>,
    /// Why it was kept, once it was.
    kept: Option<String>,
}

impl Info {
    fn read(own: &Path) -> Option<Info> {
        serde_json::from_slice(&std::fs::read(own.join(INFO)).ok()?).ok()
    }

    /// Written beside and renamed, so that a crash leaves the one before.
    fn write(&self, own: &Path) -> Result<(), String> {
        let mut info = self.clone();
        let text = serde_json::to_vec(&info).or_else(|_| {
            info.base = None;
            serde_json::to_vec(&info)
        });
        let new = own.join(".info.new");
        std::fs::write(&new, text.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&new, own.join(INFO)).map_err(|e| e.to_string())
    }
}

/// A sub-agent's worktree while it works. Dropped before it ended (the turn was stopped), it is removed when nothing
/// was changed in it, and kept otherwise.
pub struct Tree {
    own: PathBuf,
    info: Info,
    /// The commit it began at.
    head: String,
    base: Files,
    /// The files its tools wrote there: one git ignores is put back too, since its author named it.
    pub wrote: Arc<Checkpoints>,
    alive: Option<std::fs::File>,
    /// Told where it is, when it is kept with nobody left to report it.
    say: Say,
    /// One of several tries: dropped before it ended, it is removed with what was changed in it.
    pub(crate) passing: bool,
    /// What was changed in it as it was looked at and judged: only that is put back.
    judged: Option<Changes>,
    ended: bool,
}

/// What a worktree began with, so that another may begin with the same though the folder changed since.
#[derive(Clone)]
pub struct Start {
    head: String,
    base: Files,
    git_dir: PathBuf,
    objects: PathBuf,
}

/// What a worktree held at a moment.
#[derive(Clone, PartialEq, Eq)]
pub struct Mark(Files);

/// A file as a worktree began with it and as it is in it: its bytes, or where a link leads; none where it is not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

/// Why a folder gets no worktree, as it is said after "No worktree: ".
type No = String;

/// The repository a folder is the top of, when worktrees can be made of it.
struct Repository {
    head: String,
    objects: PathBuf,
}

fn repository(root: &Path) -> Result<Repository, No> {
    let none = "this folder is not in a git repository";
    if !root.join(".git").exists() {
        return Err(none.into());
    }
    let ask = |args: &[&str]| git::git(root, &[], args, None);
    let top = ask(&["rev-parse", "--show-toplevel"])?;
    let top = git::path_of(top.strip_suffix(b"\n").unwrap_or(&top));
    let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok());
    if same(&top, root).is_none_or(|(a, b)| a != b) {
        return Err(none.into());
    }
    let Ok(head) = ask(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]) else {
        return Err("the repository has no commit yet".into());
    };
    let sparse = git::run(root, &[], &["config", "--type=bool", "--get", "core.sparseCheckout"], None)?;
    if git::line(sparse.out) == "true" {
        return Err("only a part of the repository is checked out here (a sparse checkout)".into());
    }
    let objects = ask(&["rev-parse", "--git-path", "objects"])?;
    let objects = root.join(git::path_of(objects.strip_suffix(b"\n").unwrap_or(&objects)));
    let objects = std::fs::canonicalize(&objects).map_err(|e| format!("git's objects could not be found: {e}"))?;
    Ok(Repository { head: git::line(head), objects: crate::code_mode::plain(objects) })
}

/// The files of the folder that go into a worktree: those git tracks and those it does not ignore. A repository inside
/// it (a clone, another worktree) is not the folder's.
fn listed(root: &Path) -> Result<BTreeSet<PathBuf>, No> {
    let mut all = BTreeSet::new();
    let tracked = git::git(root, &[], &["ls-files", "-s", "-z"], None)?;
    for entry in tracked.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else { continue };
        let path = git::path_of(&entry[tab + 1..]);
        if entry.starts_with(b"160000 ") {
            if root.join(&path).join(".git").exists() {
                return Err(format!("the repository has submodules checked out ({})", git::shown(&path)));
            }
            continue;
        }
        all.insert(path);
    }
    let new = git::git(root, &[], &["ls-files", "-o", "--exclude-standard", "-z"], None)?;
    all.extend(new.split(|b| *b == 0).filter(|e| !e.is_empty() && !e.ends_with(b"/")).map(git::path_of));
    Ok(all)
}

/// The files at `paths` in `tree` that are there, with what each holds.
fn entries<'a>(
    tree: &Path,
    git_dir: &Path,
    keep: Option<&Path>,
    paths: impl Iterator<Item = &'a PathBuf>,
) -> Result<Files, String> {
    let (mut all, mut plain) = (Files::new(), Vec::new());
    for p in paths {
        match look(tree, p) {
            Found::File { exec } => plain.push((p, exec)),
            Found::Link(to) => {
                all.insert(p.clone(), Entry::Link(to));
            }
            _ => {}
        }
    }
    let names: Vec<&Path> = plain.iter().map(|(p, _)| p.as_path()).collect();
    let ids = git::hashes(tree, git_dir, keep, &names)?;
    all.extend(plain.into_iter().zip(ids).map(|((p, exec), id)| (p.clone(), Entry::File { exec, id })));
    Ok(all)
}

fn size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b => format!("{} MB", b >> 20),
    }
}

/// A folder only the person may enter, made with what holds it.
fn own_folder(under: &Path) -> std::io::Result<PathBuf> {
    let mut all = std::fs::DirBuilder::new();
    all.recursive(true);
    let mut one = tempfile::Builder::new();
    one.prefix(PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        all.mode(0o700);
        one.permissions(std::fs::Permissions::from_mode(0o700));
    }
    all.create(under)?;
    Ok(one.tempdir_in(std::fs::canonicalize(under)?)?.keep())
}

impl Tree {
    /// A worktree of the repository at `root` as it is now, in a new folder under `under`; `what` is the work it is
    /// for. Given up once `stop` says so. The caller holds the folder's lock.
    pub fn make(
        root: &Path,
        under: &Path,
        what: &str,
        limits: &Limits,
        say: Say,
        stop: &dyn Fn() -> bool,
    ) -> Result<Tree, No> {
        Tree::make_like(root, under, what, limits, say, stop, None)
    }

    /// The same, beginning with what `like` began with where that is given.
    pub fn make_like(
        root: &Path,
        under: &Path,
        what: &str,
        limits: &Limits,
        say: Say,
        stop: &dyn Fn() -> bool,
        like: Option<&Start>,
    ) -> Result<Tree, No> {
        let repo = repository(root)?;
        let mut files = listed(root)?;
        if let Some(like) = like {
            files.extend(like.base.keys().cloned());
        }
        // Kept inside the folder itself (a portable copy's home there), the other worktrees are not the folder's files.
        let within = std::fs::canonicalize(under).ok().and_then(|u| Some(u.strip_prefix(root).ok()?.to_path_buf()));
        if let Some(within) = within {
            files.retain(|f| !f.starts_with(&within));
        }
        if files.len() > limits.files {
            return Err(format!("the repository has {} files, more than the {} copied", files.len(), limits.files));
        }
        let bytes: u64 =
            files.iter().filter_map(|f| std::fs::symlink_metadata(root.join(f)).ok()).map(|m| m.len()).sum();
        if bytes > limits.bytes {
            return Err(format!(
                "the repository's files take {}, more than the {} copied",
                size(bytes),
                size(limits.bytes)
            ));
        }
        let own = own_folder(under).map_err(|e| format!("its folder could not be made in {}: {e}", under.display()))?;
        let own = crate::code_mode::plain(own);
        let needs = bytes + bytes / 4 + SPARE;
        if let Some(free) = (limits.room)(&own).filter(|f| *f < needs) {
            let _ = std::fs::remove_dir(&own);
            return Err(format!("the disk has {} free, and it needs {}", size(free), size(needs)));
        }
        // Its folder is called as the project's: programs name what they build by it.
        let name = root.file_name().map_or_else(|| "project".into(), std::ffi::OsStr::to_os_string);
        let info = Info { root: root.to_path_buf(), tree: own.join(name), what: what.to_string(), ..Info::default() };
        // From here on an early return drops it, which takes away what was made.
        let mut t = Tree {
            own,
            info,
            head: like.map_or(repo.head, |l| l.head.clone()),
            base: Files::new(),
            wrote: Arc::default(),
            alive: None,
            say,
            passing: false,
            judged: None,
            ended: false,
        };
        match t.fill(root, &files, &repo.objects, like, stop) {
            Ok(()) => Ok(t),
            Err(why) => {
                t.remove();
                Err(why)
            }
        }
    }

    fn fill(
        &mut self,
        root: &Path,
        files: &BTreeSet<PathBuf>,
        objects: &Path,
        like: Option<&Start>,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), No> {
        let io = |e: std::io::Error| format!("its folder could not be written: {e}");
        let alive = std::fs::File::create(self.own.join(ALIVE)).map_err(io)?;
        let _ = alive.try_lock();
        self.alive = Some(alive);
        self.info.write(&self.own)?;
        let tree = self.info.tree.clone();
        let add: Vec<&std::ffi::OsStr> = ["worktree", "add", "-q", "--no-checkout", "--detach"]
            .iter()
            .map(std::ffi::OsStr::new)
            .chain([tree.as_os_str(), self.head.as_ref()])
            .collect();
        git::git(root, &[], &add, None)?;
        let git_dir = git::git(&tree, &[], &["rev-parse", "--absolute-git-dir"], None)?;
        self.info.git_dir = git::path_of(git_dir.strip_suffix(b"\n").unwrap_or(&git_dir));
        self.info.write(&self.own)?;
        for f in files {
            if stop() {
                return Err("it was stopped".into());
            }
            files::copy(root, &tree, f).map_err(|e| format!("{} could not be copied: {e}", git::shown(f)))?;
        }
        // The index of the last commit, written in the worktree's own git folder.
        git::git(&tree, &[], &["read-tree", "HEAD"], None)?;
        // What git does not hold of these files is kept beside the worktree, not in the person's repository.
        let kept = self.own.join(OBJECTS);
        std::fs::create_dir_all(kept.join("info")).map_err(io)?;
        let mut held = git::name_of(objects);
        held.push(b'\n');
        std::fs::write(kept.join("info").join("alternates"), held).map_err(io)?;
        self.base = entries(&tree, &self.info.git_dir, Some(&kept), files.iter())?;
        if let Some(like) = like {
            self.write_from(&self.base, &like.base, &like.git_dir, &like.objects)?;
            self.base = entries(&tree, &self.info.git_dir, Some(&kept), files.iter())?;
            if self.base != like.base {
                return Err("the folder changed since the first one was made, and what it held then is not kept".into());
            }
        }
        self.info.base = Some(self.base.clone());
        self.info.made = true;
        self.info.write(&self.own)
    }

    /// The worktree's top folder.
    pub fn top(&self) -> &Path {
        &self.info.tree
    }

    /// Every file of the worktree made to hold what `wanted` says, from the blobs kept in `objects`; `now` is what
    /// it holds.
    fn write_from(&self, now: &Files, wanted: &Files, git_dir: &Path, objects: &Path) -> Result<(), String> {
        let tree = &self.info.tree;
        let differs: Vec<(&PathBuf, &Entry)> = wanted.iter().filter(|(p, e)| now.get(*p) != Some(e)).collect();
        for p in now.keys().filter(|p| wanted.get(*p) != now.get(*p)) {
            std::fs::remove_file(tree.join(p)).map_err(|e| format!("{}: {e}", git::shown(p)))?;
            files::clear_empty(tree, p);
        }
        // A few at a time: they are held in memory.
        for some in differs.chunks(64) {
            let ids: Vec<&str> = some
                .iter()
                .filter_map(|(_, e)| match e {
                    Entry::File { id, .. } => Some(id.as_str()),
                    Entry::Link(_) => None,
                })
                .collect();
            let mut blobs = git::blobs(git_dir, objects, &ids)?.into_iter();
            for (p, e) in some {
                let at = tree.join(p);
                let wrote = at.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| match e {
                    Entry::Link(to) => files::link(to, &at),
                    Entry::File { exec, .. } => std::fs::write(&at, blobs.next().unwrap_or_default())
                        .and_then(|()| files::set_executable(&at, *exec)),
                });
                wrote.map_err(|e| format!("{}: {e}", git::shown(p)))?;
            }
        }
        Ok(())
    }

    /// Files of the folder at `root` that git ignores, by name, made part of what it began with.
    pub fn also(&mut self, root: &Path, names: &[&str]) -> Result<(), String> {
        let new: Vec<PathBuf> =
            names.iter().map(PathBuf::from).filter(|n| files::look(&self.info.tree, n) == Found::Nothing).collect();
        for n in &new {
            files::copy(root, &self.info.tree, n).map_err(|e| format!("{}: {e}", git::shown(n)))?;
        }
        self.base.extend(entries(&self.info.tree, &self.info.git_dir, Some(&self.own.join(OBJECTS)), new.iter())?);
        self.info.base = Some(self.base.clone());
        self.info.write(&self.own)
    }

    /// What it began with.
    pub fn start(&self) -> Start {
        Start {
            head: self.head.clone(),
            base: self.base.clone(),
            git_dir: self.info.git_dir.clone(),
            objects: self.own.join(OBJECTS),
        }
    }

    /// The commit it began at.
    pub fn head(&self) -> &str {
        &self.head
    }

    /// What it holds now, kept so that [`Tree::back_to`] can bring it back.
    pub fn mark(&self) -> Result<Mark, String> {
        let mut now = self.base.clone();
        for (path, _, is) in self.changes()?.files {
            match is {
                Some(e) => now.insert(path, e),
                None => now.remove(&path),
            };
        }
        let new: Vec<PathBuf> =
            now.iter().filter(|(p, e)| self.base.get(*p) != Some(e)).map(|(p, _)| p.clone()).collect();
        // Hashed again with their bytes kept beside the worktree.
        now.extend(entries(&self.info.tree, &self.info.git_dir, Some(&self.own.join(OBJECTS)), new.iter())?);
        Ok(Mark(now))
    }

    /// Everything changed since `mark` taken back.
    pub fn back_to(&self, mark: &Mark) -> Result<(), String> {
        let now = self.mark()?;
        self.write_from(&now.0, &mark.0, &self.info.git_dir, &self.own.join(OBJECTS))
    }

    /// What was changed in it since the start, or since `mark`, with both sides' bytes.
    pub fn changed(&self, since: Option<&Mark>) -> Result<Vec<Changed>, String> {
        let was = since.map_or(&self.base, |m| &m.0);
        let now = self.mark()?.0;
        let paths: BTreeSet<&PathBuf> = was.keys().chain(now.keys()).filter(|p| was.get(*p) != now.get(*p)).collect();
        let bytes = |all: &Files, p: &PathBuf| match all.get(p) {
            None => Ok(None),
            Some(Entry::Link(to)) => Ok(Some(git::name_of(to))),
            Some(Entry::File { id, .. }) => {
                git::blobs(&self.info.git_dir, &self.own.join(OBJECTS), &[id]).map(|mut b| b.pop())
            }
        };
        let side = |p: &PathBuf| Ok(Changed { path: p.clone(), before: bytes(was, p)?, after: bytes(&now, p)? });
        paths.into_iter().map(side).collect()
    }

    /// Taken away with whatever was changed in it.
    pub fn discard(mut self) {
        self.remove();
    }

    /// The paths its tools wrote that are in it, below its top.
    fn written(&self) -> Vec<PathBuf> {
        let top = std::fs::canonicalize(&self.info.tree).unwrap_or_else(|_| self.info.tree.clone());
        self.wrote
            .written()
            .iter()
            .filter_map(|p| p.strip_prefix(&top).or_else(|_| p.strip_prefix(&self.info.tree)).ok())
            .map(Path::to_path_buf)
            .collect()
    }

    /// The files changed in it, by their paths from its top, for someone to judge: nothing else is put back then.
    pub fn to_judge(&mut self) -> Result<Vec<PathBuf>, String> {
        let changes = self.changes()?;
        let files = changes.files.iter().map(|(p, ..)| p.clone()).collect();
        self.judged = Some(changes);
        Ok(files)
    }

    fn changes(&self) -> Result<Changes, String> {
        changes(&self.info, &self.base, &self.written())
    }

    /// Kept for the person, and why. What is said of it: where it is.
    fn kept(&mut self, why: &str) -> String {
        self.ended = true;
        self.info.kept = Some(why.to_string());
        let _ = self.info.write(&self.own);
        self.let_go();
        format!("Its worktree is kept: {}.", self.info.tree.display())
    }

    /// Removed when nothing was changed in it, else kept, and what is said of it then.
    pub fn leave(mut self, why: &str) -> Option<String> {
        self.left(why)
    }

    fn left(&mut self, why: &str) -> Option<String> {
        if self.passing {
            self.remove();
            return None;
        }
        match self.changes() {
            Ok(c) if c.is_empty() => {
                self.remove();
                None
            }
            Ok(c) => {
                let n = c.files.len().max(1);
                Some(format!("{} It holds {n} changed file{}.", self.kept(why), if n == 1 { "" } else { "s" }))
            }
            Err(_) => Some(self.kept(why)),
        }
    }

    /// Nobody works in it any more. The lock is given up, not only closed: a program started at this moment has the
    /// file open too, and would hold it until it runs.
    fn let_go(&mut self) {
        if let Some(alive) = self.alive.take() {
            let _ = alive.unlock();
        }
    }

    fn remove(&mut self) {
        self.ended = true;
        self.let_go();
        clear(&self.own, &self.info);
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        // The turn was dropped, on a thread that may not wait: this one looks at the files.
        let mut t = Tree {
            own: self.own.clone(),
            info: self.info.clone(),
            head: std::mem::take(&mut self.head),
            base: std::mem::take(&mut self.base),
            wrote: self.wrote.clone(),
            alive: self.alive.take(),
            say: self.say.clone(),
            passing: self.passing,
            judged: None,
            ended: false,
        };
        self.ended = true;
        let work = move || {
            if let Some(said) = t.left("the turn was stopped") {
                (t.say)(format!("  ↳ a sub-agent was stopped. {said}"));
            }
            // Whatever came of it, it is not looked at again.
            t.ended = true;
        };
        // With no thread to be had it is found by the next look at what was left behind.
        let _ = std::thread::Builder::new().name("worktree".into()).spawn(work);
    }
}

/// A worktree's folder taken away, and what the repository knows of it. One that cannot go whole (a program still holds
/// a file) is marked, and goes at a later look.
fn clear(own: &Path, info: &Info) -> bool {
    let _ = std::fs::write(own.join(GONE), "");
    let gone = |p: &Path| match std::fs::remove_dir_all(p) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if !gone(&info.tree) {
        return false;
    }
    // Only the one that says it is this worktree's: never the repository's own, whatever was written there.
    let among = info.git_dir.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new("worktrees"));
    let of_it = among
        && std::fs::read(info.git_dir.join("gitdir"))
            .is_ok_and(|g| git::path_of(g.strip_suffix(b"\n").unwrap_or(&g)).parent() == Some(info.tree.as_path()));
    if of_it && !gone(&info.git_dir) {
        return false;
    }
    gone(own)
}

/// What a worktree holds that it did not start with.
#[derive(Debug, Default, PartialEq, Eq)]
struct Changes {
    /// Each changed file: as it was at the start, and as it is.
    files: Vec<(PathBuf, Option<Entry>, Option<Entry>)>,
    /// Repositories made in it, which cannot be put back as files.
    repositories: Vec<PathBuf>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.repositories.is_empty()
    }
}

/// What changed in a worktree since it was made: every file it began with, every one git does not ignore, and `also`.
fn changes(info: &Info, base: &Files, also: &[PathBuf]) -> Result<Changes, String> {
    let tree = &info.tree;
    if !tree.is_dir() {
        return Err("the worktree is not there any more".into());
    }
    let env = [("GIT_DIR", info.git_dir.as_path()), ("GIT_WORK_TREE", tree.as_path())];
    let list = git::git(tree, &env, &["ls-files", "-c", "-o", "--exclude-standard", "-z"], None)?;
    let mut paths: BTreeSet<PathBuf> = base.keys().chain(also).cloned().collect();
    // A repository inside it is listed as a folder, with a `/` at its end.
    let named = list.split(|b| *b == 0).filter(|e| !e.is_empty()).map(|e| e.strip_suffix(b"/").unwrap_or(e));
    paths.extend(named.map(git::path_of));
    let own_git = |p: &PathBuf| p.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git"));
    paths.retain(|p| !own_git(p));
    let repositories = paths.iter().filter(|p| look(tree, p) == Found::Folder && tree.join(p).join(".git").exists());
    let repositories = repositories.cloned().collect();
    let now = entries(tree, &info.git_dir, None, paths.iter())?;
    let files = paths
        .into_iter()
        .filter_map(|p| {
            let (was, is) = (base.get(&p).cloned(), now.get(&p).cloned());
            (was != is).then_some((p, was, is))
        })
        .collect();
    Ok(Changes { files, repositories })
}
