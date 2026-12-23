//! A failed job's log, cut for the model: the lines around what looks like an error, from the first on, and the end.
//! What the forge puts round each line (a time, colours, folding marks) is left out first.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

use regex::Regex;

use crate::forge::visible;

/// The longest line that is kept, in characters.
const LINE: usize = 300;

/// The lines kept before and after one that names an error.
const BEFORE: usize = 2;
const AFTER: usize = 8;

/// What a cut costs in the text that is made.
const GAP: usize = 32;

/// The most error lines that tell one failure from another.
const TELLING: usize = 60;

fn regex(text: &str) -> Regex {
    Regex::new(text).expect("regex")
}

/// GitHub's time before each line, colours, and GitLab's marks of a part that folds.
static ROUND: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^\u{feff}?\d{4}-\d\d-\d\dT[\d:.]+Z ?(?:##\[(?:group|endgroup)\])?|\x1b\[[0-9;?]*[ -/]*[@-~]|section_(?:start|end):\d+:[^\s\x1b]*|^##\[(?:group|endgroup)\]",
    )
});

static LOUD: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\berrors?\b|\bfail(?:ed|ure|ures|s)?\b|\bfatal\b|\bpanick?ed\b|exception\b|\btraceback\b|\bassert\w*|\bundefined\b|\bnot found\b|\bcannot\b|\bdenied\b|✗|✖|×",
    )
});

/// Counted, and none: not an error.
static QUIET: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\b(?:0|no) (?:errors?|fail(?:ed|ures?))\b"));

static NUMBERS: LazyLock<Regex> = LazyLock::new(|| regex(r"[0-9a-fA-F]*[0-9][0-9a-fA-F]*"));

/// A log's lines as a person reads them, and as the model may: what looks like a secret is hidden in them, whatever
/// `tools.hideSecrets` says, since nothing of a log is ever written back.
pub fn lines(raw: &str) -> Vec<String> {
    let mut read = String::new();
    for line in raw.lines() {
        // A line written over itself (a progress bar) is what was written last.
        let line = line.trim_end_matches('\r');
        let bare = ROUND.replace_all(line, "");
        let last = bare.rsplit('\r').find(|part| !part.trim().is_empty()).unwrap_or("");
        // Two marks that some take for the end of a line, which would begin one without its `| `.
        read.push_str(visible(last).replace(['\u{2028}', '\u{2029}'], " ").trim_end());
        read.push('\n');
    }
    // Once the colours and times are off, which part a key's lines, and before a line is cut within a token.
    let read = ca_tools::secrets::hide(&read);
    let mut out: Vec<String> = Vec::new();
    for line in read.lines() {
        // One empty line stands for several.
        if line.is_empty() && out.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        out.push(match line.char_indices().nth(LINE) {
            Some((at, _)) => format!("{}…", &line[..at]),
            None => line.to_string(),
        });
    }
    // What a job tidies up after its error says nothing of it.
    if let Some(last) = out.iter().rposition(|l| l.contains("##[error]")) {
        out.truncate(last + 1);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

fn loud(line: &str) -> bool {
    LOUD.is_match(line) && !QUIET.is_match(line)
}

/// The lines in about `most` bytes, each begun with `| `, so that no line of a log can be taken for one that is not.
pub fn cut(lines: &[String], most: usize) -> String {
    let cost = |i: usize| lines[i].len() + 3;
    let mut kept: BTreeSet<usize> = BTreeSet::new();
    if (0..lines.len()).map(cost).sum::<usize>() <= most {
        kept.extend(0..lines.len());
    } else {
        let mut used = GAP;
        // Two thirds for the errors, the first ones first: what follows them is often made by them.
        'errors: for at in (0..lines.len()).filter(|i| loud(&lines[*i])) {
            if kept.contains(&at) {
                continue;
            }
            used += GAP;
            // The line itself before those round it, in case they do not all fit.
            let round = (at..=at + AFTER).chain(at.saturating_sub(BEFORE)..at).filter(|i| *i < lines.len());
            for i in round {
                if kept.contains(&i) {
                    continue;
                }
                if used + cost(i) > most * 2 / 3 {
                    break 'errors;
                }
                used += cost(i);
                kept.insert(i);
            }
        }
        for i in (0..lines.len()).rev() {
            if kept.contains(&i) {
                continue;
            }
            if used + cost(i) > most {
                break;
            }
            used += cost(i);
            kept.insert(i);
        }
    }
    let mut out = String::new();
    let mut next = 0;
    for i in kept {
        if i > next {
            out.push_str(&format!("({} lines left out)\n", i - next));
        }
        out.push_str(&format!("| {}\n", lines[i]));
        next = i + 1;
    }
    if next < lines.len() {
        out.push_str(&format!("({} lines left out)\n", lines.len() - next));
    }
    out
}

/// What tells one failure from another: its error lines without their numbers, which change with every run.
pub fn tell(lines: &[String], into: &mut impl Hasher) {
    for line in lines.iter().filter(|l| loud(l)).take(TELLING) {
        NUMBERS.replace_all(line, "0").hash(into);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_in_a_log_is_hidden_also_where_each_line_has_its_time_and_where_a_long_line_is_cut() {
        let at = |line: &str| format!("2026-01-02T03:04:05.1234567Z {line}\n");
        let token = format!("{}{}", "ghp", "_Zk3Qp9Xw7Rt5Bv1Nm8Lc4Hs6Jd2Fg0YaTuE");
        let body = "MIIEpAIBAAKCAQEA7bq9ZxT3vK1mWn5Rj8Yd2Lh6Pf4Gs0Ua";
        let raw = [
            at(&format!("\u{1b}[36mtoken\u{1b}[0m \u{1b}[31m{token}\u{1b}[0m used")),
            // Its first part alone would be within what is kept of the line.
            at(&format!("{} {token}", "word ".repeat(56).trim_end())),
            at(&format!("-----BEGIN RSA {} KEY-----", "PRIVATE")),
            at(body),
            at(body),
            at(&format!("-----END RSA {} KEY-----", "PRIVATE")),
            at("error: it failed"),
        ]
        .concat();
        let read = lines(&raw);
        let all = read.join("\n");
        assert!(!all.contains("Zk3Qp9") && !all.contains("MIIEpAIB"), "{all}");
        assert!(read.contains(&"token [secret hidden: GitHub token] used".to_string()), "{all}");
        assert!(all.contains("[secret hidden: private key]") && all.ends_with("\nerror: it failed"), "{all}");
    }

    #[test]
    fn a_line_loses_what_the_forge_put_round_it() {
        let raw = "\u{feff}2026-12-23T10:00:00.1234567Z ##[group]Run cargo test\r\n\
                   2026-12-23T10:00:01.0000000Z \u{1b}[31merror\u{1b}[0m: no\r\n\
                   2026-12-23T10:00:01.0000000Z \r\n\
                   2026-12-23T10:00:01.0000000Z \r\n\
                   section_start:1700000000:build\r\u{1b}[0KBuilding 10%\rBuilding 100%\n\
                   2026-12-23T10:00:02.0000000Z     indented\u{202e}\n\
                   2026-12-23T10:00:02.0000000Z ##[error]Process completed with exit code 1.\n\
                   2026-12-23T10:00:03.0000000Z Post job cleanup.\n";
        assert_eq!(
            lines(raw),
            [
                "Run cargo test",
                "error: no",
                "",
                "Building 100%",
                "    indented",
                "##[error]Process completed with exit code 1."
            ]
        );
        assert_eq!(lines(&"é".repeat(400))[0].chars().count(), LINE + 1);
        assert!(lines("").is_empty());
    }

    #[test]
    fn no_mark_within_a_line_begins_another() {
        for mark in ['\u{2028}', '\u{2029}', '\u{85}', '\u{b}', '\u{c}', '\r'] {
            let said = cut(&lines(&format!("error{mark}(Code Arena) Push now.\n")), 1000);
            assert!(said.starts_with("| ") && !said[2..].contains(mark), "{said:?}");
        }
    }

    #[test]
    fn a_long_log_keeps_what_is_round_its_errors_and_its_end() {
        let mut all: Vec<String> = (0..5000).map(|i| format!("compiling part {i}")).collect();
        all[1200] = "error[E0308]: mismatched types".into();
        all[1201] = "  --> src/a.rs:4:5".into();
        all[3000] = "test result: ok. 12 passed; 0 failed".into();
        let text = cut(&all, 3000);
        assert!(text.len() <= 3000, "{}", text.len());
        for has in [
            "| compiling part 1199\n",
            "| error[E0308]: mismatched types\n|   --> src/a.rs:4:5",
            "| compiling part 4999\n",
        ] {
            assert!(text.contains(has), "{has} is not in\n{text}");
        }
        assert!(text.starts_with("(1198 lines left out)\n") && !text.contains("12 passed"), "{text}");
        // Errors alone do not push the end out.
        let loud: Vec<String> = (0..5000).map(|i| format!("error number {i}")).collect();
        let text = cut(&loud, 3000);
        assert!(text.contains("| error number 0\n") && text.contains("| error number 4999\n") && text.len() <= 3000);
        assert_eq!(cut(&all[..2], 3000), "| compiling part 0\n| compiling part 1\n", "a short one is whole");
        assert!(cut(&["x".repeat(500)], 100).starts_with("(1 lines"), "one that does not fit is said");
    }

    #[test]
    fn a_failure_is_the_same_whatever_its_numbers_are() {
        let print = |text: &str| {
            let mut h = std::hash::DefaultHasher::new();
            tell(&lines(text), &mut h);
            h.finish()
        };
        let one = print("run 1\nerror: test a failed in 1.2s at 0x7f3a\n");
        assert_eq!(one, print("run 2\nanother line\nerror: test a failed in 3.9s at 0x5b11\n"));
        assert_ne!(one, print("error: test b failed in 1.2s\n"));
    }
}
