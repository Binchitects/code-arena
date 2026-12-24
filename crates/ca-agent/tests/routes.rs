//! A route's model against the model a sub-agent's definition names.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::library::Source;
use ca_agent::policy::Mode;
use ca_agent::task::{Crew, TaskTool};
use ca_tools::Tool;
use common::*;
use serde_json::json;

#[tokio::test]
async fn a_definitions_model_wins_over_a_turn_route() {
    let d = tempfile::tempdir().expect("temp");
    let src = d.path().join("set-up");
    std::fs::create_dir_all(src.join("agents")).expect("mkdir");
    std::fs::write(src.join("agents/small.md"), "---\ndescription: d\nmodel: named\n---\nDo it.").expect("write");
    let (server, seen) = model(vec![say("Done."), say("Done.")], "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.gateway.router = ca_llm::route::Router::parse(&json!({"turn": {"model": "routed"}})).expect("routes");
    let sources = vec![Source { label: "yours".into(), dir: src }];
    let crew = Crew {
        gateway: a.gateway.clone(),
        model: a.model.clone(),
        thinking: a.thinking.clone(),
        ctx: a.ctx.clone(),
        policy: a.policy.clone(),
        approver: a.approver.clone(),
        system: a.system.clone(),
        tools: a.tools.clone(),
        deferred: vec![],
        library: Arc::new(ca_agent::library::load(&sources)),
        sources,
        hooks: a.hooks.clone(),
        window: a.window.clone(),
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    };
    let task = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
    for args in
        [json!({"description": "d", "prompt": "p", "agent": "small"}), json!({"description": "d", "prompt": "p"})]
    {
        let o = task.run(args, &a.ctx).await;
        assert!(!o.is_error, "{}", o.text);
    }
    let asked: Vec<_> = seen.lock().expect("seen").iter().map(|(_, b)| b["model"].clone()).collect();
    assert_eq!(asked, [json!("named"), json!("routed")]);
}
