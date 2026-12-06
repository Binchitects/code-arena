//! Where edit_file's old_string is in a file: exactly, or else, when exactly one place fits, with what models get
//! wrong forgiven (line numbers pasted from read_file, trailing whitespace, indentation, the newline at the end of a
//! file). Nothing fuzzier: a match that is not unique is an error, and an error shows the nearest lines.

use std::time::Duration;

/// A place to put new text: the bytes it replaces, what goes there, and what was forgiven to find it.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub new: String,
    pub notes: Vec<&'static str>,
}

/// Lines of the file that come close to what was asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Region {
    pub first: usize,
    pub last: usize,
    pub text: String,
}

/// Why no single place was found.
#[derive(Debug, PartialEq, Eq)]
pub enum Miss {
    /// Several places fit (the lines of the first few): `ignoring` says what was forgiven to make them fit, if any.
    Many { count: usize, lines: Vec<usize>, ignoring: Option<String> },
    /// None fits: the nearest lines there are.
    Absent(Vec<Region>),
}

/// Lines of a region shown, and its characters.
const REGION_LINES: usize = 25;
const REGION_CHARS: usize = 1500;
/// A file's lines looked through for the nearest, at most.
const SCAN_LINES: usize = 20_000;
/// What is as close as is worth showing.
const CLOSE: f32 = 0.6;

struct Row<'a> {
    start: usize,
    /// Where its text ends, before its line break.
    end: usize,
    /// Where the next line starts.
    next: usize,
    body: &'a str,
}

fn rows(text: &str) -> Vec<Row<'_>> {
    let mut at = 0;
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.strip_suffix('\n').unwrap_or(line);
            let body = body.strip_suffix('\r').unwrap_or(body);
            let row = Row { start: at, end: at + body.len(), next: at + line.len(), body };
            at += line.len();
            row
        })
        .collect()
}

fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at].iter().filter(|b| **b == b'\n').count() + 1
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The text of a line without its `{n:>6}\t` read_file prefix, if it has one.
fn without_number(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (digits > 0).then(|| rest[digits..].strip_prefix('\t')).flatten()
}

/// Every line (the empty ones aside) of `text` with its read_file number taken off; `None` when one has none, or
/// none has any text.
fn strip_numbers(text: &str) -> Option<String> {
    let mut any = false;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.is_empty() {
            out.push_str(line);
            continue;
        }
        any = true;
        let rest = without_number(body)?;
        out.push_str(rest);
        out.push_str(&line[body.len()..]);
    }
    any.then_some(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    TrailingSpace,
    Indent,
}

impl Fit {
    fn same(self, a: &str, b: &str) -> bool {
        match self {
            Fit::TrailingSpace => a.trim_end() == b.trim_end(),
            Fit::Indent => a.trim() == b.trim(),
        }
    }
}

/// The first line of each place in `rows` where `old` (its lines) fits under `fit`.
fn windows(rows: &[Row<'_>], old: &[&str], fit: Fit) -> Vec<usize> {
    if old.is_empty() || rows.len() < old.len() {
        return vec![];
    }
    (0..=rows.len() - old.len()).filter(|i| old.iter().zip(&rows[*i..]).all(|(o, r)| fit.same(o, r.body))).collect()
}

/// `new` with the indentation it would have had if `old` had been written as the file has it: every line shifted by
/// the same prefix, or tabs for spaces (and the other way) at the same levels. `None` where the two lines differ in
/// indentation in no one way.
fn reindent(old: &[&str], file: &[&str], new: &str) -> Option<String> {
    let pairs: Vec<(&str, &str)> =
        old.iter().zip(file).filter(|(o, _)| !o.trim().is_empty()).map(|(o, f)| (indent_of(o), indent_of(f))).collect();
    let (o0, f0) = *pairs.iter().find(|(o, f)| o != f)?;
    let each = |line: &str, change: &dyn Fn(&str) -> Option<String>| -> String {
        let body = line.trim_end_matches(['\r', '\n']);
        if body.trim().is_empty() {
            return line.to_string();
        }
        let ind = indent_of(body);
        match change(ind) {
            Some(i) => format!("{i}{}{}", &body[ind.len()..], &line[body.len()..]),
            None => line.to_string(),
        }
    };
    let apply = |change: &dyn Fn(&str) -> Option<String>| new.split_inclusive('\n').map(|l| each(l, change)).collect();
    if let Some(p) = f0.strip_suffix(o0).filter(|p| !p.is_empty())
        && pairs.iter().all(|(o, f)| f.strip_prefix(p) == Some(o))
    {
        return Some(apply(&|i| Some(format!("{p}{i}"))));
    }
    if let Some(p) = o0.strip_suffix(f0).filter(|p| !p.is_empty())
        && pairs.iter().all(|(o, f)| o.strip_prefix(p) == Some(f))
    {
        return Some(apply(&|i| i.strip_prefix(p).map(str::to_string)));
    }
    // Tabs for spaces, or two for four: the same level, in the file's own unit.
    let unit = |side: &dyn Fn(&(&str, &str)) -> usize| pairs.iter().map(side).filter(|n| *n > 0).min();
    let (uo, uf) = (unit(&|p| p.0.len())?, unit(&|p| p.1.len())?);
    let uniform = |s: &str| s.chars().all(|c| c == ' ') || s.chars().all(|c| c == '\t');
    let levels = |s: &str, u: usize| (uniform(s) && s.len().is_multiple_of(u)).then_some(s.len() / u);
    if !pairs.iter().all(|(o, f)| levels(o, uo).is_some() && levels(o, uo) == levels(f, uf)) {
        return None;
    }
    let ch = pairs.iter().find_map(|(_, f)| f.chars().next())?;
    Some(apply(&|i| levels(i, uo).map(|n| ch.to_string().repeat(n * uf))))
}

/// Where `old` is in `text` and what to put there. `old` and `new` are in the file's line endings.
pub fn locate(text: &str, old: &str, new: &str) -> Result<Found, Miss> {
    let exact: Vec<usize> = text.match_indices(old).map(|(i, _)| i).collect();
    match exact.len() {
        1 => return Ok(Found { start: exact[0], end: exact[0] + old.len(), new: new.to_string(), notes: vec![] }),
        0 => {}
        n => return Err(many(text, &exact, n, None)),
    }
    let mut notes = Vec::new();
    let (mut old, mut new) = (old.to_string(), new.to_string());
    if let Some(o) = strip_numbers(&old) {
        notes.push("line-number prefixes");
        new = strip_numbers(&new).unwrap_or(new);
        old = o;
        let at: Vec<usize> = text.match_indices(old.as_str()).map(|(i, _)| i).collect();
        match at.len() {
            1 => return Ok(Found { start: at[0], end: at[0] + old.len(), new, notes }),
            0 => {}
            n => return Err(many(text, &at, n, Some("line-number prefixes".into()))),
        }
    }
    let rows = rows(text);
    let old_lines: Vec<&str> = old.lines().collect();
    let to_eol = old.ends_with('\n');
    for fit in [Fit::TrailingSpace, Fit::Indent] {
        let at = windows(&rows, &old_lines, fit);
        let what = if fit == Fit::TrailingSpace { "trailing whitespace" } else { "indentation" };
        match at.len() {
            0 => continue,
            1 => {
                let last = &rows[at[0] + old_lines.len() - 1];
                let file: Vec<&str> = rows[at[0]..].iter().map(|r| r.body).take(old_lines.len()).collect();
                let mut label = what;
                if fit == Fit::Indent
                    && let Some(re) = reindent(&old_lines, &file, &new)
                {
                    new = re;
                    label = "indentation (new_string re-indented)";
                }
                notes.push(label);
                let end = if to_eol { last.next } else { last.end };
                // A newline asked for where the file has none (its last line): not added.
                if to_eol && last.next == last.end {
                    new = new.strip_suffix('\n').map(|n| n.trim_end_matches('\r').to_string()).unwrap_or(new);
                }
                return Ok(Found { start: rows[at[0]].start, end, new, notes });
            }
            n => {
                let starts: Vec<usize> = at.iter().map(|i| rows[*i].start).collect();
                return Err(many(text, &starts, n, Some(what.into())));
            }
        }
    }
    // A newline the file does not have at its end.
    if let Some(cut) = old.strip_suffix('\n').map(|o| o.trim_end_matches('\r'))
        && !cut.is_empty()
        && text.ends_with(cut)
        && text.matches(cut).count() == 1
    {
        notes.push("the missing newline at the end of the file");
        let new = new.strip_suffix('\n').map(|n| n.trim_end_matches('\r').to_string()).unwrap_or(new);
        return Ok(Found { start: text.len() - cut.len(), end: text.len(), new, notes });
    }
    Err(Miss::Absent(closest(&rows, &old_lines)))
}

fn many(text: &str, at: &[usize], count: usize, ignoring: Option<String>) -> Miss {
    Miss::Many { count, lines: at.iter().take(5).map(|i| line_of(text, *i)).collect(), ignoring }
}

/// The one or two places in the file nearest to `old` (its lines), as close as [`CLOSE`].
fn closest(rows: &[Row<'_>], old: &[&str]) -> Vec<Region> {
    let want: Vec<&str> = old.iter().map(|l| l.trim()).collect();
    let Some((d, anchor)) =
        want.iter().enumerate().max_by_key(|(_, l)| l.chars().count()).filter(|(_, l)| !l.is_empty())
    else {
        return vec![];
    };
    let near =
        |a: &str, b: &str| similar::TextDiff::configure().timeout(Duration::from_millis(20)).diff_chars(a, b).ratio();
    let (alen, k) = (anchor.chars().count(), want.len());
    let mut hits: Vec<(f32, usize)> = rows
        .iter()
        .take(SCAN_LINES)
        .enumerate()
        .filter_map(|(j, r)| {
            let body = r.body.trim();
            let len = body.chars().count();
            (len * 2 >= alen && alen * 2 >= len).then(|| (near(anchor, body), j)).filter(|(s, _)| *s >= CLOSE)
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let cap = |s: String| s.chars().take(3000).collect::<String>();
    let joined = cap(want.join("\n"));
    let mut scored: Vec<(f32, usize)> = Vec::new();
    for (_, j) in hits.into_iter().take(8) {
        let first = j.saturating_sub(d).min(rows.len().saturating_sub(k));
        if scored.iter().any(|(_, f)| f.abs_diff(first) < k) {
            continue;
        }
        let window =
            cap(rows[first..(first + k).min(rows.len())].iter().map(|r| r.body.trim()).collect::<Vec<_>>().join("\n"));
        let score = near(&joined, &window);
        if score >= CLOSE {
            scored.push((score, first));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out = Vec::new();
    for (_, first) in scored {
        if out.len() == 2 || out.iter().any(|r: &Region| first < r.last && r.first - 1 < first + k) {
            continue;
        }
        let last = (first + k).min(rows.len());
        let mut text = String::new();
        for r in rows[first..last].iter().take(REGION_LINES) {
            if text.len() + r.body.len() > REGION_CHARS {
                text.push_str("…\n");
                break;
            }
            text.push_str(r.body);
            text.push('\n');
        }
        out.push(Region { first: first + 1, last, text: text.trim_end().to_string() });
    }
    out.sort_by_key(|r| r.first);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, old: &str, new: &str) -> Result<(String, Vec<&'static str>), Miss> {
        let f = locate(text, old, new)?;
        Ok((format!("{}{}{}", &text[..f.start], f.new, &text[f.end..]), f.notes))
    }

    #[test]
    fn exact_is_exact() {
        let (t, notes) = apply("a\nb\nc\n", "b\n", "B\n").expect("found");
        assert_eq!((t.as_str(), notes.len()), ("a\nB\nc\n", 0));
    }

    #[test]
    fn pasted_line_numbers_are_taken_off() {
        let text = "fn a() {\n    1\n}\n";
        let old = "     1\tfn a() {\n     2\t    1\n";
        let new = "     1\tfn a() {\n     2\t    2\n";
        let (t, notes) = apply(text, old, new).expect("found");
        assert_eq!(t, "fn a() {\n    2\n}\n");
        assert_eq!(notes, ["line-number prefixes"]);
        // Only some lines numbered: not a paste.
        assert!(apply(text, "     1\tfn a() {\n    1\n", "x").is_err());
    }

    #[test]
    fn trailing_whitespace_is_forgiven() {
        let (t, notes) = apply("a  \nb\t\nc\n", "a\nb\n", "A\nB\n").expect("found");
        assert_eq!(t, "A\nB\nc\n");
        assert_eq!(notes, ["trailing whitespace"]);
        // The other way: the file has none, old_string has.
        let (t, _) = apply("a\nb\nc\n", "a  \nb  \n", "A\nB\n").expect("found");
        assert_eq!(t, "A\nB\nc\n");
    }

    #[test]
    fn a_shift_of_indentation_moves_new_string_the_same_way() {
        let text = "fn f() {\n        if x {\n            go();\n        }\n}\n";
        let old = "    if x {\n        go();\n    }\n";
        let new = "    if y {\n        go();\n        stop();\n    }\n";
        let (t, notes) = apply(text, old, new).expect("found");
        assert_eq!(t, "fn f() {\n        if y {\n            go();\n            stop();\n        }\n}\n");
        assert_eq!(notes, ["indentation (new_string re-indented)"]);
        // The shift the other way.
        let text = "if x {\n    go();\n}\n";
        let (t, _) = apply(
            text,
            "        if x {\n            go();\n        }\n",
            "        if y {\n            go();\n        }\n",
        )
        .expect("found");
        assert_eq!(t, "if y {\n    go();\n}\n");
    }

    #[test]
    fn tabs_for_spaces_and_two_for_four() {
        let text = "fn f() {\n\tif x {\n\t\tgo();\n\t}\n}\n";
        let old = "    if x {\n        go();\n    }\n";
        let new = "    if y {\n        go();\n        stop();\n    }\n";
        let (t, _) = apply(text, old, new).expect("found");
        assert_eq!(t, "fn f() {\n\tif y {\n\t\tgo();\n\t\tstop();\n\t}\n}\n");
        let text = "a:\n  b:\n    c: 1\n";
        let (t, _) =
            apply(text, "a:\n    b:\n        c: 1\n", "a:\n    b:\n        c: 2\n        d: 3\n").expect("found");
        assert_eq!(t, "a:\n  b:\n    c: 2\n    d: 3\n");
    }

    #[test]
    fn a_newline_the_file_lacks_at_its_end() {
        let (t, notes) = apply("a\nlast", "last\n", "end\n").expect("found");
        assert_eq!(t, "a\nend");
        assert_eq!(notes, ["trailing whitespace"], "the line rules see it first");
        let (t, notes) = apply("x = 1; y", "= 1; y\n", "= 2; y\n").expect("found");
        assert_eq!(t, "x = 2; y");
        assert_eq!(notes, ["the missing newline at the end of the file"]);
        // Not at the end: nothing is forgiven.
        assert!(apply("x = 1; y\nz\n", "= 1; y\n", "w\n").is_ok(), "this one is exact");
        assert!(matches!(apply("x = 1; yy\nz", "= 1; y\n", "w\n"), Err(Miss::Absent(_))));
    }

    #[test]
    fn two_places_stay_an_error() {
        let text = "  a\nb\n    a\nb\n";
        match locate(text, "a\nb\n", "x") {
            Err(Miss::Many { count: 2, lines, ignoring: None }) => assert_eq!(lines, [1, 3]),
            r => panic!("{r:?}"),
        }
        match locate("a\nb\nc\na\nb\nc\n", "a  \nb\n", "x") {
            Err(Miss::Many { count: 2, ignoring: Some(w), .. }) => assert_eq!(w, "trailing whitespace"),
            r => panic!("{r:?}"),
        }
        match locate("  a\n  b\nc\n    a\n    b\nc\n", "a\nb\n", "x") {
            Err(Miss::Many { count: 2, ignoring: Some(w), .. }) => assert_eq!(w, "indentation"),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn the_nearest_lines_are_named() {
        let mut text = String::new();
        for i in 1..=60 {
            text.push_str(&format!("line {i} of filler text\n"));
        }
        text.push_str("fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}\n");
        for i in 1..=40 {
            text.push_str(&format!("more filler {i}\n"));
        }
        let old = "fn total(items: &[u64]) -> u64 {\n    items.iter().sum()\n}\n";
        match locate(&text, old, "x") {
            Err(Miss::Absent(r)) => {
                assert_eq!(r.len(), 1, "{r:?}");
                assert_eq!((r[0].first, r[0].last), (61, 63));
                assert_eq!(r[0].text, "fn total(items: &[u32]) -> u32 {\n    items.iter().sum()\n}");
            }
            r => panic!("{r:?}"),
        }
        match locate(&text, "completely different\nthings here\n", "x") {
            Err(Miss::Absent(r)) => assert!(r.is_empty(), "{r:?}"),
            r => panic!("{r:?}"),
        }
    }
}
