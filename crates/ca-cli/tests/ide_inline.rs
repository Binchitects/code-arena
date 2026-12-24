//! Edit in place in the driver: the lines go to the model and their new text comes back, while a turn runs too; one
//! stopped is answered by nothing; no file is written.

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

fn stream(delta: Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// A model that takes a while over a chat, and changes "one" to "two" in place: at once, or slowly when asked to.
async fn model() -> MockServer {
    let gateway = MockServer::start().await;
    let edit = |ms: u64| {
        let f = json!({"name": "replace_selection", "arguments": json!({"text": "two\n"}).to_string()});
        stream(json!({"tool_calls": [{"index": 0, "id": "c1", "function": f}]}), "tool_calls")
            .set_delay(Duration::from_millis(ms))
    };
    for (word, ms, first) in [("take your time", 2000, 1), ("replace_selection", 0, 2)] {
        Mock::given(path("/v1/chat/completions"))
            .and(body_string_contains("replace_selection"))
            .and(body_string_contains(word))
            .respond_with(edit(ms))
            .with_priority(first)
            .mount(&gateway)
            .await;
    }
    Mock::given(path("/v1/chat/completions"))
        .respond_with(stream(json!({"content": "Done."}), "stop").set_delay(Duration::from_millis(5000)))
        .mount(&gateway)
        .await;
    gateway
}

async fn edit(page: &mut Page, id: &str, instruction: &str, text: &str) {
    let m = json!({"type": "inline_edit", "id": id, "path": "a.txt", "language": "plaintext",
                   "instruction": instruction, "before": "zero\n", "text": text, "after": "three\n"});
    say(page, m).await;
}

fn edited(id: &str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == "inline_edited" && m["id"] == id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lines_are_edited_in_place_beside_a_turn_and_no_file_is_written() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let file = folder.path().join("a.txt");
    std::fs::write(&file, "zero\none\nthree\n").expect("write");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;

    edit(&mut page, "w-1", "add one", "one\n").await;
    let said = until(&mut page, edited("w-1")).await.pop().expect("answered");
    assert_eq!((&said["text"], &said["path"]), (&json!("two\n"), &json!("a.txt")), "{said}");

    // While a turn runs, and the turn goes on.
    say(&mut page, json!({"type": "send", "text": "hello"})).await;
    edit(&mut page, "w-2", "add one", "one\n").await;
    let said = until(&mut page, |m| m["type"] == "turn_end").await;
    let at = said.iter().find(|m| edited("w-2")(m)).expect("answered before the turn ended");
    assert_eq!(at["text"], "two\n", "{at}");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "zero\none\nthree\n");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_in_place_that_is_stopped_is_answered_by_nothing_and_a_secret_is_not_sent() {
    let (gateway, home) = (model().await, home());
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;

    edit(&mut page, "w-1", "take your time", "one\n").await;
    say(&mut page, json!({"type": "inline_edit_stop", "id": "w-1"})).await;
    tokio::time::sleep(Duration::from_millis(4000)).await;
    let asked = gateway.received_requests().await.expect("kept").len();

    let key = format!("key = \"ghp_{}\"\n", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    edit(&mut page, "w-2", "add one", &key).await;
    let said = until(&mut page, edited("w-2")).await;
    assert!(!said.iter().any(edited("w-1")), "stopped by its id");
    let last = said.last().expect("answered");
    assert!(last["error"].as_str().is_some_and(|e| e.contains("secret")), "{last}");
    assert_eq!(gateway.received_requests().await.expect("kept").len(), asked, "nothing of it was sent");
}
