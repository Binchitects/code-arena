//! What the usage log says each request was for, and whose it was.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::policy::Mode;
use ca_agent::task::{Crew, TaskTool};
use ca_tools::Tool;
use common::*;
use serde_json::{Value, json};

fn lines(log: &std::path::Path) -> Vec<Value> {
    let text = std::fs::read_to_string(log).expect("log");
    text.lines().map(|l| serde_json::from_str(l).expect("a JSON line")).collect()
}

fn whats(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|l| l["what"].as_str().unwrap_or("-")).collect()
}

#[tokio::test]
async fn the_repeat_guards_last_request_is_logged_as_a_wrapup_and_a_compaction_as_a_summary() {
    let d = tempfile::tempdir().expect("temp");
    let log = d.path().join("usage.jsonl");
    let run = |n| call(n, "run_shell", json!({"command": "exit 1"}));
    let mut answers: Vec<String> = (1..=7).map(run).collect();
    answers.push(say("It fails the same way every time."));
    answers.push(say("Done."));
    let (server, _seen) = model(answers, "The command failed again and again.").await;
    let mut a = agent(&server, d.path(), shell_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.gateway.usage_log = Some(log.clone());
    a.turn("Run it until it passes.", &mut Quiet).await.expect("turn");
    a.turn("Say done.", &mut Quiet).await.expect("turn");
    a.compact(&mut Quiet, true).await.expect("compacts");
    let l = lines(&log);
    let mut wanted = vec!["turn"; 7];
    wanted.extend(["wrapup", "turn", "summary"]);
    assert_eq!(whats(&l), wanted);
    assert!(l.iter().all(|l| l["agent"].is_null()), "the session's own agent: {l:?}");
    // The guess from the request's shape is as it was.
    assert_eq!((l[7]["purpose"].as_str(), l[9]["purpose"].as_str()), (Some("summary"), Some("summary")));
}

const LOG: &str = "CA_TEST_SUB_AGENT_LOG";

#[tokio::test]
async fn a_sub_agents_requests_carry_its_sort_and_number() {
    let d = tempfile::tempdir().expect("temp");
    // The test below runs this one in processes of their own, and reads the logs they leave.
    let log = std::env::var_os(LOG).map_or_else(|| d.path().join("usage.jsonl"), Into::into);
    let (server, _seen) = model(vec![say("Found nothing."), say("Found nothing.")], "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.gateway.usage_log = Some(log.clone());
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
        sources: vec![],
        library: Arc::default(),
        hooks: a.hooks.clone(),
        window: a.window.clone(),
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    };
    let task = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
    for _ in 0..2 {
        let o = task.run(json!({"description": "d", "prompt": "look"}), &a.ctx).await;
        assert!(!o.is_error, "{}", o.text);
    }
    let l = lines(&log);
    assert_eq!(whats(&l), ["turn", "turn"]);
    let agents: Vec<&str> = l.iter().filter_map(|l| l["agent"].as_str()).collect();
    assert_eq!(agents.len(), 2, "{l:?}");
    assert!(agents.iter().all(|a| a.starts_with("sub-")), "{agents:?}");
    assert_ne!(agents[0], agents[1]);
}

/// A session resumed is a new process that appends to the same log under the same session id.
#[test]
fn sub_agents_of_two_processes_are_never_named_the_same() {
    let d = tempfile::tempdir().expect("temp");
    let mut agents = Vec::new();
    for run in ["first.jsonl", "resumed.jsonl"] {
        let log = d.path().join(run);
        let me = std::env::current_exe().expect("this test's program");
        let out = std::process::Command::new(me)
            .args(["--exact", "a_sub_agents_requests_carry_its_sort_and_number"])
            .env(LOG, &log)
            .output()
            .expect("runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        agents.extend(lines(&log).iter().filter_map(|l| l["agent"].as_str().map(str::to_string)));
    }
    assert_eq!(agents.len(), 4, "{agents:?}");
    assert_eq!(agents.iter().collect::<std::collections::HashSet<_>>().len(), 4, "{agents:?}");
}
