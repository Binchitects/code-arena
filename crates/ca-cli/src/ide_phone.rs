//! The session's side of a phone that follows it: what the phone process passes on (`phone_send`, `phone_stop`,
//! `phone_answer`, `phone_changes`, `phone_change`, each checked again here at that moment), and what the session tells
//! in a phone's words (`phone_ask`, `took`). docs/phone-protocol.md has each message.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver. It answers nothing yet, so its list is empty and a
//! message of a phone's is one the driver does not know.

use serde_json::Value;

use crate::ide_ext::Area;

/// This area in the driver.
pub struct Here;

impl Area for Here {}

/// A line of the phone process to a driver of its own (`ide --stdio --client phone`), as it goes on to the session.
/// None goes on yet.
pub fn for_driver(_m: &Value) -> Option<Value> {
    None
}
