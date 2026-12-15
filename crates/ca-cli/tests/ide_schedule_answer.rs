//! A schedule's run that could not ask, answered from its job's row, against the program as people run it: the run
//! in ask mode whose edit was refused reads waiting with the call it waits on and a question's number; yes takes it
//! up in a new run of the schedule, as the same session, with that one call allowed once (the edit lands), and the
//! run answered reads allowed; an answer given again starts nothing; no ends the run as failed, not allowed, and
//! nothing more of it runs.

#![cfg(unix)]

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// A model that answers one scripted event stream per request.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    /// Past its last answer it refuses every request, saying so: a run never goes on by itself.
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        let i = self.1.fetch_add(1, Ordering::SeqCst);
        match self.0.get(i) {
            Some(body) => ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": format!(
                "The test's script has no answer for request {} (it has {}).",
                i + 1,
                self.0.len()
            )}})),
        }
    }
}

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn says(text: &str) -> String {
    sse(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

fn writes(id: &str, file: &str) -> String {
    let args = json!({"path": file, "content": "hi\n"}).to_string();
    sse(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": "write_file",
                "arguments": args}}]}, "finish_reason": "tool_calls"}]}))
}

async fn gateway(answers: Vec<String>) -> MockServer {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Script(answers, AtomicUsize::new(0))).mount(&g).await;
    g
}

/// The schedule `notes`, in ask mode in `folder`: it writes x.txt.
fn add(home: &Path, folder: &Path) {
    let out = code_arena(home)
        .args(["schedule", "add", "notes", "--every", "2h", "--mode", "ask", "-C"])
        .arg(folder)
        .args(["write", "x.txt"])
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// The schedule's run records, oldest first.
fn runs(home: &Path) -> Vec<Value> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(home.join("config").join("schedules").join("notes"))
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
        .unwrap_or_default();
    files.sort();
    files.iter().map(|f| serde_json::from_str(&std::fs::read_to_string(f).expect("record")).expect("json")).collect()
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut child = code_arena(home)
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

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    let mut seen: Vec<String> = vec![];
    loop {
        let m = tokio::time::timeout(Duration::from_secs(60), page.next())
            .await
            .unwrap_or_else(|_| panic!("in time; the last messages: {}", seen.join("\n")))
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
            seen.push(t.chars().take(300).collect());
            if seen.len() > 12 {
                seen.remove(0);
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// Job `id` in a `jobs` message, when it has it.
fn job_in(v: &Value, id: &str) -> Option<Value> {
    (v["type"] == "jobs").then(|| v["items"].as_array()?.iter().find(|j| j["id"] == id).cloned()).flatten()
}

/// The schedule's run `id` among the jobs, asked for now, once it reads `state` (its record says so already: a list
/// read before it did may come first, and is passed over).
async fn job(page: &mut Page, id: &str, state: &str) -> Value {
    say(page, json!({"type": "jobs"})).await;
    let v = until(page, |v| job_in(v, id).is_some_and(|j| j["state"] == state)).await;
    job_in(&v, id).unwrap_or(Value::Null)
}

/// A run of the schedule, from the Automation view, to its end: its notice.
async fn run_now(page: &mut Page) -> Value {
    say(page, json!({"type": "schedule_run", "name": "notes"})).await;
    until(page, |v| v["type"] == "notice" && v["of"] == "schedule_run").await
}

async fn answer(page: &mut Page, id: &str, said: &str) -> Value {
    say(page, json!({"type": "job_answer", "id": id, "ask": 1, "answer": said})).await;
    until(page, |v| v["type"] == "job_answer" && v["id"] == id).await
}

/// The text of every request the model was sent.
async fn asked(g: &MockServer) -> Vec<String> {
    g.received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect()
}

#[tokio::test]
async fn a_waiting_schedule_allowed_from_its_row_goes_on_as_the_same_session_with_that_call_once() {
    let g = gateway(vec![
        writes("w1", "x.txt"),
        says("I could not write it."),
        writes("w2", "x.txt"),
        says("Wrote x.txt."),
    ])
    .await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path());
    let (_ide, mut page) = ide(home.path(), folder.path(), &g.uri()).await;

    let said = run_now(&mut page).await;
    assert_eq!(said["error"], true, "it waits: {said}");
    let first = runs(home.path()).remove(0);
    let id = format!("schedule:notes/{}", first["id"].as_str().expect("id"));
    let row = job(&mut page, &id, "waiting").await;
    assert_eq!(row["ask"], 1, "answered here: {row}");
    assert!(row["question"].as_str().is_some_and(|q| q.contains("write_file x.txt")), "{row}");
    assert!(!folder.path().join("x.txt").exists());

    let yes = answer(&mut page, &id, "yes").await;
    assert!(yes["text"].as_str().is_some_and(|t| t.starts_with("Allowed once: write_file x.txt.")), "{yes}");
    let ended = until(&mut page, |v| v["type"] == "notice" && v["of"] == "schedule_run").await;
    assert!(ended["text"].as_str().is_some_and(|t| t.starts_with("notes ran: ok")), "{ended}");
    assert_eq!(std::fs::read_to_string(folder.path().join("x.txt")).expect("written"), "hi\n");

    let all = runs(home.path());
    assert_eq!(all.len(), 2, "{all:?}");
    let (answered, again) = (&all[0], &all[1]);
    assert_eq!(answered["outcome"], json!({"state": "allowed"}), "{answered}");
    assert_eq!((&answered["taken_up"], &again["taken_up"]), (&again["id"], &answered["id"]));
    assert_eq!(again["session"], answered["session"], "the same session");
    assert_eq!(again["mode"], "ask", "in the mode it ran in");
    let row = job(&mut page, &id, "completed").await;
    assert!(row["result"].as_str().is_some_and(|r| r.starts_with("allowed once")), "{row}");

    // The run taken up was told what it may do, after what its session said before.
    let sent = asked(&g).await;
    assert_eq!(sent.len(), 4, "two requests a run");
    assert!(sent[2].contains("the person allows this call once") && sent[2].contains("I could not write it."));

    // Answered again: nothing more runs.
    let twice = answer(&mut page, &id, "yes").await;
    assert!(twice["error"].as_str().is_some_and(|e| e.contains("waits for no decision now")), "{twice}");
    assert_eq!(runs(home.path()).len(), 2);
    assert_eq!(asked(&g).await.len(), 4);
}

#[tokio::test]
async fn a_waiting_schedule_denied_from_its_row_fails_and_runs_no_more() {
    let g = gateway(vec![writes("w1", "x.txt"), says("I could not write it.")]).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path());
    let (_ide, mut page) = ide(home.path(), folder.path(), &g.uri()).await;
    run_now(&mut page).await;
    let id = format!("schedule:notes/{}", runs(home.path())[0]["id"].as_str().expect("id"));
    job(&mut page, &id, "waiting").await;

    // A question's number the row did not give settles nothing.
    say(&mut page, json!({"type": "job_answer", "id": id, "ask": 7, "answer": "no"})).await;
    let wrong = until(&mut page, |v| v["type"] == "job_answer" && v["id"] == id.as_str()).await;
    assert!(wrong["error"].is_string(), "{wrong}");

    let no = answer(&mut page, &id, "no").await;
    assert!(no["text"].as_str().is_some_and(|t| t.starts_with("Not allowed: write_file x.txt.")), "{no}");
    let row = job(&mut page, &id, "failed").await;
    assert_eq!(row["result"], "You did not allow it: write_file x.txt", "{row}");
    assert_eq!(row["question"], Value::Null);
    let all = runs(home.path());
    assert_eq!((all.len(), &all[0]["outcome"]), (1, &json!({"state": "denied"})), "{all:?}");
    assert!(!folder.path().join("x.txt").exists());
    assert_eq!(asked(&g).await.len(), 2, "nothing more of it ran");
    let again = answer(&mut page, &id, "yes").await;
    assert!(again["error"].is_string(), "{again}");
    assert_eq!(runs(home.path()).len(), 1);
}

#[tokio::test]
async fn a_waiting_schedule_whose_session_is_open_here_is_not_allowed_till_another_is() {
    let g = gateway(vec![writes("w1", "x.txt"), says("I could not write it.")]).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    add(home.path(), folder.path());
    let (_ide, mut page) = ide(home.path(), folder.path(), &g.uri()).await;
    run_now(&mut page).await;
    let first = runs(home.path()).remove(0);
    let session = first["session"].as_str().expect("its session").to_string();
    let id = format!("schedule:notes/{}", first["id"].as_str().expect("id"));
    job(&mut page, &id, "waiting").await;

    // The run's session opened here, to read what it did: the driver works in it now.
    say(&mut page, json!({"type": "session_resume", "id": session})).await;
    until(&mut page, |v| v["type"] == "state" && v["session"] == session.as_str()).await;
    let yes = answer(&mut page, &id, "yes").await;
    assert_eq!(yes["error"], "That run's session is open here: open another session, then allow it.", "{yes}");
    let all = runs(home.path());
    assert_eq!((all.len(), &all[0]["outcome"]), (1, &json!({"state": "waiting"})), "no run began: {all:?}");
    assert_eq!(asked(&g).await.len(), 2);

    // A run the schedule never had is not answered.
    let none = answer(&mut page, "schedule:notes/../../x", "yes").await;
    assert_eq!(none["error"], "That run of notes is not kept any more.", "{none}");
}
