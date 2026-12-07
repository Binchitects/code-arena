//! A small window's context: large results within their budget, and summary requests that can finish.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ca_agent::policy::Mode;
use ca_agent::{Agent, Window};
use ca_llm::Message;
use common::*;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

/// One answer per request, whatever it asks; a request past the last one is refused.
struct InOrder {
    answers: Vec<String>,
    at: AtomicUsize,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for InOrder {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        self.seen.lock().expect("lock").push(serde_json::from_slice(&req.body).expect("json"));
        match self.answers.get(self.at.fetch_add(1, Ordering::SeqCst)) {
            Some(a) => ResponseTemplate::new(200).set_body_string(a.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

fn ended(text: &str, finish: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": finish}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// An agent in a 16K window over a model that answers `answers`, with a prefix of about `prefix` tokens.
async fn small(answers: Vec<String>, prefix: u64) -> (MockServer, Agent, tempfile::TempDir, Arc<Mutex<Vec<Value>>>) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(InOrder { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(16_384), Some(4_096), Some(80), 25);
    let mut a = agent(&server, dir.path(), file_tools(), window, Mode::Yolo, "You are a coding agent.");
    let have = a.context_used();
    if prefix > have {
        a.system.push_str(&"x".repeat(((prefix - have) as f64 * a.window.chars_per_token) as usize));
    }
    (server, a, dir, seen)
}

/// An earlier turn of about 3,500 characters, and the person's next message.
fn two_turns(a: &mut Agent) {
    a.history.push(Message::user(format!("Look at the parser. {}", "a".repeat(2_000))));
    a.history.push(Message::assistant(format!("I looked. {}", "b".repeat(1_500))));
    a.history.push(Message::user("Now fix it."));
}

fn asked(request: &Value) -> &str {
    request["messages"].as_array().and_then(|m| m.last()).and_then(|m| m["content"].as_str()).expect("an ask")
}

#[tokio::test]
async fn a_summary_request_does_not_think_has_room_to_finish_and_is_asked_once_more_when_cut() {
    let cut = ended("## Next steps (in order)\n- fix the parser\n## Progr", "length");
    let whole = ended("## Next steps (in order)\n- fix the parser, shorter\n## Goal\n- a parser", "stop");
    let (_s, mut a, _d, seen) = small(vec![cut, whole], 7_500).await;
    two_turns(&mut a);
    a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 2, "cut at its limit: asked once more");
    for r in seen.iter() {
        assert_eq!(r["tool_choice"], "none");
        assert_eq!(r["chat_template_kwargs"], json!({"enable_thinking": false}));
        assert_eq!(r["max_tokens"], 2_048, "room to finish, past the {} kept", 1_367);
    }
    let (first, second) = (asked(&seen[0]), asked(&seen[1]));
    assert!(second.starts_with(first), "the same ask, with a word on the cut: {second}");
    assert!(second[first.len()..].contains("cut off"), "{second}");
    let (a_messages, b_messages) =
        (seen[0]["messages"].as_array().expect("m"), seen[1]["messages"].as_array().expect("m"));
    assert_eq!(a_messages[..a_messages.len() - 1], b_messages[..b_messages.len() - 1], "the cached start stays");
    assert!(a.history[0].content.contains("- fix the parser, shorter\n## Goal"), "{}", a.history[0].content);
    let next = first.find("## Next steps").expect("next steps");
    let critical = first.find("## Critical context").expect("critical context");
    let goal = first.find("## Goal").expect("goal");
    assert!(next < critical && critical < goal, "what a cut must not take comes first: {first}");
}

#[tokio::test]
async fn a_retry_that_fails_leaves_what_the_cut_summary_said() {
    let cut = ended("## Next steps (in order)\n- fix the parser\n## Progr", "length");
    let (_s, mut a, _d, seen) = small(vec![cut], 7_500).await;
    two_turns(&mut a);
    a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
    assert_eq!(seen.lock().expect("lock").len(), 2);
    let note = &a.history[0].content;
    assert!(note.contains("- fix the parser") && !note.contains("## Progr"), "{note}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_large_results_view_is_within_the_result_budget() {
    let command = "i=0; while [ $i -lt 400 ]; do i=$((i+1)); printf 'line %d %0250d\\n' $i 0; [ $i -eq 200 ] && echo 'error: in the middle'; done";
    for (size, errors) in [(16_384u64, true), (32_768, true)] {
        let server = MockServer::start().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let step = call(1, "run_shell", json!({"command": command}));
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(InOrder { answers: vec![step, say("ok")], at: AtomicUsize::new(0), seen: seen.clone() })
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let window = Window::new(Some(size), Some(4_096), Some(80), 25);
        let mut a = agent(&server, dir.path(), shell_tools(), window, Mode::Yolo, "sys");
        a.turn("run it", &mut Quiet).await.expect("turn");
        let seen = seen.lock().expect("lock");
        let view = seen[1]["messages"].as_array().expect("m").last().expect("last")["content"].as_str().expect("t");
        let most = a.ctx.result_chars;
        assert!(view.chars().count() <= most, "{} characters of a budget of {most}", view.chars().count());
        assert!(view.chars().count() > most * 3 / 5, "the budget is used: {}", view.chars().count());
        assert!(view.contains("It is kept as r1: read_result"), "{view}");
        assert!(view.contains("line 1 0") && view.contains("line 400 0"), "its start and its end");
        assert!(!errors || view.contains("error: in the middle"), "{view}");
    }
}
