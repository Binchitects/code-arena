//! The diff of one file of a request, as a forge gives it: its hunks alone, without the file's own header.
//!
//! What a line comment may stand on is a line of the request's version that the diff shows; everything here is counted
//! from the hunks' own headers, never taken from what a line says.

use std::ops::RangeInclusive;

/// A line of a hunk: its number in the version before and in the request's (none: it is not in that one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub old: Option<u64>,
    pub new: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hunk {
    /// Its header as the forge wrote it (`@@ -1,3 +1,4 @@ fn x`).
    pub header: String,
    pub lines: Vec<Line>,
}

/// `@@ -1,3 +1,4 @@`: where the hunk begins in each version, and how many lines of each it has.
fn header(line: &str) -> Option<[u64; 4]> {
    let (old, new) = line.strip_prefix("@@ -")?.split_once(" @@")?.0.split_once(" +")?;
    let range = |r: &str| match r.split_once(',') {
        Some((at, n)) => Some((at.parse().ok()?, n.parse().ok()?)),
        None => Some((r.parse().ok()?, 1)),
    };
    let ((a, b), (c, d)) = (range(old)?, range(new)?);
    Some([a, b, c, d])
}

/// The hunks of a file's diff. A hunk has the lines its header counts and no more, so that a line that only looks like
/// a header is read as the line it is.
pub fn hunks(patch: &str) -> Vec<Hunk> {
    let mut all: Vec<Hunk> = Vec::new();
    let (mut old, mut old_left, mut new, mut new_left) = (0u64, 0u64, 0u64, 0u64);
    for line in patch.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if old_left == 0 && new_left == 0 {
            if let Some(h) = header(line) {
                [old, old_left, new, new_left] = h;
                all.push(Hunk { header: line.to_string(), lines: Vec::new() });
            }
            continue;
        }
        let Some(hunk) = all.last_mut() else { continue };
        let (mark, text) = match line.chars().next() {
            Some(c @ (' ' | '+' | '-' | '\\')) => (c, &line[1..]),
            // An empty line of both, whose space was trimmed on the way.
            None => (' ', ""),
            Some(_) => break,
        };
        let (was, is) = (matches!(mark, ' ' | '-'), matches!(mark, ' ' | '+'));
        if was && old_left == 0 || is && new_left == 0 {
            break;
        }
        if was || is {
            hunk.lines.push(Line { old: was.then_some(old), new: is.then_some(new), text: text.to_string() });
        }
        // As far as the forge may lie of where a hunk begins.
        old = old.saturating_add(u64::from(was));
        old_left -= u64::from(was);
        new = new.saturating_add(u64::from(is));
        new_left -= u64::from(is);
    }
    all
}

/// The hunks as the reviewer reads them: each line of the request's version after its number, so that it names a line
/// by reading and not by counting.
pub fn numbered(hunks: &[Hunk]) -> String {
    let mut out = String::new();
    for h in hunks {
        out.push_str(&h.header);
        out.push('\n');
        for l in &h.lines {
            match (l.old, l.new) {
                (Some(_), Some(n)) => out.push_str(&format!("{n:>5}  {}\n", l.text)),
                (None, Some(n)) => out.push_str(&format!("{n:>5} +{}\n", l.text)),
                _ => out.push_str(&format!("      -{}\n", l.text)),
            }
        }
    }
    out
}

/// Where in the diff a comment on `lines` of the request's version may stand: from its first line to its last where
/// one hunk shows both, else on the one of them that is shown (the last line's number before the change with it, for a
/// line that was there).
pub fn place(hunks: &[Hunk], lines: RangeInclusive<u64>) -> Option<(u64, u64, Option<u64>)> {
    let at = |n: u64| {
        hunks.iter().enumerate().find_map(|(i, h)| h.lines.iter().find(|l| l.new == Some(n)).map(|l| (i, l.old)))
    };
    let (first, last) = (*lines.start(), *lines.end());
    match (at(first), at(last)) {
        (Some((a, _)), Some((b, old))) if a == b => Some((first, last, old)),
        (Some((_, old)), _) => Some((first, first, old)),
        (None, Some((_, old))) => Some((last, last, old)),
        (None, None) => None,
    }
}

/// Where the lines a finding quotes really are, when the diff shows them once and not where it says: the first and the
/// last of them.
pub fn quoted(hunks: &[Hunk], said: u64, quote: &str) -> Option<RangeInclusive<u64>> {
    let want: Vec<&str> = quote.lines().map(str::trim).collect();
    if want.iter().all(|l| l.is_empty()) {
        return None;
    }
    let mut found = Vec::new();
    for h in hunks {
        let new: Vec<(u64, &str)> = h.lines.iter().filter_map(|l| Some((l.new?, l.text.trim()))).collect();
        for w in new.windows(want.len()) {
            if w.iter().zip(&want).all(|((_, have), want)| have == want) {
                found.push(w[0].0..=w[w.len() - 1].0);
            }
        }
    }
    match found.as_slice() {
        [one] if *one.start() != said => Some(one.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "@@ -1,3 +1,4 @@ fn main() {\n one\n-two\n+2\n+@@ -9 +9 @@\n three\n\\ No newline at end of file\n@@ -10,2 +11 @@\n ten\n-eleven";

    #[test]
    fn a_line_is_counted_from_its_hunks_header_and_one_that_looks_like_a_header_is_a_line() {
        let h = hunks(PATCH);
        assert_eq!(h.len(), 2);
        let seen: Vec<(Option<u64>, Option<u64>, &str)> =
            h[0].lines.iter().map(|l| (l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            seen,
            [
                (Some(1), Some(1), "one"),
                (Some(2), None, "two"),
                (None, Some(2), "2"),
                (None, Some(3), "@@ -9 +9 @@"),
                (Some(3), Some(4), "three"),
            ]
        );
        assert_eq!((h[1].lines[0].new, h[1].lines[1].old), (Some(11), Some(11)));
        assert!(numbered(&h).contains("\n    2 +2\n    3 +@@ -9 +9 @@\n    4  three\n@@ -10"), "{}", numbered(&h));
        assert!(numbered(&h).contains("\n      -two\n"));
    }

    #[test]
    fn a_comment_stands_only_on_lines_the_diff_shows() {
        let h = hunks(PATCH);
        assert_eq!(place(&h, 2..=3), Some((2, 3, None)));
        assert_eq!(place(&h, 1..=1), Some((1, 1, Some(1))));
        assert_eq!(place(&h, 4..=11), Some((4, 4, Some(3))), "two hunks: on its first line");
        assert_eq!(place(&h, 9..=11), Some((11, 11, Some(10))));
        assert_eq!(place(&h, 7..=8), None);
    }

    #[test]
    fn a_line_named_wrongly_is_found_by_what_is_quoted_of_it() {
        let h = hunks(PATCH);
        assert_eq!(quoted(&h, 9, "  2\n@@ -9 +9 @@  "), Some(2..=3));
        assert_eq!(quoted(&h, 2, "2"), None, "it is where it says");
        assert_eq!(quoted(&h, 1, "not there"), None);
        assert_eq!(quoted(&h, 1, " \n"), None);
        let twice = hunks("@@ -0,0 +1,2 @@\n+x\n+x");
        assert_eq!(quoted(&twice, 5, "x"), None, "which of the two is not known");
    }

    #[test]
    fn a_diff_that_is_none_has_no_lines() {
        for odd in ["", "Binary files differ", "@@ nonsense @@\n+x", "@@ -1 +1,99999999999999999999999 @@\n+x"] {
            assert!(hunks(odd).is_empty(), "{odd}");
        }
        assert_eq!(hunks("@@ -1 +1 @@\nodd").len(), 1);
        let far = hunks("@@ -18446744073709551615,2 +18446744073709551615,2 @@\n one\n two");
        assert_eq!(far[0].lines.len(), 2);
    }
}
