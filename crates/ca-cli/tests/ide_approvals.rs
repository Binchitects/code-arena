//! A question the IDE puts to the person, answered no, yes and always: no leaves the file alone and tells the model
//! so, yes runs the call once, and always runs it and asks no more about edits for the session.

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

/// The IDE started on a folder in ask mode, the settings' default (no flag sets it), and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    ide_with(home, folder, gateway, None).await
}

/// The same with `CODE_ARENA_MODE` set to `mode`, when one is given.
async fn ide_with(home: &Path, folder: &Path, gateway: &str, mode: Option<&str>) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    if let Some(m) = mode {
        c.env("CODE_ARENA_MODE", m);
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

/// A home with no Arena tools, no chat sync and no sandbox (what is tested is the question, not bubblewrap).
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

/// A model that, asked "write NAME", writes NAME; it says "Done." after a call's result. It keeps every request.
struct Model(Arc<Mutex<Vec<Value>>>);

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let last = messages.last().cloned().unwrap_or_default();
        let asked = last["content"].as_str().unwrap_or("").to_string();
        let event = match asked.split_once("write ") {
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

#[tokio::test]
async fn a_question_answered_no_yes_and_always() {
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
    until(page, |v| v["type"] == "state").await;

    // No: the file is not written, and the model is told the person said no.
    say(page, json!({"type": "send", "text": "write no.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    assert_eq!((&ask["tool"], &ask["subject"]), (&json!("write_file"), &json!("no.txt")), "{ask}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    assert!(!folder.path().join("no.txt").exists());
    assert!(result_of(&seen, "no.txt").contains("The person said no"), "{}", result_of(&seen, "no.txt"));

    // Yes: written, once.
    say(page, json!({"type": "send", "text": "write yes.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "yes"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    assert!(folder.path().join("yes.txt").is_file());

    // Always: the card offers it, the file is written, and the next edit does not ask.
    say(page, json!({"type": "send", "text": "write always.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    assert_eq!(ask["always"], "Always for this session: no more questions about file edits.", "{ask}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "always"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    assert!(folder.path().join("always.txt").is_file());
    say(page, json!({"type": "send", "text": "write after.txt"})).await;
    let turn = until(page, |v| v["type"] == "turn_end").await;
    assert!(!turn.iter().any(|v| v["type"] == "ask"), "asked again: {turn:?}");
    assert!(folder.path().join("after.txt").is_file());
}

/// The mode changed while a question waits, in every way a face changes it: one that would let the call run (the
/// setting, `/mode` typed, the pill) is in force at once and leaves the card to the person; one that refuses the call
/// (plan) takes the card back, with why, and the model is told once. The setting's file is written at the turn's end
/// and does not take the session's mode back.
#[tokio::test]
async fn a_mode_changed_while_a_question_waits_holds_at_once_and_only_a_stricter_one_takes_the_card_back() {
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
    until(page, |v| v["type"] == "state").await;

    say(page, json!({"type": "send", "text": "write a.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    let id = ask["id"].clone();
    let status = |mode: &'static str| move |v: &Value| v["type"] == "status" && v["mode"] == mode;
    let mut meanwhile = Vec::new();
    say(page, json!({"type": "set_setting", "key": "agent.mode", "value": "auto-edit"})).await;
    let told = until(page, status("auto-edit")).await;
    assert_eq!(told.last().expect("status")["running"], true, "{told:?}");
    meanwhile.extend(told);
    say(page, json!({"type": "send", "text": "/mode yolo"})).await;
    meanwhile.extend(until(page, status("yolo")).await);
    say(page, json!({"type": "mode", "mode": "plan"})).await;
    meanwhile.extend(until(page, |v| v["type"] == "answered").await);
    let answered = meanwhile.last().expect("answered").clone();
    assert_eq!((&answered["id"], &answered["answer"]), (&id, &json!("mode")), "{answered}");
    assert!(answered["why"].as_str().is_some_and(|w| w.contains("plan mode")), "{answered}");
    // Nothing ran while the looser modes were in force: the card waited for the person.
    let ran = meanwhile.iter().any(|v| matches!(v["type"].as_str(), Some("tool_start" | "tool_end")));
    assert!(!ran, "{meanwhile:?}");
    assert!(meanwhile.iter().any(|v| v["type"] == "deferred" && v["of"] == "set_setting"), "{meanwhile:?}");
    // The pill's and `/mode`'s waited for nothing.
    let waited = |v: &Value| v["type"] == "deferred" && matches!(v["of"].as_str(), Some("mode" | "send"));
    assert!(!meanwhile.iter().any(waited), "{meanwhile:?}");
    assert!(!meanwhile.iter().any(|v| v["type"] == "queued"), "{meanwhile:?}");
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert!(!folder.path().join("a.txt").exists());
    assert!(result_of(&seen, "a.txt").contains("The mode changed while this call waited"));
    let asked = seen.lock().expect("lock").last().expect("asked").to_string();
    assert_eq!(asked.matches("the person changed the mode").count(), 1, "{asked}");
    assert!(asked.contains("the person changed the mode to plan"), "{asked}");
    // The setting kept at the turn's end leaves the session in the mode chosen after it.
    let kept = if end.iter().any(|v| v["type"] == "setting_kept") {
        end
    } else {
        until(page, |v| v["type"] == "setting_kept").await
    };
    assert_eq!(kept.last().expect("kept")["value"], "auto-edit");
    say(page, json!({"type": "state"})).await;
    let st = until(page, |v| v["type"] == "state").await.pop().expect("state");
    assert_eq!(st["mode"], "plan", "{st}");
    let settings = std::fs::read_to_string(home.path().join("config/settings.json")).expect("settings");
    assert!(settings.contains("auto-edit"), "{settings}");
}

/// agent.mode set from Settings while a turn runs as the file would not take it (for the project, for one language,
/// a word it does not know) is refused at once and changes nothing; set back to its default (none) it is in force at
/// once, as any other value.
#[tokio::test]
async fn a_mode_setting_the_file_would_refuse_changes_nothing_while_a_turn_runs() {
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
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "write a.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    let set = |more: Value| {
        let mut m = json!({"type": "set_setting", "key": "agent.mode", "value": "yolo"});
        for (k, v) in more.as_object().expect("fields") {
            m[k] = v.clone();
        }
        m
    };
    for (m, why) in [
        (set(json!({"where": "project"})), "a project's settings cannot set it"),
        (set(json!({"lang": "python"})), "cannot be set for one language"),
        (set(json!({"value": "auto"})), "does not take \"auto\""),
    ] {
        say(page, m.clone()).await;
        let told = until(page, |v| v["type"] == "setting_refused").await;
        assert!(told.last().expect("refused")["error"].as_str().is_some_and(|e| e.contains(why)), "{m}: {told:?}");
        // The account's own question, asked as the window opens, is deferred during a turn whenever it comes: not the
        // setting's.
        let setting_waited = |v: &Value| v["type"] == "deferred" && v["of"] != "_account";
        assert!(!told.iter().any(|v| v["type"] == "status" || setting_waited(v)), "{m}: {told:?}");
    }
    let status = |mode: &'static str| move |v: &Value| v["type"] == "status" && v["mode"] == mode;
    // A model chosen meanwhile waits for the turn's end; the status a mode's change sends says it, not the turn's.
    say(page, json!({"type": "model", "model": "qwen-b"})).await;
    until(page, |v| v["type"] == "deferred" && v["of"] == "model").await;
    say(page, json!({"type": "mode", "mode": "auto-edit"})).await;
    let told = until(page, status("auto-edit")).await;
    assert_eq!(told.last().expect("status")["model"], "qwen-b", "{told:?}");
    say(page, set(json!({"value": null}))).await;
    let told = until(page, status("ask")).await;
    assert_eq!(told.last().expect("status")["running"], true, "{told:?}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    say(page, json!({"type": "state"})).await;
    let st = until(page, |v| v["type"] == "state").await.pop().expect("state");
    assert_eq!(st["mode"], "ask", "{st}");
    let settings = std::fs::read_to_string(home.path().join("config/settings.json")).expect("settings");
    assert!(!settings.contains("agent.mode"), "{settings}");
}

/// Where the environment sets the mode for this run, agent.mode set from Settings while a turn runs is written at the
/// turn's end, as it is between turns, and changes the session's mode neither at once nor then.
#[tokio::test]
async fn a_mode_setting_under_the_environments_mode_is_written_but_not_put_in_force() {
    let gateway = wiremock::MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model(seen.clone()))
        .mount(&gateway)
        .await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_child, mut page) = ide_with(home.path(), folder.path(), &gateway.uri(), Some("ask")).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "write a.txt"})).await;
    let ask = until(page, |v| v["type"] == "ask").await.pop().expect("ask");
    say(page, json!({"type": "set_setting", "key": "agent.mode", "value": "yolo"})).await;
    let told = until(page, |v| v["type"] == "deferred" && v["of"] == "set_setting").await;
    assert!(!told.iter().any(|v| v["type"] == "status"), "{told:?}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "no"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    if !end.iter().any(|v| v["type"] == "setting_kept") {
        until(page, |v| v["type"] == "setting_kept").await;
    }
    say(page, json!({"type": "state"})).await;
    let st = until(page, |v| v["type"] == "state").await.pop().expect("state");
    assert_eq!(st["mode"], "ask", "{st}");
    let settings = std::fs::read_to_string(home.path().join("config/settings.json")).expect("settings");
    assert!(settings.contains("yolo"), "{settings}");
}
