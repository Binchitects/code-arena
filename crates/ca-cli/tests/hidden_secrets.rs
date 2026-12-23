//! The binary itself: a token a command prints is in no request, on no output and in no file of the run, a project's
//! settings cannot change that, and the person's own can.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// The command prints it in two pieces, so the call's own words do not hold it.
const TOKEN: [&str; 2] = ["ghp_R7tQ2mZx9KpL", "4vNc8WsB1dYf6HgJ3uTa5EoI"];

struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        match self.0.get(self.1.fetch_add(1, Ordering::SeqCst)) {
            Some(b) => {
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(b.clone())
            }
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// The files under `dir` that hold `text`.
fn holding(dir: &Path, text: &str, found: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.path().is_dir() {
            holding(&e.path(), text, found);
        } else if std::fs::read(e.path()).is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes())) {
            found.push(e.path().display().to_string());
        }
    }
}

/// A run whose command prints the token: all that was sent and said, and the files that hold it.
async fn run(own: &str, projects: &str) -> (String, Vec<String>) {
    let [a, b] = TOKEN;
    let args = json!({"command": format!("printf 'key {a}'; sleep 0.2; echo '{b} end'")}).to_string();
    let call = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "a", "function": {"name": "run_shell", "arguments": args}}]}, "finish_reason": "tool_calls"}]});
    let done = json!({"choices": [{"delta": {"content": "done"}, "finish_reason": "stop"}]});
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(Script(vec![sse(call), sse(done)], AtomicUsize::new(0)))
        .mount(&g)
        .await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    std::fs::create_dir_all(home.path().join("config")).expect("mkdir");
    std::fs::write(home.path().join("config/settings.json"), own).expect("write");
    std::fs::create_dir_all(folder.path().join(".code-arena")).expect("mkdir");
    std::fs::write(folder.path().join(".code-arena/settings.json"), projects).expect("write");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", g.uri())
        .env("ARENA_MODEL", "qwen");
    c.args(["-p", "print it", "--mode", "yolo", "-C"]).arg(folder.path());
    let out = c.output().expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{said}");
    let sent: String = g
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    let mut found = vec![];
    holding(home.path(), &TOKEN.concat(), &mut found);
    holding(folder.path(), &TOKEN.concat(), &mut found);
    (format!("{sent}{said}"), found)
}

#[tokio::test]
async fn a_token_a_command_prints_is_in_no_request_no_output_and_no_file_whatever_the_project_says() {
    let (all, found) = run("{}", r#"{"tools.hideSecrets": false}"#).await;
    assert!(all.contains("key [secret hidden: GitHub token] end"), "{all}");
    assert!(!all.contains(&TOKEN.concat()), "{all}");
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
async fn the_persons_own_setting_shows_it() {
    let (all, found) = run(r#"{"tools.hideSecrets": false}"#, "{}").await;
    assert!(all.contains(&TOKEN.concat()) && !all.contains("[secret hidden"), "{all}");
    assert!(!found.is_empty(), "the session keeps it then: the look through the files would have found it");
}
