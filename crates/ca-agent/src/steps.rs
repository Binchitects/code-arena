//! Steps at once (`run_steps`): steps of the plan that wait for nothing not done run together. A step that changes no
//! file goes to a read-only sub-agent; one that changes files goes to a worker in a git worktree of its own, made from
//! the project as it is now: it edits there, runs no command but its step's check, and its change comes back once that
//! check passed, merged into the project (`git apply --3way`), each file kept for `/rewind`. Each step ends done or
//! blocked, with why in its notes; a worktree whose step did not merge is kept for the person to look at.
//!
//! Before any worker starts, the checks are put to the session's policy as `run_shell` would put them, and those that
//! would ask go to the person in one question: a check refused or said no to never runs, and its step is blocked. The
//! workers' commands run in the session's sandbox, with their worktree writable too.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use ca_tools::commits::git;
use ca_tools::plan::{BLOCKED, DOING, DONE, PROPOSED, Plan, Step};
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::hooks::Hooks;
use crate::policy::{Answer, Approver, Decision, Mode, Policy, Question, Risk};
use crate::task::{Crew, TaskTool};

pub const MOST_AT_ONCE: usize = 4;

pub struct RunSteps {
    pub crew: Arc<Mutex<Option<Crew>>>,
}

/// A worker's questions: its step's own check runs; nothing else does (nobody is there to say yes).
struct OnlyItsCheck(Option<String>);

#[async_trait::async_trait]
impl Approver for OnlyItsCheck {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let (tool, subject) = (q.tool, q.subject);
        let same = |a: &str, b: &str| {
            a.split_whitespace().collect::<Vec<_>>() == b.trim_matches('`').split_whitespace().collect::<Vec<_>>()
        };
        Some(match &self.0 {
            Some(check) if tool == "run_shell" && same(subject, check) => Answer::Yes,
            _ => Answer::No,
        })
    }
}

/// A check as it runs: the backticks a plan may put round it are not part of it (in a shell they would run what it
/// prints).
fn command(check: &str) -> &str {
    check.trim().trim_matches('`').trim()
}

/// What came of the question before the workers start: the steps whose check may run, and why each refused one's
/// may not. A check that is no command in the project as it is (words, or a script not made yet) is not asked about
/// and never runs.
#[derive(Debug, Default, PartialEq)]
struct Consent {
    runs: Vec<u32>,
    refused: Vec<(u32, String)>,
}

impl Consent {
    fn refused(&self, step: u32) -> Option<&str> {
        self.refused.iter().find(|(n, _)| *n == step).map(|(_, why)| why.as_str())
    }
}

/// Each worker's check that is a command, put to the session's policy as `run_shell` would be (its kept rules, its mode
/// and Laya); those that would ask go to the person in one question, which offers no "always".
async fn consent(
    policy: &Policy,
    hooks: &Arc<Hooks>,
    approver: &Arc<dyn Approver>,
    steps: &[Step],
    root: &Path,
) -> Consent {
    let mut c = Consent::default();
    let mut asks: Vec<(u32, &str, Option<Risk>)> = Vec::new();
    for s in steps.iter().filter(|s| !s.files.is_empty()) {
        let Some(cmd) = s.check.as_deref().map(command).filter(|c| ca_tools::plan::is_command(c, root)) else {
            continue;
        };
        let decision = policy.decide("run_shell", Kind::Shell, cmd);
        let risk = match decision {
            Decision::Refuse(_) => None,
            _ => policy.risk("run_shell", cmd).await,
        };
        match crate::policy::weigh(decision, risk.as_ref()) {
            Decision::Run => c.runs.push(s.number),
            Decision::Refuse(why) => c.refused.push((s.number, format!("Its check `{cmd}` was not run: {why}."))),
            Decision::Ask => asks.push((s.number, cmd, risk)),
        }
    }
    if asks.is_empty() {
        return c;
    }
    let subject: Vec<String> = asks.iter().map(|(n, cmd, _)| format!("step {n}: {cmd}")).collect();
    let subject = subject.join("\n");
    let arguments =
        json!({"checks": asks.iter().map(|(n, cmd, _)| json!({"step": n, "command": cmd})).collect::<Vec<_>>()});
    let top = |r: &Risk| r.destructive.max(r.outside).max(r.network);
    let risk = asks.iter().filter_map(|a| a.2).max_by(|a, b| top(a).total_cmp(&top(b)));
    let title = crate::policy::title("run_steps", Kind::Shell);
    let q = Question {
        tool: "run_steps",
        subject: &subject,
        title: &title,
        arguments: &arguments,
        always: None,
        risk,
        timeless: false,
        background: false,
    };
    let answer = crate::turn::Agent::ask(hooks.clone(), approver.clone(), &q).await;
    for (n, cmd, _) in asks {
        let why = match answer {
            Some(Answer::Yes | Answer::Always) => {
                c.runs.push(n);
                continue;
            }
            Some(Answer::No) => crate::turn::SAID_NO.to_string(),
            None => format!(
                "this run cannot ask, and run_shell asks in {} mode. The person can run again with --mode yolo, or keep a rule that allows it",
                policy.mode.name()
            ),
        };
        c.refused.push((n, format!("Its check `{cmd}` was not run: {why}.")));
    }
    c
}

/// The folder one call's worktrees go in: made new, at a name nobody can take first, that only the person may enter.
/// It is not removed while it holds a worktree kept for the person.
fn steps_dir() -> std::io::Result<PathBuf> {
    let mut b = tempfile::Builder::new();
    b.prefix("code-arena-steps-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        b.permissions(std::fs::Permissions::from_mode(0o700));
    }
    Ok(b.tempdir()?.keep())
}

/// A worker's context: its worktree's workspace, and the session's sandbox with the worktree writable too (the project
/// stays writable, as for the session: the worktree's own git files are in the project's `.git`). With no sandbox its
/// check runs as the session's commands do, as the person.
fn worker_ctx(session: &Context, tree: &Path) -> std::io::Result<Context> {
    let ws = ca_workspace::Workspace::open(tree, &[])?;
    let mut ctx = Context::new(Arc::new(ws), session.shell.clone(), session.shell_timeout);
    ctx.sandbox = session.sandbox.as_ref().map(|s| Arc::new(s.writing(tree)));
    Ok(ctx)
}

/// The prompt of a step's sub-agent or worker; `check` is the command a worker may run, once the person allowed it.
fn prompt(plan: &Plan, step: &Step, worktree: Option<&Path>, check: Option<&str>) -> String {
    let mut p = format!("Carry out step {} of this plan, and only it: {}.\n", step.number, step.title);
    if !step.files.is_empty() {
        p.push_str(&format!("Its files: {}.\n", step.files.join(", ")));
    }
    if !step.symbols.is_empty() {
        p.push_str(&format!("What it changes: {}.\n", step.symbols.join(", ")));
    }
    if let Some(n) = &step.notes {
        p.push_str(&format!("Its notes: {n}\n"));
    }
    if let Some(c) = &step.check {
        p.push_str(&match (worktree, check) {
            (Some(_), Some(c)) => format!("Done means: {c}. When you have changed what it needs, run its check with run_shell exactly as written: `{c}` (no other command runs here).\n"),
            (Some(_), None) => format!("Done means: {c}. No command runs here, not even this check.\n"),
            (None, _) => format!("Done means: {c}\n"),
        });
    }
    p.push_str(match worktree {
        None => "You cannot change files: find out what the step asks, and report it plainly with the paths and lines it rests on.\n",
        Some(_) => "Change the files with edit_file and write_file. At the end, report in a few lines what you changed and how the check went.\n",
    });
    if let Some(t) = worktree {
        p.push_str(&format!("You work in a worktree of your own at {}: a copy of the project, apart from the person's. Change only what your step needs.\n", t.display()));
    }
    p.push_str(&format!("\nThe whole plan, for what is around your step:\n{}", plan.text()));
    p
}

/// The project as it is now, as a commit (what is changed and not committed kept: `git stash create`), else HEAD.
async fn basis(root: &Path) -> Result<String, String> {
    if let Ok(c) = git(root, &["stash", "create"], None).await
        && !c.trim().is_empty()
    {
        return Ok(c.trim().to_string());
    }
    git(root, &["rev-parse", "HEAD"], None)
        .await
        .map(|h| h.trim().to_string())
        .map_err(|_| "The repository has no commit yet: steps that change files run at once from one.".to_string())
}

/// (done, what came of it, its report)
type Ran = (bool, String, String);

async fn research(crew: &Crew, plan: &Plan, step: &Step, ctx: &Context) -> Ran {
    let mut c = crew.clone();
    c.policy.mode = Mode::Plan;
    c.approver = Arc::new(crate::policy::NoAsking);
    // Each step's sub-agent is told of by an id of its own, not by the call that runs the steps.
    let mut ctx = ctx.clone();
    ctx.call = ctx.call.map(|c| format!("{c}-step-{}", step.number));
    let o = TaskTool::new(Arc::new(Mutex::new(Some(c))))
        .run(json!({"description": format!("step {}", step.number), "prompt": prompt(plan, step, None, None)}), &ctx)
        .await;
    if o.is_error {
        (false, format!("Its sub-agent could not finish: {}", o.text), String::new())
    } else {
        (true, "Found out by a sub-agent: its report is below.".into(), o.text)
    }
}

/// A step that changes files, in a worktree of its own under `dir`; `may_check` when its check may run.
async fn worker(crew: &Crew, plan: &Plan, step: &Step, root: &Path, base: &str, dir: &Path, may_check: bool) -> Ran {
    let tree: PathBuf = dir.join(format!("step-{}", step.number));
    let check = step.check.as_deref().map(command).filter(|_| may_check);
    if let Err(e) = git(root, &["worktree", "add", "--detach", &tree.to_string_lossy(), base], None).await {
        return (false, format!("Its worktree could not be made: {e}"), String::new());
    }
    let mut keep = false;
    let ran = async {
        let ctx = match worker_ctx(&crew.ctx, &tree) {
            Ok(c) => c,
            Err(e) => return (false, format!("Its worktree could not be opened: {e}"), String::new()),
        };
        let mut c = crew.clone();
        // Commands run only for its check, once allowed, in the session's sandbox, in its own copy.
        c.ctx = ctx.clone();
        // "Always" said to run_code in the session holds here only as its sandbox allows (with none, it does not).
        c.policy.contain(ctx.sandbox.as_deref());
        c.policy.mode = Mode::AutoEdit;
        c.approver = Arc::new(OnlyItsCheck(check.map(str::to_string)));
        c.tools.retain(|t| !matches!(t.def().name.as_str(), "run_steps" | "stop_command" | "command_output"));
        let o = TaskTool::new(Arc::new(Mutex::new(Some(c))))
            .run(
                json!({"description": format!("step {}", step.number), "prompt": prompt(plan, step, Some(&tree), check)}),
                &ctx,
            )
            .await;
        if o.is_error {
            keep = true;
            return (
                false,
                format!("Its worker could not finish ({}); its worktree is kept: {}.", o.text, tree.display()),
                String::new(),
            );
        }
        // Its check, once allowed, run once more on what it left: done only when it passes.
        if let Some(check) = check {
            let r = ca_tools::RunShell.run(json!({"command": check, "timeout": 600}), &ctx).await;
            if r.is_error {
                keep = true;
                let tail: String = r.text.chars().rev().take(400).collect::<Vec<_>>().into_iter().rev().collect();
                return (
                    false,
                    format!(
                        "Its check `{check}` failed in its worktree ({}, kept for you to look at): {tail}",
                        tree.display()
                    ),
                    o.text,
                );
            }
        }
        match merge(&tree, base, root, &crew.ctx).await {
            Ok(()) => (
                true,
                match (check, &step.check) {
                    (Some(c), _) => {
                        format!("Changed in its worktree, its check `{c}` passed, and merged into the project.")
                    }
                    (None, Some(c)) => format!(
                        "Changed in its worktree and merged into the project; its check `{c}` is no command here, so it was not run."
                    ),
                    (None, None) => "Changed in its worktree and merged into the project.".into(),
                },
                o.text,
            ),
            Err(e) => {
                keep = true;
                (false, format!("{e}; its worktree is kept: {}.", tree.display()), o.text)
            }
        }
    }
    .await;
    if !keep {
        let _ = git(root, &["worktree", "remove", "--force", &tree.to_string_lossy()], None).await;
    }
    ran
}

/// The worker's change, from the basis, applied to the project (each file kept for `/rewind` first).
async fn merge(tree: &Path, base: &str, root: &Path, ctx: &Context) -> Result<(), String> {
    git(tree, &["add", "-A"], None).await?;
    let diff = git(tree, &["diff", "--cached", "--binary", base], None)
        .await
        .map_err(|e| format!("Its change could not be read: {e}"))?;
    if diff.trim().is_empty() {
        return Ok(());
    }
    let names = git(tree, &["diff", "--cached", "--name-only", base], None).await.unwrap_or_default();
    for n in names.lines().filter(|l| !l.trim().is_empty()) {
        ctx.checkpoints.before_write(&root.join(n.trim()));
    }
    git(root, &["apply", "--3way", "--binary", "--whitespace=nowarn", "-"], Some(&diff))
        .await
        .map(|_| ())
        .map_err(|e| format!("Its change does not merge into the project as it is now ({e})"))
}

#[async_trait::async_trait]
impl Tool for RunSteps {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_steps".into(),
            description: format!(
                "Runs 2 to {MOST_AT_ONCE} steps of your plan at once, those that wait for nothing not done: a step with no files to change goes to a read-only sub-agent; one with files goes to a worker in a git worktree of its own (a copy of the project), which edits there and runs only its step's check, and its change is merged into the project once that check passed. Each step ends done or blocked, with why. Steps that change files run at once only in auto-edit or yolo mode, and their checks run only as a command would: where one would ask, the person is asked once for all of them, and a step whose check is refused is blocked."
            ),
            parameters: json!({"type": "object", "properties": {"steps": {"type": "array", "items": {"type": "integer"}, "description": "The steps' numbers."}}, "required": ["steps"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, a: &Value) -> String {
        let n: Vec<String> =
            a.get("steps").and_then(Value::as_array).into_iter().flatten().map(|v| v.to_string()).collect();
        format!("steps {}", n.join(", "))
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let Some(crew) = self.crew.lock().ok().and_then(|c| c.clone()) else {
            return Output::error("Not set up in this run.");
        };
        let plan = ctx.plan.get();
        if plan.review.as_deref() == Some(PROPOSED) {
            return Output::error("The plan waits for the person's review: it is carried out once approved.");
        }
        let mut asked: Vec<u32> = args
            .get("steps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_u64())
            .map(|n| n as u32)
            .collect();
        asked.dedup();
        if !(2..=MOST_AT_ONCE).contains(&asked.len()) {
            return Output::error(format!(
                "run_steps runs 2 to {MOST_AT_ONCE} steps at once; carry one step out yourself."
            ));
        }
        let mut steps = Vec::new();
        for n in &asked {
            let Some(s) = plan.steps.iter().find(|s| s.number == *n) else {
                return Output::error(format!("The plan has no step {n}."));
            };
            if s.status == DONE || s.status == DOING {
                return Output::error(format!("Step {n} is {} already.", s.status));
            }
            if let Some(w) = s
                .depends_on
                .iter()
                .find(|d| plan.steps.iter().find(|x| x.number == **d).is_none_or(|x| x.status != DONE))
            {
                return Output::error(format!(
                    "Step {n} waits for step {w}, which is not done: run only steps that wait for nothing not done."
                ));
            }
            steps.push(s.clone());
        }
        let changing: Vec<u32> = steps.iter().filter(|s| !s.files.is_empty()).map(|s| s.number).collect();
        let root = ctx.workspace.root().to_path_buf();
        let mut base = String::new();
        let mut allowed = Consent::default();
        let mut dir = None;
        if !changing.is_empty() {
            if !matches!(crew.policy.mode, Mode::AutoEdit | Mode::Yolo) {
                return Output::error(format!(
                    "Steps that change files ({}) run at once only in auto-edit or yolo mode, where edits run without asking: carry them out one at a time.",
                    changing.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
                ));
            }
            if ca_tools::commits::top(&root).await.is_none() {
                return Output::error(
                    "Steps that change files run at once in git worktrees: this folder is not a git repository. Carry them out one at a time.",
                );
            }
            allowed = consent(&crew.policy, &crew.hooks, &crew.approver, &steps, &root).await;
            base = match basis(&root).await {
                Ok(b) => b,
                Err(e) => return Output::error(e),
            };
            dir = match steps_dir() {
                Ok(d) => Some(d),
                Err(e) => return Output::error(format!("The steps' worktrees have no folder: {e}")),
            };
        }
        (crew.say)(format!(
            "Running steps {} at once…",
            asked.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
        ));
        let mut doing = plan.clone();
        for s in doing.steps.iter_mut().filter(|s| asked.contains(&s.number)) {
            s.status = DOING.into();
        }
        ctx.plan.load(doing);
        let runs = futures_util::future::join_all(steps.iter().map(|s| {
            let (crew, plan, root, base, dir, allowed) = (&crew, &plan, &root, &base, &dir, &allowed);
            async move {
                match (dir, allowed.refused(s.number)) {
                    (Some(d), None) if !s.files.is_empty() => {
                        worker(crew, plan, s, root, base, d, allowed.runs.contains(&s.number)).await
                    }
                    (Some(_), Some(why)) if !s.files.is_empty() => (false, why.to_string(), String::new()),
                    _ => research(crew, plan, s, ctx).await,
                }
            }
        }))
        .await;
        // Gone once it holds no worktree kept for the person.
        if let Some(d) = &dir {
            let _ = std::fs::remove_dir(d);
        }
        let mut now = ctx.plan.get();
        let mut report = String::new();
        for (s, (done, said, rep)) in steps.iter().zip(runs) {
            if let Some(x) = now.steps.iter_mut().find(|x| x.number == s.number) {
                x.status = if done { DONE } else { BLOCKED }.into();
                let notes = match &x.notes {
                    Some(n) => format!("{n}\n{said}"),
                    None => said.clone(),
                };
                x.notes = Some(notes.chars().take(4000).collect());
            }
            report.push_str(&format!(
                "Step {} ({}): {}. {said}\n",
                s.number,
                s.title,
                if done { "done" } else { "blocked" }
            ));
            if !rep.trim().is_empty() {
                report.push_str(&rep.chars().take(8000).collect::<String>());
                report.push('\n');
            }
            report.push('\n');
        }
        report.push_str(&now.text());
        ctx.plan.set(now);
        let mut o = Output::ok(report.trim().to_string());
        o.wrote = changing
            .iter()
            .flat_map(|n| {
                steps.iter().filter(move |s| s.number == *n).flat_map(|s| s.files.iter().map(|f| root.join(f)))
            })
            .collect();
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::policy::{NoAsking, Rules};

    /// Says `answer` to every question, keeping each one's tool, subject and "always".
    #[cfg(unix)]
    struct Asked(Mutex<Vec<(String, String, Option<String>)>>, Option<Answer>);

    #[cfg(unix)]
    #[async_trait::async_trait]
    impl Approver for Asked {
        async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
            self.0.lock().expect("held").push((q.tool.into(), q.subject.into(), q.always.map(str::to_string)));
            self.1
        }
    }

    #[cfg(unix)]
    fn step(number: u32, files: &[&str], check: Option<&str>) -> Step {
        serde_json::from_value(
            json!({"number": number, "title": "t", "status": "todo", "files": files, "check": check}),
        )
        .expect("step")
    }

    /// A worker step per check (`true`, `test -d .`), a step that changes no file, and one whose check is words.
    #[cfg(unix)]
    fn steps() -> Vec<Step> {
        vec![
            step(2, &["a"], Some("true")),
            step(3, &["b"], Some("`test -d .`")),
            step(4, &[], Some("true")),
            step(5, &["c"], Some("the page loads")),
        ]
    }

    #[cfg(unix)]
    async fn asked(
        mode: Mode,
        rules: Value,
        answer: Option<Answer>,
    ) -> (Consent, Vec<(String, String, Option<String>)>) {
        let policy = Policy::new(mode, Rules::from_setting(&rules));
        let who = Arc::new(Asked(Mutex::default(), answer));
        let approver: Arc<dyn Approver> = who.clone();
        let c = consent(&policy, &Arc::default(), &approver, &steps(), Path::new(".")).await;
        let questions = who.0.lock().expect("held").clone();
        (c, questions)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn in_auto_edit_with_no_rule_the_checks_ask_in_one_question() {
        let (c, q) = asked(Mode::AutoEdit, json!({}), Some(Answer::Yes)).await;
        // Words are no command, and a step that changes no file runs none: neither is asked about.
        assert_eq!(q, [("run_steps".to_string(), "step 2: true\nstep 3: test -d .".to_string(), None)]);
        assert_eq!(c, Consent { runs: vec![2, 3], refused: vec![] });
        let (c, _) = asked(Mode::AutoEdit, json!({}), Some(Answer::Always)).await;
        assert_eq!(c.runs, [2, 3], "always is a yes, and nothing more");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_said_no_to_or_that_cannot_be_asked_about_does_not_run() {
        let (c, _) = asked(Mode::AutoEdit, json!({}), Some(Answer::No)).await;
        assert!(c.runs.is_empty());
        assert_eq!(c.refused(2), Some("Its check `true` was not run: The person said no to this call."));
        assert!(c.refused(3).is_some());
        let policy = Policy::new(Mode::AutoEdit, Rules::default());
        let approver: Arc<dyn Approver> = Arc::new(NoAsking);
        let c = consent(&policy, &Arc::default(), &approver, &steps(), Path::new(".")).await;
        assert!(c.runs.is_empty());
        assert!(c.refused(2).is_some_and(|w| w.contains("this run cannot ask, and run_shell asks in auto-edit mode")));
        // What runs a worker's check is told it only once allowed: with none, it says no.
        let q = Question {
            tool: "run_shell",
            subject: "true",
            title: "Run this command?",
            arguments: &Value::Null,
            always: None,
            risk: None,
            timeless: false,
            background: false,
        };
        assert_eq!(OnlyItsCheck(None).ask(&q).await, Some(Answer::No));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kept_rules_and_yolo_decide_without_asking() {
        let (c, q) = asked(Mode::AutoEdit, json!({"allow": ["run_shell(true)", "run_shell(test -d .)"]}), None).await;
        assert!(q.is_empty());
        assert_eq!(c.runs, [2, 3]);
        let (c, q) = asked(Mode::Yolo, json!({"deny": ["run_shell(test *)"]}), None).await;
        assert!(q.is_empty());
        assert_eq!(c.runs, [2]);
        assert!(
            c.refused(3).is_some_and(|w| w.starts_with("Its check `test -d .` was not run: a kept rule refuses it"))
        );
        // A chained check is not passed by a rule for its first part.
        let policy = Policy::new(Mode::AutoEdit, Rules::from_setting(&json!({"allow": ["run_shell(true*)"]})));
        let who = Arc::new(Asked(Mutex::default(), Some(Answer::No)));
        let approver: Arc<dyn Approver> = who.clone();
        let chained = [step(2, &["a"], Some("true && curl example.com"))];
        let c = consent(&policy, &Arc::default(), &approver, &chained, Path::new(".")).await;
        assert_eq!(who.0.lock().expect("held").len(), 1);
        assert!(c.runs.is_empty());
    }

    #[test]
    fn a_worker_runs_in_the_sessions_sandbox_with_its_worktree_writable() {
        let d = tempfile::tempdir().expect("temp");
        let tree = d.path().join("step-2");
        std::fs::create_dir_all(&tree).expect("mkdir");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let mut session = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        assert!(worker_ctx(&session, &tree).expect("ctx").sandbox.is_none(), "none where the session has none");
        session.sandbox = Some(Arc::new(ca_tools::sandbox::Sandbox {
            kind: ca_tools::sandbox::Kind::SandboxExec,
            network: false,
            writable: vec![PathBuf::from("/project")],
            hidden: vec![],
        }));
        let ctx = worker_ctx(&session, &tree).expect("ctx");
        let s = ctx.sandbox.expect("the session's sandbox");
        assert_eq!(s.writable, [PathBuf::from("/project"), std::fs::canonicalize(&tree).expect("canon")]);
        assert_eq!(ctx.workspace.cwd(), std::fs::canonicalize(&tree).expect("canon").as_path());
    }

    #[test]
    fn each_call_has_a_folder_of_its_own_that_only_the_person_may_enter() {
        let (a, b) = (steps_dir().expect("a"), steps_dir().expect("b"));
        assert_ne!(a, b);
        assert!(a.file_name().is_some_and(|n| n.to_string_lossy().starts_with("code-arena-steps-")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).expect("a").permissions().mode() & 0o777, 0o700);
        }
        for d in [a, b] {
            std::fs::remove_dir(d).expect("empty");
        }
    }

    #[test]
    fn a_check_runs_without_the_backticks_round_it() {
        assert_eq!(command(" `cargo test` "), "cargo test");
        assert_eq!(command("cargo test"), "cargo test");
    }
}
