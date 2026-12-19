//! A run that persists (a run nobody answers) is sent back to its work when it ends with words while the plan has
//! steps open, or says it goes on; at most five times in a row with no tool call, and then the turn ends and says
//! why. A chat is not sent back unless it asks to be. A `BLOCKED:` line is a real blocker.

mod common;

use ca_agent::policy::Mode;
use common::*;
use serde_json::json;

const NOTE: &str = "(Code Arena: this run has nobody to answer";

fn plan() -> String {
    call(
        1,
        "plan",
        json!({"title": "Three files", "steps": [
            {"title": "Make a.txt", "files": ["a.txt"]},
            {"title": "Make b.txt", "files": ["b.txt"]},
            {"title": "Make c.txt", "files": ["c.txt"]}]}),
    )
}

fn write(n: usize, name: &str) -> String {
    call(n, "write_file", json!({"path": name, "content": "x\n"}))
}

fn tools() -> Vec<std::sync::Arc<dyn ca_tools::Tool>> {
    let mut t = file_tools();
    t.push(std::sync::Arc::new(ca_tools::plan::PlanTool));
    t
}

async fn run(
    persist: Option<bool>,
    answers: Vec<String>,
) -> (ca_agent::TurnOutcome, Vec<serde_json::Value>, tempfile::TempDir) {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.persist = persist;
    let out = a.turn("Make a.txt, b.txt and c.txt.", &mut Quiet).await.expect("turn");
    (out, main_requests(&seen), d)
}

#[tokio::test]
async fn a_run_that_persists_is_sent_back_while_the_plan_has_steps_open_and_then_ends_done() {
    let (out, reqs, d) = run(
        Some(true),
        vec![
            plan(),
            write(2, "a.txt"),
            say("a.txt is made. I will carry on with b.txt and c.txt next."),
            write(4, "b.txt"),
            say("Shall I continue with c.txt?"),
            write(6, "c.txt"),
            call(7, "plan", json!({"steps": [{"number": 1, "status": "done"}, {"number": 2, "status": "done"}, {"number": 3, "status": "done"}]})),
            say("All three files are made."),
        ],
    )
    .await;
    assert!(d.path().join("c.txt").exists());
    assert_eq!(out.answer.trim_end().rsplit('\n').next(), Some("All three files are made."));
    assert_eq!(out.unfinished, None);
    // The plan keeper's own single send-back answers the first end; the persistence note, the second.
    let notes = notes_in(reqs.last().expect("last"), NOTE);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("open:") && notes[0].contains("BLOCKED:"), "{}", notes[0]);
}

#[tokio::test]
async fn a_chat_is_not_sent_back_and_off_is_off() {
    for persist in [None, Some(false)] {
        let (out, reqs, d) =
            run(persist, vec![plan(), write(2, "a.txt"), say("I will carry on next."), say("never")]).await;
        assert!(!d.path().join("b.txt").exists());
        assert_eq!(out.unfinished, None, "a chat is told nothing it did not ask for");
        // The plan keeper's own single send-back is the old behaviour and is not the persistence note.
        assert!(reqs.iter().all(|r| notes_in(r, NOTE).is_empty()));
    }
}

#[tokio::test]
async fn a_model_that_will_not_go_on_is_sent_back_five_times_and_the_turn_says_why() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..8).map(|_| say("I will carry on with b.txt next.")));
    let (out, reqs, _d) = run(Some(true), answers).await;
    let why = out.unfinished.expect("it says why");
    assert!(why.starts_with("stopped because the model ended its turn 5 times in a row"), "{why}");
    assert!(why.contains("Make b.txt"), "it says what is left: {why}");
    // The plan, a write, the answer (the plan keeper's own send-back), five answers sent back, and the sixth ends it.
    assert_eq!(reqs.len(), 3 + 6, "{}", reqs.len());
}

#[tokio::test]
async fn a_tool_call_between_the_nudges_clears_the_count() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    for i in 0..4 {
        answers.push(say("I will carry on."));
        answers.push(write(10 + i, &format!("f{i}.txt")));
    }
    answers.push(say("BLOCKED: the disk is full."));
    let (out, _reqs, _d) = run(Some(true), answers).await;
    assert_eq!(out.unfinished, None, "a blocker said is a normal end");
    assert!(out.answer.contains("BLOCKED: the disk is full."));
}

#[tokio::test]
async fn a_blocker_ends_the_turn_with_its_words_at_once() {
    let (out, reqs, _d) =
        run(Some(true), vec![plan(), write(2, "a.txt"), say("BLOCKED: I have no way to make b.txt."), say("never")])
            .await;
    assert_eq!(out.unfinished, None);
    assert_eq!(reqs.len(), 3);
}

#[tokio::test]
async fn a_plain_answer_with_no_plan_and_no_words_of_going_on_ends_as_before() {
    let (out, reqs, _d) =
        run(Some(true), vec![write(1, "a.txt"), say("a.txt is made and holds x."), say("never")]).await;
    assert_eq!(out.unfinished, None);
    assert_eq!(reqs.len(), 2);
}
