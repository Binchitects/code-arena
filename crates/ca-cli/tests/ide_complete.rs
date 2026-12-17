//! The editor's completion in the driver: a request the window ends, or a turn begins over, is answered by nothing,
//! and failures that follow each other ask for longer rests.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{body_string_contains, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// How long the model takes over a completion it does answer.
/// Long enough that a turn, which a slow runner (Windows) takes over two seconds to begin, still begins before it.
const SLOW: Duration = Duration::from_millis(5000);

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A home with no Arena tools, no chat sync and no sandbox.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                          "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        // An Arena that refuses at once: a session's first message waits for Arena's word on its project (8 s at
        // most), and a name that must be looked up can take longer than a completion does, its turn beginning after
        // the completion is answered.
        .env("ARENA_URL", "http://127.0.0.1:1")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// The messages until the one waited for, it last.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            let done = is(&v);
            seen.push(v);
            if done {
                return seen;
            }
        }
    }
}

fn completion(id: u64) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == "completion" && m["id"] == id
}

async fn complete(page: &mut Page, id: u64, prefix: &str) {
    say(page, json!({"type": "complete", "id": id, "path": "a.rs", "prefix": prefix, "suffix": ""})).await;
}

/// A model that answers a chat at once, a completion slowly, and one of text saying "broken" with an error.
async fn model() -> MockServer {
    let gateway = MockServer::start().await;
    let event = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n")),
        )
        .mount(&gateway)
        .await;
    Mock::given(path("/v1/completions"))
        .and(body_string_contains("broken"))
        .respond_with(ResponseTemplate::new(503))
        .with_priority(1)
        .mount(&gateway)
        .await;
    for (word, status, message) in [
        ("odd-content", 400, "Arena's safeguards refused the request: it holds a password."),
        ("not-yours", 403, "This key may not send that."),
        ("chat-only", 400, "This model does not support the completions API."),
        ("nowhere", 404, "Not Found"),
    ] {
        Mock::given(path("/v1/completions"))
            .and(body_string_contains(word))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({"error": {"message": message}})))
            .with_priority(1)
            .mount(&gateway)
            .await;
    }
    Mock::given(path("/v1/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"choices": [{"text": "1;"}]})).set_delay(SLOW))
        .mount(&gateway)
        .await;
    gateway
}

/// Whether no completion of this id comes, well past the time its answer takes.
async fn never_answered(page: &mut Page, id: u64) -> bool {
    tokio::time::sleep(SLOW * 2).await;
    say(page, json!({"type": "complete", "id": 99, "path": "a.rs", "prefix": "broken", "suffix": ""})).await;
    !until(page, completion(99)).await.iter().any(completion(id))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completion_stopped_by_its_id_is_answered_by_nothing() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;

    // A stop for another id ends nothing.
    complete(&mut page, 1, "let a = ").await;
    say(&mut page, json!({"type": "complete_stop", "id": 7})).await;
    let said = until(&mut page, completion(1)).await.pop().expect("answered");
    assert_eq!(said["text"], "1;", "{said}");

    complete(&mut page, 2, "let b = ").await;
    say(&mut page, json!({"type": "complete_stop", "id": 2})).await;
    assert!(never_answered(&mut page, 2).await, "stopped by its id");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completion_a_turn_begins_over_is_answered_by_nothing() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;

    complete(&mut page, 3, "let c = ").await;
    say(&mut page, json!({"type": "send", "text": "hello"})).await;
    let turn = until(&mut page, |m| m["type"] == "turn_end").await;
    assert!(!turn.iter().any(completion(3)));
    assert!(never_answered(&mut page, 3).await, "stopped by the turn");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failures_that_follow_each_other_ask_for_longer_rests() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;
    let mut rests = Vec::new();
    for (id, prefix) in [(1, "broken"), (2, "broken"), (3, "broken"), (4, "fine"), (5, "broken")] {
        complete(&mut page, id, prefix).await;
        let said = until(&mut page, completion(id)).await.pop().expect("answered");
        rests.push(said["retry_after"].as_u64());
    }
    assert_eq!(rests, [Some(30), Some(60), Some(120), None, Some(30)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_model_without_completions_rests_the_longest() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;
    let mut rests = Vec::new();
    for (id, prefix) in [(1, "odd-content"), (2, "not-yours"), (3, "chat-only"), (4, "nowhere")] {
        complete(&mut page, id, prefix).await;
        let said = until(&mut page, completion(id)).await.pop().expect("answered");
        assert!(said["error"].is_string(), "{said}");
        rests.push(said["retry_after"].as_u64());
    }
    // No time said: the window rests its own 30 s.
    assert_eq!(rests, [None, None, Some(600), Some(600)]);
}
