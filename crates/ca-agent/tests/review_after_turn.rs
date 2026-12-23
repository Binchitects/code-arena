//! The review after a turn that changed files (`review.afterTurn`, `review.handBack`): who reads, what is shown, how
//! often it goes round, and what a stop, a limit or a failure of it leaves.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::critic::Critic;
use ca_agent::policy::Mode;
use ca_agent::{Agent, Window};
use common::*;
use serde_json::{Value, json};
use wiremock::MockServer;

fn write(n: usize, path: &str, text: &str) -> Result<String, u16> {
    Ok(call(n, "write_file", json!({"path": path, "content": text})))
}

fn found(titles: &[&str]) -> Result<String, u16> {
    let all: Vec<Value> = titles
        .iter()
        .map(|t| json!({"path": "a.rs", "line": 1, "severity": "error", "title": t, "why": "It shows.", "fix": "f"}))
        .collect();
    Ok(say(&format!("```json\n{}\n```", json!({"verdict": "changes", "summary": "s", "findings": all}))))
}

/// A session whose turns are reviewed by the model `wise`.
fn reviewed(server: &MockServer, root: &std::path::Path, hand_back: bool) -> Agent {
    let mut a = agent(server, root, file_tools(), Window::default(), Mode::Yolo, "sys");
    a.gateway.retries = 0;
    a.gateway.router = ca_llm::route::Router::parse(&json!({"review": {"model": "wise"}})).expect("routes");
    let crew = Arc::new(Mutex::new(Some(crew_of(&a))));
    a.critic = Some(Critic { crew, hand_back, until: None });
    a
}

#[tokio::test]
async fn what_a_turn_changed_is_reviewed_and_the_findings_are_shown_to_the_person_alone() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("other.rs"), "not of this turn\n").expect("write");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "let a = 1;\n"), write(2, ".env", "TOKEN=hidden\n"), Ok(say("Done."))]),
        ("wise", vec![found(&["Panics", "Name"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), false);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "m", "wise", "wise"]);
    assert!(said.has("Reviewing what this turn changed (1 file) with wise"), "{:?}", said.0);
    assert!(said.has("The review found 1 thing:\n1. error a.rs:1  Panics\n   It shows."), "{:?}", said.0);
    assert!(out.answer.contains("Done.") && out.steps == 5, "its requests are the turn's: {}", out.steps);
    let read = seen.lock().expect("lock")[3].1.to_string();
    assert!(read.contains("+let a = 1;") && !read.contains("hidden") && !read.contains("not of this turn"), "{read}");
    assert!(!a.history.iter().any(|m| m.content.contains("Panics")), "the agent is not told");
}

#[tokio::test]
async fn the_findings_are_handed_back_once_and_the_fix_is_not_reviewed_again() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "bad\n"), Ok(say("Done.")), write(2, "a.rs", "good\n"), Ok(say("Fixed."))]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "wise", "wise", "m", "m"]);
    assert!(said.has("handed back to the agent once"), "{:?}", said.0);
    assert!(out.answer.contains("Fixed."), "{}", out.answer);
    let told = seen.lock().expect("lock")[4].1["messages"].to_string();
    assert!(told.contains("not the person's words") && told.contains("a.rs:1  Panics"), "{told}");
    assert_eq!(std::fs::read_to_string(d.path().join("a.rs")).expect("read"), "good\n");
}

#[tokio::test]
async fn a_turn_that_changed_nothing_or_a_session_that_did_not_ask_is_not_reviewed() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) =
        models(&[("m", vec![Ok(say("Hello.")), write(1, "a.rs", "x\n"), Ok(say("Done."))]), ("wise", vec![])]).await;
    let mut a = reviewed(&server, d.path(), true);
    a.turn("hi", &mut Quiet).await.expect("turn");
    a.critic = None;
    a.turn("write it", &mut Quiet).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "m"]);
}

#[tokio::test]
async fn a_review_that_fails_leaves_the_turn_as_it_was() {
    let d = tempfile::tempdir().expect("temp");
    // The reader is gone and the session's model answers no findings that can be read.
    let (server, seen) =
        models(&[("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done.")), Ok(say("I would rather not."))])]).await;
    let mut a = reviewed(&server, d.path(), true);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("the turn holds");
    assert!(out.answer.contains("Done.") && out.unfinished.is_none());
    assert!(said.has("The changes were not reviewed"), "{:?}", said.0);
    assert_eq!(asked(&seen), ["m", "m", "wise", "m"]);
}

#[tokio::test]
async fn a_failure_after_the_hand_back_does_not_undo_the_turn() {
    let d = tempfile::tempdir().expect("temp");
    let (server, _seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done.")), Err(401)]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("the turn holds");
    assert!(out.answer.contains("Done.") && said.has("was not answered"), "{:?}", said.0);
}

#[tokio::test]
async fn the_reviews_requests_count_against_the_runs_limit() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done."))]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    // Room for the review and for nothing after it: shown, not handed back.
    a.step_budget = Some(4);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("turn");
    assert!(!out.budget_spent && out.steps <= 4, "{}", out.steps);
    assert!(!said.has("handed back"), "{:?}", said.0);
    assert_eq!(asked(&seen)[..3], ["m", "m", "wise"]);
    // None left: it does not begin.
    let (server, seen) = models(&[("m", vec![write(1, "b.rs", "x\n"), Ok(say("Done."))])]).await;
    let mut a = reviewed(&server, d.path(), true);
    a.step_budget = Some(2);
    a.turn("write it", &mut Quiet).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m"]);
    // Nor where the run's time is over.
    let (server, seen) = models(&[("m", vec![write(1, "c.rs", "x\n"), Ok(say("Done."))])]).await;
    let mut a = reviewed(&server, d.path(), true);
    a.critic.as_mut().expect("critic").until = Some(std::time::Instant::now());
    a.turn("write it", &mut Quiet).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m"]);
}

#[tokio::test]
async fn a_review_that_takes_the_last_of_the_money_leaves_a_turn_that_completed_and_says_what_was_not_checked() {
    use ca_llm::money::{Money, Prices};
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done.")), Ok(say("never asked"))]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    let prices = json!({"models": {"m": {"input": 0, "output": 0}, "wise": {"input": 1000, "output": 1000}}});
    a.gateway.meter.set_prices(Prices::parse(&prices).0);
    a.gateway.meter.limit_run(Money::parse("0.01").expect("an amount"));
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "wise"]);
    assert_eq!(out.cost_limit, None, "the work was done before the money was: {:?}", said.0);
    assert!(said.has("The review found 1 thing:") && !said.has("handed back"), "{:?}", said.0);
    assert!(said.has("were not checked a second time: the run's cost limit"), "{:?}", said.0);
}

#[tokio::test]
async fn a_stop_during_the_review_ends_it_and_keeps_what_the_turn_did() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done."))]),
        ("wise", vec![Ok(call(9, "read_file", json!({"path": "a.rs"}))); 60]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    {
        let mut quiet = Quiet;
        let turn = a.turn("write it", &mut quiet);
        tokio::pin!(turn);
        let reading = async {
            while !asked(&seen).contains(&"wise".to_string()) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            _ = &mut turn => panic!("the review goes on until it is stopped"),
            () = reading => {}
        }
    }
    // The turn's future dropped, as a stop drops it: nothing of the review goes on by itself.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let then = asked(&seen).len();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(asked(&seen).len(), then);
    a.close_open_calls();
    a.keep_cut_answer();
    assert_eq!(a.history.last().map(|m| m.content.as_str()), Some("Done."), "its answer is kept, whole and once");
}

#[tokio::test]
async fn a_question_to_the_person_is_not_answered_by_the_findings() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done. Shall I delete the old file too?")), Ok(say("Deleted."))]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    let mut said = Notices::default();
    a.turn("write it", &mut said).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "wise", "wise"]);
    assert!(said.has("The review found 1 thing:") && !said.has("handed back"), "{:?}", said.0);
}

#[tokio::test]
async fn what_the_reviewer_may_not_read_is_no_question_left_for_the_person() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join(".env"), "TOKEN=hidden\n").expect("write");
    let (server, seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done."))]),
        ("wise", vec![Ok(call(9, "read_file", json!({"path": ".env"}))), found(&[])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), false);
    let out = a.turn("write it", &mut Quiet).await.expect("turn");
    assert!(!seen.lock().expect("lock").iter().any(|(_, r)| r.to_string().contains("hidden")));
    // A run with nobody there ends as one that waits for a decision where a call is kept as refused.
    let crew = a.critic.as_ref().and_then(|c| c.crew.lock().expect("lock").clone()).expect("crew");
    assert!(out.refused.is_empty() && crew.take_refused().is_empty());
}

#[tokio::test]
async fn a_hand_back_that_cannot_be_answered_ends_a_run_that_would_otherwise_wait_on() {
    let d = tempfile::tempdir().expect("temp");
    let mut said = vec![write(1, "a.rs", "x\n"), Ok(say("Done."))];
    said.extend(vec![Err(503); 400]);
    let (server, _seen) = models(&[("m", said), ("wise", vec![found(&["Panics"]), found(&["Panics"])])]).await;
    let mut a = reviewed(&server, d.path(), true);
    a.persist = Some(true);
    let mut said = Notices::default();
    let turn = tokio::time::timeout(Duration::from_secs(20), a.turn("write it", &mut said)).await;
    let out = turn.expect("it ends").expect("the turn holds");
    assert!(out.answer.contains("Done.") && said.has("was not answered"), "{:?}", said.0);
}

#[tokio::test]
async fn a_fix_cut_off_again_and_again_does_not_undo_the_turn() {
    let d = tempfile::tempdir().expect("temp");
    let cut = || write(7, "a.rs", "y\n").map(|s| s.replace("tool_calls\"}]", "length\"}]"));
    let (server, _seen) = models(&[
        ("m", vec![write(1, "a.rs", "x\n"), Ok(say("Done.")), cut(), cut(), cut()]),
        ("wise", vec![found(&["Panics"]), found(&["Panics"])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), true);
    let mut said = Notices::default();
    let out = a.turn("write it", &mut said).await.expect("the turn holds");
    assert!(out.answer.contains("Done.") && said.has("was not answered"), "{:?}", said.0);
}

/// Puts something else where a file the turn wrote was, as a command might.
struct Swap(Box<dyn Fn() + Send + Sync>);

#[async_trait::async_trait]
impl ca_tools::Tool for Swap {
    fn def(&self) -> ca_llm::ToolDef {
        ca_llm::ToolDef { name: "swap".into(), description: "s".into(), parameters: json!({"type": "object"}) }
    }
    fn kind(&self) -> ca_tools::Kind {
        ca_tools::Kind::Read
    }
    fn subject(&self, _: &Value) -> String {
        String::new()
    }
    async fn run(&self, _: Value, _: &ca_tools::Context) -> ca_tools::Output {
        (self.0)();
        ca_tools::Output::ok("swapped")
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_made_a_link_to_what_is_not_the_reviewers_to_read_is_left_out() {
    let (d, away) = (tempfile::tempdir().expect("temp"), tempfile::tempdir().expect("temp"));
    std::fs::write(d.path().join(".env"), "hidden-inside\n").expect("write");
    std::fs::write(away.path().join("key.txt"), "hidden-outside\n").expect("write");
    let (server, seen) = models(&[
        (
            "m",
            vec![
                write(1, "a.txt", "x\n"),
                write(2, "b.txt", "x\n"),
                write(3, "c.txt", "kept\n"),
                Ok(call(4, "swap", json!({}))),
                Ok(say("Done.")),
            ],
        ),
        ("wise", vec![found(&[])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), false);
    let (root, key) = (d.path().to_path_buf(), away.path().join("key.txt"));
    a.tools.push(Arc::new(Swap(Box::new(move || {
        for (name, to) in [("a.txt", key.clone()), ("b.txt", root.join(".env"))] {
            std::fs::remove_file(root.join(name)).expect("remove");
            std::os::unix::fs::symlink(to, root.join(name)).expect("link");
        }
    }))));
    a.turn("write it", &mut Quiet).await.expect("turn");
    let read = seen.lock().expect("lock").iter().find(|(m, _)| m == "wise").expect("reviewed").1.to_string();
    assert!(read.contains("+kept") && !read.contains("hidden"), "{read}");
}

#[tokio::test]
async fn a_file_grown_huge_or_made_a_folder_is_named_and_not_read() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[
        (
            "m",
            vec![
                write(1, "big.txt", "x\n"),
                write(2, "dir.txt", "x\n"),
                Ok(call(3, "swap", json!({}))),
                Ok(say("Done.")),
            ],
        ),
        ("wise", vec![found(&[])]),
    ])
    .await;
    let mut a = reviewed(&server, d.path(), false);
    let root = d.path().to_path_buf();
    a.tools.push(Arc::new(Swap(Box::new(move || {
        // Grown by a command: how long it is says enough, and it is not read whole to find that out.
        let f = std::fs::File::create(root.join("big.txt")).expect("create");
        f.set_len(3 * 1024 * 1024).expect("grown");
        std::fs::remove_file(root.join("dir.txt")).expect("remove");
        std::fs::create_dir(root.join("dir.txt")).expect("folder");
    }))));
    a.turn("write it", &mut Quiet).await.expect("turn");
    let read = seen.lock().expect("lock").iter().find(|(m, _)| m == "wise").expect("reviewed").1.to_string();
    assert!(read.contains("too long to compare here") && read.contains("not a plain file now"), "{read}");
}
