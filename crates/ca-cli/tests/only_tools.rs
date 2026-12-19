//! `-p --only-tools`: the tool list of a schedule's run. A tool that is not on it is refused by the permission layer in
//! every mode, with a message that names the list; a listed one is decided as before.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

fn signed_in(c: &mut Command, gateway: &str) {
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
}

/// A model that answers one scripted event stream per request.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        match self.0.get(i) {
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.clone()),
            None => ResponseTemplate::new(400)
                .set_body_json(json!({"error": {"message": format!("the test's script has no answer {}", i + 1)}})),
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

/// What the model was told about its tool call, in the request that followed it.
async fn told(g: &MockServer) -> String {
    let seen: Vec<_> = g
        .received_requests()
        .await
        .expect("requests")
        .into_iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .collect();
    let second: Value = serde_json::from_slice(&seen.get(1).expect("a second request").body).expect("json");
    second["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(unix)]
#[tokio::test]
async fn a_tool_off_the_list_is_refused_in_yolo_with_the_list_named_and_nothing_runs() {
    let g = gateway(vec![calls("a", "run_shell", json!({"command": "touch made.txt"})), says("could not")]).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let mut c = code_arena(home.path());
    c.args(["-p", "make the file", "--mode", "yolo", "--only-tools", "list_dir,read_file", "--output", "json", "-C"])
        .arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!folder.path().join("made.txt").exists(), "the command was run");
    let said = told(&g).await;
    assert!(said.contains("run_shell is not one of the tools this run may use"), "{said}");
    assert!(said.contains("list_dir, read_file"), "the list is named: {said}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_tool_on_the_list_runs_as_its_mode_says_and_a_pattern_covers_a_family() {
    for list in ["run_shell", "run_*"] {
        let g = gateway(vec![calls("a", "run_shell", json!({"command": "touch made.txt"})), says("done")]).await;
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        let mut c = code_arena(home.path());
        c.args(["-p", "make the file", "--mode", "yolo", "--only-tools", list, "--output", "json", "-C"])
            .arg(folder.path());
        signed_in(&mut c, &g.uri());
        let out = c.output().expect("runs");
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(folder.path().join("made.txt").exists(), "{list}: the listed tool ran");
    }
}

#[tokio::test]
async fn the_list_is_for_a_run_without_a_person_only() {
    let g = gateway(vec![says("never")]).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let mut c = code_arena(home.path());
    c.args(["--only-tools", "read_file", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_ne!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--print"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(g.received_requests().await.expect("requests").is_empty());
}

#[tokio::test]
async fn a_reading_tool_off_the_list_is_refused_too_and_a_listed_one_is_not() {
    let g = gateway(vec![calls("a", "list_dir", json!({"path": "."})), says("could not")]).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let mut c = code_arena(home.path());
    c.args(["-p", "look", "--mode", "yolo", "--only-tools", "read_file", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    let out = c.output().expect("runs");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let said = told(&g).await;
    assert!(said.contains("list_dir is not one of the tools this run may use"), "{said}");
    assert!(said.contains("read_file"), "{said}");
    // Listed, the same call is answered with the folder, not with a refusal.
    let g = gateway(vec![calls("a", "list_dir", json!({"path": "."})), says("seen")]).await;
    let mut c = code_arena(home.path());
    c.args(["-p", "look", "--mode", "yolo", "--only-tools", "list_dir", "--output", "json", "-C"]).arg(folder.path());
    signed_in(&mut c, &g.uri());
    assert_eq!(c.output().expect("runs").status.code(), Some(0));
    assert!(!told(&g).await.contains("not one of the tools"));
}
