//! `code-arena test-strength [--base REF]` and `/test-strength`: would the project's tests notice if a change were
//! wrong? In a git worktree the part of the change that is no test is taken back, the tests stay, and the project's
//! check runs: when everything still passes, nothing holds the change up. Then, only when the person says so, an
//! installed tool puts small faults into the changed lines and says which of them no test noticed (`mutants`).
//! No model is asked, nothing is installed, and the folder is not touched.

mod mutants;

use std::path::Path;
use std::time::Duration;

use ca_agent::worktree::apart::{Apart, CHECK_TIME, Ran, may_run, tail};
use ca_tools::code_index::parse::is_test;
use ca_tools::commits::{git, has_commit};

use crate::aside::{Desk, Ended, flags};
use crate::run::UNFINISHED;

const HOW: &str = "/test-strength [--base REF] [--mutants] [--minutes N]: takes back what is not committed (or what this branch adds to REF) but its tests, in a copy of the folder, and runs the project's check: do the tests notice? With --mutants an installed cargo-mutants, Stryker or mutmut then tries the changed lines, for N minutes (10) at most.";

#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub base: Option<String>,
    /// The second part is wanted, without a question.
    pub mutants: bool,
    pub minutes: u64,
}

impl Default for Asked {
    fn default() -> Self {
        Asked { base: None, mutants: false, minutes: 10 }
    }
}

impl Asked {
    pub fn read(words: &str) -> Result<Asked, String> {
        let mut a = Asked::default();
        let rest = flags(words, |word, next| match word {
            "" => Ok(0),
            "--mutants" => {
                a.mutants = true;
                Ok(1)
            }
            "--base" if !next.is_empty() && !next.starts_with('-') => {
                a.base = Some(next.to_string());
                Ok(2)
            }
            "--minutes" => {
                a.minutes = next.parse().ok().filter(|n| (1..=600).contains(n)).ok_or(HOW)?;
                Ok(2)
            }
            _ => Err(HOW.into()),
        })?;
        if rest.is_empty() { Ok(a) } else { Err(HOW.into()) }
    }
}

/// What of a changed file is taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// It is a test: it stays.
    Test,
    /// All of it.
    Whole,
    /// Its text without its tests is as it was, its tests as they are.
    Text(String),
    /// Its code and its tests cannot be told apart: it stays, and that is said.
    Mixed,
    /// What names packages and how it is built: the tests need it to be built at all.
    Build,
}

/// Files that say how the project is built.
fn is_build(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name,
        "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "go.mod"
            | "go.sum"
            | "pyproject.toml"
            | "poetry.lock"
            | "uv.lock"
            | "setup.py"
            | "setup.cfg"
            | "tsconfig.json"
    ) || name.starts_with("requirements") && name.ends_with(".txt")
}

/// A Rust file's code and the one module of tests at its end, when it is written so: `#[cfg(test)]` and `mod NAME {`
/// at the start of a line, closed by the file's last line.
fn split(text: &str) -> Option<(&str, &str)> {
    let mut at = 0;
    let mut starts = Vec::new();
    for line in text.split_inclusive('\n') {
        if line.trim_end() == "#[cfg(test)]" {
            starts.push(at);
        }
        at += line.len();
    }
    let [start] = starts[..] else { return None };
    let (code, tests) = text.split_at(start);
    let mut lines = tests.lines().skip(1).skip_while(|l| l.starts_with("#[") || l.starts_with("//"));
    let head = lines.next()?.trim_start_matches("pub(crate) ");
    let opens = head.starts_with("mod ") && head.trim_end().ends_with('{');
    let last = tests.trim_end().lines().last()? == "}";
    // Another closing brace at the start of a line would end the module before the file does.
    let one = lines.filter(|l| *l == "}").count() == 1;
    (opens && last && one).then_some((code, tests))
}

/// Whether a Rust file has tests in it, or names a file of them.
fn has_tests(text: &str) -> bool {
    text.lines()
        .map(str::trim_start)
        .any(|l| l.starts_with("#[cfg(test)]") || l.starts_with("#[test]") || l.starts_with("#[tokio::test"))
}

/// What only tests read: without it they fail, whatever the code does.
fn is_for_tests(path: &str) -> bool {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    file == "conftest.py"
        || parts.any(|d| matches!(d, "testdata" | "fixtures" | "__fixtures__" | "__snapshots__" | "snapshots"))
}

/// Text for people, which no test looks at as a rule.
fn is_prose(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let end = name.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    matches!(end.as_str(), "md" | "rst" | "adoc") || matches!(name, "LICENSE" | "NOTICE" | "AUTHORS")
}

/// What of a file is taken back: as it was (none: it was not there) and as it is.
fn part(path: &str, was: Option<&str>, is: Option<&str>) -> Part {
    if is_test(path) || is_for_tests(path) {
        return Part::Test;
    }
    if is_build(path) {
        return Part::Build;
    }
    if !path.ends_with(".rs") {
        return Part::Whole;
    }
    let (Some(is), tests_before) = (is, was.is_some_and(has_tests)) else { return Part::Whole };
    if !has_tests(is) {
        // Its tests went with the change: with the old text they would come back.
        return if tests_before { Part::Mixed } else { Part::Whole };
    }
    let Some((now, tests)) = split(is) else { return Part::Mixed };
    // A new file: its code is what makes it one.
    let Some(w) = was else { return Part::Mixed };
    let (code, between) = match split(w) {
        _ if !tests_before => (w.trim_end(), "\n\n"),
        Some((code, _)) => (code, ""),
        None => return Part::Mixed,
    };
    // Only its tests changed: nothing of its code is there to be taken back.
    if code.trim_end() == now.trim_end() {
        return Part::Test;
    }
    Part::Text(format!("{code}{between}{tests}"))
}

/// What the check said once the code was taken back.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// These tests failed (their names, where they could be read).
    Noticed(Vec<String>),
    NotNoticed,
    CannotTell(String),
}

/// Reads a check that failed: a build that fails says nothing of the tests.
fn read_failure(text: &str) -> Verdict {
    const BUILD: &[&str] = &[
        "error: could not compile",
        "error[E",
        "[build failed]",
        "[setup failed]",
        "ERROR collecting",
        "during collection",
        "ImportError:",
        "ModuleNotFoundError:",
        "SyntaxError:",
        "IndentationError:",
        "error TS",
        "Cannot find module",
        "Test suite failed to run",
        "command not found",
        "is not recognized as",
        "No module named",
    ];
    if let Some(line) = text.lines().find(|l| BUILD.iter().any(|b| l.contains(b))) {
        return Verdict::CannotTell(format!("without the change it does not build: {}", line.trim()));
    }
    if let Some(late) = text.lines().next().filter(|l| l.starts_with("Stopped after ")) {
        return Verdict::CannotTell(format!("without the change the check did not end. {late}"));
    }
    let mut names: Vec<String> = Vec::new();
    for l in text.lines().map(str::trim) {
        let name = l
            .strip_prefix("test ")
            .and_then(|r| r.strip_suffix("... FAILED"))
            .or_else(|| l.strip_prefix("--- FAIL: ").and_then(|r| r.split(' ').next()))
            // `FAILED (failures=1)` is unittest's last line, not a test.
            .or_else(|| l.strip_prefix("FAILED ").filter(|r| !r.starts_with('(')).and_then(|r| r.split(" - ").next()))
            .or_else(|| l.strip_prefix("FAIL: "))
            .or_else(|| l.strip_prefix("ERROR: "))
            .or_else(|| l.strip_prefix("not ok ").and_then(|r| r.split_once("- ").map(|(_, n)| n)))
            .or_else(|| l.strip_prefix("✕ "))
            .or_else(|| l.strip_prefix("✖ "));
        if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty())
            && !names.iter().any(|m| m == n)
        {
            names.push(n.to_string());
        }
    }
    Verdict::Noticed(names)
}

/// A changed file, with what is taken back of it.
struct File {
    path: String,
    /// It was there before the change.
    was: bool,
    part: Part,
}

/// The files changed since `base`, those git does not track yet among them, each as it was and is.
async fn changed(root: &Path, base: &str) -> Result<Vec<File>, String> {
    let of = git(root, &["diff", "--name-only", "--no-renames", "--no-ext-diff", "-z", base], None).await?;
    let new = git(root, &["ls-files", "-o", "--exclude-standard", "-z"], None).await?;
    let mut files = Vec::new();
    for path in of.split('\0').chain(new.split('\0')).filter(|p| !p.is_empty() && !p.ends_with('/')) {
        // Code Arena's own files are no part of the program.
        if path.starts_with(".code-arena/") || path.contains('\u{fffd}') || root.join(path).is_dir() {
            continue;
        }
        let was = git(root, &["show", "--no-ext-diff", "--no-textconv", &format!("{base}:{path}")], None).await.ok();
        // A link is its own text, never that of the file it leads to, which may not be the project's.
        let is_link = std::fs::symlink_metadata(root.join(path)).is_ok_and(|m| m.file_type().is_symlink());
        let is = if is_link { None } else { std::fs::read_to_string(root.join(path)).ok() };
        // The repository's line ends may not be the folder's.
        let was = match &is {
            Some(i) if i.contains("\r\n") => was.map(|w| w.replace("\r\n", "\n").replace('\n', "\r\n")),
            _ => was,
        };
        let part = part(path, was.as_deref(), is.as_deref());
        files.push(File { path: path.to_string(), was: was.is_some(), part });
    }
    Ok(files)
}

/// Comes back once a file written now has another time, in whole seconds, than those of the change have: Python takes
/// what it built before for a file of the same size and second.
async fn next_second(top: &Path, files: &[File]) {
    let second = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let times = files.iter().filter_map(|f| std::fs::symlink_metadata(top.join(&f.path)).ok()?.modified().ok());
    let Some(last) = times.map(second).max() else { return };
    // A file's time is of a coarser clock than the program's, and may be behind it by a tick (Linux: up to 10 ms).
    let tick = Duration::from_millis(50);
    // One of a time to come is not waited for.
    for _ in 0..30 {
        if second(std::time::SystemTime::now() - tick) > last {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The code of the change taken back in the worktree at `top`; how many files that touched.
async fn take_back(top: &Path, base: &str, files: &[File]) -> Result<usize, String> {
    let mut n = 0;
    next_second(top, files).await;
    for f in files {
        let at = top.join(&f.path);
        match &f.part {
            Part::Test | Part::Mixed | Part::Build => continue,
            Part::Text(t) => std::fs::write(&at, t).map_err(|e| format!("{}: {e}", f.path))?,
            Part::Whole if f.was => {
                git(top, &["--literal-pathspecs", "checkout", "-q", base, "--", &f.path], None).await?;
            }
            Part::Whole => std::fs::remove_file(&at).map_err(|e| format!("{}: {e}", f.path))?,
        }
        n += 1;
    }
    Ok(n)
}

fn names(files: &[File], of: fn(&Part) -> bool) -> Vec<&str> {
    files.iter().filter(|f| of(&f.part)).map(|f| f.path.as_str()).collect()
}

fn some(all: &[&str]) -> String {
    let mut out: Vec<String> = all.iter().take(10).map(ToString::to_string).collect();
    if all.len() > 10 {
        out.push(format!("and {} more", all.len() - 10));
    }
    out.join(", ")
}

/// It could not be told, and why.
fn cannot_tell(said: impl Into<String>) -> Ended {
    Ended { said: said.into(), code: UNFINISHED, ..Ended::default() }
}

/// Whatever keeps it from an answer is no answer: 1 says that the tests do not notice, and that alone.
pub async fn run(asked: Asked, desk: &mut Desk<'_>) -> Ended {
    tests_notice(asked, desk).await.unwrap_or_else(cannot_tell)
}

async fn tests_notice(asked: Asked, desk: &mut Desk<'_>) -> Result<Ended, String> {
    // Git would take it for an option of its own.
    if let Some(b) = asked.base.as_ref().filter(|b| b.trim().is_empty() || b.starts_with('-')) {
        return Err(format!("--base takes a branch or a commit, and {b:?} is neither."));
    }
    let crew = desk.crew()?;
    let root = crew.ctx.workspace.root().to_path_buf();
    has_commit(&root).await.map_err(|why| format!("Cannot tell what changed: {why}."))?;
    let base = match &asked.base {
        None => "HEAD".to_string(),
        Some(b) => git(&root, &["merge-base", b, "HEAD"], None)
            .await
            .map_err(|e| format!("The change cannot be told from {b}: {e}."))?
            .trim()
            .to_string(),
    };
    let what =
        asked.base.as_ref().map_or("the changes not committed yet".into(), |b| format!("what this branch adds to {b}"));
    let files = changed(&root, &base).await.map_err(|e| format!("The change could not be read: {e}."))?;
    if files.is_empty() {
        return Ok(cannot_tell(format!("There is nothing to try: {what} are none.")));
    }
    let taken = names(&files, |p| matches!(p, Part::Whole | Part::Text(_)));
    let mixed = names(&files, |p| *p == Part::Mixed);
    let mut notes = String::new();
    if !mixed.is_empty() {
        notes.push_str(&format!(
            "\nLeft as they are, since their code and their tests cannot be told apart: {}. (A Rust file is told apart when its tests are one `#[cfg(test)] mod` at its end.)",
            some(&mixed)
        ));
    }
    let built = names(&files, |p| *p == Part::Build);
    if !built.is_empty() {
        notes.push_str(&format!("\nLeft as they are, since the tests are built with them: {}.", some(&built)));
    }
    if taken.iter().all(|p| is_prose(p)) {
        let why = if !taken.is_empty() && mixed.is_empty() {
            "only text for people and tests changed"
        } else if mixed.is_empty() {
            "only tests and what they are built with changed"
        } else {
            "no code could be taken back alone"
        };
        return Ok(cannot_tell(format!("Cannot tell: {why}, so there is nothing for the tests to notice.{notes}")));
    }
    let Some(check) = ca_agent::verify::whole_check(&crew.ctx) else {
        return Ok(cannot_tell("Cannot tell: this project has no check that is known."));
    };
    may_run(&crew, &check).await.map_err(|why| format!("The project's check `{check}` was not run: {why}."))?;
    let apart = Apart::make(&crew, "test-strength", None, &desk.stop)
        .await
        .map_err(|why| format!("The tests are tried in a git worktree, and there is none: {why}."))?
        .passing();
    let done = tried(&asked, desk, &apart, &files, &base, &check).await;
    apart.discard().await;
    let (mut done, taken_back) = done?;
    if taken_back {
        done.said.push_str(&format!("\nTaken back: {}.{notes}", some(&taken)));
    }
    Ok(done)
}

const STOPPED: &str = "Stopped: the folder is as it was.";

/// What came of it, and whether the change's code was taken back for it.
async fn tried(
    asked: &Asked,
    desk: &Desk<'_>,
    apart: &Apart,
    files: &[File],
    base: &str,
    check: &str,
) -> Result<(Ended, bool), String> {
    let start = apart.mark()?;
    desk.tell(&format!("Running `{check}` with the change in place."));
    let with = apart.run(check, CHECK_TIME, true, &desk.stop).await;
    apart.back_to(&start)?;
    match with {
        Ran::Stopped => return Err(STOPPED.into()),
        Ran::Failed(text) => {
            let said = tail(&text, 1500).trim().to_string();
            return Ok((cannot_tell(format!("Cannot tell: `{check}` fails with the change in place.\n{said}")), false));
        }
        Ran::Passed(_) => {}
    }
    take_back(apart.top(), base, files).await?;
    desk.tell(&format!("Running `{check}` with the code of the change taken back and its tests kept."));
    let without = apart.run(check, CHECK_TIME, true, &desk.stop).await;
    next_second(apart.top(), files).await;
    apart.back_to(&start)?;
    let verdict = match without {
        Ran::Stopped => return Err(STOPPED.into()),
        Ran::Passed(_) => Verdict::NotNoticed,
        Ran::Failed(text) => read_failure(&text),
    };
    let (mut said, mut code) = match verdict {
        Verdict::Noticed(names) if names.is_empty() => ("The tests notice the change: the check fails without it.".to_string(), 0),
        Verdict::Noticed(names) => {
            let all: Vec<&str> = names.iter().map(String::as_str).collect();
            (format!("The tests notice the change: without it these fail: {}.", some(&all)), 0)
        }
        Verdict::NotNoticed => (
            "The tests do not notice the change: with its code taken back everything still passes. A test that fails without the change is missing.".to_string(),
            1,
        ),
        Verdict::CannotTell(why) => (format!("Cannot tell: {why}"), UNFINISHED),
    };
    let minutes = Duration::from_secs(asked.minutes * 60);
    let paths: Vec<&str> =
        files.iter().filter(|f| f.part != Part::Test && f.part != Part::Build).map(|f| f.path.as_str()).collect();
    let tools = mutants::installed(apart, &desk.p.agent.ctx.workspace, &paths, desk).await;
    if asked.mutants && tools.is_empty() && !desk.stop.asked() {
        said.push_str("\n--mutants tried nothing: for the files that changed, none of cargo-mutants, Stryker and mutmut is installed.");
    }
    for tool in tools {
        let name = tool.name();
        if !asked.mutants {
            let q = format!(
                "{said}\n\nHave {name} put small faults into the changed lines and see which no test notices, for {} minutes at most?",
                asked.minutes
            );
            if !desk.person.is_there() {
                said.push_str(&format!(
                    "\n{name} is installed and was not run: --mutants runs it on the changed lines."
                ));
                continue;
            }
            if !desk.person.yes(&q).await {
                if desk.stop.asked() {
                    return Err(STOPPED.into());
                }
                continue;
            }
        }
        if desk.stop.asked() {
            return Err(STOPPED.into());
        }
        let survived = tool.run(apart, base, &paths, minutes, desk).await;
        apart.back_to(&start)?;
        if desk.stop.asked() {
            return Err(STOPPED.into());
        }
        match survived {
            Err(why) => said.push_str(&format!("\n{name}: {why}.")),
            Ok((left, whole)) => {
                let cut = if whole { "" } else { " It did not get through all of them in its time." };
                if left.is_empty() {
                    said.push_str(&format!("\n{name}: no fault it tried went unnoticed.{cut}"));
                } else {
                    code = code.max(1);
                    said.push_str(&format!(
                        "\n{name}: {} fault{} that no test noticed:{cut}\n  {}",
                        left.len(),
                        if left.len() == 1 { "" } else { "s" },
                        left.join("\n  ")
                    ));
                }
            }
        }
    }
    Ok((Ended { said, code, ..Ended::default() }, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_flags_alone() {
        assert_eq!(Asked::read(""), Ok(Asked::default()));
        let a = Asked::read("--base main --mutants --minutes 3").expect("read");
        assert_eq!(a, Asked { base: Some("main".into()), mutants: true, minutes: 3 });
        for wrong in ["main", "--base", "--minutes 0", "--base --mutants"] {
            assert_eq!(Asked::read(wrong), Err(HOW.into()), "{wrong}");
        }
    }

    const TESTS: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";

    #[test]
    fn a_rust_files_tests_are_told_apart_when_they_are_one_module_at_its_end() {
        let is = format!("fn a() {{\n    2\n}}\n\n{TESTS}");
        assert_eq!(split(&is).map(|s| s.1), Some(TESTS));
        for not in [
            format!("{TESTS}\nfn after() {{\n}}\n"),
            format!("{TESTS}\n{TESTS}"),
            "#[cfg(test)]\nmod tests;\n".to_string(),
            "#[cfg(test)]\nfn helper() {\n}\n".to_string(),
        ] {
            assert_eq!(split(&not), None, "{not}");
        }
        // The tests are as they are now, the code as it was.
        let was = "fn a() {\n    1\n}\n";
        assert_eq!(part("src/a.rs", Some(was), Some(&is)), Part::Text(format!("fn a() {{\n    1\n}}\n\n{TESTS}")));
        let old = format!("{was}\n#[cfg(test)]\nmod tests {{\n}}\n");
        assert_eq!(part("src/a.rs", Some(&old), Some(&is)), Part::Text(format!("fn a() {{\n    1\n}}\n\n{TESTS}")));
        assert_eq!(part("src/a.rs", Some(was), Some("fn a() {}\n#[test]\nfn t() {}\n")), Part::Mixed);
        assert_eq!(part("src/a.rs", None, Some(&is)), Part::Mixed);
        // Only its tests changed: there is no code to take back, and so nothing they could have missed.
        for was in ["fn a() {\n    2\n}\n", "fn a() {\n    2\n}\n\n#[cfg(test)]\nmod tests {\n}\n"] {
            assert_eq!(part("src/a.rs", Some(was), Some(&is)), Part::Test, "{was}");
        }
    }

    #[tokio::test]
    async fn what_is_taken_back_is_not_of_the_same_second_as_what_was_there() {
        let d = tempfile::tempdir().expect("temp");
        let at = d.path().join("a.py");
        std::fs::write(&at, "a + b").expect("write");
        let second = || {
            let t = std::fs::metadata(&at).and_then(|m| m.modified()).expect("time");
            t.duration_since(std::time::UNIX_EPOCH).expect("time").as_secs()
        };
        let before = second();
        let files = [File { path: "a.py".into(), was: true, part: Part::Text("a - b".into()) }];
        assert_eq!(take_back(d.path(), "HEAD", &files).await, Ok(1));
        assert_ne!(second(), before);
        assert_eq!(std::fs::read_to_string(&at).expect("read"), "a - b");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_is_taken_back_and_not_the_file_it_leads_to() {
        let (d, out) = (tempfile::tempdir().expect("temp"), tempfile::tempdir().expect("temp"));
        let theirs = out.path().join("theirs.rs");
        std::fs::write(&theirs, format!("fn new() {{}}\n{TESTS}")).expect("write");
        std::fs::write(d.path().join("a.rs"), "fn a() {}\n").expect("write");
        std::fs::write(d.path().join("[id].ts"), "1").expect("write");
        std::fs::write(d.path().join("i.ts"), "1").expect("write");
        let git = |args: &'static [&'static str]| git(d.path(), args, None);
        git(&["init", "-q"]).await.expect("init");
        git(&["add", "."]).await.expect("add");
        git(&["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-qm", "x"]).await.expect("commit");
        std::fs::remove_file(d.path().join("a.rs")).expect("rm");
        std::os::unix::fs::symlink(&theirs, d.path().join("a.rs")).expect("link");
        std::fs::write(d.path().join("[id].ts"), "2").expect("write");
        let files = changed(d.path(), "HEAD").await.expect("changed");
        // What is no part of the change is let be, though a name in it could stand for this one.
        std::fs::write(d.path().join("i.ts"), "3").expect("write");
        assert_eq!(take_back(d.path(), "HEAD", &files).await, Ok(2));
        assert!(std::fs::read_to_string(&theirs).expect("read").starts_with("fn new()"));
        let read = |n: &str| std::fs::read_to_string(d.path().join(n)).expect("read");
        assert_eq!(["a.rs", "[id].ts", "i.ts"].map(read), ["fn a() {}\n", "1", "3"]);
    }

    #[test]
    fn what_is_taken_back_is_neither_a_test_nor_how_it_is_built() {
        for (path, is) in [
            ("tests/a.rs", Part::Test),
            ("src/a.test.ts", Part::Test),
            ("a_test.go", Part::Test),
            ("test_a.py", Part::Test),
            ("conftest.py", Part::Test),
            ("parse/testdata/one.golden", Part::Test),
            ("Cargo.lock", Part::Build),
            ("app/requirements-dev.txt", Part::Build),
            ("src/a.ts", Part::Whole),
            ("src/plain.rs", Part::Whole),
        ] {
            assert_eq!(part(path, Some("a"), Some("b")), is, "{path}");
        }
    }

    #[test]
    fn a_build_that_fails_is_not_a_test_that_noticed() {
        for text in [
            "error[E0425]: cannot find function `add`\nerror: could not compile `x`",
            "FAIL\texample.com/a [build failed]",
            "ImportError: cannot import name 'add'",
            "src/a.ts(3,1): error TS2304: Cannot find name 'add'.",
        ] {
            assert!(matches!(read_failure(text), Verdict::CannotTell(_)), "{text}");
        }
        let noticed = |t: &str| match read_failure(t) {
            Verdict::Noticed(n) => n,
            v => panic!("{v:?}"),
        };
        assert_eq!(noticed("test adds ... FAILED\ntest other ... ok\n"), ["adds"]);
        assert_eq!(noticed("--- FAIL: TestAdd (0.00s)\n"), ["TestAdd"]);
        assert_eq!(noticed("FAILED tests/test_a.py::test_add - assert 1 == 2\n"), ["tests/test_a.py::test_add"]);
        assert_eq!(noticed("FAIL: test_add (test_a.T)\n"), ["test_add (test_a.T)"]);
        assert_eq!(noticed("FAIL: test_add (test_a.T)\n\nFAILED (failures=1)\n"), ["test_add (test_a.T)"]);
        assert_eq!(noticed("something else"), Vec::<String>::new());
    }
}
