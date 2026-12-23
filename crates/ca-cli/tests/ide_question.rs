//! The agent's own questions (`ask_person`) against the program as people run it: asked of every face, told again to
//! one that comes while it waits, settled by the first answer, let go when the turn stops or a goal is gone on with, and not
//! offered where nobody can answer.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A home whose settings keep Arena's tools and the chat's sync out of it, with `more` settings.
fn home(more: Value) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                              "tools.sandbox": "off"});
    settings.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

/// The program on a home and a gateway, with nothing of this machine's own.
fn program(home: &Path, gateway: &str) -> Command {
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

/// The IDE started on a folder, and its address (with the run's key).
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
    let mut child = program(home, gateway)
        .args(["ide", "--no-open", "-C"])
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
    (child, url)
}

/// A page connected to the IDE at `url`.
async fn page(url: &str) -> Page {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    page
}

/// The messages up to the one waited for, that one last.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .unwrap_or_else(|_| panic!("in time, after {seen:#?}"))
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

/// A model that asks the person when it is told "ask", and says "Done." after anything else. It keeps every request.
struct Model(Arc<Mutex<Vec<Value>>>);

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let mut all = self.0.lock().expect("lock");
        let event = if last["role"] == "user" && last["content"].as_str().is_some_and(|t| t.trim().ends_with("ask")) {
            let args = json!({"questions": [
                {"header": "Store", "question": "Which store?", "options": [{"label": "SQLite"}, {"label": "Postgres"}]}
            ]});
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("q{}", all.len()), "function":
                   {"name": "ask_person", "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        };
        all.push(body);
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn model() -> (MockServer, Arc<Mutex<Vec<Value>>>) {
    let (gw, seen) = (MockServer::start().await, Arc::new(Mutex::new(Vec::new())));
    Mock::given(path("/v1/chat/completions")).respond_with(Model(seen.clone())).mount(&gw).await;
    (gw, seen)
}

/// The last result the model was given.
fn told(seen: &Arc<Mutex<Vec<Value>>>) -> String {
    let all = seen.lock().expect("lock");
    let messages = all.last().and_then(|b| b["messages"].as_array()).cloned().unwrap_or_default();
    let last = messages.iter().rev().find(|m| m["role"] == "tool").cloned().unwrap_or_default();
    last["content"].as_str().unwrap_or_default().to_string()
}

/// Whether the first request only lists it, for `load_tools` to load by name.
fn listed(seen: &Arc<Mutex<Vec<Value>>>) -> bool {
    let all = seen.lock().expect("lock");
    let tools = all.first().expect("a request")["tools"].as_array().cloned().unwrap_or_default();
    tools.iter().any(|t| t["function"]["name"] == "load_tools" && t.to_string().contains("ask_person"))
}

fn offered(seen: &Arc<Mutex<Vec<Value>>>) -> bool {
    let all = seen.lock().expect("lock");
    let body = all.first().expect("a request");
    body["tools"].as_array().expect("tools").iter().any(|t| t["function"]["name"] == "ask_person")
}

fn is(kind: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["type"] == kind
}

#[tokio::test]
async fn a_question_is_asked_of_every_face_told_to_one_that_comes_and_the_first_answer_decides() {
    let (gw, seen) = model().await;
    let (home, folder) = (home(json!({})), tempfile::tempdir().expect("folder"));
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut one = page(&url).await;
    until(&mut one, is("state")).await;
    // In plan mode too: it changes nothing.
    say(&mut one, json!({"type": "mode", "mode": "plan"})).await;
    until(&mut one, |v| v["type"] == "status" && v["mode"] == "plan").await;
    say(&mut one, json!({"type": "send", "text": "ask"})).await;
    let q = until(&mut one, is("question")).await.pop().expect("question");
    assert_eq!(
        q["questions"],
        json!([{"header": "Store", "question": "Which store?", "multi": false,
                "options": [{"label": "SQLite"}, {"label": "Postgres"}]}])
    );

    // A face that comes while it waits is told of it, after the thread.
    let mut two = page(&url).await;
    let shown = until(&mut two, is("question")).await;
    let again = shown.last().expect("question");
    assert_eq!((&again["id"], &again["replay"]), (&q["id"], &json!(true)), "{again}");
    assert!(shown.iter().any(|v| v["type"] == "state" && v["running"] == true));

    // The second answers first: both are told, and the first's late answer changes nothing.
    // The person takes a moment, far longer than the call's own work (each result is flushed to the disk).
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    say(
        &mut two,
        json!({"type": "question_answer", "id": q["id"], "answers": [{"picked": ["Postgres"], "text": "14 or later"}]}),
    )
    .await;
    let closed =
        json!({"type": "question_closed", "id": q["id"], "answers": [{"picked": ["Postgres"], "text": "14 or later"}]});
    assert_eq!(until(&mut two, is("question_closed")).await.pop(), Some(closed.clone()));
    say(&mut one, json!({"type": "question_answer", "id": q["id"], "skipped": true})).await;
    let rest = until(&mut one, is("turn_end")).await;
    assert_eq!(rest.iter().filter(|v| v["type"] == "question_closed").collect::<Vec<_>>(), [&closed]);
    let end = rest.last().expect("end");
    let (wait, tools) = (end["usage"]["wait_ms"].as_u64(), end["usage"]["tools_ms"].as_u64());
    assert!(wait >= Some(3000) && wait > tools, "the wait is the person's: {end}");
    assert_eq!(told(&seen), "The person answered.\nQ: Which store?\nA: Postgres; in their own words: 14 or later");

    // Skipped.
    say(&mut one, json!({"type": "send", "text": "ask"})).await;
    let q = until(&mut one, is("question")).await.pop().expect("question");
    say(&mut one, json!({"type": "question_answer", "id": q["id"], "skipped": true})).await;
    let closed = until(&mut one, is("question_closed")).await.pop();
    assert_eq!(closed, Some(json!({"type": "question_closed", "id": q["id"], "skipped": true})));
    until(&mut one, is("turn_end")).await;
    assert_eq!(told(&seen), "The person skipped it: choose what fits best and say what you assumed.");
}

#[tokio::test]
async fn a_question_is_let_go_when_the_turn_stops_and_when_a_goal_is_gone_on_with() {
    let (gw, seen) = model().await;
    let (home, folder) = (home(json!({})), tempfile::tempdir().expect("folder"));
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut face = page(&url).await;
    let face = &mut face;
    until(face, is("state")).await;
    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    say(face, json!({"type": "stop"})).await;
    let closed = until(face, is("question_closed")).await.pop();
    assert_eq!(closed, Some(json!({"type": "question_closed", "id": q["id"], "why": "the turn ended"})));
    until(face, is("turn_end")).await;

    // A goal set and paused: the agent asks as ever, until the goal is gone on with.
    say(face, json!({"type": "goal_set", "text": "the notes are kept", "check": null})).await;
    until(face, is("goal_set")).await;
    say(face, json!({"type": "goal_pause"})).await;
    until(face, is("goal_pause")).await;
    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    say(face, json!({"type": "goal_resume"})).await;
    let closed = until(face, is("question_closed")).await.pop().expect("closed");
    assert_eq!(closed["id"], q["id"]);
    assert!(closed["why"].as_str().is_some_and(|w| w.contains("a goal")), "{closed}");
    // The model's next words: it was told by then.
    until(face, is("text")).await;
    assert!(seen.lock().expect("lock").iter().any(|b| b.to_string().contains("A goal is being worked on")));
}

#[tokio::test]
async fn a_goal_set_while_a_question_waits_takes_it_back_so_that_the_goal_begins() {
    let (gw, _seen) = model().await;
    let (home, folder) = (home(json!({})), tempfile::tempdir().expect("folder"));
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut face = page(&url).await;
    let face = &mut face;
    until(face, is("state")).await;
    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    // One that is no goal leaves the question as it is: the next thing closed is closed by the answer.
    say(face, json!({"type": "goal_set", "text": " "})).await;
    say(face, json!({"type": "question_answer", "id": q["id"], "answers": [{"picked": ["SQLite"]}]})).await;
    let closed = until(face, is("question_closed")).await.pop().expect("closed");
    assert_eq!(closed["answers"], json!([{"picked": ["SQLite"]}]), "{closed}");
    until(face, is("turn_end")).await;

    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    say(face, json!({"type": "goal_set", "text": "the notes are kept", "check": null})).await;
    let closed = until(face, is("question_closed")).await.pop().expect("closed");
    assert_eq!(closed["id"], q["id"]);
    assert!(closed["why"].as_str().is_some_and(|w| w.contains("a goal")), "{closed}");
    let said = until(face, |v| v["type"] == "goal_set").await;
    let result = said.iter().find(|v| v["type"] == "tool_end").expect("the call's end");
    assert!(result["text"].as_str().is_some_and(|t| t.starts_with("A goal")), "{result}");
    assert!(said.last().is_some_and(|v| v["said"].is_string()), "{said:?}");
}

#[tokio::test]
async fn it_is_offered_only_where_a_person_can_answer_and_the_setting_allows_it() {
    // A small window is not sent it whole.
    for (more, whole, by_name) in [
        (json!({}), true, false),
        (json!({"agent.questions": false}), false, false),
        (json!({"agent.context": 16_384}), false, true),
    ] {
        let (gw, seen) = model().await;
        let (home, folder) = (home(more), tempfile::tempdir().expect("folder"));
        let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
        let mut face = page(&url).await;
        until(&mut face, is("state")).await;
        say(&mut face, json!({"type": "send", "text": "hello"})).await;
        until(&mut face, is("turn_end")).await;
        assert_eq!((offered(&seen), listed(&seen)), (whole, by_name));
    }
    let (gw, seen) = model().await;
    let (home, folder) = (home(json!({})), tempfile::tempdir().expect("folder"));
    let run = program(home.path(), &gw.uri()).args(["-p", "hello", "-C"]).arg(folder.path()).output();
    let out = run.expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!offered(&seen), "nobody can answer a -p run");
}

/// What a push server here was sent.
async fn pushed(s: &MockServer, most: usize) -> Vec<String> {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let got = s.received_requests().await.expect("kept");
        if got.len() >= most {
            return got.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect();
        }
        assert!(std::time::Instant::now() < end, "waited too long: {} came", got.len());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_person_who_is_not_at_the_window_is_pushed_that_it_waits_and_that_it_ended() {
    let (gw, _seen) = model().await;
    let push = MockServer::start().await;
    Mock::given(path("/s3cret-topic")).respond_with(ResponseTemplate::new(200)).mount(&push).await;
    let home = home(json!({"notify.afterSeconds": 0, "notify.push": {
        "url": format!("{}/s3cret-topic", push.uri()), "privateHost": "127.0.0.1"}}));
    let folder = tempfile::tempdir().expect("folder");
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut face = page(&url).await;
    let face = &mut face;
    let mut heard = until(face, is("state")).await;
    say(face, json!({"type": "settings"})).await;
    heard.extend(until(face, is("settings")).await);

    // They are at it: a whole turn with a question, and nothing is pushed.
    say(face, json!({"type": "in_front", "front": true})).await;
    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    say(face, json!({"type": "question_answer", "id": q["id"], "skipped": true})).await;
    heard.extend(until(face, is("turn_end")).await);

    // They go: the next question is pushed while it waits, and the end once it is over.
    say(face, json!({"type": "in_front", "front": false})).await;
    say(face, json!({"type": "send", "text": "ask"})).await;
    let q = until(face, is("question")).await.pop().expect("question");
    let first = pushed(&push, 1).await;
    assert!(first.len() == 1 && first[0].starts_with("Waits for you: "), "{first:?}");
    say(face, json!({"type": "question_answer", "id": q["id"], "answers": [{"picked": ["SQLite"]}]})).await;
    heard.extend(until(face, is("turn_end")).await);
    let all = pushed(&push, 2).await;
    assert!(all.len() == 2 && all[1].starts_with("Done: "), "{all:?}");
    let name = folder.path().file_name().expect("name").to_string_lossy().into_owned();
    for said in &all {
        assert!(said.contains(&name) && !said.contains("SQLite") && !said.contains("store"), "{said}");
        assert!(!said.contains('/') && !said.contains('\\'), "no path: {said}");
    }
    let heard = json!(heard).to_string();
    assert!(heard.contains("notify.afterSeconds") && !heard.contains("s3cret-topic"), "no face is told the address");
}
