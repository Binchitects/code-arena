//! Going about the code with a language server, as VS Code: Go to Definition (F12), Declaration, Type Definition
//! and Implementations (Ctrl+F12), each also as a peek (Alt+F12, Ctrl+Shift+F12); Go to References (Shift+F12) in
//! the peek; Rename Symbol (F2), its name asked for in a box under the word (`prepareRename` first when the server
//! has it) and its edits put in every file they are in; the file's symbols for Go to Symbol in Editor and the
//! Outline (`outline::finder`); and the server's `window/showDocument`.
//!
//! One place found is gone to; several are shown in the peek (`peek.rs`), as VS Code's
//! `editor.gotoLocation.multiple*` say by default. Places outside the folder are kept only when there are none in
//! it. Each request is about the text as it is now (its changes sent first, `sync::flush`); an answer that comes
//! once the file was edited again, or another file shown, is let go.
//!
//! Files a peek or a rename names that have no tab are read without one (`read`): the session's `file` reply for
//! them is taken here, never opened as a tab. The peek's are kept, the last 30, until the file changes on disk.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::core::xi_rope::Rope;
use floem::views::editor::text::Document;
use floem::views::editor::text_document::TextDocument;
use serde_json::{Value, json};

use super::{client, sync};
use crate::commands::{self, command};
use crate::outline::{Kind, Symbol};
use crate::state::{Send, Ui};
use crate::widgets::toast;

pub const DEFINITION: &str = "editor.action.revealDefinition";
pub const PEEK_DEFINITION: &str = "editor.action.peekDefinition";
pub const DECLARATION: &str = "editor.action.revealDeclaration";
pub const PEEK_DECLARATION: &str = "editor.action.peekDeclaration";
pub const TYPE_DEFINITION: &str = "editor.action.goToTypeDefinition";
pub const PEEK_TYPE_DEFINITION: &str = "editor.action.peekTypeDefinition";
pub const IMPLEMENTATION: &str = "editor.action.goToImplementation";
pub const PEEK_IMPLEMENTATION: &str = "editor.action.peekImplementation";
pub const REFERENCES: &str = "editor.action.goToReferences";
pub const RENAME: &str = "editor.action.rename";

/// How many files read for a peek are kept.
pub const KEPT: usize = 30;

/// A place a server named: a file (as a tab's path) and a range in LSP's terms (lines from 0, UTF-16 units).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    pub from: (usize, usize),
    pub to: (usize, usize),
}

/// What is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Definition,
    Declaration,
    TypeDefinition,
    Implementation,
    References,
}

impl Goal {
    pub fn method(self) -> &'static str {
        match self {
            Goal::Definition => "textDocument/definition",
            Goal::Declaration => "textDocument/declaration",
            Goal::TypeDefinition => "textDocument/typeDefinition",
            Goal::Implementation => "textDocument/implementation",
            Goal::References => "textDocument/references",
        }
    }

    /// The server's capability that says it answers.
    pub fn capability(self) -> &'static str {
        match self {
            Goal::Definition => "definitionProvider",
            Goal::Declaration => "declarationProvider",
            Goal::TypeDefinition => "typeDefinitionProvider",
            Goal::Implementation => "implementationProvider",
            Goal::References => "referencesProvider",
        }
    }

    /// What one of them is called, and several, as the peek's title counts them.
    pub fn words(self) -> (&'static str, &'static str) {
        match self {
            Goal::Definition => ("definition", "definitions"),
            Goal::Declaration => ("declaration", "declarations"),
            Goal::TypeDefinition => ("type definition", "type definitions"),
            Goal::Implementation => ("implementation", "implementations"),
            Goal::References => ("reference", "references"),
        }
    }

    /// VS Code's words when nothing is found for the word at the caret.
    pub fn none_found(self, word: &str) -> String {
        if word.is_empty() {
            return "No results".into();
        }
        let what = if self == Goal::References { "references" } else { self.words().0 };
        format!("No {what} found for '{word}'")
    }
}

/// An LSP range's start and end as (line, character).
fn range_of(r: &Value) -> Option<((usize, usize), (usize, usize))> {
    let p = |v: &Value| Some((v["line"].as_u64()? as usize, v["character"].as_u64()? as usize));
    Some((p(&r["start"])?, p(&r["end"]).or_else(|| p(&r["start"]))?))
}

/// The places of a definition's or references' answer: none, a `Location`, `Location`s or `LocationLink`s (their
/// target's name, else the whole target). Each once, in the order said; those outside the folder only when there
/// are none in it.
pub fn places_of(result: &Value) -> Vec<Place> {
    let one = |v: &Value| -> Option<Place> {
        let (uri, range) = match v.get("targetUri") {
            Some(uri) => (uri, v.get("targetSelectionRange").filter(|r| !r.is_null()).unwrap_or(&v["targetRange"])),
            None => (&v["uri"], &v["range"]),
        };
        let path = sync::path_of(uri.as_str()?)?;
        let (from, to) = range_of(range)?;
        Some(Place { path, from, to })
    };
    let all: Vec<Place> = match result {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Object(_) => one(result).into_iter().collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<Place> = Vec::with_capacity(all.len());
    for p in all {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.iter().any(|p| !p.path.starts_with('/')) {
        out.retain(|p| !p.path.starts_with('/'));
    }
    out
}

/// The word around a byte offset of a line (letters, digits, `_` and `$`), as a byte range; none off a word.
pub fn word_at(line: &str, at: usize) -> Option<(usize, usize)> {
    let is = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let at = at.min(line.len());
    let start = line[..at].char_indices().rev().take_while(|(_, c)| is(*c)).last().map_or(at, |(i, _)| i);
    let end = line[at..].char_indices().find(|(_, c)| !is(*c)).map_or(line.len(), |(i, _)| at + i);
    (end > start).then_some((start, end))
}

/// A UTF-16 column of a line as its column in characters, from 1 (what `quick_modes::open_at` takes).
pub fn column_of(line: &str, units: usize) -> usize {
    let mut left = units;
    let mut n = 0;
    for c in line.chars() {
        if left < c.len_utf16() {
            break;
        }
        left -= c.len_utf16();
        n += 1;
    }
    n + 1
}

// ---- The edits of a rename ----

/// The edits a `WorkspaceEdit` makes in one file: ranges (LSP positions, as `{line, character}`) and their new text.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEdit {
    pub path: String,
    pub edits: Vec<(Value, Value, String)>,
}

/// A `WorkspaceEdit`'s text edits by file (its `documentChanges` when it has them, else its `changes`), and how many
/// of its other changes (files made, renamed, deleted; edits of what is not a file) are left out.
pub fn edits_of(edit: &Value) -> (Vec<FileEdit>, usize) {
    let mut out: Vec<FileEdit> = Vec::new();
    let mut skipped = 0;
    let mut add = |uri: &str, edits: &Value, skipped: &mut usize| {
        let Some(path) = sync::path_of(uri) else {
            *skipped += 1;
            return;
        };
        let list: Vec<(Value, Value, String)> = edits
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let text = e["newText"].as_str()?;
                        Some((e["range"]["start"].clone(), e["range"]["end"].clone(), text.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        match out.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(list),
            None => out.push(FileEdit { path, edits: list }),
        }
    };
    if let Some(changes) = edit["documentChanges"].as_array() {
        for c in changes {
            match c["textDocument"]["uri"].as_str() {
                Some(uri) if c.get("kind").is_none() => add(uri, &c["edits"], &mut skipped),
                _ => skipped += 1,
            }
        }
    } else if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            add(uri, edits, &mut skipped);
        }
    }
    out.retain(|f| !f.edits.is_empty());
    (out, skipped)
}

/// A file's edits as byte ranges of its text, in order, any that overlaps one before it left out.
pub fn offsets(text: &Rope, edits: &[(Value, Value, String)]) -> Vec<(usize, usize, String)> {
    let mut all: Vec<(usize, usize, String)> = edits
        .iter()
        .map(|(a, b, t)| {
            let (a, b) = (sync::offset(text, a), sync::offset(text, b));
            (a.min(b), a.max(b), t.clone())
        })
        .collect();
    all.sort_by_key(|(a, b, _)| (*a, *b));
    let mut out: Vec<(usize, usize, String)> = Vec::with_capacity(all.len());
    for e in all {
        if out.last().is_none_or(|l| e.0 >= l.1) {
            out.push(e);
        }
    }
    out
}

/// A text with edits (byte ranges in order, from `offsets`) made.
pub fn apply(text: &str, edits: &[(usize, usize, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (a, b, t) in edits {
        let (a, b) = ((*a).clamp(at, text.len()), (*b).clamp(at, text.len()));
        out.push_str(&text[at..a]);
        out.push_str(t);
        at = b;
    }
    out.push_str(&text[at..]);
    out
}

// ---- Symbols ----

/// LSP's symbol kind as the Outline's.
pub fn kind_of(n: u64) -> Kind {
    match n {
        2..=4 => Kind::Module,
        5 | 9 => Kind::Class,
        6 => Kind::Method,
        7 | 8 | 20 | 22 | 24 => Kind::Field,
        10 => Kind::Enum,
        11 => Kind::Interface,
        12 | 25 => Kind::Function,
        14 => Kind::Constant,
        23 => Kind::Struct,
        26 => Kind::Type,
        _ => Kind::Variable,
    }
}

/// A `documentSymbol` answer as the file's symbols, in the order of their lines: `DocumentSymbol`s depth first by
/// their names' lines, or flat `SymbolInformation`s (their depth by the container they name). `line_of` gives a
/// line's text (from 0), for its detail.
pub fn symbols_of(result: &Value, line_of: &dyn Fn(usize) -> String) -> Vec<Symbol> {
    let mut out = Vec::new();
    fn walk(list: &[Value], depth: usize, line_of: &dyn Fn(usize) -> String, out: &mut Vec<Symbol>) {
        for s in list {
            let Some(name) = s["name"].as_str() else { continue };
            let range = if s["selectionRange"].is_object() { &s["selectionRange"] } else { &s["range"] };
            let line = range_of(range).map_or(0, |r| r.0.0);
            let kind = kind_of(s["kind"].as_u64().unwrap_or(13));
            out.push(Symbol {
                name: name.to_string(),
                kind,
                line: line + 1,
                depth,
                detail: crate::outline::detail_of(&line_of(line)),
            });
            if let Some(children) = s["children"].as_array() {
                walk(children, depth + 1, line_of, out);
            }
        }
    }
    let Some(list) = result.as_array() else { return out };
    if list.first().is_some_and(|s| s.get("location").is_some()) {
        let mut flat: Vec<(usize, &Value)> =
            list.iter().map(|s| (range_of(&s["location"]["range"]).map_or(0, |r| r.0.0), s)).collect();
        flat.sort_by_key(|(l, _)| *l);
        let mut names: Vec<(String, usize)> = Vec::new();
        for (line, s) in flat {
            let Some(name) = s["name"].as_str() else { continue };
            let depth = s["containerName"]
                .as_str()
                .and_then(|c| names.iter().rev().find(|(n, _)| n == c).map(|(_, d)| d + 1))
                .unwrap_or(0);
            names.push((name.to_string(), depth));
            out.push(Symbol {
                name: name.to_string(),
                kind: kind_of(s["kind"].as_u64().unwrap_or(13)),
                line: line + 1,
                depth,
                detail: crate::outline::detail_of(&line_of(line)),
            });
        }
        return out;
    }
    walk(list, 0, line_of, &mut out);
    out.sort_by_key(|s| s.line);
    out
}

// ---- The window's part ----

/// What is asked now, to let an older answer go; the files read without a tab; the rename's box.
#[derive(Clone, Copy)]
pub struct Nav {
    /// The server and the id of the last request asked for a place.
    asked: RwSignal<Option<(String, i64)>>,
    /// Counted each time a file read without a tab comes (what the peek's preview is built from).
    pub came: RwSignal<u64>,
    pub rename: RwSignal<Option<Rc<Renaming>>>,
}

impl crate::ext::State for Nav {
    fn new(ui: Ui) -> Self {
        Nav {
            asked: ui.scope.create_rw_signal(None),
            came: ui.scope.create_rw_signal(0),
            rename: ui.scope.create_rw_signal(None),
        }
    }
}

/// What is done with a file read without a tab: its text and when it was changed, or why it could not be read.
type Then = Box<dyn FnOnce(Ui, &Send, Result<(String, u64), String>)>;

/// A file read for a peek and kept.
pub struct Kept {
    pub doc: Rc<TextDocument>,
}

#[derive(Default)]
struct Files {
    /// The files asked for, with what to do with each once it comes.
    waiting: HashMap<String, Vec<Then>>,
    /// The peek's files, the last used last.
    kept: Vec<(String, Rc<Kept>)>,
}

thread_local! {
    static FILES: RefCell<Files> = RefCell::new(Files::default());
}

/// Reads a file without a tab: `then` is given its text once it comes.
pub fn read(send: &Send, path: &str, then: impl FnOnce(Ui, &Send, Result<(String, u64), String>) + 'static) {
    let first = FILES.with(|f| {
        let mut f = f.borrow_mut();
        let list = f.waiting.entry(path.to_string()).or_default();
        list.push(Box::new(then));
        list.len() == 1
    });
    if first {
        send(json!({"type": "open", "path": path}));
    }
}

/// A file's text no longer waited for here (it is being opened in a tab, whose text the reply is).
pub fn forget(path: &str) {
    FILES.with(|f| f.borrow_mut().waiting.remove(path));
}

/// A file's document as `doc_of` finds it, never asked for: its tab's, else the one kept (made the last used when
/// `touch`).
pub fn have(ui: Ui, path: &str, touch: bool) -> Option<(Rc<TextDocument>, bool)> {
    if let Some(tab) = ui.tab(path).filter(|t| t.is_file()) {
        return Some((tab.doc.clone(), true));
    }
    FILES.with(|f| {
        let mut f = f.borrow_mut();
        let at = f.kept.iter().position(|(p, _)| p == path)?;
        let doc = f.kept[at].1.doc.clone();
        if touch {
            let k = f.kept.remove(at);
            f.kept.push(k);
        }
        Some((doc, false))
    })
}

/// The document a peek shows a file from: its tab's (true: it may be edited there), else the one kept from reading
/// it; none while it is being read (asked for here; `Nav::came` is counted once it has come).
pub fn doc_of(ui: Ui, send: &Send, path: &str) -> Option<(Rc<TextDocument>, bool)> {
    if let Some(found) = have(ui, path, true) {
        return Some(found);
    }
    if FILES.with(|f| f.borrow().waiting.contains_key(path)) {
        return None;
    }
    // The reply's text is kept by `take`, which knows a peek asked for it.
    PEEKED.with(|p| p.borrow_mut().insert(path.to_string()));
    read(send, path, |_, _, _| {});
    None
}

thread_local! {
    /// The files being read for a peek.
    static PEEKED: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
}

/// A peek's file kept, the oldest let go past `KEPT`.
fn keep(ui: Ui, path: &str, text: String) {
    let doc = Rc::new(TextDocument::new(ui.scope, text));
    FILES.with(|f| {
        let mut f = f.borrow_mut();
        f.kept.retain(|(p, _)| p != path);
        f.kept.push((path.to_string(), Rc::new(Kept { doc })));
        while f.kept.len() > KEPT {
            f.kept.remove(0);
        }
    });
}

/// The live editor's file (a file's tab, on disk) and its editor.
fn live_file(ui: Ui) -> Option<(crate::state::Tab, floem::views::editor::Editor)> {
    let (path, editor) = ui.live.get_untracked()?;
    let tab = ui.tab(&path).filter(|t| t.is_file())?;
    sync::uri(&tab.path)?;
    Some((tab, editor))
}

/// Whether the live editor's file has a ready server that answers this.
fn serves(ui: Ui, capability: &str) -> bool {
    live_file(ui).is_some_and(|(tab, _)| client::serves(ui, &tab.path, capability))
}

/// A line of a text (from 0), without its line break; empty past the last.
pub fn line_text(text: &Rope, n: usize) -> String {
    let last = text.line_of_offset(text.len());
    if n > last {
        return String::new();
    }
    let start = text.offset_of_line(n);
    let end = if n == last { text.len() } else { text.offset_of_line(n + 1) };
    text.slice_to_cow(start..end).trim_end_matches(['\n', '\r']).to_string()
}

/// The word at the caret of an editor, and its byte range in the text.
fn caret_word(rope: &Rope, offset: usize) -> (String, Option<(usize, usize)>) {
    let line = rope.line_of_offset(offset);
    let start = rope.offset_of_line(line);
    let end = if line >= rope.line_of_offset(rope.len()) { rope.len() } else { rope.offset_of_line(line + 1) };
    let text = rope.slice_to_cow(start..end);
    let text = text.trim_end_matches(['\n', '\r']);
    match word_at(text, offset - start) {
        Some((a, b)) => (text[a..b].to_string(), Some((start + a, start + b))),
        None => (String::new(), None),
    }
}

/// Looks for what the caret is on: one place gone to (unless `peek`), several (or a peek) shown in the peek.
pub fn go(ui: Ui, send: &Send, goal: Goal, peek: bool) {
    let Some((tab, editor)) = live_file(ui) else { return };
    let Some(server) = client::server_for(ui, &tab.path) else { return };
    let path = tab.path.clone();
    sync::flush(ui, send, &path);
    let rope = tab.doc.text();
    let offset = editor.cursor.with_untracked(|c| c.offset()).min(rope.len());
    let (word, _) = caret_word(&rope, offset);
    let uri = sync::uri(&path).unwrap_or_default();
    let mut params = json!({"textDocument": {"uri": uri}, "position": sync::position(&rope, offset)});
    if goal == Goal::References {
        params["context"] = json!({"includeDeclaration": true});
    }
    let nav = ui.state::<Nav>();
    if let Some((s, id)) = nav.asked.get_untracked() {
        client::cancel(ui, send, &s, id);
    }
    let version = sync::version(ui, &path);
    let (asked_path, origin) = (path.clone(), editor.clone());
    let id = client::request(ui, send, &server, goal.method(), params, move |ui, send, got| {
        nav.asked.set(None);
        // Another file shown, or this one edited since: the answer is of what is no longer there.
        let still = ui.live.with_untracked(|l| l.as_ref().is_some_and(|(p, _)| *p == asked_path));
        if !still || sync::version(ui, &asked_path) != version {
            return;
        }
        let places = match got {
            Ok(v) => places_of(&v),
            Err(e) => {
                if e["code"].as_i64() != Some(client::NOT_RUNNING) && e["code"].as_i64() != Some(-32800) {
                    toast::info(ui, &goal.none_found(&word));
                }
                return;
            }
        };
        match places.len() {
            0 => {
                toast::info(ui, &goal.none_found(&word));
            }
            1 if !peek && goal != Goal::References => jump(ui, send, &places[0]),
            _ => crate::peek::show(ui, send, goal, places, asked_path, offset, origin),
        }
    });
    if let Some(id) = id {
        nav.asked.set(Some((server, id)));
    }
}

/// Goes to a place: its file shown (opened when it has no tab), the caret at its start.
pub fn jump(ui: Ui, send: &Send, p: &Place) {
    forget(&p.path);
    let col = match ui.tab(&p.path) {
        Some(tab) => {
            let rope = tab.doc.text();
            column_of(&line_text(&rope, p.from.0), p.from.1)
        }
        None => p.from.1 + 1,
    };
    crate::quick_modes::open_at(ui, send, &p.path, p.from.0 + 1, col);
}

/// Ctrl+click (Cmd+click on macOS) in a file's editor: Go to Definition of what was clicked, as VS Code's
/// `editor.multiCursorModifier` "alt" has it.
pub fn click(ui: Ui, e: &floem::event::Event) {
    let floem::event::Event::PointerDown(p) = e else { return };
    let m = p.modifiers;
    let ctrl = if cfg!(target_os = "macos") { m.meta() } else { m.control() };
    if !p.button.is_primary() || !ctrl || m.alt() || m.shift() || !serves(ui, Goal::Definition.capability()) {
        return;
    }
    crate::editor::tell(ui, |send| go(ui, send, Goal::Definition, false));
}

// ---- Rename ----

/// A rename being asked for: the file, the word's range in it, its old name, and the server.
pub struct Renaming {
    pub path: String,
    pub server: String,
    pub from: usize,
    pub old: String,
    pub position: Value,
    pub version: Option<i64>,
    pub editor: floem::views::editor::Editor,
}

/// F2: what may be renamed at the caret (asked of the server when it can say), then the box for its new name.
pub fn rename(ui: Ui, send: &Send) {
    let Some((tab, editor)) = live_file(ui) else { return };
    let Some(server) = client::server_for(ui, &tab.path) else { return };
    let path = tab.path.clone();
    sync::flush(ui, send, &path);
    let rope = tab.doc.text();
    let offset = editor.cursor.with_untracked(|c| c.offset()).min(rope.len());
    let position = sync::position(&rope, offset);
    let (word, range) = caret_word(&rope, offset);
    let version = sync::version(ui, &path);
    let caps = client::capabilities(ui, &server);
    let id = server.clone();
    let make = move |from: usize, _to: usize, old: String| Renaming {
        path: path.clone(),
        server: server.clone(),
        from,
        old,
        position: position.clone(),
        version,
        editor: editor.clone(),
    };
    let prepare = caps.is_some_and(|c| c["renameProvider"]["prepareProvider"] == true);
    if !prepare {
        match range {
            Some((a, b)) => show_box(ui, make(a, b, word)),
            None => {
                toast::info(ui, "The element can't be renamed.");
            }
        }
        return;
    }
    let uri = sync::uri(&tab.path).unwrap_or_default();
    let params = json!({"textDocument": {"uri": uri}, "position": sync::position(&rope, offset)});
    client::request(ui, send, &id, "textDocument/prepareRename", params, move |ui, _, got| {
        let r = match got {
            Ok(v) => v,
            Err(e) => {
                let why = e["message"].as_str().filter(|m| !m.is_empty()).unwrap_or("The element can't be renamed.");
                toast::info(ui, why);
                return;
            }
        };
        let range = if r.get("start").is_some() { Some(&r) } else { r.get("range") };
        let found = match (range.and_then(range_of), r["defaultBehavior"] == true) {
            (Some((a, b)), _) => {
                let (a, b) = (
                    sync::offset(&rope, &json!({"line": a.0, "character": a.1})),
                    sync::offset(&rope, &json!({"line": b.0, "character": b.1})),
                );
                let text = r["placeholder"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| rope.slice_to_cow(a..b).to_string());
                Some((a, b, text))
            }
            (None, true) => range_word(&rope, offset),
            _ => None,
        };
        match found {
            Some((a, b, text)) => show_box(ui, make(a, b, text)),
            None => {
                toast::info(ui, "The element can't be renamed.");
            }
        }
    });
}

fn range_word(rope: &Rope, offset: usize) -> Option<(usize, usize, String)> {
    let (word, range) = caret_word(rope, offset);
    range.map(|(a, b)| (a, b, word))
}

fn show_box(ui: Ui, r: Renaming) {
    let nav = ui.state::<Nav>();
    nav.rename.set(Some(Rc::new(r)));
}

/// The box closed; the editor has the keys again.
pub fn close_box(ui: Ui) {
    let nav = ui.state::<Nav>();
    let Some(r) = nav.rename.get_untracked() else { return };
    nav.rename.set(None);
    if let Some(id) = r.editor.editor_view_id.try_get_untracked().flatten() {
        id.request_focus();
    }
}

/// The new name taken: the server's edits asked for and made.
pub fn commit(ui: Ui, send: &Send, name: &str) {
    let Some(r) = ui.state::<Nav>().rename.get_untracked() else { return };
    close_box(ui);
    let name = name.trim();
    if name.is_empty() || name == r.old {
        return;
    }
    if sync::version(ui, &r.path) != r.version {
        toast::info(ui, "Rename was cancelled: the file changed.");
        return;
    }
    let uri = sync::uri(&r.path).unwrap_or_default();
    let params = json!({"textDocument": {"uri": uri}, "position": r.position, "newName": name});
    client::request(ui, send, &r.server, "textDocument/rename", params, move |ui, send, got| match got {
        Ok(Value::Null) => {
            toast::info(ui, "No result.");
        }
        Ok(edit) => apply_edit(ui, send, &edit),
        Err(e) => {
            let why = e["message"].as_str().filter(|m| !m.is_empty()).unwrap_or("Rename failed to compute edits");
            toast::error(ui, why);
        }
    });
}

/// A `WorkspaceEdit` made: in each file's tab when it has one (one undo there, the tab left with its changes),
/// else in the file read and saved.
pub fn apply_edit(ui: Ui, send: &Send, edit: &Value) {
    let (files, skipped) = edits_of(edit);
    for f in files {
        match ui.tab(&f.path).filter(|t| t.is_file()) {
            Some(tab) => {
                let edits = offsets(&tab.doc.text(), &f.edits);
                let made: Vec<(Selection, String)> =
                    edits.into_iter().map(|(a, b, t)| (Selection::region(a, b), t)).collect();
                let mut iter = made.iter().map(|(s, t)| (s.clone(), t.as_str()));
                tab.doc.edit(&mut iter, EditType::Other);
            }
            None => {
                let path = f.path.clone();
                read(send, &f.path, move |ui, send, got| match got {
                    Ok((text, modified)) => {
                        let edits = offsets(&Rope::from(text.as_str()), &f.edits);
                        let text = apply(&text, &edits);
                        send(json!({"type": "save", "path": path, "text": text, "modified": modified}));
                    }
                    Err(e) => {
                        toast::error(ui, &format!("Could not rename in {path}: {e}"));
                    }
                });
            }
        }
    }
    if skipped > 0 {
        toast::info(
            ui,
            &format!("{skipped} other change(s) of the rename (files made, renamed or deleted) were not made."),
        );
    }
}

/// The rename's box: under the word, its name chosen, Enter to rename and Escape to leave it.
fn rename_view(ui: Ui, send: Send) -> floem::AnyView {
    use floem::views::Decorators;
    let nav = ui.state::<Nav>();
    let t = ui.colors;
    floem::views::dyn_container(
        move || nav.rename.get(),
        move |r| {
            let Some(r) = r else { return floem::views::empty().into_any() };
            crate::peek::rename_box(ui, send.clone(), r, t).into_any()
        },
    )
    .style(|s| s.absolute())
    .into_any()
}

/// What it adds to the window's registries, once at start: the commands, the client's capabilities, the server's
/// `window/showDocument`, the rename's box and the symbols a server finds.
pub fn register(ui: Ui, _send: &Send) {
    use crate::menus::{GO, Menu, add as menu, item};
    let gotos = [
        (DEFINITION, "Go to Definition", Goal::Definition, false, ""),
        (PEEK_DEFINITION, "Peek Definition", Goal::Definition, true, "alt+f12"),
        (DECLARATION, "Go to Declaration", Goal::Declaration, false, ""),
        (PEEK_DECLARATION, "Peek Declaration", Goal::Declaration, true, ""),
        (TYPE_DEFINITION, "Go to Type Definition", Goal::TypeDefinition, false, ""),
        (PEEK_TYPE_DEFINITION, "Peek Type Definition", Goal::TypeDefinition, true, ""),
        (IMPLEMENTATION, "Go to Implementations", Goal::Implementation, false, "ctrl+f12"),
        (PEEK_IMPLEMENTATION, "Peek Implementations", Goal::Implementation, true, "ctrl+shift+f12"),
        (REFERENCES, "Go to References", Goal::References, true, ""),
    ];
    for (id, title, goal, peek, keys) in gotos {
        let cap = goal.capability();
        let mut c = command(id, "", title, move |ui, send| go(ui, send, goal, peek))
            .when(move |ui| serves(ui, cap))
            .enabled(move |ui| serves(ui, cap));
        if !keys.is_empty() {
            c = c.keys(keys);
        }
        commands::add(c);
    }
    commands::add(
        command(RENAME, "", "Rename Symbol", rename)
            .when(|ui| serves(ui, "renameProvider"))
            .enabled(|ui| serves(ui, "renameProvider")),
    );
    // The editor's right-click menu and the Go menu, as VS Code's.
    for (n, id) in [DEFINITION, TYPE_DEFINITION, IMPLEMENTATION, REFERENCES].into_iter().enumerate() {
        menu(Menu::EditorContext, item(id).group("navigation").order(n as i32 + 1));
    }
    menu(Menu::EditorContext, item(PEEK_DEFINITION).group("navigation").order(10).title("Peek Definition"));
    menu(Menu::EditorContext, item(RENAME).group("1_modification").order(1));
    for (n, id) in [DEFINITION, DECLARATION, TYPE_DEFINITION, IMPLEMENTATION, REFERENCES].into_iter().enumerate() {
        menu(Menu::TitleBar(GO), item(id).group("4_symbol_nav").order(n as i32 + 3));
    }
    client::add_capabilities(|caps| {
        let link = json!({"dynamicRegistration": false, "linkSupport": true});
        for k in ["definition", "declaration", "typeDefinition", "implementation"] {
            caps["textDocument"][k] = link.clone();
        }
        caps["textDocument"]["references"] = json!({"dynamicRegistration": false});
        caps["textDocument"]["rename"] = json!({"dynamicRegistration": false, "prepareSupport": true});
        caps["textDocument"]["documentSymbol"] = json!({
            "dynamicRegistration": false,
            "hierarchicalDocumentSymbolSupport": true,
            "symbolKind": {"valueSet": (1..=26).collect::<Vec<u32>>()},
        });
        caps["workspace"]["workspaceEdit"] = json!({"documentChanges": true});
        caps["window"]["showDocument"] = json!({"support": true});
    });
    client::on_request("window/showDocument", |ui, send, server, request, params| {
        let ok = params["external"] != true
            && params["uri"].as_str().and_then(sync::path_of).is_some_and(|path| {
                let line = params["selection"]["start"]["line"].as_u64().unwrap_or(0) as usize;
                let character = params["selection"]["start"]["character"].as_u64().unwrap_or(0) as usize;
                jump(ui, send, &Place { path, from: (line, character), to: (line, character) });
                true
            });
        client::reply(ui, send, server, request, Ok(json!({"success": ok})));
    });
    crate::outline::finder(find_symbols);
    crate::layers::add(crate::layers::Place::Over, "editor.rename", 21, rename_view);
    let _ = ui;
}

/// The file's symbols asked of its server when it has `documentSymbolProvider`; its grammar's when the server
/// fails.
fn find_symbols(ui: Ui, path: &str, text: &Rope, done: Box<dyn FnOnce(Vec<Symbol>)>) -> bool {
    let (Some(send), Some(uri)) = (ui.out.get_untracked(), sync::uri(path)) else { return false };
    if !client::serves(ui, path, "documentSymbolProvider") || sync::opened_in(ui, path).is_none() {
        return false;
    }
    let Some(server) = client::server_for(ui, path) else { return false };
    sync::flush(ui, &send, path);
    let (text, file) = (text.clone(), path.to_string());
    let slot = Rc::new(RefCell::new(Some(done)));
    let held = slot.clone();
    let params = json!({"textDocument": {"uri": uri}});
    let asked = client::request(ui, &send, &server, "textDocument/documentSymbol", params, move |ui, _, got| {
        let Some(done) = held.borrow_mut().take() else { return };
        let _ = ui;
        match got {
            Ok(v) if v.is_array() => {
                let line_of = |n: usize| line_text(&text, n);
                done(symbols_of(&v, &line_of));
            }
            _ => {
                let fallback = crate::outline::symbols(&file, &text.to_string());
                done(fallback);
            }
        }
    });
    if asked.is_none() {
        // Not running after all: the grammar's, as though it had not been asked.
        return slot.borrow_mut().take().is_none();
    }
    true
}

/// The session's messages that are this part's: a file read without a tab (taken away from the rest of the window,
/// which would open a tab for it); a file changed on disk lets go of the copy kept of it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "file" => {
            let path = m["path"].as_str().unwrap_or("");
            let Some(waiting) = FILES.with(|f| f.borrow_mut().waiting.remove(path)) else { return false };
            let got = match m["error"].as_str() {
                Some(e) => Err(e.to_string()),
                None => Ok((m["text"].as_str().unwrap_or("").to_string(), m["modified"].as_u64().unwrap_or(0))),
            };
            if PEEKED.with(|p| p.borrow_mut().remove(path))
                && let Ok((text, _)) = &got
            {
                keep(ui, path, text.clone());
                ui.state::<Nav>().came.update(|n| *n += 1);
            }
            for then in waiting {
                then(ui, send, got.clone());
            }
            true
        }
        "saved" | "stats" | "created" | "deleted" | "renamed" => {
            let mut gone = sync::watched(m);
            if let Some(p) = m["path"].as_str() {
                gone.push((p.to_string(), 2));
            }
            FILES.with(|f| f.borrow_mut().kept.retain(|(p, _)| !gone.iter().any(|(g, _)| g == p)));
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_every_answer_shape_outside_ones_only_when_alone() {
        let loc = |uri: &str, l: u64| json!({"uri": uri, "range": {"start": {"line": l, "character": 4}, "end": {"line": l, "character": 9}}});
        assert!(places_of(&Value::Null).is_empty());
        assert_eq!(
            places_of(&loc("file:///src/a.rs", 3)),
            [Place { path: "src/a.rs".into(), from: (3, 4), to: (3, 9) }]
        );
        let link = json!([{
            "targetUri": "file:///src/b%20c.rs",
            "targetRange": {"start": {"line": 1, "character": 0}, "end": {"line": 9, "character": 1}},
            "targetSelectionRange": {"start": {"line": 2, "character": 7}, "end": {"line": 2, "character": 10}},
        }]);
        assert_eq!(places_of(&link), [Place { path: "src/b c.rs".into(), from: (2, 7), to: (2, 10) }]);
        let mixed = json!([loc("outside:///usr/lib/x.rs", 1), loc("file:///a.rs", 2), loc("file:///a.rs", 2)]);
        assert_eq!(places_of(&mixed).len(), 1, "the folder's only, each once");
        assert_eq!(places_of(&json!([loc("outside:///usr/lib/x.rs", 1)]))[0].path, "/usr/lib/x.rs");
    }

    #[test]
    fn words_and_columns() {
        assert_eq!(word_at("let foo_bar = 1;", 6), Some((4, 11)));
        assert_eq!(word_at("let foo_bar = 1;", 11), Some((4, 11)), "just after the word");
        assert_eq!(word_at("a = b", 2), None);
        assert_eq!(word_at("é$x", 2), Some((0, 4)));
        assert_eq!(column_of("😀ab", 2), 2, "a surrogate pair is one character");
        assert_eq!(column_of("abc", 0), 1);
        assert_eq!(Goal::References.none_found("x"), "No references found for 'x'");
        assert_eq!(Goal::TypeDefinition.none_found(""), "No results");
    }

    #[test]
    fn a_workspace_edit_by_file_and_applied() {
        let e = |l: u64, a: u64, b: u64, t: &str| json!({"range": {"start": {"line": l, "character": a}, "end": {"line": l, "character": b}}, "newText": t});
        let we = json!({"changes": {"file:///a.rs": [e(0, 4, 7, "bar")], "file:///b.rs": [e(1, 0, 3, "bar")]}});
        let (files, skipped) = edits_of(&we);
        assert_eq!((files.len(), skipped), (2, 0));
        let dc = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///a.rs", "version": 3}, "edits": [e(0, 4, 7, "bar")]},
            {"kind": "rename", "oldUri": "file:///a.rs", "newUri": "file:///c.rs"},
        ], "changes": {"file:///z.rs": [e(0, 0, 1, "q")]}});
        let (files, skipped) = edits_of(&dc);
        assert_eq!((files.len(), files[0].path.as_str(), skipped), (1, "a.rs", 1));
        // Two edits on one line after a character of two UTF-16 units: offsets of the text before either.
        let text = "😀 foo + foo\n";
        let t = |a: u64, b: u64, s: &str| {
            (json!({"line": 0, "character": a}), json!({"line": 0, "character": b}), s.to_string())
        };
        let edits = offsets(&Rope::from(text), &[t(9, 12, "bar"), t(3, 6, "bar"), t(4, 5, "x")]);
        assert_eq!(edits.len(), 2, "the overlapping one is left out");
        assert_eq!(apply(text, &edits), "😀 bar + bar\n");
    }

    #[test]
    fn symbols_nested_or_flat() {
        let r = |l: u64| json!({"start": {"line": l, "character": 0}, "end": {"line": l, "character": 3}});
        let nested = json!([
            {"name": "B", "kind": 23, "range": r(4), "selectionRange": r(4)},
            {"name": "A", "kind": 5, "range": r(0), "selectionRange": r(0), "children": [
                {"name": "go", "kind": 6, "range": r(1), "selectionRange": r(2)},
            ]},
        ]);
        let lines = |n: usize| format!("line {n} {{");
        let got: Vec<_> =
            symbols_of(&nested, &lines).into_iter().map(|s| (s.name, s.kind, s.line, s.depth, s.detail)).collect();
        assert_eq!(
            got,
            [
                ("A".to_string(), Kind::Class, 1, 0, "line 0".to_string()),
                ("go".to_string(), Kind::Method, 3, 1, "line 2".to_string()),
                ("B".to_string(), Kind::Struct, 5, 0, "line 4".to_string()),
            ]
        );
        let flat = json!([
            {"name": "m", "kind": 12, "location": {"uri": "file:///a.py", "range": r(2)}, "containerName": "K"},
            {"name": "K", "kind": 5, "location": {"uri": "file:///a.py", "range": r(1)}},
        ]);
        let got: Vec<_> = symbols_of(&flat, &lines).into_iter().map(|s| (s.name, s.depth)).collect();
        assert_eq!(got, [("K".to_string(), 0), ("m".to_string(), 1)]);
    }
}
