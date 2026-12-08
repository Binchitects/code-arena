//! A run with a Code Arena home of its own, as the quality gate makes one, still has the person's real folders on the
//! disk: `CODE_ARENA_SANDBOX_HIDE` keeps the agent's commands from reading them. The "person" here is a made-up one.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const SENTINEL: &str = "SENTINEL-of-the-persons-files";

fn sse(delta: Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// What a `cat` of the person's files, run by the agent, gave the model; `hide` is the variable's value, if set.
async fn cat(person: &Path, hide: Option<&std::ffi::OsStr>) -> String {
    let gateway = MockServer::start().await;
    let command = format!(
        "cat {p}/config/credentials.json {p}/data/sessions.db {p}/data/memory/notes.md 2>&1; echo ran",
        p = person.display()
    );
    let call = json!({"index": 0, "id": "c1", "function": {"name": "run_shell", "arguments": json!({"command": command}).to_string()}});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"tool_calls": [call]}), "tool_calls"))
        .up_to_n_times(1)
        .mount(&gateway)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"content": "done"}), "stop"))
        .mount(&gateway)
        .await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    let settings = json!({"tools.sandbox": "on", "mcp.context7": false});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let project = tempfile::tempdir().expect("project");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "CODE_ARENA_SANDBOX_HIDE"] {
        c.env_remove(v);
    }
    if let Some(h) = hide {
        c.env("CODE_ARENA_SANDBOX_HIDE", h);
    }
    let out = c
        .args(["-p", "look", "--mode", "yolo", "--output", "json", "-C"])
        .arg(project.path())
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = gateway.received_requests().await.expect("requests");
    let body: Value = serde_json::from_slice(&seen.last().expect("a request").body).expect("json");
    let result = body["messages"].as_array().expect("messages").iter().find(|m| m["role"] == "tool");
    result.expect("the command's result")["content"].as_str().expect("text").to_string()
}

#[tokio::test]
async fn a_runs_commands_cannot_read_the_folders_it_is_told_to_hide() {
    if ca_tools::sandbox::find().is_err() {
        assert_ne!(std::env::var("SAFE_TESTS_REQUIRED").as_deref(), Ok("1"), "no sandbox where one is required");
        return;
    }
    // Not under a temporary folder: the sandbox's own /tmp would hide it whatever the program did.
    let kept = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("person");
    let person = std::fs::canonicalize(kept.path()).expect("canon");
    std::fs::create_dir_all(person.join("config")).expect("config");
    std::fs::create_dir_all(person.join("data/memory")).expect("data");
    for f in ["config/credentials.json", "data/sessions.db", "data/memory/notes.md"] {
        std::fs::write(person.join(f), format!("{SENTINEL} {f}\n")).expect("a file");
    }
    let open = cat(&person, None).await;
    assert_eq!(
        open.matches(SENTINEL).count(),
        3,
        "without the variable they are read, so the check means something: {open}"
    );
    let hide = std::env::join_paths([person.join("config"), person.join("data")]).expect("paths");
    let shut = cat(&person, Some(&hide)).await;
    assert!(shut.contains("ran") && !shut.contains(SENTINEL), "{shut}");
}
