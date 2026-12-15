//! Several faces on one IDE, against the program as people run it: the state a face asks for (when it connects,
//! or when it fell behind) is sent to that face alone, with the turn so far when one runs, and the faces that have
//! theirs are not made to draw their thread again.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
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

/// A home whose settings keep Arena's tools and the chat's sync out of it, and a folder it trusts.
fn home_and_folder() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    (home, folder)
}

/// The IDE started on a folder, and its address (with the run's key).
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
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

fn kinds(seen: &[Value]) -> Vec<&str> {
    seen.iter().filter_map(|v| v["type"].as_str()).collect()
}

/// A gateway whose model lists one model and takes its time to answer (the turn runs meanwhile).
async fn gateway() -> MockServer {
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    let answer = format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"delta": {"content": "Done."}}]}));
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(answer)
                .set_delay(Duration::from_secs(60)),
        )
        .mount(&gw)
        .await;
    gw
}

#[tokio::test]
async fn the_state_a_face_asks_for_is_sent_to_it_alone_whether_a_turn_runs_or_not() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut a = page(&url).await;
    until(&mut a, |v| v["type"] == "state").await;
    until(&mut a, |v| v["type"] == "tasks").await;

    // A second page connects: it is sent the state, and the first is not sent it again. The first's own ask,
    // answered to every face, comes after what was sent for the second's hello: none of that is a state.
    let mut b = page(&url).await;
    let got = until(&mut b, |v| v["type"] == "state").await;
    assert!(got.last().is_some_and(|s| s["running"] == false));
    say(&mut a, json!({"type": "job_output", "id": 0})).await;
    let seen = until(&mut a, |v| v["type"] == "job_output").await;
    assert!(!kinds(&seen).contains(&"state"), "the first page was sent another's state: {:?}", kinds(&seen));
    assert!(!kinds(&seen).contains(&"tasks"), "{:?}", kinds(&seen));

    // While a turn runs, a page that asks again gets the state with the turn so far (its question said again);
    // the other page goes on with what it has.
    say(&mut a, json!({"type": "send", "text": "hello there"})).await;
    until(&mut a, |v| v["type"] == "user").await;
    until(&mut b, |v| v["type"] == "user").await;
    say(&mut b, json!({"type": "state"})).await;
    let got = until(&mut b, |v| v["type"] == "user" && v["replay"] == true).await;
    let state = got.iter().find(|v| v["type"] == "state").expect("the state");
    assert_eq!(state["running"], true);
    say(&mut a, json!({"type": "job_output", "id": 0})).await;
    let seen = until(&mut a, |v| v["type"] == "job_output").await;
    assert!(!kinds(&seen).contains(&"state"), "{:?}", kinds(&seen));
    assert!(!seen.iter().any(|v| v["replay"] == true), "the turn was said again to the page that saw it: {seen:?}");
    say(&mut a, json!({"type": "stop"})).await;
    until(&mut a, |v| v["type"] == "turn_end").await;
}
