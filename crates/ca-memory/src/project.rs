//! The project's long memory, kept in the repository: `.remember/MEMORY.md` (what the project is, how it builds, tests
//! and runs, its conventions, decisions and why, where the work stands, lessons), with topic files beside it. Read at
//! each session's start (MEMORY.md whole, up to a size; the topic files listed), kept current by the agent with
//! `remember_project`, and shared with the team when the folder is committed.

use std::path::{Path, PathBuf};

pub const FOLDER: &str = ".remember";
pub const MAIN: &str = "MEMORY.md";
/// What of MEMORY.md the prompt takes, and how many topic files it lists.
pub const PROMPT_CHARS: usize = 12_000;
const MOST_LISTED: usize = 40;
/// The most one section may hold, and a whole file.
pub const SECTION_CHARS: usize = 20_000;
pub const FILE_CHARS: usize = 200_000;

const INSTRUCTIONS: &str = "This project keeps its long memory in .remember/, in the repository; MEMORY.md is read at every session's start. Keep it current with remember_project as you work: how to build, test and run, conventions, decisions and why, where the work stands, lessons (what the person corrected). MEMORY.md is a short index: details go in topic files (.remember/<topic>.md). Facts, not a diary; replace what is out of date (replace: true). Never secrets.";

const NONE_YET: &str = "This project has no long memory yet. When you learn what a later session should know (how it builds and tests, a decision and why, where the work stands), keep it with remember_project: it starts .remember/MEMORY.md, in the repository.";

/// `text` cut to at most `max` bytes, on a line boundary (the last line that fits whole).
pub fn cut_lines(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut at = max;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let head = &text[..at];
    // A line cut in two is dropped, unless it is all there is.
    let end = if text[at..].starts_with('\n') { at } else { head.rfind('\n').unwrap_or(at) };
    text[..end].trim_end().to_string()
}

/// Where a folder's project memory is: at its repository's root (a session in a subfolder shares it), else the folder.
pub fn root(folder: &Path) -> PathBuf {
    crate::keys::git_root(folder).unwrap_or_else(|| folder.to_path_buf())
}

/// The prompt's part: MEMORY.md as it is now (cut past a size) and the topic files, or how to start it.
pub fn for_prompt(root: &Path) -> String {
    for_prompt_at(root, chrono::Local::now().date_naive(), PROMPT_CHARS)
}

/// [`for_prompt`] on a given day, with at most `cap` characters of MEMORY.md. Its index block (the topic files, one line
/// each) comes first, so that a cut drops the prose and never the index.
pub fn for_prompt_at(root: &Path, today: chrono::NaiveDate, cap: usize) -> String {
    let folder = root.join(FOLDER);
    let main = folder.join(MAIN);
    let Ok(text) = std::fs::read_to_string(&main) else {
        // No MEMORY.md, and topic files may be there (the automatic capture keeps its facts in them).
        let mut md = format!("\n# Project memory ({FOLDER}/)\n\n{NONE_YET}\n");
        md.push_str(&topic_list(&folder, &main, today));
        return md;
    };
    let (prose, index) = crate::typed::split_index(text.trim());
    let mut text = prose;
    let mut block = String::new();
    // The index is read from the topic files as they are now: one added by hand or pulled since the last write is in it.
    if index.is_some() {
        let all = crate::typed::index_lines(&folder);
        // At most half of what the prompt takes of MEMORY.md; the rest is said in a line.
        let (mut shown, mut used) = (Vec::new(), 0);
        for l in &all {
            if used + l.len() + 1 > cap / 2 && !shown.is_empty() {
                break;
            }
            used += l.len() + 1;
            shown.push(crate::typed::aged(l, today));
        }
        if shown.len() < all.len() {
            shown.push(format!("- … and {} more topic files ({FOLDER}/ lists them)", all.len() - shown.len()));
        }
        if !shown.is_empty() {
            block = format!("### Topic files (read_file one when it matters)\n\n{}\n\n", shown.join("\n"));
        }
    }
    let total = text.len() + block.len();
    if total > cap {
        text = cut_lines(&text, cap.saturating_sub(block.len()).max(cap / 4));
        text.push_str(&format!("\n\n[… MEMORY.md goes on ({total} characters): read_file {FOLDER}/{MAIN} for the rest, and keep it shorter: move details into topic files.]"));
    }
    let mut md = format!(
        "\n# Project memory ({FOLDER}/)\n\n{INSTRUCTIONS}\n\n## {FOLDER}/{MAIN}, as this session started\n\n{block}{text}\n"
    );
    // The index lists the topic files already.
    if block.is_empty() {
        md.push_str(&topic_list(&folder, &main, today));
    }
    md
}

/// The topic files as the prompt lists them (empty when there are none).
fn topic_list(folder: &Path, main: &Path, today: chrono::NaiveDate) -> String {
    let topics = topics(folder, main, today);
    let mut md = String::new();
    if !topics.is_empty() {
        md.push_str("\n## Its topic files (read_file one when it matters)\n");
        for t in topics.iter().take(MOST_LISTED) {
            md.push_str(&format!("- {t}\n"));
        }
        if topics.len() > MOST_LISTED {
            md.push_str("- … and more (list_dir .remember).\n");
        }
    }
    md
}

/// The Markdown files of `.remember/` (MEMORY.md too), by path.
pub fn markdown_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "md") {
                files.push(p);
            }
        }
    }
    files.sort();
    files
}

/// The topic files: each with its first line, or, when it has front matter, `(type, age): description`.
fn topics(folder: &Path, main: &Path, today: chrono::NaiveDate) -> Vec<String> {
    let files: Vec<PathBuf> =
        markdown_files(folder).into_iter().filter(|p| p != main && p.file_name().is_none_or(|n| n != MAIN)).collect();
    files
        .iter()
        .map(|f| {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let front = crate::typed::parse(&text);
            let first = front.description.clone().or_else(|| crate::typed::heading_of(&text)).unwrap_or_default();
            let rel = f.strip_prefix(folder).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            let first: String = first.chars().take(100).collect();
            let tag = crate::typed::tag(&front, today);
            let tag = if tag.is_empty() { String::new() } else { format!(" {tag}") };
            format!("{FOLDER}/{rel}{tag}: {first}")
        })
        .collect()
}

/// One bullet of a memory file: a line `- text` outside the index block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bullet {
    /// The file, as a path inside `.remember/` with `/`.
    pub file: String,
    /// The bullet's id (8 hex digits of its words).
    pub id: String,
    pub text: String,
    /// The day its file says it was kept, when it says.
    pub updated: Option<String>,
}

/// Whether a line is a bullet, and its text.
fn bullet_text(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let t = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "))?.trim();
    (t.chars().count() >= 3).then_some(t)
}

/// The lines of a text that are bullets, with their place, leaving the generated index out.
fn bullet_lines(text: &str) -> Vec<(usize, &str)> {
    let mut inside = false;
    let mut fenced = false;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
        } else if fenced {
            continue;
        } else if line.contains(crate::typed::BLOCK_START) {
            inside = true;
        } else if line.contains(crate::typed::BLOCK_END) {
            inside = false;
        } else if !inside && let Some(t) = bullet_text(line) {
            out.push((i, t));
        }
    }
    out
}

/// The most bullets one listing reads.
const MOST_BULLETS: usize = 1_500;

/// Every bullet of the memory files of `.remember/` (MEMORY.md too), by file and place.
pub fn bullets(folder: &Path) -> Vec<Bullet> {
    let mut out = Vec::new();
    for f in markdown_files(folder) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let file = f.strip_prefix(folder).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let updated = crate::typed::parse(&text).updated;
        for (_, t) in bullet_lines(&text) {
            out.push(Bullet {
                file: file.clone(),
                id: crate::local::id_of(t),
                text: t.to_string(),
                updated: updated.clone(),
            });
            if out.len() >= MOST_BULLETS {
                return out;
            }
        }
    }
    out
}

/// A file's text with the bullet whose id is `id` rewritten to `new` (taken out when `new` is `None`), the rest of it
/// as it was; and the bullet's old text. `None` when no bullet has that id.
pub fn replace_bullet_in(text: &str, id: &str, new: Option<&str>) -> Option<(String, String)> {
    let (at, old) = bullet_lines(text).into_iter().find(|(_, t)| crate::local::id_of(t) == id)?;
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    match new {
        Some(n) => {
            let line = &lines[at];
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            let marker = if line.trim_start().starts_with("* ") { "* " } else { "- " };
            lines[at] = format!("{indent}{marker}{}", n.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        None => {
            lines.remove(at);
        }
    }
    Some((lines.join(nl) + nl, old.to_string()))
}

/// A memory file's path inside `.remember` (MEMORY.md, or a topic file), or why it is not one.
pub fn file_of(root: &Path, name: Option<&str>) -> Result<PathBuf, String> {
    let mut file = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(MAIN).replace('\\', "/");
    if let Some(rest) = file.strip_prefix(&format!("{FOLDER}/")) {
        file = rest.to_string();
    }
    if !file.to_ascii_lowercase().ends_with(".md") || file.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(format!("A memory file is a Markdown file inside {FOLDER}/ (e.g. MEMORY.md, architecture.md)."));
    }
    Ok(root.join(FOLDER).join(file))
}

/// A write to `.remember/` ready to make: the file, its name and its text after.
pub struct Prepared {
    pub file: PathBuf,
    pub name: String,
    pub after: String,
}

/// A section of a memory file added to or replaced, checked against the sizes a section and a file may have: what the
/// `remember_project` tool and the automatic capture both write.
pub fn prepare(root: &Path, file: Option<&str>, section: &str, text: &str, replace: bool) -> Result<Prepared, String> {
    prepare_on(root, file, section, text, replace, None)
}

/// How a write marks the topic file it makes: today's day goes into `updated`, and a file with no front matter gets
/// one (`add`) or is left plain.
#[derive(Debug, Clone, Copy)]
pub struct Stamp {
    pub today: chrono::NaiveDate,
    pub add: bool,
}

/// [`prepare`], and the file's front matter brought up to date (never MEMORY.md's: its prose is the person's).
pub fn prepare_on(
    root: &Path,
    file: Option<&str>,
    section: &str,
    text: &str,
    replace: bool,
    stamp: Option<Stamp>,
) -> Result<Prepared, String> {
    if text.len() > SECTION_CHARS {
        return Err(format!("A section holds at most {SECTION_CHARS} characters: put details in a topic file."));
    }
    let file = file_of(root, file)?;
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let existing = std::fs::read_to_string(&file).unwrap_or_default();
    let mut after = keep(&existing, &name, section, text, replace);
    if let Some(st) = stamp.filter(|_| name != MAIN) {
        after = crate::typed::touch(&after, &name, crate::typed::type_for(&name), st.today, st.add);
    }
    if after.len() > FILE_CHARS {
        return Err(format!("{name} would pass {FILE_CHARS} characters: move details into a topic file."));
    }
    Ok(Prepared { file, name, after })
}

/// A section of a memory file added to (or replaced): the file and the section made when they are not there yet. The
/// file's text after.
pub fn keep(existing: &str, file_name: &str, section: &str, text: &str, replace: bool) -> String {
    let heading = format!("## {}", section.trim().trim_start_matches('#').trim());
    let mut lines: Vec<String> = if existing.is_empty() {
        if file_name == MAIN {
            vec![
                "# Project memory".into(),
                String::new(),
                "What sessions of Code Arena learned about this project, for the next ones (kept with remember_project; edit it freely).".into(),
            ]
        } else {
            let stem =
                Path::new(file_name).file_stem().map(|s| s.to_string_lossy().replace('-', " ")).unwrap_or_default();
            vec![format!("# {stem}")]
        }
    } else {
        existing.replace("\r\n", "\n").trim_end_matches('\n').split('\n').map(str::to_string).collect()
    };
    let body: Vec<String> = text.replace("\r\n", "\n").trim_matches('\n').split('\n').map(str::to_string).collect();
    let Some(at) = lines.iter().position(|l| l.trim().eq_ignore_ascii_case(&heading)) else {
        lines.push(String::new());
        lines.push(heading);
        lines.push(String::new());
        lines.extend(body);
        return lines.join("\n") + "\n";
    };
    // The section runs to the next heading of its level or above.
    let end = lines[at + 1..]
        .iter()
        .position(|l| l.starts_with("# ") || l.starts_with("## "))
        .map(|p| at + 1 + p)
        .unwrap_or(lines.len());
    if replace {
        let mut new = vec![String::new()];
        new.extend(body);
        new.push(String::new());
        lines.splice(at + 1..end, new);
    } else {
        // After the section's last line with words, so blank lines stay where they were.
        let mut last = end - 1;
        while last > at && lines[last].trim().is_empty() {
            last -= 1;
        }
        let mut new = Vec::new();
        if last == at {
            new.push(String::new());
        }
        new.extend(body);
        lines.splice(last + 1..last + 1, new);
    }
    lines.join("\n").trim_end_matches('\n').to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_made_added_to_and_replaced() {
        let t = keep("", MAIN, "How to build", "cargo build", false);
        assert!(t.starts_with("# Project memory\n"));
        assert!(t.ends_with("## How to build\n\ncargo build\n"));
        let t = keep(&t, MAIN, "Decisions", "SQLite for sessions: one file, WAL.", false);
        let t = keep(&t, MAIN, "how to build", "make ci runs the gate", false);
        assert!(t.contains("## How to build\n\ncargo build\nmake ci runs the gate\n\n## Decisions"), "{t}");
        let t = keep(&t, MAIN, "How to build", "make ci", true);
        assert!(t.contains("## How to build\n\nmake ci\n\n## Decisions"), "{t}");
        assert!(!t.contains("cargo build"));
        let topic = keep("", "architecture.md", "Crates", "ca-core first", false);
        assert!(topic.starts_with("# architecture\n"));
    }

    #[test]
    fn only_markdown_files_inside_the_folder() {
        let r = Path::new("/repo");
        assert_eq!(file_of(r, None), Ok(PathBuf::from("/repo/.remember/MEMORY.md")));
        assert_eq!(file_of(r, Some(".remember/arch.md")), Ok(PathBuf::from("/repo/.remember/arch.md")));
        assert!(file_of(r, Some("../notes.md")).is_err());
        assert!(file_of(r, Some("x.txt")).is_err());
    }

    #[test]
    fn the_prompt_reads_it_whole_and_lists_the_topics() {
        let d = tempfile::tempdir().expect("temp");
        assert!(for_prompt(d.path()).contains("no long memory yet"));
        std::fs::create_dir_all(d.path().join(FOLDER)).expect("mkdir");
        std::fs::write(d.path().join(FOLDER).join(MAIN), "# Project memory\n\n## How to build\n\nmake ci\n")
            .expect("w");
        std::fs::write(d.path().join(FOLDER).join("architecture.md"), "# The crates\n").expect("w");
        let p = for_prompt(d.path());
        assert!(p.contains("## How to build\n\nmake ci"));
        assert!(p.contains("- .remember/architecture.md: The crates"));
    }
}
