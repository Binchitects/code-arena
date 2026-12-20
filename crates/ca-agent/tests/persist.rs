//! A run that persists (a run nobody answers) is sent back to its work when it ends with words while the plan has
//! steps open, or says it goes on; in a chat at most five times in a row with no tool call, and then the turn ends and
//! says why (where nobody answers it then starts afresh: `tests/endless.rs`). A chat is not sent back unless it asks
//! to be. A `BLOCKED:` line is a real blocker, questioned once where nobody answers.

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
    run_as(persist, true, answers).await
}

async fn run_as(
    persist: Option<bool>,
    unattended: bool,
    answers: Vec<String>,
) -> (ca_agent::TurnOutcome, Vec<serde_json::Value>, tempfile::TempDir) {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.persist = persist;
    if unattended {
        a.gateway.unattended();
    }
    a.gateway.retry_delay = std::time::Duration::ZERO;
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
async fn in_a_chat_a_model_that_will_not_go_on_is_sent_back_five_times_and_the_turn_says_why() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..8).map(|_| say("I will carry on with b.txt next.")));
    let (out, reqs, _d) = run_as(Some(true), false, answers).await;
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
    // Questioned once; said again, it is believed.
    answers.push(say("BLOCKED: the disk is still full."));
    let (out, _reqs, _d) = run(Some(true), answers).await;
    assert!(out.blocked && out.unfinished.is_some(), "a blocker said is an end that says why");
    assert!(out.answer.contains("BLOCKED: the disk is full."));
}

#[tokio::test]
async fn a_blocker_said_again_after_it_was_questioned_ends_the_turn_with_its_words() {
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        say("BLOCKED: I have no way to make b.txt."),
        say("BLOCKED: still no way to make b.txt."),
        say("never"),
    ];
    let (out, reqs, _d) = run(Some(true), answers).await;
    assert!(out.blocked);
    let why = out.unfinished.expect("a blocker is not a completed run");
    assert!(why.starts_with("stopped at a blocker the model reported: still no way to make b.txt"), "{why}");
    assert!(why.contains("left:") && why.contains("Make b.txt"), "{why}");
    assert_eq!(reqs.len(), 4);
}

#[tokio::test]
async fn a_plain_answer_with_no_plan_and_no_words_of_going_on_ends_as_before() {
    let (out, reqs, _d) =
        run(Some(true), vec![write(1, "a.txt"), say("a.txt is made and holds x."), say("never")]).await;
    assert_eq!(out.unfinished, None);
    assert_eq!(reqs.len(), 2);
}

async fn bare(
    persist: Option<bool>,
    unattended: bool,
    mode: Mode,
    answers: Vec<String>,
    plan_loaded: bool,
) -> (ca_agent::TurnOutcome, Vec<serde_json::Value>) {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("a.txt"), "x\n").expect("write");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), tools(), ca_agent::Window::default(), mode, "sys");
    a.persist = persist;
    if unattended {
        a.gateway.unattended();
    }
    if plan_loaded {
        let stale: ca_tools::plan::Plan = serde_json::from_value(json!({"title": "Old", "steps": [
            {"number": 1, "title": "Old step", "status": "todo"}]}))
        .expect("plan");
        a.ctx.plan.load(stale);
    }
    let out = a.turn("What does a.txt hold?", &mut Quiet).await.expect("turn");
    (out, main_requests(&seen))
}

#[tokio::test]
async fn a_call_refused_because_nobody_could_ask_waits_for_the_person_while_the_rest_is_done() {
    // Where nobody can answer, the model is sent back to do the rest, told the refused call waits for the person;
    // said blocked with nothing written since, the turn ends for the person at once (no question, no workaround).
    let answers = vec![
        write(1, "n.txt"),
        say("I will carry on with the rest next."),
        say("BLOCKED: n.txt waits for the person."),
        say("never"),
    ];
    let (out, reqs) = bare(Some(true), true, Mode::Ask, answers, false).await;
    assert!(!out.refused.is_empty(), "the write waited for a decision");
    let why = out.unfinished.expect("why");
    assert!(why.starts_with("stopped because what is left waits for the person: 1 call was refused"), "{why}");
    assert_eq!(reqs.len(), 3);
    let note = &notes_in(&reqs[2], NOTE)[0];
    assert!(
        note.contains("refused because this run cannot ask the person: write_file n.txt")
            && note.contains("do not get round them")
            && note.contains("do the rest of the work"),
        "{note}"
    );
    assert!(reqs.iter().all(|r| notes_in(r, "you said you are blocked").is_empty()), "not questioned");
    // Sent back to no avail with nothing written: the turn ends for the person, never started afresh.
    let mut answers = vec![write(1, "n.txt")];
    answers.extend((0..8).map(|_| say("I will carry on with the rest next.")));
    let (out, reqs) = bare(Some(true), true, Mode::Ask, answers, false).await;
    assert!(out.unfinished.expect("why").starts_with("stopped because what is left waits for the person"));
    assert_eq!(reqs.len(), 7, "the end, five send-backs, and the last end");
    assert!(reqs.iter().all(|r| notes_in(r, "started afresh").is_empty()));
}

#[tokio::test]
async fn a_plan_the_turn_did_not_work_on_is_not_the_turns_to_carry_on() {
    let answers = vec![call(1, "read_file", json!({"path": "a.txt"})), say("It holds x."), say("never")];
    let (out, reqs) = bare(Some(true), true, Mode::Yolo, answers, true).await;
    assert_eq!(out.unfinished, None);
    assert_eq!(reqs.len(), 2);
    assert!(reqs.iter().all(|r| notes_in(r, NOTE).is_empty()));
}

#[tokio::test]
async fn a_chat_that_persists_is_sent_back_with_its_own_note_but_not_when_it_asks_a_question() {
    let said = "I made n.txt. Next I will make the rest.";
    let answers =
        vec![write(1, "n.txt"), say(said), write(3, "m.txt"), say("Done: n.txt and m.txt are made."), say("never")];
    let (out, reqs) = bare(Some(true), false, Mode::Yolo, answers, false).await;
    assert_eq!(out.unfinished, None);
    let note = &notes_in(reqs.last().expect("last"), "(Code Arena: the task is not done")[0];
    assert!(!note.contains("nobody to answer") && note.contains("the person asked for all of it"), "{note}");
    // The same words as a question to the person end the turn in a chat; for a run nobody answers they do not.
    let ask = "I made n.txt. Shall I continue?";
    let (out, reqs) = bare(Some(true), false, Mode::Yolo, vec![write(1, "n.txt"), say(ask), say("never")], false).await;
    assert_eq!((out.unfinished, reqs.len()), (None, 2));
    let (_, reqs) =
        bare(Some(true), true, Mode::Yolo, vec![write(1, "n.txt"), say(ask), say("Done."), say("never")], false).await;
    assert_eq!(reqs.len(), 3, "where nobody can answer, the question is sent back");
}

#[tokio::test]
async fn the_setting_off_ends_a_turn_at_its_first_answer_with_no_tool_call() {
    let answers = vec![write(1, "n.txt"), say("Next I will make m.txt."), say("never")];
    let (out, reqs) = bare(Some(false), true, Mode::Yolo, answers, false).await;
    assert_eq!((out.unfinished, reqs.len()), (None, 2));
}
