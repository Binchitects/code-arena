//! Team mode: told to the model as a note before the person's words when it comes on and when it goes off (never in
//! the system prompt), and its turns think at the level it gives while the session's own level stays as chosen.

mod common;

use ca_agent::Window;
use ca_agent::policy::Mode;
use ca_agent::team::{TEAM_SAID, Team};
use ca_llm::Thinking;
use serde_json::Value;

/// The notes of team mode the request carries, in their order.
fn team_notes(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["content"].as_str())
        .filter(|c| c.starts_with(TEAM_SAID))
        .map(|c| c[TEAM_SAID.len()..].split(':').next().unwrap_or("").to_string())
        .collect()
}

#[tokio::test]
async fn team_mode_is_told_when_it_changes_and_thinks_at_its_level() {
    let answers = (1..=4).map(|n| common::say(&format!("answer {n}"))).collect();
    let (server, seen) = common::model(answers, "unused").await;
    let dir = tempfile::tempdir().expect("temp");
    let mut a = common::agent(&server, dir.path(), vec![], Window::default(), Mode::Ask, "system");
    a.thinking = Thinking::Level("low".into());
    a.turn("first", &mut common::Quiet).await.expect("turn");
    a.team = Some(Team::new(Some(Thinking::Level("xhigh".into())), 4));
    a.turn("second", &mut common::Quiet).await.expect("turn");
    a.turn("third", &mut common::Quiet).await.expect("turn");
    a.team = None;
    a.turn("fourth", &mut common::Quiet).await.expect("turn");
    let seen = seen.lock().expect("lock");
    let bodies: Vec<&Value> = seen.iter().map(|(_, b)| b).collect();
    assert_eq!(bodies.len(), 4);
    assert!(team_notes(bodies[0]).is_empty(), "never on: nothing said");
    assert_eq!(team_notes(bodies[1]), ["on"]);
    assert_eq!(team_notes(bodies[2]), ["on"], "said once, not again each message");
    assert_eq!(team_notes(bodies[3]), ["on", "off"]);
    let level = |b: &Value| b["chat_template_kwargs"]["reasoning_effort"].as_str().unwrap_or("").to_string();
    assert_eq!(
        [level(bodies[0]), level(bodies[1]), level(bodies[2]), level(bodies[3])],
        ["low", "xhigh", "xhigh", "low"]
    );
    assert_eq!(a.thinking, Thinking::Level("low".into()), "the session's own level stays");
    // The system prompt is the same in every request: the reusable start of the prompt holds.
    assert!(bodies.iter().all(|b| b["messages"][0] == bodies[0]["messages"][0]));
}
