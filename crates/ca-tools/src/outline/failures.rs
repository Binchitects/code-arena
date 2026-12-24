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

/// What `go test -v` printed of the test whose end is line `at`: since Go 1.14 that stands before its end, under the
/// `=== RUN`, `=== CONT` and `=== NAME` lines that name it, with other tests' lines between.
fn before_its_end<'a>(lines: &[&'a str], at: usize, name: &str) -> Vec<&'a str> {
    let mut own = Vec::new();
    let mut its = false;
    for l in &lines[..at] {
        if let Some(said) = l.strip_prefix("=== ") {
            let mut words = said.split_whitespace();
            let begins = words.next() == Some("RUN");
            its = words.next() == Some(name);
            // One of that name in a package before, or a run before.
            if begins && its {
                own.clear();
            }
        } else if its && own.len() < NEAR && !l.trim_start().starts_with("--- ") {
            own.push(*l);
        }
    }
    own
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
        let mut own: Vec<&str> = near.copied().collect();
        if l.trim_start().starts_with("--- FAIL: ") {
            // With `-v` the next test's lines follow.
            own.truncate(own.iter().position(|n| n.starts_with("=== ")).unwrap_or(own.len()));
            own.splice(0..0, before_its_end(&lines, i, &f.name));
        }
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
    of_node(&lines).into_iter().for_each(&mut add);
    let mut t = Tests::default();
    for (i, l) in lines.iter().enumerate() {
        t.line(i + 1, l);
    }
    // A suite that failed by its tests is none of them.
    t.failures.retain(|(_, at, _)| !by_its_tests(&lines, *at));
    for (name, _, why) in t.failures {
        add(Failure { name, message: why, ..Failure::default() });
    }
    out
}

/// A test point of TAP that failed, and its name.
static NOT_OK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*not ok \d+ - (.+?)\s*$").expect("not ok"));

/// The lines of the YAML block under a TAP point, whose first line follows line `at` (from 0), without their indent.
fn block<'a>(lines: &[&'a str], at: usize) -> Vec<&'a str> {
    let Some(first) = lines.get(at + 1).filter(|l| l.trim() == "---") else { return vec![] };
    let indent = first.len() - first.trim_start().len();
    let within = lines[at + 2..].iter().take(NEAR * 4).take_while(|l| l.trim() != "...");
    within.map(|l| l.get(indent..).unwrap_or(l.trim_start())).collect()
}

/// A key's value in such a block, in one line: `error: 'too many'`, or `error: |-` with its text under it.
fn value(block: &[&str], key: &str) -> Option<String> {
    let at = block.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let own = block[at][key.len() + 1..].trim();
    if !own.starts_with(['|', '>']) {
        let bare = own.strip_prefix('\'').and_then(|o| o.strip_suffix('\'')).map(|o| o.replace("''", "'"));
        // Node puts one with an apostrophe in it in double quotes.
        let bare = bare.or_else(|| serde_json::from_str::<String>(own).ok());
        return Some(bare.unwrap_or_else(|| own.to_string())).filter(|v| !v.is_empty());
    }
    let text = block[at + 1..].iter().take_while(|l| l.starts_with(' ') || l.is_empty());
    let text: Vec<&str> = text.map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    (!text.is_empty()).then(|| text.join(" "))
}

/// Whether the TAP point on line `n` (from 1) failed only because tests in it did.
fn by_its_tests(lines: &[&str], n: usize) -> bool {
    let at = n.saturating_sub(1);
    lines.get(at).is_some_and(|l| NOT_OK.is_match(l))
        && value(&block(lines, at), "failureType").as_deref() == Some("subtestsFailed")
}

/// The first place in a text that is not a library's own.
fn place(text: &[&str]) -> (String, usize) {
    let all = text.iter().filter_map(|l| PLACE.captures(l));
    let at = |c: regex::Captures<'_>| Some((c.get(3)?.as_str().to_string(), c.get(4)?.as_str().parse().ok()?));
    all.filter_map(at).find(|(f, _): &(String, usize)| !theirs(f)).unwrap_or_default()
}

/// The failures of `node --test`, in either of the ways it says them: TAP, and since Node 23 its own list.
fn of_node(lines: &[&str]) -> Vec<Failure> {
    static LISTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^✖ (.+) \([\d.]+ms\)$").expect("listed"));
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        // One that is still to be done, or was left out, fails no run.
        let Some(c) = NOT_OK.captures(l).filter(|c| !c[1].contains(" # TODO") && !c[1].contains(" # SKIP")) else {
            continue;
        };
        let block = block(lines, i);
        if block.is_empty() || by_its_tests(lines, i + 1) {
            continue;
        }
        // Where it threw; else where the test begins.
        let from = block.iter().position(|l| l.starts_with("stack:")).map_or(&[][..], |at| &block[at..]);
        let (file, line) = Some(place(from)).filter(|p| p.1 > 0).unwrap_or_else(|| place(&block));
        let message = value(&block, "error").map(|m| cut(&m)).unwrap_or_default();
        out.push(Failure { name: c[1].to_string(), message, file, line });
    }
    let Some(list) = lines.iter().position(|l| l.trim() == "✖ failing tests:") else { return out };
    for i in list + 1..lines.len() {
        let Some(c) = LISTED.captures(lines[i]) else { continue };
        let next = |l: &&&str| !l.starts_with("test at ") && !LISTED.is_match(l);
        let own: Vec<&str> = lines[i + 1..].iter().take(NEAR).take_while(next).copied().collect();
        let begins = [lines[i - 1]];
        let (file, line) = Some(place(&own)).filter(|p| p.1 > 0).unwrap_or_else(|| place(&begins));
        let said = own.iter().take_while(|l| !l.trim_start().starts_with("at ")).map(|l| l.trim());
        let said = said.filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
        out.push(Failure { name: c[1].to_string(), message: cut(said.trim_matches('\'')), file, line });
    }
    out
}

/// The points of a TAP run or of Node's own list, whether each passed: by its name.
fn points(output: &str) -> Vec<(bool, &str)> {
    static POINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^\s*(?:(ok|not ok) \d+ - (.+?)|(✔|✖) (.+) \([\d.]+ms\))\s*$").expect("point")
    });
    POINT
        .captures_iter(output)
        .filter_map(|c| {
            let (how, name) = (c.get(1).or(c.get(3))?, c.get(2).or(c.get(4))?);
            Some((matches!(how.as_str(), "ok" | "✔"), name.as_str()))
        })
        .collect()
}

/// Whether all that Node ran are whole files, each of which it counts as a test too: none of the tests in them ran.
fn files_alone(output: &str) -> bool {
    let all = points(output);
    let is_file = |n: &str| {
        n.rsplit_once('.')
            .is_some_and(|(_, e)| matches!(e, "js" | "cjs" | "mjs" | "ts" | "cts" | "mts" | "jsx" | "tsx"))
    };
    !all.is_empty() && all.iter().all(|(passed, name)| *passed && is_file(name))
}

/// Whether the run names this test as one that passed.
fn shown_passed(output: &str, name: &str) -> bool {
    static PASSED: LazyLock<Regex> = LazyLock::new(|| {
        // cargo; Go; pytest; unittest with -v; .NET.
        Regex::new(concat!(
            r"(?m)^(?:test (.+?) \.\.\. ok|\s*--- PASS: (\S+) .*|(\S+::.+) PASSED\b.*",
            r"|(\w+ \([\w.]+\)) \.\.\. ok|\s*Passed (\S.*?) \[[^\]]*\])\s*$",
        ))
        .expect("passed")
    });
    let mut said = PASSED.captures_iter(output).filter_map(|c| c.iter().skip(1).flatten().next().map(|m| m.as_str()));
    said.any(|n| same(n, name)) || points(output).into_iter().any(|(passed, n)| passed && same(n, name))
}

/// What is said of a test its own mark leaves out, after "it is".
pub const SKIPPED: &str = "skipped by its own mark: nothing was tried";
/// And of one marked as still to be done, which its runner may run, whose result counts for nothing.
pub const TO_DO: &str = "marked as still to be done: that it passed or failed is not counted";

/// Why Node 20 left out a test that `--test-name-pattern` does not name.
const NOT_NAMED: &str = "# SKIP test name does not match pattern";

/// Whether the run names this test as one that was left out by its own mark, and in which words.
fn shown_skipped(output: &str, name: &str) -> Option<&'static str> {
    // cargo; TAP; Node's own list; Go; pytest; unittest; .NET; Gradle; jest and vitest.
    static LEFT_OUT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?m)^(?:test (?<cargo>.+?) \.\.\. ignored(?:, .*)?",
            r"|\s*(?:not )?ok \d+ - (?<tap>.+?) # (?:(?i:SKIP)|(?<todo>(?i:TODO)))\b.*",
            r"|\s*(?:﹣|(?<done>[✔✖])) (?<node>.+) \([\d.]+ms\) # .*",
            r"|\s*--- SKIP: (?<go>\S+) .*",
            r"|(?<pytest>\S+::.+?) SKIPPED\b.*",
            r"|(?<unittest>\w+ \([\w.]+\)) \.\.\. skipped .*",
            r"|\s*Skipped (?<dotnet>\S.*?) \[[^\]]*\]",
            r"|(?<gradle>\w+ > .+) SKIPPED",
            r"|\s*(?:○ skipped|↓) (?<jest>.+?)(?: \[skipped\])?",
            r")\s*$",
        ))
        .expect("left out")
    });
    LEFT_OUT.captures_iter(output).filter(|c| !c[0].contains(NOT_NAMED)).find_map(|c| {
        let how = if c.name("todo").or(c.name("done")).is_some() { TO_DO } else { SKIPPED };
        let names = ["cargo", "tap", "node", "go", "pytest", "unittest", "dotnet", "gradle", "jest"];
        names.iter().find_map(|n| c.name(n)).is_some_and(|n| same(n.as_str(), name)).then_some(how)
    })
}

/// Whether a run had tests in it, and every one of them was left out by its own mark: the counts each runner ends with,
/// added up. jest and vitest say the same of a name that is not there, so what they left out is no answer here
/// ([`none_ran`] knows it).
pub fn all_skipped(output: &str) -> bool {
    static ENDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?m)^(?:test result: \w+\. (?<cargo>.*)",
            r"|(?:# |ℹ )(?<node>(?:pass|fail|cancelled|skipped|todo) \d+)",
            r"|=* ?(?<pytest>\d+ [a-z]+(?:, \d+ [a-z]+)*) in [\d.]+s(?: \([\d:]+\))? ?=*",
            r"|(?<go>--- (?:PASS|FAIL|SKIP)): .*",
            r"|(?:\[\w+\] )?Tests run: (?<maven>\d+, Failures: \d+, Errors: \d+, Skipped: \d+).*",
            r"|\w+!\s+- (?<dotnet>Failed:\s*\d+, Passed:\s*\d+, Skipped:\s*\d+).*",
            r"|\s*Tests:?\s+(?<jest>\d.*)",
            r")\s*$",
        ))
        .expect("ends")
    });
    static COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+) ([a-z]+)").expect("count"));
    static UNITTEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^Ran (\d+) tests? in .*\n\s*\n(?:OK|FAILED|NO TESTS RAN)(?:.*\bskipped=(\d+))?").expect("ran")
    });
    let number = |t: &str| t.trim().parse::<u64>().unwrap_or(0);
    let (mut ran, mut left_out) = (0, 0);
    let mut add = |word: &str, n: u64| match word {
        "passed" | "failed" | "error" | "errors" | "xfailed" | "xpassed" | "measured" | "pass" | "fail"
        | "cancelled" => ran += n,
        "skipped" | "ignored" | "todo" => left_out += n,
        _ => {}
    };
    // Node 20 counts each test that a pattern does not name as skipped too: that is not its own mark.
    let not_named = output.lines().filter(|l| l.contains(NOT_NAMED)).count() as u64;
    for c in ENDS.captures_iter(output) {
        if let Some(m) = c.name("cargo").or(c.name("pytest")) {
            COUNT.captures_iter(m.as_str()).for_each(|c| add(&c[2], number(&c[1])));
        } else if let Some((word, n)) = c.name("node").and_then(|m| m.as_str().split_once(' ')) {
            add(word, number(n));
        } else if let Some(m) = c.name("go") {
            add(if m.as_str().ends_with("SKIP") { "skipped" } else { "passed" }, 1);
        } else if let Some(m) = c.name("maven") {
            let n: Vec<u64> = m.as_str().split(", ").map(|p| number(p.rsplit(' ').next().unwrap_or(p))).collect();
            add("skipped", n[3]);
            add("passed", n[0].saturating_sub(n[3]));
        } else if let Some(m) = c.name("dotnet") {
            for (word, n) in m.as_str().split(", ").filter_map(|p| p.split_once(':')) {
                add(&word.to_lowercase(), number(n));
            }
        } else if let Some(m) = c.name("jest") {
            COUNT.captures_iter(m.as_str()).filter(|c| &c[2] != "skipped").for_each(|c| add(&c[2], number(&c[1])));
        }
    }
    // Its marks for each test that ran: a class or a file left out whole is counted as skipped and not as run, so that the
    // two numbers alone do not say that nothing ran.
    static MARKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^[.sFEux]*[.FEux][.sFEux]*\s*$|\.\.\. (?:ok|FAIL|ERROR|expected failure)\s*$").expect("marks")
    });
    for c in UNITTEST.captures_iter(output) {
        let skipped = c.get(2).map_or(0, |m| number(m.as_str()));
        add("skipped", skipped);
        add("passed", number(&c[1]).saturating_sub(skipped).max(u64::from(MARKS.is_match(output))));
    }
    ran == 0 && left_out > not_named
}

/// Why Python's unittest found no test where it was sent: it says so as a test that failed.
pub fn not_loaded(output: &str) -> Option<String> {
    let mut lines = output.lines();
    lines.find(|l| l.starts_with("ERROR: ") && l.contains("(unittest.loader."))?;
    let error = |l: &&str| {
        let word = l.split(": ").next().unwrap_or("");
        l.contains(": ")
            && word.ends_with("Error")
            && word.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_'))
    };
    // The last is what it came to: an import's own error follows that of the file it stood in.
    let said = lines.skip(1).take_while(|l| !l.starts_with("-----") && !l.starts_with("=====")).filter(error).last();
    Some(cut(said.unwrap_or("its file could not be loaded")))
}

/// What a run says of one test in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Of {
    /// It is named as passed.
    Passed,
    /// It failed, or what is set up for it did.
    Failed(Failure),
    /// It is named as left out by its own mark, in these words ([`SKIPPED`], [`TO_DO`]), and nowhere as passed.
    Skipped(&'static str),
    /// Nothing failed that is known to be this test's, and nothing shows that it ran: what failed first, if anything
    /// did that is no other test of the file.
    NotSaid(Option<Failure>),
}

/// What `output` says of the test `name`; `others`: the names of the file's tests.
pub fn of(output: &str, name: &str, others: &[String]) -> Of {
    let all = failures(output);
    let class =
        |n: &str| n.replace('.', "::").rsplit_once("::").map(|(c, _)| c.rsplit("::").next().unwrap_or(c).to_string());
    // `setUpClass (tests.test_a.TestX)`, `setUpModule (tests.test_a)`: whose class or file could not begin, failed.
    let set_up = |f: &Failure| match f.name.split_once(" (") {
        Some(("setUpClass" | "tearDownClass", of)) => {
            Some(class(name).is_some_and(|c| of.trim_end_matches(')').rsplit('.').next() == Some(c.as_str())))
        }
        Some(("setUpModule" | "tearDownModule", _)) => Some(true),
        _ => None,
    };
    if let Some(f) = all.iter().find(|f| same(&f.name, name)).or_else(|| all.iter().find(|f| set_up(f) == Some(true))) {
        return Of::Failed(f.clone());
    }
    if shown_passed(output, name) {
        return Of::Passed;
    }
    if let Some(how) = shown_skipped(output, name) {
        return Of::Skipped(how);
    }
    let anothers = |f: &Failure| set_up(f) == Some(false) || others.iter().any(|o| same(&f.name, o));
    let first = all.into_iter().find(|f| !anothers(f));
    // One run of a test with values: `CartTest > adds(int) > [1] 2`, `tests::adds::case_1`, `TestAdd/minus`.
    let plain = name.rsplit("::").next().unwrap_or(name);
    let its = |f: &Failure| {
        let whole = f.name.replace(" › ", "::").replace(" > ", "::").replace(['.', '#'], "::");
        whole.split("::").any(|part| part.split(['(', '[', '/']).next().map(str::trim) == Some(plain))
    };
    match first {
        Some(f) if its(&f) => Of::Failed(f),
        first => Of::NotSaid(first),
    }
}

/// Whether a test run ended with no test in it: what was asked for is not there. `named`: tests were asked for by
/// name, so that a file which passed without one shows nothing.
pub fn none_ran_of(output: &str, named: bool) -> bool {
    none_ran(output) || (named && files_alone(output))
}

/// Whether a test run ended with no test run in it: what was asked for is not there, or all of it was left out by its
/// own mark ([`all_skipped`]).
pub fn none_ran(output: &str) -> bool {
    if all_skipped(output) {
        return true;
    }
    // Node counts each file as a test of its own, also one of whose tests none was asked for.
    static EMPTY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^1\.\.0\s*$").expect("empty"));
    if EMPTY.is_match(output) && files_alone(output) {
        return true;
    }
    static CARGO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^running (\d+) tests?$").expect("cargo"));
    static NONE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^(?:=* ?no tests ran|collected 0 items|Ran 0 tests|No tests found|No test files found|No test matches|# tests 0$|testing: warning: no tests to run|\?\s+\S+\s+\[no test files\]|Tests:\s+(?:\d+ (?:skipped|todo), )+\d+ total$|\s*Tests\s+\d+ (?:skipped|todo)(?: \| \d+ (?:skipped|todo))* \(\d+\)$)|\[no tests to run\]",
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
        // Since Go 1.14 `-v` says it before the test's end, which may have others' lines between.
        assert_eq!(
            one(
                "=== RUN   TestAdd\n--- FAIL: TestAdd (0.00s)\n=== RUN   TestSub\n    sub_test.go:3: well\n--- PASS: TestSub (0.00s)\nFAIL\n"
            ),
            is("TestAdd", "", "", 0),
            "it said nothing: the next one's words are not its"
        );
        assert_eq!(
            one(
                "=== RUN   TestAdd\n=== PAUSE TestAdd\n=== RUN   TestSub\n    sub_test.go:3: well\n=== CONT  TestAdd\n    add_test.go:7: got 1, want 2\n    add_test.go:9: and more\n=== NAME  TestSub\n    sub_test.go:4: well\n--- PASS: TestSub (0.00s)\n--- FAIL: TestAdd (0.00s)\nFAIL\n"
            ),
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

    /// As Node 22 says them.
    const TAP: &str = "TAP version 13\n# Subtest: adds two\nnot ok 1 - adds two\n  ---\n  duration_ms: 1.09\n  type: 'test'\n  location: '/w/sum.test.js:3:1'\n  failureType: 'testCodeFailure'\n  error: |-\n    Expected values to be strictly equal:\n    \n    1 !== 2\n    \n  code: 'ERR_ASSERTION'\n  stack: |-\n    TestContext.<anonymous> (/w/sum.test.js:3:28)\n    Test.runInAsyncScope (node:async_hooks:214:14)\n  ...\n# Subtest: Cart\n    # Subtest: takes\n    ok 1 - takes\n      ---\n      duration_ms: 0.5\n      ...\n    # Subtest: takes more\n    not ok 2 - takes more\n      ---\n      location: '/w/sum.test.js:4:49'\n      failureType: 'testCodeFailure'\n      error: \"it's too many\"\n      ...\n    1..2\nnot ok 2 - Cart\n  ---\n  type: 'suite'\n  failureType: 'subtestsFailed'\n  error: '1 subtest failed'\n  ...\n1..2\n# tests 3\n# pass 1\n# fail 2\n";
    /// The same, as Node says it where it writes for a person, and everywhere since 23.
    const LISTED: &str = "✖ adds two (1.0224ms)\n▶ Cart\n  ✔ takes (0.16ms)\n  ✖ takes more (0.18ms)\n✖ Cart (0.61ms)\nℹ tests 3\nℹ fail 2\n\n✖ failing tests:\n\ntest at sum.test.js:3:1\n✖ adds two (1.0224ms)\n  AssertionError [ERR_ASSERTION]: Expected values to be strictly equal:\n  \n  1 !== 2\n  \n      at TestContext.<anonymous> (/w/sum.test.js:3:28)\n      at Test.runInAsyncScope (node:async_hooks:214:14) {\n    code: 'ERR_ASSERTION',\n  }\n\ntest at sum.test.js:4:49\n✖ takes more (0.184155ms)\n  AssertionError [ERR_ASSERTION]: it's too many\n";

    #[test]
    fn nodes_failures_have_their_message_and_place_and_a_suite_is_none() {
        let all: Vec<_> = failures(TAP).into_iter().map(|f| (f.name, f.message, f.file, f.line)).collect();
        assert_eq!(
            all,
            [
                is("adds two", "Expected values to be strictly equal: 1 !== 2", "/w/sum.test.js", 3),
                is("takes more", "it's too many", "/w/sum.test.js", 4)
            ]
        );
        let all: Vec<_> = failures(LISTED).into_iter().map(|f| (f.name, f.message, f.file, f.line)).collect();
        let quoted = TAP.replace("\"it's too many\"", "'it''s too many'");
        assert!(quoted != TAP && failures(&quoted)[1].message == "it's too many");
        let said = "AssertionError [ERR_ASSERTION]: ";
        assert_eq!(
            all,
            [
                is("adds two", &format!("{said}Expected values to be strictly equal: 1 !== 2"), "/w/sum.test.js", 3),
                is("takes more", &format!("{said}it's too many"), "sum.test.js", 4)
            ]
        );
    }

    #[test]
    fn a_test_is_told_from_its_neighbours_in_a_run() {
        let others = ["adds", "adds two", "takes", "takes more"].map(String::from);
        for text in [TAP, LISTED] {
            assert_eq!(of(text, "takes", &others), Of::Passed);
            assert!(matches!(of(text, "takes more", &others), Of::Failed(f) if f.message.contains("too many")));
            assert_eq!(of(text, "adds", &others), Of::NotSaid(None), "only others failed");
            assert!(matches!(of(text, "adds", &others[2..]), Of::NotSaid(Some(f)) if f.name == "adds two"));
        }
        let values = "CartTest > adds(int) > [1] 2 FAILED\n    java.lang.AssertionError: no at CartTest.java:7\n";
        assert!(matches!(of(values, "CartTest::adds", &["CartTest::adds".into()]), Of::Failed(_)));
        let jest = "  ● Cart › adds two\n\n    expected 3\n\n      at Object.<anonymous> (sum.test.js:3:28)\n";
        assert_eq!(of(jest, "adds", &others), Of::NotSaid(None));
        assert!(matches!(of(jest, "adds two", &others), Of::Failed(_)));
        let python = "E.F\n======\nERROR: setUpClass (tests.test_calc.Other)\n------\nTraceback (most recent call last):\n  File \"/w/tests/test_calc.py\", line 7, in setUpClass\n    def setUpClass(cls): raise RuntimeError(\"no database\")\nRuntimeError: no database\n\n======\nFAIL: test_bad (tests.test_calc.T.test_bad)\n------\nTraceback (most recent call last):\n  File \"/w/tests/test_calc.py\", line 4, in test_bad\n    self.assertEqual(1, 2)\nAssertionError: 1 != 2\n\n------\nRan 2 tests in 0.001s\n\nFAILED (failures=1, errors=1)\n";
        let others = ["T::test_adds", "T::test_bad", "Other::test_one"].map(String::from);
        assert!(matches!(of(python, "Other::test_one", &others), Of::Failed(f) if f.message.contains("no database")));
        assert_eq!(of(python, "T::test_adds", &others), Of::NotSaid(None));
        assert!(matches!(of(python, "T::test_bad", &others), Of::Failed(f) if f.line == 4));
        assert_eq!(of("running 2 tests\ntest adds ... ok\ntest nope_not ... ok\n", "nope", &others), Of::NotSaid(None));
    }

    #[test]
    fn what_python_could_not_load_is_no_test_that_failed() {
        let not = |body: &str| {
            not_loaded(&format!(
                "E\n======\nERROR: nope (unittest.loader._FailedTest.nope)\n------\n{body}\n\n\n------\nRan 1 test in 0.000s\n\nFAILED (errors=1)\n"
            ))
        };
        let no = "AttributeError: module 'tests.test_calc' has no attribute 'nope'";
        assert_eq!(not(no).as_deref(), Some(no));
        let import = "ImportError: Failed to import test module: test_imp\nTraceback (most recent call last):\n  File \"/w/tests/test_imp.py\", line 1, in <module>\n    import nothere\nModuleNotFoundError: No module named 'nothere'";
        assert_eq!(not(import).as_deref(), Some("ModuleNotFoundError: No module named 'nothere'"));
        assert_eq!(not_loaded("ERROR: test_x (tests.test_a.T.test_x)\n------\nKeyError: 'a'\n"), None);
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
        // Node 22, asked for a name that is in no test: the file is what passed.
        let node = "TAP version 13\n1..0\n# Subtest: sum.test.js\nok 1 - sum.test.js\n  ---\n  type: 'test'\n  ...\n1..1\n# tests 1\n# pass 1\n";
        assert!(none_ran(node) && none_ran_of(node, true));
        // A file with no test in it that Node knows passes by not failing: only a name asked for is not there.
        let listed = "✔ sum.test.js (113.744921ms)\nℹ tests 1\nℹ pass 1\n";
        assert!(none_ran_of(listed, true) && !none_ran_of(listed, false));
        assert!(!none_ran_of("✔ adds (2.7088ms)\nℹ tests 1\n", true));
        assert!(none_ran("Tests:       3 skipped, 3 total\nSnapshots:   0 total\n"));
        assert!(!none_ran("Tests:       2 skipped, 1 passed, 3 total\n"));
    }

    /// Each runner's own words for `adds`, left out by its mark; for `adds` passed beside one that was left out; and for
    /// one left out whose name holds it. cargo's, Node's and unittest's are as they were written here, the others' as
    /// their documentation has them.
    #[test]
    fn a_test_its_own_mark_leaves_out_is_neither_passed_nor_failed() {
        for (skipped, beside, longer) in [
            (
                "running 1 test\ntest tests::adds ... ignored, needs a disk\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 7 filtered out; finished in 0.00s\n",
                "running 2 tests\ntest tests::adds ... ok\ntest tests::other ... ignored\n\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
                "running 1 test\ntest tests::adds_more ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
            ),
            (
                "TAP version 13\n# Subtest: adds\nok 1 - adds # SKIP no network\n1..1\n# tests 1\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 1\n# todo 0\n",
                "TAP version 13\nok 1 - adds\nok 2 - other # SKIP\n1..2\n# tests 2\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 1\n# todo 0\n",
                "TAP version 13\nok 1 - adds more # SKIP\n1..1\n# tests 1\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 1\n# todo 0\n",
            ),
            (
                "﹣ adds (1.964619ms) # SKIP\nℹ tests 1\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 1\nℹ todo 0\n",
                "✔ adds (0.5ms)\n﹣ other (0.103238ms) # no network\nℹ tests 2\nℹ pass 1\nℹ fail 0\nℹ cancelled 0\nℹ skipped 1\nℹ todo 0\n",
                "﹣ adds more (1.9ms) # SKIP\nℹ tests 1\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 1\nℹ todo 0\n",
            ),
            (
                "=== RUN   adds\n    a_test.go:7: no network\n--- SKIP: adds (0.00s)\nPASS\nok  \tx\t0.002s\n",
                "=== RUN   adds\n--- PASS: adds (0.00s)\n=== RUN   other\n--- SKIP: other (0.00s)\nPASS\nok  \tx\t0.002s\n",
                "=== RUN   addsMore\n--- SKIP: addsMore (0.00s)\nPASS\nok  \tx\t0.002s\n",
            ),
            (
                "collected 1 item\n\ntests/test_a.py::adds SKIPPED (no db)   [100%]\n\n============================== 1 skipped in 0.01s ===============================\n",
                "tests/test_a.py::adds PASSED [ 50%]\ntests/test_a.py::other SKIPPED (no db) [100%]\n\n===== 1 passed, 1 skipped in 0.01s =====\n",
                "tests/test_a.py::adds_more SKIPPED [100%]\n\n===== 1 skipped in 0.01s =====\n",
            ),
            (
                "adds (test_a.T.adds) ... skipped 'no database'\n\n------\nRan 1 test in 0.000s\n\nOK (skipped=1)\n",
                "adds (test_a.T.adds) ... ok\nother (test_a.T.other) ... skipped 'no database'\n\n------\nRan 2 tests in 0.000s\n\nOK (skipped=1)\n",
                "adds_more (test_a.T.adds_more) ... skipped ''\n\n------\nRan 1 test in 0.000s\n\nOK (skipped=1)\n",
            ),
            (
                "  Skipped N.T.adds [< 1 ms]\n\nSkipped! - Failed:     0, Passed:     0, Skipped:     1, Total:     1, Duration: 1 ms - a.dll (net8.0)\n",
                "  Passed N.T.adds [< 1 ms]\n  Skipped N.T.other [< 1 ms]\n\nPassed!  - Failed:     0, Passed:     1, Skipped:     1, Total:     2, Duration: 1 ms - a.dll (net8.0)\n",
                "  Skipped N.T.addsMore [< 1 ms]\n\nSkipped! - Failed:     0, Passed:     0, Skipped:     1, Total:     1, Duration: 1 ms - a.dll (net8.0)\n",
            ),
        ] {
            assert_eq!(of(skipped, "adds", &[]), Of::Skipped(SKIPPED), "{skipped}");
            assert!(all_skipped(skipped) && none_ran(skipped), "{skipped}");
            assert_eq!(of(beside, "adds", &[]), Of::Passed, "{beside}");
            assert_eq!(of(beside, "other", &[]), Of::Skipped(SKIPPED), "{beside}");
            assert!(!all_skipped(beside) && !none_ran(beside), "{beside}");
            assert_eq!(of(longer, "adds", &[]), Of::NotSaid(None), "{longer}");
        }
    }

    #[test]
    fn a_test_still_to_be_done_counts_for_nothing_whichever_way_it_ends() {
        let tap = "ok 1 - later # TODO\nnot ok 2 - later bad # TODO soon\n1..2\n# tests 2\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 2\n";
        let list = "✔ later (0.12ms) # TODO\n✖ later bad (0.35ms) # soon\nℹ pass 0\nℹ fail 0\nℹ cancelled 0\nℹ skipped 0\nℹ todo 2\n";
        for out in [tap, list] {
            assert_eq!(of(out, "later", &[]), Of::Skipped(TO_DO), "{out}");
            assert_eq!(of(out, "later bad", &[]), Of::Skipped(TO_DO), "{out}");
        }
    }

    #[test]
    fn a_run_that_left_every_test_out_shows_nothing_and_one_test_that_ran_shows_something() {
        for out in [
            "s\n----\nRan 1 test in 0.000s\n\nOK (skipped=1)\n",
            // Its class was left out whole.
            "s\n----\nRan 0 tests in 0.000s\n\nOK (skipped=1)\n",
            "[WARNING] Tests run: 2, Failures: 0, Errors: 0, Skipped: 2, Time elapsed: 0.01 s\n",
            "Tests:       2 todo, 2 total\n",
        ] {
            assert!(none_ran(out), "{out}");
        }
        for out in [
            "ss.\n----\nRan 1 test in 0.000s\n\nOK (skipped=2)\n",
            "s.xss\n----\nRan 4 tests in 0.001s\n\nOK (skipped=3, expected failures=1)\n",
            "[INFO] Tests run: 3, Failures: 0, Errors: 0, Skipped: 2\n",
            "Tests:       2 todo, 1 passed, 3 total\n",
            "test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
            "all is well\n",
        ] {
            assert!(!all_skipped(out) && !none_ran(out), "{out}");
        }
        // What Node 20 says where no test has the name that was asked for.
        let not_named = "TAP version 13\nok 1 - adds # SKIP test name does not match pattern\nok 2 - other # SKIP test name does not match pattern\n1..2\n# tests 2\n# pass 0\n# fail 0\n# cancelled 0\n# skipped 2\n# todo 0\n";
        assert!(!all_skipped(not_named));
        assert_eq!(of(not_named, "adds", &[]), Of::NotSaid(None));
        assert!(!all_skipped("running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured\n"));
    }
}
