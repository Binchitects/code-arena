//! What the session has loaded of its skills: the record of invoked skills (by the model with `skill`, by the person
//! with `/name`), the note that carries their instructions past a compaction, the usage counts kept in
//! `skills-usage.json`, and the ranking `skill{query}` answers with.
//!
//! Time is always given by the caller (a unix second), so none of it needs a real clock to be tested.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::library::Skill;

/// Skills kept in a record (a skill loaded again moves to the newest place, so this is the number of different ones).
const MOST_KEPT: usize = 64;
/// Characters of one body kept in the record.
const BODY_CAP: usize = 60_000;
/// A skill unused this long (days) is said so by `code-arena doctor`.
pub const UNUSED_DAYS: i64 = 60;

/// A skill that was loaded in this session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoked {
    pub name: String,
    /// Its instructions as they were filled (the arguments in).
    pub body: String,
    /// Unix seconds.
    pub when: i64,
}

/// The invoked skills, oldest first, shared between the session's tool, its commands and the turn loop; with where
/// the usage counts go (none: not counted).
#[derive(Debug, Clone, Default)]
pub struct SkillRecord {
    list: Arc<Mutex<Vec<Invoked>>>,
    usage: Option<PathBuf>,
    /// Skills with `context: fork` the person typed `/NAME` for, not run yet: the turn that has the message runs them.
    asked: Arc<Mutex<Vec<Asked>>>,
}

/// A forked skill the person asked for by `/NAME words`.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub name: String,
    pub args: String,
    /// What the message says of it, and its instructions whole, for a turn that can start no sub-agent.
    pub said: String,
    pub inline: String,
    /// Its filled instructions alone, as the record keeps a skill that is followed inline.
    pub body: String,
    /// What went with the message (the files and the pages it names, its pictures), for the sub-agent: it does not
    /// see the message. Put in by the turn that runs it.
    pub with: crate::turn::Attached,
}

/// How each part that goes with a message after its words begins.
const PARTS: [&str; 7] = [
    "\n\n<file path=\"",
    "\n\n<folder path=\"",
    "\n\n<symbol name=\"",
    "\n\n(The page @",
    "\n\n<rule from=\"",
    "\n\n<editor_state>",
    crate::pictures::MARKER,
];

impl SkillRecord {
    /// The person asked for a forked skill. The same words asked again are one ask: a message a hook blocked leaves
    /// its own, and sent again it runs the skill once.
    pub fn ask(&self, a: Asked) {
        if let Ok(mut l) = self.asked.lock() {
            l.retain(|had| had.said != a.said);
            l.push(a);
        }
    }

    /// The forked skills the message `text`, whose turn begins, asks for. What was asked in a message that never got
    /// its turn is forgotten: the person's word for a skill the model may not choose is for that message alone.
    pub fn asked_in(&self, text: &str) -> Vec<Asked> {
        self.asked
            .lock()
            .map(|mut l| {
                l.retain(|a| text.contains(&a.said));
                l.clone()
            })
            .unwrap_or_default()
    }

    /// `text` with what the person typed after each `/NAME` in the place of what the message says of the skill: there
    /// the words stand quoted as a call's arguments, and a mention at their start, or with quotes of its own, would
    /// not be read as one.
    pub fn typed_in(&self, text: &str) -> String {
        let asked = self.asked.lock().map(|l| l.clone()).unwrap_or_default();
        asked.iter().fold(text.to_string(), |t, a| t.replace(&a.said, &a.args))
    }

    /// Keeps what goes with the message `words` for the sub-agents of the skills it asks for. Its own words end at
    /// `typed`; a message asked again holds there what went with it the first time.
    pub fn goes_with(&self, words: &str, typed: usize, images: &[String]) {
        let Ok(mut l) = self.asked.lock() else { return };
        for a in l.iter_mut() {
            let from = words.rfind(&a.said).map_or(typed, |at| at + a.said.len());
            let had = words.get(from..typed).unwrap_or_default();
            let at = PARTS.iter().filter_map(|p| had.find(p)).min().map_or(typed, |at| from + at);
            a.with = crate::turn::Attached { section: words[at..].to_string(), images: images.to_vec() };
        }
    }

    /// Takes away what was asked of the skill `name`, when the person had asked for it: what went with their message.
    pub fn take_asked(&self, name: &str) -> Option<crate::turn::Attached> {
        let mut l = self.asked.lock().ok()?;
        let with = l.iter().find(|a| a.name == name)?.with.clone();
        l.retain(|a| a.name != name);
        Some(with)
    }

    /// Counts a use of `name` at `now` without keeping its instructions: a forked skill's stay in its sub-agent.
    pub fn count(&self, name: &str, now: i64) {
        if let Some(p) = &self.usage {
            bump_usage(p, name, now);
        }
    }

    /// A record whose uses are also counted in `<data>/skills-usage.json`.
    pub fn counting_in(data_dir: &Path) -> Self {
        Self { usage: Some(usage_path(data_dir)), ..Self::default() }
    }

    /// Notes that `name` was loaded with `body` at `now`; a skill loaded again takes the newest place.
    pub fn record(&self, name: &str, body: &str, now: i64) {
        let body: String = body.chars().take(BODY_CAP).collect();
        if let Ok(mut l) = self.list.lock() {
            l.retain(|i| i.name != name);
            l.push(Invoked { name: name.to_string(), body, when: now });
            let extra = l.len().saturating_sub(MOST_KEPT);
            l.drain(..extra);
        }
        self.count(name, now);
    }

    /// The invoked skills, oldest first.
    pub fn list(&self) -> Vec<Invoked> {
        self.list.lock().map(|l| l.clone()).unwrap_or_default()
    }

    /// The text that keeps the skills in use through a compaction or a fresh start, within `max_chars`: see
    /// [`skills_in_use_text`]. For the turn loop to put in the summary note.
    pub fn skills_in_use_note(&self, max_chars: usize) -> Option<String> {
        skills_in_use_text(&self.list(), max_chars)
    }
}

/// The heading of the note.
const NOTE_HEAD: &str = "Skills in use (loaded earlier in this session; keep following them):\n";

fn cut_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    const MARK: &str = "\n(cut)";
    if max <= MARK.chars().count() {
        return s.chars().take(max).collect();
    }
    let keep = max - MARK.chars().count();
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(MARK);
    out
}

/// The newest bodies of `invoked` (oldest first in the list) as one note of at most `max_chars` characters: each body
/// is cut to a quarter of `max_chars`, and when they do not all fit together the oldest are left out. None where
/// nothing fits.
pub fn skills_in_use_text(invoked: &[Invoked], max_chars: usize) -> Option<String> {
    let each = max_chars / 4;
    let mut left = max_chars.checked_sub(NOTE_HEAD.chars().count())?;
    let mut kept: Vec<String> = Vec::new();
    for i in invoked.iter().rev() {
        let open = format!("<skill name=\"{}\">\n", i.name);
        let close = "\n</skill>\n";
        let frame = open.chars().count() + close.chars().count();
        let Some(room) = each.min(left).checked_sub(frame).filter(|r| *r >= 16) else { break };
        let body = cut_chars(i.body.trim(), room);
        let piece = format!("{open}{body}{close}");
        left = left.saturating_sub(piece.chars().count());
        kept.push(piece);
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some(format!("{NOTE_HEAD}{}", kept.concat()))
}

/// Where the usage counts are kept.
pub fn usage_path(data_dir: &Path) -> PathBuf {
    data_dir.join("skills-usage.json")
}

/// How often and when a skill was loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Use {
    pub count: u64,
    /// Unix seconds.
    pub last: i64,
}

/// The counts in `path` (none where it is missing or unreadable).
pub fn read_usage(path: &Path) -> BTreeMap<String, Use> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Counts one more use of `name` at `now`: written to a temporary file beside it and moved over it, so a reader never
/// sees half a file. Best effort: a use that cannot be written is not worth failing a turn for.
pub fn bump_usage(path: &Path, name: &str, now: i64) {
    let mut all = read_usage(path);
    let e = all.entry(name.to_string()).or_insert(Use { count: 0, last: now });
    e.count += 1;
    e.last = e.last.max(now);
    let Ok(text) = serde_json::to_string_pretty(&all) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The skills among `names` whose last use the file records as more than `days` before `now`, oldest use first, with
/// the days. A skill the file does not know is not said: nothing says it was ever used or not.
pub fn unused_since(usage: &BTreeMap<String, Use>, names: &[String], now: i64, days: i64) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = names
        .iter()
        .filter_map(|n| usage.get(n).map(|u| (n.clone(), (now - u.last) / 86_400)))
        .filter(|(_, d)| *d > days)
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// The lines `code-arena doctor` says of skills unused for [`UNUSED_DAYS`] days (none when there are none).
pub fn unused_lines(data_dir: &Path, names: &[String], now: i64) -> Vec<String> {
    unused_since(&read_usage(&usage_path(data_dir)), names, now, UNUSED_DAYS)
        .into_iter()
        .map(|(n, d)| format!("{n}: not used for {d} days"))
        .collect()
}

/// A word without its ending, so "reviewing", "reviews" and "review", or "release" and "releases", meet.
fn stem(w: &str) -> String {
    let mut w = w.to_lowercase();
    for suffix in ["ing", "ies", "ed", "ly", "es", "s"] {
        if w.len() > suffix.len() + 3
            && let Some(base) = w.strip_suffix(suffix)
        {
            w = if suffix == "ies" { format!("{base}y") } else { base.to_string() };
            break;
        }
    }
    if w.len() > 3 && w.ends_with('e') {
        w.pop();
    }
    w
}

fn stems(text: &str) -> Vec<String> {
    let mut v: Vec<String> =
        text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1).map(stem).collect();
    v.sort();
    v.dedup();
    v
}

/// The skills that best match `query` by the stems they share with its name (weight 3), description and
/// `when_to_use`: at most `limit`, best first; only those that share something. A stem counts by how few of the skills
/// hold it: sixty skills that all say "team" tell nothing apart, the one that says "feature" does. A tie goes to the
/// skill that is not a built-in one (somebody wrote it for this work), then by name.
pub fn rank<'a>(skills: &[&'a Skill], query: &str, limit: usize) -> Vec<&'a Skill> {
    let q = stems(query);
    if q.is_empty() {
        return Vec::new();
    }
    let words: Vec<[Vec<String>; 3]> =
        skills.iter().map(|k| [stems(&k.name), stems(&k.description), stems(&k.when_to_use)]).collect();
    let weights: Vec<f64> = q
        .iter()
        .map(|s| {
            let held = words.iter().filter(|w| w.iter().any(|part| part.contains(s))).count();
            (1.0 + skills.len() as f64 / held.max(1) as f64).ln()
        })
        .collect();
    let mut scored: Vec<(f64, &Skill)> = skills
        .iter()
        .zip(&words)
        .map(|(k, [n, d, w])| {
            let score = q
                .iter()
                .zip(&weights)
                .map(|(s, weight)| {
                    let places = 3 * u8::from(n.contains(s)) + u8::from(d.contains(s)) + u8::from(w.contains(s));
                    f64::from(places) * weight
                })
                .sum();
            (score, *k)
        })
        .filter(|(s, _)| *s > 0.0)
        .collect();
    let built_in = |k: &Skill| k.source == crate::library::BUILT_IN;
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0).then_with(|| built_in(a.1).cmp(&built_in(b.1))).then_with(|| a.1.name.cmp(&b.1.name))
    });
    scored.into_iter().take(limit).map(|(_, k)| k).collect()
}

/// Up to `limit` files under `dir` at depth 2 (a file, or a file in a folder), by their path with `/`, SKILL.md
/// left out; the second number is how many more there are.
pub fn files_beside(dir: &Path, limit: usize) -> (Vec<String>, usize) {
    let mut all = Vec::new();
    let mut top: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    top.sort_by_key(|e| e.file_name());
    for e in top {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path();
        if p.is_dir() {
            let mut inner: Vec<_> = std::fs::read_dir(&p).into_iter().flatten().flatten().collect();
            inner.sort_by_key(|x| x.file_name());
            for x in inner.into_iter().filter(|x| x.path().is_file()) {
                all.push(format!("{name}/{}", x.file_name().to_string_lossy()));
            }
        } else if name != "SKILL.md" {
            all.push(name);
        }
    }
    all.sort();
    let more = all.len().saturating_sub(limit);
    all.truncate(limit);
    (all, more)
}

#[cfg(test)]
mod tests;
