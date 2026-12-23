//! A review's words as they are put up on a forge.
//!
//! They are a model's, which read a stranger's text, and they go up in the person's name. A forge gives meaning to
//! much that stands in a comment: a name after `@` is told, `/merge` at a line's start is a command, a picture is
//! fetched from wherever it is, HTML is hidden or shown. So nothing in them is taken as anything but words: all that
//! Markdown reads is escaped, and only code, which a forge shows as it is, is written as code.

use ca_agent::review::{Finding, Review, rank};

use crate::forge::pull::{Comment, LINE_MARK, REVIEW_MARK};

/// The most characters of one part of a finding, and of a whole review (a forge takes some 65,000).
const MOST_PART: usize = 3000;
const MOST_ALL: usize = 55_000;

/// Shows nothing, and keeps a name or a number from being read together with the sign before it.
const GAP: char = '\u{200b}';

/// Ends a line for some that read comments, and for no line of ours.
const ODD_ENDS: [char; 2] = ['\u{2028}', '\u{2029}'];

/// Text in a code span, between more backticks than it has in a row.
pub fn code(text: &str) -> String {
    let text = text.replace(['\n', '\r'], " ").replace(ODD_ENDS, " ");
    if text.trim().is_empty() {
        return String::new();
    }
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with(['`', ' ']) || text.ends_with(['`', ' ']) { " " } else { "" };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// A line that a program reading comments could take for an order, which it may do in code too.
fn orders(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches(['`', '>', '*', '-', ' ']);
    let mut c = line.chars();
    c.next() == Some('/') && c.next().is_some_and(|c| c.is_ascii_alphabetic()) || calls_a_program(line)
}

/// Whether it names a program's account, which hears its name wherever in a comment it stands.
fn calls_a_program(line: &str) -> bool {
    line.split('@').skip(1).any(|n| {
        let name: String = n.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        name.to_ascii_lowercase().ends_with("bot")
    })
}

/// A piece of code in a line, as words where a program could take it for an order. `first`: the line begins with it.
fn inline(text: &str, first: bool) -> String {
    if !(calls_a_program(text) || first && orders(text)) {
        return code(text);
    }
    let words = worded(&text.replace(['\n', '\r'], " ").replace(ODD_ENDS, " "));
    if first && words.starts_with('/') { format!("\\{words}") } else { words }
}

/// Puts `next` after `out`. Two pieces of code beside each other are kept apart: their backticks would be read as one
/// run, and what the second holds would then be out of it.
fn join(out: &mut String, next: &str) {
    if out.ends_with('`') && next.starts_with('`') {
        out.push(GAP);
    }
    out.push_str(next);
}

/// Lines of code as a block of it, or a word on why they are not shown.
pub fn block(text: &str) -> String {
    let text = text.trim_matches(['\n', '\r']);
    if text.lines().any(orders) {
        return "(Lines of code are left out here: they could be read as a command.)".into();
    }
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

/// Words with nothing in them that a forge reads as more than that.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        match c {
            '@' if next.is_some_and(|n| n.is_alphanumeric() || n == '_') => {
                out.push(c);
                out.push(GAP);
            }
            // `GH-12` is a request's number too.
            '-' if next.is_some_and(|n| n.is_ascii_digit()) && (out.ends_with("GH") || out.ends_with("gh")) => {
                out.push(c);
                out.push(GAP);
            }
            '#' | '!' | '&' | '%' if next.is_some_and(|n| n.is_ascii_digit()) => {
                out.push('\\');
                out.push(c);
                out.push(GAP);
            }
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '|' | '#' | '!' | '&' | '$' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// A run of words, its addresses as code: shown, and not a link to follow.
fn worded(text: &str) -> String {
    let link = |w: &str| {
        let w = w.to_ascii_lowercase();
        w.contains("://") || w.contains("www.") || w.contains("mailto:")
    };
    text.split_inclusive(char::is_whitespace)
        .map(|w| {
            let word = w.trim_end();
            if !link(word) {
                return plain(w);
            }
            // Never as words, which would be a link again: the name alone is broken.
            let word_shown =
                if calls_a_program(word) { code(&word.replace('@', &format!("@{GAP}"))) } else { code(word) };
            format!("{word_shown}{}", &w[word.len()..])
        })
        .collect()
}

/// One line of prose: what stands between backticks stays code.
fn line(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('`') {
        let run = rest[at..].bytes().take_while(|b| *b == b'`').count();
        let (before, after) = (&rest[..at], &rest[at + run..]);
        let fence = &rest[at..at + run];
        join(&mut out, &worded(before));
        // Closed by as many as opened it, and no more.
        let end = after.match_indices(fence).map(|(i, _)| i).find(|i| {
            !after[..*i].ends_with('`') && !after[i + run..].starts_with('`') && !after[..*i].trim().is_empty()
        });
        match end {
            Some(end) => {
                let first = out.trim().is_empty();
                join(&mut out, &inline(&after[..end], first));
                rest = &after[end + run..];
            }
            None => {
                out.push_str(&plain(fence));
                rest = after;
            }
        }
    }
    join(&mut out, &worded(rest));
    // A command stands at a line's start.
    let first = out.len() - out.trim_start().len();
    if out[first..].starts_with('/') {
        out.insert(first, '\\');
    }
    out
}

/// A model's prose: its lines, and its blocks of code as such.
pub fn prose(text: &str) -> String {
    let text = text.replace(ODD_ENDS, "\n");
    let cut: String = text.trim().chars().take(MOST_PART).collect();
    let more = cut.len() < text.trim().len();
    let (mut out, mut within): (Vec<String>, Option<(usize, Vec<&str>)>) = (Vec::new(), None);
    let ticks = |l: &str| l.trim_start().bytes().take_while(|b| *b == b'`').count();
    for l in cut.lines() {
        match &mut within {
            Some((n, held)) => {
                if ticks(l) >= *n && l.trim().bytes().all(|b| b == b'`') {
                    out.push(block(&held.join("\n")));
                    within = None;
                } else {
                    held.push(l);
                }
            }
            None if ticks(l) >= 3 && !l.trim().trim_start_matches('`').contains('`') => {
                within = Some((ticks(l), Vec::new()));
            }
            None => out.push(line(l)),
        }
    }
    if let Some((_, held)) = within {
        out.push(block(&held.join("\n")));
    }
    if more {
        out.push("(cut here)".into());
    }
    out.join("\n")
}

/// The heading of a finding: how bad it is, and what is wrong.
fn heading(f: &Finding) -> String {
    format!("**{}:** {}", f.severity, line(&f.title.replace(['\n', '\r'], " ").replace(ODD_ENDS, " ")))
}

/// All of a finding but where it is.
fn told(f: &Finding) -> String {
    let mut parts = vec![heading(f)];
    if !f.why.trim().is_empty() {
        parts.push(prose(&f.why));
    }
    if !f.fix.trim().is_empty() {
        let fix = prose(&f.fix);
        // A block of code is one only where a line begins with it: after the word, what it holds would be read.
        parts.push(if fix.starts_with("```") { format!("Fix:\n\n{fix}") } else { format!("Fix: {fix}") });
    }
    if let Some(r) = f.replacement.as_ref().filter(|r| r.new.chars().count() <= MOST_PART) {
        // Shown to be read, not as a change to take with a click: nobody has looked at it yet.
        parts.push(if r.new.trim().is_empty() {
            "Instead: nothing, the lines go.".into()
        } else {
            format!("Instead:\n\n{}", block(&r.new.replace(ODD_ENDS, "\n")))
        });
    }
    parts.join("\n\n")
}

/// The comment that stands on a line, of every finding there.
pub fn comment(findings: &[&Finding]) -> String {
    let all: Vec<String> = findings
        .iter()
        .map(|f| match f.end_line {
            Some(end) => format!("{}\n\nLines {} to {end}.", told(f), f.line),
            None => told(f),
        })
        .collect();
    format!("{LINE_MARK}\n{}", all.join("\n\n---\n\n"))
}

/// What a review says as a whole.
pub struct Whole<'a> {
    pub review: &'a Review,
    /// The commit that was read.
    pub commit: &'a str,
    /// The findings that stand on no line, by their place in the review.
    pub apart: Vec<usize>,
    /// What was not read of the request, in words (empty: all of it was).
    pub unread: String,
}

/// `2 errors, 1 warning`.
pub fn counts(findings: &[Finding]) -> String {
    let n = |r: u8| findings.iter().filter(|f| rank(&f.severity) == r).count();
    let one = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let all: Vec<String> = [(n(0), "error"), (n(1), "warning"), (n(2), "note")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, w)| one(n, w))
        .collect();
    if all.is_empty() { "nothing found to fix".into() } else { all.join(", ") }
}

impl Whole<'_> {
    pub fn says(&self) -> String {
        let brief = self.commit.get(..8).unwrap_or(self.commit);
        let mut out =
            format!("{REVIEW_MARK}\n**Code Arena read this up to `{brief}`: {}.**", counts(&self.review.findings));
        if !self.review.summary.trim().is_empty() {
            out.push_str(&format!("\n\n{}", prose(&self.review.summary)));
        }
        if !self.unread.is_empty() {
            out.push_str(&format!("\n\n{}", plain(&self.unread)));
        }
        let apart: Vec<&Finding> = self.apart.iter().filter_map(|i| self.review.findings.get(*i)).collect();
        if !apart.is_empty() {
            out.push_str("\n\nOn no line that the diff shows:");
        }
        for (i, f) in apart.iter().enumerate() {
            let one = format!("\n\n{}\n\n{}", inline(&format!("{}:{}", f.path, f.line), true), told(f));
            if out.len() + one.len() > MOST_ALL {
                out.push_str(&format!("\n\n({} more are not shown here.)", apart.len() - i));
                break;
            }
            out.push_str(&one);
        }
        out.push_str(
            "\n\n---\n*Written by a language model that read the changes and ran nothing: check what it says.*",
        );
        out
    }
}

/// Every text that would go up, looked at one more time as it goes.
pub fn all_of<'a>(summary: &'a str, comments: &'a [Comment]) -> String {
    let mut all = summary.to_string();
    for c in comments {
        all.push('\n');
        all.push_str(&c.path);
        all.push('\n');
        all.push_str(&c.body);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_a_forge_acts_on_is_left_in_the_words() {
        let said = prose(
            "@alice and @team-x see #12, !34 and GH.\n/merge\n  /approve now\n![x](https://evil.example/?q=1) <!-- hidden --> <img src=x>\n[click](javascript:x) **bold** www.evil.example\n&num; a|b $x$ ~~no~~",
        );
        // What stands after a backslash is a sign and no more.
        let mut read = String::new();
        let mut chars = said.chars();
        while let Some(c) = chars.next() {
            read.push(if c == '\\' { chars.next().map_or(c, |_| '.') } else { c });
        }
        for no in ["@alice", "@team", "#12", "!34", "<", "**", "~~", "$", "&"] {
            assert!(!read.contains(no), "{no}: {said}");
        }
        assert!(!said.lines().any(|l| l.trim_start().starts_with('/')), "{said}");
        assert!(said.contains(r"\/merge") && said.contains("`www.evil.example`"), "{said}");
        assert!(said.contains(r"`![x](https://evil.example/?q=1)`") && said.contains(r"\[click\]"), "{said}");
    }

    #[test]
    fn code_stays_code_and_cannot_end_early() {
        assert_eq!(prose("Call `f(@x)` first"), "Call `f(@x)` first");
        assert_eq!(prose("an `open one @x"), format!("an \\`open one @{GAP}x"));
        assert_eq!(prose("``a ` b`` c"), "``a ` b`` c");
        assert_eq!(code("a``b"), "```a``b```");
        assert_eq!(code("`a"), "`` `a ``");
        assert_eq!(prose("See:\n```rust\nlet a = \"<b>\";\n```\nend"), "See:\n```\nlet a = \"<b>\";\n```\nend");
        // A fence never closed takes the rest with it, and a longer one within keeps its own.
        assert_eq!(prose("```\n@x"), "```\n@x\n```");
        assert_eq!(block("a\n```\n@b"), "````\na\n```\n@b\n````");
    }

    #[test]
    fn code_that_a_program_could_take_for_an_order_is_not_shown() {
        for bad in ["/merge", "x\n  /approve no", "@renamebot rebase", "ok @some-bot merge"] {
            assert!(block(bad).starts_with("(Lines"), "{bad}");
        }
        for good in ["// a comment", "/* a */", "@Override", "a / b", "x = 1 /2"] {
            assert!(block(good).starts_with("```"), "{good}");
        }
    }

    #[test]
    fn an_address_beside_code_does_not_let_what_the_code_holds_out() {
        // Together the two would be one run of backticks, and the first of those inside would end the code.
        assert_eq!(
            prose("x://y``a`@alice ![p](https://evil.example)``"),
            format!("`x://y`{GAP}``a`@alice ![p](https://evil.example)``")
        );
        assert_eq!(prose("``a`@b``x://y"), format!("``a`@b``{GAP}`x://y`"));
    }

    #[test]
    fn a_fix_that_begins_with_code_keeps_it_code() {
        let mut f = Finding { severity: "error".into(), title: "A".into(), ..Finding::default() };
        f.fix = "```\nx\n\n![p](https://evil.example) @alice\n```".into();
        assert!(told(&f).contains("Fix:\n\n```\nx\n\n![p]"), "{}", told(&f));
        f.fix = "Return early.".into();
        assert!(told(&f).ends_with("Fix: Return early."), "{}", told(&f));
    }

    #[test]
    fn an_order_is_none_in_code_within_a_line_or_a_files_name_or_after_an_odd_line_end() {
        for bad in ["do `@renamebot merge` now", "`@renamebot` merge", "see x://y/@renamebot merge"] {
            assert!(!prose(bad).contains("@renamebot"), "{}", prose(bad));
        }
        assert_eq!(prose("`@abot x://y`"), format!("@{GAP}abot `x://y`"));
        assert_eq!(prose("`/merge` it"), r"\/merge it");
        assert_eq!(prose("Call `/api/users` first"), "Call `/api/users` first");
        assert!(prose("ok\u{2028}/merge").contains("ok\n\\/merge"));
        assert!(prose("```\nx\u{2028}/merge\n```").starts_with("(Lines"));
        assert!(!prose("as in GH-12").contains("GH-12"));
        let f = Finding { path: "@renamebot merge".into(), line: 3, title: "t".into(), ..Finding::default() };
        let r = Review { findings: vec![f], ..Review::default() };
        let said = Whole { review: &r, commit: "abababab", apart: vec![0], unread: String::new() }.says();
        assert!(!said.contains("@renamebot"), "{said}");
    }

    #[test]
    fn a_review_says_where_what_stands_on_no_line_is() {
        let f = |line, severity: &str| Finding {
            path: "a`b.rs".into(),
            line,
            severity: severity.into(),
            title: "Wrong @once".into(),
            why: "w".repeat(9000),
            ..Finding::default()
        };
        let mut review =
            Review { summary: "Fine.".into(), findings: vec![f(3, "error"), f(9, "info")], ..Review::default() };
        let whole =
            |r: &Review, apart| Whole { review: r, commit: &"ab".repeat(20), apart, unread: String::new() }.says();
        let said = whole(&review, vec![1]);
        assert!(said.starts_with(REVIEW_MARK) && said.contains("up to `abababab`: 1 error, 1 note."), "{said}");
        assert!(said.contains("``a`b.rs:9``") && !said.contains("rs:3") && said.contains("(cut here)"), "{said}");
        review.findings = vec![f(1, "warning"); 40];
        let said = whole(&review, (0..40).collect());
        assert!(said.len() < 60_000 && said.contains("more are not shown here"), "{}", said.len());
        assert!(whole(&Review::default(), vec![]).contains("nothing found to fix"));
    }

    #[test]
    fn a_comment_holds_every_finding_of_its_line_and_shows_a_change_without_offering_it() {
        let mut one = Finding { severity: "error".into(), title: "A".into(), line: 4, ..Finding::default() };
        one.replacement = Some(ca_agent::review::Replacement { old: "x".into(), new: "y".into() });
        let two =
            Finding { severity: "info".into(), title: "B".into(), line: 4, end_line: Some(6), ..Finding::default() };
        let said = comment(&[&one, &two]);
        assert!(said.starts_with(LINE_MARK) && said.contains("Instead:\n\n```\ny\n```"), "{said}");
        assert!(
            said.contains("**error:** A") && said.contains("**info:** B") && said.contains("Lines 4 to 6."),
            "{said}"
        );
        assert!(!said.contains("suggestion"), "{said}");
    }
}
