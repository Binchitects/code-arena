//! What an edit changed, for the chat's "Changes to PATH" under the call and its answer's "N files changed". A
//! `write_file` or `edit_file` call's file is read as it begins and again as it ends, and `tool_end` carries the
//! diff between the two: `diff{path, added, removed, created, lines: [[op, old, new, text]], more}`. A file the call
//! made was not there before it (`created`, every line added). An edit a command made (`run_shell`) has no diff:
//! nothing says which files a command will write before it runs.
//!
//! A change of several files (`code_change`) says them before it runs, each with its text before and after, and nothing
//! is read for it: `tool_end` then carries `diffs`, one of those each (`from`: the file moved here; `named`: only its
//! name is said), and `more_files`, how many files more it changed.
//!
//! The diffs of this run are kept by session and call id for a face that asks for the thread again, and at a
//! turn's end with each call's result message in the session (its `details`), for the thread read back later.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_agent::Call;
use ca_tools::{Output, Touched};
use serde_json::{Map, Value, json};
use similar::{ChangeTag, TextDiff};

use crate::ide_ext::Shared;

/// The lines around a change that are shown with it, as VS Code's inline diffs show them.
pub(crate) const AROUND: usize = 3;

/// The most changed lines a diff lists; past them it says how many more there are.
const MOST_CHANGED: usize = 200;

/// The most characters of a line a diff lists: a notebook's picture, or a file made small, may be one line of a
/// megabyte.
pub(crate) const MOST_LINE: usize = 2_000;

/// A file bigger than this is not compared.
const MOST_BYTES: u64 = 2 * 1024 * 1024;

/// How long a comparison may take before it settles for a coarser diff.
pub(crate) const DEADLINE: Duration = Duration::from_millis(200);

/// Of a change of several files: the files whose lines are told, the text of them that is held (before and after, in
/// bytes; past it a file is only named), the changed lines listed over all of them, and the characters of all lines
/// past which no more are.
pub(crate) const MOST_FILES: usize = 40;
const MOST_TEXT: usize = 16 * 1024 * 1024;
const MOST_CHANGED_IN_ALL: usize = 400;
const MOST_LISTED: usize = 256 * 1024;

/// The most calls whose texts before are kept for an editor to show or take back (a change of several files is one), and
/// the most bytes of them: past either the oldest are forgotten.
const MOST_EDITS: usize = 40;
const MOST_EDIT_BYTES: usize = 16 * 1024 * 1024;

/// An edit that ended, as an editor asks for it again (`diff_get`, `diff_revert`): the file, as it was before the
/// call (none: the call made it) and what the call left in it, as its length and a hash (the text itself is not kept).
/// `after` is none for a file of a change of several: it is shown, and not taken back alone, which would break the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub real: PathBuf,
    pub shown: String,
    pub before: Option<Arc<str>>,
    pub after: Option<(usize, u64)>,
}

/// A text as [`Edit::after`] keeps it.
pub fn fingerprint(text: &str) -> (usize, u64) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    (text.len(), h.finish())
}

/// The calls that write one file named by their `path`.
fn is_edit(name: &str) -> bool {
    matches!(name, "write_file" | "edit_file" | ca_tools::notebook::NAME)
}

/// A file of a change of several, as it is told to the person.
pub(crate) struct Listed<'a> {
    pub path: &'a Path,
    pub to: Option<&'a Path>,
    /// Its text before and after; none where no line of it changes, or none may be shown.
    pub texts: Option<(&'a Arc<str>, &'a Arc<str>)>,
    /// Lines of it change and are not shown: it may hold secrets, or its text is too much.
    pub hidden: bool,
}

/// The files a call would change as they are told, each once, and how many more there are.
pub(crate) fn listed(files: &[Touched]) -> (Vec<Listed<'_>>, usize) {
    let secret = |p: &Path| crate::ask_change::secret(p);
    // A file that moves is named at its new place too, with nothing more to say.
    let mut all = files.iter().filter(|f| f.texts().is_some() || f.to.is_some());
    let mut held = 0;
    let shown = all.by_ref().take(MOST_FILES).map(|f| {
        let size = f.texts().map_or(0, |(b, a)| b.len() + a.len());
        let big = f.texts().is_some_and(|(b, a)| b.len().max(a.len()) as u64 > MOST_BYTES) || held + size > MOST_TEXT;
        let hidden = f.texts().is_some() && (big || secret(&f.path) || f.to.as_deref().is_some_and(secret));
        if !hidden {
            held += size;
        }
        Listed { path: &f.path, to: f.to.as_deref(), texts: f.texts().filter(|_| !hidden), hidden }
    });
    let shown = shown.collect();
    (shown, all.count())
}

/// Until when one of `left` files may be compared, where all of them have until `until`: what one does not need is the
/// next one's.
pub(crate) fn part_of(until: Instant, left: usize) -> Instant {
    let now = Instant::now();
    now + until.saturating_duration_since(now) / u32::try_from(left.max(1)).unwrap_or(u32::MAX)
}

/// A line of a list that stands for those not shown.
pub(crate) fn not_shown() -> Value {
    json!([["…", 0, 0, ""]])
}

/// A file of a call that runs, where the call said its files before.
#[derive(Clone, Debug)]
struct Planned {
    /// Where it is once the call ended, there and as shown, and as shown where it was, if it moves.
    real: PathBuf,
    shown: String,
    from: Option<String>,
    texts: Option<(Arc<str>, Arc<str>)>,
    hidden: bool,
}

/// The diffs of a change's files that it wrote, and what is kept of each for an editor.
fn diffs_of(files: Vec<Planned>, wrote: &[PathBuf]) -> (Vec<Value>, Vec<Edit>) {
    let until = Instant::now() + DEADLINE;
    let (mut lines_left, mut characters) = (MOST_CHANGED_IN_ALL, 0);
    let (mut diffs, mut edits) = (Vec::new(), Vec::new());
    let mut files: Vec<Planned> = files.into_iter().filter(|f| wrote.contains(&f.real)).collect();
    let all = files.len();
    for (i, f) in files.drain(..).enumerate() {
        let mut diff = match &f.texts {
            Some((before, after)) => {
                let most = if characters > MOST_LISTED { 0 } else { lines_left.min(MOST_CHANGED) };
                let how = Listing { until: part_of(until, all - i), ..Listing::whole(most) };
                let diff = listed_diff(&f.shown, Some(before), after, how);
                lines_left -= changed_lines(&diff).min(lines_left);
                characters += diff["lines"]
                    .as_array()
                    .map_or(0, |l| l.iter().filter_map(|l| l[3].as_str()).map(str::len).sum::<usize>());
                diff
            }
            None => json!({"path": f.shown, "added": 0, "removed": 0, "created": false, "lines": [], "more": 0}),
        };
        if let Some(from) = &f.from {
            diff["from"] = json!(from);
        }
        if f.hidden {
            diff["named"] = json!(true);
            diff["lines"] = not_shown();
        }
        diffs.push(diff);
        if let Some((before, _)) = f.texts {
            edits.push(Edit { real: f.real, shown: f.shown, before: Some(before), after: None });
        }
    }
    (diffs, edits)
}

/// How many changed lines a diff lists.
pub(crate) fn changed_lines(diff: &Value) -> usize {
    diff["lines"].as_array().map_or(0, |l| l.iter().filter(|l| l[0] == "+" || l[0] == "-").count())
}

/// What a call's end or its kept details say of its files: `diff`, or `diffs` with `more_files`.
fn fields_of(v: &Value) -> Option<Map<String, Value>> {
    let mut fields = Map::new();
    if v["diff"].is_object() {
        fields.insert("diff".into(), v["diff"].clone());
    }
    if v["diffs"].as_array().is_some_and(|l| !l.is_empty()) {
        for k in ["diffs", "more_files"] {
            fields.insert(k.into(), v[k].clone());
        }
    }
    (!fields.is_empty()).then_some(fields)
}

/// The diffs of this run, and the files of the calls that run now as they were before them.
#[derive(Default)]
pub struct Diffs(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// By session and call id: the file, its path as shown, and its text before the call (none: not there).
    before: HashMap<(String, String), (PathBuf, String, Option<String>)>,
    /// By session and call id: the files of a change of several, and how many more it has.
    planned: HashMap<(String, String), (Vec<Planned>, usize)>,
    /// By session and call id: the diffs the call's end carried, by their fields.
    done: HashMap<(String, String), Map<String, Value>>,
    /// The calls that ended with the files they edited, oldest first, bounded by [`MOST_EDITS`] and [`MOST_EDIT_BYTES`]
    /// of their `before`.
    edits: VecDeque<((String, String), Vec<Edit>)>,
    edit_bytes: usize,
}

/// The bytes that a call's edits keep.
fn bytes_of(edits: &[Edit]) -> usize {
    edits.iter().filter_map(|e| e.before.as_ref()).map(|b| b.len()).sum()
}

impl Diffs {
    /// The most diffs remembered: past it the oldest run's are forgotten with the rest.
    const MOST: usize = 2000;

    /// A call begins: its file as it is now is kept, when it is an edit of a file of the workspace.
    pub fn begin(sh: &Shared, call: &Call<'_>) {
        if !is_edit(call.name) {
            return;
        }
        let Some(path) = call.arguments["path"].as_str() else { return };
        let Ok(real) = sh.workspace.resolve(path) else { return };
        let shown = from_top(&sh.workspace, &real).unwrap_or_else(|| path.to_string());
        let before = match std::fs::metadata(&real) {
            Ok(m) if m.len() > MOST_BYTES => return,
            Ok(_) => match std::fs::read(&real).map(String::from_utf8) {
                Ok(Ok(text)) => Some(text),
                // Not text: not compared.
                _ => return,
            },
            Err(_) => None,
        };
        let me = sh.kept.of::<Diffs>();
        if let Ok(mut g) = me.0.lock() {
            g.before.insert((sh.session.clone(), call.id.to_string()), (real, shown, before));
        }
    }

    /// The files a call would change, with their texts, told before it is asked about: kept until it ends. Not of an
    /// edit of one file, which [`begin`](Self::begin) reads as it is once it runs.
    pub fn files(sh: &Shared, call: &Call<'_>, files: &[Touched]) {
        if is_edit(call.name) {
            return;
        }
        let shown = |p: &Path| from_top(&sh.workspace, p).unwrap_or_else(|| sh.workspace.display(p));
        let (all, more) = listed(files);
        let one = |f: Listed<'_>| Planned {
            real: f.to.unwrap_or(f.path).to_path_buf(),
            shown: shown(f.to.unwrap_or(f.path)),
            from: f.to.map(|_| shown(f.path)),
            texts: f.texts.map(|(b, a)| (b.clone(), a.clone())),
            hidden: f.hidden,
        };
        let all = all.into_iter().map(one).collect();
        let me = sh.kept.of::<Diffs>();
        if let Ok(mut g) = me.0.lock() {
            g.planned.insert((sh.session.clone(), call.id.to_string()), (all, more));
        }
    }

    /// A call was not run: what it would have changed is forgotten.
    pub fn not_run(sh: &Shared, call: &Call<'_>) {
        sh.kept.of::<Diffs>().forget_planned(&(sh.session.clone(), call.id.to_string()));
    }

    fn forget_planned(&self, key: &(String, String)) {
        if let Ok(mut g) = self.0.lock() {
            g.planned.remove(key);
        }
    }

    /// A call ended: the diffs of what it wrote, as `tool_end` carries them, when it was an edit that went well. Kept for
    /// the thread.
    pub fn end(sh: &Shared, call: &Call<'_>, output: &Output) -> Map<String, Value> {
        sh.kept.of::<Diffs>().ended((sh.session.clone(), call.id.to_string()), output)
    }

    fn ended(&self, key: (String, String), output: &Output) -> Map<String, Value> {
        let planned = self.0.lock().ok().and_then(|mut g| g.planned.remove(&key));
        let found = match planned {
            Some(_) if output.is_error => None,
            Some((files, more)) => {
                let (diffs, edits) = diffs_of(files, &output.wrote);
                fields_of(&json!({"diffs": diffs, "more_files": more})).map(|f| (f, edits))
            }
            None => {
                self.end_of_one(&key, output).map(|(diff, edit)| (Map::from_iter([("diff".into(), diff)]), vec![edit]))
            }
        };
        let Some((fields, edits)) = found else { return Map::new() };
        self.keep_edits(key.clone(), edits);
        if let Ok(mut g) = self.0.lock() {
            if g.done.len() >= Self::MOST {
                g.done.clear();
            }
            g.done.insert(key, fields.clone());
        }
        fields
    }

    /// The end of an edit of one file, as it is on the disk now.
    fn end_of_one(&self, key: &(String, String), output: &Output) -> Option<(Value, Edit)> {
        let (real, shown, before) = self.0.lock().ok()?.before.remove(key)?;
        if output.is_error || !output.wrote.contains(&real) {
            return None;
        }
        let meta = std::fs::metadata(&real).ok()?;
        if meta.len() > MOST_BYTES {
            return None;
        }
        let after = String::from_utf8(std::fs::read(&real).ok()?).ok()?;
        let diff = edit_diff(&shown, before.as_deref(), &after);
        Some((diff, Edit { real, shown, before: before.map(Into::into), after: Some(fingerprint(&after)) }))
    }

    /// The edits of a call that ended are kept for an editor to ask about; the oldest calls' are forgotten past the bounds.
    pub fn keep_edits(&self, key: (String, String), edits: Vec<Edit>) {
        self.forget_edit(&key.0, &key.1);
        if edits.is_empty() {
            return;
        }
        let Ok(mut g) = self.0.lock() else { return };
        g.edit_bytes += bytes_of(&edits);
        g.edits.push_back((key, edits));
        while g.edits.len() > MOST_EDITS || g.edit_bytes > MOST_EDIT_BYTES {
            let Some((_, old)) = g.edits.pop_front() else { break };
            g.edit_bytes -= bytes_of(&old);
        }
    }

    /// An edit of this run, by its session, its call's id and its file.
    pub fn edit_of(&self, session: &str, id: &str, real: &Path) -> Option<Edit> {
        let g = self.0.lock().ok()?;
        let (_, edits) = g.edits.iter().rev().find(|(k, _)| k.0 == session && k.1 == id)?;
        edits.iter().find(|e| e.real == real).cloned()
    }

    /// The call's edits are not asked about any more (taken back).
    pub fn forget_edit(&self, session: &str, id: &str) {
        let Ok(mut g) = self.0.lock() else { return };
        if let Some(at) = g.edits.iter().position(|(k, _)| k.0 == session && k.1 == id)
            && let Some((_, old)) = g.edits.remove(at)
        {
            g.edit_bytes -= bytes_of(&old);
        }
    }

    /// The diffs a call of this run carried, by their fields.
    pub fn of(sh: &Shared, session: &str, id: &str) -> Option<Value> {
        let me = sh.kept.of::<Diffs>();
        let g = me.0.lock().ok()?;
        g.done.get(&(session.to_string(), id.to_string())).cloned().map(Value::Object)
    }

    /// The turn ended: each diff of its calls is kept with the call's result in the session.
    pub fn keep(sh: &Shared, store: &Mutex<ca_session::Store>) {
        let me = sh.kept.of::<Diffs>();
        // A call the turn's stop cut off never ended: its file's text before it goes.
        if let Ok(mut g) = me.0.lock() {
            g.before.retain(|(session, _), _| *session != sh.session);
            g.planned.retain(|(session, _), _| *session != sh.session);
        }
        let Ok(store) = store.lock() else { return };
        let Ok(page) = store.page(&sh.session, 1, None) else { return };
        for m in &page.messages {
            let Some(id) = m.message.tool_call_id.as_deref() else { continue };
            let fields = me.0.lock().ok().and_then(|g| g.done.get(&(sh.session.clone(), id.to_string())).cloned());
            if let Some(fields) = fields {
                let _ = store.merge_details(&sh.session, m.seq, &fields);
            }
        }
    }
}

/// A kept step's calls given their diffs: each from its result's details in the session, else from this run.
pub fn add_kept(
    calls: &mut [Value],
    after: &[ca_session::Stored],
    details: &HashMap<i64, Value>,
    of_run: &dyn Fn(&str) -> Option<Value>,
) {
    for c in calls {
        let id = c["id"].as_str().unwrap_or("").to_string();
        let result = after.iter().find(|m| m.message.tool_call_id.as_deref() == Some(id.as_str()));
        let kept = result.and_then(|r| details.get(&r.seq)).and_then(fields_of);
        for (k, v) in kept.or_else(|| of_run(&id).as_ref().and_then(fields_of)).unwrap_or_default() {
            c[k] = v;
        }
    }
}

/// A file's path from the folder's top (the repository's root when the folder is inside one); none outside it.
fn from_top(ws: &ca_workspace::Workspace, real: &Path) -> Option<String> {
    real.strip_prefix(ws.root()).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// What changed from `before` (none: the file was not there) to `after`, as `tool_end` carries it: the changed
/// lines with three around them, each `[op, old, new, text]` (op ' ', '-' or '+'; a line's number in the old and
/// the new text, 0 when it is not in that one), and how many changed lines more are not listed.
pub fn edit_diff(path: &str, before: Option<&str>, after: &str) -> Value {
    let until = Instant::now() + DEADLINE;
    listed_diff(path, before, after, Listing { until, ..Listing::whole(MOST_CHANGED) })
}

/// How a diff is listed.
#[derive(Clone, Copy)]
pub struct Listing {
    /// The most changed lines listed.
    pub most: usize,
    /// Past it the comparison settles for a coarser diff.
    pub until: Instant,
    /// The lines before the first of the old and of the new text, where they are part of a file. None: nobody knows, and
    /// its numbers are 0; with neither known, lines left out are a row of op '…'.
    pub numbers: (Option<usize>, Option<usize>),
    /// The most characters of a line; a longer one ends in how many more it has.
    pub longest: usize,
    /// The lines around a change that are listed with it.
    pub around: usize,
}

impl Listing {
    /// Of a file whole, with `most` changed lines.
    pub fn whole(most: usize) -> Listing {
        let until = Instant::now() + DEADLINE;
        Listing { most, until, numbers: (Some(0), Some(0)), longest: MOST_LINE, around: AROUND }
    }
}

/// [`edit_diff`], listed as `how` says.
pub fn listed_diff(path: &str, before: Option<&str>, after: &str, how: Listing) -> Value {
    let old = before.unwrap_or("");
    let diff = TextDiff::configure().deadline(how.until).diff_lines(old, after);
    let (mut added, mut removed, mut listed, mut more) = (0usize, 0usize, 0usize, 0usize);
    let mut lines: Vec<Value> = Vec::new();
    for group in diff.grouped_ops(how.around) {
        if how.numbers == (None, None) && !lines.is_empty() && listed < how.most {
            lines.push(json!(["…", 0, 0, ""]));
        }
        for op in &group {
            for change in diff.iter_changes(op) {
                let tag = change.tag();
                match tag {
                    ChangeTag::Insert => added += 1,
                    ChangeTag::Delete => removed += 1,
                    ChangeTag::Equal => {}
                }
                if listed >= how.most {
                    if tag != ChangeTag::Equal {
                        more += 1;
                    }
                    continue;
                }
                if tag != ChangeTag::Equal {
                    listed += 1;
                }
                let op = match tag {
                    ChangeTag::Equal => " ",
                    ChangeTag::Delete => "-",
                    ChangeTag::Insert => "+",
                };
                let number = |i: Option<usize>, from: Option<usize>| i.zip(from).map_or(0, |(i, from)| from + i + 1);
                let text = change.value().trim_end_matches(['\n', '\r']);
                lines.push(json!([
                    op,
                    number(change.old_index(), how.numbers.0),
                    number(change.new_index(), how.numbers.1),
                    shortened(text, how.longest)
                ]));
            }
        }
    }
    // The lines after the last listed change that are only its context: not shown once the list is cut.
    if more > 0 {
        while lines.last().is_some_and(|l| l[0] == " " || l[0] == "…") {
            lines.pop();
        }
    }
    json!({"path": path, "added": added, "removed": removed, "created": before.is_none(), "lines": lines,
           "more": more})
}

/// A line's first `most` characters, and how many more it has.
fn shortened(text: &str, most: usize) -> std::borrow::Cow<'_, str> {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{} … {} more characters", &text[..at], text[at..].chars().count()).into(),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(v: &Value) -> String {
        v["lines"].as_array().expect("lines").iter().map(|l| l[0].as_str().expect("an op")).collect()
    }

    #[test]
    fn an_edit_lists_its_changed_lines_with_three_around_them_numbered_in_both_texts() {
        let before: String = (1..=12).map(|n| format!("line {n}\n")).collect();
        let after = before.replace("line 6\n", "six\n");
        let d = edit_diff("src/a.rs", Some(&before), &after);
        assert_eq!(
            (d["added"].as_u64(), d["removed"].as_u64(), d["created"].as_bool()),
            (Some(1), Some(1), Some(false))
        );
        assert_eq!(ops(&d), "   -+   ");
        assert_eq!(d["lines"][0], json!([" ", 3, 3, "line 3"]));
        assert_eq!(d["lines"][3], json!(["-", 6, 0, "line 6"]));
        assert_eq!(d["lines"][4], json!(["+", 0, 6, "six"]));
        assert_eq!(d["more"], 0);
    }

    #[test]
    fn changes_far_apart_are_two_groups_with_a_jump_in_their_numbers() {
        let before: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let after = before.replace("\n2\n", "\ntwo\n").replace("\n28\n", "\ntwenty-eight\n");
        let d = edit_diff("a", Some(&before), &after);
        let news: Vec<u64> =
            d["lines"].as_array().expect("lines").iter().map(|l| l[2].as_u64().expect("a number")).collect();
        assert!(news.windows(2).any(|w| w[1] > w[0] + 1), "{news:?}");
        assert_eq!(d["added"], 2);
    }

    #[test]
    fn a_file_made_by_the_call_is_created_and_every_line_is_added() {
        let d = edit_diff("new.txt", None, "a\nb\n");
        assert_eq!(d["created"], true);
        assert_eq!(ops(&d), "++");
        assert_eq!(d["lines"][1], json!(["+", 0, 2, "b"]));
        assert_eq!(d["removed"], 0);
    }

    #[test]
    fn a_long_change_lists_its_first_lines_and_says_how_many_more() {
        let after: String = (0..250).map(|n| format!("{n}\n")).collect();
        let d = edit_diff("big", Some(""), &after);
        assert_eq!(d["lines"].as_array().expect("lines").len(), MOST_CHANGED);
        assert_eq!(d["more"], 50);
        assert_eq!(d["added"], 250);
        assert_eq!(d["created"], false);
    }

    #[test]
    fn a_line_of_a_megabyte_is_said_by_its_beginning() {
        let d = edit_diff("n.ipynb", Some(&format!("a\n{}\nb\n", "é".repeat(500_000))), "a\nb\n");
        assert_eq!((d["added"].as_u64(), d["removed"].as_u64()), (Some(0), Some(1)));
        let said = format!("{} … {} more characters", "é".repeat(MOST_LINE), 500_000 - MOST_LINE);
        assert_eq!(d["lines"][1][3].as_str(), Some(said.as_str()));
        assert!(d.to_string().len() < 10_000);
    }

    fn edit(before: &str) -> Edit {
        let after = Some(fingerprint("after"));
        Edit { real: PathBuf::from("/x"), shown: "x".into(), before: Some(before.into()), after }
    }

    /// Whether the edit of `/x` by this call is kept.
    fn there(d: &Diffs, session: &str, id: &str) -> bool {
        d.edit_of(session, id, Path::new("/x")).is_some()
    }

    #[test]
    fn at_most_forty_edits_are_kept_and_the_oldest_go_first() {
        let d = Diffs::default();
        for n in 0..45 {
            d.keep_edits(("s".into(), format!("c{n}")), vec![edit("b")]);
        }
        assert!(!there(&d, "s", "c4") && there(&d, "s", "c5") && there(&d, "s", "c44"));
        assert_eq!(d.0.lock().expect("lock").edits.len(), MOST_EDITS);
        assert!(!there(&d, "other", "c44"), "by session");
    }

    #[test]
    fn the_text_kept_before_edits_is_bounded_to_sixteen_mebibytes() {
        let d = Diffs::default();
        let big = "a".repeat(2 * 1024 * 1024);
        for n in 0..12 {
            d.keep_edits(("s".into(), format!("c{n}")), vec![edit(&big)]);
        }
        let g = d.0.lock().expect("lock");
        assert!(g.edit_bytes <= MOST_EDIT_BYTES, "{}", g.edit_bytes);
        assert_eq!(g.edits.len(), 8);
        assert_eq!(g.edit_bytes, g.edits.iter().map(|(_, e)| bytes_of(e)).sum::<usize>());
        drop(g);
        assert!(!there(&d, "s", "c3") && there(&d, "s", "c4"));
        d.forget_edit("s", "c4");
        assert!(!there(&d, "s", "c4"));
        assert_eq!(d.0.lock().expect("lock").edit_bytes, 7 * big.len());
    }

    #[test]
    fn an_edit_kept_again_replaces_itself_and_a_file_made_has_no_before() {
        let d = Diffs::default();
        d.keep_edits(("s".into(), "c".into()), vec![edit("one")]);
        d.keep_edits(("s".into(), "c".into()), vec![Edit { before: None, ..edit("") }]);
        let g = d.0.lock().expect("lock");
        assert_eq!((g.edits.len(), g.edit_bytes), (1, 0));
    }

    fn touched(path: &str, before: &str, after: &str) -> Touched {
        Touched { before: Some(before.into()), after: Some(after.into()), ..Touched::new(path, "1 change") }
    }

    fn planned(files: &[Touched]) -> (Vec<Planned>, usize) {
        let said = |p: &Path| p.to_string_lossy().trim_start_matches('/').to_string();
        let (all, more) = listed(files);
        let one = |f: Listed<'_>| Planned {
            real: f.to.unwrap_or(f.path).into(),
            shown: said(f.to.unwrap_or(f.path)),
            from: f.to.map(|_| said(f.path)),
            texts: f.texts.map(|(b, a)| (b.clone(), a.clone())),
            hidden: f.hidden,
        };
        (all.into_iter().map(one).collect(), more)
    }

    #[test]
    fn a_change_of_three_hundred_files_lists_forty_counts_the_rest_and_leaves_the_other_edits_kept() {
        let files: Vec<Touched> = (0..300).map(|n| touched(&format!("/f{n}"), "go()\n", "run()\n")).collect();
        let wrote: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        let (all, more) = planned(&files);
        assert_eq!((all.len(), more), (40, 260));
        let (diffs, edits) = diffs_of(all, &wrote);
        assert_eq!((diffs.len(), edits.len()), (40, 40));
        assert_eq!((diffs[39]["path"].as_str(), ops(&diffs[39]).as_str()), (Some("f39"), "-+"));
        let d = Diffs::default();
        for n in 0..MOST_EDITS - 1 {
            d.keep_edits(("s".into(), format!("c{n}")), vec![edit("b")]);
        }
        d.keep_edits(("s".into(), "many".into()), edits);
        assert!(there(&d, "s", "c0"), "the call counts as one");
        let last = d.edit_of("s", "many", Path::new("/f39")).expect("kept by its file");
        assert_eq!((last.before.as_deref(), last.after), (Some("go()\n"), None));
        assert!(d.edit_of("s", "many", Path::new("/f40")).is_none());
    }

    #[test]
    fn a_change_that_failed_half_way_or_was_refused_has_no_diff_and_is_not_kept() {
        let files = [touched("/a", "1\n", "2\n"), touched("/b", "1\n", "2\n")];
        let wrote: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        let key = || ("s".to_string(), "c".to_string());
        let ended = |fails: bool, refused: bool| {
            let d = Diffs::default();
            d.0.lock().expect("lock").planned.insert(key(), planned(&files));
            if refused {
                d.forget_planned(&key());
            }
            let said = d.ended(key(), &Output { wrote: wrote.clone(), is_error: fails, ..Output::ok("said") });
            let kept = d.edit_of("s", "c", Path::new("/a")).is_some();
            assert!(d.0.lock().expect("lock").planned.is_empty());
            (said.get("diffs").and_then(Value::as_array).map(Vec::len), kept)
        };
        assert_eq!(ended(false, false), (Some(2), true));
        assert_eq!(ended(true, false), (None, false));
        assert_eq!(ended(false, true), (None, false));
    }

    #[test]
    fn a_moved_file_is_one_entry_with_both_names_and_one_not_written_or_not_to_be_shown_has_no_lines() {
        let mut moved = touched("/car.py", "class Car\n", "class Auto\n");
        moved.to = Some("/auto.py".into());
        let bare = Touched { to: Some("/new/plain.py".into()), ..Touched::new("/plain.py", "moves") };
        let files = [
            moved,
            touched("/.env", "KEY=hidden\n", "KEY=other\n"),
            touched("/big", &"a".repeat(MOST_BYTES as usize + 1), "b"),
            touched("/left.py", "a\n", "b\n"),
            Touched::new("/car.py", "moves to auto.py"),
            bare,
            Touched::new("/auto.py", "new"),
        ];
        let wrote = ["/auto.py", "/.env", "/big", "/car.py", "/plain.py", "/new/plain.py"].map(PathBuf::from);
        let (diffs, edits) = diffs_of(planned(&files).0, &wrote);
        let names: Vec<_> = diffs.iter().map(|d| (d["path"].as_str().expect("path"), d["from"].as_str())).collect();
        let both = [("auto.py", Some("car.py")), (".env", None), ("big", None), ("new/plain.py", Some("plain.py"))];
        assert_eq!(names, both);
        assert_eq!(ops(&diffs[0]), "-+");
        assert!(diffs[0]["named"].is_null() && diffs[1]["named"] == true && diffs[2]["named"] == true);
        assert!(!json!(diffs).to_string().contains("hidden"));
        assert_eq!((ops(&diffs[1]).as_str(), ops(&diffs[3]).as_str()), ("…", ""));
        assert_eq!(edits.iter().map(|e| e.shown.as_str()).collect::<Vec<_>>(), ["auto.py"]);
    }

    #[test]
    fn the_lines_of_a_change_are_bounded_over_all_of_its_files_and_each_says_how_many_more_it_has() {
        let text = |c: &str| format!("{c}\n").repeat(100);
        let files: Vec<Touched> = (0..5).map(|n| touched(&format!("/f{n}"), &text("a"), &text("b"))).collect();
        let wrote: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
        let (diffs, _) = diffs_of(planned(&files).0, &wrote);
        assert_eq!(diffs.iter().map(changed_lines).sum::<usize>(), MOST_CHANGED_IN_ALL);
        assert_eq!((diffs[4]["more"].as_u64(), diffs[4]["added"].as_u64()), (Some(200), Some(100)));
    }

    #[test]
    fn a_kept_call_takes_its_diff_from_its_results_details_else_from_the_run() {
        let result =
            |id: &str, seq: i64| ca_session::Stored { seq, turn: 1, message: ca_llm::Message::tool(id, "done") };
        let mut calls = vec![json!({"id": "a"}), json!({"id": "b"}), json!({"id": "c"})];
        let details = HashMap::from([(5, json!({"diff": {"path": "x"}}))]);
        let run = |id: &str| (id == "b").then(|| json!({"diffs": [{"path": "y"}, {"path": "z"}], "more_files": 0}));
        add_kept(&mut calls, &[result("a", 5), result("b", 6)], &details, &run);
        assert_eq!(calls[0]["diff"]["path"], "x");
        assert_eq!((calls[1]["diffs"][1]["path"].as_str(), calls[1]["diff"].is_null()), (Some("z"), true));
        assert!(calls[0]["diffs"].is_null() && calls[2]["diff"].is_null() && calls[2]["diffs"].is_null());
    }
}
