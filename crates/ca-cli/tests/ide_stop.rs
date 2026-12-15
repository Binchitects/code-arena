//! A turn stopped, or a driver killed, while a call runs or waits for the person: every call the model made has a
//! result when the next message is sent, so the request is one a model takes, and the thread shows the call ended.
//! And a goal's check after a turn, stopped or made moot by the person while it runs.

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

/// What the person's last message in a request said.
fn last_persons(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let Some(m) = messages.iter().rev().find(|m| m["role"] == "user") else { return String::new() };
    match &m["content"] {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// A model that makes `calls` when asked first and says "Done." to anything after; it keeps every request.
struct Model {
    calls: Value,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let event = if last_persons(&body).contains("do the work") {
            json!({"choices": [{"delta": {"tool_calls": self.calls}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        };
        self.seen.lock().expect("lock").push(body);
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn model(calls: Value) -> (wiremock::MockServer, Arc<Mutex<Vec<Value>>>) {
    let gateway = wiremock::MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model { calls, seen: seen.clone() })
        .mount(&gateway)
        .await;
    (gateway, seen)
}

/// The request whose last message of the person's says `words`.
fn request_saying(seen: &Arc<Mutex<Vec<Value>>>, words: &str) -> Value {
    let all = seen.lock().expect("lock");
    all.iter().find(|b| last_persons(b).contains(words)).cloned().unwrap_or_else(|| panic!("no request said {words}"))
}

/// Each call in a request with its result's text: the results come right after the answer that made the calls,
/// one for each call and none for another. Fails the test where they do not.
fn results(body: &Value) -> Vec<(String, String)> {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let mut all = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        let calls: Vec<String> = m["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| c["id"].as_str().unwrap_or("").to_string())
            .collect();
        if m["role"] != "assistant" || calls.is_empty() {
            continue;
        }
        let after: Vec<&Value> = messages[i + 1..].iter().take_while(|n| n["role"] == "tool").collect();
        let mut answered: Vec<String> =
            after.iter().map(|n| n["tool_call_id"].as_str().unwrap_or("").to_string()).collect();
        answered.sort();
        let mut asked = calls.clone();
        asked.sort();
        assert_eq!(answered, asked, "every call has one result right after it: {}", json!(messages));
        for id in calls {
            let text = after.iter().find(|n| n["tool_call_id"] == id.as_str()).map(|n| n["content"].to_string());
            all.push((id, text.unwrap_or_default()));
        }
    }
    all
}

/// A call of the thread a `state` gives, as the faces read it.
#[derive(Debug)]
struct Shown {
    #[cfg(unix)]
    id: String,
    /// It has a result.
    done: bool,
    text: String,
    /// It ran well: not said to have failed (`ok` false).
    ok: bool,
    status: String,
}

impl Shown {
    /// A call whose turn ended before it did: it has a result that says so, and is not drawn as one that ran well.
    fn not_ended(&self) -> bool {
        self.done && self.text.contains("did not end") && !self.ok && self.status == "skipped"
    }
}

/// The calls of the thread a `state` gives.
fn thread_calls(state: &Value) -> Vec<Shown> {
    state["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| m["tool_calls"].as_array().cloned().unwrap_or_default())
        .map(|c| Shown {
            #[cfg(unix)]
            id: c["id"].as_str().unwrap_or("").to_string(),
            done: c["done"] == true,
            text: c["text"].as_str().unwrap_or("").to_string(),
            ok: c["ok"] != false,
            status: c["status"].as_str().unwrap_or("").to_string(),
        })
        .collect()
}

/// The person's message of the thread a `state` gives whose words have `words` in them.
fn thread_request(state: &Value, words: &str) -> Value {
    state["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["role"] == "user" && m["text"].as_str().is_some_and(|t| t.contains(words)))
        .cloned()
        .unwrap_or_else(|| panic!("no request said {words}: {state}"))
}

#[cfg(unix)]
#[tokio::test]
async fn a_stop_while_a_command_runs_after_a_read_ended_gives_both_calls_a_result() {
    let calls = json!([
        {"index": 0, "id": "read", "function": {"name": "read_file", "arguments": "{\"path\":\"notes.txt\"}"}},
        {"index": 1, "id": "wait", "function": {"name": "run_shell", "arguments": "{\"command\":\"sleep 60\"}"}}
    ]);
    let (gateway, seen) = model(calls).await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    std::fs::write(folder.path().join("notes.txt"), "the answer is 42\n").expect("notes");
    let (_child, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "yolo"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "do the work"})).await;
    until(page, |v| v["type"] == "tool_end" && v["id"] == "read").await;
    until(page, |v| v["type"] == "tool_start" && v["id"] == "wait").await;
    say(page, json!({"type": "stop"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["stopped"], true, "{end}");

    // Kept at once: the thread read back shows both calls ended, the read with what it gave.
    say(page, json!({"type": "state"})).await;
    let calls = thread_calls(&until(page, |v| v["type"] == "state").await);
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].id == "read" && calls[0].done && calls[0].text.contains("the answer is 42"), "{calls:?}");
    assert!(calls[0].ok && calls[0].status == "done", "the read ran well: {calls:?}");
    assert!(calls[1].id == "wait" && calls[1].not_ended(), "{calls:?}");

    // The next message's request holds both, each with its result.
    say(page, json!({"type": "send", "text": "carry on"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let told = results(&request_saying(&seen, "carry on"));
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[0].1.contains("the answer is 42"), "{told:?}");
    assert!(told[1].1.contains("did not end"), "{told:?}");
}

#[tokio::test]
async fn a_stop_while_a_question_waits_gives_the_call_a_result_and_it_does_not_run() {
    let calls = json!([{"index": 0, "id": "edit", "function": {"name": "write_file",
                        "arguments": "{\"path\":\"made.txt\",\"content\":\"hi\"}"}}]);
    let (gateway, seen) = model(calls).await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_child, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "ask"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "do the work"})).await;
    until(page, |v| v["type"] == "ask").await;
    say(page, json!({"type": "stop"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["stopped"], true, "{end}");
    say(page, json!({"type": "state"})).await;
    let calls = thread_calls(&until(page, |v| v["type"] == "state").await);
    assert!(calls.len() == 1 && calls[0].not_ended(), "{calls:?}");

    say(page, json!({"type": "send", "text": "carry on"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let told = results(&request_saying(&seen, "carry on"));
    assert!(told.len() == 1 && told[0].1.contains("did not end"), "{told:?}");
    assert!(!folder.path().join("made.txt").exists());
}

#[tokio::test]
async fn a_session_whose_driver_was_killed_while_a_question_waited_is_mended_when_taken_up_again() {
    let calls = json!([{"index": 0, "id": "edit", "function": {"name": "write_file",
                        "arguments": "{\"path\":\"made.txt\",\"content\":\"hi\"}"}}]);
    let (gateway, seen) = model(calls).await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    {
        let (child, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "ask"]).await;
        until(&mut page, |v| v["type"] == "state").await;
        say(&mut page, json!({"type": "send", "text": "do the work"})).await;
        until(&mut page, |v| v["type"] == "ask").await;
        // Killed with the question open: nothing answers the call.
        drop(child);
    }

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway.uri(), &["--mode", "ask", "-c"]).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    assert_eq!(thread_calls(&state).len(), 1, "the session taken up is the one killed: {state}");
    // Sent with a quote: what the model reads is not what was typed, and both are kept with the request.
    say(page, json!({"type": "send", "text": "carry on", "quote": "the part"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let told = results(&request_saying(&seen, "carry on"));
    assert!(told.len() == 1 && told[0].1.contains("did not end"), "{told:?}");
    // The result is kept in its place: read back, the call has it, and the request what it was sent with.
    say(page, json!({"type": "state"})).await;
    let state = until(page, |v| v["type"] == "state").await;
    let calls = thread_calls(&state);
    assert!(calls.len() == 1 && calls[0].not_ended(), "{calls:?}");
    let asked = thread_request(&state, "carry on");
    assert_eq!((&asked["quote"], &asked["typed"]), (&json!("the part"), &json!("carry on")), "{asked}");
}

/// A model that answers the session "Done." and never answers the goal's check (a sub-agent that would run on): it
/// says on `asked` when the check has asked it.
struct CheckHangs {
    asked: Arc<tokio::sync::Notify>,
}

impl wiremock::Respond for CheckHangs {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        if last_persons(&body).contains("Check whether this condition holds") {
            self.asked.notify_one();
            // Longer than any test waits: only a stop ends the check.
            return wiremock::ResponseTemplate::new(200).set_delay(Duration::from_secs(600));
        }
        let event = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// The IDE with a goal set whose condition check has asked the model, and waits on it for ever.
async fn checking(home: &Path, folder: &Path) -> (wiremock::MockServer, Kill, Page) {
    let gateway = wiremock::MockServer::start().await;
    let asked = Arc::new(tokio::sync::Notify::new());
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(CheckHangs { asked: asked.clone() })
        .mount(&gateway)
        .await;
    let (child, mut page) = ide(home, folder, &gateway.uri(), &["--mode", "yolo"]).await;
    until(&mut page, |v| v["type"] == "state").await;
    let goal = json!({"type": "goal_set", "text": "the notes say 42",
                      "check": {"kind": "condition", "text": "notes.txt says 42"}, "budget": {}});
    say(&mut page, goal).await;
    // The check is the turn's last part: its `turn_end` comes once the check has ended.
    tokio::time::timeout(Duration::from_secs(30), asked.notified()).await.expect("the check asks the model");
    (gateway, child, page)
}

#[tokio::test]
async fn a_stop_reaches_the_goals_check_after_the_turn_and_pauses_the_goal_with_its_turn_counted_once() {
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_gateway, _child, mut page) = checking(home.path(), folder.path()).await;
    let page = &mut page;
    // A face that comes while the check runs is shown the thread, the turn running.
    say(page, json!({"type": "state"})).await;
    let state = until(page, |v| v["type"] == "state" && v["running"] == true).await;
    thread_request(&state, "the notes say 42");
    say(page, json!({"type": "stop"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["ok"], true, "the turn itself ended well: {end}");
    until(page, |v| {
        v["type"] == "notice"
            && v["text"].as_str().is_some_and(|t| t.starts_with("The goal's check was stopped: the goal is paused"))
    })
    .await;
    let tasks = until(page, |v| v["type"] == "tasks" && v["goal"]["status"] == "paused").await;
    assert_eq!(tasks["goal"]["turns"], 1, "the turn is counted once: {tasks}");
    // The session answers on, and carries nothing on by itself.
    say(page, json!({"type": "send", "text": "anything else?"})).await;
    let user = until(page, |v| v["type"] == "user").await;
    assert_eq!((&user["text"], &user["carried"]), (&json!("anything else?"), &Value::Null), "{user}");
    until(page, |v| v["type"] == "turn_end").await;
}

#[tokio::test]
async fn a_goal_cancelled_while_its_check_runs_ends_the_check_and_stays_cancelled() {
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_gateway, _child, mut page) = checking(home.path(), folder.path()).await;
    let page = &mut page;
    say(page, json!({"type": "goal_cancel"})).await;
    let reply = until(page, |v| v["type"] == "goal_cancel").await;
    assert_eq!(reply["said"], "The goal is cancelled.", "{reply}");
    let tasks = until(page, |v| v["type"] == "tasks" && v["goal"]["turns"] == 1).await;
    assert_eq!(tasks["goal"]["status"], "cancelled", "not brought back by the check's end: {tasks}");
    say(page, json!({"type": "state"})).await;
    until(page, |v| v["type"] == "state").await;
}

/// A model that answers the session "Done." unless it is told of the goal: then it first writes a file (a question in
/// ask mode). The goal's check reads the condition as met once its sub-agent has written a file too.
struct WritesFirst;

impl wiremock::Respond for WritesFirst {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let asked = last_persons(&body);
        let wrote = body["messages"].as_array().is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        let write = |name: &str| {
            let args = json!({"path": name, "content": "ok\n"}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": name, "function":
                   {"name": "write_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        };
        let says = |t: &str| json!({"choices": [{"delta": {"content": t}, "finish_reason": "stop"}]});
        let checking = asked.contains("Check whether this condition holds");
        let event = if checking && !wrote {
            write("checked.txt")
        } else if checking {
            says("MET\nchecked.txt is there.")
        } else if asked.contains("(Code Arena) Goal") && !wrote {
            write("worked.txt")
        } else {
            says("Done.")
        };
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// The IDE in ask mode on a model that writes first, and a goal set on it with a condition check.
async fn writes_first(home: &Path, folder: &Path) -> (wiremock::MockServer, Kill, Page) {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(WritesFirst)
        .mount(&gateway)
        .await;
    let (child, mut page) = ide(home, folder, &gateway.uri(), &["--mode", "ask"]).await;
    until(&mut page, |v| v["type"] == "state").await;
    let goal = json!({"type": "goal_set", "text": "a file is written",
                      "check": {"kind": "condition", "text": "checked.txt is there"}, "budget": {}});
    say(&mut page, goal).await;
    (gateway, child, page)
}

#[tokio::test]
async fn a_face_that_comes_while_the_goals_check_asks_is_shown_the_question_and_answers_it() {
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_gateway, _child, mut page) = writes_first(home.path(), folder.path()).await;
    let page = &mut page;
    // The turn's own question, answered.
    let ask = until(page, |v| v["type"] == "ask").await;
    assert_eq!(ask["subject"], "worked.txt", "{ask}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "yes"})).await;
    // The check's sub-agent asks in its turn.
    let ask = until(page, |v| v["type"] == "ask" && v["subject"] == "checked.txt").await;
    // A face that comes now (a reload) is shown the thread, the turn running, then the question that waits.
    say(page, json!({"type": "state"})).await;
    until(page, |v| v["type"] == "state" && v["running"] == true).await;
    let again = until(page, |v| v["type"] == "ask" && v["replay"] == true).await;
    assert_eq!((&again["id"], &again["subject"]), (&ask["id"], &json!("checked.txt")), "{again}");
    say(page, json!({"type": "answer", "id": again["id"], "answer": "yes"})).await;
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["ok"], true, "{end}");
    until(page, |v| v["type"] == "tasks" && v["goal"]["status"] == "met").await;
    assert!(folder.path().join("checked.txt").is_file());
}

#[tokio::test]
async fn a_goal_paused_while_its_turn_runs_is_not_checked_and_the_turn_is_counted_on_it() {
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let (_gateway, _child, mut page) = writes_first(home.path(), folder.path()).await;
    let page = &mut page;
    let ask = until(page, |v| v["type"] == "ask").await;
    // Paused from the goal bar while the turn waits on its question: answered at once.
    say(page, json!({"type": "goal_pause"})).await;
    let reply = until(page, |v| v["type"] == "goal_pause").await;
    assert!(reply["said"].as_str().is_some_and(|s| s.starts_with("The goal is paused")), "{reply}");
    say(page, json!({"type": "answer", "id": ask["id"], "answer": "yes"})).await;
    // The bars are told at the turn's end, the turn counted.
    let tasks = until(page, |v| v["type"] == "tasks" && v["goal"]["turns"] == 1).await;
    assert_eq!((&tasks["goal"]["status"], &tasks["goal"]["steps"]), (&json!("paused"), &json!(2)), "{tasks}");
    let end = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["ok"], true, "{end}");
    assert!(!folder.path().join("checked.txt").exists(), "no check ran");
}
