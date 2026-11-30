//! The IDE's start against the program as people run it: the session is there before the gateway answers, from
//! the models kept the last time they were asked, and the models the gateway lists come after it.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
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
    let settings = json!({"mcp.arenaTools": false, "mcp.codeIntelTools": false, "arena.syncChats": false});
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

/// The IDE started on a folder (its model named, or none), and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str, model: Option<&str>) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_MODEL"] {
        c.env_remove(v);
    }
    if let Some(m) = model {
        c.env("ARENA_MODEL", m);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_GATEWAY_URL", gateway)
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
        let m = tokio::time::timeout(Duration::from_secs(20), page.next())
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

/// A gateway that takes connections and never answers (its port listens and nothing is read), as one past a
/// firewall or hanging is.
fn blackhole() -> (std::net::TcpListener, String) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let at = format!("http://{}", l.local_addr().expect("address"));
    (l, at)
}

fn models(v: &Value) -> Vec<&str> {
    v["models"].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

#[tokio::test]
async fn the_session_is_there_while_the_gateway_does_not_answer() {
    let (home, folder) = home_and_folder();
    let (_hole, gateway) = blackhole();
    let began = Instant::now();
    let (_child, mut page) = ide(home.path(), folder.path(), &gateway, Some("qwen")).await;
    let state = until(&mut page, |v| v["type"] == "state").await;
    // Asked first, the gateway's list would hold the session for its 30 s.
    let took = began.elapsed();
    assert!(took < Duration::from_secs(10), "the first state came {took:?} after the start");
    assert_eq!(state["model"], "qwen");
    assert_eq!(models(&state), ["qwen"]);
    assert_eq!(state["no_model"], false);
}

#[tokio::test]
async fn the_models_listed_come_after_the_session_and_the_next_start_begins_with_them() {
    let (home, folder) = home_and_folder();
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}, {"id": "other"}]})))
        .mount(&server)
        .await;
    let info = json!({"data": [{"model_name": "qwen", "model_info": {"max_input_tokens": 65536}}]});
    Mock::given(path("/v1/model/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(info))
        .mount(&server)
        .await;
    {
        // No model named: the first listed is the session's once the list comes, with its window, and the banner
        // goes.
        let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
        let page = &mut page;
        let state = until(page, |v| v["type"] == "state").await;
        if models(&state) != ["qwen", "other"] {
            let changed = until(page, |v| v["type"] == "settings_changed").await;
            assert_eq!(models(&changed), ["qwen", "other"]);
        }
        let now = if state["model"] != "qwen" { until(page, |v| v["type"] == "status").await } else { state };
        assert_eq!((&now["model"], &now["no_model"]), (&json!("qwen"), &json!(false)));
        assert_eq!(now["context"]["size"], 65536, "{now}");
    }
    let kept: Value =
        serde_json::from_str(&std::fs::read_to_string(home.path().join("data/account.json")).expect("kept"))
            .expect("json");
    assert!(!kept.to_string().contains("sk-test-only"), "no key is kept");

    // Started again with the gateway taking its time: the session begins with the models kept.
    server.reset().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(120)))
        .mount(&server)
        .await;
    let began = Instant::now();
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let state = until(&mut page, |v| v["type"] == "state").await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(10), "the first state came {took:?} after the start");
    assert_eq!(models(&state), ["qwen", "other"]);
    assert_eq!((&state["model"], &state["no_model"]), (&json!("qwen"), &json!(false)));
    assert_eq!(state["context"]["size"], 65536, "the window as the models kept describe it");
}
