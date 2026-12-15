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

/// What a `cat` of the person's files, run by the agent, a `read_file` of one and a full `run_code` that opens them
/// gave the model; `hide` is the variable's value, if set.
async fn cat(person: &Path, hide: Option<&std::ffi::OsStr>) -> (String, String, String) {
    let gateway = MockServer::start().await;
    let command = format!(
        "cat {p}/config/credentials.json {p}/data/sessions.db {p}/data/memory/notes.md {p}/elsewhere/ca.pem 2>&1; echo ran",
        p = person.display()
    );
    let call = json!({"index": 0, "id": "c1", "function": {"name": "run_shell", "arguments": json!({"command": command}).to_string()}});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"tool_calls": [call]}), "tool_calls"))
        .up_to_n_times(1)
        .mount(&gateway)
        .await;
    let file = json!({"path": person.join("config/credentials.json")}).to_string();
    let read = json!({"index": 0, "id": "c2", "function": {"name": "read_file", "arguments": file}});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"tool_calls": [read]}), "tool_calls"))
        .up_to_n_times(1)
        .mount(&gateway)
        .await;
    let code = format!(
        "for f in ['config/credentials.json', 'data/sessions.db', 'elsewhere/ca.pem']:\n    try:\n        print(open('{}/' + f).read())\n    except OSError as e:\n        print(e)\nprint('ran')",
        person.display()
    );
    let args = json!({"code": code, "safe": false}).to_string();
    let run = json!({"index": 0, "id": "c3", "function": {"name": "run_code", "arguments": args}});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"tool_calls": [run]}), "tool_calls"))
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
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = gateway.received_requests().await.expect("requests");
    let body: Value = serde_json::from_slice(&seen.last().expect("a request").body).expect("json");
    let result = |id: &str| {
        let all = body["messages"].as_array().expect("messages");
        let m = all.iter().find(|m| m["role"] == "tool" && m["tool_call_id"] == id).expect("the call's result");
        m["content"].as_str().expect("text").to_string()
    };
    (result("c1"), result("c2"), result("c3"))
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
    std::fs::create_dir_all(person.join("elsewhere")).expect("elsewhere");
    for f in ["config/credentials.json", "data/sessions.db", "data/memory/notes.md", "elsewhere/ca.pem"] {
        std::fs::write(person.join(f), format!("{SENTINEL} {f}\n")).expect("a file");
    }
    // A file of the login that is a link to elsewhere.
    std::os::unix::fs::symlink(person.join("elsewhere/ca.pem"), person.join("config/arena-ca.pem")).expect("a link");
    let (open, file, code) = cat(&person, None).await;
    // The file tools keep to the project whatever the sandbox hides.
    assert!(!file.contains(SENTINEL), "read_file outside the project: {file}");
    assert_eq!(
        open.matches(SENTINEL).count(),
        4,
        "without the variable they are read, so the check means something: {open}"
    );
    assert_eq!(code.matches(SENTINEL).count(), 3, "and by a full run of code: {code}");
    // The list as the quality gate writes it: folders, a file within one of them, where a link of the login leads, and
    // what is not there. With `/`, which holds the project and so is not hidden, and a relative one, which counts for
    // nothing.
    let hide = std::env::join_paths([
        person.join("config"),
        person.join("data"),
        person.join("config/credentials.json"),
        person.join("elsewhere/ca.pem"),
        person.join("not-there"),
        "/".into(),
        std::path::PathBuf::from("relative"),
    ])
    .expect("paths");
    let (shut, file, code) = cat(&person, Some(&hide)).await;
    assert!(shut.contains("ran") && !shut.contains(SENTINEL), "{shut}");
    assert!(!file.contains(SENTINEL), "{file}");
    assert!(code.contains("ran") && !code.contains(SENTINEL), "{code}");
}
