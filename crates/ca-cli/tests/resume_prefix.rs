//! A session taken up again with `-c` sends the model what it sent before, byte for byte, then the new message: the
//! server's cache of the conversation holds. The real binary against a fake gateway.

#![cfg(unix)]

use std::process::Command;
use std::sync::Mutex;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Answers each request with the next of `steps` (a tool call's name and arguments), then with words.
struct Script(Mutex<Vec<(&'static str, Value)>>);

impl wiremock::Respond for Script {
    fn respond(&self, _r: &wiremock::Request) -> ResponseTemplate {
        let mut steps = self.0.lock().expect("steps");
        let choice = if steps.is_empty() {
            json!({"delta": {"content": "done"}, "finish_reason": "stop"})
        } else {
            let (name, args) = steps.remove(0);
            let call = json!({"index": 0, "id": format!("c{}", steps.len()), "function": {"name": name, "arguments": args.to_string()}});
            json!({"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [choice]})))
    }
}

/// The chat requests of `-p` with `steps` called, then of `-c -p`: the last of the first run, the first of the second.
async fn before_and_after(steps: Vec<(&'static str, Value)>) -> (Value, Value) {
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Script(Mutex::new(steps))).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    // A file that is there stands for a browser: its tools are listed, and a note of the session's start says so.
    std::fs::write(home.path().join("config/settings.json"), json!({"browser.executable": "/bin/sh"}).to_string())
        .expect("settings");
    let project = tempfile::tempdir().expect("project");
    std::fs::create_dir(project.path().join(".git")).expect("a repository");
    std::fs::write(project.path().join("notes.txt"), "the answer is 42\n").expect("notes");
    let chats = async || -> Vec<Value> {
        let seen = gateway.received_requests().await.expect("requests");
        seen.iter()
            .filter(|r| r.url.path() == "/v1/chat/completions")
            .map(|r| serde_json::from_slice(&r.body).expect("a json body"))
            .filter(|b: &Value| b["tools"].is_array())
            .collect()
    };
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
        for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
            c.env_remove(v);
        }
        let out = c
            .args(args)
            .args(["--output", "json", "-C"])
            .arg(project.path())
            .env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", gateway.uri())
            .env("ARENA_MODEL", "qwen")
            .output()
            .expect("runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    run(&["-p", "read the notes"]);
    let first = chats().await;
    run(&["-c", "-p", "and now?"]);
    let all = chats().await;
    (first[first.len() - 1].clone(), all[first.len()].clone())
}

/// The messages `after` keeps of `before`'s, in place, and the tools as they were.
fn keeps(before: &Value, after: &Value) {
    let texts = |v: &Value| -> Vec<String> {
        v["messages"].as_array().expect("messages").iter().map(Value::to_string).collect()
    };
    let (b, a) = (texts(before), texts(after));
    let same = b.iter().zip(&a).take_while(|(x, y)| x == y).count();
    assert_eq!(same, b.len(), "kept {same} of {}; then came {:?}", b.len(), a.get(same));
    assert_eq!(before["tools"].to_string(), after["tools"].to_string(), "the tools block");
}

fn has_browser_note(v: &Value) -> bool {
    v["messages"][1]["content"].to_string().contains("a browser of its own is here")
}

#[tokio::test]
async fn a_session_taken_up_again_keeps_the_start_notes_where_they_stood() {
    let (before, after) = before_and_after(vec![("read_file", json!({"path": "notes.txt"}))]).await;
    assert!(has_browser_note(&before), "a note of the start is there to keep: {}", before["messages"][1]);
    keeps(&before, &after);
}

#[tokio::test]
async fn a_session_taken_up_again_sends_the_tools_it_had_loaded() {
    let load = ("load_tools", json!({"names": ["browser_snapshot"]}));
    let (before, after) = before_and_after(vec![load]).await;
    assert!(before["tools"].to_string().contains("\"name\":\"browser_snapshot\""), "loaded in the first run");
    keeps(&before, &after);
}
