//! A review of the changes by a reviewer agent: started, its steps as they come, its findings.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn). The reviewer itself (its words, its answer and how that
//! is read) is `ca_agent::review`, and `review_run` runs it beside the session, reading only, never asking.
//!
//! - `review_start{base, model, focus}` [T]: a review of the changes not yet committed (`base` null) or of the branch over
//!   `base`, read by `model` (none: the `review` route's model of `agent.routes`, else the session's), for security faults alone when `focus` is
//!   `security`. Answered by `review` (running), then `review_step{run, text}` as the reviewer works, then `review`
//!   again with its findings, and `problems{source: "review"}` with the open ones. One review runs at a time; one
//!   asked while another runs is answered with the running one.
//! - `review_stop{}` [T]: the running review stopped (`review` with `status: "stopped"`).
//! - `review_finding{index, state}` [T]: a finding marked `open`, `dismissed` or `fixed` (applied in the editor);
//!   answered by `review` and `problems`.
//! - `review_get{}` [T]: the review as it stands, with the branch a branch review is over by default
//!   (`default_base`) and the branch checked out (`branch`).
//! - `review_bases{}` [T] → `review_bases{items, branch}`: the branches a branch review may be over.
//!
//! `review{run, status, base, focus, model, default_base, branch, verdict, summary, findings, open, total, error, steps}`:
//! `status` is idle, running, done, stopped or failed; `focus` is `security` or null; `model` the one it began with (null before a review); each finding is `ca_agent::review::Finding` with its
//! `index` and `state`; `steps` are the last [`STEPS`] of the run. The review is kept for the folder, for as long
//! as the driver runs.

use std::collections::VecDeque;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use ca_agent::review::{Focus, Review};
use ca_agent::task::{Crew, Stop};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::ide_git::git;
use crate::review_run::{Hear, Heard, current_branch, default_base};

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
    /// What it looks for.
    focus: Focus,
    /// The model that reads, as it began.
    model: Option<String>,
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
        "focus": st.focus.name(),
        "model": st.model,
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

/// The crew with `model` for its reviews, whatever the settings say; the rest of the kind's route stays.
fn read_by(mut crew: Crew, model: Option<&str>) -> Crew {
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
        let route = crew.gateway.router.get("review").cloned().unwrap_or_default();
        crew.gateway.router.set("review", Some(ca_llm::route::Route { model: Some(m.to_string()), ..route }));
    }
    crew
}

/// `review_start{base, model}`.
fn begin(sh: &Shared, m: &Value) {
    let base = m["base"].as_str().map(str::trim).filter(|b| !b.is_empty()).map(str::to_string);
    let focus = Focus::named(m["focus"].as_str());
    let k = kept(sh);
    let crew = sh.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team);
    let crew = crew.map(|c| read_by(c, m["model"].as_str()));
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
            focus,
            model: crew.as_ref().map(ca_agent::reviewer::model_of),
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
    rt.spawn(review(sh.out.clone(), k, PathBuf::from(&sh.folder), run, (base, focus), crew));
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

/// A review run (`review_run`), its steps and then its findings told.
async fn review(
    out: broadcast::Sender<String>,
    k: Arc<Kept>,
    dir: PathBuf,
    run: u64,
    (base, focus): (Option<String>, Focus),
    crew: Crew,
) {
    let (o, kk) = (out.clone(), k.clone());
    let hear: Hear = Arc::new(move |heard| match heard {
        Heard::Began(stop) => {
            let mut st = lock(&kk);
            if st.run == run {
                if st.stop_asked {
                    stop.ask();
                }
                st.stop = Some(stop);
            }
        }
        Heard::Step(text) => told(&o, &kk, run, text),
        Heard::Unchecked(why) => told(&o, &kk, run, ca_agent::reviewer::unchecked(&why)),
        Heard::Given { .. } => {}
    });
    let ended = crate::review_run::review(dir, base, focus, &crew, run, &hear, || lock(&k).stop_asked).await;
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

#[cfg(test)]
use ca_agent::review::Finding;

/// A finding, for a test.
#[cfg(test)]
fn finding(path: &str, line: u64, severity: &str, title: &str) -> Finding {
    Finding { path: path.into(), line, severity: severity.into(), title: title.into(), ..Finding::default() }
}

#[cfg(test)]
mod tests {
    use ca_tools::Kind;

    use super::*;
    use crate::review_run::{added, diff_of};
    use ca_agent::reviewer::reviewer;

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
            apps: Default::default(),
        };
        assert!(crew.deferred.iter().any(|t| t.kind() != Kind::Read), "the session lists tools that act");
        assert!(crew.tools.iter().any(|t| t.def().name == "backlog"), "the session has the backlog");
        assert_eq!(ca_agent::reviewer::model_of(&crew), "m");
        assert_eq!(ca_agent::reviewer::model_of(&read_by(crew.clone(), Some(" "))), "m");
        assert_eq!(ca_agent::reviewer::model_of(&read_by(crew.clone(), Some("wise"))), "wise");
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
    fn a_review_for_security_says_so_with_what_each_finding_adds() {
        let f = Finding {
            attack: Some("Anybody.".into()),
            confidence: Some("high".into()),
            ..finding("a.rs", 4, "error", "Runs what it is sent")
        };
        let r = reply(&St { focus: Focus::Security, ..done(vec![f], &["open"]) });
        assert_eq!((&r["focus"], &r["findings"][0]["confidence"]), (&json!("security"), &json!("high")));
        assert_eq!(r["findings"][0]["attack"], "Anybody.");
        let plain = reply(&done(vec![finding("a.rs", 4, "error", "Panics")], &["open"]));
        assert!(plain["focus"].is_null() && plain["findings"][0].get("attack").is_none(), "{plain}");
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

    #[test]
    fn the_sides_of_the_diff_are_named_alike_whatever_the_settings_of_git_say() {
        let d = tempfile::tempdir().expect("dir");
        let dir = d.path();
        sh(dir, &["init", "-q", "-b", "main"]);
        sh(dir, &["config", "user.email", "t@example.com"]);
        sh(dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").expect("write");
        sh(dir, &["add", "."]);
        sh(dir, &["commit", "-qm", "a"]);
        std::fs::write(dir.join("a.txt"), "two\n").expect("write");
        for setting in ["diff.noprefix", "diff.mnemonicPrefix"] {
            sh(dir, &["config", setting, "true"]);
            let changes = diff_of(dir, None).expect("changes");
            assert!(changes.contains("--- a/a.txt\n+++ b/a.txt\n"), "{setting}: {changes}");
            sh(dir, &["config", "--unset", setting]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_new_link_is_shown_as_where_it_leads_and_not_as_what_lies_there() {
        let (d, away) = (tempfile::tempdir().expect("dir"), tempfile::tempdir().expect("dir"));
        std::fs::write(away.path().join("private"), "not of this folder\n").expect("write");
        sh(d.path(), &["init", "-q"]);
        std::os::unix::fs::symlink(away.path().join("private"), d.path().join("notes.txt")).expect("link");
        let changes = diff_of(d.path(), None).expect("changes");
        assert!(changes.contains("+++ b/notes.txt") && changes.contains("/private"), "{changes}");
        assert!(!changes.contains("not of this folder"), "{changes}");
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
