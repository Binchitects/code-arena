//! A managed settings file, against the program as people run it: the mode it locks is the session's whatever the
//! person's file, a flag or the pill says, and each way of changing it is refused in words that name the setting and
//! the file; the editor's entry for it says it is locked. With no managed file the same changes take.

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

/// The IDE started on a folder (in the mode its settings say), and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str, managed: Option<&Path>) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "CODE_ARENA_MANAGED_SETTINGS"] {
        c.env_remove(v);
    }
    if let Some(file) = managed {
        c.env("CODE_ARENA_MANAGED_SETTINGS", file);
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

/// The messages up to and with the first one waited for.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = vec![];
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

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A home in auto-edit with no Arena tools, no chat sync and no sandbox.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                          "tools.sandbox": "off", "agent.mode": "auto-edit"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

async fn start(managed: Option<&str>) -> (tempfile::TempDir, tempfile::TempDir, Kill, Page, std::path::PathBuf) {
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let file = home.path().join("managed-settings.json");
    if let Some(text) = managed {
        std::fs::write(&file, text).expect("managed");
    }
    // The gateway is never asked: no turn is run.
    let (child, page) = ide(home.path(), folder.path(), "http://127.0.0.1:9", managed.map(|_| file.as_path())).await;
    (home, folder, child, page, file)
}

#[tokio::test]
async fn a_mode_the_managed_file_locks_is_the_sessions_and_every_way_of_changing_it_is_refused() {
    let (_home, _folder, _child, mut page, file) =
        start(Some(r#"{"agent.mode": "plan", "permissions": {"deny": ["run_shell(rm *)"]}}"#)).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await.pop().expect("state");
    assert_eq!(state["task_modes"]["editing"], "plan", "{state}");
    let named = |said: &Value| {
        let e = said["error"].as_str().unwrap_or("");
        e.contains("agent.mode") && e.contains(&file.display().to_string()) && e.contains("managed")
    };

    // The editor's entry says it is locked, by which file, and where its value comes from.
    say(page, json!({"type": "settings_schema"})).await;
    let schema = until(page, |v| v["type"] == "settings_schema").await.pop().expect("schema");
    let entry = schema["entries"].as_array().expect("entries").iter().find(|e| e["key"] == "agent.mode").expect("mode");
    assert_eq!((&entry["value"], &entry["source"]), (&json!("plan"), &json!("managed")), "{entry}");
    assert!(entry["locked"].as_str().is_some_and(|l| l.contains(&file.display().to_string())), "{entry}");

    // Kept from Settings: refused, nothing written.
    say(page, json!({"type": "set_setting", "key": "agent.mode", "value": "yolo"})).await;
    let said =
        until(page, |v| v["type"] == "setting_refused" || v["type"] == "setting_kept").await.pop().expect("said");
    assert!(said["type"] == "setting_refused" && named(&said), "{said}");
    // The permissions are locked as well.
    say(page, json!({"type": "set_setting", "key": "permissions", "value": {"allow": ["run_shell"]}})).await;
    let said =
        until(page, |v| v["type"] == "setting_refused" || v["type"] == "setting_kept").await.pop().expect("said");
    assert_eq!(said["type"], "setting_refused", "{said}");

    // A rule said for the session: one that lets calls run unasked is refused, one that refuses is taken.
    say(page, json!({"type": "permission_set", "rule": "run_shell(ls*)", "allow": true})).await;
    let said = until(page, |v| v["type"] == "notice" && v["of"] == "permission_set").await.pop().expect("said");
    assert!(
        said["error"] == true && said["text"].as_str().is_some_and(|t| t.contains("permissions is locked")),
        "{said}"
    );
    say(page, json!({"type": "permission_set", "rule": "run_shell(ls*)", "allow": false})).await;
    let said = until(page, |v| v["type"] == "notice" && v["of"] == "permission_set").await.pop().expect("said");
    assert!(said["error"].is_null(), "{said}");

    // The pill: refused in words, and the session's mode is as it was.
    say(page, json!({"type": "mode", "mode": "yolo"})).await;
    let said = until(page, |v| v["type"] == "setting_refused").await.pop().expect("said");
    assert!(named(&said), "{said}");
    let status = until(page, |v| v["type"] == "status").await.pop().expect("status");
    assert_eq!(status["mode"], "plan", "{status}");

    // What is not locked is kept as always.
    say(page, json!({"type": "set_setting", "key": "workbench.colorTheme", "value": "Default Dark Modern"})).await;
    let said =
        until(page, |v| v["type"] == "setting_refused" || v["type"] == "setting_kept").await.pop().expect("said");
    assert_eq!(said["type"], "setting_kept", "{said}");
}

#[tokio::test]
async fn with_no_managed_file_the_same_changes_take() {
    let (_home, _folder, _child, mut page, _file) = start(None).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "mode", "mode": "plan"})).await;
    let status = until(page, |v| v["type"] == "status" && v["mode"] == "plan").await.pop().expect("status");
    assert_eq!(status["mode"], "plan");
    say(page, json!({"type": "set_setting", "key": "agent.mode", "value": "ask"})).await;
    let said =
        until(page, |v| v["type"] == "setting_refused" || v["type"] == "setting_kept").await.pop().expect("said");
    assert_eq!(said["type"], "setting_kept", "{said}");
    say(page, json!({"type": "settings_schema"})).await;
    let schema = until(page, |v| v["type"] == "settings_schema").await.pop().expect("schema");
    let entry = schema["entries"].as_array().expect("entries").iter().find(|e| e["key"] == "agent.mode").expect("mode");
    assert!(entry["locked"].is_null(), "{entry}");
}
