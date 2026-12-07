//! The notes of a session's start (the browser's, each server's) stay with the model through compactions, once.

mod common;

use ca_agent::policy::Mode;
use ca_agent::{Agent, EARLIER_PART, Window};
use ca_llm::{Message, ToolCall};

const NOTE: &str = "(Code Arena: stock joined. Its instructions: ask the warehouse first.)";

fn times(a: &Agent) -> usize {
    a.history.iter().filter(|m| m.content == NOTE).count()
}

#[tokio::test]
async fn an_opening_note_is_said_again_after_each_summary_once() {
    let (server, _) = common::model(vec![], "## Goal\nmove the stock").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), common::file_tools(), window, Mode::Ask, "system");
    a.opening_note(NOTE.into());
    for round in 1..=2 {
        a.history.push(Message::user(format!("question {round}")));
        a.history.push(Message::assistant("an answer"));
        a.history.push(Message::user("and now?"));
        a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
        assert!(a.history[0].content.starts_with(EARLIER_PART), "the summary first: {}", a.history[0].content);
        assert_eq!(a.history[1].content, NOTE, "round {round}");
        assert!(a.notes[1], "a note of Code Arena's");
        assert_eq!(times(&a), 1, "round {round}");
    }
}

#[tokio::test]
async fn nothing_but_opening_notes_before_the_persons_message_is_not_summarized() {
    let (server, seen) = common::model(vec![], "unused").await;
    let dir = tempfile::tempdir().expect("temp");
    // The note alone is past what is kept whole after a compaction.
    let window = Window::new(Some(4_000), Some(500), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.opening_note(format!("{NOTE}{}", " more".repeat(2_000)));
    a.history.push(Message::user("hi"));
    assert_eq!(a.compact(&mut common::Quiet, false).await.expect("compact"), None);
    assert!(common::all_requests(&seen).is_empty(), "no summary was asked for");
}

#[tokio::test]
async fn an_opening_note_within_a_turns_summarized_steps_is_said_again() {
    let (server, _) = common::model(vec![], "## Done\nread two shelves").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(4_000), Some(500), Some(80), 10);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.history.push(Message::user("count the shelves"));
    // A server that joined while the turn ran.
    a.opening_note(NOTE.into());
    for n in 1..=4 {
        let mut m = Message::assistant(format!("step {n}"));
        m.tool_calls = vec![ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() }];
        a.history.push(m);
        a.history.push(Message::tool(format!("c{n}"), "shelf ".repeat(300)));
    }
    a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
    assert!(a.history[1].content.contains("every step is kept"), "{}", a.history[1].content);
    assert_eq!(a.history[2].content, NOTE);
    assert_eq!(times(&a), 1);
}
