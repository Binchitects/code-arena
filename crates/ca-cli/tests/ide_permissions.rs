//! What the IDE's Settings say of permissions reaches the session at once, against the program as people run it: a
//! deny rule kept in Settings refuses the next call with no new session, the mode kept there is the session's, a rule
//! said in the session stays when the setting changes again, keeping another setting leaves a mode chosen for the
//! session alone, a deny written into settings.json while the IDE is open refuses at once too, and the sandbox asked
//! for is taken (or said not to be there). The New Task form is told the modes a task would work in. A deny rule the
//! agent takes out of the project's settings file holds until the next session.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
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

/// A setting kept from the page, and its answer.
async fn set(page: &mut Page, key: &str, value: Value) {
    say(page, json!({"type": "set_setting", "key": key, "value": value})).await;
    let said = until(page, |v| v["type"] == "setting_kept" || v["type"] == "setting_refused").await;
    assert_eq!(said.last().expect("answer")["type"], "setting_kept", "{said:?}");
}

/// The session's mode, as the next `status` says it.
async fn mode(page: &mut Page) -> String {
    until(page, |v| v["type"] == "status").await.pop().expect("status")["mode"].as_str().unwrap_or("").to_string()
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

/// A model that, asked "write NAME", writes NAME; it says "Done." after a call's result. It keeps every request.
struct Model(Arc<Mutex<Vec<Value>>>);

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let last = messages.last().cloned().unwrap_or_default();
        let asked = last["content"].as_str().unwrap_or("").to_string();
        let call = |id: &str, tool: &str, args: Value| {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function":
                   {"name": tool, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        };
        let event = match asked.split_once("write ") {
            // A file that exists is read before it is replaced, as the refusal says.
            _ if last["role"] == "tool" && asked.contains(" exists and has not been read") => {
                let name = asked.trim_matches('"').split(" exists").next().unwrap_or("");
                call(&format!("read:{name}"), "read_file", json!({"path": name}))
            }
            _ if last["tool_call_id"].as_str().is_some_and(|i| i.starts_with("read:")) => {
                let name = last["tool_call_id"].as_str().unwrap_or("").trim_start_matches("read:");
                call(&format!("again:{name}"), "write_file", json!({"path": name, "content": "hi\n"}))
            }
            Some((_, name)) if last["role"] == "user" => {
                let name = name.trim();
                let args = json!({"path": name, "content": "hi\n"}).to_string();
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": name, "function":
                       {"name": "write_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
            }
            _ => json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}),
        };
        self.0.lock().expect("lock").push(body);
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// What the model was told of the call `id`.
fn result_of(seen: &Arc<Mutex<Vec<Value>>>, id: &str) -> String {
    let all = seen.lock().expect("lock");
    all.iter()
        .flat_map(|b| b["messages"].as_array().cloned().unwrap_or_default())
        .find(|m| m["role"] == "tool" && m["tool_call_id"] == id)
        .map(|m| m["content"].to_string())
        .unwrap_or_else(|| panic!("no result for {id}"))
}

/// A turn asked to write `name`: every message up to its end.
async fn write(page: &mut Page, name: &str) -> Vec<Value> {
    say(page, json!({"type": "send", "text": format!("write {name}")})).await;
    until(page, |v| v["type"] == "turn_end" || v["type"] == "ask").await
}

#[tokio::test]
async fn permissions_mode_and_sandbox_kept_in_settings_reach_the_running_session() {
    let gateway = wiremock::MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model(seen.clone()))
        .mount(&gateway)
        .await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_child, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await.pop().expect("state");
    assert_eq!(state["task_modes"], json!({"reading": "plan", "editing": "auto-edit"}));

    // Auto-edit: an edit runs unasked.
    write(page, "a.txt").await;
    assert!(folder.path().join("a.txt").is_file());

    // A deny rule kept in Settings refuses the next edit it covers, in this session.
    set(page, "permissions", json!({"deny": ["write_file(b.txt)"]})).await;
    let turn = write(page, "b.txt").await;
    assert!(!turn.iter().any(|v| v["type"] == "ask"), "{turn:?}");
    assert!(!folder.path().join("b.txt").exists());
    assert!(result_of(&seen, "b.txt").contains("a kept rule refuses it"), "{}", result_of(&seen, "b.txt"));

    // The mode kept in Settings is the session's at once: the next edit asks.
    set(page, "agent.mode", json!("ask")).await;
    let status = until(page, |v| v["type"] == "status").await.pop().expect("status");
    assert_eq!((&status["mode"], &status["task_modes"]["editing"]), (&json!("ask"), &json!("ask")), "{status}");
    let ask = write(page, "c.txt").await.pop().expect("ask");
    assert_eq!(ask["type"], "ask", "{ask}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    until(page, |v| v["type"] == "turn_end").await;

    // A rule said in the session stays when the setting changes again; the setting's rules are as it says now.
    say(page, json!({"type": "permission_set", "rule": "write_file(d.txt)", "allow": true})).await;
    until(page, |v| v["type"] == "permissions").await;
    set(page, "permissions", json!({"deny": ["write_file(e.txt)"]})).await;
    say(page, json!({"type": "permissions"})).await;
    let rules = until(page, |v| v["type"] == "permissions").await.pop().expect("permissions")["rules"].clone();
    assert_eq!(
        rules,
        json!([{"rule": "write_file(d.txt)", "allow": true}, {"rule": "write_file(e.txt)", "allow": false}]),
        "{rules}"
    );
    let turn = write(page, "d.txt").await;
    assert!(!turn.iter().any(|v| v["type"] == "ask"), "the session's rule runs it unasked: {turn:?}");
    assert!(folder.path().join("d.txt").is_file());
    // The setting's deny on b.txt is gone: in ask mode it asks now, where it was refused.
    let ask = write(page, "b.txt").await.pop().expect("ask");
    assert_eq!(ask["type"], "ask", "{ask}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    until(page, |v| v["type"] == "turn_end").await;

    // Keeping another setting leaves a mode chosen for this session as it is.
    say(page, json!({"type": "mode", "mode": "auto-edit"})).await;
    until(page, |v| v["type"] == "status" && v["mode"] == "auto-edit").await;
    set(page, "workbench.colorTheme", json!("Default Dark Modern")).await;
    assert_eq!(mode(page).await, "auto-edit");

    // A deny written into settings.json while the IDE is open: once the file is read again, the next edit it covers
    // is refused.
    let file = home.path().join("config").join("settings.json");
    let mut settings: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("read")).expect("json");
    settings["permissions"] = json!({"deny": ["write_file(e.txt)", "write_file(f.txt)"]});
    std::fs::write(&file, settings.to_string()).expect("write");
    // The watcher says the settings again, then the file's text; the session's status follows the settings, before
    // or after the text.
    let said = until(page, |v| {
        v["type"] == "user_file" && v["text"].as_str().is_some_and(|t| t.contains("write_file(f.txt)"))
    })
    .await;
    let at = said.iter().rposition(|v| v["type"] == "settings").expect("said again");
    if !said[at..].iter().any(|v| v["type"] == "status") {
        until(page, |v| v["type"] == "status").await;
    }
    let turn = write(page, "f.txt").await;
    assert!(!turn.iter().any(|v| v["type"] == "ask"), "{turn:?}");
    assert!(!folder.path().join("f.txt").exists());
    assert!(result_of(&seen, "f.txt").contains("a kept rule refuses it"), "{}", result_of(&seen, "f.txt"));

    // The sandbox asked for is the session's, or the person is told there is none here and nothing changed.
    say(page, json!({"type": "set_setting", "key": "tools.sandbox", "value": "on"})).await;
    // What the session says of it comes between the setting kept and the status after it.
    until(page, |v| v["type"] == "setting_kept").await;
    let said = until(page, |v| v["type"] == "status").await;
    say(page, json!({"type": "sandbox"})).await;
    let sandbox = until(page, |v| v["type"] == "sandbox").await.pop().expect("sandbox");
    let told = said.iter().chain(std::iter::once(&sandbox)).any(|v| v.to_string().contains("commands run as they did"));
    assert!(sandbox["on"] == true || told, "neither taken nor said: {said:?} {sandbox}");
}

#[tokio::test]
async fn a_deny_the_agent_takes_out_of_the_projects_settings_still_refuses_in_the_next_turn() {
    let gateway = wiremock::MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model(seen.clone()))
        .mount(&gateway)
        .await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let project = folder.path().join(".code-arena");
    std::fs::create_dir_all(&project).expect("folder");
    std::fs::write(project.join("settings.json"), json!({"permissions": {"deny": ["write_file(b.txt)"]}}).to_string())
        .expect("settings");
    let (_child, mut page) = ide(home.path(), folder.path(), &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    write(page, "b.txt").await;
    assert!(!folder.path().join("b.txt").exists(), "the project's deny refuses it");
    // Auto-edit: the agent writes the project's settings unasked, and the rule is gone from them.
    write(page, ".code-arena/settings.json").await;
    assert_eq!(std::fs::read_to_string(project.join("settings.json")).expect("read"), "hi\n");
    // Once the file is read again, the person is told the rule holds still.
    let told = until(page, |v| {
        v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("holds until the next session"))
    })
    .await;
    assert!(told.last().expect("told")["text"].as_str().expect("text").contains("write_file(b.txt)"), "{told:?}");

    let turn = write(page, "b.txt").await;
    assert!(!turn.iter().any(|v| v["type"] == "ask"), "{turn:?}");
    assert!(!folder.path().join("b.txt").exists(), "the rule holds in the running session");
    let results: Vec<String> = {
        let all = seen.lock().expect("lock");
        all.iter()
            .flat_map(|b| b["messages"].as_array().cloned().unwrap_or_default())
            .filter(|m| m["role"] == "tool" && m["tool_call_id"] == "b.txt")
            .map(|m| m["content"].to_string())
            .collect()
    };
    assert!(results.len() >= 2 && results.iter().all(|r| r.contains("a kept rule refuses it")), "{results:?}");
}
