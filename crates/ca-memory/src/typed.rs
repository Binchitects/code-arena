//! Typed topic files in `.remember/`, and the index of them kept in MEMORY.md.
//!
//! A topic file may start with front matter: lines `key: value` between two `---` lines, with `name`, `description`,
//! `type` (user, feedback, project or reference) and `updated` (a day, `YYYY-MM-DD`). A file without it works as it
//! always did; the first write the model makes to it adds it. Keys this module does not know are kept as they are.
//!
//! MEMORY.md may hold an auto block between `<!-- ca-index -->` and `<!-- /ca-index -->`: one line for each topic
//! file. The block is rewritten when a memory write changes what it says and is left byte for byte as it is
//! otherwise; the text outside it is never touched. Ages ("3d ago") are never written into a file (the file would
//! change every day): the prompt works them out from the day it is given.

use std::path::Path;

use chrono::NaiveDate;

use crate::project::{FOLDER, MAIN};

pub const BLOCK_START: &str = "<!-- ca-index -->";
pub const BLOCK_END: &str = "<!-- /ca-index -->";
/// The most topic lines the index holds, and the most a description has.
const MOST_LINES: usize = 60;
const DESCRIPTION_CHARS: usize = 120;
/// How much of a topic file is read to index it.
const HEAD_BYTES: usize = 4_096;
/// The types a topic file has.
pub const TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];

/// A topic file's front matter, as far as this module knows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Front {
    pub name: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub updated: Option<String>,
}

/// The front matter lines of `text` (without the `---` lines) and the rest of it, or `None` when it has none.
fn split(text: &str) -> Option<(Vec<&str>, &str)> {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rest = t.strip_prefix("---")?;
    rest = rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n'))?;
    let mut lines = Vec::new();
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        at += line.len();
        if bare.trim_end() == "---" {
            return Some((lines, &rest[at..]));
        }
        // A front matter is a few short lines: a long block is a file that starts with a rule.
        if lines.len() >= 20 || bare.len() > 600 {
            return None;
        }
        lines.push(bare);
    }
    None
}

fn value_of(line: &str, key: &str) -> Option<String> {
    let (k, v) = line.split_once(':')?;
    if !k.trim().eq_ignore_ascii_case(key) {
        return None;
    }
    let v = v.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// The front matter of a file's text (all `None` when it has none).
pub fn parse(text: &str) -> Front {
    let Some((lines, _)) = split(text) else { return Front::default() };
    let get = |key: &str| lines.iter().find_map(|l| value_of(l, key));
    Front {
        name: get("name"),
        description: get("description"),
        kind: get("type").map(|t| t.to_lowercase()),
        updated: get("updated").filter(|u| NaiveDate::parse_from_str(u, "%Y-%m-%d").is_ok()),
    }
}

/// A text without its front matter.
pub fn body(text: &str) -> &str {
    split(text).map(|(_, b)| b).unwrap_or(text)
}

/// Whether a text starts with front matter.
pub fn has_front(text: &str) -> bool {
    split(text).is_some()
}

/// The first heading of a text, or its first line with words (what a topic file says it is about).
pub fn heading_of(text: &str) -> Option<String> {
    let body = split(text).map(|(_, b)| b).unwrap_or(text);
    body.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(DESCRIPTION_CHARS).collect())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` with `updated` set to `today` and a missing name, description and type filled in. A file without front
/// matter gets it only when `add` is set (the model's own writes); otherwise it is returned as it is.
pub fn touch(text: &str, file_name: &str, kind: Option<&str>, today: NaiveDate, add: bool) -> String {
    let day = today.format("%Y-%m-%d").to_string();
    let stem = Path::new(file_name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let kind = kind.filter(|k| TYPES.contains(k));
    let Some((lines, body)) = split(text) else {
        if !add {
            return text.to_string();
        }
        let mut out =
            format!("---\nname: {stem}\ndescription: {}\n", one_line(&heading_of(text).unwrap_or(stem.clone())));
        if let Some(k) = kind {
            out.push_str(&format!("type: {k}\n"));
        }
        out.push_str(&format!("updated: {day}\n---\n"));
        // A file's own first heading stays the first thing its body says.
        out.push_str(text.strip_prefix('\u{feff}').unwrap_or(text));
        return out;
    };
    let set = |lines: &mut Vec<String>, key: &str, value: &str, only_missing: bool| match lines
        .iter()
        .position(|l| l.split_once(':').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
    {
        Some(i) if only_missing && value_of(&lines[i], key).is_none() => lines[i] = format!("{key}: {value}"),
        Some(i) if !only_missing => lines[i] = format!("{key}: {value}"),
        Some(_) => {}
        None => lines.push(format!("{key}: {value}")),
    };
    let mut lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    if let Some(d) = heading_of(body).or(Some(stem.clone())) {
        set(&mut lines, "description", &one_line(&d), true);
    }
    set(&mut lines, "name", &stem, true);
    if let Some(k) = kind {
        set(&mut lines, "type", k, true);
    }
    set(&mut lines, "updated", &day, false);
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::from("---");
    out.push_str(nl);
    for l in lines {
        out.push_str(&l);
        out.push_str(nl);
    }
    out.push_str("---");
    out.push_str(nl);
    out.push_str(body);
    out
}

/// The type a topic's name says it is, for the files the automatic capture and the model make by that name.
pub fn type_for(file_name: &str) -> Option<&'static str> {
    match Path::new(file_name).file_stem()?.to_str()? {
        "commands" => Some("reference"),
        "conventions" | "decisions" => Some("project"),
        "lessons" => Some("feedback"),
        _ => None,
    }
}

/// How long ago a day was, in words: today, 3d ago, 5w ago, 4mo ago, 2y ago.
pub fn age_of(updated: &str, today: NaiveDate) -> Option<String> {
    let day = NaiveDate::parse_from_str(updated, "%Y-%m-%d").ok()?;
    let d = (today - day).num_days();
    Some(match d {
        i64::MIN..=0 => "today".to_string(),
        1..=13 => format!("{d}d ago"),
        14..=59 => format!("{}w ago", d / 7),
        60..=729 => format!("{}mo ago", d / 30),
        _ => format!("{}y ago", d / 365),
    })
}

/// `(type, 3d ago)` for a file's front matter, the parts it has; empty when it has neither.
pub fn tag(front: &Front, today: NaiveDate) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(k) = &front.kind {
        parts.push(k.clone());
    }
    if let Some(a) = front.updated.as_deref().and_then(|u| age_of(u, today)) {
        parts.push(a);
    }
    if parts.is_empty() { String::new() } else { format!("({})", parts.join(", ")) }
}

fn head_of(path: &Path) -> String {
    let Ok(bytes) = std::fs::read(path) else { return String::new() };
    let mut end = bytes.len().min(HEAD_BYTES);
    let s = loop {
        match std::str::from_utf8(&bytes[..end]) {
            Ok(s) => break s,
            Err(_) if end > 0 => end -= 1,
            Err(_) => break "",
        }
    };
    s.to_string()
}

/// The index block for the topic files of `.remember/`: a line for each, by path. Empty when there are none.
pub fn index_lines(folder: &Path) -> Vec<String> {
    let main = folder.join(MAIN);
    let files: Vec<_> = crate::project::markdown_files(folder)
        .into_iter()
        .filter(|p| *p != main && p.file_name().is_none_or(|n| n != MAIN))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for f in files.iter().take(MOST_LINES) {
        let rel = f.strip_prefix(folder).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let head = head_of(f);
        let front = parse(&head);
        let desc = front
            .description
            .clone()
            .or_else(|| heading_of(&head))
            .map(|d| one_line(&d).chars().take(DESCRIPTION_CHARS).collect::<String>())
            .unwrap_or_default();
        let mut meta: Vec<String> = Vec::new();
        if let Some(k) = &front.kind {
            meta.push(k.clone());
        }
        if let Some(u) = &front.updated {
            meta.push(format!("updated {u}"));
        }
        let meta = if meta.is_empty() { String::new() } else { format!(" ({})", meta.join(", ")) };
        let sep = if desc.is_empty() { String::new() } else { format!(": {desc}") };
        out.push(format!("- [{rel}]({rel}){meta}{sep}"));
    }
    if files.len() > MOST_LINES {
        out.push(format!("- … and {} more ({FOLDER}/ lists them)", files.len() - MOST_LINES));
    }
    out
}

/// MEMORY.md's text without its index block, and the block's lines (without the markers) when it has one.
pub fn split_index(text: &str) -> (String, Option<Vec<String>>) {
    let (Some(a), Some(b)) = (text.find(BLOCK_START), text.find(BLOCK_END)) else { return (text.to_string(), None) };
    if b < a {
        return (text.to_string(), None);
    }
    let inner = &text[a + BLOCK_START.len()..b];
    let lines = inner.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let mut rest = String::from(&text[..a]);
    rest.push_str(text[b + BLOCK_END.len()..].trim_start_matches(['\r', '\n']));
    (rest.trim().to_string(), Some(lines))
}

/// MEMORY.md's text with its index block set to `lines`: the block replaced where it is, else added at the end. The
/// text outside the block is kept as it is. Without lines and without a block the text is returned as it is.
pub fn with_index(text: &str, lines: &[String]) -> String {
    let block = format!("{BLOCK_START}\n{}{BLOCK_END}", lines.iter().map(|l| format!("{l}\n")).collect::<String>());
    match (text.find(BLOCK_START), text.find(BLOCK_END)) {
        (Some(a), Some(b)) if a < b => {
            format!("{}{block}{}", &text[..a], &text[b + BLOCK_END.len()..])
        }
        _ if lines.is_empty() => text.to_string(),
        _ => {
            let mut t = text.trim_end_matches('\n').to_string();
            if !t.is_empty() {
                t.push_str("\n\n");
            }
            t.push_str(&block);
            t.push('\n');
            t
        }
    }
}

/// The block's lines with each `updated D` turned into its age on `today`: `(feedback, 3d ago)`.
pub fn aged(line: &str, today: NaiveDate) -> String {
    let Some(at) = line.find("updated ") else { return line.to_string() };
    let day: String = line[at + 8..].chars().take(10).collect();
    let Some(age) = age_of(&day, today) else { return line.to_string() };
    format!("{}{age}{}", &line[..at], &line[at + 8 + day.len()..])
}

/// Brings MEMORY.md's index in step with the topic files, when there is something to bring: the file exists and has
/// the block, or `add` says to start one. The new text of MEMORY.md, `None` when it is as it should be (nothing to
/// write).
pub fn refreshed(folder: &Path, main_text: Option<&str>, add: bool) -> Option<String> {
    let lines = index_lines(folder);
    let text = main_text?;
    if !text.contains(BLOCK_START) && !add {
        return None;
    }
    if !text.contains(BLOCK_START) && lines.is_empty() {
        return None;
    }
    let after = with_index(text, &lines);
    (after != text).then_some(after)
}
