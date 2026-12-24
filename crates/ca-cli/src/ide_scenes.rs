//! The scene of a page's day, for its empty places (`ca_core::season`): the native window asks that by itself.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The scenes in empty places"). No scene is known yet: every day is answered with none.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send_to};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("scene_ask", Rule::Turn), ("scene_not_today", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) == "scene_ask" {
            send_to(&sh.out, asked_by(m), json!({"type": "scene", "day": m["day"]}));
        }
        true
    }
}
