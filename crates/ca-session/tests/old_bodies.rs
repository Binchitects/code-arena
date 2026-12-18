//! A session as older writers kept it: a message whose stored text is not today's shape must not empty the thread,
//! fail the resume or stop the next send; it is left out (and counted), and never rewritten in the store.

use ca_llm::{Message, Role};
use ca_session::Store;

/// A store with a session of three good messages and these stored texts in between, as raw rows.
fn store_with(odd: &[&str]) -> (tempfile::TempDir, std::path::PathBuf, String) {
    let dir = tempfile::tempdir().expect("temp");
    let path = dir.path().join("sessions.db");
    let id;
    {
        let s = Store::open(&path).expect("open");
        id = s.create("/w", "m", "ask").expect("create");
        s.append(&id, &Message::user("first question"), true).expect("u");
        s.append(&id, &Message::assistant("first answer"), false).expect("a");
    }
    {
        let db = rusqlite::Connection::open(&path).expect("raw");
        for (n, body) in odd.iter().enumerate() {
            let seq = 2 + n as i64;
            db.execute(
                "INSERT INTO messages (session, seq, turn, role, body, at) VALUES (?1, ?2, 1, 'assistant', ?3, 0)",
                rusqlite::params![id, seq, body],
            )
            .expect("row");
            db.execute("UPDATE sessions SET messages = ?2 WHERE id = ?1", rusqlite::params![id, seq + 1])
                .expect("count");
        }
    }
    {
        let s = Store::open(&path).expect("open");
        s.append(&id, &Message::user("second question"), true).expect("u");
    }
    (dir, path, id)
}

#[test]
fn a_message_that_is_null_where_text_is_still_reads() {
    let (_d, path, id) = store_with(&[
        r#"{"role":"assistant","content":null,"tool_calls":[{"id":"c9","type":"function","function":{"name":"ls","arguments":{"path":"."}}}]}"#,
        r#"{"role":"Tool","content":[{"type":"text","text":"a.rs"}],"tool_call_id":"c9"}"#,
    ]);
    let s = Store::open(&path).expect("open");
    let page = s.page(&id, 30, None).expect("a page, not an error");
    assert_eq!(page.skipped, 0);
    assert_eq!(page.messages.len(), 5);
    let calls = &page.messages[2].message.tool_calls;
    assert_eq!((calls[0].name.as_str(), calls[0].arguments.as_str()), ("ls", "{\"path\":\".\"}"));
    assert_eq!(page.messages[3].message.role, Role::Tool);
    assert_eq!(page.messages[3].message.content, "a.rs");
    assert_eq!(s.model_view(&id).expect("view").messages.len(), 5);
}

#[test]
fn a_message_that_cannot_be_read_is_left_out_and_counted_the_rest_stays() {
    let (_d, path, id) = store_with(&["this is not json", r#"{"content":"no role"}"#]);
    let s = Store::open(&path).expect("open");
    let page = s.page(&id, 30, None).expect("a page, not an error");
    assert_eq!(page.skipped, 2);
    let said: Vec<_> = page.messages.iter().map(|m| m.message.content.as_str()).collect();
    assert_eq!(said, ["first question", "first answer", "second question"]);
    assert_eq!(s.model_view(&id).expect("view").messages.len(), 3, "a resume goes on without them");
    assert_eq!(s.unsent(&id, 10).expect("unsent").len(), 3);
    // Read only: the rows are as they were.
    let db = rusqlite::Connection::open(&path).expect("raw");
    let body: String =
        db.query_row("SELECT body FROM messages WHERE session = ?1 AND seq = 2", [&id], |r| r.get(0)).expect("row");
    assert_eq!(body, "this is not json");
    assert_eq!(s.summary(&id).expect("summary").messages, 5);
}
