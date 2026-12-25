//! Signing in to Arena with a password and a second factor, or with a key made there and pasted; the key's own limits;
//! a CA nobody here knows; the key kept closed (`Folder::arena`) and taken back. Lane H's. Nobody can sign in yet.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::words;
use crate::{Core, Zeroizing};

/// `shell_signin`, `shell_signin_code`, `shell_key`, `shell_ca`. `secret` is overwritten when it is dropped.
pub async fn shell(core: &Arc<Core>, _m: &Value, _secret: Option<Zeroizing<Vec<u8>>>) {
    core.calls.shell(&json!({"type": "show_signin", "state": "failed", "text": words::NOT_YET}));
}

/// Signed out: the key revoked in Arena, then taken off this phone.
pub async fn forget(core: &Arc<Core>) {
    core.calls.shell(&json!({"type": "show_signin", "state": "failed", "text": words::NOT_YET}));
}
