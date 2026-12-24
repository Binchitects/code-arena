//! `/best`: several tries at one task in git worktrees, ranked, and one of them (or none) put into the folder.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::Window;
use ca_agent::best::{self, Asked, Check, Round};
use ca_agent::policy::Mode;
use ca_agent::task::{Crew, Stop};
use ca_agent::worktree::apart::Back;
use ca_llm::money::{Money, Prices};
use ca_tools::Owner;
use common::{agent, call, crew_of, say, shell_tools};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const RIGHT: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
/// Right too, and longer.
const LONG: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    // The two together.\n    let sum = a + b;\n    sum\n}\n";
const WRONG: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a * b\n}\n";
const START: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n";

/// Each try writes its own text (none: it only talks) and ends; a review finds an error where the change has the
/// marked words.
struct Model {
    writes: Vec<Option<&'static str>>,
    fault_in: Option<&'static str>,
    slow: Option<usize>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Respond for Model {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let text = body.to_string();
        let ok = |s: String| ResponseTemplate::new(200).set_body_string(s);
        if text.contains("# You review code changes") || text.contains("# You check a code review") {
            self.seen.lock().expect("seen").push("review".into());
            let fault = self.fault_in.is_some_and(|w| text.contains(w));
            let findings = match fault {
                true => json!([{"path": "src/lib.rs", "line": 1, "severity": "error", "title": "T", "why": "W"}]),
                false => json!([]),
            };
            return ok(say(&format!(
                "```json\n{}\n```",
                json!({"verdict": "comments", "summary": "S", "findings": findings})
            )));
        }
        let n = (1..=4).find(|n| text.contains(&format!("This is try {n}."))).expect("a try");
        self.seen.lock().expect("seen").push(format!("try {n}"));
        if self.slow == Some(n) {
            return ok(say("late")).set_delay(Duration::from_secs(60));
        }
        let wrote = body["messages"].as_array().expect("messages").iter().any(|m| m["role"] == "tool");
        ok(match self.writes[n - 1] {
            Some(content) if !wrote => {
                call(n, "edit_file", json!({"path": "src/lib.rs", "old_string": START, "new_string": content}))
            }
            _ => say(&format!("Try {n} is done.")),
        })
    }
}

struct Case {
    _dir: tempfile::TempDir,
    root: PathBuf,
    under: PathBuf,
    crew: Crew,
    seen: Arc<Mutex<Vec<String>>>,
    told: Mutex<Vec<String>>,
    _server: MockServer,
}

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// A crate whose test fails (`cargo test` is its check), or without `check` a folder nothing tests.
async fn case(check: bool, model: Model) -> Case {
    let dir = tempfile::tempdir().expect("temp");
    let base = std::fs::canonicalize(dir.path()).expect("canon");
    let (root, under) = (base.join("proj"), base.join("trees"));
    std::fs::create_dir_all(root.join("src")).expect("mkdir");
    std::fs::create_dir_all(root.join("tests")).expect("mkdir");
    std::fs::write(root.join("src/lib.rs"), START).expect("write");
    std::fs::write(root.join(".gitignore"), "target\n").expect("write");
    if check {
        // A name of its own: with one build folder for all (CARGO_TARGET_DIR), two of one name use each other's.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let manifest = format!(
            "[package]\nname = \"sum{n}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nname = \"sum\"\n\n[workspace]\n"
        );
        std::fs::write(root.join("Cargo.toml"), manifest).expect("write");
        std::fs::write(root.join("tests/add.rs"), "#[test]\nfn adds() {\n    assert_eq!(sum::add(2, 3), 5);\n}\n")
            .expect("write");
    }
    let named = dir.path().join("proj");
    git(&named, &["init", "-q"]);
    for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
        git(&named, &["config", k, v]);
    }
    git(&named, &["add", "."]);
    git(&named, &["commit", "-qm", "start"]);
    let seen = model.seen.clone();
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(model).mount(&server).await;
    let mut a = agent(&server, &root, shell_tools(), Window::default(), Mode::Yolo, "Working folder: here");
    a.ctx.worktrees = Some(under.clone());
    a.ctx.checkpoints.begin(1);
    let crew = crew_of(&a);
    Case { _dir: dir, root, under, crew, seen, told: Mutex::default(), _server: server }
}

fn model(writes: &[Option<&'static str>]) -> Model {
    Model { writes: writes.to_vec(), fault_in: None, slow: None, seen: Arc::default() }
}

impl Case {
    async fn run(&self, tries: usize, all: bool) -> Result<Round, String> {
        let asked = Asked::new(tries, all, "make add right").expect("asked");
        best::run(&self.crew, &asked, &Arc::default(), &|l| self.told.lock().expect("told").push(l)).await
    }

    fn lib(&self) -> String {
        std::fs::read_to_string(self.root.join("src/lib.rs")).expect("read")
    }

    fn tries_asked(&self) -> Vec<String> {
        let mut all = self.seen.lock().expect("seen").clone();
        all.dedup();
        all
    }

    /// No worktree is left, on the disk or in what git knows.
    fn is_clean(&self) {
        let left: Vec<_> = std::fs::read_dir(&self.under).into_iter().flatten().flatten().collect();
        assert!(left.is_empty(), "{left:?}");
        let known = std::fs::read_dir(self.root.join(".git/worktrees")).into_iter().flatten().count();
        assert_eq!(known, 0);
    }
}

fn order(r: &Round) -> Vec<usize> {
    r.tries.iter().map(|t| t.number).collect()
}

const TURN: Owner = Owner::Turn(1);

#[tokio::test(flavor = "multi_thread")]
async fn the_first_that_passes_ends_it_and_the_one_picked_is_put_in_and_taken_back() {
    let c = case(true, model(&[Some(WRONG), Some(RIGHT), Some(LONG)])).await;
    let r = c.run(3, false).await.expect("ran");
    assert_eq!(order(&r), [2, 1], "the third was not made");
    assert_eq!(r.tries[0].check, Check::Passed);
    let Check::Failed(said) = &r.tries[1].check else { panic!("{:?}", r.tries[1].check) };
    assert!(said.contains("adds"), "{said}");
    assert_eq!((r.tries[0].lines, r.tries[0].changed.len()), ((1, 1), 1), "the build is not its change");
    // Its answer, and that to the question whether it tested the change.
    assert!(r.tries[0].said.starts_with("Try 2 is done."), "{}", r.tries[0].said);
    assert!(r.tries[0].used.requests >= 2);
    assert_eq!(c.tries_asked(), ["try 1", "try 2"], "no review: the check told them apart");
    assert_eq!(c.lib(), START, "nothing is in the folder before the pick");
    assert!(matches!(r.take(Some(2), &TURN, &Stop::default()).await, Some(Back::Done(_))));
    assert_eq!(c.lib(), RIGHT);
    c.is_clean();
    c.crew.ctx.checkpoints.rewind(1);
    assert_eq!(c.lib(), START, "/rewind takes it back");
}

#[tokio::test(flavor = "multi_thread")]
async fn all_are_made_when_asked_for_and_a_tie_goes_to_the_review_then_to_the_smaller() {
    // The shorter has the fault the reviewer finds.
    let c = case(true, Model { fault_in: Some("+    a + b"), ..model(&[Some(RIGHT), Some(LONG)]) }).await;
    let r = c.run(2, true).await.expect("ran");
    assert_eq!(order(&r), [2, 1]);
    assert_eq!((r.tries[0].found, r.tries[1].found), (Some((0, 0, 0)), Some((1, 0, 0))));
    assert!(r.reviews.requests >= 2 && r.notes.is_empty(), "{:?}", r.notes);
    r.take(None, &TURN, &Stop::default()).await;
    c.is_clean();
    // Nothing found in either: the smaller one.
    let c = case(true, model(&[Some(LONG), Some(RIGHT)])).await;
    let r = c.run(2, true).await.expect("ran");
    assert_eq!(order(&r), [2, 1]);
    assert!(r.take(None, &TURN, &Stop::default()).await.is_none());
    assert_eq!(c.lib(), START, "none was picked");
    c.is_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn none_passes_and_one_that_changed_nothing_is_last() {
    let c = case(true, model(&[None, Some(WRONG)])).await;
    let r = c.run(2, false).await.expect("ran");
    assert_eq!(order(&r), [2, 1]);
    assert_eq!((r.tries[0].outcome(), r.tries[1].outcome()), ("check failed", "changed nothing"));
    r.take(None, &TURN, &Stop::default()).await;
    c.is_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_check_all_are_made_and_it_is_said() {
    let c = case(false, model(&[Some(LONG), Some(RIGHT)])).await;
    let r = c.run(2, false).await.expect("ran");
    assert_eq!(order(&r), [2, 1]);
    assert!(r.check.is_err());
    assert_eq!(r.tries[0].outcome(), "not checked");
    assert!(c.told.lock().expect("told").iter().any(|l| l.contains("No check tells the tries apart")));
    r.take(None, &TURN, &Stop::default()).await;
    c.is_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_try_begins_as_the_first_did_though_the_folder_changed_and_a_change_of_the_persons_stops_the_merge() {
    let c = case(true, Model { slow: None, ..model(&[Some(WRONG), Some(RIGHT)]) }).await;
    let asked = Asked::new(2, false, "make add right").expect("asked");
    let root = c.root.clone();
    // The person edits as the first try ends: the second begins without that.
    let tell = move |l: String| {
        if l.starts_with("Try 1: ") {
            std::fs::write(root.join("src/lib.rs"), "// mine\n").expect("write");
            std::fs::write(root.join("new.txt"), "mine\n").expect("write");
        }
    };
    let r = best::run(&c.crew, &asked, &Arc::default(), &tell).await.expect("ran");
    assert_eq!(order(&r), [2, 1]);
    let t = &r.tries[0];
    assert_eq!(t.changed[0].before.as_deref(), Some(START.as_bytes()));
    assert!(!t.place().join("new.txt").exists());
    let place = t.place().to_path_buf();
    let Some(Back::Kept { why, said }) = r.take(Some(2), &TURN, &Stop::default()).await else { panic!("merged") };
    assert!(why[0].contains("src/lib.rs was changed in the folder meanwhile"), "{why:?}");
    assert!(said.contains(&*place.to_string_lossy()), "{said}");
    assert_eq!(c.lib(), "// mine\n", "theirs stays");
    assert_eq!(std::fs::read_to_string(place.join("src/lib.rs")).expect("kept"), RIGHT);
    assert_eq!(std::fs::read_dir(&c.under).expect("under").count(), 1, "only the one picked is kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_half_way_leaves_no_worktree() {
    let c = case(true, Model { slow: Some(2), ..model(&[Some(WRONG), Some(RIGHT)]) }).await;
    let asked = Asked::new(2, false, "make add right").expect("asked");
    let stop: Arc<Stop> = Arc::default();
    let (seen, asks) = (c.seen.clone(), stop.clone());
    let stopper = tokio::spawn(async move {
        while !seen.lock().expect("seen").iter().any(|s| s == "try 2") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        asks.ask();
    });
    let r = best::run(&c.crew, &asked, &stop, &|_| {}).await.expect("ran");
    stopper.await.expect("stopper");
    assert!(r.stopped && r.tries.is_empty());
    assert_eq!(c.lib(), START);
    c.is_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn one_limit_in_money_covers_every_try() {
    let c = case(true, model(&[Some(WRONG), Some(WRONG), Some(WRONG)])).await;
    let (prices, _) = Prices::parse(&json!({"models": {"m": {"input": 1000, "output": 1000}}}));
    c.crew.gateway.meter.set_prices(prices);
    // The first request passes it: what an uncounted answer costs is reckoned from its length.
    c.crew.gateway.meter.limit_run(Money::parse("0.000001").expect("money"));
    let r = c.run(3, false).await.expect("ran");
    assert_eq!(r.tries.len(), 1, "no other try begins");
    assert!(r.short.is_some() && r.tries[0].trouble.is_some());
    r.take(None, &TURN, &Stop::default()).await;
    c.is_clean();
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_repository_or_in_plan_mode_it_does_not_begin() {
    let c = case(false, model(&[])).await;
    std::fs::remove_dir_all(c.root.join(".git")).expect("rm");
    let no = c.run(2, false).await.err().expect("refused");
    assert!(no.contains("not in a git repository"), "{no}");
    let mut plan = c.crew.clone();
    plan.policy.force(Mode::Plan);
    let asked = Asked::new(2, false, "x").expect("asked");
    let no = best::run(&plan, &asked, &Arc::default(), &|_| {}).await.err().expect("refused");
    assert!(no.contains("Plan mode"), "{no}");
    assert!(c.seen.lock().expect("seen").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn tries_that_wait_to_be_picked_keep_no_other_worktree_from_being_made() {
    let model = Model { writes: vec![Some(WRONG); 4], fault_in: None, slow: None, seen: Arc::default() };
    let c = case(false, model).await;
    let stop = Arc::new(Stop::default());
    let asked = Asked::new(4, true, "make add add").expect("asked");
    let round = best::run(&c.crew, &asked, &stop, &|_| {}).await.expect("a round");
    assert_eq!(round.tries.len(), 4);
    let fifth = ca_agent::worktree::apart::Apart::make(&c.crew, "a fifth", None, &stop);
    let fifth = tokio::time::timeout(Duration::from_secs(60), fifth).await.expect("it does not wait").expect("made");
    fifth.discard().await;
    round.take(None, &Owner::default(), &stop).await;
}
