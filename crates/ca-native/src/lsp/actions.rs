//! Code actions, diagnostics and formatting from a language server, as VS Code has them. A server's published
//! diagnostics go to the Problems view as the source `lsp:<id>` (each file's list in place of the one it said before,
//! open or not), with their tags (unnecessary code faded, deprecated code struck through) and related information
//! (in the hover) drawn on the open files. The light bulb on the caret's line and Ctrl+. (`editor.action.quickFix`,
//! from the Problems view's own menu) ask the server for its code actions, grouped as VS Code's menu groups them,
//! after the Code Arena fixes; Refactor..., Source Action..., Organize Imports, Fix All and Auto Fix... ask it for
//! one kind. An action is resolved when it comes without its edit, its edit put in (`apply_edit`, one undo per file;
//! a file not open is opened and edited, and left to be saved), then its command run (`workspace/executeCommand`).
//! A server's own `workspace/applyEdit` is put in the same way. Format Document and Format Selection fall back to
//! the server's formatting when the project has no formatter for the file (`format.rs` asks `format_instead`). What
//! every part has (`register`, `take`) is said in `ext.rs`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use floem::reactive::{SignalGet, SignalWith};
use floem::views::editor::core::xi_rope::Rope;
use serde_json::{Value, json};

use super::{client, sync};
use crate::commands::{self, command};
use crate::decor::{self, Look, Mark, Severity, Tint};
use crate::problems::Problem;
use crate::state::{Send, Ui};
use crate::widgets::{popup, toast};

pub const REFACTOR: &str = "editor.action.refactor";
pub const SOURCE_ACTION: &str = "editor.action.sourceAction";
pub const ORGANIZE_IMPORTS: &str = "editor.action.organizeImports";
pub const FIX_ALL: &str = "editor.action.fixAll";
pub const AUTO_FIX: &str = "editor.action.autoFix";

/// The light bulb's decorations' owner: before "problems" in name order, so its glyph is the one drawn on a line
/// both mark.
const BULB: &str = "bulb";
/// The decorations of the diagnostics' tags and related information.
const TAGS: &str = "lsp-tags";
/// How long the caret stays on a line before its code actions are asked for.
const BULB_AFTER: Duration = Duration::from_millis(250);
/// How long Ctrl+.'s menu waits for the server before it opens with the Code Arena fixes alone.
const MENU_WAIT: Duration = Duration::from_millis(1000);

/// How long the edits of a file not open wait for it to open.
const PENDING_FOR: Duration = Duration::from_secs(10);

/// The kinds of code action the window knows, as it tells the servers.
const KINDS: [&str; 10] = [
    "",
    "quickfix",
    "refactor",
    "refactor.extract",
    "refactor.inline",
    "refactor.move",
    "refactor.rewrite",
    "source",
    "source.organizeImports",
    "source.fixAll",
];

/// The menu's groups, as VS Code's code action menu has them, by the kind their actions start with.
const GROUPS: [&str; 7] = [
    "quickfix",
    "refactor.extract",
    "refactor.inline",
    "refactor.rewrite",
    "refactor.move",
    "refactor.surround",
    "source",
];

/// Something kept in a window's signal and changed in place.
type Shared<T> = floem::reactive::RwSignal<Rc<RefCell<T>>>;

/// What this part keeps for a window.
#[derive(Clone, Copy)]
struct Actions {
    /// Each server's diagnostics as it published them, by file: the server's own objects (sent back with a code
    /// action request).
    diags: Shared<HashMap<String, HashMap<String, Vec<Value>>>>,
    /// The servers whose diagnostics are to be published to the Problems view on the next turn.
    due: Shared<Vec<String>>,
    /// The files whose diagnostics changed since they were last drawn.
    touched: Shared<Vec<String>>,
    /// The files to be edited once they are open: their edits, by path.
    pending: Shared<HashMap<String, Vec<Value>>>,
    /// The light bulb's turn: counted up when the caret moves to another line; its request, to cancel.
    bulb: floem::reactive::RwSignal<Rc<BulbState>>,
}

#[derive(Default)]
struct BulbState {
    turn: Cell<u64>,
    asked: RefCell<Option<(String, i64)>>,
    shown: RefCell<Option<String>>,
}

impl crate::ext::State for Actions {
    fn new(ui: Ui) -> Self {
        Actions {
            diags: ui.scope.create_rw_signal(Rc::default()),
            due: ui.scope.create_rw_signal(Rc::default()),
            touched: ui.scope.create_rw_signal(Rc::default()),
            pending: ui.scope.create_rw_signal(Rc::default()),
            bulb: ui.scope.create_rw_signal(Rc::default()),
        }
    }
}

fn state(ui: Ui) -> Actions {
    ui.state::<Actions>()
}

// ---- Diagnostics ----

/// A UTF-16 column of a line as its column in characters.
fn chars_of(line: &str, units: usize) -> usize {
    let mut left = units;
    let mut n = 0;
    for c in line.chars() {
        if left < c.len_utf16() {
            break;
        }
        left -= c.len_utf16();
        n += 1;
    }
    n + left
}

/// A column in characters of a line as its UTF-16 column.
fn units_of(line: &str, chars: usize) -> usize {
    let mut taken = 0;
    let mut n = 0;
    for c in line.chars() {
        if taken == chars {
            return n;
        }
        taken += 1;
        n += c.len_utf16();
    }
    n + (chars - taken)
}

/// A diagnostic's severity: LSP's numbers (an error when it says none, as VS Code takes it).
fn severity_of(d: &Value) -> Severity {
    match d["severity"].as_u64() {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Info,
        Some(4) => Severity::Hint,
        _ => Severity::Error,
    }
}

/// A diagnostic's code: a string, a number, or VS Code's `{value, target}`.
fn code_of(d: &Value) -> String {
    let c = if d["code"].is_object() { &d["code"]["value"] } else { &d["code"] };
    match c {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A diagnostic as a problem of a file: lines from 1, columns in characters from 1 (by the file's lines when it is
/// open; as the server counted them when not).
pub fn problem_of(path: &str, d: &Value, line_of: &dyn Fn(usize) -> Option<String>) -> Problem {
    let at = |p: &Value| {
        let line = p["line"].as_u64().unwrap_or(0) as usize;
        let units = p["character"].as_u64().unwrap_or(0) as usize;
        let col = line_of(line).map_or(units, |text| chars_of(&text, units));
        (line + 1, col + 1)
    };
    let (line, col) = at(&d["range"]["start"]);
    let (end_line, end_col) = at(&d["range"]["end"]);
    Problem {
        path: path.to_string(),
        line,
        col,
        end_line: Some(end_line),
        end_col: Some(end_col),
        severity: severity_of(d),
        code: code_of(d),
        message: d["message"].as_str().unwrap_or("").to_string(),
    }
}

/// The line `n` (from 0) of an open file's text, without its end.
fn line_in(text: &Rope, n: usize) -> Option<String> {
    let last = text.line_of_offset(text.len());
    if n > last {
        return None;
    }
    let start = text.offset_of_line(n);
    let end = if n == last { text.len() } else { text.offset_of_line(n + 1) };
    Some(text.slice_to_cow(start..end).trim_end_matches(['\n', '\r']).to_string())
}

/// A server's diagnostics of a file taken in: kept, and the server's problems published on the next turn.
fn published(ui: Ui, server: &str, params: &Value) {
    let Some(path) = params["uri"].as_str().and_then(sync::path_of) else { return };
    let list: Vec<Value> = params["diagnostics"].as_array().cloned().unwrap_or_default();
    let s = state(ui);
    let changed = s.diags.with_untracked(|d| {
        let mut d = d.borrow_mut();
        let files = d.entry(server.to_string()).or_default();
        if files.get(&path).map_or(list.is_empty(), |was| *was == list) {
            return false;
        }
        if list.is_empty() {
            files.remove(&path);
        } else {
            files.insert(path.clone(), list);
        }
        true
    });
    if !changed {
        return;
    }
    s.touched.with_untracked(|t| {
        let mut t = t.borrow_mut();
        if !t.contains(&path) {
            t.push(path.clone());
        }
    });
    let first = s.due.with_untracked(|due| {
        let mut due = due.borrow_mut();
        let first = due.is_empty();
        if !due.iter().any(|d| d == server) {
            due.push(server.to_string());
        }
        first
    });
    if first && !cfg!(test) {
        floem::action::exec_after(Duration::from_millis(30), move |_| flush_diagnostics(ui));
    }
}

/// The servers whose diagnostics changed: their problems published, and the open files' tags drawn again.
pub(crate) fn flush_diagnostics(ui: Ui) {
    let s = state(ui);
    let due: Vec<String> = s.due.with_untracked(|d| std::mem::take(&mut *d.borrow_mut()));
    for server in due {
        let files = s.diags.with_untracked(|d| d.borrow().get(&server).cloned()).unwrap_or_default();
        let mut items = Vec::new();
        for (path, list) in &files {
            let text = rope_of(ui, path);
            let line_of = |n: usize| text.as_ref().and_then(|t| line_in(t, n));
            items.extend(list.iter().map(|d| problem_of(path, d, &line_of)));
        }
        crate::problems::publish(ui, &format!("lsp:{server}"), items);
    }
    let touched: Vec<String> = s.touched.with_untracked(|t| std::mem::take(&mut *t.borrow_mut()));
    // The caret's file has other diagnostics: its line's light bulb asked for again.
    let here = caret(ui).filter(|(p, _)| touched.contains(p) && actions_server(ui, p).is_some());
    if here.is_some() && !cfg!(test) {
        caret_moved(ui, here);
    }
    mark_tags(ui, touched);
}

/// An open file's text.
fn rope_of(ui: Ui, path: &str) -> Option<Rope> {
    use floem::views::editor::text::Document;
    ui.tab(path).filter(|t| t.is_file()).map(|t| t.doc.text())
}

/// The tags and related information of these files drawn (those open), from every server's diagnostics.
fn mark_tags(ui: Ui, paths: Vec<String>) {
    let s = state(ui);
    for path in paths {
        let Some(text) = rope_of(ui, &path) else {
            decor::clear(ui, TAGS, &path);
            continue;
        };
        let diags: Vec<Value> = s.diags.with_untracked(|d| {
            d.borrow().values().filter_map(|f| f.get(&path)).flat_map(|l| l.iter().cloned()).collect()
        });
        let marks = tag_marks(&text, &diags);
        decor::set(ui, TAGS, &path, marks);
    }
}

/// The marks of diagnostics' tags (1: unnecessary, faded; 2: deprecated, struck through) and related information
/// (said in the hover), by byte columns of the text.
fn tag_marks(text: &Rope, diags: &[Value]) -> Vec<Mark> {
    let mut out = Vec::new();
    for d in diags {
        let tags: Vec<u64> = d["tags"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
        let related: Vec<String> = d["relatedInformation"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| {
                let uri = r["location"]["uri"].as_str().unwrap_or("");
                let path = sync::path_of(uri).unwrap_or_else(|| uri.to_string());
                let start = &r["location"]["range"]["start"];
                let (line, col) =
                    (start["line"].as_u64().unwrap_or(0) + 1, start["character"].as_u64().unwrap_or(0) + 1);
                format!("{path}({line}, {col}): {}", r["message"].as_str().unwrap_or(""))
            })
            .collect();
        if tags.is_empty() && related.is_empty() {
            continue;
        }
        let (a, b) = (sync::offset(text, &d["range"]["start"]), sync::offset(text, &d["range"]["end"]));
        let point = |o: usize| {
            let line = text.line_of_offset(o);
            (line, o - text.offset_of_line(line))
        };
        let look = Look {
            fg: tags.contains(&1).then_some(Tint::Theme(|c| c.problem_hint)),
            strike: tags.contains(&2),
            ..Look::default()
        };
        let hover = (!related.is_empty()).then(|| related.join("\n"));
        out.push(Mark::Range { from: point(a), to: point(b.max(a)), look, hover });
    }
    out
}

/// A server no longer runs: its problems are taken away.
pub fn ended(ui: Ui, server: &str) {
    let had = state(ui).diags.with_untracked(|d| d.borrow_mut().remove(server));
    if let Some(files) = had {
        crate::problems::publish(ui, &format!("lsp:{server}"), Vec::new());
        mark_tags(ui, files.into_keys().collect());
    }
}

/// A server's diagnostics of a file that touch a range (LSP positions), as it sent them.
fn diags_in(ui: Ui, server: &str, path: &str, range: &Value) -> Vec<Value> {
    let key = |p: &Value| (p["line"].as_u64().unwrap_or(0), p["character"].as_u64().unwrap_or(0));
    let (from, to) = (key(&range["start"]), key(&range["end"]));
    state(ui).diags.with_untracked(|d| {
        d.borrow()
            .get(server)
            .and_then(|f| f.get(path))
            .map(|l| {
                l.iter()
                    .filter(|d| key(&d["range"]["start"]).0 <= to.0 && key(&d["range"]["end"]).0 >= from.0)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    })
}

// ---- Edits ----

/// A text with LSP's text edits put in: in the order of their places (edits at one place in the order given), one
/// that overlaps an earlier left out.
pub fn apply_edits(text: &str, edits: &[Value]) -> String {
    let rope = Rope::from(text);
    let mut spans: Vec<(usize, usize, usize, &str)> = edits
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let a = sync::offset(&rope, &e["range"]["start"]);
            let b = sync::offset(&rope, &e["range"]["end"]).max(a);
            (a, i, b, e["newText"].as_str().unwrap_or(""))
        })
        .collect();
    spans.sort_by_key(|s| (s.0, s.1));
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (a, _, b, with) in spans {
        if a < last {
            continue;
        }
        out.push_str(&text[last..a]);
        out.push_str(with);
        last = b;
    }
    out.push_str(&text[last..]);
    out
}

/// A workspace edit's text edits by file, from its `changes` and its `documentChanges`; an error when it has a
/// change the window does not make (a file made, moved or deleted) or one for a version the file no longer has.
pub fn edits_of(edit: &Value, version_of: &dyn Fn(&str) -> Option<i64>) -> Result<Vec<(String, Vec<Value>)>, String> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    let mut add = |uri: &str, edits: Vec<Value>| -> Result<(), String> {
        let path = sync::path_of(uri).ok_or_else(|| format!("Cannot edit {uri}"))?;
        match out.iter_mut().find(|(p, _)| *p == path) {
            Some((_, list)) => list.extend(edits),
            None => out.push((path, edits)),
        }
        Ok(())
    };
    if let Some(changes) = edit["documentChanges"].as_array() {
        for c in changes {
            if c["kind"].is_string() {
                return Err("Creating, renaming and deleting files is not supported.".into());
            }
            let uri = c["textDocument"]["uri"].as_str().unwrap_or("");
            if let Some(v) = c["textDocument"]["version"].as_i64()
                && let Some(path) = sync::path_of(uri)
                && version_of(&path).is_some_and(|now| now != v)
            {
                return Err(format!("{path} has changed in the meantime."));
            }
            add(uri, c["edits"].as_array().cloned().unwrap_or_default())?;
        }
    } else if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            add(uri, edits.as_array().cloned().unwrap_or_default())?;
        }
    }
    Ok(out)
}

/// A workspace edit put in: each open file's edits as one edit of its text (one undo); a file not open is opened
/// and edited once it is (left with its changes not saved). An error says why nothing was done.
pub fn apply_edit(ui: Ui, send: &Send, edit: &Value) -> Result<(), String> {
    let files = edits_of(edit, &|p| sync::version(ui, p))?;
    for (path, edits) in files {
        match ui.tab(&path).filter(|t| t.is_file()) {
            Some(tab) => {
                let new = apply_edits(&tab.text(), &edits);
                ui.edit_to(&tab, &new);
            }
            None => {
                let first = state(ui).pending.with_untracked(|p| {
                    let mut p = p.borrow_mut();
                    let first = !p.contains_key(&path);
                    p.entry(path.clone()).or_default().extend(edits);
                    first
                });
                if first {
                    send(json!({"type": "open", "path": path}));
                    // A file that could not be opened does not get its edits at a later open.
                    if !cfg!(test) {
                        let p = path.clone();
                        floem::action::exec_after(PENDING_FOR, move |_| {
                            state(ui).pending.with_untracked(|w| w.borrow_mut().remove(&p));
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// A file read: its diagnostics' tags drawn, and the edits waiting for it put in.
fn opened(ui: Ui, m: &Value) {
    if m["type"] != "file" {
        return;
    }
    let Some(path) = m["path"].as_str() else { return };
    if state(ui).diags.with_untracked(|d| d.borrow().values().any(|f| f.contains_key(path))) {
        mark_tags(ui, vec![path.to_string()]);
    }
    let Some(edits) = state(ui).pending.with_untracked(|p| p.borrow_mut().remove(path)) else { return };
    if let Some(tab) = ui.tab(path) {
        let new = apply_edits(&tab.text(), &edits);
        ui.edit_to(&tab, &new);
    }
}

/// The server's `workspace/applyEdit`: put in, and answered whether it was.
fn apply_asked(ui: Ui, send: &Send, server: &str, id: &Value, params: &Value) {
    let answer = match apply_edit(ui, send, &params["edit"]) {
        Ok(()) => json!({"applied": true}),
        Err(why) => json!({"applied": false, "failureReason": why}),
    };
    client::reply(ui, send, server, id, Ok(answer));
}

/// A server's command run (`workspace/executeCommand`); its error said.
fn execute(ui: Ui, send: &Send, server: &str, cmd: &Value) {
    let Some(name) = cmd["command"].as_str() else { return };
    let mut params = json!({"command": name});
    if cmd["arguments"].is_array() {
        params["arguments"] = cmd["arguments"].clone();
    }
    client::request(ui, send, server, "workspace/executeCommand", params, |ui, _, r| {
        if let Err(e) = r {
            toast::error(ui, e["message"].as_str().unwrap_or("The command failed."));
        }
    });
}

// ---- Code actions ----

/// A code action as the menu offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub title: String,
    /// Its group's place in `GROUPS` (after them all: the kinds of none).
    pub group: usize,
    pub preferred: bool,
    /// Why it cannot be run now, as the server said.
    pub disabled: Option<String>,
    pub kind: String,
    /// The server's action (or command).
    pub action: Value,
}

/// A kind is in another (`refactor.extract` in `refactor`).
fn kind_in(kind: &str, of: &str) -> bool {
    of.is_empty() || kind == of || kind.starts_with(&format!("{of}."))
}

/// A server's answer to `textDocument/codeAction` as the menu's offers, in their groups' order (the server's own
/// order kept in each), the ones disabled left out unless asked for.
pub fn offers_of(answer: &Value, with_disabled: bool) -> Vec<Offer> {
    let mut out: Vec<Offer> = answer
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let title = a["title"].as_str()?.to_string();
            let kind = a["kind"].as_str().unwrap_or("").to_string();
            let disabled = a["disabled"]["reason"].as_str().map(str::to_string);
            if disabled.is_some() && !with_disabled {
                return None;
            }
            let group = GROUPS.iter().position(|g| kind_in(&kind, g)).unwrap_or(GROUPS.len());
            Some(Offer { title, group, preferred: a["isPreferred"] == true, disabled, kind, action: a.clone() })
        })
        .collect();
    out.sort_by_key(|o| o.group);
    out
}

/// What a code action request asks for: its range (the selection, or the caret), its diagnostics, and a kind.
fn params_of(ui: Ui, server: &str, path: &str, range: Value, only: Option<&str>, auto: bool) -> Value {
    let diagnostics = diags_in(ui, server, path, &range);
    let mut context = json!({"diagnostics": diagnostics, "triggerKind": if auto { 2 } else { 1 }});
    if let Some(kind) = only {
        context["only"] = json!([kind]);
    }
    json!({"textDocument": {"uri": sync::uri(path)}, "range": range, "context": context})
}

/// The live editor's selection in a file, as LSP's range: the whole line `line` (from 0) when the caret is not on it.
fn range_at(ui: Ui, path: &str, line: usize) -> Value {
    let live = ui.live.with_untracked(|l| l.as_ref().filter(|(p, _)| p == path).map(|(_, e)| e.clone()));
    let text = rope_of(ui, path).unwrap_or_default();
    if let Some(e) = live {
        let (a, b) = e.cursor.with_untracked(|c| c.get_selection().unwrap_or((c.offset(), c.offset())));
        let (a, b) = (a.min(b), a.max(b));
        if text.line_of_offset(a) <= line && text.line_of_offset(b) >= line {
            return json!({"start": sync::position(&text, a), "end": sync::position(&text, b)});
        }
    }
    let start = text.offset_of_line(line.min(text.line_of_offset(text.len())));
    let end = line_in(&text, line).map_or(start, |l| start + l.len());
    json!({"start": sync::position(&text, start), "end": sync::position(&text, end)})
}

/// The ready server of a file that gives code actions.
fn actions_server(ui: Ui, path: &str) -> Option<String> {
    client::serves(ui, path, "codeActionProvider").then(|| client::server_for(ui, path)).flatten()
}

/// Asks a file's server for its code actions at a line (from 0): `done` is given its offers, none when it has
/// none, failed, or the file changed meanwhile. False when no server gives code actions for the file.
fn ask(
    ui: Ui,
    send: &Send,
    path: &str,
    line: usize,
    only: Option<&str>,
    auto: bool,
    done: impl FnOnce(Ui, &Send, String, Option<Value>) + 'static,
) -> Option<i64> {
    let server = actions_server(ui, path)?;
    sync::flush(ui, send, path);
    let params = params_of(ui, &server, path, range_at(ui, path, line), only, auto);
    let version = sync::version(ui, path);
    let p = path.to_string();
    client::request(ui, send, &server.clone(), "textDocument/codeAction", params, move |ui, send, r| {
        let fresh = sync::version(ui, &p) == version;
        done(ui, send, server, r.ok().filter(|_| fresh));
    })
}

/// A code action run: resolved first when it came without its edit and the server resolves; its edit put in, then
/// its command run. A bare command is run.
pub fn run(ui: Ui, send: &Send, server: &str, action: &Value) {
    if action["command"].is_string() {
        execute(ui, send, server, action);
        return;
    }
    let resolves = client::capabilities(ui, server).is_some_and(|c| c["codeActionProvider"]["resolveProvider"] == true);
    if action["edit"].is_null() && resolves {
        let (server, was) = (server.to_string(), action.clone());
        client::request(ui, send, &server.clone(), "codeAction/resolve", action.clone(), move |ui, send, r| {
            let a = r.ok().filter(Value::is_object).unwrap_or(was);
            finish(ui, send, &server, &a);
        });
        return;
    }
    finish(ui, send, server, action);
}

fn finish(ui: Ui, send: &Send, server: &str, action: &Value) {
    if action["edit"].is_object()
        && let Err(why) = apply_edit(ui, send, &action["edit"])
    {
        toast::error(ui, &why);
        return;
    }
    if action["command"].is_object() {
        execute(ui, send, server, &action["command"]);
    }
}

/// The menu's rows of a server's offers: a line between groups, each action with its reason when disabled.
fn rows_of(ui: Ui, send: &Send, server: &str, offers: Vec<Offer>) -> Vec<popup::Item> {
    let mut items = Vec::new();
    let mut group = None;
    for o in offers {
        if group.is_some_and(|g| g != o.group) {
            items.push(popup::line());
        }
        group = Some(o.group);
        let (s, server, action) = (send.clone(), server.to_string(), o.action.clone());
        let mut e = popup::entry(&o.title, move || run(ui, &s, &server, &action));
        if let Some(why) = &o.disabled {
            e = e.enabled(false).keys(why);
        }
        items.push(e.into());
    }
    items
}

/// The quick fix menu at a line (from 0) of a file, by `at`: the server's actions, then `own` (the Code Arena
/// fixes). It opens with `own` alone when the server is slow; nothing at all is said as VS Code says it.
pub fn quick_fix(ui: Ui, send: &Send, path: &str, line: usize, at: popup::At, own: Vec<popup::Item>) {
    let left = Rc::new(RefCell::new(Some(own)));
    let open = move |ui: Ui, mut items: Vec<popup::Item>, own: Vec<popup::Item>| {
        if !items.is_empty() && !own.is_empty() {
            items.push(popup::line());
        }
        items.extend(own);
        if items.is_empty() {
            toast::info(ui, "No code actions available");
        } else {
            popup::open(ui, at, items);
        }
    };
    let l = left.clone();
    let asked = ask(ui, send, path, line, None, false, move |ui, send, server, answer| {
        let Some(own) = l.borrow_mut().take() else { return };
        let offers = answer.map(|a| offers_of(&a, false)).unwrap_or_default();
        open(ui, rows_of(ui, send, &server, offers), own);
    });
    if asked.is_none() {
        let own = left.borrow_mut().take().unwrap_or_default();
        open(ui, Vec::new(), own);
        return;
    }
    // With Code Arena fixes to offer, a slow server is not waited for; without, its answer is (a server that ends
    // still answers, with an error).
    let has_own = left.borrow().as_ref().is_some_and(|o| !o.is_empty());
    if has_own && !cfg!(test) {
        floem::action::exec_after(MENU_WAIT, move |_| {
            if let Some(own) = left.borrow_mut().take() {
                open(ui, Vec::new(), own);
            }
        });
    }
}

/// The live editor's file and its caret's line (from 0).
fn caret(ui: Ui) -> Option<(String, usize)> {
    let (path, e) = ui.live.get_untracked()?;
    ui.tab(&path).filter(|t| t.is_file())?;
    let offset = e.cursor.with_untracked(|c| c.offset());
    Some((path, e.line_of_offset(offset)))
}

/// Where a menu for the caret's line opens: under it.
fn at_caret(ui: Ui) -> Option<popup::At> {
    use floem::views::editor::core::cursor::CursorAffinity;
    let (_, editor) = ui.live.get_untracked()?;
    let view = editor.editor_view_id.get_untracked()?;
    let offset = editor.cursor.with_untracked(|c| c.offset());
    let (o, v) = (editor.window_origin.get_untracked(), editor.viewport.get_untracked());
    let (top, bottom) = editor.points_of_offset(offset, CursorAffinity::Forward);
    Some(popup::At::point(view, o.x + top.x - v.x0, o.y + bottom.y - v.y0).back(view))
}

/// Refactor... and Source Action...: the menu of one kind, its disabled actions with their reasons.
fn kind_menu(ui: Ui, send: &Send, kind: &'static str, none: &'static str) {
    let Some((path, line)) = caret(ui) else { return };
    let asked = ask(ui, send, &path, line, Some(kind), false, move |ui, send, server, answer| {
        let offers: Vec<Offer> = answer
            .map(|a| offers_of(&a, true))
            .unwrap_or_default()
            .into_iter()
            .filter(|o| kind_in(&o.kind, kind))
            .collect();
        match (offers.is_empty(), at_caret(ui)) {
            (false, Some(at)) => popup::open(ui, at, rows_of(ui, send, &server, offers)),
            _ => {
                toast::info(ui, none);
            }
        }
    });
    if asked.is_none() {
        toast::info(ui, none);
    }
}

/// Organize Imports, Fix All, Auto Fix...: the first action of a kind run at once (Auto Fix: the preferred quick
/// fix, when there is one only).
fn run_kind(ui: Ui, send: &Send, kind: &'static str, preferred: bool, none: &'static str) {
    let Some((path, line)) = caret(ui) else { return };
    let asked = ask(ui, send, &path, line, Some(kind), false, move |ui, send, server, answer| {
        let offers: Vec<Offer> = answer
            .map(|a| offers_of(&a, false))
            .unwrap_or_default()
            .into_iter()
            .filter(|o| kind_in(&o.kind, kind) && (!preferred || o.preferred))
            .collect();
        match offers.as_slice() {
            [one] => run(ui, send, &server, &one.action),
            [first, ..] if !preferred => run(ui, send, &server, &first.action),
            _ => {
                toast::info(ui, none);
            }
        }
    });
    if asked.is_none() {
        toast::info(ui, none);
    }
}

// ---- The light bulb ----

/// The caret moved to another line: the bulb taken away, and the line's actions asked for a moment later.
fn caret_moved(ui: Ui, at: Option<(String, usize)>) {
    let b = state(ui).bulb.get_untracked();
    let turn = b.turn.get() + 1;
    b.turn.set(turn);
    if let Some(path) = b.shown.borrow_mut().take() {
        decor::clear(ui, BULB, &path);
    }
    let Some((path, line)) = at else { return };
    floem::action::exec_after(BULB_AFTER, move |_| {
        let b = state(ui).bulb.get_untracked();
        if b.turn.get() != turn {
            return;
        }
        let Some(send) = ui.out.get_untracked() else { return };
        if let Some((server, id)) = b.asked.borrow_mut().take() {
            client::cancel(ui, &send, &server, id);
        }
        let p = path.clone();
        let id = ask(ui, &send, &path, line, None, true, move |ui, _, _, answer| {
            let b = state(ui).bulb.get_untracked();
            b.asked.borrow_mut().take();
            if b.turn.get() != turn {
                return;
            }
            let offers = answer.map(|a| offers_of(&a, false)).unwrap_or_default();
            if offers.is_empty() {
                return;
            }
            let fix = offers.iter().any(|o| o.preferred && kind_in(&o.kind, "quickfix"));
            let at = p.clone();
            let click: decor::Click = Rc::new(move |ui, send, line| crate::problems::quick_fix_at(ui, send, &at, line));
            let glyph = Mark::Glyph {
                line,
                icon: if fix { "lightbulb-autofix" } else { "lightbulb" },
                tint: Tint::Theme(|c| c.light_bulb),
                title: "Show Code Actions (Ctrl+.)".into(),
                click: Some(click),
            };
            decor::set(ui, BULB, &p, vec![glyph]);
            *b.shown.borrow_mut() = Some(p.clone());
        });
        if let (Some(id), Some(server)) = (id, client::server_for(ui, &path)) {
            *b.asked.borrow_mut() = Some((server, id));
        }
    });
}

// ---- Formatting ----

/// Whether a ready server formats a file (Format Document).
pub fn can_format(ui: Ui, path: &str) -> bool {
    client::serves(ui, path, "documentFormattingProvider")
}

/// A range of the session's (lines from 0, columns in characters) as LSP's, by the text's lines.
fn lsp_range(text: &Rope, range: &Value) -> Value {
    let point = |p: &Value| {
        let line = p["line"].as_u64().unwrap_or(0) as usize;
        let chars = p["character"].as_u64().unwrap_or(0) as usize;
        let units = line_in(text, line).map_or(chars, |l| units_of(&l, chars));
        json!({"line": line, "character": units})
    };
    json!({"start": point(&range["start"]), "end": point(&range["end"])})
}

/// The project has no formatter for a file: its server formats it instead, when it can, and its answer is given to
/// `format.rs` as a `formatted` message for the request `id` (the formatted text, or the server's error). False
/// when no server formats it (a range: none formats ranges).
pub fn format_instead(ui: Ui, send: &Send, path: &str, range: Option<&Value>, id: &str) -> bool {
    let Some(text) = rope_of(ui, path) else { return false };
    let capability = if range.is_some() { "documentRangeFormattingProvider" } else { "documentFormattingProvider" };
    let Some(server) = client::serves(ui, path, capability).then(|| client::server_for(ui, path)).flatten() else {
        return false;
    };
    sync::flush(ui, send, path);
    let indent = crate::indent::indent(ui, path);
    let mut params = json!({
        "textDocument": {"uri": sync::uri(path)},
        "options": {"tabSize": indent.size, "insertSpaces": indent.spaces}
    });
    let method = match range {
        Some(r) => {
            params["range"] = lsp_range(&text, r);
            "textDocument/rangeFormatting"
        }
        None => "textDocument/formatting",
    };
    let (p, id, name) = (path.to_string(), id.to_string(), server.clone());
    client::request(ui, send, &server, method, params, move |ui, send, r| {
        let mut m = json!({"type": "formatted", "path": p, "id": id, "formatter": name, "name": name});
        match r {
            Ok(edits) => {
                let now = ui.tab(&p).map(|t| t.text()).unwrap_or_default();
                m["text"] = json!(apply_edits(&now, edits.as_array().map_or(&[][..], |e| &e[..])));
            }
            Err(e) => {
                m["error"] = json!(e["message"].as_str().unwrap_or("The language server failed to format."));
                m["kind"] = json!("failed");
            }
        }
        ui.take(&m, send);
    })
    .is_some()
}

// ---- The part ----

/// What the window tells its servers it does with code actions, diagnostics and edits (added to what the other
/// parts said).
fn capabilities(caps: &mut Value) {
    let kinds: Vec<&str> = KINDS.to_vec();
    caps["textDocument"]["publishDiagnostics"] = json!({
        "relatedInformation": true,
        "tagSupport": {"valueSet": [1, 2]},
        "codeDescriptionSupport": true,
        "dataSupport": true
    });
    caps["textDocument"]["codeAction"] = json!({
        "dynamicRegistration": false,
        "codeActionLiteralSupport": {"codeActionKind": {"valueSet": kinds}},
        "isPreferredSupport": true,
        "disabledSupport": true,
        "dataSupport": true,
        "resolveSupport": {"properties": ["edit"]}
    });
    caps["textDocument"]["formatting"] = json!({"dynamicRegistration": false});
    caps["textDocument"]["rangeFormatting"] = json!({"dynamicRegistration": false});
    caps["workspace"]["applyEdit"] = json!(true);
    caps["workspace"]["workspaceEdit"] = json!({"documentChanges": true});
    caps["workspace"]["executeCommand"] = json!({"dynamicRegistration": false});
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, _send: &Send) {
    let _ = state(ui);
    client::add_capabilities(capabilities);
    client::on_notification("textDocument/publishDiagnostics", |ui, _, server, params| published(ui, server, params));
    client::on_request("workspace/applyEdit", apply_asked);
    crate::ext::after("lsp.actions", |ui, m, _| opened(ui, m));
    let in_file = |ui: Ui| caret(ui).is_some();
    commands::add(
        command(REFACTOR, "", "Refactor...", |ui, send| kind_menu(ui, send, "refactor", "No refactorings available"))
            .keys("Ctrl+Shift+R")
            .when(in_file),
    );
    commands::add(
        command(SOURCE_ACTION, "", "Source Action...", |ui, send| {
            kind_menu(ui, send, "source", "No source actions available")
        })
        .when(in_file),
    );
    commands::add(
        command(ORGANIZE_IMPORTS, "", "Organize Imports", |ui, send| {
            run_kind(ui, send, "source.organizeImports", false, "No organize imports action available")
        })
        .keys("Shift+Alt+O")
        .when(in_file),
    );
    commands::add(
        command(FIX_ALL, "", "Fix All", |ui, send| {
            run_kind(ui, send, "source.fixAll", false, "No fix all action available")
        })
        .when(in_file),
    );
    commands::add(
        command(AUTO_FIX, "", "Auto Fix...", |ui, send| {
            run_kind(ui, send, "quickfix", true, "No auto fixes available")
        })
        .keys("Shift+Alt+.")
        .when(in_file),
    );
    {
        use crate::menus::{Menu, add as menu, item};
        menu(Menu::EditorContext, item(REFACTOR).group("1_modification").order(10));
        menu(Menu::EditorContext, item(SOURCE_ACTION).group("1_modification").order(11));
    }
    // The caret's line: the light bulb asked for again when it moves to another.
    let at = ui.scope.create_memo(move |_| {
        ui.live.with(|l| {
            let (path, e) = l.as_ref()?;
            let offset = e.cursor.with(|c| c.offset());
            Some((path.clone(), e.line_of_offset(offset)))
        })
    });
    ui.scope.create_effect(move |_| {
        let now = at.get();
        if now.as_ref().is_some_and(|(p, _)| actions_server(ui, p).is_some()) {
            caret_moved(ui, now);
        } else {
            caret_moved(ui, None);
        }
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use floem::reactive::SignalUpdate;

    #[test]
    fn columns_go_between_utf16_units_and_characters() {
        assert_eq!(chars_of("a😀b", 3), 2);
        assert_eq!(chars_of("ab", 5), 5);
        assert_eq!(units_of("a😀b", 2), 3);
        assert_eq!(units_of("ab", 4), 4);
    }

    #[test]
    fn a_diagnostic_is_a_problem_with_columns_in_characters() {
        let d = json!({"range": {"start": {"line": 0, "character": 3}, "end": {"line": 1, "character": 0}},
            "severity": 2, "code": {"value": "E1", "target": "x"}, "message": "unused"});
        let p = problem_of("a.rs", &d, &|n| (n == 0).then(|| "😀x y".to_string()));
        assert_eq!((p.line, p.col, p.end_line, p.end_col), (1, 3, Some(2), Some(1)));
        assert_eq!((p.severity, p.code.as_str(), p.message.as_str()), (Severity::Warning, "E1", "unused"));
        let none = problem_of("b.rs", &json!({"range": {"start": {"line": 4, "character": 2}}, "code": 7}), &|_| None);
        assert_eq!((none.line, none.col, none.severity, none.code.as_str()), (5, 3, Severity::Error, "7"));
    }

    #[test]
    fn text_edits_go_in_by_their_places_and_inserts_at_one_place_in_their_order() {
        let at = |l: u64, c: u64| json!({"line": l, "character": c});
        let edits = [
            json!({"range": {"start": at(1, 0), "end": at(1, 3)}, "newText": "two"}),
            json!({"range": {"start": at(0, 0), "end": at(0, 0)}, "newText": "a"}),
            json!({"range": {"start": at(0, 0), "end": at(0, 0)}, "newText": "b"}),
            json!({"range": {"start": at(0, 1), "end": at(1, 1)}, "newText": "overlaps"}),
        ];
        assert_eq!(apply_edits("x😀\nbbb\n", &edits[..3]), "abx😀\ntwo\n");
        assert_eq!(apply_edits("xy\nbbb\n", &edits[1..]), "abxoverlapsbb\n");
    }

    #[test]
    fn a_workspace_edit_is_its_files_edits_or_why_it_cannot_be_made() {
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "x"});
        let changes = json!({"changes": {"file:///a.rs": [e], "file:///b.rs": []}});
        let got = edits_of(&changes, &|_| None).expect("made");
        assert_eq!(got.len(), 2);
        let doc = json!({"documentChanges": [{"textDocument": {"uri": "file:///a.rs", "version": 3}, "edits": [e]}]});
        assert!(edits_of(&doc, &|_| Some(3)).is_ok());
        assert!(edits_of(&doc, &|_| Some(4)).is_err(), "another version");
        let create = json!({"documentChanges": [{"kind": "create", "uri": "file:///c.rs"}]});
        assert!(edits_of(&create, &|_| None).is_err());
    }

    #[test]
    fn offers_come_in_their_groups_and_disabled_ones_only_when_asked() {
        let answer = json!([
            {"title": "Extract", "kind": "refactor.extract.function"},
            {"title": "Fix it", "kind": "quickfix", "isPreferred": true},
            {"title": "Organize", "kind": "source.organizeImports"},
            {"title": "Inline", "kind": "refactor.inline", "disabled": {"reason": "Nothing to inline"}},
            {"title": "Run", "command": "x.run"}
        ]);
        let titles = |o: &[Offer]| o.iter().map(|o| o.title.clone()).collect::<Vec<_>>();
        let shown = offers_of(&answer, false);
        assert_eq!(titles(&shown), ["Fix it", "Extract", "Organize", "Run"]);
        assert!(shown[0].preferred);
        let all = offers_of(&answer, true);
        assert_eq!(all[2].disabled.as_deref(), Some("Nothing to inline"));
        assert!(kind_in("refactor.extract", "refactor") && !kind_in("refactorx", "refactor") && kind_in("x", ""));
    }

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v: Value| to.borrow_mut().push(v));
        ui.out.set(Some(send.clone()));
        sync::register(ui, &send);
        register(ui, &send);
        ui.take(&json!({"type": "file", "path": "src/main.rs", "text": "fn main() {}\n", "modified": 1}), &send);
        let caps = json!({"textDocumentSync": 1, "codeActionProvider": {"resolveProvider": true},
            "documentFormattingProvider": true});
        client::ready_for_test(ui, &send, "ra", "rust", caps);
        asked.borrow_mut().clear();
        (ui, send, asked)
    }

    fn to_server(asked: &Rc<RefCell<Vec<Value>>>, method: &str) -> Vec<Value> {
        asked.borrow().iter().filter(|m| m["msg"]["method"] == method).map(|m| m["msg"].clone()).collect()
    }

    #[test]
    fn published_diagnostics_are_the_servers_problems_until_it_ends() {
        let (ui, send, _) = window();
        let d = json!({"range": {"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 7}},
            "message": "bad", "tags": [1]});
        let note = json!({"method": "textDocument/publishDiagnostics",
            "params": {"uri": "file:///src/other.rs", "diagnostics": [d.clone()]}});
        client::from_server_for_test(ui, &send, "ra", note);
        let note = json!({"method": "textDocument/publishDiagnostics",
            "params": {"uri": "file:///src/main.rs", "diagnostics": [d]}});
        client::from_server_for_test(ui, &send, "ra", note);
        flush_diagnostics(ui);
        assert_eq!(crate::problems::counts(ui).errors, 2, "the file not open too");
        let mine = crate::problems::of_file(ui, "src/main.rs");
        assert_eq!(mine[0].0, "lsp:ra");
        assert_eq!((mine[0].1.col, mine[0].1.end_col), (4, Some(8)));
        assert!(decor::of("src/main.rs").is_some(), "its tag drawn");
        let clear = json!({"method": "textDocument/publishDiagnostics",
            "params": {"uri": "file:///src/other.rs", "diagnostics": []}});
        client::from_server_for_test(ui, &send, "ra", clear);
        flush_diagnostics(ui);
        assert_eq!(crate::problems::counts(ui).errors, 1);
        ended(ui, "ra");
        assert_eq!(crate::problems::counts(ui).errors, 0);
    }

    #[test]
    fn an_action_without_its_edit_is_resolved_then_put_in_and_its_command_run() {
        let (ui, send, asked) = window();
        run(ui, &send, "ra", &json!({"title": "Add", "data": 1}));
        let resolve = to_server(&asked, "codeAction/resolve");
        assert_eq!(resolve.len(), 1);
        let edit = json!({"changes": {"file:///src/main.rs": [{"range": {"start": {"line": 0, "character": 3},
            "end": {"line": 0, "character": 7}}, "newText": "start"}]}});
        let resolved =
            json!({"title": "Add", "edit": edit, "command": {"title": "x", "command": "ra.x", "arguments": [1]}});
        client::from_server_for_test(ui, &send, "ra", json!({"id": resolve[0]["id"], "result": resolved}));
        assert_eq!(ui.tab("src/main.rs").expect("open").text(), "fn start() {}\n");
        let exec = to_server(&asked, "workspace/executeCommand");
        assert_eq!(exec[0]["params"], json!({"command": "ra.x", "arguments": [1]}));
    }

    #[test]
    fn the_servers_apply_edit_is_answered_and_a_file_not_open_is_edited_once_open() {
        let (ui, send, asked) = window();
        let e = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "// x\n"});
        let ask =
            json!({"id": 9, "method": "workspace/applyEdit", "params": {"edit": {"changes": {"file:///b.rs": [e]}}}});
        client::from_server_for_test(ui, &send, "ra", ask);
        let all = asked.borrow().clone();
        assert!(all.iter().any(|m| m["type"] == "open" && m["path"] == "b.rs"));
        let reply = all.iter().find(|m| m["msg"]["id"] == 9).expect("answered");
        assert_eq!(reply["msg"]["result"]["applied"], true);
        ui.take(&json!({"type": "file", "path": "b.rs", "text": "fn b() {}\n", "modified": 1}), &send);
        assert_eq!(ui.tab("b.rs").expect("open").text(), "// x\nfn b() {}\n");
    }

    #[test]
    fn a_file_without_a_formatter_is_formatted_by_its_server() {
        let (ui, send, asked) = window();
        assert!(can_format(ui, "src/main.rs"));
        assert!(!format_instead(ui, &send, "src/main.rs", Some(&json!({})), "format1"), "no range formatting");
        crate::format::format_document(ui, &send);
        let id = asked.borrow().iter().find(|m| m["type"] == "format").map(|m| m["id"].clone()).expect("asked");
        let none = json!({"type": "formatted", "path": "src/main.rs", "id": id, "error": "none", "kind": "not_found"});
        ui.take(&none, &send);
        let req = to_server(&asked, "textDocument/formatting");
        assert_eq!(req[0]["params"]["textDocument"]["uri"], "file:///src/main.rs");
        assert!(req[0]["params"]["options"]["tabSize"].is_number());
        let edit = json!({"range": {"start": {"line": 0, "character": 10}, "end": {"line": 0, "character": 12}},
            "newText": "{ }"});
        client::from_server_for_test(ui, &send, "ra", json!({"id": req[0]["id"], "result": [edit]}));
        assert_eq!(ui.tab("src/main.rs").expect("open").text(), "fn main() { }\n");
    }
}
