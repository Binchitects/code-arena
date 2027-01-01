//! Merging and shrinking the person's own skills, with no model and no clock of its own: what overlaps, what repeats
//! itself, what is unused, as a plan that changes nothing; then [`apply`], which backs up every skill folder it may
//! touch first, and [`undo`], which puts them back byte for byte.
//!
//! Only skills of the project's and the person's own folders are read (Arena's, a plugin's and the built-in ones are
//! not theirs to change here). What a change never does: touch a skill's front matter beyond adding the note of where a
//! merge came from, or take a parameter away (`apply` checks that every line of the old front matter is still there,
//! and a body that lost a `{{parameter}}` or `${SKILL_DIR}` is refused).
//!
//! Usage (`skills-usage.json`) is of a whole skill, so it decides which skill of a pair stays and which are unused;
//! it says nothing of a part of a skill, so a body is trimmed of what it repeats, not of what is little used.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use ca_core::tidy::{Change, Kind, Plan, alike, backup, clusters, normal, restore, tokens, words};

use crate::library::{Source, front_matter};
use crate::skill_record::Use;

/// The label a skill backup has.
pub const LABEL: &str = "skills";

/// What the plan looks for.
#[derive(Debug, Clone)]
pub struct Options {
    /// Merge skills that overlap.
    pub merge: bool,
    /// Trim bodies, and list the long ones for a summary.
    pub shrink: bool,
    /// How alike two skills must be to be merged (0 to 1).
    pub near: f64,
    /// A body longer than this many characters is a candidate for a summary.
    pub long_chars: usize,
    /// Drop skills whose last use was more than this many days ago (only those the usage file knows).
    pub drop_unused: Option<i64>,
}

impl Default for Options {
    fn default() -> Self {
        Options { merge: true, shrink: true, near: 0.55, long_chars: 6_000, drop_unused: None }
    }
}

/// A skill as it stands in a folder of the person's or the project's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDoc {
    pub name: String,
    pub dir: PathBuf,
    /// SKILL.md as it is on disk.
    pub text: String,
    /// Files beside SKILL.md (a skill with any is never merged away).
    pub beside: usize,
    pub usage: Option<Use>,
}

/// Where usage counts are read from, and what a skill is named when its front matter says nothing.
pub fn read_docs(sources: &[Source], usage: &BTreeMap<String, Use>) -> Vec<SkillDoc> {
    let mut out: Vec<SkillDoc> = Vec::new();
    for s in sources.iter().filter(|s| s.label.starts_with("this project") || s.label.starts_with("yours")) {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(s.dir.join("skills"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("SKILL.md").is_file())
            .collect();
        dirs.sort();
        for d in dirs {
            let Ok(text) = std::fs::read_to_string(d.join("SKILL.md")) else { continue };
            let (fm, _) = front_matter(&text);
            let name = fm
                .get("name")
                .cloned()
                .unwrap_or_else(|| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            if name.is_empty() || out.iter().any(|o| o.name == name) {
                continue;
            }
            let beside =
                std::fs::read_dir(&d).into_iter().flatten().flatten().filter(|e| e.file_name() != "SKILL.md").count();
            out.push(SkillDoc { usage: usage.get(&name).copied(), name, dir: d, text, beside });
        }
    }
    out
}

/// A skill's file as its front matter (both `---` lines, verbatim; empty when it has none) and its body.
pub fn split(text: &str) -> (&str, &str) {
    let bom = if text.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let t = &text[bom..];
    let Some(rest) = t.strip_prefix("---") else { return ("", text) };
    let Some(end) = rest.find("\n---") else { return ("", text) };
    let after = 3 + end + 4;
    let close = t[after..].find('\n').map_or(t.len(), |n| after + n + 1);
    (&text[..bom + close], &text[bom + close..])
}

/// `body` without what only repeats it: trailing spaces, more than one blank line in a row, and a paragraph (six words
/// or more, outside a code block) said twice. Code blocks are kept exactly.
pub fn trim_body(body: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut fenced = false;
    let mut paragraph: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let flush = |paragraph: &mut Vec<String>, out: &mut Vec<String>, seen: &mut Vec<String>| {
        if paragraph.is_empty() {
            return;
        }
        let key = normal(&paragraph.join(" "));
        let repeat = key.split(' ').count() >= 6 && seen.contains(&key);
        if !repeat {
            if key.split(' ').count() >= 6 {
                seen.push(key);
            }
            out.append(paragraph);
        }
        paragraph.clear();
    };
    for raw in body.split('\n') {
        let line = raw.trim_end_matches([' ', '\t']).to_string();
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            paragraph.push(raw.to_string());
            continue;
        }
        if fenced {
            paragraph.push(raw.to_string());
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut paragraph, &mut out, &mut seen);
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
        } else {
            paragraph.push(line);
        }
    }
    flush(&mut paragraph, &mut out, &mut seen);
    while out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    if out.is_empty() { String::new() } else { out.join("\n") + "\n" }
}

/// What a body holds that a change must not lose: `{{name}}` of a parameter, `${SKILL_DIR}`, `$ARGUMENTS`, `$1`..`$9`.
fn placeholders(body: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let rest = &body[i..];
        let tok = if rest.starts_with("{{") {
            rest.find("}}").map(|e| &rest[..e + 2])
        } else if rest.starts_with("${SKILL_DIR}") {
            Some("${SKILL_DIR}")
        } else if rest.starts_with("$ARGUMENTS") {
            Some("$ARGUMENTS")
        } else if rest.len() >= 2 && b[i] == b'$' && (b'1'..=b'9').contains(&b[i + 1]) {
            Some(&rest[..2])
        } else {
            None
        };
        match tok {
            Some(t) => {
                if !v.iter().any(|x| x == t) {
                    v.push(t.to_string());
                }
                i += t.len();
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    v
}

/// Whether `new` is a file that keeps everything `old` needs: every line of the old front matter still in the new one, in
/// its order, and every placeholder of the old body still in the new body.
pub fn keeps(old: &str, new: &str) -> bool {
    let (oh, ob) = split(old);
    let (nh, nb) = split(new);
    let mut at = nh.lines();
    let head = oh.lines().all(|l| at.any(|n| n == l));
    head && placeholders(ob).iter().all(|p| placeholders(nb).contains(p)) && (oh.is_empty() == nh.is_empty())
}

/// The day of a unix second, as `2026-12-28`.
pub fn day(now: i64) -> String {
    // A civil day from unix seconds (days since 1970-01-01, proleptic Gregorian).
    let z = now.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{m:02}-{d:02}", if m <= 2 { y + 1 } else { y })
}

fn keys_of(doc: &SkillDoc) -> BTreeMap<String, String> {
    front_matter(&doc.text).0
}

fn param_names(doc: &SkillDoc) -> Vec<String> {
    crate::skill_expand::parse_params(&doc.text).into_iter().map(|p| p.name).collect()
}

/// Whether two skills may be one: each is only a SKILL.md, they run the same way, and what the second asks for, the
/// first asks for too.
fn mergeable(a: &SkillDoc, b: &SkillDoc) -> bool {
    if a.beside > 0 || b.beside > 0 {
        return false;
    }
    let (ka, kb) = (keys_of(a), keys_of(b));
    let same = |k: &str| ka.get(k) == kb.get(k);
    if !["context", "agent", "model", "allowed-tools", "disable-model-invocation", "user-invocable"]
        .iter()
        .all(|k| same(k))
    {
        return false;
    }
    let pa = param_names(a);
    param_names(b).iter().all(|p| pa.contains(p))
}

fn about(d: &SkillDoc) -> String {
    let (fm, _) = front_matter(&d.text);
    format!(
        "{} {} {}",
        d.name.replace(['-', '_'], " "),
        fm.get("description").map(String::as_str).unwrap_or_default(),
        fm.get("when_to_use").map(String::as_str).unwrap_or_default()
    )
}

fn similar(a: &SkillDoc, b: &SkillDoc) -> f64 {
    let (_, ba) = split(&a.text);
    let (_, bb) = split(&b.text);
    0.5 * alike(&about(a), &about(b)) + 0.5 * alike(ba, bb)
}

/// The paragraphs of `other` that `base` does not already say (under 0.8 of their words in it).
fn new_paragraphs(base: &str, other: &str) -> Vec<String> {
    let have = words(base);
    let mut out = Vec::new();
    let mut fenced = false;
    let mut cur: Vec<&str> = Vec::new();
    let push = |cur: &mut Vec<&str>, out: &mut Vec<String>| {
        if cur.is_empty() {
            return;
        }
        let p = cur.join("\n");
        let ws = words(&p);
        if !ws.is_empty() && (ws.intersection(&have).count() as f64 / ws.len() as f64) < 0.8 {
            out.push(p);
        }
        cur.clear();
    };
    for line in other.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if line.trim().is_empty() && !fenced {
            push(&mut cur, &mut out);
        } else {
            cur.push(line);
        }
    }
    push(&mut cur, &mut out);
    out
}

/// The merged file: the first skill's front matter (with the note of where the rest came from) and body, then what the
/// others say that it does not.
fn merge_files(docs: &[&SkillDoc], now: i64) -> String {
    let (head, body) = split(&docs[0].text);
    let mut body = trim_body(body);
    for d in &docs[1..] {
        let (_, other) = split(&d.text);
        let extra = new_paragraphs(&body, &trim_body(other));
        if !extra.is_empty() {
            body.push_str(&format!("\n## From {}\n\n{}\n", d.name, extra.join("\n\n")));
        }
    }
    let note: Vec<String> = docs[1..].iter().map(|d| d.name.clone()).collect();
    let mark = format!("merged_from={} on {}", note.join("+"), day(now));
    format!("{}{body}", with_note(head, &mark))
}

/// `head` with the note of a merge: a `metadata:` line when it has none, else a comment line (no colon in it).
fn with_note(head: &str, mark: &str) -> String {
    if head.is_empty() {
        return format!("---\nmetadata: {mark}\n---\n");
    }
    let lines: Vec<&str> = head.split_inclusive('\n').collect();
    let close = lines.iter().rposition(|l| l.trim_end() == "---").unwrap_or(lines.len());
    let has = lines[..close].iter().any(|l| l.starts_with("metadata:"));
    let add = if has { format!("# {}\n", mark.replace('=', " ")) } else { format!("metadata: {mark}\n") };
    let nl = if lines[..close].last().is_some_and(|l| !l.ends_with('\n')) { "\n" } else { "" };
    format!("{}{nl}{add}{}", lines[..close].concat(), lines[close..].concat())
}

/// What to do with `docs`, and nothing done. `now` is unix seconds.
pub fn plan(docs: &[SkillDoc], o: &Options, now: i64) -> Plan {
    let mut plan = Plan { before: docs.iter().map(|d| tokens(&d.text)).sum(), ..Plan::default() };
    let mut taken = vec![false; docs.len()];
    // The same skill twice (the same front matter's words and body): the first stays.
    let mut first: BTreeMap<String, usize> = BTreeMap::new();
    if o.merge {
        let mut drops: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, d) in docs.iter().enumerate() {
            let key = normal(&d.text.replace(&d.name, ""));
            match first.get(&key) {
                Some(&f) if docs[f].beside == 0 && d.beside == 0 => {
                    drops.entry(f).or_default().push(i);
                    taken[i] = true;
                }
                Some(_) => {}
                None => {
                    first.insert(key, i);
                }
            }
        }
        for (keep, dups) in drops {
            taken[keep] = true;
            plan.changes.push(Change {
                kind: Kind::Drop,
                ids: dups.iter().map(|&i| docs[i].name.clone()).collect(),
                keep: Some(docs[keep].name.clone()),
                into: None,
                reason: format!("the same skill as {}", docs[keep].name),
                saves: dups.iter().map(|&i| tokens(&docs[i].text)).sum(),
            });
        }
        let rest: Vec<usize> = (0..docs.len()).filter(|&i| !taken[i]).collect();
        // What is alike is decided by `same` (which reads the skills); the texts here only stand for their places.
        let texts: Vec<&str> = vec![""; rest.len()];
        let same = |a: usize, b: usize| {
            mergeable(&docs[rest[a]], &docs[rest[b]]) && similar(&docs[rest[a]], &docs[rest[b]]) >= o.near
        };
        for group in clusters(&texts, 0.0, &same) {
            let mut members: Vec<usize> = group.iter().map(|&g| rest[g]).collect();
            // The one used most stays (then the longer, then the name); it is the first.
            members.sort_by(|&a, &b| {
                let uses = |i: usize| docs[i].usage.map_or(0, |u| u.count);
                uses(b)
                    .cmp(&uses(a))
                    .then(docs[b].text.len().cmp(&docs[a].text.len()))
                    .then(docs[a].name.cmp(&docs[b].name))
            });
            // The one that stays must take what the rest ask for (their parameters).
            if !members[1..].iter().all(|&i| mergeable(&docs[members[0]], &docs[i])) {
                continue;
            }
            let files: Vec<&SkillDoc> = members.iter().map(|&i| &docs[i]).collect();
            let into = merge_files(&files, now);
            let before: u64 = files.iter().map(|d| tokens(&d.text)).sum();
            let least = members[1..].iter().map(|&i| similar(&docs[members[0]], &docs[i])).fold(1.0, f64::min);
            for &i in &members {
                taken[i] = true;
            }
            plan.changes.push(Change {
                kind: Kind::Merge,
                ids: members.iter().map(|&i| docs[i].name.clone()).collect(),
                keep: Some(docs[members[0]].name.clone()),
                saves: before.saturating_sub(tokens(&into)),
                into: Some(into),
                reason: format!(
                    "{} skills that overlap (alike at least {:.0}%); {} stays",
                    members.len(),
                    least * 100.0,
                    docs[members[0]].name
                ),
            });
        }
    }
    if let Some(days) = o.drop_unused {
        for (i, d) in docs.iter().enumerate() {
            if taken[i] {
                continue;
            }
            if let Some(u) = d.usage.filter(|u| (now - u.last) / 86_400 > days) {
                taken[i] = true;
                plan.changes.push(Change {
                    kind: Kind::Drop,
                    ids: vec![d.name.clone()],
                    keep: None,
                    into: None,
                    reason: format!("not used for {} days ({} uses in all)", (now - u.last) / 86_400, u.count),
                    saves: tokens(&d.text),
                });
            }
        }
    }
    if o.shrink {
        for (i, d) in docs.iter().enumerate() {
            if taken[i] {
                continue;
            }
            let (head, body) = split(&d.text);
            let into = format!("{head}{}", trim_body(body));
            if into.len() < d.text.len() && keeps(&d.text, &into) {
                taken[i] = true;
                plan.changes.push(Change {
                    kind: Kind::Summarise,
                    ids: vec![d.name.clone()],
                    keep: None,
                    saves: tokens(&d.text).saturating_sub(tokens(&into)),
                    into: Some(into),
                    reason: "trimmed: repeated paragraphs and blank lines taken out (front matter and parameters kept)"
                        .into(),
                });
            }
        }
        for (i, d) in docs.iter().enumerate() {
            let (_, body) = split(&d.text);
            if !taken[i] && body.chars().count() > o.long_chars {
                plan.changes.push(Change {
                    kind: Kind::Summarise,
                    ids: vec![d.name.clone()],
                    keep: None,
                    into: None,
                    reason: format!(
                        "{} characters of instructions: a summary would be shorter (a model writes it)",
                        body.chars().count()
                    ),
                    saves: 0,
                });
            }
        }
    }
    settle(&mut plan);
    plan
}

/// What the totals say once the changes are known.
pub fn settle(plan: &mut Plan) {
    let saved: u64 = plan.changes.iter().map(|c| c.saves).sum();
    plan.after = plan.before.saturating_sub(saved);
}

/// Gives the summarised body for the change `index`: kept only when it is shorter and holds every parameter and
/// placeholder. The front matter is the skill's own, whatever the model wrote. Says whether it was taken.
pub fn set_summary(plan: &mut Plan, docs: &[SkillDoc], index: usize, body: &str) -> bool {
    let Some(c) = plan.changes.get_mut(index).filter(|c| c.kind == Kind::Summarise && c.into.is_none()) else {
        return false;
    };
    let Some(d) = docs.iter().find(|d| c.ids.first() == Some(&d.name)) else { return false };
    let (head, old) = split(&d.text);
    let body = body.trim();
    let new = format!("{head}{body}\n");
    if body.is_empty() || body.len() >= old.trim().len() || !keeps(&d.text, &new) {
        return false;
    }
    c.saves = tokens(&d.text).saturating_sub(tokens(&new));
    c.into = Some(new);
    settle(plan);
    true
}

/// Where the backups of skill compaction are kept.
pub fn backups_dir(data: &Path) -> PathBuf {
    data.join("tidy-backups")
}

/// What `apply` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub backup: String,
    pub applied: usize,
    pub skipped: Vec<String>,
}

/// Makes the changes of `plan` (only those of `only`, by index, when given) on the folders of `docs`, read again just
/// before. A backup of every skill folder the changes touch is made first (and nothing is written when it fails). A
/// change whose skills are not as they were, or whose result would lose a line of the front matter or a parameter, is
/// skipped and said.
pub fn apply(docs: &[SkillDoc], data: &Path, plan: &Plan, only: Option<&[usize]>, now: i64) -> io::Result<Applied> {
    enum Act {
        Write(PathBuf, String),
        Remove(PathBuf),
    }
    let mut acts: Vec<Act> = Vec::new();
    let mut touched: Vec<PathBuf> = Vec::new();
    let mut skipped = Vec::new();
    let mut applied = 0;
    let by = |n: &str| docs.iter().find(|d| d.name == n);
    for (i, c) in plan.changes.iter().enumerate() {
        if only.is_some_and(|o| !o.contains(&i)) {
            continue;
        }
        let what = format!("{} {}", c.kind.word(), c.ids.join(" "));
        let found: Vec<&SkillDoc> = c.ids.iter().filter_map(|n| by(n)).collect();
        if found.len() != c.ids.len() || found.is_empty() || found.iter().any(|d| touched.contains(&d.dir)) {
            skipped.push(format!("{what}: a skill is gone or in another change"));
            continue;
        }
        // The file on disk must be the one planned from.
        if found
            .iter()
            .any(|d| std::fs::read_to_string(d.dir.join("SKILL.md")).ok().as_deref() != Some(d.text.as_str()))
        {
            skipped.push(format!("{what}: a skill changed since it was read"));
            continue;
        }
        match c.kind {
            Kind::Drop => {
                for d in &found {
                    acts.push(Act::Remove(d.dir.clone()));
                    touched.push(d.dir.clone());
                }
            }
            Kind::Merge | Kind::Summarise => {
                let Some(into) = c.into.as_deref() else {
                    skipped.push(format!("{what}: no summary written yet"));
                    continue;
                };
                if !keeps(&found[0].text, into) || found[1..].iter().any(|d| d.beside > 0) {
                    skipped.push(format!("{what}: it would lose front matter or a parameter"));
                    continue;
                }
                acts.push(Act::Write(found[0].dir.join("SKILL.md"), into.to_string()));
                for d in &found[1..] {
                    acts.push(Act::Remove(d.dir.clone()));
                }
                for d in &found {
                    touched.push(d.dir.clone());
                }
            }
        }
        applied += 1;
    }
    if acts.is_empty() {
        return Ok(Applied { backup: String::new(), applied: 0, skipped });
    }
    let id = backup(&backups_dir(data), LABEL, now, &touched)?;
    for a in acts {
        match a {
            Act::Write(p, text) => ca_core::durable::write(&p, text.as_bytes())?,
            Act::Remove(d) => std::fs::remove_dir_all(d)?,
        }
    }
    Ok(Applied { backup: id, applied, skipped })
}

/// Puts back what the backup `id` kept; the number of folders.
pub fn undo(data: &Path, id: &str) -> io::Result<usize> {
    restore(&backups_dir(data), id)
}

#[cfg(test)]
mod tests;
