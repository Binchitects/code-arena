//! A step beyond its scope pauses, against the program as people run it: a background task of the person's in ask
//! mode that edits waits on its job's row with the question; yes lets that one edit land and the next call waits
//! again; an answer to a question already answered settles nothing; no ends the job as failed, with the reason; a
//! turn of the session that ends meanwhile settles nothing; a task stopped while it waits lets its question go; and
//! a loop's run in ask mode waits on the loop's row the same way, its row told as the driver has it now (the mode
//! changed meanwhile), and a no ends that run as failed; and a no to the first of two calls of one message ends the
//! run there, so the second does not run though the mode allows it.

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

/// The IDE started on a folder in ask mode, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "--mode", "ask", "-C"])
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
    let [v] = each(page, [&is as &dyn Fn(&Value) -> bool]).await;
    v
}

/// The next two messages that are the ones waited for, in whichever order they come: a reply, and what the change
/// it made leads to (a job's row as its run ends), are sent from different threads, so either may come first.
async fn both(page: &mut Page, a: impl Fn(&Value) -> bool, b: impl Fn(&Value) -> bool) -> (Value, Value) {
    let [x, y] = each(page, [&a as &dyn Fn(&Value) -> bool, &b]).await;
    (x, y)
}

/// The first message each of `are` waits for, in any order; the others are passed over.
async fn each<const N: usize>(page: &mut Page, are: [&dyn Fn(&Value) -> bool; N]) -> [Value; N] {
    let mut found: [Option<Value>; N] = std::array::from_fn(|_| None);
    // The last messages passed over, said when the ones waited for do not come.
    let mut seen: Vec<String> = vec![];
    while found.iter().any(Option::is_none) {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .unwrap_or_else(|_| panic!("in time; the last messages: {}", seen.join("\n")))
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            match (0..N).find(|&i| found[i].is_none() && are[i](&v)) {
                Some(i) => found[i] = Some(v),
                None => {
                    seen.push(t.chars().take(300).collect());
                    if seen.len() > 12 {
                        seen.remove(0);
                    }
                }
            }
        }
    }
    found.map(|v| v.unwrap_or(Value::Null))
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// The job `id` in a `jobs` message, when it has it.
fn job_in(v: &Value, id: &str) -> Option<Value> {
    (v["type"] == "jobs").then(|| v["items"].as_array()?.iter().find(|j| j["id"] == id).cloned()).flatten()
}

/// Job `id` in the jobs as the driver lists them once it reads `state`, asked for now. A list read before the change
/// that led here (as a question was let go) may come first, and is passed over.
async fn job(page: &mut Page, id: &str, state: &str) -> Value {
    say(page, json!({"type": "jobs"})).await;
    let v = until(page, |v| job_in(v, id).is_some_and(|j| j["state"] == state)).await;
    job_in(&v, id).unwrap_or(Value::Null)
}

/// Whether a message tells job `id` waiting, with a question that names `file`.
fn waiting<'a>(id: &'a str, file: &'a str) -> impl Fn(&Value) -> bool + 'a {
    move |v| {
        job_in(v, id)
            .is_some_and(|j| j["state"] == "waiting" && j["question"].as_str().is_some_and(|q| q.contains(file)))
    }
}

/// Job `id` told waiting, with a question that names `file`: its row.
async fn waits_on(page: &mut Page, id: &str, file: &str) -> Value {
    let v = until(page, waiting(id, file)).await;
    job_in(&v, id).unwrap_or(Value::Null)
}

/// Whether a message is the row of the person's task `own` once it reads `status`.
fn task_is<'a>(own: &'a str, status: &'a str) -> impl Fn(&Value) -> bool + 'a {
    move |v| v["type"] == "agent" && v["id"] == own && v["status"] == status
}

/// The number of the question job row `j` waits on.
fn ask_of(j: &Value) -> u64 {
    j["ask"].as_u64().unwrap_or_else(|| panic!("a question's number: {j}"))
}

async fn answer(page: &mut Page, id: &str, ask: u64, said: &str) -> Value {
    say(page, json!({"type": "job_answer", "id": id, "ask": ask, "answer": said})).await;
    until(page, |v| v["type"] == "job_answer" && v["id"] == id).await
}

/// An answer's reply, and the message `then` waits for that the answer leads to, whichever comes first.
async fn answer_then(page: &mut Page, id: &str, ask: u64, said: &str, then: impl Fn(&Value) -> bool) -> (Value, Value) {
    say(page, json!({"type": "job_answer", "id": id, "ask": ask, "answer": said})).await;
    both(page, |v| v["type"] == "job_answer" && v["id"] == id, then).await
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

/// A model whose task "write the notes" writes notes.txt, then more.txt, then reports; whose task "hold" writes
/// held.txt; whose loop "keep the log" writes log.txt, then log2.txt; whose task "run then write" runs a command and
/// writes after.txt in one message; and that says "Done." to anything else.
struct Model;

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let asked = last_persons(&body);
        let results = body["messages"].as_array().map_or(0, |m| m.iter().filter(|m| m["role"] == "tool").count());
        let stream = |event: Value| {
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
        };
        let writes = |file: &str| {
            let call = json!([{"index": 0, "id": format!("w-{file}"), "function": {"name": "write_file",
                "arguments": json!({"path": file, "content": "hi\n"}).to_string()}}]);
            stream(json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}))
        };
        if asked.contains("run then write") && results == 0 {
            let call = json!([
                {"index": 0, "id": "r-ran", "function": {"name": "run_shell",
                    "arguments": json!({"command": "touch ran.txt\ntrue"}).to_string()}},
                {"index": 1, "id": "w-after", "function": {"name": "write_file",
                    "arguments": json!({"path": "after.txt", "content": "hi\n"}).to_string()}}
            ]);
            return stream(json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}));
        }
        match (asked.contains("write the notes"), asked.contains("hold the file"), asked.contains("keep the log")) {
            (true, _, _) if results == 0 => writes("notes.txt"),
            (true, _, _) if results == 1 => writes("more.txt"),
            (_, true, _) if results == 0 => writes("held.txt"),
            (_, _, true) if results == 0 => writes("log.txt"),
            (_, _, true) if results == 1 => writes("log2.txt"),
            _ => stream(json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})),
        }
    }
}

/// The person's background task that may edit, started in `mode`: its job's id.
async fn task(page: &mut Page, prompt: &str, mode: &str) -> String {
    say(page, json!({"type": "agent_task_new", "prompt": prompt, "edits": true})).await;
    let started = until(page, |v| v["type"] == "agent_task_new").await;
    let id = started["id"].as_str().unwrap_or_else(|| panic!("started: {started}")).to_string();
    let row = until(page, |v| v["type"] == "agent" && v["id"] == id.as_str()).await;
    assert_eq!(row["mode"], mode, "{row}");
    id
}

#[tokio::test]
async fn a_task_in_ask_mode_waits_on_its_row_and_yes_lets_one_call_run_and_no_fails_it() {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    let session = state["session"].as_str().expect("session").to_string();

    let own = task(page, "write the notes", "ask").await;
    let id = format!("sub-agent:{session}/{own}");
    let j = waits_on(page, &id, "notes.txt").await;
    assert_eq!(j["question"], "Allow write_file to change this file? notes.txt", "{j}");
    assert_eq!(j["arguments"]["content"], "hi\n", "what the edit writes is beside its question: {j}");
    assert_eq!(j["change"], json!(["+hi"]), "and the lines it changes: {j}");
    let first = ask_of(&j);
    assert!(!root.join("notes.txt").exists(), "nothing lands before the answer");

    // A turn of the session begins and ends meanwhile: the task's question is not the turn's to settle.
    say(page, json!({"type": "send", "text": "hello"})).await;
    let ended = until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(ended["ok"], true, "{ended}");
    let j = job(page, &id, "waiting").await;
    assert_eq!(
        (&j["state"], &j["question"]),
        (&json!("waiting"), &json!("Allow write_file to change this file? notes.txt"))
    );

    // An answer here has no "always", and names the question it answers.
    let refused = answer(page, &id, first, "always").await;
    assert_eq!(refused["error"], "Answer yes or no.", "{refused}");
    say(page, json!({"type": "job_answer", "id": id, "answer": "yes"})).await;
    let unnamed = until(page, |v| v["type"] == "job_answer" && v["id"] == id.as_str()).await;
    assert!(unnamed["error"].is_string(), "{unnamed}");

    // Yes: that edit lands, and the next call waits again.
    let (yes, j) = answer_then(page, &id, first, "yes", waiting(&id, "more.txt")).await;
    assert_eq!(yes["text"], "Allowed once: Allow write_file to change this file? notes.txt", "{yes}");
    let j = job_in(&j, &id).unwrap_or(Value::Null);
    assert_eq!(std::fs::read_to_string(root.join("notes.txt")).expect("landed"), "hi\n");
    assert!(!root.join("more.txt").exists(), "a yes allows one call only");
    let second = ask_of(&j);
    assert_ne!(second, first, "{j}");

    // The same yes again (a second click, another face): it answered its own question, not this one.
    let again = answer(page, &id, first, "yes").await;
    assert_eq!(again["error"], "That question was answered: the job waits on another now.", "{again}");
    let j = job(page, &id, "waiting").await;
    assert_eq!((&j["state"], ask_of(&j)), (&json!("waiting"), second), "{j}");
    assert!(!root.join("more.txt").exists(), "a late yes allows nothing");

    // No: the job fails with the reason, and the call does not run.
    let (no, failed) = answer_then(page, &id, second, "no", task_is(&own, "failed")).await;
    assert_eq!(
        no["text"], "Not allowed: Allow write_file to change this file? more.txt. Its run ends there, as failed.",
        "{no}"
    );
    assert_eq!(failed["now"], "", "{failed}");
    let j = job(page, &id, "failed").await;
    assert_eq!(j["state"], "failed", "{j}");
    assert_eq!(j["question"], Value::Null, "{j}");
    assert_eq!(j["result"], "You did not allow it: Allow write_file to change this file? more.txt", "{j}");
    assert!(!root.join("more.txt").exists());
    let late = answer(page, &id, second, "yes").await;
    assert_eq!(late["error"], "That job waits for no answer.", "{late}");

    // Stopped while it waits: it is stopped, and its question goes with it.
    let own = task(page, "hold the file", "ask").await;
    let id = format!("sub-agent:{session}/{own}");
    let held = ask_of(&waits_on(page, &id, "held.txt").await);
    say(page, json!({"type": "job_stop", "id": id})).await;
    let (stopped, _) =
        both(page, |v| v["type"] == "job_stop" && v["id"] == id.as_str(), task_is(&own, "stopped")).await;
    assert_eq!(stopped["error"], Value::Null, "{stopped}");
    let j = job(page, &id, "stopped").await;
    assert_eq!((&j["state"], &j["question"]), (&json!("stopped"), &Value::Null), "{j}");
    assert!(!root.join("held.txt").exists());
    let late = answer(page, &id, held, "yes").await;
    assert_eq!(late["error"], "That job waits for no answer.", "{late}");

    // A loop that edits, in ask mode: its run's edit waits on the loop's row, yes lets it land and the next waits.
    say(page, json!({"type": "loop_add", "every": "1h", "prompt": "keep the log", "edits": true})).await;
    let added = until(page, |v| v["type"] == "loop_add").await;
    let n = added["id"].as_u64().unwrap_or_else(|| panic!("added: {added}"));
    let id = format!("loop:{n}");
    let j = waits_on(page, &id, "log.txt").await;
    assert_eq!(j["question"], "Allow write_file to change this file? log.txt", "{j}");
    assert_eq!(j["scope"]["mode"], "ask", "{j}");
    assert!(!root.join("log.txt").exists(), "nothing lands before the answer");
    // The session's mode changes while the run waits: the rows told from here on say so, as a list asked for does
    // (its next run works in it), not as the session was when the loop began.
    say(page, json!({"type": "mode", "mode": "auto-edit"})).await;
    until(page, |v| v["type"] == "status" && v["mode"] == "auto-edit").await;
    // Its run began in ask mode, so the next edit asks too.
    let (yes, j) = answer_then(page, &id, ask_of(&j), "yes", waiting(&id, "log2.txt")).await;
    assert_eq!(yes["text"], "Allowed once: Allow write_file to change this file? log.txt", "{yes}");
    let j = job_in(&j, &id).unwrap_or(Value::Null);
    assert_eq!(j["scope"]["mode"], "auto-edit", "told as the driver has it now: {j}");
    assert_eq!(std::fs::read_to_string(root.join("log.txt")).expect("landed"), "hi\n");
    // The row is told the run failed once it is counted, with no question left on it.
    let (no, j) = answer_then(page, &id, ask_of(&j), "no", |v| {
        job_in(v, &id).is_some_and(|j| j["result"].as_str().is_some_and(|r| r.contains("the last failed")))
    })
    .await;
    assert_eq!(
        no["text"], "Not allowed: Allow write_file to change this file? log2.txt. Its run ends there, as failed.",
        "{no}"
    );
    let j = job_in(&j, &id).unwrap_or(Value::Null);
    assert_eq!((&j["state"], &j["question"], &j["ask"]), (&json!("running"), &Value::Null, &Value::Null), "{j}");
    assert!(!root.join("log2.txt").exists());

    // Auto-edit: a message of two calls, a command (which asks) and then an edit (which the mode allows). No to the
    // command ends the run at it: the edit after it does not land.
    let own = task(page, "run then write", "auto-edit").await;
    let id = format!("sub-agent:{session}/{own}");
    // Its row's `now` is one line, as every `now` is; the job's question has the command whole.
    let (row, j) = both(
        page,
        |v| {
            v["type"] == "agent" && v["id"] == own.as_str() && v["now"].as_str().is_some_and(|n| n.starts_with("Waits"))
        },
        waiting(&id, "touch ran.txt\ntrue"),
    )
    .await;
    let now = row["now"].as_str().unwrap_or("");
    assert!(!now.contains('\n') && now.chars().count() <= 120 && now.contains("touch ran.txt"), "{row}");
    let j = job_in(&j, &id).unwrap_or(Value::Null);
    say(page, json!({"type": "job_answer", "id": id, "ask": ask_of(&j), "answer": "no"})).await;
    // The reply, the task's row as it fails and the jobs list told as it ends, in whichever order they come.
    let [_, _, j] = each(
        page,
        [&|v: &Value| v["type"] == "job_answer" && v["id"] == id.as_str(), &task_is(&own, "failed"), &|v: &Value| {
            job_in(v, &id).is_some_and(|j| j["state"] == "failed")
        }],
    )
    .await;
    let j = job_in(&j, &id).unwrap_or(Value::Null);
    assert_eq!(j["question"], Value::Null, "{j}");
    assert!(!root.join("ran.txt").exists(), "the command said no to did not run");
    assert!(!root.join("after.txt").exists(), "nothing after the no runs");
}
