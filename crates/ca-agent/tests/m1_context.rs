//! A small window's context: large results within their budget, summary requests that can finish, and a summary
//! that fails without losing the one before it.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ca_agent::policy::Mode;
use ca_agent::{Agent, EARLIER_PART, Window};
use ca_llm::Message;
use common::*;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

/// How a summary of a turn's own steps begins.
const STEPS: &str = "(Code Arena: the earlier steps of this turn are summarized here";

/// An answer that refuses the request as past the window.
const FULL: &str = "full";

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
            Some(a) if a == FULL => ResponseTemplate::new(400)
                .set_body_json(json!({"error": {"message": "maximum context length is 16384 tokens"}})),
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
        assert!(r.get("chat_template_kwargs").is_none(), "the session's own, which has none: {r}");
        assert_eq!(r["thinking_budget_tokens"], 0);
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

/// The estimate was short and the engine refuses the longer answer's room: asked again with the room the summary
/// is kept to, not given up.
#[tokio::test]
async fn a_summary_refused_for_its_answers_room_is_asked_again_with_less() {
    let (_s, mut a, _d, seen) = small(vec![FULL.into(), ended("## Goal\n- a parser", "stop")], 7_500).await;
    two_turns(&mut a);
    a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 2);
    assert_eq!((&seen[0]["max_tokens"], &seen[1]["max_tokens"]), (&json!(2_048), &json!(1_367)));
    assert!(a.history[0].content.contains("- a parser"), "{}", a.history[0].content);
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

#[tokio::test]
async fn a_failed_summary_keeps_the_one_before_it_and_adds_what_happened_since() {
    let (_s, mut a, _d, _) = small(vec![], 7_500).await;
    a.note(format!(
        "{EARLIER_PART} is summarized here; every message is kept.)\n\n## Next steps (in order)\n- patch lexer\n## Critical context\n- FINDING-7: the offset is off by one\n{}",
        "- another fact that was found and kept\n".repeat(200)
    ));
    a.history.push(Message::user("Check the tests too."));
    a.history.push(Message::assistant("ANSWER-SINCE: the tests fail in lexer_spans."));
    a.history.push(Message::user("Go on."));
    a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
    let note = a.history[0].content.clone();
    assert!(note.contains("FINDING-7: the offset is off by one"), "{note}");
    assert!(note.contains("\n\n## Since that summary\n## State\n"), "{note}");
    assert!(note.contains("Check the tests too.") && note.contains("ANSWER-SINCE"), "{note}");
    assert_eq!(note.matches(EARLIER_PART).count(), 1, "{note}");
    let kept = (1_367.0 * a.window.chars_per_token) as usize;
    assert!(note.len() <= kept + 200, "within the summary's cap and its heading: {} of {kept}", note.len());
}

/// Two summaries of a turn's steps fail one after the other: what the first one the model wrote found is still there.
#[tokio::test]
async fn a_finding_survives_two_failed_summaries_of_a_turns_steps() {
    let (_s, mut a, _d, seen) = small(vec![], 7_500).await;
    a.history.push(Message::user("Fix the lexer."));
    a.note(format!(
        "{STEPS}; every step is kept.)\n\n## Critical context\n- FINDING-7: the offset is off by one\n{}",
        "- another fact that was found and kept\n".repeat(200)
    ));
    for round in 0..2 {
        for n in 0..6 {
            let mut m = Message::assistant(format!("Round {round} step {n}."));
            m.tool_calls = vec![ca_llm::ToolCall {
                id: format!("r{round}-{n}"),
                name: "grep".into(),
                arguments: json!({"pattern": format!("needle-{round}-{n}")}).to_string(),
            }];
            a.history.push(m);
            a.history.push(Message::tool(format!("r{round}-{n}"), "z".repeat(3_000)));
        }
        a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
        let note = &a.history[1].content;
        assert!(note.starts_with(STEPS), "{note}");
        assert!(note.contains("FINDING-7: the offset is off by one"), "round {round}: {note}");
        assert!(note.contains(&format!("needle-{round}-")), "round {round}: what happened since: {note}");
        let kept = (1_367.0 * a.window.chars_per_token) as usize;
        assert!(note.len() <= kept + 200, "{} of {kept}", note.len());
    }
    assert!(seen.lock().expect("lock").len() >= 2, "a summary was asked for each time");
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

/// A skill the session loaded is said again in the summary note of a compaction, so its instructions are followed
/// after the messages that held them were summarized away: the request after the compaction carries them.
#[tokio::test]
async fn a_loaded_skills_instructions_survive_a_compaction_in_the_next_request() {
    let answers = vec![ended("## Goal\n- a parser", "stop"), ended("Going on.", "stop")];
    let (_s, mut a, _d, seen) = small(answers, 7_500).await;
    let record = ca_agent::skill_record::SkillRecord::default();
    record.record("gate-fix", "Always run the gate before any commit. SKILL-BODY-MARK-91", 1);
    a.skill_record = Some(record);
    two_turns(&mut a);
    a.compact(&mut Quiet, true).await.expect("compaction").expect("a summary");
    let note = &a.history[0].content;
    assert!(note.contains("Skills in use") && note.contains("SKILL-BODY-MARK-91"), "{note}");
    // The next request the model gets carries it, though the messages that held the skill are summarized away.
    a.turn("Go on with the parser.", &mut Quiet).await.expect("turn");
    let seen = seen.lock().expect("lock");
    assert_eq!(seen.len(), 2, "the summary's request, then the turn's");
    let next = seen[1].to_string();
    assert!(next.contains("SKILL-BODY-MARK-91") && next.contains("Go on with the parser."), "{next}");
    assert!(!seen[0].to_string().contains("SKILL-BODY-MARK-91"), "the summary's own request is not told of it");
}
