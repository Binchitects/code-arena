//! The tests that failed in what a test run gave: each by its name, with what it said and where. It reads what the
//! outline's parser of test reports reads (cargo, go, pytest, TAP, JUnit), and beside those the words of unittest,
//! jest, vitest, `dotnet test`, Maven and Gradle, which say the message and the place on lines of their own.

use std::sync::LazyLock;

use regex::Regex;

use super::{MOST_FAILURES, Tests};

/// A test that failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    /// As its runner names it.
    pub name: String,
    pub message: String,
    /// Where, when it is said: the file as the runner names it, and the line.
    pub file: String,
    pub line: usize,
}

/// The lines after a failure's head that are looked at for its message and place.
const NEAR: usize = 60;
const MESSAGE_CHARS: usize = 400;

/// The head of one test's failure, and its name in the first group that is there.
static HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^thread '([^']+)' (?:\(\d+\) )?panicked at",
        r"|^\s*--- FAIL: (\S+)",
        r"|^_{3,} (?:ERROR at \w+ of )?(\S+) _{3,}$",
        r"|^(?:FAIL|ERROR): (\w+ \([\w.]+\)|\w+)",
        r"|^\s*● (.+ › .+|\S.*)$",
        r"|^\s*FAIL\s+(\S+ > .+)$",
        r"|^\s*(?:Failed|\[xUnit.*\])\s+([\w.]+(?:\(.*\))?) \[",
        r"|^\[ERROR\]\s+(\w+\.\w+):\d+",
        r"|^(\w+ > .+) FAILED$",
    ))
    .expect("head")
});

/// Where: `src/a.rs:4:9`, `File "x.py", line 3`, `in /w/A.cs:line 7`, `(src/a.test.ts:3:5)`, `at ATest.java:12`.
static PLACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"File "([^"]+)", line (\d+)|((?:[A-Za-z]:)?[^\s:()"'<>|]+\.(?:rs|py|go|[cm]?[jt]sx?|cs|java|kt|scala)):(?:line )?(\d+)"#,
    )
    .expect("place")
});

/// What a line says when it is a failure's message.
static SAYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^E\s{2,}(.+)$|^\s*((?:\w+\.)*\w*(?:Error|Exception|Failure)\b.*)$|^\s*((?:assert|expected|expect\().*)$",
    )
    .expect("says")
});

fn cut(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MESSAGE_CHARS {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(MESSAGE_CHARS - 1).collect::<String>())
    }
}

/// "Error Message:" of `dotnet test`: the message is on the next line.
fn head_only(line: &str) -> bool {
    line.trim() == "Error Message:"
}

/// A place in a library's own files says nothing of the test.
fn theirs(file: &str) -> bool {
    ["node_modules", "site-packages", "/rustc/", "/lib/python", "node:internal", "dist-packages", ".cargo/registry"]
        .iter()
        .any(|l| file.contains(l))
}

/// The last part of a test's name, by which two of its names are the same test.
pub fn plain(name: &str) -> &str {
    let n = name.trim();
    let n = match n.split_once(" (") {
        // `test_x (mod.Case.test_x)` of unittest; a JavaScript test's words may hold a bracket.
        Some((first, _)) if !first.contains(' ') => first,
        _ => n,
    };
    let n = n.rsplit("::").next().unwrap_or(n);
    n.rsplit(" › ").next().and_then(|n| n.rsplit(" > ").next()).unwrap_or(n).trim_end_matches("()").trim()
}

/// A name without the values one run of a test was given: `test_y[1-2]`, `Adds(a: 1)`, `adds(int)[1]`.
fn unvalued(name: &str) -> &str {
    let name = name.trim();
    let end = name.find(['[', '(']).filter(|i| {
        let close = name.ends_with([']', ')']);
        close && name[..*i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
    });
    end.map_or(name, |i| &name[..i])
}

/// Whether two names are one test's: one is the other's end, at a place where names are joined. A name with the
/// values of one run is that of the test without them, never that of another run's.
pub fn same(a: &str, b: &str) -> bool {
    let (bare_a, bare_b) = (unvalued(a), unvalued(b));
    match (bare_a == a.trim(), bare_b == b.trim()) {
        (false, true) => same_as_said(a, b) || same_as_said(bare_a, b),
        (true, false) => same_as_said(a, b) || same_as_said(a, bare_b),
        _ => same_as_said(a, b),
    }
}

fn same_as_said(a: &str, b: &str) -> bool {
    let whole = |n: &str| n.replace(" › ", "::").replace(" > ", "::").replace(['.', '#'], "::");
    let (a, b) = (a.trim().trim_end_matches("()"), b.trim().trim_end_matches("()"));
    let end = |long: &str, short: &str| long == short || long.strip_suffix(short).is_some_and(|p| p.ends_with("::"));
    // A name with spaces is a JavaScript test's: its last words.
    let (wa, wb) = (whole(a), whole(b));
    end(&wa, &wb)
        || end(&wb, &wa)
        || (plain(a) == plain(b) && (a == plain(a) || b == plain(b)))
        || (a.contains(" (") && end(&wb, plain(a)))
        || (b.contains(" (") && end(&wa, plain(b)))
}

/// The tests that failed in `output`, each once, a hundred at most.
pub fn failures(output: &str) -> Vec<Failure> {
    let lines: Vec<&str> = output.lines().collect();
    let mut out: Vec<Failure> = Vec::new();
    let mut add = |f: Failure| {
        let room = out.len() < MOST_FAILURES.max(100);
        match out.iter_mut().find(|o| same(&o.name, &f.name)) {
            Some(o) => {
                // The longer name says more; the first message and place stand.
                if f.name.len() > o.name.len() {
                    o.name = f.name;
                }
                if o.message.is_empty() {
                    o.message = f.message;
                }
                if o.line == 0 {
                    (o.file, o.line) = (f.file, f.line);
                }
            }
            None if room => out.push(f),
            None => {}
        }
    };
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = HEAD.captures(l) else { continue };
        let Some(name) = c.iter().skip(1).flatten().next() else { continue };
        let mut f = Failure { name: name.as_str().trim().to_string(), ..Failure::default() };
        let panic = l.starts_with("thread '");
        // A summary's list of heads one under another has no text of its own.
        let near = lines[i + 1..].iter().take(NEAR).take_while(|n| !HEAD.is_match(n) && !n.starts_with("====="));
        let own: Vec<&str> = near.copied().collect();
        if panic {
            f.message = own.first().map(|m| cut(m)).unwrap_or_default();
        }
        let python = l.starts_with("FAIL:") || l.starts_with("ERROR:");
        for t in std::iter::once(l).chain(own.iter()) {
            if let Some(p) = PLACE.captures(t) {
                let (file, line) = (p.get(1).or(p.get(3)), p.get(2).or(p.get(4)));
                let (file, line) =
                    (file.map_or("", |m| m.as_str()), line.and_then(|m| m.as_str().parse().ok()).unwrap_or(0));
                // Python's last place is the nearest to the fault, the others' first.
                let last = python || l.starts_with("___");
                if !theirs(file) && (f.line == 0 || last) {
                    (f.file, f.line) = (file.trim_start_matches("./").to_string(), line);
                    // Go says the message after the place.
                    if let Some(m) = t.split_once(&format!("_test.go:{line}: ")).filter(|_| f.message.is_empty()) {
                        f.message = cut(m.1);
                    }
                }
            }
            if f.message.is_empty()
                && !std::ptr::eq(*t, *l)
                && !head_only(t)
                && let Some(s) = SAYS.captures(t)
            {
                f.message = s.iter().skip(1).flatten().next().map(|m| cut(m.as_str())).unwrap_or_default();
            }
        }
        // jest and vitest say it in words of their own, as the first line under the head.
        if f.message.is_empty()
            && let Some(m) =
                own.iter().map(|m| m.trim()).find(|m| !m.is_empty() && !m.starts_with("---") && !head_only(m))
            && (l.contains('●') || l.contains(" > ") || l.contains(" ["))
        {
            f.message = cut(m);
        }
        // `●` stands before jest's own words too ("● Console").
        if !(l.trim_start().starts_with('●') && f.line == 0) {
            add(f);
        }
    }
    let mut t = Tests::default();
    for (i, l) in lines.iter().enumerate() {
        t.line(i + 1, l);
    }
    for (name, _, why) in t.failures {
        add(Failure { name, message: why, ..Failure::default() });
    }
    out
}

/// Whether a test run ended with no test in it: what was asked for is not there.
pub fn none_ran(output: &str) -> bool {
    static CARGO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^running (\d+) tests?$").expect("cargo"));
    static NONE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^(?:=* ?no tests ran|collected 0 items|Ran 0 tests|No tests found|No test files found|No test matches|# tests 0$|testing: warning: no tests to run|\?\s+\S+\s+\[no test files\])|\[no tests to run\]",
        )
        .expect("none")
    });
    let mut counts = CARGO.captures_iter(output).filter_map(|c| c[1].parse::<u64>().ok()).peekable();
    if counts.peek().is_some() {
        return counts.sum::<u64>() == 0;
    }
    NONE.is_match(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(output: &str) -> (String, String, String, usize) {
        let all = failures(output);
        assert_eq!(all.len(), 1, "{all:?}");
        let f = all.into_iter().next().expect("one");
        (f.name, f.message, f.file, f.line)
    }

    fn is(a: &str, b: &str, c: &str, n: usize) -> (String, String, String, usize) {
        (a.into(), b.into(), c.into(), n)
    }

    #[test]
    fn each_runners_failure_is_told_by_name_message_and_place() {
        assert_eq!(
            one(
                "running 2 tests\ntest x::tests::adds ... FAILED\ntest x::tests::ok ... ok\n\nfailures:\n\n---- x::tests::adds stdout ----\n\nthread 'x::tests::adds' (12) panicked at src/x.rs:9:5:\nassertion `left == right` failed\n  left: 1\n right: 2\n\n\nfailures:\n    x::tests::adds\n\ntest result: FAILED. 1 passed; 1 failed\n"
            ),
            is("x::tests::adds", "assertion `left == right` failed", "src/x.rs", 9)
        );
        assert_eq!(
            one("=== RUN   TestAdd\n--- FAIL: TestAdd (0.00s)\n    add_test.go:7: got 1, want 2\nFAIL\n"),
            is("TestAdd", "got 1, want 2", "add_test.go", 7)
        );
        assert_eq!(
            one(
                "=== FAILURES ===\n______ TestX.test_y ______\n\n    def test_y(self):\n>       assert 1 == 2\nE       assert 1 == 2\n\ntests/test_a.py:5: AssertionError\n=== short test summary info ===\nFAILED tests/test_a.py::TestX::test_y - assert 1 == 2\n"
            ),
            is("tests/test_a.py::TestX::test_y", "assert 1 == 2", "tests/test_a.py", 5)
        );
        assert_eq!(
            one(
                "F\n======\nFAIL: test_y (tests.test_a.TestX.test_y)\n------\nTraceback (most recent call last):\n  File \"/w/tests/test_a.py\", line 6, in test_y\n    self.assertEqual(1, 2)\nAssertionError: 1 != 2\n\n------\nRan 1 test in 0.001s\n"
            ),
            is("test_y (tests.test_a.TestX.test_y)", "AssertionError: 1 != 2", "/w/tests/test_a.py", 6)
        );
        assert_eq!(
            one(
                "FAIL src/a.test.ts\n  ● cart › adds two\n\n    expect(received).toBe(expected)\n\n    Expected: 2\n\n      at Object.<anonymous> (src/a.test.ts:4:20)\n"
            ),
            is("cart › adds two", "expect(received).toBe(expected)", "src/a.test.ts", 4)
        );
        assert_eq!(
            one(" FAIL  src/a.test.ts > cart > adds two\nAssertionError: expected 1 to be 2\n ❯ src/a.test.ts:4:20\n"),
            is("src/a.test.ts > cart > adds two", "AssertionError: expected 1 to be 2", "src/a.test.ts", 4)
        );
        assert_eq!(
            one(
                "  Failed N.ATests.Adds [12 ms]\n  Error Message:\n   Assert.Equal() Failure: Values differ\n  Stack Trace:\n     at N.ATests.Adds() in /w/ATests.cs:line 9\n"
            ),
            is("N.ATests.Adds", "Assert.Equal() Failure: Values differ", "/w/ATests.cs", 9)
        );
        assert!(failures("all is well\ntest a ... ok\n").is_empty());
    }

    #[test]
    fn a_name_is_the_same_test_however_its_runner_says_it() {
        for (a, b) in [
            ("x::tests::adds", "tests::adds"),
            ("tests/test_a.py::TestX::test_y", "TestX::test_y"),
            ("test_y (tests.test_a.TestX.test_y)", "TestX::test_y"),
            ("cart › adds two", "adds two"),
            ("N.ATests.Adds", "ATests::Adds"),
            ("tests/test_a.py::TestX::test_y[1-a.b]", "TestX::test_y"),
            ("N.ATests.Adds(a: 1, b: 2)", "N::ATests::Adds"),
            ("CartTest > adds(int)[1]", "CartTest::adds"),
        ] {
            assert!(same(a, b) && same(b, a), "{a} {b}");
        }
        assert!(!same("x::tests::adds", "tests::adds_more"));
        assert!(!same("tests::more_adds", "adds"));
        assert!(!same("test_y[1]", "test_y[2]") && !same("test_y[1]", "test_z"));
        assert!(!same("A::adds", "B::adds"));
    }

    #[test]
    fn a_run_with_no_test_in_it_is_told() {
        assert!(none_ran("running 0 tests\n\ntest result: ok. 0 passed\nrunning 0 tests\n"));
        assert!(!none_ran("running 0 tests\nrunning 1 test\n"));
        assert!(none_ran("testing: warning: no tests to run\nPASS\n"));
        assert!(none_ran("==== no tests ran in 0.01s ====\n"));
        assert!(none_ran("Ran 0 tests in 0.000s\n\nNO TESTS RAN\n"));
        assert!(!none_ran("Ran 3 tests in 0.1s\n"));
    }
}
