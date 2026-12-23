//! The worktrees that are there: kept for the person, or left behind by a crash. One is removed by itself only when
//! nothing in it is lost by that.

use std::path::{Path, PathBuf};

use super::files::{Entry, Files};
use super::{ALIVE, Changes, GONE, Info, PREFIX, changes, clear, entries, git};

/// A worktree that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    /// The worktree itself.
    pub tree: PathBuf,
    /// The folder it was made of.
    pub root: PathBuf,
    /// The work it was made for.
    pub what: String,
    /// Why it was kept; none for one left behind.
    pub kept: Option<String>,
    /// A sub-agent works in it now.
    pub at_work: bool,
    pub holds: Holds,
}

/// What a worktree holds that the folder does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holds {
    Nothing,
    /// The changed files the folder does not hold as they are here.
    Files(Vec<PathBuf>),
    /// Only files git ignores (what was built there).
    Ignored,
    /// It could not be told, and why.
    Unknown(String),
}

/// The folders under `under` that hold a worktree, with what is known of each, and whether its process lives.
fn all_in(under: &Path) -> Vec<(PathBuf, Info, bool)> {
    let Ok(dir) = std::fs::read_dir(under) else { return vec![] };
    let mut all: Vec<PathBuf> =
        dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX)).map(|e| e.path()).collect();
    all.sort();
    all.into_iter()
        .filter_map(|own| {
            let info = Info::read(&own)?;
            // What is removed is what this program made here, whatever the file says: a command may write in the
            // caches. A name of its own, since `..` leads to the folder of them all.
            info.tree.file_name()?;
            let same = |a: &Path| std::fs::canonicalize(a).ok();
            info.tree.parent().and_then(same).filter(|p| same(&own).is_some_and(|o| o == *p))?;
            let alive = std::fs::File::open(own.join(ALIVE)).is_ok_and(|f| match f.try_lock() {
                // Given up again, not only closed (see `Tree::let_go`): another look would take this one for work.
                Ok(()) => f.unlock().is_err(),
                Err(_) => true,
            });
            Some((own, info, alive))
        })
        .collect()
}

/// What is lost when it goes.
fn holds(info: &Info) -> Holds {
    if !info.made {
        return Holds::Nothing;
    }
    if !info.tree.exists() {
        return Holds::Nothing;
    }
    let Some(base) = &info.base else { return Holds::Unknown("what it began with is not known".into()) };
    match apart(info, base) {
        Ok(files) if !files.is_empty() => Holds::Files(files),
        Ok(_) => match ignored(info) {
            Ok(false) => Holds::Nothing,
            Ok(true) => Holds::Ignored,
            Err(e) => Holds::Unknown(e),
        },
        Err(e) => Holds::Unknown(e),
    }
}

/// The changed files that the folder does not hold as they are here.
fn apart(info: &Info, base: &Files) -> Result<Vec<PathBuf>, String> {
    let Changes { files, repositories } = changes(info, base, &[])?;
    let there = if files.is_empty() || !info.root.is_dir() {
        Files::new()
    } else {
        entries(&info.root, &info.git_dir, None, files.iter().map(|(p, ..)| p))?
    };
    let known = info.root.is_dir();
    let lost = files
        .into_iter()
        .filter(|(p, _, is): &(PathBuf, Option<Entry>, Option<Entry>)| !known || there.get(p) != is.as_ref());
    Ok(lost.map(|(p, ..)| p).chain(repositories).collect())
}

fn ignored(info: &Info) -> Result<bool, String> {
    let env = [("GIT_DIR", info.git_dir.as_path()), ("GIT_WORK_TREE", info.tree.as_path())];
    let args = ["ls-files", "-o", "-i", "--exclude-standard", "--directory", "-z"];
    Ok(!git::git(&info.tree, &env, &args, None)?.is_empty())
}

/// Every worktree under `under`.
pub fn list(under: &Path) -> Vec<Left> {
    all_in(under)
        .into_iter()
        .filter(|(own, ..)| !own.join(GONE).exists())
        .map(|(_, info, at_work)| Left {
            holds: if at_work { Holds::Unknown("a sub-agent works in it".into()) } else { holds(&info) },
            tree: info.tree,
            root: info.root,
            what: info.what,
            kept: info.kept,
            at_work,
        })
        .collect()
}

/// Looks at what crashes left behind of worktrees of `root`: removes those that hold nothing, and says once where the
/// others are, which are kept from then on.
pub fn sweep(under: &Path, root: &Path) -> Vec<String> {
    let mut said = Vec::new();
    for (own, mut info, at_work) in all_in(under) {
        if at_work || info.root != root {
            continue;
        }
        if own.join(GONE).exists() {
            clear(&own, &info);
            continue;
        }
        if info.kept.is_some() {
            continue;
        }
        if holds(&info) == Holds::Nothing {
            clear(&own, &info);
            continue;
        }
        info.kept = Some("Code Arena ended while a sub-agent worked in it".into());
        let _ = info.write(&own);
        said.push(format!(
            "A sub-agent's worktree was left with changes when Code Arena ended: {}. `code-arena worktrees` shows it.",
            info.tree.display()
        ));
    }
    said
}

/// Removes the worktree at `tree` (or in the folder that holds it). One with something in it that would be lost goes
/// only with `force`; one a sub-agent works in, never.
pub fn remove(under: &Path, tree: &Path, force: bool) -> Result<(), String> {
    let named = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let wanted = named(tree);
    let found = all_in(under).into_iter().find(|(own, info, _)| {
        named(&info.tree) == wanted || named(own) == wanted || own.file_name() == Some(tree.as_os_str())
    });
    let Some((own, info, at_work)) = found else {
        return Err(format!("There is no such worktree of a sub-agent: {}", tree.display()));
    };
    if at_work {
        return Err("A sub-agent works in it now: it was left.".into());
    }
    let why = match holds(&info) {
        Holds::Nothing => None,
        Holds::Files(f) => Some(format!("files changed in it are not in the folder as they are there: {}", f.len())),
        Holds::Ignored => Some("it holds files that git ignores".into()),
        Holds::Unknown(e) => Some(format!("what it holds could not be told ({e})")),
    };
    if let Some(why) = why.filter(|_| !force) {
        return Err(format!("It was left: {why}. With --force it goes all the same."));
    }
    if clear(&own, &info) { Ok(()) } else { Err("A file in it is held open: the rest goes at a later look.".into()) }
}
