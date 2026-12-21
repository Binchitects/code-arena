//! The IDE (and so the web page and the VS Code extension) goes on until the work is done, as `-p` does: a gateway
//! that is away past a chat's tries is waited for, the wait is told to the person with its reason, and Stop ends it
//! at once.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder with `args` before it, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str, args: &[&str]) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open"])
        .args(args)
        .arg("-C")
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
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

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A home with no Arena tools, no chat sync and no sandbox (what is tested is the turn, not bubblewrap).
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

use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

fn says(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

#[tokio::test]
async fn a_turn_outlasts_more_refusals_of_an_away_gateway_than_a_chat_used_to_try() {
    let g = MockServer::start().await;
    // Away six times: one more than the five tries. `Retry-After: 0` keeps the waits to nothing.
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "0"))
        .up_to_n_times(6)
        .with_priority(1)
        .mount(&g)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(says("Back.")),
        )
        .mount(&g)
        .await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_child, mut page) = ide(home.path(), folder.path(), &g.uri(), &["--mode", "yolo"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    let mut told = vec![];
    let end = loop {
        let v = until(page, |v| v["type"] == "turn_end" || v["type"] == "notice").await;
        if v["type"] == "turn_end" {
            break v;
        }
        told.push(v["text"].as_str().unwrap_or_default().to_string());
    };
    assert_eq!(end["ok"], true, "{end} {told:?}");
    assert!(told.iter().any(|t| t.contains("waiting for the gateway")), "{told:?}");
}

#[tokio::test]
async fn stop_ends_the_wait_for_an_away_gateway_at_once_and_the_wait_was_told() {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "60"))
        .mount(&g)
        .await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_child, mut page) = ide(home.path(), folder.path(), &g.uri(), &["--mode", "yolo"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    let waiting = until(page, |v| {
        v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("waiting for the gateway"))
    })
    .await;
    assert!(waiting["text"].as_str().is_some_and(|t| t.contains("Stop") || t.contains("Ctrl+C")), "{waiting}");
    let asked = std::time::Instant::now();
    say(page, json!({"type": "stop"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["stopped"], true, "{end}");
    assert!(asked.elapsed() < Duration::from_secs(20), "{:?}", asked.elapsed());
}
