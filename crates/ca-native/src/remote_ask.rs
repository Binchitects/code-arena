//! The boxes ssh's own questions are answered in (`remote_ask{host, n, kind, text, again, keep, title}`, answered with
//! `remote_answer{n, answer}` or `remote_answer{n, cancel}`, taken away by `remote_ask_done{n}`). None is asked yet.

use serde_json::Value;

use crate::state::{Send, Ui};

/// What it adds to the window's registries, once at start (nothing yet).
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are this part's (none yet).
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}
