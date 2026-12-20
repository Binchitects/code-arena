//! A reply that is thinking and nothing else is not the end of the work: the model is asked again at once, to act,
//! without thinking; after the second such reply the turn thinks no more.

mod common;

use ca_agent::policy::Mode;
use common::*;
use serde_json::{Value, json};

const NOTE: &str = "(Code Arena: your last reply was thinking only";

/// A reply with thought and neither words nor a call.
fn thought() -> String {
    let event = json!({"choices": [{"delta": {"reasoning_content": "First the parser, then the rest."}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn write(n: usize, name: &str) -> String {
    call(n, "write_file", json!({"path": name, "content": "x\n"}))
}

fn thinks(r: &Value) -> bool {
    r["chat_template_kwargs"]["enable_thinking"] != json!(false) && r["thinking_budget_tokens"] != json!(0)
}

async fn run(persist: Option<bool>, answers: Vec<String>) -> (ca_agent::TurnOutcome, Vec<Value>, tempfile::TempDir) {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.persist = persist;
    a.gateway.unattended();
    let out = a.turn("Make a.txt and b.txt.", &mut Quiet).await.expect("turn");
    (out, main_requests(&seen), d)
}

#[tokio::test]
async fn a_reply_of_thought_alone_is_asked_again_to_act_without_thinking_and_thinking_returns() {
    let (out, reqs, d) =
        run(Some(true), vec![thought(), write(2, "a.txt"), write(3, "b.txt"), say("Both are made.")]).await;
    assert_eq!(out.answer, "Both are made.");
    assert!(d.path().join("b.txt").is_file() && out.unfinished.is_none(), "{:?}", out.unfinished);
    assert_eq!(notes_in(&reqs[1], NOTE).len(), 1);
    assert!(thinks(&reqs[0]) && !thinks(&reqs[1]), "the retry acts");
    assert!(thinks(&reqs[2]), "and the step after it thinks again");
}

#[tokio::test]
async fn after_the_second_reply_of_thought_alone_the_turn_thinks_no_more() {
    let answers = vec![thought(), write(2, "a.txt"), thought(), write(4, "b.txt"), say("Both are made.")];
    let (out, reqs, d) = run(Some(true), answers).await;
    assert!(d.path().join("b.txt").is_file() && out.unfinished.is_none());
    assert!(!thinks(&reqs[3]) && !thinks(&reqs[4]), "no thinking for the rest of the turn");
}

#[tokio::test]
async fn with_persistence_off_the_reply_ends_the_turn_as_before() {
    let (_, reqs, _d) = run(Some(false), vec![thought(), say("unused")]).await;
    assert_eq!(reqs.len(), 1);
    assert!(notes_in(&reqs[0], NOTE).is_empty());
}
