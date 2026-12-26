//! What the session changed, as a phone asks for it: the files by name with their counts (`phone_changes`), and one
//! file's lines, a part at a time (`phone_change`). Read from the agent's checkpoints and the files as they are, off the
//! driver's own thread.

use std::path::Path;
use std::time::{Duration, Instant};

use ca_phone::wire::limits::CHANGE;
use serde_json::{Value, json};

use crate::ide_diffs::{Listing, listed_diff};
use crate::ide_ext::Shared;

/// The most of a file that is compared.
const MOST_BYTES: usize = 2 * 1024 * 1024;
/// The most files named.
const MOST_FILES: usize = 2000;
/// The most lines of one answer.
const MOST_LINES: usize = 20_000;
/// How long all the files together may take to be compared: past it each settles for a coarser count.
const COUNTED: Duration = Duration::from_secs(3);
/// And one file whose lines are asked for.
const LISTED: Duration = Duration::from_secs(2);
/// The longest line told.
const MOST_LINE: usize = 2000;

/// A file as it was and as it is: none, it is not there.
struct Texts {
    before: Option<String>,
    after: Option<String>,
}

/// Why a file's lines are not told.
fn hidden(path: &Path, sides: [&Option<Vec<u8>>; 2]) -> Option<&'static str> {
    if crate::ask_change::secret(path) {
        return Some("It may hold secrets: its lines are shown on the computer alone.");
    }
    let mut sides = sides.into_iter().flatten();
    sides
        .any(|b| b.len() > MOST_BYTES || std::str::from_utf8(b).is_err() || b.contains(&0))
        .then_some("Its lines are not shown: it is no text, or too long.")
}

fn texts(before: Option<Vec<u8>>, after: Option<Vec<u8>>) -> Texts {
    let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8(b).unwrap_or_default());
    Texts { before: text(before), after: text(after) }
}

fn compared(name: &str, t: &Texts, how: Listing) -> Value {
    listed_diff(name, t.before.as_deref(), t.after.as_deref().unwrap_or(""), how)
}

/// The answer to `phone_changes`.
pub(crate) fn files(sh: &Shared) -> Value {
    let until = Instant::now() + COUNTED;
    let root = sh.workspace.root();
    let mut files = Vec::new();
    for (path, before) in sh.checkpoints.originals() {
        if !path.starts_with(root) || files.len() == MOST_FILES {
            continue;
        }
        let after = std::fs::read(&path).ok();
        if after == before {
            continue;
        }
        let name = sh.side.shown(&path);
        let created = before.is_none();
        let mut row = json!({"path": name, "added": 0, "removed": 0});
        if hidden(&path, [&before, &after]).is_none() {
            let left = until.min(Instant::now() + Duration::from_millis(200));
            let v = compared(&name, &texts(before, after), Listing { until: left, ..Listing::whole(0) });
            (row["added"], row["removed"]) = (v["added"].clone(), v["removed"].clone());
        }
        if created {
            row["created"] = json!(true);
        }
        files.push(row);
    }
    json!({"type": "phone_changes", "files": files})
}

/// The answer to `phone_change{path, from?}`: the lines from number `from` of its list on, as many as fit.
pub(crate) fn file(sh: &Shared, name: &str, from: usize) -> Value {
    let not = |why: &str| json!({"type": "phone_change", "path": name, "error": why});
    let root = sh.workspace.root();
    let mut all = sh.checkpoints.originals().into_iter();
    let Some((path, before)) = all.find(|(p, _)| p.starts_with(root) && sh.side.shown(p) == name) else {
        return not("The session did not change this file.");
    };
    let after = std::fs::read(&path).ok();
    if after == before {
        return not("It is as it was before the session.");
    }
    if let Some(why) = hidden(&path, [&before, &after]) {
        return not(why);
    }
    let created = before.is_none();
    let how = Listing { until: Instant::now() + LISTED, longest: MOST_LINE, ..Listing::whole(usize::MAX) };
    let mut told = compared(name, &texts(before, after), how);
    let lines = gaps(told["lines"].as_array_mut().map(std::mem::take).unwrap_or_default());
    let (lines, next) = part(lines, from);
    let mut v = json!({"type": "phone_change", "path": name, "added": told["added"], "removed": told["removed"],
        "lines": lines});
    if created {
        v["created"] = json!(true);
    }
    if let Some(next) = next {
        v["next"] = json!(next);
    }
    v
}

/// The lines with a row of `…` where some between two of them are left out.
fn gaps(lines: Vec<Value>) -> Vec<Value> {
    let (mut old, mut new) = (0, 0);
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        let (was, is) = (l[1].as_u64().unwrap_or(0), l[2].as_u64().unwrap_or(0));
        if was > old + 1 || is > new + 1 {
            out.push(json!(["…", 0, 0, ""]));
        }
        (old, new) = (old.max(was), new.max(is));
        out.push(l);
    }
    out
}

/// As many lines from `from` on as one answer holds, and where the next one begins.
fn part(lines: Vec<Value>, from: usize) -> (Vec<Value>, Option<usize>) {
    let (mut bytes, mut out) = (0, Vec::new());
    for (i, l) in lines.into_iter().enumerate().skip(from) {
        bytes += l.to_string().len() + 1;
        if !out.is_empty() && (bytes > CHANGE - 8 * 1024 || out.len() == MOST_LINES) {
            return (out, Some(i));
        }
        out.push(l);
    }
    (out, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(before: &str, after: &str) -> Vec<Value> {
        let t = Texts { before: Some(before.into()), after: Some(after.into()) };
        let mut v = compared("a", &t, Listing { longest: MOST_LINE, ..Listing::whole(usize::MAX) });
        gaps(v["lines"].as_array_mut().map(std::mem::take).expect("lines"))
    }

    #[test]
    fn lines_left_out_are_a_row_of_their_own() {
        let before: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let after = before.replace("\n9\n", "\nnine\n").replace("\n28\n", "\n");
        let ops: String = lines(&before, &after).iter().map(|l| l[0].as_str().expect("an op").to_string()).collect();
        assert_eq!(ops, "…   -+   …   -  ");
        // Many lines put in one place leave none out.
        let more = before.replace("\n9\n", &format!("\n{}\n", "x\n".repeat(50)));
        assert_eq!(lines(&before, &more).iter().filter(|l| l[0] == "…").count(), 1);
    }

    #[test]
    fn a_long_change_comes_in_parts_that_together_are_all_of_it() {
        let after: String = (0..9000).map(|n| format!("{n} {}\n", "x".repeat(100))).collect();
        let all = lines("", &after);
        let (mut from, mut got, mut parts) = (0, Vec::new(), 0);
        loop {
            let (some, next) = part(all.clone(), from);
            assert!(json!(some).to_string().len() < CHANGE);
            got.extend(some);
            parts += 1;
            match next {
                Some(n) => from = n,
                None => break,
            }
        }
        assert!(parts > 2 && got == all);
        assert_eq!(part(all, 1_000_000), (vec![], None), "past its end there is nothing");
    }
}
