//! The text of a document as the window shows it, kept from what the window tells its server: the text it opened it
//! with and the changes since. A question of the agent's about a line is asked where that line is in this text, which
//! may hold changes that are not saved yet.
//!
//! The changes are only kept as they come, and put into the text when it is asked for (or when they would become slow
//! to put in): a key typed costs nothing here.

use serde_json::Value;

/// The bytes that may be gone through to put the kept changes into the text before that is done.
const FOLD: usize = 64 * 1024 * 1024;

/// Past this the text is let go of: a change of thousands of places in a big file.
const TOO_MUCH: usize = 512 * 1024 * 1024;

/// One document's text, or none once it is not known any more (until the window sends it whole again).
#[derive(Default)]
pub struct Shown {
    text: Option<String>,
    changes: Vec<Value>,
}

impl Shown {
    pub fn new(text: &str) -> Shown {
        Shown { text: Some(text.to_string()), changes: Vec::new() }
    }

    /// What a `didChange` says.
    pub fn changed(&mut self, changes: &Value) {
        for c in changes.as_array().into_iter().flatten() {
            if c["range"].is_object() {
                if self.text.is_some() {
                    self.changes.push(c.clone());
                }
            } else {
                self.text = c["text"].as_str().map(str::to_string);
                self.changes.clear();
            }
        }
        let cost = self.changes.len().saturating_mul(self.text.as_ref().map_or(0, String::len));
        if cost > TOO_MUCH {
            self.text = None;
            self.changes.clear();
        } else if cost > FOLD {
            self.fold();
        }
    }

    /// The text as it is now.
    pub fn text(&mut self) -> Option<String> {
        self.fold();
        self.text.clone()
    }

    fn fold(&mut self) {
        let Some(text) = &mut self.text else { return };
        for c in std::mem::take(&mut self.changes) {
            let from = offset(text, &c["range"]["start"]);
            let to = offset(text, &c["range"]["end"]).max(from);
            text.replace_range(from..to, c["text"].as_str().unwrap_or(""));
        }
    }
}

/// The protocol's position (a line, and UTF-16 units in it) as a place in the text: past a line's end its end, past
/// the last line the text's.
fn offset(text: &str, at: &Value) -> usize {
    let line = at["line"].as_u64().unwrap_or(0) as usize;
    let start = match line {
        0 => 0,
        n => match text.match_indices('\n').nth(n - 1) {
            Some((i, _)) => i + 1,
            None => return text.len(),
        },
    };
    let content = text[start..].split('\n').next().unwrap_or("");
    let mut units = at["character"].as_u64().unwrap_or(0) as usize;
    for (i, c) in content.char_indices() {
        if units < c.len_utf16() {
            return start + i;
        }
        units -= c.len_utf16();
    }
    start + content.len()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn change(from: (u64, u64), to: (u64, u64), text: &str) -> Value {
        json!({"range": {"start": {"line": from.0, "character": from.1}, "end": {"line": to.0, "character": to.1}}, "text": text})
    }

    #[test]
    fn the_changes_are_put_in_one_after_the_other_in_utf_16_units() {
        let mut s = Shown::new("a😀b\r\nsecond\nlast");
        s.changed(&json!([change((0, 3), (0, 4), "XY"), change((1, 0), (2, 0), "")]));
        s.changed(&json!([change((9, 9), (9, 9), "!")]));
        assert_eq!(s.text().as_deref(), Some("a😀XY\r\nlast!"));
        s.changed(&json!([{"text": "whole"}, change((0, 0), (0, 1), "W")]));
        assert_eq!(s.text().as_deref(), Some("Whole"));
    }

    #[test]
    fn a_text_too_slow_to_follow_is_let_go_of_until_it_comes_whole() {
        let mut s = Shown::new(&"x".repeat(1024 * 1024));
        let many: Vec<Value> = (0..600).map(|_| change((0, 0), (0, 0), "y")).collect();
        s.changed(&json!(many));
        assert_eq!(s.text(), None);
        s.changed(&json!([change((0, 0), (0, 0), "z")]));
        assert_eq!(s.text(), None);
        s.changed(&json!([{"text": "again"}]));
        assert_eq!(s.text().as_deref(), Some("again"));
    }
}
