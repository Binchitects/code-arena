//! The PET's quick chat in the driver: answered while a turn runs, its words as they come; what runs and what waits said
//! with no server asked; a question stopped is answered by nothing; the talk kept apart from the project's sessions; a
//! hook that blocks; a reminder told.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A home with no Arena tools, no chat sync and no sandbox, and `more` in its settings.
fn home(more: Value) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                          "tools.sandbox": "off"});
    for (k, v) in more.as_object().into_iter().flatten() {
        settings[k] = v.clone();
    }
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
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
        .env("ARENA_URL", "http://127.0.0.1:1")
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

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// The messages until the one waited for, it last.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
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

/// A stand-in model. A quick question (told by its fixed prompt) is answered "Yes, " at once and "it is." once the test
/// lets it; any other request, the turn's, is never answered. It keeps the quick questions' bodies.
#[derive(Clone)]
struct Model {
    url: String,
    quick: Arc<Mutex<Vec<Value>>>,
    /// All requests that asked a model.
    asked: Arc<Mutex<usize>>,
    go: Arc<Semaphore>,
}

impl Model {
    async fn start() -> Model {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let m = Model { url, quick: Default::default(), asked: Default::default(), go: Arc::new(Semaphore::new(0)) };
        let model = m.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                tokio::spawn(model.clone().answer(s));
            }
        });
        m
    }

    async fn answer(self, mut s: tokio::net::TcpStream) {
        let mut had = Vec::new();
        let mut buf = [0_u8; 16 * 1024];
        let (head, body) = loop {
            let Ok(n @ 1..) = s.read(&mut buf).await else { return };
            had.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&had).into_owned();
            let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
            let length = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if body.len() >= length.unwrap_or(0) {
                break (head.to_string(), body.to_string());
            }
        };
        if !head.starts_with("POST") {
            let list = json!({"data": [{"id": "qwen"}]}).to_string();
            let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
            let _ = s.write_all(format!("{head}\r\ncontent-length: {}\r\n\r\n{list}", list.len()).as_bytes()).await;
            return;
        }
        *self.asked.lock().expect("asked") += 1;
        if !body.contains("the small assistant beside") {
            // The turn's: "echo-for-the-pet" is answered once with a command to allow, all else never.
            if body.contains("echo-for-the-pet") && !body.contains("\"role\":\"tool\"") {
                let f = json!({"name": "run_shell", "arguments": json!({"command": "echo asked"}).to_string()});
                let call = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": f}]},
                                               "finish_reason": "tool_calls"}]});
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                let _ = s.write_all(format!("{head}data: {call}\n\ndata: [DONE]\n\n").as_bytes()).await;
                return;
            }
            return std::future::pending().await;
        }
        self.quick.lock().expect("quick").push(serde_json::from_str(&body).expect("json"));
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let one = |t: &str| format!("data: {}\n\n", json!({"choices": [{"delta": {"content": t}}]}));
        // A server that loads its model first: no word at all until the test lets it.
        if body.contains("while-it-loads") {
            let Ok(go) = self.go.acquire().await else { return };
            go.forget();
        }
        let _ = s.write_all(format!("{head}{}", one("Yes, ")).as_bytes()).await;
        let _ = s.flush().await;
        let Ok(go) = self.go.acquire().await else { return };
        go.forget();
        let end = json!({"choices": [{"delta": {}, "finish_reason": "stop"}]});
        let _ = s.write_all(format!("{}data: {end}\n\ndata: [DONE]\n\n", one("it is.")).as_bytes()).await;
    }

    fn asked(&self) -> usize {
        *self.asked.lock().expect("asked")
    }

    fn quick(&self) -> Vec<Value> {
        self.quick.lock().expect("quick").clone()
    }
}

fn of(kind: &'static str, key: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == kind && m["key"] == key
}

async fn ask(page: &mut Page, key: &str, text: &str) {
    say(page, json!({"type": "pet_ask", "key": key, "text": text})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_is_answered_beside_a_turn_and_what_runs_is_said_with_no_server_asked() {
    let (model, home) = (Model::start().await, home(json!({})));
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    // A turn that cannot end by itself.
    say(&mut page, json!({"type": "send", "text": "think for long"})).await;
    until(&mut page, |m| m["type"] == "turn_start").await;

    ask(&mut page, "q1", "Is water wet?").await;
    // Its first word is here while the model still has the rest.
    let seen = until(&mut page, of("pet_words", "q1")).await;
    assert!(seen.iter().any(of("pet_taken", "q1")));
    assert_eq!(seen.last().expect("words")["delta"], "Yes, ");
    model.go.add_permits(1);
    let seen = until(&mut page, of("pet_said", "q1")).await;
    let said = seen.last().expect("said");
    assert_eq!(said["text"], "Yes, it is.", "{said}");
    assert!(said["first_ms"].as_u64() <= said["ms"].as_u64() && said["ms"].is_u64(), "{said}");
    assert!(!seen.iter().any(|m| m["type"] == "turn_end"), "the turn goes on");
    let body = &model.quick()[0];
    assert!(body.get("tools").is_none() && body.to_string().len() < 4 * 1024, "{body}");
    let last = body["messages"][1]["content"].as_str().expect("words");
    assert!(last.starts_with("Is water wet?\n\n(Code Arena: it is ") && last.contains("the agent's answer"), "{last}");

    // The turn's own request may come later than all this: it is no answer to what is asked now.
    let come = async {
        while model.asked() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), come).await.expect("the turn asks its model");
    let before = model.asked();
    ask(&mut page, "q2", "What is running?").await;
    let rows = until(&mut page, of("pet_rows", "q2")).await.pop().expect("rows");
    assert_eq!((&rows["title"], &rows["rows"][0]["turn"]), (&json!("1 at work:"), &json!(true)), "{rows}");
    ask(&mut page, "q3", "\u{686}\u{6cc} \u{645}\u{646}\u{62a}\u{638}\u{631} \u{645}\u{646}\u{647}\u{61f}").await;
    let rows = until(&mut page, of("pet_rows", "q3")).await.pop().expect("rows");
    assert_eq!(rows["title"], "Nothing waits for you.", "{rows}");
    // A word alone does not end the turn: it is offered.
    ask(&mut page, "q4", "stop").await;
    let rows = until(&mut page, of("pet_rows", "q4")).await.pop().expect("rows");
    assert_eq!(rows["rows"][0]["turn"], true, "{rows}");
    assert_eq!(model.asked(), before, "no model was asked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_says_nothing_for_long_is_said_to_load_its_model_perhaps() {
    let (model, home) = (Model::start().await, home(json!({})));
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    ask(&mut page, "q1", "Are you there while-it-loads?").await;
    let seen = until(&mut page, of("pet_note", "q1")).await;
    let note = seen.last().expect("note");
    assert!(note["text"].as_str().is_some_and(|t| t.contains("loads it first")), "{note}");
    assert!(!seen.iter().any(of("pet_words", "q1")));
    model.go.add_permits(2);
    let said = until(&mut page, of("pet_said", "q1")).await.pop().expect("said");
    assert_eq!(said["text"], "Yes, it is.", "{said}");
}

/// The messages a turn's question is made of pass the driver as they do in a window: what waits is read from them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_that_waits_for_a_yes_is_what_waits_until_it_is_answered() {
    let (model, home) = (Model::start().await, home(json!({"agent.mode": "ask"})));
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    let (_ide, mut page) = ide(home.path(), &root, &model.url).await;
    say(&mut page, json!({"type": "send", "text": "echo-for-the-pet"})).await;
    let asked = until(&mut page, |m| m["type"] == "ask").await.pop().expect("asked");
    assert_eq!(asked["tool"], "run_shell", "{asked}");
    let before = model.asked();
    ask(&mut page, "q1", "what waits").await;
    let rows = until(&mut page, of("pet_rows", "q1")).await.pop().expect("rows");
    assert_eq!(rows["title"], "One thing waits for you:", "{rows}");
    let text = rows["rows"][0]["text"].as_str().expect("a line");
    assert!(text.starts_with("Allow run_shell?") && text.contains("echo asked"), "{rows}");
    ask(&mut page, "q2", "what is running").await;
    let rows = until(&mut page, of("pet_rows", "q2")).await.pop().expect("rows");
    assert_eq!(rows["title"], "2 at work, 1 of them waiting for you:", "{rows}");
    assert_eq!(model.asked(), before, "no model was asked");
    // Answered, here or on any face: it waits no more.
    say(&mut page, json!({"type": "answer", "id": asked["id"], "answer": "no"})).await;
    until(&mut page, |m| m["type"] == "answered").await;
    ask(&mut page, "q3", "what waits").await;
    let rows = until(&mut page, of("pet_rows", "q3")).await.pop().expect("rows");
    assert_eq!(rows["title"], "Nothing waits for you.", "{rows}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_stopped_says_nothing_more_and_the_talk_is_kept_apart_from_the_project() {
    let (model, home) = (Model::start().await, home(json!({})));
    let folder = tempfile::tempdir().expect("folder");
    let (kill, mut page) = ide(home.path(), folder.path(), &model.url).await;
    ask(&mut page, "q1", "Is water wet?").await;
    until(&mut page, of("pet_words", "q1")).await;
    say(&mut page, json!({"type": "pet_stop", "key": "q1"})).await;
    ask(&mut page, "q2", "And ice?").await;
    let mut seen = until(&mut page, of("pet_taken", "q2")).await;
    // Only now, the stop being done, does the model say the rest of both.
    model.go.add_permits(2);
    seen.extend(until(&mut page, of("pet_said", "q2")).await);
    assert!(!seen.iter().any(|m| m["key"] == "q1"), "{seen:?}");
    // The one that was stopped is not in the talk.
    assert_eq!(model.quick()[1]["messages"].as_array().map(Vec::len), Some(2));
    model.go.add_permits(1);
    ask(&mut page, "q3", "Why?").await;
    until(&mut page, of("pet_said", "q3")).await;
    let bodies = model.quick();
    let (a, b) = (bodies[1]["messages"].as_array().expect("list"), bodies[2]["messages"].as_array().expect("list"));
    assert_eq!((&a[..], b.len()), (&b[..a.len()], a.len() + 2), "a question goes on from the request before");
    say(&mut page, json!({"type": "pet_history"})).await;
    let h = until(&mut page, |m| m["type"] == "pet_history").await.pop().expect("history");
    assert_eq!(h["items"][0], json!({"text": "And ice?", "said": "Yes, it is."}));
    assert_eq!(h["items"].as_array().map(Vec::len), Some(2));

    // Files are the window's to give: a page could have any file of the machine read.
    let asked = model.asked();
    say(&mut page, json!({"type": "pet_ask", "key": "q4", "text": "What is it?", "files": ["/etc/hostname"]})).await;
    let no = until(&mut page, of("pet_said", "q4")).await.pop().expect("said");
    assert!(no["error"].as_str().is_some_and(|e| e.contains("window only")), "{no}");
    assert_eq!(model.asked(), asked);
    drop(page);
    drop(kill);

    // Taken up by the next start, from a session of its own that no project lists and Arena is not sent.
    let data = home.path().join("data");
    let own = home.path().join("code-arena-pet").display().to_string();
    let id = {
        let store = ca_session::Store::open(&data.join("sessions.db")).expect("the store");
        let all = store.list(&own, 9).expect("listed");
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].turns, all[0].mode.as_str()), (2, "plan"));
        let root = std::fs::canonicalize(folder.path()).expect("real");
        assert!(store.list(&root.display().to_string(), 9).expect("listed").iter().all(|s| s.id != all[0].id));
        assert!(store.chat_link(&all[0].id).expect("link").off);
        all[0].id.clone()
    };
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    say(&mut page, json!({"type": "pet_history"})).await;
    let h = until(&mut page, |m| m["type"] == "pet_history").await.pop().expect("history");
    assert_eq!(h["items"].as_array().map(Vec::len), Some(2), "{h}");
    say(&mut page, json!({"type": "pet_new"})).await;
    model.go.add_permits(1);
    ask(&mut page, "q5", "Again?").await;
    until(&mut page, of("pet_said", "q5")).await;
    let store = ca_session::Store::open(&data.join("sessions.db")).expect("the store");
    assert_eq!(store.kept(&id, "pet").expect("kept").as_deref(), Some("0"), "ended by the person");
    assert_eq!(store.list(&own, 9).expect("listed").len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_talk_kept_in_the_folder_of_before_goes_on() {
    let (model, home) = (Model::start().await, home(json!({})));
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let id = {
        let store = ca_session::Store::open(&data.join("sessions.db")).expect("the store");
        let id = store.create(&data.join("pet").display().to_string(), "qwen", "plan").expect("made");
        store.append(&id, &ca_llm::Message::user("Is water wet?"), true).expect("asked");
        store.append(&id, &ca_llm::Message::assistant("Yes."), false).expect("answered");
        store.set_kept(&id, "pet", Some("1")).expect("marked");
        id
    };
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    say(&mut page, json!({"type": "pet_history"})).await;
    let h = until(&mut page, |m| m["type"] == "pet_history").await.pop().expect("history");
    assert_eq!(h["items"], json!([{"text": "Is water wet?", "said": "Yes."}]));
    model.go.add_permits(1);
    ask(&mut page, "q1", "And ice?").await;
    until(&mut page, of("pet_said", "q1")).await;
    let store = ca_session::Store::open(&data.join("sessions.db")).expect("the store");
    assert_eq!(store.summary(&id).expect("there").turns, 2, "the same talk, not another");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reminder_is_kept_once_its_time_was_shown_and_told_when_it_comes() {
    let (model, home) = (Model::start().await, home(json!({})));
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    ask(&mut page, "q1", "remind me in 20 minutes to look at the build").await;
    let rows = until(&mut page, of("pet_rows", "q1")).await.pop().expect("rows");
    let one = &rows["rows"][0]["remind"];
    assert_eq!(one["text"], "look at the build", "{rows}");
    let file = home.path().join("data").join("reminders.json");
    assert!(!file.exists(), "nothing is kept before the person said so");
    let away = one["at"].as_i64().expect("a time") - chrono::Utc::now().timestamp_millis();
    assert!((18 * 60_000..=20 * 60_000).contains(&away), "{away}");
    say(&mut page, json!({"type": "pet_remind", "key": "q1", "text": one["text"], "at": one["at"]})).await;
    let kept = until(&mut page, of("pet_rows", "q1")).await.pop().expect("kept");
    assert!(kept["title"].as_str().is_some_and(|t| t.starts_with("Kept. look at the build")), "{kept}");
    // Another, due in a moment: it is told while the first goes on waiting. Kept again where the machine stood still
    // so long that its time had passed when it came to be kept.
    let told = loop {
        let at = chrono::Utc::now().timestamp_millis() + 3_000;
        say(&mut page, json!({"type": "pet_remind", "key": "q2", "text": "tea", "at": at})).await;
        let mut seen = until(&mut page, |m| of("pet_rows", "q2")(m) || m["type"] == "pet_reminder").await;
        let last = seen.pop().expect("an answer");
        if last["type"] == "pet_reminder" {
            break last;
        }
        if last["title"].as_str().is_some_and(|t| t.starts_with("Kept.")) {
            break until(&mut page, |m| m["type"] == "pet_reminder").await.pop().expect("told");
        }
    };
    assert_eq!(told["text"], "tea", "{told}");
    let left: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect("kept")).expect("json");
    assert_eq!((left.as_array().map(Vec::len), &left[0]["text"]), (Some(1), &json!("look at the build")));
    assert_eq!(model.asked(), 0, "a model never has part in it");
}

/// Another window kept it and was closed: this one, which had seen that none waits, tells it once the person is at its box.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reminder_that_another_program_kept_is_told_once_the_person_goes_to_the_box() {
    let (model, home) = (Model::start().await, home(json!({})));
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    // It has started, and knows of none.
    say(&mut page, json!({"type": "pet_history"})).await;
    let h = until(&mut page, |m| m["type"] == "pet_history").await.pop().expect("history");
    assert_eq!(h["reminders"], json!([]), "{h}");
    let now = chrono::Utc::now().timestamp_millis();
    let kept = json!([{"id": "r1-9", "text": "from the other window", "at": now, "made": now - 60_000}]);
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    std::fs::write(data.join("reminders.json"), kept.to_string()).expect("kept");
    say(&mut page, json!({"type": "pet_history"})).await;
    let told = until(&mut page, |m| m["type"] == "pet_reminder").await.pop().expect("told");
    assert_eq!((&told["id"], &told["text"]), (&json!("r1-9"), &json!("from the other window")), "{told}");
    assert_eq!(model.asked(), 0);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_of_the_person_s_sees_a_quick_question_first() {
    let command = "grep -q hush && { echo 'not that' >&2; exit 2; } || exit 0";
    let hooks = json!({"hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": command}]}]}});
    let (model, home) = (Model::start().await, home(hooks));
    let folder = tempfile::tempdir().expect("folder");
    let (_ide, mut page) = ide(home.path(), folder.path(), &model.url).await;
    ask(&mut page, "q1", "hush now").await;
    let no = until(&mut page, of("pet_said", "q1")).await.pop().expect("said");
    assert!(no["error"].as_str().is_some_and(|e| e.contains("not that")), "{no}");
    assert!(model.quick().is_empty());
    model.go.add_permits(1);
    ask(&mut page, "q2", "Is water wet?").await;
    until(&mut page, of("pet_said", "q2")).await;
}
