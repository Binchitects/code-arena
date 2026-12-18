//! `-p --max-turns` and `--max-seconds`: a run that hits a limit exits 4 and says why in its result.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// `run::LIMIT`.
const LIMIT: i32 = 4;

fn code_arena(home: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// Signed in to a fake Arena whose gateway is `gateway`.
fn signed_in(c: &mut Command, gateway: &str) {
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
}

/// A model that answers one scripted event stream per request. Past its last answer it refuses every request (a run
/// never goes on by itself); [`FAIL`] in it refuses that request.
struct Script(Vec<String>, AtomicUsize);

/// In a script: this request fails (a refusal the gateway does not ask again).
const FAIL: &str = "(fail)";

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        let refuse = |message: String| ResponseTemplate::new(400).set_body_json(json!({"error": {"message": message}}));
        match self.0.get(i).map(String::as_str) {
            None => refuse(format!("The test's script has no answer for request {} (it has {}).", i + 1, self.0.len())),
            Some(FAIL) => refuse(format!("The test's script fails request {}.", i + 1)),
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.to_string()),
        }
    }
}

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn says(text: &str) -> String {
    sse(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

fn calls(id: &str, tool: &str, args: Value) -> String {
    let args = args.to_string();
    sse(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": tool,
                "arguments": args}}]}, "finish_reason": "tool_calls"}]}))
}

async fn gateway(answers: Vec<String>) -> MockServer {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Script(answers, AtomicUsize::new(0))).mount(&g).await;
    g
}

fn reads(id: &str) -> String {
    calls(id, "list_dir", json!({"path": "."}))
}

#[tokio::test]
async fn a_run_that_uses_its_requests_exits_4_and_says_max_turns() {
    let g = gateway(vec![reads("a"), reads("b"), says("never reached")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "look around", "--mode", "yolo", "--max-turns", "2", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(LIMIT), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["exit_reason"], "max_turns", "{v}");
    assert_eq!(v["steps"], 2, "{v}");
}

#[tokio::test]
async fn a_run_that_answers_in_time_exits_0_with_its_counts() {
    let g = gateway(vec![says("done")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "hi", "--max-turns", "5", "--max-seconds", "60", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!((&v["exit_reason"], &v["steps"], &v["tool_calls"]), (&json!("completed"), &json!(1), &json!(0)), "{v}");
}

#[tokio::test]
async fn a_run_past_its_seconds_exits_4_and_says_max_seconds() {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(20)).set_body_string(says("late")),
        )
        .mount(&g)
        .await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "hi", "--max-seconds", "2", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(LIMIT), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!((&v["exit_reason"], &v["is_error"]), (&json!("max_seconds"), &json!(true)), "{v}");
}
