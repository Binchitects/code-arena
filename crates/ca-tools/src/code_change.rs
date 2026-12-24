//! `code_change`: a symbol renamed everywhere, a file moved with its imports, or a quick fix of the language server's,
//! worked out by the server ([`Changer`]) and written by Code Arena as its other edits are.
//!
//! It is listed for the model, not sent whole. What a call would change is worked out before anyone is asked
//! ([`Tool::touches`]), so that the deny rules see every file and the person's one question names them all; the call
//! that then runs does that very change, or none of it: a file that changed meanwhile refuses the whole. Refused whole
//! too are a place outside the folders the tools may use, one in git's own folder, one that may hold secrets, a text
//! the server does not have as it is on disk, and an answer of a server that still indexes the project.
//!
//! A server renames what is code. The lines left with the old name (comments, strings, docs, settings, or another
//! symbol of that name) are always listed. Where no server answers, the code index offers a rename of whole words, by
//! name only: listed first, and done only by a second call that confirms it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::code_index::parse::{Lang, lang_of};
use crate::code_index::tools as index;
use crate::code_index::walker;
use crate::code_nav::{Said, count, declared, file_of, last, on_line, short};
use crate::files::{held_open, in_git_folder, io_words, write_held};
use crate::stamps::{Read, Splice, splices};
use crate::text::{self, Encoding, holds_secrets};
use crate::{Context, Kind, Output, Tool, Touched, arg_bool, arg_str, arg_u64};

pub const NAME: &str = "code_change";

/// A piece of a text put in another's place, its ends as lines and UTF-16 units from 0, as the servers count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub start: (usize, usize),
    pub end: (usize, usize),
    pub new: String,
}

/// What a server would change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edits {
    /// Each file (its whole path) with its pieces.
    pub files: Vec<(PathBuf, Vec<Piece>)>,
    /// Files that move: from, to.
    pub moves: Vec<(PathBuf, PathBuf)>,
}

/// A quick fix a server offers for a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub title: String,
    /// The server says it is the one to take.
    pub preferred: bool,
    /// Its edits, or why it cannot be done here.
    pub edits: Result<Edits, String>,
}

/// Why there is no change to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum No {
    /// No server answers for the file: in a few words why.
    Server(String),
    /// The change is not to be made now, or not at all.
    Change(String),
}

/// Who works changes out: the language servers, where the [`crate::code_nav::Navigator`] can ask them. Nothing is
/// written by it.
#[async_trait::async_trait]
pub trait Changer: Send + Sync {
    async fn rename(&self, file: &Path, symbol: &str, near: Option<usize>, to: &str) -> Result<Said<Edits>, No>;
    /// The edits that a file's move asks of the others (their imports). The move itself is not among them.
    async fn rename_file(&self, from: &Path, to: &Path) -> Result<Said<Edits>, No>;
    async fn fixes(&self, file: &Path, line: usize) -> Result<Said<Vec<Fix>>, No>;
    /// The change was written: the servers are told of each file (made, changed or gone).
    fn wrote(&self, files: &[(PathBuf, Wrote)]);
}

/// What became of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    Made,
    Changed,
    Gone,
}

/// The most files one change may touch.
const MOST_FILES: usize = 300;
/// A file bigger than this is not changed.
const BIGGEST: u64 = 4 * 1024 * 1024;
/// The lines left that are listed, and how long they are looked for.
const LEFT: usize = 20;
const LOOK: Duration = Duration::from_secs(3);
/// The files a result or a list names.
const NAMED: usize = 40;
/// The changes worked out and not yet run that are kept, and the offers.
const KEPT: usize = 8;

/// One file as the change would leave it.
#[derive(Debug, Clone)]
struct Planned {
    real: PathBuf,
    shown: String,
    was: Vec<u8>,
    before: Arc<str>,
    after: Arc<str>,
    /// How its lines moved, for edits by line number of what was read before.
    moved: Vec<Splice>,
    enc: Encoding,
    pieces: usize,
}

/// A change worked out and not made.
#[derive(Debug, Clone, Default)]
struct Plan {
    files: Vec<Planned>,
    /// From, to: whole paths.
    moves: Vec<(PathBuf, PathBuf)>,
    /// "Renamed go to run", for the result's head.
    did: String,
    /// Who worked it out.
    by: String,
    note: Option<String>,
    left: Option<Left>,
    /// The file whose errors are looked at once it is written.
    main: Option<PathBuf>,
    /// The fix that was taken, which the call may not name: for the question.
    fix: Option<String>,
}

/// What is looked for once the change is made.
#[derive(Debug, Clone)]
enum Left {
    Word(String),
    /// A file's old name.
    File(PathBuf),
}

enum Worked {
    Change(Box<Plan>),
    /// Nothing to change: what the call is answered.
    Say(Output),
}

/// The agent's tool.
#[derive(Default)]
pub struct CodeChange {
    /// What calls worked out that have not run yet, by the folder and the arguments.
    plans: Mutex<Vec<(String, Worked)>>,
    /// The renames by name that were listed, by what they would do.
    offers: Mutex<Vec<u64>>,
}

fn refused(why: impl std::fmt::Display) -> Output {
    Output::error(format!("{why} Nothing was changed."))
}

/// A path the change would write, as the workspace has it; or why it may not.
fn place(ctx: &Context, path: &Path) -> Result<(PathBuf, String), String> {
    let given = path.to_string_lossy();
    let real = ctx
        .workspace
        .resolve(&given)
        .map_err(|_| format!("The change reaches {given}, outside the folders the tools may use."))?;
    let shown = ctx.workspace.display(&real);
    if in_git_folder(&real) {
        return Err(format!("The change reaches {shown}, in git's own folder."));
    }
    if holds_secrets(&given) || holds_secrets(&real.to_string_lossy()) {
        return Err(format!("The change reaches {shown}, which may hold secrets."));
    }
    Ok((real, shown))
}

/// A file as it is now: its bytes, its text and how that is written.
fn read(real: &Path, shown: &str) -> Result<(Vec<u8>, String, Encoding), String> {
    let meta = std::fs::metadata(real).map_err(|e| format!("{shown}: {}.", io_words(&e)))?;
    if !meta.is_file() || meta.len() > BIGGEST {
        return Err(format!("{shown} is no file this can change (not a plain file, or over 4 MB)."));
    }
    let was = std::fs::read(real).map_err(|e| format!("{shown}: {}.", io_words(&e)))?;
    let (text, enc) = text::decode(&was).map_err(|_| format!("{shown} is not text."))?;
    Ok((was, text, enc))
}

/// The byte a line and its UTF-16 units stand at, `starts` being where the text's lines begin. Past a line's end is its end; past the last line is none, but for
/// the text's own end.
fn at(text: &str, starts: &[usize], (line, units): (usize, usize)) -> Option<usize> {
    let start = *starts.get(line)?;
    let rest = &text[start..];
    let content = rest.split('\n').next().unwrap_or_default();
    let content = content.strip_suffix('\r').unwrap_or(content);
    let mut left = units;
    for (i, c) in content.char_indices() {
        if left == 0 {
            return Some(start + i);
        }
        // Between the halves of a character is no place.
        left = left.checked_sub(c.len_utf16())?;
    }
    Some(start + content.len())
}

/// Whether a character is part of a name.
fn part(c: &char) -> bool {
    c.is_alphanumeric() || *c == '_' || *c == '$'
}

/// Whether a place is within a name: one cut there is not the name that is being renamed.
fn within_a_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(|c| part(&c)) && text[at..].chars().next().is_some_and(|c| part(&c))
}

/// The text around a range out to whole words.
fn widened(text: &str, from: usize, to: usize) -> &str {
    let from = from - text[..from].chars().rev().take_while(part).map(char::len_utf8).sum::<usize>();
    let to = to + text[to..].chars().take_while(part).map(char::len_utf8).sum::<usize>();
    &text[from..to]
}

/// A text with pieces of it replaced, and how its lines moved. `word`: what each replaced place must hold, the name
/// being renamed; a place without it means that the server has another text than the disk.
fn replaced(text: &str, pieces: &[Piece], word: Option<&str>) -> Result<(String, Vec<Splice>), String> {
    let other = "the server has another version of it than the disk: ask again in a moment";
    let crlf = text::uses_crlf(text);
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let mut all = Vec::new();
    for p in pieces {
        let (Some(from), Some(to)) = (at(text, &starts, p.start), at(text, &starts, p.end)) else {
            return Err(other.into());
        };
        if from > to {
            return Err("the server's edit ends before it begins".into());
        }
        // A place that cuts a name is one of another text too: a server that counts from another start is off by a
        // letter, and the name is still near.
        let cuts = || within_a_word(text, from) || within_a_word(text, to);
        if word.is_some_and(|w| !widened(text, from, to).contains(w) || cuts()) {
            return Err(other.into());
        }
        all.push((from, to, if crlf { text::to_crlf(&p.new) } else { p.new.clone() }));
    }
    // Pieces put in at one place stay in their order.
    all.sort_by_key(|(from, to, _)| (*from, *to));
    // A replacement said twice is one; two pieces put in at one place are two, alike or not (a second bracket).
    all.dedup_by(|b, a| a == b && a.0 < a.1);
    if all.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("the server's edits overlap".into());
    }
    let (mut out, mut done) = (String::with_capacity(text.len()), 0);
    for (from, to, new) in &all {
        out.push_str(&text[done..*from]);
        out.push_str(new);
        done = *to;
    }
    out.push_str(&text[done..]);
    let cuts: Vec<(usize, usize, &str)> = all.iter().map(|(from, to, new)| (*from, *to, new.as_str())).collect();
    Ok((out, splices(text, &cuts)))
}

/// A server's edits checked and worked out, every one before the first is written. Reads files: off the loop.
fn worked_out(ctx: &Context, edits: Edits, word: Option<&str>) -> Result<Plan, String> {
    let mut plan = Plan::default();
    for (from, to) in &edits.moves {
        let ((from, shown), (to, there)) = (place(ctx, from)?, place(ctx, to)?);
        if !from.is_file() {
            return Err(format!("{shown} is not a file that is there."));
        }
        if to.exists() {
            return Err(format!("{there} is there already."));
        }
        if plan.moves.iter().any(|m| *m == (from.clone(), to.clone())) {
            continue;
        }
        // The second would be put over the first.
        if plan.moves.iter().any(|(f, t)| *f == from || *t == to) {
            return Err(format!("The server would move {shown} to {there} and another file there too, or it twice."));
        }
        plan.moves.push((from, to));
    }
    let mut files: BTreeMap<PathBuf, (String, Vec<Piece>)> = BTreeMap::new();
    for (path, pieces) in edits.files {
        let (real, shown) = place(ctx, &path)?;
        // Edits of a file under the name it will have are made before it moves.
        let real = plan.moves.iter().find(|(_, to)| *to == real).map_or(real, |(from, _)| from.clone());
        files.entry(real).or_insert_with(|| (shown, vec![])).1.extend(pieces);
    }
    if files.len() > MOST_FILES {
        return Err(format!("The change reaches {} files, more than {MOST_FILES}.", files.len()));
    }
    for (real, (shown, pieces)) in files {
        let (was, before, enc) = read(&real, &shown)?;
        let (after, moved) = replaced(&before, &pieces, word).map_err(|why| format!("{shown}: {why}."))?;
        if let Some(why) = crate::secrets::marker_refused(&after, &before) {
            return Err(format!("{shown}: {why}"));
        }
        if after != before {
            let (before, after) = (before.into(), after.into());
            plan.files.push(Planned { real, shown, was, before, after, moved, enc, pieces: pieces.len() });
        }
    }
    if plan.files.is_empty() && plan.moves.is_empty() {
        return Err("The server found nothing to change.".into());
    }
    Ok(plan)
}

/// Whether a text is a name in most languages: what a rename may put in.
fn is_name(s: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    !s.is_empty() && s.chars().count() <= 200 && s.chars().all(part) && !s.starts_with(|c: char| c.is_ascii_digit())
}

/// Every whole word on a line, in bytes.
fn words_on(line: &str, word: &str) -> Vec<usize> {
    let (mut out, mut from) = (Vec::new(), 0);
    while let Some(i) = line.get(from..).and_then(|rest| {
        // Looked at with the character before it, which may make it another word.
        let back = line[..from].chars().next_back().map_or(0, char::len_utf8);
        on_line(&line[from - back..], word).map(|i| i + from - back).filter(|i| *i >= from || rest.is_empty())
    }) {
        out.push(i);
        from = i + word.len();
    }
    out
}

fn kept<T>(list: &Mutex<Vec<T>>, one: T) {
    let mut l = list.lock().unwrap_or_else(|e| e.into_inner());
    if l.len() >= KEPT {
        l.remove(0);
    }
    l.push(one);
}

/// What a call is kept by until it runs: whose it is too, as another agent's of the same words may have been worked out
/// from other files.
fn key_of(ctx: &Context, args: &Value) -> String {
    format!("{}\n{:?}\n{args}", ctx.workspace.root().display(), ctx.owner)
}

impl CodeChange {
    async fn work(&self, args: &Value, ctx: &Context) -> Worked {
        let done = match arg_str(args, "action") {
            Ok("rename") => self.rename(args, ctx).await,
            Ok("rename_file") => self.rename_file(args, ctx).await,
            Ok("fix") => self.fix(args, ctx).await,
            Ok(other) => Err(Output::error(format!("action is rename, rename_file or fix, not {}", short(other)))),
            Err(o) => Err(o),
        };
        done.map_or_else(Worked::Say, |p| Worked::Change(Box::new(p)))
    }

    /// Edits worked out off the loop.
    async fn planned(ctx: &Context, edits: Edits, word: Option<String>) -> Result<Plan, Output> {
        let c = ctx.clone();
        let done = tokio::task::spawn_blocking(move || worked_out(&c, edits, word.as_deref())).await;
        done.map_err(|_| refused("The change could not be worked out."))?.map_err(refused)
    }

    async fn rename(&self, args: &Value, ctx: &Context) -> Result<Plan, Output> {
        let symbol = args.get("symbol").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        let to = arg_str(args, "to")?.trim().to_string();
        let word = last(&symbol).to_string();
        if !is_name(&word) || symbol.contains(char::is_whitespace) {
            return Err(Output::error("symbol is one name as the code has it: `run_tools`, `Runner.run_tools`"));
        }
        if !is_name(&to) {
            return Err(Output::error("to is one new name: letters, digits, _ or $, no digit first"));
        }
        if to == word {
            return Err(Output::error("to is the name it has"));
        }
        let file = file_of(args, ctx)?;
        let line = arg_u64(args, "line").map(|l| l as usize).filter(|_| file.is_some());
        let (mut place, mut near) = (file.clone(), line);
        if line.is_none() {
            let mut all = declared(ctx, &symbol, file.as_deref()).await.unwrap_or_default();
            if let Some(f) = &file {
                all.retain(|(full, ..)| full == f);
            }
            if all.len() > 1 {
                let rows: Vec<String> = all.iter().take(LEFT).map(|(_, p, s)| index::line_of(p, s)).collect();
                return Err(refused(format!(
                    "{} are named {symbol}: give path and line of the one to rename.\n{}\n",
                    count(all.len(), "declaration"),
                    rows.join("\n")
                )));
            }
            if let Some((full, _, s)) = all.into_iter().next() {
                (place, near) = (Some(full), Some(s.line));
            }
        }
        let Some(place) = place else {
            return Err(Output::error(format!(
                "The code index has no {symbol}: give path and line of a place it stands at. Nothing was changed."
            )));
        };
        let changer = ctx.navigator.as_ref().and_then(|n| n.changer());
        let said = match changer {
            Some(c) => c.rename(&place, &symbol, near, &to).await,
            None => Err(No::Server("no language server runs here".into())),
        };
        let said = match said {
            Ok(said) => said,
            Err(No::Change(why)) => return Err(refused(format!("{why}."))),
            Err(No::Server(why)) => return self.by_name(args, ctx, &symbol, &to, &why).await,
        };
        settled(&said)?;
        let mut plan = Self::planned(ctx, said.got, Some(word.clone())).await?;
        plan.did = format!("Renamed {word} to {to}");
        plan.by = said.server;
        plan.note = said.note;
        plan.left = Some(Left::Word(word));
        plan.main = Some(place);
        Ok(plan)
    }

    /// The whole words of that name in the code files of the symbol's language, replaced: listed first, and done by a
    /// second call that confirms the same change.
    async fn by_name(&self, args: &Value, ctx: &Context, symbol: &str, to: &str, why: &str) -> Result<Plan, Output> {
        let defs = declared(ctx, symbol, None).await.map_err(|e| refused(format!("{why}. {e}")))?;
        let word = last(symbol).to_string();
        let Some(lang) = defs.first().and_then(|(full, ..)| lang_of(full)).filter(|l| *l != Lang::Markdown) else {
            return Err(refused(format!("{why}, and the code index has no code that declares {symbol}.")));
        };
        let ix = index::index(ctx).await?;
        // The index knows the names of three characters or more; a shorter one is looked for in every file.
        let short_one = word.chars().count() < 3 || word.contains('$');
        let mut files: Vec<String> = ix.with(|all| match short_one {
            true => all.iter().filter(|(_, e)| !e.secret).map(|(p, _)| p.to_string()).collect(),
            false => index::users(all, &word),
        });
        files.extend(defs.iter().map(|(_, p, _)| p.clone()));
        files.sort();
        files.dedup();
        let (root, c, w, new) = (ix.root().to_path_buf(), ctx.clone(), word.clone(), to.to_string());
        let read = tokio::task::spawn_blocking(move || {
            let (mut edits, mut rows) = (Edits::default(), Vec::new());
            for rel in files.iter().filter(|f| lang_of(Path::new(f.as_str())) == Some(lang)) {
                let full = root.join(rel);
                // The index is of the whole repository, the workspace may be a folder of it.
                let Ok((real, shown)) = place(&c, &full) else { continue };
                let Ok((_, text, _)) = read(&real, &shown) else { continue };
                let mut pieces = Vec::new();
                for (n, line) in text.split('\n').enumerate() {
                    let found = words_on(line, &w);
                    if !found.is_empty() {
                        rows.push(format!("{shown}:{} {}", n + 1, short(line)));
                    }
                    for i in found {
                        let from = line[..i].encode_utf16().count();
                        let (start, end) = ((n, from), (n, from + w.encode_utf16().count()));
                        pieces.push(Piece { start, end, new: new.clone() });
                    }
                }
                if !pieces.is_empty() {
                    edits.files.push((real, pieces));
                }
            }
            (edits, rows)
        });
        let (edits, rows) = read.await.map_err(|_| refused("The files could not be read."))?;
        let mut plan = Self::planned(ctx, edits, Some(word.clone())).await?;
        let mut print = format!("{}\n{word}\n{to}\n", ctx.workspace.root().display());
        for f in &plan.files {
            print.push_str(&format!("{}\n{}\n", f.shown, f.before));
        }
        let print = crate::code_index::fnv(print.as_bytes());
        let offered = {
            let mut offers = self.offers.lock().unwrap_or_else(|e| e.into_inner());
            let at = offers.iter().position(|o| *o == print).filter(|_| arg_bool(args, "confirm"));
            at.map(|i| offers.remove(i)).is_some()
        };
        if !offered {
            kept(&self.offers, print);
            let words: usize = plan.files.iter().map(|f| f.pieces).sum();
            let more = rows.len().saturating_sub(LEFT);
            let mut text = format!(
                "Nothing was changed yet: {why}. By name only, from the code index, {} {word} in {} would become {to}, another symbol's of that name and those in comments and strings among them:\n{}",
                count(words, "whole word"),
                count(plan.files.len(), "file"),
                rows.iter().take(LEFT).cloned().collect::<Vec<_>>().join("\n")
            );
            if more > 0 {
                text.push_str(&format!("\n… {} left out.", count(more, "more line")));
            }
            if defs.len() > 1 {
                text.push_str(&format!("\n{} have this name: all would be renamed.", count(defs.len(), "declaration")));
            }
            text.push_str("\nIf every line is meant, call again with the same arguments and confirm: true.");
            return Err(Output::ok(text));
        }
        plan.did = format!("Renamed {word} to {to}, by name only");
        plan.by = "the code index".into();
        plan.left = Some(Left::Word(word));
        plan.main = defs.first().map(|(full, ..)| full.clone());
        Ok(plan)
    }

    async fn rename_file(&self, args: &Value, ctx: &Context) -> Result<Plan, Output> {
        let Some(from) = file_of(args, ctx)? else { return Err(Output::error("path is missing: the file to move")) };
        let given = arg_str(args, "to")?.trim().to_string();
        let mut to = ctx.workspace.resolve(&given).map_err(|e| Output::error(e.to_string()))?;
        if (to.is_dir() || given.ends_with(std::path::is_separator))
            && let Some(name) = from.file_name()
        {
            to = to.join(name);
        }
        let said = match ctx.navigator.as_ref().and_then(|n| n.changer()) {
            Some(c) => c.rename_file(&from, &to).await,
            None => Err(No::Server("no language server runs here".into())),
        };
        let (mut edits, by, note) = match said {
            Ok(said) => {
                settled(&said)?;
                (said.got, said.server, said.note)
            }
            Err(No::Change(why)) => return Err(refused(format!("{why}."))),
            Err(No::Server(why)) => {
                if !arg_bool(args, "confirm") {
                    let (c, f) = (ctx.clone(), from.clone());
                    let left = tokio::task::spawn_blocking(move || left_of(&c, &Left::File(f), &[])).await;
                    let named = left.unwrap_or_default();
                    return Err(Output::ok(format!(
                        "Nothing was changed yet: {why}, so no import would be put right.{} Call again with confirm: true to move the file alone.",
                        if named.is_empty() { " No line names the file.".into() } else { format!("\n{named}\n") }
                    )));
                }
                (Edits::default(), "no language server: imports are as they were".to_string(), None)
            }
        };
        edits.moves.retain(|(f, _)| *f != from);
        edits.moves.push((from.clone(), to.clone()));
        let mut plan = Self::planned(ctx, edits, None).await?;
        plan.did = format!("Moved {} to {}", ctx.workspace.display(&from), ctx.workspace.display(&to));
        plan.by = by;
        plan.note = note;
        plan.left = Some(Left::File(from));
        Ok(plan)
    }

    async fn fix(&self, args: &Value, ctx: &Context) -> Result<Plan, Output> {
        let Some(file) = file_of(args, ctx)? else { return Err(Output::error("path is missing: the file to fix")) };
        let Some(line) = arg_u64(args, "line").filter(|l| *l > 0) else {
            return Err(Output::error("line is missing: the line the problem is on"));
        };
        let place = format!("{}:{line}", ctx.workspace.display(&file));
        let said = match ctx.navigator.as_ref().and_then(|n| n.changer()) {
            Some(c) => c.fixes(&file, line as usize).await,
            None => Err(No::Server("no language server runs here".into())),
        };
        let said = said.map_err(|no| match no {
            No::Change(why) => refused(format!("{why}.")),
            No::Server(why) => refused(format!("No fix is known for {place}: {why}. Use edit_file.")),
        })?;
        settled(&said)?;
        if said.got.is_empty() {
            return Err(Output::ok(format!("{} offers no fix for {place}. Nothing was changed.", said.server)));
        }
        let title = args.get("title").and_then(Value::as_str).unwrap_or_default().trim().to_lowercase();
        let found: Vec<&Fix> = if title.is_empty() {
            let preferred: Vec<&Fix> = said.got.iter().filter(|f| f.preferred).collect();
            if preferred.len() == 1 { preferred } else { said.got.iter().collect() }
        } else {
            let exact: Vec<&Fix> = said.got.iter().filter(|f| f.title.to_lowercase() == title).collect();
            let part = || said.got.iter().filter(|f| f.title.to_lowercase().contains(&title)).collect();
            if exact.is_empty() { part() } else { exact }
        };
        let [one] = found[..] else {
            let rows: Vec<String> = said.got.iter().take(LEFT).map(|f| format!("- {}", short(&f.title))).collect();
            return Err(Output::ok(format!(
                "{} offers {} for {place}; nothing was changed. Call again with the title of one:\n{}",
                said.server,
                count(said.got.len(), "fix").replace("fixs", "fixes"),
                rows.join("\n")
            )));
        };
        let edits = one.edits.clone().map_err(|why| refused(format!("\"{}\": {why}.", short(&one.title))))?;
        let mut plan = Self::planned(ctx, edits, None).await?;
        plan.did = format!("Fixed {place}: {}", short(&one.title));
        plan.fix = Some(short(&one.title));
        plan.by = said.server.clone();
        plan.note = said.note.clone();
        plan.main = Some(file);
        Ok(plan)
    }
}

/// A server still at work on the project knows only part of it: its change would be a part too.
fn settled<T>(said: &Said<T>) -> Result<(), Output> {
    match &said.busy {
        Some(at) => Err(refused(format!(
            "{} is still at work ({at}), and would change only what it knows by now: ask again once it is done.",
            said.server
        ))),
        None => Ok(()),
    }
}

/// The lines that still have a name, or a file's old one: `after` holds the texts of the files just written.
fn left_of(ctx: &Context, what: &Left, after: &[(PathBuf, Arc<str>)]) -> String {
    let (names, bare): (Vec<String>, Option<String>) = match what {
        Left::Word(w) => (vec![w.clone()], None),
        Left::File(f) => {
            let part = |s: Option<&std::ffi::OsStr>| s.map(|s| s.to_string_lossy().into_owned());
            // A module is imported by its name without the ending, in a path or a dotted name.
            let stem =
                part(f.file_stem()).filter(|s| !matches!(s.as_str(), "index" | "mod" | "main" | "lib" | "__init__"));
            (part(f.file_name()).into_iter().collect(), stem)
        }
    };
    let holds = |line: &str| {
        names.iter().any(|n| on_line(line, n).is_some())
            || bare.as_ref().is_some_and(|s| {
                words_on(line, s).into_iter().any(|i| {
                    line[..i].ends_with(['/', '.', '"', '\'', '<', ':', ' '])
                        && (line[..i].ends_with(['/', '.'])
                            || line.contains("import")
                            || line.contains("mod ")
                            || line.contains("from "))
                })
            })
    };
    let until = Instant::now() + LOOK;
    let (mut rows, mut total, mut cut) = (Vec::new(), 0, false);
    // What is no code first: there no build finds a name that is gone.
    let mut files: Vec<PathBuf> = Vec::new();
    for e in walker(ctx.workspace.root()).filter_map(Result::ok) {
        if Instant::now() > until {
            cut = true;
            break;
        }
        if e.file_type().is_some_and(|t| t.is_file()) {
            files.push(e.into_path());
        }
    }
    files.sort_by_key(|f| (lang_of(f).is_some_and(|l| l != Lang::Markdown), f.clone()));
    for file in files {
        if Instant::now() > until {
            cut = true;
            break;
        }
        if holds_secrets(&file.to_string_lossy()) || std::fs::metadata(&file).map_or(true, |m| m.len() > BIGGEST / 4) {
            continue;
        }
        let new = after.iter().find(|(f, _)| *f == file).map(|(_, t)| t.clone());
        let read = || std::fs::read(&file).ok().and_then(|b| String::from_utf8(b).ok()).map(Into::into);
        let Some(text) = new.or_else(read) else {
            continue;
        };
        let mut found = text.lines().enumerate().filter(|(_, l)| holds(l)).peekable();
        // The whole repository is looked through, and the tools may use a folder of it: no line of the rest is shown.
        if found.peek().is_none() || ctx.workspace.resolve(&file.to_string_lossy()).is_err() {
            continue;
        }
        for (n, line) in found {
            total += 1;
            if rows.len() < LEFT {
                rows.push(format!("{}:{} {}", ctx.workspace.display(&file), n + 1, short(line)));
            }
        }
    }
    if total == 0 {
        return if cut {
            "(Not every file was looked at for lines left with the old name.)".into()
        } else {
            String::new()
        };
    }
    let what = match what {
        Left::Word(w) => format!(
            "still {} the name {w} (comments, strings, docs, settings, or another symbol of that name)",
            if total == 1 { "has" } else { "have" }
        ),
        Left::File(_) => format!("still {} the file as it was called", if total == 1 { "names" } else { "name" }),
    };
    let mut out = format!("{} {what}:\n{}", count(total, "line"), rows.join("\n"));
    if total > rows.len() {
        out.push_str(&format!("\n… {} left out.", count(total - rows.len(), "more line")));
    }
    if cut {
        out.push_str("\n(Not every file was looked at.)");
    }
    out
}

/// The change written: every file looked at again first, and those written put back where one fails.
async fn write(ctx: &Context, plan: &Plan) -> Result<(), String> {
    for f in &plan.files {
        if std::fs::read(&f.real).ok().as_ref() != Some(&f.was) {
            return Err(format!("{} changed since the change was worked out: ask again.", f.shown));
        }
    }
    for (from, to) in &plan.moves {
        if to.exists() || !from.is_file() {
            return Err(format!("{} or its new place changed meanwhile: ask again.", ctx.workspace.display(from)));
        }
    }
    let mut failed = None;
    let mut done = 0;
    for f in &plan.files {
        ctx.checkpoints.before_write(&f.real, &ctx.owner);
        let bytes = text::encode(&f.after, f.enc);
        // Looked at once more: many files take a while, and what someone wrote meanwhile is not written over.
        let mut begun = false;
        let write = || match std::fs::read(&f.real)? == f.was {
            true => {
                begun = true;
                ca_core::durable::write(&f.real, &bytes)
            }
            false => Err(std::io::Error::other("it changed while the others were written")),
        };
        let wrote = write_held(write, held_open).await;
        if begun {
            ctx.checkpoints.wrote(&f.real);
            done += 1;
        }
        if let Err(e) = wrote {
            failed = Some(format!("{}: {}", f.shown, io_words(&e)));
            break;
        }
    }
    let mut moved = 0;
    if failed.is_none() {
        for (from, to) in &plan.moves {
            ctx.checkpoints.before_write(from, &ctx.owner);
            ctx.checkpoints.before_write(to, &ctx.owner);
            let made = to.parent().map_or(Ok(()), std::fs::create_dir_all);
            let went = match made {
                Ok(()) => write_held(|| to_free(from, to), held_open).await,
                e => e,
            };
            if let Err(e) = went {
                // Nothing moved: what is at the new place is not the agent's.
                failed = Some(format!("{}: {}", ctx.workspace.display(from), io_words(&e)));
                break;
            }
            ctx.checkpoints.wrote(from);
            ctx.checkpoints.wrote(to);
            moved += 1;
        }
    }
    let Some(why) = failed else { return Ok(()) };
    let mut stuck = Vec::new();
    for (from, to) in &plan.moves[..moved] {
        match write_held(|| to_free(to, from), held_open).await {
            Ok(()) => {
                ctx.checkpoints.wrote(from);
                ctx.checkpoints.wrote(to);
            }
            Err(_) => stuck.push(ctx.workspace.display(to)),
        }
    }
    for f in &plan.files[..done] {
        match write_held(|| put_back(f), held_open).await {
            Ok(()) => ctx.checkpoints.wrote(&f.real),
            Err(_) => stuck.push(f.shown.clone()),
        }
    }
    Err(if stuck.is_empty() {
        format!("{why}. The files written before it were put back.")
    } else {
        format!("{why}. These could not be put back as they were: {}.", stuck.join(", "))
    })
}

/// A file moved to a place that is still free: a rename would put it over one that came there meanwhile.
fn to_free(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(std::io::Error::other("something is at its new place by now"));
    }
    std::fs::rename(from, to)
}

/// A file as it was before the change, where it still holds what the change wrote: anything else there is someone's.
fn put_back(f: &Planned) -> std::io::Result<()> {
    match std::fs::read(&f.real)? {
        now if now == f.was => Ok(()),
        now if now == text::encode(&f.after, f.enc) => ca_core::durable::write(&f.real, &f.was),
        _ => Err(std::io::Error::other("it changed since")),
    }
}

/// The files a call changed, as its result names them ([`carry_out`]): for the lists of files a summary of the session
/// keeps, since the arguments do not name them. None of a call that changed nothing.
pub fn files_in(args: &Value, result: &str) -> Vec<String> {
    let mut lines = result.lines();
    let head = lines.next().unwrap_or_default();
    let mut out = Vec::new();
    if head.starts_with("Moved ")
        && let Some(to) = args["to"].as_str()
    {
        out.push(to.to_string());
    }
    if head.ends_with(" file.") || head.ends_with(" files.") {
        let named =
            |l: &str| l.rsplit_once(": ").filter(|(_, n)| n.parse::<usize>().is_ok()).map(|(f, _)| f.to_string());
        out.extend(lines.map_while(named));
    }
    out
}

/// Of the files a change wrote ([`Output::wrote`]), those that only moved: a file at a new place whose text is as it was.
/// Each stands right after the place it left, and no other file does.
pub fn only_moved(wrote: &[PathBuf]) -> Vec<&PathBuf> {
    wrote.windows(2).filter(|w| !w[0].exists() && w[1].exists()).map(|w| &w[1]).collect()
}

/// The change made, and what is told of it.
async fn carry_out(ctx: &Context, plan: Plan) -> Output {
    let known: Vec<Read> = plan.files.iter().map(|f| ctx.reads.status(&f.real)).collect();
    if let Err(why) = write(ctx, &plan).await {
        return Output::error(format!("Not done. {why}"));
    }
    let mut said: Vec<(PathBuf, Wrote)> = Vec::new();
    for (f, known) in plan.files.iter().zip(known) {
        ctx.reads.wrote(&f.real, known == Read::Whole);
        // Lines the model read are followed through this change as through an edit. Of a file it never read none are.
        if known != Read::No {
            ctx.reads.edited(&f.real, &f.before, &f.after, &f.moved);
        }
        said.push((f.real.clone(), Wrote::Changed));
    }
    // Those that moved with an edit of theirs first, then those that only moved, each new place after the one it left:
    // `only_moved` reads this order.
    let edited = |from: &PathBuf| plan.files.iter().any(|f| f.real == *from);
    let (both, only): (Vec<_>, Vec<_>) = plan.moves.iter().partition(|(from, _)| edited(from));
    said.retain(|(f, _)| !plan.moves.iter().any(|(from, _)| from == f));
    said.extend(both.iter().map(|(_, to)| (to.clone(), Wrote::Made)));
    said.extend(both.iter().map(|(from, _)| (from.clone(), Wrote::Gone)));
    for (from, to) in only {
        said.extend([(from.clone(), Wrote::Gone), (to.clone(), Wrote::Made)]);
    }
    if let Some(c) = ctx.navigator.as_ref().and_then(|n| n.changer()) {
        c.wrote(&said);
    }
    let places: usize = plan.files.iter().map(|f| f.pieces).sum();
    let mut text = format!("{} ({})", plan.did, plan.by);
    if places > 0 {
        text.push_str(&format!(": {} in {}.", count(places, "change"), count(plan.files.len(), "file")));
        for f in plan.files.iter().take(NAMED) {
            text.push_str(&format!("\n{}: {}", f.shown, f.pieces));
        }
        if plan.files.len() > NAMED {
            text.push_str(&format!("\n… {} left out.", count(plan.files.len() - NAMED, "more file")));
        }
    } else {
        text.push('.');
    }
    if let Some(n) = &plan.note {
        text.push_str(&format!("\n({n})"));
    }
    let main = plan.main.as_ref().and_then(|m| plan.files.iter().find(|f| f.real == *m));
    if let Some(f) = main.filter(|f| plan.moves.iter().all(|(from, _)| *from != f.real))
        && let Some(p) = crate::feedback::feedback(ctx, &f.real, &f.shown, &f.after, Some(&f.before)).await
    {
        text.push_str(&format!("\n{p}"));
    }
    if let Some(what) = plan.left.clone() {
        let (c, after) =
            (ctx.clone(), plan.files.iter().map(|f| (f.real.clone(), f.after.clone())).collect::<Vec<_>>());
        let left = tokio::task::spawn_blocking(move || left_of(&c, &what, &after)).await.unwrap_or_default();
        if !left.is_empty() {
            text.push_str(&format!("\n{left}"));
        }
    }
    let mut o = Output::ok(text);
    o.wrote = said.into_iter().map(|(f, _)| f).collect();
    o
}

#[async_trait::async_trait]
impl Tool for CodeChange {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Changes code through the language server: rename a symbol everywhere, rename_file with its imports, or fix (a quick fix of the problem on a line; its titles, if there are several). Says which lines still have the old name.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["rename", "rename_file", "fix"]},
                    "symbol": {"type": "string"},
                    "path": {"type": "string", "description": "The file; for rename, one the symbol is in."},
                    "line": {"type": "integer"},
                    "to": {"type": "string", "description": "The new name or path."},
                    "title": {"type": "string"},
                    "confirm": {"type": "boolean", "description": "Do what the last call listed."}
                },
                "required": ["action"]
            }),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Edit
    }

    fn subject(&self, args: &Value) -> String {
        let of = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default();
        match of("action") {
            "rename" => format!("{} → {}", of("symbol"), of("to")),
            "rename_file" => format!("{} → {}", of("path"), of("to")),
            _ => {
                let line = arg_u64(args, "line").map(|l| format!(":{l}")).unwrap_or_default();
                format!("{}{line} {}", of("path"), of("title")).trim().to_string()
            }
        }
    }

    async fn touches(&self, args: &Value, ctx: &Context) -> Option<Vec<Touched>> {
        let worked = self.work(args, ctx).await;
        let files = match &worked {
            Worked::Say(_) => vec![],
            Worked::Change(p) => {
                let title = p.fix.as_ref().map(|t| format!(": {t}")).unwrap_or_default();
                let what = |f: &Planned| format!("{}{title}", count(f.pieces, "change"));
                let moved = |f: &Path| p.moves.iter().find(|(from, _)| from == f).map(|(_, to)| to.clone());
                let edited = p.files.iter().map(|f| Touched {
                    before: Some(f.before.clone()),
                    after: Some(f.after.clone()),
                    to: moved(&f.real),
                    ..Touched::new(&f.real, what(f))
                });
                let gone = p.moves.iter().map(|(from, to)| Touched {
                    // Said once: with the file's texts, where it has any.
                    to: p.files.iter().all(|f| f.real != *from).then(|| to.clone()),
                    ..Touched::new(from, format!("moves to {}", ctx.workspace.display(to)))
                });
                let made = p.moves.iter().map(|(_, to)| Touched::new(to, "new"));
                edited.chain(gone).chain(made).collect()
            }
        };
        let key = key_of(ctx, args);
        self.plans.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _)| *k != key);
        kept(&self.plans, (key, worked));
        Some(files)
    }

    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let key = key_of(ctx, &args);
        let worked = {
            let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
            plans.iter().position(|(k, _)| *k == key).map(|i| plans.remove(i).1)
        };
        match worked {
            Some(Worked::Say(o)) => o,
            Some(Worked::Change(plan)) => carry_out(ctx, *plan).await,
            // What it would change was shown to nobody and held to no rule.
            None => refused("The files this would change were not looked at first: ask again."),
        }
    }
}

#[cfg(test)]
mod tests;
