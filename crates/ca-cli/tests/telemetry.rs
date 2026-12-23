//! `telemetry.otlp`: a run's numbers reach the collector the person named, and nothing of what was said does; without
//! that setting, or with a project's, nothing is sent; a collector that is away changes nothing of the run.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// A model that reads a file, then answers.
struct Model;

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let event = if last["role"] == "tool" {
            json!({"choices": [{"delta": {"content": "canary-answer"}, "finish_reason": "stop"}]})
        } else {
            let args = json!({"path": "canary-file.txt"}).to_string();
            let call = json!([{"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": args}}]);
            json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]})
        };
        let usage = json!({"choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 7}});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n"))
    }
}

async fn model() -> MockServer {
    let g = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model).mount(&g).await;
    g
}

async fn collector() -> MockServer {
    let c = MockServer::start().await;
    Mock::given(path("/v1/metrics")).respond_with(ResponseTemplate::new(200)).mount(&c).await;
    c
}

/// One `-p` run in a folder of its own, with these settings of the person's and of the project's.
fn run(gateway: &str, mine: &Value, projects: &Value) -> Output {
    run_with(gateway, mine, projects, &[])
}

fn run_with(gateway: &str, mine: &Value, projects: &Value, env: &[(&str, &str)]) -> Output {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "agent.persistence": false});
    settings.as_object_mut().expect("object").extend(mine.as_object().cloned().unwrap_or_default());
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    let folder = tempfile::Builder::new().prefix("canary-folder").tempdir().expect("folder");
    write(&folder.path().join("canary-file.txt"), "canary-text\n");
    write(&folder.path().join(".code-arena").join("settings.json"), &projects.to_string());
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_CA_CERT", "SSL_CERT_FILE", "CODE_ARENA_BENCHMARK"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-canary")
        .env("ARENA_PROJECT", "canary-project");
    c.env("ARENA_GATEWAY_URL", gateway).env("ARENA_MODEL", "qwen");
    c.env("CODE_ARENA_TELEMETRY_LAST_MS", "60000").envs(env.iter().copied());
    c.args(["-p", "canary-prompt", "-C"]).arg(folder.path()).output().expect("runs")
}

fn write(file: &Path, text: &str) {
    std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
    std::fs::write(file, text).expect("write");
}

fn ended_well(o: &Output) {
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{said}");
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "canary-answer", "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runs_numbers_reach_the_persons_collector_and_nothing_that_was_said_does() {
    let (gw, to) = (model().await, collector().await);
    let set = json!({"telemetry.otlp": {"url": to.uri(), "headers": {"x-key": "k-1"}}});
    ended_well(&run(&gw.uri(), &set, &json!({})));
    let sent = to.received_requests().await.unwrap_or_default();
    let last = sent.last().expect("sent before the program ended");
    assert_eq!(last.headers.get("x-key").and_then(|h| h.to_str().ok()), Some("k-1"));
    let text = String::from_utf8_lossy(&last.body).into_owned();
    assert!(!text.contains("canary"), "{text}");
    let body: Value = serde_json::from_str(&text).expect("JSON");
    let metrics = body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"].as_array().expect("metrics").clone();
    // The sum of a metric's points with this mark.
    let sum = |name: &str, mark: &str| -> u64 {
        let of = metrics.iter().find(|m| m["name"] == name).unwrap_or_else(|| panic!("no {name}: {text}"));
        let points = of["sum"]["dataPoints"].as_array().expect("points");
        let with = |p: &&Value| p["attributes"].to_string().contains(&format!("\"{mark}\""));
        points.iter().filter(with).filter_map(|p| p["asInt"].as_str()?.parse::<u64>().ok()).sum()
    };
    assert_eq!((sum("code_arena.turns", "ok"), sum("code_arena.tool.calls", "read_file")), (1, 1));
    assert_eq!((sum("code_arena.tokens", "input"), sum("code_arena.tokens", "output")), (200, 14));
}

/// A header's key to a collector on this machine may go over http, so no proxy may be asked for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_collector_on_this_machine_is_reached_past_a_proxy() {
    let (gw, to, proxy) = (model().await, collector().await, MockServer::start().await);
    // By its name: NO_PROXY of these runs has localhost in it, and here it must not.
    let url = to.uri().replace("127.0.0.1", "localhost");
    let set = json!({"telemetry.otlp": {"url": url, "headers": {"x-key": "k-1"}}});
    let through = proxy.uri();
    ended_well(&run_with(
        &gw.uri(),
        &set,
        &json!({}),
        &[("HTTP_PROXY", &through), ("http_proxy", &through), ("NO_PROXY", "127.0.0.1"), ("no_proxy", "127.0.0.1")],
    ));
    assert!(proxy.received_requests().await.unwrap_or_default().is_empty(), "the proxy was shown it");
    assert!(!to.received_requests().await.unwrap_or_default().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sent_without_the_setting_nor_by_a_projects() {
    let (gw, to) = (model().await, collector().await);
    ended_well(&run(&gw.uri(), &json!({}), &json!({"telemetry.otlp": {"url": to.uri()}})));
    assert!(to.received_requests().await.unwrap_or_default().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_collector_that_is_away_or_refuses_changes_nothing_of_a_run() {
    let gw = model().await;
    // Nobody listens there any more.
    let away = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("port");
    let refuses = MockServer::start().await;
    for url in [format!("http://{away}"), refuses.uri()] {
        let o = run(&gw.uri(), &json!({"telemetry.otlp": {"url": url}}), &json!({}));
        ended_well(&o);
        assert!(!String::from_utf8_lossy(&o.stderr).contains(&url), "the address is not shown");
    }
    let o = run(&gw.uri(), &json!({"telemetry.otlp": {"url": "ftp://x.example"}}), &json!({}));
    ended_well(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("No numbers are exported"));
}
