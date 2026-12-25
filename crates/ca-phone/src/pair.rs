//! Pairing from the phone's side: the code read, the sheet that asks, `phone_pair`, the six digits, what is kept
//! (`Folder::paired`). Lane E's. Nobody can be paired with yet.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::Core;
use crate::words;

/// The phone's two public keys as the shell made them (`shell_keys`): what `phone_pair` gives the computer, what the
/// phone's id and the six digits are made of. Kept in memory alone: the shell says them at every start. Without the
/// key "yes" (no screen lock) nobody is paired, and the person is told why.
pub async fn keys(_core: &Arc<Core>, _m: &Value) {}

/// A code was read or pasted (`shell_code`).
pub async fn code(core: &Arc<Core>, _m: &Value) {
    core.calls.shell(&json!({"type": "show_pairing", "state": "failed", "text": words::NOT_YET}));
}

/// A computer taken off this phone, or all of them (`shell_forget`).
pub async fn forget(core: &Arc<Core>, _id: Option<&str>) {
    core.calls.shell(&json!({"type": "show_pairing", "state": "failed", "text": words::NOT_YET}));
}
