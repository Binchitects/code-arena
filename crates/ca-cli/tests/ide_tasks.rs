//! A task's problem matchers against the program as people run it: what a task's output says about the files
//! becomes its problems, in the place of its last run's, and a background task is ready when its round ends.

#![cfg(unix)]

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
async fn a_tasks_output_becomes_its_problems_and_a_background_task_is_ready_at_its_end_pattern() {
    let gateway = wiremock::MockServer::start().await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    std::fs::create_dir_all(root.join(".vscode")).expect(".vscode");
    let tasks = json!({"version": "2.0.0", "tasks": [
        {"label": "cc", "type": "shell",
         "command": "printf '\\033[1msrc/a.c:3:7:\\033[0m error: bad thing\\r\\nsrc/b.c:1:2: warning: meh\\n'",
         "problemMatcher": "$gcc"},
        {"label": "watch", "type": "shell", "isBackground": true,
         "command": "echo begin; sleep 1; echo 'notes.txt|2|look'; echo end; sleep 30",
         "problemMatcher": {"owner": "x", "pattern": {"regexp": "^(.*)\\|(\\d+)\\|(.*)$", "file": 1, "line": 2, "message": 3},
                            "background": {"beginsPattern": "^begin", "endsPattern": "^end"}}},
        {"label": "after", "type": "shell", "command": "true", "dependsOn": "watch"},
    ]});
    std::fs::write(root.join(".vscode/tasks.json"), tasks.to_string()).expect("tasks.json");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    // The last run's problems are let go as it starts, and what it said comes before its end.
    say(page, json!({"type": "task_run", "label": "cc"})).await;
    let first = until(page, |v| v["type"] == "problems").await;
    assert_eq!((first["source"].as_str(), first["items"].as_array().map(Vec::len)), (Some("task:cc"), Some(0)));
    let mut items = json!([]);
    loop {
        let m = until(page, |v| v["type"] == "problems" || v["type"] == "task_ended").await;
        if m["type"] == "task_ended" {
            break;
        }
        items = m["items"].clone();
    }
    assert_eq!(
        items,
        json!([
            {"path": "src/a.c", "line": 3, "col": 7, "severity": "error", "code": "", "message": "bad thing"},
            {"path": "src/b.c", "line": 1, "col": 2, "severity": "warning", "code": "", "message": "meh"},
        ])
    );

    // A task that depends on a background one runs once that one's round has ended, its problems sent by then.
    say(page, json!({"type": "task_run", "label": "after"})).await;
    let mut seen = Vec::new();
    loop {
        let m = until(page, |v| v["type"] == "problems" || v["type"] == "task_started").await;
        if m["type"] == "task_started" && m["label"] == "after" {
            break;
        }
        if m["type"] == "problems" {
            seen.push(m["items"].clone());
        }
    }
    assert_eq!(
        seen.last(),
        Some(&json!([{"path": "notes.txt", "line": 2, "col": 0, "severity": "error", "code": "", "message": "look"}])),
        "{seen:?}"
    );
    say(page, json!({"type": "task_stop", "label": "watch"})).await;
    until(page, |v| v["type"] == "task_ended" && v["label"] == "watch").await;
}
