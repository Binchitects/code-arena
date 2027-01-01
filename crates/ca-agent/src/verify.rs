//! Work not checked. A turn that wrote code counts as checked only once a command that checks it passed after the last
//! change: a test, a build, a lint or a type check, the check of a plan's step, or the changed program itself, and it
//! ended with exit code 0. `ls` checks nothing, a failing test passes nothing, and `cargo test | tail` says nothing of
//! the test, since the code is the pager's. At the end of a turn that is not checked the model is sent back once to run
//! the command, and once more when the last check failed; then the turn ends, and the person is told what still fails.
//! Notes, data files and projects with no command to run never send it back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use ca_tools::code_index::affected::{Changed, Checks, checks};
use ca_tools::outline::failures::none_ran;
use ca_tools::project_check::known::{Known, bare, known, program};
use ca_tools::project_check::line::{Judged, Part, judge, parts};
use regex::Regex;

use crate::keep_plan::Ran;

/// The extensions of files that are code: a change to one is a change a test can show a fault in.
const CODE: &[&str] = &[
    "rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "c", "h", "cc", "cpp", "hpp", "cs", "rb",
    "php", "swift", "scala", "lua", "zig", "ex", "exs", "dart",
];
/// What a note holds of a failed check's lines.
const FAILING_LINES: usize = 8;
const FAILING_CHARS: usize = 1_200;
/// The characters of a command a note names.
const COMMAND_CHARS: usize = 160;
/// How long the index may take to look at the folder before the note names the whole suite only.
const INDEX_TIME: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether a file is code, by its extension.
pub fn is_code(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e.to_ascii_lowercase().as_str()))
}

/// The command that checks the project at `root`, from the file that marks how it is tested (see
/// [`ca_tools::project_check`]). None when nothing marks one.
pub fn test_command(root: &Path) -> Option<String> {
    ca_tools::project_check::of_root(root).map(|p| p.whole)
}

/// What to run for the files changed: the tests they reach first, then the whole suite. `ctx`: whose folder, index,
/// copies of the files as they were, and `verify.command`. Reads the disk: not for the turn's own thread.
pub fn what_to_run(ctx: &ca_tools::Context, files: &[PathBuf]) -> Checks {
    let root = ctx.workspace.root();
    let from = ca_workspace::name_below(root, ctx.workspace.cwd()).unwrap_or_default().replace('\\', "/");
    let changed: Vec<Changed> = files
        .iter()
        .filter_map(|f| {
            let path = ca_workspace::name_below(root, f)?.replace('\\', "/");
            let lines = ca_tools::changes::since(&ctx.checkpoints, f);
            Some(Changed { path, lines })
        })
        .collect();
    let index = ctx.index.as_ref().filter(|i| !i.is_off()).map(|i| {
        i.sync(Some(INDEX_TIME));
        i.files()
    });
    let mut c = checks(root, &from, &index.unwrap_or_default(), &changed, ctx.verify.as_deref());
    // A file outside the folder: the folder's own command, as ever.
    if c.then.is_none() && changed.is_empty() {
        c.then = test_command(root);
    }
    c
}

/// The project's check: `verify.command`, else the one its files call for.
pub fn whole_check(ctx: &ca_tools::Context) -> Option<String> {
    ctx.verify.clone().or_else(|| test_command(ctx.workspace.root()))
}

/// The commands that count as checks whatever they are: the plan's, and the person's own.
pub fn own_commands(plan: &ca_tools::plan::Plan, own: Option<&str>) -> Vec<String> {
    let steps = plan.steps.iter().flat_map(|s| [&s.check, &s.reproduce]).flatten();
    steps.filter(|c| !ca_tools::plan::is_prose(c)).cloned().chain(own.map(str::to_string)).collect()
}

/// How `what` went in a call that ran it, alone or as one of the commands of a line.
pub fn of_command(r: &Ran, what: &str) -> Judged {
    let Some(line) = r.command.as_deref().filter(|_| r.ran && r.name == "run_shell") else { return Judged::None };
    match ending(r) {
        Ending::Code(code) => as_named(line, what, code).unwrap_or_else(|| judge(line, code, &|p| is_named(p, what))),
        _ => Judged::None,
    }
}

/// [`of_command`] for the command that shows a fault: a run that found no test to run shows nothing.
pub fn shows(r: &Ran, what: &str) -> Judged {
    match of_command(r, what) {
        Judged::Passed if none_ran(&r.output) => Judged::Unknown,
        how => how,
    }
}

/// Whether a test runner that compiles is in the line: with no test in it, it was a build all the same.
fn builds(line: &str) -> bool {
    let all = ["cargo", "go", "dotnet", "mvn", "mvnw", "gradle", "gradlew"];
    parts(line).iter().any(|p| bare(&p.words).first().is_some_and(|w| all.contains(&program(w).as_str())))
}

/// What the turn's end says of the faults the plan's steps show, one line for each that was not said before.
pub fn proofs(before: &ca_tools::plan::Plan, now: &ca_tools::plan::Plan, wrote: bool) -> Vec<String> {
    let old = |n: u32| before.steps.iter().find(|s| s.number == n);
    now.steps
        .iter()
        .filter(|s| wrote || old(s.number).is_none_or(|o| o.proof != s.proof))
        .filter(|s| s.status != ca_tools::plan::DONE || old(s.number) != Some(s))
        .filter_map(|s| Some(format!("Step {} of the plan, {}.", s.number, s.proof_line()?)))
        .take(5)
        .collect()
}

/// The whole line is `what` (a `cd` before it does not make it another): its code is that of `what`, whatever is in it.
fn as_named(line: &str, what: &str, code: Option<i64>) -> Option<Judged> {
    let (said, what) = (normal(line), normal(what));
    let bare = said.strip_prefix("cd ").and_then(|r| r.split_once(" && ")).map(|(_, c)| c);
    if what.is_empty() || (said != what && bare != Some(what.as_str())) {
        return None;
    }
    Some(match code {
        Some(0) => Judged::Passed,
        Some(126 | 127 | 9009) => Judged::Unknown,
        _ => Judged::Failed,
    })
}

fn is_named(p: &Part, what: &str) -> bool {
    parts(what).as_slice() == [Part { dir: String::new(), ..p.clone() }]
}

fn normal(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches('`').to_string()
}

fn short(command: &str) -> String {
    let one = normal(command);
    if one.chars().count() <= COMMAND_CHARS {
        one
    } else {
        format!("{}…", one.chars().take(COMMAND_CHARS - 1).collect::<String>())
    }
}

/// What a turn takes for a check besides the commands everyone knows.
#[derive(Debug, Clone, Default)]
pub struct Own {
    /// The checks of the plan's steps, what shows its faults, and `verify.command`.
    pub commands: Vec<String>,
    /// The code files the turn wrote.
    pub written: Vec<PathBuf>,
}

/// A module of these files is imported by a Python program (or run by it, by its path).
fn imports(program: &str, files: &[PathBuf]) -> bool {
    files.iter().filter(|f| f.extension().is_some_and(|e| e == "py")).any(|f| {
        let mut stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if stem == "__init__" {
            stem = f.parent().and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        }
        let name = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let has = |l: &str| l.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == stem);
        !stem.is_empty()
            && program.split(['\n', ';']).map(str::trim).any(|l| {
                ((l.starts_with("import ") || l.starts_with("from ") || l.contains("import_module(")) && has(l))
                    || (l.contains("run_path(") && l.contains(&name))
            })
    })
}

impl Own {
    fn is(&self, p: &Part) -> bool {
        if self.commands.iter().any(|c| is_named(p, c)) {
            return true;
        }
        let words = bare(&p.words);
        let python = words.first().is_some_and(|w| program(w).starts_with("py"));
        if python {
            if let Some(code) = words.iter().position(|w| w == "-c").and_then(|i| words.get(i + 1)) {
                return imports(code, &self.written);
            }
            if !p.stdin.is_empty() && words.iter().skip(1).all(|w| w.starts_with('-')) {
                return imports(&p.stdin, &self.written);
            }
        }
        match known(words) {
            Known::Check => true,
            Known::Project => {
                self.written.iter().any(|f| f.extension().is_some_and(|e| ["rs", "go", "cs"].iter().any(|x| e == *x)))
            }
            Known::Program(file) => {
                let file = file.replace('\\', "/");
                let file = file.trim_start_matches("./");
                let at = |f: &str| self.written.iter().any(|w| w.ends_with(f) || w == Path::new(f));
                !file.is_empty()
                    && (at(file)
                        || (!p.dir.is_empty() && at(&format!("{}/{file}", p.dir.trim_start_matches("./"))))
                        || file.strip_suffix(".py").is_some_and(|m| at(&format!("{m}/__main__.py"))))
            }
            Known::Other => false,
        }
    }

    /// How the checks a command line runs went.
    fn line(&self, command: &str, code: Option<i64>) -> Judged {
        if let Some(j) = self.commands.iter().find_map(|c| as_named(command, c, code)) {
            return j;
        }
        judge(command, code, &|p| self.is(p))
    }

    /// The same for a Python program (`run_code`): it checks what it imports, and what it has a command check whose
    /// failure it does not pass over.
    fn code(&self, program: &str, ended_well: bool, output: &str) -> Judged {
        static RUN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r#"(?s)\b(subprocess\.(?:run|call|Popen)|check_call|check_output|os\.system|run_shell)\(\s*(?:\{?\s*["']?command["']?\s*[=:]\s*|args\s*=\s*)?(\[[^\]]*\]|[rf]?"(?:[^"\\]|\\.)*"|[rf]?'(?:[^'\\]|\\.)*')([^\n]*)"#,
            )
            .expect("run")
        });
        static TEXT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#""((?:[^"\\]|\\.)*)"|'((?:[^'\\]|\\.)*)'|(sys\.executable)"#).expect("text"));
        let mut found = Judged::None;
        for c in RUN.captures_iter(program) {
            let words = TEXT.captures_iter(&c[2]).map(|t| match (t.get(1).or(t.get(2)), t.get(3)) {
                (Some(w), _) => w.as_str().replace("\\\"", "\"").replace("\\'", "'"),
                _ => "python3".into(),
            });
            let line = if c[2].starts_with('[') {
                words.map(|w| ca_tools::project_check::quoted(&w)).collect::<Vec<_>>().join(" ")
            } else {
                words.collect()
            };
            let raises = c[1].starts_with("check_") || c[3].contains("check=True");
            let this = match &c[1] {
                // The result a tool's call gives begins with the code; it is known where the program says it.
                "run_shell" => {
                    let said: Vec<i64> = codes(output);
                    let code = said.iter().copied().find(|c| *c != 0).or(said.first().copied());
                    match (self.line(&line, Some(0)), code) {
                        (Judged::None, _) => Judged::None,
                        (_, None) => Judged::Unknown,
                        (_, code) => self.line(&line, code),
                    }
                }
                _ if raises => self.line(&line, Some(i64::from(!ended_well))),
                _ if self.line(&line, Some(0)) == Judged::None => Judged::None,
                _ => Judged::Unknown,
            };
            found = match (found, this) {
                (Judged::Failed, _) | (_, Judged::Failed) => Judged::Failed,
                (Judged::Unknown, _) | (_, Judged::Unknown) => Judged::Unknown,
                (Judged::None, x) | (x, _) => x,
            };
        }
        if found == Judged::None && imports(program, &self.written) {
            return if ended_well { Judged::Passed } else { Judged::Failed };
        }
        found
    }

    /// How the checks a call ran went. A command left running, or a call that ran none, says nothing.
    pub fn of(&self, r: &Ran) -> Judged {
        let Some(what) = r.command.as_deref().filter(|_| r.ran) else { return Judged::None };
        match r.name.as_str() {
            "run_shell" => match ending(r) {
                Ending::Code(c) => match self.line(what, c) {
                    Judged::Passed if none_ran(&r.output) && !builds(what) => Judged::None,
                    how => how,
                },
                Ending::Running if self.line(what, Some(0)) != Judged::None => Judged::Unknown,
                _ => Judged::None,
            },
            crate::code_mode::RUN_CODE => self.code(what, !r.error, &r.output),
            _ => Judged::None,
        }
    }
}

/// The exit codes an output names, each at the start of its line or of a text in quotes.
fn codes(output: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for (i, _) in output.match_indices(ca_tools::EXIT_CODE) {
        let digits: String =
            output[i + ca_tools::EXIT_CODE.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
        out.extend(digits.parse::<i64>());
    }
    out
}

/// How a command ended, from what its call gave.
enum Ending {
    /// With this code; `None`: stopped, on its limit or by a signal.
    Code(Option<i64>),
    Running,
    /// It never started.
    Not,
}

fn ending(r: &Ran) -> Ending {
    let first = r.output.lines().next().unwrap_or("");
    let number = |s: &str| s.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect::<String>().parse().ok();
    if let Some(rest) = first.strip_prefix(ca_tools::EXIT_CODE) {
        return Ending::Code(number(rest));
    }
    if first.starts_with("Stopped after ") || first.starts_with("Ended by a signal") {
        return Ending::Code(None);
    }
    if r.error || !r.background {
        return Ending::Not;
    }
    match first.split_once("ended already, with exit code ") {
        Some((_, code)) => Ending::Code(number(code)),
        None => Ending::Running,
    }
}

/// `Job 3 (cargo test): ended, exit code 0.`: the number and the code of a job that ended.
fn job_ended(output: &str) -> Option<Option<i64>> {
    let (_, code) = output.lines().find_map(|l| l.rsplit_once("): ended, exit code "))?;
    Some(code.trim_end_matches('.').parse().ok())
}

/// A check that did not pass: its command, and the lines of its output that say why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub command: String,
    pub lines: Vec<String>,
}

/// The lines of an output that name what failed; its last few where none does.
pub fn failing_lines(output: &str) -> Vec<String> {
    let lines = || output.lines().skip(1);
    let found: Vec<String> = ca_tools::text::command_error_lines(lines(), 1, FAILING_CHARS)
        .iter()
        .take(FAILING_LINES)
        .map(|l| ca_tools::text::without_number(l).to_string())
        .collect();
    if !found.is_empty() {
        return found;
    }
    let mut last: Vec<String> =
        lines().filter(|l| !l.trim().is_empty()).map(|l| l.chars().take(200).collect()).collect();
    last.drain(..last.len().saturating_sub(4));
    last
}

/// Why it is not known how the last check went.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Hidden {
    /// The line's exit code is not the check's.
    Code(String),
    /// It runs in the background.
    Running(String),
}

/// What a turn did, as far as checking its work goes.
#[derive(Debug, Default)]
pub struct Tracker {
    /// The code files written since the last check that passed, in the order first written.
    pending: Vec<PathBuf>,
    /// Every code file the turn wrote.
    written: Vec<PathBuf>,
    /// How many times code was written: what a job checked is known by it.
    edits: u64,
    /// Something ran since the last change; then why how it went is not known.
    ran: bool,
    hidden: Option<Hidden>,
    /// The last check failed, and none passed since; whether code was written after it.
    failed: Option<Failed>,
    edited_since: bool,
    /// Checks left running, by their job, with the edits made when each began, and whether the session goes on
    /// by itself when it ends.
    jobs: HashMap<String, (String, u64, bool)>,
    /// The model was sent back already in this turn: for a check not run, and for one that failed.
    sent: bool,
    sent_failed: bool,
    said: bool,
}

/// What the end of a turn sends back: the note for the model, and the line for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    pub note: String,
    pub notice: String,
}

impl Tracker {
    /// One call, in the order it ran: a check that passed clears what was written before it; a write of a code file
    /// adds to it. `commands`: the checks that are the turn's own (see [`Own::commands`]).
    pub fn call(&mut self, r: &Ran, commands: &[String]) {
        let own = Own { commands: commands.to_vec(), written: self.written.clone() };
        let command = r.command.clone().unwrap_or_default();
        if r.name == "command_output" {
            self.job(&command, &r.output, &own);
        } else if r.command.is_some() {
            self.ran = true;
            match own.of(r) {
                Judged::None => {}
                Judged::Unknown if r.name == "run_shell" && matches!(ending(r), Ending::Running) => {
                    let id: String =
                        r.output.trim_start_matches(ca_tools::JOB).chars().take_while(char::is_ascii_digit).collect();
                    let told = r.output.contains("You are told when it ends");
                    self.jobs.insert(id, (command.clone(), self.edits, told));
                    self.hidden = Some(Hidden::Running(short(&command)));
                }
                Judged::Unknown => {
                    let what = if r.name == "run_shell" { short(&command) } else { "the program you ran".into() };
                    self.hidden = Some(Hidden::Code(what));
                }
                how => self.checked(how == Judged::Passed, &command, r),
            }
        }
        for p in r.paths.iter().filter(|p| is_code(p)) {
            for list in [&mut self.pending, &mut self.written] {
                if !list.contains(p) {
                    list.push(p.clone());
                }
            }
            self.edits += 1;
            (self.ran, self.hidden) = (false, None);
            self.edited_since = true;
        }
    }

    fn checked(&mut self, passed: bool, command: &str, r: &Ran) {
        self.hidden = None;
        self.edited_since = false;
        if passed {
            self.pending.clear();
            self.failed = None;
        } else {
            let command =
                if r.name == crate::code_mode::RUN_CODE { "the program you ran".into() } else { short(command) };
            self.failed = Some(Failed { command, lines: failing_lines(&r.output) });
        }
    }

    /// A job asked about: one that ended is a check of the code as it was when it began.
    fn job(&mut self, id: &str, output: &str, own: &Own) {
        let Some(code) = job_ended(output) else { return };
        let Some((command, edits, _)) = self.jobs.remove(id) else { return };
        if edits != self.edits {
            return;
        }
        match own.line(&command, code) {
            Judged::None => {}
            Judged::Unknown => self.hidden = Some(Hidden::Code(short(&command))),
            how => {
                let r = Ran { name: "run_shell".into(), output: output.into(), ..Ran::default() };
                self.checked(how == Judged::Passed, &command, &r);
            }
        }
    }

    /// The code written since the last check that passed.
    pub fn pending(&self) -> &[PathBuf] {
        &self.pending
    }

    /// Every code file the turn wrote.
    pub fn written(&self) -> &[PathBuf] {
        &self.written
    }

    /// Whether the end of the turn may send the model back, so that what to run is worth finding out.
    pub fn asks(&self) -> bool {
        if self.failed.is_some() && !self.edited_since {
            return !self.sent_failed && !self.written.is_empty();
        }
        // A check with no time limit is at work: the session goes on by itself when it ends.
        let waits = self.jobs.values().any(|(_, edits, told)| *told && *edits == self.edits);
        !self.sent && !self.pending.is_empty() && !waits
    }

    /// What sends the model back, once for each case: code was written and no check of it passed since, or the last
    /// check failed. `run`: what checks the project; the model can run it (`can_run`) and the mode is not plan mode.
    pub fn nudge(&mut self, run: &Checks, can_run: bool, planning: bool) -> Option<Back> {
        if !self.asks() || !can_run || planning {
            return None;
        }
        if let Some(f) = self.failed.as_ref().filter(|_| !self.edited_since) {
            self.sent_failed = true;
            let lines = f.lines.iter().map(|l| format!("\n  {}", l.trim_end())).collect::<String>();
            return Some(Back {
                note: format!(
                    "(Code Arena: the last check, `{}`, failed and none passed since:{lines}\nFix it, or end your answer by saying what still fails and why.)",
                    f.command
                ),
                notice: format!(
                    "`{}` failed and nothing passed after it: the model is asked to look at it.",
                    f.command
                ),
            });
        }
        let line = run.line()?;
        self.sent = true;
        let n = self.pending.len();
        let files = if n == 1 { "file" } else { "files" };
        let state = match (&self.hidden, self.ran) {
            (Some(Hidden::Code(c)), _) => {
                format!("whether {} passed is not known (its exit code is hidden)", ticked(c))
            }
            (Some(Hidden::Running(c)), _) => format!("{} is still running", ticked(c)),
            (None, true) => "nothing you ran after the last change checks it".into(),
            (None, false) => "ran nothing after the last change".into(),
        };
        let by_name = if run.first.is_some() { " The first is found by name and may miss dynamic use." } else { "" };
        Some(Back {
            note: format!(
                "(Code Arena: you changed {n} {files} and {state}. {line} and say what it gave, or say why you did not.{by_name})"
            ),
            notice: "The turn wrote code and no check passed after it: the model is asked to run the tests.".into(),
        })
    }

    /// The command of the check that failed last, when code was written in the turn and none passed since.
    pub fn failing(&self) -> Option<String> {
        self.failed.as_ref().filter(|_| !self.written.is_empty()).map(|f| f.command.clone())
    }

    /// What the person is told as the turn ends, once: the check that failed last, when none passed since.
    pub fn still_fails(&mut self) -> Option<String> {
        let f = self.failed.as_ref().filter(|_| !self.said && !self.written.is_empty())?;
        self.said = true;
        let first = f.lines.first().map(|l| format!(": {}", l.trim())).unwrap_or_default();
        Some(if self.edited_since {
            format!("`{}` failed and was not run again after the last change{first}", f.command)
        } else {
            format!("The turn ends with `{}` failing{first}", f.command)
        })
    }
}

fn ticked(command: &str) -> String {
    if command.starts_with("the program") { command.into() } else { format!("`{command}`") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("temp");
        for (name, body) in files {
            let p = d.path().join(name);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, body).expect("write");
        }
        d
    }

    #[test]
    fn the_command_follows_the_file_that_marks_the_project() {
        let at = |files: &[(&str, &str)]| test_command(dir(files).path());
        assert_eq!(at(&[("Cargo.toml", "[package]")]).as_deref(), Some("cargo test"));
        assert_eq!(at(&[("go.mod", "module x")]).as_deref(), Some("go test ./..."));
        assert_eq!(at(&[("package.json", r#"{"scripts":{"test":"jest"}}"#)]).as_deref(), Some("npm test --silent"));
        assert_eq!(at(&[("package.json", r#"{"scripts":{"build":"tsc"}}"#)]), None, "no test script");
        assert_eq!(
            at(&[("package.json", r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#)]),
            None
        );
        assert_eq!(at(&[("pytest.ini", "[pytest]")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(at(&[("pyproject.toml", "[tool.pytest.ini_options]")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(
            at(&[("tests/test_a.py", "import unittest\nclass T(unittest.TestCase): pass")]).as_deref(),
            Some("python3 -m unittest discover -s tests")
        );
        assert_eq!(at(&[("test_b.py", "def test_x():\n    assert 1")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(at(&[("main.py", "print(1)"), ("NOTES.md", "x")]), None, "no marker, no command");
        assert_eq!(at(&[]), None);
        // Nested: a marker below the root is not the project's.
        assert_eq!(at(&[("sub/Cargo.toml", "[package]")]), None);
    }

    #[test]
    fn only_code_counts() {
        for f in ["a.rs", "x/b.PY", "c.ts", "d.go"] {
            assert!(is_code(Path::new(f)), "{f}");
        }
        for f in ["NOTES.md", "FINAL.txt", "data.json", "x.csv", "Makefile", "a.toml"] {
            assert!(!is_code(Path::new(f)), "{f}");
        }
    }

    fn made(tool: &str, command: &str, output: &str) -> Ran {
        Ran {
            name: tool.into(),
            ran: true,
            error: !output.starts_with("Exit code 0"),
            command: Some(command.into()),
            output: output.into(),
            ..Ran::default()
        }
    }

    fn sh(command: &str, code: i64) -> Ran {
        made("run_shell", command, &format!("Exit code {code}\nsome output"))
    }

    fn wrote(files: &[&str]) -> Ran {
        Ran {
            name: "write_file".into(),
            ran: true,
            wrote: true,
            paths: files.iter().map(PathBuf::from).collect(),
            ..Ran::default()
        }
    }

    fn run(command: &str) -> Checks {
        Checks { then: Some(command.into()), ..Checks::default() }
    }

    fn after(calls: &[Ran]) -> Tracker {
        let mut t = Tracker::default();
        for c in calls {
            t.call(c, &[]);
        }
        t
    }

    fn note(t: &mut Tracker) -> Option<String> {
        t.nudge(&run("cargo test"), true, false).map(|b| b.note)
    }

    #[test]
    fn code_written_and_not_run_is_sent_back_once() {
        let mut t = after(&[wrote(&["/p/a.py"]), wrote(&["/p/b.py", "/p/a.py"])]);
        let n = t.nudge(&run("python3 -m unittest"), true, false).expect("nudged").note;
        assert_eq!(
            n,
            "(Code Arena: you changed 2 files and ran nothing after the last change. Run `python3 -m unittest` and say what it gave, or say why you did not.)"
        );
        assert_eq!(note(&mut t), None, "at most once in a turn");
        assert_eq!(t.still_fails(), None);
    }

    #[test]
    fn the_tests_a_change_reaches_are_named_first() {
        let mut t = after(&[wrote(&["/p/a.py"])]);
        let both = Checks { first: Some("pytest a".into()), then: Some("pytest".into()), ..Checks::default() };
        let n = t.nudge(&both, true, false).expect("nudged").note;
        assert!(n.contains("Run `pytest a` first, then `pytest` and say what it gave"), "{n}");
        assert!(n.contains("found by name and may miss dynamic use"), "{n}");
    }

    #[test]
    fn only_a_check_that_passed_spares_the_turn() {
        for c in
            ["cargo test", "cd x && cargo clippy", "RUST_LOG=a cargo build 2>&1", "python3 /p/a.py", "python3 a.py"]
        {
            assert_eq!(note(&mut after(&[wrote(&["/p/a.py"]), sh(c, 0)])), None, "{c}");
        }
        for c in ["ls", "git status", "cat a.py", "python3 other.py"] {
            let n = note(&mut after(&[wrote(&["/p/a.py"]), sh(c, 0)])).expect(c);
            assert!(n.contains("nothing you ran after the last change checks it"), "{c}: {n}");
        }
        for c in ["cargo test | tail -5", "cargo test; echo ok", "cargo test || true"] {
            let n = note(&mut after(&[wrote(&["/p/a.py"]), sh(c, 0)])).expect(c);
            assert!(n.contains(&format!("whether `{c}` passed is not known")), "{n}");
        }
        assert!(note(&mut after(&[sh("cargo test", 0), wrote(&["/p/a.py"])])).is_some(), "changed after the run");
        // No test in it: only a runner that compiles checked something.
        let none = made("run_shell", "python3 -m unittest", "Exit code 0\nRan 0 tests in 0.000s\n\nOK\n");
        assert!(note(&mut after(&[wrote(&["/p/a.py"]), none])).is_some());
        // Nor where all that ran were left out by their own marks.
        let out = "Exit code 0\ns\n----\nRan 1 test in 0.000s\n\nOK (skipped=1)\n";
        let skipped = made("run_shell", "python3 -m unittest", out);
        assert_eq!(shows(&skipped, "python3 -m unittest"), Judged::Unknown);
        assert!(note(&mut after(&[wrote(&["/p/a.py"]), skipped])).is_some());
        let built = made("run_shell", "cargo test nope", "Exit code 0\nrunning 0 tests\n");
        assert_eq!(shows(&built, "cargo test nope"), Judged::Unknown, "it shows no fault mended");
        assert_eq!(shows(&sh("cargo test nope", 0), "cargo test nope"), Judged::Passed);
        assert_eq!(note(&mut after(&[wrote(&["/p/a.rs"]), built])), None);
    }

    #[test]
    fn a_check_that_failed_is_sent_back_once_with_its_lines_and_then_told() {
        let bad = made("run_shell", "cargo test", "Exit code 101\nrunning 1 test\ntest a ... FAILED\n");
        let mut t = after(&[wrote(&["/p/a.rs"]), bad.clone()]);
        let n = note(&mut t).expect("sent back");
        assert!(n.contains("`cargo test`, failed") && n.contains("test a ... FAILED"), "{n}");
        assert_eq!(note(&mut t), None, "once");
        t.call(&bad, &[]);
        assert_eq!(note(&mut t), None);
        assert_eq!(t.still_fails().as_deref(), Some("The turn ends with `cargo test` failing: test a ... FAILED"));
        assert_eq!(t.still_fails(), None, "said once");
        // What git.autoCommit waits on, though the person was told already.
        assert_eq!(t.failing().as_deref(), Some("cargo test"));
        let many = format!("Exit code 1\n{}", "test a ... FAILED\n".repeat(20));
        assert_eq!(failing_lines(&many), vec!["test a ... FAILED"; FAILING_LINES], "without their numbers");
        // Passed since: nothing to say.
        let mut t = after(&[wrote(&["/p/a.rs"]), bad.clone(), wrote(&["/p/a.rs"]), sh("cargo test", 0)]);
        assert_eq!((note(&mut t), t.still_fails(), t.failing()), (None, None, None));
        // Changed after it failed, and not run again: that case first.
        let mut t = after(&[wrote(&["/p/a.rs"]), bad.clone(), wrote(&["/p/a.rs"])]);
        assert!(note(&mut t).expect("not run").contains("ran nothing after"));
        t.call(&bad, &[]);
        assert!(note(&mut t).expect("failed").contains("failed and none passed since"));
        // A turn that only ran the tests answers what they gave.
        assert_eq!(note(&mut after(&[bad])), None);
    }

    #[test]
    fn a_plans_check_and_the_persons_command_count_whatever_they_are() {
        let own = ["./ok.py --all | sort".to_string(), "frob it".to_string()];
        let mut t = Tracker::default();
        t.call(&wrote(&["/p/a.rs"]), &own);
        t.call(&sh("cd x && ./ok.py --all | sort", 0), &own);
        assert_eq!(note(&mut t), None);
        t.call(&wrote(&["/p/a.rs"]), &own);
        t.call(&sh("echo a && frob it", 0), &own);
        assert_eq!(note(&mut t), None);
        t.call(&wrote(&["/p/a.rs"]), &own);
        t.call(&sh("frob it", 2), &own);
        assert!(note(&mut t).is_some());
    }

    #[test]
    fn a_command_left_running_is_no_pass_until_it_ended_well() {
        let job = |c: &str, out: &str| Ran { background: true, error: false, ..made("run_shell", c, out) };
        let start = job(
            "cargo test",
            "Job 2 runs in the background until stopped (stop_command with job 2). Its first output:\n",
        );
        let mut t = after(&[wrote(&["/p/a.rs"]), start.clone()]);
        assert!(t.asks());
        t.call(&made("command_output", "2", "Job 2 (cargo test): running.\n"), &[]);
        assert!(t.asks());
        t.call(&made("command_output", "2", "Job 2 (cargo test): ended, exit code 0.\nok"), &[]);
        assert!(!t.asks(), "it passed");
        // It checked the code as it was before the last change.
        let mut t = after(&[wrote(&["/p/a.rs"]), start, wrote(&["/p/a.rs"])]);
        t.call(&made("command_output", "2", "Job 2 (cargo test): ended, exit code 0.\nok"), &[]);
        assert!(t.asks());
        let ended = job("cargo check", "Job 3 ended already, with exit code 0. Its first output:\n");
        assert!(!after(&[wrote(&["/p/a.rs"]), ended]).asks());
        // One the session is told of when it ends is waited for.
        let long = job("cargo test", "Job 4 runs with no time limit. You are told when it ends, with its exit code");
        assert!(!after(&[wrote(&["/p/a.rs"]), long]).asks());
    }

    #[test]
    fn a_program_checks_what_it_imports_and_what_it_has_checked() {
        let code = |program: &str, output: &str, ok: bool| {
            let r = Ran { error: !ok, ..made("run_code", program, output) };
            Own { commands: vec![], written: vec!["/p/calc.py".into()] }.of(&r)
        };
        assert_eq!(code("from calc import add\nassert add(1, 2) == 3", "", true), Judged::Passed);
        assert_eq!(code("import calc\nassert 0", "AssertionError", false), Judged::Failed);
        assert_eq!(code("open('calc.py', 'w').write('x')", "", true), Judged::None, "writing it checks nothing");
        assert_eq!(code("print(1)", "1", true), Judged::None);
        let p = "import subprocess, sys\nsubprocess.run([sys.executable, '-m', 'pytest'], check=True)";
        assert_eq!(code(p, "", true), Judged::Passed);
        assert_eq!(code(p, "", false), Judged::Failed);
        assert_eq!(code("import subprocess\nr = subprocess.run('pytest -q', shell=True)", "", true), Judged::Unknown);
        let p = "print(arena.local.run_shell(command=\"cargo test\"))";
        assert_eq!(code(p, "Exit code 0\nok", true), Judged::Passed);
        assert_eq!(code(p, "Exit code 101\nFAILED", true), Judged::Failed);
        assert_eq!(code("arena.local.run_shell(command=\"cargo test\")", "", true), Judged::Unknown);
    }

    #[test]
    fn python_given_its_program_checks_what_it_imports() {
        let own = Own { commands: vec![], written: vec!["/p/calc.py".into()] };
        assert_eq!(own.line("python3 -c 'import calc; calc.go()'", Some(0)), Judged::Passed);
        assert_eq!(own.line("python3 - <<'E'\nimport calc\nE", Some(0)), Judged::Passed);
        assert_eq!(own.line("python3 -c 'print(1)'", Some(0)), Judged::None);
        assert_eq!(own.line("cargo run", Some(0)), Judged::None, "no Rust was changed");
    }

    #[test]
    fn notes_no_command_no_shell_and_plan_mode_never_send_it_back() {
        assert_eq!(note(&mut after(&[wrote(&["/p/NOTES.md", "/p/FINAL.txt", "/p/data.json"])])), None, "no code");
        assert_eq!(note(&mut Tracker::default()), None, "a read-only turn");
        let mut t = after(&[wrote(&["/p/a.rs"])]);
        assert_eq!(t.nudge(&Checks::default(), true, false), None, "nothing to run");
        assert_eq!(t.nudge(&run("cargo test"), false, false), None, "no tool to run it with");
        assert_eq!(t.nudge(&run("cargo test"), true, true), None, "plan mode");
        assert!(note(&mut t).is_some(), "none of those spent it");
    }
}
