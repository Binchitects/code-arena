//! `code_nav`: where a symbol is defined, every reference to it, what it is (hover), and what is wrong in a file or in
//! the project, asked of the language servers ([`Navigator`]): those that run for the window, given by the IDE, or the
//! session's own elsewhere.
//!
//! It is listed for the model, not sent whole. A symbol is given by its name and a line near it, never a column: the
//! nearest place where the name stands is the one asked about ([`locate`]). Where no server answers (none may
//! be installed for the language; one may still be starting, hang or end) the code index answers instead, by name only, and the result says
//! which of the two it is from and why. A result is cut to a share of the window, with the count of what was left out.
//! The path it is given is resolved as `read_file`'s is, and a file that may hold secrets is left to `read_file`; a
//! place the servers name outside the workspace is given without its code.

use std::path::{Path, PathBuf};

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::code_change::Changer;
use crate::code_index::tools::{self as index, line_of};
use crate::code_index::{Sym, is_test};
use crate::text::holds_secrets;
use crate::{Context, Kind, Output, Tool, arg_str, arg_u64};

pub const NAME: &str = "code_nav";

/// What is asked of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    Definition,
    References,
    Hover,
}

/// A place in a file, its line and column from 1.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    /// The whole path, or the address of a page that is no file.
    pub file: PathBuf,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

/// Something wrong in a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    pub file: PathBuf,
    pub line: usize,
    pub col: usize,
    pub severity: Severity,
    pub message: String,
}

/// What a server found of a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Places(Vec<Place>),
    Words(String),
}

/// An answer, with the server it is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said<T> {
    pub server: String,
    /// What the server is still at (it indexes the project): its answer may not be whole.
    pub busy: Option<String>,
    /// The line the symbol was found on.
    pub line: Option<usize>,
    /// What else is to be known of the answer.
    pub note: Option<String>,
    pub got: T,
}

/// Who answers questions about code: the language servers of the window, or of the session. Each answers within seconds, or says in a
/// few words why it does not ("no language server runs for rust files").
#[async_trait::async_trait]
pub trait Navigator: std::fmt::Debug + Send + Sync {
    /// Whether a server can be asked about this file now.
    fn serves(&self, file: &Path) -> bool;
    async fn symbol(&self, about: About, file: &Path, symbol: &str, near: Option<usize>)
    -> Result<Said<Found>, String>;
    /// The errors and warnings of a file, or of every file the servers have looked at.
    async fn problems(&self, file: Option<&Path>) -> Result<Said<Vec<Problem>>, String>;
    /// Who works out changes to the code (`code_change`), where the servers can be asked for them.
    fn changer(&self) -> Option<&dyn Changer> {
        None
    }
}

/// Where a name stands in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    /// From 1.
    pub line: usize,
    /// The UTF-16 units before it on its line, as the servers count.
    pub units: usize,
}

/// The last part of a qualified name: what stands in the code.
pub(crate) fn last(symbol: &str) -> &str {
    symbol.trim().rsplit(['.', ':', '#', '>']).next().unwrap_or(symbol).trim_end_matches("()")
}

/// The place of a whole word on a line, in bytes.
pub(crate) fn on_line(line: &str, word: &str) -> Option<usize> {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    line.match_indices(word).map(|(i, _)| i).find(|i| {
        let (before, after) = (line[..*i].chars().next_back(), line[i + word.len()..].chars().next());
        !(word.starts_with(part) && before.is_some_and(part)) && !(word.ends_with(part) && after.is_some_and(part))
    })
}

/// The place of a symbol nearest to a line (from 1): the first in the text where no line is given.
pub fn locate(text: &str, symbol: &str, near: Option<usize>) -> Option<Spot> {
    let word = last(symbol);
    if word.is_empty() {
        return None;
    }
    let near = near.unwrap_or(1);
    let hits = text.lines().enumerate().filter_map(|(i, l)| on_line(l, word).map(|at| (i + 1, l, at)));
    let (line, content, at) = hits.min_by_key(|(n, ..)| n.abs_diff(near))?;
    Some(Spot { line, units: content[..at].encode_utf16().count() })
}

/// The characters a result may have: a third of what one result may fill, within bounds.
fn room(ctx: &Context) -> usize {
    (ctx.result_chars / 3).clamp(1_200, 12_000)
}

/// The most characters of a line of code, or of a problem's message.
const LINE_CHARS: usize = 160;

/// The most files whose lines are read to show them, and the biggest.
const MOST_FILES: usize = 60;
const BIGGEST: u64 = 2 * 1024 * 1024;

pub(crate) fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= LINE_CHARS {
        return one;
    }
    one.chars().take(LINE_CHARS).chain(['…']).collect()
}

/// A place's file as it is shown, and its real path where its lines may be shown too.
fn shown(ctx: &Context, file: &Path) -> (String, Option<PathBuf>) {
    let given = file.to_string_lossy();
    match ctx.workspace.resolve(&given) {
        Ok(real) => {
            let name = ctx.workspace.display(&real);
            let open = !holds_secrets(&given) && !holds_secrets(&real.to_string_lossy());
            (name, open.then_some(real))
        }
        Err(_) => (given.replace('\\', "/"), None),
    }
}

/// The lines of a file, for showing some of them; none for one that is big, or not text.
fn lines_of(file: &Path) -> Vec<String> {
    let fits = std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() <= BIGGEST);
    let text = fits.then(|| std::fs::read(file).ok()).flatten().and_then(|b| String::from_utf8(b).ok());
    text.unwrap_or_default().lines().map(str::to_string).collect()
}

pub(crate) fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// Rows under the name of their file, as many as fit in `room` characters, then how many were left out.
struct Rows {
    text: String,
    used: usize,
    room: usize,
    left: usize,
    left_files: usize,
}

impl Rows {
    fn new(room: usize) -> Rows {
        Rows { text: String::new(), used: 0, room, left: 0, left_files: 0 }
    }

    /// The rows of one file. A first file always gives its first row.
    fn file(&mut self, name: &str, rows: impl Iterator<Item = String>) {
        let (mut named, mut left) = (false, 0);
        for row in rows {
            let head = if named { 0 } else { name.chars().count() + 1 };
            let need = head + row.chars().count() + 3;
            if left > 0 || (self.used > 0 && self.used + need > self.room) {
                left += 1;
                continue;
            }
            if !named {
                self.text.push_str(&format!("\n{name}"));
                named = true;
            }
            self.text.push_str(&format!("\n  {row}"));
            self.used += need;
        }
        self.left += left;
        self.left_files += usize::from(left > 0);
    }

    fn end(mut self, what: &str) -> String {
        if self.left > 0 {
            self.text.push_str(&format!(
                "\n… {} in {} left out: grep in one folder gives the rest.",
                count(self.left, &format!("more {what}")),
                count(self.left_files, "file")
            ));
        }
        self.text
    }
}

/// What a server says twice is one: it is counted and shown once.
fn once<T: Ord>(mut all: Vec<T>) -> Vec<T> {
    all.sort();
    all.dedup();
    all
}

/// The places by file, each with its line of code: the file asked about first, then code before tests.
fn listed(ctx: &Context, mut places: Vec<Place>, first: Option<&Path>, what: &str) -> String {
    places.sort_by(|a, b| {
        let rank = |p: &Place| (first != Some(p.file.as_path()), is_test(&p.file.to_string_lossy().replace('\\', "/")));
        rank(a).cmp(&rank(b)).then_with(|| a.file.cmp(&b.file)).then(a.line.cmp(&b.line)).then(a.col.cmp(&b.col))
    });
    let mut rows = Rows::new(room(ctx));
    for (i, of) in places.chunk_by(|a, b| a.file == b.file).enumerate() {
        let (name, open) = shown(ctx, &of[0].file);
        // Past the room nothing is read any more.
        let lines = open.filter(|_| i < MOST_FILES && rows.left == 0).map(|f| lines_of(&f)).unwrap_or_default();
        rows.file(
            &name,
            of.iter().map(|p| {
                let code = lines.get(p.line - 1).map(|l| format!(" {}", short(l))).unwrap_or_default();
                format!("{}:{}{code}", p.line, p.col)
            }),
        );
    }
    rows.end(what)
}

/// The problems by file, the errors first.
fn wrong(ctx: &Context, mut all: Vec<Problem>) -> String {
    all.sort_by(|a, b| {
        a.severity.cmp(&b.severity).then_with(|| a.file.cmp(&b.file)).then(a.line.cmp(&b.line)).then(a.col.cmp(&b.col))
    });
    let mut rows = Rows::new(room(ctx));
    for of in all.chunk_by(|a, b| a.file == b.file && a.severity == b.severity) {
        let word = if of[0].severity == Severity::Error { "error" } else { "warning" };
        let (name, real) = shown(ctx, &of[0].file);
        rows.file(
            &name,
            of.iter().map(|p| {
                // A checker's message may quote the line it is about.
                let message = if real.is_some() { short(&p.message) } else { "(read_file asks for this file)".into() };
                format!("{}:{} {word}: {message}", p.line, p.col)
            }),
        );
    }
    rows.end("problem")
}

/// Cut at the room, with the count of the lines left out.
fn cut(ctx: &Context, text: &str) -> String {
    let (mut out, mut used, all) = (Vec::new(), 0, text.lines().count());
    for line in text.lines() {
        let long = line.chars().count();
        used += long + 1;
        if used > room(ctx) && !out.is_empty() {
            break;
        }
        let mut given: String = line.chars().take(room(ctx)).collect();
        if long > room(ctx) {
            given.push_str(&format!("… ({} left out)", count(long - room(ctx), "more character")));
        }
        out.push(given);
    }
    if out.len() < all {
        out.push(format!("… {} left out.", count(all - out.len(), "more line")));
    }
    out.join("\n")
}

/// What is said after an answer: what the server is still at, and what else is to be known of it.
fn after<T>(said: &Said<T>) -> String {
    let mut out = String::new();
    if let Some(at) = &said.busy {
        out.push_str(&format!("\n({} is still at work: {at}. More may be found once it is done.)", said.server));
    }
    if let Some(note) = &said.note {
        out.push_str(&format!("\n({note})"));
    }
    out
}

/// The agent's tool.
pub struct CodeNav;

/// What is said where nobody can be asked (`tools.languageServers` off, a sub-agent's own copy of the folder).
const NO_WINDOW: &str = "no language server is used here";

#[async_trait::async_trait]
impl Tool for CodeNav {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Asks the language servers about code: a symbol's definition, its references, its type and docs (hover), or the problems (errors, warnings) of a file, or of the project with no path. With no server it answers by name from the code index, and says so.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["definition", "references", "hover", "problems"]},
                    "symbol": {"type": "string", "description": "Its name as the code has it (not for problems)."},
                    "path": {"type": "string", "description": "A file it stands in; without it, where it is declared."},
                    "line": {"type": "integer", "description": "A line at or near it."}
                },
                "required": ["action"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        let of = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
        if of("symbol").is_empty() { of("path") } else { of("symbol") }.to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let about = match arg_str(&args, "action") {
            Ok("definition") => About::Definition,
            Ok("references") => About::References,
            Ok("hover") => About::Hover,
            Ok("problems") => {
                return match file_of(&args, ctx) {
                    Ok(file) => problems(ctx, file.as_deref()).await,
                    Err(o) => o,
                };
            }
            Ok(other) => {
                return Output::error(format!(
                    "action is definition, references, hover or problems, not {}",
                    short(other)
                ));
            }
            Err(o) => return o,
        };
        let symbol = args.get("symbol").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        if last(&symbol).is_empty() || symbol.contains(char::is_whitespace) {
            return Output::error("symbol is one name as the code has it: `run_tools`, `Runner.run_tools`");
        }
        let file = match file_of(&args, ctx) {
            Ok(f) => f,
            Err(o) => return o,
        };
        ask(ctx, about, &symbol, file, arg_u64(&args, "line").map(|l| l as usize)).await
    }
}

/// The file a call names, by `read_file`'s rules; none where it names none.
pub(crate) fn file_of(args: &Value, ctx: &Context) -> Result<Option<PathBuf>, Output> {
    let given = args.get("path").and_then(Value::as_str).unwrap_or_default().trim();
    if given.is_empty() {
        return Ok(None);
    }
    let real = ctx.workspace.resolve(given).map_err(|e| Output::error(e.to_string()))?;
    if holds_secrets(given) || holds_secrets(&real.to_string_lossy()) {
        return Err(Output::error(format!("{given} may hold secrets: read_file asks the person for it")));
    }
    if !real.is_file() {
        return Err(Output::error(format!("{given} is not a file")));
    }
    Ok(Some(real))
}

async fn problems(ctx: &Context, file: Option<&Path>) -> Output {
    let of = file.map_or_else(|| "the project".to_string(), |f| ctx.workspace.display(f));
    let said = match &ctx.navigator {
        Some(n) => n.problems(file).await,
        None => Err(NO_WINDOW.into()),
    };
    match said {
        Ok(mut said) => {
            let all = once(std::mem::take(&mut said.got));
            let n = |s| all.iter().filter(|p| p.severity == s).count();
            let head = if all.is_empty() {
                format!("{} finds no errors or warnings in {of}.", said.server)
            } else {
                let (errors, warnings) = (n(Severity::Error), n(Severity::Warning));
                format!("{} on {of}: {}, {}.", said.server, count(errors, "error"), count(warnings, "warning"))
            };
            Output::ok(format!("{head}{}{}", wrong(ctx, all), after(&said)))
        }
        // The index knows no problems: nothing is made up for them.
        Err(why) => Output::error(format!(
            "The problems of {of} are not known: {why}, and the code index has none. Run the project's own check or build."
        )),
    }
}

/// The declarations of a name in the index with their files' whole paths, those of `file` first; or why not.
pub(crate) async fn declared(
    ctx: &Context,
    symbol: &str,
    file: Option<&Path>,
) -> Result<Vec<(PathBuf, String, Sym)>, String> {
    let ix = index::index(ctx).await.map_err(|o| o.text)?;
    let mut found: Vec<(PathBuf, String, Sym)> = ix
        .with(|files| index::definitions(files, symbol))
        .into_iter()
        .map(|(p, s)| (ix.root().join(&p), p, s))
        .collect();
    found.sort_by_key(|(full, ..)| file != Some(full.as_path()));
    Ok(found)
}

async fn ask(ctx: &Context, about: About, symbol: &str, file: Option<PathBuf>, line: Option<usize>) -> Output {
    let Some(nav) = &ctx.navigator else {
        return by_name(ctx, about, symbol, file.as_deref(), NO_WINDOW).await;
    };
    // A line says nothing without its file.
    let line = line.filter(|_| file.is_some());
    let (mut at, mut near, mut others) = (file.clone(), line, 0);
    if line.is_none() {
        // Where it is declared, when the call does not say where it stands: in the file it names, or in any.
        let mut all = declared(ctx, symbol, file.as_deref()).await.unwrap_or_default();
        if let Some(f) = &file {
            all.retain(|(full, ..)| full == f);
        }
        others = all.len().saturating_sub(1);
        if let Some((full, _, s)) = all.into_iter().next() {
            (at, near) = (Some(full), Some(s.line));
        }
    }
    let Some(at) = at else {
        let why = "no path was given, and the index does not know where it is declared";
        return by_name(ctx, about, symbol, None, why).await;
    };
    let said = match nav.symbol(about, &at, symbol, near).await {
        Ok(said) => said,
        Err(why) => return by_name(ctx, about, symbol, file.as_deref(), &why).await,
    };
    let place = format!("{}:{}", ctx.workspace.display(&at), said.line.unwrap_or(1));
    let asked = format!("{} on {} ({place})", said.server, last(symbol));
    let text = match &said.got {
        Found::Words(w) if !w.trim().is_empty() => format!("{asked}:\n{}", cut(ctx, w)),
        Found::Places(p) if !p.is_empty() => {
            let (ctx, places, what) =
                (ctx.clone(), once(p.clone()), if about == About::References { "reference" } else { "definition" });
            let n = count(places.len(), what);
            let rows = tokio::task::spawn_blocking(move || listed(&ctx, places, Some(&at), what)).await;
            format!("{asked}: {n}.{}", rows.unwrap_or_default())
        }
        _ => {
            let busy = said.busy.as_ref().map(|b| format!(", and is still at work: {b}")).unwrap_or_default();
            let why = format!("{} found nothing at {place}{busy}", said.server);
            return by_name(ctx, about, symbol, file.as_deref(), &why).await;
        }
    };
    let others = if others > 0 {
        format!("\n({} of this name: give path and line for another.)", count(others, "other declaration"))
    } else {
        String::new()
    };
    Output::ok(format!("{text}{}{others}", after(&said)))
}

/// The code index's answer, by name alone, and why it is not a server's.
async fn by_name(ctx: &Context, about: About, symbol: &str, file: Option<&Path>, why: &str) -> Output {
    let head = format!("From the code index, by name only ({why}).");
    let defs = match declared(ctx, symbol, file).await {
        Ok(d) => d,
        Err(e) => return Output::error(format!("No answer: {why}. {e}")),
    };
    if about == About::References {
        return users(ctx, symbol, &head).await;
    }
    if defs.is_empty() {
        return Output::ok(format!("{head} No symbol named {symbol} is in it: code_search finds near ones, grep any."));
    }
    let rows: Vec<String> = defs.iter().map(|(_, p, s)| line_of(p, s)).collect();
    Output::ok(format!("{head}\n{}", cut(ctx, &rows.join("\n"))))
}

/// The lines that have the name in the files the index says use it.
async fn users(ctx: &Context, symbol: &str, head: &str) -> Output {
    let ix = match index::index(ctx).await {
        Ok(ix) => ix,
        Err(o) => return o,
    };
    let word = last(symbol).to_string();
    let files = ix.with(|all| index::users(all, &word));
    let (of, root, ctx2, name) = (files.len(), ix.root().to_path_buf(), ctx.clone(), word.clone());
    let read = tokio::task::spawn_blocking(move || {
        let mut places = Vec::new();
        for file in files.iter().take(MOST_FILES).map(|f| root.join(f)) {
            // Only what the tools may read: the index is of the whole repository, the workspace may be a folder of it.
            let Some(open) = shown(&ctx2, &file).1 else { continue };
            for (i, line) in lines_of(&open).iter().enumerate() {
                if let Some(at) = on_line(line, &name) {
                    places.push(Place { file: open.clone(), line: i + 1, col: line[..at].encode_utf16().count() + 1 });
                }
            }
        }
        let n = places.len();
        (n, listed(&ctx2, places, None, "line"))
    });
    let Ok((n, rows)) = read.await else { return Output::error("the files could not be read") };
    if of == 0 {
        return Output::ok(format!("{head} No file uses the name {word}."));
    }
    let more = if of > MOST_FILES { format!(", of which the first {MOST_FILES} were read") } else { String::new() };
    Output::ok(format!(
        "{head} {} with the name {word}, another symbol's of that name among them, in {}{more}.{rows}",
        count(n, "line"),
        count(of, "file")
    ))
}

#[cfg(test)]
mod tests;
