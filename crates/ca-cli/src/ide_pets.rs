//! The PET's characters and what the PET says of the work (`ca_pets` reads the packs and draws them).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The PET's characters"). No character is known yet: the list is empty, and a pack is refused with words.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send_to};

/// This area in the driver.
pub struct Here;

const NONE: &str = "This version has no characters yet.";

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("pets", Rule::Turn),
        ("pet_strip", Rule::Turn),
        ("pet_import", Rule::Turn),
        ("pet_install", Rule::Turn),
        ("pet_remove", Rule::Turn),
    ];

    fn shared(sh: &Shared, m: &Value) -> bool {
        send_to(&sh.out, asked_by(m), answer(m));
        true
    }
}

fn answer(m: &Value) -> Value {
    match kind(m) {
        "pet_strip" => {
            json!({"type": "pet_strip", "key": m["key"], "id": m["id"], "state": m["state"], "error": NONE})
        }
        "pet_import" | "pet_install" => json!({"type": "pet_shown", "sha256": m["sha256"], "error": NONE}),
        _ => json!({"type": "pets", "items": [], "chosen": ""}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_is_answered_with_its_own_key_and_no_character() {
        assert_eq!(answer(&json!({"type": "pets"})), json!({"type": "pets", "items": [], "chosen": ""}));
        let strip = answer(&json!({"type": "pet_strip", "id": "anar", "state": "idle", "px": 144, "key": "3"}));
        assert_eq!((&strip["type"], &strip["key"], &strip["error"]), (&json!("pet_strip"), &json!("3"), &json!(NONE)));
        assert_eq!(answer(&json!({"type": "pet_import", "path": "a.capet"}))["type"], "pet_shown");
    }
}
