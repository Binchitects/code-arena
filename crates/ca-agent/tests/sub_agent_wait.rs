//! A sub-agent whose provider is away: what it waits for shows in the session that started it, and the session's
//! Stop (its turn dropped) ends the wait at once. Stop is simulated here by dropping the future; the gateway a chat's
//! sub-agents inherit is marked by `ca_cli::session::mark_gateway`, which the session's own test covers.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_agent::Window;
use ca_agent::policy::{Mode, NoAsking, Policy, Rules};
use ca_agent::task::{Crew, TaskTool};
use ca_core::Secret;
use ca_llm::{Gateway, Thinking};
use ca_tools::{Context, Tool};
use serde_json::json;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_sub_agents_wait_for_a_provider_shows_in_the_parent_and_the_parents_stop_ends_it_at_once() {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(503).insert_header("retry-after", "60"))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("temp");
    let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
    let mut gateway = Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gateway");
    gateway.unattended_wait = Duration::from_secs(3600);
    gateway.goes_on();
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = said.clone();
    let crew = Crew {
        gateway,
        model: "m".into(),
        thinking: Thinking::Default,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        system: "sys".into(),
        tools: ca_tools::builtin(),
        deferred: vec![],
        library: Arc::new(ca_agent::library::load(&[])),
        sources: vec![],
        hooks: Arc::default(),
        window: Window::default(),
        say: Arc::new(move |l| sink.lock().expect("said").push(l)),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    };
    let ctx = crew.ctx.clone();
    let tool = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
    let begun = Instant::now();
    let r = tokio::time::timeout(
        Duration::from_secs(8),
        tool.run(json!({"description": "a job", "prompt": "read the notes"}), &ctx),
    )
    .await;
    assert!(r.is_err(), "still waiting when its parent's turn was dropped");
    assert!(begun.elapsed() < Duration::from_secs(30));
    let said = said.lock().expect("said").join("\n");
    assert!(said.contains("waiting for the gateway") && said.contains("Stop"), "{said}");
}
