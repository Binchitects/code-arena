//! What starts a schedule besides its time: a file that changed inside a glob, a new commit or tag in its folder,
//! another schedule that ended, or a signal given by hand (`code-arena schedule trigger NAME`).
//!
//! A trigger is written as a word: `files:src/**/*.rs`, `git:commit`, `git:tag`, `after:NAME`, `signal`, or
//! `issue:LABEL`, which has a look of its own (`issues.rs`: it asks the forge, and remembers issues). They are
//! looked at when the schedules are looked at (the IDE's look each minute while it is open, the system's timer every
//! 5 minutes otherwise), so one that is met is met at the next look, not at once. What each trigger last saw is kept
//! in `schedules/NAME.seen`; the first look only records it (what was there before the schedule was made does not
//! start it), and a trigger met starts one run however many changes came since the look.
//!
//! A file counts as changed when its modified time or size differs; the run must have been quiet for
//! [`QUIET`] seconds (a file being saved is not read half written). Files the folder's `.gitignore` leaves out and the
//! `.git` folder are not looked at, and at most [`MOST_FILES`] files are. What a schedule's own run changed does not
//! start it again: the files are looked at again when its run ends.
//!
//! Signals are files too: `schedules/NAME.signal`, written by `schedule trigger NAME` and taken away when the run
//! it started begins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// How many files a glob trigger looks at, at most.
pub const MOST_FILES: usize = 20_000;

/// A changed file must have been left alone this many seconds before it counts (a save in progress).
pub const QUIET: i64 = 5;

/// How many triggers a schedule may have.
pub const MOST: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    /// A file inside the glob (relative to the folder) changed.
    Files(String),
    /// A new commit on the folder's current head.
    Commit,
    /// A tag that was not there before.
    Tag,
    /// Another schedule ended a run.
    After(String),
    /// `code-arena schedule trigger NAME`.
    Signal,
    /// A file the person's own CI (a script, a hook, a runner on this machine) writes when a build ends changed: its
    /// content, size or time differs from the look before and it has been quiet for [`QUIET`] seconds. A path
    /// inside the schedule's folder, or an absolute one. Nothing is fetched, and no token is used.
    Ci(String),
    /// An open issue with this label, on the forge of the folder's remote.
    Issue(String),
}

impl Trigger {
    /// Reads a trigger word; why not when it is not one.
    pub fn parse(text: &str) -> Result<Trigger, String> {
        let t = text.trim();
        match t.split_once(':') {
            Some(("files", g)) if !g.trim().is_empty() => {
                globset::Glob::new(g.trim()).map_err(|e| format!("the glob {g:?} is not one ({e})"))?;
                Ok(Trigger::Files(g.trim().to_string()))
            }
            Some(("git", "commit")) => Ok(Trigger::Commit),
            Some(("git", "tag")) => Ok(Trigger::Tag),
            Some(("after", n)) if !n.trim().is_empty() => Ok(Trigger::After(n.trim().to_string())),
            Some(("ci", p)) if !p.trim().is_empty() => {
                let p = p.trim();
                if Path::new(p).components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                    return Err("the CI result file has no .. in its path: name it from the folder, or in full".into());
                }
                Ok(Trigger::Ci(p.to_string()))
            }
            Some(("issue", l)) => super::issues::label(l).map(Trigger::Issue),
            None if t == "signal" => Ok(Trigger::Signal),
            _ => Err(format!(
                "a trigger is files:GLOB, git:commit, git:tag, after:SCHEDULE, ci:FILE, issue:LABEL or signal, not {text:?}"
            )),
        }
    }

    pub fn words(&self) -> String {
        match self {
            Trigger::Files(g) => format!("a file in {g} changes"),
            Trigger::Commit => "a new commit".into(),
            Trigger::Tag => "a new tag".into(),
            Trigger::After(n) => format!("{n} ends a run"),
            Trigger::Signal => "it is signalled".into(),
            Trigger::Ci(p) => format!("the CI result file {p} changes"),
            Trigger::Issue(l) => format!("an open issue gets the label {l}"),
        }
    }
}

/// What the triggers last saw, kept in `schedules/NAME.seen`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// Each glob's fingerprint of the files it names.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub head: Option<String>,
    /// The tags there were, one per line.
    #[serde(default)]
    pub tags: Option<String>,
    /// The newest run of each schedule it follows that was seen to end.
    #[serde(default)]
    pub after: BTreeMap<String, String>,
    /// Each CI result file's fingerprint (its content, size and time), or `-` while it is not there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ci: BTreeMap<String, String>,
}

fn seen_file(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(format!("{name}.seen"))
}

fn signal_file(config: &Path, name: &str) -> PathBuf {
    config.join("schedules").join(format!("{name}.signal"))
}

/// Leaves a signal for the schedule: its `signal` trigger is met at the next look.
pub fn signal(config: &Path, name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(config.join("schedules"))?;
    std::fs::write(signal_file(config, name), "")
}

fn read_seen(config: &Path, name: &str) -> Option<Seen> {
    serde_json::from_slice(&std::fs::read(seen_file(config, name)).ok()?).ok()
}

fn write_seen(config: &Path, name: &str, seen: &Seen) {
    let _ = std::fs::create_dir_all(config.join("schedules"));
    let text = serde_json::to_vec(seen).unwrap_or_default();
    let _ = std::fs::write(seen_file(config, name), text);
}

/// What was kept (what was seen, a signal left) before the schedule was added belongs to one of the name that was
/// removed: it is let go.
fn retire_old(config: &Path, s: &super::Schedule) {
    for f in [seen_file(config, &s.name), signal_file(config, &s.name)] {
        let older = std::fs::metadata(&f)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| (d.as_secs() as i64) < s.added);
        if older {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Forgets what was seen (a schedule removed or added again).
#[cfg(test)]
pub fn forget(config: &Path, name: &str) {
    let _ = std::fs::remove_file(seen_file(config, name));
    let _ = std::fs::remove_file(signal_file(config, name));
}

fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A fingerprint of the files the glob names inside `folder`, and when the newest of them was changed (seconds since
/// 1970): what each file is called, its modified time and its size, hashed. None when the folder cannot be read.
pub fn fingerprint(folder: &Path, glob: &str) -> Option<(String, i64)> {
    let matcher = globset::Glob::new(glob).ok()?.compile_matcher();
    let mut files: Vec<(String, u64, u64)> = Vec::new();
    let mut newest = 0;
    let walk = ignore::WalkBuilder::new(folder).hidden(false).filter_entry(|e| e.file_name() != ".git").build();
    let mut looked = 0;
    for entry in walk.flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        looked += 1;
        if looked > MOST_FILES {
            break;
        }
        let Ok(rel) = entry.path().strip_prefix(folder) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !matcher.is_match(&rel) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let mtime = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok());
        newest = newest.max(mtime.map_or(0, |d| d.as_secs() as i64));
        files.push((rel, mtime.map_or(0, |d| d.as_nanos() as u64), meta.len()));
    }
    files.sort();
    let mut h = Sha256::new();
    for (p, m, l) in &files {
        h.update(format!("{p}\0{m}\0{l}\n"));
    }
    Some((h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect(), newest))
}

/// A fingerprint of a CI result file, and when it was last changed: its size, its time and its first 64 KB, hashed. `-`
/// (and 0) while it is not there or cannot be read, so that its appearing is a change.
pub fn ci_fingerprint(folder: &Path, file: &str) -> (String, i64) {
    use std::io::Read as _;
    let path = if Path::new(file).is_absolute() { PathBuf::from(file) } else { folder.join(file) };
    let Ok(mut f) = std::fs::File::open(&path) else { return ("-".into(), 0) };
    let Ok(meta) = f.metadata() else { return ("-".into(), 0) };
    if !meta.is_file() {
        return ("-".into(), 0);
    }
    let mtime = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok());
    let mut head = Vec::new();
    let _ = f.by_ref().take(64 * 1024).read_to_end(&mut head);
    let mut h = Sha256::new();
    h.update(format!("{}\0{}\n", mtime.map_or(0, |d| d.as_nanos() as u64), meta.len()));
    h.update(&head);
    (h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect(), mtime.map_or(0, |d| d.as_secs() as i64))
}

/// What the triggers see now, and which of them are met against what was seen before: the words of the first, none
/// when nothing is met. `now` is when it is looked. With nothing seen before (the first look) the new state is
/// returned and none is met.
pub fn look(
    triggers: &[Trigger],
    folder: &Path,
    name: &str,
    config: &Path,
    before: Option<&Seen>,
    now: i64,
) -> (Seen, Option<String>) {
    let mut seen = Seen::default();
    let mut met: Option<String> = None;
    let mut hold = |why: String| {
        met.get_or_insert(why);
    };
    for t in triggers {
        match t {
            Trigger::Files(g) => {
                let Some((fp, newest)) = fingerprint(folder, g) else { continue };
                let old = before.and_then(|b| b.files.get(g));
                // Changed, but not yet left alone: the old fingerprint is kept so that it is met at a later look.
                let settled = now - newest >= QUIET;
                match old {
                    Some(old) if *old != fp && settled => hold(format!("a file in {g} changed")),
                    Some(old) if *old != fp => {
                        seen.files.insert(g.clone(), old.clone());
                        continue;
                    }
                    _ => {}
                }
                seen.files.insert(g.clone(), fp);
            }
            Trigger::Commit => {
                if let Some(head) = git(folder, &["rev-parse", "HEAD"]) {
                    if before.is_some_and(|b| b.head.as_ref().is_some_and(|h| *h != head)) {
                        let short: String = head.chars().take(8).collect();
                        hold(format!("a new commit ({short})"));
                    }
                    seen.head = Some(head);
                }
            }
            Trigger::Tag => {
                if let Some(tags) = git(folder, &["tag", "--list"]) {
                    if let Some(old) = before.and_then(|b| b.tags.as_ref()) {
                        let known: std::collections::BTreeSet<&str> = old.lines().collect();
                        if let Some(new) = tags.lines().find(|t| !known.contains(t)) {
                            hold(format!("a new tag ({new})"));
                        }
                    }
                    seen.tags = Some(tags);
                }
            }
            Trigger::After(other) => {
                let newest = super::runs(config, other)
                    .into_iter()
                    .rfind(|r| matches!(r.outcome, super::Outcome::Ok | super::Outcome::Failed { .. }) && !r.dry)
                    .map(|r| r.id);
                if let Some(id) = newest {
                    let old = before.and_then(|b| b.after.get(other));
                    // A schedule that had no run before the look: its first is a new end.
                    if old.is_some_and(|o| *o != id) || (before.is_some() && old.is_none()) {
                        hold(format!("{other} ended a run"));
                    }
                    seen.after.insert(other.clone(), id);
                } else if let Some(old) = before.and_then(|b| b.after.get(other)) {
                    seen.after.insert(other.clone(), old.clone());
                }
            }
            Trigger::Signal => {
                if signal_file(config, name).exists() {
                    hold("it was signalled".into());
                }
            }
            Trigger::Issue(_) => {}
            Trigger::Ci(file) => {
                let (fp, changed) = ci_fingerprint(folder, file);
                match before.and_then(|b| b.ci.get(file)) {
                    // Gone (a CI that clears its result when a build begins): only recorded; its coming back is the change.
                    Some(old) if *old != fp && fp == "-" => {}
                    // Changed, but not yet left alone: the old fingerprint is kept so that it is met at a later look.
                    Some(old) if *old != fp && now - changed < QUIET => {
                        seen.ci.insert(file.clone(), old.clone());
                        continue;
                    }
                    Some(old) if *old != fp => hold(format!("the CI result file {file} changed")),
                    _ => {}
                }
                seen.ci.insert(file.clone(), fp);
            }
        }
    }
    (seen, met)
}

/// Looks at the schedule's triggers: whether one is met (its words). The first look records what is there and meets
/// nothing. Reads only (the first look aside): [`take`] is what a run that starts from it calls.
pub fn met(config: &Path, s: &super::Schedule, now: i64) -> Option<String> {
    let triggers = parsed(&s.ext.triggers);
    if triggers.is_empty() {
        return None;
    }
    retire_old(config, s);
    let before = read_seen(config, &s.name);
    let (seen, why) = look(&triggers, &s.folder, &s.name, config, before.as_ref(), now);
    if before.is_none() {
        write_seen(config, &s.name, &seen);
        return None;
    }
    why
}

/// The same look, under the schedule's lock, as its run begins: what was seen is kept (so the trigger is spent), the
/// signal is taken away. Its words when a trigger is met still.
pub fn take(config: &Path, s: &super::Schedule, now: i64) -> Option<String> {
    let triggers = parsed(&s.ext.triggers);
    retire_old(config, s);
    let before = read_seen(config, &s.name);
    let (seen, why) = look(&triggers, &s.folder, &s.name, config, before.as_ref(), now);
    let why = why?;
    write_seen(config, &s.name, &seen);
    let _ = std::fs::remove_file(signal_file(config, &s.name));
    Some(why)
}

/// After a run: what it changed is not a trigger. Files and the head are looked at again and kept.
pub fn settle(config: &Path, s: &super::Schedule, now: i64) {
    let triggers = parsed(&s.ext.triggers);
    if triggers.is_empty() {
        return;
    }
    let before = read_seen(config, &s.name);
    let (mut seen, _) = look(&triggers, &s.folder, &s.name, config, None, now);
    if let Some(b) = before {
        // What other schedules' ends were seen stays as it was: only its own run's changes are let go.
        seen.after = b.after;
        if !triggers.iter().any(|t| matches!(t, Trigger::Tag)) {
            seen.tags = b.tags;
        }
    }
    write_seen(config, &s.name, &seen);
}

/// The triggers that can be read (a word a newer program wrote is left out: none is met by it).
pub fn parsed(words: &[String]) -> Vec<Trigger> {
    words.iter().filter_map(|w| Trigger::parse(w).ok()).collect()
}

/// Whether every word is a trigger this program reads.
pub fn checked(words: &[String]) -> Result<(), String> {
    if words.len() > MOST {
        return Err(format!("a schedule has {MOST} triggers at most"));
    }
    words.iter().try_for_each(|w| Trigger::parse(w).map(drop))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("ok")).expect("ok");
        std::fs::write(p, text).expect("ok");
    }

    #[test]
    fn triggers_are_read_and_a_word_that_is_none_is_refused() {
        assert_eq!(Trigger::parse("files:src/**/*.rs"), Ok(Trigger::Files("src/**/*.rs".into())));
        assert_eq!(Trigger::parse("git:commit"), Ok(Trigger::Commit));
        assert_eq!(Trigger::parse("git:tag"), Ok(Trigger::Tag));
        assert_eq!(Trigger::parse("after:nightly"), Ok(Trigger::After("nightly".into())));
        assert_eq!(Trigger::parse(" signal "), Ok(Trigger::Signal));
        assert_eq!(Trigger::parse("issue:type: bug"), Ok(Trigger::Issue("type: bug".into())));
        for bad in
            ["issue:", "issue:a,b", "", "files:", "files:[", "git:push", "after:", "signal:x", "webhook", "every:1h"]
        {
            assert!(Trigger::parse(bad).is_err(), "{bad:?}");
        }
        assert!(checked(&vec!["signal".to_string(); MOST + 1]).is_err());
    }

    #[test]
    fn a_file_in_the_glob_that_changes_is_met_once_it_is_quiet_and_other_files_are_not() {
        let (cfg, dir) = (tempfile::tempdir().expect("ok"), tempfile::tempdir().expect("ok"));
        write(dir.path(), "src/a.rs", "one");
        write(dir.path(), "notes.txt", "one");
        let t = [Trigger::Files("src/**/*.rs".into())];
        let now = chrono::Utc::now().timestamp() + 60;
        let (first, why) = look(&t, dir.path(), "s", cfg.path(), None, now);
        assert_eq!(why, None, "the first look meets nothing");
        write(dir.path(), "notes.txt", "two, longer");
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&first), now).1, None, "outside the glob");
        write(dir.path(), "src/a.rs", "three three");
        let (after, why) = look(&t, dir.path(), "s", cfg.path(), Some(&first), now);
        assert!(why.expect("met").contains("src/**/*.rs"));
        // Still being written (changed a moment ago): not yet met, and the old fingerprint is kept for the next look.
        let (kept, why) = look(&t, dir.path(), "s", cfg.path(), Some(&first), now - 60);
        assert_eq!(why, None);
        assert_eq!(kept.files, first.files);
        // Seen as it is now, nothing more is met.
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&after), now).1, None);
        // A new file in the glob, and one removed, are changes too.
        write(dir.path(), "src/b.rs", "x");
        assert!(look(&t, dir.path(), "s", cfg.path(), Some(&after), now).1.is_some());
    }

    #[test]
    fn files_the_folder_ignores_and_the_git_folder_are_not_looked_at() {
        let dir = tempfile::tempdir().expect("ok");
        write(dir.path(), ".gitignore", "built/\n");
        write(dir.path(), "built/x.rs", "a");
        write(dir.path(), ".git/x.rs", "a");
        write(dir.path(), "x.rs", "a");
        // `ignore` reads .gitignore only inside a git folder; make one.
        let _ = Command::new("git").arg("-C").arg(dir.path()).args(["init", "-q"]).output();
        let (one, _) = fingerprint(dir.path(), "**/*.rs").expect("ok");
        write(dir.path(), "built/x.rs", "bbbb");
        write(dir.path(), ".git/x.rs", "bbbb");
        assert_eq!(fingerprint(dir.path(), "**/*.rs").expect("ok").0, one);
        write(dir.path(), "x.rs", "bbbb");
        assert_ne!(fingerprint(dir.path(), "**/*.rs").expect("ok").0, one);
    }

    fn commit(dir: &Path, msg: &str) -> bool {
        let g = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        g(&["add", "-A"]) && g(&["commit", "-q", "--allow-empty", "-m", msg])
    }

    #[test]
    fn a_new_commit_and_a_new_tag_are_met_and_a_tag_taken_away_is_not() {
        let (cfg, dir) = (tempfile::tempdir().expect("ok"), tempfile::tempdir().expect("ok"));
        if !Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .output()
            .is_ok_and(|o| o.status.success())
            || !commit(dir.path(), "one")
        {
            return;
        }
        let t = [Trigger::Commit, Trigger::Tag];
        let (first, why) = look(&t, dir.path(), "s", cfg.path(), None, 0);
        assert_eq!(why, None);
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&first), 0).1, None, "nothing new");
        assert!(commit(dir.path(), "two"));
        let (second, why) = look(&t, dir.path(), "s", cfg.path(), Some(&first), 0);
        assert!(why.expect("commit").starts_with("a new commit"));
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&second), 0).1, None, "spent once seen");
        let _ = Command::new("git").arg("-C").arg(dir.path()).args(["tag", "v1"]).output();
        let (third, why) = look(&t, dir.path(), "s", cfg.path(), Some(&second), 0);
        assert!(why.expect("tag").contains("v1"));
        let _ = Command::new("git").arg("-C").arg(dir.path()).args(["tag", "-d", "v1"]).output();
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&third), 0).1, None, "a tag removed is no event");
    }

    #[test]
    fn a_signal_is_met_until_a_run_takes_it() {
        let (cfg, dir) = (tempfile::tempdir().expect("ok"), tempfile::tempdir().expect("ok"));
        let t = [Trigger::Signal];
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&Seen::default()), 0).1, None);
        signal(cfg.path(), "s").expect("ok");
        assert!(look(&t, dir.path(), "s", cfg.path(), Some(&Seen::default()), 0).1.is_some());
        assert!(look(&t, dir.path(), "other", cfg.path(), Some(&Seen::default()), 0).1.is_none(), "per schedule");
        forget(cfg.path(), "s");
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&Seen::default()), 0).1, None);
    }

    #[test]
    fn a_ci_result_file_that_changes_is_met_once_quiet_and_its_appearing_counts() {
        let (cfg, dir) = (tempfile::tempdir().expect("ok"), tempfile::tempdir().expect("ok"));
        assert_eq!(Trigger::parse("ci:.ci/result"), Ok(Trigger::Ci(".ci/result".into())));
        assert!(Trigger::parse("ci:").is_err() && Trigger::parse("ci:../x").is_err());
        assert!(Trigger::parse("ci:/var/run/ci-result").is_ok(), "a path in full is allowed");
        let t = [Trigger::Ci(".ci/result".into())];
        let now = chrono::Utc::now().timestamp() + 60;
        let (first, why) = look(&t, dir.path(), "s", cfg.path(), None, now);
        assert_eq!(
            (why, first.ci.get(".ci/result").map(String::as_str)),
            (None, Some("-")),
            "the first look meets nothing"
        );
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&first), now).1, None, "not there still");
        write(dir.path(), ".ci/result", "0\n");
        let (seen, why) = look(&t, dir.path(), "s", cfg.path(), Some(&first), now);
        assert!(why.expect("met").contains(".ci/result"), "its appearing is a change");
        assert_eq!(look(&t, dir.path(), "s", cfg.path(), Some(&seen), now).1, None, "seen as it is, nothing is met");
        // The file taken away (a build that begins) is not met; what it is written again is.
        std::fs::remove_file(dir.path().join(".ci/result")).expect("removed");
        let (gone, why) = look(&t, dir.path(), "s", cfg.path(), Some(&seen), now);
        assert_eq!((why, gone.ci.get(".ci/result").map(String::as_str)), (None, Some("-")), "gone is only recorded");
        write(dir.path(), ".ci/result", "0\n");
        assert!(look(&t, dir.path(), "s", cfg.path(), Some(&gone), now).1.is_some(), "its coming back is a change");
        write(dir.path(), ".ci/result", "1 and more\n");
        let (kept, why) = look(&t, dir.path(), "s", cfg.path(), Some(&seen), now - 60);
        assert_eq!((why, kept.ci), (None, seen.ci.clone()), "still being written: kept for a later look");
        assert!(look(&t, dir.path(), "s", cfg.path(), Some(&seen), now).1.is_some(), "a change of its content");
        // A path in full, outside the folder, is looked at too.
        let other = tempfile::tempdir().expect("ok");
        write(other.path(), "r", "a");
        let full = other.path().join("r").to_string_lossy().into_owned();
        let t = [Trigger::Ci(full)];
        let (first, _) = look(&t, dir.path(), "s", cfg.path(), None, now);
        write(other.path(), "r", "bb");
        assert!(look(&t, dir.path(), "s", cfg.path(), Some(&first), now).1.is_some());
    }
}
