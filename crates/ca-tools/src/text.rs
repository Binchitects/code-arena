//! Text as files hold it: UTF-8, or UTF-16 and UTF-32 by their byte-order mark (Windows PowerShell's `>` writes
//! UTF-16), and CRLF kept where a file has it.

use std::collections::HashSet;

/// How a file's text was stored, so it is written back the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
}

/// Why bytes are not text.
#[derive(Debug, PartialEq, Eq)]
pub enum NotText {
    Binary,
}

/// The bytes as text, and how they were stored.
pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), NotText> {
    let (enc, body) = match bytes {
        [0xFF, 0xFE, 0, 0, rest @ ..] => (Encoding::Utf32Le, rest),
        [0, 0, 0xFE, 0xFF, rest @ ..] => (Encoding::Utf32Be, rest),
        [0xEF, 0xBB, 0xBF, rest @ ..] => (Encoding::Utf8Bom, rest),
        [0xFF, 0xFE, rest @ ..] => (Encoding::Utf16Le, rest),
        [0xFE, 0xFF, rest @ ..] => (Encoding::Utf16Be, rest),
        _ => (Encoding::Utf8, bytes),
    };
    let text = match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            if body.contains(&0) {
                return Err(NotText::Binary);
            }
            String::from_utf8(body.to_vec()).map_err(|_| NotText::Binary)?
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if enc == Encoding::Utf16Le {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect();
            String::from_utf16(&units).map_err(|_| NotText::Binary)?
        }
        Encoding::Utf32Le | Encoding::Utf32Be => body
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let n = if enc == Encoding::Utf32Le {
                    u32::from_le_bytes([c[0], c[1], c[2], c[3]])
                } else {
                    u32::from_be_bytes([c[0], c[1], c[2], c[3]])
                };
                char::from_u32(n).ok_or(NotText::Binary)
            })
            .collect::<Result<String, _>>()?,
    };
    Ok((text, enc))
}

/// The text in its encoding, with its mark.
pub fn encode(text: &str, enc: Encoding) -> Vec<u8> {
    match enc {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        Encoding::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect(),
        Encoding::Utf32Le => {
            [0xFF, 0xFE, 0, 0].into_iter().chain(text.chars().flat_map(|c| (c as u32).to_le_bytes())).collect()
        }
        Encoding::Utf32Be => {
            [0, 0, 0xFE, 0xFF].into_iter().chain(text.chars().flat_map(|c| (c as u32).to_be_bytes())).collect()
        }
    }
}

/// Whether the text's lines end with CRLF (most of them do).
pub fn uses_crlf(text: &str) -> bool {
    let crlf = text.matches("\r\n").count();
    crlf > 0 && crlf * 2 >= text.matches('\n').count()
}

/// `\n` as `\r\n`, for a file that uses CRLF; one that has it already stays.
pub fn to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Words that mark a line worth showing when the middle of an output is cut.
const ERROR_WORDS: &[&str] = &["error", "failed", "failure", "exception", "traceback", "panicked", "fatal"];

/// The lines that look like errors, with their numbers (the first line's is `first`), within about `budget`
/// characters: what an output cut or shown in part still tells of the part left out.
pub fn error_lines<'a>(lines: impl Iterator<Item = &'a str>, first: usize, budget: usize) -> Vec<String> {
    let mut flagged = Vec::new();
    let mut used = 0;
    for (i, line) in lines.enumerate() {
        let lower = line.to_ascii_lowercase();
        if ERROR_WORDS.iter().any(|w| lower.contains(w)) {
            let shown: String = line.chars().take(300).collect();
            used += shown.len() + 10;
            if used > budget {
                break;
            }
            flagged.push(format!("{:>6}: {shown}", first + i));
        }
    }
    flagged
}

/// The most lines after a failure's line searched for what belongs to it (a jest failure's `at` line follows its
/// code frame), and the most of them taken.
const DETAIL_SCAN: usize = 20;
const DETAIL_MOST: usize = 4;

/// A line a test runner or a compiler writes to name a failure.
fn failure_marker(line: &str) -> bool {
    let trimmed = line.trim_start();
    ["FAIL ", "FAIL\t", "FAIL:", "FAILED ", "ERROR: ", "E   ", "error[", "error: "].iter().any(|s| line.starts_with(s))
        || trimmed.starts_with("--- FAIL:")
        || trimmed.starts_with("● ")
        || (line.starts_with("---- ") && line.ends_with(" stdout ----"))
        || line.ends_with(" ... FAILED")
        || line.contains("panicked at")
}

/// A line after a failure's that says what was compared, or where.
fn failure_detail(line: &str) -> bool {
    let trimmed = line.trim_start();
    ["left:", "right:", "assertion", "Expected", "Received", "--> ", "AssertionError", "File \"", "at "]
        .iter()
        .any(|s| trimmed.starts_with(s))
}

/// Whether a line starts or ends a Go test's part of the output.
fn go_boundary(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("=== ") || trimmed.starts_with("--- ")
}

/// How early a failure's line is listed: every failure's name and message, then their places, then what else
/// belongs to them. A long output's first failure so leaves room for the others'.
const MESSAGE: u8 = 0;
const PLACE: u8 = 1;
const MORE: u8 = 2;
const NOT_A_FAILURES: u8 = 3;

/// Whether a line is one of pytest's `E` lines, a blank one too.
fn pytest_explains(line: &str) -> bool {
    line == "E" || line.starts_with("E ")
}

/// A pytest failure's closing line: `path.py:12: AssertionError`.
fn pytest_place(line: &str) -> bool {
    line.rsplit_once(": ").is_some_and(|(place, name)| {
        name.starts_with(|c: char| c.is_ascii_uppercase())
            && !name.contains(' ')
            && place.rsplit_once(':').is_some_and(|(file, n)| file.ends_with(".py") && n.parse::<u32>().is_ok())
    })
}

fn traceback_header(line: &str) -> bool {
    line.trim_start().starts_with("Traceback (most recent call last)")
}

/// The lines after a failure's Python traceback is headed at `header`, however many its frames: the exception that
/// closes it, the last frame that is not a library's, and the innermost few. A chained exception's follows.
fn traceback(lines: &[&str], mut header: usize, rank: &mut [u8]) {
    let indent = |line: &str| line.len() - line.trim_start().len();
    loop {
        let mut frames = Vec::new();
        let mut end = header + 1;
        while end < lines.len() && (lines[end].trim().is_empty() || indent(lines[end]) > indent(lines[header])) {
            if lines[end].trim_start().starts_with("File \"") {
                frames.push(end);
            }
            end += 1;
        }
        let own = |&&j: &&usize| {
            !["site-packages", "dist-packages", "/lib/python", "\\Lib\\", "<frozen"]
                .iter()
                .any(|s| lines[j].contains(s))
        };
        if let Some(&place) = frames.iter().rev().find(own).or(frames.last()) {
            rank[place] = rank[place].min(PLACE);
        }
        for &j in frames.iter().rev().take(DETAIL_MOST - 1) {
            rank[j] = rank[j].min(MORE);
        }
        if end == lines.len() {
            return;
        }
        rank[end] = MESSAGE;
        // "During handling of the above exception, another exception occurred:" stands between the two.
        // The next failure's traceback is its own, and is walked from its marker.
        let mut near = (end + 1..lines.len()).take(6).take_while(|&j| !failure_marker(lines[j]));
        match near.find(|&j| traceback_header(lines[j])) {
            Some(next) => header = next,
            None => return,
        }
    }
}

/// The `file_test.go:` lines of Go tests that failed, found by the name `go test -v` says they run under: a
/// subtest's come long before its `--- FAIL:` line. The last few of each stretch are its failure's.
fn go_failed(lines: &[&str], rank: &mut [u8]) {
    let failed: HashSet<&str> =
        lines.iter().filter_map(|l| l.trim_start().strip_prefix("--- FAIL: ")?.split_whitespace().next()).collect();
    let mut own = Vec::new();
    let mut running = false;
    // The empty line after the last ends its stretch.
    for (i, line) in lines.iter().copied().chain([""]).enumerate() {
        if go_boundary(line) || i == lines.len() {
            for &j in own.iter().rev().take(DETAIL_MOST) {
                rank[j] = MESSAGE;
            }
            own.clear();
            let name = line.trim_start().strip_prefix("=== ").and_then(|l| l.split_whitespace().nth(1));
            running = name.is_some_and(|n| failed.contains(n));
        } else if running && line.contains("_test.go:") {
            own.push(i);
        }
    }
}

/// A line that says a test passed: it often has an error word in the test's name.
fn reports_pass(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.ends_with("... ok") || trimmed.starts_with("--- PASS:") || (line.contains("::") && line.contains(" PASSED"))
}

/// A line of [`command_error_lines`] without its number, for a sentence.
pub fn without_number(line: &str) -> &str {
    match line.split_once(": ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest.trim(),
        _ => line.trim(),
    }
}

/// [`error_lines`] for a command's output: the lines that name a failure and say what it compared and where come
/// first, within `budget`, then the other lines that look like errors, without those that report a pass. They are
/// listed in the output's order.
pub fn command_error_lines<'a>(lines: impl Iterator<Item = &'a str>, first: usize, budget: usize) -> Vec<String> {
    let lines: Vec<&str> = lines.collect();
    let mut rank = vec![NOT_A_FAILURES; lines.len()];
    for (i, line) in lines.iter().enumerate() {
        if pytest_place(line) {
            rank[i] = rank[i].min(PLACE);
        }
        if !failure_marker(line) {
            continue;
        }
        // Of pytest's `E` lines in a row the first is the message; a long diff follows it.
        if pytest_explains(line) && i > 0 && pytest_explains(lines[i - 1]) {
            rank[i] = rank[i].min(MORE);
            continue;
        }
        rank[i] = MESSAGE;
        // A panic's message is on the next line, where its own ends with the place.
        if line.contains("panicked at") && line.ends_with(':') && i + 1 < lines.len() {
            rank[i + 1] = MESSAGE;
        }
        let mut taken = 0;
        let mut placed = false;
        for (j, after) in lines.iter().enumerate().skip(i + 1).take(DETAIL_SCAN) {
            if taken == DETAIL_MOST || failure_marker(after) {
                break;
            }
            if traceback_header(after) {
                traceback(&lines, j, &mut rank);
                break;
            }
            if rank[j] == NOT_A_FAILURES && failure_detail(after) {
                let place = ["--> ", "File \"", "at "].iter().any(|s| after.trim_start().starts_with(s));
                rank[j] = match (place, placed) {
                    (false, _) => MESSAGE,
                    (true, false) => PLACE,
                    (true, true) => MORE,
                };
                placed |= place;
                taken += 1;
            }
        }
        // Go names the file and line before `--- FAIL:` with -v, after it without. Only a failed test's lines
        // count: with -v, tests that pass log lines of the same shape.
        if line.trim_start().starts_with("--- FAIL:") {
            let own = |j: &usize| lines[*j].contains("_test.go:");
            // Where a `===` line is what stands before, it says whose these are: see `go_failed`.
            let start = (0..i).rev().take(DETAIL_SCAN).find(|&j| go_boundary(lines[j]));
            let named = start.is_some_and(|j| lines[j].trim_start().starts_with("=== "));
            let before = (0..i).rev().take(DETAIL_SCAN).take_while(|&j| !named && !go_boundary(lines[j])).filter(own);
            let after = (i + 1..lines.len()).take(DETAIL_SCAN).take_while(|&j| !go_boundary(lines[j])).filter(own);
            for j in before.take(DETAIL_MOST).chain(after.take(DETAIL_MOST)) {
                rank[j] = MESSAGE;
            }
        }
    }
    go_failed(&lines, &mut rank);
    let failures =
        (MESSAGE..NOT_A_FAILURES).flat_map(|r| (0..lines.len()).filter(|&i| rank[i] == r).collect::<Vec<_>>());
    let others = (0..lines.len()).filter(|&i| {
        let lower = lines[i].to_ascii_lowercase();
        rank[i] == NOT_A_FAILURES && !reports_pass(lines[i]) && ERROR_WORDS.iter().any(|w| lower.contains(w))
    });
    let mut listed = Vec::new();
    let mut used = 0;
    for i in failures.chain(others) {
        let shown: String = lines[i].chars().take(300).collect();
        used += shown.len() + 10;
        if used > budget {
            break;
        }
        listed.push((i, shown));
    }
    listed.sort_unstable_by_key(|&(i, _)| i);
    listed.into_iter().map(|(i, shown)| format!("{:>6}: {shown}", first + i)).collect()
}

/// An output past `max` characters, cut in the middle: its start and its end, and the lines of the cut part that
/// look like errors, with their numbers.
pub fn cut_middle(text: &str, max: usize) -> String {
    cut_listing(text, max, |lines, first, budget| error_lines(lines.into_iter(), first, budget))
}

/// [`cut_middle`] for a command's output: the cut part's lines are listed as [`command_error_lines`] lists them.
pub fn cut_command(text: &str, max: usize) -> String {
    cut_listing(text, max, |lines, first, budget| command_error_lines(lines.into_iter(), first, budget))
}

fn cut_listing(text: &str, max: usize, list: fn(Vec<&str>, usize, usize) -> Vec<String>) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head_n = max * 2 / 5;
    let tail_n = max * 2 / 5;
    let head: String = text.chars().take(head_n).collect();
    let tail: String = text.chars().skip(count - tail_n).collect();
    let head_lines = head.matches('\n').count();
    let middle: String = text.chars().skip(head_n).take(count - head_n - tail_n).collect();
    let flagged = list(middle.lines().collect(), head_lines + 1, max / 5);
    let mut out = head;
    out.push_str(&format!("\n… {} characters cut from the middle …\n", count - head_n - tail_n));
    if !flagged.is_empty() {
        out.push_str("Lines in the cut part that look like errors:\n");
        out.push_str(&flagged.join("\n"));
        out.push_str("\n…\n");
    }
    out.push_str(&tail);
    out
}

/// Whether a file is one that holds secrets, by its name: an environment file (not an example of one), a private
/// key, a key store, or a file where a program keeps a sign-in. Narrower than the code index's list on purpose:
/// reading one asks the person, so source files named after secrets are not on it. The path is read as the system
/// opens it: past a trailing `/`, `/.` or `x/..`, and past the dots, spaces and stream names Windows ignores.
pub fn holds_secrets(path: &str) -> bool {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let file = parts.last().map(|f| f.trim_end_matches(['.', ' ']).to_lowercase()).unwrap_or_default();
    secret_file(&file) || file.split_once(':').is_some_and(|(f, _)| secret_file(f.trim_end_matches(['.', ' '])))
}

fn secret_file(file: &str) -> bool {
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    if file == ".env" || file.starts_with(".env.") || ext == "env" {
        // The word is the extension or the last part of the name before it: `distribution.env` is no example.
        let last = stem.rsplit(['.', '-', '_']).next().unwrap_or(stem);
        return !["example", "sample", "template", "dist", "defaults", "tpl"].iter().any(|w| ext == *w || last == *w);
    }
    if ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|k| file.starts_with(k)) {
        return matches!(ext, "" | "bak" | "old" | "orig" | "pem" | "key");
    }
    matches!(file, ".netrc" | "_netrc" | ".pgpass" | ".pypirc" | ".git-credentials")
        || matches!(ext, "pem" | "key" | "p12" | "pfx" | "keystore" | "jks" | "kdbx")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_encoding() {
        let text = "héllo\r\nwörld ✓\r\n";
        for enc in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Utf32Le,
            Encoding::Utf32Be,
        ] {
            let bytes = encode(text, enc);
            assert_eq!(decode(&bytes).expect("text"), (text.to_string(), enc), "{enc:?}");
        }
    }

    #[test]
    fn binary_is_not_text() {
        assert_eq!(decode(b"\x7fELF\0\0\x01").expect_err("binary"), NotText::Binary);
        assert_eq!(decode(&[0xC3, 0x28]).expect_err("bad utf-8"), NotText::Binary);
    }

    #[test]
    fn line_endings() {
        assert!(uses_crlf("a\r\nb\r\n"));
        assert!(!uses_crlf("a\nb\n"));
        assert_eq!(to_crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }

    #[test]
    fn the_middle_is_cut_and_its_errors_listed() {
        let mut text = String::new();
        for i in 0..2000 {
            text.push_str(&format!("line {i}\n"));
            if i == 1000 {
                text.push_str("error[E0308]: mismatched types\n");
            }
        }
        let cut = cut_middle(&text, 2000);
        assert!(cut.len() < 2600, "{}", cut.len());
        assert!(cut.starts_with("line 0\n"));
        assert!(cut.trim_end().ends_with("line 1999"));
        assert!(cut.contains("error[E0308]: mismatched types"));
        assert!(cut.contains("characters cut from the middle"));
    }

    /// The numbers a list of error lines names.
    fn numbers(listed: &[String]) -> Vec<usize> {
        listed.iter().map(|l| l.split_once(':').expect("numbered").0.trim().parse().expect("number")).collect()
    }

    /// The lines of `output`, past noise whose names have error words, as a command's list has them within
    /// `budget`: all of `wanted` are listed, and the plain list of error words misses at least one.
    fn lists(output: &str, wanted: &[&str], budget: usize) -> Vec<String> {
        let text = format!("{}{output}", "test parse_error ... ok\n".repeat(100));
        let listed = command_error_lines(text.lines(), 1, budget);
        for w in wanted {
            assert!(listed.iter().any(|l| l.ends_with(w)), "{w:?} not in {listed:#?}");
        }
        let plain = error_lines(text.lines(), 1, budget);
        assert!(wanted.iter().any(|w| !plain.iter().any(|l| l.ends_with(w))), "{plain:#?}");
        assert!(listed.iter().all(|l| !l.ends_with("... ok")), "{listed:#?}");
        assert!(numbers(&listed).windows(2).all(|w| w[0] < w[1]), "{listed:#?}");
        listed
    }

    #[test]
    fn a_cargo_failure_is_listed_with_what_it_compared_and_where() {
        let out = "test t ... FAILED\n\nfailures:\n\n---- t stdout ----\n\nthread 't' panicked at src/lib.rs:5:9:\nassertion `left == right` failed\n  left: 1\n right: 2\nnote: run with `RUST_BACKTRACE=1`\n";
        let listed = lists(
            out,
            &[
                "test t ... FAILED",
                "---- t stdout ----",
                "thread 't' panicked at src/lib.rs:5:9:",
                "assertion `left == right` failed",
                "  left: 1",
                " right: 2",
            ],
            800,
        );
        // And the "failures:" heading, which has an error word.
        assert_eq!(listed.len(), 7, "{listed:#?}");
        // A panic message of the panic's own words, and an older form with it all on one line.
        lists("thread 'u' panicked at src/lib.rs:7:5:\nboom\n", &["boom"], 800);
        let old = command_error_lines("thread 'u' panicked at 'boom', src/lib.rs:7:5\nnext\n".lines(), 1, 800);
        assert_eq!(numbers(&old), [1]);
    }

    #[test]
    fn a_pytest_failure_is_listed_with_its_assertion_and_place() {
        let out = "    def test_t():\n>       assert 1 == 2\nE       assert 1 == 2\n\na.py:5: AssertionError\nFAILED a.py::test_t - assert 1 == 2\n";
        lists(out, &["E       assert 1 == 2", "a.py:5: AssertionError", "FAILED a.py::test_t - assert 1 == 2"], 800);
    }

    #[test]
    fn a_unittest_failure_is_listed_with_its_assertion_and_place() {
        let out = "FAIL: test_x (t.T.test_x)\n----------------------------------------------------------------------\nTraceback (most recent call last):\n  File \"/w/t.py\", line 5, in test_x\n    self.assertEqual(1, 2)\nAssertionError: 1 != 2\n";
        lists(
            out,
            &["FAIL: test_x (t.T.test_x)", "  File \"/w/t.py\", line 5, in test_x", "AssertionError: 1 != 2"],
            800,
        );
    }

    #[test]
    fn a_jest_failure_is_listed_with_its_values_and_place_past_its_code_frame() {
        let out = "FAIL ./a.test.js\n  ● adds\n\n    expect(received).toBe(expected) // Object.is equality\n\n    Expected: 3\n    Received: 2\n\n      2 |\n      3 | test('adds', () => {\n    > 4 |   expect(sum(1, 1)).toBe(3);\n        |                     ^\n      5 | });\n      6 |\n\n      at Object.toBe (a.test.js:4:21)\n";
        lists(
            out,
            &[
                "FAIL ./a.test.js",
                "  ● adds",
                "    Expected: 3",
                "    Received: 2",
                "      at Object.toBe (a.test.js:4:21)",
            ],
            800,
        );
    }

    #[test]
    fn a_go_failure_is_listed_with_its_message_with_and_without_v() {
        let verbose = "=== RUN   TestX\n    x_test.go:12: got 1 want 2\n--- FAIL: TestX (0.00s)\n";
        lists(verbose, &["    x_test.go:12: got 1 want 2", "--- FAIL: TestX (0.00s)"], 800);
        let plain = "--- FAIL: TestX (0.00s)\n    x_test.go:12: got 1 want 2\nFAIL\texample.com/x\t0.002s\n";
        lists(
            plain,
            &["--- FAIL: TestX (0.00s)", "    x_test.go:12: got 1 want 2", "FAIL\texample.com/x\t0.002s"],
            800,
        );
        // What tests that pass log does not use up the budget.
        let logged: String = (0..300)
            .map(|i| format!("=== RUN   TestOk{i}\n    ok_test.go:9: setup\n--- PASS: TestOk{i} (0.00s)\n"))
            .collect();
        let listed = command_error_lines(format!("{logged}{verbose}").lines(), 1, 200);
        assert_eq!(numbers(&listed), [902, 903], "{listed:#?}");
    }

    /// All of `wanted` are in a command's list of `output` within 800 characters.
    fn has(output: &str, wanted: &[String]) -> Vec<String> {
        let listed = command_error_lines(output.lines(), 1, 800);
        for w in wanted {
            assert!(listed.iter().any(|l| l.ends_with(w.as_str())), "{w:?} not in {listed:#?}");
        }
        assert!(numbers(&listed).windows(2).all(|w| w[0] < w[1]), "{listed:#?}");
        listed
    }

    #[test]
    fn each_python_traceback_is_listed_with_its_exception_and_own_frame_however_long() {
        let library: String = (0..12)
            .map(|i| format!("  File \"/v/site-packages/django/test/client.py\", line {i}, in call\n    go()\n"))
            .collect();
        for kind in ["KeyError", "AssertionError", "app.Gone"] {
            let out: String = (0..4)
                .map(|n| {
                    format!(
                        "ERROR: test_{n} (a.T.test_{n})\n{}\nTraceback (most recent call last):\n  File \"/w/t.py\", line 3, in test_{n}\n    get()\n{library}  File \"/w/app/views.py\", line {n}, in view\n    d[k]\n  File \"/v/site-packages/d/q.py\", line 9, in get\n    raise\n{kind}: 'key{n}'\n\n",
                        "-".repeat(70)
                    )
                })
                .collect();
            let wanted: Vec<String> = (0..4)
                .flat_map(|n| {
                    [
                        format!("ERROR: test_{n} (a.T.test_{n})"),
                        format!("  File \"/w/app/views.py\", line {n}, in view"),
                        format!("{kind}: 'key{n}'"),
                    ]
                })
                .collect();
            has(&out, &wanted);
        }
        // A chained exception: the one raised last is listed too.
        let chained = "ERROR: test_c (a.T.test_c)\nTraceback (most recent call last):\n  File \"/w/a.py\", line 1, in f\n    g()\nKeyError: 'k'\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"/w/b.py\", line 2, in h\n    i()\napp.Gone: lost\n";
        has(chained, &["KeyError: 'k'".into(), "app.Gone: lost".into(), "  File \"/w/b.py\", line 2, in h".into()]);
    }

    #[test]
    fn a_long_pytest_diff_leaves_room_for_every_failures_assertion_and_place() {
        let out: String = (0..3)
            .map(|n| {
                let diff: String = (0..30).map(|j| format!("E         'field_{j}': {j},\n")).collect();
                format!("E       AssertionError: assert d{n} == e{n}\n{diff}E\n{diff}\ntests/test_a.py:2{n}: AssertionError\n")
            })
            .collect();
        let wanted: Vec<String> = (0..3)
            .flat_map(|n| {
                [
                    format!("E       AssertionError: assert d{n} == e{n}"),
                    format!("tests/test_a.py:2{n}: AssertionError"),
                ]
            })
            .collect();
        has(&out, &wanted);
    }

    #[test]
    fn a_go_subtests_message_is_listed_and_a_passing_ones_is_not() {
        let out = "=== RUN   TestX\n=== RUN   TestX/a\n    x_test.go:12: got 1 want 2\n=== RUN   TestX/b\n    x_test.go:20: fine\n--- FAIL: TestX (0.00s)\n    --- FAIL: TestX/a (0.00s)\n    --- PASS: TestX/b (0.00s)\n";
        let listed = has(out, &["    x_test.go:12: got 1 want 2".into()]);
        assert!(listed.iter().all(|l| !l.ends_with("fine")), "{listed:#?}");
        // Parallel tests continue under their names.
        let parallel = "=== CONT  TestP\n    p_test.go:5: bad\n=== CONT  TestQ\n    q_test.go:6: fine\n--- PASS: TestQ (0.00s)\n--- FAIL: TestP (0.00s)\n";
        let listed = has(parallel, &["    p_test.go:5: bad".into()]);
        assert!(listed.iter().all(|l| !l.ends_with("fine")), "{listed:#?}");
        // The line that started the test is not in the part listed.
        has("    x_test.go:12: got 1\n--- FAIL: TestX (0.00s)\n", &["    x_test.go:12: got 1".into()]);
    }

    #[test]
    fn a_compile_error_is_listed_with_its_place() {
        let out = "error[E0308]: mismatched types\n --> src/lib.rs:2:5\n";
        lists(out, &["error[E0308]: mismatched types", " --> src/lib.rs:2:5"], 800);
    }

    #[test]
    fn a_commands_failures_come_before_other_error_lines_within_the_budget() {
        let mut text: String = (0..500).map(|i| format!("warning {i}: an error was handled\n")).collect();
        text.push_str("--- FAIL: TestX (0.00s)\n");
        text.push_str(&"tests/a.py::test_error PASSED\n  --- PASS: TestError (0.00s)\n".repeat(50));
        let listed = command_error_lines(text.lines(), 10, 300);
        assert_eq!(numbers(&listed).last(), Some(&510), "{listed:#?}");
        assert!(listed.iter().all(|l| !l.contains("PASS")), "{listed:#?}");
        assert!(listed.len() > 1 && listed.iter().map(|l| l.len() + 2).sum::<usize>() <= 300, "{listed:#?}");
    }

    #[test]
    fn with_no_failure_named_a_commands_list_is_the_error_words_list() {
        let text: String =
            (0..50).map(|i| format!("ok {i}\nfatal: x{i}\nan Exception occurred\nsome errors\n")).collect();
        for budget in [0, 20, 300, 100_000] {
            assert_eq!(command_error_lines(text.lines(), 3, budget), error_lines(text.lines(), 3, budget), "{budget}");
        }
    }
}
