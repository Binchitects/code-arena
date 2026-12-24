//! What an edit changed, for the chat's "Changes to PATH" under the call and its answer's "N files changed". A
//! `write_file` or `edit_file` call's file is read as it begins and again as it ends, and `tool_end` carries the
//! diff between the two: `diff{path, added, removed, created, lines: [[op, old, new, text]], more}`. A file the call
//! made was not there before it (`created`, every line added). An edit a command made (`run_shell`) has no diff:
//! nothing says which files a command will write before it runs.
//!
//! The diffs of this run are kept by session and call id for a face that asks for the thread again, and at a
//! turn's end with each call's result message in the session (its `details`), for the thread read back later.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ca_agent::Call;
use ca_tools::Output;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};

use crate::ide_ext::Shared;

/// The lines around a change that are shown with it, as VS Code's inline diffs show them.
const AROUND: usize = 3;

/// The most changed lines a diff lists; past them it says how many more there are.
const MOST_CHANGED: usize = 200;

/// The most characters of a line a diff lists: a notebook's picture, or a file made small, may be one line of a
/// megabyte.
pub(crate) const MOST_LINE: usize = 2_000;

/// A file bigger than this is not compared.
const MOST_BYTES: u64 = 2 * 1024 * 1024;

/// How long a comparison may take before it settles for a coarser diff.
pub(crate) const DEADLINE: Duration = Duration::from_millis(200);

/// The most edits whose text before is kept for an editor to show or take back, and the most bytes of it: past
/// either the oldest are forgotten.
const MOST_EDITS: usize = 40;
const MOST_EDIT_BYTES: usize = 16 * 1024 * 1024;

/// An edit that ended, as an editor asks for it again (`diff_get`, `diff_revert`): the file, as it was before the
/// call (none: the call made it) and what the call left in it, as its length and a hash (the text itself is not kept).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub real: PathBuf,
    pub shown: String,
    pub before: Option<std::sync::Arc<str>>,
    pub after: (usize, u64),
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

/// The diffs of this run, and the files of the calls that run now as they were before them.
#[derive(Default)]
pub struct Diffs(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// By session and call id: the file, its path as shown, and its text before the call (none: not there).
    before: HashMap<(String, String), (PathBuf, String, Option<String>)>,
    /// By session and call id: the diff the call's end carried.
    done: HashMap<(String, String), Value>,
    /// The edits that ended, oldest first, bounded by [`MOST_EDITS`] and [`MOST_EDIT_BYTES`] of their `before`.
    edits: VecDeque<((String, String), Edit)>,
    edit_bytes: usize,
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
        let shown = real
            .strip_prefix(sh.workspace.root())
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string());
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

    /// A call ended: the diff of what it wrote, when it was an edit that wrote its file. Kept for the thread.
    pub fn end(sh: &Shared, call: &Call<'_>, output: &Output) -> Option<Value> {
        let me = sh.kept.of::<Diffs>();
        let key = (sh.session.clone(), call.id.to_string());
        let (real, shown, before) = me.0.lock().ok()?.before.remove(&key)?;
        if output.is_error || !output.wrote.contains(&real) {
            return None;
        }
        let meta = std::fs::metadata(&real).ok()?;
        if meta.len() > MOST_BYTES {
            return None;
        }
        let after = String::from_utf8(std::fs::read(&real).ok()?).ok()?;
        let diff = edit_diff(&shown, before.as_deref(), &after);
        me.keep_edit(key.clone(), Edit { real, shown, before: before.map(Into::into), after: fingerprint(&after) });
        if let Ok(mut g) = me.0.lock() {
            if g.done.len() >= Self::MOST {
                g.done.clear();
            }
            g.done.insert(key, diff.clone());
        }
        Some(diff)
    }

    /// An edit that ended is kept for an editor to ask about; the oldest are forgotten past the bounds.
    pub fn keep_edit(&self, key: (String, String), edit: Edit) {
        let Ok(mut g) = self.0.lock() else { return };
        if let Some(at) = g.edits.iter().position(|(k, _)| *k == key)
            && let Some((_, old)) = g.edits.remove(at)
        {
            g.edit_bytes -= old.before.as_ref().map_or(0, |b| b.len());
        }
        g.edit_bytes += edit.before.as_ref().map_or(0, |b| b.len());
        g.edits.push_back((key, edit));
        while g.edits.len() > MOST_EDITS || g.edit_bytes > MOST_EDIT_BYTES {
            let Some((_, old)) = g.edits.pop_front() else { break };
            g.edit_bytes -= old.before.as_ref().map_or(0, |b| b.len());
        }
    }

    /// An edit of this run, by its session and call id.
    pub fn edit_of(&self, session: &str, id: &str) -> Option<Edit> {
        let g = self.0.lock().ok()?;
        g.edits.iter().rev().find(|(k, _)| k.0 == session && k.1 == id).map(|(_, e)| e.clone())
    }

    /// The edit is not asked about any more (taken back).
    pub fn forget_edit(&self, session: &str, id: &str) {
        let Ok(mut g) = self.0.lock() else { return };
        if let Some(at) = g.edits.iter().position(|(k, _)| k.0 == session && k.1 == id)
            && let Some((_, old)) = g.edits.remove(at)
        {
            g.edit_bytes -= old.before.as_ref().map_or(0, |b| b.len());
        }
    }

    /// The diff a call of this run carried.
    pub fn of(sh: &Shared, session: &str, id: &str) -> Option<Value> {
        let me = sh.kept.of::<Diffs>();
        let g = me.0.lock().ok()?;
        g.done.get(&(session.to_string(), id.to_string())).cloned()
    }

    /// The turn ended: each diff of its calls is kept with the call's result in the session.
    pub fn keep(sh: &Shared, store: &Mutex<ca_session::Store>) {
        let me = sh.kept.of::<Diffs>();
        // A call the turn's stop cut off never ended: its file's text before it goes.
        if let Ok(mut g) = me.0.lock() {
            g.before.retain(|(session, _), _| *session != sh.session);
        }
        let Ok(store) = store.lock() else { return };
        let Ok(page) = store.page(&sh.session, 1, None) else { return };
        for m in &page.messages {
            let Some(id) = m.message.tool_call_id.as_deref() else { continue };
            let diff = me.0.lock().ok().and_then(|g| g.done.get(&(sh.session.clone(), id.to_string())).cloned());
            if let Some(diff) = diff {
                let mut fields = serde_json::Map::new();
                fields.insert("diff".into(), diff);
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
        let kept = result.and_then(|r| details.get(&r.seq)).map(|d| d["diff"].clone()).filter(Value::is_object);
        if let Some(diff) = kept.or_else(|| of_run(&id)) {
            c["diff"] = diff;
        }
    }
}

/// What changed from `before` (none: the file was not there) to `after`, as `tool_end` carries it: the changed
/// lines with three around them, each `[op, old, new, text]` (op ' ', '-' or '+'; a line's number in the old and
/// the new text, 0 when it is not in that one), and how many changed lines more are not listed.
pub fn edit_diff(path: &str, before: Option<&str>, after: &str) -> Value {
    let until = Instant::now() + DEADLINE;
    let how = Listing { most: MOST_CHANGED, until, numbers: (Some(0), Some(0)), longest: MOST_LINE };
    listed_diff(path, before, after, how)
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
}

/// [`edit_diff`], listed as `how` says.
pub fn listed_diff(path: &str, before: Option<&str>, after: &str, how: Listing) -> Value {
    let old = before.unwrap_or("");
    let diff = TextDiff::configure().deadline(how.until).diff_lines(old, after);
    let (mut added, mut removed, mut listed, mut more) = (0usize, 0usize, 0usize, 0usize);
    let mut lines: Vec<Value> = Vec::new();
    for group in diff.grouped_ops(AROUND) {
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
        Edit { real: PathBuf::from("/x"), shown: "x".into(), before: Some(before.into()), after: fingerprint("after") }
    }

    #[test]
    fn at_most_forty_edits_are_kept_and_the_oldest_go_first() {
        let d = Diffs::default();
        for n in 0..45 {
            d.keep_edit(("s".into(), format!("c{n}")), edit("b"));
        }
        assert!(d.edit_of("s", "c4").is_none() && d.edit_of("s", "c5").is_some() && d.edit_of("s", "c44").is_some());
        assert_eq!(d.0.lock().expect("lock").edits.len(), MOST_EDITS);
        assert!(d.edit_of("other", "c44").is_none(), "by session");
    }

    #[test]
    fn the_text_kept_before_edits_is_bounded_to_sixteen_mebibytes() {
        let d = Diffs::default();
        let big = "a".repeat(2 * 1024 * 1024);
        for n in 0..12 {
            d.keep_edit(("s".into(), format!("c{n}")), edit(&big));
        }
        let g = d.0.lock().expect("lock");
        assert!(g.edit_bytes <= MOST_EDIT_BYTES, "{}", g.edit_bytes);
        assert_eq!(g.edits.len(), 8);
        assert_eq!(g.edit_bytes, g.edits.iter().map(|(_, e)| e.before.as_ref().map_or(0, |b| b.len())).sum::<usize>());
        drop(g);
        assert!(d.edit_of("s", "c3").is_none() && d.edit_of("s", "c4").is_some());
        d.forget_edit("s", "c4");
        assert!(d.edit_of("s", "c4").is_none());
        assert_eq!(d.0.lock().expect("lock").edit_bytes, 7 * big.len());
    }

    #[test]
    fn an_edit_kept_again_replaces_itself_and_a_file_made_has_no_before() {
        let d = Diffs::default();
        d.keep_edit(("s".into(), "c".into()), edit("one"));
        d.keep_edit(("s".into(), "c".into()), Edit { before: None, ..edit("") });
        let g = d.0.lock().expect("lock");
        assert_eq!((g.edits.len(), g.edit_bytes), (1, 0));
    }

    #[test]
    fn a_kept_call_takes_its_diff_from_its_results_details_else_from_the_run() {
        let result =
            |id: &str, seq: i64| ca_session::Stored { seq, turn: 1, message: ca_llm::Message::tool(id, "done") };
        let mut calls = vec![json!({"id": "a"}), json!({"id": "b"}), json!({"id": "c"})];
        let details = HashMap::from([(5, json!({"diff": {"path": "x"}}))]);
        let run = |id: &str| (id == "b").then(|| json!({"path": "y"}));
        add_kept(&mut calls, &[result("a", 5), result("b", 6)], &details, &run);
        assert_eq!(calls[0]["diff"]["path"], "x");
        assert_eq!(calls[1]["diff"]["path"], "y");
        assert!(calls[2]["diff"].is_null());
    }
}
