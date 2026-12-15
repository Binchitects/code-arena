//! Arena agents' runs started from the IDE, against the program as people run it and an Arena of wiremock's: the
//! driver follows each run it started, several at once, with no face asking for them: one that waits for its owner
//! reads waiting with what it waits on, one that ended reads so; a run's reply carries its page in Arena, where it
//! is stopped or answered (Arena has no route for either); and Arena is never asked to stop a run.

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder, signed in to `arena`, and a page connected to it.
async fn ide(home: &Path, folder: &Path, arena: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", arena)
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", "http://127.0.0.1:1")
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
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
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

fn job_in<'a>(v: &'a Value, id: &str) -> Option<&'a Value> {
    v["items"].as_array()?.iter().find(|j| j["id"] == id)
}

/// An agent of the person's whose run (`run`) answers `detail` when it is asked for.
async fn agent(s: &MockServer, id: &str, run: &str, detail: Value) {
    Mock::given(method("POST"))
        .and(path(format!("/api/code-arena/agents/{id}/run")))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({"id": run})))
        .mount(s)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/api/code-arena/agents/runs/{run}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(detail))
        .mount(s)
        .await;
}

#[tokio::test]
async fn the_driver_follows_each_arena_run_it_started_and_links_each_to_its_page_in_arena() {
    let arena = MockServer::start().await;
    agent(
        &arena,
        "a1",
        "r1",
        json!({"id": "r1", "workflowId": "a1", "workflow": "Mailer", "status": "waiting",
        "steps": [{"kind": "approval", "name": "Send it?", "status": "waiting"}]}),
    )
    .await;
    agent(
        &arena,
        "a2",
        "r2",
        json!({"id": "r2", "workflowId": "a2", "workflow": "Triage", "status": "done",
        "steps": [{"kind": "llm", "name": "Read", "status": "done", "output": "Nothing new."}]}),
    )
    .await;
    // A run Arena will not say how it goes: let go at once, and its row says so.
    Mock::given(method("POST"))
        .and(path("/api/code-arena/agents/a3/run"))
        .respond_with(ResponseTemplate::new(202).set_body_json(json!({"id": "r3"})))
        .mount(&arena)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/agents/runs/r3"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"status": 404, "error": "no such run"})))
        .mount(&arena)
        .await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let (_ide, mut page) = ide(home.path(), folder.path(), &arena.uri()).await;

    for (id, name) in [("a1", "Mailer"), ("a2", "Triage"), ("a3", "Lost")] {
        say(&mut page, json!({"type": "arena_agent_run", "id": id, "name": name, "text": ""})).await;
        let started = until(&mut page, |v| v["type"] == "arena_agent_run" && v["id"] == id).await;
        assert!(started["run"].is_string(), "{started}");
    }
    // Nothing asks for either run here: the driver follows both, and tells the jobs as each changes.
    let v = until(&mut page, |v| {
        v["type"] == "jobs"
            && job_in(v, "arena:r1").is_some_and(|j| j["state"] == "waiting")
            && job_in(v, "arena:r2").is_some_and(|j| j["state"] == "completed")
    })
    .await;
    let r1 = job_in(&v, "arena:r1").expect("r1");
    assert!(r1["question"].as_str().is_some_and(|q| q.contains("waits for its owner's approval in Arena")), "{r1}");
    assert_eq!(r1["ask"], Value::Null, "answered in Arena, not here");
    let r2 = job_in(&v, "arena:r2").expect("r2");
    assert!(r2["result"].as_str().is_some_and(|r| r.contains("Nothing new.")), "{r2}");
    // Asked for: its change may have been told before the list above.
    say(&mut page, json!({"type": "jobs"})).await;
    let v =
        until(&mut page, |v| v["type"] == "jobs" && job_in(v, "arena:r3").is_some_and(|j| j["state"] == "interrupted"))
            .await;
    let r3 = job_in(&v, "arena:r3").expect("r3");
    assert!(
        r3["result"]
            .as_str()
            .is_some_and(|r| r.starts_with("Arena would not say how it goes (") && r.ends_with("it may go on there.")),
        "{r3}"
    );

    // Its steps, with its page in Arena: there it is answered or stopped.
    say(&mut page, json!({"type": "arena_agent_run_get", "run": "r1"})).await;
    let got = until(&mut page, |v| v["type"] == "arena_agent_run_get" && v["run"] == "r1").await;
    assert_eq!(got["link"], format!("{}/studio/a1?run=r1", arena.uri()), "{got}");
    assert_eq!(got["waiting"], true);
    say(&mut page, json!({"type": "job_stop", "id": "arena:r1"})).await;
    let stop = until(&mut page, |v| v["type"] == "job_stop").await;
    assert!(stop["error"].as_str().is_some_and(|e| e.contains("goes on in Arena")), "{stop}");

    // Arena was asked for each run, and asked to stop none.
    let asked = arena.received_requests().await.expect("requests");
    for run in ["r1", "r2"] {
        assert!(asked.iter().any(|r| r.url.path() == format!("/api/code-arena/agents/runs/{run}")), "{run}");
    }
    assert!(!asked.iter().any(|r| r.url.path().contains("stop") || r.url.path().contains("approve")));
}
