//! Whether a test fails now and then: it is run a number of times with the tests of its file, and where it failed, a
//! few times alone. What it gave is said as it is (`failed 3 of 10; passes alone`) with each distinct message, and a
//! test found so is kept for the project, so that a failure of it elsewhere (a check of a pull request) is known for
//! what it is. A run is never repeated to turn it green: every one is counted.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_llm::ToolDef;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::code_index::affected::{command_of, file_command_of, find, tests_of};
use crate::code_index::fnv;
use crate::outline::failures::{
    Failure, Of, SKIPPED, all_skipped, failures, none_ran, none_ran_of, not_loaded, of, same,
};
use crate::project_check::known::{Known, bare, known, program};
use crate::project_check::line::parts;
use crate::{Context, EXIT_CODE, Kind, Output, RunShell, Tool, arg_str, arg_u64};

/// How often a test is run when nobody says, and at most; and alone, where it failed.
pub const RUNS: usize = 10;
pub const MOST_RUNS: usize = 50;
const ALONE: usize = 3;
/// One run's time, and all of them together.
pub const ONE_RUN: Duration = Duration::from_secs(300);
const ALL_RUNS: Duration = Duration::from_secs(600);
/// The distinct messages told, and the tests kept for a project.
const MOST_MESSAGES: usize = 5;
const MOST_KEPT: usize = 200;

/// One run of a test command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    /// The exit code; `None`: it was stopped on its limit, or by a signal.
    pub code: Option<i64>,
    pub output: String,
    pub took: Duration,
}

impl Ran {
    /// How the run as a whole went, when no single test of it is asked for.
    pub fn verdict(&self) -> Verdict {
        if self.code.is_some_and(|c| c != 0)
            && let Some(why) = not_loaded(&self.output)
        {
            return Verdict::Error(why);
        }
        match self.code {
            Some(0 | 4 | 5) if all_skipped(&self.output) => Verdict::Skipped(SKIPPED),
            Some(0) if none_ran(&self.output) => Verdict::Error("no test ran: is its name right?".into()),
            Some(0) => Verdict::Passed,
            Some(126 | 127 | 9009) => Verdict::Error(self.last("the program is not installed")),
            None => Verdict::Error("it was stopped on its time limit".into()),
            Some(4 | 5) if none_ran(&self.output) => Verdict::Error("no test ran: is its name right?".into()),
            Some(c) => match failures(&self.output).into_iter().next() {
                Some(f) => Verdict::Failed(f),
                // A build that broke, or a runner that could not begin.
                None => Verdict::Error(self.last(&format!("exit code {c}"))),
            },
        }
    }

    /// How the test `name` went in the run, `others` being the names of its file's tests, itself among them. `alone`:
    /// it was all that the run was asked for. It passed only where nothing says otherwise: another test's failure is
    /// not its own, one its own mark left out did not pass, and what no test of the file is named for is no answer.
    pub fn verdict_of(&self, name: &str, others: &[String], alone: bool) -> Verdict {
        let whole = self.verdict();
        if !matches!(whole, Verdict::Error(_))
            && let Of::Skipped(how) = of(&self.output, name, others)
        {
            return Verdict::Skipped(how);
        }
        match whole {
            // One whose own name ends as a file's does is named as passed all the same.
            Verdict::Passed
                if alone && none_ran_of(&self.output, true) && of(&self.output, name, others) != Of::Passed =>
            {
                Verdict::Error("no test ran: is its name right?".into())
            }
            Verdict::Failed(_) => match of(&self.output, name, others) {
                Of::Failed(f) => Verdict::Failed(f),
                Of::NotSaid(Some(f)) if alone => {
                    let why = if f.message.is_empty() { String::new() } else { format!(": {}", f.message) };
                    Verdict::Error(format!("the run failed, and not by this test: {}{why}", f.name))
                }
                Of::NotSaid(None) if alone && !others.iter().any(|o| same(o, name)) => {
                    Verdict::Error("no test of that name ran: is it right?".into())
                }
                Of::Passed | Of::NotSaid(_) | Of::Skipped(_) => Verdict::Passed,
            },
            v => v,
        }
    }

    fn last(&self, or: &str) -> String {
        let l = crate::text::command_error_lines(self.output.lines(), 1, 300).into_iter().next();
        let l = l.or_else(|| self.output.lines().rfind(|l| !l.trim().is_empty()).map(str::to_string));
        l.map(|l| crate::text::without_number(&l).chars().take(300).collect()).unwrap_or_else(|| or.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    Failed(Failure),
    /// Its own mark left it out, in these words after "it is": it neither passed nor failed.
    Skipped(&'static str),
    /// It says nothing of the test: a build that broke, a program that is not there, no such test, no time left.
    Error(String),
}

/// Runs a test command as run_shell does (its sandbox, its limits), without its result being taken for a plan step's.
pub async fn run(command: &str, ctx: &Context, limit: Duration) -> Ran {
    let mut ctx = ctx.clone();
    ctx.plan = Arc::new(crate::plan::PlanBook::default());
    let began = Instant::now();
    let limit = limit.as_secs().clamp(1, 600);
    let o = RunShell.run(json!({"command": command, "timeout": limit}), &ctx).await;
    let text = o.whole.unwrap_or(o.text);
    let (head, body) = text.split_once('\n').unwrap_or((&text, ""));
    let code = head
        .strip_prefix(EXIT_CODE)
        .and_then(|c| c.split(|c: char| !(c.is_ascii_digit() || c == '-')).next().and_then(|c| c.parse().ok()));
    // Not a command's end: the shell could not start, say, whose words are all there is.
    let output = if code.is_some() || head.starts_with("Stopped") || head.starts_with("Ended") { body } else { &text };
    Ran { code, output: output.to_string(), took: began.elapsed() }
}

/// What is run again and again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `FILE::NAME`, or the command as it was given.
    pub id: String,
    /// The test's own name, when it is one test.
    name: Option<String>,
    /// The command for its file (or the one given), and for the test alone.
    with_others: Option<String>,
    alone: Option<String>,
    /// The names of the file's tests.
    others: Vec<String>,
}

impl Target {
    /// Every command its runs are made of, as one line: what the rules, the hooks and the person are asked about.
    pub fn commands(&self) -> String {
        let all: Vec<&str> = [&self.with_others, &self.alone].into_iter().flatten().map(String::as_str).collect();
        match all[..] {
            [a, b] if a != b => format!("{a}; {b}"),
            _ => all.first().copied().unwrap_or_default().to_string(),
        }
    }
}

/// Whether a text is one plain command that checks: no pipe, no second command, nothing a shell puts in.
fn plain_check(text: &str) -> bool {
    // Never as another user: that is asked about each time, as run_shell's own.
    let other = |w: &String| matches!(program(w).as_str(), "sudo" | "doas" | "su" | "pkexec" | "run0" | "runas");
    let one = |c: &[crate::project_check::line::Part]| {
        c.len() == 1 && known(bare(&c[0].words)) == Known::Check && !c[0].words.iter().any(other)
    };
    !text.contains(['$', '`', '<', '>', '\n', ';', '|', '&', '(', ')', '%']) && one(&parts(text))
}

/// The test (or the command) a text means, its commands made for the folder `ctx` works in.
pub fn target(text: &str, ctx: &Context) -> Result<Target, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Say which test: FILE::NAME, its name, or a test command.".into());
    }
    if text.contains(' ') && plain_check(text) {
        return Ok(Target { id: text.into(), name: None, with_others: Some(text.into()), alone: None, others: vec![] });
    }
    let root = ctx.workspace.root();
    let index = ctx.index.clone().unwrap_or_else(|| crate::code_index::shared(root, None));
    index.sync_if_older(Duration::from_secs(2));
    let files = index.files();
    let (file, name) = find(root, &files, text)?;
    let from = from_of(ctx);
    let alone = command_of(root, &from, &file, &name);
    let with_others = file_command_of(root, &from, &file);
    if alone.is_none() && with_others.is_none() {
        return Err(format!("How one test of {file} is run is not known here: give the whole test command instead."));
    }
    sayable(&file)?;
    sayable(&name)?;
    Ok(Target {
        id: format!("{file}::{name}"),
        name: Some(name),
        with_others,
        alone,
        others: tests_of(root, &files, &file),
    })
}

/// The folder commands run in, from the root.
pub fn from_of(ctx: &Context) -> String {
    ca_workspace::name_below(ctx.workspace.root(), ctx.workspace.cwd()).unwrap_or_default().replace('\\', "/")
}

/// A name is given to a shell in quotes that a Unix one keeps whole. Windows' own shells read them otherwise, so a name
/// (a test's, or its file's) that holds what they would act on is not given to one.
pub fn sayable(name: &str) -> Result<(), String> {
    if cfg!(windows) && name.contains(['"', '$', '`', '%', '&', '|', '<', '>', '^']) {
        return Err(format!("The name {name:?} cannot be given to a command safely on Windows."));
    }
    Ok(())
}

/// What the runs of a test gave.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Found {
    pub failed: usize,
    pub runs: usize,
    /// The same alone, when it was run so.
    pub alone_failed: usize,
    pub alone_runs: usize,
    /// Each distinct message, with how often it was given.
    pub messages: Vec<(String, usize)>,
    /// When, in seconds since 1970.
    pub at: u64,
}

impl Found {
    /// It fails at times and passes at times.
    pub fn flaky(&self) -> bool {
        (self.failed > 0 && self.failed < self.runs)
            || (self.failed > 0 && self.alone_runs > 0 && self.alone_failed < self.alone_runs)
            || (self.failed == 0 && self.alone_failed > 0)
    }

    /// `failed 3 of 10; passes alone`.
    pub fn words(&self) -> String {
        let mut out = if self.failed == 0 {
            format!("passed {} of {}", self.runs, self.runs)
        } else {
            format!("failed {} of {}", self.failed, self.runs)
        };
        match (self.alone_failed, self.alone_runs) {
            (_, 0) => {}
            (0, _) if self.failed == 0 => {}
            (0, _) => out.push_str("; passes alone"),
            (f, n) if f == n && self.failed > 0 => out.push_str("; fails alone too"),
            (f, n) => out.push_str(&format!("; alone it failed {f} of {n}")),
        }
        out
    }

    pub fn text(&self, id: &str) -> String {
        let mut out = format!("{id}: {}", self.words());
        for (m, n) in &self.messages {
            out.push_str(&format!("\n  {n}x {m}"));
        }
        let says = match (self.failed, self.flaky()) {
            (0, true) => {
                "It passes beside the other tests of its file and fails without them: look for what they leave behind."
            }
            (0, _) => "It did not fail in these runs: that does not show that it never will.",
            (f, _) if f == self.runs && self.alone_runs > 0 && self.alone_failed == 0 => {
                "It fails each time beside the other tests of its file and passes without them: look for what they share."
            }
            (_, true) => {
                "It is flaky: a failure of it alone does not show that a change broke it, nor a pass that one mended it."
            }
            _ => "It fails each time: it is broken, not flaky.",
        };
        out.push('\n');
        out.push_str(says);
        out
    }

    fn message(&mut self, f: &Failure) {
        let at = if f.line > 0 { format!(" ({}:{})", f.file, f.line) } else { String::new() };
        let m =
            if f.message.is_empty() { "it failed and said nothing".to_string() } else { format!("{}{at}", f.message) };
        let room = self.messages.len() < MOST_MESSAGES;
        match self.messages.iter_mut().find(|(o, _)| *o == m) {
            Some((_, n)) => *n += 1,
            None if room => self.messages.push((m, 1)),
            None => {}
        }
    }
}

/// How the test went in a run, or the whole run where no test is named.
fn own(t: &Target, r: &Ran, alone: bool) -> Verdict {
    t.name.as_deref().map_or_else(|| r.verdict(), |name| r.verdict_of(name, &t.others, alone))
}

/// Why a look ends at a run that left the test out.
fn skipped(t: &Target, how: &str) -> String {
    match &t.name {
        Some(name) => format!("{name} is {how}"),
        None => format!("Every test of `{}` is {how}", t.id),
    }
}

/// Runs `t` `runs` times, then alone where it failed. `told`: after each run, how many were made and failed.
pub async fn look(
    t: &Target,
    runs: usize,
    ctx: &Context,
    told: &(dyn Fn(usize, usize) + Send + Sync),
) -> Result<Found, String> {
    let runs = runs.clamp(1, MOST_RUNS);
    let began = Instant::now();
    let left = || ALL_RUNS.saturating_sub(began.elapsed());
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut found = Found { at, ..Found::default() };
    let command = t.with_others.as_ref().or(t.alone.as_ref()).ok_or("There is nothing to run.")?;
    // Its file's tests may all pass without it, there being none of that name, so it is run alone once where nothing
    // names it. That run counts as one of those alone.
    let mut there = t.name.is_none() || t.with_others.is_none();
    while found.runs < runs && left() > Duration::from_secs(1) {
        let r = run(command, ctx, ONE_RUN.min(left())).await;
        let how = own(t, &r, t.with_others.is_none());
        if let (Verdict::Passed, false, Some(name)) = (&how, there, &t.name)
            && of(&r.output, name, &t.others) != Of::Passed
            && let Some(alone) = &t.alone
        {
            match own(t, &run(alone, ctx, ONE_RUN.min(left())).await, true) {
                Verdict::Error(why) => return Err(format!("`{alone}` could not run it: {why}")),
                Verdict::Skipped(how) => return Err(skipped(t, how)),
                Verdict::Passed => {}
                Verdict::Failed(f) => {
                    found.alone_failed = 1;
                    found.message(&f);
                }
            }
            found.alone_runs = 1;
        }
        there = true;
        match how {
            Verdict::Passed => {}
            Verdict::Skipped(how) => return Err(skipped(t, how)),
            Verdict::Failed(f) => {
                found.failed += 1;
                found.message(&f);
            }
            Verdict::Error(why) if found.runs == 0 => return Err(format!("`{command}` could not run it: {why}")),
            // The time ran out in the middle of a run: what was made before it counts.
            Verdict::Error(_) if r.code.is_none() && left() <= Duration::from_secs(1) => break,
            Verdict::Error(why) => {
                found.failed += 1;
                found.message(&Failure { message: why, ..Failure::default() });
            }
        }
        found.runs += 1;
        told(found.runs, found.failed);
    }
    if found.failed + found.alone_failed > 0
        && t.with_others.is_some()
        && let Some(alone) = &t.alone
    {
        while found.alone_runs < ALONE && left() > Duration::from_secs(1) {
            let r = run(alone, ctx, ONE_RUN.min(left())).await;
            match own(t, &r, true) {
                Verdict::Passed => {}
                Verdict::Failed(_) => found.alone_failed += 1,
                Verdict::Error(_) | Verdict::Skipped(_) => break,
            }
            found.alone_runs += 1;
        }
    }
    Ok(found)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    tests: BTreeMap<String, Found>,
}

/// Where a folder's flaky tests are kept.
pub fn kept_file(data: &Path, root: &Path) -> PathBuf {
    data.join("flaky").join(format!("{:016x}.json", fnv(root.to_string_lossy().as_bytes())))
}

fn kept(data: &Path, root: &Path) -> Kept {
    std::fs::read(kept_file(data, root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Keeps a flaky test for its project; one that failed no more in as many runs is forgotten.
pub fn keep(data: &Path, root: &Path, id: &str, found: &Found) -> std::io::Result<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut k = kept(data, root);
    if found.flaky() {
        k.tests.insert(id.to_string(), found.clone());
        while k.tests.len() > MOST_KEPT {
            let oldest = k.tests.iter().min_by_key(|(_, f)| f.at).map(|(i, _)| i.clone()).unwrap_or_default();
            k.tests.remove(&oldest);
        }
    } else if k.tests.get(id).is_none_or(|had| found.runs < had.runs) || k.tests.remove(id).is_none() {
        return Ok(());
    }
    let text = serde_json::to_vec_pretty(&k).map_err(std::io::Error::other)?;
    ca_core::durable::write_private(&kept_file(data, root), &text)
}

/// The tests kept as flaky that are among `names` (as a runner says them), by the id they are kept under, never by what
/// `names` says: those may come from a log that others wrote.
pub fn known_flaky(data: &Path, root: &Path, names: &[String]) -> Vec<(String, Found)> {
    let name_of = |id: &str| id.split_once("::").map_or(id.to_string(), |(_, n)| n.to_string());
    let of = |id: &str| names.iter().any(|n| same(id, n) || same(&name_of(id), n));
    kept(data, root).tests.into_iter().filter(|(id, _)| of(id)).collect()
}

pub const NAME: &str = "flaky_test";
/// The argument the commands of a call are put in, for those who judge it.
const COMMAND: &str = "command";

/// The `flaky_test` tool: one call that makes every run.
pub struct FlakyTest {
    /// Where what is found is kept; `None` keeps nothing.
    pub data: Option<PathBuf>,
}

#[async_trait::async_trait]
impl Tool for FlakyTest {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Runs one test many times to tell whether it is flaky: how often it failed, each distinct message, and whether it passes alone.".into(),
            parameters: json!({"type": "object", "properties": {
                "test": {"type": "string", "description": "FILE::NAME, its name, or a test command."},
                "runs": {"type": "integer", "description": "2 to 50 (default 10)."}
            }, "required": ["test"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    /// The commands it runs, so that the rules about commands are about them ([`FlakyTest::placed`] finds them).
    fn subject(&self, args: &Value) -> String {
        let of = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string();
        if of(COMMAND).is_empty() { of("test") } else { of(COMMAND) }
    }
    /// The commands of the test it names, put beside it: the project's files say them, not the model.
    fn placed(&self, mut args: Value, ctx: &Context) -> Result<Value, String> {
        let commands = target(arg_str(&args, "test").unwrap_or_default(), ctx)?.commands();
        if let Some(o) = args.as_object_mut() {
            o.insert(COMMAND.into(), commands.into());
        }
        Ok(args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let text = arg_str(&args, "test").unwrap_or_default().to_string();
        let runs = arg_u64(&args, "runs").map_or(RUNS, |n| (n as usize).clamp(2, MOST_RUNS));
        let at = ctx.clone();
        let t = match tokio::task::spawn_blocking(move || target(&text, &at)).await {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => return Output::error(e),
            Err(e) => return Output::error(e.to_string()),
        };
        // What was allowed is what runs: the project's files may say another command by now.
        if args.get(COMMAND).and_then(Value::as_str).is_some_and(|asked| asked != t.commands()) {
            return Output::error("How the project runs this test changed since it was asked about: call it again.");
        }
        let told = |n: usize, failed: usize| {
            if let (Some(p), Some(call)) = (&ctx.progress, &ctx.call) {
                (p.0)(call, n as f64, Some(runs as f64), &format!("run {n} of {runs}, {failed} failed"));
            }
        };
        match look(&t, runs, ctx, &told).await {
            Err(e) => Output::error(e),
            Ok(found) => {
                if let Some(data) = &self.data {
                    let _ = keep(data, ctx.workspace.root(), &t.id, &found);
                }
                Output::ok(found.text(&t.id))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_is_said_as_it_is() {
        let f = |failed, runs, alone_failed, alone_runs| Found {
            failed,
            runs,
            alone_failed,
            alone_runs,
            ..Found::default()
        };
        assert_eq!(f(3, 10, 0, 3).words(), "failed 3 of 10; passes alone");
        assert_eq!(f(0, 10, 0, 0).words(), "passed 10 of 10");
        assert_eq!(f(10, 10, 3, 3).words(), "failed 10 of 10; fails alone too");
        assert!(f(3, 10, 3, 3).flaky() && f(10, 10, 0, 3).flaky());
        assert!(!f(10, 10, 3, 3).flaky() && !f(0, 10, 0, 0).flaky() && !f(2, 2, 0, 0).flaky());
        assert!(f(10, 10, 3, 3).text("a").contains("broken, not flaky"));
        assert!(f(0, 10, 0, 0).text("a").contains("does not show"));
    }

    #[test]
    fn only_one_plain_test_command_is_run_as_it_is_given() {
        for c in ["cargo test -p a x", "python3 -m pytest -q tests", "npm test --silent"] {
            assert!(plain_check(c), "{c}");
        }
        for c in [
            "cargo test; rm -rf x",
            "cargo test $(id)",
            "cargo test | sh",
            "rm -rf x",
            "make test > /etc/x",
            "sudo make test",
            "env A=1 sudo -n cargo test",
            "cargo test\nid",
        ] {
            assert!(!plain_check(c), "{c}");
        }
        let t = FlakyTest { data: None };
        assert_eq!(t.subject(&json!({"test": "cargo test x"})), "cargo test x");
        assert_eq!(
            t.subject(&json!({"test": "a.rs::x", "command": "cargo test x; cargo test"})),
            "cargo test x; cargo test"
        );
    }

    /// The rules, the hooks and the question judge a call by its subject: it is what runs, not the test's name.
    #[tokio::test]
    async fn a_test_named_by_its_file_is_judged_by_the_commands_it_runs() {
        let (_d, ctx) = crate::testing::context();
        let root = ctx.workspace.root();
        std::fs::write(root.join("build.gradle"), "").expect("write");
        std::fs::write(root.join("CartTest.java"), "class CartTest {\n  @Test\n  void adds() {\n  }\n}\n")
            .expect("write");
        program(&root.join("gradlew"), "#!/bin/sh\necho ran > ran\n");
        std::fs::write(root.join("gradlew.bat"), "").expect("write");
        let tool = FlakyTest { data: None };
        let given = json!({"test": "CartTest::adds", "command": "true"});
        let args = tool.placed(given, &ctx).expect("found");
        assert_eq!(
            tool.subject(&args),
            "./gradlew test --tests CartTest; ./gradlew cleanTest test --tests CartTest.adds"
        );
        assert_eq!(tool.placed(args.clone(), &ctx).expect("again"), args);
        assert!(tool.placed(json!({"test": "TestNone"}), &ctx).is_err());
        let o = tool.run(json!({"test": "CartTest::adds", "command": "true"}), &ctx).await;
        assert!(o.is_error && !root.join("ran").exists(), "{}", o.text);
    }

    #[test]
    fn a_flaky_test_is_kept_and_known_by_its_runners_name_and_forgotten_when_it_holds() {
        let d = tempfile::tempdir().expect("temp");
        let root = Path::new("/w/x");
        let found = Found { failed: 2, runs: 10, ..Found::default() };
        keep(d.path(), root, "src/a.rs::tests::adds", &found).expect("kept");
        keep(d.path(), root, "src/a.rs::tests::broken", &Found { failed: 3, runs: 3, ..Found::default() })
            .expect("not kept");
        let known = |n: &str| known_flaky(d.path(), root, &[n.to_string()]).len();
        assert_eq!(
            (known("a::tests::adds"), known("tests::adds"), known("tests::broken"), known("tests::other")),
            (1, 1, 0, 0)
        );
        keep(d.path(), root, "src/a.rs::tests::adds", &Found { runs: 3, ..Found::default() }).expect("kept");
        assert_eq!(known("tests::adds"), 1, "fewer runs do not show that it holds");
        keep(d.path(), root, "src/a.rs::tests::adds", &Found { runs: 10, ..Found::default() }).expect("kept");
        assert_eq!(known("tests::adds"), 0);
        std::fs::write(kept_file(d.path(), root), "{broken").expect("write");
        assert_eq!(known("tests::adds"), 0);
    }

    #[test]
    fn its_definition_is_small() {
        let n = serde_json::to_string(&FlakyTest { data: None }.def()).expect("json").len();
        assert!(n <= 500, "{n} bytes");
    }

    /// A program of a test's own. A process of its own writes it: one this program had open could be held by a process
    /// another test is starting, and running it then fails with "Text file busy".
    fn program(path: &std::path::Path, text: &str) {
        if cfg!(windows) {
            return std::fs::write(path, text).expect("write");
        }
        let ok = std::process::Command::new("sh")
            .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
            .arg(path)
            .status()
            .expect("sh");
        assert!(ok.success());
    }

    /// A Gradle project whose `gradlew` is a script of ours: every third run of the whole test class fails, and one test
    /// alone never does. Being the project's own program, it needs no change to the tests' PATH, and Git's shell runs
    /// it on Windows too.
    #[tokio::test]
    async fn runs_are_counted_with_each_distinct_message_and_then_alone() {
        let (d, ctx) = crate::testing::context();
        let root = ctx.workspace.root();
        std::fs::write(root.join("build.gradle"), "").expect("write");
        std::fs::write(root.join("CartTest.java"), "class CartTest {\n  @Test\n  void adds() {\n  }\n}\n")
            .expect("write");
        let script = "#!/bin/sh\ncase \"$*\" in *CartTest.adds*) echo ok; exit 0;; esac\nn=$(cat n 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > n\nif [ $((n % 3)) = 0 ]; then echo 'CartTest > adds() FAILED'; echo '    java.lang.AssertionError: late at CartTest.java:3'; exit 1; fi\necho ok\n";
        program(&root.join("gradlew"), script);
        std::fs::write(root.join("gradlew.bat"), "").expect("write");
        let data = tempfile::tempdir().expect("temp");
        let tool = FlakyTest { data: Some(data.path().to_path_buf()) };
        let o = tool.run(json!({"test": "CartTest::adds"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert!(o.text.starts_with("CartTest.java::CartTest::adds: failed 3 of 10; passes alone\n  3x "), "{}", o.text);
        assert!(o.text.contains("late") && o.text.contains("CartTest.java:3"), "{}", o.text);
        assert_eq!(std::fs::read_to_string(root.join("n")).expect("count").trim(), "10", "each run was made once");
        assert_eq!(known_flaky(data.path(), root, &["CartTest > adds()".into()]).len(), 1);
        let o = tool.run(json!({"test": "TestNone"}), &ctx).await;
        assert!(o.is_error && o.text.contains("tests --list"), "{}", o.text);
        drop(d);
    }

    #[test]
    fn a_run_that_left_the_test_out_is_no_pass() {
        let ran = |code, output: &str| Ran { code: Some(code), output: output.into(), took: Duration::ZERO };
        let one =
            ran(0, "test tests::adds ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured\n");
        assert_eq!(one.verdict(), Verdict::Skipped(SKIPPED));
        assert_eq!(one.verdict_of("adds", &["adds".into()], true), Verdict::Skipped(SKIPPED));
        // Its neighbours ran, and one of them failed: it was left out all the same.
        let beside = "test tests::adds ... ignored\ntest tests::other ... FAILED\n\n---- tests::other stdout ----\n\nthread 'tests::other' panicked at src/a.rs:9:5:\nboom\n\ntest result: FAILED. 0 passed; 1 failed; 1 ignored; 0 measured\n";
        let others = ["adds".to_string(), "other".to_string()];
        assert_eq!(ran(101, beside).verdict_of("adds", &others, false), Verdict::Skipped(SKIPPED));
        assert!(matches!(ran(101, beside).verdict_of("other", &others, false), Verdict::Failed(_)));
        // What did not build says nothing of any test.
        assert!(matches!(ran(127, "").verdict_of("adds", &others, true), Verdict::Error(_)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_look_at_a_test_that_is_left_out_ends_at_the_first_run() {
        let (_d, ctx) = crate::testing::context();
        let root = ctx.workspace.root().to_path_buf();
        program(
            &root.join("run"),
            "#!/bin/sh\necho x >> ran\necho 'test a::adds ... ignored'\necho 'test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured'\n",
        );
        let t = Target {
            id: "src/a.rs::adds".into(),
            name: Some("adds".into()),
            others: vec!["adds".into()],
            with_others: Some("./run".into()),
            alone: None,
        };
        let e = look(&t, 5, &ctx, &|_, _| {}).await.expect_err("no count of it");
        assert!(e.contains("adds is skipped by its own mark"), "{e}");
        assert_eq!(std::fs::read_to_string(root.join("ran")).expect("ran").lines().count(), 1);
    }
}
