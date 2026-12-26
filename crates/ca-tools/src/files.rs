//! read_file, write_file, edit_file and list_dir.

use std::path::{Path, PathBuf};

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::edit::{self, Found};
use crate::feedback::feedback;
use crate::stamps::Read;
use crate::text::{self, Encoding};
use crate::{Context, Kind, Output, Tool, arg_bool, arg_str, arg_u64, stamps};

/// Lines read at once at most (when no range is given, and the most a range gives).
const PAGE: usize = 2000;
/// Room a read cut at the result budget leaves below it, beside its line on where to read on.
const READ_ROOM: usize = 200;
/// A file of more reads than this, read from its start, is told to be worked through in parts.
const BIG_FILE_READS: usize = 3;
/// Past this a UTF-8 file is read in pages, never whole: a page costs what it holds, not what the file does.
const PAGED_FROM: u64 = 4 * 1024 * 1024;
/// A UTF-16 or UTF-32 file is read whole, so not past this.
const WIDE_MOST: u64 = 64 * 1024 * 1024;
/// Past this a file is not read at all (counting its lines once takes seconds).
const MOST_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// An outline stops reading the file past this, and says how far it got.
const OUTLINE_TIME: std::time::Duration = std::time::Duration::from_secs(30);
/// Lines an `around` read gives when no limit is.
const AROUND: usize = 40;
/// Past this edit_file and write_file do not load a file (they hold it whole, and a copy of it).
const LOAD_MOST: u64 = 64 * 1024 * 1024;
/// Room a read of a file's end leaves for its line on the lines before it.
const TAIL_ROOM: usize = 160;
/// A line longer than this is cut, so one minified line does not fill the window.
pub(crate) const LONG_LINE: usize = 2000;
/// Room a read leaves for the line with its text's tag, where edits go by line number.
const TAG_ROOM: usize = 12;

pub(crate) fn path_schema() -> Value {
    json!({"type": "string", "description": "Relative to the working directory, or a whole path."})
}

/// Reads a file as text, refusing what is not a regular file (a pipe, a device) or not text.
pub(crate) fn read_text(path: &Path, shown: &str) -> Result<(String, Encoding), Output> {
    read_text_meta(path, shown)?;
    let bytes = std::fs::read(path).map_err(|e| Output::error(format!("{shown}: {}", io_words(&e))))?;
    text::decode(&bytes)
        .map_err(|_| Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)")))
}

/// What a text file holds now; none for one that is not there, is no regular file (a pipe would never end) or is too
/// big to load.
pub(crate) fn text_now(path: &Path) -> Option<String> {
    if too_big_to_load(path, "").is_some() {
        return None;
    }
    read_text(path, "").ok().map(|(t, _)| t)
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
pub(crate) fn in_git_folder(real: &Path) -> bool {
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

pub(crate) fn git_folder_refused(shown: &str) -> Output {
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
    window_within(&lines[first - 1..end], first, lines.len(), most, footer, by, line)
}

/// [`lines_within`] for lines `window` of a text of `total` lines, the first of them line `first`: what a read of a
/// file in pages has of it.
pub fn window_within<S: AsRef<str>>(
    window: &[S],
    first: usize,
    total: usize,
    most: usize,
    footer: Option<String>,
    by: &str,
    line: impl Fn(&str, usize) -> String,
) -> String {
    let all: String = window.iter().enumerate().map(|(i, l)| line(l.as_ref(), first + i)).collect();
    let footer = footer.unwrap_or_default();
    if all.chars().count() + footer.chars().count() <= most {
        return all + &footer;
    }
    let mut out = String::new();
    let mut used = 0;
    let mut last = first - 1;
    for (i, text) in window.iter().enumerate() {
        let l = line(text.as_ref(), first + i);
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

/// The last line a read gave: `end`, or where its footer says it stopped when the result budget cut it short (the
/// line with the text's tag, and any other said after it, aside).
fn shown_last(out: &str, first: usize, end: usize) -> usize {
    let numbered = |l: &&str| edit::without_number(l).is_some();
    out.lines()
        .rev()
        .take_while(|l| !numbered(l))
        .find(|l| l.starts_with("… lines ") && l.contains(" shown"))
        .and_then(|l| l.strip_prefix("… lines "))
        .and_then(|l| l.split_once(" of "))
        .and_then(|(range, _)| range.split_once('-'))
        .and_then(|(_, last)| last.parse().ok())
        .map_or(end, |last: usize| last.max(first))
}

pub struct ReadFile;

/// Which lines a read asks for, from its arguments and the file's `total`: `(first, last)` from 1, or why not.
fn asked(args: &Value, shown: &str, total: usize) -> Result<(usize, usize), String> {
    let given = |k: &str| args.get(k).is_some_and(|v| !v.is_null());
    if [given("offset"), given("tail"), given("around")].iter().filter(|g| **g).count() > 1 {
        return Err("give one of offset, tail and around".into());
    }
    let limit = arg_u64(args, "limit").map(|l| (l as usize).clamp(1, PAGE));
    if let Some(n) = arg_u64(args, "tail") {
        let n = (n as usize).clamp(1, PAGE);
        return Ok((total.saturating_sub(n) + 1, total));
    }
    if let Some(at) = arg_u64(args, "around") {
        let at = at.max(1) as usize;
        if at > total.max(1) {
            return Err(format!("{shown} has {total} lines: line {at} is past its end"));
        }
        let n = limit.unwrap_or(AROUND);
        // About the line, moved back from the file's end so as to give as many lines.
        let first = at.saturating_sub(n / 2).min(total.saturating_sub(n) + 1).max(1);
        return Ok((first, (first - 1 + n).min(total)));
    }
    let offset = arg_u64(args, "offset").unwrap_or(1).max(1) as usize;
    if offset > total.max(1) {
        return Err(format!("{shown} has {total} lines: offset {offset} is past its end"));
    }
    Ok((offset, (offset - 1 + limit.unwrap_or(PAGE)).min(total)))
}

/// The type of picture a file is, by its first bytes; none for any other file, or one that cannot be read.
fn picture(real: &Path) -> Option<&'static str> {
    use std::io::Read as _;
    let mut head = Vec::new();
    std::fs::File::open(real).ok()?.take(16).read_to_end(&mut head).ok()?;
    ca_llm::pictures::kind_of(&head)
}

/// A read of a picture: the turn shows it, and says after these words that it does, and its size. It has no lines to read a part of.
fn read_picture(real: PathBuf, shown: &str, kind: &str, args: &Value, ctx: &Context) -> Output {
    // A program of the model's reads text, and is shown nothing.
    if ctx.result_chars == usize::MAX {
        return Output::error(format!(
            "{shown} is not text: it is a picture ({kind}). A read_file call of its own, outside a program, shows it to you."
        ));
    }
    let part = arg_bool(args, "outline")
        || ["tail", "around"].iter().any(|k| args.get(*k).is_some_and(|v| !v.is_null()))
        || arg_u64(args, "offset").is_some_and(|n| n > 1);
    if part {
        return Output::error(format!(
            "{shown} is a picture ({kind}): it has no lines. Give its path alone to be shown it."
        ));
    }
    let mut o = Output::ok(format!("{shown} is a picture ({kind})."));
    o.pictures.push(real);
    o
}

/// The file's lines as a read has them: all of them (a file read whole) or an index to read pages by.
enum Source {
    Whole(String),
    Paged(std::sync::Arc<crate::bigfile::Index>),
}

#[async_trait::async_trait]
impl Tool for ReadFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_file".into(),
            description: "Reads a text file of any size, its lines numbered: from offset (else its first line), as many whole lines as fit in one result (2,000 at most, or limit), then the offset to read on from. A big file: outline it, grep it, read around a line. A PNG, JPEG, GIF or WebP is shown to you.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": path_schema(),
                    "offset": {"type": "integer", "description": "The first line to read, from 1."},
                    "limit": {"type": "integer", "description": "How many lines to read (2,000 at most)."},
                    "tail": {"type": "integer", "description": "Read its last N lines."},
                    "around": {"type": "integer", "description": "Read limit lines (40) about this line."},
                    "outline": {"type": "boolean", "description": "Not its lines: its size, lines and kind, and a log's levels and kinds of line, CSV columns, JSON keys, a diff's files or test failures."}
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
        let size = std::fs::metadata(&real).ok().filter(|m| m.is_file()).map(|m| m.len());
        if let Some(kind) = size.and_then(|_| picture(&real)) {
            return read_picture(real, &shown, kind, &args, ctx);
        }
        if arg_bool(&args, "outline") {
            if ["offset", "limit", "tail", "around"].iter().any(|k| args.get(*k).is_some_and(|v| !v.is_null())) {
                return Output::error("outline goes alone: not with offset, limit, tail or around");
            }
            if let Err(o) = read_text_meta(&real, &shown) {
                return o;
            }
            let (real, shown, most) = (real.clone(), shown.clone(), ctx.result_chars);
            return match tokio::task::spawn_blocking(move || crate::outline::outline(&real, &shown, most, OUTLINE_TIME))
                .await
            {
                Ok(Ok(text)) => Output::ok(text),
                Ok(Err(o)) => o,
                Err(_) => Output::error("the outline stopped"),
            };
        }
        if let Some(len) = size.filter(|l| *l > MOST_BYTES) {
            return Output::error(format!(
                "{shown} is {} MB, past the 4 GB read_file reads: grep searches it, or a command (tail, sed -n)",
                len / (1024 * 1024)
            ));
        }
        // A notebook is shown as its cells, unless a program of the model's reads it (it has no result budget): that one
        // gets the file. One that is no notebook is read as the text it is.
        if crate::notebook::is_notebook(&shown)
            && ctx.result_chars != usize::MAX
            && size.is_some_and(|l| l <= LOAD_MOST)
            && let Ok((text, _)) = read_text(&real, &shown)
        {
            let (args, most) = (args.clone(), ctx.result_chars);
            match tokio::task::spawn_blocking(move || crate::notebook::view(&text, &args, most)).await {
                Ok(Some(Ok(v))) => {
                    ctx.reads.knows_cells(&real, v.sources.iter().map(|(s, whole)| (s.as_str(), *whole)));
                    return Output::ok(v.text);
                }
                Ok(Some(Err(why))) => return Output::error(format!("{shown}: {why}")),
                Ok(None) => {}
                Err(_) => return Output::error("the read stopped"),
            }
        }
        let mut paged = size.is_some_and(|l| l > PAGED_FROM);
        if paged {
            match crate::bigfile::sniff(&real) {
                Ok(crate::bigfile::Sniff::Binary) => {
                    return Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)"));
                }
                Ok(crate::bigfile::Sniff::Wide) if size.is_some_and(|l| l > WIDE_MOST) => {
                    return Output::error(format!(
                        "{shown} is UTF-16 or UTF-32 and over 64 MB: read_file does not read it; a command can (iconv)"
                    ));
                }
                Ok(crate::bigfile::Sniff::Wide) => paged = false,
                Ok(crate::bigfile::Sniff::Text) => {}
                Err(e) => return Output::error(format!("{shown}: {}", io_words(&e))),
            }
        }
        let source = if paged {
            let path = real.clone();
            match tokio::task::spawn_blocking(move || crate::bigfile::index(&path)).await {
                Ok(Ok(i)) if i.binary => {
                    return Output::error(format!("{shown} is not text (binary, or not UTF-8, UTF-16 or UTF-32)"));
                }
                Ok(Ok(i)) => Source::Paged(i),
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::TimedOut => {
                    return Output::error(format!("{shown}: {e}; grep searches it, or a command (tail, sed -n)"));
                }
                Ok(Err(e)) => return Output::error(format!("{shown}: {}", io_words(&e))),
                Err(_) => return Output::error("the read stopped"),
            }
        } else {
            match read_text(&real, &shown) {
                Ok((t, _)) => Source::Whole(t),
                Err(o) => return o,
            }
        };
        let whole: Vec<&str> = match &source {
            Source::Whole(text) => text.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect(),
            Source::Paged(_) => Vec::new(),
        };
        let total = match &source {
            Source::Whole(_) => whole.len(),
            Source::Paged(i) => i.lines,
        };
        let (asked_first, mut end) = match asked(&args, &shown, total) {
            Ok(r) => r,
            Err(e) => return Output::error(e),
        };
        if total == 0 {
            return Output::ok(format!("{shown} is empty."));
        }
        let most = if ctx.line_edits { ctx.result_chars.saturating_sub(TAG_ROOM) } else { ctx.result_chars };
        // A file's end: the last of its lines that fit, not the first.
        let tail = arg_u64(&args, "tail").is_some();
        let mut first = asked_first;
        let mut window: Vec<String> = match &source {
            Source::Whole(_) => whole[first - 1..end].iter().map(|l| l.to_string()).collect(),
            Source::Paged(i) => {
                let (path, i) = (real.clone(), i.clone());
                let read = move || {
                    if tail {
                        crate::bigfile::page_end(&path, &i, (first, end), most)
                    } else {
                        crate::bigfile::page(&path, &i, (first, end), most)
                    }
                };
                match tokio::task::spawn_blocking(read).await {
                    Ok(Ok(p)) => {
                        first = p.first;
                        p.lines
                    }
                    Ok(Err(e)) => return Output::error(format!("{shown}: {}", io_words(&e))),
                    Err(_) => return Output::error("the read stopped"),
                }
            }
        };
        if window.is_empty() {
            return Output::error(format!("{shown} changed while it was read: read it again"));
        }
        if tail {
            first += drop_to_fit(&mut window, first, most.saturating_sub(TAIL_ROOM));
        }
        // A page stopped once it held more than one result: the read ends where it stopped.
        end = end.min(first + window.len() - 1);
        let more = if first > asked_first {
            Some(format!(
                "… lines {first}-{end} of {total} shown, the last that fit: offset {asked_first} reads the ones before."
            ))
        } else {
            (end < total).then(|| format!("… {} more lines: read on with offset {}.", total - end, end + 1))
        };
        let mut shown_text = window_within(&window, first, total, most, more, "offset", numbered_line);
        // The first page of a file that takes many reads of this size: older reads are cleared as new ones come in,
        // so a model told early works from it in parts, instead of reading it all and then again.
        if first == 1 && !tail && end < total && arg_u64(&args, "limit").is_none() {
            let bytes = std::fs::metadata(&real).map_or(0, |m| m.len() as usize);
            let reads = bytes.div_ceil(ctx.result_chars.max(1));
            if reads > BIG_FILE_READS {
                shown_text.push_str(&format!(
                    "\n(This file takes about {reads} reads of this size, and older reads are cleared as new ones come in: it cannot be held whole. Work through it in parts: write the code, or save notes, for each part before you read the next.)\n"
                ));
            }
        }
        // A line cut at LONG_LINE is not seen whole: a rewrite from this read would lose its tail.
        let last = shown_last(&shown_text, first, end);
        let cut: Vec<usize> = (first..=last).filter(|n| window[n - first].chars().count() > LONG_LINE).collect();
        if cut.is_empty() {
            ctx.reads.read(&real, (first, last), total);
        }
        if let Source::Whole(text) = &source {
            // What a program of the model's reads (it has no result budget) is not put before the model.
            let tag = if ctx.result_chars == usize::MAX {
                ctx.reads.tag(&real, text)
            } else {
                ctx.reads.showed(&real, text, (first, last), &cut)
            };
            if let Some(tag) = tag.filter(|_| ctx.line_edits) {
                let end = if shown_text.ends_with('\n') { "" } else { "\n" };
                shown_text.push_str(&format!("{end}tag {tag}"));
            }
        }
        Output::ok(shown_text)
    }
}

/// Drops lines from the start of `window` (its first line `first`) until, numbered as a read shows them, they fit in
/// `most` characters (one is kept whatever its size); how many went.
pub fn drop_to_fit<S: AsRef<str>>(window: &mut Vec<S>, first: usize, most: usize) -> usize {
    let size = |i: usize, l: &S| numbered_line(l.as_ref(), first + i).chars().count();
    let mut used: usize = window.iter().enumerate().map(|(i, l)| size(i, l)).sum();
    let mut gone = 0;
    while used > most && gone + 1 < window.len() {
        used -= size(gone, &window[gone]);
        gone += 1;
    }
    window.drain(..gone);
    gone
}

/// The refusal of edit_file and write_file to load a file past [`LOAD_MOST`].
pub(crate) fn too_big_to_load(real: &Path, shown: &str) -> Option<Output> {
    let len = std::fs::metadata(real).ok().filter(std::fs::Metadata::is_file)?.len();
    (len > LOAD_MOST).then(|| {
        Output::error(format!(
            "{shown} is {} MB: edit_file and write_file load a file whole, up to 64 MB; a command changes a bigger one (sed -i, or >> to add to it)",
            len / (1024 * 1024)
        ))
    })
}

/// Whether the path is a regular file that can be read at all (what read_text refuses before it reads).
fn read_text_meta(path: &Path, shown: &str) -> Result<std::fs::Metadata, Output> {
    let meta = std::fs::metadata(path).map_err(|e| Output::error(format!("{shown}: {}", io_words(&e))))?;
    if meta.is_dir() {
        return Err(Output::error(format!("{shown} is a folder: list_dir lists it")));
    }
    if !meta.is_file() {
        return Err(Output::error(format!(
            "{shown} is not a regular file (a pipe, a socket or a device): it is not read"
        )));
    }
    Ok(meta)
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
        if let Some(why) = crate::secrets::edit_refused("write_file", &args, ctx) {
            return Output::error(why);
        }
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        if in_git_folder(&real) {
            return git_folder_refused(&shown);
        }
        // Refused before it is read: a file not read as text is otherwise written over.
        if let Some(o) = too_big_to_load(&real, &shown) {
            return o;
        }
        let append = args.get("append").and_then(Value::as_bool).unwrap_or(false);
        let read = read_text(&real, &shown);
        let before = read.as_ref().ok().map(|(t, _)| t.clone());
        if let Ok((old, _)) = &read
            && !append
            && !old.is_empty()
        {
            match ctx.reads.status(&real) {
                Read::Whole => {}
                _ if crate::notebook::is_one(&shown, old) => {
                    return Output::error(format!(
                        "{shown} is there already: {} changes, adds and deletes its cells. To write another notebook in its place, delete the file first",
                        crate::notebook::NAME
                    ));
                }
                Read::Changed => {
                    return Output::error(format!(
                        "{shown} changed since you read it: read_file it again, or use edit_file for a part"
                    ));
                }
                Read::No | Read::Part => {
                    return Output::error(format!(
                        "{shown} exists and has not been read: read_file it first, or use edit_file for a part"
                    ));
                }
            }
        }
        let whole_before = ctx.reads.status(&real) == Read::Whole;
        let (content, enc, existed) = match read {
            Ok((old, enc)) => {
                let new = if text::uses_crlf(&old) { text::to_crlf(&content) } else { content };
                (if append { format!("{old}{new}") } else { new }, enc, true)
            }
            Err(_) if real.exists() && !real.is_file() => {
                return Output::error(format!("{shown} is not a file it can write"));
            }
            Err(_) => (content, Encoding::Utf8, real.exists()),
        };
        if let Some(why) = before.as_deref().and_then(|b| crate::notebook::broken(&shown, b, &content)) {
            return Output::error(why);
        }
        if let Some(dir) = real.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            return Output::error(format!("{shown}: its folder could not be made: {e}"));
        }
        ctx.checkpoints.before_write(&real, &ctx.owner);
        let bytes = text::encode(&content, enc);
        let written = write_held(|| ca_core::durable::write(&real, &bytes), held_open).await;
        // Said for a write that failed too: what was done to the file, if anything, is not the person's doing.
        ctx.checkpoints.wrote(&real);
        if let Err(e) = written {
            return Output::error(format!("{shown}: {}", io_words(&e)));
        }
        // What the model wrote is what it knows of the file now: all of it, unless it only added to a file it had
        // not read whole.
        ctx.reads.wrote(&real, !existed || !append || whole_before);
        let lines = content.lines().count();
        let plural = if lines == 1 { "line" } else { "lines" };
        let did = match (existed, append) {
            (true, true) => "Added to",
            (true, false) => "Replaced",
            _ => "Created",
        };
        let mut o = Output::ok(format!("{did} {shown} ({lines} {plural})."));
        if let Some(p) = feedback(ctx, &real, &shown, &content, before.as_deref()).await {
            o.text.push('\n');
            o.text.push_str(&p);
        }
        if let Some(p) = crate::notebook::not_yet(&shown, &content) {
            o.text.push('\n');
            o.text.push_str(&p);
        }
        o.wrote.push(real);
        o
    }
}

pub struct EditFile;

/// What an `edit_file` call asks: the pieces to replace (one, or the `edits`), and whether the call used the list.
fn edit_pieces(args: &Value) -> Result<(Vec<(String, String)>, bool), Output> {
    let Some(list) = args.get("edits") else {
        let given = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
        return match (given("old_string"), given("new_string")) {
            (Some(o), Some(n)) => Ok((vec![(o, n)], false)),
            _ => Err(Output::error("edit_file needs old_string and new_string. Or give edits, a list of them.")),
        };
    };
    if args.get("old_string").is_some() || args.get("new_string").is_some() {
        return Err(Output::error("give edits, or old_string and new_string: not both"));
    }
    let list = list
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or_else(|| Output::error("edits must be a list of {old_string, new_string}"))?;
    let mut pieces = Vec::new();
    for (i, e) in list.iter().enumerate() {
        match (e.get("old_string").and_then(Value::as_str), e.get("new_string").and_then(Value::as_str)) {
            (Some(o), Some(n)) if !o.is_empty() => pieces.push((o.to_string(), n.to_string())),
            _ => {
                return Err(Output::error(format!(
                    "edit {} needs old_string (not empty) and new_string, as strings",
                    i + 1
                )));
            }
        }
    }
    Ok((pieces, true))
}

/// What a failed match says, for edit `n` of several (`None` for the one of the single form).
pub(crate) fn miss_words(shown: &str, miss: edit::Miss, n: Option<usize>, replace_all_ok: bool) -> String {
    let which = n.map(|n| format!("edit {n}: ")).unwrap_or_default();
    let lines = |l: &[usize]| l.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    match miss {
        edit::Miss::Many { count, lines: at, ignoring } => {
            let more = if replace_all_ok { ", or set replace_all" } else { "" };
            match ignoring {
                None => format!(
                    "{which}old_string is in {shown} {count} times (lines {}): give more of the lines around it{more}",
                    lines(&at)
                ),
                Some(what) => format!(
                    "{which}old_string is not there as written, and fits {count} places when {what} is ignored (lines {}): give more of the lines around it, as the file has them",
                    lines(&at)
                ),
            }
        }
        edit::Miss::Elided(why) => format!("{which}{why}. Nothing was changed."),
        edit::Miss::Absent(regions) if regions.is_empty() => format!(
            "{which}old_string was not found in {shown}, and no lines there are close to it: read_file it, or give another piece."
        ),
        edit::Miss::Absent(regions) => {
            let mut out = format!("{which}old_string was not found in {shown}.");
            for (i, r) in regions.iter().enumerate() {
                let also = if i == 0 { "are closest" } else { "are also close" };
                out.push_str(&format!("\nlines {}-{} {also}:\n{}", r.first, r.last, r.text));
            }
            out
        }
    }
}

/// The lines `new` takes from the line `first` (from 1), as `a-b`.
fn line_range(first: usize, new: &str) -> String {
    if new.is_empty() {
        return format!("{first} deleted");
    }
    format!("{first}-{}", first + new.lines().count().max(1) - 1)
}

/// A text with an edit made in it: what is said of it, and which of its lines changed.
pub(crate) struct Changed {
    pub text: String,
    pub said: String,
    pub splices: Vec<stamps::Splice>,
}

/// The edits made in `text`, each where it was found (with its number, for what is said of it); none when two of them
/// want the same place.
pub(crate) fn apply(text: &str, mut found: Vec<(usize, Found)>, listed: bool) -> Result<Changed, String> {
    // What is put before a place goes before what replaces it.
    found.sort_by_key(|(_, f)| (f.start, f.end));
    if let Some(w) = found.windows(2).find(|w| w[0].1.end > w[1].1.start) {
        return Err(format!("edits {} and {} overlap: join them into one", w[0].0, w[1].0));
    }
    let (mut changed, mut at, mut delta) = (String::with_capacity(text.len()), 0usize, 0isize);
    let (mut ranges, mut notes) = (Vec::new(), Vec::new());
    for (n, f) in &found {
        changed.push_str(&text[at..f.start]);
        changed.push_str(&f.new);
        at = f.end;
        let first = (text[..f.start].matches('\n').count() + 1).saturating_add_signed(delta);
        // Lines after a last line with no line break of its own begin with that line break.
        let after = if f.start == f.end && f.start == text.len() && !text.ends_with('\n') {
            f.new.strip_prefix("\r\n").or_else(|| f.new.strip_prefix('\n'))
        } else {
            None
        };
        ranges.push(match after {
            Some(new) => line_range(first + 1, if new.is_empty() { "\n" } else { new }),
            None => line_range(first, &f.new),
        });
        delta += f.new.matches('\n').count() as isize - text[f.start..f.end].matches('\n').count() as isize;
        if !f.notes.is_empty() {
            let what = f.notes.join(" and ");
            notes.push(if listed {
                format!("edit {n} matched ignoring {what}")
            } else {
                format!("matched ignoring {what}")
            });
        }
        for (a, b) in &f.omitted {
            let which = if listed { format!("edit {n}: ") } else { String::new() };
            notes.push(format!("{which}… stood for lines {a}-{b}"));
        }
    }
    changed.push_str(&text[at..]);
    let mut said = if listed {
        format!("{} edits, lines {}", found.len(), ranges.join(", "))
    } else {
        format!("lines {}", ranges[0])
    };
    if !notes.is_empty() {
        said.push_str(&format!("; {}", notes.join("; ")));
    }
    let cuts: Vec<(usize, usize, &str)> = found.iter().map(|(_, f)| (f.start, f.end, f.new.as_str())).collect();
    Ok(Changed { text: changed, said, splices: stamps::splices(text, &cuts) })
}

/// The most changes of lines' numbers said after an edit.
const MOVED_MOST: usize = 8;

/// How the lines after each change moved: `lines after 14 moved by +1, after 30 by -2`, or nothing.
pub(crate) fn moved(steps: &[(usize, isize)]) -> String {
    let mut out = String::new();
    for (i, (after, by)) in steps.iter().take(MOVED_MOST).enumerate() {
        out.push_str(&if i == 0 {
            format!("; lines after {after} moved by {by:+}")
        } else {
            format!(", after {after} by {by:+}")
        });
    }
    if steps.len() > MOVED_MOST {
        out.push_str(", and more below: read_file those lines before you edit them by number");
    }
    out
}

/// Where the lines after each splice are, in all.
fn steps(splices: &[stamps::Splice]) -> Vec<(usize, isize)> {
    let mut by = 0;
    let each = splices.iter().filter(|s| s.delta != 0).map(|s| {
        by += s.delta;
        (s.last, by)
    });
    each.collect()
}

/// How an edit moved the lines after it, as its result says.
pub(crate) enum Moves {
    /// By the lines of the text it was made in.
    Own,
    /// By those of an older text, which the call counted by.
    Steps(Vec<(usize, isize)>),
    /// The call counted by a text that someone else changed since.
    Unknown,
}

/// A file as an edit found it.
pub(crate) struct Before<'a> {
    pub shown: &'a str,
    pub real: &'a Path,
    pub text: &'a str,
    pub enc: Encoding,
}

/// What a write says when the file is no longer the one its edit was made for.
const CHANGED_SINCE: &str = "it changed while the edit was made: nothing was written. read_file it again";

/// Whether the file still holds the text its edit was made in, by what a read of it gave. One another program holds
/// open (`held`) is that error, so that the write waits for it as any other does: nobody changed the file by that.
fn still(read: std::io::Result<Vec<u8>>, text: &str, held: impl Fn(&std::io::Error) -> bool) -> std::io::Result<bool> {
    match read {
        Ok(b) => Ok(text::decode(&b).is_ok_and(|(now, _)| now == text)),
        Err(e) if held(&e) => Err(e),
        Err(_) => Ok(false),
    }
}

/// A file's bytes, of a regular one the edit tools load.
fn bytes_now(real: &Path) -> std::io::Result<Vec<u8>> {
    let m = std::fs::metadata(real)?;
    if !m.is_file() || m.len() > LOAD_MOST {
        return Err(std::io::Error::other("not a file to edit"));
    }
    std::fs::read(real)
}

/// Writes an edited file, and says what was done. `only_as_read`: not written when the file is no longer as it was
/// when the edit was made in its text.
pub(crate) async fn write_edit(
    ctx: &Context,
    b: Before<'_>,
    changed: Changed,
    moves: Moves,
    only_as_read: bool,
) -> Output {
    let Before { shown, real, text, enc } = b;
    if let Some(why) = crate::notebook::broken(shown, text, &changed.text) {
        return Output::error(why);
    }
    let before = ctx.reads.status(real);
    ctx.checkpoints.before_write(real, &ctx.owner);
    let bytes = text::encode(&changed.text, enc);
    let mut other = false;
    let written = write_held(
        || {
            if only_as_read && !still(bytes_now(real), text, held_open)? {
                other = true;
                return Err(std::io::Error::other(CHANGED_SINCE));
            }
            ca_core::durable::write(real, &bytes)
        },
        held_open,
    )
    .await;
    // Said for a write that failed too: what was done to the file, if anything, is not the person's doing. But for
    // one not begun, since someone else's change is there.
    if !other {
        ctx.checkpoints.wrote(real);
    }
    if let Err(e) = written {
        return Output::error(format!("{shown}: {}", io_words(&e)));
    }
    ctx.reads.wrote(real, before == Read::Whole);
    let tag = ctx.reads.edited(real, text, &changed.text, &changed.splices);
    let mut o = Output::ok(format!("Edited {shown} ({}).", changed.said));
    if let Some(tag) = tag.filter(|_| ctx.line_edits) {
        let how = match moves {
            Moves::Own => moved(&steps(&changed.splices)),
            Moves::Steps(s) => moved(&s),
            Moves::Unknown => "; someone else changed the file too: read_file lines again before you name them".into(),
        };
        o.text.push_str(&format!(" tag {tag}{how}."));
    }
    if before == Read::Changed {
        o.text.push_str(" The file changed since you read it: other lines may differ.");
    }
    if let Some(p) = feedback(ctx, real, shown, &changed.text, Some(text)).await {
        o.text.push('\n');
        o.text.push_str(&p);
    }
    o.wrote.push(real.to_path_buf());
    o
}

/// Why an edit whose `…` stands for lines the model was not shown is refused.
pub(crate) fn unseen(ctx: &Context, real: &Path, text: &str, f: &Found) -> Option<String> {
    if f.omitted.is_empty() {
        return None;
    }
    // A hidden secret was not shown either: it is not taken away unseen, nor written out for the question.
    let secrets = if ctx.secrets.on() { crate::secrets::lines_with(text) } else { vec![] };
    if let Some((s, _)) = f.omitted.iter().find_map(|(a, b)| secrets.iter().find(|(s, e)| s <= b && e >= a)) {
        return Some(format!(
            "… stands for line {s} too, which holds what looks like a secret: leave that line out of the edit. Nothing was changed."
        ));
    }
    let (a, b) = f.omitted.iter().find(|l| !ctx.reads.has_shown(real, text, **l))?;
    Some(format!(
        "… stands for lines {a}-{b}, and you were not shown all of them: read_file them first (offset {a}, limit {}). Nothing was changed.",
        b - a + 1
    ))
}

/// The old and new text of an edit whose old_string leaves lines out, with those lines; none for another, and where
/// the run would not find the same place by them.
pub(crate) fn whole_of(text: &str, f: &Found) -> Option<(String, String)> {
    let whole = &text[f.start..f.end];
    let same = !text::uses_crlf(text) || text::to_crlf(whole) == whole;
    (!f.omitted.is_empty() && same && text.matches(whole).count() == 1).then(|| (whole.to_string(), f.new.clone()))
}

/// The call with each `…` of its old_strings written out as the lines it stands for, so that who is asked about it,
/// and the hooks, see all it takes away. As it is where that cannot be told: the run says why.
pub(crate) fn written_out(args: &Value, ctx: &Context) -> Option<Value> {
    let elides = |v: &Value| v.get("old_string").and_then(Value::as_str).is_some_and(edit::leaves_out);
    let listed = args.get("edits").and_then(Value::as_array);
    if !elides(args) && !listed.is_some_and(|l| l.iter().any(elides)) || arg_bool(args, "replace_all") {
        return None;
    }
    let shown = args.get("path").and_then(Value::as_str)?;
    let real = ctx.workspace.resolve(shown).ok()?;
    if text::holds_secrets(shown) || text::holds_secrets(&real.to_string_lossy()) {
        return None;
    }
    let text = text_now(&real)?;
    let crlf = text::uses_crlf(&text);
    let as_file = |s: &str| if crlf { text::to_crlf(s) } else { s.to_string() };
    let mut args = args.clone();
    let write = |v: &mut Value| {
        let (Some(old), Some(new)) = (v["old_string"].as_str(), v["new_string"].as_str()) else { return };
        let Ok(f) = edit::locate(&text, &as_file(old), &as_file(new)) else { return };
        if unseen(ctx, &real, &text, &f).is_some() {
            return;
        }
        let Some((whole, new)) = whole_of(&text, &f) else { return };
        v["old_string"] = json!(whole);
        v["new_string"] = json!(new);
    };
    match args.get_mut("edits").and_then(Value::as_array_mut) {
        Some(list) => list.iter_mut().for_each(write),
        None => write(&mut args),
    }
    Some(args)
}

#[async_trait::async_trait]
impl Tool for EditFile {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "edit_file".into(),
            description: "Replaces text in a file: old_string must match once (or set replace_all); line numbers and small whitespace slips are forgiven. A line … stands for omitted lines. edits gives several, matched against the file as it is, all applied or none. An empty old_string makes a new file.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": path_schema(),
                    "old_string": {"type": "string"},
                    "new_string": {"type": "string"},
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {"old_string": {"type": "string"}, "new_string": {"type": "string"}},
                            "required": ["old_string", "new_string"]
                        }
                    },
                    "replace_all": {"type": "boolean", "description": "Replace every match, not only one."}
                },
                "required": ["path"]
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
        let shown = match arg_str(&args, "path") {
            Ok(p) => p.to_string(),
            Err(o) => return o,
        };
        let (pieces, listed) = match edit_pieces(&args) {
            Ok(p) => p,
            Err(o) => return o,
        };
        if let Some(why) = crate::secrets::edit_refused("edit_file", &args, ctx) {
            return Output::error(why);
        }
        let all = arg_bool(&args, "replace_all");
        if all && listed {
            return Output::error("replace_all goes with old_string, not with edits");
        }
        let real = match ctx.workspace.resolve(&shown) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        if in_git_folder(&real) {
            return git_folder_refused(&shown);
        }
        if let Some(o) = too_big_to_load(&real, &shown) {
            return o;
        }
        if !listed && pieces[0].0.is_empty() {
            if real.exists() && std::fs::metadata(&real).map(|m| m.len() > 0).unwrap_or(true) {
                return Output::error(format!(
                    "{shown} is there already: give old_string to change part of it, or use write_file"
                ));
            }
            return WriteFile.run(json!({"path": shown, "content": pieces[0].1}), ctx).await;
        }
        let (text, enc) = match read_text(&real, &shown) {
            Ok(t) => t,
            Err(o) => return o,
        };
        // A miss names the nearest lines of the file: not of one that holds secrets, which only read_file shows.
        let secret = text::holds_secrets(&shown) || text::holds_secrets(&real.to_string_lossy());
        let miss = |m: edit::Miss, n: Option<usize>, replace_all_ok: bool| match m {
            edit::Miss::Absent(_) if secret => format!(
                "old_string was not found in {shown}. Its lines are not shown, as it may hold secrets: read_file asks the person for them."
            ),
            m => miss_words(&shown, m, n, replace_all_ok),
        };
        let crlf = text::uses_crlf(&text);
        let as_file = |s: &str| if crlf { text::to_crlf(s) } else { s.to_string() };
        let changed = if all {
            let (old, new) = (as_file(&pieces[0].0), as_file(&pieces[0].1));
            let count = text.matches(&old).count();
            if count == 0 {
                return Output::error(match edit::locate(&text, &old, &new) {
                    Err(m @ edit::Miss::Absent(_)) => miss(m, None, true),
                    _ => {
                        format!("old_string was not found in {shown} as written: replace_all takes only exact matches")
                    }
                });
            }
            let first = text.find(&old).unwrap_or(0);
            let said = if count > 1 {
                format!("{count} places")
            } else {
                format!("lines {}", line_range(text[..first].matches('\n').count() + 1, &new))
            };
            let cuts: Vec<(usize, usize, &str)> =
                text.match_indices(&old).map(|(i, _)| (i, i + old.len(), new.as_str())).collect();
            Changed { text: text.replace(&old, &new), said, splices: stamps::splices(&text, &cuts) }
        } else {
            let mut found = Vec::new();
            for (i, (old, new)) in pieces.iter().enumerate() {
                match edit::locate(&text, &as_file(old), &as_file(new)) {
                    Ok(f) => {
                        if let Some(why) = unseen(ctx, &real, &text, &f) {
                            return Output::error(why);
                        }
                        found.push((i + 1, f));
                    }
                    Err(m) => return Output::error(miss(m, listed.then_some(i + 1), !listed)),
                }
            }
            match apply(&text, found, listed) {
                Ok(c) => c,
                Err(why) => return Output::error(why),
            }
        };
        write_edit(ctx, Before { shown: &shown, real: &real, text: &text, enc }, changed, Moves::Own, false).await
    }
    fn placed(&self, args: Value, ctx: &Context) -> Result<Value, String> {
        Ok(written_out(&args, ctx).unwrap_or(args))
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
    async fn the_first_page_of_a_file_of_many_reads_says_to_work_in_parts_and_no_other_page_does() {
        let (d, ctx) = context();
        let text: String = (1..=3000).map(|i| format!("line {i} {}\n", "x".repeat(60))).collect();
        std::fs::write(d.path().join("big.txt"), &text).expect("write");
        let first = ReadFile.run(json!({"path": "big.txt"}), &ctx).await;
        assert!(
            first.text.contains("takes about") && first.text.contains("Work through it in parts"),
            "{}",
            first.text
        );
        assert_eq!(first.text.matches("Work through it in parts").count(), 1);
        let later = ReadFile.run(json!({"path": "big.txt", "offset": 200}), &ctx).await;
        assert!(!later.text.contains("Work through it in parts"), "only the first page");
        let small: String = (1..=50).map(|i| format!("l{i}\n")).collect();
        std::fs::write(d.path().join("small.txt"), small).expect("write");
        let o = ReadFile.run(json!({"path": "small.txt"}), &ctx).await;
        assert!(!o.text.contains("Work through"), "{}", o.text);
        // A file of three reads or fewer needs no word.
        let mid: String = (1..=300).map(|i| format!("{:<60}\n", format!("r{i}"))).collect();
        std::fs::write(d.path().join("mid.txt"), mid).expect("write");
        let o = ReadFile.run(json!({"path": "mid.txt"}), &ctx).await;
        assert!(!o.text.contains("Work through"), "{}", o.text);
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
    async fn tail_and_around_read_the_end_and_about_a_line() {
        let (d, ctx) = context();
        let text: String = (1..=3000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(d.path().join("a.txt"), text).expect("write");
        let o = ReadFile.run(json!({"path": "a.txt", "tail": 3}), &ctx).await;
        assert_eq!(o.text, "  2998\tline 2998\n  2999\tline 2999\n  3000\tline 3000\n");
        let o = ReadFile.run(json!({"path": "a.txt", "around": 1500, "limit": 4}), &ctx).await;
        assert_eq!(
            o.text,
            "  1498\tline 1498\n  1499\tline 1499\n  1500\tline 1500\n  1501\tline 1501\n… 1499 more lines: read on with offset 1502."
        );
        let o = ReadFile.run(json!({"path": "a.txt", "around": 2}), &ctx).await;
        assert_eq!(shown_lines(&o.text).0, (1..=40).collect::<Vec<_>>(), "40 lines, from the first");
        let o = ReadFile.run(json!({"path": "a.txt", "around": 3001}), &ctx).await;
        assert!(o.is_error && o.text.contains("line 3001 is past its end"), "{}", o.text);
        let o = ReadFile.run(json!({"path": "a.txt", "tail": 3, "offset": 2}), &ctx).await;
        assert!(o.is_error && o.text.contains("one of offset, tail and around"), "{}", o.text);
        // A tail is a part of the file: no rewrite from it.
        assert!(WriteFile.run(json!({"path": "a.txt", "content": "x"}), &ctx).await.is_error);
    }

    #[tokio::test]
    async fn a_tail_past_the_result_shows_the_last_lines_and_around_near_the_end_keeps_its_size() {
        let (d, ctx) = context();
        let text: String = (1..=3000).map(|i| format!("{i:>5} {}\n", "x".repeat(194))).collect();
        std::fs::write(d.path().join("a.txt"), &text).expect("write");
        let o = ReadFile.run(json!({"path": "a.txt", "tail": 500}), &ctx).await;
        let (numbers, footer) = shown_lines(&o.text);
        let first = numbers[0];
        assert!(first > 2501, "cut to fit: {first}");
        assert_eq!(numbers, (first..=3000).collect::<Vec<_>>());
        assert_eq!(
            footer,
            format!("… lines {first}-3000 of 3000 shown, the last that fit: offset 2501 reads the ones before.")
        );
        assert!(o.text.chars().count() <= ctx.result_chars, "{}", o.text.chars().count());
        // The same of a file read in pages.
        let big: String = (1..=30_000).map(|i| format!("{i:>5} {}\n", "x".repeat(194))).collect();
        std::fs::write(d.path().join("big.txt"), &big).expect("write");
        let o = ReadFile.run(json!({"path": "big.txt", "tail": 500}), &ctx).await;
        let (numbers, _) = shown_lines(&o.text);
        assert_eq!(*numbers.last().expect("lines"), 30_000, "{}", o.text);
        assert!(o.text.chars().count() <= ctx.result_chars);
        let o = ReadFile.run(json!({"path": "a.txt", "around": 2999, "limit": 10}), &ctx).await;
        assert_eq!(shown_lines(&o.text).0, (2991..=3000).collect::<Vec<_>>());
        let o = ReadFile.run(json!({"path": "a.txt", "outline": true, "offset": 3}), &ctx).await;
        assert!(o.is_error && o.text.contains("outline goes alone"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_big_file_with_a_nul_past_its_start_is_not_text() {
        let (d, ctx) = context();
        let mut bytes = "line\n".repeat(1024 * 1024).into_bytes();
        bytes.extend_from_slice(b"a\0b\n");
        std::fs::write(d.path().join("mixed.log"), &bytes).expect("write");
        let o = ReadFile.run(json!({"path": "mixed.log"}), &ctx).await;
        assert_eq!(o.text, "mixed.log is not text (binary, or not UTF-8, UTF-16 or UTF-32)");
    }

    #[tokio::test]
    async fn edit_and_write_refuse_a_file_past_what_they_load() {
        let (d, ctx) = context();
        let p = d.path().join("huge.log");
        std::fs::File::create(&p).expect("create").set_len(65 * 1024 * 1024).expect("size");
        let words = "huge.log is 65 MB: edit_file and write_file load a file whole, up to 64 MB; a command changes a bigger one (sed -i, or >> to add to it)";
        let o = EditFile.run(json!({"path": "huge.log", "old_string": "a", "new_string": "b"}), &ctx).await;
        assert_eq!(o.text, words);
        let o = WriteFile.run(json!({"path": "huge.log", "content": "x", "append": true}), &ctx).await;
        assert_eq!(o.text, words);
        let o = WriteFile.run(json!({"path": "huge.log", "content": "x"}), &ctx).await;
        assert_eq!(o.text, words);
        assert_eq!(std::fs::metadata(&p).expect("meta").len(), 65 * 1024 * 1024, "left as it was");
    }

    #[tokio::test]
    async fn a_file_past_the_old_limit_is_read_in_pages() {
        use std::io::Write;
        let (d, ctx) = context();
        // 200,000 lines of 100 bytes and one of 5 MB in the middle: 25 MB, past the 16 MB read_file once refused.
        let p = d.path().join("big.log");
        {
            let mut f = std::io::BufWriter::new(std::fs::File::create(&p).expect("create"));
            for i in 1..=200_000 {
                if i == 100_000 {
                    writeln!(f, "{}", "y".repeat(5 * 1024 * 1024)).expect("write");
                } else {
                    writeln!(f, "{i:>8} {}", "x".repeat(90)).expect("write");
                }
            }
        }
        assert!(std::fs::metadata(&p).expect("meta").len() > 24 * 1024 * 1024);
        let row = |i: usize| format!("{i:>6}\t{i:>8} {}\n", "x".repeat(90));
        let o = ReadFile.run(json!({"path": "big.log", "limit": 2}), &ctx).await;
        assert_eq!(o.text, format!("{}{}… 199998 more lines: read on with offset 3.", row(1), row(2)));
        let o = ReadFile.run(json!({"path": "big.log", "tail": 1}), &ctx).await;
        assert_eq!(o.text, row(200_000));
        let o = ReadFile.run(json!({"path": "big.log", "around": 100_000, "limit": 3}), &ctx).await;
        assert!(o.text.starts_with(&row(99_999)), "{}", &o.text[..200]);
        assert!(
            o.text.contains("\n100000\tyyyy") && o.text.contains("… (line cut at 2000 characters)\n"),
            "the long line cut"
        );
        assert!(o.text.ends_with(&format!("{}… 99999 more lines: read on with offset 100002.", row(100_001))));
        let o = ReadFile.run(json!({"path": "big.log", "offset": 250_000}), &ctx).await;
        assert_eq!(o.text, "big.log has 200000 lines: offset 250000 is past its end");
        // A page past the result: whole lines from its start, and where to read on.
        let o = ReadFile.run(json!({"path": "big.log", "offset": 10}), &ctx).await;
        let (numbers, footer) = shown_lines(&o.text);
        let last = *numbers.last().expect("lines");
        assert_eq!(numbers, (10..=last).collect::<Vec<_>>());
        assert_eq!(footer, format!("… lines 10-{last} of 200000 shown; read on with offset {}.", last + 1));
        assert!(o.text.chars().count() <= ctx.result_chars);
        // Read in part: never a license to rewrite it.
        assert!(WriteFile.run(json!({"path": "big.log", "content": "x"}), &ctx).await.is_error);
        // Its outline, in one pass.
        let o = ReadFile.run(json!({"path": "big.log", "outline": true}), &ctx).await;
        assert!(o.text.starts_with("big.log: 24.") && o.text.contains(" 200,000 lines, UTF-8, a log."), "{}", o.text);
    }

    #[tokio::test]
    async fn outside_and_binary_are_refused() {
        let (d, ctx) = context();
        std::fs::write(d.path().join("bin"), b"\x00\x01\x02").expect("write");
        assert!(ReadFile.run(json!({"path": "bin"}), &ctx).await.text.contains("not text"));
        assert!(ReadFile.run(json!({"path": "../../etc/passwd"}), &ctx).await.is_error);
    }

    #[tokio::test]
    async fn a_picture_is_given_whole_by_its_bytes_and_a_part_of_it_is_answered_in_words() {
        let (d, mut ctx) = context();
        std::fs::write(d.path().join("shot"), b"\x89PNG\r\n\x1a\nbytes").expect("write");
        std::fs::write(d.path().join("words.png"), "not a picture\n").expect("write");
        for args in [json!({"path": "shot"}), json!({"path": "shot", "offset": 1, "limit": 2000})] {
            let o = ReadFile.run(args, &ctx).await;
            assert_eq!((o.text.as_str(), o.is_error), ("shot is a picture (image/png).", false));
            assert_eq!(o.pictures, [ctx.workspace.resolve("shot").expect("real")]);
        }
        for part in [json!({"offset": 2}), json!({"tail": 5}), json!({"around": 3}), json!({"outline": true})] {
            let mut args = part;
            args["path"] = json!("shot");
            let o = ReadFile.run(args, &ctx).await;
            assert!(o.is_error && o.pictures.is_empty() && o.text.contains("it has no lines"), "{}", o.text);
        }
        let o = ReadFile.run(json!({"path": "words.png"}), &ctx).await;
        assert!(o.pictures.is_empty() && o.text.contains("not a picture"), "a name makes no picture: {}", o.text);
        assert!(ReadFile.run(json!({"path": "../shot"}), &ctx).await.pictures.is_empty(), "outside the folder");
        // A program of the model's reads text.
        ctx.result_chars = usize::MAX;
        let o = ReadFile.run(json!({"path": "shot"}), &ctx).await;
        assert!(o.is_error && o.pictures.is_empty() && o.text.contains("outside a program"), "{}", o.text);
    }

    #[tokio::test]
    async fn edit_keeps_crlf_and_utf16() {
        let (d, ctx) = context();
        let p = d.path().join("w.txt");
        std::fs::write(&p, text::encode("one\r\ntwo\r\nthree\r\n", Encoding::Utf16Le)).expect("write");
        let o = EditFile.run(json!({"path": "w.txt", "old_string": "two\n", "new_string": "2\n2b\n"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert!(o.text.starts_with("Edited w.txt (lines 2-3)."), "{}", o.text);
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

    async fn edit(ctx: &Context, args: Value) -> Output {
        EditFile.run(args, ctx).await
    }

    fn put(d: &Path, name: &str, bytes: impl AsRef<[u8]>) {
        std::fs::write(d.join(name), bytes).expect("write");
    }

    fn got(d: &Path, name: &str) -> String {
        std::fs::read_to_string(d.join(name)).expect("read")
    }

    #[tokio::test]
    async fn a_slip_of_whitespace_or_a_pasted_line_number_still_lands_and_says_so() {
        let (d, ctx) = context();
        // (file, old_string, new_string, the file after, what the result says)
        let table: [(&str, &str, &str, &str, &str); 7] = [
            (
                "fn a() {\n\tgo();\n}\n",
                "fn a() {\n    go();\n}\n",
                "fn a() {\n    stop();\n}\n",
                "fn a() {\n\tstop();\n}\n",
                "indentation",
            ),
            ("a:\n  b: 1\n", "a:\n    b: 1\n", "a:\n    b: 2\n", "a:\n  b: 2\n", "indentation"),
            ("x = 1;   \ny = 2;\n", "x = 1;\ny = 2;\n", "x = 3;\ny = 2;\n", "x = 3;\ny = 2;\n", "trailing whitespace"),
            (
                "let a = 1;\nlet b = 2;\n",
                "     1\tlet a = 1;\n     2\tlet b = 2;\n",
                "     1\tlet a = 5;\n     2\tlet b = 2;\n",
                "let a = 5;\nlet b = 2;\n",
                "line-number prefixes",
            ),
            ("a\r\nb  \r\nc\r\n", "a\nb\n", "a\nB\n", "a\r\nB\r\nc\r\n", "trailing whitespace"),
            ("\u{FEFF}  one\n  two\nthree\n", "one\ntwo\n", "one\n2\n", "\u{FEFF}  one\n  2\nthree\n", "indentation"),
            ("a\nlast", "last\n", "end\n", "a\nend", "trailing whitespace"),
        ];
        for (i, (file, old, new, after, said)) in table.iter().enumerate() {
            let name = format!("f{i}.txt");
            put(d.path(), &name, file);
            let o = edit(&ctx, json!({"path": name, "old_string": old, "new_string": new})).await;
            assert!(!o.is_error, "{i}: {}", o.text);
            assert!(o.text.contains(&format!("matched ignoring {said}")), "{i}: {}", o.text);
            assert_eq!(got(d.path(), &name), *after, "{i}");
        }
        // A BOM stays.
        assert!(std::fs::read(d.path().join("f5.txt")).expect("read").starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[tokio::test]
    async fn two_places_or_a_fuzzy_two_stay_an_error_and_the_file_is_untouched() {
        let (d, ctx) = context();
        put(d.path(), "a.txt", "  a\nb\n    a\nb\n");
        for old in ["a\nb\n", "a  \nb\n"] {
            let o = edit(&ctx, json!({"path": "a.txt", "old_string": old, "new_string": "x\n"})).await;
            assert!(o.is_error && o.text.contains("lines 1, 3"), "{}", o.text);
        }
        assert_eq!(got(d.path(), "a.txt"), "  a\nb\n    a\nb\n");
        // replace_all takes exact matches only.
        let o = edit(&ctx, json!({"path": "a.txt", "old_string": "a \nb\n", "new_string": "x\n", "replace_all": true}))
            .await;
        assert!(o.is_error && o.text.contains("exact"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_miss_names_the_nearest_lines_so_no_read_is_needed() {
        let (d, ctx) = context();
        let mut text: String = (1..=50).map(|i| format!("filler line number {i}\n")).collect();
        text.push_str("fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}\n");
        text.push_str(&(1..=30).map(|i| format!("tail {i}\n")).collect::<String>());
        put(d.path(), "m.rs", &text);
        let o = edit(
            &ctx,
            json!({"path": "m.rs", "old_string": "fn total(items: &[u64]) -> u64 {\n    items.iter().sum()\n}\n", "new_string": "x\n"}),
        )
        .await;
        assert!(o.is_error);
        assert_eq!(
            o.text,
            "old_string was not found in m.rs.\nlines 51-53 are closest:\nfn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}"
        );
        let o =
            edit(&ctx, json!({"path": "m.rs", "old_string": "nothing like it anywhere\n", "new_string": "x"})).await;
        assert_eq!(
            o.text,
            "old_string was not found in m.rs, and no lines there are close to it: read_file it, or give another piece."
        );
    }

    #[tokio::test]
    async fn a_twenty_line_change_answers_in_one_short_line_and_the_checkpoint_is_the_file_as_it_was() {
        let (d, ctx) = context();
        let text: String = (1..=40).map(|i| format!("    let value_{i} = compute({i});\n")).collect();
        put(d.path(), "big.rs", &text);
        let old: String = (11..=30).map(|i| format!("    let value_{i} = compute({i});\n")).collect();
        let new: String = (11..=30).map(|i| format!("    let value_{i} = compute_all({i}, {i});\n")).collect();
        let o = edit(&ctx, json!({"path": "big.rs", "old_string": old, "new_string": new})).await;
        assert_eq!(o.text, "Edited big.rs (lines 11-30).");
        assert!(o.text.len() < 200);
        assert_eq!(
            ctx.checkpoints.original(&d.path().join("big.rs").canonicalize().expect("path")),
            Some(Some(text.into_bytes()))
        );
    }

    #[tokio::test]
    async fn several_edits_land_together_or_not_at_all() {
        let (d, ctx) = context();
        let file = "one\ntwo\nthree\nfour\nfive\n";
        put(d.path(), "l.txt", file);
        let o = edit(
            &ctx,
            json!({"path": "l.txt", "edits": [
                {"old_string": "four\n", "new_string": "4a\n4b\n"},
                {"old_string": "one\n", "new_string": "1\n"},
                {"old_string": "three\n", "new_string": ""}
            ]}),
        )
        .await;
        assert_eq!(o.text, "Edited l.txt (3 edits, lines 1-1, 3 deleted, 3-4).");
        assert_eq!(got(d.path(), "l.txt"), "1\ntwo\n4a\n4b\nfive\n");
        // Each is matched against the file as it was: the second does not see the first's new text.
        put(d.path(), "m.txt", file);
        let o = edit(
            &ctx,
            json!({"path": "m.txt", "edits": [
            {"old_string": "one\n", "new_string": "two\n"}, {"old_string": "two\n", "new_string": "2\n"}]}),
        )
        .await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!(got(d.path(), "m.txt"), "two\n2\nthree\nfour\nfive\n");
        // One that misses, is not unique, or overlaps another: nothing is written.
        for (edits, says) in [
            (
                json!([{"old_string": "one\n", "new_string": "1\n"}, {"old_string": "nine\n", "new_string": "9\n"}]),
                "edit 2: old_string was not found",
            ),
            (json!([{"old_string": "t", "new_string": "T"}]), "edit 1: old_string is in"),
            (
                json!([{"old_string": "one\ntwo\n", "new_string": "x\n"}, {"old_string": "two\nthree\n", "new_string": "y\n"}]),
                "edits 1 and 2 overlap",
            ),
            (json!([{"old_string": "", "new_string": "x"}]), "edit 1 needs old_string"),
        ] {
            put(d.path(), "n.txt", file);
            let o = edit(&ctx, json!({"path": "n.txt", "edits": edits})).await;
            assert!(o.is_error && o.text.starts_with(says), "{says}: {}", o.text);
            assert_eq!(got(d.path(), "n.txt"), file);
        }
        let both = edit(&ctx, json!({"path": "n.txt", "old_string": "one", "new_string": "1", "edits": [{"old_string": "two", "new_string": "2"}]})).await;
        assert!(both.is_error && both.text.contains("not both"), "{}", both.text);
        let none = edit(&ctx, json!({"path": "n.txt"})).await;
        assert!(none.is_error && none.text.starts_with("edit_file needs old_string and new_string."), "{}", none.text);
    }

    #[tokio::test]
    async fn a_listed_edit_keeps_crlf_and_the_utf16_encoding() {
        let (d, ctx) = context();
        put(d.path(), "w.txt", text::encode("one\r\ntwo\r\nthree\r\n", Encoding::Utf16Le));
        let o = edit(&ctx, json!({"path": "w.txt", "edits": [{"old_string": "one\n", "new_string": "1\n"}, {"old_string": "three\n", "new_string": "3\n3\n"}]})).await;
        assert!(!o.is_error, "{}", o.text);
        let (back, enc) = text::decode(&std::fs::read(d.path().join("w.txt")).expect("read")).expect("text");
        assert_eq!((back.as_str(), enc), ("1\r\ntwo\r\n3\r\n3\r\n", Encoding::Utf16Le));
    }

    fn touch(path: &Path, secs: u64) {
        let f = std::fs::File::options().write(true).open(path).expect("open");
        f.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)).expect("mtime");
    }

    #[tokio::test]
    async fn a_read_that_cut_a_long_line_does_not_license_a_rewrite() {
        let (d, ctx) = context();
        put(d.path(), "min.js", format!("{}\nb\n", "x".repeat(LONG_LINE + 50)));
        let r = ReadFile.run(json!({"path": "min.js"}), &ctx).await;
        assert!(r.text.contains("line cut at"), "{}", r.text);
        let o = WriteFile.run(json!({"path": "min.js", "content": "new\n"}), &ctx).await;
        assert!(o.is_error, "{}", o.text);
    }

    #[tokio::test]
    async fn a_file_is_replaced_only_once_it_was_read_whole() {
        let (d, ctx) = context();
        let text: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        put(d.path(), "a.txt", &text);
        let write = |c: &str| json!({"path": "a.txt", "content": c});
        let o = WriteFile.run(write("new\n"), &ctx).await;
        assert_eq!(o.text, "a.txt exists and has not been read: read_file it first, or use edit_file for a part");
        assert!(o.is_error && o.wrote.is_empty());
        assert_eq!(got(d.path(), "a.txt"), text, "untouched");
        // A part of it does not count.
        ReadFile.run(json!({"path": "a.txt", "offset": 1, "limit": 5}), &ctx).await;
        assert!(WriteFile.run(write("new\n"), &ctx).await.is_error);
        // The rest, as a second read, makes it whole.
        ReadFile.run(json!({"path": "a.txt", "offset": 6}), &ctx).await;
        let o = WriteFile.run(write("new\n"), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!(got(d.path(), "a.txt"), "new\n");
        // What it wrote, it knows: it writes again with no read.
        assert!(!WriteFile.run(write("newer\n"), &ctx).await.is_error);
        // A change from outside makes the read stale.
        touch(&d.path().join("a.txt"), 1_000_000);
        let o = WriteFile.run(write("x\n"), &ctx).await;
        assert!(o.is_error && o.text.contains("changed since you read it"), "{}", o.text);
        // A read cut short by the result budget is a part.
        let (d2, mut small) = context();
        put(d2.path(), "b.txt", (1..=60).map(|i| format!("line {i}\n")).collect::<String>());
        small.result_chars = 300;
        ReadFile.run(json!({"path": "b.txt"}), &small).await;
        assert!(WriteFile.run(json!({"path": "b.txt", "content": "x"}), &small).await.is_error);
    }

    #[tokio::test]
    async fn appends_new_files_and_empty_ones_need_no_read() {
        let (d, ctx) = context();
        put(d.path(), "a.txt", "one\n");
        put(d.path(), "empty.txt", "");
        let o = WriteFile.run(json!({"path": "a.txt", "content": "two\n", "append": true}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!(got(d.path(), "a.txt"), "one\ntwo\n");
        assert!(!WriteFile.run(json!({"path": "empty.txt", "content": "x"}), &ctx).await.is_error);
        assert!(!WriteFile.run(json!({"path": "fresh.txt", "content": "x"}), &ctx).await.is_error);
        // An append to a file not read does not make it read.
        assert!(WriteFile.run(json!({"path": "a.txt", "content": "all"}), &ctx).await.is_error);
    }

    #[test]
    fn a_file_held_open_is_waited_for_and_not_taken_for_changed() {
        let held = |e: &std::io::Error| e.kind() == std::io::ErrorKind::ResourceBusy;
        let busy = || Err(std::io::Error::from(std::io::ErrorKind::ResourceBusy));
        assert!(still(busy(), "a\n", held).is_err_and(|e| held(&e)), "the write is tried again");
        assert!(!still(busy(), "a\n", |_| false).expect("told"));
        assert!(still(Ok(b"a\n".to_vec()), "a\n", held).expect("told"));
        assert!(!still(Ok(b"b\n".to_vec()), "a\n", held).expect("told"));
        let (d, _ctx) = context();
        assert!(!still(bytes_now(&d.path().join("gone")), "a\n", held).expect("told"));
    }

    #[tokio::test]
    async fn an_edit_on_a_file_that_changed_since_the_read_applies_and_says_so() {
        let (d, ctx) = context();
        put(d.path(), "e.txt", "alpha\nbeta\n");
        ReadFile.run(json!({"path": "e.txt"}), &ctx).await;
        std::fs::write(d.path().join("e.txt"), "alpha\nbeta\ngamma\n").expect("write");
        touch(&d.path().join("e.txt"), 2_000_000);
        let o = edit(&ctx, json!({"path": "e.txt", "old_string": "beta", "new_string": "B"})).await;
        assert_eq!(o.text, "Edited e.txt (lines 2-2). The file changed since you read it: other lines may differ.");
        assert_eq!(got(d.path(), "e.txt"), "alpha\nB\ngamma\n");
        // The model has not seen the rest: its next rewrite is refused, and its next edit carries no note.
        assert!(WriteFile.run(json!({"path": "e.txt", "content": "x"}), &ctx).await.is_error);
        let o = edit(&ctx, json!({"path": "e.txt", "old_string": "gamma", "new_string": "G"})).await;
        assert_eq!(o.text, "Edited e.txt (lines 3-3).");
        // An edit after a whole read keeps it whole: a rewrite goes through.
        ReadFile.run(json!({"path": "e.txt"}), &ctx).await;
        edit(&ctx, json!({"path": "e.txt", "old_string": "G", "new_string": "g"})).await;
        assert!(!WriteFile.run(json!({"path": "e.txt", "content": "x"}), &ctx).await.is_error);
    }

    #[tokio::test]
    async fn the_stamps_are_shared_by_a_cloned_context() {
        let (d, ctx) = context();
        put(d.path(), "s.txt", "a\n");
        let sub = ctx.clone();
        ReadFile.run(json!({"path": "s.txt"}), &sub).await;
        assert!(!WriteFile.run(json!({"path": "s.txt", "content": "b\n"}), &ctx).await.is_error);
    }

    /// A language server's answer: the lines it gives for every file, after a wait.
    #[derive(Debug)]
    struct Says(Option<String>, std::time::Duration);

    #[async_trait::async_trait]
    impl crate::diagnostics::Diagnostics for Says {
        async fn after_write(&self, _path: &Path) -> Option<String> {
            tokio::time::sleep(self.1).await;
            self.0.clone()
        }
    }

    #[tokio::test]
    async fn what_is_wrong_in_a_written_file_ends_the_result_and_nothing_is_added_when_nothing_is() {
        let (d, ctx) = context();
        let o = WriteFile.run(json!({"path": "ok.json", "content": "{\"a\": 1}\n"}), &ctx).await;
        assert_eq!(o.text, "Created ok.json (1 line).", "zero bytes on success");
        let o = WriteFile.run(json!({"path": "bad.json", "content": "{\"a\": }\n"}), &ctx).await;
        assert!(!o.is_error);
        assert!(
            o.text.starts_with("Created bad.json (1 line).\nProblems in bad.json:\nline 1, column 7: "),
            "{}",
            o.text
        );
        // An edit that breaks a file that parsed says so; one on a file already broken does not.
        put(d.path(), "c.json", "{\"a\": 1}\n");
        let o = edit(&ctx, json!({"path": "c.json", "old_string": "1", "new_string": "[1,"})).await;
        assert!(o.text.starts_with("Edited c.json (lines 1-1).\nProblems in c.json:\nline "), "{}", o.text);
        let o = edit(&ctx, json!({"path": "c.json", "old_string": "[1,", "new_string": "[2,"})).await;
        assert_eq!(o.text, "Edited c.json (lines 1-1).", "it was broken before");
    }

    #[tokio::test]
    async fn the_language_servers_errors_are_appended_up_to_ten_lines_and_waited_for_two_seconds_at_most() {
        let (d, mut ctx) = context();
        let many: String = (1..=14).map(|i| format!("a.rs:{i}: error: no\n")).collect();
        ctx.diagnostics = Some(std::sync::Arc::new(Says(Some(many), std::time::Duration::ZERO)));
        put(d.path(), "a.rs", "fn a() {}\n");
        let o = edit(&ctx, json!({"path": "a.rs", "old_string": "a()", "new_string": "b()"})).await;
        let told: Vec<&str> = o.text.lines().collect();
        assert_eq!(told[..2], ["Edited a.rs (lines 1-1).", "Problems in a.rs:"], "{}", o.text);
        assert_eq!(told.len(), 12, "ten lines of them");
        // Clean, or nothing to say: nothing is added; the built-in check is not run beside it.
        ctx.diagnostics = Some(std::sync::Arc::new(Says(None, std::time::Duration::ZERO)));
        let o = WriteFile.run(json!({"path": "b.json", "content": "{"}), &ctx).await;
        assert_eq!(o.text, "Created b.json (1 line).");
        // A server that is too slow is not waited for.
        ctx.diagnostics = Some(std::sync::Arc::new(Says(Some("late".into()), std::time::Duration::from_secs(30))));
        let t = std::time::Instant::now();
        let o = WriteFile.run(json!({"path": "c.rs", "content": "x"}), &ctx).await;
        assert_eq!(o.text, "Created c.rs (1 line).");
        assert!(t.elapsed() < std::time::Duration::from_secs(4), "{:?}", t.elapsed());
        // An edit that makes a new file asks once.
        ctx.diagnostics = Some(std::sync::Arc::new(Says(Some("x: error".into()), std::time::Duration::ZERO)));
        let o = edit(&ctx, json!({"path": "n.rs", "old_string": "", "new_string": "fn n() {}\n"})).await;
        assert_eq!(o.text.matches("Problems in").count(), 1, "{}", o.text);
    }

    #[tokio::test]
    async fn write_creates_folders_and_keeps_crlf() {
        let (d, ctx) = context();
        let o = WriteFile.run(json!({"path": "new/dir/f.txt", "content": "a\nb\n"}), &ctx).await;
        assert_eq!(o.text, "Created new/dir/f.txt (2 lines).");
        std::fs::write(d.path().join("w.txt"), "x\r\ny\r\n").expect("write");
        ReadFile.run(json!({"path": "w.txt"}), &ctx).await;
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

    #[tokio::test]
    async fn a_missed_edit_of_a_secret_file_quotes_none_of_its_lines() {
        let d = tempfile::tempdir().expect("dir");
        let mut ctx = crate::Context::new(
            std::sync::Arc::new(ca_workspace::Workspace::open(d.path(), &[]).expect("workspace")),
            None,
            std::time::Duration::from_secs(30),
        );
        ctx.result_chars = 16_000;
        std::fs::write(d.path().join(".env"), "API_KEY=do-not-show\n").expect("write");
        let o = EditFile
            .run(serde_json::json!({"path": ".env", "old_string": "API_KEY=changeme", "new_string": "x"}), &ctx)
            .await;
        assert!(o.is_error && !o.text.contains("do-not-show") && o.text.contains("read_file"), "{}", o.text);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_write_and_an_edit_put_a_new_file_in_the_old_ones_place() {
        use std::io::Read as _;
        let (d, ctx) = context();
        let file = d.path().join("a.txt");
        std::fs::write(&file, "one\n").expect("write");
        assert!(!ReadFile.run(json!({"path": "a.txt"}), &ctx).await.is_error);
        for (edit, args) in [
            (false, json!({"path": "a.txt", "content": "two\n"})),
            (true, json!({"path": "a.txt", "old_string": "two", "new_string": "three"})),
        ] {
            let was = std::fs::read_to_string(&file).expect("read");
            // Whoever had it open still reads the old content whole: the file was replaced, not written over.
            let mut held = std::fs::File::open(&file).expect("open");
            let o = if edit { EditFile.run(args, &ctx).await } else { WriteFile.run(args, &ctx).await };
            assert!(!o.is_error, "{}", o.text);
            let mut said = String::new();
            held.read_to_string(&mut said).expect("read");
            assert_eq!(said, was);
        }
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "three\n");
    }
}
