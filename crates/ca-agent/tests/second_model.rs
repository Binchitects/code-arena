//! A second model by `agent.routes`: a helper's (`subagent`), a review's (`review`) and the plan's (`plan`), each told
//! apart by the server, with what becomes of a model that is away, gone or too small.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::Window;
use ca_agent::policy::Mode;
use ca_agent::reviewer::{self, Hear};
use ca_agent::task::{Crew, TaskTool};
use ca_llm::ModelInfo;
use ca_tools::Tool;
use common::*;
use serde_json::{Value, json};

fn routed(a: &mut ca_agent::Agent, routes: Value) {
    a.gateway.router = ca_llm::route::Router::parse(&routes).expect("routes");
    a.gateway.retries = 0;
}

async fn run(crew: Crew, args: Value) -> ca_tools::Output {
    let ctx = crew.ctx.clone();
    TaskTool::new(Arc::new(Mutex::new(Some(crew)))).run(args, &ctx).await
}

fn listed(a: &ca_agent::Agent, windows: &[(&str, u64)]) {
    let list =
        |(id, context): &(&str, u64)| ModelInfo { id: id.to_string(), context: Some(*context), ..Default::default() };
    a.gateway.with_levels(windows.iter().map(list).collect());
}

const TASK: &str = r#"{"description": "d", "prompt": "Look at it."}"#;

fn task(agent: Option<&str>) -> Value {
    let mut v: Value = serde_json::from_str(TASK).expect("json");
    if let Some(n) = agent {
        v["agent"] = json!(n);
    }
    v
}

#[tokio::test]
async fn a_helper_takes_its_own_route_the_checker_the_reviews_and_the_persons_work_neither() {
    let d = tempfile::tempdir().expect("temp");
    let one = || vec![Ok(say("Done."))];
    let (server, seen) = models(&[("small", [one(), one()].concat()), ("wise", one()), ("m", one())]).await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
    routed(&mut a, json!({"subagent": {"model": "small"}, "review": {"model": "wise"}, "plan": {"model": "never"}}));
    for args in [task(None), task(Some("explore")), task(Some("verify"))] {
        let o = run(crew_of(&a), args).await;
        assert!(!o.is_error, "{}", o.text);
    }
    // The person's own task, a loop, a goal's check: not one of the model's helpers.
    assert!(!run(crew_of(&a).without_team(), task(None)).await.is_error);
    assert_eq!(asked(&seen), ["small", "small", "wise", "m"]);
}

#[tokio::test]
async fn the_checker_is_a_helper_where_no_route_says_who_reviews() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("small", vec![Ok(say("Sound."))])]).await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
    routed(&mut a, json!({"subagent": {"model": "small"}}));
    assert!(!run(crew_of(&a), task(Some("verify"))).await.is_error);
    assert_eq!(asked(&seen), ["small"]);
}

#[tokio::test]
async fn a_helpers_model_that_goes_away_midway_leaves_the_work_to_the_sessions_and_is_left_out_after() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("notes.txt"), "42\n").expect("write");
    let (server, seen) = models(&[
        ("small", vec![Ok(call(1, "read_file", json!({"path": "notes.txt"}))), Err(503)]),
        ("m", vec![Ok(say("It is 42.")), Ok(say("Again."))]),
    ])
    .await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
    routed(&mut a, json!({"subagent": {"model": "small"}}));
    // An outage is waited for an hour where nothing else can answer: here the session's model can.
    a.gateway.outage_wait = std::time::Duration::from_secs(3600);
    let o = run(crew_of(&a), task(None)).await;
    assert!(!o.is_error && o.text.contains("It is 42."), "{}", o.text);
    let taken = seen.lock().expect("lock")[2].1["messages"].to_string();
    assert!(taken.contains("Look at it.") && taken.contains("42\\n") && taken.contains("in its place"), "{taken}");
    let o = run(crew_of(&a), task(None)).await;
    assert!(o.text.contains("Again."), "{}", o.text);
    assert_eq!(asked(&seen), ["small", "small", "m", "m"]);
}

#[tokio::test]
async fn a_helper_works_within_its_own_models_window() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("long.txt"), "a line of the file\n".repeat(4_000)).expect("write");
    let (server, seen) =
        models(&[("small", vec![Ok(call(1, "read_file", json!({"path": "long.txt"}))), Ok(say("Long."))])]).await;
    let session = Window::new(Some(200_000), None, Some(80), 25);
    let mut a = agent(&server, d.path(), shell_tools(), session, Mode::Ask, "sys");
    a.tools.push(Arc::new(ca_tools::backlog::BacklogTool));
    routed(&mut a, json!({"subagent": {"model": "small"}}));
    listed(&a, &[("small", 8_192), ("m", 200_000)]);
    let o = run(crew_of(&a), task(None)).await;
    assert!(!o.is_error, "{}", o.text);
    let seen = seen.lock().expect("lock");
    let last = &seen[1].1;
    let chars = last["messages"].to_string().len();
    assert!(chars < 8_192 * 3, "{chars} characters for a window of 8192 tokens");
    // What a small session lists rather than sends whole is listed for it too.
    let sent: Vec<&str> =
        last["tools"].as_array().expect("tools").iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    assert!(sent.contains(&"read_file") && sent.contains(&"load_tools") && !sent.contains(&"backlog"), "{sent:?}");
}

#[tokio::test]
async fn the_plans_model_answers_in_plan_mode_alone() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("a.txt"), "x\n").expect("write");
    let (server, seen) = models(&[
        ("wise", vec![Ok(call(1, "read_file", json!({"path": "a.txt"}))), Ok(say("The plan."))]),
        ("m", vec![Ok(say("Done."))]),
    ])
    .await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Plan, "sys");
    routed(&mut a, json!({"plan": {"model": "wise"}}));
    a.turn("plan it", &mut Quiet).await.expect("turn");
    a.policy.set_mode(Mode::Yolo);
    a.turn("do it", &mut Quiet).await.expect("turn");
    assert_eq!(asked(&seen), ["wise", "wise", "m"]);
}

#[tokio::test]
async fn planning_goes_on_with_the_sessions_model_where_the_plans_is_away_refused_or_gone() {
    for refusal in [Some(503), Some(401), None] {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("a.txt"), "x\n").expect("write");
        let (server, seen) = models(&[
            ("wise", refusal.map(Err).into_iter().collect()),
            ("m", vec![Ok(call(1, "read_file", json!({"path": "a.txt"}))), Ok(say("The plan."))]),
        ])
        .await;
        let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Plan, "sys");
        routed(&mut a, json!({"plan": {"model": "wise"}}));
        a.gateway.outage_wait = std::time::Duration::from_secs(3600);
        let out = a.turn("plan it", &mut Quiet).await.expect("turn");
        assert_eq!(out.answer, "The plan.");
        // Asked once: each later step does not wait for it again.
        assert_eq!(asked(&seen), ["wise", "m", "m"], "{refusal:?}");
    }
}

#[tokio::test]
async fn a_conversation_too_long_for_the_plans_model_is_planned_by_the_sessions_and_kept_whole() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) =
        models(&[("wise", vec![Ok(say("Short."))]), ("m", vec![Ok(say("One.")), Ok(say("Planned."))])]).await;
    let session = Window::new(Some(64_000), None, Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), session, Mode::Yolo, "sys");
    routed(&mut a, json!({"plan": {"model": "wise"}}));
    listed(&a, &[("wise", 16_384)]);
    a.turn(&"a long story ".repeat(6_000), &mut Quiet).await.expect("turn");
    a.policy.set_mode(Mode::Plan);
    let mut said = Notices::default();
    a.turn("plan it", &mut said).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m"]);
    assert!(said.has("longer than the window of wise"), "{:?}", said.0);
    assert_eq!(a.window.size, 64_000);
    assert!(seen.lock().expect("lock")[1].1["messages"].to_string().contains("a long story"), "nothing was summarized");
    // A conversation that fits it goes to it.
    a.history.clear();
    a.notes.clear();
    a.turn("plan it", &mut Quiet).await.expect("turn");
    assert_eq!(asked(&seen), ["m", "m", "wise"]);
}

fn found(titles: &[&str]) -> String {
    let all: Vec<Value> = titles
        .iter()
        .map(|t| json!({"path": "a.rs", "line": 1, "severity": "error", "title": t, "why": "w", "fix": "f"}))
        .collect();
    say(&format!("```json\n{}\n```", json!({"verdict": "changes", "summary": "s", "findings": all})))
}

#[tokio::test]
async fn both_passes_of_a_review_are_the_review_routes_and_its_diff_is_cut_to_that_models_window() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("wise", vec![Ok(found(&["A", "B"])), Ok(found(&["B"]))])]).await;
    let session = Window::new(Some(200_000), None, Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), session, Mode::Ask, "sys");
    routed(&mut a, json!({"review": {"model": "wise"}, "subagent": {"model": "never"}}));
    listed(&a, &[("wise", 8_192)]);
    let hear: Hear = Arc::new(|_| {});
    let diff = "+ a line of the change\n".repeat(20_000);
    let r = reviewer::passes(&crew_of(&a).without_team(), 1, &hear, "it", &diff, || false).await.expect("reviewed");
    assert_eq!(r.findings.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["B"]);
    assert_eq!(asked(&seen), ["wise", "wise"]);
    for (_, body) in seen.lock().expect("lock").iter() {
        let chars = body["messages"].to_string().len();
        assert!((4_000..8_192 * 3).contains(&chars), "{chars}");
    }
}

#[tokio::test]
async fn a_review_whose_model_is_gone_is_read_whole_by_the_sessions() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("m", vec![Ok(found(&["A"])), Ok(found(&["A"]))])]).await;
    let session = Window::new(Some(8_192), None, Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), session, Mode::Ask, "sys");
    routed(&mut a, json!({"review": {"model": "gone"}}));
    // The one gone read more than the session's can: its pass is cut anew.
    listed(&a, &[("gone", 200_000)]);
    let steps: Arc<Mutex<Vec<String>>> = Arc::default();
    let told = steps.clone();
    let hear: Hear = Arc::new(move |h| {
        if let reviewer::Heard::Step(s) = h {
            told.lock().expect("lock").push(s);
        }
    });
    let diff = "+ a line of the change\n".repeat(20_000);
    let r = reviewer::passes(&crew_of(&a).without_team(), 1, &hear, "it", &diff, || false).await.expect("reviewed");
    assert_eq!(r.findings.len(), 1);
    assert_eq!(asked(&seen), ["gone", "m", "m"]);
    let size = |i: usize| seen.lock().expect("lock")[i].1["messages"].to_string().len();
    assert!(size(0) > 100_000 && size(1) < 8_192 * 3, "{} {}", size(0), size(1));
    assert!(steps.lock().expect("lock").iter().any(|s| s.contains("gone could not review")));
}

#[tokio::test]
async fn a_review_that_reaches_a_cost_limit_ends_there_and_its_model_is_not_taken_for_one_that_is_away() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("small", vec![Ok(call(1, "list_dir", json!({"path": "."})))])]).await;
    let session = Window::new(Some(32_768), None, Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), session, Mode::Ask, "sys");
    routed(&mut a, json!({"review": {"model": "small"}}));
    let prices = json!({"models": {"small": {"input": 1000, "output": 1000}, "m": {"input": 1000, "output": 1000}}});
    a.gateway.meter.set_prices(ca_llm::money::Prices::parse(&prices).0);
    a.gateway.meter.limit_run(ca_llm::money::Money::parse("0.000001").expect("an amount"));
    let hear: Hear = Arc::new(|h| {
        if let reviewer::Heard::Step(s) = h {
            assert!(!s.contains("could not review"), "{s}");
        }
    });
    let e = reviewer::passes(&crew_of(&a).without_team(), 1, &hear, "it", "+ a", || false).await.expect_err("no money");
    assert!(e.contains("cost limit"), "{e}");
    assert_eq!(asked(&seen), ["small"]);
    assert!(!a.gateway.resting("small"));
}

#[tokio::test]
async fn a_helpers_fallback_answers_for_whatever_failed_and_the_model_away_is_not_asked_at_each_step() {
    for refusal in [401, 503] {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("notes.txt"), "42\n").expect("write");
        let (server, seen) = models(&[
            ("small", vec![Err(refusal); 9]),
            ("b", vec![Ok(call(1, "read_file", json!({"path": "notes.txt"}))), Ok(say("It is 42."))]),
        ])
        .await;
        let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
        routed(&mut a, json!({"subagent": {"model": "small", "fallback": ["b"]}}));
        let o = run(crew_of(&a), task(None)).await;
        assert!(!o.is_error && o.text.contains("It is 42."), "{}", o.text);
        assert_eq!(asked(&seen), ["small", "b", "b"], "{refusal}");
    }
}

#[tokio::test]
async fn what_a_helper_wrote_before_its_work_was_taken_over_is_still_told() {
    let d = tempfile::tempdir().expect("temp");
    let (server, _seen) = models(&[
        ("small", vec![Ok(call(1, "write_file", json!({"path": "a.txt", "content": "x\n"}))), Err(401)]),
        ("m", vec![Ok(say("Written."))]),
    ])
    .await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Yolo, "sys");
    routed(&mut a, json!({"subagent": {"model": "small"}}));
    let o = run(crew_of(&a), task(None)).await;
    assert!(!o.is_error && o.wrote.len() == 1, "{} {:?}", o.text, o.wrote);
}

/// What the server's list says of who sees pictures.
fn sight(a: &ca_agent::Agent, models: &[(&str, bool)]) {
    let list = |(id, vision): &(&str, bool)| ModelInfo { id: id.to_string(), vision: *vision, ..Default::default() };
    a.gateway.with_levels(models.iter().map(list).collect());
}

fn pictures_in(seen: &Mutex<Vec<(String, Value)>>) -> Vec<bool> {
    seen.lock().expect("lock").iter().map(|(_, b)| b["messages"].to_string().contains("image_url")).collect()
}

const PICTURE: &str = "data:image/png;base64,AA";

#[tokio::test]
async fn a_conversation_with_pictures_is_planned_by_the_sessions_model_where_the_plans_does_not_see() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("a.txt"), "x\n").expect("write");
    let (server, seen) = models(&[
        ("wise", vec![Ok(say("I see no picture."))]),
        ("m", vec![Ok(call(1, "read_file", json!({"path": "a.txt"}))), Ok(say("The plan."))]),
    ])
    .await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Plan, "sys");
    routed(&mut a, json!({"plan": {"model": "wise"}}));
    sight(&a, &[("wise", false), ("m", true)]);
    a.attached.images = vec![PICTURE.into()];
    let mut said = Notices::default();
    let out = a.turn("plan what it shows", &mut said).await.expect("turn");
    assert_eq!(out.answer, "The plan.");
    assert_eq!(asked(&seen), ["m", "m"]);
    assert_eq!(pictures_in(&seen), [true, true]);
    assert_eq!(said.0.iter().filter(|n| n.contains("wise") && n.contains("pictures")).count(), 1, "{:?}", said.0);
}

#[tokio::test]
async fn the_sessions_own_model_is_asked_with_the_pictures_where_every_list_says_no() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("quick", vec![Ok(say("No."))]), ("m", vec![Ok(say("A red square."))])]).await;
    let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
    routed(&mut a, json!({"turn": {"model": "quick"}}));
    sight(&a, &[("quick", false), ("m", false)]);
    a.attached.images = vec![PICTURE.into()];
    let out = a.turn("what does it show?", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "A red square.");
    assert_eq!((asked(&seen), pictures_in(&seen)), (vec!["m".to_string()], vec![true]));
}

#[tokio::test]
async fn a_routed_step_whose_model_takes_no_pictures_leaves_them_to_the_sessions_and_in_the_conversation() {
    for known in [true, false] {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("a.txt"), "x\n").expect("write");
        let read = || Ok(call(1, "read_file", json!({"path": "a.txt"})));
        // Asked with a picture, the model of the steps after tool results refuses, as one that does not see does.
        let (server, seen) =
            models(&[("quick", vec![Err(413)]), ("m", vec![read(), read(), Ok(say("A red square."))])]).await;
        let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
        routed(&mut a, json!({"followup": {"model": "quick"}}));
        if known {
            sight(&a, &[("quick", false), ("m", true)]);
        }
        a.attached.images = vec![PICTURE.into()];
        let out = a.turn("what does it show?", &mut Quiet).await.expect("turn");
        assert_eq!(out.answer, "A red square.");
        let all = if known { vec!["m", "m", "m"] } else { vec!["m", "quick", "m", "m"] };
        assert_eq!(asked(&seen), all);
        assert!(pictures_in(&seen).iter().all(|p| *p), "the picture stays in what the session's model reads");
        assert!(a.history.iter().any(|m| !m.images.is_empty()), "and in the conversation");
    }
}

#[tokio::test]
async fn a_model_an_agents_definition_names_that_is_away_or_gone_leaves_the_work_to_the_sessions() {
    for refusal in [Some(503), None] {
        let d = tempfile::tempdir().expect("temp");
        let (server, seen) =
            models(&[("named", refusal.map(Err).into_iter().collect()), ("m", vec![Ok(say("Done."))])]).await;
        let mut a = agent(&server, d.path(), file_tools(), Window::default(), Mode::Ask, "sys");
        routed(&mut a, json!({}));
        a.gateway.outage_wait = std::time::Duration::from_secs(3600);
        let mut crew = crew_of(&a);
        std::fs::create_dir_all(d.path().join("agents")).expect("mkdir");
        std::fs::write(
            d.path().join("agents/scout.md"),
            "---\nname: scout\ndescription: s\nmodel: named\n---\nLook.\n",
        )
        .expect("write");
        let sources = vec![ca_agent::library::Source { label: "yours".into(), dir: d.path().to_path_buf() }];
        crew.library = Arc::new(ca_agent::library::load(&sources));
        crew.sources = sources;
        let run = run(crew, task(Some("scout")));
        let o = tokio::time::timeout(std::time::Duration::from_secs(60), run).await.expect("not waited for an hour");
        assert!(!o.is_error && o.text.contains("Done."), "{}", o.text);
        assert_eq!(asked(&seen), ["named", "m"], "{refusal:?}");
    }
}

#[tokio::test]
async fn a_task_too_long_for_the_helpers_model_is_done_by_the_sessions() {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = models(&[("small", vec![Ok(say("Cut."))]), ("m", vec![Ok(say("Whole."))])]).await;
    let session = Window::new(Some(200_000), None, Some(80), 25);
    let mut a = agent(&server, d.path(), file_tools(), session, Mode::Ask, "sys");
    routed(&mut a, json!({"subagent": {"model": "small"}}));
    listed(&a, &[("small", 16_384), ("m", 200_000)]);
    let mut args = task(None);
    // What the files named in a message may take of the session's window, and more than the helper's whole one.
    args["prompt"] = json!("a line of the file\n".repeat(4_000));
    let o = run(crew_of(&a), args).await;
    assert!(o.text.contains("Whole."), "{}", o.text);
    assert_eq!(asked(&seen), ["m"]);
}
