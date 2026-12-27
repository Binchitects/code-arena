//! What a window on a host shows from its first moment until the host's session is there: the steps, why one failed,
//! and what can be done. Not drawn yet: `banners.rs` says why a host is not reached.

use serde_json::Value;

use crate::state::{Send, Ui};

/// What it adds to the window's registries, once at start (nothing yet).
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are this part's (none yet).
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}
