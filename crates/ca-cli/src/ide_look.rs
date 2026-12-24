//! The window's theme for a page: its colours, sizes and fonts, and one chosen there.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The page's look"). Not answered yet: a page keeps its own colours, as with an older driver.

use serde_json::Value;

use crate::ide_ext::{Area, Rule, Shared};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("look_ask", Rule::Turn), ("look_choose", Rule::Turn)];

    fn shared(_sh: &Shared, _m: &Value) -> bool {
        true
    }
}
