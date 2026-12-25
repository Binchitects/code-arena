//! The line to the computer: its addresses dialled in turn, TLS 1.3 with the pinned key, hello and proof, `alive`,
//! coming back; and what the page says that goes on to a session. Lane E's. Nothing is dialled yet.

use std::sync::Arc;

use serde_json::Value;

use crate::wire::names::PAGE_PASSES;
use crate::words;
use crate::{Core, No};

/// What of the page's this part answers beside [`PAGE_PASSES`].
pub const PAGE: &[&str] = &["page_watch"];

/// What the line holds in memory: the computers, the line that is up, who waits for an answer, the open sheet.
#[derive(Default)]
pub struct Line {}

/// Why the computer did not answer. `words::line` makes the sentence of it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineError {
    #[error("no computer is paired")]
    NoComputer,
    #[error("no address of the computer answers")]
    Away,
    /// Its key is not the one of the pairing.
    #[error("another computer answers there")]
    OtherKey,
    /// Its `phone_refused`: `why` and its words.
    #[error("refused: {0}")]
    Refused(String, Option<String>),
    #[error(transparent)]
    Keystore(#[from] No),
    #[error("not there yet")]
    NotYet,
}

impl Line {
    /// Whether the computer answers now, and what it serves (`phone_welcome.can`).
    pub fn can(&self, _word: &str) -> bool {
        false
    }

    /// Says a message of `wire::names::PHONE_TO_COMPUTER`.
    pub fn say(&self, _m: &Value) -> Result<(), LineError> {
        Err(LineError::NoComputer)
    }

    /// Says one and waits for its answer: the message of the same name with the same `n`, which the line puts in itself,
    /// or a refusal of it.
    pub async fn ask(&self, _m: Value) -> Result<Value, LineError> {
        Err(LineError::NoComputer)
    }
}

/// The app came to the front or went behind, the network changed, the lasting notice was ended.
pub async fn shell(_core: &Arc<Core>, _m: &Value) {}

pub async fn page(core: &Arc<Core>, m: &Value) {
    debug_assert!(m["type"].as_str().is_some_and(|t| PAGE.contains(&t) || PAGE_PASSES.contains(&t)));
    core.note(m, words::NOT_YET);
}
