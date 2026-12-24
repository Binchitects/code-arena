//! glob and grep, over the files git would see (`.gitignore` holds), never through a link that leads outside.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ca_llm::ToolDef;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, SearcherBuilder, Sink, SinkContext, SinkContextKind, SinkMatch};
use serde_json::{Value, json};

use crate::code_index::{CodeIndex, Sym, tools};
use crate::text::holds_secrets;
use crate::{Context, Kind, Output, Tool, arg_bool, arg_str, arg_u64};

const MOST_FILES: usize = 2000;
/// A file this big in a folder is skipped (and counted); named as `path`, it is searched.
const BIG_FILE: u64 = 5 * 1024 * 1024;
const TIME: Duration = Duration::from_secs(30);
/// What the search holds of one file at most: past it (a line this long), the file's search stops and says so.
const HEAP: usize = 64 * 1024 * 1024;
/// Kinds of line `shapes` tells apart at most, and shows when no limit is given.
const MOST_SHAPES: usize = 10_000;
const SHAPES_SHOWN: usize = 20;

/// The files under `dir` that git would see, in path order. Links that lead outside are left out.
fn walk(dir: &Path, ctx: &Context) -> impl Iterator<Item = PathBuf> {
    let ws = ctx.workspace.clone();
    ignore::WalkBuilder::new(dir)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .require_git(false)
        .follow_links(false)
        .sort_by_file_name(std::cmp::Ord::cmp)
        .filter_entry(|e| e.file_name() != ".git")
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file() || t.is_symlink()))
        .filter_map(move |e| {
            let plain = e.file_type().is_some_and(|t| t.is_file());
            let p = e.into_path();
            // A link is followed only when where it leads is inside; a plain file of a folder walked is.
            if plain {
                return Some(p);
            }
            let real = ws.resolve(&p.to_string_lossy()).ok().filter(|real| real.is_file())?;
            // Nor into git's own folder, which is not walked by its name either: its settings may hold a sign-in.
            let below = real.strip_prefix(ws.root()).unwrap_or(&real);
            (!below.components().any(|c| c.as_os_str() == ".git")).then_some(p)
        })
}

pub struct Glob;

#[async_trait::async_trait]
impl Tool for Glob {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "glob".into(),
            description: "Finds files by name: **/*.rs, src/**/*.{ts,tsx}. Follows .gitignore. Gives paths relative to the working directory.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "A glob: * within a name, ** across folders, {a,b} for either."},
                    "path": {"type": "string", "description": "The folder to look in (the working directory when not given)."}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("pattern").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let pattern = match arg_str(&args, "pattern") {
            Ok(p) => p.to_string(),
            Err(o) => return o,
        };
        let base = args.get("path").and_then(Value::as_str).unwrap_or(".").to_string();
        let dir = match ctx.workspace.resolve(&base) {
            Ok(d) => d,
            Err(e) => return Output::error(e.to_string()),
        };
        let glob = match globset::GlobBuilder::new(&pattern).literal_separator(true).build() {
            Ok(g) => g.compile_matcher(),
            Err(e) => return Output::error(format!("{pattern} is not a glob: {e}")),
        };
        // A pattern with no folder in it matches a name anywhere, as people mean `*.rs`.
        let anywhere = !pattern.contains('/');
        let ctx2 = ctx.clone();
        let found = tokio::task::spawn_blocking(move || {
            let mut found = Vec::new();
            let mut more = 0usize;
            for p in walk(&dir, &ctx2) {
                let rel = p.strip_prefix(&dir).unwrap_or(&p);
                let hit = glob.is_match(rel) || (anywhere && rel.file_name().is_some_and(|n| glob.is_match(n)));
                if hit {
                    if found.len() < MOST_FILES {
                        found.push(ctx2.workspace.display(&p));
                    } else {
                        more += 1;
                    }
                }
            }
            (found, more)
        })
        .await;
        let Ok((found, more)) = found else { return Output::error("the search stopped") };
        if found.is_empty() {
            return Output::ok(format!("No file matches {pattern}."));
        }
        let mut out = found.join("\n");
        if more > 0 {
            out.push_str(&format!("\n… and {more} more: narrow the pattern."));
        }
        Output::ok(out)
    }
}

pub struct Grep;

/// Matches shown when no `limit` is given, and the most one may be.
const LIMIT: usize = 100;
const MOST_MATCHES: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Lines,
    Files,
    Count,
    /// The matching lines by kind (numbers masked), with how many and where the first is.
    Shapes,
}

/// The kinds of line found, by their shape: how many, and where the first is (`path:line`).
#[derive(Default)]
struct Kinds {
    counts: std::collections::HashMap<String, (u64, String)>,
    others: u64,
}

/// What a search may take: its time, the most one line may hold, and the bytes of one file it reads (all of them,
/// but for a test that stops it inside a file).
struct Limits {
    time: Duration,
    heap: usize,
    bytes: u64,
}

const LIMITS: Limits = Limits { time: TIME, heap: HEAP, bytes: u64::MAX };

/// A file read until a time (or a number of bytes): past it, it reads as ended, and says how far it got.
struct Timed<R> {
    inner: R,
    until: Instant,
    most: u64,
    read: u64,
    stopped: bool,
}

impl<R: std::io::Read> std::io::Read for Timed<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() >= self.until || self.read >= self.most {
            self.stopped = true;
            return Ok(0);
        }
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

/// What one file gave: its lines (a match with its context), and how many of them matched.
struct Hit {
    file: PathBuf,
    shown: String,
    entries: Vec<String>,
    count: usize,
    /// The function each of `entries` is in, for the matches the code index knows it of.
    inside: Vec<Option<String>>,
}

/// Declarations of the name searched for that are put first at most.
const DECLARED: usize = 3;

/// Whether a pattern is a name and nothing else.
fn is_name(pattern: &str) -> bool {
    pattern.len() >= 3
        && pattern.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && pattern.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Where the code index says a name is declared, a line for each, among the files this search looks in
/// (`searched`): an ignored one, one that may hold secrets and one outside its path or glob are not in them. Only
/// what the index holds already, of files that have not changed since.
fn declared(ix: &CodeIndex, name: &str, searched: impl Fn(&Path) -> bool) -> Vec<String> {
    let found: Vec<(String, Sym)> = ix.with(|files| {
        let all = tools::definitions(files, name).into_iter();
        all.filter(|(_, s)| s.name == name && s.kind != "heading").collect()
    });
    let mut lines = Vec::new();
    let mut more = 0;
    for (rel, s) in found {
        if lines.len() >= DECLARED {
            more += 1;
            continue;
        }
        let file = ix.root().join(&rel);
        if searched(&file) && tools::fresh(ix, &file).is_some_and(|(_, e)| e.symbols.contains(&s)) {
            lines.push(tools::line_of(&rel, &s));
        }
    }
    if more > 0 {
        lines.push(format!("… and up to {more} more declarations"));
    }
    lines
}

#[async_trait::async_trait]
impl Tool for Grep {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "grep".into(),
            description: "Searches file contents by regex (Rust syntax), with context lines. Follows .gitignore; skips binary files. Gives each file's path, then N: text lines. output shapes: the lines by kind (numbers masked), most first, as a log's errors in brief.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "description": "A folder or file (default: the working directory)."},
                    "glob": {"type": "string", "description": "Only files matching it: *.rs, src/**/*.ts."},
                    "ignore_case": {"type": "boolean"},
                    "context": {"type": "integer", "description": "Lines around each match (0-10)."},
                    "output": {"type": "string", "enum": ["lines", "files", "count", "shapes"]},
                    "limit": {"type": "integer", "description": "Matches to show (default 100, max 500)."},
                    "literal": {"type": "boolean", "description": "Plain text, not a regex."},
                    "invert": {"type": "boolean", "description": "The lines that do not match."}
                },
                "required": ["pattern"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("pattern").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        self.within(args, ctx, LIMITS).await
    }
}

impl Grep {
    /// A search within `limits`.
    async fn within(&self, args: Value, ctx: &Context, limits: Limits) -> Output {
        let Limits { time, heap, bytes } = limits;
        let pattern = match arg_str(&args, "pattern") {
            Ok(p) => p.to_string(),
            Err(o) => return o,
        };
        let base = args.get("path").and_then(Value::as_str).unwrap_or(".").to_string();
        let target = match ctx.workspace.resolve(&base) {
            Ok(d) => d,
            Err(e) => return Output::error(e.to_string()),
        };
        let literal = arg_bool(&args, "literal");
        let regex = if literal { regex::escape(&pattern) } else { pattern.clone() };
        let matcher = match RegexMatcherBuilder::new().case_insensitive(arg_bool(&args, "ignore_case")).build(&regex) {
            Ok(m) => m,
            Err(e) => {
                return Output::error(format!(
                    "{pattern} is not a regular expression this reads: {e} (set literal: true to search the text as it is)"
                ));
            }
        };
        let filter = match args.get("glob").and_then(Value::as_str) {
            Some(g) => match globset::Glob::new(g) {
                Ok(g) => Some(g.compile_matcher()),
                Err(e) => return Output::error(format!("{g} is not a glob: {e}")),
            },
            None => None,
        };
        let mode = match args.get("output").and_then(Value::as_str) {
            None | Some("lines") => Shape::Lines,
            Some("files") => Shape::Files,
            Some("count") => Shape::Count,
            Some("shapes") => Shape::Shapes,
            Some(other) => return Output::error(format!("output {other} is not one of lines, files, count, shapes")),
        };
        let shown_by_default = if mode == Shape::Shapes { SHAPES_SHOWN } else { LIMIT };
        let limit = (arg_u64(&args, "limit").unwrap_or(shown_by_default as u64) as usize).clamp(1, MOST_MATCHES);
        let invert = arg_bool(&args, "invert");
        let context = if mode == Shape::Lines { arg_u64(&args, "context").unwrap_or(0).min(10) as usize } else { 0 };
        let ctx2 = ctx.clone();
        let result = tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let files: Vec<PathBuf> =
                if target.is_file() { vec![target.clone()] } else { walk(&target, &ctx2).collect() };
            let mut secret = 0usize;
            let mut searcher = SearcherBuilder::new()
                .binary_detection(BinaryDetection::quit(0))
                .line_number(true)
                .before_context(context)
                .after_context(context)
                .invert_match(invert)
                .heap_limit(Some(heap))
                .build();
            let mut hits: Vec<Hit> = Vec::new();
            let mut kinds = Kinds::default();
            let (mut shown_matches, mut more) = (0usize, false);
            let (mut searched, mut skipped_big, mut left) = (0usize, 0usize, 0usize);
            let mut cut_short: Option<String> = None;
            let mut failed: Vec<String> = Vec::new();
            for (i, f) in files.iter().enumerate() {
                if i > 0 && started.elapsed() > time {
                    left = files.len() - i;
                    break;
                }
                if !target.is_file() && std::fs::metadata(f).map(|m| m.len() > BIG_FILE).unwrap_or(true) {
                    skipped_big += 1;
                    continue;
                }
                if let Some(g) = &filter {
                    let rel = f.strip_prefix(&target).unwrap_or(f);
                    if !g.is_match(rel) && !rel.file_name().is_some_and(|n| g.is_match(n)) {
                        continue;
                    }
                }
                // Not what may hold secrets, by its name or the name a link leads to: read_file asks for those.
                if holds_secrets(&f.to_string_lossy())
                    || std::fs::canonicalize(f).is_ok_and(|real| holds_secrets(&real.to_string_lossy()))
                {
                    secret += 1;
                    continue;
                }
                searched += 1;
                let mut hit = Hit {
                    file: f.clone(),
                    shown: ctx2.workspace.display(f),
                    entries: Vec::new(),
                    count: 0,
                    inside: Vec::new(),
                };
                let room = if mode == Shape::Lines { limit - shown_matches } else { usize::MAX };
                let shown_path = hit.shown.clone();
                let mut sink = Collect {
                    secrets: &ctx2.secrets,
                    hit: &mut hit,
                    keep: mode == Shape::Lines,
                    gaps: context > 0,
                    first_only: mode == Shape::Files,
                    room,
                    more: &mut more,
                    last: None,
                    kinds: (mode == Shape::Shapes).then_some(&mut kinds),
                };
                let file = match std::fs::File::open(f) {
                    Ok(file) => file,
                    Err(e) => {
                        failed.push(format!("{shown_path}: {}", crate::files::io_words(&e)));
                        continue;
                    }
                };
                let mut timed = Timed { inner: file, until: started + time, most: bytes, read: 0, stopped: false };
                if let Err(e) = searcher.search_reader(&matcher, &mut timed, &mut sink) {
                    // grep-searcher's words when a line would take more than the heap it is given.
                    let why = if e.to_string().contains("configured allocation limit") {
                        format!("a line over {} MB stopped its search", heap / (1024 * 1024))
                    } else {
                        e.to_string()
                    };
                    failed.push(format!("{shown_path}: {why}"));
                }
                if timed.stopped {
                    let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
                    cut_short = Some(format!(
                        "in {shown_path}, {} of its {} MB searched",
                        timed.read / (1024 * 1024),
                        size.div_ceil(1024 * 1024)
                    ));
                    left = files.len() - i - 1;
                }
                if matches!(mode, Shape::Files | Shape::Count) && hit.count > 0 && hits.len() >= limit {
                    more = true;
                }
                if hit.count > 0 && !(mode != Shape::Lines && more) {
                    shown_matches += hit.count;
                    hits.push(hit);
                }
                if more || cut_short.is_some() {
                    break;
                }
            }
            // What the code index knows of it, when one is loaded: never waited for, never read from the disk here.
            let index = ctx2.index.as_ref().filter(|ix| mode == Shape::Lines && !invert && !ix.is_off());
            let mut first = Vec::new();
            if let Some(ix) = index.filter(|_| !hits.is_empty()) {
                if is_name(&pattern) {
                    first = declared(ix, &pattern, |f| {
                        let within = filter.as_ref().is_none_or(|g| {
                            let rel = f.strip_prefix(&target).unwrap_or(f);
                            g.is_match(rel) || rel.file_name().is_some_and(|n| g.is_match(n))
                        });
                        // By name first: a common one is declared in thousands of files, few of them searched here.
                        within
                            && files.iter().any(|o| o == f)
                            && !holds_secrets(&std::fs::canonicalize(f).unwrap_or(f.to_path_buf()).to_string_lossy())
                    });
                }
                for h in &mut hits {
                    let Some((_, e)) = tools::fresh(ix, &h.file) else { continue };
                    h.inside =
                        h.entries.iter().map(|l| Some(tools::enclosing(&e, matched(l)?)?.qualified.clone())).collect();
                }
            }
            (hits, first, more, searched, skipped_big, left, secret, kinds, cut_short, failed, pattern)
        })
        .await;
        let Ok((hits, first, more, searched, skipped_big, left, secret, kinds, cut_short, failed, pattern)) = result
        else {
            return Output::error("the search stopped");
        };
        let unsearched = match secret {
            0 => String::new(),
            1 => "\n(1 file that may hold secrets was not searched: read it with read_file.)".into(),
            n => format!("\n({n} files that may hold secrets were not searched: read each with read_file.)"),
        };
        let mut notes = String::new();
        if skipped_big > 0 {
            notes.push_str(&format!("\n({skipped_big} files over 5 MB were skipped: give one as path to search it.)"));
        }
        if let Some(at) = &cut_short {
            notes.push_str(&format!(
                "\n(The search stopped after {} s {at}, with {left} files left: narrow the path or the pattern.)",
                time.as_secs()
            ));
        } else if left > 0 {
            notes.push_str(&format!("\n(The search stopped after {} s, with {left} files left.)", time.as_secs()));
        }
        for f in failed.iter().take(5) {
            notes.push_str(&format!("\n({f}.)"));
        }
        if failed.len() > 5 {
            notes.push_str(&format!("\n(… and {} more files not searched.)", failed.len() - 5));
        }
        notes.push_str(&unsearched);
        if hits.is_empty() {
            return Output::ok(format!("No match for {pattern} in {searched} files searched.{notes}"));
        }
        let mut out = String::new();
        if mode == Shape::Shapes {
            let mut all: Vec<(&String, &(u64, String))> = kinds.counts.iter().collect();
            all.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(b.0)));
            let lines: u64 = hits.iter().map(|h| h.count as u64).sum();
            out.push_str(&format!(
                "{} matching lines, of {} kinds (numbers as #), most first:\n",
                crate::outline::grouped(lines),
                crate::outline::grouped(all.len() as u64)
            ));
            for (s, (n, first)) in all.iter().take(limit) {
                out.push_str(&format!("  {}× {s}  (first at {first})\n", crate::outline::grouped(*n)));
            }
            if all.len() > limit {
                out.push_str(&format!("… {} more kinds: raise limit (500 at most).\n", all.len() - limit));
            }
            if kinds.others > 0 {
                out.push_str(&format!(
                    "({} lines past {MOST_SHAPES} kinds were not told apart.)\n",
                    crate::outline::grouped(kinds.others)
                ));
            }
            out.truncate(out.trim_end().len());
            out.push_str(&notes);
            return Output::ok(out);
        }
        // What the index adds takes only the room the matches leave.
        let plain: usize =
            hits.iter().map(|h| h.shown.len() + 1 + h.entries.iter().map(|e| e.len() + 1).sum::<usize>()).sum();
        let mut room = ctx.result_chars.saturating_sub(plain + notes.len() + 120);
        for d in first {
            let d = format!("declared at {}\n", ctx.secrets.hide(d));
            if d.len() <= room {
                room -= d.len();
                out.push_str(&d);
            }
        }
        for h in &hits {
            match mode {
                Shape::Lines => {
                    out.push_str(&h.shown);
                    out.push('\n');
                    for (i, e) in h.entries.iter().enumerate() {
                        out.push_str(e);
                        if let Some(f) = h.inside.get(i).and_then(Option::as_ref) {
                            let f = format!("  ‹in {f}›");
                            if f.len() <= room {
                                room -= f.len();
                                out.push_str(&f);
                            }
                        }
                        out.push('\n');
                    }
                }
                Shape::Files => out.push_str(&format!("{}\n", h.shown)),
                Shape::Count | Shape::Shapes => out.push_str(&format!("{}: {}\n", h.shown, h.count)),
            }
        }
        out.truncate(out.trim_end().len());
        if more {
            let what = if mode == Shape::Lines { "matches" } else { "files" };
            out.push_str(&format!(
                "\n… more {what} past {limit}: raise limit (500 at most), or narrow the pattern or the path."
            ));
        }
        out.push_str(&notes);
        Output::ok(out)
    }
}

/// The line number of a match as it is listed (` 12: text`); none for a line around one.
fn matched(entry: &str) -> Option<usize> {
    let (n, rest) = entry.trim_start().split_at(entry.trim_start().find(|c: char| !c.is_ascii_digit())?);
    rest.starts_with(": ").then(|| n.parse().ok()).flatten()
}

struct Collect<'a> {
    /// Hides a line's secrets before it is cut or counted by its shape.
    secrets: &'a crate::secrets::Secrets,
    hit: &'a mut Hit,
    /// Lines are kept (the files and count modes keep none).
    keep: bool,
    /// A `--` between lines that are not next to each other (with context lines only).
    gaps: bool,
    /// Stop at the first match.
    first_only: bool,
    /// Matches that may still be kept; one past it says there are more.
    room: usize,
    more: &'a mut bool,
    last: Option<u64>,
    /// Each match counted by its shape (the shapes output).
    kinds: Option<&'a mut Kinds>,
}

impl Collect<'_> {
    fn push(&mut self, number: Option<u64>, sep: char, bytes: &[u8]) {
        if let (Some(n), Some(last)) = (number, self.last)
            && self.gaps
            && n > last + 1
        {
            self.hit.entries.push("--".into());
        }
        self.last = number.or(self.last);
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\n', '\r']);
        let text: String = if text.chars().count() > 300 {
            // A little past what is shown, so that a token the cut goes through is still known for one.
            let text = self.secrets.hide_cut(text.chars().take(300 + 4096).collect());
            text.chars().take(300).chain("…".chars()).collect()
        } else {
            text.to_string()
        };
        self.hit.entries.push(format!(" {}{sep} {text}", number.unwrap_or(0)));
    }
}

impl Sink for Collect<'_> {
    type Error = std::io::Error;
    fn matched(&mut self, _s: &grep_searcher::Searcher, m: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if self.hit.count >= self.room {
            *self.more = true;
            return Ok(false);
        }
        self.hit.count += 1;
        if let Some(k) = self.kinds.as_deref_mut() {
            let text = String::from_utf8_lossy(&m.bytes()[..m.bytes().len().min(4096)]);
            let s = crate::outline::shape(&self.secrets.hide(text.into_owned()));
            if let Some(c) = k.counts.get_mut(&s) {
                c.0 += 1;
            } else if k.counts.len() < MOST_SHAPES {
                let at = format!("{}:{}", self.hit.shown, m.line_number().unwrap_or(0));
                k.counts.insert(s, (1, at));
            } else {
                k.others += 1;
            }
        }
        if self.keep {
            self.push(m.line_number(), ':', m.bytes());
        }
        Ok(!self.first_only)
    }
    fn context(&mut self, _s: &grep_searcher::Searcher, c: &SinkContext<'_>) -> Result<bool, Self::Error> {
        if self.keep && matches!(c.kind(), SinkContextKind::Before | SinkContextKind::After) {
            self.push(c.line_number(), '-', c.bytes());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::context;
    use std::sync::Arc;

    fn tree(d: &Path) {
        std::fs::create_dir_all(d.join("src/deep")).expect("mkdir");
        std::fs::create_dir_all(d.join("target")).expect("mkdir");
        std::fs::write(d.join(".gitignore"), "target/\n").expect("write");
        std::fs::write(d.join("src/main.rs"), "fn main() {\n    let total = 1;\n    println!(\"{total}\");\n}\n")
            .expect("write");
        std::fs::write(d.join("src/deep/lib.rs"), "pub fn total() -> u32 { 2 }\n").expect("write");
        std::fs::write(d.join("target/out.rs"), "fn total() {}\n").expect("write");
        std::fs::write(d.join("notes.md"), "Total: none\n").expect("write");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_into_gits_own_folder_is_not_found_or_searched() {
        let (d, ctx) = context();
        std::fs::create_dir_all(d.path().join("sub/.git")).expect("mkdir");
        std::fs::write(d.path().join("sub/.git/config"), "extraheader = basic\n").expect("write");
        std::fs::write(d.path().join("a.txt"), "extraheader is a setting\n").expect("write");
        std::os::unix::fs::symlink("sub/.git/config", d.path().join("plain.txt")).expect("link");
        std::os::unix::fs::symlink("a.txt", d.path().join("b.txt")).expect("link");
        let o = Grep.run(json!({"pattern": "extraheader"}), &ctx).await;
        assert!(o.text.contains("a.txt") && o.text.contains("b.txt") && !o.text.contains("basic"), "{}", o.text);
        let o = super::Glob.run(json!({"pattern": "*.txt"}), &ctx).await;
        assert_eq!(o.text, "a.txt\nb.txt");
    }

    #[tokio::test]
    async fn glob_follows_gitignore() {
        let (d, ctx) = context();
        tree(d.path());
        let o = Glob.run(json!({"pattern": "**/*.rs"}), &ctx).await;
        assert_eq!(o.text, "src/deep/lib.rs\nsrc/main.rs");
        let o = Glob.run(json!({"pattern": "*.md"}), &ctx).await;
        assert_eq!(o.text, "notes.md");
    }

    #[tokio::test]
    async fn grep_groups_lines_by_file_with_context_and_case() {
        let (d, ctx) = context();
        tree(d.path());
        let o = Grep.run(json!({"pattern": "total", "glob": "*.rs"}), &ctx).await;
        assert_eq!(
            o.text,
            "src/deep/lib.rs\n 1: pub fn total() -> u32 { 2 }\nsrc/main.rs\n 2:     let total = 1;\n 3:     println!(\"{total}\");"
        );
        let o = Grep.run(json!({"pattern": "^total", "ignore_case": true}), &ctx).await;
        assert_eq!(o.text, "notes.md\n 1: Total: none");
        let o = Grep.run(json!({"pattern": "let total", "context": 1, "path": "src/main.rs"}), &ctx).await;
        assert_eq!(o.text, "src/main.rs\n 1- fn main() {\n 2:     let total = 1;\n 3-     println!(\"{total}\");");
    }

    #[tokio::test]
    async fn files_and_count_modes_list_in_name_order() {
        let (d, ctx) = context();
        tree(d.path());
        let o = Grep.run(json!({"pattern": "total", "output": "files"}), &ctx).await;
        assert_eq!(o.text, "src/deep/lib.rs\nsrc/main.rs");
        let o = Grep.run(json!({"pattern": "total", "output": "count", "ignore_case": true}), &ctx).await;
        assert_eq!(o.text, "notes.md: 1\nsrc/deep/lib.rs: 1\nsrc/main.rs: 2");
        let o = Grep.run(json!({"pattern": "total", "output": "files", "limit": 1}), &ctx).await;
        assert!(o.text.starts_with("src/deep/lib.rs\n… more files past 1"), "{}", o.text);
        assert!(Grep.run(json!({"pattern": "total", "output": "nope"}), &ctx).await.is_error);
    }

    #[tokio::test]
    async fn literal_finds_text_as_it_is() {
        let (d, ctx) = context();
        std::fs::write(d.path().join("a.txt"), "call foo(1)\nx = a.b\naxb\n").expect("write");
        let o = Grep.run(json!({"pattern": "foo(", "literal": true}), &ctx).await;
        assert_eq!(o.text, "a.txt\n 1: call foo(1)");
        let o = Grep.run(json!({"pattern": "a.b", "literal": true}), &ctx).await;
        assert_eq!(o.text, "a.txt\n 2: x = a.b");
        let o = Grep.run(json!({"pattern": "foo("}), &ctx).await;
        assert!(o.is_error && o.text.ends_with("(set literal: true to search the text as it is)"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_secret_where_a_long_line_is_cut_is_hidden_and_so_is_one_in_a_lines_shape() {
        let (d, ctx) = crate::testing::context();
        let token = ["ghp", "_", "R7tQ2mZx9KpL4vNc8WsB1dYf6HgJ3uTa5EoI"].concat();
        let long = format!("find {} {token} {}\n", "a".repeat(275), "b".repeat(400));
        std::fs::write(d.path().join("log.txt"), format!("{long}find {token}\n")).expect("write");
        // A line that is not cut is hidden with the whole result, by the turn.
        let o = Grep.run(json!({"pattern": "find a"}), &ctx).await;
        assert!(o.text.contains("[secret hidden: Git") && !o.text.contains("ghp_"), "{}", o.text);
        let o = Grep.run(json!({"pattern": "find ghp", "output": "shapes"}), &ctx).await;
        assert!(o.text.contains("[secret hidden: GitHub token]") && !o.text.contains("ghp_"), "{}", o.text);
        ctx.secrets.set(false);
        assert!(Grep.run(json!({"pattern": "find"}), &ctx).await.text.contains(&token));
    }

    #[tokio::test]
    async fn grep_leaves_files_that_may_hold_secrets_unsearched_and_says_so() {
        let (d, ctx) = context();
        std::fs::write(d.path().join(".env"), "NEEDLE=do-not-show\n").expect("write");
        std::fs::write(d.path().join(".env.example"), "NEEDLE=example\n").expect("write");
        std::fs::write(d.path().join("a.txt"), "NEEDLE\n").expect("write");
        let o = Grep.run(json!({"pattern": "NEEDLE"}), &ctx).await;
        assert!(o.text.contains("a.txt") && o.text.contains(".env.example"), "{}", o.text);
        assert!(!o.text.contains("do-not-show"), "{}", o.text);
        assert!(o.text.contains("1 file that may hold secrets was not searched"), "{}", o.text);
        let o = Grep.run(json!({"pattern": "NEEDLE", "path": ".env"}), &ctx).await;
        assert!(!o.text.contains("do-not-show") && o.text.contains("read_file"), "{}", o.text);
        let o = Grep.run(json!({"pattern": "absent"}), &ctx).await;
        assert!(o.text.starts_with("No match for absent in 2 files searched.\n(1 file"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_limit_stops_with_a_more_line_and_a_miss_says_how_many_files_were_searched() {
        let (d, ctx) = context();
        let text: String = (1..=12).map(|i| format!("hit {i}\n")).collect();
        std::fs::write(d.path().join("a.txt"), &text).expect("write");
        std::fs::write(d.path().join("b.txt"), &text).expect("write");
        let o = Grep.run(json!({"pattern": "hit", "limit": 5}), &ctx).await;
        let lines: Vec<&str> = o.text.lines().collect();
        assert_eq!(lines.len(), 7, "{}", o.text);
        assert_eq!((lines[0], lines[1], lines[5]), ("a.txt", " 1: hit 1", " 5: hit 5"));
        assert!(lines[6].starts_with("… more matches past 5: raise limit"), "{}", o.text);
        // Exactly the limit, in the first file, and the second has some: more.
        let o = Grep.run(json!({"pattern": "hit", "limit": 12}), &ctx).await;
        assert!(o.text.contains("… more matches past 12") && !o.text.contains("b.txt"), "{}", o.text);
        let o = Grep.run(json!({"pattern": "absent"}), &ctx).await;
        assert_eq!(o.text, "No match for absent in 2 files searched.");
    }

    /// What grep gave for `total` over this crate's files: grouped by file and the old way (the path on every line).
    #[tokio::test]
    async fn grouped_output_is_shorter_and_reads_back_to_the_same_matches() {
        let (_d, mut ctx) = context();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        ctx.workspace = Arc::new(ca_workspace::Workspace::open(&src, &[]).expect("workspace"));
        let o = Grep.run(json!({"pattern": "ctx", "path": "crates/ca-agent", "limit": 100}), &ctx).await;
        assert!(!o.is_error);
        let (mut file, mut old, mut back) = (String::new(), String::new(), Vec::new());
        for l in o.text.lines() {
            if l.starts_with(' ') {
                let (n, text) = l.trim_start().split_once(": ").expect("line");
                old.push_str(&format!("{file}:{n}: {text}\n"));
                back.push((file.clone(), n.parse::<u64>().expect("number")));
            } else if !l.starts_with('…') {
                file = l.to_string();
            }
        }
        // Every reported line is where the text is.
        for (f, n) in &back {
            let body = std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(body.lines().nth(*n as usize - 1).expect("line").contains("ctx"), "{f}:{n}");
        }
        assert!(back.len() == 100, "{}", back.len());
        println!("grouped {} B, with the path on every line {} B", o.text.len(), old.len());
        assert!(o.text.len() * 4 <= old.len() * 3, "at least a quarter shorter");
    }

    #[tokio::test]
    async fn shapes_count_a_logs_lines_by_kind_and_invert_takes_the_rest() {
        let (d, ctx) = context();
        let log = "INFO start\nERROR db timeout after 30ms\nERROR db timeout after 4100ms\nINFO tick 7\nERROR disk full\nERROR db timeout after 9ms\n";
        std::fs::write(d.path().join("a.log"), log).expect("write");
        let o = Grep.run(json!({"pattern": "ERROR", "output": "shapes"}), &ctx).await;
        assert_eq!(
            o.text,
            "4 matching lines, of 2 kinds (numbers as #), most first:\n  3× ERROR db timeout after #ms  (first at a.log:2)\n  1× ERROR disk full  (first at a.log:5)"
        );
        let o = Grep.run(json!({"pattern": "ERROR", "output": "shapes", "limit": 1}), &ctx).await;
        assert!(o.text.ends_with("(first at a.log:2)\n… 1 more kinds: raise limit (500 at most)."), "{}", o.text);
        let o = Grep.run(json!({"pattern": "ERROR", "invert": true}), &ctx).await;
        assert_eq!(o.text, "a.log\n 1: INFO start\n 4: INFO tick 7");
        let o = Grep.run(json!({"pattern": "ERROR", "invert": true, "output": "count"}), &ctx).await;
        assert_eq!(o.text, "a.log: 2");
        // Every file counts, whatever the limit on kinds shown.
        std::fs::write(d.path().join("b.log"), "ERROR disk full\n").expect("write");
        let o = Grep.run(json!({"pattern": "ERROR", "output": "shapes", "limit": 1}), &ctx).await;
        assert!(o.text.starts_with("5 matching lines, of 2 kinds"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_search_past_its_time_stops_inside_a_file_and_says_how_far_it_got() {
        let (d, ctx) = context();
        let text: String = (1..=100_000).map(|i| format!("row {i}\n")).collect();
        std::fs::write(d.path().join("big.txt"), &text).expect("write");
        let zero = Limits { time: Duration::ZERO, ..LIMITS };
        let o = Grep.within(json!({"pattern": "absent", "path": "big.txt"}), &ctx, zero).await;
        assert_eq!(
            o.text,
            "No match for absent in 1 files searched.\n(The search stopped after 0 s in big.txt, 0 of its 1 MB searched, with 0 files left: narrow the path or the pattern.)"
        );
        let o = Grep.run(json!({"pattern": "^row 99999$", "path": "big.txt"}), &ctx).await;
        assert_eq!(o.text, "big.txt\n 99999: row 99999");
        // Stopped inside the file, after 1 of its 4 MB: what it had searched by then is given.
        let text: String = (1..=300_000).map(|i| format!("row {i}\n")).collect();
        std::fs::write(d.path().join("big.txt"), &text).expect("write");
        let mb = Limits { bytes: 1024 * 1024, ..LIMITS };
        let o = Grep.within(json!({"pattern": "^row (1|299999)$", "path": "big.txt"}), &ctx, mb).await;
        assert!(
            o.text.starts_with("big.txt\n") && o.text.contains(": row 1\n") && !o.text.contains("299999"),
            "{}",
            o.text
        );
        assert!(o.text.contains("in big.txt, 1 of its 4 MB searched, with 0 files left"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_line_past_the_heap_stops_its_file_s_search_and_is_said() {
        let (d, ctx) = context();
        std::fs::write(d.path().join("one.txt"), format!("a\n{}\nb\n", "z".repeat(3 * 1024 * 1024))).expect("write");
        let small = Limits { heap: 1024 * 1024, ..LIMITS };
        let o = Grep.within(json!({"pattern": "b", "path": "one.txt"}), &ctx, small).await;
        assert!(o.text.contains("one.txt: a line over 1 MB stopped its search"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_bad_pattern_is_said() {
        let (_d, ctx) = context();
        assert!(Grep.run(json!({"pattern": "(unclosed"}), &ctx).await.is_error);
    }

    /// A folder with its index loaded.
    fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Context) {
        let (d, mut ctx) = context();
        for (p, text) in files {
            let p = d.path().join(p);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        }
        let ix = CodeIndex::new(ctx.workspace.root(), None);
        ix.sync(None);
        ctx.index = Some(Arc::new(ix));
        (d, ctx)
    }

    const CALLS: (&str, &str) =
        ("a.rs", "struct Car;\nimpl Car {\n    fn go(&self) {\n        let n = 1;\n        load_all(n);\n    }\n}\n");
    const DECLARES: (&str, &str) = ("src/z.rs", "/// Loads.\npub fn load_all(n: u32) {\n    let _ = n;\n}\n");

    #[tokio::test]
    async fn a_name_the_index_knows_has_its_declaration_first_and_matches_say_their_function() {
        let (_d, mut ctx) = indexed(&[CALLS, DECLARES]);
        let o = Grep.run(json!({"pattern": "load_all"}), &ctx).await;
        assert_eq!(
            o.text,
            "declared at src/z.rs:2-4  function load_all  `pub fn load_all(n: u32)`  (Loads.)\na.rs\n 5:         load_all(n);  ‹in Car.go›\nsrc/z.rs\n 2: pub fn load_all(n: u32) {"
        );
        // Past the limit of matches the declaration is still first.
        let o = Grep.run(json!({"pattern": "load_all", "limit": 1}), &ctx).await;
        assert!(o.text.starts_with("declared at src/z.rs:2-4") && o.text.contains("more matches past 1"), "{}", o.text);
        // A pattern that is no name gets the functions alone; a line around a match has none.
        let o = Grep.run(json!({"pattern": "load_a.*n", "path": "a.rs", "context": 1}), &ctx).await;
        assert_eq!(o.text, "a.rs\n 4-         let n = 1;\n 5:         load_all(n);  ‹in Car.go›\n 6-     }");
        // The other outputs are as they were.
        let o = Grep.run(json!({"pattern": "load_all", "output": "files"}), &ctx).await;
        assert_eq!(o.text, "a.rs\nsrc/z.rs");
        // Off, or without an index: as today.
        let plain = "a.rs\n 5:         load_all(n);\nsrc/z.rs\n 2: pub fn load_all(n: u32) {";
        ctx.index.as_ref().expect("index").set_off(true);
        assert_eq!(Grep.run(json!({"pattern": "load_all"}), &ctx).await.text, plain);
        ctx.index = None;
        assert_eq!(Grep.run(json!({"pattern": "load_all"}), &ctx).await.text, plain);
        // One that has loaded nothing is not loaded for it.
        ctx.index = Some(Arc::new(CodeIndex::new(ctx.workspace.root(), None)));
        assert_eq!(Grep.run(json!({"pattern": "load_all"}), &ctx).await.text, plain);
    }

    #[tokio::test]
    async fn a_declaration_the_search_does_not_look_at_is_not_named() {
        let (d, ctx) = indexed(&[CALLS, DECLARES, ("lib/y.py", "def load_all():\n    pass\n")]);
        // Outside its path, outside its glob, ignored since, and changed since.
        let o = Grep.run(json!({"pattern": "load_all", "path": "a.rs"}), &ctx).await;
        assert!(!o.text.contains("declared at"), "{}", o.text);
        let o = Grep.run(json!({"pattern": "load_all", "glob": "*.py"}), &ctx).await;
        assert!(o.text.starts_with("declared at lib/y.py:1") && !o.text.contains("z.rs"), "{}", o.text);
        std::fs::write(d.path().join(".gitignore"), "lib/\n").expect("write");
        std::fs::write(d.path().join("src/z.rs"), "// moved\n\n\npub fn load_all() {}\n").expect("write");
        let o = Grep.run(json!({"pattern": "load_all"}), &ctx).await;
        assert!(!o.text.contains("declared at"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_file_that_may_hold_secrets_is_not_named_by_what_the_index_adds() {
        let (_d, ctx) = indexed(&[CALLS, (".env.py", "def load_all():\n    pass\n")]);
        let o = Grep.run(json!({"pattern": "load_all"}), &ctx).await;
        assert!(o.text.starts_with("a.rs\n") && !o.text.contains("def load_all"), "{}", o.text);
    }

    #[tokio::test]
    async fn what_the_index_adds_stays_within_the_results_size() {
        let (_d, mut ctx) = indexed(&[CALLS, DECLARES]);
        ctx.result_chars = 100;
        let o = Grep.run(json!({"pattern": "load_all"}), &ctx).await;
        assert_eq!(o.text, "a.rs\n 5:         load_all(n);\nsrc/z.rs\n 2: pub fn load_all(n: u32) {");
    }

    #[test]
    fn a_match_is_told_from_a_line_around_it_by_its_mark() {
        assert_eq!((matched(" 12: a: b"), matched(" 12- a: b"), matched("--")), (Some(12), None, None));
        assert!(is_name("load_all") && !is_name("load.*") && !is_name("a") && !is_name("1ab"));
    }
}
