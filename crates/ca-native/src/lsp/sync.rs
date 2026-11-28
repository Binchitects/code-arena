//! The open files as their language servers know them: a file of the folder (or outside it) whose language has a
//! ready server is opened in it (`didOpen`), its edits told as they are made (`didChange`: only what changed, in
//! UTF-16 positions, when the server takes that, else the whole text a moment after the typing), its saves
//! (`didSave`, with the text when asked) and its closing (`didClose`); a language picked for a tab, or a tab moved,
//! closes it and opens it again. The files changed on disk (`stats`, a file made, moved or deleted) are told to the
//! servers that registered for them (`workspace/didChangeWatchedFiles`). `flush` sends what is waiting at once: a
//! part asks it before it asks a server about a file. What every part has (`register`, `take`) is said in `ext.rs`.

// The API is for the language server parts to come (completion, navigation, actions).
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalWith};
use floem::views::editor::core::xi_rope::{Rope, RopeDelta};
use floem::views::editor::text::Document;
use floem::views::editor::text_document::TextDocument;
use serde_json::{Value, json};

use super::client;
use crate::state::{Send, Ui};

/// How long the whole text waits after a key, for a server that takes nothing smaller.
const FULL_AFTER: Duration = Duration::from_millis(150);

/// How a server takes a document's changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Never,
    Full,
    Incremental,
}

/// What a server's `textDocumentSync` asks: its changes, whether it is told of opening and closing, and of saving
/// (with the text or not).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sync {
    pub how: How,
    pub open_close: bool,
    pub save: Option<bool>,
}

fn how_of(n: Option<i64>) -> How {
    match n {
        Some(2) => How::Incremental,
        Some(1) => How::Full,
        _ => How::Never,
    }
}

/// A server's `textDocumentSync`, a number or an object.
pub fn sync_of(caps: &Value) -> Sync {
    let s = &caps["textDocumentSync"];
    if let Some(n) = s.as_i64() {
        return Sync { how: how_of(Some(n)), open_close: n != 0, save: Some(false) };
    }
    let how = how_of(s["change"].as_i64());
    let save = match &s["save"] {
        Value::Bool(true) => Some(false),
        Value::Object(o) => Some(o.get("includeText").and_then(Value::as_bool).unwrap_or(false)),
        _ => None,
    };
    Sync { how, open_close: s["openClose"].as_bool().unwrap_or(how != How::Never), save }
}

/// An offset of a text as LSP's position: its line, and the UTF-16 units before it on that line.
pub fn position(text: &Rope, offset: usize) -> Value {
    let offset = offset.min(text.len());
    let line = text.line_of_offset(offset);
    let start = text.offset_of_line(line);
    let character = text.slice_to_cow(start..offset).encode_utf16().count();
    json!({"line": line, "character": character})
}

/// One edit of a text as a change of `didChange`: the range it replaced in the text before it, and what is there
/// now; and the text after it.
pub fn change_of(old: &Rope, delta: &RopeDelta) -> (Value, Rope) {
    let (iv, len) = delta.summary();
    let (from, to) = (iv.start.min(old.len()), iv.end.min(old.len()));
    let new = delta.apply(old);
    let end = (from + len).min(new.len());
    let text = new.slice_to_cow(from..end).to_string();
    let change = json!({"range": {"start": position(old, from), "end": position(old, to)}, "text": text});
    (change, new)
}

/// LSP's position in a text as an offset: its line's start and the UTF-16 units after it (past the line's end: its
/// end; past the last line: the text's end).
pub fn offset(text: &Rope, pos: &Value) -> usize {
    let line = pos["line"].as_u64().unwrap_or(0) as usize;
    let last = text.line_of_offset(text.len());
    if line > last {
        return text.len();
    }
    let start = text.offset_of_line(line);
    let end = if line == last { text.len() } else { text.offset_of_line(line + 1) };
    let content = text.slice_to_cow(start..end);
    let content = content.trim_end_matches(['\n', '\r']);
    let mut units = pos["character"].as_u64().unwrap_or(0) as usize;
    for (i, c) in content.char_indices() {
        if units < c.len_utf16() {
            return start + i;
        }
        units -= c.len_utf16();
    }
    start + content.len()
}

/// A URI of the driver's as a tab's path: a file of the folder by its path in it, one outside by its full path;
/// none for anything else.
pub fn path_of(uri: &str) -> Option<String> {
    let (rel, outside) = match (uri.strip_prefix("file:///"), uri.strip_prefix("outside://")) {
        (Some(r), _) => (r, false),
        (_, Some(r)) => (r, true),
        _ => return None,
    };
    let rel = rel.split(['#', '?']).next().unwrap_or(rel);
    let bytes = rel.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(out).ok()?;
    if outside { path.starts_with('/').then_some(path) } else { Some(path) }
}

/// A file's URI as the driver takes it: `file:///` and its path in the folder, `outside://` and a full path, each
/// percent-encoded as the driver encodes them; none for what is not a file on disk (`user:` files, a tab's own).
pub fn uri(path: &str) -> Option<String> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let scheme = path.split_once(':').is_some_and(|(s, _)| s.len() > 1 && !s.contains('/'));
    if scheme {
        return None;
    }
    if path.starts_with('/') {
        Some(format!("outside://{}", encode(path)))
    } else {
        Some(format!("file:///{}", encode(path)))
    }
}

fn encode(path: &str) -> String {
    let mut s = String::with_capacity(path.len() + 8);
    for &b in path.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// A file open in a server: its version, its text as the server has it, and the changes not yet sent.
struct Doc {
    server: String,
    lang: &'static str,
    uri: String,
    version: i64,
    doc: usize,
    text: Rope,
    sync: Sync,
    changes: Vec<Value>,
    full: bool,
    waiting: bool,
}

#[derive(Clone, Copy)]
struct Docs {
    open: RwSignal<Rc<RefCell<HashMap<String, Doc>>>>,
    hooked: RwSignal<Rc<RefCell<Vec<Weak<TextDocument>>>>>,
}

impl crate::ext::State for Docs {
    fn new(ui: Ui) -> Self {
        Docs {
            open: ui.scope.create_rw_signal(Rc::new(RefCell::new(HashMap::new()))),
            hooked: ui.scope.create_rw_signal(Rc::new(RefCell::new(Vec::new()))),
        }
    }
}

fn open(ui: Ui) -> Rc<RefCell<HashMap<String, Doc>>> {
    ui.state::<Docs>().open.get_untracked()
}

/// Whether a file is open in a server, and which.
pub fn opened_in(ui: Ui, path: &str) -> Option<String> {
    open(ui).borrow().get(path).map(|d| d.server.clone())
}

/// A file's version as its server has it.
pub fn version(ui: Ui, path: &str) -> Option<i64> {
    open(ui).borrow().get(path).map(|d| d.version)
}

/// The files of the window a server could be told of: each file's text in a tab, its language, its document.
fn wanted(ui: Ui, followed: bool) -> Vec<(String, &'static str, Rc<TextDocument>)> {
    let tabs: Vec<(String, Rc<TextDocument>)> = if followed {
        ui.tabs.with(|t| t.iter().filter(|t| t.is_file()).map(|t| (t.path.clone(), t.doc.clone())).collect())
    } else {
        ui.tabs.with_untracked(|t| t.iter().filter(|t| t.is_file()).map(|t| (t.path.clone(), t.doc.clone())).collect())
    };
    tabs.into_iter()
        .filter(|(p, _)| uri(p).is_some())
        .map(|(p, d)| {
            let lang = if followed { crate::language::id(ui, &p) } else { crate::language::now(ui, &p) };
            (p, lang, d)
        })
        .collect()
}

/// Sends a file's waiting changes now: one `didChange` with them all (or the whole text).
pub fn flush(ui: Ui, send: &Send, path: &str) {
    let told = {
        let docs = open(ui);
        let mut docs = docs.borrow_mut();
        let Some(d) = docs.get_mut(path) else { return };
        d.waiting = false;
        if d.changes.is_empty() && !d.full {
            return;
        }
        d.version += 1;
        let changes = if d.full { vec![json!({"text": d.text.to_string()})] } else { std::mem::take(&mut d.changes) };
        d.changes.clear();
        d.full = false;
        let params = json!({"textDocument": {"uri": d.uri, "version": d.version}, "contentChanges": changes});
        (d.server.clone(), params)
    };
    client::notify(ui, send, &told.0, "textDocument/didChange", told.1);
}

/// A document's edits followed, once for each document.
fn hook(ui: Ui, doc: &Rc<TextDocument>) {
    let hooked = ui.state::<Docs>().hooked.get_untracked();
    let new = {
        let mut h = hooked.borrow_mut();
        h.retain(|d| d.strong_count() > 0);
        let new = !h.iter().any(|d| d.as_ptr() == Rc::as_ptr(doc));
        if new {
            h.push(Rc::downgrade(doc));
        }
        new
    };
    if !new {
        return;
    }
    let weak = Rc::downgrade(doc);
    doc.add_on_update(move |u| {
        let Some(doc) = weak.upgrade() else { return };
        let id = Rc::as_ptr(&doc) as usize;
        let docs = open(ui);
        // An edit made while the documents are read elsewhere is not one of a file's text.
        let Ok(mut docs) = docs.try_borrow_mut() else { return };
        let now = doc.text();
        let mut later = Vec::new();
        for (path, d) in docs.iter_mut().filter(|(_, d)| d.doc == id) {
            match d.sync.how {
                How::Never => continue,
                How::Full => {
                    d.full = true;
                    d.text = now.clone();
                }
                How::Incremental => {
                    let mut told = false;
                    for delta in u.deltas() {
                        told = true;
                        let (change, new) = change_of(&d.text, delta);
                        d.changes.push(change);
                        d.text = new;
                    }
                    // Not the text as the document has it (an edit not told): the whole of it.
                    if !told || d.text.len() != now.len() {
                        d.changes.clear();
                        d.full = true;
                        d.text = now.clone();
                    }
                }
            }
            if !d.waiting {
                d.waiting = true;
                later.push((path.clone(), if d.full { FULL_AFTER } else { Duration::ZERO }));
            }
        }
        drop(docs);
        for (path, after) in later {
            // Sent after the edit, not while the document is being changed.
            floem::action::exec_after(after, move |_| {
                if let Some(send) = ui.out.try_get_untracked().flatten() {
                    flush(ui, &send, &path);
                }
            });
        }
    });
}

/// Opens a file in a server.
fn open_in(ui: Ui, send: &Send, server: &str, path: &str, lang: &'static str, doc: &Rc<TextDocument>) {
    let Some(uri) = uri(path) else { return };
    let sync = client::capabilities(ui, server).map(|c| sync_of(&c)).unwrap_or(sync_of(&json!(1)));
    hook(ui, doc);
    let text = doc.text();
    let params = json!({"textDocument": {"uri": uri, "languageId": lang, "version": 1, "text": text.to_string()}});
    open(ui).borrow_mut().insert(
        path.to_string(),
        Doc {
            server: server.to_string(),
            lang,
            uri,
            version: 1,
            doc: Rc::as_ptr(doc) as usize,
            text,
            sync,
            changes: Vec::new(),
            full: false,
            waiting: false,
        },
    );
    if sync.open_close {
        client::notify(ui, send, server, "textDocument/didOpen", params);
    }
}

fn close(ui: Ui, send: &Send, path: &str) {
    let Some(d) = open(ui).borrow_mut().remove(path) else { return };
    if d.sync.open_close {
        client::notify(ui, send, &d.server, "textDocument/didClose", json!({"textDocument": {"uri": d.uri}}));
    }
}

/// The files open in the servers made what the tabs say: the gone ones closed (and those whose language or
/// document changed), the new ones opened where a server is ready; the servers their languages want started.
fn reconcile(ui: Ui, send: &Send, want: &[(String, &'static str, Rc<TextDocument>)]) {
    let stale: Vec<String> = open(ui)
        .borrow()
        .iter()
        .filter(|(p, d)| !want.iter().any(|(wp, l, doc)| wp == *p && *l == d.lang && Rc::as_ptr(doc) as usize == d.doc))
        .map(|(p, _)| p.clone())
        .collect();
    for p in stale {
        close(ui, send, &p);
    }
    for (path, lang, doc) in want {
        if open(ui).borrow().contains_key(path) {
            continue;
        }
        if let Some(server) = client::ready_for(ui, lang) {
            open_in(ui, send, &server, path, lang, doc);
        }
    }
    let mut langs: Vec<&str> = want.iter().map(|(_, l, _)| *l).filter(|l| *l != crate::language::PLAIN).collect();
    langs.sort_unstable();
    langs.dedup();
    client::consider(ui, send, &langs);
}

/// The files open in the servers made what the tabs say now (a list of servers taken in).
pub fn again(ui: Ui, send: &Send) {
    let want = wanted(ui, false);
    reconcile(ui, send, &want);
}

/// A server is ready: the open files of its languages are opened in it.
pub fn ready(ui: Ui, send: &Send, server: &str) {
    for (path, lang, doc) in wanted(ui, false) {
        if open(ui).borrow().contains_key(&path) {
            continue;
        }
        if client::ready_for(ui, lang).as_deref() == Some(server) {
            open_in(ui, send, server, &path, lang, &doc);
        }
    }
}

/// A server ended: what was open in it is forgotten (opened again when it is ready again).
pub fn ended(ui: Ui, server: &str) {
    open(ui).borrow_mut().retain(|_, d| d.server != server);
}

/// The files changed on disk that a message says, with LSP's kinds (1 made, 2 changed, 3 deleted).
pub fn watched(m: &Value) -> Vec<(String, i64)> {
    let s = |k: &str| m[k].as_str().map(String::from);
    if !m["error"].is_null() {
        return Vec::new();
    }
    match m["type"].as_str().unwrap_or("") {
        "stats" => m["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|it| Some((it["path"].as_str()?.to_string(), if it["gone"] == true { 3 } else { 2 })))
            .collect(),
        "created" => s("path").map(|p| vec![(p, 1)]).unwrap_or_default(),
        "deleted" => s("path").map(|p| vec![(p, 3)]).unwrap_or_default(),
        "renamed" => [s("path").map(|p| (p, 3)), s("to").map(|p| (p, 1))].into_iter().flatten().collect(),
        _ => Vec::new(),
    }
}

/// What it adds to the window's registries, once at start: the open tabs followed (their files opened and closed
/// in the servers, the servers started).
pub fn register(ui: Ui, send: &Send) {
    let send = send.clone();
    let c = ui.state::<client::Clients>();
    // Made before the effect: a state's memos made while it runs would leave what it reads after them unfollowed.
    ui.state::<crate::language::Languages>();
    ui.state::<crate::trust::Trust>();
    ui.scope.create_effect(move |_| {
        c.servers.track();
        crate::trust::restricted(ui);
        let want = wanted(ui, true);
        floem::reactive::untrack(|| reconcile(ui, &send, &want));
    });
}

/// The session's messages that are this part's: a save (`didSave`), and the files changed on disk. Never taken
/// away.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    if m["type"] == "saved" && m["error"].is_null() {
        let Some(path) = m["path"].as_str() else { return false };
        flush(ui, send, path);
        let said = open(ui).borrow().get(path).and_then(|d| Some((d.server.clone(), d.uri.clone(), d.sync.save?)));
        if let Some((server, uri, with_text)) = said {
            let mut params = json!({"textDocument": {"uri": uri}});
            if with_text && let Some(tab) = ui.tab(path) {
                params["text"] = json!(tab.text());
            }
            client::notify(ui, send, &server, "textDocument/didSave", params);
        }
        return false;
    }
    let changed = watched(m);
    if changed.is_empty() {
        return false;
    }
    let changes: Vec<Value> =
        changed.iter().filter_map(|(p, kind)| Some(json!({"uri": uri(p)?, "type": kind}))).collect();
    for server in client::ready_servers(ui) {
        if client::registered(ui, &server, "workspace/didChangeWatchedFiles") {
            client::notify(ui, send, &server, "workspace/didChangeWatchedFiles", json!({"changes": changes}));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use floem::views::editor::core::xi_rope::{Delta, Interval};

    use super::*;

    #[test]
    fn a_position_counts_utf16_units_on_its_line() {
        let text = Rope::from("ab\nhé😀x\n");
        assert_eq!(position(&text, 0), json!({"line": 0, "character": 0}));
        assert_eq!(position(&text, 3), json!({"line": 1, "character": 0}));
        // h (1) + é (1) + 😀 (2): x is at 4, its byte offset 3 + 1 + 2 + 4.
        assert_eq!(position(&text, 3 + 1 + 2 + 4), json!({"line": 1, "character": 4}));
        assert_eq!(position(&text, 999), json!({"line": 2, "character": 0}));
    }

    #[test]
    fn an_edit_is_the_range_it_replaced_and_its_new_text() {
        let old = Rope::from("fn main() {\n    😀 old\n}\n");
        let at = old.to_string().find("old").unwrap_or(0);
        let delta = Delta::simple_edit(Interval::new(at, at + 3), Rope::from("new text"), old.len());
        let (change, new) = change_of(&old, &delta);
        assert_eq!(new.to_string(), "fn main() {\n    😀 new text\n}\n");
        assert_eq!(
            change,
            json!({"range": {"start": {"line": 1, "character": 7}, "end": {"line": 1, "character": 10}}, "text": "new text"})
        );
        let delete = Delta::simple_edit(Interval::new(0, 3), Rope::from(""), new.len());
        let (change, _) = change_of(&new, &delete);
        assert_eq!(change["text"], "");
        assert_eq!(change["range"]["end"], json!({"line": 0, "character": 3}));
    }

    #[test]
    fn a_servers_sync_is_a_number_or_an_object() {
        assert_eq!(
            sync_of(&json!({"textDocumentSync": 2})),
            Sync { how: How::Incremental, open_close: true, save: Some(false) }
        );
        let o = json!({"textDocumentSync": {"openClose": true, "change": 1, "save": {"includeText": true}}});
        assert_eq!(sync_of(&o), Sync { how: How::Full, open_close: true, save: Some(true) });
        assert_eq!(sync_of(&json!({"textDocumentSync": {"change": 2}})).save, None);
        assert_eq!(sync_of(&json!({})).how, How::Never);
    }

    #[test]
    fn a_position_is_an_offset_again() {
        let text = Rope::from("ab\nhé😀x\nlast");
        for at in [0, 2, 3, 4, 6, 10, 11, 12, 16] {
            assert_eq!(offset(&text, &position(&text, at)), at, "at {at}");
        }
        assert_eq!(offset(&text, &json!({"line": 0, "character": 99})), 2);
        assert_eq!(offset(&text, &json!({"line": 9, "character": 0})), text.len());
    }

    #[test]
    fn a_uri_is_a_path_again() {
        assert_eq!(path_of("file:///src/a%20b.rs").as_deref(), Some("src/a b.rs"));
        assert_eq!(path_of("outside:///usr/include/x.h").as_deref(), Some("/usr/include/x.h"));
        assert_eq!(path_of("file:///src/x.rs#L3").as_deref(), Some("src/x.rs"));
        assert_eq!(path_of("https://x.y"), None);
        assert_eq!(uri("dir/ü #.rs").and_then(|u| path_of(&u)).as_deref(), Some("dir/ü #.rs"));
    }

    #[test]
    fn a_files_uri_is_the_drivers_form() {
        assert_eq!(uri("src/a b.rs").as_deref(), Some("file:///src/a%20b.rs"));
        assert_eq!(uri("/usr/include/x.h").as_deref(), Some("outside:///usr/include/x.h"));
        assert_eq!(uri("user:settings.json"), None);
        assert_eq!(uri(""), None);
    }

    #[test]
    fn the_files_changed_on_disk_are_said_with_their_kinds() {
        let stats =
            json!({"type": "stats", "items": [{"path": "a.rs", "modified": 3}, {"path": "b.rs", "gone": true}]});
        assert_eq!(watched(&stats), vec![("a.rs".into(), 2), ("b.rs".into(), 3)]);
        assert_eq!(
            watched(&json!({"type": "renamed", "path": "a", "to": "b"})),
            vec![("a".into(), 3), ("b".into(), 1)]
        );
        assert!(watched(&json!({"type": "created", "path": "a", "error": "no"})).is_empty());
    }
}
