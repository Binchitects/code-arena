//! The one list out of two sources: the computer's sessions and Arena's chats, joined by the chat's id, each row with
//! the way it goes (docs/phone-protocol.md, One list out of two). Lane K's. Nothing is joined yet: the list is empty.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::Core;
use crate::words;

/// What of the page's this part answers.
pub const PAGE: &[&str] = &["phone_list", "phone_find", "page_draft", "page_seen", "page_computer"];

/// What the list holds in memory.
#[derive(Default)]
pub struct List {}

/// How a row is reached now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Goes {
    /// Through the computer that answers now.
    Computer { session: String },
    /// Through Arena.
    Arena { chat: String },
    /// Neither answers: what is kept can be read.
    Kept,
}

/// A chat as Arena's list has it: what lane H tells the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub updated: i64,
    /// Arena's id of its last message.
    pub last: Option<String>,
    /// The start of the last answer.
    pub first: Option<String>,
    /// Another program works in it, by its name.
    pub held: Option<String>,
}

/// The row of a session of the computer.
pub fn row_of_session(session: &str) -> String {
    format!("s:{session}")
}

/// The row of a chat that is in Arena alone.
pub fn row_of_chat(chat: &str) -> String {
    format!("c:{chat}")
}

impl List {
    /// Which way what the person does with a row goes now. None: there is no such row.
    pub fn goes(&self, _row: &str) -> Option<Goes> {
        None
    }

    /// The row a chat is shown in: its own, or its session's.
    pub fn row_of(&self, chat: &str) -> String {
        row_of_chat(chat)
    }
}

/// The computer told rows (`phone_list`, asked for or by itself), or none is reachable any more (`computer_gone`).
pub async fn computer(_core: &Arc<Core>, _id: &str, _m: &Value) {}
pub async fn computer_gone(_core: &Arc<Core>, _id: &str) {}

/// Arena told its chats: all of them (`anew`), or those that changed.
pub async fn arena(_core: &Arc<Core>, _anew: bool, _chats: Vec<Chat>, _gone: Vec<String>) {}
pub async fn arena_gone(_core: &Arc<Core>) {}

pub async fn page(core: &Arc<Core>, m: &Value) {
    let text = |k: &str| m[k].as_str().unwrap_or("");
    match text("type") {
        "phone_list" => {
            core.calls
                .page(&json!({"type": "phone_list", "n": m["n"], "part": "first", "rows": [], "at": core.clock.now()}));
        }
        "phone_find" => core.calls.page(&json!({
            "type": "phone_find", "n": m["n"], "words": m["words"], "way": "kept", "hits": [], "error": words::NOT_YET,
        })),
        "page_draft" => {
            if core.keep.set_draft(text("row"), text("text")).await.is_err() {
                core.note(m, words::NOT_KEPT);
            }
        }
        _ => core.note(m, words::NOT_YET),
    }
}
