//! A review of the changes by a reviewer agent: started, its steps as they come, its findings.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn). The reviewer itself (its words, its answer and how that
//! is read) is `ca_agent::review`; here it is run beside the session, reading only, never asking.
//!
//! - `review_start{base}` [T]: a review of the changes not yet committed (`base` null) or of the branch over
//!   `base`. Answered by `review` (running), then `review_step{run, text}` as the reviewer works, then `review`
//!   again with its findings, and `problems{source: "review"}` with the open ones. One review runs at a time; one
//!   asked while another runs is answered with the running one.
//! - `review_stop{}` [T]: the running review stopped (`review` with `status: "stopped"`).
//! - `review_finding{index, state}` [T]: a finding marked `open`, `dismissed` or `fixed` (applied in the editor);
//!   answered by `review` and `problems`.
//! - `review_get{}` [T]: the review as it stands, with the branch a branch review is over by default
//!   (`default_base`) and the branch checked out (`branch`).
//! - `review_bases{}` [T] → `review_bases{items, branch}`: the branches a branch review may be over.
//!
//! `review{run, status, base, default_base, branch, verdict, summary, findings, open, total, error, steps}`:
//! `status` is idle, running, done, stopped or failed; each finding is `ca_agent::review::Finding` with its
//! `index` and `state`; `steps` are the last [`STEPS`] of the run. The review is kept for the folder, for as long
//! as the driver runs.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use ca_agent::review::{self as engine, Review};
use ca_agent::task::{Crew, End, Stop, SubEvent, TaskTool, Work};
use ca_tools::{Kind, Tool};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::ide_git::git;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("review_start", Rule::Turn),
        ("review_stop", Rule::Turn),
        ("review_finding", Rule::Turn),
        ("review_get", Rule::Turn),
        ("review_bases", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        left_behind(sh);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "review_start" => begin(sh, m),
            "review_stop" => stop(sh),
            "review_finding" => mark(sh, m),
            "review_get" => get(sh),
            "review_bases" => bases(sh),
            _ => return false,
        }
        true
    }
}

/// The folder's review the driver holds now, for as long as it runs.
#[derive(Default)]
struct Current(Mutex<Option<Arc<Kept>>>);

/// Another folder is open: a review still running in the one before is stopped and says nothing more, so that its
/// findings never show as this folder's.
fn left_behind(sh: &Shared) {
    let now = kept(sh);
    let current = sh.kept.of::<Current>();
    let before = match current.0.lock() {
        Ok(mut g) => g.replace(now.clone()),
        Err(e) => e.into_inner().replace(now.clone()),
    };
    if let Some(before) = before.filter(|b| !Arc::ptr_eq(b, &now)) {
        let mut st = lock(&before);
        st.gone = true;
        st.stop_asked = true;
        if let Some(s) = &st.stop {
            s.ask();
        }
    }
}

/// How many of the reviewer's last steps are kept and shown.
pub const STEPS: usize = 10;

/// The review of this folder.
#[derive(Default)]
struct Kept(Mutex<St>);

fn lock(k: &Kept) -> MutexGuard<'_, St> {
    match k.0.lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    }
}

/// A review as it stands.
#[derive(Default, Debug)]
struct St {
    /// Its number: replies of an older run are dropped.
    run: u64,
    /// idle, running, done, stopped or failed.
    status: &'static str,
    /// The branch it is over (none: the changes not yet committed).
    base: Option<String>,
    review: Option<Review>,
    /// Each finding's: open, dismissed or fixed.
    states: Vec<String>,
    error: Option<String>,
    steps: VecDeque<String>,
    /// The running pass's stop, once its sub-agent began.
    stop: Option<Arc<Stop>>,
    stop_asked: bool,
    /// Its folder is no longer the one open: it says nothing more.
    gone: bool,
    /// The branch a branch review is over by default, and the one checked out, as `review_get` last found them.
    default_base: Option<String>,
    branch: Option<String>,
}

impl St {
    fn open(&self) -> usize {
        self.states.iter().filter(|s| *s == "open").count()
    }

    fn step(&mut self, text: String) {
        if self.steps.len() == STEPS {
            self.steps.pop_front();
        }
        self.steps.push_back(text);
    }
}

/// The `review` message: the review as it stands.
fn reply(st: &St) -> Value {
    let findings: Vec<Value> = st
        .review
        .iter()
        .flat_map(|r| r.findings.iter())
        .enumerate()
        .map(|(i, f)| {
            let mut v = serde_json::to_value(f).unwrap_or_default();
            v["index"] = json!(i);
            v["state"] = json!(st.states.get(i).map(String::as_str).unwrap_or("open"));
            v
        })
        .collect();
    json!({
        "type": "review",
        "run": st.run,
        "status": if st.status.is_empty() { "idle" } else { st.status },
        "base": st.base,
        "default_base": st.default_base,
        "branch": st.branch,
        "verdict": st.review.as_ref().map(|r| r.verdict.clone()),
        "summary": st.review.as_ref().map(|r| r.summary.clone()),
        "open": st.open(),
        "total": findings.len(),
        "findings": findings,
        "error": st.error,
        "steps": st.steps,
    })
}

/// The `problems` message of the review: its open findings.
fn problems(st: &St) -> Value {
    let items: Vec<Value> = st
        .review
        .iter()
        .flat_map(|r| r.findings.iter())
        .zip(st.states.iter())
        .filter(|(_, s)| *s == "open")
        .map(|(f, _)| {
            json!({
                "path": f.path,
                "line": f.line,
                "col": 0,
                "end_line": f.end_line,
                "severity": f.severity,
                "message": f.title,
            })
        })
        .collect();
    json!({"type": "problems", "source": "review", "items": items})
}

fn kept(sh: &Shared) -> Arc<Kept> {
    sh.side.kept.of::<Kept>()
}

/// Runs `f` off the loop, if there is a runtime to run it on.
fn blocking(f: impl FnOnce() + Send + 'static) {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn_blocking(f);
    }
}

/// `review_get`: the review, with the branches known (git is asked off the loop).
fn get(sh: &Shared) {
    let (k, out, dir) = (kept(sh), sh.out.clone(), PathBuf::from(&sh.folder));
    blocking(move || {
        let (base, branch) = (default_base(&dir), current_branch(&dir));
        let mut st = lock(&k);
        (st.default_base, st.branch) = (base, branch);
        send(&out, reply(&st));
    });
}

/// `review_bases`: the local branches and the remote ones.
fn bases(sh: &Shared) {
    let (out, dir) = (sh.out.clone(), PathBuf::from(&sh.folder));
    blocking(move || {
        let listed = git(&dir, &["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"], None)
            .map(|o| String::from_utf8_lossy(&o).into_owned())
            .unwrap_or_default();
        let items: Vec<&str> =
            listed.lines().map(str::trim).filter(|l| !l.is_empty() && !l.ends_with("/HEAD")).collect();
        send(&out, json!({"type": "review_bases", "items": items, "branch": current_branch(&dir)}));
    });
}

/// `review_start{base}`.
fn begin(sh: &Shared, m: &Value) {
    let base = m["base"].as_str().map(str::trim).filter(|b| !b.is_empty()).map(str::to_string);
    let k = kept(sh);
    let crew = sh.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team);
    let run = {
        let mut st = lock(&k);
        if st.status == "running" {
            send(&sh.out, reply(&st));
            return;
        }
        *st = St {
            run: st.run + 1,
            status: "running",
            base: base.clone(),
            default_base: st.default_base.take(),
            branch: st.branch.take(),
            ..St::default()
        };
        if crew.is_none() {
            st.status = "failed";
            st.error = Some("The reviewer cannot start: the session has no model set up.".into());
        }
        send(&sh.out, reply(&st));
        send(&sh.out, problems(&st));
        st.run
    };
    let (Some(crew), Ok(rt)) = (crew, tokio::runtime::Handle::try_current()) else { return };
    rt.spawn(review(sh.out.clone(), k, PathBuf::from(&sh.folder), run, base, crew));
}

/// `review_stop`.
fn stop(sh: &Shared) {
    let k = kept(sh);
    let mut st = lock(&k);
    if st.status != "running" {
        return;
    }
    st.stop_asked = true;
    if let Some(s) = &st.stop {
        s.ask();
    }
}

/// `review_finding{index, state}`.
fn mark(sh: &Shared, m: &Value) {
    let state = match m["state"].as_str() {
        Some(s @ ("open" | "dismissed" | "fixed")) => s.to_string(),
        _ => return,
    };
    let Some(i) = m["index"].as_u64().map(|i| i as usize) else { return };
    let k = kept(sh);
    let mut st = lock(&k);
    let Some(s) = st.states.get_mut(i) else { return };
    if *s != state {
        *s = state;
        send(&sh.out, reply(&st));
        send(&sh.out, problems(&st));
    }
}

/// A review run: the diff read, the reviewer's pass, the checker's, the findings told. At most `LIMIT` long.
async fn review(
    out: broadcast::Sender<String>,
    k: Arc<Kept>,
    dir: PathBuf,
    run: u64,
    base: Option<String>,
    crew: Crew,
) {
    let b = base.clone();
    let diff = tokio::task::spawn_blocking(move || diff_of(&dir, b.as_deref()))
        .await
        .unwrap_or_else(|e| Err(format!("The changes could not be read: {e}")));
    let ended = match diff {
        Err(e) => Err(e),
        Ok(diff) => {
            let work = async {
                let base = base.as_deref();
                let said =
                    pass(&out, &k, run, &crew, engine::REVIEWER, engine::prompt(base, &diff), "Review the changes")
                        .await?;
                let first = engine::parse(&said)?;
                if first.findings.is_empty() || lock(&k).stop_asked {
                    return Ok(first);
                }
                told(&out, &k, run, "Checking each finding again".into());
                let checked = pass(
                    &out,
                    &k,
                    run,
                    &crew,
                    engine::CHECKER,
                    engine::check_prompt(base, &diff, &first),
                    "Check the findings",
                )
                .await
                .and_then(|s| engine::parse(&s));
                // A checker that could not answer leaves the reviewer's findings as they were.
                Ok(checked.unwrap_or(first))
            };
            match tokio::time::timeout(engine::LIMIT, work).await {
                Ok(r) => r,
                Err(_) => Err(format!(
                    "The review took longer than {} minutes and was stopped.",
                    engine::LIMIT.as_secs() / 60
                )),
            }
        }
    };
    let mut st = lock(&k);
    if st.run != run || st.gone {
        return;
    }
    st.stop = None;
    if st.stop_asked {
        st.status = "stopped";
    } else {
        match ended {
            Ok(r) => {
                st.states = vec!["open".to_string(); r.findings.len()];
                st.review = Some(r);
                st.status = "done";
            }
            Err(e) => {
                st.status = "failed";
                st.error = Some(e);
            }
        }
    }
    send(&out, reply(&st));
    send(&out, problems(&st));
}

/// A step of the run, kept and told.
fn told(out: &broadcast::Sender<String>, k: &Kept, run: u64, text: String) {
    let mut st = lock(k);
    if st.run != run || st.gone {
        return;
    }
    st.step(text.clone());
    send(out, json!({"type": "review_step", "run": run, "text": text}));
}

/// The crew a review's sub-agent is made from: the session's, with only its tools that read (those sent whole and
/// those listed for it to load) but the backlog, which changes a shared list, in plan mode, asking nobody.
fn reviewer(crew: &Crew, words: &str) -> Result<Crew, String> {
    let mut crew = crew.clone();
    let reads = |t: &Arc<dyn Tool>| t.kind() == Kind::Read && t.def().name != ca_tools::backlog::NAME;
    crew.tools.retain(reads);
    crew.deferred.retain(reads);
    if crew.tools.is_empty() {
        return Err("The reviewer has no tool to read the files with.".into());
    }
    crew.system = format!("{}\n\n{words}", crew.system);
    crew.gateway.agent = Some("review".into());
    crew.policy.force(ca_agent::Mode::Plan);
    crew.approver = Arc::new(ca_agent::NoAsking);
    crew.say = Arc::new(|_| {});
    Ok(crew)
}

/// One pass of the review: a sub-agent of the session's that reads only and never asks. Its last words.
async fn pass(
    out: &broadcast::Sender<String>,
    k: &Arc<Kept>,
    run: u64,
    crew: &Crew,
    words: &str,
    prompt: String,
    title: &str,
) -> Result<String, String> {
    let mut crew = reviewer(crew, words)?;
    let end: Arc<Mutex<Option<End>>> = Arc::default();
    let (o, kk, e) = (out.clone(), k.clone(), end.clone());
    crew.watch = Some(Arc::new(move |ev| match ev {
        SubEvent::Started(b) => {
            let mut st = lock(&kk);
            if st.run == run {
                if st.stop_asked {
                    b.stop.ask();
                }
                st.stop = Some(b.stop);
            }
        }
        SubEvent::Step { work: Work::ToolStart { name, subject, .. }, .. } => {
            told(&o, &kk, run, format!("{name} {subject}").trim().to_string())
        }
        SubEvent::Step { work: Work::Notice(t), .. } => told(&o, &kk, run, t),
        SubEvent::Step { .. } => {}
        SubEvent::Ended { end, .. } => {
            if let Ok(mut g) = e.lock() {
                *g = Some(end);
            }
        }
    }));
    let mut ctx = crew.ctx.clone();
    ctx.call = Some(format!("review-{run}"));
    ctx.owner = ca_tools::Owner::Apart(format!("review {run}"));
    let tool = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
    let o = tool.run(json!({"description": title, "prompt": prompt}), &ctx).await;
    let ended = end.lock().ok().and_then(|mut g| g.take());
    match ended {
        Some(End { status: "done", report, .. }) => Ok(report),
        Some(End { error, .. }) => Err(error.unwrap_or(o.text)),
        None => Err(o.text),
    }
}

/// Git's output as text, or none when it failed.
fn said(dir: &Path, args: &[&str]) -> Option<String> {
    git(dir, args, None).ok().map(|o| String::from_utf8_lossy(&o).trim().to_string())
}

fn has_ref(dir: &Path, name: &str) -> bool {
    git(dir, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")], None).is_ok()
}

/// The branch checked out (none: not on a branch, or not a repository).
fn current_branch(dir: &Path) -> Option<String> {
    said(dir, &["branch", "--show-current"]).filter(|b| !b.is_empty())
}

/// The branch a branch review is over by default: the remote's default branch (as a local branch when there is
/// one), else main, master, trunk or develop, whichever is there.
fn default_base(dir: &Path) -> Option<String> {
    if let Some(r) =
        said(dir, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).filter(|r| !r.is_empty())
    {
        let local = r.strip_prefix("origin/").unwrap_or(&r);
        return Some(if has_ref(dir, &format!("refs/heads/{local}")) { local.to_string() } else { r.clone() });
    }
    ["main", "master", "trunk", "develop"]
        .into_iter()
        .find(|b| has_ref(dir, &format!("refs/heads/{b}")))
        .map(str::to_string)
}

/// The most of a file git does not track yet that the diff shows.
const MOST_NEW: usize = 20_000;
/// The most files git does not track yet that the diff shows.
const MOST_NEW_FILES: usize = 100;

/// The start of a file, no more of it read than a diff shows.
fn head_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut text = Vec::new();
    std::fs::File::open(path).ok()?.take(MOST_NEW as u64).read_to_end(&mut text).ok()?;
    Some(text)
}

/// A file git does not track yet, as a diff that adds it (none: it is not text).
fn added(path: &str, text: &[u8]) -> Option<String> {
    if text.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&text[..text.len().min(MOST_NEW)]);
    let lines: Vec<&str> = text.lines().collect();
    let mut d =
        format!("diff --git a/{path} b/{path}\nnew file\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n", lines.len());
    for l in &lines {
        d.push('+');
        d.push_str(l);
        d.push('\n');
    }
    if text.len() == MOST_NEW {
        d.push_str("\\ (the rest of the file is not shown)\n");
    }
    Some(d)
}

/// The diff to review, its paths relative to the folder: the working tree against HEAD with the files git does not
/// track yet, or what the branch adds since it left `base`.
fn diff_of(dir: &Path, base: Option<&str>) -> Result<String, String> {
    if git(dir, &["rev-parse", "--show-toplevel"], None).is_err() {
        return Err("This folder is not in a git repository, so there are no changes to review.".into());
    }
    // No text conversion: a diff driver's `textconv` is a command the repository's settings name.
    let opts = ["--relative", "--no-ext-diff", "--no-textconv", "--no-color", "-M"];
    match base {
        Some(b) => {
            if !has_ref(dir, b) {
                return Err(format!("There is no branch {b} to review this branch over."));
            }
            let range = format!("{b}...HEAD");
            let mut args = vec!["diff"];
            args.extend(opts);
            args.push(&range);
            let d = git(dir, &args, None).map(|o| String::from_utf8_lossy(&o).into_owned())?;
            if d.trim().is_empty() {
                return Err(format!("This branch adds nothing over {b}."));
            }
            Ok(d)
        }
        None => {
            let mut args = vec!["diff"];
            args.extend(opts);
            // Before the first commit, what is staged is all there is to compare with.
            args.push(if has_ref(dir, "HEAD") { "HEAD" } else { "--cached" });
            let mut d = git(dir, &args, None).map(|o| String::from_utf8_lossy(&o).into_owned())?;
            let new = said(dir, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
            for path in new.lines().map(str::trim).filter(|p| !p.is_empty()).take(MOST_NEW_FILES) {
                if let Some(a) = head_of(&dir.join(path)).and_then(|t| added(path, &t)) {
                    d.push_str(&a);
                }
            }
            if d.trim().is_empty() {
                return Err("There are no changes to review: nothing differs from the last commit.".into());
            }
            Ok(d)
        }
    }
}

#[cfg(test)]
use ca_agent::review::Finding;

/// A finding, for a test.
#[cfg(test)]
fn finding(path: &str, line: u64, severity: &str, title: &str) -> Finding {
    Finding { path: path.into(), line, severity: severity.into(), title: title.into(), ..Finding::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reviewer_has_no_tool_that_acts_sent_whole_or_listed() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = ca_tools::Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        // A browser the tools reach (none is started): its tools are listed.
        let b = Arc::new(ca_tools::browser::Browsers::at("ws://127.0.0.1:9/"));
        let crew = Crew {
            gateway: ca_llm::Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("gw"),
            model: "m".into(),
            thinking: ca_llm::Thinking::Default,
            ctx,
            policy: ca_agent::policy::Policy::new(ca_agent::Mode::Ask, ca_agent::Rules::default()),
            approver: Arc::new(ca_agent::NoAsking),
            system: "sys".into(),
            tools: ca_tools::builtin(),
            deferred: ca_tools::browser::tools(&b, None),
            sources: vec![],
            library: Arc::default(),
            hooks: Arc::default(),
            window: Default::default(),
            say: Arc::new(|_| {}),
            watch: None,
            refused: Arc::default(),
            team: None,
        };
        assert!(crew.deferred.iter().any(|t| t.kind() != Kind::Read), "the session lists tools that act");
        assert!(crew.tools.iter().any(|t| t.def().name == "backlog"), "the session has the backlog");
        let r = reviewer(&crew, "Review it.").expect("reviewer");
        let acting: Vec<String> =
            r.tools.iter().chain(r.deferred.iter()).filter(|t| t.kind() != Kind::Read).map(|t| t.def().name).collect();
        assert!(acting.is_empty(), "{acting:?}");
        assert!(r.tools.iter().chain(r.deferred.iter()).all(|t| t.def().name != "backlog"), "it changes a shared list");
        assert!(r.deferred.iter().any(|t| t.def().name == "browser_snapshot"));
        assert!(r.tools.iter().any(|t| t.def().name == "read_file"));
        assert_eq!(r.policy.mode(), ca_agent::Mode::Plan);
    }

    fn done(findings: Vec<Finding>, states: &[&str]) -> St {
        St {
            run: 3,
            status: "done",
            review: Some(Review { verdict: "changes".into(), summary: "Two things.".into(), findings }),
            states: states.iter().map(|s| s.to_string()).collect(),
            ..St::default()
        }
    }

    #[test]
    fn the_reply_counts_the_open_findings_and_problems_has_only_those() {
        let st = done(
            vec![finding("a.rs", 4, "error", "Panics"), finding("b.rs", 9, "info", "Name")],
            &["open", "dismissed"],
        );
        let st = St { default_base: Some("main".into()), branch: Some("feature".into()), ..st };
        let r = reply(&st);
        assert_eq!((r["open"].as_u64(), r["total"].as_u64(), r["status"].as_str()), (Some(1), Some(2), Some("done")));
        assert_eq!(
            (r["findings"][1]["index"].as_u64(), r["findings"][1]["state"].as_str()),
            (Some(1), Some("dismissed"))
        );
        assert_eq!((r["default_base"].as_str(), r["branch"].as_str()), (Some("main"), Some("feature")));
        let p = problems(&st);
        assert_eq!(p["source"], "review");
        assert_eq!(p["items"].as_array().map(Vec::len), Some(1));
        assert_eq!((p["items"][0]["path"].as_str(), p["items"][0]["message"].as_str()), (Some("a.rs"), Some("Panics")));
        assert_eq!(reply(&St::default())["status"], "idle");
    }

    #[test]
    fn only_the_last_steps_are_kept() {
        let mut st = St::default();
        for i in 0..STEPS + 3 {
            st.step(format!("read_file {i}"));
        }
        assert_eq!(st.steps.len(), STEPS);
        assert_eq!(st.steps.front().map(String::as_str), Some("read_file 3"));
    }

    #[test]
    fn a_new_file_is_a_diff_that_adds_it_unless_it_is_not_text() {
        let d = added("src/new.rs", b"fn a() {}\nfn b() {}\n").expect("text");
        assert!(d.contains("+++ b/src/new.rs\n@@ -0,0 +1,2 @@\n+fn a() {}\n+fn b() {}\n"));
        assert_eq!(added("x.png", b"\x89PNG\0\0"), None);
    }

    fn sh(dir: &Path, args: &[&str]) {
        git(dir, args, None).expect("git");
    }

    #[test]
    fn the_diff_holds_what_is_not_committed_and_the_branch_over_its_base() {
        let d = tempfile::tempdir().expect("dir");
        let dir = d.path();
        assert!(diff_of(dir, None).is_err());
        sh(dir, &["init", "-q", "-b", "main"]);
        sh(dir, &["config", "user.email", "t@example.com"]);
        sh(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").expect("write");
        sh(dir, &["add", "."]);
        sh(dir, &["commit", "-qm", "a"]);
        assert!(diff_of(dir, None).expect_err("nothing").contains("no changes"));
        assert_eq!(default_base(dir).as_deref(), Some("main"));
        std::fs::write(dir.join("a.txt"), "two\n").expect("write");
        std::fs::write(dir.join("new.txt"), "fresh\n").expect("write");
        let changes = diff_of(dir, None).expect("changes");
        assert!(changes.contains("+two") && changes.contains("+++ b/new.txt"));
        sh(dir, &["checkout", "-qb", "feature"]);
        assert!(diff_of(dir, Some("main")).expect_err("same").contains("adds nothing over main"));
        sh(dir, &["add", "."]);
        sh(dir, &["commit", "-qm", "b"]);
        let branch = diff_of(dir, Some("main")).expect("branch");
        assert!(branch.contains("+two") && branch.contains("new.txt"));
        assert_eq!(current_branch(dir).as_deref(), Some("feature"));
        assert!(diff_of(dir, Some("nope")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_diff_runs_no_text_conversion_the_repository_names() {
        use std::os::unix::fs::PermissionsExt;
        let (d, marks) = (tempfile::tempdir().expect("dir"), tempfile::tempdir().expect("dir"));
        let dir = d.path();
        sh(dir, &["init", "-q", "-b", "main"]);
        sh(dir, &["config", "user.email", "t@example.com"]);
        sh(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join(".gitattributes"), "*.txt diff=conv\n").expect("write");
        std::fs::write(dir.join("a.txt"), "one\n").expect("write");
        sh(dir, &["add", "."]);
        sh(dir, &["commit", "-qm", "a"]);
        let (script, mark) = (dir.join(".git/conv.sh"), marks.path().join("ran"));
        std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\ncat \"$1\"\n", mark.display())).expect("write");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        sh(dir, &["config", "diff.conv.textconv", &script.to_string_lossy()]);
        std::fs::write(dir.join("a.txt"), "two\n").expect("write");
        // Git on its own runs it: the test would see it.
        let plain = std::process::Command::new("git").args(["diff", "HEAD"]).current_dir(dir).output().expect("git");
        assert!(plain.status.success() && mark.exists(), "plain git runs the text conversion");
        std::fs::remove_file(&mark).expect("rm");
        assert!(diff_of(dir, None).expect("changes").contains("+two"));
        sh(dir, &["checkout", "-qb", "feature"]);
        sh(dir, &["commit", "-qam", "b"]);
        assert!(diff_of(dir, Some("main")).expect("branch").contains("+two"));
        assert!(!mark.exists(), "the repository's text conversion ran");
    }
}
