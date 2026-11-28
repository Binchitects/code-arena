//! The Problems view's sources that the driver runs: the project's own check, and Arena's security review.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `problems_run{key?}` [T] → `problems_running{running, key}`, then `problems{source: "check", items, command,
//!   exit, ran_at, timed_out, error, unparsed, key}`: the project's own check run in the folder (see `check`).
//!   `problems_get{key?}` [T] says the last run's again.
//! - `security_review{refresh?, key?}` [T] → `problems{source: "security", items, review, key}`: Arena's latest
//!   security review of the folder's repository at its branch (see `security`).

mod check;
mod security;

use serde_json::Value;

use crate::ide_ext::{Area, Rule, Shared, kind};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("problems_run", Rule::Turn),
        ("problems_get", Rule::Turn),
        ("security_review", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        check::start(sh);
        security::start(sh);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "problems_run" => {
                check::run(sh, m);
                true
            }
            "problems_get" => {
                check::get(sh, m);
                true
            }
            "security_review" => {
                security::asked(sh, m);
                true
            }
            _ => false,
        }
    }
}
