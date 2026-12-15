//! An Arena that is slow or silent, against the program as people run it: the first model call does not wait for it
//! more than it must, and Arena's kept word on the person's own providers holds while it does not answer.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &std::path::Path, arena: &str, gateway: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_MODEL"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", arena)
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway);
    c
}

/// A model answering "ok", keeping when each request came.
struct Timed(Arc<Mutex<Vec<Instant>>>);

impl Respond for Timed {
    fn respond(&self, _r: &Request) -> ResponseTemplate {
        self.0.lock().expect("asked").push(Instant::now());
        let done = json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {done}\n\ndata: [DONE]\n\n"))
    }
}

async fn model() -> (MockServer, Arc<Mutex<Vec<Instant>>>) {
    let server = MockServer::start().await;
    let asked = Arc::new(Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions")).respond_with(Timed(asked.clone())).mount(&server).await;
    (server, asked)
}

/// `-p hi` against these: how long after its start the model was first asked.
fn first_call(home: &std::path::Path, arena: &str, gateway: &MockServer, asked: &Mutex<Vec<Instant>>) -> Duration {
    let project = tempfile::tempdir().expect("project");
    asked.lock().expect("asked").clear();
    let began = Instant::now();
    let out = code_arena(home, arena, &gateway.uri())
        .args(["-p", "hi", "--model", "qwen", "-C"])
        .arg(project.path())
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let first = *asked.lock().expect("asked").first().expect("the model was asked");
    first - began
}

/// Takes connections and never answers.
fn blackhole() -> (std::net::TcpListener, String) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let at = format!("http://{}", l.local_addr().expect("address"));
    (l, at)
}

#[tokio::test]
async fn a_silent_arena_is_waited_for_once_before_the_first_model_call() {
    let (gateway, asked) = model().await;
    let (_hole, arena) = blackhole();
    let home = tempfile::tempdir().expect("home");
    let took = first_call(home.path(), &arena, &gateway, &asked);
    // The account's 8 s at most, which the MCP server and the chat then do not wait again.
    assert!(took < Duration::from_secs(14), "{took:?}");
}

#[tokio::test]
async fn a_slow_compaction_point_or_chat_does_not_delay_the_first_model_call() {
    let (gateway, asked) = model().await;
    let arena = MockServer::start().await;
    for p in ["/api/code-arena/preferences", "/api/code-arena/chats", "/api/code-arena/config"] {
        Mock::given(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})).set_delay(Duration::from_secs(20)))
            .mount(&arena)
            .await;
    }
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let took = first_call(home.path(), &arena.uri(), &gateway, &asked);
    assert!(took < Duration::from_secs(5), "{took:?}");
}

#[tokio::test]
async fn the_kept_word_on_ones_own_providers_holds_while_arena_does_not_answer() {
    let (gateway, _) = model().await;
    let (provider, provider_asked) = model().await;
    let arena = MockServer::start().await;
    Mock::given(path("/api/code-arena/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"codeArenaProviders": false})))
        .mount(&arena)
        .await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    std::fs::write(
        home.path().join("config/credentials.json"),
        json!({"providers": {"gpu": {"url": provider.uri(), "models": ["qwen3-coder"]}}}).to_string(),
    )
    .expect("credentials");
    let project = tempfile::tempdir().expect("project");
    let run = || {
        code_arena(home.path(), &arena.uri(), &gateway.uri())
            .args(["-p", "hi", "--model", "gpu:qwen3-coder", "-C"])
            .arg(project.path())
            .output()
            .expect("runs")
    };
    run();
    assert_eq!(provider_asked.lock().expect("asked").len(), 0, "Arena said no");
    // Arena answers nothing now.
    arena.reset().await;
    Mock::given(path("/api/code-arena/config"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(20)))
        .mount(&arena)
        .await;
    let out = run();
    assert_eq!(
        provider_asked.lock().expect("asked").len(),
        0,
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
