//! Looking at memory as a whole, and moving it: search, statistics, and export to and import from Markdown.
//!
//! The Markdown is one block for each memory: front matter between two `---` lines with `name` (the memory's first
//! words), `type` (preference, fact, decision, howto, lesson, or a topic file's user, feedback, project, reference),
//! `scope` (person, project, company or remember) and `updated` (a day, when it is known), then the memory's words.
//! Reading it back is additive and never repeats a memory that is there already. A single topic file of `.remember/`
//! (front matter with `name`, `description` and `type`, and a body) is read as one memory.

use std::path::Path;

use crate::{Memory, local, project, typed};

/// The most memories one import takes, and the most characters of one.
pub const MOST_IMPORTED: usize = 200;
pub const MAX_TEXT: usize = 500;

/// One memory as it is searched and exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    /// "person", "project", "company" or "remember" (a bullet of `.remember/`).
    pub scope: String,
    /// What it is (fact, preference, ...; the type of a topic file), empty when it is not said.
    pub kind: String,
    /// The day it was kept, when known.
    pub updated: Option<String>,
    pub text: String,
    pub pinned: bool,
}

/// What `/memory stats` tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub online: bool,
    pub person: usize,
    pub project: usize,
    pub company: usize,
    /// Lines of the memory files on this machine, and their characters.
    pub lines: usize,
    pub line_chars: usize,
    /// Bullets of `.remember/`, the files they are in, and the characters of everything there.
    pub bullets: usize,
    pub files: usize,
    pub remember_chars: usize,
    pub main_chars: usize,
    pub recall_ms: Option<u128>,
}

impl Memory {
    /// Every memory: Arena's as it listed them, the lines of the files here, the bullets of `.remember/`.
    pub fn records(&self) -> Vec<Record> {
        let mut out: Vec<Record> = Vec::new();
        for (id, i) in self.entries() {
            out.push(Record {
                id: id.unwrap_or_else(|| i.id.clone().unwrap_or_default()),
                scope: i.scope,
                kind: i.kind,
                updated: i.updated,
                text: i.text,
                pinned: i.pinned,
            });
        }
        if self.project_memory() {
            for b in project::bullets(&self.root.join(project::FOLDER)) {
                out.push(Record {
                    id: format!("R:{}:{}", b.file, b.id),
                    scope: "remember".into(),
                    kind: String::new(),
                    updated: b.updated,
                    text: b.text,
                    pinned: false,
                });
            }
        }
        out
    }

    /// The memories that bear on a query, best first, at most `most`.
    pub fn search(&self, query: &str, most: usize) -> Vec<Record> {
        let all = self.records();
        let texts: Vec<String> = all.iter().map(|r| r.text.clone()).collect();
        local::rank_texts(query, &texts, self.today()).into_iter().take(most).map(|i| all[i].clone()).collect()
    }

    pub fn stats(&self) -> Stats {
        let mut s = Stats {
            online: self.online(),
            recall_ms: self.last_recall_took().map(|d| d.as_millis()),
            ..Stats::default()
        };
        for (_, i) in self.entries() {
            match i.scope.as_str() {
                "person" => s.person += 1,
                "company" => s.company += 1,
                _ => s.project += 1,
            }
        }
        for (_, _, text) in self.files.with_ids() {
            s.lines += 1;
            s.line_chars += text.len();
        }
        let folder = self.root.join(project::FOLDER);
        let files = project::markdown_files(&folder);
        s.files = files.len();
        for f in &files {
            let len = std::fs::metadata(f).map(|m| m.len() as usize).unwrap_or(0);
            s.remember_chars += len;
            if f.file_name().is_some_and(|n| n == project::MAIN) {
                s.main_chars = len;
            }
        }
        s.bullets = project::bullets(&folder).len();
        s
    }

    /// Each memory of `records` added to this one, as the person's own and not twice: Arena's, the files here, or (for a
    /// bullet of `.remember/`) this project's. `(added, already there, refused)`.
    pub async fn import_records(&self, imported: &[Imported]) -> (usize, usize, usize) {
        let (mut added, mut there, mut refused) = (0, 0, 0);
        let mut known: Vec<String> = self.records().iter().map(|r| norm(&r.text)).collect();
        for m in imported.iter().take(MOST_IMPORTED) {
            if m.text.chars().count() > MAX_TEXT || crate::guard::refusal(&m.text).is_some() {
                refused += 1;
                continue;
            }
            if known.contains(&norm(&m.text)) {
                there += 1;
                continue;
            }
            match self.remember(m.scope == "person", &m.text, &m.kind).await {
                Ok((true, _)) => {
                    added += 1;
                    known.push(norm(&m.text));
                }
                Ok((false, _)) => there += 1,
                Err(_) => refused += 1,
            }
        }
        (added, there, refused)
    }
}

fn norm(text: &str) -> String {
    text.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A memory read from Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    pub text: String,
    /// "person" or "project".
    pub scope: String,
    /// preference, fact, decision, howto or lesson.
    pub kind: String,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The records as Markdown: a block each, with `name`, `type`, `scope` and `updated`.
pub fn export_markdown(records: &[Record]) -> String {
    let mut out = String::new();
    for r in records {
        let text = one_line(&r.text);
        let name: String = text.chars().take(60).collect();
        out.push_str(&format!(
            "---\nname: {}\ntype: {}\nscope: {}\n",
            name.replace(':', " -"),
            if r.kind.is_empty() { "fact" } else { &r.kind },
            r.scope
        ));
        if let Some(u) = &r.updated {
            out.push_str(&format!("updated: {u}\n"));
        }
        out.push_str(&format!("---\n{text}\n\n"));
    }
    out
}

/// What kind a type word of a block names.
fn kind_of(ty: &str) -> &'static str {
    match ty {
        "preference" | "user" => "preference",
        "decision" => "decision",
        "howto" | "reference" => "howto",
        "lesson" | "feedback" => "lesson",
        _ => "fact",
    }
}

/// The memories of a Markdown text: its blocks, or the one a topic file is. A block with no words is left out.
pub fn parse_markdown(text: &str) -> Vec<Imported> {
    let text = text.replace("\r\n", "\n");
    let mut blocks: Vec<(Vec<String>, String)> = Vec::new();
    let mut rest = text.as_str();
    // Each block starts with a `---` line, the keys, a `---` line, and the words up to the next block.
    while let Some(start) = rest.find("---\n") {
        if start > 0 && !rest[..start].ends_with('\n') {
            rest = &rest[start + 4..];
            continue;
        }
        let after = &rest[start + 4..];
        let Some(end) = after.find("\n---") else { break };
        let keys: Vec<String> = after[..end].lines().map(str::to_string).collect();
        let body_start = end + 4;
        let body_and_more = after[body_start..].strip_prefix('\n').unwrap_or(&after[body_start..]);
        // The words run to the next block: a `---` line followed by a `name:` key.
        let next = body_and_more.match_indices("\n---\n").find(|(i, _)| {
            let following = &body_and_more[i + 5..];
            following.lines().take(4).any(|l| l.trim_start().starts_with("name:"))
        });
        let (body, remainder) = match next {
            Some((i, _)) => (&body_and_more[..i], &body_and_more[i + 1..]),
            None => (body_and_more, ""),
        };
        blocks.push((keys, body.to_string()));
        rest = remainder;
        if rest.is_empty() {
            break;
        }
    }
    blocks
        .into_iter()
        .filter_map(|(keys, body)| {
            let key = |k: &str| {
                keys.iter()
                    .find_map(|l| l.split_once(':').filter(|(a, _)| a.trim() == k).map(|(_, v)| v.trim().to_string()))
            };
            let words = one_line(&body);
            if words.is_empty() {
                return None;
            }
            let ty = key("type").unwrap_or_default().to_lowercase();
            let scope = match key("scope").as_deref() {
                Some("person") => "person",
                Some(_) => "project",
                None if ty == "user" => "person",
                None => "project",
            };
            Some(Imported { text: words, scope: scope.into(), kind: kind_of(&ty).into() })
        })
        .collect()
}

/// The Markdown files to import from `path`: the file, or the `.md` files of a folder (two levels, by name).
pub fn markdown_in(path: &Path) -> Vec<std::path::PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut stack = vec![(path.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 1 {
                stack.push((p, depth + 1));
            } else if p.extension().is_some_and(|x| x == "md") {
                files.push(p);
            }
        }
    }
    files.sort();
    files.truncate(200);
    files
}

/// A topic file read for import: its blocks, else its front matter's description and body as one memory (a file made
/// by hand or by another tool, with `name`, `description` and `type`).
pub fn parse_file(text: &str) -> Vec<Imported> {
    let blocks = parse_markdown(text);
    if blocks.len() > 1 || blocks.iter().any(|_| text.contains("\nscope:")) {
        return blocks;
    }
    // One block: a topic file as it is. Its description says more than its name when it has one.
    let front = typed::parse(text);
    blocks
        .into_iter()
        .map(|mut b| {
            if let Some(d) = front.description.as_deref().filter(|d| !b.text.contains(*d) && b.text.len() < 400) {
                b.text = format!("{d}: {}", b.text);
            }
            b
        })
        .collect()
}
