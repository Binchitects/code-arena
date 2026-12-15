//! Loops and the person's background tasks against the program as people run it: neither may change files while the
//! session is in plan mode, and a change of mode reaches them at once, not only with the next turn.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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
        let m = tokio::time::timeout(Duration::from_secs(20), page.next())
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

#[tokio::test]
async fn in_plan_mode_nothing_that_may_edit_starts_and_the_mode_switched_to_reaches_tasks_at_once() {
    // The model answers each run at once, and changes nothing.
    let gateway = MockServer::start().await;
    let done = json!({"choices": [{"delta": {"content": "Nothing to do."}, "finish_reason": "stop"}]});
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {done}\n\ndata: [DONE]\n\n")),
        )
        .mount(&gateway)
        .await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "plan", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    // The Loops form and the chat's /loop refuse a loop that may edit, as a task of the person's is refused.
    say(page, json!({"type": "loop_add", "every": "1h", "prompt": "tidy the notes", "edits": true})).await;
    let refused = until(page, |v| v["type"] == "loop_add").await;
    assert_eq!(
        refused["error"], "Not in plan mode: a loop that may change files starts once the session is out of it.",
        "{refused}"
    );
    say(page, json!({"type": "send", "text": "/loop 30m --edits tidy the notes"})).await;
    let said =
        until(page, |v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("plan mode"))).await;
    assert_eq!(said["text"], "Not in plan mode: a loop that may change files starts once the session is out of it.");
    say(page, json!({"type": "agent_task_new", "prompt": "Tidy the notes.", "edits": true})).await;
    let refused = until(page, |v| v["type"] == "agent_task_new").await;
    assert_eq!(
        refused["error"], "Not in plan mode: a task that may change files starts once the session is out of it.",
        "{refused}"
    );
    // A loop that only reads starts in plan mode.
    say(page, json!({"type": "loop_add", "every": "1h", "prompt": "read the notes", "edits": false})).await;
    let added = until(page, |v| v["type"] == "loop_add").await;
    assert_eq!((&added["id"], &added["error"]), (&json!(1), &Value::Null), "{added}");

    // Out of plan mode, before any turn: the sub-agents start from the mode switched to.
    say(page, json!({"type": "mode", "mode": "auto-edit"})).await;
    until(page, |v| v["type"] == "status" && v["mode"] == "auto-edit").await;
    say(page, json!({"type": "agent_task_new", "prompt": "Tidy the notes.", "edits": true})).await;
    let started = until(page, |v| v["type"] == "agent_task_new").await;
    assert_eq!(started["error"], Value::Null, "{started}");
    assert!(started["id"].as_str().is_some(), "{started}");
}
