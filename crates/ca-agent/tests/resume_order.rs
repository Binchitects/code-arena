//! What a resumed session does with what it was given: the notes of its start go where they stood.

mod common;

use ca_agent::policy::Mode;
use ca_agent::{EARLIER_PART, Window};
use ca_llm::Message;

#[tokio::test]
async fn the_opening_notes_of_a_resumed_session_go_before_what_was_said_in_their_order() {
    let (server, _) = common::model(vec![], "unused").await;
    let dir = tempfile::tempdir().expect("temp");
    let window = Window::new(Some(32_768), Some(1_000), Some(80), 25);
    for summarized in [false, true] {
        let mut a = common::agent(&server, dir.path(), vec![], window.clone(), Mode::Ask, "system");
        if summarized {
            a.history.push(Message::user(format!("{EARLIER_PART} is summarized here.)")));
            a.notes.push(true);
        }
        a.history.push(Message::user("question"));
        a.history.push(Message::assistant("an answer"));
        a.note("(Code Arena: your working plan.)".into());
        a.opening_note("one".into());
        a.opening_note("two".into());
        a.opening_first();
        let said: Vec<&str> = a.history.iter().map(|m| m.content.as_str()).skip(usize::from(summarized)).collect();
        assert_eq!(said, ["one", "two", "question", "an answer", "(Code Arena: your working plan.)"]);
        let mut notes = vec![true, true, false, false, true];
        if summarized {
            notes.insert(0, true);
        }
        assert_eq!(a.notes, notes);
        // Said once however often it is done.
        a.opening_first();
        assert_eq!(a.history.len(), notes.len());
    }
}
