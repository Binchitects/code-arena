//! A worktree from its making to its end, on real repositories in temporary folders.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ca_tools::Owner;
use ca_tools::checkpoints::Checkpoints;

use super::left::{self, Holds};
use super::*;

fn sh(dir: &Path, args: &[&str]) -> String {
    let dir = crate::code_mode::plain(dir.to_path_buf());
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A repository with one commit: `a.txt` (ten lines), `src/b.txt` and a `.gitignore` for `built/`.
struct Case {
    _dir: tempfile::TempDir,
    root: PathBuf,
    under: PathBuf,
    kept: Checkpoints,
    said: Arc<Mutex<Vec<String>>>,
}

fn lines(changed: &[(usize, &str)]) -> String {
    (1..=10)
        .map(|n| changed.iter().find(|(c, _)| *c == n).map_or(format!("line {n}\n"), |(_, t)| format!("{t}\n")))
        .collect()
}

impl Case {
    fn new() -> Case {
        let dir = tempfile::tempdir().expect("temp");
        let base = std::fs::canonicalize(dir.path()).expect("canon");
        let (root, under) = (base.join("proj"), base.join("trees"));
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        let c = Case { _dir: dir, root, under, kept: Checkpoints::default(), said: Arc::default() };
        sh(&c.root, &["init", "-q"]);
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
            sh(&c.root, &["config", k, v]);
        }
        c.put("a.txt", &lines(&[]));
        c.put("src/b.txt", "b\n");
        c.put(".gitignore", "built/\n");
        sh(&c.root, &["add", "."]);
        sh(&c.root, &["commit", "-qm", "start"]);
        c.kept.begin(1);
        c
    }

    fn put(&self, rel: &str, text: &str) {
        write(&self.root.join(rel), text);
    }

    fn has(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }

    fn made(&self, limits: &Limits) -> Result<Tree, String> {
        let said = self.said.clone();
        let say = Arc::new(move |l| said.lock().expect("said").push(l));
        Tree::make(&self.root, &self.under, "the work", limits, say, &|| false)
    }

    fn tree(&self) -> Tree {
        self.made(&Limits::default()).expect("a worktree")
    }

    fn back(&self, t: Tree) -> Back {
        t.put_back(&self.kept, &Owner::Turn(1))
    }

    fn put_back(&self, t: Tree) -> Put {
        match self.back(t) {
            Back::Done(p) => p,
            other => panic!("{other:?}"),
        }
    }

    fn why_kept(&self, t: Tree) -> String {
        match self.back(t) {
            Back::Kept { why, .. } => why.join("; "),
            other => panic!("{other:?}"),
        }
    }

    /// The worktrees there are, by folder and by git.
    fn count(&self) -> (usize, usize) {
        let folders = std::fs::read_dir(&self.under).map_or(0, |d| d.count());
        (folders, sh(&self.root, &["worktree", "list"]).lines().count() - 1)
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

#[test]
fn it_starts_from_what_is_not_committed_and_leaves_the_persons_git_as_it_was() {
    let c = Case::new();
    c.put("a.txt", &lines(&[(1, "not committed")]));
    c.put("staged.txt", "staged\n");
    sh(&c.root, &["add", "staged.txt"]);
    c.put("new file.txt", "not tracked\n");
    c.put("built/out", "ignored\n");
    std::fs::remove_file(c.root.join("src/b.txt")).expect("remove");
    // A hook of the person's would leave a mark, were it run.
    c.put(".git/hooks/post-checkout", "#!/bin/sh\ntouch ran\n");
    let index = || std::fs::read(c.root.join(".git/index")).expect("index");
    // Asked first: a status may write what it learned into the index.
    let status = sh(&c.root, &["status", "--porcelain"]);
    let before = index();
    let refs = sh(&c.root, &["for-each-ref"]);
    let objects = sh(&c.root, &["count-objects"]);

    let t = c.tree();
    let at = |rel: &str| std::fs::read_to_string(t.top().join(rel)).ok();
    assert_eq!(at("a.txt"), Some(lines(&[(1, "not committed")])));
    assert_eq!((at("staged.txt").as_deref(), at("new file.txt").as_deref()), (Some("staged\n"), Some("not tracked\n")));
    assert_eq!((at("built/out"), at("src/b.txt")), (None, None));
    assert_eq!(t.top().file_name(), c.root.file_name(), "it is called as the project is");
    let its = sh(t.top(), &["status", "--porcelain"]);
    assert!(its.contains(" M a.txt") && its.contains(" D src/b.txt") && its.contains("?? staged.txt"), "{its}");

    write(&t.top().join("a.txt"), &lines(&[(1, "not committed"), (9, "nine")]));
    let put = c.put_back(t);
    assert_eq!(put, Put { files: vec!["a.txt".into()], ..Put::default() });
    assert_eq!(c.has("a.txt"), Some(lines(&[(1, "not committed"), (9, "nine")])));
    assert_eq!(index(), before, "the index is not written");
    assert_eq!(sh(&c.root, &["status", "--porcelain"]), status, "a.txt was changed before too");
    assert_eq!(sh(&c.root, &["for-each-ref"]), refs);
    assert_eq!(sh(&c.root, &["count-objects"]), objects, "nothing of the person's is put in the repository");
    assert_eq!(sh(&c.root, &["stash", "list"]), "");
    assert!(c.has("ran").is_none());
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn what_was_put_back_is_taken_back_by_a_rewind() {
    let c = Case::new();
    c.put("new.txt", "mine\n");
    let t = c.tree();
    write(&t.top().join("a.txt"), "whole\n");
    write(&t.top().join("deep/er/c.txt"), "c\n");
    std::fs::remove_file(t.top().join("src/b.txt")).expect("remove");
    std::fs::remove_file(t.top().join("new.txt")).expect("remove");
    let put = c.put_back(t);
    assert_eq!(put.files.len(), 4);
    assert_eq!(put.deleted, [PathBuf::from("new.txt"), "src/b.txt".into()]);
    assert_eq!((c.has("a.txt").as_deref(), c.has("deep/er/c.txt").as_deref()), (Some("whole\n"), Some("c\n")));
    assert!(!c.root.join("src").exists() && c.has("new.txt").is_none(), "an empty folder goes with its last file");
    let r = c.kept.rewind(1);
    assert!(r.failed.is_empty() && r.kept.is_empty(), "{r:?}");
    assert_eq!((c.has("a.txt"), c.has("deep/er/c.txt")), (Some(lines(&[])), None));
    assert_eq!((c.has("src/b.txt").as_deref(), c.has("new.txt").as_deref()), (Some("b\n"), Some("mine\n")));
}

#[test]
fn two_at_once_are_both_put_back_and_their_changes_of_one_file_joined() {
    let c = Case::new();
    let (one, two) = (c.tree(), c.tree());
    write(&one.top().join("a.txt"), &lines(&[(1, "one")]));
    write(&one.top().join("one.txt"), "1\n");
    write(&two.top().join("a.txt"), &lines(&[(9, "two")]));
    write(&two.top().join("two.txt"), "2\n");
    assert!(c.put_back(one).joined.is_empty());
    assert_eq!(c.put_back(two).joined, [PathBuf::from("a.txt")]);
    assert_eq!(c.has("a.txt"), Some(lines(&[(1, "one"), (9, "two")])));
    assert!(c.has("one.txt").is_some() && c.has("two.txt").is_some());
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn a_change_that_meets_another_agents_writes_nothing_and_keeps_the_worktree() {
    let c = Case::new();
    let (one, two) = (c.tree(), c.tree());
    write(&one.top().join("a.txt"), &lines(&[(5, "one")]));
    write(&two.top().join("a.txt"), &lines(&[(5, "two")]));
    write(&two.top().join("two.txt"), "2\n");
    let top = two.top().to_path_buf();
    c.put_back(one);
    let why = c.why_kept(two);
    assert!(why.contains("a.txt was changed by another agent in the same place"), "{why}");
    assert_eq!((c.has("a.txt"), c.has("two.txt")), (Some(lines(&[(5, "one")])), None));
    assert_eq!(std::fs::read_to_string(top.join("two.txt")).expect("kept"), "2\n");
    let all = left::list(&c.under);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].holds, Holds::Files(vec!["a.txt".into(), "two.txt".into()]));
    assert!(all[0].kept.is_some() && !all[0].at_work);
    assert!(left::sweep(&c.under, &c.root).is_empty(), "one kept for the person is not looked at again");
    assert!(left::remove(&c.under, &top, false).expect_err("held").contains("as they are there: 2"));
    left::remove(&c.under, &top, true).expect("removed");
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn a_file_the_person_changed_meanwhile_stops_it_though_the_changes_do_not_meet() {
    let c = Case::new();
    let t = c.tree();
    write(&t.top().join("a.txt"), &lines(&[(1, "agent")]));
    write(&t.top().join("src/b.txt"), "agent\n");
    c.put("a.txt", &lines(&[(9, "person")]));
    let why = c.why_kept(t);
    assert_eq!(why, "a.txt was changed in the folder meanwhile");
    assert_eq!((c.has("a.txt"), c.has("src/b.txt").as_deref()), (Some(lines(&[(9, "person")])), Some("b\n")));
}

#[test]
fn a_file_the_person_changed_that_it_did_not_touch_stops_nothing() {
    let c = Case::new();
    let t = c.tree();
    write(&t.top().join("src/b.txt"), "agent\n");
    c.put("a.txt", "person\n");
    c.put_back(t);
    assert_eq!((c.has("a.txt").as_deref(), c.has("src/b.txt").as_deref()), (Some("person\n"), Some("agent\n")));
}

#[test]
fn a_file_where_a_folder_was_and_a_folder_where_a_file_was_are_put_back() {
    let c = Case::new();
    let t = c.tree();
    std::fs::remove_dir_all(t.top().join("src")).expect("remove");
    write(&t.top().join("src"), "a file now\n");
    std::fs::remove_file(t.top().join("a.txt")).expect("remove");
    write(&t.top().join("a.txt/in.txt"), "a folder now\n");
    c.put_back(t);
    assert_eq!(
        (c.has("src").as_deref(), c.has("a.txt/in.txt").as_deref()),
        (Some("a file now\n"), Some("a folder now\n"))
    );
}

#[test]
fn a_file_that_cannot_be_written_takes_back_those_that_were() {
    let c = Case::new();
    let t = c.tree();
    std::fs::remove_dir_all(t.top().join("src")).expect("remove");
    write(&t.top().join("src"), "a file now\n");
    write(&t.top().join("a.txt"), "agent\n");
    // A file git ignores is in the folder that would have to go.
    c.put(".git/info/exclude", "*.log\n");
    c.put("src/run.log", "mine\n");
    let why = c.why_kept(t);
    assert!(why.starts_with("src was changed in the folder at this moment"), "{why}");
    assert_eq!((c.has("a.txt"), c.has("src/b.txt").as_deref()), (Some(lines(&[])), Some("b\n")));
    assert_eq!(c.has("src/run.log").as_deref(), Some("mine\n"));
}

#[test]
fn bytes_that_are_no_text_and_line_ends_come_back_as_they_were_written() {
    let c = Case::new();
    sh(&c.root, &["config", "core.autocrlf", "true"]);
    let bytes: Vec<u8> = (0..=255).chain([0, 13, 10, 13]).collect();
    std::fs::write(c.root.join("crlf.txt"), "one\r\ntwo\r\n").expect("write");
    let t = c.tree();
    assert_eq!(std::fs::read(t.top().join("crlf.txt")).expect("read"), b"one\r\ntwo\r\n");
    std::fs::write(t.top().join("x.bin"), &bytes).expect("write");
    std::fs::write(t.top().join("crlf.txt"), "one\r\n2\r\n").expect("write");
    assert_eq!(c.put_back(t).files.len(), 2);
    assert_eq!(std::fs::read(c.root.join("x.bin")).expect("read"), bytes);
    assert_eq!(c.has("crlf.txt").as_deref(), Some("one\r\n2\r\n"));
}

#[test]
fn an_ignored_file_comes_back_only_when_its_tools_wrote_it() {
    let c = Case::new();
    let t = c.tree();
    write(&t.top().join("built/by a command"), "x\n");
    let named = t.top().join("built/named");
    t.wrote.before_write(&named, &Owner::Turn(1));
    write(&named, "y\n");
    t.wrote.wrote(&named);
    assert_eq!(c.put_back(t).files, [PathBuf::from("built/named")]);
    assert_eq!((c.has("built/by a command"), c.has("built/named").as_deref()), (None, Some("y\n")));
}

/// One that git ignores, made part of what it began with, is marked, taken back and put back as any other.
#[test]
fn an_ignored_file_it_is_given_is_as_any_other_of_it() {
    let c = Case::new();
    write(&c.root.join("built/lock"), "1\n");
    let mut t = c.tree();
    let at = t.top().join("built/lock");
    assert!(!at.exists());
    t.also(&c.root, &["built/lock"]).expect("given");
    assert!(t.changed(None).expect("changed").is_empty());
    let mark = t.mark().expect("mark");
    write(&at, "2\n");
    t.back_to(&mark).expect("back");
    assert_eq!(std::fs::read_to_string(&at).expect("read"), "1\n");
    write(&at, "3\n");
    assert_eq!(c.put_back(t).files, [PathBuf::from("built/lock")]);
    assert_eq!(c.has("built/lock").as_deref(), Some("3\n"));
}

#[test]
fn what_it_committed_is_put_back_not_committed_and_said() {
    let c = Case::new();
    let head = sh(&c.root, &["rev-parse", "HEAD"]);
    let t = c.tree();
    write(&t.top().join("src/b.txt"), "agent\n");
    sh(t.top(), &["commit", "-qam", "its own"]);
    let put = c.put_back(t);
    assert!(put.notes[0].contains("It committed in its worktree") && put.notes[0].contains("on no branch"), "{put:?}");
    assert_eq!(c.has("src/b.txt").as_deref(), Some("agent\n"));
    assert_eq!(sh(&c.root, &["rev-parse", "HEAD"]), head);
}

#[test]
fn a_repository_made_in_it_keeps_it() {
    let c = Case::new();
    let t = c.tree();
    std::fs::create_dir(t.top().join("inner")).expect("mkdir");
    sh(&t.top().join("inner"), &["init", "-q"]);
    write(&t.top().join("inner/x"), "x\n");
    let why = c.why_kept(t);
    assert!(why.contains("inner is a repository of its own"), "{why}");
}

#[test]
fn a_folder_that_can_have_none_says_why() {
    let c = Case::new();
    let no = |l: &Limits| c.made(l).err().expect("no worktree");
    let few = Limits { files: 2, ..Limits::default() };
    assert!(no(&few).contains("3 files, more than the 2"), "{}", no(&few));
    let small = Limits { bytes: 10, ..Limits::default() };
    assert!(no(&small).contains("more than"), "{}", no(&small));
    let full = Limits { room: Arc::new(|_| Some(1 << 20)), ..Limits::default() };
    assert!(no(&full).contains("the disk has 1 MB free"), "{}", no(&full));
    assert_eq!(c.count(), (0, 0), "nothing is left of the attempts");

    let all = Limits::default();
    sh(&c.root, &["config", "core.sparseCheckout", "true"]);
    assert!(no(&all).contains("sparse checkout"));
    sh(&c.root, &["config", "--unset", "core.sparseCheckout"]);

    // A submodule as git records one, checked out.
    let head = sh(&c.root, &["rev-parse", "HEAD"]);
    std::fs::create_dir_all(c.root.join("sub")).expect("mkdir");
    sh(&c.root, &["update-index", "--add", "--cacheinfo", &format!("160000,{},sub", head.trim())]);
    drop(c.tree());
    sh(&c.root.join("sub"), &["init", "-q"]);
    assert!(no(&all).contains("submodules checked out (sub)"), "{}", no(&all));

    let empty = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(empty.path()).expect("canon");
    let make = || Tree::make(&root, &c.under, "w", &all, Arc::new(|_| {}), &|| false).err().expect("no worktree");
    assert_eq!(make(), "this folder is not in a git repository");
    sh(&root, &["init", "-q"]);
    assert_eq!(make(), "the repository has no commit yet");
}

#[test]
fn a_stop_while_it_is_made_leaves_nothing() {
    let c = Case::new();
    let made = Tree::make(&c.root, &c.under, "w", &Limits::default(), Arc::new(|_| {}), &|| true);
    assert_eq!(made.err().as_deref(), Some("it was stopped"));
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn one_left_with_nothing_changed_goes_and_one_with_a_change_stays() {
    let c = Case::new();
    assert_eq!(c.tree().leave("stopped"), None);
    assert_eq!(c.count(), (0, 0));
    let t = c.tree();
    write(&t.top().join("a.txt"), "agent\n");
    let top = t.top().display().to_string();
    let said = t.leave("stopped").expect("kept");
    assert!(said.contains(&top) && said.contains("1 changed file."), "{said}");
    assert_eq!(c.count(), (1, 1));
    // Once the folder holds the same, nothing is lost with it.
    c.put("a.txt", "agent\n");
    assert_eq!(left::list(&c.under)[0].holds, Holds::Nothing);
    left::remove(&c.under, Path::new(&top), false).expect("removed");
    assert_eq!(c.count(), (0, 0));
}

#[cfg(windows)]
#[test]
fn a_whole_path_as_git_says_it_keeps_its_drive() {
    assert_eq!(git::path_of(b"C:/Users/me/proj"), Path::new(r"C:\Users\me\proj"));
    assert_eq!(git::path_of(b"//server/share/proj"), Path::new(r"\\server\share\proj"));
    assert_eq!(git::path_of(b"src/a.rs"), Path::new(r"src\a.rs"));
}

#[test]
fn a_repository_that_links_worktrees_by_relative_paths_keeps_nothing_of_one_that_went() {
    let c = Case::new();
    sh(&c.root, &["config", "worktree.useRelativePaths", "true"]);
    c.tree().leave("done");
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn what_is_known_of_a_worktree_never_leads_a_removal_elsewhere() {
    // A command may write in the caches, so also what is kept of a worktree there.
    let c = Case::new();
    let t = c.tree();
    let (own, top) = (t.own.clone(), t.top().to_path_buf());
    let whole = t.info.clone();
    crash(t);
    let other = crash(c.tree());
    write(&other.join("a.txt"), "agent\n");
    let up = Info { tree: own.join(".."), made: false, kept: None, ..whole.clone() };
    up.write(&own).expect("write");
    left::sweep(&c.under, &c.root);
    let _ = left::remove(&c.under, &own, true);
    assert!(other.join("a.txt").exists() && top.exists(), "all of them went");
    // The person's own git folder, made to look like a worktree's.
    write(&c.root.join(".git/gitdir"), &top.join(".git").display().to_string());
    Info { git_dir: c.root.join(".git"), made: false, ..whole }.write(&own).expect("write");
    left::remove(&c.under, &top, true).expect("removed");
    assert!(c.root.join(".git/HEAD").exists() && !top.exists());
}

#[test]
fn files_too_large_to_hold_are_not_put_back_also_when_they_were_removed() {
    let c = Case::new();
    c.put("large.txt", &"x".repeat(5_000));
    let t = c.tree();
    std::fs::remove_file(t.top().join("large.txt")).expect("remove");
    let why = t.plan(&t.changes().expect("changes"), &c.kept, 4_000).err().expect("too large");
    assert!(why[0].contains("more than the"), "{why:?}");
    assert!(t.plan(&t.changes().expect("changes"), &c.kept, 6_000).is_ok());
}

#[test]
fn the_other_worktrees_are_not_copied_where_they_are_kept_inside_the_folder() {
    let mut c = Case::new();
    c.under = c.root.join("home/worktrees");
    let one = c.tree();
    let two = c.tree();
    assert!(one.top().exists() && !two.top().join("home").exists());
    write(&two.top().join("a.txt"), "agent\n");
    assert_eq!(c.put_back(two).files, [PathBuf::from("a.txt")]);
}

#[test]
fn one_that_is_kept_is_free_at_once_though_a_program_starting_then_still_holds_its_files() {
    let c = Case::new();
    let t = c.tree();
    // What a program has of this one's open files between its start and its first own step.
    let _held = t.alive.as_ref().expect("held").try_clone().expect("cloned");
    write(&t.top().join("a.txt"), "agent\n");
    t.leave("stopped");
    assert!(!left::list(&c.under)[0].at_work);
}

/// What a crash leaves: the folder as it is, with nobody holding it.
fn crash(mut t: Tree) -> PathBuf {
    t.ended = true;
    t.let_go();
    t.top().to_path_buf()
}

#[test]
fn a_crashs_worktrees_go_when_empty_or_put_back_and_the_others_are_said_once() {
    let c = Case::new();
    crash(c.tree());
    let same = c.tree();
    write(&same.top().join("src/b.txt"), "agent\n");
    crash(same);
    c.put("src/b.txt", "agent\n");
    let built = c.tree();
    write(&built.top().join("built/x"), "x\n");
    let built = crash(built);
    let changed = c.tree();
    write(&changed.top().join("a.txt"), "agent\n");
    let changed = crash(changed);
    let at_work = c.tree();
    let said = left::sweep(&c.under, &c.root);
    assert_eq!(said.len(), 2, "{said:?}");
    for t in [&built, &changed] {
        assert!(said.iter().any(|s| s.contains(&t.display().to_string())), "{said:?}");
    }
    assert_eq!(c.count(), (3, 3), "the empty one and the one put back are gone");
    assert!(left::sweep(&c.under, &c.root).is_empty());
    assert!(at_work.top().join("a.txt").exists());
    let of = |p: &Path| left::list(&c.under).into_iter().find(|l| l.tree == p).expect("listed");
    assert!(of(at_work.top()).at_work);
    assert!(left::remove(&c.under, at_work.top(), true).is_err(), "never while it is used");
    assert_eq!(of(&built).holds, Holds::Ignored);
    // Another repository's are left alone.
    assert!(left::sweep(&c.under, Path::new("/elsewhere")).is_empty());
    at_work.leave("done");
    for t in [built, changed] {
        left::remove(&c.under, &t, true).expect("removed");
    }
    assert_eq!(c.count(), (0, 0));
}

#[test]
fn the_index_and_the_folder_of_a_worktree_are_enough_for_another_worktree() {
    // The folder may be a linked worktree itself.
    let c = Case::new();
    let linked = c.root.parent().expect("parent").join("linked");
    // As git takes a path: not Windows' verbatim form.
    let plain = crate::code_mode::plain(linked.clone());
    sh(&c.root, &["worktree", "add", "-q", "--detach", &plain.to_string_lossy()]);
    write(&linked.join("a.txt"), "there\n");
    let make = Tree::make(&linked, &c.under, "w", &Limits::default(), Arc::new(|_| {}), &|| false);
    let t = make.expect("a worktree");
    assert_eq!(std::fs::read_to_string(t.top().join("a.txt")).expect("read"), "there\n");
    write(&t.top().join("a.txt"), "agent\n");
    c.put_back(t);
    assert_eq!(std::fs::read_to_string(linked.join("a.txt")).expect("read"), "agent\n");
    assert_eq!(c.has("a.txt"), Some(lines(&[])), "the other one is not touched");
}

#[cfg(unix)]
mod on_unix {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[test]
    fn links_and_the_right_to_run_a_file_are_kept() {
        let c = Case::new();
        symlink("a.txt", c.root.join("link")).expect("link");
        symlink("nowhere", c.root.join("dangling")).expect("link");
        c.put("run.sh", "#!/bin/sh\n");
        let mode = |p: &Path| std::fs::metadata(p).expect("there").permissions().mode() & 0o777;
        let set = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("mode");
        set(&c.root.join("run.sh"), 0o644);
        set(&c.root.join("a.txt"), 0o600);
        let t = c.tree();
        let leads = |p: PathBuf| std::fs::read_link(p).expect("a link");
        assert_eq!(leads(t.top().join("link")), Path::new("a.txt"));
        assert_eq!(leads(t.top().join("dangling")), Path::new("nowhere"));
        set(&t.top().join("run.sh"), 0o755);
        write(&t.top().join("a.txt"), "agent\n");
        std::fs::remove_file(t.top().join("dangling")).expect("remove");
        symlink("src/b.txt", t.top().join("dangling")).expect("link");
        let put = c.put_back(t);
        assert_eq!(put.files.len(), 3, "{put:?}");
        assert!(put.notes.iter().any(|n| n.starts_with("dangling is a link")), "{put:?}");
        assert_eq!(leads(c.root.join("dangling")), Path::new("src/b.txt"));
        assert_eq!(mode(&c.root.join("run.sh")), 0o755);
        assert_eq!(mode(&c.root.join("a.txt")), 0o600, "a file written over keeps who may read it");
    }

    #[test]
    fn a_link_put_in_a_folders_place_meanwhile_leads_no_write_out() {
        let c = Case::new();
        let away = tempfile::tempdir().expect("temp");
        let t = c.tree();
        write(&t.top().join("src/new.txt"), "agent\n");
        std::fs::remove_dir_all(c.root.join("src")).expect("remove");
        symlink(away.path(), c.root.join("src")).expect("link");
        let why = c.why_kept(t);
        assert!(why.contains("a link or a file is in a folder's place"), "{why}");
        assert_eq!(away.path().read_dir().expect("read").count(), 0);
    }

    #[test]
    fn names_that_are_hard_to_write_down_come_through() {
        let c = Case::new();
        for name in ["with \"quotes\"", "a\nline", " spaces ", "ünï", "\"first", "back\\slash"] {
            c.put(name, "was\n");
        }
        let t = c.tree();
        write(&t.top().join("a\nline"), "agent\n");
        write(&t.top().join("\"first"), "agent\n");
        assert_eq!(c.put_back(t).files.len(), 2);
        assert_eq!((c.has("a\nline").as_deref(), c.has("\"first").as_deref()), (Some("agent\n"), Some("agent\n")));
    }

    #[test]
    fn a_turn_dropped_while_it_worked_removes_an_empty_one_and_says_where_another_is() {
        let c = Case::new();
        drop(c.tree());
        let t = c.tree();
        write(&t.top().join("a.txt"), "agent\n");
        let top = t.top().display().to_string();
        drop(t);
        // Each is looked at on a thread of its own.
        for _ in 0..600 {
            if c.said.lock().expect("said").len() == 1 && c.count() == (1, 1) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(c.count(), (1, 1));
        assert!(c.said.lock().expect("said")[0].contains(&top));
    }
}
