//! edit_file by line number (`tools.editFormat` on `lines`): an edit names the lines of a text by the tag a read of it
//! ended with, and how the first of them begins, instead of writing their old text again. The tag is for a text that
//! is kept whole ([`crate::stamps`]), so the lines are followed exactly through our own edits; after a change by
//! someone else they are used only where nothing about them can have moved unseen. Whatever is not sure is refused,
//! with the lines as they are now: an edit is never put at a place that was guessed.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::edit::{self, Found};
use crate::files::{self, Before, Changed, EditFile, LONG_LINE, Moves};
use crate::stamps::{self, Splice, Tagged};
use crate::text::{self, Encoding};
use crate::{Context, Kind, Output, Tool, arg_bool};

/// The least of a line's beginning that says it is the line meant; all of a shorter line.
const FIRST_CHARS: usize = 8;
/// Lines shown beside those an edit named, on each side.
const BESIDE: usize = 2;
/// The most lines, and characters, a refusal shows.
const SHOWN_LINES: usize = 24;
const SHOWN_CHARS: usize = 4_000;
/// After this many refusals of a file's line edits in a turn, the error says to give the text instead.
const REFUSALS: usize = 2;
/// How long two texts are compared before the comparison is taken as it stands.
const COMPARED: Duration = Duration::from_millis(500);

/// What a call that was placed says beside its places: the tag the model gave, whose numbers its result speaks of, and
/// of an edit that its new text had line numbers.
const READ_TAG: &str = "read_tag";
const NUMBERED: &str = "numbered";

/// edit_file, by line number or by old text.
pub struct LineEdit;

/// The lines an edit names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct At {
    from: usize,
    to: usize,
    /// After line `from` (0: at the start), none replaced.
    insert: bool,
}

impl At {
    /// `12`, `12-14` or `12+`; read_file's numbers may be padded.
    fn parse(v: &Value) -> Option<At> {
        let s = match v {
            Value::Number(n) => n.as_u64()?.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => return None,
        };
        // Spaces around a number are nothing; within one ("1 4") nobody can tell what is meant.
        let number =
            |s: &str| s.trim().bytes().all(|b| b.is_ascii_digit()).then(|| s.trim().parse::<usize>().ok()).flatten();
        if let Some(n) = s.strip_suffix('+') {
            let n = number(n)?;
            return Some(At { from: n, to: n, insert: true });
        }
        let (a, b) = s.split_once('-').unwrap_or((&s, &s));
        let (from, to) = (number(a)?, number(b)?);
        (from >= 1 && to >= from).then_some(At { from, to, insert: false })
    }

    fn said(self) -> String {
        match self {
            At { from, insert: true, .. } => format!("{from}+"),
            At { from, to, .. } if from == to => from.to_string(),
            At { from, to, .. } => format!("{from}-{to}"),
        }
    }

    /// The lines it hangs on: those it replaces, or the one it comes after; none at the start of a file.
    fn lines(self) -> Option<(usize, usize)> {
        (self.from > 0).then_some((self.from, self.to))
    }
}

/// One edit of a call.
struct Asked {
    /// Its number, where the call has a list.
    n: Option<usize>,
    at: Option<At>,
    first: Option<String>,
    old: Option<String>,
    new: String,
    /// Its new text had line numbers, taken off when it was placed.
    numbered: bool,
}

/// An edit whose place was found in the file as it is.
struct Placed {
    found: Found,
    /// By line: where, by the file's lines now, and the text there.
    at: Option<(At, String)>,
}

/// A call's edits, each at its place.
struct Call {
    shown: String,
    real: PathBuf,
    text: String,
    enc: Encoding,
    /// The text's own tag.
    tag: String,
    placed: Vec<Placed>,
    /// The text with all of them made.
    changed: Changed,
    /// The tag the model gave.
    read_tag: String,
    /// How lines moved from the text the call counted by to the one there is, where our own edits made it.
    since: Option<Vec<Vec<Splice>>>,
    /// The lines the call counted by.
    counted: usize,
}

/// Why an edit is refused, and what of the file to show with it.
struct Refusal {
    why: String,
    show: Option<Show>,
}

struct Show {
    /// The lines meant, by the file as it is now (or as near as can be told).
    lines: (usize, usize),
    first: Option<String>,
}

impl From<String> for Refusal {
    fn from(why: String) -> Self {
        Refusal { why, show: None }
    }
}

/// Where an edit says it goes, if it does: a model that fills in every argument gives an empty one with old_string.
fn at_of(v: &Value) -> Option<&Value> {
    v.get("at").filter(|a| !a.is_null() && a.as_str().is_none_or(|s| !s.trim().is_empty()))
}

/// Whether a call names lines.
fn by_line(args: &Value) -> bool {
    let at = |v: &Value| at_of(v).is_some();
    at(args) || args.get("edits").and_then(Value::as_array).is_some_and(|l| l.iter().any(at))
}

/// Names under which a call says a place a second time, or another end of it: none of them is an argument here.
const OTHER_PLACES: &[&str] = &[
    "line",
    "lines",
    "range",
    "start",
    "start_line",
    "end",
    "end_line",
    "to",
    "last",
    "limit",
    "count",
    "insert_line",
];

/// The argument beside `at` that says more of the place than `at` does. Left aside it would change fewer lines than
/// were meant, or others.
fn other_place(v: &Value) -> Option<&'static str> {
    let given = |k: &&&str| v.get(**k).is_some_and(|x| !x.is_null() && x.as_str().is_none_or(|s| !s.trim().is_empty()));
    at_of(v).and_then(|_| OTHER_PLACES.iter().find(given)).copied()
}

/// The edits a call asks for.
fn asked(args: &Value) -> Result<(Vec<Asked>, bool), String> {
    let one = |v: &Value, n: Option<usize>| {
        let which = n.map(|n| format!("edit {n}: ")).unwrap_or_default();
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let new = text("new_string").ok_or_else(|| format!("{which}new_string is missing (empty deletes)"))?;
        let at = match at_of(v) {
            None => None,
            Some(a) => Some(At::parse(a).ok_or_else(|| {
                format!("{which}at is a line (\"12\"), lines (\"12-14\") or a place after one (\"12+\"), not {a}")
            })?),
        };
        if let Some(k) = other_place(v) {
            return Err(format!("{which}{k} is beside at: give at alone, \"12-14\" for several lines"));
        }
        let mut old = text("old_string");
        // Lines to replace are never no text: an empty old_string beside them was only filled in.
        if at.is_some_and(|a| !a.insert) && old.as_ref().is_some_and(|o| o.is_empty()) {
            old = None;
        }
        if at.is_none() && old.as_ref().is_none_or(|o| o.is_empty()) {
            return Err(format!("{which}give at (with first), or old_string"));
        }
        // A line to put text after needs no beginning: an empty one was only filled in.
        let first = text("first").filter(|f| !at.is_some_and(|a| a.insert) || !f.trim().is_empty());
        Ok(Asked { n, at, first, old, new, numbered: arg_bool(v, NUMBERED) })
    };
    match args.get("edits").filter(|e| !e.is_null()) {
        None => Ok((vec![one(args, None)?], false)),
        Some(_) if ["at", "old_string", "new_string"].iter().any(|k| args.get(*k).is_some_and(|v| !v.is_null())) => {
            Err("give edits, or one edit's own arguments: not both".into())
        }
        Some(e) => {
            let list = e.as_array().filter(|l| !l.is_empty()).ok_or("edits must be a list of edits")?;
            let all = list.iter().enumerate().map(|(i, v)| one(v, Some(i + 1))).collect::<Result<_, String>>()?;
            Ok((all, true))
        }
    }
}

/// The runs of lines `now` has as `was` has them: where each begins in either (from 0), and its lines. Compared by the
/// lines edits count by: a carriage return alone ends none.
fn unchanged(was: &str, now: &str) -> Vec<(usize, usize, usize)> {
    let (old, new): (Vec<&str>, Vec<&str>) = (was.split_inclusive('\n').collect(), now.split_inclusive('\n').collect());
    let diff = similar::TextDiff::configure().timeout(COMPARED).diff_slices(&old, &new);
    let same = diff.ops().iter().filter_map(|op| match *op {
        similar::DiffOp::Equal { old_index, new_index, len } => Some((old_index, new_index, len)),
        _ => None,
    });
    same.collect()
}

/// Where lines `a..=b` of `was` are in `now`, which someone else made of it (`runs`: see [`unchanged`]): only where they
/// and the line on each side lie in one unchanged run, and that text is there once, as it was before: of two that read the same, one gone, which is left is a guess.
fn unmoved(was: &str, now: &str, runs: &[(usize, usize, usize)], (a, b): (usize, usize)) -> Option<(usize, usize)> {
    let (old, new) = (edit::rows(was), edit::rows(now));
    let (first, last) = (a.saturating_sub(1).max(1), (b + 1).min(old.len()));
    let run = &was[old[first - 1].start..old[last - 1].next];
    let to = runs.iter().find_map(|&(o, n, len)| (o < first && last <= o + len).then(|| n + first - o))?;
    // Counted by whole lines, one place over another included.
    let want: Vec<&str> = old[first - 1..last].iter().map(|r| r.body).collect();
    let once = |rows: &[edit::Row<'_>]| {
        rows.windows(want.len()).filter(|w| w.iter().zip(&want).all(|(r, l)| r.body == *l)).count() == 1
    };
    let there = &now[new[to - 1].start..new[to - 1 + last - first].next];
    (once(&old) && once(&new) && there == run).then(|| (to + a - first, to + b - first))
}

/// A beginning as it is compared: its first line, without a pasted line number, trimmed.
fn beginning(first: &str) -> &str {
    let line = first.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    edit::without_number(line).unwrap_or(line).trim()
}

/// The number of its line that `first` was pasted with, where `line` itself does not begin so.
fn pasted_number(line: &str, first: &str) -> Option<usize> {
    let f = first.lines().find(|l| !l.trim().is_empty())?;
    let text = edit::without_number(f)?;
    let number = f[..f.len() - text.len()].trim().parse().ok()?;
    (!line.trim().starts_with(f.trim())).then_some(number)
}

fn begins(line: &str, first: &str) -> bool {
    let line = line.trim();
    // As it is given too: a file's own lines may begin with a number and a tab.
    let same = |f: &str| line == f || (f.chars().count() >= FIRST_CHARS && line.starts_with(f));
    same(beginning(first)) || first.lines().find(|l| !l.trim().is_empty()).is_some_and(|l| same(l.trim()))
}

/// What an edit's place is found with.
struct Texts<'a> {
    reads: &'a stamps::ReadStamps,
    real: &'a Path,
    /// The tag of the file's text now.
    tag: &'a str,
    shown: &'a str,
    now: &'a str,
    rows: Vec<edit::Row<'a>>,
    given: &'a str,
    tagged: &'a Tagged,
    since: &'a Option<Vec<Vec<Splice>>>,
    /// The lines of the tagged text that hold a secret.
    secrets: Vec<(usize, usize)>,
    /// What someone else left as it was, compared once for all edits of a call.
    runs: std::cell::OnceCell<Vec<(usize, usize, usize)>>,
}

impl Texts<'_> {
    /// The lines of now that lines of the tagged text are, where that is sure.
    fn now_at(&self, lines: (usize, usize)) -> Option<(usize, usize)> {
        match self.since {
            Some(edits) => edits.iter().try_fold(lines, |l, e| stamps::follow(l, e)),
            None => {
                let runs = self.runs.get_or_init(|| unchanged(&self.tagged.text, self.now));
                unmoved(&self.tagged.text, self.now, runs, lines)
            }
        }
    }

    fn place(&self, a: &Asked, at: At) -> Result<Placed, Refusal> {
        let was = edit::rows(&self.tagged.text);
        let (shown, tag) = (self.shown, self.given);
        let which = a.n.map(|n| format!("edit {n}: ")).unwrap_or_default();
        let named = at.said();
        if at.to > was.len() {
            return Err(format!("{which}at {named}: {shown} had {} lines at tag {tag}", was.len()).into());
        }
        let mut place = At { from: 0, to: 0, insert: true };
        if let Some((from, to)) = at.lines() {
            let body = |n: usize| was[n - 1].body;
            if let Some(n) = (from..=to).find(|n| body(*n).chars().count() > LONG_LINE) {
                return Err(format!(
                    "{which}line {n} has over {LONG_LINE} characters, and you were shown only its start: use old_string"
                )
                .into());
            }
            if !self.tagged.shown((from, to)) {
                return Err(format!(
                    "{which}not all of lines {from}-{to} of {shown} are before you now: read_file them first (offset {from}, limit {})",
                    to - from + 1
                )
                .into());
            }
            if let Some((s, _)) = self.secrets.iter().find(|(s, e)| *s <= to && *e >= from) {
                return Err(format!(
                    "{which}line {} holds what looks like a secret: use old_string, and leave that line out of it",
                    (*s).max(from)
                )
                .into());
            }
            // Shown as they are now: as near as can be told where they changed.
            let now = self.now_at((from, to));
            let near = now.unwrap_or((from.min(self.rows.len()).max(1), to.min(self.rows.len()).max(1)));
            let refused = |why: String| Refusal { why, show: Some(Show { lines: near, first: a.first.clone() }) };
            match &a.first {
                None if at.insert => {}
                None => {
                    return Err(refused(format!(
                        "{which}first is missing: how line {from} begins ({FIRST_CHARS} characters or more, or all of it)"
                    )));
                }
                Some(f) if !begins(body(from), f) => {
                    let short =
                        beginning(f).chars().count() < FIRST_CHARS && body(from).trim().starts_with(beginning(f));
                    return Err(refused(if short {
                        format!(
                            "{which}first is too short: give {FIRST_CHARS} characters or more of line {from}, or all of it"
                        )
                    } else {
                        format!("{which}line {from} of {shown} does not begin with first")
                    }));
                }
                // One placed before counts by the text there is, and has the lines' text beside it.
                Some(f) if a.old.is_none() && pasted_number(body(from), f).is_some_and(|n| n != from) => {
                    return Err(refused(format!("{which}first has the number of another line than at, {named}")));
                }
                Some(_) => {}
            }
            let Some((f, t)) = now else {
                return Err(refused(format!(
                    "{which}lines {named} of {shown} changed since tag {tag}, or cannot be told from others like them"
                )));
            };
            // What was found is what was named, whatever way it was followed.
            if (f..=t).zip(from..=to).any(|(n, w)| self.rows.get(n - 1).is_none_or(|r| r.body != body(w))) {
                return Err(refused(format!("{which}lines {named} of {shown} are not what they were at tag {tag}")));
            }
            // Someone put lines after what was the last one: whether the new ones go before or after them is a guess.
            if at.insert && self.since.is_none() && to == was.len() && t != self.rows.len() {
                return Err(refused(format!("{which}lines were put after line {to} of {shown} since tag {tag}")));
            }
            if self.since.is_none() {
                // In the text someone else made they are the very lines it was shown: so they count there too.
                self.reads.also_showed(self.real, self.tag, vec![(f, t)]);
            }
            place = At { from: f, to: t, insert: at.insert };
        } else if self.since.is_none() && (was.is_empty() || self.now_at((1, 1)) != Some((1, 1))) {
            let show = Some(Show { lines: (1, 1), first: None });
            return Err(Refusal { why: format!("{which}the start of {shown} changed since tag {tag}"), show });
        }
        self.found(a, place, &which)
    }

    /// The bytes of the lines at `at`, and the new text as it goes there.
    fn found(&self, a: &Asked, at: At, which: &str) -> Result<Placed, Refusal> {
        let crlf = text::uses_crlf(self.now);
        let brk = if crlf { "\r\n" } else { "\n" };
        let mut notes = Vec::new();
        let mut new = a.new.clone();
        // Numbers pasted from a read, but not those of a file whose own lines begin so, there or beside it. Taken off
        // once: a call placed before has them off, and what begins so still is its text.
        let own = (at.from.saturating_sub(1).max(1)..=at.to + 1)
            .any(|n| self.rows.get(n - 1).is_some_and(|r| edit::without_number(r.body).is_some()));
        if a.numbered {
            notes.push("line-number prefixes in new_string");
        } else if !own && let Some(plain) = edit::strip_numbers(&new) {
            notes.push("line-number prefixes in new_string");
            new = plain;
        }
        if crlf {
            new = text::to_crlf(&new);
        }
        // The last of the lines it names has no line break: the end of a file with none.
        let open = at.lines().is_some_and(|(_, t)| self.rows[t - 1].next == self.rows[t - 1].end);
        // One line break at its end is its last line's own; a call placed before has it as it goes in.
        let ends = |s: &str| s.strip_suffix('\n').map(|s| s.strip_suffix('\r').unwrap_or(s).to_string());
        if !new.is_empty() && !(open && a.old.is_some()) {
            new = ends(&new).unwrap_or(new);
            if !open {
                new.push_str(brk);
            }
        }
        let (start, end) = match at.lines() {
            None => (0, 0),
            Some((_, t)) if at.insert => (self.rows[t - 1].next, self.rows[t - 1].next),
            Some((f, t)) => (self.rows[f - 1].start, self.rows[t - 1].next),
        };
        let old = self.now[start..end].to_string();
        // An empty line after an open last line is no text once it was placed: its line break is that line's.
        if at.insert && a.new.is_empty() && !(open && a.old.is_some()) {
            return Err(format!("{which}nothing to insert: new_string is empty").into());
        }
        // Placed before (the call holds the text of its lines), or both given: they must be the same lines.
        let same = |o: &str| {
            o.replace("\r\n", "\n").trim_end_matches('\n') == old.replace("\r\n", "\n").trim_end_matches('\n')
        };
        if a.old.as_deref().is_some_and(|o| !same(o)) {
            return Err(format!("{which}at and old_string name different text: give one of them").into());
        }
        let goes = if at.insert && open { format!("{brk}{new}") } else { new };
        Ok(Placed { found: Found::at(start, end, goes, notes), at: Some((at, old)) })
    }
}

/// The call's edits placed in the file as it is. `once`: a call placed before runs only on the very text it was
/// placed in.
fn place(args: &Value, ctx: &Context, once: bool) -> Result<Call, String> {
    let shown = args.get("path").and_then(Value::as_str).ok_or("path is missing: give it as a string")?.to_string();
    let real = ctx.workspace.resolve(&shown).map_err(|e| e.to_string())?;
    if files::in_git_folder(&real) {
        return Err(files::git_folder_refused(&shown).text);
    }
    if let Some(o) = files::too_big_to_load(&real, &shown) {
        return Err(o.text);
    }
    if text::holds_secrets(&shown) || text::holds_secrets(&real.to_string_lossy()) {
        return Err(format!("{shown} may hold secrets, so its lines are not edited by number: use old_string."));
    }
    let (text, enc) = files::read_text(&real, &shown).map_err(|o| o.text)?;
    let Some(tag) = ctx.reads.tag(&real, &text) else {
        return Err(format!("{shown} is over 4 MB: its lines have no tag. Use old_string."));
    };
    let made = placed_in(args, ctx, once, (&shown, &real, &tag), &text).and_then(|(placed, listed, by)| {
        let found = placed.iter().enumerate().map(|(i, p)| (i + 1, p.found.clone())).collect();
        let changed = files::apply(&text, found, listed)?;
        Ok((placed, changed, by))
    });
    match made {
        Ok((placed, changed, By { read_tag, since, counted })) => {
            Ok(Call { shown, real, text, enc, tag, placed, changed, read_tag, since, counted })
        }
        Err(r) => Err(refused(ctx, &shown, &real, &text, &tag, r)),
    }
}

/// What the model counted by: see [`Call`].
struct By {
    read_tag: String,
    since: Option<Vec<Vec<Splice>>>,
    counted: usize,
}

fn placed_in(
    args: &Value,
    ctx: &Context,
    once: bool,
    (shown, real, tag): (&str, &Path, &str),
    text: &str,
) -> Result<(Vec<Placed>, bool, By), Refusal> {
    let (asked, listed) = asked(args)?;
    if arg_bool(args, "replace_all") {
        return Err("replace_all goes with old_string, not with at".to_string().into());
    }
    let given = args.get("tag").and_then(Value::as_str).map(|t| t.trim().trim_start_matches("tag ").trim());
    let Some(given) = given.filter(|t| !t.is_empty()) else {
        return Err(format!("at needs tag: the one read_file of {shown} ended with (grep gives none)").into());
    };
    let Some(tagged) = ctx.reads.tagged(real, given) else {
        return Err(format!("{given} is no tag of {shown} that is kept: read_file the lines again for one").into());
    };
    if once && *tagged.text != *text && asked.iter().any(|a| a.at.is_some() && a.old.is_some()) {
        let lines = asked.iter().find_map(|a| a.at?.lines()).unwrap_or((1, 1));
        let last = text.lines().count().max(1);
        return Err(Refusal {
            why: format!("{shown} changed after this edit was asked for, before it ran"),
            show: Some(Show { lines: (lines.0.min(last), lines.1.min(last)), first: None }),
        });
    }
    let since = ctx.reads.since(real, given, text);
    let secrets = if ctx.secrets.on() { crate::secrets::lines_with(&tagged.text) } else { vec![] };
    let texts = Texts {
        reads: &ctx.reads,
        real,
        tag,
        shown,
        now: text,
        rows: edit::rows(text),
        given,
        tagged: &tagged,
        since: &since,
        secrets,
        runs: std::cell::OnceCell::new(),
    };
    let crlf = text::uses_crlf(text);
    let as_file = |s: &str| if crlf { text::to_crlf(s) } else { s.to_string() };
    let mut placed = Vec::new();
    for a in &asked {
        placed.push(match a.at {
            Some(at) => texts.place(a, at)?,
            None => {
                let old = a.old.as_deref().unwrap_or_default();
                let found = edit::locate(text, &as_file(old), &as_file(&a.new))
                    .map_err(|m| files::miss_words(shown, m, a.n, false))?;
                if let Some(why) = files::unseen(ctx, real, text, &found) {
                    return Err(why.into());
                }
                Placed { found, at: None }
            }
        });
    }
    // Lines after an open last line begin with its line break: not where that line goes.
    let ends = |p: &Placed| p.found.end == text.len() && p.found.start < p.found.end && p.found.new.is_empty();
    let after = |p: &Placed| p.found.start == text.len() && !text.ends_with('\n') && !text.is_empty();
    if placed.iter().any(ends) && placed.iter().any(after) {
        return Err("two edits meet at the end of the file: join them into one".to_string().into());
    }
    let (mut read_tag, mut counted) = (given.to_string(), tagged.text.lines().count());
    // One placed before is by the tag of the text it was placed in: the model's own is said beside it.
    let mut since = since;
    if let Some(own) = args.get(READ_TAG).and_then(Value::as_str) {
        since = ctx.reads.since(real, own, text);
        counted = ctx.reads.tagged(real, own).map_or(counted, |t| t.text.lines().count());
        read_tag = own.to_string();
    }
    Ok((placed, listed, By { read_tag, since, counted }))
}

/// What a refused edit says: why, the lines as they are with their tag, and after the second in a turn, to give the
/// text instead.
fn refused(ctx: &Context, shown: &str, real: &Path, text: &str, tag: &str, r: Refusal) -> String {
    let mut out = r.why;
    if !out.contains('\n') && !out.ends_with("Nothing was changed.") {
        out = format!("{}. Nothing was changed.", out.trim_end_matches('.'));
    }
    if let Some(s) = r.show {
        let rows = edit::rows(text);
        let hidden = if ctx.secrets.on() { crate::secrets::lines_with(text) } else { vec![] };
        let first = s.lines.0.saturating_sub(BESIDE).max(1);
        let last = (s.lines.1 + BESIDE).min(rows.len()).min(first + SHOWN_LINES - 1);
        let (mut lines, mut whole) = (String::new(), Vec::new());
        for n in first..=last {
            if lines.len() > SHOWN_CHARS {
                break;
            }
            let body = rows[n - 1].body;
            if hidden.iter().any(|(a, b)| (*a..=*b).contains(&n)) {
                lines.push_str(&format!("{n:>6}\t(hidden: it holds a secret)\n"));
                continue;
            }
            lines.push_str(&files::numbered_line(body, n));
            if body.chars().count() <= LONG_LINE {
                whole.push((n, n));
            }
        }
        if !lines.is_empty() {
            ctx.reads.also_showed(real, tag, whole);
            out.push_str(&format!(" {shown} there now, tag {tag}:\n{}", lines.trim_end_matches('\n')));
        }
        // Said, never done: the one line of those shown that begins so.
        if let Some(f) = s.first.as_deref().filter(|f| beginning(f).chars().count() >= FIRST_CHARS)
            && let Some(t) = ctx.reads.tagged(real, tag)
        {
            let mut like = (1..=rows.len()).filter(|n| begins(rows[n - 1].body, f) && t.shown((*n, *n)));
            if let (Some(n), None) = (like.next(), like.next())
                && n != s.lines.0
            {
                out.push_str(&format!("\nLine {n} begins with first."));
            }
        }
    }
    // Whoever asks, a program and a hook too: the nearest lines a missed old_string is told of may hold one.
    if ctx.secrets.on() {
        out = ctx.secrets.hide(out);
    }
    if ctx.reads.refused(real, &ctx.owner) >= REFUSALS {
        out.push_str("\nLine edits of this file were refused before in this turn: give old_string and new_string.");
    }
    out
}

impl Call {
    /// The call's arguments with each edit's text beside its lines, by the file as it is now.
    fn arguments(&self, args: &Value) -> Value {
        let mut args = args.clone();
        args["tag"] = json!(self.tag);
        if self.read_tag != self.tag {
            args[READ_TAG] = json!(self.read_tag);
        }
        let write = |v: &mut Value, p: &Placed| {
            let Some((at, old)) = &p.at else {
                // What a `…` stands for, written out as the text form does.
                if let Some((old, new)) = files::whole_of(&self.text, &p.found) {
                    v["old_string"] = json!(old);
                    v["new_string"] = json!(new);
                }
                return;
            };
            v["at"] = json!(at.said());
            v["old_string"] = json!(old);
            if !p.found.notes.is_empty() {
                v[NUMBERED] = json!(true);
            }
            // Without the line break an open last line is given: its own.
            let new = &p.found.new;
            let own =
                at.insert && p.found.start == self.text.len() && !self.text.ends_with('\n') && !self.text.is_empty();
            let bare = if own { new.trim_start_matches('\r').strip_prefix('\n').unwrap_or(new) } else { new };
            v["new_string"] = json!(bare);
        };
        match args.get_mut("edits").and_then(Value::as_array_mut) {
            Some(list) => list.iter_mut().zip(&self.placed).for_each(|(v, p)| write(v, p)),
            None => self.placed.iter().for_each(|p| write(&mut args, p)),
        }
        args
    }

    /// How the lines the call counted by moved in all, our edits since and this one.
    fn moves(&self) -> Moves {
        let now = self.changed.splices.as_slice();
        let Some(since) = &self.since else { return Moves::Unknown };
        let mut lines: Vec<Option<usize>> = (1..=self.counted).map(Some).collect();
        since.iter().map(Vec::as_slice).chain([now]).for_each(|e| stamps::follow_all(&mut lines, e));
        let (mut steps, mut by) = (Vec::new(), 0);
        for (before, to) in lines.iter().enumerate().filter_map(|(i, to)| Some((i, (*to)?))) {
            let moved = to as isize - (before + 1) as isize;
            if moved != by {
                by = moved;
                steps.push((before, by));
            }
        }
        Moves::Steps(steps)
    }
}

#[async_trait::async_trait]
impl Tool for LineEdit {
    fn def(&self) -> ToolDef {
        let mut def = EditFile.def();
        def.description = "Changes a file, by line or by text. By line: tag is what read_file ended with (grep gives none); at is \"12\", \"12-14\" or \"12+\" (insert after 12), as numbered at that tag; first is how line 12 begins, 8+ characters; empty new_string deletes. By text: old_string must match once (or set replace_all); a line … stands for omitted lines; an empty one makes a new file. edits are all applied or none.".into();
        let (text, p) = (json!({"type": "string"}), &mut def.parameters["properties"]);
        p["tag"] = text.clone();
        p["edits"]["items"] = json!({
            "type": "object",
            "properties": {"at": text, "first": text, "old_string": text, "new_string": text},
            "required": ["new_string"]
        });
        if let Some(all) = p["replace_all"].as_object_mut() {
            all.remove("description");
        }
        def
    }
    fn kind(&self) -> Kind {
        Kind::Edit
    }
    fn subject(&self, args: &Value) -> String {
        EditFile.subject(args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        if !by_line(&args) {
            return EditFile.run(args, ctx).await;
        }
        let call = match place(&args, ctx, true) {
            Ok(c) => c,
            Err(why) => return Output::error(why),
        };
        if let Some(why) = crate::secrets::edit_refused("edit_file", &call.arguments(&args), ctx) {
            return Output::error(why);
        }
        let moves = call.moves();
        let before = Before { shown: &call.shown, real: &call.real, text: &call.text, enc: call.enc };
        files::write_edit(ctx, before, call.changed, moves, true).await
    }
    fn placed(&self, args: Value, ctx: &Context) -> Result<Value, String> {
        if !by_line(&args) {
            return EditFile.placed(args, ctx);
        }
        place(&args, ctx, false).map(|c| c.arguments(&args))
    }
}

#[cfg(test)]
mod tests;
