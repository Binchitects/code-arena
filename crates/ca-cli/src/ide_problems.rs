//! The Problems view's sources that the driver runs: the project's own check, and Arena's security review.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `security_review{refresh?, key?}` [T] → `problems{source: "security", items, review, key}`: Arena's latest
//!   security review of the folder's repository at its branch (see `security`).

mod security;

use serde_json::Value;

use crate::ide_ext::{Area, Rule, Shared, kind};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("security_review", Rule::Turn)];

    fn start(sh: &Shared) {
        security::start(sh);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "security_review" => {
                security::asked(sh, m);
                true
            }
            _ => false,
        }
    }
}
