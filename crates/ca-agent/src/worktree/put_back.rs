//! What a sub-agent changed in its worktree, put back into the folder: every file or none.

use std::path::{Path, PathBuf};

use ca_tools::Owner;
use ca_tools::checkpoints::Checkpoints;

use super::files::{Entry, Found, clear_empty, link, look, set_executable};
use super::{Changes, OBJECTS, Tree, git};

/// The most bytes of changed files put back, since each is held in memory with what the folder holds.
const MOST: u64 = 512 << 20;

/// How it went.
#[derive(Debug, PartialEq, Eq)]
pub enum Back {
    /// It changed nothing.
    Nothing,
    Done(Put),
    /// Nothing was written: why, by file, and where the worktree is.
    Kept {
        why: Vec<String>,
        said: String,
    },
}

/// What was written into the folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Put {
    /// The files, below the folder's top, those deleted among them.
    pub files: Vec<PathBuf>,
    pub deleted: Vec<PathBuf>,
    /// Those put together with another agent's change.
    pub joined: Vec<PathBuf>,
    /// What else the model should know.
    pub notes: Vec<String>,
}

/// What a path holds, its bytes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Held {
    Nothing,
    File {
        exec: bool,
        bytes: Vec<u8>,
    },
    Link(PathBuf),
    /// A folder or something else is in the way.
    Else,
}

fn held(top: &Path, rel: &Path) -> std::io::Result<Held> {
    Ok(match look(top, rel) {
        Found::Nothing => Held::Nothing,
        Found::File { exec } => Held::File { exec, bytes: std::fs::read(top.join(rel))? },
        Found::Link(to) => Held::Link(to),
        // One with nothing in it is no file's, and goes with it.
        Found::Folder if top.join(rel).read_dir()?.next().is_none() => Held::Nothing,
        Found::Folder | Found::Other => Held::Else,
    })
}

pub(super) struct Write {
    rel: PathBuf,
    /// What the folder holds now, put back when a later file cannot be written.
    before: Held,
    after: Held,
}

impl Tree {
    /// Puts what was changed here back into the folder, each file kept first for `/rewind` as `owner`'s. The caller
    /// holds the folder's lock.
    pub fn put_back(mut self, checkpoints: &Checkpoints, owner: &Owner) -> Back {
        let changes = match self.changes() {
            Ok(c) => c,
            Err(e) => return self.stays(vec![format!("what it changed could not be read ({e})")]),
        };
        if self.judged.as_ref().is_some_and(|j| *j != changes) {
            return self
                .stays(vec!["it was changed again after that was looked at: something still writes there".into()]);
        }
        if changes.is_empty() {
            self.remove();
            return Back::Nothing;
        }
        let writes = match self.plan(&changes, checkpoints, MOST) {
            Ok(w) => w,
            Err(why) => return self.stays(why),
        };
        let mut put = Put::default();
        for (w, joined) in &writes {
            put.files.push(w.rel.clone());
            if w.after == Held::Nothing {
                put.deleted.push(w.rel.clone());
            }
            if *joined {
                put.joined.push(w.rel.clone());
            }
            if matches!((&w.before, &w.after), (Held::Link(_), _) | (_, Held::Link(_))) {
                put.notes.push(format!("{} is a link, which /rewind does not put back.", git::shown(&w.rel)));
            }
        }
        put.notes.extend(self.commits());
        let writes: Vec<Write> = writes.into_iter().map(|(w, _)| w).collect();
        if let Err(why) = apply(&self.info.root, &writes, checkpoints, owner) {
            return self.stays(vec![why]);
        }
        self.remove();
        Back::Done(put)
    }

    fn stays(&mut self, why: Vec<String>) -> Back {
        let said = self.kept(&why.join("; "));
        Back::Kept { why, said }
    }

    /// What it committed is on no branch of the person's: said, with the commit, before the worktree goes.
    fn commits(&self) -> Option<String> {
        let env = [("GIT_DIR", self.info.git_dir.as_path())];
        let ask = |args: &[&str]| git::git(&self.info.tree, &env, args, None).ok().map(git::line);
        let now = ask(&["rev-parse", "HEAD"]).filter(|h| !h.is_empty() && *h != self.head)?;
        let on = match ask(&["symbolic-ref", "-q", "--short", "HEAD"]).filter(|b| !b.is_empty()) {
            Some(branch) => format!("on the branch {branch}"),
            None => "on no branch".into(),
        };
        let now: String = now.chars().take(12).collect();
        Some(format!("It committed in its worktree ({now}, {on}); in the folder the changes are not committed."))
    }

    /// What would be written, each with whether two changes were put together; or why nothing can be.
    pub(super) fn plan(
        &self,
        changes: &Changes,
        checkpoints: &Checkpoints,
        most: u64,
    ) -> Result<Vec<(Write, bool)>, Vec<String>> {
        let (root, tree) = (&self.info.root, &self.info.tree);
        let mut why: Vec<String> = changes
            .repositories
            .iter()
            .map(|p| format!("{} is a repository of its own, which is not put back", git::shown(p)))
            .collect();
        let size = |p: PathBuf| std::fs::symlink_metadata(p).map_or(0, |m| m.len());
        // The larger of the two sides: a file that was removed is held too, for what the folder has of it.
        let bytes: u64 = changes.files.iter().map(|(p, ..)| size(tree.join(p)).max(size(root.join(p)))).sum();
        if bytes > most {
            why.push(format!(
                "it changed {} of files, more than the {} put back",
                super::size(bytes),
                super::size(most)
            ));
        }
        if !why.is_empty() {
            return Err(why);
        }
        let ids: Vec<&str> = changes
            .files
            .iter()
            .filter_map(|(_, was, _)| match was {
                Some(Entry::File { id, .. }) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let mut kept = git::blobs(&self.info.git_dir, &self.own.join(OBJECTS), &ids).map_err(|e| vec![e])?.into_iter();
        let mut writes = Vec::new();
        for (rel, was, is) in &changes.files {
            let name = git::shown(rel);
            let base = match was {
                None => Held::Nothing,
                Some(Entry::Link(to)) => Held::Link(to.clone()),
                Some(Entry::File { exec, .. }) => Held::File { exec: *exec, bytes: kept.next().unwrap_or_default() },
            };
            // A folder where a file was is no file any more. One in the folder where a file comes goes with its files,
            // which is seen to when it is written.
            let new = if is.is_none() { Ok(Held::Nothing) } else { held(tree, rel) };
            let now = match held(root, rel) {
                Ok(Held::Else) if was.is_none() && look(root, rel) == Found::Folder => Ok(Held::Nothing),
                h => h,
            };
            let (now, new) = match (now, new) {
                (Ok(now), Ok(new)) => (now, new),
                (Err(e), _) | (_, Err(e)) => {
                    why.push(format!("{name} could not be read ({e})"));
                    continue;
                }
            };
            if now == new {
                continue;
            }
            if now == base {
                writes.push((Write { rel: rel.clone(), before: now, after: new }, false));
                continue;
            }
            // Someone else changed it since. Only another agent's change, known to be one, is put together with this.
            if !checkpoints.as_left(&root.join(rel)) {
                why.push(format!("{name} was changed in the folder meanwhile"));
                continue;
            }
            match self.join(&base, &now, &new) {
                Some(after) => writes.push((Write { rel: rel.clone(), before: now, after }, true)),
                None => why.push(format!("{name} was changed by another agent in the same place")),
            }
        }
        if why.is_empty() { Ok(writes) } else { Err(why) }
    }

    /// Two changes of a text put together, when they do not meet.
    fn join(&self, base: &Held, ours: &Held, theirs: &Held) -> Option<Held> {
        let (
            Held::File { exec: was, bytes: base },
            Held::File { exec: now, bytes: ours },
            Held::File { exec: new, bytes: theirs },
        ) = (base, ours, theirs)
        else {
            return None;
        };
        let names = [".ours", ".base", ".theirs"];
        for (name, bytes) in names.iter().zip([ours, base, theirs]) {
            std::fs::write(self.own.join(name), bytes).ok()?;
        }
        let [a, b, c] = names;
        let ran = git::run(&self.own, &[], &["merge-file", "-p", "-q", a, b, c], None);
        for name in names {
            let _ = std::fs::remove_file(self.own.join(name));
        }
        // Its code is the number of places where the two meet, or an error's (a binary file).
        let ran = ran.ok().filter(|r| r.code == Some(0))?;
        Some(Held::File { exec: if new != was { *new } else { *now }, bytes: ran.out })
    }
}

/// Writes every file, or puts back those written and says why.
fn apply(root: &Path, writes: &[Write], checkpoints: &Checkpoints, owner: &Owner) -> Result<(), String> {
    // What goes away goes first: a folder may come where a file was, and the other way round.
    let (gone, come): (Vec<&Write>, Vec<&Write>) = writes.iter().partition(|w| w.after == Held::Nothing);
    let mut done: Vec<&Write> = Vec::new();
    for w in gone.into_iter().chain(come) {
        let name = git::shown(&w.rel);
        let same = held(root, &w.rel).is_ok_and(|now| now == w.before);
        let wrote = if same {
            write(root, w, &w.before, &w.after, checkpoints, Some(owner))
                .map_err(|e| format!("could not be written ({e})"))
        } else {
            Err("was changed in the folder at this moment".into())
        };
        let Err(why) = wrote else {
            done.push(w);
            continue;
        };
        // A write that failed may have left a part of the file.
        done.extend(same.then_some(w));
        let mut lost = Vec::new();
        for d in done.into_iter().rev() {
            let now = held(root, &d.rel).unwrap_or(Held::Else);
            if now != d.before && write(root, d, &now, &d.before, checkpoints, None).is_err() {
                lost.push(git::shown(&d.rel));
            }
        }
        let mut said = format!("{name} {why}");
        if !lost.is_empty() {
            said.push_str(&format!("; these could not be put back as they were: {}", lost.join(", ")));
        }
        return Err(said);
    }
    Ok(())
}

/// Whether what is there of the way to `rel` is folders: a link in a folder's place would lead a write elsewhere.
fn way(top: &Path, rel: &Path) -> bool {
    let mut above = rel.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty());
    above.all(|p| std::fs::symlink_metadata(top.join(p)).map_or(true, |m| m.is_dir()))
}

/// One path made to hold `after`. What it holds is kept first when an owner is given.
fn write(
    root: &Path,
    w: &Write,
    before: &Held,
    after: &Held,
    checkpoints: &Checkpoints,
    owner: Option<&Owner>,
) -> std::io::Result<()> {
    let path = root.join(&w.rel);
    if !way(root, &w.rel) {
        return Err(std::io::Error::other("a link or a file is in a folder's place"));
    }
    // A link's copy would be of the file it leads to.
    let links = matches!(w.before, Held::Link(_)) || matches!(w.after, Held::Link(_));
    if let Some(owner) = owner.filter(|_| !links) {
        checkpoints.before_write(&path, owner);
    }
    let wrote = (|| {
        if let Some(dir) = path.parent().filter(|_| *after != Held::Nothing) {
            std::fs::create_dir_all(dir)?;
        }
        match (before, after) {
            (Held::File { .. }, Held::File { .. }) => {}
            (Held::File { .. } | Held::Link(_), _) => std::fs::remove_file(&path)?,
            // An empty folder where the file goes.
            _ if matches!(look(root, &w.rel), Found::Folder) => std::fs::remove_dir(&path)?,
            _ => {}
        }
        match after {
            Held::File { exec, bytes } => {
                ca_core::durable::write(&path, bytes)?;
                let is = matches!(look(root, &w.rel), Found::File { exec: true });
                if is != *exec {
                    set_executable(&path, *exec)?;
                }
            }
            Held::Link(to) => link(to, &path)?,
            Held::Nothing => clear_empty(root, &w.rel),
            Held::Else => return Err(std::io::ErrorKind::Unsupported.into()),
        }
        Ok(())
    })();
    if !links {
        checkpoints.wrote(&path);
    }
    wrote
}
