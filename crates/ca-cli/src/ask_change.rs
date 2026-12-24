//! What an edit would change, as the question before it shows it: in the terminal, in an editor over the Agent Client
//! Protocol, and in the window and the page (`change` of an `ask`). An edit is its own words, the text it takes away
//! and the text it puts in; a file written whole is compared with the file as it is. A file that may hold secrets is
//! never read for this. The files of a change of several (`code_change`) were worked out with their texts before the
//! question: each is a change of its own, and nothing is read again.

use std::path::Path;
use std::time::Instant;

use ca_agent::Question;
use ca_tools::text::holds_secrets;
use ca_workspace::Workspace;
use serde_json::{Value, json};

use crate::ide_diffs::{AROUND, DEADLINE, Listing, MOST_LINE, changed_lines, listed, listed_diff, not_shown, part_of};

/// A file bigger than this is not compared.
const MOST_BYTES: u64 = 2 * 1024 * 1024;
/// The most changed lines a question lists, over all its edits.
const MOST_CHANGED: usize = 200;

/// What the new text is beside the file, where it was not compared with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apart {
    /// It goes after what the file has.
    Appended,
    /// The file may hold secrets.
    Secret,
    /// The file cannot be read as text, or is too big.
    Unread,
    /// Of a change of several files: this one may hold secrets, or has too much text.
    Hidden,
}

impl Apart {
    pub fn said(self) -> &'static str {
        match self {
            Apart::Appended => "Put after what the file has:",
            Apart::Secret => "Not compared with the file, which may hold secrets. All of its text would be:",
            Apart::Unread => {
                "Not compared with the file, which is too big, not text or not readable. All of its text would be:"
            }
            Apart::Hidden => "Its lines are not shown: it may hold secrets, or is too big.",
        }
    }
}

/// One change of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change<'a> {
    /// The place, where the edit names it by line: `12`, `12-14` or `12+`.
    pub at: Option<&'a str>,
    /// The text it takes away; none where there is no file yet, or it was not compared.
    pub old: Option<std::borrow::Cow<'a, str>>,
    pub new: &'a str,
    pub apart: Option<Apart>,
    /// Every place that has the old text is changed.
    pub everywhere: bool,
    /// Of a change of several files: which one, and where it moves. `old` is none where no line of it is shown.
    pub file: Option<(&'a Path, Option<&'a Path>)>,
}

impl Change<'_> {
    /// The file it is of, as it is written over its lines: "a.rs", or "a.rs → b.rs" for one that moves too.
    pub fn heading(&self, ws: Option<&Workspace>) -> Option<String> {
        let (path, to) = self.file?;
        let shown = |p: &Path| {
            let name = ws.map_or_else(|| p.display().to_string(), |ws| ws.display(p));
            name.chars().map(|c| if c.is_control() { '\u{FFFD}' } else { c }).collect::<String>()
        };
        let to = to.map(|to| format!(" → {}", shown(to))).unwrap_or_default();
        Some(format!("{}{to}", shown(path)))
    }
}

/// How many files of a question past those [`changes`] has, in words; none when it has them all.
pub fn more_files(q: &Question<'_>) -> Option<String> {
    let more = if of_one_file(q.tool) { 0 } else { listed(q.files).1 };
    (more > 0).then(|| format!("{more} more {}", if more == 1 { "file" } else { "files" }))
}

/// Whether an edit's arguments say its one file and what becomes of it.
fn of_one_file(tool: &str) -> bool {
    matches!(tool, "write_file" | "edit_file" | ca_tools::notebook::NAME)
}

/// Whether the file at `path`, where every link was followed, may hold secrets: what it has is then never read for a
/// diff.
pub fn secret(path: &Path) -> bool {
    holds_secrets(&path.to_string_lossy())
}

/// A file as text (`Some(None)`: there is none), when it is small enough to compare. Only a plain file is opened: a
/// pipe would hold the turn until somebody wrote to it.
pub fn file_text(path: &Path) -> Option<Option<String>> {
    match std::fs::metadata(path) {
        Ok(m) if !m.is_file() || m.len() > MOST_BYTES => None,
        Ok(_) => String::from_utf8(std::fs::read(path).ok()?).ok().map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

/// The changes a question is about, in the call's order. None for a call that is no edit, and for one with an edit
/// that cannot be read: its arguments are shown as they are then, with nothing left out. Of a change of several files, one
/// for each (40 at most: [`more_files`]).
pub fn changes<'a>(q: &Question<'a>, ws: Option<&Workspace>) -> Option<Vec<Change<'a>>> {
    let a: &'a Value = q.arguments;
    match q.tool {
        "write_file" => {
            let new = a["content"].as_str()?;
            let path = ws.and_then(|w| w.resolve(a["path"].as_str()?).ok());
            let (old, apart) = if a["append"] == true {
                (None, Some(Apart::Appended))
            } else if holds_secrets(q.subject) || path.as_deref().is_some_and(secret) {
                (None, Some(Apart::Secret))
            } else {
                match path.as_deref().and_then(file_text) {
                    Some(old) => (old.map(Into::into), None),
                    None => (None, Some(Apart::Unread)),
                }
            };
            Some(vec![Change { at: None, old, new, apart, everywhere: false, file: None }])
        }
        "edit_file" => {
            let one = |v: &'a Value| {
                Some(Change {
                    at: v["at"].as_str().map(str::trim).filter(|a| !a.is_empty()),
                    old: Some(v["old_string"].as_str()?.into()),
                    new: v["new_string"].as_str()?,
                    apart: None,
                    everywhere: v["replace_all"] == true,
                    file: None,
                })
            };
            match a["edits"].as_array() {
                Some(edits) => edits.iter().map(one).collect::<Option<Vec<_>>>().filter(|l| !l.is_empty()),
                None => one(a).map(|c| vec![c]),
            }
        }
        // The cell's text before and after, as the tool put them beside what it was given.
        ca_tools::notebook::NAME => {
            let (old, new) = (a["old_string"].as_str()?, a["new_string"].as_str()?);
            Some(vec![Change { at: None, old: Some(old.into()), new, apart: None, everywhere: false, file: None }])
        }
        _ => {
            let files = listed(q.files).0.into_iter().map(|f| Change {
                at: None,
                old: f.texts.map(|(before, _)| (&**before).into()),
                new: f.texts.map_or("", |(_, after)| after),
                apart: f.hidden.then_some(Apart::Hidden),
                everywhere: false,
                file: Some((f.path, f.to)),
            });
            Some(files.collect::<Vec<_>>()).filter(|all| !all.is_empty())
        }
    }
}

/// The line before the first one a place names, and whether lines there are replaced (false: text is put after it). In
/// their order, what is put before a line comes before what replaces it, as an edit is made.
fn before_at(at: &str) -> Option<(usize, bool)> {
    let (first, insert) = match at.strip_suffix('+') {
        Some(n) => (n, true),
        None => (at.split('-').next()?, false),
    };
    let n: usize = first.trim().parse().ok()?;
    Some((if insert { n } else { n.checked_sub(1)? }, !insert))
}

/// The changes as the window and the page are told of them: each a diff as `tool_end` carries one, with `at`, `note`
/// (what the new text is, where it was not compared) and `everywhere`. The numbers are the file's where they are
/// known, else 0. At most 200 changed lines are listed over all of them, and each says how many more it has. A file of a
/// change of several is named by its `note`, and has one line around each change, as there may be many.
pub fn told(q: &Question<'_>, ws: Option<&Workspace>) -> Option<Value> {
    let all = changes(q, ws)?;
    let until = Instant::now() + DEADLINE;
    let places: Vec<Option<(usize, bool)>> = all.iter().map(|c| c.at.and_then(before_at)).collect();
    // By how many lines each change moves those after it.
    let moves =
        |c: &Change<'_>| c.new.lines().count() as isize - c.old.as_deref().unwrap_or_default().lines().count() as isize;
    // One named by its text alone is nobody knows where: where it changes how many lines there are, the numbers after are
    // not known.
    let counted = all.iter().zip(&places).all(|(c, p)| p.is_some() || moves(c) == 0);
    let mut left = MOST_CHANGED;
    let told = all.iter().enumerate().map(|(i, c)| {
        let numbers = match (c.at, places[i]) {
            (Some(_), Some(place @ (before, _))) => {
                let moved: isize = all
                    .iter()
                    .zip(&places)
                    .enumerate()
                    .filter(|(j, (_, p))| p.is_some_and(|p| (p, *j) < (place, i)))
                    .map(|(_, (o, _))| moves(o))
                    .sum();
                (Some(before), counted.then(|| before.saturating_add_signed(moved)))
            }
            _ if c.file.is_some() => (Some(0), Some(0)),
            // A file written whole is compared from its first line.
            _ if q.tool == "write_file" && c.apart != Some(Apart::Appended) => (Some(0), Some(0)),
            _ => (None, None),
        };
        let created = q.tool != ca_tools::notebook::NAME
            && c.file.is_none()
            && c.apart.is_none()
            && c.at.is_none()
            && c.old.as_deref().is_none_or(str::is_empty);
        let old = if q.tool == "write_file" { c.old.as_deref().or(c.apart.map(|_| "")) } else { c.old.as_deref() };
        let around = if c.file.is_some() { 1 } else { AROUND };
        let how = Listing { most: left, until: part_of(until, all.len() - i), numbers, longest: MOST_LINE, around };
        let path = c.file.map(|(path, _)| ws.map_or_else(|| path.display().to_string(), |ws| ws.display(path)));
        let mut v = listed_diff(path.as_deref().unwrap_or(q.subject), old, c.new, how);
        left -= changed_lines(&v).min(left);
        v["created"] = json!(created && !(q.tool == "write_file" && c.old.is_some()));
        if let Some(at) = c.at {
            v["at"] = json!(at);
        }
        let note = [c.heading(ws), c.apart.map(|a| a.said().to_string())];
        let note: Vec<String> = note.into_iter().flatten().collect();
        if !note.is_empty() {
            v["note"] = json!(note.join("\n"));
        }
        if c.apart == Some(Apart::Hidden) {
            v["lines"] = not_shown();
        }
        if c.everywhere {
            v["everywhere"] = json!(true);
        }
        v
    });
    let mut told: Vec<Value> = told.collect();
    if let Some(more) = more_files(q) {
        told.push(json!({"path": "", "added": 0, "removed": 0, "created": false, "lines": not_shown(), "more": 0,
                         "note": more}));
    }
    Some(told.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn about<'a>(tool: &'a str, args: &'a Value) -> Question<'a> {
        Question {
            tool,
            subject: args["path"].as_str().unwrap_or(""),
            title: "Allow it?",
            arguments: args,
            always: None,
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        }
    }

    fn folder() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().expect("temp");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        (d, ws)
    }

    fn lines(v: &Value) -> Vec<(String, u64, u64, String)> {
        let text = |l: &Value, i: usize| l[i].as_str().expect("text").to_string();
        let n = |l: &Value, i: usize| l[i].as_u64().expect("a number");
        v["lines"].as_array().expect("lines").iter().map(|l| (text(l, 0), n(l, 1), n(l, 2), text(l, 3))).collect()
    }

    fn row(op: &str, old: u64, new: u64, text: &str) -> (String, u64, u64, String) {
        (op.into(), old, new, text.into())
    }

    #[test]
    fn edits_by_line_have_the_files_numbers_and_those_after_one_that_adds_lines_are_moved() {
        let args = json!({"path": "a.rs", "tag": "k7fd", "edits": [
            {"at": "4-5", "first": "one", "old_string": "one\ntwo\n", "new_string": "one\n2\nthree\n"},
            {"at": "9+", "old_string": "", "new_string": "nine\n"},
            {"at": "12", "first": "gone", "old_string": "gone\n", "new_string": ""},
        ]});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert_eq!(v.as_array().map(Vec::len), Some(3));
        assert_eq!(
            (v[0]["at"].as_str(), v[0]["added"].as_u64(), v[0]["removed"].as_u64()),
            (Some("4-5"), Some(2), Some(1))
        );
        assert_eq!(
            lines(&v[0]),
            [row(" ", 4, 4, "one"), row("-", 5, 0, "two"), row("+", 0, 5, "2"), row("+", 0, 6, "three")]
        );
        assert_eq!(lines(&v[1]), [row("+", 0, 11, "nine")]);
        assert_eq!(lines(&v[2]), [row("-", 12, 0, "gone")]);
        assert_eq!((v[1]["created"].as_bool(), v[1]["path"].as_str()), (Some(false), Some("a.rs")));
    }

    #[test]
    fn a_line_has_the_number_it_will_have_and_none_where_that_is_not_known() {
        // What is put after line 11 goes before what replaces line 12, whichever is said first.
        let args = json!({"path": "a", "edits": [
            {"at": "12", "old_string": "old\n", "new_string": "new\nmore\n"},
            {"at": "11+", "old_string": "", "new_string": "put\n"},
        ]});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert_eq!(lines(&v[1]), [row("+", 0, 12, "put")]);
        assert_eq!(lines(&v[0]), [row("-", 12, 0, "old"), row("+", 0, 13, "new"), row("+", 0, 14, "more")]);
        // An edit by its text beside them, which may be before or after them and adds a line.
        let args = json!({"path": "a", "edits": [
            {"old_string": "x", "new_string": "x\ny"},
            {"at": "12", "old_string": "old\n", "new_string": "new\n"},
        ]});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert_eq!(lines(&v[1]), [row("-", 12, 0, "old"), row("+", 0, 0, "new")]);
        // One that adds none moves nothing.
        let args = json!({"path": "a", "edits": [
            {"old_string": "x", "new_string": "y"},
            {"at": "12", "old_string": "old\n", "new_string": "new\n"},
        ]});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert_eq!(lines(&v[1])[1], row("+", 0, 12, "new"));
    }

    #[test]
    fn edits_by_text_have_no_numbers_and_say_where_lines_are_left_out() {
        let old: String = (0..12).map(|n| format!("l{n}\n")).collect();
        let new = old.replace("l0\n", "first\n").replace("l11\n", "last\n");
        let args = json!({"path": "a", "old_string": old, "new_string": new, "replace_all": true});
        let v = told(&about("edit_file", &args), None).expect("a change");
        let rows = lines(&v[0]);
        assert!(rows.iter().all(|r| r.1 == 0 && r.2 == 0), "{rows:?}");
        assert_eq!(rows.iter().filter(|r| r.0 == "…").count(), 1, "{rows:?}");
        assert_eq!((v[0]["everywhere"].as_bool(), v[0]["created"].as_bool()), (Some(true), Some(false)));
        let made = json!({"path": "new", "old_string": "", "new_string": "a\n"});
        assert_eq!(told(&about("edit_file", &made), None).expect("a change")[0]["created"], true);
    }

    #[test]
    fn an_edit_that_cannot_be_read_and_another_tool_have_no_change() {
        let odd = json!({"path": "a", "edits": [{"old_string": "a", "new_string": "b"}, {"new_string": "c"}]});
        assert_eq!(told(&about("edit_file", &odd), None), None, "its arguments are shown whole");
        assert_eq!(told(&about("run_shell", &json!({"command": "ls"})), None), None);
    }

    #[test]
    fn a_notebooks_cell_is_shown_as_its_text_before_and_after_and_a_new_cell_is_no_new_file() {
        let args = json!({"path": "n.ipynb", "action": "replace", "cell": "2", "source": "x = 2\ny = 1",
                          "old_string": "x = 1\ny = 1", "new_string": "x = 2\ny = 1"});
        let v = told(&about(ca_tools::notebook::NAME, &args), None).expect("a change");
        assert_eq!(lines(&v[0]), [row("-", 0, 0, "x = 1"), row("+", 0, 0, "x = 2"), row(" ", 0, 0, "y = 1")]);
        let args = json!({"path": "n.ipynb", "action": "insert", "source": "z", "old_string": "", "new_string": "z"});
        let v = told(&about(ca_tools::notebook::NAME, &args), None).expect("a change");
        assert_eq!((v[0]["created"].as_bool(), lines(&v[0])), (Some(false), vec![row("+", 0, 0, "z")]));
    }

    /// A question about a change of these files: the path, its text before and after, and where it moves.
    pub(crate) fn rename(d: &Path, files: &[(&str, &str, &str, Option<&str>)]) -> Vec<ca_tools::Touched> {
        let one = |(path, before, after, to): &(&str, &str, &str, Option<&str>)| ca_tools::Touched {
            before: (before != after).then(|| (*before).into()),
            after: (before != after).then(|| (*after).into()),
            to: to.map(|t| d.join(t)),
            ..ca_tools::Touched::new(d.join(path), "1 change")
        };
        files.iter().map(one).collect()
    }

    #[test]
    fn a_change_of_several_files_is_a_diff_of_each_under_its_name() {
        let (_d, ws) = folder();
        let text = "a\nb\ngo()\nc\nd\n";
        let new = text.replace("go", "run");
        let mut files = rename(
            ws.root(),
            &[
                ("src/a.rs", text, &new, None),
                ("b.rs", text, &new, Some("c.rs")),
                (".env", "go=hidden", "run=hidden", None),
                ("plain.rs", "", "", Some("new.rs")),
            ],
        );
        // A file is named at its new place too: that is said already.
        files.push(ca_tools::Touched::new(ws.root().join("c.rs"), "new"));
        let args = json!({"action": "rename", "symbol": "go", "to": "run"});
        let v = told(&Question { files: &files, ..about("code_change", &args) }, Some(&ws)).expect("a change");
        let notes: Vec<_> = v.as_array().expect("a list").iter().map(|c| c["note"].as_str().expect("a name")).collect();
        let hidden = format!(".env\n{}", Apart::Hidden.said());
        assert_eq!(notes, ["src/a.rs", "b.rs → c.rs", hidden.as_str(), "plain.rs → new.rs"]);
        let rows = [row(" ", 2, 2, "b"), row("-", 3, 0, "go()"), row("+", 0, 3, "run()"), row(" ", 4, 4, "c")];
        assert_eq!((lines(&v[0]), lines(&v[1])), (rows.to_vec(), rows.to_vec()));
        assert_eq!((v[1]["path"].as_str(), v[1]["created"].as_bool()), (Some("b.rs"), Some(false)));
        // A line that stands for what is not shown: a face says "No line changes." of a list with none.
        assert_eq!((lines(&v[2]), lines(&v[3])), (vec![row("…", 0, 0, "")], vec![]));
        assert!(!v.to_string().contains("hidden\""), "{v}");
    }

    #[test]
    fn the_question_about_three_hundred_files_shows_forty_within_its_lines_and_counts_the_rest() {
        let (_d, ws) = folder();
        let names: Vec<String> = (0..300).map(|n| format!("f{n}")).collect();
        let old = "a\n".repeat(10);
        let new = "b\n".repeat(10);
        let files: Vec<_> = names.iter().map(|n| (n.as_str(), old.as_str(), new.as_str(), None)).collect();
        let files = rename(ws.root(), &files);
        let args = json!({});
        let v = told(&Question { files: &files, ..about("code_change", &args) }, Some(&ws)).expect("a change");
        let v = v.as_array().expect("a list");
        assert_eq!((v.len(), v[40]["note"].as_str()), (41, Some("260 more files")));
        assert_eq!(v.iter().map(changed_lines).sum::<usize>(), MOST_CHANGED);
        assert_eq!((v[39]["note"].as_str(), v[39]["more"].as_u64()), (Some("f39"), Some(20)));
    }

    #[test]
    fn a_file_written_whole_is_compared_unless_it_may_hold_secrets_is_added_to_or_cannot_be_read() {
        let (d, ws) = folder();
        std::fs::write(d.path().join("a.txt"), "one\ntwo\n").expect("write");
        std::fs::write(d.path().join(".env"), "KEY=hidden").expect("write");
        std::fs::write(d.path().join("bin"), [0xff, 0xfe, 0]).expect("write");
        let of = |args: Value| told(&about("write_file", &args), Some(&ws)).expect("a change")[0].clone();
        let v = of(json!({"path": "a.txt", "content": "one\n2\n"}));
        assert_eq!(lines(&v), [row(" ", 1, 1, "one"), row("-", 2, 0, "two"), row("+", 0, 2, "2")]);
        assert_eq!((v["created"].as_bool(), v["note"].is_null()), (Some(false), true));
        let v = of(json!({"path": "new.txt", "content": "x\n"}));
        assert_eq!((v["created"].as_bool(), lines(&v)), (Some(true), vec![row("+", 0, 1, "x")]));
        let v = of(json!({"path": "a.txt", "content": "x\n", "append": true}));
        assert_eq!((v["note"].as_str(), v["created"].as_bool()), (Some(Apart::Appended.said()), Some(false)));
        assert_eq!(lines(&v), [row("+", 0, 0, "x")]);
        let v = of(json!({"path": ".env", "content": "KEY=1"}));
        assert_eq!(v["note"].as_str(), Some(Apart::Secret.said()));
        assert!(!v.to_string().contains("hidden"));
        let v = of(json!({"path": "bin", "content": "x"}));
        assert_eq!((v["note"].as_str(), v["added"].as_u64()), (Some(Apart::Unread.said()), Some(1)));
    }

    #[test]
    fn a_long_change_is_worked_out_whole_and_says_what_it_does_not_list() {
        // Past what an argument shows (8,000 characters), the last line is there.
        let new: String = (0..150).map(|n| format!("{n} {}\n", "y".repeat(100))).collect();
        let args = json!({"path": "a", "old_string": "x", "new_string": new});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert!(lines(&v[0]).last().is_some_and(|l| l.3.starts_with("149 ")));
        // Over all edits 200 lines are listed, and each says how many more it has.
        let args = json!({"path": "a", "edits": [
            {"old_string": "x", "new_string": "a\n".repeat(150)},
            {"old_string": "y", "new_string": "b\n".repeat(150)},
        ]});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert_eq!(
            (v[0]["more"].as_u64(), v[1]["more"].as_u64(), v[1]["added"].as_u64()),
            (Some(0), Some(102), Some(150))
        );
        let args = json!({"path": "a", "old_string": "", "new_string": "z".repeat(MOST_LINE + 7)});
        let v = told(&about("edit_file", &args), None).expect("a change");
        assert!(lines(&v[0])[0].3.ends_with(" … 7 more characters"));
    }
}
