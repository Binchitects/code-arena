//! The backlog's reminder where the plan is in the book but has nothing to do: finished, or waiting for the person's
//! review. The plan's own reminder is silent then, so the backlog's is the one; with a step open it stays silent.

mod common;

use std::sync::Arc;

use ca_agent::keep_plan::BACKLOG_REMINDER;
use ca_agent::policy::Mode;
use ca_tools::Tool;
use ca_tools::plan::{DOING, DONE, PROPOSED, Plan, Step};
use common::*;
use serde_json::json;

fn plan(status: &str, review: Option<&str>) -> Plan {
    let mut s = Plan { title: "P".into(), review: review.map(Into::into), ..Plan::default() };
    for (n, st) in [(1, DONE), (2, status)] {
        let step =
            serde_json::from_value::<Step>(json!({"number": n, "title": "step", "status": st})).expect("step");
        s.steps.push(step);
    }
    s
}

/// How many requests of a run of reads end with a backlog reminder, the plan being as given.
async fn reminders(plan: Plan) -> usize {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "x\n").expect("write");
    let store =
        ca_tools::backlog::Store::new(dir.path(), "s-test", Arc::new(|| 1_000), Arc::new(std::thread::yield_now));
    store.change(|f, at| f.add(&[json!({"subject": "left"})], at).map(|_| ())).expect("kept");
    let mut answers: Vec<String> = (0..7).map(|i| call(i + 1, "read_file", json!({"path": "notes.txt"}))).collect();
    answers.push(say("ok"));
    let (server, seen) = model(answers, "summary").await;
    let mut tools = file_tools();
    tools.push(Arc::new(ca_tools::backlog::BacklogTool) as Arc<dyn Tool>);
    let mut a = agent(&server, dir.path(), tools, ca_agent::Window::default(), Mode::Yolo, "sys");
    a.ctx.backlog.bind(dir.path(), "s-test");
    a.ctx.plan.set(plan);
    a.turn("Go.", &mut Quiet).await.expect("turn");
    main_requests(&seen).iter().filter(|b| !notes_in(b, BACKLOG_REMINDER).is_empty()).count()
}

#[tokio::test]
async fn a_finished_plan_does_not_silence_the_backlog() {
    assert!(reminders(plan(DONE, None)).await > 0, "all steps done");
}

#[tokio::test]
async fn a_plan_waiting_for_review_does_not_silence_the_backlog() {
    assert!(reminders(plan(DOING, Some(PROPOSED))).await > 0, "proposed");
}

#[tokio::test]
async fn a_plan_with_a_step_open_leaves_the_reminding_to_the_plan() {
    assert_eq!(reminders(plan(DOING, None)).await, 0);
}
