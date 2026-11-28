//! Debugging in the editor, as VS Code's: breakpoints in the glyph margin, the line the program stopped at, values
//! beside it and under the pointer, Run to Cursor.
//!
//! - A click in the glyph margin, or F9 at the caret, adds a breakpoint to the line or takes it away. A right-click
//!   there is VS Code's menu: Add Breakpoint, Add Conditional Breakpoint…, Add Logpoint…; on one: Remove, Edit…,
//!   Disable or Enable. A condition, a hit count or a log message is asked in the quick input.
//! - Drawn as VS Code draws them: a red dot; a dot with a line for a condition or a hit count; a diamond for a
//!   logpoint; grey when disabled; hollow while a session runs that has not verified it (its title says why). A
//!   breakpoint the adapter put on another line is drawn there while the session runs.
//! - They follow the edits of their file, and are kept for the folder with the window's look
//!   (`view_state.breakpoints`). Each session gets them before configurationDone (`session::on_configure`), and
//!   again for a file when they change there.
//! - Where the program stopped: the top frame's line yellow with the stack frame's arrow; a frame chosen in the
//!   Call Stack ([`choose_frame`]) green.
//! - While stopped, the pointer on a name (or `a.b.c`) shows its value (`evaluate` in the hover context; the
//!   frame's variables for an adapter without it), and the frame's variables are shown at the ends of the lines
//!   that name them (`debug.inlineValues`).
//! - Run to Cursor: a breakpoint at the caret's line for the session alone, then continue; it goes at the next
//!   stop. Jump to Cursor (`gotoTargets`, then `goto`) for an adapter that can.
//!
//! What every part has (`register`, `take`) is said in `ext.rs`.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith};
use floem::views::editor::Editor;
use floem::views::editor::core::buffer::rope_text::RopeText;
use floem::views::editor::core::xi_rope::{Rope, RopeDelta};
use floem::views::editor::text::Document;
use floem::views::editor::text_document::TextDocument;
use serde_json::{Value, json};

use super::session::{self, Session};
use crate::commands::{add, command};
use crate::decor::{self, Mark, Phantom, Tint};
use crate::menus::{self, Menu, item};
use crate::state::{Send, Ui};
use crate::widgets::{popup, quick};

pub const TOGGLE: &str = "editor.debug.action.toggleBreakpoint";
pub const CONDITIONAL: &str = "editor.debug.action.conditionalBreakpoint";
pub const LOGPOINT: &str = "editor.debug.action.addLogPoint";
pub const RUN_TO_CURSOR: &str = "editor.debug.action.runToCursor";
pub const JUMP_TO_CURSOR: &str = "debug.jumpToCursor";
pub const ENABLE_ALL: &str = "workbench.debug.viewlet.action.enableAllBreakpoints";
pub const DISABLE_ALL: &str = "workbench.debug.viewlet.action.disableAllBreakpoints";
pub const REMOVE_ALL: &str = "workbench.debug.viewlet.action.removeAllBreakpoints";

/// The decorations' owner: breakpoints and stack frames as one, so the line's glyph is the one chosen here.
const OWNER: &str = "debug";

/// The tabs of sources outside the folder (`source_tab`) begin with this.
const SOURCE: &str = "debug-source:";

/// The most variables shown inline, as VS Code's; each value at most this long.
const MOST_VALUES: usize = 100;
const LONGEST_VALUE: usize = 50;
/// The lines above the stopped one looked at for names when the scope does not say where it starts.
const MOST_LINES: usize = 100;
/// Longer lines are not looked at for names (VS Code's).
const LONGEST_LINE: usize = 500;
/// The scopes whose variables are read when the program stops, and the children a hover shows.
const MOST_SCOPES: usize = 3;
const MOST_CHILDREN: usize = 20;

/// One breakpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct Breakpoint {
    pub id: u64,
    /// Its file as the window names it (from the folder's top).
    pub path: String,
    /// From 0.
    pub line: usize,
    pub enabled: bool,
    pub condition: Option<String>,
    pub hit: Option<String>,
    pub log: Option<String>,
}

/// What an adapter said of a breakpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct Verified {
    pub verified: bool,
    /// Where it really is (from 0), when the adapter moved it.
    pub line: Option<usize>,
    pub message: Option<String>,
}

/// A stack frame shown in the editor.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub session: String,
    pub thread: i64,
    pub id: i64,
    /// Its file as the window names it: from the folder's top, or `debug-source:` and its whole path.
    pub path: String,
    /// From 0.
    pub line: usize,
}

/// What a breakpoint asks besides its line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Condition,
    Hit,
    Log,
}

/// What is kept of the sessions that is not drawn: what was sent, the adapters' ids, the files' texts.
#[derive(Default)]
struct Links {
    /// The breakpoints sent for a file, in order, by session and whole path (none: Run to Cursor's).
    sent: HashMap<(String, String), Vec<Option<u64>>>,
    /// The adapters' ids of the breakpoints, by session.
    ids: HashMap<(String, i64), u64>,
    /// The sessions that have their breakpoints (live changes are sent to them).
    configured: Vec<String>,
    /// Each file's document, as last seen, for its edits to move the breakpoints.
    docs: HashMap<String, (usize, Rope)>,
}

/// This part's state in a window.
#[derive(Clone, Copy)]
pub struct Breakpoints {
    pub list: RwSignal<Vec<Breakpoint>>,
    /// What the sessions said of them, by id; empty while none runs.
    pub verified: RwSignal<HashMap<u64, Verified>>,
    /// The top frame of the thread that stopped.
    pub top: RwSignal<Option<Frame>>,
    /// The frame chosen in the Call Stack, when it is not the top one.
    pub chosen: RwSignal<Option<Frame>>,
    /// The inline values, by file: line and text.
    values: RwSignal<HashMap<String, Vec<(usize, String)>>>,
    /// The frame's variables, names and values.
    locals: RwSignal<Vec<(String, String)>>,
    /// Run to Cursor's breakpoint: its session, file and line.
    temp: RwSignal<Option<(String, String, usize)>>,
    next: RwSignal<u64>,
    /// The files that have marks.
    marked: RwSignal<BTreeSet<String>>,
    links: RwSignal<Rc<RefCell<Links>>>,
}

impl crate::ext::State for Breakpoints {
    fn new(ui: Ui) -> Self {
        Breakpoints {
            list: ui.scope.create_rw_signal(Vec::new()),
            verified: ui.scope.create_rw_signal(HashMap::new()),
            top: ui.scope.create_rw_signal(None),
            chosen: ui.scope.create_rw_signal(None),
            values: ui.scope.create_rw_signal(HashMap::new()),
            locals: ui.scope.create_rw_signal(Vec::new()),
            temp: ui.scope.create_rw_signal(None),
            next: ui.scope.create_rw_signal(1),
            marked: ui.scope.create_rw_signal(BTreeSet::new()),
            links: ui.scope.create_rw_signal(Rc::default()),
        }
    }
}

pub fn state(ui: Ui) -> Breakpoints {
    ui.state::<Breakpoints>()
}

fn links(ui: Ui) -> Rc<RefCell<Links>> {
    state(ui).links.get_untracked()
}

/// Where a line (from 0) is after an edit that put lines `from..=to_new` in place of `from..=to_old`; `at_start`:
/// the edit began at the start of line `from` (text put before a line takes the line down with it).
pub fn moved(line: usize, from: usize, to_old: usize, to_new: usize, at_start: bool) -> usize {
    if line < from {
        line
    } else if line > to_old {
        line - to_old + to_new
    } else if line == from {
        if at_start && to_new > to_old { line - to_old + to_new } else { line }
    } else {
        line.min(to_new).max(from)
    }
}

/// A breakpoint's glyph: its codicon, colour and title, as VS Code's `getBreakpointMessageAndIcon`.
pub fn glyph_of(b: &Breakpoint, v: Option<&Verified>, debugging: bool) -> (&'static str, Tint, String) {
    let what = if b.log.is_some() { "Logpoint" } else { "Breakpoint" };
    let conditional = b.condition.is_some() || b.hit.is_some();
    if !b.enabled {
        let icon = if b.log.is_some() {
            "debug-breakpoint-log"
        } else if conditional {
            "debug-breakpoint-conditional"
        } else {
            "circle-filled"
        };
        return (icon, Tint::Theme(|c| c.breakpoint_disabled), format!("Disabled {what}"));
    }
    if debugging && !v.is_some_and(|v| v.verified) {
        let icon = if b.log.is_some() {
            "debug-breakpoint-log-unverified"
        } else if conditional {
            "debug-breakpoint-conditional-unverified"
        } else {
            "circle"
        };
        let message = v.and_then(|v| v.message.clone()).unwrap_or(format!("Unverified {what}"));
        return (icon, Tint::Theme(|c| c.breakpoint_unverified), message);
    }
    let said = v.and_then(|v| v.message.clone());
    if let Some(log) = &b.log {
        return ("debug-breakpoint-log", Tint::Theme(|c| c.breakpoint), said.unwrap_or(format!("Log Message: {log}")));
    }
    if conditional {
        let mut lines = Vec::new();
        if let Some(c) = &b.condition {
            lines.push(format!("Expression condition: {c}"));
        }
        if let Some(h) = &b.hit {
            lines.push(format!("Hit Count: {h}"));
        }
        return ("debug-breakpoint-conditional", Tint::Theme(|c| c.breakpoint), lines.join("\n"));
    }
    ("circle-filled", Tint::Theme(|c| c.breakpoint), said.unwrap_or("Breakpoint".into()))
}

/// The expression under a column of a line: the name there with the names before it joined by dots (`a.b.c`), as
/// VS Code's debug hover takes it; none off a name, or on a number.
pub fn expression_at(text: &str, col: usize) -> Option<String> {
    let (start, end) = decor::word_around(text, col)?;
    let is = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = start;
    loop {
        let before = &text[..from];
        let Some(rest) = before.strip_suffix('.').or_else(|| before.strip_suffix("->")) else { break };
        match rest.char_indices().rev().take_while(|(_, c)| is(*c)).last() {
            Some((i, _)) => from = i,
            None => break,
        }
    }
    let e = &text[from..end];
    (!e.starts_with(|c: char| c.is_ascii_digit())).then(|| e.to_string())
}

/// The inline values of lines `from..=to` of a text: on each line, the variables it names, `name = value` joined
/// by commas, each once, at most [`MOST_VALUES`] in all.
pub fn inline_values(text: &str, from: usize, to: usize, vars: &[(String, String)]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut left = MOST_VALUES;
    for (n, line) in text.lines().enumerate().skip(from).take(to.saturating_sub(from) + 1) {
        if left == 0 {
            break;
        }
        if line.len() > LONGEST_LINE {
            continue;
        }
        let mut said: Vec<String> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for word in line.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if word.is_empty() || word.starts_with(|c: char| c.is_ascii_digit()) || seen.contains(&word) {
                continue;
            }
            seen.push(word);
            if let Some((name, value)) = vars.iter().find(|(name, _)| name == word)
                && left > 0
            {
                left -= 1;
                said.push(format!("{name} = {}", shortened(value)));
            }
        }
        if !said.is_empty() {
            out.push((n, said.join(", ")));
        }
    }
    out
}

/// A value of one line, at most [`LONGEST_VALUE`] characters.
fn shortened(value: &str) -> String {
    let one: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > LONGEST_VALUE {
        format!("{}…", one.chars().take(LONGEST_VALUE).collect::<String>())
    } else {
        one
    }
}

/// `setBreakpoints`'s arguments for a file: its enabled breakpoints (lines from 1), and Run to Cursor's line.
pub fn set_args(abs: &str, all: &[Breakpoint], temp: Option<usize>) -> (Value, Vec<Option<u64>>) {
    let mut asked = Vec::new();
    let mut ids = Vec::new();
    for b in all.iter().filter(|b| b.enabled) {
        let mut one = json!({"line": b.line + 1});
        if let Some(c) = &b.condition {
            one["condition"] = json!(c);
        }
        if let Some(h) = &b.hit {
            one["hitCondition"] = json!(h);
        }
        if let Some(l) = &b.log {
            one["logMessage"] = json!(l);
        }
        asked.push(one);
        ids.push(Some(b.id));
    }
    if let Some(line) = temp.filter(|l| !all.iter().any(|b| b.enabled && b.line == *l)) {
        asked.push(json!({"line": line + 1}));
        ids.push(None);
    }
    let name = abs.rsplit(['/', '\\']).next().unwrap_or(abs);
    let lines: Vec<Value> = asked.iter().map(|b| b["line"].clone()).collect();
    let args =
        json!({"source": {"name": name, "path": abs}, "breakpoints": asked, "lines": lines, "sourceModified": false});
    (args, ids)
}

/// The breakpoints as they are kept for the folder (lines from 1).
pub fn kept_of(all: &[Breakpoint]) -> Value {
    Value::Array(
        all.iter()
            .map(|b| {
                let mut v = json!({"path": b.path, "line": b.line + 1, "enabled": b.enabled});
                for (k, f) in [("condition", &b.condition), ("hitCondition", &b.hit), ("logMessage", &b.log)] {
                    if let Some(f) = f {
                        v[k] = json!(f);
                    }
                }
                v
            })
            .collect(),
    )
}

/// The breakpoints kept for the folder, numbered from `first`.
pub fn restored(v: &Value, first: u64) -> Vec<Breakpoint> {
    let text = |b: &Value, k: &str| b[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["path"].is_string() && b["line"].as_u64().is_some_and(|l| l > 0))
        .enumerate()
        .map(|(i, b)| Breakpoint {
            id: first + i as u64,
            path: b["path"].as_str().unwrap_or("").into(),
            line: b["line"].as_u64().unwrap_or(1) as usize - 1,
            enabled: b["enabled"] != false,
            condition: text(b, "condition"),
            hit: text(b, "hitCondition"),
            log: text(b, "logMessage"),
        })
        .collect()
}

/// The whole path of a file the window names.
fn abs(ui: Ui, path: &str) -> String {
    if let Some(rest) = path.strip_prefix(SOURCE) {
        return rest.to_string();
    }
    if path.starts_with('/') || path.get(1..2) == Some(":") {
        return path.to_string();
    }
    format!("{}/{path}", ui.folder.get_untracked().trim_end_matches(['/', '\\']))
}

/// A file a session named, as the window names it.
pub(crate) fn window_path(ui: Ui, abs: &str) -> String {
    session::in_folder(&ui.folder.get_untracked(), abs).unwrap_or_else(|| format!("{SOURCE}{abs}"))
}

/// The breakpoints kept for the folder (`view_state.breakpoints`).
pub fn kept(ui: Ui) -> Value {
    state(ui).list.with_untracked(|l| kept_of(l))
}

/// Read by what keeps the window's look, so a change of the breakpoints is kept.
pub fn track(ui: Ui) {
    state(ui).list.track();
}

/// The line a breakpoint is drawn at: where the session put it, while one runs.
fn shown_line(b: &Breakpoint, verified: &HashMap<u64, Verified>) -> usize {
    verified.get(&b.id).and_then(|v| v.line).unwrap_or(b.line)
}

/// The breakpoint at a line of a file, as drawn.
pub fn at(ui: Ui, path: &str, line: usize) -> Option<Breakpoint> {
    let b = state(ui);
    b.verified.with_untracked(|v| {
        b.list.with_untracked(|l| {
            l.iter()
                .find(|x| x.path == path && shown_line(x, v) == line)
                .or_else(|| l.iter().find(|x| x.path == path && x.line == line))
                .cloned()
        })
    })
}

/// A file's marks: the frames' lines first (their arrow is the line's glyph), the breakpoints, the inline values.
fn marks_of(ui: Ui, path: &str) -> Vec<Mark> {
    let b = state(ui);
    let mut marks = Vec::new();
    let frames = [(b.top.get_untracked(), true), (b.chosen.get_untracked(), false)];
    for (f, top) in frames.into_iter().filter_map(|(f, top)| f.filter(|f| f.path == path).map(|f| (f, top))) {
        let tint =
            if top { Tint::Theme(|c| c.breakpoint_stackframe) } else { Tint::Theme(|c| c.breakpoint_focused_frame) };
        let bg = if top { Tint::Theme(|c| c.stack_frame_bg) } else { Tint::Theme(|c| c.focused_frame_bg) };
        let title = at(ui, path, f.line).map(|x| glyph_of(&x, None, false).2).unwrap_or_default();
        marks.push(Mark::Glyph { line: f.line, icon: "debug-stackframe", tint, title, click: None });
        marks.push(Mark::Line { line: f.line, bg });
    }
    let debugging = session::in_debug_mode(ui);
    b.verified.with_untracked(|v| {
        b.list.with_untracked(|l| {
            for x in l.iter().filter(|x| x.path == path) {
                let (icon, tint, title) = glyph_of(x, v.get(&x.id), debugging);
                let line = if debugging { shown_line(x, v) } else { x.line };
                marks.push(Mark::Glyph { line, icon, tint, title, click: None });
            }
        })
    });
    b.values.with_untracked(|v| {
        for (line, text) in v.get(path).into_iter().flatten() {
            marks.push(Mark::Text { line: *line, col: 0, text: text.clone(), at: Phantom::Value });
        }
    });
    marks
}

/// A file's marks said again.
fn refresh(ui: Ui, path: &str) {
    let marks = marks_of(ui, path);
    let b = state(ui);
    if marks.is_empty() {
        if b.marked.with_untracked(|m| m.contains(path)) {
            b.marked.update(|m| {
                m.remove(path);
            });
            decor::clear(ui, OWNER, path);
        }
        return;
    }
    if !b.marked.with_untracked(|m| m.contains(path)) {
        b.marked.update(|m| {
            m.insert(path.to_string());
        });
    }
    decor::set(ui, OWNER, path, marks);
}

/// Every file that has marks or breakpoints, said again.
fn refresh_all(ui: Ui) {
    let b = state(ui);
    let mut paths: BTreeSet<String> = b.marked.get_untracked();
    b.list.with_untracked(|l| paths.extend(l.iter().map(|x| x.path.clone())));
    for p in paths {
        refresh(ui, &p);
    }
}

/// The breakpoints changed in a file: drawn, and sent to the sessions.
fn changed(ui: Ui, send: &Send, path: &str) {
    refresh(ui, path);
    let ids = links(ui).borrow().configured.clone();
    for id in ids {
        if let Some(s) = session::find(ui, &id).filter(|s| !s.ended()) {
            sync(ui, send, &s, path, |_, _| {});
        }
    }
}

/// A file's breakpoints sent to a session, and what it says of them taken in; then `then`.
fn sync(ui: Ui, send: &Send, s: &Session, path: &str, then: impl FnOnce(Ui, &Send) + 'static) {
    let b = state(ui);
    let temp = b.temp.get_untracked().filter(|t| t.0 == s.id && t.1 == path).map(|t| t.2);
    let mine: Vec<Breakpoint> = b.list.with_untracked(|l| l.iter().filter(|x| x.path == path).cloned().collect());
    let abs = abs(ui, path);
    let (args, ids) = set_args(&abs, &mine, temp);
    links(ui).borrow_mut().sent.insert((s.id.clone(), abs), ids);
    let (session, asked) = (s.clone(), args.clone());
    session::request(ui, send, &s.id, "setBreakpoints", args, move |ui, send, r| {
        answered(ui, &session, &asked, r);
        then(ui, send);
    });
}

/// What a session said of a file's breakpoints, in the order they were sent.
fn answered(ui: Ui, s: &Session, args: &Value, r: &Value) {
    let abs = args["source"]["path"].as_str().unwrap_or("");
    let ids = links(ui).borrow().sent.get(&(s.id.clone(), abs.to_string())).cloned().unwrap_or_default();
    let said = r["body"]["breakpoints"].as_array().cloned().unwrap_or_default();
    let failed = r["success"] != true;
    let message = r["message"].as_str().map(String::from);
    let b = state(ui);
    b.verified.update(|v| {
        for (i, id) in ids.iter().enumerate() {
            let Some(id) = id else { continue };
            let one = said.get(i);
            let verified = !failed && one.is_some_and(|x| x["verified"] == true);
            let asked = b.list.with_untracked(|l| l.iter().find(|x| x.id == *id).map(|x| x.line));
            let line = one.and_then(|x| x["line"].as_u64()).filter(|l| *l > 0).map(|l| l as usize - 1);
            // Only where the adapter moved it: on its own line it follows the edits as it is.
            let line = line.filter(|l| Some(*l) != asked);
            let message =
                one.and_then(|x| x["message"].as_str().map(String::from)).or(failed.then(|| message.clone()).flatten());
            v.insert(*id, Verified { verified, line, message });
            if let Some(adapter) = one.and_then(|x| x["id"].as_i64()) {
                links(ui).borrow_mut().ids.insert((s.id.clone(), adapter), *id);
            }
        }
    });
    refresh(ui, &window_path(ui, abs));
}

/// A breakpoint added at a line, or the one there taken away (F9, a click in the glyph margin).
pub fn toggle(ui: Ui, send: &Send, path: &str, line: usize) {
    let b = state(ui);
    match at(ui, path, line) {
        Some(x) => b.list.update(|l| l.retain(|y| y.id != x.id)),
        None => {
            let id = b.next.get_untracked();
            b.next.set(id + 1);
            let new = Breakpoint { id, path: path.into(), line, enabled: true, condition: None, hit: None, log: None };
            b.list.update(|l| l.push(new));
        }
    }
    changed(ui, send, path);
}

/// A breakpoint's condition, hit count or log message set (empty: taken away); one is added there if there is none.
pub fn set_field(ui: Ui, send: &Send, path: &str, line: usize, field: Field, value: &str) {
    let b = state(ui);
    let value = Some(value.trim().to_string()).filter(|v| !v.is_empty());
    let set = |x: &mut Breakpoint| match field {
        Field::Condition => x.condition = value.clone(),
        Field::Hit => x.hit = value.clone(),
        Field::Log => x.log = value.clone(),
    };
    match at(ui, path, line) {
        Some(x) => b.list.update(|l| {
            if let Some(y) = l.iter_mut().find(|y| y.id == x.id) {
                set(y);
            }
        }),
        None => {
            let id = b.next.get_untracked();
            b.next.set(id + 1);
            let mut new =
                Breakpoint { id, path: path.into(), line, enabled: true, condition: None, hit: None, log: None };
            set(&mut new);
            b.list.update(|l| l.push(new));
        }
    }
    changed(ui, send, path);
}

/// A breakpoint enabled or disabled.
pub fn set_enabled(ui: Ui, send: &Send, id: u64, on: bool) {
    let b = state(ui);
    let Some(path) =
        b.list.with_untracked(|l| l.iter().find(|x| x.id == id && x.enabled != on).map(|x| x.path.clone()))
    else {
        return;
    };
    b.list.update(|l| l.iter_mut().filter(|x| x.id == id).for_each(|x| x.enabled = on));
    changed(ui, send, &path);
}

/// A breakpoint taken away.
pub fn remove(ui: Ui, send: &Send, id: u64) {
    let b = state(ui);
    let Some(path) = b.list.with_untracked(|l| l.iter().find(|x| x.id == id).map(|x| x.path.clone())) else { return };
    b.list.update(|l| l.retain(|x| x.id != id));
    changed(ui, send, &path);
}

/// Every breakpoint enabled, or disabled: each file whose breakpoints changed is sent again, once.
pub fn set_all_enabled(ui: Ui, send: &Send, on: bool) {
    let b = state(ui);
    let paths: BTreeSet<String> =
        b.list.with_untracked(|l| l.iter().filter(|x| x.enabled != on).map(|x| x.path.clone()).collect());
    if paths.is_empty() {
        return;
    }
    b.list.update(|l| l.iter_mut().for_each(|x| x.enabled = on));
    for path in &paths {
        changed(ui, send, path);
    }
}

/// Every breakpoint taken away: each file that had one is sent again, with none.
pub fn remove_all(ui: Ui, send: &Send) {
    let b = state(ui);
    let paths: BTreeSet<String> = b.list.with_untracked(|l| l.iter().map(|x| x.path.clone()).collect());
    if paths.is_empty() {
        return;
    }
    b.list.set(Vec::new());
    for path in &paths {
        changed(ui, send, path);
    }
}

/// Whether a breakpoint passes `test`.
fn any(ui: Ui, test: impl Fn(&Breakpoint) -> bool) -> bool {
    state(ui).list.with_untracked(|l| l.iter().any(test))
}

/// The quick input for a condition, a hit count or a log message, with what the breakpoint has.
pub fn ask(ui: Ui, send: &Send, path: &str, line: usize, field: Field) {
    let had = at(ui, path, line);
    let (placeholder, value) = match field {
        Field::Condition => ("Break when expression evaluates to true", had.as_ref().and_then(|b| b.condition.clone())),
        Field::Hit => ("Break when hit count condition is met", had.as_ref().and_then(|b| b.hit.clone())),
        Field::Log => (
            "Message to log when breakpoint is hit. Expressions within {} are interpolated",
            had.as_ref().and_then(|b| b.log.clone()),
        ),
    };
    let (send, path) = (send.clone(), path.to_string());
    quick::input(&format!("Line {}", line + 1))
        .placeholder(placeholder)
        .prompt(placeholder)
        .value(&value.unwrap_or_default())
        .open(ui, move |typed| {
            if let Some(typed) = typed {
                set_field(ui, &send, &path, line, field, &typed);
            }
        });
}

/// Edit Breakpoint…: what to edit (VS Code's widget's kinds), then it asked.
fn edit(ui: Ui, send: &Send, path: &str, line: usize) {
    let items = [("Expression", Field::Condition), ("Hit Count", Field::Hit), ("Log Message", Field::Log)]
        .iter()
        .map(|(name, _)| quick::item(name, name))
        .collect();
    let (send, path) = (send.clone(), path.to_string());
    quick::pick("Edit Breakpoint").placeholder("What the breakpoint asks").items(items).open(ui, move |picked| {
        let field = match picked.map(|p| p.id).as_deref() {
            Some("Expression") => Field::Condition,
            Some("Hit Count") => Field::Hit,
            Some("Log Message") => Field::Log,
            _ => return,
        };
        ask(ui, &send, &path, line, field);
    });
}

/// The glyph margin's menu at a line, as VS Code's.
fn margin_menu(ui: Ui, send: &Send, path: &str, line: usize, at_: popup::At) {
    let (p, s) = (path.to_string(), send.clone());
    let run = move |f: fn(Ui, &Send, &str, usize)| {
        let (p, s) = (p.clone(), s.clone());
        move || f(ui, &s, &p, line)
    };
    let entries = match at(ui, path, line) {
        None => vec![
            popup::entry("Add Breakpoint", run(toggle)),
            popup::entry("Add Conditional Breakpoint...", run(|ui, s, p, l| ask(ui, s, p, l, Field::Condition))),
            popup::entry("Add Logpoint...", run(|ui, s, p, l| ask(ui, s, p, l, Field::Log))),
        ],
        Some(b) => {
            let what = if b.log.is_some() { "Logpoint" } else { "Breakpoint" };
            let (id, on, s2, s3) = (b.id, b.enabled, send.clone(), send.clone());
            vec![
                popup::entry(&format!("Remove {what}"), move || remove(ui, &s2, id)),
                popup::entry(&format!("Edit {what}..."), run(edit)),
                popup::entry(&format!("{} {what}", if on { "Disable" } else { "Enable" }), move || {
                    set_enabled(ui, &s3, id, !on)
                }),
            ]
        }
    };
    popup::open(ui, at_, entries.into_iter().map(popup::Item::Entry).collect());
}

/// The file and line of the caret in the editor in use, when it is a file's.
fn caret(ui: Ui) -> Option<(String, usize, Editor)> {
    let (path, e) = ui.live.get_untracked()?;
    ui.tab(&path).filter(|t| t.is_file())?;
    let offset = e.cursor.with_untracked(|c| c.offset());
    Some((path, e.line_of_offset(offset), e))
}

/// The session in focus, while it is stopped.
fn stopped_session(ui: Ui) -> Option<Session> {
    session::focused(ui).filter(|s| s.stopped.with_untracked(Option::is_some))
}

fn is_stopped(ui: Ui) -> bool {
    stopped_session(ui).is_some()
}

fn can_jump(ui: Ui) -> bool {
    stopped_session(ui).is_some_and(|s| s.capabilities.with_untracked(|c| c["supportsGotoTargetsRequest"] == true))
}

/// The thread a stopped session goes on with: the frame's shown, else the one that stopped.
fn thread_of(ui: Ui, s: &Session) -> Option<i64> {
    let b = state(ui);
    b.chosen
        .get_untracked()
        .or(b.top.get_untracked())
        .filter(|f| f.session == s.id)
        .map(|f| f.thread)
        .or_else(|| s.stopped.with_untracked(|b| b.as_ref().and_then(|b| b["threadId"].as_i64())))
}

/// The program goes on (its stop let go here: an adapter need not say `continued` for the client's own request).
fn go_on(ui: Ui, send: &Send, s: &Session, thread: i64) {
    let stopped = s.stopped;
    session::request(ui, send, &s.id, "continue", json!({"threadId": thread}), move |_, _, r| {
        if r["success"] == true && stopped.with_untracked(Option::is_some) {
            stopped.set(None);
        }
    });
}

/// Run to Cursor: a breakpoint at the caret's line for the session alone, then the program goes on.
pub fn run_to_cursor(ui: Ui, send: &Send) {
    let (Some((path, line, _)), Some(s)) = (caret(ui), stopped_session(ui)) else { return };
    let Some(thread) = thread_of(ui, &s) else { return };
    let has = at(ui, &path, line).is_some_and(|b| b.enabled);
    if has {
        return go_on(ui, send, &s, thread);
    }
    state(ui).temp.set(Some((s.id.clone(), path.clone(), line)));
    let s2 = s.clone();
    sync(ui, send, &s, &path, move |ui, send| go_on(ui, send, &s2, thread));
}

/// Jump to Cursor: the program's next statement moved to the caret's line, where the adapter can.
fn jump_to_cursor(ui: Ui, send: &Send) {
    let (Some((path, line, _)), Some(s)) = (caret(ui), stopped_session(ui)) else { return };
    let Some(thread) = thread_of(ui, &s) else { return };
    let source = json!({"path": abs(ui, &path)});
    let id = s.id.clone();
    session::request(
        ui,
        send,
        &s.id,
        "gotoTargets",
        json!({"source": source, "line": line + 1}),
        move |ui, send, r| match r["body"]["targets"][0]["id"].as_i64() {
            Some(target) if r["success"] == true => {
                session::request(ui, send, &id, "goto", json!({"threadId": thread, "targetId": target}), |_, _, _| {})
            }
            _ => {
                crate::widgets::toast::info_of("The debugger cannot jump to this line.").source("Debug").show_in(ui);
            }
        },
    );
}

/// The program stopped: Run to Cursor's breakpoint goes, and the top frame of the thread is shown.
fn stopped(ui: Ui, send: &Send, s: &Session, body: &Value) {
    let b = state(ui);
    if let Some((sid, path, _)) = b.temp.get_untracked().filter(|t| t.0 == s.id) {
        b.temp.set(None);
        let _ = sid;
        sync(ui, send, s, &path, |_, _| {});
    }
    let Some(thread) = body["threadId"].as_i64() else { return };
    let args = json!({"threadId": thread, "startFrame": 0, "levels": 20});
    let id = s.id.clone();
    session::request(ui, send, &s.id, "stackTrace", args, move |ui, send, r| {
        let frames = r["body"]["stackFrames"].as_array().cloned().unwrap_or_default();
        let Some(f) = frames.iter().find(|f| f["source"]["path"].is_string() && f["presentationHint"] != "subtle")
        else {
            return;
        };
        let Some(s) = session::find(ui, &id).filter(|s| s.stopped.with_untracked(Option::is_some)) else { return };
        let frame = Frame {
            session: id.clone(),
            thread,
            id: f["id"].as_i64().unwrap_or(0),
            path: window_path(ui, f["source"]["path"].as_str().unwrap_or("")),
            line: f["line"].as_u64().unwrap_or(1).saturating_sub(1) as usize,
        };
        show_frames(ui, Some(frame.clone()), None);
        values_of(ui, send, &s, frame);
    });
}

/// The frames shown: the top one and the one chosen; the files of the ones before and after drawn again.
fn show_frames(ui: Ui, top: Option<Frame>, chosen: Option<Frame>) {
    let b = state(ui);
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for f in [b.top.get_untracked(), b.chosen.get_untracked(), top.clone(), chosen.clone()].into_iter().flatten() {
        paths.insert(f.path);
    }
    if b.top.get_untracked() != top {
        b.top.set(top);
    }
    if b.chosen.get_untracked() != chosen {
        b.chosen.set(chosen);
    }
    let had: Vec<String> = b.values.with_untracked(|v| v.keys().cloned().collect());
    if !had.is_empty() {
        b.values.set(HashMap::new());
        paths.extend(had);
    }
    for p in paths {
        refresh(ui, &p);
    }
}

/// A frame chosen (the Call Stack's): drawn green when it is not the top one, its variables read again for the
/// hover and the inline values. None: back to the top frame.
pub fn choose_frame(ui: Ui, send: &Send, frame: Option<Frame>) {
    let b = state(ui);
    let top = b.top.get_untracked();
    let chosen = frame.clone().filter(|f| Some(f) != top.as_ref());
    show_frames(ui, top.clone(), chosen);
    if let Some(f) = frame.or(top)
        && let Some(s) = session::find(ui, &f.session)
    {
        values_of(ui, send, &s, f);
    }
}

/// The frame shown: the one chosen, else the top one.
pub fn frame(ui: Ui) -> Option<Frame> {
    let b = state(ui);
    b.chosen.get_untracked().or(b.top.get_untracked())
}

/// A frame's variables read (its first scopes that are not expensive): kept for the hover, and shown at the ends
/// of the lines that name them (`debug.inlineValues`).
fn values_of(ui: Ui, send: &Send, s: &Session, frame: Frame) {
    let id = s.id.clone();
    session::request(ui, send, &s.id, "scopes", json!({"frameId": frame.id}), move |ui, send, r| {
        let scopes: Vec<Value> = r["body"]["scopes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["expensive"] != true && s["variablesReference"].as_i64().unwrap_or(0) > 0)
            .take(MOST_SCOPES)
            .cloned()
            .collect();
        if scopes.is_empty() {
            return;
        }
        // Where the function starts, when the scope says.
        let first = scopes.iter().filter_map(|s| s["line"].as_u64()).min().map(|l| l.saturating_sub(1) as usize);
        let got: Gathered = Rc::new(RefCell::new(vec![Vec::new(); scopes.len()]));
        let left = Rc::new(std::cell::Cell::new(scopes.len()));
        for (i, scope) in scopes.iter().enumerate() {
            let (got, left, frame) = (got.clone(), left.clone(), frame.clone());
            let args = json!({"variablesReference": scope["variablesReference"]});
            session::request(ui, send, &id, "variables", args, move |ui, _, r| {
                got.borrow_mut()[i] = r["body"]["variables"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| {
                        Some((v["name"].as_str()?.to_string(), v["value"].as_str().unwrap_or("").to_string()))
                    })
                    .collect();
                left.set(left.get() - 1);
                if left.get() == 0 {
                    let all: Vec<(String, String)> = got.borrow().iter().flatten().cloned().collect();
                    took_values(ui, &frame, all, first);
                }
            });
        }
    });
}

/// Each scope's variables as they come, names and values.
type Gathered = Rc<RefCell<Vec<Vec<(String, String)>>>>;

/// A frame's variables come: kept, and shown inline if the frame is still the one shown.
fn took_values(ui: Ui, frame: &Frame, vars: Vec<(String, String)>, first: Option<usize>) {
    if self::frame(ui).as_ref() != Some(frame) {
        return;
    }
    let b = state(ui);
    let on = crate::settings::now(ui, "debug.inlineValues", None);
    let shown = on != "off" && on != false;
    let text = ui.tab(&frame.path).map(|t| t.text());
    if let Some(text) = text.filter(|_| shown) {
        let from = first.filter(|f| *f <= frame.line).unwrap_or(frame.line.saturating_sub(MOST_LINES));
        let lines = inline_values(&text, from, frame.line, &vars);
        b.values.update(|v| {
            v.insert(frame.path.clone(), lines);
        });
        refresh(ui, &frame.path);
    }
    b.locals.set(vars);
}

/// A value as the hover shows it: in a code block.
fn fenced(text: &str) -> String {
    format!("```\n{text}\n```")
}

/// The debugger's hover: while stopped, the value of the expression under the pointer in the frame shown.
fn hover(ui: Ui, editor: &Editor, offset: usize, done: Box<dyn FnOnce(Ui, Vec<String>)>) {
    let Some(f) = frame(ui) else { return done(ui, Vec::new()) };
    let Some(s) = session::find(ui, &f.session).filter(|s| s.stopped.with_untracked(Option::is_some)) else {
        return done(ui, Vec::new());
    };
    let text = editor.rope_text();
    let line = text.line_of_offset(offset);
    let col = offset - text.offset_of_line(line);
    let Some(expression) = expression_at(&text.line_content(line), col) else { return done(ui, Vec::new()) };
    let Some(send) = ui.out.get_untracked() else { return done(ui, Vec::new()) };
    if s.capabilities.with_untracked(|c| c["supportsEvaluateForHovers"] != true) {
        let found = state(ui).locals.with_untracked(|l| l.iter().find(|(n, _)| *n == expression).map(|x| x.1.clone()));
        return done(ui, found.map(|v| vec![fenced(&v)]).unwrap_or_default());
    }
    let args = json!({"expression": expression, "frameId": f.id, "context": "hover"});
    let id = s.id.clone();
    session::request(ui, &send, &s.id, "evaluate", args, move |ui, send, r| {
        if r["success"] != true {
            return done(ui, Vec::new());
        }
        let result = r["body"]["result"].as_str().unwrap_or("").to_string();
        let reference = r["body"]["variablesReference"].as_i64().unwrap_or(0);
        if reference <= 0 {
            return done(ui, vec![fenced(&result)]);
        }
        session::request(ui, send, &id, "variables", json!({"variablesReference": reference}), move |ui, _, r| {
            let mut lines = vec![result];
            for v in r["body"]["variables"].as_array().into_iter().flatten().take(MOST_CHILDREN) {
                lines.push(format!("  {}: {}", v["name"].as_str().unwrap_or(""), v["value"].as_str().unwrap_or("")));
            }
            done(ui, vec![fenced(&lines.join("\n"))]);
        });
    });
}

/// A file's document known, so its edits move its breakpoints (once for each document).
fn attach(ui: Ui, path: &str, doc: &Rc<TextDocument>) {
    let id = Rc::as_ptr(doc) as usize;
    let all = links(ui);
    if all.borrow().docs.get(path).is_some_and(|d| d.0 == id) {
        return;
    }
    all.borrow_mut().docs.insert(path.to_string(), (id, doc.text()));
    let (path, weak) = (path.to_string(), Rc::downgrade(doc));
    doc.add_on_update(move |u| {
        let Some(doc) = weak.upgrade() else { return };
        edited(ui, &path, Rc::as_ptr(&doc) as usize, u.deltas(), doc.text());
    });
}

/// Where each of a file's lines went in its edits: (from, to_old, to_new, at_start) of each.
fn edits_of<'a>(old: &Rope, deltas: impl Iterator<Item = &'a RopeDelta>) -> (Vec<(usize, usize, usize, bool)>, Rope) {
    let mut text = old.clone();
    let mut out = Vec::new();
    for delta in deltas {
        let (iv, len) = delta.summary();
        let from = text.line_of_offset(iv.start.min(text.len()));
        let to_old = text.line_of_offset(iv.end.min(text.len()));
        let at_start = text.offset_of_line(from) == iv.start;
        let new = delta.apply(&text);
        let to_new = new.line_of_offset((iv.start + len).min(new.len()));
        out.push((from, to_old, to_new, at_start));
        text = new;
    }
    (out, text)
}

/// A file's breakpoints, and where the session drew them, moved by its edits (each `moved`'s arguments); two on
/// one line after it: the first stays. Whether any moved.
pub fn follow(
    list: &mut Vec<Breakpoint>,
    verified: &mut HashMap<u64, Verified>,
    path: &str,
    edits: &[(usize, usize, usize, bool)],
) -> bool {
    let along = |line: usize| edits.iter().fold(line, |line, e| moved(line, e.0, e.1, e.2, e.3));
    let mut changed = false;
    for x in list.iter_mut().filter(|x| x.path == path) {
        let line = along(x.line);
        changed |= line != x.line;
        x.line = line;
        if let Some(v) = verified.get_mut(&x.id)
            && let Some(at) = v.line
        {
            let to = along(at);
            changed |= to != at;
            v.line = Some(to).filter(|to| *to != line);
        }
    }
    let mut seen = BTreeSet::new();
    let before = list.len();
    list.retain(|x| x.path != path || seen.insert(x.line));
    changed || list.len() != before
}

/// A file edited: its breakpoints moved with their lines, and its inline values gone (told after the edit).
fn edited<'a>(ui: Ui, path: &str, doc: usize, deltas: impl Iterator<Item = &'a RopeDelta>, now: Rope) {
    let all = links(ui);
    let mut all = all.borrow_mut();
    let Some(known) = all.docs.get_mut(path).filter(|d| d.0 == doc) else { return };
    let b = state(ui);
    let has = b.list.with_untracked(|l| l.iter().any(|x| x.path == path));
    let valued = b.values.with_untracked(|v| v.contains_key(path));
    if !has && !valued {
        known.1 = now;
        return;
    }
    let (edits, text) = edits_of(&known.1, deltas);
    // Not the text the document has (an edit not told): the lines stay where they were.
    let edits = if text.len() == now.len() { edits } else { Vec::new() };
    known.1 = now;
    drop(all);
    let path = path.to_string();
    floem::action::exec_after(std::time::Duration::ZERO, move |_| {
        let b = state(ui);
        let mut list = b.list.get_untracked();
        let mut verified = b.verified.get_untracked();
        let moved_any = follow(&mut list, &mut verified, &path, &edits);
        if moved_any {
            b.list.set(list);
            b.verified.set(verified);
        }
        let had_values = b.values.with_untracked(|v| v.contains_key(&path));
        if had_values {
            b.values.update(|v| {
                v.remove(&path);
            });
        }
        if moved_any || had_values {
            refresh(ui, &path);
        }
    });
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, _send: &Send) {
    add(command(TOGGLE, "Debug", "Toggle Breakpoint", |ui, send| {
        if let Some((path, line, _)) = caret(ui) {
            toggle(ui, send, &path, line);
        }
    }));
    add(command(CONDITIONAL, "Debug", "Add Conditional Breakpoint...", |ui, send| {
        if let Some((path, line, _)) = caret(ui) {
            ask(ui, send, &path, line, Field::Condition);
        }
    }));
    add(command(LOGPOINT, "Debug", "Add Logpoint...", |ui, send| {
        if let Some((path, line, _)) = caret(ui) {
            ask(ui, send, &path, line, Field::Log);
        }
    }));
    add(command(ENABLE_ALL, "Debug", "Enable All Breakpoints", |ui, send| set_all_enabled(ui, send, true))
        .enabled(|ui| any(ui, |b| !b.enabled)));
    add(command(DISABLE_ALL, "Debug", "Disable All Breakpoints", |ui, send| set_all_enabled(ui, send, false))
        .enabled(|ui| any(ui, |b| b.enabled)));
    add(command(REMOVE_ALL, "Debug", "Remove All Breakpoints", remove_all).enabled(|ui| any(ui, |_| true)));
    add(command(RUN_TO_CURSOR, "Debug", "Run to Cursor", run_to_cursor).enabled(is_stopped));
    add(command(JUMP_TO_CURSOR, "Debug", "Jump to Cursor", jump_to_cursor).enabled(can_jump));
    menus::add(Menu::EditorContext, item(RUN_TO_CURSOR).group("debug").order(2).when(is_stopped));
    menus::add(Menu::EditorContext, item(JUMP_TO_CURSOR).group("debug").order(3).when(can_jump));
    let run = Menu::TitleBar(menus::RUN);
    menus::add(run, item(TOGGLE).group("4_new_breakpoint").order(1));
    menus::add(run, item(CONDITIONAL).group("4_new_breakpoint").order(2).title("Conditional Breakpoint..."));
    menus::add(run, item(LOGPOINT).group("4_new_breakpoint").order(3).title("Logpoint..."));
    menus::add(run, item(ENABLE_ALL).group("5_breakpoints").order(1));
    menus::add(run, item(DISABLE_ALL).group("5_breakpoints").order(2));
    menus::add(run, item(REMOVE_ALL).group("5_breakpoints").order(3));
    decor::on_margin_press(|ui, send, path, line, at| {
        if !ui.tab(path).is_some_and(|t| t.is_file()) {
            return false;
        }
        match at {
            None => toggle(ui, send, path, line),
            Some(at) => margin_menu(ui, send, path, line, at),
        }
        true
    });
    decor::hover_source_first(|ui, editor, _path, offset, done| hover(ui, editor, offset, done));
    session::on_configure(|ui, s| {
        let b = state(ui);
        links(ui).borrow_mut().configured.push(s.id.clone());
        let paths: BTreeSet<String> =
            b.list.with_untracked(|l| l.iter().filter(|x| x.enabled).map(|x| x.path.clone()).collect());
        paths
            .into_iter()
            .map(|path| {
                let mine: Vec<Breakpoint> =
                    b.list.with_untracked(|l| l.iter().filter(|x| x.path == path).cloned().collect());
                let whole = abs(ui, &path);
                let (args, ids) = set_args(&whole, &mine, None);
                links(ui).borrow_mut().sent.insert((s.id.clone(), whole), ids);
                ("setBreakpoints".to_string(), args)
            })
            .collect()
    });
    session::on_configured(|ui, _, s, command, args, r| {
        if command == "setBreakpoints" {
            answered(ui, s, args, r);
        }
    });
    session::on_event(|ui, send, id, msg| {
        let Some(s) = session::find(ui, id) else { return };
        let body = &msg["body"];
        match msg["event"].as_str().unwrap_or("") {
            "stopped" => stopped(ui, send, &s, body),
            "breakpoint" => {
                let bp = &body["breakpoint"];
                let Some(adapter) = bp["id"].as_i64() else { return };
                let Some(local) = links(ui).borrow().ids.get(&(id.to_string(), adapter)).copied() else { return };
                let b = state(ui);
                b.verified.update(|v| {
                    if body["reason"] == "removed" {
                        v.remove(&local);
                    } else {
                        let asked = b.list.with_untracked(|l| l.iter().find(|x| x.id == local).map(|x| x.line));
                        let line = bp["line"].as_u64().filter(|l| *l > 0).map(|l| l as usize - 1);
                        let line = line.filter(|l| Some(*l) != asked);
                        let message = bp["message"].as_str().map(String::from);
                        v.insert(local, Verified { verified: bp["verified"] == true, line, message });
                    }
                });
                if let Some(path) = b.list.with_untracked(|l| l.iter().find(|x| x.id == local).map(|x| x.path.clone()))
                {
                    refresh(ui, &path);
                }
            }
            _ => {}
        }
    });
    let d = session::state(ui);
    let b = state(ui);
    // The sessions that run: the ones gone forgotten; none left, nothing is verified and nothing stopped.
    let live = ui.scope.create_memo(move |_| {
        d.sessions.with(|all| {
            all.iter().filter(|s| s.state.with(|x| x != session::ENDED)).map(|s| s.id.clone()).collect::<Vec<_>>()
        })
    });
    ui.scope.create_effect(move |_| {
        let live = live.get();
        {
            let all = links(ui);
            let mut all = all.borrow_mut();
            all.configured.retain(|c| live.contains(c));
            all.ids.retain(|k, _| live.contains(&k.0));
            all.sent.retain(|k, _| live.contains(&k.0));
        }
        if b.temp.get_untracked().is_some_and(|t| !live.contains(&t.0)) {
            b.temp.set(None);
        }
        if live.is_empty() && b.verified.with_untracked(|v| !v.is_empty()) {
            b.verified.set(HashMap::new());
        }
        refresh_all(ui);
    });
    // The frame's session goes on or ends: its frames, values and variables go.
    ui.scope.create_effect(move |_| {
        let gone = b.top.with(|t| {
            t.as_ref().is_some_and(|t| {
                !d.sessions.with(|all| all.iter().any(|s| s.id == t.session && s.stopped.with(Option::is_some)))
            })
        });
        if gone {
            show_frames(ui, None, None);
            b.locals.set(Vec::new());
        }
    });
    // Each file's document, for its edits.
    ui.scope.create_effect(move |_| {
        ui.tabs.with(|tabs| {
            for t in tabs.iter().filter(|t| t.is_file()) {
                attach(ui, &t.path, &t.doc);
            }
        })
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] == "state" {
        let b = state(ui);
        let first = b.next.get_untracked();
        let list = restored(&m["view_state"]["breakpoints"], first);
        if m["view_state"]["breakpoints"].is_array() && b.list.with_untracked(|l| kept_of(l) != kept_of(&list)) {
            b.next.set(first + list.len() as u64);
            b.list.set(list);
            refresh_all(ui);
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(id: u64, line: usize) -> Breakpoint {
        Breakpoint { id, path: "a.py".into(), line, enabled: true, condition: None, hit: None, log: None }
    }

    #[test]
    fn a_breakpoint_follows_the_lines_an_edit_moves() {
        // Two lines put after line 3: the lines after go down two, the ones before stay.
        assert_eq!(moved(2, 3, 3, 5, false), 2);
        assert_eq!(moved(3, 3, 3, 5, false), 3);
        assert_eq!(moved(7, 3, 3, 5, false), 9);
        // Enter at the start of line 3: its text, and its breakpoint, go down.
        assert_eq!(moved(3, 3, 3, 4, true), 4);
        // Lines 3 to 5 joined into line 3: what was on them is on it now.
        assert_eq!(moved(4, 3, 5, 3, false), 3);
        assert_eq!(moved(5, 3, 5, 3, false), 3);
        assert_eq!(moved(8, 3, 5, 3, false), 6);
        // A whole line taken away from its start: the breakpoint stays on the line that is there now.
        assert_eq!(moved(3, 3, 4, 3, true), 3);
    }

    #[test]
    fn the_lines_a_session_moved_follow_the_edits_too() {
        let mut list = vec![bp(1, 4), bp(2, 9), bp(3, 10)];
        let mut verified = HashMap::new();
        verified.insert(1, Verified { verified: true, line: Some(6), message: None });
        // Two lines put after line 0: all go down two.
        assert!(follow(&mut list, &mut verified, "a.py", &[(0, 0, 2, false)]));
        assert_eq!(list.iter().map(|b| b.line).collect::<Vec<_>>(), [6, 11, 12]);
        assert_eq!(verified[&1].line, Some(8));
        // Lines 11 and 12 joined: the second of the two on one line goes.
        assert!(follow(&mut list, &mut verified, "a.py", &[(11, 12, 11, false)]));
        assert_eq!(list.iter().map(|b| b.id).collect::<Vec<_>>(), [1, 2]);
        // A word typed on a line: nothing moves, and nothing is said to.
        assert!(!follow(&mut list, &mut verified, "a.py", &[(3, 3, 3, false)]));
        assert!(!follow(&mut list, &mut verified, "b.py", &[(0, 0, 5, false)]));
    }

    #[test]
    fn the_glyphs_are_vs_code_s() {
        let plain = bp(1, 0);
        assert_eq!(glyph_of(&plain, None, false).0, "circle-filled");
        assert_eq!(glyph_of(&plain, None, false).2, "Breakpoint");
        // A session runs that has not verified it: hollow, with what the adapter said.
        let v = Verified { verified: false, line: None, message: Some("No code here".into()) };
        assert_eq!(glyph_of(&plain, Some(&v), true).0, "circle");
        assert_eq!(glyph_of(&plain, Some(&v), true).2, "No code here");
        assert_eq!(glyph_of(&plain, None, true).2, "Unverified Breakpoint");
        let ok = Verified { verified: true, line: None, message: None };
        assert_eq!(glyph_of(&plain, Some(&ok), true).0, "circle-filled");
        let cond = Breakpoint { condition: Some("x > 1".into()), hit: Some("3".into()), ..bp(2, 0) };
        let (icon, _, title) = glyph_of(&cond, None, false);
        assert_eq!(
            (icon, title.as_str()),
            ("debug-breakpoint-conditional", "Expression condition: x > 1\nHit Count: 3")
        );
        let log = Breakpoint { log: Some("x is {x}".into()), ..bp(3, 0) };
        let (icon, _, title) = glyph_of(&log, None, false);
        assert_eq!((icon, title.as_str()), ("debug-breakpoint-log", "Log Message: x is {x}"));
        assert_eq!(glyph_of(&log, None, true).0, "debug-breakpoint-log-unverified");
        let off = Breakpoint { enabled: false, ..log };
        assert_eq!(glyph_of(&off, None, true).0, "debug-breakpoint-log");
        assert_eq!(glyph_of(&off, None, true).2, "Disabled Logpoint");
        for name in
            ["circle-filled", "circle", "debug-breakpoint-conditional", "debug-breakpoint-log", "debug-stackframe"]
        {
            assert!(crate::icons::known(name), "{name}");
        }
    }

    #[test]
    fn the_hover_takes_the_names_before_the_one_under_the_pointer() {
        assert_eq!(expression_at("    total = order.items.count + 1", 20).as_deref(), Some("order.items"));
        assert_eq!(expression_at("    total = order.items.count + 1", 26).as_deref(), Some("order.items.count"));
        assert_eq!(expression_at("p->next->value", 10).as_deref(), Some("p->next->value"));
        assert_eq!(expression_at("x = 42", 5), None);
        assert_eq!(expression_at("x = (y)", 4), None);
        assert_eq!(expression_at("print(.x)", 7).as_deref(), Some("x"));
    }

    #[test]
    fn inline_values_name_the_variables_each_line_has() {
        let text = "def f(a, b):\n    c = a + b\n    return c * a\n";
        let vars = vec![("a".to_string(), "1".to_string()), ("b".into(), "2".into()), ("c".into(), "3".into())];
        let got = inline_values(text, 0, 2, &vars);
        assert_eq!(
            got,
            vec![(0, "a = 1, b = 2".into()), (1, "c = 3, a = 1, b = 2".into()), (2, "c = 3, a = 1".into())]
        );
        // Only up to the line stopped at, and a long value cut short.
        let long = vec![("c".to_string(), "x".repeat(80))];
        let got = inline_values(text, 0, 1, &long);
        assert_eq!(got.len(), 1);
        assert!(got[0].1.ends_with('…') && got[0].1.chars().count() == "c = ".len() + LONGEST_VALUE + 1);
    }

    #[test]
    fn breakpoints_are_sent_with_lines_from_one_and_without_the_disabled() {
        let all = vec![
            Breakpoint { condition: Some("i == 3".into()), ..bp(1, 4) },
            Breakpoint { enabled: false, ..bp(2, 6) },
            Breakpoint { log: Some("at {i}".into()), hit: Some(">2".into()), ..bp(3, 9) },
        ];
        let (args, ids) = set_args("/w/a.py", &all, Some(11));
        assert_eq!(args["source"], json!({"name": "a.py", "path": "/w/a.py"}));
        assert_eq!(
            args["breakpoints"],
            json!([{"line": 5, "condition": "i == 3"}, {"line": 10, "hitCondition": ">2", "logMessage": "at {i}"}, {"line": 12}])
        );
        assert_eq!(args["lines"], json!([5, 10, 12]));
        assert_eq!(ids, [Some(1), Some(3), None]);
        // Run to Cursor on a line that has one: not sent twice.
        assert_eq!(set_args("/w/a.py", &all, Some(4)).1, [Some(1), Some(3)]);
    }

    #[test]
    fn the_breakpoints_kept_for_the_folder_come_back() {
        let all = vec![
            Breakpoint { condition: Some("x".into()), ..bp(1, 0) },
            Breakpoint { enabled: false, log: Some("m".into()), ..bp(2, 7) },
        ];
        let kept = kept_of(&all);
        assert_eq!(kept[0]["line"], 1);
        let back = restored(&kept, 1);
        assert_eq!(back, all);
        assert!(restored(&json!([{"path": "a", "line": 0}, {"line": 3}]), 1).is_empty());
    }

    /// A window with this part, a folder, and what it sent.
    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        ui.folder.set("/w".into());
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let send: Send = Rc::new(move |v| seen.borrow_mut().push(v));
        register(ui, &send);
        (ui, send, sent)
    }

    fn last(sent: &Rc<RefCell<Vec<Value>>>, command: &str) -> Value {
        let sent = sent.borrow();
        sent.iter().rev().find(|m| m["type"] == "dap_send" && m["msg"]["command"] == command).cloned().expect(command)
    }

    fn reply(ui: Ui, send: &Send, sent: &Rc<RefCell<Vec<Value>>>, command: &str, body: Value) {
        let asked = last(sent, command);
        let me = session::client(ui);
        let m = json!({"type": "dap_msg", "client": me, "id": "s1",
            "msg": {"type": "response", "request_seq": asked["msg"]["seq"], "success": true, "body": body}});
        session::take(ui, &m, send);
    }

    fn event(ui: Ui, send: &Send, event: &str, body: Value) {
        let m = json!({"type": "dap_msg", "id": "s1", "msg": {"type": "event", "event": event, "body": body}});
        session::take(ui, &m, send);
    }

    /// A session of this window, initialized, its breakpoints asked.
    fn started(ui: Ui, send: &Send, sent: &Rc<RefCell<Vec<Value>>>) {
        session::start(ui, send, Some("App"));
        let m = json!({"type": "debug_started", "client": session::client(ui), "id": "s1", "name": "App",
            "kind": "debugpy", "configuration": {"request": "launch"}});
        session::take(ui, &m, send);
        reply(ui, send, sent, "initialize", json!({"supportsConfigurationDoneRequest": true}));
        event(ui, send, "initialized", json!({}));
    }

    #[test]
    fn a_session_gets_the_breakpoints_and_says_which_it_verified() {
        let (ui, send, sent) = window();
        toggle(ui, &send, "src/a.py", 4);
        toggle(ui, &send, "src/a.py", 9);
        toggle(ui, &send, "src/a.py", 9);
        assert_eq!(state(ui).list.with_untracked(Vec::len), 1, "the second click took it away");
        started(ui, &send, &sent);
        let asked = last(&sent, "setBreakpoints");
        assert_eq!(asked["msg"]["arguments"]["source"]["path"], "/w/src/a.py");
        assert_eq!(asked["msg"]["arguments"]["lines"], json!([5]));
        reply(ui, &send, &sent, "setBreakpoints", json!({"breakpoints": [{"id": 7, "verified": true, "line": 6}]}));
        let id = state(ui).list.with_untracked(|l| l[0].id);
        let v = state(ui).verified.with_untracked(|v| v.get(&id).cloned()).expect("verified");
        assert_eq!((v.verified, v.line), (true, Some(5)));
        assert_eq!(last(&sent, "configurationDone")["msg"]["command"], "configurationDone");
        // Drawn where the adapter put it, and found there.
        assert_eq!(at(ui, "src/a.py", 5).map(|b| b.id), Some(id));
        // The adapter changes its mind.
        event(ui, &send, "breakpoint", json!({"reason": "changed", "breakpoint": {"id": 7, "verified": false}}));
        assert!(!state(ui).verified.with_untracked(|v| v[&id].verified));
        // A breakpoint added while it runs is sent at once.
        toggle(ui, &send, "src/a.py", 1);
        assert_eq!(last(&sent, "setBreakpoints")["msg"]["arguments"]["lines"], json!([5, 2]));
    }

    #[test]
    fn enable_disable_and_remove_all_send_each_file_that_changed_once() {
        let (ui, send, sent) = window();
        started(ui, &send, &sent);
        toggle(ui, &send, "src/a.py", 4);
        toggle(ui, &send, "src/a.py", 9);
        toggle(ui, &send, "src/b.py", 1);
        let asked = || {
            let sent = sent.borrow();
            let asks = sent.iter().filter(|m| m["type"] == "dap_send" && m["msg"]["command"] == "setBreakpoints");
            asks.map(|m| m["msg"]["arguments"].clone()).collect::<Vec<_>>()
        };
        let before = asked().len();
        assert_eq!(before, 3, "each one added while it runs is sent at once");
        let since = |n: usize| asked()[n..].iter().map(|a| (a["source"]["path"].clone(), a["lines"].clone())).collect();
        set_enabled(ui, &send, state(ui).list.with_untracked(|l| l[2].id), false);
        let one = asked().len();
        set_all_enabled(ui, &send, false);
        let got: Vec<(Value, Value)> = since(one);
        assert_eq!(got, [(json!("/w/src/a.py"), json!([]))], "b.py's was disabled already: it is not sent again");
        set_all_enabled(ui, &send, false);
        assert_eq!(asked().len(), one + 1, "nothing changed: nothing sent");
        set_all_enabled(ui, &send, true);
        let two = asked().len();
        assert_eq!(two, one + 3);
        remove_all(ui, &send);
        let got: Vec<(Value, Value)> = since(two);
        assert_eq!(got, [(json!("/w/src/a.py"), json!([])), (json!("/w/src/b.py"), json!([]))]);
        assert!(state(ui).list.with_untracked(Vec::is_empty));
    }

    #[test]
    fn a_stop_shows_its_top_frame_and_run_to_cursor_goes_on_to_the_line() {
        let (ui, send, sent) = window();
        started(ui, &send, &sent);
        let s = session::find(ui, "s1").expect("session");
        event(ui, &send, "stopped", json!({"reason": "breakpoint", "threadId": 1}));
        assert!(s.stopped.with_untracked(Option::is_some));
        reply(
            ui,
            &send,
            &sent,
            "stackTrace",
            json!({"stackFrames": [
                {"id": 100, "name": "main", "line": 3, "source": {"path": "/w/src/a.py"}},
            ]}),
        );
        let top = state(ui).top.get_untracked().expect("top frame");
        assert_eq!((top.path.as_str(), top.line, top.id), ("src/a.py", 2, 100));
        let marks = marks_of(ui, "src/a.py");
        assert!(marks.iter().any(|m| matches!(m, Mark::Line { line: 2, .. })));
        // Run to Cursor at line 8: a breakpoint there for the session alone, then continue.
        state(ui).temp.set(Some(("s1".into(), "src/a.py".into(), 7)));
        sync(ui, &send, &s, "src/a.py", |_, _| {});
        assert_eq!(last(&sent, "setBreakpoints")["msg"]["arguments"]["lines"], json!([8]));
        go_on(ui, &send, &s, 1);
        assert_eq!(last(&sent, "continue")["msg"]["arguments"]["threadId"], 1);
        reply(ui, &send, &sent, "continue", json!({}));
        assert!(s.stopped.with_untracked(Option::is_none), "going on lets the stop go");
        assert_eq!(state(ui).top.get_untracked(), None, "and its frame");
        // The next stop takes Run to Cursor's breakpoint away.
        event(ui, &send, "stopped", json!({"reason": "breakpoint", "threadId": 1}));
        assert_eq!(state(ui).temp.get_untracked(), None);
        assert_eq!(last(&sent, "setBreakpoints")["msg"]["arguments"]["lines"], json!([]));
    }

    #[test]
    fn the_breakpoints_come_back_with_the_window_s_look() {
        let (ui, send, _) = window();
        let m = json!({"type": "state", "view_state": {"breakpoints": [{"path": "a.py", "line": 3, "enabled": true}]}});
        take(ui, &m, &send);
        assert_eq!(state(ui).list.with_untracked(|l| l.iter().map(|b| b.line).collect::<Vec<_>>()), [2]);
        assert_eq!(kept(ui)[0]["line"], 3);
        toggle(ui, &send, "a.py", 5);
        assert_eq!(kept(ui).as_array().map(Vec::len), Some(2));
    }
}
