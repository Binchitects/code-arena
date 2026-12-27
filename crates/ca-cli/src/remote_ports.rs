//! What listens on a host, said to the window on it. One of the IDE's areas: `ide_ext` says how an area joins the
//! driver.
//!
//! - `ports{items: [{port, program, offer}]}`: what programs the session started listen on. `offer`: the window may ask
//!   once whether to open it there. Not said yet.
//! - `ports_never{port}` [T]: that port is not offered again.

use serde_json::Value;

use crate::ide_ext::{Area, Rule, Shared, kind};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("ports_never", Rule::Turn)];

    fn shared(_sh: &Shared, m: &Value) -> bool {
        kind(m) == "ports_never"
    }
}
