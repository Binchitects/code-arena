//! The Allow sheet: its words made from the question's string and nothing else, the bytes to be signed made from the
//! same string, and what follows when it is pressed. Lane E's. No sheet is opened yet, so nothing can be allowed.

use std::sync::Arc;

use serde_json::Value;

use crate::Core;
use crate::words;

/// The page asks for the sheet of a question (`page_open`, `ask`).
pub async fn open(core: &Arc<Core>, m: &Value) {
    core.note(m, words::NOT_YET);
}

/// The person pressed on sheet number `sheet`: `allow`, `deny` or `close`. A number that is not the open sheet's does
/// nothing.
pub async fn pressed(_core: &Arc<Core>, _sheet: u64, _press: &str) {}
