//! A language server's hover, as VS Code's: the pointer resting on a word asks the file's server
//! (`textDocument/hover`) and its Markdown is shown in the editor's hover (`decor.rs`), under what the marks there
//! say (a problem's message). The hover asked before is cancelled when another word is.

use std::cell::RefCell;

use serde_json::json;

use super::super::{client, sync};
use super::{markdown, server_with};
use crate::state::{Send, Ui};

thread_local! {
    /// The hover asked last (its server and id): cancelled when another is asked.
    static ASKED: RefCell<Option<(String, i64)>> = const { RefCell::new(None) };
}

/// The capabilities told, and the editor's hover source.
pub fn register(_ui: Ui, send: &Send) {
    client::add_capabilities(|caps| {
        caps["textDocument"]["hover"] =
            json!({"dynamicRegistration": false, "contentFormat": ["markdown", "plaintext"]});
    });
    let send = send.clone();
    crate::decor::hover_source(move |ui, editor, path, offset, done| {
        if let Some((server, id)) = ASKED.with(|a| a.borrow_mut().take()) {
            client::cancel(ui, &send, &server, id);
        }
        let Some((server, uri)) = server_with(ui, path, "hoverProvider") else { return done(ui, Vec::new()) };
        sync::flush(ui, &send, path);
        let text = editor.doc().text();
        let params = json!({"textDocument": {"uri": uri}, "position": sync::position(&text, offset)});
        let id = client::request(ui, &send, &server, "textDocument/hover", params, move |ui, _, r| {
            ASKED.with(|a| a.borrow_mut().take());
            done(ui, r.ok().map(|v| markdown(&v["contents"])).unwrap_or_default())
        });
        if let Some(id) = id {
            ASKED.with(|a| *a.borrow_mut() = Some((server, id)));
        }
    });
}
