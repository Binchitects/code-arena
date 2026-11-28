//! Debugging: the session (`session`), its toolbar, what it draws in the editor, and the sources outside the
//! folder it shows read-only (`source_tab`). What every part has (`register`, `take`) is said in `ext.rs`.

use serde_json::Value;

use crate::state::{Send, Ui};

pub mod editor;
pub mod launch;
pub mod session;
pub mod source_tab;
pub mod toolbar;
pub mod views;

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    source_tab::register();
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}
