//! The IDE's start against the program as people run it: the session is there before the gateway answers, from
//! the models kept the last time they were asked, and the models the gateway lists come after it.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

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
    // No update check: its notice, when it comes first, would be read as the one a test waits for.
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "update.check": false});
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
    ide_on(home, folder, "https://arena.example", gateway, model).await
}

async fn ide_on(home: &Path, folder: &Path, arena: &str, gateway: &str, model: Option<&str>) -> (Kill, Page) {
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
        .env("ARENA_URL", arena)
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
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

/// Arena's gateway listing qwen, described with a window of 65,536, and answering any chat at once.
async fn gateway_with_qwen() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&server)
        .await;
    let info = json!({"data": [{"model_name": "qwen", "model_info": {"max_input_tokens": 65536}}]});
    Mock::given(path("/v1/model/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(info))
        .mount(&server)
        .await;
    let done = json!({"choices": [{"delta": {"content": "Nothing to do."}, "finish_reason": "stop"}]});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {done}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    server
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::Text(m.to_string().into())).await.expect("sent");
}

#[tokio::test]
async fn a_background_task_begun_before_any_message_asks_the_model_chosen_once_the_models_came() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    if state["model"] != "qwen" {
        until(page, |v| v["type"] == "status" && v["model"] == "qwen").await;
    }
    say(page, json!({"type": "agent_task_new", "prompt": "Look at the folder.", "edits": false})).await;
    until(page, |v| v["type"] == "agent" && (v["status"] == "done" || v["status"] == "failed")).await;
    let asked: Vec<Value> = server
        .received_requests()
        .await
        .expect("recorded")
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .filter_map(|r| serde_json::from_slice::<Value>(&r.body).ok())
        .map(|b| b["model"].clone())
        .collect();
    assert!(!asked.is_empty(), "the task asked the gateway");
    assert!(asked.iter().all(|m| m == "qwen"), "the task asked {asked:?}");
}

#[tokio::test]
async fn a_new_session_after_a_provider_is_added_has_its_models_window() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let provider = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "m1"}]})))
        .mount(&provider)
        .await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), Some("qwen")).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    if state["context"]["size"] != 65536 {
        until(page, |v| v["type"] == "status" && v["context"]["size"] == 65536).await;
    }
    let add = json!({"type": "provider_add", "name": "local", "kind": "openai", "url": provider.uri(),
                     "api_key": "sk-local-test"});
    say(page, add).await;
    let added = until(page, |v| v["type"] == "provider_added").await;
    assert_eq!(added["ok"], true, "{added}");
    say(page, json!({"type": "session_new"})).await;
    let new = until(page, |v| v["type"] == "state").await;
    assert_eq!(new["model"], "qwen");
    assert_eq!(new["context"]["size"], 65536, "the window as the gateway describes the model: {}", new["context"]);
    let kept = std::fs::read_to_string(home.path().join("data/account.json")).expect("kept");
    assert!(kept.contains("local:m1"), "the models kept are those with the provider: {kept}");
    assert!(!kept.contains("sk-local-test"), "no key is kept");
}

#[tokio::test]
async fn a_model_taken_from_the_models_kept_that_the_gateway_no_longer_lists_is_replaced_by_one_it_does() {
    let (home, folder) = home_and_folder();
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "old"}, {"id": "qwen"}]})))
        .mount(&server)
        .await;
    {
        let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
        let state = until(&mut page, |v| v["type"] == "state").await;
        if state["model"] != "old" {
            until(&mut page, |v| v["type"] == "status" && v["model"] == "old").await;
        }
    }
    // The admins took "old" away: the next start begins on it, as kept, and moves to one the gateway lists.
    server.reset().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&server)
        .await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let state = until(&mut page, |v| v["type"] == "state").await;
    if state["model"] != "qwen" {
        assert_eq!(state["model"], "old");
        let now = until(&mut page, |v| v["type"] == "status" && v["model"] == "qwen").await;
        assert_eq!(now["no_model"], false);
    }
}

#[tokio::test]
async fn a_session_begun_with_no_models_kept_asks_the_gateway_again() {
    let (home, folder) = home_and_folder();
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(120)))
        .mount(&server)
        .await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    assert_eq!(state["no_model"], true);
    // The gateway answers now; a new session asks it again rather than waiting for the next start.
    server.reset().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&server)
        .await;
    say(page, json!({"type": "session_new"})).await;
    let now = until(page, |v| (v["type"] == "status" || v["type"] == "state") && v["model"] == "qwen").await;
    assert_eq!(now["no_model"], false);
}

/// The requests a model was asked with.
async fn chats(server: &MockServer) -> usize {
    let got = server.received_requests().await.expect("recorded");
    got.iter().filter(|r| r.url.path() == "/v1/chat/completions").count()
}

#[tokio::test]
async fn a_message_sent_while_the_models_are_still_being_asked_waits_for_them_and_is_answered() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    Mock::given(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": [{"id": "qwen"}]}))
                .set_delay(Duration::from_secs(3)),
        )
        .with_priority(1)
        .mount(&server)
        .await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    assert_eq!((&state["model"], &state["no_model"]), (&json!(""), &json!(true)));
    say(page, json!({"type": "send", "text": "hello"})).await;
    let queued = until(page, |v| v["type"] == "queued" || v["type"] == "notice").await;
    assert_eq!((&queued["type"], &queued["text"]), (&json!("queued"), &json!("hello")), "{queued}");
    assert_eq!(chats(&server).await, 0);
    let user = until(page, |v| v["type"] == "user").await;
    assert_eq!(user["text"], "hello");
    until(page, |v| v["type"] == "turn_end").await;
    assert!(chats(&server).await > 0);
}

#[tokio::test]
async fn a_message_that_waited_for_models_that_never_came_is_told_there_are_none() {
    let (home, folder) = home_and_folder();
    let server = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(400).set_delay(Duration::from_secs(2)))
        .mount(&server)
        .await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), None).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    let told = until(page, |v| v["type"] == "notice").await;
    let text = told["text"].as_str().unwrap_or("");
    // Not that it lists none: it answered with no list.
    assert!(text.starts_with("The gateway could not be asked for its models"), "{text}");
}

#[tokio::test]
async fn no_message_goes_to_ones_own_provider_before_arena_has_said_whether_it_may() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let provider = gateway_with_qwen().await;
    let credentials = json!({"providers": {"gpu": {"url": provider.uri(), "models": ["m1"]}}});
    std::fs::write(home.path().join("config/credentials.json"), credentials.to_string()).expect("credentials");
    let arena = MockServer::start().await;
    Mock::given(path("/api/code-arena/config"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"codeArenaProviders": false}))
                .set_delay(Duration::from_secs(3)),
        )
        .mount(&arena)
        .await;
    let (_child, mut page) = ide_on(home.path(), folder.path(), &arena.uri(), &server.uri(), Some("gpu:m1")).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    let told = until(page, |v| v["type"] == "notice").await;
    assert!(told["text"].as_str().is_some_and(|t| t.contains("providers")), "Arena's no is said: {told}");
    until(page, |v| v["type"] == "turn_end").await;
    assert_eq!(chats(&provider).await, 0);
}

#[tokio::test]
async fn arenas_levels_of_thinking_said_after_its_models_reach_the_page() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let arena = MockServer::start().await;
    let config = json!({"presets": [{"level": "xhigh", "label": "Deep think"}, {"level": "medium", "label": "Balanced"},
        {"level": "off", "label": "No thinking"}], "defaultThinking": "medium"});
    Mock::given(path("/api/code-arena/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(config).set_delay(Duration::from_secs(2)))
        .mount(&arena)
        .await;
    let (_child, mut page) = ide_on(home.path(), folder.path(), &arena.uri(), &server.uri(), Some("qwen")).await;
    let page = &mut page;
    let labelled = |v: &Value| {
        v["model_info"].as_array().into_iter().flatten().any(|m| {
            m["id"] == "qwen" && m["default_thinking"] == "medium" && m["levels"].to_string().contains("Balanced")
        })
    };
    // The models, listed at once, come first; Arena's presets, said 2 s later, after them.
    let told = until(page, |v| labelled(v)).await;
    assert_eq!(told["type"], "settings_changed", "{told}");
}

#[tokio::test]
async fn ones_own_providers_are_given_back_when_neither_arena_nor_the_gateway_answers() {
    let (home, folder) = home_and_folder();
    let server = MockServer::start().await;
    Mock::given(path("/v1/models")).respond_with(ResponseTemplate::new(400)).mount(&server).await;
    let provider = gateway_with_qwen().await;
    let credentials = json!({"providers": {"gpu": {"url": provider.uri(), "models": ["m1"]}}});
    std::fs::write(home.path().join("config/credentials.json"), credentials.to_string()).expect("credentials");
    let arena = MockServer::start().await;
    Mock::given(path("/api/code-arena/config"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&arena)
        .await;
    let (_child, mut page) = ide_on(home.path(), folder.path(), &arena.uri(), &server.uri(), Some("gpu:m1")).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    assert!(chats(&provider).await > 0, "the message reached the provider");
}

#[tokio::test]
async fn the_models_are_listed_without_waiting_for_the_accounts_compaction_point() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let arena = MockServer::start().await;
    Mock::given(path("/api/code-arena/preferences"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&arena)
        .await;
    let began = Instant::now();
    let (_child, mut page) = ide_on(home.path(), folder.path(), &arena.uri(), &server.uri(), None).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    if state["model"] != "qwen" {
        until(page, |v| v["type"] == "status" && v["model"] == "qwen").await;
    }
    // Waiting for it would take the 30 seconds the client gives an answer; a slow machine takes some of its own.
    assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
}

#[tokio::test]
async fn a_new_session_keeps_the_persons_providers_when_arena_never_said() {
    let (home, folder) = home_and_folder();
    let server = gateway_with_qwen().await;
    let provider = gateway_with_qwen().await;
    let (_child, mut page) = ide(home.path(), folder.path(), &server.uri(), Some("qwen")).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    if state["context"]["size"] != 65536 {
        until(page, |v| v["type"] == "status" && v["context"]["size"] == 65536).await;
    }
    let add = json!({"type": "provider_add", "name": "local", "kind": "openai", "url": provider.uri(),
                     "api_key": "sk-local-test"});
    say(page, add).await;
    let added = until(page, |v| v["type"] == "provider_added").await;
    assert_eq!(added["ok"], true, "{added}");
    say(page, json!({"type": "session_new"})).await;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "model", "model": "local:qwen"})).await;
    say(page, json!({"type": "send", "text": "hello"})).await;
    let began = Instant::now();
    loop {
        let reqs = provider.received_requests().await.expect("recorded");
        if reqs.iter().any(|r| r.url.path() == "/v1/chat/completions") {
            break;
        }
        assert!(began.elapsed() < Duration::from_secs(15), "the provider was not asked");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
