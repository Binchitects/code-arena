//! What compacting memories and skills share, with no model and no clock of its own: the words of a text and how
//! alike two texts are, the plan's shape (`merge`, `drop`, `summarise`), a token estimate, and the backup that a
//! change is never made without, and that undoes it byte for byte.
//!
//! A backup is a folder `<root>/<id>/` with `manifest.json` and a copy of every path the change may touch (a file or a
//! whole folder). A path that was not there is noted as absent, so undoing takes away what the change made.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What one change does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Several entries become one (the text is the result).
    Merge,
    /// Entries are taken away: what another one already says.
    Drop,
    /// One entry becomes a shorter one (the text is made by a model; `into` is empty until it is).
    Summarise,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Merge => "merge",
            Kind::Drop => "drop",
            Kind::Summarise => "summarise",
        }
    }
}

/// One planned change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub kind: Kind,
    /// The entries it takes (a merge's sources, the dropped, the one summarised).
    pub ids: Vec<String>,
    /// For a drop: the entry that stays and says the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
    /// The result's text (a merge's, a summary's); `None` for a drop, and for a summary not made yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<String>,
    pub reason: String,
    /// Tokens the change saves (an estimate, see [`tokens`]).
    pub saves: u64,
}

/// The whole plan: what would change, and what it would come to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub before: u64,
    pub after: u64,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// An estimate of the tokens in `text`: a token to four characters, rounded up. Good enough to say what a change saves;
/// it is not the model's own count.
pub fn tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

/// The words of `text`: lower case, letters and digits, a single letter left out.
pub fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1).map(str::to_lowercase).collect()
}

/// `text` as it is compared for an exact match: its words in order, lower case, punctuation and spacing gone.
pub fn normal(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ").to_lowercase()
}

/// How alike two texts are, 0 to 1: the share of words they have in common, but a short text whose words all stand in a
/// long one counts as much as the long one's share of it allows (not less than 0.9 when it has four words or more).
pub fn alike(a: &str, b: &str) -> f64 {
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return if normal(a) == normal(b) { 1.0 } else { 0.0 };
    }
    let both = wa.intersection(&wb).count() as f64;
    let either = wa.union(&wb).count() as f64;
    let jaccard = both / either;
    let short = wa.len().min(wb.len());
    if short >= 4 && both / short as f64 >= 0.95 { jaccard.max(0.9) } else { jaccard }
}

/// Groups of indexes whose texts are alike at `threshold` or more, each group in order, a text in one group only
/// (texts alike in a chain share one). Only groups of two or more are given. `same` says whether two may be grouped
/// at all (the same scope).
pub fn clusters(texts: &[&str], threshold: f64, same: &dyn Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..texts.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..texts.len() {
        for j in i + 1..texts.len() {
            if same(i, j) && alike(texts[i], texts[j]) >= threshold {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for i in 0..texts.len() {
        let r = root(&mut parent, i);
        match groups.iter_mut().find(|g| root_of(&parent, g[0]) == r) {
            Some(g) => g.push(i),
            None => groups.push(vec![i]),
        }
    }
    groups.into_iter().filter(|g| g.len() > 1).collect()
}

fn root_of(parent: &[usize], mut i: usize) -> usize {
    while parent[i] != i {
        i = parent[i];
    }
    i
}

/// The texts as one: the longest, then each sentence of the others that it does not already say. No model: a sentence
/// is kept when under 0.8 of its words stand in the result.
pub fn merged_text(texts: &[&str]) -> String {
    let mut order: Vec<&str> = texts.to_vec();
    // The longest first, the earlier of two alike in length.
    let mut best = 0;
    for (i, t) in order.iter().enumerate() {
        if t.chars().count() > order[best].chars().count() {
            best = i;
        }
    }
    let base = order.remove(best).trim().to_string();
    let mut out = base;
    for other in order {
        for sentence in sentences(other) {
            let have = words(&out);
            let ws = words(&sentence);
            if ws.is_empty() {
                continue;
            }
            let held = ws.intersection(&have).count() as f64 / ws.len() as f64;
            if held < 0.8 {
                if !out.ends_with(['.', '!', '?', ':', ';']) {
                    out.push('.');
                }
                out.push(' ');
                out.push_str(&sentence);
            }
        }
    }
    out
}

fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.trim().chars().collect();
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        let end = matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if end {
            let s = cur.trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            cur.clear();
        }
    }
    let rest = cur.trim();
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

// ---- the backup ----

const MANIFEST: &str = "manifest.json";

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    /// The path was a file or a folder when it was backed up; false: it was not there.
    existed: bool,
    dir: bool,
    /// Its copy's name under `data/`.
    stored: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    id: String,
    label: String,
    at: i64,
    entries: Vec<Entry>,
}

/// What a backup is, as `list` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub id: String,
    pub label: String,
    /// Unix seconds.
    pub at: i64,
    pub paths: usize,
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::copy(from, to).map(|_| ())
    }
}

fn remove_any(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Copies every path of `targets` (what the change may write or take away; a path not there too) under
/// `root/<label>-<at>[-n]/`, and gives the backup's id. Call it before the first change; when it fails, change nothing.
pub fn backup(root: &Path, label: &str, at: i64, targets: &[PathBuf]) -> io::Result<String> {
    let mut id = format!("{label}-{at}");
    let mut n = 1;
    while root.join(&id).exists() {
        n += 1;
        id = format!("{label}-{at}-{n}");
    }
    let dir = root.join(&id);
    std::fs::create_dir_all(dir.join("data"))?;
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, p) in targets.iter().enumerate() {
        if !seen.insert(p.clone()) {
            continue;
        }
        let stored = i.to_string();
        let existed = p.exists();
        if existed {
            copy_tree(p, &dir.join("data").join(&stored))?;
        }
        entries.push(Entry { path: p.clone(), existed, dir: p.is_dir(), stored });
    }
    let manifest = Manifest { id: id.clone(), label: label.to_string(), at, entries };
    let text = serde_json::to_string_pretty(&manifest).map_err(io::Error::other)?;
    // The manifest goes last: a backup with none was never finished, and is no backup.
    std::fs::write(dir.join(MANIFEST), text)?;
    Ok(id)
}

/// Puts every path of the backup `id` back as it was, and what was not there is taken away. Returns how many paths.
pub fn restore(root: &Path, id: &str) -> io::Result<usize> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "that is no backup's id"));
    }
    let dir = root.join(id);
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("no backup {id} (or it was never finished)")))?;
    let manifest: Manifest = serde_json::from_str(&text).map_err(io::Error::other)?;
    for e in &manifest.entries {
        remove_any(&e.path)?;
        if e.existed {
            copy_tree(&dir.join("data").join(&e.stored), &e.path)?;
        }
    }
    Ok(manifest.entries.len())
}

/// The backups under `root` of `label`, newest first.
pub fn list(root: &Path, label: &str) -> Vec<Made> {
    let mut out: Vec<Made> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join(MANIFEST)).ok())
        .filter_map(|t| serde_json::from_str::<Manifest>(&t).ok())
        .filter(|m| m.label == label)
        .map(|m| Made { id: m.id, label: m.label, at: m.at, paths: m.entries.len() })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alike_tells_a_repeat_from_a_different_thing() {
        assert!(alike("The tests run with cargo nextest", "tests run with cargo nextest.") >= 0.8);
        assert!(alike("Use tabs in the Makefile", "Answers in short sentences") < 0.2);
        // A short text wholly inside a long one.
        assert!(
            alike("prefer small commits always", "I prefer small commits always, with a body that says why") >= 0.9
        );
    }

    #[test]
    fn clusters_chain_and_keep_scopes_apart() {
        let t = [
            "run cargo nextest for tests",
            "run cargo nextest for the tests",
            "deploy goes through argo",
            "run cargo nextest for tests",
        ];
        let g = clusters(&t, 0.7, &|_, _| true);
        assert_eq!(g, vec![vec![0, 1, 3]]);
        let apart = clusters(&t, 0.7, &|i, j| (i == 3) == (j == 3));
        assert_eq!(apart, vec![vec![0, 1]]);
    }

    #[test]
    fn merged_text_keeps_the_longest_and_what_only_another_says() {
        let m = merged_text(&["Run tests with nextest.", "Run tests with nextest. Use --no-fail-fast in CI."]);
        assert_eq!(m, "Run tests with nextest. Use --no-fail-fast in CI.");
        let m = merged_text(&[
            "Staging deploys use argo and an approval step by the lead",
            "Staging deploys use argo. Prod needs two reviewers.",
        ]);
        assert!(
            m.starts_with("Staging deploys use argo and an approval step by the lead.")
                && m.ends_with("Prod needs two reviewers."),
            "{m}"
        );
    }

    #[test]
    fn a_backup_restores_files_and_folders_byte_for_byte_and_removes_what_was_made() {
        let d = tempfile::tempdir().expect("t");
        let (file, folder, fresh) = (d.path().join("a.md"), d.path().join("skills/x"), d.path().join("new.md"));
        std::fs::create_dir_all(&folder).expect("d");
        let bytes: Vec<u8> = vec![0, 159, 146, 150, b'\r', b'\n', 255];
        std::fs::write(&file, &bytes).expect("w");
        std::fs::write(folder.join("SKILL.md"), "---\nname: x\n---\nbody\n").expect("w");
        let id = backup(&d.path().join("b"), "memory", 100, &[file.clone(), folder.clone(), fresh.clone()]).expect("b");
        std::fs::write(&file, "changed").expect("w");
        std::fs::remove_dir_all(&folder).expect("rm");
        std::fs::write(&fresh, "made").expect("w");
        assert_eq!(restore(&d.path().join("b"), &id).expect("r"), 3);
        assert_eq!(std::fs::read(&file).expect("r"), bytes);
        assert_eq!(std::fs::read_to_string(folder.join("SKILL.md")).expect("r"), "---\nname: x\n---\nbody\n");
        assert!(!fresh.exists());
        assert_eq!(list(&d.path().join("b"), "memory").len(), 1);
        assert!(list(&d.path().join("b"), "skills").is_empty());
        assert!(restore(&d.path().join("b"), "../x").is_err() && restore(&d.path().join("b"), "nope").is_err());
    }

    #[test]
    fn two_backups_in_the_same_second_have_two_ids() {
        let d = tempfile::tempdir().expect("t");
        let a = backup(d.path(), "memory", 5, &[]).expect("a");
        let b = backup(d.path(), "memory", 5, &[]).expect("b");
        assert_ne!(a, b);
    }
}
