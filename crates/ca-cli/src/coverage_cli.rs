//! Coverage of the lines that changed: `code-arena coverage --changed` (for people and CI, with an exit code) and
//! `/coverage` in a conversation. The project's own tool measures it, where it is installed; nothing is installed
//! here. The gaps are kept in the data folder, where the review of the change reads them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ca_tools::Context;
use ca_tools::code_index::affected::Changed;
use ca_tools::coverage::{Covered, GIVE_ONE, Report, covered, measure, reports};
use ca_tools::flaky::{from_of, run};
use ca_tools::project_check::{Project, in_folder, nearest};
use serde_json::json;

use crate::app::App;

/// One run of the tests at most.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(600);

/// `code-arena coverage`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Of the lines the branch changed, with what is not committed (what this command does in any case).
    #[arg(long)]
    pub changed: bool,
    /// Ends with exit code 1 when fewer than this many percent of the changed lines that can run were run.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=100))]
    pub min: Option<u8>,
    /// Reads this report (LCOV, Cobertura XML, a Go cover profile) and runs nothing (again for more).
    #[arg(long, value_name = "FILE")]
    pub report: Vec<PathBuf>,
    /// Compare with this commit or branch, not with where the branch left the default one.
    #[arg(long, value_name = "COMMIT")]
    pub since: Option<String>,
    #[arg(long)]
    pub json: bool,
}

/// What was measured, and what is to be said of the tests' run.
struct Measured {
    covered: Covered,
    notes: Vec<String>,
    /// The tests ran and did not all pass.
    failed: bool,
}

pub async fn command(app: &App, cwd: Option<&Path>, args: Args) -> anyhow::Result<i32> {
    let ctx = crate::tests_cli::here(app, cwd)?;
    let root = ctx.workspace.root().to_path_buf();
    let found = match ca_tools::changes::of_branch(&root, args.since.as_deref()).await {
        Ok(changed) => of(&ctx, changed, &args.report).await,
        Err(why) => Err(why),
    };
    let m = match found {
        Ok(m) => m,
        Err(why) => {
            if args.json {
                println!("{}", json!({ "error": why }));
            } else {
                eprintln!("{why}");
            }
            return Ok(2);
        }
    };
    if let Err(e) = m.covered.keep(&app.paths.data, &root) {
        eprintln!("What is not run could not be kept for the review: {e}");
    }
    if args.json {
        println!("{}", in_json(&m));
    } else {
        for n in &m.notes {
            println!("{n}");
        }
        println!("{}", m.covered.text());
    }
    Ok(exit(&m, args.min))
}

/// 0: measured, and enough of it, or there was nothing to measure (no code changed); 1: less than `min`, or the tests
/// failed; 2: nothing could be measured, none of the changed code being in the report.
fn exit(m: &Measured, min: Option<u8>) -> i32 {
    match min {
        _ if m.failed => 1,
        _ if m.covered.of == 0 && !m.covered.missing.is_empty() => 2,
        Some(n) if m.covered.percent() < f64::from(n) => 1,
        _ => 0,
    }
}

fn in_json(m: &Measured) -> serde_json::Value {
    let c = &m.covered;
    json!({
        "gaps": c.gaps, "ran": c.ran, "of": c.of, "percent": c.percent(), "missing": c.missing,
        "testsFailed": m.failed, "notes": m.notes,
    })
}

/// `/coverage [REPORT]`: of what the session changed, or of the branch where it changed nothing.
async fn in_chat(data: &Path, ctx: &Context, rest: &str) -> String {
    let root = ctx.workspace.root().to_path_buf();
    let kept = ctx.checkpoints.clone();
    let at = root.clone();
    let mut changed =
        tokio::task::spawn_blocking(move || ca_tools::changes::of_session(&kept, &at)).await.unwrap_or_default();
    let mut whose = "this session";
    if changed.is_empty() {
        whose = "the branch";
        changed = match ca_tools::changes::of_branch(&root, None).await {
            Ok(c) => c,
            Err(e) => return e,
        };
    }
    let report: Vec<PathBuf> = Some(rest.trim().trim_start_matches("--report").trim())
        .filter(|r| !r.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    match of(ctx, changed, &report).await {
        Ok(m) => {
            let _ = m.covered.keep(data, &root);
            let notes: String = m.notes.iter().map(|n| format!("{n}\n")).collect();
            format!("{notes}Changed in {whose}:\n{}", m.covered.text())
        }
        Err(e) => e,
    }
}

/// Whether a line is `/coverage` of the chat's own: a command or a skill of that name goes on being theirs.
pub fn is_ours(line: &str, sources: &[ca_agent::library::Source]) -> bool {
    line.split_whitespace().next() == Some("/coverage") && {
        let lib = ca_agent::library::load(sources);
        !lib.commands.iter().any(|c| c.name == "coverage") && !lib.skills.iter().any(|s| s.name == "coverage")
    }
}

/// What follows `/coverage` in a line.
fn rest_of(line: &str) -> &str {
    line.trim().strip_prefix("/coverage").unwrap_or_default().trim()
}

/// Said as it begins: the whole suite may take its time.
const BEGINS: &str = "Measuring what the tests run of the changed lines: this runs the whole suite.";

/// `/coverage` in the terminal's conversation, beside the keys: Esc or Ctrl+C stops it and what it runs.
pub async fn in_terminal(
    data: &Path,
    ctx: &Context,
    line: &str,
    ui: crate::ui::Ui,
    keys: &mut tokio::sync::mpsc::UnboundedReceiver<crossterm::event::Event>,
) {
    let rest = rest_of(line);
    if rest.is_empty() {
        ui.say(&format!("{BEGINS} Esc stops it."));
    }
    ui.say(&until_stopped(in_chat(data, ctx, rest), keys).await);
}

async fn until_stopped(
    work: impl Future<Output = String>,
    keys: &mut tokio::sync::mpsc::UnboundedReceiver<crossterm::event::Event>,
) -> String {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            said = &mut work => return said,
            Some(ev) = keys.recv() => if stops(&ev) {
                return "Stopped: nothing was measured.".into();
            }
        }
    }
}

/// Whether a key is one that stops what is waited for: Esc or Ctrl+C.
pub fn stops(ev: &crossterm::event::Event) -> bool {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
    let Event::Key(k) = ev else { return false };
    k.kind != KeyEventKind::Release
        && (k.code == KeyCode::Esc || (k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL)))
}

/// `/coverage` in the window, the page and the editor extension: apart from the session, which goes on meanwhile. What
/// it found is said when it ends. One at a time.
pub fn apart(data: PathBuf, ctx: Context, line: &str, say: impl Fn(&str) + Send + 'static) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNS: AtomicBool = AtomicBool::new(false);
    /// Free again however the run ended.
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            RUNS.store(false, Ordering::SeqCst);
        }
    }
    if RUNS.swap(true, Ordering::SeqCst) {
        return say("Coverage is being measured already: what it finds is said here.");
    }
    let done = Done;
    let rest = rest_of(line).to_string();
    if rest.is_empty() {
        say(&format!("{BEGINS} What it finds is said here."));
    }
    tokio::spawn(async move {
        let said = in_chat(&data, &ctx, &rest).await;
        drop(done);
        say(&said);
    });
}

/// `ctx` with `to` writable: the sandbox's commands have a `/tmp` of their own, where a report would be lost.
fn writing(ctx: &Context, to: &Path) -> Context {
    let mut ctx = ctx.clone();
    if let Some(s) = &ctx.sandbox {
        let mut s = (**s).clone();
        s.writable.push(std::fs::canonicalize(to).unwrap_or_else(|_| to.to_path_buf()));
        ctx.sandbox = Some(std::sync::Arc::new(s));
    }
    ctx
}

/// The coverage of `changed`: from the reports given, or else of the tests of each project changed, run now.
async fn of(ctx: &Context, changed: Vec<Changed>, given: &[PathBuf]) -> Result<Measured, String> {
    let root = ctx.workspace.root();
    let mut m = Measured { covered: Covered::default(), notes: vec![], failed: false };
    if changed.is_empty() {
        m.notes.push("Nothing changed.".into());
        return Ok(m);
    }
    // By project: the changed files, and the project where one is known.
    let mut projects: BTreeMap<String, (Option<Project>, Vec<Changed>)> = BTreeMap::new();
    for c in changed {
        let p = nearest(root, &c.path);
        let dir = p.as_ref().map(|p| p.dir.clone()).unwrap_or_default();
        projects.entry(dir).or_insert((p, vec![])).1.push(c);
    }
    if !given.is_empty() {
        let mut report = Report::default();
        for f in given {
            report.read(&ctx.workspace.cwd().join(f))?;
        }
        for (dir, (_, files)) in &projects {
            add(&mut m.covered, covered(&report, root, dir, files));
        }
        return Ok(m);
    }
    let mut measured = 0;
    let mut why = Vec::new();
    for (dir, (project, files)) in &projects {
        // A project where only notes changed is not run.
        let any = covered(&Report::default(), root, dir, files);
        if any.missing.is_empty() {
            continue;
        }
        let Some(project) = project else {
            why.push(format!("Nothing says how the tests of {} are run. {GIVE_ONE}", any.missing[0]));
            continue;
        };
        match one(ctx, project).await {
            Ok((report, failed)) => {
                measured += 1;
                if failed {
                    m.failed = true;
                    m.notes.push("Not every test passed: what the failing ones do not reach counts as not run.".into());
                }
                add(&mut m.covered, covered(&report, root, dir, files));
            }
            Err(e) => why.push(e),
        }
    }
    if measured == 0 && !why.is_empty() {
        return Err(why.join("\n"));
    }
    m.notes.extend(why);
    if measured == 0 {
        m.notes.push("No code changed.".into());
    }
    Ok(m)
}

fn add(to: &mut Covered, more: Covered) {
    to.gaps.extend(more.gaps);
    to.missing.extend(more.missing);
    to.ran += more.ran;
    to.of += more.of;
}

/// A folder of our own for a run's reports, gone when they were read.
struct Reports(PathBuf);

impl Reports {
    fn new() -> std::io::Result<Self> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("code-arena-coverage-{}-{now}", std::process::id()));
        // Not one that is there: it would be another's.
        std::fs::create_dir(&dir)?;
        Ok(Reports(dir))
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A project's tests run with its coverage tool: the report, and whether a test failed.
async fn one(ctx: &Context, project: &Project) -> Result<(Report, bool), String> {
    let to = Reports::new().map_err(|e| e.to_string())?;
    let ctx = &writing(ctx, &to.0);
    let how = measure(project, &to.0)?;
    let here = |c: &str| in_folder(&project.dir, &from_of(ctx), c);
    let get = |said: &str| format!("{said} To get the tool: {}. Nothing is installed for you. {GIVE_ONE}", how.get);
    if let Some(probe) = &how.probe
        && run(&here(probe), ctx, LIMIT).await.code != Some(0)
    {
        return Err(get(&format!(
            "The tool that measures this project's coverage is not installed (`{probe}` failed)."
        )));
    }
    let command = here(&how.command);
    let r = run(&command, ctx, LIMIT).await;
    if let Some(then) = &how.then {
        run(&here(then), ctx, LIMIT).await;
    }
    let found = reports(&how.report);
    let mut report = Report::default();
    for f in &found {
        report.read(f)?;
    }
    if report.is_empty() {
        let last = r.output.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("it said nothing");
        return Err(get(&format!("`{command}` made no coverage report: {}.", last.trim().trim_end_matches('.'))));
    }
    Ok((report, r.code != Some(0)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn context(files: &[(&str, &str)]) -> (tempfile::TempDir, Context) {
        let d = tempfile::tempdir().expect("temp");
        for (n, t) in files {
            let p = d.path().join(n);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, t).expect("write");
        }
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("workspace");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(60));
        (d, ctx)
    }

    #[tokio::test]
    async fn a_report_given_is_read_and_nothing_runs() {
        let (_d, ctx) = context(&[("a.py", "1\n2\n3\n"), ("cov.info", "SF:a.py\nDA:1,1\nDA:2,0\nDA:3,0\n")]);
        let m = of(&ctx, vec![Changed::whole("a.py")], &["cov.info".into()]).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.covered.text(), "a.py: 2-3 not run\n1 of 3 changed lines that can run were run (33%).");
        assert_eq!((exit(&m, None), exit(&m, Some(33)), exit(&m, Some(34))), (0, 0, 1));
        assert_eq!(in_json(&m)["gaps"]["a.py"], json!([[2, 3]]));
        assert!(of(&ctx, vec![Changed::whole("a.py")], &["none.info".into()]).await.is_err());
        // Nothing of the change is in the report: no share of it can be promised.
        let m = of(&ctx, vec![Changed::whole("b.py")], &["cov.info".into()]).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((exit(&m, None), exit(&m, Some(1)), exit(&m, Some(0))), (2, 2, 2));
    }

    #[test]
    fn a_report_can_be_written_from_the_sandbox() {
        let (_d, mut ctx) = context(&[]);
        assert!(writing(&ctx, Path::new("/x")).sandbox.is_none());
        ctx.sandbox = Some(Arc::new(ca_tools::sandbox::Sandbox {
            kind: ca_tools::sandbox::Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        }));
        let to = Reports::new().expect("made");
        let at = std::fs::canonicalize(&to.0).expect("real").display().to_string();
        let (_, args) = writing(&ctx, &to.0).command("sh", &[]);
        assert!(args.windows(3).any(|w| w[0] == "--bind" && w[1] == at && w[2] == at), "{args:?}");
    }

    #[tokio::test]
    async fn esc_and_ctrl_c_stop_it_and_other_keys_do_not() {
        use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
        let key = |c, m| Event::Key(KeyEvent::new(c, m));
        for stop in [key(KeyCode::Esc, KeyModifiers::NONE), key(KeyCode::Char('c'), KeyModifiers::CONTROL)] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            tx.send(key(KeyCode::Char('c'), KeyModifiers::NONE)).expect("sent");
            tx.send(stop).expect("sent");
            assert!(until_stopped(std::future::pending(), &mut rx).await.starts_with("Stopped"));
        }
        let (_tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(until_stopped(async { "found".to_string() }, &mut rx).await, "found");
    }

    #[tokio::test]
    async fn the_window_is_told_when_it_ends_and_goes_on_meanwhile() {
        let (d, ctx) = context(&[("cov.info", "SF:a.py\nDA:1,0\n")]);
        let p = ctx.workspace.root().join("a.py");
        ctx.checkpoints.begin(1);
        ctx.checkpoints.before_write(&p, &ca_tools::Owner::Session(Some(1)));
        std::fs::write(&p, "1\n").expect("write");
        ctx.checkpoints.wrote(&p);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let data = tempfile::tempdir().expect("temp");
        apart(data.path().into(), ctx, "/coverage cov.info", move |s| tx.send(s.to_string()).expect("sent"));
        assert!(rx.try_recv().is_err(), "it does not wait for it");
        let said = rx.recv().await.expect("said");
        assert!(said.starts_with("Changed in this session:\na.py: 1 not run"), "{said}");
        drop(d);
    }

    #[tokio::test]
    async fn a_project_with_no_known_tool_is_told_what_to_give() {
        let (_d, ctx) = context(&[("pom.xml", ""), ("A.java", "class A {}\n"), ("n.md", "x")]);
        let e = of(&ctx, vec![Changed::whole("A.java")], &[]).await.err().expect("an error");
        assert!(e.contains("--report FILE"), "{e}");
        let m = of(&ctx, vec![Changed::whole("n.md")], &[]).await.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(m.notes, ["No code changed."]);
    }
}
