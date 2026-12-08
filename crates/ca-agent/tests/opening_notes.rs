//! The notes of a session's start (the browser's, each server's) stay with the model through compactions, once.

mod common;

use ca_agent::policy::Mode;
use ca_agent::{Agent, EARLIER_PART, Joined, Window};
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

#[tokio::test]
async fn a_note_past_its_share_of_the_window_comes_back_cut_with_the_rest_to_read() {
    let (server, _) = common::model(vec![], "## Goal\nmove the stock").await;
    let dir = tempfile::tempdir().expect("temp");
    // Sized for a large window, read in a small one (another model, or an engine that holds less).
    let window = Window::new(Some(8_000), Some(500), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.opening_note(format!("{NOTE}{}", " é".repeat(20_000)));
    a.history.push(Message::user("question"));
    a.history.push(Message::assistant("an answer"));
    a.history.push(Message::user("and now?"));
    a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
    let note = a.history[1].content.clone();
    assert!(note.starts_with("(Code Arena: stock joined."), "{note}");
    assert!(note.chars().count() < 5_000, "{} characters", note.chars().count());
    assert!(note.contains("read_result"), "{note}");
    // The next summary says the same cut note again, once.
    a.history.push(Message::assistant("an answer"));
    a.history.push(Message::user("more?"));
    a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
    assert_eq!(a.history.iter().filter(|m| m.content == note).count(), 1);
}

#[tokio::test]
async fn a_note_of_changed_tools_is_not_said_again() {
    let (server, _) = common::model(vec![], "## Goal\nmove the stock").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    a.joins = Some(rx);
    for (note, changed) in [(NOTE, false), ("(Code Arena: stock's tools changed.)", true)] {
        let joined = Joined { tools: vec![], deferred: vec![], note: Some(note.into()), changed };
        assert!(tx.send(joined).is_ok());
    }
    a.take_joined();
    assert_eq!(a.history.len(), 2, "both are read");
    assert_eq!(a.opening, [NOTE]);
}

#[tokio::test]
async fn a_plain_summary_of_steps_does_not_give_a_note_as_the_persons_words() {
    // No summary from the model: the plain one is made from what was said.
    let (server, _) = common::model(vec![], "").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(4_000), Some(500), Some(80), 10);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.history.push(Message::user("count the shelves"));
    a.opening_note(NOTE.into());
    for n in 1..=4 {
        let mut m = Message::assistant(format!("step {n}"));
        m.tool_calls = vec![ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() }];
        a.history.push(m);
        a.history.push(Message::tool(format!("c{n}"), "shelf ".repeat(300)));
    }
    let summary = a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
    assert!(!summary.contains("stock joined"), "{summary}");
}

/// A small window's compaction ends with room to spare, the note it says again counted in what it may keep.
#[tokio::test]
async fn a_small_windows_compaction_leaves_headroom_with_the_notes_said_again() {
    let (server, _) = common::model(vec![], &"- a thing that was found\n".repeat(200)).await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(16_384), Some(4_096), Some(80), 25);
    // A prefix of about 6,000 tokens, and a note of about 2,000.
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, &"s".repeat(21_000));
    a.history.push(Message::user("count the shelves"));
    // A server that joined while the turn ran: its note goes with the steps summarized and is said again.
    a.opening_note(format!("{NOTE}{}", " more".repeat(1_400)));
    for n in 1..=40 {
        let mut m = Message::assistant(format!("step {n}"));
        m.tool_calls = vec![ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() }];
        a.history.push(m);
        a.history.push(Message::tool(format!("c{n}"), "shelf ".repeat(100)));
    }
    a.compact(&mut common::Quiet, false).await.expect("compact").expect("a summary");
    assert_eq!(times_of(&a, "(Code Arena: stock joined."), 1);
    let ends_at = a.window.threshold() * 80 / 100;
    assert!(a.context_used() <= ends_at, "{} tokens, over {ends_at}", a.context_used());
}

fn times_of(a: &Agent, start: &str) -> usize {
    a.history.iter().filter(|m| m.content.starts_with(start)).count()
}

/// A note past its share that still stands before the person's message (the window was said smaller since) takes
/// its whole size there: a long turn's compaction keeps that much less of the steps.
#[tokio::test]
async fn a_small_windows_compaction_counts_a_large_note_that_stays_before_the_message_at_its_size() {
    let (server, _) = common::model(vec![], &"- a thing that was found\n".repeat(200)).await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(16_384), Some(4_096), Some(80), 25);
    // A prefix of about 2,000 tokens, and a note of about 5,000, its share some 2,600.
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, &"s".repeat(7_000));
    a.opening_note(format!("{NOTE}{}", " more".repeat(3_600)));
    a.history.push(Message::user("count the shelves"));
    for n in 1..=40 {
        let mut m = Message::assistant(format!("step {n}"));
        m.tool_calls = vec![ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: "{}".into() }];
        a.history.push(m);
        a.history.push(Message::tool(format!("c{n}"), "shelf ".repeat(100)));
    }
    a.compact(&mut common::Quiet, false).await.expect("compact").expect("a summary");
    assert_eq!(times_of(&a, "(Code Arena: stock joined."), 1);
    let ends_at = a.window.threshold() * 80 / 100;
    assert!(a.context_used() <= ends_at, "{} tokens, over {ends_at}", a.context_used());
}

#[tokio::test]
async fn a_plain_summary_of_earlier_turns_does_not_give_a_note_as_the_persons_words() {
    // No summary from the model: the plain one is made from what was said.
    let (server, _) = common::model(vec![], "").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    let mut a = common::agent(&server, dir.path(), vec![], window, Mode::Ask, "system");
    a.opening_note(NOTE.into());
    a.history.push(Message::user("count the shelves"));
    a.history.push(Message::assistant("an answer"));
    a.history.push(Message::user("and now?"));
    let summary = a.compact(&mut common::Quiet, true).await.expect("compact").expect("a summary");
    assert!(summary.contains("- count the shelves") && !summary.contains("stock joined"), "{summary}");
}
