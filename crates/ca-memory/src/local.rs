//! The memory files on this machine, for a session without Arena: the person's (`memory.md` in the config folder, and
//! `~/.code-arena/memory.md`), and this project's (in the data folder, never in the repository). Each memory is a line
//! `- …` the person may edit; they go to Arena when it next answers.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The most a memory file gives the prompt.
pub const MAX_CHARS: usize = 12_000;

#[derive(Debug, Clone)]
pub struct Files {
    pub person: PathBuf,
    pub home: Option<PathBuf>,
    pub project: PathBuf,
    /// Arena's block, as it last gave it: for a session without Arena.
    pub cache: PathBuf,
}

impl Files {
    pub fn new(config: &Path, data: &Path, home: Option<&Path>, project_root: &Path) -> Self {
        let key = crate::keys::local_key(project_root);
        Files {
            person: config.join("memory.md"),
            home: home.map(|h| h.join(".code-arena").join("memory.md")).filter(|h| *h != config.join("memory.md")),
            project: data.join("memory").join(format!("{key}.md")),
            cache: data.join("memory").join(format!("{key}.arena.json")),
        }
    }

    fn read_file(path: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .map(|t| {
                t.lines()
                    .filter_map(|l| l.trim_start().strip_prefix("- "))
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The memories, in order: the person's (both files), or this project's.
    pub fn read(&self, person: bool) -> Vec<String> {
        if !person {
            return Self::read_file(&self.project);
        }
        let mut all = Self::read_file(&self.person);
        if let Some(h) = &self.home {
            for m in Self::read_file(h) {
                if !all.contains(&m) {
                    all.push(m);
                }
            }
        }
        all
    }

    /// Adds a memory (one line); `false` when the same is there already.
    pub fn add(&self, person: bool, text: &str) -> std::io::Result<bool> {
        let line = text.replace(['\n', '\r'], " ").trim().to_string();
        if line.is_empty() || self.read(person).iter().any(|m| m.eq_ignore_ascii_case(&line)) {
            return Ok(false);
        }
        let file = if person { &self.person } else { &self.project };
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut text = std::fs::read_to_string(file).unwrap_or_else(|_| {
            if person {
                "# What Code Arena remembers about you (every project)\n\n".into()
            } else {
                "# What Code Arena remembers about this project\n\n".into()
            }
        });
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("- {line}\n"));
        std::fs::write(file, text)?;
        Ok(true)
    }

    /// Both as the prompt gives them; empty when there are none.
    pub fn for_prompt(&self) -> String {
        let mut out = String::new();
        for (person, title) in [
            (true, "What you remember about the person (every project)"),
            (false, "What you remember about this project"),
        ] {
            let all = self.read(person);
            if all.is_empty() {
                continue;
            }
            let mut text = all.iter().map(|m| format!("- {m}")).collect::<Vec<_>>().join("\n");
            if text.len() > MAX_CHARS {
                let cut = text.char_indices().take_while(|(i, _)| *i < MAX_CHARS).last().map(|(i, _)| i).unwrap_or(0);
                text.truncate(cut);
                text.push_str("\n… (cut: the file is longer)");
            }
            out.push_str(&format!("\n# {title}\n\n{text}\n"));
        }
        out
    }

    /// The files, gone to Arena: kept beside as `.imported`.
    pub fn imported(&self) {
        for f in [Some(&self.person), self.home.as_ref(), Some(&self.project)].into_iter().flatten() {
            if !f.exists() {
                continue;
            }
            let done = f.with_extension("md.imported");
            let before = std::fs::read_to_string(&done).unwrap_or_default();
            let now = std::fs::read_to_string(f).unwrap_or_default();
            if std::fs::write(&done, before + &now).is_ok() {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    /// The memories that share words with a question, best first (what recall is without Arena): each line is a section
    /// of its own for the ranker.
    pub fn find(&self, query: &str, besides: &[String], most: usize, strict: bool) -> Vec<String> {
        let q = Query::new(query).strict(strict);
        let mut scored: Vec<(f64, String)> = self
            .read(true)
            .into_iter()
            .chain(self.read(false))
            .filter(|m| !besides.contains(m))
            .filter_map(|m| {
                let lower = m.to_lowercase();
                let mut hit = Hit::default();
                q.scan(&lower, false, &mut hit);
                q.score(&hit, m.len()).map(|s| (s, m))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().take(most).map(|(_, m)| m).collect()
    }
}

/// What Arena last gave this project: its note, the ids the note holds and every memory it may read, so that a start
/// without Arena prompts and lists what Arena would.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cache {
    pub note: Option<String>,
    pub in_note: Vec<String>,
    pub memories: Vec<ca_arena::memory::Memory>,
}

impl Cache {
    pub fn read(path: &Path) -> Cache {
        let Some(v) =
            std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return Cache::default();
        };
        let text = |m: &serde_json::Value, k: &str| m[k].as_str().unwrap_or_default().to_string();
        Cache {
            note: v["note"].as_str().filter(|n| !n.trim().is_empty()).map(str::to_string),
            in_note: v["in_note"]
                .as_array()
                .map(|a| a.iter().filter_map(|i| i.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            memories: v["memories"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|m| ca_arena::memory::Memory {
                            id: text(m, "id"),
                            text: text(m, "text"),
                            scope: text(m, "scope"),
                            kind: text(m, "kind"),
                            project: m["project"].as_str().map(str::to_string),
                            pinned: m["pinned"].as_bool().unwrap_or(false),
                            mine: m["mine"].as_bool().unwrap_or(false),
                        })
                        .filter(|m| !m.id.is_empty() && !m.text.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn write(&self, path: &Path) {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let memories: Vec<serde_json::Value> = self
            .memories
            .iter()
            .map(|m| {
                serde_json::json!({"id": m.id, "text": m.text, "scope": m.scope, "kind": m.kind, "project": m.project,
                    "pinned": m.pinned, "mine": m.mine})
            })
            .collect();
        let _ = std::fs::write(
            path,
            serde_json::json!({"note": self.note, "in_note": self.in_note, "memories": memories}).to_string(),
        );
    }
}

/// The most a section's snippet has, its label included.
pub const SNIPPET_CHARS: usize = 400;

/// The words of a question, as stems, for ranking sections.
pub struct Query {
    stems: Vec<String>,
    /// Every stem must be in a section (a short question).
    strict: bool,
}

/// What one section holds of a question's stems.
#[derive(Default)]
struct Hit {
    /// Bit `i`: stem `i` is in the section's text.
    text: u64,
    /// Bit `i`: stem `i` is in its heading.
    head: u64,
    /// Words of the section that are stems of the question.
    count: usize,
}

impl Query {
    pub fn new(question: &str) -> Self {
        let mut stems: Vec<String> = Vec::new();
        for w in words(question) {
            let s = stem(&w).to_string();
            if !stems.contains(&s) && stems.len() < 64 {
                stems.push(s);
            }
        }
        stems.sort();
        Query { stems, strict: false }
    }

    pub fn strict(mut self, strict: bool) -> Self {
        self.strict = strict;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    /// Adds what `lower` (lower case) holds of the stems to `hit`.
    fn scan(&self, lower: &str, heading: bool, hit: &mut Hit) {
        for w in lower.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')) {
            if w.len() < 2 {
                continue;
            }
            if let Ok(i) = self.stems.binary_search_by(|s| s.as_str().cmp(stem(w))) {
                hit.text |= 1 << i;
                if heading {
                    hit.head |= 1 << i;
                }
                hit.count += 1;
            }
        }
    }

    /// A section's score, `None` when it is not about the question: both terms before one, the heading's words
    /// counting more, and a short section before a long one.
    fn score(&self, hit: &Hit, len: usize) -> Option<f64> {
        let matched = hit.text.count_ones() as usize;
        let head = hit.head.count_ones() as usize;
        if matched == 0 || (self.strict && matched < self.stems.len()) || (matched * 2 < self.stems.len() && head == 0)
        {
            return None;
        }
        let both = if matched >= 2 { 5.0 } else { 0.0 };
        Some(
            matched as f64 * 10.0
                + both
                + head as f64 * 4.0
                + hit.count.min(5) as f64 * 0.1
                + 1.0 / (1.0 + (1.0 + len as f64 / 200.0).ln()),
        )
    }
}

/// A word without its ending (s, es, ed, ing, ion, ment, ly), when three letters or more are left.
pub fn stem(w: &str) -> &str {
    for suffix in ["ing", "ions", "ion", "ment", "ed", "es", "ly", "s"] {
        if let Some(r) = w.strip_suffix(suffix)
            && r.chars().count() >= 3
            && (suffix != "es" || ["s", "x", "z", "ch", "sh"].iter().any(|e| r.ends_with(e)))
        {
            // "running" and "stopped" lose their doubled letter too.
            if matches!(suffix, "ing" | "ed") {
                let mut c = r.chars().rev();
                if let (Some(a), Some(b)) = (c.next(), c.next())
                    && a == b
                    && !matches!(a, 'l' | 's' | 'e' | 'o')
                    && r.chars().count() >= 4
                {
                    return &r[..r.len() - a.len_utf8()];
                }
            }
            return r;
        }
    }
    w
}

/// The sections of `.remember/` (not MEMORY.md while the prompt holds it whole) that bear on a question, best first, as
/// `file § heading: its words` snippets of at most [`SNIPPET_CHARS`], not those `besides` already given.
pub fn search_sections(
    folder: &Path,
    main_whole: bool,
    question: &str,
    besides: &[String],
    most: usize,
    strict: bool,
) -> Vec<String> {
    let q = Query::new(question).strict(strict);
    if q.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(f64, String)> = Vec::new();
    for file in crate::project::markdown_files(folder) {
        let rel = file.strip_prefix(folder).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if main_whole && rel == crate::project::MAIN {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        let mut start = 0;
        let mut head = rel.clone();
        let mut hit = Hit::default();
        let mut len = 0;
        let finish = |from: usize, to: usize, head: &str, hit: &Hit, len: usize, found: &mut Vec<(f64, String)>| {
            let Some(score) = q.score(hit, len) else { return };
            let snippet = snippet(&rel, head, &lines[from..to], &q);
            if !besides.contains(&snippet) {
                found.push((score, snippet));
            }
        };
        for (i, line) in lines.iter().enumerate() {
            if line.starts_with('#') {
                finish(start, i, &head, &hit, len, &mut found);
                hit = Hit::default();
                len = 0;
                start = i + 1;
                head = line.trim_start_matches('#').trim().to_string();
                q.scan(&head.to_lowercase(), true, &mut hit);
            } else {
                q.scan(&line.to_lowercase(), false, &mut hit);
                len += line.len() + 1;
            }
        }
        finish(start, lines.len(), &head, &hit, len, &mut found);
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().take(most).map(|(_, s)| s).collect()
}

/// `file § heading: words`, from the section's first line that holds a word asked for, cut at the limit.
fn snippet(file: &str, heading: &str, body: &[&str], q: &Query) -> String {
    let label = if heading == file {
        format!("{}/{file}", crate::project::FOLDER)
    } else {
        format!("{}/{file} § {heading}", crate::project::FOLDER)
    };
    let first = body
        .iter()
        .position(|l| {
            let mut h = Hit::default();
            q.scan(&l.to_lowercase(), false, &mut h);
            h.text != 0
        })
        .unwrap_or(0);
    let words: String = body[first..].iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    let room = SNIPPET_CHARS.saturating_sub(label.chars().count() + 2);
    if words.chars().count() <= room {
        return format!("{label}: {words}");
    }
    let cut: String = words.chars().take(room.saturating_sub(1)).collect();
    format!("{label}: {cut}…")
}

const COMMON: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "what", "which", "how", "are", "was", "were", "has", "have",
    "its", "into", "about", "when", "where", "who", "why", "does", "did", "can", "not", "but", "you", "your", "they",
    "their", "there", "our", "all", "use", "please", "is", "it", "to", "of", "in", "on", "we", "do", "be", "as", "at",
    "by", "an", "or", "if", "so", "no", "me", "my", "us", "up", "he", "ok", "am",
];

/// The words that carry meaning, in lower case.
pub fn words(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .filter(|w| w.chars().count() >= 2 && !COMMON.contains(w))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_once_read_back_found_by_words_and_imported() {
        let d = tempfile::tempdir().expect("temp");
        let f = Files::new(&d.path().join("config"), &d.path().join("data"), None, &d.path().join("repo"));
        assert!(f.add(false, "The tests run with cargo nextest, not cargo test").expect("add"));
        assert!(!f.add(false, "the tests run with cargo nextest, not cargo test").expect("again"));
        assert!(f.add(true, "Answers in short sentences").expect("add"));
        assert_eq!(f.read(false), vec!["The tests run with cargo nextest, not cargo test"]);
        let p = f.for_prompt();
        assert!(p.contains("# What you remember about the person (every project)\n\n- Answers in short sentences"));
        assert!(p.contains("# What you remember about this project"));
        assert_eq!(
            f.find("how do I run the tests?", &[], 5, false),
            vec!["The tests run with cargo nextest, not cargo test"]
        );
        assert!(f.find("deploy the website", &[], 5, false).is_empty());
        f.imported();
        assert!(f.read(false).is_empty() && f.read(true).is_empty());
        assert!(f.project.with_extension("md.imported").exists());
    }
}
