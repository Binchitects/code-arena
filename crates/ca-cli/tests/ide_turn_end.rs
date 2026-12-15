//! How a turn ended is kept with it: a turn stopped, one that failed, one the IDE quit during and one it was killed
//! during are each read back so, in the thread a face is given again and after the IDE starts again, and a stopped
//! answer keeps the words it got to. A turn of `-p` ends as well, so it is not read back as interrupted.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Code Arena with this home and the model at `gateway`.
fn code_arena(home: &Path, gateway: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
    c
}

/// The IDE started on a folder with `args` before it, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str, args: &[&str]) -> (Kill, Page) {
    let mut child = code_arena(home, gateway)
        .args(["ide", "--no-open"])
        .args(args)
        .arg("-C")
        .arg(folder)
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

/// The thread as a face is given it again.
async fn thread(page: &mut Page) -> Vec<Value> {
    say(page, json!({"type": "state"})).await;
    let state = until(page, |v| v["type"] == "state").await;
    state["messages"].as_array().cloned().unwrap_or_default()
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

/// What the person's last message in a request said.
fn last_persons(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let Some(m) = messages.iter().rev().find(|m| m["role"] == "user") else { return String::new() };
    match &m["content"] {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// The words a model writes before it is stopped.
const HALF: &str = "Half an ans";

/// A model behind a socket of its own, since an answer has to be left half written: to "explain" it writes
/// [`HALF`] and holds the rest until the request is dropped; to "fail" it says 400; to anything else "Done.". It
/// keeps every request. It runs on the test's workers, so a test that waits on the IDE's start does not hold it.
async fn model() -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let at = format!("http://{}", listener.local_addr().expect("address"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(serve(socket, kept.clone()));
        }
    });
    (at, seen)
}

/// The requests of one connection, each answered in turn.
async fn serve(mut socket: tokio::net::TcpStream, seen: Arc<Mutex<Vec<Value>>>) {
    let mut had = Vec::new();
    loop {
        let head_end = loop {
            if let Some(i) = had.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            let mut buf = [0u8; 8192];
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => had.extend_from_slice(&buf[..n]),
            }
        };
        let head = String::from_utf8_lossy(&had[..head_end]).to_string();
        let length = head
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string()))
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        while had.len() < head_end + length {
            let mut buf = [0u8; 8192];
            match socket.read(&mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => had.extend_from_slice(&buf[..n]),
            }
        }
        let body: Vec<u8> = had.drain(..head_end + length).skip(head_end).collect();
        if !head.starts_with("POST /v1/chat/completions") {
            let _ = socket.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n").await;
            continue;
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or_default();
        let asked = last_persons(&body);
        seen.lock().expect("lock").push(body);
        if asked.contains("explain") {
            let event = json!({"choices": [{"delta": {"content": HALF}}]});
            let chunk = format!("data: {event}\n\n");
            let reply = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{chunk}\r\n",
                chunk.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.flush().await;
            // Held until the IDE lets the request go.
            let mut buf = [0u8; 1024];
            while matches!(socket.read(&mut buf).await, Ok(n) if n > 0) {}
            return;
        }
        let reply = if asked.contains("fail") {
            let error = json!({"error": {"message": "the model refuses this request"}}).to_string();
            format!(
                "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{error}",
                error.len()
            )
        } else {
            let event = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
            let body = format!("data: {event}\n\ndata: [DONE]\n\n");
            format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        if socket.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// The messages of the turn whose request says `words`, the request first.
fn turn_of(messages: &[Value], words: &str) -> Vec<Value> {
    let at = messages
        .iter()
        .position(|m| m["role"] == "user" && m["text"].as_str().is_some_and(|t| t.contains(words)))
        .unwrap_or_else(|| panic!("no request said {words}: {}", json!(messages)));
    let turn = messages[at]["turn"].clone();
    messages[at..].iter().take_while(|m| m["turn"] == turn).cloned().collect()
}

/// How the turn whose request says `words` ended, as its last message says it, with the error it gave.
fn ended(messages: &[Value], words: &str) -> (String, Value) {
    let turn = turn_of(messages, words);
    for m in &turn[..turn.len() - 1] {
        assert!(m.get("ended").is_none(), "said with the turn's last message only: {}", json!(turn));
    }
    let last = turn.last().expect("a message");
    (last["ended"].as_str().unwrap_or("").to_string(), last["error"].clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_turn_keeps_the_words_it_got_to_and_is_read_back_as_stopped_after_a_restart() {
    let (gateway, seen) = model().await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    {
        let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
        let page = &mut page;
        until(page, |v| v["type"] == "state").await;
        say(page, json!({"type": "send", "text": "explain the build"})).await;
        until(page, |v| v["type"] == "text").await;
        say(page, json!({"type": "stop"})).await;
        let end = until(page, |v| v["type"] == "turn_end").await;
        assert_eq!(end["stopped"], true, "{end}");

        let messages = thread(page).await;
        let turn = turn_of(&messages, "explain the build");
        assert!(
            turn.iter().any(|m| m["role"] == "assistant" && m["text"] == HALF),
            "the words it got to are its answer: {}",
            json!(turn)
        );
        assert_eq!(ended(&messages, "explain the build"), ("stopped".into(), Value::Null));

        // The model reads its cut answer before the next message.
        say(page, json!({"type": "send", "text": "carry on"})).await;
        until(page, |v| v["type"] == "turn_end").await;
        let asked = seen.lock().expect("lock").iter().find(|b| last_persons(b).contains("carry on")).cloned();
        let asked = asked.expect("asked");
        let said = asked["messages"].as_array().expect("messages");
        let request = said
            .iter()
            .position(|m| m["role"] == "user" && last_persons(&json!({"messages": [m]})).contains("explain"));
        let answer = said.iter().position(|m| m["role"] == "assistant" && m["content"] == HALF);
        assert!(matches!((request, answer), (Some(q), Some(a)) if q < a), "{asked}");
        assert_eq!(ended(&thread(page).await, "carry on").0, "ok");
    }

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &["-c"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    let messages = thread(page).await;
    assert_eq!(ended(&messages, "explain the build").0, "stopped", "{}", json!(messages));
    assert_eq!(ended(&messages, "carry on").0, "ok");
    assert!(
        messages.iter().all(|m| !m["text"].as_str().unwrap_or("").contains("closed before")),
        "a stopped answer is not one Code Arena closed during: {}",
        json!(messages)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_is_read_back_as_failed_with_its_error_after_a_restart() {
    let (gateway, _seen) = model().await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    let error = {
        let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
        let page = &mut page;
        until(page, |v| v["type"] == "state").await;
        say(page, json!({"type": "send", "text": "fail this one"})).await;
        let end = until(page, |v| v["type"] == "turn_end").await;
        assert_eq!(end["ok"], false, "{end}");
        let error = end["error"].as_str().expect("its error").to_string();
        assert!(error.contains("refuses this request"), "{error}");
        assert_eq!(ended(&thread(page).await, "fail this one"), ("failed".into(), json!(error)));
        error
    };

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &["-c"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    assert_eq!(ended(&thread(page).await, "fail this one"), ("failed".into(), json!(error)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_the_ide_was_killed_during_is_read_back_as_interrupted() {
    let (gateway, _seen) = model().await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    {
        let (child, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
        until(&mut page, |v| v["type"] == "state").await;
        say(&mut page, json!({"type": "send", "text": "explain the tests"})).await;
        until(&mut page, |v| v["type"] == "text").await;
        drop(child);
    }

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &["-c"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    assert_eq!(ended(&thread(page).await, "explain the tests").0, "interrupted");
    // Ended once: a next turn ends well, and the one before stays as it was.
    say(page, json!({"type": "send", "text": "carry on"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let messages = thread(page).await;
    assert_eq!(ended(&messages, "explain the tests").0, "interrupted");
    assert_eq!(ended(&messages, "carry on").0, "ok");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_the_ide_quits_during_keeps_the_words_it_got_to_and_is_read_back_as_interrupted() {
    let (gateway, _seen) = model().await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    {
        let (child, mut page) = ide(home.path(), folder.path(), &gateway, &[]).await;
        until(&mut page, |v| v["type"] == "state").await;
        say(&mut page, json!({"type": "send", "text": "explain the docs"})).await;
        until(&mut page, |v| v["type"] == "text").await;
        say(&mut page, json!({"type": "quit"})).await;
        // Its end, not its `bye`: the page may lose the last words of a process that has gone.
        let mut child = child;
        let exit = tokio::task::spawn_blocking(move || child.0.wait());
        let exit = tokio::time::timeout(Duration::from_secs(30), exit).await.expect("in time");
        assert!(exit.expect("joined").expect("waited").success());
    }

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &["-c"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    let messages = thread(page).await;
    assert_eq!(ended(&messages, "explain the docs").0, "interrupted", "the IDE ended it, not the person");
    let turn = turn_of(&messages, "explain the docs");
    assert!(turn.iter().any(|m| m["role"] == "assistant" && m["text"] == HALF), "{}", json!(turn));
    assert!(messages.iter().all(|m| !m["text"].as_str().unwrap_or("").contains("closed before")), "{}", json!(turn));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_of_a_run_with_p_ends_as_it_ended_and_is_not_read_back_as_interrupted() {
    let (gateway, _seen) = model().await;
    let home = home();
    let folder = tempfile::tempdir().expect("folder");
    for words in ["say hello", "fail now"] {
        let gateway = gateway.clone();
        let (home, folder) = (home.path().to_path_buf(), folder.path().to_path_buf());
        tokio::task::spawn_blocking(move || {
            code_arena(&home, &gateway).args(["-p", words, "-c", "-C"]).arg(&folder).output().expect("runs")
        })
        .await
        .expect("joined");
    }

    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, &["-c"]).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    let messages = thread(page).await;
    assert_eq!(ended(&messages, "say hello").0, "ok", "{}", json!(messages));
    let (how, error) = ended(&messages, "fail now");
    assert!(how == "failed" && error.as_str().is_some_and(|e| e.contains("refuses this request")), "{error}");
}
