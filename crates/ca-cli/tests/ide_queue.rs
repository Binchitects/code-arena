//! The queue of messages, against the program as people run it: each runs as a turn of its own once the work is over,
//! in its order; a Stop, a failure or a restart holds them; every face sees and changes the same ones; and none is lost
//! or run twice, Code Arena killed in the middle included.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The longest anything is waited for.
const LONG: Duration = Duration::from_secs(60);

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A request to the model, answered when the test says what.
struct Asked {
    body: Value,
    answer: Sender<(u16, String)>,
}

impl Asked {
    /// The last words of the person in it, the notes of the program after them left out.
    fn words(&self) -> String {
        let all = self.body["messages"].as_array().cloned().unwrap_or_default();
        let last = all.iter().rev().find(|m| m["role"] == "user").expect("a question");
        match &last["content"] {
            Value::String(s) => s.clone(),
            parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect(),
        }
    }

    fn says(self, words: &str) {
        let event = json!({"choices": [{"delta": {"content": words}, "finish_reason": "stop"}]});
        let _ = self.answer.send((200, format!("data: {event}\n\ndata: [DONE]\n\n")));
    }

    fn calls(self, tool: &str, arguments: &Value) {
        let call = json!({"index": 0, "id": "c1", "function": {"name": tool, "arguments": arguments.to_string()}});
        let event = json!({"choices": [{"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]});
        let _ = self.answer.send((200, format!("data: {event}\n\ndata: [DONE]\n\n")));
    }

    fn fails(self) {
        let _ = self.answer.send((400, json!({"error": {"message": "no such thing"}}).to_string()));
    }
}

/// A model that answers each request when the test does, and its address.
fn model() -> (String, Receiver<Asked>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    return;
                }
                let mut length = 0;
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0; length];
                if r.read_exact(&mut body).is_err() {
                    return;
                }
                let (code, kind, text) = if line.contains("/v1/models") {
                    (200, "application/json", json!({"data": [{"id": "qwen"}, {"id": "other"}]}).to_string())
                } else if line.contains("/chat/completions") {
                    let (answer, said) = channel();
                    let body = serde_json::from_slice(&body).unwrap_or_default();
                    if tx.send(Asked { body, answer }).is_err() {
                        return;
                    }
                    let Ok((code, text)) = said.recv() else { return };
                    (code, if code == 200 { "text/event-stream" } else { "application/json" }, text)
                } else {
                    (404, "application/json", "{}".into())
                };
                let mut s = r.into_inner();
                let _ = write!(
                    s,
                    "HTTP/1.1 {code} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
            });
        }
    });
    (url, rx)
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: String,
    model: Receiver<Asked>,
}

impl Place {
    fn new() -> Place {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "memory.autoCapture": false, "tools.sandbox": "off", "plan.secondReading": false});
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
        let folder = tempfile::tempdir().expect("folder");
        let root = std::fs::canonicalize(folder.path()).expect("real");
        let data = home.path().join("data");
        std::fs::create_dir_all(&data).expect("data");
        let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
        std::fs::write(data.join("trust.json"), trust).expect("trust");
        let (gateway, model) = model();
        Place { home, folder, gateway, model }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", self.home.path())
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env_remove("ARENA_MCP_URL")
            .env_remove("CODE_ARENA_MODE")
            .env("ARENA_URL", "http://127.0.0.1:9")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", &self.gateway)
            .env("ARENA_MODEL", "qwen");
        c
    }

    /// The IDE on the folder (`more`: how its session is chosen), and its address.
    fn opened(&self, more: &[&str]) -> (Kill, String) {
        let mut c = self.command();
        c.args(["ide", "--no-open", "-C"]).arg(self.folder.path()).args(more);
        let mut child = Kill(c.stderr(Stdio::piped()).stdout(Stdio::null()).spawn().expect("runs"));
        let stderr = child.0.stderr.take().expect("stderr");
        let mut lines = BufReader::new(stderr).lines().map_while(Result::ok);
        let url = lines.find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string)).expect("the address");
        // Read on, so that nothing it says fills the pipe.
        std::thread::spawn(move || lines.count());
        (child, url)
    }

    /// The next request to the model.
    fn asked(&self) -> Asked {
        self.model.recv_timeout(LONG).expect("the model is asked")
    }

    fn not_asked(&self) {
        if let Ok(a) = self.model.try_recv() {
            panic!("the model was asked: {}", a.words());
        }
    }
}

/// A page connected to the IDE at `url`, its state read; and the state.
async fn page(url: &str) -> (Page, Value) {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (mut page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    let state = until(&mut page, |v| v["type"] == "state").await;
    until(&mut page, |v| v["type"] == "tasks").await;
    (page, state)
}

/// The next message that is so.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    seen(page, is).await.pop().expect("it")
}

/// The messages up to the one waited for, that one last.
async fn seen(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut all = Vec::new();
    loop {
        let Ok(m) = tokio::time::timeout(LONG, page.next()).await else { panic!("not in time, after {all:?}") };
        if let Message::Text(t) = m.expect("open").expect("ok") {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            all.push(v.clone());
            if is(&v) {
                return all;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A message for the queue; its number.
async fn queue(page: &mut Page, text: &str) -> u64 {
    say(page, json!({"type": "send", "text": text, "when": "after", "key": text})).await;
    let v = until(page, |v| v["type"] == "queued" && v["text"] == text).await;
    assert_eq!((&v["later"], &v["after"], &v["key"]), (&json!(true), &json!(true), &json!(text)), "{v}");
    v["id"].as_u64().expect("numbered")
}

fn texts(queue: &Value) -> Vec<&str> {
    queue["items"].as_array().into_iter().flatten().filter_map(|i| i["text"].as_str()).collect()
}

/// The queue as it is once these wait in it.
async fn waits(page: &mut Page, want: &[&str]) -> Value {
    until(page, |v| v["type"] == "queue" && texts(v) == want).await
}

/// What was asked before `m` is answered, and nothing begins by itself: an answer to the page after it.
async fn at_rest(page: &mut Page) -> Vec<Value> {
    say(page, json!({"type": "job_output", "id": 0})).await;
    seen(page, |v| v["type"] == "job_output").await
}

#[tokio::test(flavor = "multi_thread")]
async fn each_runs_as_a_turn_of_its_own_in_order_and_what_is_sent_into_the_run_is_read_by_it() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, state) = page(&url).await;
    assert_eq!(state["while_working"], "steer");
    say(&mut a, json!({"type": "send", "text": "begin", "when": "after"})).await;
    let first = p.asked();
    assert!(first.words().contains("begin"), "nothing runs: there is nothing to wait for");
    let one = queue(&mut a, "mend the first").await;
    let two = queue(&mut a, "mend the second").await;
    // Sent the other way, and by a face that knows no way: both are read by this run.
    say(&mut a, json!({"type": "send", "text": "steered", "when": "now"})).await;
    say(&mut a, json!({"type": "send", "text": "as ever"})).await;
    let v = until(&mut a, |v| v["type"] == "queued" && v["text"] == "as ever").await;
    assert!(v.get("later").is_none() && v.get("after").is_none(), "{v}");
    std::fs::write(p.folder.path().join("a.txt"), "words\n").expect("write");
    first.calls("read_file", &json!({"path": "a.txt"}));
    let second = p.asked();
    let read = second.body["messages"].to_string();
    assert!(read.contains("steered") && read.contains("as ever"), "{read}");
    assert!(!read.contains("mend the first") && !read.contains("mend the second"), "{read}");
    second.says("Done.");
    for (id, text, rest) in [(one, "mend the first", vec!["mend the second"]), (two, "mend the second", vec![])] {
        let asked = p.asked();
        assert!(asked.words().contains(text) && !asked.words().contains("begin"), "{}", asked.words());
        let said = seen(&mut a, |v| v["type"] == "user" && v["text"] == text).await;
        let user = said.last().expect("its question");
        assert_eq!((&user["late"], &user["queued"]), (&json!(true), &json!([id])), "{user}");
        assert!(user["q"].is_u64() && user.get("carried").is_none(), "a question of its own: {user}");
        assert!(said.iter().any(|v| v["type"] == "turn_end"), "the turn before it ended first");
        assert!(said.iter().any(|v| v["type"] == "queue" && texts(v) == rest));
        asked.says("Did it.");
    }
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_and_a_failure_hold_it_and_the_person_continues_runs_one_or_clears() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, _) = page(&url).await;
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    for t in ["one", "two", "three"] {
        queue(&mut a, t).await;
    }
    say(&mut a, json!({"type": "stop"})).await;
    until(&mut a, |v| v["type"] == "turn_end" && v["stopped"] == true).await;
    let q = until(&mut a, |v| v["type"] == "queue" && v["held"] == "stopped").await;
    assert_eq!(texts(&q), ["one", "two", "three"]);
    drop(first);
    at_rest(&mut a).await;
    p.not_asked();
    // What the person sends besides runs, and the queue stays as it is.
    say(&mut a, json!({"type": "send", "text": "besides"})).await;
    let besides = p.asked();
    assert!(besides.words().contains("besides"));
    besides.says("Yes.");
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
    // One of them now: the rest are held still.
    let id = q["items"][2]["id"].clone();
    say(&mut a, json!({"type": "queue_now", "id": id})).await;
    let three = p.asked();
    assert!(three.words().contains("three"));
    three.says("Yes.");
    until(&mut a, |v| v["type"] == "turn_end").await;
    let q = waits(&mut a, &["one", "two"]).await;
    assert_eq!(q["held"], "stopped");
    at_rest(&mut a).await;
    p.not_asked();
    // Continued: the next one runs, fails, and holds the last.
    say(&mut a, json!({"type": "queue_continue"})).await;
    p.asked().fails();
    until(&mut a, |v| v["type"] == "turn_end" && v["ok"] == false).await;
    let q = until(&mut a, |v| v["type"] == "queue" && v["held"] == "failed").await;
    assert_eq!(texts(&q), ["two"]);
    at_rest(&mut a).await;
    p.not_asked();
    // A word of a later version clears nothing: it may have meant less than all.
    say(&mut a, json!({"type": "queue_clear", "only": "some"})).await;
    let no = until(&mut a, |v| v["type"] == "queue_error" || v["type"] == "queue").await;
    assert_eq!(no["type"], "queue_error", "{no}");
    assert!(no["reason"].as_str().is_some_and(|r| r.contains("Nothing was cleared")), "{no}");
    say(&mut a, json!({"type": "state"})).await;
    let state = until(&mut a, |v| v["type"] == "state").await;
    assert_eq!(texts(&json!({"items": state["queued"]})), ["two"]);
    say(&mut a, json!({"type": "queue_clear", "only": "after"})).await;
    let q = waits(&mut a, &[]).await;
    assert!(q.get("held").is_none());
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_faces_change_the_same_queue_and_a_late_one_is_shown_it() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, _) = page(&url).await;
    let (mut b, _) = page(&url).await;
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    let one = queue(&mut a, "one").await;
    let two = queue(&mut b, "two").await;
    let three = queue(&mut a, "three").await;
    waits(&mut b, &["one", "two", "three"]).await;
    // Both put theirs before the first at once: each is before it.
    say(&mut a, json!({"type": "queue_move", "id": three, "before": one})).await;
    say(&mut b, json!({"type": "queue_move", "id": two, "before": one})).await;
    let q = until(&mut b, |v| v["type"] == "queue" && texts(v).last() == Some(&"one")).await;
    assert_eq!(texts(&q).len(), 3);
    say(&mut b, json!({"type": "queue_move", "id": two, "before": null})).await;
    waits(&mut a, &["three", "one", "two"]).await;
    // One changes what the other takes back: whoever is second is told.
    say(&mut a, json!({"type": "queue_cancel", "id": one})).await;
    waits(&mut b, &["three", "two"]).await;
    say(&mut b, json!({"type": "queue_edit", "id": one, "text": "no"})).await;
    let v = until(&mut b, |v| v["type"] == "queue_error").await;
    assert!(v["id"] == one && v["reason"].is_string(), "{v}");
    say(&mut b, json!({"type": "queue_edit", "id": two, "text": "two, changed"})).await;
    waits(&mut a, &["three", "two, changed"]).await;
    say(&mut a, json!({"type": "queue_hold"})).await;
    until(&mut b, |v| v["type"] == "queue" && v["held"] == "person").await;
    // A face that comes now has it in its state.
    let (mut c, state) = page(&url).await;
    assert_eq!(state["queue"]["held"], "person", "{}", state["queue"]);
    say(&mut c, json!({"type": "queue_continue"})).await;
    until(&mut a, |v| v["type"] == "queue" && v.get("held").is_none()).await;
    // What waits for the running answer is cleared alone: the queue stays.
    say(&mut c, json!({"type": "send", "text": "scrap", "when": "now"})).await;
    say(&mut c, json!({"type": "queue_clear", "only": "now"})).await;
    say(&mut c, json!({"type": "send", "text": "four", "when": "after"})).await;
    waits(&mut a, &["three", "two, changed", "four"]).await;
    // Into the run that goes on, by its number and typed: read at its next step, and no turn of its own.
    say(&mut c, json!({"type": "queue_now", "id": two})).await;
    waits(&mut a, &["two, changed", "three", "four"]).await;
    say(&mut c, json!({"type": "send", "text": "/queued now 2"})).await;
    waits(&mut a, &["two, changed", "four", "three"]).await;
    std::fs::write(p.folder.path().join("a.txt"), "words\n").expect("write");
    first.calls("read_file", &json!({"path": "a.txt"}));
    let second = p.asked();
    let read = second.body["messages"].to_string();
    assert!(read.contains("two, changed") && read.contains("four") && !read.contains("scrap"), "{read}");
    until(&mut a, |v| v["type"] == "took_in" && v["id"] == two).await;
    second.says("Done.");
    let third = p.asked();
    assert!(third.words().contains("three"));
    third.says("Done.");
    until(&mut a, |v| v["type"] == "user" && v["text"] == "three").await;
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_outlives_a_kill_held_and_what_ran_is_not_run_again() {
    let p = Place::new();
    let (ide, url) = p.opened(&[]);
    let (mut a, state) = page(&url).await;
    let session = state["session"].as_str().expect("a session").to_string();
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    queue(&mut a, "one").await;
    say(&mut a, json!({"type": "send", "text": "two", "when": "after", "quote": "a part"})).await;
    until(&mut a, |v| v["type"] == "queued" && v["text"] == "two").await;
    queue(&mut a, "/clear").await;
    queue(&mut a, "three").await;
    first.says("Done.");
    // The first of them runs as Code Arena is killed.
    let one = p.asked();
    assert!(one.words().contains("one"));
    drop(ide);
    drop(one);

    let (ide, url) = p.opened(&["--resume", &session]);
    let (mut a, state) = page(&url).await;
    let queued = json!({"items": state["queued"]});
    assert_eq!(texts(&queued), ["two", "/clear", "three"], "{queued}");
    assert_eq!((&state["queue"]["held"], &queued["items"][0]["quote"]), (&json!("left"), &json!("a part")));
    let told = until(&mut a, |v| v["type"] == "notice" && v["of"] == "queued").await;
    assert!(told["text"].as_str().is_some_and(|t| t.contains("/queued send")), "{told}");
    at_rest(&mut a).await;
    p.not_asked();
    // Killed again with nothing done: it is all there once more.
    drop(ide);
    let (_ide, url) = p.opened(&["--resume", &session]);
    let (mut a, _) = page(&url).await;
    // An older face's way to have them: typed.
    say(&mut a, json!({"type": "send", "text": "/queued send"})).await;
    let two = p.asked();
    assert!(two.words().contains("two") && two.words().contains("a part"), "with its quote: {}", two.words());
    two.says("Done.");
    // `/clear` in the queue: what follows it is the new session's.
    let three = p.asked();
    assert!(three.words().contains("three"));
    assert!(!three.body["messages"].to_string().contains("begin"), "a new session: {}", three.body["messages"]);
    let state = until(&mut a, |v| v["type"] == "state").await;
    assert_ne!(state["session"], json!(session));
    three.says("Done.");
    until(&mut a, |v| v["type"] == "user" && v["text"] == "three").await;
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_cannot_be_sent_is_kept_and_a_session_left_keeps_its_own() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, state) = page(&url).await;
    let session = state["session"].clone();
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    queue(&mut a, "/no-such-command now").await;
    queue(&mut a, "one").await;
    first.says("Done.");
    let q = until(&mut a, |v| v["type"] == "queue" && v["held"] == "refused").await;
    assert_eq!(texts(&q), ["/no-such-command now", "one"]);
    assert!(q["says"].as_str().is_some_and(|s| s.contains("No command or skill /no-such-command")), "{q}");
    // Another session has a queue of its own; this one's is there when it is opened again.
    say(&mut a, json!({"type": "send", "text": "/clear"})).await;
    let state = until(&mut a, |v| v["type"] == "state").await;
    assert_eq!(state["queued"], json!([]));
    say(&mut a, json!({"type": "session_resume", "id": session})).await;
    let state = until(&mut a, |v| v["type"] == "state" && v["session"] == session).await;
    assert_eq!(texts(&json!({"items": state["queued"]})), ["/no-such-command now", "one"]);
    assert_eq!(state["queue"]["held"], "left");
    // At rest one for the queue goes behind those in it, and starts nothing.
    queue(&mut a, "two").await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_waits_for_a_goal_to_be_over_and_a_job_that_ends_is_told_first() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, _) = page(&url).await;
    let check = json!({"kind": "command", "text": "test -f done.txt"});
    say(&mut a, json!({"type": "goal_set", "text": "make done.txt", "check": check})).await;
    let first = p.asked();
    queue(&mut a, "after the goal").await;
    first.says("Not yet.");
    // The check fails: the goal's next turn, not the queue's.
    let second = p.asked();
    assert!(!second.body["messages"].to_string().contains("after the goal"));
    std::fs::write(p.folder.path().join("done.txt"), "yes\n").expect("write");
    second.says("Made it.");
    let last = p.asked();
    assert!(last.words().contains("after the goal"), "{}", last.words());
    last.says("Done.");
    until(&mut a, |v| v["type"] == "user" && v["text"] == "after the goal").await;
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_waits_for_the_persons_word_on_a_proposed_plan_and_the_setting_is_told_to_the_faces() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, _) = page(&url).await;
    say(&mut a, json!({"type": "set_setting", "key": "chat.whileWorking", "value": "queue"})).await;
    until(&mut a, |v| v["type"] == "status" && v["while_working"] == "queue").await;
    // Changed in its file, while nothing else is asked of the driver.
    let file = p.home.path().join("config").join("settings.json");
    let text = std::fs::read_to_string(&file).expect("settings");
    std::fs::write(&file, text.replace("\"queue\"", "\"steer\"")).expect("write");
    until(&mut a, |v| v["type"] == "status" && v["while_working"] == "steer").await;
    say(&mut a, json!({"type": "mode", "mode": "plan"})).await;
    until(&mut a, |v| v["type"] == "status" && v["mode"] == "plan").await;
    say(&mut a, json!({"type": "send", "text": "plan it"})).await;
    let first = p.asked();
    queue(&mut a, "after the plan").await;
    first.calls("plan", &json!({"title": "The shed", "steps": [{"title": "Sweep", "check": "look"}]}));
    p.asked().says("Here is the plan.");
    until(&mut a, |v| v["type"] == "turn_end").await;
    let q = until(&mut a, |v| v["type"] == "queue" && v["waits"] == "plan").await;
    assert_eq!(texts(&q), ["after the plan"]);
    at_rest(&mut a).await;
    p.not_asked();
    // Approved: the plan is carried out, and the queue goes on after that.
    say(&mut a, json!({"type": "plan_review", "action": "approve"})).await;
    let work = p.asked();
    assert!(!work.body["messages"].to_string().contains("after the plan"));
    work.says("Swept.");
    let last = p.asked();
    assert!(last.words().contains("after the plan"));
    last.says("Done.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_in_it_is_run_in_its_place_and_those_after_it_follow() {
    let p = Place::new();
    let (_ide, url) = p.opened(&[]);
    let (mut a, _) = page(&url).await;
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    queue(&mut a, "one").await;
    queue(&mut a, "/model other").await;
    queue(&mut a, "two").await;
    first.says("Done.");
    let one = p.asked();
    assert_eq!((one.body["model"].as_str(), one.words().contains("one")), (Some("qwen"), true));
    one.says("Done.");
    // The command asks no model and is no turn: the queue goes on after it all the same, with what it chose.
    let two = p.asked();
    assert_eq!((two.body["model"].as_str(), two.words().contains("two")), (Some("other"), true), "{}", two.body);
    two.says("Done.");
    until(&mut a, |v| v["type"] == "user" && v["text"] == "two").await;
    until(&mut a, |v| v["type"] == "turn_end").await;
    let state = {
        say(&mut a, json!({"type": "state"})).await;
        until(&mut a, |v| v["type"] == "state").await
    };
    assert_eq!(state["queued"], json!([]), "nothing is left, and nothing kept as begun");
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn closed_while_an_answer_is_written_it_is_all_there_held_and_each_runs_once() {
    let p = Place::new();
    let (mut ide, url) = p.opened(&[]);
    let (mut a, state) = page(&url).await;
    let session = state["session"].as_str().expect("a session").to_string();
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    queue(&mut a, "one").await;
    queue(&mut a, "two").await;
    // One for the run, which the answer has not read as the program is told to end (as a take-over tells it).
    say(&mut a, json!({"type": "send", "text": "into the run", "when": "now"})).await;
    until(&mut a, |v| v["type"] == "queued" && v["text"] == "into the run").await;
    say(&mut a, json!({"type": "quit"})).await;
    let by = std::time::Instant::now() + LONG;
    while ide.0.try_wait().expect("asked").is_none() {
        assert!(std::time::Instant::now() < by, "it did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(first);

    let (_ide, url) = p.opened(&["--resume", &session]);
    let (mut a, state) = page(&url).await;
    let left = json!({"items": state["queued"]});
    let mut all = texts(&left);
    all.sort_unstable();
    assert_eq!(all, ["into the run", "one", "two"], "each once: {left}");
    let (one, two) = (texts(&left).iter().position(|t| *t == "one"), texts(&left).iter().position(|t| *t == "two"));
    assert!(one < two, "in their order: {left}");
    assert_eq!(state["queue"]["held"], "left");
    at_rest(&mut a).await;
    p.not_asked();
    say(&mut a, json!({"type": "queue_continue"})).await;
    for text in texts(&left) {
        let asked = p.asked();
        assert!(asked.words().contains(text), "{text}: {}", asked.words());
        asked.says("Done.");
    }
    until(&mut a, |v| v["type"] == "queue" && texts(v).is_empty()).await;
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn one_whose_files_a_restart_lost_is_not_run_without_them_unasked() {
    let p = Place::new();
    let (ide, url) = p.opened(&[]);
    let (mut a, state) = page(&url).await;
    let session = state["session"].as_str().expect("a session").to_string();
    say(&mut a, json!({"type": "send", "text": "begin"})).await;
    let first = p.asked();
    queue(&mut a, "one").await;
    say(&mut a, json!({"type": "send", "text": "look at the picture", "when": "after", "attachments": ["f-1"]})).await;
    until(&mut a, |v| v["type"] == "queued" && v["text"] == "look at the picture").await;
    queue(&mut a, "three").await;
    drop(ide);
    drop(first);

    let (_ide, url) = p.opened(&["--resume", &session]);
    let (mut a, state) = page(&url).await;
    let with = &state["queued"][1];
    assert_eq!((&with["text"], &with["files_gone"]), (&json!("look at the picture"), &json!(true)), "{state}");
    say(&mut a, json!({"type": "queue_continue"})).await;
    let one = p.asked();
    assert!(one.words().contains("one"));
    one.says("Done.");
    // The next one had a file this run does not have: the queue is held and says why.
    let q = until(&mut a, |v| v["type"] == "queue" && v["held"] == "refused").await;
    assert_eq!(texts(&q), ["look at the picture", "three"]);
    assert!(q["says"].as_str().is_some_and(|s| s.contains("attached files were lost")), "{q}");
    at_rest(&mut a).await;
    p.not_asked();
    // Continued once more, it is held again; asked for by itself, it runs as it is, and the last after it.
    say(&mut a, json!({"type": "queue_continue"})).await;
    until(&mut a, |v| v["type"] == "queue" && v["held"] == "refused").await;
    at_rest(&mut a).await;
    p.not_asked();
    say(&mut a, json!({"type": "queue_now", "id": with["id"]})).await;
    let picture = p.asked();
    assert!(picture.words().contains("look at the picture"));
    picture.says("I see no picture.");
    until(&mut a, |v| v["type"] == "turn_end").await;
    at_rest(&mut a).await;
    p.not_asked();
    say(&mut a, json!({"type": "queue_continue"})).await;
    let three = p.asked();
    assert!(three.words().contains("three"));
    three.says("Done.");
}

/// An editor's client over the pipes: what it says goes in, and the driver's messages come out.
fn editor(p: &Place) -> (Kill, std::process::ChildStdin, Receiver<Value>) {
    let mut c = p.command();
    c.args(["ide", "--stdio", "--client", "vscode", "-C"]).arg(p.folder.path());
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("starts");
    let (mut to, out) = (child.stdin.take().expect("stdin"), child.stdout.take().expect("stdout"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(serde_json::from_str(&l).expect("a message")).is_err() {
                break;
            }
        }
    });
    let hello = json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
        "client": "vscode", "can": []});
    writeln!(to, "{hello}\n{}", json!({"type": "hello"})).expect("said");
    (Kill(child), to, rx)
}

#[test]
fn a_message_queued_in_an_editor_is_about_what_was_selected_as_it_was_sent() {
    let p = Place::new();
    std::fs::write(p.folder.path().join("a.rs"), "fn first() {}\nfn second() {}\n").expect("write");
    let (_ide, mut to, said) = editor(&p);
    let mut say = |m: Value| writeln!(to, "{m}").expect("said");
    let wait = |is: &dyn Fn(&Value) -> bool| loop {
        let v = said.recv_timeout(LONG).expect("said in time");
        if is(&v) {
            return v;
        }
    };
    let shows = |line: u64, text: &str| {
        json!({"type": "editor_state", "file": "a.rs", "language": "rust", "text": text,
            "selection": {"start": {"line": line, "col": 1}, "end": {"line": line, "col": text.len() + 1}}})
    };
    wait(&|v| v["type"] == "tasks");
    say(shows(1, "fn first() {}"));
    say(json!({"type": "send", "text": "begin"}));
    let first = p.asked();
    say(json!({"type": "send", "text": "rename it", "when": "after"}));
    wait(&|v| v["type"] == "queued");
    // The person goes on in the editor while the answer is written.
    say(shows(2, "fn second() {}"));
    first.says("Done.");
    let next = p.asked();
    let words = next.words();
    assert!(words.contains("rename it") && words.contains("fn first() {}"), "{words}");
    assert!(!words.contains("fn second() {}"), "{words}");
    next.says("Done.");
}

/// Where the person types. Without the space after it: Windows' console draws an empty end of a line as cleared.
const PROMPT: &str = "›";

/// The terminal's chat: what it showed since the last wait, and its keys.
struct Chat {
    pty: ca_pty::Pty,
    keys: Box<dyn Write + Send>,
    rx: Receiver<String>,
    shown: String,
}

impl Chat {
    fn start(p: &Place, more: &[&str]) -> Chat {
        let set: Vec<(String, String)> = p
            .command()
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
            .collect();
        let mut args = vec!["-C".to_string(), p.folder.path().display().to_string()];
        args.extend(more.iter().map(ToString::to_string));
        let program = std::path::Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let without = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
        let pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &set, without, 160, 40).expect("pty");
        let mut reader = pty.reader().expect("reader");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
        let keys = pty.writer().expect("writer");
        Chat { pty, keys, rx, shown: String::new() }
    }

    fn press(&mut self, keys: &[u8]) {
        self.keys.write_all(keys).and_then(|()| self.keys.flush()).expect("typed");
    }

    /// Waits until these words are shown: all that was shown up to them.
    fn until(&mut self, what: &str) -> String {
        let by = std::time::Instant::now() + LONG;
        while !self.shown.contains(what) {
            assert!(std::time::Instant::now() < by, "{what}: {}", self.shown);
            if let Ok(part) = self.rx.recv_timeout(Duration::from_millis(100)) {
                self.shown.push_str(&part);
            }
        }
        std::mem::take(&mut self.shown)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_terminal_ctrl_o_queues_and_what_ctrl_c_holds_is_there_after_a_restart_for_every_face() {
    let p = Place::new();
    let mut chat = Chat::start(&p, &[]);
    chat.until(PROMPT);
    chat.press(b"first\r");
    let first = p.asked();
    // Into the run, taken before what is typed after it.
    chat.press(b"hammer\r");
    chat.press(b"shelf\x0f");
    chat.until("Queued: it runs when the work is over");
    chat.press(b"ladder\x0f");
    chat.until("Queued, number 2");
    std::fs::write(p.folder.path().join("a.txt"), "words\n").expect("write");
    first.calls("read_file", &json!({"path": "a.txt"}));
    let second = p.asked();
    let read = second.body["messages"].to_string();
    assert!(read.contains("hammer") && !read.contains("shelf"), "{read}");
    second.says("Done.");
    // The queue's first, as a turn of its own; stopped, and nothing more starts.
    let third = p.asked();
    assert!(third.words().contains("shelf"), "{}", third.words());
    chat.press(b"\x03");
    chat.until("Held, as you stopped the answer");
    p.not_asked();
    drop(third);
    chat.pty.stop();
    // The IDE on the same session has it, held, and goes on with it.
    let (_ide, url) = p.opened(&["--continue"]);
    let (mut a, state) = page(&url).await;
    let left: Vec<&str> = state["queued"].as_array().into_iter().flatten().filter_map(|i| i["text"].as_str()).collect();
    assert_eq!((left, &state["queue"]["held"]), (vec!["ladder"], &json!("left")), "{state}");
    p.not_asked();
    say(&mut a, json!({"type": "queue_continue"})).await;
    let fourth = p.asked();
    assert!(fourth.words().contains("ladder"));
    fourth.says("Done.");
    until(&mut a, |v| v["type"] == "turn_end").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_closed_while_a_queued_message_runs_does_not_offer_that_one_again() {
    let p = Place::new();
    let mut chat = Chat::start(&p, &[]);
    chat.until(PROMPT);
    chat.press(b"first\r");
    let first = p.asked();
    chat.press(b"shelf\x0f");
    chat.until("Queued: it runs when the work is over");
    chat.press(b"ladder\x0f");
    chat.until("Queued, number 2");
    first.says("Done.");
    // The queue's first is with the model as the terminal is closed, and no key was pressed since it began.
    let second = p.asked();
    assert!(second.words().contains("shelf"), "{}", second.words());
    chat.pty.stop();
    drop(second);
    // It ran: only the other is left, held.
    let (_ide, url) = p.opened(&["--continue"]);
    let (mut a, state) = page(&url).await;
    let left = json!({"items": state["queued"]});
    assert_eq!((texts(&left), &state["queue"]["held"]), (vec!["ladder"], &json!("left")), "{state}");
    at_rest(&mut a).await;
    p.not_asked();
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_terminal_one_asked_for_of_a_held_queue_does_not_begin_after_ctrl_c() {
    let p = Place::new();
    let mut chat = Chat::start(&p, &[]);
    chat.until(PROMPT);
    chat.press(b"first\r");
    let first = p.asked();
    // A command cannot go into the run: asked for now, it is the next to run. The queue is held by the person.
    chat.press(b"/no-such-command\x0f");
    chat.until("Queued: it runs when the work is over");
    chat.press(b"/queued hold\r");
    chat.until("The queue is held.");
    chat.press(b"/queued now 1\r");
    chat.until("It runs next.");
    // The answer is stopped: the one asked for does not begin against that, and waits as it was held.
    chat.press(b"\x03");
    let shown = chat.until("Held: nothing here starts until you continue.");
    assert!(!shown.contains("No command or skill"), "it began by itself: {shown}");
    p.not_asked();
    drop(first);
}
