//! Run Without Debugging against the program as people run it: a launch configuration's preLaunchTask, then its
//! program in a terminal of its own with its variables, then its postDebugTask; an attach is refused.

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
async fn a_configuration_runs_between_its_tasks_and_an_attach_is_refused() {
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
        {"label": "pre", "type": "shell", "command": "echo built > built.txt"},
        {"label": "post", "type": "shell", "command": "true"},
    ]});
    std::fs::write(root.join(".vscode/tasks.json"), tasks.to_string()).expect("tasks.json");
    let launch = json!({"version": "0.2.0", "configurations": [
        {"name": "App", "type": "cppdbg", "request": "launch", "program": "/bin/sh",
         "args": ["-c", "cat built.txt; echo \"hi $GREETING ${KEPT:-none}\"; exit 3"],
         "env": {"GREETING": "there", "KEPT": null}, "cwd": "${workspaceFolder}",
         "preLaunchTask": "pre", "postDebugTask": "post"},
        {"name": "Attach", "type": "cppdbg", "request": "attach", "program": "/bin/sh"},
        {"name": "Lost", "type": "cppdbg", "request": "launch", "program": "/bin/true", "preLaunchTask": "nothing"},
    ]});
    std::fs::write(root.join(".vscode/launch.json"), launch.to_string()).expect("launch.json");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    say(page, json!({"type": "run_start", "name": "Attach"})).await;
    let refused = until(page, |v| v["type"] == "run_failed").await;
    assert_eq!(refused["name"], "Attach");
    assert_eq!(refused["error"], "'Attach' cannot run without debugging: attaching needs the debugger.");
    say(page, json!({"type": "run_start", "name": "Lost"})).await;
    let lost = until(page, |v| v["type"] == "run_failed").await;
    assert_eq!(lost["error"], "Could not find the task 'nothing'.");

    say(page, json!({"type": "run_start", "name": "App"})).await;
    let pre = until(page, |v| v["type"] == "task_ended").await;
    assert_eq!((pre["label"].as_str(), pre["code"].as_i64()), (Some("pre"), Some(0)));
    // The program runs before its start is said, so what it prints may come first.
    let mut printed: Vec<Value> = Vec::new();
    let started = loop {
        let m = until(page, |v| v["type"] == "term_out" || v["type"] == "run_started").await;
        if m["type"] == "run_started" {
            break m;
        }
        printed.push(m);
    };
    assert_eq!(started["name"], "App");
    assert!(started["command"].as_str().is_some_and(|c| c.starts_with("/bin/sh -c ")), "{started}");
    let terminal = started["terminal"].as_u64().expect("its terminal");
    let ended = loop {
        let m = until(page, |v| v["type"] == "term_out" || v["type"] == "run_ended").await;
        if m["type"] == "run_ended" {
            break m;
        }
        printed.push(m);
    };
    let shown: String = printed.iter().filter(|m| m["id"] == terminal).filter_map(|m| m["data"].as_str()).collect();
    assert!(shown.contains("built") && shown.contains("hi there none"), "{shown:?}");
    assert_eq!((ended["terminal"].as_u64(), ended["code"].as_i64()), (Some(terminal), Some(3)));
    let post = until(page, |v| v["type"] == "task_started").await;
    assert_eq!(post["label"], "post");
}
