//! A long session of many turns at windows of 16,384, 32,768 and 131,072 tokens, over a scripted model: what the
//! one long turn of `ca-cli/tests/long_session.rs` does not reach, the summaries of earlier turns. A large list of a
//! server's tools is listed, not sent, and the server's opening note takes its share of a small window.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::policy::Mode;
use ca_agent::{Agent, EARLIER_PART, Window};
use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use common::*;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

const TURNS: usize = 30;
const NOTE: &str = "(Code Arena: stock joined.";
const FINDING: &str = "FINDING-7: the offset in the lexer is off by one";

struct Listed(usize);

#[async_trait::async_trait]
impl Tool for Listed {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: format!("mcp__stock__stock_tool_{:03}", self.0),
            description: format!("Moves the stock of shelf {} and says what was moved.", self.0),
            parameters: json!({"type": "object", "properties": {"shelf": {"type": "string"}}}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, _a: &Value) -> String {
        String::new()
    }
    async fn run(&self, _a: Value, _c: &Context) -> Output {
        Output::ok("3 boxes".to_string())
    }
}

/// Each turn: a read, then words. A summary request is answered from what it holds.
struct Model {
    window: u64,
    at: Mutex<usize>,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for Model {
    fn respond(&self, r: &WireRequest) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).expect("json");
        let summary = body["tool_choice"] == "none";
        self.seen.lock().expect("lock").push(body.clone());
        if summary {
            let found = body["messages"]
                .as_array()
                .expect("messages")
                .iter()
                .filter_map(|m| m["content"].as_str())
                .any(|c| c.contains(FINDING));
            let kept = if found { format!("- {FINDING}\n") } else { String::new() };
            let text = format!(
                "## Next steps (in order)\n- read on\n## Critical context\n{kept}## Goal\n- repair the lexer\n## Progress\n{}",
                "- a module was read and noted\n".repeat(12)
            );
            return ResponseTemplate::new(200).set_body_string(say(&text));
        }
        let mut at = self.at.lock().expect("lock");
        let n = *at;
        *at += 1;
        let turn = n / 2;
        let words: String = (0..(self.window as usize * 7 / 2 / 40 / 8)).map(|i| format!(" w{n}x{i}")).collect();
        let answer = if n % 2 == 1 {
            let found = if turn == 0 { FINDING } else { "" };
            say(&format!("Looked at it. {found}{words}"))
        } else if turn == 1 {
            call(n, "write_file", json!({"path": "early_change.rs", "content": "pub fn early() {}\n"}))
        } else {
            call(n, "read_file", json!({"path": format!("module_{}.rs", turn % 8), "limit": 100 + turn}))
        };
        ResponseTemplate::new(200).set_body_string(answer)
    }
}

/// `most` summaries at most.
async fn check(size: u64, most: usize) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model { window: size, at: Mutex::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("temp");
    for n in 0..8 {
        let body: String = (1..=200).map(|i| format!("module {n} line {i:04}: let v{i} = {i};\n")).collect();
        std::fs::write(dir.path().join(format!("module_{n}.rs")), body).expect("a file");
    }
    let window = Window::new(Some(size), Some(4_096), Some(80), 25);
    let mut a: Agent =
        agent(&server, dir.path(), file_tools(), window, Mode::Yolo, &"You are a coding agent. ".repeat(300));
    a.ctx.result_chars = a.window.result_chars();
    a.deferred = (1..=200).map(|i| Arc::new(Listed(i)) as Arc<dyn Tool>).collect();
    // The note at its share of a small window: 8 percent, in characters.
    let share = (size.min(40_000) as f64 * 0.08 * 3.5) as usize;
    a.opening_note(format!("{NOTE} Its instructions: {})", "ask the warehouse first. ".repeat(share / 25 - 4)));
    let note = a.opening[0].clone();
    for turn in 0..TURNS {
        a.turn(&format!("Question {turn}: look further."), &mut Quiet).await.expect("turn");
    }
    let (limit, ends_at) = (a.window.limit(), a.window.threshold() * 80 / 100);
    let seen = seen.lock().expect("lock");
    let (mut summaries, mut biggest, mut after) = (0, 0, Vec::new());
    let mut previous: Option<&Value> = None;
    let mut compacted = false;
    for (n, body) in seen.iter().enumerate() {
        let messages = body["messages"].as_array().expect("messages");
        let holds = tokens(body);
        if body["tool_choice"] == "none" {
            let answer = body["max_tokens"].as_u64().unwrap_or(0);
            assert!(holds + answer <= size, "{size}: summary request {n} of {holds} + {answer}");
            summaries += 1;
            compacted = true;
            continue;
        }
        assert!(holds <= limit, "{size}: request {n} holds {holds}, past {limit}");
        biggest = biggest.max(holds);
        let notes = messages.iter().filter(|m| m["content"] == note.as_str()).count();
        assert_eq!(notes, 1, "{size}: request {n} has the opening note {notes} times");
        if compacted {
            after.push(holds);
            assert!(messages[1]["content"].as_str().is_some_and(|c| c.starts_with(EARLIER_PART)), "{size}: {n}");
            assert_eq!(messages[2]["content"], note.as_str(), "{size}: request {n}: the note after the summary");
        } else if let Some(prev) = previous {
            let before = prev["messages"].as_array().expect("messages");
            assert_eq!(prev["tools"].to_string(), body["tools"].to_string(), "{size}: request {n}: tools");
            assert!(messages.len() > before.len(), "{size}: request {n} is shorter with no compaction");
            for (i, (was, now)) in before.iter().zip(messages).enumerate() {
                let said = now["content"].as_str().unwrap_or("");
                assert!(
                    serde_json::to_string(was).ok() == serde_json::to_string(now).ok()
                        || now["role"] == "tool" && (said.starts_with("(Cleared") || said.starts_with("(Summarised")),
                    "{size}: request {n}, message {i}: {was}\nbecame {now}"
                );
            }
        }
        compacted = false;
        previous = Some(body);
    }
    println!(
        "window {size}: {} requests, the biggest {biggest} tokens (limit {limit}); {summaries} summaries; after each compaction {after:?} tokens (a small window ends at {ends_at})",
        seen.len() - summaries
    );
    assert!(summaries >= 1, "{size}: the session was long enough to compact");
    assert!(summaries <= most, "{size}: {summaries} summaries, over {most}");
    if size < 32_768 {
        assert!(after.iter().all(|&h| h <= ends_at), "{size}: a compaction with no headroom: {after:?} over {ends_at}");
    }
    let said: String = a.history.iter().map(|m| m.content.as_str()).collect::<Vec<_>>().join("\n");
    assert!(said.contains(FINDING), "{size}: what was found early: {said}");
    assert!(said.contains("early_change.rs"), "{size}: the file changed early");
}

/// The tokens a request holds, counted as Code Arena counts them before an engine says otherwise.
fn tokens(body: &Value) -> u64 {
    let len = |v: &Value| v.as_str().map_or(0, str::len);
    let mut chars = 0;
    for (i, m) in body["messages"].as_array().expect("messages").iter().enumerate() {
        chars += len(&m["content"]);
        if i > 0 {
            chars += 12;
        }
        for c in m["tool_calls"].as_array().into_iter().flatten() {
            chars += len(&c["function"]["name"]) + len(&c["function"]["arguments"]) + 30;
        }
    }
    for t in body["tools"].as_array().into_iter().flatten() {
        let f = &t["function"];
        chars += len(&f["name"]) + len(&f["description"]) + f["parameters"].to_string().len() + 30;
    }
    (chars as f64 / 3.5).ceil() as u64
}

#[tokio::test]
async fn many_turns_at_16k() {
    check(16_384, 4).await;
}

#[tokio::test]
async fn many_turns_at_32k() {
    check(32_768, 3).await;
}

#[tokio::test]
async fn many_turns_at_131k() {
    check(131_072, 2).await;
}
