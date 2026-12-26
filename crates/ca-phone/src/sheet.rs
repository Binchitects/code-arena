//! The Allow sheet: its words made from the question's string and nothing else, the bytes to be signed made from the
//! same string, and what follows when it is pressed. Pairing's sheet is there; a question's is not yet, so no call can
//! be allowed.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use crate::Core;
use crate::wire::code::Code;
use crate::{pair, words};

/// What the open sheet is about.
pub(crate) enum Open {
    Pair(Box<Code>),
}

/// The next sheet's number. The process counts and not the engine's parts: they start anew after a fault, and a number
/// that was used twice could take an old press for a new sheet's.
pub(crate) fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The page asks for the sheet of a question (`page_open`, `ask`).
pub async fn open(core: &Arc<Core>, m: &Value) {
    core.note(m, words::NOT_YET);
}

/// The person pressed on sheet number `sheet`: `allow`, `deny` or `close`. A number that is not the open sheet's does
/// nothing.
pub async fn pressed(core: &Arc<Core>, sheet: u64, press: &str) {
    let Some((_, open)) = core.line.held().open.take_if(|(number, _)| *number == sheet) else { return };
    core.calls.shell(&json!({"type": "show_sheet_end", "sheet": sheet}));
    match open {
        Open::Pair(code) if press == "allow" => pair::begin(core, *code),
        Open::Pair(_) => {}
    }
}
