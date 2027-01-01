//! Compacting the memory files on this machine: the lines of `memory.md` (the person's) and the project's file in the
//! data folder. Exact repeats are dropped, near repeats are merged into one line that says what both said, and long
//! lines are named as candidates for a summary (which a model writes; this module never asks one).
//!
//! Everything here is plain: the plan ([`plan`]) reads the files and changes nothing; [`apply`] makes a backup of every
//! file it may touch first and then writes; [`undo`] puts the backup back byte for byte. A merged line's sources are
//! kept in `<data>/memory/provenance.json` (their ids, words and days), which is in the backup too.
//!
//! Lines have no day of their own, so a line's age is not used; its length is.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use ca_core::tidy::{Change, Kind, Plan, alike, backup, clusters, merged_text, normal, restore, tokens};
use serde::{Deserialize, Serialize};

use crate::local::{Files, id_of};

/// The label a memory backup has (and the start of its id).
pub const LABEL: &str = "memory";

/// Which files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Person,
    Project,
}

impl Scope {
    /// `all`, `person` or `project`; `None` for anything else.
    pub fn parse(s: &str) -> Option<Scope> {
        match s.trim() {
            "" | "all" => Some(Scope::All),
            "person" => Some(Scope::Person),
            "project" => Some(Scope::Project),
            _ => None,
        }
    }
}

/// What the plan looks for.
#[derive(Debug, Clone)]
pub struct Options {
    pub scope: Scope,
    /// How alike two lines must be to be merged (0 to 1).
    pub near: f64,
    /// A line longer than this many characters is a candidate for a summary.
    pub long_chars: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { scope: Scope::All, near: 0.75, long_chars: 400 }
    }
}

/// A line of a memory file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// `L:<8 hex>`; the second line with the same words in the same scope is `L:<8 hex>#2`.
    pub id: String,
    pub person: bool,
    pub text: String,
    pub file: PathBuf,
    /// Its place among the file's lines (0-based, of every line of the file).
    pub at: usize,
}

fn files_of(files: &Files, scope: Scope) -> Vec<(bool, PathBuf)> {
    let mut v = Vec::new();
    if scope != Scope::Project {
        v.push((true, files.person.clone()));
        if let Some(h) = &files.home {
            v.push((true, h.clone()));
        }
    }
    if scope != Scope::Person {
        v.push((false, files.project.clone()));
    }
    v
}

fn bullet(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix("- ").map(str::trim).filter(|t| !t.is_empty())
}

/// The lines of the files in `scope`, in the order they are read.
pub fn lines(files: &Files, scope: Scope) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut seen: BTreeMap<(bool, String), usize> = BTreeMap::new();
    for (person, path) in files_of(files, scope) {
        let Ok(body) = std::fs::read_to_string(&path) else { continue };
        for (at, l) in body.split('\n').enumerate() {
            let Some(text) = bullet(l) else { continue };
            let hex = id_of(text);
            let n = seen.entry((person, hex.clone())).or_insert(0);
            *n += 1;
            let id = if *n == 1 { format!("L:{hex}") } else { format!("L:{hex}#{n}") };
            out.push(Line { id, person, text: text.to_string(), file: path.clone(), at });
        }
    }
    out
}

/// What to do with the lines of `files`, and nothing done.
pub fn plan(files: &Files, o: &Options) -> Plan {
    plan_lines(&lines(files, o.scope), o)
}

/// [`plan`] on lines already read.
pub fn plan_lines(all: &[Line], o: &Options) -> Plan {
    let mut plan = Plan { before: all.iter().map(|l| tokens(&l.text)).sum(), ..Plan::default() };
    let mut taken = vec![false; all.len()];
    // Exact repeats (the same words, whatever the case, spacing or punctuation) within a scope: the first stays.
    for scope in [true, false] {
        let mut first: BTreeMap<String, usize> = BTreeMap::new();
        let mut drops: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, l) in all.iter().enumerate().filter(|(_, l)| l.person == scope) {
            let key = normal(&l.text);
            match first.get(&key) {
                Some(&f) => {
                    drops.entry(f).or_default().push(i);
                    taken[i] = true;
                }
                None => {
                    first.insert(key, i);
                }
            }
        }
        for (keep, dups) in drops {
            taken[keep] = true;
            let saves = dups.iter().map(|&i| tokens(&all[i].text)).sum();
            plan.changes.push(Change {
                kind: Kind::Drop,
                ids: dups.iter().map(|&i| all[i].id.clone()).collect(),
                keep: Some(all[keep].id.clone()),
                into: None,
                reason: format!("says the same as {}", all[keep].id),
                saves,
            });
        }
    }
    // Near repeats among the rest.
    let rest: Vec<usize> = (0..all.len()).filter(|&i| !taken[i]).collect();
    let texts: Vec<&str> = rest.iter().map(|&i| all[i].text.as_str()).collect();
    for group in clusters(&texts, o.near, &|a, b| all[rest[a]].person == all[rest[b]].person) {
        let members: Vec<usize> = group.iter().map(|&g| rest[g]).collect();
        let sources: Vec<&str> = members.iter().map(|&i| all[i].text.as_str()).collect();
        let into = merged_text(&sources);
        let before: u64 = sources.iter().map(|t| tokens(t)).sum();
        let lowest = members.iter().map(|&i| alike(&all[members[0]].text, &all[i].text)).fold(1.0, f64::min);
        for &i in &members {
            taken[i] = true;
        }
        plan.changes.push(Change {
            kind: Kind::Merge,
            ids: members.iter().map(|&i| all[i].id.clone()).collect(),
            keep: None,
            saves: before.saturating_sub(tokens(&into)),
            into: Some(into),
            reason: format!("{} lines about the same thing (alike at least {:.0}%)", members.len(), lowest * 100.0),
        });
    }
    // Long lines, for a model to shorten.
    for (i, l) in all.iter().enumerate() {
        if !taken[i] && l.text.chars().count() > o.long_chars {
            plan.changes.push(Change {
                kind: Kind::Summarise,
                ids: vec![l.id.clone()],
                keep: None,
                into: None,
                reason: format!(
                    "{} characters: a summary would be shorter (a model writes it)",
                    l.text.chars().count()
                ),
                saves: 0,
            });
        }
    }
    settle(&mut plan);
    plan
}

/// Gives a summary for the change `index` (a `summarise`), when it is shorter than the line; the tokens it saves are
/// counted. Says whether it was taken.
pub fn set_summary(plan: &mut Plan, all: &[Line], index: usize, text: &str) -> bool {
    let text = text.replace(['\n', '\r'], " ").trim().to_string();
    let Some(c) = plan.changes.get_mut(index).filter(|c| c.kind == Kind::Summarise) else { return false };
    let Some(l) = all.iter().find(|l| c.ids.first() == Some(&l.id)) else { return false };
    if text.is_empty() || text.chars().count() >= l.text.chars().count() {
        return false;
    }
    c.saves = tokens(&l.text).saturating_sub(tokens(&text));
    c.into = Some(text);
    settle(plan);
    true
}

/// What the totals say once the changes are known.
pub fn settle(plan: &mut Plan) {
    let saved: u64 = plan.changes.iter().map(|c| c.saves).sum();
    plan.after = plan.before.saturating_sub(saved);
}

/// Where the sources of merged lines are kept.
pub fn provenance_path(data: &Path) -> PathBuf {
    data.join("memory").join("provenance.json")
}

/// Where the backups of memory compaction are kept.
pub fn backups_dir(data: &Path) -> PathBuf {
    data.join("tidy-backups")
}

/// One source of a merged line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub text: String,
    /// The day the source was kept, when it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
}

/// Where a merged or summarised line came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub kind: Kind,
    /// The day it was made.
    pub on: String,
    pub backup: String,
    pub from: Vec<Source>,
}

/// The provenance kept: a line's id (`L:...`) and where it came from.
pub fn read_provenance(data: &Path) -> BTreeMap<String, Provenance> {
    std::fs::read_to_string(provenance_path(data)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// What `apply` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub backup: String,
    pub applied: usize,
    /// Changes left alone: a summary not written, a line that changed since the plan, an index that is none.
    pub skipped: Vec<String>,
}

fn day(now: i64) -> String {
    chrono::DateTime::from_timestamp(now, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

enum Act {
    Remove,
    Replace(String),
}

/// Makes the changes of `plan` (only those of `only`, by index, when given). A backup of every file that may change is
/// made first; when it cannot be made nothing is written. Changes whose lines are not all there any more (the files
/// changed after the plan) are skipped and said.
pub fn apply(
    files: &Files,
    data: &Path,
    o: &Options,
    plan: &Plan,
    only: Option<&[usize]>,
    now: i64,
) -> io::Result<Applied> {
    let all = lines(files, o.scope);
    let mut acts: BTreeMap<(PathBuf, usize), Act> = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut prov: Vec<(String, Provenance)> = Vec::new();
    let mut applied = 0;
    let mut chosen: Vec<&Change> = Vec::new();
    for (i, c) in plan.changes.iter().enumerate() {
        if only.is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        chosen.push(c);
    }
    for c in chosen {
        let found: Vec<&Line> = c.ids.iter().filter_map(|id| all.iter().find(|l| &l.id == id)).collect();
        if found.len() != c.ids.len() || found.is_empty() {
            skipped.push(format!("{} {}: a line changed since the plan", c.kind.word(), c.ids.join(" ")));
            continue;
        }
        if found.iter().any(|l| acts.contains_key(&(l.file.clone(), l.at))) {
            skipped.push(format!("{} {}: a line is in another change", c.kind.word(), c.ids.join(" ")));
            continue;
        }
        match c.kind {
            Kind::Drop => {
                for l in &found {
                    acts.insert((l.file.clone(), l.at), Act::Remove);
                }
            }
            Kind::Merge | Kind::Summarise => {
                let Some(into) =
                    c.into.as_deref().map(|t| t.replace(['\n', '\r'], " ")).filter(|t| !t.trim().is_empty())
                else {
                    skipped.push(format!("{} {}: no summary written yet", c.kind.word(), c.ids.join(" ")));
                    continue;
                };
                let into = into.trim().to_string();
                acts.insert((found[0].file.clone(), found[0].at), Act::Replace(into.clone()));
                for l in &found[1..] {
                    acts.insert((l.file.clone(), l.at), Act::Remove);
                }
                prov.push((
                    format!("L:{}", id_of(&into)),
                    Provenance {
                        kind: c.kind,
                        on: day(now),
                        backup: String::new(),
                        from: found
                            .iter()
                            .map(|l| Source { id: l.id.clone(), text: l.text.clone(), updated: None })
                            .collect(),
                    },
                ));
            }
        }
        applied += 1;
    }
    let mut targets: Vec<PathBuf> = acts.keys().map(|(f, _)| f.clone()).collect();
    targets.sort();
    targets.dedup();
    if targets.is_empty() {
        return Ok(Applied { backup: String::new(), applied: 0, skipped });
    }
    let prov_path = provenance_path(data);
    targets.push(prov_path.clone());
    let id = backup(&backups_dir(data), LABEL, now, &targets)?;
    for file in targets.iter().filter(|f| **f != prov_path) {
        let body = std::fs::read_to_string(file)?;
        let mut out = String::with_capacity(body.len());
        for (at, raw) in body.split('\n').enumerate() {
            match acts.get(&(file.clone(), at)) {
                None => out.push_str(raw),
                Some(Act::Remove) => continue,
                Some(Act::Replace(t)) => {
                    let indent: String = raw.chars().take_while(|c| c.is_whitespace()).collect();
                    out.push_str(&format!("{indent}- {t}"));
                    if raw.ends_with('\r') {
                        out.push('\r');
                    }
                }
            }
            out.push('\n');
        }
        // `split('\n')` gives one piece more than there are newlines: that last piece is the text after the last one.
        out.pop();
        crate::local::write_atomic(file, &out)?;
    }
    if !prov.is_empty() {
        let mut all = read_provenance(data);
        for (k, mut p) in prov {
            p.backup = id.clone();
            all.insert(k, p);
        }
        let text = serde_json::to_string_pretty(&all).map_err(io::Error::other)?;
        ca_core::durable::write(&prov_path, text.as_bytes())?;
    }
    Ok(Applied { backup: id, applied, skipped })
}

/// Puts back what the backup `id` kept; the number of files.
pub fn undo(data: &Path, id: &str) -> io::Result<usize> {
    restore(&backups_dir(data), id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(d: &Path) -> Files {
        Files::new(&d.join("config"), &d.join("data"), None, &d.join("repo"))
    }

    const PERSON: &str = "# What Code Arena remembers about you\r\n\r\n- Answers in short sentences\r\n- answers in short sentences.\r\n- The tests run with cargo nextest in the docker builder\r\n- Tests run with cargo nextest in the docker builder image, and CI uses --no-fail-fast\r\n- Prefers tabs\n\n  - Indented note stays\n";

    fn setup(d: &Path) -> Files {
        let f = files(d);
        std::fs::create_dir_all(f.person.parent().expect("p")).expect("d");
        std::fs::write(&f.person, PERSON).expect("w");
        std::fs::create_dir_all(f.project.parent().expect("p")).expect("d");
        std::fs::write(&f.project, "# project\n\n- Answers in short sentences\n- Deploys go through argo\n")
            .expect("w");
        f
    }

    #[test]
    fn exact_and_near_repeats_are_found_and_scopes_stay_apart() {
        let d = tempfile::tempdir().expect("t");
        let f = setup(d.path());
        let p = plan(&f, &Options::default());
        let kinds: Vec<_> = p.changes.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, vec![Kind::Drop, Kind::Merge], "{p:?}");
        assert_eq!(p.changes[0].ids.len(), 1);
        assert!(p.changes[0].keep.as_deref().is_some_and(|k| k.starts_with("L:")));
        let merge = &p.changes[1];
        assert_eq!(merge.ids.len(), 2);
        let into = merge.into.as_deref().expect("text");
        assert!(into.contains("--no-fail-fast") && into.contains("docker builder image"), "{into}");
        assert!(merge.saves > 0 && p.after < p.before, "{p:?}");
        // The project's "Answers in short sentences" is another scope: not a repeat of the person's.
        assert_eq!(p.changes.iter().map(|c| c.ids.len()).sum::<usize>(), 3);
        let project_only = plan(&f, &Options { scope: Scope::Project, ..Options::default() });
        assert!(project_only.is_empty(), "{project_only:?}");
    }

    #[test]
    fn a_plan_changes_nothing() {
        let d = tempfile::tempdir().expect("t");
        let f = setup(d.path());
        let before = (std::fs::read(&f.person).expect("r"), std::fs::read(&f.project).expect("r"));
        let _ = plan(&f, &Options::default());
        assert_eq!((std::fs::read(&f.person).expect("r"), std::fs::read(&f.project).expect("r")), before);
        assert!(!backups_dir(&d.path().join("data")).exists());
        assert!(!provenance_path(&d.path().join("data")).exists());
    }

    #[test]
    fn apply_backs_up_first_keeps_provenance_and_leaves_the_rest_of_the_file() {
        let d = tempfile::tempdir().expect("t");
        let f = setup(d.path());
        let data = d.path().join("data");
        let o = Options::default();
        let p = plan(&f, &o);
        let done = apply(&f, &data, &o, &p, None, 1_700_000_000).expect("apply");
        assert_eq!(done.applied, 2, "{done:?}");
        assert!(backups_dir(&data).join(&done.backup).join("manifest.json").is_file());
        let now = std::fs::read_to_string(&f.person).expect("r");
        assert!(
            now.starts_with("# What Code Arena remembers about you\r\n\r\n- Answers in short sentences\r\n"),
            "{now:?}"
        );
        assert!(now.contains("- Prefers tabs\n\n  - Indented note stays\n"), "{now:?}");
        assert_eq!(now.matches("short sentences").count(), 1);
        assert_eq!(now.matches("nextest").count(), 1);
        // Provenance: the merged line's sources, their ids and words, and the day.
        let prov = read_provenance(&data);
        assert_eq!(prov.len(), 1);
        let (id, p) = prov.iter().next().expect("one");
        assert!(id.starts_with("L:") && p.kind == Kind::Merge && p.on == "2023-11-14" && p.backup == done.backup);
        assert_eq!(p.from.len(), 2);
        assert!(
            p.from.iter().any(|s| s.text.contains("--no-fail-fast")) && p.from.iter().all(|s| s.id.starts_with("L:"))
        );
        // A second plan finds nothing left.
        assert!(plan(&f, &o).is_empty());
    }

    #[test]
    fn undo_restores_every_byte_and_takes_the_provenance_away() {
        let d = tempfile::tempdir().expect("t");
        let f = setup(d.path());
        let data = d.path().join("data");
        let before = (std::fs::read(&f.person).expect("r"), std::fs::read(&f.project).expect("r"));
        let o = Options::default();
        let done = apply(&f, &data, &o, &plan(&f, &o), None, 5).expect("apply");
        assert_ne!(std::fs::read(&f.person).expect("r"), before.0);
        assert!(provenance_path(&data).is_file());
        undo(&data, &done.backup).expect("undo");
        assert_eq!((std::fs::read(&f.person).expect("r"), std::fs::read(&f.project).expect("r")), before);
        assert!(!provenance_path(&data).exists());
        assert!(undo(&data, "memory-nope").is_err());
    }

    #[test]
    fn only_the_chosen_changes_are_made_and_a_changed_line_is_skipped() {
        let d = tempfile::tempdir().expect("t");
        let f = setup(d.path());
        let data = d.path().join("data");
        let o = Options::default();
        let p = plan(&f, &o);
        let done = apply(&f, &data, &o, &p, Some(&[0]), 7).expect("apply");
        assert_eq!(done.applied, 1);
        let now = std::fs::read_to_string(&f.person).expect("r");
        assert_eq!(now.matches("nextest").count(), 2, "the merge was not chosen");
        // The same plan again: the dropped line is gone, so that change is skipped, not made twice.
        let again = apply(&f, &data, &o, &p, Some(&[0]), 8).expect("apply");
        assert_eq!(again.applied, 0);
        assert_eq!(again.skipped.len(), 1, "{again:?}");
        assert!(again.backup.is_empty());
    }

    #[test]
    fn a_long_line_is_a_summary_candidate_until_a_model_wrote_it() {
        let d = tempfile::tempdir().expect("t");
        let f = files(d.path());
        std::fs::create_dir_all(f.person.parent().expect("p")).expect("d");
        let long = format!("- {}", "The release process has many steps and notes. ".repeat(12));
        std::fs::write(&f.person, format!("{long}\n- Short one about tabs\n")).expect("w");
        let o = Options::default();
        let mut p = plan(&f, &o);
        assert_eq!(p.changes.len(), 1);
        assert_eq!(p.changes[0].kind, Kind::Summarise);
        assert!(p.changes[0].into.is_none());
        let ls = lines(&f, o.scope);
        // A summary that is not shorter is not taken.
        assert!(!set_summary(&mut p, &ls, 0, &ls[0].text));
        assert!(set_summary(&mut p, &ls, 0, "Release: many steps, see the notes."));
        assert!(p.changes[0].saves > 100 && p.after < p.before);
        let data = d.path().join("data");
        let plain = plan(&f, &o);
        let none = apply(&f, &data, &o, &plain, None, 1).expect("apply");
        assert_eq!((none.applied, none.skipped.len()), (0, 1));
        let done = apply(&f, &data, &o, &p, None, 2).expect("apply");
        assert_eq!(done.applied, 1);
        assert!(std::fs::read_to_string(&f.person).expect("r").starts_with("- Release: many steps"));
        assert_eq!(read_provenance(&data).values().next().expect("p").kind, Kind::Summarise);
    }
}
