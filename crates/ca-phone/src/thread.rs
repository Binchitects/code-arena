//! A row's thread, told to the page in one shape from wherever it is read: the computer, Arena, or the kept copy. Lane
//! K's. Nothing is read yet.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::Core;
use crate::words;

pub const PAGE: &[&str] = &["phone_thread"];

/// A page of a thread, as its source gives it (the line's `phone_thread`, or `arena::chats::thread`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub title: Option<String>,
    pub folder: Option<String>,
    pub mode: Option<String>,
    /// In the protocol's shape.
    pub messages: Vec<Value>,
    /// What the page asks for the one before with; none: this is the beginning.
    pub before: Option<String>,
}

pub async fn page(core: &Arc<Core>, m: &Value) {
    core.calls.page(&json!({
        "type": "phone_thread", "n": m["n"], "row": m["row"], "way": "kept", "messages": [], "at": core.clock.now(),
        "error": words::NOT_YET,
    }));
}
