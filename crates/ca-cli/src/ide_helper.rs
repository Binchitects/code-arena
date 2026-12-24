//! The PET's quick chat: a short answer to a short question, beside the session and never in it.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The PET's quick chat"). Nothing is asked of a model yet: a question is answered with why not.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send_to};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("pet_ask", Rule::Turn), ("pet_stop", Rule::Turn), ("pet_new", Rule::Turn), ("pet_history", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if let Some(reply) = answer(m) {
            send_to(&sh.out, asked_by(m), reply);
        }
        true
    }
}

fn answer(m: &Value) -> Option<Value> {
    match kind(m) {
        "pet_ask" => Some(json!({"type": "pet_said", "key": m["key"], "error": "This version has no quick chat yet."})),
        "pet_history" => Some(json!({"type": "pet_history", "items": []})),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_answered_with_why_not_and_its_key() {
        let said = answer(&json!({"type": "pet_ask", "key": "q1", "text": "hello"})).expect("an answer");
        assert_eq!((&said["type"], &said["key"]), (&json!("pet_said"), &json!("q1")));
        assert!(said["error"].is_string() && said["text"].is_null());
        assert_eq!(answer(&json!({"type": "pet_stop", "key": "q1"})), None);
    }
}
