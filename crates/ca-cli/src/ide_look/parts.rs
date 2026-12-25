//! A file too long for one message, saved in parts. A page may send no message over 1 MiB (the server closes on it),
//! and a file that opens may hold 5 MB, so a page cuts a long text up:
//!
//! `save_part{of: "save"|"backup", path, part, last, text, …}` [T], the parts numbered from 0 and sent one after
//! another; the last says `last: true` and carries whatever else a `save` does (`modified`, `force`). The whole is then
//! answered as that `save` or `backup` is. A part that is missing, or a text over the longest file that is read, drops
//! what came so far and is answered `saved{path, error}` (of a `backup`: a `notice`). What came is held for one text a
//! face, and for a few faces.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::ide_ext::{asked_by, send_to};
use crate::ide_files::Side;

/// The longest text taken: the longest file a page can open.
const MOST_BYTES: usize = 5 * 1024 * 1024;
/// Faces with a text half sent, at most.
const MOST_OPEN: usize = 8;

/// A text on its way.
struct Coming {
    of: String,
    path: String,
    next: u64,
    text: String,
}

#[derive(Default)]
struct Kept(Mutex<BTreeMap<u64, Coming>>);

/// What a part makes of what came before it.
enum Then {
    /// More comes.
    More,
    /// The whole text.
    Whole(String),
    Failed(&'static str),
}

fn add(open: &mut BTreeMap<u64, Coming>, face: u64, m: &Value) -> Then {
    let (of, path) = (m["of"].as_str().unwrap_or(""), m["path"].as_str().unwrap_or(""));
    let part = m["part"].as_u64();
    // A first part begins anew: what was half sent before it is given up.
    let coming = match open.remove(&face) {
        _ if part == Some(0) => Coming { of: of.into(), path: path.into(), next: 0, text: String::new() },
        Some(c) if part == Some(c.next) && c.of == of && c.path == path => c,
        _ => return Then::Failed("a part of it did not come: save it again"),
    };
    let more = m["text"].as_str().unwrap_or("");
    if coming.text.len() + more.len() > MOST_BYTES {
        return Then::Failed("it is over 5 MB");
    }
    let text = coming.text + more;
    if m["last"] == true {
        return Then::Whole(text);
    }
    open.insert(face, Coming { text, next: coming.next + 1, ..coming });
    while open.len() > MOST_OPEN {
        // The oldest face's, never the one just written.
        let Some(oldest) = open.keys().find(|f| **f != face).copied() else { break };
        open.remove(&oldest);
    }
    Then::More
}

/// One part of a text.
pub fn take(side: &Side, m: &Value) {
    let (path, backup) = (m["path"].as_str().unwrap_or(""), m["of"] == "backup");
    let then = {
        let kept = side.kept.of::<Kept>();
        let mut open = kept.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        add(&mut open, asked_by(m).unwrap_or(0), m)
    };
    match then {
        Then::More => {}
        Then::Whole(text) => {
            let mut whole = m.clone();
            whole["type"] = json!(if backup { "backup" } else { "save" });
            whole["text"] = json!(text);
            side.handle(&whole);
        }
        Then::Failed(why) => {
            let said = if backup {
                json!({"type": "notice", "text": format!("Your changes to {path} could not be kept aside: {why}")})
            } else {
                json!({"type": "saved", "path": path, "error": why})
            };
            send_to(side.out(), asked_by(m), said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(part: u64, text: &str, last: bool) -> Value {
        json!({"type": "save_part", "of": "save", "path": "a.txt", "part": part, "text": text, "last": last})
    }

    #[test]
    fn parts_in_their_order_make_the_whole_text_and_one_missing_gives_it_up() {
        let mut open = BTreeMap::new();
        assert!(matches!(add(&mut open, 1, &part(0, "one ", false)), Then::More));
        // Another face's text is its own.
        assert!(matches!(add(&mut open, 2, &part(0, "x", false)), Then::More));
        assert!(matches!(add(&mut open, 1, &part(1, "two ", false)), Then::More));
        assert!(matches!(add(&mut open, 1, &part(2, "three", true)), Then::Whole(t) if t == "one two three"));
        assert!(matches!(add(&mut open, 2, &part(2, "z", true)), Then::Failed(_)));
        assert!(open.is_empty(), "nothing is held of what ended");
        assert!(matches!(add(&mut open, 1, &part(1, "late", true)), Then::Failed(_)));
    }

    #[test]
    fn no_more_is_held_than_a_file_that_opens_and_than_a_few_faces() {
        let mut open = BTreeMap::new();
        let big = "a".repeat(MOST_BYTES);
        assert!(matches!(add(&mut open, 1, &part(0, &big, false)), Then::More));
        assert!(matches!(add(&mut open, 1, &part(1, "b", false)), Then::Failed(_)));
        assert!(open.is_empty());
        for face in 0..20 {
            add(&mut open, face, &part(0, "a", false));
        }
        assert_eq!(open.len(), MOST_OPEN);
        assert!(open.contains_key(&19));
    }
}
