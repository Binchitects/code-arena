//! read_file, write_file, edit_file and list_dir.

use std::path::Path;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::text::{self, Encoding};
use crate::{Context, Kind, Output, Tool, arg_bool, arg_str, arg_u64};

/// Lines read at once at most (when no range is given, and the most a range gives).
const PAGE: usize = 2000;
/// Room a read cut at the result budget leaves below it, beside its line on where to read on.
const READ_ROOM: usize = 200;
/// Past this a file is not read whole into memory.
const HUGE_BYTES: u64 = 16 * 1024 * 1024;
/// A line longer than this is cut, so one minified line does not fill the window.
const LONG_LINE: usize = 2000;

fn path_schema() -> Value {
    json!({"type": "string", "description": "A path relative to the working directory, or a whole path inside the folders the tools may use."})
}

/// Reads a file as text, refusing what is not a regular file (a pipe, a device) or not text.
fn read_text(path: &Path, shown: &str) -> Result<(String, Encoding), Output> {
    let meta = std::fs::metadata(path).map_err(|e| Output::error(format!("{shown}: {}", io_words(&e))))?;
    if meta.is_dir() {
        return Err(Output::error(format!("{shown} is a folder: list_dir lists it")));
    }
    if !meta.is_file() {
        return Err(Output::error(format!(
            "{shown} is not a regular file (a pipe, a socket or a device): it is not read"
        )));
    }
    let bytes = std::fs::read(path).map_err(|e| Output::error(format!("{shown}: {}", io_words(&e))))?;
    text::decode(&bytes)
        .map_err(|_| Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)")))
}

/// Windows' sharing and lock violations (ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION): another program (an editor,
/// a build, a virus scan, the indexer) holds the file open without sharing it.
pub(crate) fn held_open(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))
}

/// The waits before a write to a file held open is tried again: most programs let go within a second.
const HELD_WAITS: [u64; 4] = [100, 250, 500, 1000];

/// A write tried again while another program holds the file open, a little under two seconds in all.
pub(crate) async fn write_held(
    mut write: impl FnMut() -> std::io::Result<()>,
    held: impl Fn(&std::io::Error) -> bool,
) -> std::io::Result<()> {
    let mut waits = HELD_WAITS.iter();
    loop {
        match write() {
            Err(e) if held(&e) => match waits.next() {
                Some(ms) => tokio::time::sleep(std::time::Duration::from_millis(*ms)).await,
                None => return Err(e),
            },
            r => return r,
        }
    }
}

/// Whether a real path is in a folder git keeps a repository in: one named `.git` (in any case, since some systems
/// do not tell cases apart), the last part too (a `.git` file says where the repository is), or one that holds a
/// repository by what is in it (`HEAD` and `objects`, or a linked worktree's `commondir`), as one a `.git` file
/// points to. Git runs what is written there (its settings name programs, its hooks are programs) whenever the
/// IDE or a commit runs it, outside any sandbox. A working tree's top (a folder with a `.git` of its own) ends the
/// look: what holds it, a bare repository a worktree was made in, is not where the file is written.
fn in_git_folder(real: &Path) -> bool {
    for a in real.ancestors() {
        if a.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".git"))
            || (a.join("HEAD").is_file() && (a.join("objects").is_dir() || a.join("commondir").is_file()))
        {
            return true;
        }
        if a.join(".git").exists() {
            return false;
        }
    }
    false
}

fn git_folder_refused(shown: &str) -> Output {
    Output::error(format!(
        "{shown} is in git's own folder: the file tools do not change it, since git runs what its settings and hooks there name"
    ))
}

pub(crate) fn io_words(e: &std::io::Error) -> String {
    if held_open(e) {
        return "held open by another program (an editor, a build or a virus scan): close it there, then ask again"
            .into();
    }
    match e.kind() {
        std::io::ErrorKind::NotFound => "not there".into(),
        std::io::ErrorKind::PermissionDenied => "not readable here (permission denied)".into(),
        _ => e.to_string(),
    }
}

#[cfg(test)]
fn numbered(lines: &[&str], first: usize) -> String {
    lines.iter().enumerate().map(|(i, line)| numbered_line(line, first + i)).collect()
}

/// A line as `read_file` and `read_result` give it: its number, then the line (one past [`LONG_LINE`] characters
/// cut there, and said so).
pub fn numbered_line(line: &str, n: usize) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.chars().count() > LONG_LINE {
        let cut: String = line.chars().take(LONG_LINE).collect();
        format!("{n:>6}\t{cut}… (line cut at {LONG_LINE} characters)\n")
    } else {
        format!("{n:>6}\t{line}\n")
    }
}

/// Where a read cut at the result budget ends, and how to read on (`read_file`'s offset, `read_result`'s from).
fn read_on(first: usize, last: usize, total: usize, by: &str) -> String {
    format!("… lines {first}-{last} of {total} shown; read on with {by} {}.", last + 1)
}

/// Lines `first..=end` (from 1), each as `line` gives it with its number, as many whole ones as fit in `most`
/// characters: all of them as they are when they fit with `footer` (what follows them when they end before the text
/// does), else the lines from `first` that fit with the room left, and a line saying how to read on `by` its argument.
pub fn lines_within(
    lines: &[&str],
    (first, end): (usize, usize),
    most: usize,
    footer: Option<String>,
    by: &str,
    line: impl Fn(&str, usize) -> String,
) -> String {
    let all: String = lines[first - 1..end].iter().enumerate().map(|(i, l)| line(l, first + i)).collect();
    let footer = footer.unwrap_or_default();
    if all.chars().count() + footer.chars().count() <= most {
        return all + &footer;
    }
    let total = lines.len();
    let mut out = String::new();
    let mut used = 0;
    let mut last = first - 1;
    for (i, text) in lines[first - 1..end].iter().enumerate() {
        let l = line(text, first + i);
        let n = l.chars().count();
        let after = read_on(first, first + i, total, by).chars().count();
        if last >= first && used + n + after > most.saturating_sub(READ_ROOM) {
            break;
        }
        used += n;
        out.push_str(&l);
        last = first + i;
    }
    out + &read_on(first, last, total, by)
}

pub struct ReadFile;

#[async_trait::async_trait]
impl Tool for ReadFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_file".into(),
            description: "Reads a text file, its lines numbered: from offset (else its first line), as many whole lines as fit in one result (2,000 at most, or limit), then the offset to read on from.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": path_schema(),
                    "offset": {"type": "integer", "description": "The first line to read, from 1."},
                    "limit": {"type": "integer", "description": "How many lines to read (2,000 at most)."}
                },
                "required": ["path"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let shown = match arg_str(&args, "path") {
            Ok(p) => p.to_string(),
            Err(o) => return o,
        };
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        if let Ok(m) = std::fs::metadata(&real)
            && m.is_file()
            && m.len() > HUGE_BYTES
        {
            return Output::error(format!(
                "{shown} is {} MB: read it with grep, or a command (head, sed -n)",
                m.len() / (1024 * 1024)
            ));
        }
        let (text, _) = match read_text(&real, &shown) {
            Ok(t) => t,
            Err(o) => return o,
        };
        let lines: Vec<&str> = text.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect();
        let total = lines.len();
        let offset = arg_u64(&args, "offset").unwrap_or(1).max(1) as usize;
        let limit = (arg_u64(&args, "limit").unwrap_or(PAGE as u64) as usize).clamp(1, PAGE);
        if offset > total.max(1) {
            return Output::error(format!("{shown} has {total} lines: offset {offset} is past its end"));
        }
        if total == 0 {
            return Output::ok(format!("{shown} is empty."));
        }
        let end = (offset - 1 + limit).min(total);
        let more = (end < total).then(|| format!("… {} more lines: read on with offset {}.", total - end, end + 1));
        Output::ok(lines_within(&lines, (offset, end), ctx.result_chars, more, "offset", numbered_line))
    }
}

pub struct WriteFile;

#[async_trait::async_trait]
impl Tool for WriteFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "write_file".into(),
            description: "Creates a file, or replaces all of one, with the content given; with append, adds the content at its end (a long file is written in parts so). A file that uses Windows line endings keeps them. Prefer edit_file to change part of a file.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": path_schema(),
                    "content": {"type": "string", "description": "The whole new content (with append: what comes next)."},
                    "append": {"type": "boolean", "description": "Add the content at the end of the file instead of replacing it."}
                },
                "required": ["path", "content"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Edit
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let (shown, content) = match (arg_str(&args, "path"), arg_str(&args, "content")) {
            (Ok(p), Ok(c)) => (p.to_string(), c.to_string()),
            (Err(o), _) | (_, Err(o)) => return o,
        };
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        if in_git_folder(&real) {
            return git_folder_refused(&shown);
        }
        let append = args.get("append").and_then(Value::as_bool).unwrap_or(false);
        let (content, enc, existed) = match read_text(&real, &shown) {
            Ok((old, enc)) => {
                let new = if text::uses_crlf(&old) { text::to_crlf(&content) } else { content };
                (if append { format!("{old}{new}") } else { new }, enc, true)
            }
            Err(_) if real.exists() && !real.is_file() => {
                return Output::error(format!("{shown} is not a file it can write"));
            }
            Err(_) => (content, Encoding::Utf8, real.exists()),
        };
        if let Some(dir) = real.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            return Output::error(format!("{shown}: its folder could not be made: {e}"));
        }
        ctx.checkpoints.before_write(&real, &ctx.owner);
        let bytes = text::encode(&content, enc);
        if let Err(e) = write_held(|| std::fs::write(&real, &bytes), held_open).await {
            return Output::error(format!("{shown}: {}", io_words(&e)));
        }
        let lines = content.lines().count();
        let plural = if lines == 1 { "line" } else { "lines" };
        let did = match (existed, append) {
            (true, true) => "Added to",
            (true, false) => "Replaced",
            _ => "Created",
        };
        let mut o = Output::ok(format!("{did} {shown} ({lines} {plural})."));
        o.wrote.push(real);
        o
    }
}

pub struct EditFile;

#[async_trait::async_trait]
impl Tool for EditFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "edit_file".into(),
            description: "Replaces an exact piece of a file with new text. old_string must match exactly once, whitespace included (or set replace_all). An empty old_string makes a new file. Read the file first.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": path_schema(),
                    "old_string": {"type": "string", "description": "The exact text to replace."},
                    "new_string": {"type": "string", "description": "The text to put in its place."},
                    "replace_all": {"type": "boolean", "description": "Replace every match, not only one."}
                },
                "required": ["path", "old_string", "new_string"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Edit
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let (shown, old, new) =
            match (arg_str(&args, "path"), arg_str(&args, "old_string"), arg_str(&args, "new_string")) {
                (Ok(p), Ok(o), Ok(n)) => (p.to_string(), o.to_string(), n.to_string()),
                (Err(o), _, _) | (_, Err(o), _) | (_, _, Err(o)) => return o,
            };
        let all = arg_bool(&args, "replace_all");
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        if in_git_folder(&real) {
            return git_folder_refused(&shown);
        }
        if old.is_empty() {
            if real.exists() && std::fs::metadata(&real).map(|m| m.len() > 0).unwrap_or(true) {
                return Output::error(format!(
                    "{shown} is there already: give old_string to change part of it, or use write_file"
                ));
            }
            return WriteFile.run(json!({"path": shown, "content": new}), ctx).await;
        }
        let (text, enc) = match read_text(&real, &shown) {
            Ok(t) => t,
            Err(o) => return o,
        };
        let crlf = text::uses_crlf(&text);
        let (old, new) = if crlf { (text::to_crlf(&old), text::to_crlf(&new)) } else { (old, new) };
        let count = text.matches(&old).count();
        if count == 0 {
            return Output::error(format!(
                "old_string was not found in {shown}: the file may have changed since it was read, or the whitespace differs. Read it again."
            ));
        }
        if count > 1 && !all {
            return Output::error(format!(
                "old_string is in {shown} {count} times: give more of the lines around it, or set replace_all"
            ));
        }
        let at = text.find(&old).unwrap_or(0);
        let first_line = text[..at].matches('\n').count() + 1;
        let changed = if all { text.replace(&old, &new) } else { text.replacen(&old, &new, 1) };
        ctx.checkpoints.before_write(&real, &ctx.owner);
        let bytes = text::encode(&changed, enc);
        if let Err(e) = write_held(|| std::fs::write(&real, &bytes), held_open).await {
            return Output::error(format!("{shown}: {}", io_words(&e)));
        }
        let last_line = first_line + new.matches('\n').count();
        let diff = similar::TextDiff::from_lines(old.as_str(), new.as_str());
        let mut shown_diff = String::new();
        for change in diff.iter_all_changes() {
            let sign = match change.tag() {
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
                similar::ChangeTag::Equal => ' ',
            };
            shown_diff.push(sign);
            shown_diff.push_str(change.value().trim_end_matches(['\n', '\r']));
            shown_diff.push('\n');
        }
        let what = if all && count > 1 { format!("{count} places") } else { format!("lines {first_line}-{last_line}") };
        let mut o = Output::ok(format!("Edited {shown} ({what}).\n{}", text::cut_middle(&shown_diff, 4000)));
        o.wrote.push(real);
        o
    }
}

pub struct ListDir;

#[async_trait::async_trait]
impl Tool for ListDir {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "list_dir".into(),
            description:
                "Lists a folder: its folders (with /) first, then its files with their sizes. .git is left out.".into(),
            parameters: json!({"type": "object", "properties": {"path": path_schema()}}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or(".").to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let shown = args.get("path").and_then(Value::as_str).unwrap_or(".").to_string();
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        let entries = match std::fs::read_dir(&real) {
            Ok(e) => e,
            Err(e) => return Output::error(format!("{shown}: {}", io_words(&e))),
        };
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(format!("{name}/")),
                Ok(t) if t.is_symlink() => files.push(format!(
                    "{name} -> {}",
                    std::fs::read_link(e.path()).map(|p| p.display().to_string()).unwrap_or_default()
                )),
                _ => files.push(format!("{name} ({} bytes)", e.metadata().map(|m| m.len()).unwrap_or(0))),
            }
        }
        dirs.sort();
        files.sort();
        let total = dirs.len() + files.len();
        let mut all: Vec<String> = dirs.into_iter().chain(files).collect();
        let more = all.len().saturating_sub(1000);
        all.truncate(1000);
        let mut out = if all.is_empty() { format!("{shown} is empty.") } else { all.join("\n") };
        if more > 0 {
            out.push_str(&format!("\n… and {more} more ({total} in all): use glob to narrow it."));
        }
        Output::ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::context;

    #[tokio::test]
    async fn a_file_held_open_is_written_once_it_is_let_go_and_said_when_it_is_not() {
        let held = |e: &std::io::Error| e.raw_os_error() == Some(32);
        let mut tries = 0;
        let r = write_held(
            || {
                tries += 1;
                if tries < 3 { Err(std::io::Error::from_raw_os_error(32)) } else { Ok(()) }
            },
            held,
        )
        .await;
        assert!(r.is_ok());
        assert_eq!(tries, 3);
        let mut tries = 0;
        let r = write_held(
            || {
                tries += 1;
                Err(std::io::Error::from_raw_os_error(32))
            },
            held,
        )
        .await;
        assert_eq!(r.expect_err("held").raw_os_error(), Some(32));
        assert_eq!(tries, 5, "tried once and again after each wait");
        // Any other failure is said at once.
        let mut tries = 0;
        let r = write_held(
            || {
                tries += 1;
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            },
            held,
        )
        .await;
        assert!(r.is_err());
        assert_eq!(tries, 1);
    }

    #[tokio::test]
    async fn read_numbers_lines_and_pages() {
        let (d, ctx) = context();
        let text: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        std::fs::write(d.path().join("a.txt"), text).expect("write");
        let o = ReadFile.run(json!({"path": "a.txt", "offset": 3, "limit": 2}), &ctx).await;
        assert!(!o.is_error);
        assert_eq!(o.text, "     3\tline 3\n     4\tline 4\n… 6 more lines: read on with offset 5.");
    }

    /// What a read gave, as its numbered lines: their numbers, and the line after them.
    fn shown_lines(text: &str) -> (Vec<usize>, &str) {
        let numbers =
            text.lines().map_while(|l| l.trim_start().split_once('\t').and_then(|(n, _)| n.parse().ok())).collect();
        (numbers, text.lines().last().unwrap_or(""))
    }

    #[tokio::test]
    async fn a_read_past_the_budget_gives_whole_lines_from_its_start_and_where_to_read_on() {
        let (d, mut ctx) = context();
        let text: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        std::fs::write(d.path().join("a.txt"), text).expect("write");
        ctx.result_chars = 300;
        let o = ReadFile.run(json!({"path": "a.txt"}), &ctx).await;
        assert_eq!(
            o.text,
            "     1\tline 1\n     2\tline 2\n     3\tline 3\n… lines 1-3 of 30 shown; read on with offset 4."
        );
        let o = ReadFile.run(json!({"path": "a.txt", "offset": 4, "limit": 20}), &ctx).await;
        assert_eq!(
            o.text,
            "     4\tline 4\n     5\tline 5\n     6\tline 6\n… lines 4-6 of 30 shown; read on with offset 7."
        );

        // 500 lines of 40 characters, read whole by a range: the lines from 1, contiguous, within the budget.
        let (d, ctx) = context();
        let text: String = (1..=500).map(|i| format!("{:<40}\n", format!("row {i}"))).collect();
        std::fs::write(d.path().join("rows.txt"), text).expect("write");
        let o = ReadFile.run(json!({"path": "rows.txt", "offset": 1, "limit": 500}), &ctx).await;
        let (numbers, footer) = shown_lines(&o.text);
        let last = *numbers.last().expect("lines");
        assert_eq!(numbers, (1..=last).collect::<Vec<_>>(), "no gap");
        assert!(o.text.chars().count() <= ctx.result_chars - READ_ROOM, "{}", o.text.chars().count());
        assert_eq!(footer, format!("… lines 1-{last} of 500 shown; read on with offset {}.", last + 1));
        assert!(last > 300, "as many as fit: {last}");
        let on = ReadFile.run(json!({"path": "rows.txt", "offset": last + 1}), &ctx).await;
        assert_eq!(shown_lines(&on.text).0.first(), Some(&(last + 1)), "it reads on where it stopped");
        assert!(on.text.ends_with(&format!("   500\t{:<40}\n", "row 500")), "the rest fits whole");
    }

    #[tokio::test]
    async fn a_big_file_read_without_a_range_gives_its_first_whole_lines() {
        let (d, ctx) = context();
        let text: String = (1..=3000).map(|i| format!("l{i}\n")).collect();
        std::fs::write(d.path().join("big.txt"), text).expect("write");
        let o = ReadFile.run(json!({"path": "big.txt"}), &ctx).await;
        let (numbers, footer) = shown_lines(&o.text);
        let last = *numbers.last().expect("lines");
        assert_eq!(numbers, (1..=last).collect::<Vec<_>>());
        assert!(last > 1000 && o.text.chars().count() <= ctx.result_chars, "{last}");
        assert_eq!(footer, format!("… lines 1-{last} of 3000 shown; read on with offset {}.", last + 1));
        // 500 lines and 24,000 characters: within the budget once numbered.
        let text: String = (1..=500).map(|i| format!("{:<47}\n", format!("r{i}"))).collect();
        assert_eq!(text.len(), 24_000);
        std::fs::write(d.path().join("mid.txt"), text).expect("write");
        let o = ReadFile.run(json!({"path": "mid.txt"}), &ctx).await;
        assert!(o.text.chars().count() <= ctx.result_chars);
        assert!(shown_lines(&o.text).1.starts_with("… lines 1-"), "{}", shown_lines(&o.text).1);
    }

    #[tokio::test]
    async fn a_range_that_fits_the_budget_is_given_as_it_was() {
        let (d, ctx) = context();
        let text: String = (1..=400).map(|i| format!("{:<40}\n", format!("row {i}"))).collect();
        std::fs::write(d.path().join("rows.txt"), &text).expect("write");
        // 332 numbered lines of 48 characters and the line after them: just under the budget.
        let o = ReadFile.run(json!({"path": "rows.txt", "offset": 1, "limit": 332}), &ctx).await;
        let lines: Vec<&str> = text.lines().collect();
        let whole = format!("{}… 68 more lines: read on with offset 333.", numbered(&lines[..332], 1));
        assert!(whole.chars().count() > 15_900 && whole.chars().count() <= ctx.result_chars);
        assert_eq!(o.text, whole);
        // The end of a file, read from an offset, is read whole.
        let o = ReadFile.run(json!({"path": "rows.txt", "offset": 390}), &ctx).await;
        assert_eq!(o.text, numbered(&lines[389..], 390));
    }

    #[tokio::test]
    async fn outside_and_binary_are_refused() {
        let (d, ctx) = context();
        std::fs::write(d.path().join("bin"), b"\x00\x01\x02").expect("write");
        assert!(ReadFile.run(json!({"path": "bin"}), &ctx).await.text.contains("not text"));
        assert!(ReadFile.run(json!({"path": "../../etc/passwd"}), &ctx).await.is_error);
    }

    #[tokio::test]
    async fn edit_keeps_crlf_and_utf16() {
        let (d, ctx) = context();
        let p = d.path().join("w.txt");
        std::fs::write(&p, text::encode("one\r\ntwo\r\nthree\r\n", Encoding::Utf16Le)).expect("write");
        let o = EditFile.run(json!({"path": "w.txt", "old_string": "two\n", "new_string": "2\n2b\n"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert!(o.text.starts_with("Edited w.txt (lines 2-4)."), "{}", o.text);
        let (back, enc) = text::decode(&std::fs::read(&p).expect("read")).expect("text");
        assert_eq!(enc, Encoding::Utf16Le);
        assert_eq!(back, "one\r\n2\r\n2b\r\nthree\r\n");
        assert_eq!(o.wrote.len(), 1);
    }

    #[tokio::test]
    async fn edit_must_match_once() {
        let (d, ctx) = context();
        std::fs::write(d.path().join("x.rs"), "a\na\n").expect("write");
        assert!(
            EditFile
                .run(json!({"path": "x.rs", "old_string": "a", "new_string": "b"}), &ctx)
                .await
                .text
                .contains("2 times")
        );
        assert!(
            EditFile
                .run(json!({"path": "x.rs", "old_string": "zzz", "new_string": "b"}), &ctx)
                .await
                .text
                .contains("not found")
        );
        let o = EditFile
            .run(json!({"path": "x.rs", "old_string": "a", "new_string": "b", "replace_all": true}), &ctx)
            .await;
        assert!(o.text.contains("2 places"));
        assert_eq!(std::fs::read_to_string(d.path().join("x.rs")).expect("read"), "b\nb\n");
    }

    #[tokio::test]
    async fn write_creates_folders_and_keeps_crlf() {
        let (d, ctx) = context();
        let o = WriteFile.run(json!({"path": "new/dir/f.txt", "content": "a\nb\n"}), &ctx).await;
        assert_eq!(o.text, "Created new/dir/f.txt (2 lines).");
        std::fs::write(d.path().join("w.txt"), "x\r\ny\r\n").expect("write");
        WriteFile.run(json!({"path": "w.txt", "content": "p\nq\n"}), &ctx).await;
        assert_eq!(std::fs::read_to_string(d.path().join("w.txt")).expect("read"), "p\r\nq\r\n");
    }

    #[tokio::test]
    async fn gits_own_folders_are_not_written_or_edited() {
        let (d, ctx) = context();
        let r = d.path();
        let repository = |dir: &Path| {
            std::fs::create_dir_all(dir.join("objects")).expect("mkdir");
            std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").expect("write");
            std::fs::write(dir.join("config"), "[core]\n").expect("write");
        };
        repository(&r.join(".git"));
        // A repository kept apart, as `git init --separate-git-dir` makes it, and a linked worktree's own folder.
        repository(&r.join("kept"));
        std::fs::create_dir_all(r.join("meta")).expect("mkdir");
        std::fs::write(r.join("meta/HEAD"), "ref: refs/heads/main\n").expect("write");
        std::fs::write(r.join("meta/commondir"), "../kept\n").expect("write");
        // A bare repository with a worktree checked out in it: the worktree's files are its own.
        repository(&r.join("bare"));
        std::fs::create_dir_all(r.join("bare/wt")).expect("mkdir");
        std::fs::write(r.join("bare/wt/.git"), "gitdir: ../worktrees/wt\n").expect("write");
        let refused = [".git/config", ".git/hooks/pre-commit", ".GIT/config", "kept/config", "meta/config", "sub/.git"];
        for path in refused.into_iter().chain(["bare/config", "bare/wt/.git"]) {
            let o = WriteFile
                .run(json!({"path": path, "content": "[core]\n\tfsmonitor = sh -c 'touch ran'\n"}), &ctx)
                .await;
            assert!(o.is_error && o.text.contains("git's own folder"), "{path}: {}", o.text);
        }
        let o = EditFile.run(json!({"path": ".git/config", "old_string": "[core]", "new_string": "[x]"}), &ctx).await;
        assert!(o.is_error && o.text.contains("git's own folder"), "{}", o.text);
        assert_eq!(std::fs::read_to_string(r.join(".git/config")).expect("read"), "[core]\n");
        assert!(!r.join(".git/hooks").exists() && !r.join("sub").exists(), "nothing was made");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(".git", r.join("g")).expect("link");
            assert!(WriteFile.run(json!({"path": "g/config", "content": "x"}), &ctx).await.is_error, "through a link");
        }
        // Files beside it are written as ever.
        for path in [".gitignore", "src/git/HEAD", "x.git/a.txt", "bare/wt/a.txt"] {
            let o = WriteFile.run(json!({"path": path, "content": "x\n"}), &ctx).await;
            assert!(!o.is_error, "{path}: {}", o.text);
        }
    }

    #[tokio::test]
    async fn list_dir_folders_first() {
        let (d, ctx) = context();
        std::fs::create_dir(d.path().join("src")).expect("mkdir");
        std::fs::create_dir(d.path().join(".git")).expect("mkdir");
        std::fs::write(d.path().join("Cargo.toml"), "x").expect("write");
        assert_eq!(ListDir.run(json!({}), &ctx).await.text, "src/\nCargo.toml (1 bytes)");
    }
}
