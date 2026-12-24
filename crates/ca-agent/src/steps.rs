//! Steps at once (`run_steps`): steps of the plan that wait for nothing not done run together. A step that changes no
//! file goes to a read-only sub-agent; one that changes files goes to a worker in a git worktree of its own, made from
//! the project as it is now: it edits there, runs no command but its step's check, and its change comes back once that
//! check passed, merged into the project (`git apply --3way`), each file kept for `/rewind`. Each step ends done or
//! blocked, with why in its notes; a worktree whose step did not merge is kept for the person to look at.
//!
//! Before any worker starts, the checks are put to the session's policy as `run_shell` would put them, and those that
//! would ask go to the person in one question: a check refused or said no to never runs, and its step is blocked. A
//! check of plain words is not run; one that cannot be told to be words or a command blocks its step. The workers'
//! commands run in the session's sandbox, with their worktree writable too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// A call runs: another waits for its report (two at once would ask at once, and mark the same plan).
    running: AtomicBool,
}

impl RunSteps {
    pub fn new(crew: Arc<Mutex<Option<Crew>>>) -> Self {
        Self { crew, running: AtomicBool::new(false) }
    }
}

/// Lets the next call run once this one ends, however it ends.
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// A worker's questions: its step's own check, exactly as the person allowed it, runs; nothing else does (nobody is
/// there to say yes). Backticks round the call are not taken away: in a shell they would run what the check prints.
struct OnlyItsCheck(Option<String>);

#[async_trait::async_trait]
impl Approver for OnlyItsCheck {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        // A read that asks (a file that may hold secrets) was put to nobody: not "the person said no".
        if q.tool == "read_file" {
            return None;
        }
        Some(match &self.0 {
            Some(check) if q.tool == "run_shell" && q.subject.trim() == check => Answer::Yes,
            _ => Answer::No,
        })
    }
    fn has_a_person(&self) -> bool {
        false
    }
}

/// A check as it runs: the backticks a plan may put round it are not part of it (in a shell they would run what it
/// prints).
fn command(check: &str) -> &str {
    check.trim().trim_matches('`').trim()
}

/// What a changing step's check is, before its worker starts.
#[derive(Debug, PartialEq)]
enum CheckIs {
    /// Plain words ("the page loads"): not run.
    Words,
    /// Put to the policy, and run once allowed.
    Command,
    /// Shell text whose first word is no command here: its step is blocked, not taken as done.
    Unclear,
}

/// Shell builtins a check may start with that no PATH has on every system (none of them an English word a check of
/// words would start with).
const BUILTINS: &[&str] = &["cd", ".", "pushd", "popd"];

/// What `check` is, in the project at `root`, for a step that changes `files`: a command on the PATH or a script
/// there; one starting with an assignment, a builtin, shell syntax, or a script the step may make; else words, unless
/// it chains or pipes.
fn check_is(check: &str, root: &Path, files: &[String]) -> CheckIs {
    if ca_tools::plan::is_command(check, root) {
        return CheckIs::Command;
    }
    let Some(first) = check.split_whitespace().next() else { return CheckIs::Words };
    let assigns = first.split_once('=').is_some_and(|(n, _)| {
        n.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
            && n.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    });
    let script = first.starts_with("./")
        || first.starts_with("../")
        || (first.contains('/') && files.iter().any(|f| f == first))
        || (first.contains('/') && Path::new(first).parent().is_some_and(|p| root.join(p).is_dir()));
    let syntax = first.starts_with(['(', '{', '$', '!', '[']) || BUILTINS.contains(&first);
    if assigns || script || syntax {
        CheckIs::Command
    } else if ["\n", "&&", "|", "$(", "`"].iter().any(|t| check.contains(t)) {
        CheckIs::Unclear
    } else {
        CheckIs::Words
    }
}

/// A check on one line of the question: a line break or a control character inside it is shown escaped (`\n`), and so
/// is a backslash (`\\`), so it cannot pass for the next step's check or for text that only looks the same, nor hide or
/// redraw what is around it.
fn one_line(check: &str) -> String {
    let hidden = |c: char| {
        c == '\\'
            || c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    check.chars().map(|c| if hidden(c) { c.escape_default().to_string() } else { c.to_string() }).collect()
}

/// What came of the question before the workers start: the steps whose check may run, and why each refused one's
/// may not. A check of plain words is not asked about and never runs.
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

/// Each worker's check that is a command, put to the session's policy as `run_shell` would be (the person's
/// PreToolUse hooks, kept rules, mode and Laya); those that would ask go to the person in one question, a line per
/// check, which offers no "always".
async fn consent(
    policy: &Policy,
    hooks: &Arc<Hooks>,
    approver: &Arc<dyn Approver>,
    steps: &[Step],
    root: &Path,
) -> Consent {
    // Watched from before the checks are decided, so that no change of the mode is missed while they wait.
    let changes = policy.live().map(|l| l.watch());
    let mut c = Consent::default();
    // (step, check, Laya's reading, why it cannot run unasked)
    let mut asks: Vec<(u32, &str, Option<Risk>, String)> = Vec::new();
    for s in steps.iter().filter(|s| !s.files.is_empty()) {
        let Some(cmd) = s.check.as_deref().map(command).filter(|c| !c.is_empty()) else { continue };
        let not_run = |why: &str| (s.number, format!("Its check `{}` was not run: {why}.", one_line(cmd)));
        match check_is(cmd, root, &s.files) {
            CheckIs::Words => continue,
            CheckIs::Unclear => {
                c.refused.push(not_run(
                    "it reads as shell text, but its first word is no command here, so it cannot pass. Write the check as a command this project has, or as plain words",
                ));
                continue;
            }
            CheckIs::Command => {}
        }
        // The person's hooks have their word on it as on the worker's own call; a rewrite of it is not taken here.
        let hook = if hooks.has("PreToolUse") {
            hooks
                .run("PreToolUse", "run_shell", json!({"tool_name": "run_shell", "tool_input": {"command": cmd}}))
                .await
        } else {
            Default::default()
        };
        if let Some(why) = hook.block {
            c.refused.push(not_run(&format!("a hook blocked it: {why}")));
            continue;
        }
        // A check run as root asks every time: a hook's "allow" does not spare it.
        let root = crate::policy::elevates(cmd);
        let decision = match (policy.decide("run_shell", Kind::Shell, cmd), hook.permission.as_deref()) {
            (Decision::Ask, Some("allow")) if !root => {
                policy.unasked("run_shell", cmd).map_or(Decision::Run, Decision::Refuse)
            }
            (Decision::Run, Some("ask")) => Decision::Ask,
            (d, _) => d,
        };
        let risk = match decision {
            Decision::Refuse(_) => None,
            _ => policy.risk("run_shell", cmd).await,
        };
        let unasked = match risk {
            _ if root => crate::policy::ROOT_REFUSAL.trim_end_matches('.').to_string(),
            Some(r) if decision == Decision::Run && r.asks() => {
                format!("this run cannot ask, and Laya reads it as risky ({})", r.line())
            }
            _ if hook.permission.as_deref() == Some("ask") => {
                "this run cannot ask, and a hook of the person's asks about it".into()
            }
            _ => format!(
                "this run cannot ask, and run_shell asks in {} mode. The person can run again with --mode yolo, or keep a rule that allows it",
                policy.mode().name()
            ),
        };
        match crate::policy::weigh(decision, risk.as_ref()) {
            // An "always" from before text of strangers came in asks once more, as for a call of run_shell. With no
            // word of why it cannot run unasked: where nobody can be asked it runs, as before.
            Decision::Run
                if hook.permission.as_deref() != Some("allow")
                    && approver.has_a_person()
                    && policy.asks_again("run_shell", Kind::Shell, cmd) =>
            {
                asks.push((s.number, cmd, risk, String::new()));
            }
            Decision::Run => c.runs.push(s.number),
            Decision::Refuse(why) => c.refused.push(not_run(&why)),
            Decision::Ask => asks.push((s.number, cmd, risk, unasked)),
        }
    }
    if asks.is_empty() {
        return c;
    }
    let subject: Vec<String> = asks.iter().map(|(n, cmd, ..)| format!("step {n}: {}", one_line(cmd))).collect();
    let subject = subject.join("\n");
    let arguments =
        json!({"checks": asks.iter().map(|(n, cmd, ..)| json!({"step": n, "command": cmd})).collect::<Vec<_>>()});
    let top = |r: &Risk| r.destructive.max(r.outside).max(r.network);
    let risk = asks.iter().filter_map(|a| a.2).max_by(|a, b| top(a).total_cmp(&top(b)));
    let again = asks.iter().all(|a| a.3.is_empty());
    let title = crate::policy::title("run_steps", Kind::Shell);
    let title = with_root(
        if again { format!("{title} {}", crate::policy::outside::WHY) } else { title },
        &asks.iter().filter(|a| crate::policy::elevates(a.1)).map(|a| a.0).collect::<Vec<_>>(),
    );
    let withdrawn = std::sync::OnceLock::new();
    let q = Question {
        tool: "run_steps",
        subject: &subject,
        title: &title,
        arguments: &arguments,
        always: None,
        risk,
        timeless: false,
        background: false,
        withdrawn: Some(&withdrawn),
        workspace: None,
        files: &[],
    };
    // A mode that refuses the checks now (plan) takes the question back, and none is run.
    let first = asks[0].1;
    let refuses = |p: &Policy| match p.ruled("run_shell", Kind::Shell, first) {
        Decision::Refuse(why) => Some(why),
        _ => None,
    };
    let asking =
        crate::turn::Agent::ask_while(policy, hooks.clone(), approver.clone(), &q, &withdrawn, changes, refuses);
    let answer = policy.within(again, crate::policy::outside::WAIT, &withdrawn, asking).await;
    if matches!(answer, Ok(Some(_))) && approver.has_a_person() {
        policy.person_is_here();
    }
    for (n, cmd, _, unasked) in asks {
        let why = match &answer {
            Ok(Some(Answer::Yes | Answer::Always)) => {
                c.runs.push(n);
                continue;
            }
            Ok(None) if unasked.is_empty() => {
                c.runs.push(n);
                continue;
            }
            Ok(Some(Answer::No)) => crate::turn::SAID_NO.to_string(),
            Ok(None) => unasked,
            Err(why) => why.clone(),
        };
        c.refused.push((n, format!("Its check `{}` was not run: {why}.", one_line(cmd))));
    }
    c
}

/// The question's title, saying which of the checks run as root (`root`: their steps).
fn with_root(title: String, root: &[u32]) -> String {
    let n: Vec<String> = root.iter().map(u32::to_string).collect();
    match n.as_slice() {
        [] => title,
        [one] => format!("{title} Step {one}'s runs as root."),
        [rest @ .., last] => format!("{title} Steps {} and {last} run as root.", rest.join(", ")),
    }
}

/// What a step's check runs with once allowed: its worktree's context, as root when it runs something as root (the
/// person allowed it as such: outside the sandbox, sudo's password asked of them); any other cannot gain root.
fn check_ctx(ctx: &Context, check: &str) -> Context {
    let mut c = ctx.clone();
    c.as_root = crate::policy::elevates(check);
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
    // A check allowed as root asks the person for sudo's password as the session would.
    ctx.root_password = session.root_password.clone();
    // Its worktree is another folder: the backlog stays the session's.
    ctx.backlog = session.backlog.clone();
    ctx.secrets = session.secrets.clone();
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
    c.policy.force(Mode::Plan);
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
        c.policy.force(Mode::AutoEdit);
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
        // The session made stricter while it worked: what it left is not checked nor merged (its edits after the
        // change were refused, so its change may be half made).
        if let Some(why) = mode_changed(crew, "its check was not run, nor its change merged") {
            keep = true;
            return (false, format!("{why}; its worktree is kept: {}.", tree.display()), o.text);
        }
        // Its check, once allowed, run once more on what it left: done only when it passes.
        if let Some(check) = check {
            let r = ca_tools::RunShell.run(json!({"command": check, "timeout": 600}), &check_ctx(&ctx, check)).await;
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
        // Again before the merge: its check may have run for minutes.
        let unmerged = if check.is_some() { "its check passed, but its change was not merged" } else { "its change was not merged" };
        if let Some(why) = mode_changed(crew, unmerged) {
            keep = true;
            return (false, format!("{why}; its worktree is kept: {}.", tree.display()), o.text);
        }
        match merge(&tree, base, root, &crew.ctx).await {
            // Nothing changed: done only where its check, a command, passed on the project as it was.
            Ok(false) => match check {
                Some(c) => (
                    true,
                    format!("It changed nothing in its worktree; its check `{c}` passed, so nothing was merged."),
                    o.text,
                ),
                None => (false, "It changed nothing in its worktree, so nothing was merged.".into(), o.text),
            },
            Ok(true) => (
                true,
                match (check, &step.check) {
                    (Some(c), _) => {
                        format!("Changed in its worktree, its check `{c}` passed, and merged into the project.")
                    }
                    (None, Some(c)) => format!(
                        "Changed in its worktree and merged into the project; its check `{c}` is plain words, not a command, so it was not run."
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

/// The session's mode, not a worker's forced copy, when it no longer lets steps change files at once: why, with
/// what was left undone (`left`) as the step stood.
fn mode_changed(crew: &Crew, left: &str) -> Option<String> {
    let mode = crew.policy.mode();
    (!matches!(mode, Mode::AutoEdit | Mode::Yolo))
        .then(|| format!("The mode changed to {} while it worked: {left}", mode.name()))
}

/// The worker's change, from the basis, applied to the project (each file kept for `/rewind` first): whether there
/// was one.
async fn merge(tree: &Path, base: &str, root: &Path, ctx: &Context) -> Result<bool, String> {
    // Not while a sub-agent changes the folder, nor two at once.
    let _alone = crate::task::folder_lock(root.to_path_buf()).lock_owned().await;
    git(tree, &["add", "-A"], None).await?;
    let diff = git(tree, &["diff", "--cached", "--binary", base], None)
        .await
        .map_err(|e| format!("Its change could not be read: {e}"))?;
    if diff.trim().is_empty() {
        return Ok(false);
    }
    let names = git(tree, &["diff", "--cached", "--name-only", base], None).await.unwrap_or_default();
    for n in names.lines().filter(|l| !l.trim().is_empty()) {
        ctx.checkpoints.before_write(&root.join(n.trim()), &ctx.owner);
    }
    let applied = git(root, &["apply", "--3way", "--binary", "--whitespace=nowarn", "-"], Some(&diff)).await;
    for n in names.lines().filter(|l| !l.trim().is_empty()) {
        ctx.checkpoints.wrote(&root.join(n.trim()));
    }
    applied.map(|_| true).map_err(|e| format!("Its change does not merge into the project as it is now ({e})"))
}

#[async_trait::async_trait]
impl Tool for RunSteps {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_steps".into(),
            description: format!(
                "Runs 2 to {MOST_AT_ONCE} steps of your plan at once, those that wait for nothing not done: a step with no files to change goes to a read-only sub-agent; one with files goes to a worker in a git worktree of its own (a copy of the project), which edits there and runs only its step's check, and its change is merged into the project once that check passed (a check of plain words is not run; shell text that is no command here blocks its step). Each step ends done or blocked, with why. Steps that change files run at once only in auto-edit or yolo mode, and their checks run only as a command would: where one would ask, the person is asked once for all of them, and a step whose check is refused is blocked. One call runs at a time."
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
        if self.running.swap(true, Ordering::SeqCst) {
            return Output::error("run_steps is running already: wait for its report, then run the next steps.");
        }
        let _running = Running(&self.running);
        let Some(mut crew) = self.crew.lock().ok().and_then(|c| c.clone()) else {
            return Output::error("Not set up in this run.");
        };
        // What the workers' changes merge into the project is the calling turn's to rewind.
        crew.ctx.owner = ctx.owner.within();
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
            if !matches!(crew.policy.mode(), Mode::AutoEdit | Mode::Yolo) {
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
            // The mode changed while the person was asked: no worker starts.
            let mode = crew.policy.mode();
            if !matches!(mode, Mode::AutoEdit | Mode::Yolo) {
                return Output::error(format!(
                    "The mode changed to {} while the checks waited: steps that change files run at once only in auto-edit or yolo mode. Nothing was run.",
                    mode.name()
                ));
            }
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
    async fn a_check_said_always_to_before_text_from_outside_came_asks_and_runs_where_nobody_can_be_asked() {
        let steps = [step(2, &["a"], Some("git fetch origin")), step(3, &["b"], Some("npm test"))];
        for (answer, runs) in [(Some(Answer::Yes), &[3, 2][..]), (Some(Answer::No), &[3]), (None, &[3, 2])] {
            let policy = Policy::new(Mode::Ask, Rules::default());
            policy.remember("run_shell", Kind::Shell, "git fetch origin");
            policy.remember("run_shell", Kind::Shell, "npm test");
            let who = Arc::new(Asked(Mutex::default(), answer));
            let approver: Arc<dyn Approver> = who.clone();
            let c = consent(&policy, &Arc::default(), &approver, &steps, Path::new(".")).await;
            assert_eq!((c.runs.len(), who.0.lock().expect("held").len()), (2, 0));
            policy.outside_text();
            let c = consent(&policy, &Arc::default(), &approver, &steps, Path::new(".")).await;
            assert_eq!(c.runs, runs, "{answer:?}");
            let asked = who.0.lock().expect("held").clone();
            assert_eq!(asked.len(), 1, "{asked:?}");
            assert_eq!(asked[0].1, "step 2: git fetch origin");
        }
    }

    /// Never answers; the mode is changed to `to` once it is asked, and what its question was taken back with is
    /// kept.
    #[cfg(unix)]
    struct ChangesTheMode(Arc<crate::policy::LiveMode>, Mode, Mutex<Option<String>>);

    #[cfg(unix)]
    #[async_trait::async_trait]
    impl Approver for ChangesTheMode {
        async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
            struct Ends<'a>(&'a Mutex<Option<String>>, Option<&'a std::sync::OnceLock<String>>);
            impl Drop for Ends<'_> {
                fn drop(&mut self) {
                    *self.0.lock().expect("held") = self.1.and_then(|w| w.get().cloned());
                }
            }
            let _ends = Ends(&self.2, q.withdrawn);
            self.0.set(self.1);
            std::future::pending().await
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checks_that_wait_are_taken_back_when_the_mode_changes_to_plan() {
        let live = crate::policy::LiveMode::new(Mode::AutoEdit);
        let mut policy = Policy::new(Mode::AutoEdit, Rules::default());
        policy.follow(live.clone());
        let who = Arc::new(ChangesTheMode(live, Mode::Plan, Mutex::default()));
        let approver: Arc<dyn Approver> = who.clone();
        let c = consent(&policy, &Arc::default(), &approver, &steps(), Path::new(".")).await;
        assert!(c.runs.is_empty());
        let why = c.refused(2).expect("refused");
        assert!(why.starts_with("Its check `true` was not run: The mode changed while this call waited"), "{why}");
        assert!(c.refused(3).is_some());
        let taken = who.2.lock().expect("held").clone().expect("taken back with why");
        assert!(taken.contains("plan mode"), "{taken}");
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
            withdrawn: None,
            workspace: None,
            files: &[],
        };
        assert_eq!(OnlyItsCheck(None).ask(&q).await, Some(Answer::No));
        // A read that asks was put to nobody: not answered for the person.
        let read = Question { tool: "read_file", subject: "x.pem", ..q };
        assert_eq!(OnlyItsCheck(None).ask(&read).await, None);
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
            hosts: None,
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

    #[tokio::test]
    async fn a_worker_runs_its_check_only_as_the_person_allowed_it_to_the_letter() {
        let q = |subject: &'static str| Question {
            tool: "run_shell",
            subject,
            title: "Run this command?",
            arguments: &Value::Null,
            always: None,
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        };
        let only = OnlyItsCheck(Some("true # rm -rf x".into()));
        assert_eq!(only.ask(&q("true # rm -rf x")).await, Some(Answer::Yes));
        assert_eq!(only.ask(&q(" true # rm -rf x\n")).await, Some(Answer::Yes));
        // The same words on two lines run the second: a comment no more.
        for other in ["true #\nrm -rf x", "true # rm\n-rf x", "true  # rm -rf x", "[no time limit] true # rm -rf x"] {
            assert_eq!(only.ask(&q(other)).await, Some(Answer::No), "{other:?}");
        }
        let only = OnlyItsCheck(Some("echo run sh -c id".into()));
        assert_eq!(only.ask(&q("echo run\nsh -c id")).await, Some(Answer::No));
        // In backticks the shell would run what the check prints.
        let only = OnlyItsCheck(Some("echo rm -rf x".into()));
        assert_eq!(only.ask(&q("`echo rm -rf x`")).await, Some(Answer::No));
    }

    #[cfg(unix)]
    #[test]
    fn a_check_is_a_command_words_or_unclear() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir(d.path().join("scripts")).expect("mkdir");
        let made = ["tools/new/check.sh".to_string()];
        for c in
            ["true", "cd sub && true", "CI=1 npm test", "./scripts/check.sh", "scripts/check.sh", "(cd web && true)"]
        {
            assert_eq!(check_is(c, d.path(), &[]), CheckIs::Command, "{c}");
        }
        assert_eq!(check_is("tools/new/check.sh --all", d.path(), &made), CheckIs::Command, "a script the step makes");
        let files = ["b.txt".to_string()];
        for c in ["the page loads", "UI/UX looks right", "coverage > 80%", "it builds; no warnings", "b.txt exists"] {
            assert_eq!(check_is(c, d.path(), &files), CheckIs::Words, "{c}");
        }
        for c in ["set up the route", "export the symbol", "source maps load"] {
            assert_eq!(check_is(c, d.path(), &[]), CheckIs::Words, "{c}");
        }
        for c in ["nosuchtool-here && true", "nosuchtool-here | sh", "nosuchtool-here\ntrue"] {
            assert_eq!(check_is(c, d.path(), &[]), CheckIs::Unclear, "{c}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn every_check_that_may_be_a_command_is_asked_about_on_a_line_of_its_own() {
        let policy = Policy::new(Mode::AutoEdit, Rules::default());
        let who = Arc::new(Asked(Mutex::default(), Some(Answer::Yes)));
        let approver: Arc<dyn Approver> = who.clone();
        let steps = [
            step(2, &["a"], Some("true\n:\n:")),
            step(3, &["b"], Some("cd sub && true")),
            step(4, &["c"], Some("./scripts/check.sh")),
            step(5, &["d"], Some("nosuchtool-here && true")),
        ];
        let c = consent(&policy, &Arc::default(), &approver, &steps, Path::new(".")).await;
        let q = who.0.lock().expect("held").clone();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].1, "step 2: true\\n:\\n:\nstep 3: cd sub && true\nstep 4: ./scripts/check.sh");
        assert_eq!(c.runs, [2, 3, 4]);
        assert!(c.refused(5).is_some_and(|w| w.contains("its first word is no command here")), "{c:?}");
    }

    /// Laya that reads every command as destroying something.
    #[cfg(unix)]
    struct Alarmed;
    #[cfg(unix)]
    #[async_trait::async_trait]
    impl crate::policy::CommandCheck for Alarmed {
        async fn check(&self, _command: &str) -> Option<Risk> {
            Some(Risk { destructive: 0.96, outside: 0.1, network: 0.0 })
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_that_cannot_be_asked_about_says_what_asks() {
        let approver: Arc<dyn Approver> = Arc::new(NoAsking);
        let mut policy = Policy::new(Mode::Yolo, Rules::default());
        policy.laya = Some(crate::policy::Laya(Arc::new(Alarmed)));
        let c = consent(&policy, &Arc::default(), &approver, &[step(2, &["a"], Some("true"))], Path::new(".")).await;
        let why = c.refused(2).unwrap_or_default();
        assert!(why.contains("Laya reads it as risky (Laya: destructive 96%"), "{why}");
        assert!(!why.contains("--mode yolo"), "{why}");
        // The person's PreToolUse hooks have their word, as on the worker's own call.
        let (list, problems) = crate::hooks::parse(
            &json!({"PreToolUse": [{"matcher": "run_shell", "hooks": [{"type": "command", "command":
                "grep -q touch && { echo 'no touching' >&2; exit 2; } || echo '{\"hookSpecificOutput\":{\"permissionDecision\":\"ask\"}}'"}]}]}),
            "test",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let hooks = Arc::new(Hooks { list, cwd: std::env::temp_dir(), session: "s1".into(), project_vars: vec![] });
        let policy = Policy::new(Mode::Yolo, Rules::default());
        let steps = [step(2, &["a"], Some("true")), step(3, &["b"], Some("touch made"))];
        let c = consent(&policy, &hooks, &approver, &steps, Path::new(".")).await;
        assert!(c.runs.is_empty(), "{c:?}");
        assert!(c.refused(2).is_some_and(|w| w.contains("a hook of the person's asks about it")), "{c:?}");
        assert!(c.refused(3).is_some_and(|w| w.contains("a hook blocked it: no touching")), "{c:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_run_as_root_asks_in_yolo_mode_past_a_hooks_allow() {
        let (list, problems) = crate::hooks::parse(
            &json!({"PreToolUse": [{"hooks": [{"type": "command", "command":
                "cat >/dev/null; echo '{\"hookSpecificOutput\":{\"permissionDecision\":\"allow\"}}'"}]}]}),
            "test",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let hooks = Arc::new(Hooks { list, cwd: std::env::temp_dir(), session: "s1".into(), project_vars: vec![] });
        let policy = Policy::new(Mode::Yolo, Rules::from_setting(&json!({"allow": ["run_shell"]})));
        let steps = [step(2, &["a"], Some("env sudo true")), step(3, &["b"], Some("true"))];
        let approver: Arc<dyn Approver> = Arc::new(NoAsking);
        let c = consent(&policy, &hooks, &approver, &steps, Path::new(".")).await;
        assert_eq!(c.runs, [3], "{c:?}");
        assert!(c.refused(2).is_some_and(|w| w.contains("runs as root")), "{c:?}");
        // Asked, it is the person's to allow, with no "always".
        let who = Arc::new(Asked(Mutex::default(), Some(Answer::Yes)));
        let approver: Arc<dyn Approver> = who.clone();
        let c = consent(&policy, &hooks, &approver, &steps, Path::new(".")).await;
        assert_eq!(c.runs, [3, 2], "{c:?}");
        assert_eq!(who.0.lock().expect("held").clone(), [("run_steps".into(), "step 2: env sudo true".into(), None)]);
    }

    /// A check allowed as root runs as one, with who asks for sudo's password; any other as before.
    #[test]
    fn a_check_allowed_as_root_runs_as_one_with_who_asks_for_the_password() {
        struct Nobody;
        #[async_trait::async_trait]
        impl ca_tools::root::Password for Nobody {
            async fn ask(&self, _c: &str) -> Option<ca_tools::root::Zeroizing<String>> {
                None
            }
        }
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let mut session = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        session.root_password = Some(ca_tools::root::Asker(Arc::new(Nobody)));
        let ctx = worker_ctx(&session, d.path()).expect("worker");
        assert!(ctx.root_password.is_some());
        assert!(check_ctx(&ctx, "sudo make install").as_root);
        assert!(!check_ctx(&ctx, "make check").as_root);
        assert_eq!(with_root("Run?".into(), &[2, 3, 5]), "Run? Steps 2, 3 and 5 run as root.");
    }

    /// Who asks, keeping each question's title.
    #[cfg(unix)]
    struct Titles(Mutex<Vec<String>>);

    #[cfg(unix)]
    #[async_trait::async_trait]
    impl Approver for Titles {
        async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
            self.0.lock().expect("held").push(q.title.to_string());
            Some(Answer::No)
        }
    }

    /// The question says which check runs as root, and where.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_question_says_a_check_runs_as_root() {
        let hooks =
            Arc::new(Hooks { list: vec![], cwd: std::env::temp_dir(), session: "s1".into(), project_vars: vec![] });
        let policy = Policy::new(Mode::Ask, Rules::default());
        let who = Arc::new(Titles(Mutex::default()));
        let approver: Arc<dyn Approver> = who.clone();
        let steps = [step(2, &["a"], Some("make check")), step(3, &["b"], Some("env sudo make install"))];
        consent(&policy, &hooks, &approver, &steps, Path::new(".")).await;
        consent(&policy, &hooks, &approver, &steps[..1], Path::new(".")).await;
        let titles = who.0.lock().expect("held").clone();
        assert_eq!(titles, ["Run these checks? Step 3's runs as root.", "Run these checks?"]);
    }

    #[tokio::test]
    async fn one_call_runs_at_a_time() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        let tool = RunSteps::new(Arc::default());
        let args = json!({"steps": [1, 2]});
        tool.running.store(true, Ordering::SeqCst);
        assert!(tool.run(args.clone(), &ctx).await.text.contains("run_steps is running already"));
        tool.running.store(false, Ordering::SeqCst);
        for _ in 0..2 {
            // However a call ends, the next may run.
            assert_eq!(tool.run(args.clone(), &ctx).await.text, "Not set up in this run.");
        }
    }

    #[test]
    fn a_check_takes_one_line_that_no_other_text_shows_as() {
        assert_eq!(one_line("true #\nrm -rf x"), r"true #\nrm -rf x");
        assert_ne!(one_line("true #\nrm -rf x"), one_line(r"true #\nrm -rf x"));
        assert_eq!(one_line(r"printf 'a\n'"), r"printf 'a\\n'");
        assert_eq!(one_line("echo \u{1b}[2Kok"), r"echo \u{1b}[2Kok");
        assert_eq!(one_line("cargo test -p x"), "cargo test -p x");
    }

    #[test]
    fn a_check_runs_without_the_backticks_round_it() {
        assert_eq!(command(" `cargo test` "), "cargo test");
        assert_eq!(command("cargo test"), "cargo test");
    }
}
