//! What a language server says about the code at the caret or the pointer, as VS Code shows it: its suggestions in
//! the suggest widget (`features/completion.rs`), its hover under the pointer (`features/hover.rs`), the
//! parameters of the call typed in (`features/signature.rs`) and the other places of the symbol at the caret
//! (`features/highlights.rs`). Each asks the ready server of the file's language, when it said it can, after the
//! file's waiting changes are sent (`sync::flush`). What every part has (`register`, `take`) is said in `ext.rs`.

use std::ops::Range;

use floem::keyboard::{Key, Modifiers};
use floem::reactive::{SignalUpdate, SignalWith};
use floem::views::editor::Editor;
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::core::xi_rope::Rope;
use serde_json::Value;

use super::{client, sync};
use crate::state::{Send, Ui};

mod completion;
mod highlights;
mod hover;
mod signature;

/// The ready server of a file's language that has a capability, with its URI as the server knows it.
fn server_with(ui: Ui, path: &str, capability: &str) -> Option<(String, String)> {
    let server = client::server_for(ui, path)?;
    let caps = client::capabilities(ui, &server)?;
    if caps[capability].is_null() || caps[capability] == false {
        return None;
    }
    Some((server, sync::uri(path)?))
}

/// An LSP range of a text as its byte offsets.
fn range_of(text: &Rope, range: &Value) -> Range<usize> {
    let (from, to) = (sync::offset(text, &range["start"]), sync::offset(text, &range["end"]));
    from.min(to)..to.max(from)
}

/// Markdown of a server's documentation: a MarkupContent (its value; plain text as it is), a MarkedString (a
/// string, or code in a language), or a list of them, one text each; empty ones left out.
fn markdown(v: &Value) -> Vec<String> {
    let one = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => {
                match (o.get("language").and_then(Value::as_str), o.get("value").and_then(Value::as_str)) {
                    (Some(lang), Some(code)) => format!("```{lang}\n{code}\n```"),
                    (None, Some(text)) => text.to_string(),
                    _ => String::new(),
                }
            }
            _ => String::new(),
        }
    };
    let all = match v {
        Value::Array(a) => a.iter().map(one).collect(),
        Value::Null => Vec::new(),
        v => vec![one(v)],
    };
    all.into_iter().filter(|t| !t.trim().is_empty()).collect()
}

/// A server's text edits (made against `asked`, the text it was asked about) put in the editor now: those before
/// `from` where they were, those from `to` on moved by what the text grew since; one that overlaps the text
/// between (where the suggestion went in) is left out.
fn apply_edits(editor: &Editor, asked: &Rope, edits: &[Value], from: usize, to: usize) {
    let grown = editor.doc().text().len() as isize - asked.len() as isize;
    let mut put: Vec<(Range<usize>, String)> = edits
        .iter()
        .filter_map(|e| {
            let r = range_of(asked, &e["range"]);
            let text = e["newText"].as_str()?.to_string();
            if r.end <= from {
                Some((r, text))
            } else if r.start >= to {
                let at = |o: usize| (o as isize + grown).max(0) as usize;
                Some((at(r.start)..at(r.end), text))
            } else {
                None
            }
        })
        .collect();
    if put.is_empty() {
        return;
    }
    put.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let caret = editor.cursor.with_untracked(|c| c.offset());
    // The caret stays after the text it was after, as the edits before it change its offset.
    let before: isize =
        put.iter().filter(|(r, _)| r.end <= caret).map(|(r, t)| t.len() as isize - r.len() as isize).sum();
    let mut edits = put.iter().map(|(r, t)| (Selection::region(r.start, r.end), t.as_str()));
    editor.doc().edit(&mut edits, EditType::Completion);
    let at = (caret as isize + before).max(0) as usize;
    editor.cursor.update(|c| c.set_insert(Selection::caret(at)));
}

/// A key pressed in the editor before its keymap has it (after the suggest widget's): the parameter hints' keys.
pub fn key(ui: Ui, key: &Key, mods: Modifiers) -> bool {
    signature::key(ui, key, mods)
}

/// What it adds to the window's registries, once at start: each feature's capabilities, providers and views.
pub fn register(ui: Ui, send: &Send) {
    completion::register(ui, send);
    hover::register(ui, send);
    signature::register(ui, send);
    highlights::register(ui, send);
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
pub(super) mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use floem::reactive::SignalUpdate;
    use floem::views::editor::text::SimpleStyling;
    use serde_json::json;

    use super::*;

    pub type Sent = Rc<RefCell<Vec<Value>>>;

    /// What was sent to the server since the last look, by method.
    pub fn to_server(asked: &Sent, method: &str) -> Vec<Value> {
        std::mem::take(&mut *asked.borrow_mut())
            .into_iter()
            .filter(|m| m["type"] == "lsp_send" && m["msg"]["method"] == method)
            .map(|m| m["msg"].clone())
            .collect()
    }

    pub fn from_server(ui: Ui, send: &Send, client: &str, msg: Value) {
        ui.take(&json!({"type": "lsp_msg", "server": "rust-analyzer", "client": client, "msg": msg}), send);
    }

    /// A window with this part, `src/main.rs` (its text) open in an editor on screen and its server ready with
    /// these capabilities: the window's client id, and what the server was told at its start.
    pub fn ready(text: &str, caps: Value) -> (Ui, Send, Sent, String, Value, Editor) {
        let ui = Ui::new();
        let asked: Sent = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v: Value| to.borrow_mut().push(v));
        ui.out.set(Some(send.clone()));
        sync::register(ui, &send);
        register(ui, &send);
        ui.take(&json!({"type": "file", "path": "src/main.rs", "text": text, "modified": 1}), &send);
        let item = json!({"id": "rust-analyzer", "name": "rust-analyzer", "languages": ["rust"], "found": true,
            "state": "stopped", "settings": {}});
        ui.take(&json!({"type": "lsp_servers", "items": [item], "trusted": true}), &send);
        let start = asked.borrow().iter().find(|m| m["type"] == "lsp_start").cloned().expect("started");
        let client = start["client"].as_str().expect("client").to_string();
        ui.take(&json!({"type": "lsp_state", "server": "rust-analyzer", "client": client, "state": "running"}), &send);
        let init = to_server(&asked, "initialize").remove(0);
        from_server(ui, &send, &client, json!({"id": init["id"], "result": {"capabilities": caps}}));
        asked.borrow_mut().clear();
        crate::icons::load();
        let doc = ui.tab("src/main.rs").expect("open").doc;
        let editor = Editor::new(ui.scope, doc, Rc::new(SimpleStyling::new()), false);
        ui.live.set(Some(("src/main.rs".to_string(), editor.clone())));
        (ui, send, asked, client, init["params"]["capabilities"].clone(), editor)
    }

    #[test]
    fn documentation_of_every_shape_is_markdown() {
        assert_eq!(markdown(&json!("plain")), vec!["plain"]);
        assert_eq!(markdown(&json!({"kind": "markdown", "value": "**b**"})), vec!["**b**"]);
        assert_eq!(markdown(&json!({"language": "rust", "value": "fn f()"})), vec!["```rust\nfn f()\n```"]);
        assert_eq!(markdown(&json!(["a", {"language": "c", "value": "int x"}, ""])), vec!["a", "```c\nint x\n```"]);
        assert!(markdown(&Value::Null).is_empty());
    }

    #[test]
    fn a_range_is_byte_offsets_in_utf16_columns() {
        let text = Rope::from("aé😀b\nxy");
        let r = range_of(&text, &json!({"start": {"line": 0, "character": 2}, "end": {"line": 0, "character": 4}}));
        assert_eq!(&text.slice_to_cow(r).to_string(), "😀");
        let r = range_of(&text, &json!({"start": {"line": 1, "character": 1}, "end": {"line": 1, "character": 9}}));
        assert_eq!(r, 10..11);
    }
}
