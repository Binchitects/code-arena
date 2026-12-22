//! `/compact WORDS`: the person's wish goes with every request a summary is asked with, after what each summary holds.

mod common;

use ca_agent::Window;
use ca_agent::policy::Mode;
use ca_llm::{Message, ToolCall};
use serde_json::Value;

fn asks(seen: &std::sync::Mutex<Vec<(String, Value)>>) -> Vec<String> {
    common::all_requests(seen)
        .iter()
        .filter_map(|r| r["messages"].as_array()?.last()?["content"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn the_persons_words_are_in_the_summary_request_and_what_every_summary_holds_stays() {
    let (server, seen) = common::model(vec![], "## Goal\nmove the stock").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), common::file_tools(), window, Mode::Ask, "system");
    let talk = |a: &mut ca_agent::Agent| {
        a.history.push(Message::user("which port?"));
        a.history.push(Message::assistant("8443"));
        a.history.push(Message::user("and now?"));
    };
    talk(&mut a);
    a.compact_with(&mut common::Quiet, true, Some("  the port numbers ")).await.expect("compact").expect("a summary");
    talk(&mut a);
    a.compact_with(&mut common::Quiet, true, Some(" ")).await.expect("compact").expect("a summary");
    let asked = asks(&seen);
    assert!(asked[0].ends_with(": the port numbers") && asked[0].contains("## Progress"), "{}", asked[0]);
    assert!(!asked[1].contains("The person asks"), "no words, no wish: {}", asked[1]);
}

#[tokio::test]
async fn a_long_turns_steps_are_summarized_with_the_words_too() {
    let (server, seen) = common::model(vec![], "## Done\nread two shelves").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(4_000), Some(500), Some(80), 10);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.history.push(Message::user("an earlier question"));
    a.history.push(Message::assistant("its answer"));
    a.history.push(Message::user("count the shelves"));
    for n in 1..=4 {
        let mut m = Message::assistant(format!("step {n}"));
        m.tool_calls = vec![ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() }];
        a.history.push(m);
        a.history.push(Message::tool(format!("c{n}"), "shelf ".repeat(300)));
    }
    a.compact_with(&mut common::Quiet, true, Some("the empty shelves")).await.expect("compact").expect("a summary");
    let asked = asks(&seen);
    assert_eq!(asked.len(), 2, "the earlier turn, then this one's steps");
    assert!(asked.iter().all(|t| t.ends_with(": the empty shelves")), "{asked:?}");
}
