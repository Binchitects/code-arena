//! `-p`, which nobody watches: a call that would ask is not run, and the run says so (its exit code and its result
//! name what waits for a decision); an error before the answer is the same JSON result as one after it.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// `run::NEEDS_DECISION`.
const NEEDS_DECISION: i32 = 3;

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
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
}

/// A model that answers one scripted event stream per request.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst).min(self.0.len() - 1);
        ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(self.0[i].clone())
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

fn writes(id: &str, file: &str) -> String {
    calls(id, "write_file", json!({"path": file, "content": "hi\n"}))
}

async fn gateway(answers: Vec<String>) -> MockServer {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Script(answers, AtomicUsize::new(0))).mount(&g).await;
    g
}

#[tokio::test]
async fn an_edit_refused_in_ask_mode_ends_the_run_with_its_own_code_and_names_the_call() {
    let g = gateway(vec![writes("w1", "x.txt"), says("I could not write it.")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "stdout: {stdout}\nstderr: {stderr}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["is_error"], false, "{v}");
    assert_eq!(v["result"], "I could not write it.", "{v}");
    assert!(v["session"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
    let waiting = v["needs_decision"].as_array().expect("a list");
    assert_eq!(waiting.len(), 1, "{v}");
    assert_eq!((&waiting[0]["tool"], &waiting[0]["subject"]), (&json!("write_file"), &json!("x.txt")), "{v}");
    assert!(!folder.path().join("x.txt").exists());
}

#[tokio::test]
async fn an_edit_refused_in_a_sub_agent_ends_the_run_with_its_own_code_and_names_the_call() {
    // The session's agent hands the edit to a sub-agent, which is refused it and reports; then the agent answers.
    let g = gateway(vec![
        calls("t1", "task", json!({"description": "write x", "prompt": "write x.txt"})),
        writes("w1", "x.txt"),
        says("I could not write it."),
        says("The sub-agent could not write it."),
    ])
    .await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "stdout: {stdout}\nstderr: {stderr}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["result"], "The sub-agent could not write it.", "{v}");
    let waiting = v["needs_decision"].as_array().expect("a list");
    assert_eq!(waiting.len(), 1, "{v}");
    assert_eq!((&waiting[0]["tool"], &waiting[0]["subject"]), (&json!("write_file"), &json!("x.txt")), "{v}");
    assert!(!folder.path().join("x.txt").exists());
}

#[tokio::test]
async fn text_output_lists_the_refused_call_on_stderr() {
    let g = gateway(vec![writes("w1", "x.txt"), says("I could not write it.")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "{stderr}");
    assert!(stderr.contains("Waiting for a decision: this run could not ask, so 1 call(s) were not run"), "{stderr}");
    assert!(stderr.contains("  write_file x.txt"), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "I could not write it.\n");
}

#[tokio::test]
async fn a_run_whose_calls_all_ran_exits_0_with_none_waiting() {
    let g = gateway(vec![writes("w1", "x.txt"), says("Wrote it.")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "auto-edit", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["needs_decision"], json!([]), "{v}");
    assert!(folder.path().join("x.txt").is_file());
}

#[tokio::test]
async fn a_goal_run_reports_a_call_refused_in_an_earlier_turn() {
    // Turn 1 tries an edit (refused) and answers; turn 2 answers; the budget of three requests ends the run.
    let g = gateway(vec![writes("w1", "done.txt"), says("I could not."), says("Still could not.")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "go", "--goal", "make done.txt --check test -f done.txt --steps 3", "--mode", "ask"])
        .args(["--output", "json", "-C"])
        .arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "stdout: {stdout}\nstderr: {stderr}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["result"], "Still could not.", "the last turn's answer: {v}");
    assert_eq!(v["needs_decision"][0]["subject"], "done.txt", "{v}");
}

#[tokio::test]
async fn a_turn_that_fails_after_a_refusal_is_an_error_and_still_names_the_call() {
    // One request a turn: the edit is refused, and the turn stops at its limit before it answers.
    let g = gateway(vec![writes("w1", "x.txt"), says("unused")]).await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    std::fs::write(config.join("settings.json"), json!({"agent.maxSteps": 1}).to_string()).expect("settings");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["is_error"], true, "{v}");
    assert_eq!(
        (&v["needs_decision"][0]["tool"], &v["needs_decision"][0]["subject"]),
        (&json!("write_file"), &json!("x.txt")),
        "{v}"
    );
}

#[tokio::test]
async fn a_sub_agent_that_fails_after_a_refusal_still_names_the_call() {
    // One step a turn: the sub-agent is refused the edit and stops at its limit; then so does the session's agent.
    let g = gateway(vec![
        calls("t1", "task", json!({"description": "write x", "prompt": "write x.txt"})),
        writes("w1", "x.txt"),
        says("unused"),
    ])
    .await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    std::fs::write(config.join("settings.json"), json!({"agent.maxSteps": 1}).to_string()).expect("settings");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["is_error"], true, "{v}");
    assert_eq!(
        (&v["needs_decision"][0]["tool"], &v["needs_decision"][0]["subject"]),
        (&json!("write_file"), &json!("x.txt")),
        "{v}"
    );
}

#[tokio::test]
async fn an_error_before_the_answer_is_a_json_result_too() {
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let g = gateway(vec![says("unused")]).await;
    // A folder that is not there.
    let gone = folder.path().join("gone");
    let mut c = code_arena(home.path());
    c.args(["-p", "hi", "--output", "json", "-C"]).arg(&gone);
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json on stdout");
    assert_eq!((&v["is_error"], &v["session"], &v["type"]), (&json!(true), &Value::Null, &Value::Null), "{v}");
    assert!(v["result"].as_str().is_some_and(|r| r.contains("gone")), "{v}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("gone"), "people still read it");

    // Not signed in, as one JSON line a stream ends with.
    let out = code_arena(home.path())
        .args(["-p", "hi", "--output", "stream-json", "-C"])
        .arg(folder.path())
        .output()
        .expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let last = stdout.lines().last().expect("a line");
    let v: Value = serde_json::from_str(last).expect("json");
    assert_eq!((&v["type"], &v["is_error"]), (&json!("result"), &json!(true)), "{v}");

    // A bad goal is told before the session begins: one result line, no start line.
    let mut c = code_arena(home.path());
    c.args(["-p", "hi", "--goal", "make it --check", "--output", "stream-json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!((out.status.code(), stdout.lines().count()), (Some(1), 1), "{stdout}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!((&v["type"], &v["is_error"], &v["session"]), (&json!("result"), &json!(true), &Value::Null), "{v}");
    assert!(v["result"].as_str().is_some_and(|r| r.contains("--check")), "{v}");

    // Text output keeps stdout empty.
    let out = code_arena(home.path()).args(["-p", "hi", "-C"]).arg(folder.path()).output().expect("runs");
    assert_eq!((out.status.code(), out.stdout.len()), (Some(1), 0));
}

#[tokio::test]
async fn a_run_taken_up_again_lets_the_call_allowed_once_run_once_and_refuses_every_other() {
    // The first run is refused the edit; the second, taken up with that call allowed, makes it, then tries another
    // edit and the same one again: both are refused, in the same mode.
    let first = gateway(vec![writes("w1", "x.txt"), says("I could not write it.")]).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let mut c = code_arena(home.path());
    c.args(["-p", "write x.txt", "--mode", "ask", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &first.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).expect("json");
    let session = v["session"].as_str().expect("session").to_string();
    let waited = &v["needs_decision"][0];
    let call = format!("{} {}", waited["tool"].as_str().expect("tool"), waited["subject"].as_str().expect("subject"));
    assert_eq!(call, "write_file x.txt");

    let again = gateway(vec![
        writes("w2", "x.txt"),
        writes("w3", "y.txt"),
        calls("w4", "write_file", json!({"path": "x.txt", "content": "again\n"})),
        says("Wrote x.txt."),
    ])
    .await;
    let mut c = code_arena(home.path());
    c.args(["-p", "Go on.", "--resume", &session, "--allow-once", &call, "--mode", "ask", "--output", "json", "-C"])
        .arg(folder.path());
    signed_in(&mut c, &again.uri());
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(NEEDS_DECISION), "stdout: {stdout}\nstderr: {stderr}");
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["session"], session.as_str(), "the same session: {v}");
    assert_eq!(std::fs::read_to_string(folder.path().join("x.txt")).expect("written"), "hi\n", "once only");
    assert!(!folder.path().join("y.txt").exists(), "another call stays refused");
    let waiting: Vec<(&str, &str)> = v["needs_decision"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|w| (w["tool"].as_str().unwrap_or(""), w["subject"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(waiting, [("write_file", "y.txt"), ("write_file", "x.txt")], "{v}");
    // The model was told what it may do.
    let asked = again.received_requests().await.expect("requests");
    let turn = asked.iter().find(|r| r.url.path() == "/v1/chat/completions").expect("asked the model");
    let request: Value = serde_json::from_slice(&turn.body).expect("json");
    assert!(request.to_string().contains("the person allows this call once"), "{request}");
}

#[test]
fn a_call_allowed_once_needs_a_run_taken_up_again() {
    let home = tempfile::tempdir().expect("home");
    let mut c = code_arena(home.path());
    c.args(["-p", "go", "--allow-once", "write_file x.txt", "--output", "json"]);
    signed_in(&mut c, "http://127.0.0.1:9");
    let out = c.output().expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_str(stdout.trim()).expect("json");
    assert_eq!(v["is_error"], true, "{v}");
    assert!(v["result"].as_str().is_some_and(|r| r.contains("--resume SESSION")), "{v}");
}
