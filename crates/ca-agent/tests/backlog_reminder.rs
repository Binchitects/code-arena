//! The backlog in a turn: every third step with tool results, while tasks are open and the plan is empty, a short
//! reminder of them goes after the results (the plan's own reminder is as it was); none where the plan has steps, where
//! the session has no backlog tool, or for a sub-agent. The prompt's line about it comes and goes with the tool.

mod common;

use std::sync::Arc;

use ca_agent::keep_plan::{BACKLOG_REMINDER, REMINDER};
use ca_agent::policy::Mode;
use ca_tools::Tool;
use common::*;
use serde_json::json;

fn reads(n: usize) -> Vec<String> {
    (0..n).map(|i| call(i + 2, "read_file", json!({"path": "notes.txt"}))).collect()
}

fn script() -> Vec<String> {
    let mut a = vec![call(
        1,
        "backlog",
        json!({"op": "add", "tasks": [{"subject": "parse the header"}, {"subject": "write the docs", "blockedBy": [1]}]}),
    )];
    a.extend(reads(5));
    a.push(say("Done for now."));
    a
}

/// The requests (by step) that end with a note starting `start`.
async fn reminded(tools: Vec<Arc<dyn Tool>>, owner: Option<ca_tools::Owner>, start: &str, answers: Vec<String>) -> Vec<usize> {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n").expect("write");
    let (server, seen) = model(answers, "summary").await;
    let mut a = agent(&server, dir.path(), tools, ca_agent::Window::default(), Mode::Yolo, "sys");
    a.ctx.backlog.bind(dir.path(), "s-test");
    if let Some(o) = owner {
        a.ctx.owner = o;
    }
    a.turn("Go.", &mut Quiet).await.expect("turn");
    main_requests(&seen)
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            let last = b["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
            last["role"] == "user" && last["content"].as_str().unwrap_or("").starts_with(start)
        })
        .map(|(i, _)| i + 1)
        .collect()
}

fn with_backlog() -> Vec<Arc<dyn Tool>> {
    let mut t = file_tools();
    t.push(Arc::new(ca_tools::backlog::BacklogTool));
    t
}

#[tokio::test]
async fn the_backlog_is_reminded_of_every_third_step_while_tasks_are_open_and_the_plan_is_empty() {
    // Step 1 shows the backlog (a call of it); the reads of steps 2-4 end with a reminder in request 5; 5-7 would be next.
    assert_eq!(reminded(with_backlog(), None, BACKLOG_REMINDER, script()).await, vec![5]);
}

#[tokio::test]
async fn the_reminder_names_the_open_tasks_short() {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "x\n").expect("write");
    let (server, seen) = model(script(), "summary").await;
    let mut a = agent(&server, dir.path(), with_backlog(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.ctx.backlog.bind(dir.path(), "s-test");
    a.turn("Go.", &mut Quiet).await.expect("turn");
    let all = main_requests(&seen);
    let notes = notes_in(&all[4], BACKLOG_REMINDER);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let n = &notes[0];
    assert!(n.contains("0 of 2 done; open: #1 [pending] parse the header; #2 [pending] write the docs."), "{n}");
    assert!(n.ends_with("mark tasks completed as you finish them.)"), "{n}");
    assert!(notes_in(&all[4], REMINDER).is_empty(), "the plan's own words are not these");
}

#[tokio::test]
async fn no_backlog_reminder_where_the_plan_has_steps_or_there_is_no_tool_or_it_is_a_sub_agent() {
    let mut tools = with_backlog();
    tools.push(Arc::new(ca_tools::plan::PlanTool));
    let mut a = vec![
        call(1, "plan", json!({"title": "P", "steps": [{"title": "one"}]})),
        call(2, "backlog", json!({"op": "add", "tasks": [{"subject": "later"}]})),
    ];
    a.extend((0..4).map(|i| call(i + 3, "read_file", json!({"path": "notes.txt"}))));
    a.push(say("ok"));
    assert!(reminded(tools, None, BACKLOG_REMINDER, a).await.is_empty(), "the plan has a step");
    // A task left by an earlier session, the model without the tool.
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "x\n").expect("write");
    let store = ca_tools::backlog::Store::new(
        dir.path(),
        "s-test",
        Arc::new(|| 1_000),
        Arc::new(std::thread::yield_now),
    );
    store.change(|f, at| f.add(&[json!({"subject": "left"})], at).map(|_| ())).expect("kept");
    let (server, seen) = model(reads(5).into_iter().chain([say("ok")]).collect(), "summary").await;
    let mut ag = agent(&server, dir.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    ag.ctx.backlog.bind(dir.path(), "s-test");
    ag.turn("Go.", &mut Quiet).await.expect("turn");
    assert!(main_requests(&seen).iter().all(|b| notes_in(b, BACKLOG_REMINDER).is_empty()), "no tool, no reminder");
    // A sub-agent's turn is not reminded of the session's lists.
    let r = reminded(with_backlog(), Some(ca_tools::Owner::Turn(1)), BACKLOG_REMINDER, script()).await;
    assert!(r.is_empty(), "{r:?}");
}

#[test]
fn the_prompt_has_the_backlog_line_while_the_tool_is_there() {
    use ca_agent::instructions::{keep_backlog_line, keep_task_management};
    let mut s = String::from("intro\nTask management:\n");
    keep_backlog_line(&mut s, true);
    assert_eq!(s, "intro\nTask management:\n", "no place to put it in a prompt without the rules of how to work");
    keep_backlog_line(&mut s, false);
    assert_eq!(s, "intro\nTask management:\n");
    // A whole prompt, as the session makes it.
    let env = ca_agent::instructions::Environment {
        os: "linux".into(),
        shell: "sh".into(),
        cwd: "/w".into(),
        branch: None,
        date: "2026-12-22".into(),
        mode: "yolo".into(),
        interactive: true,
        model: "m".into(),
    };
    let base = ca_agent::instructions::system_prompt(&env, &[], None, None, "");
    let mut with = base.clone();
    keep_backlog_line(&mut with, true);
    assert!(with.contains("The backlog tool holds the longer task list"), "{with}");
    assert!(with.contains("use the plan for the current step"));
    keep_backlog_line(&mut with, true);
    assert_eq!(with.matches("The backlog tool holds").count(), 1, "once");
    keep_backlog_line(&mut with, false);
    assert_eq!(with, base, "gone as it came");
    // After the plan's lines; and the plan's lines may come and go around it.
    keep_backlog_line(&mut with, true);
    let (plan_at, line_at) = (with.find("Task management:").expect("plan lines"), with.find("The backlog tool").expect("line"));
    assert!(plan_at < line_at);
    keep_task_management(&mut with, false);
    assert!(!with.contains("Task management:") && with.contains("The backlog tool"));
    keep_task_management(&mut with, true);
    assert!(with.find("Task management:") < with.find("The backlog tool"), "the plan's lines first again");
}
