//! Edit in place (Ctrl+I): lines of a file changed by the model where they stand. The lines chosen (else the caret's)
//! are lit and a box opens under them for what is to be done with them; Enter asks, Escape closes it. The answer is
//! shown in the text: the lines it takes away red, the new ones green under them, in rows kept empty for them
//! (`folding::set_fillers`), and a bar with Accept (Ctrl+Enter), Reject (Escape) and Try again, which opens the box
//! again with the words as they were. Where the editor wraps its lines, or the proposal is long, the bar has the lines
//! in a card of its own.
//!
//! The file's text is changed by Accept alone, as one edit that one Undo takes back; it is not saved. Until then
//! nothing of the proposal is in the document: a save, the language server and the dirty mark know nothing of it. There
//! is one at a time. An edit of the file, its text read again from the disk or its tab closed ends it, and Accept
//! compares the lines once more: where they are not what was asked about, nothing is changed. A tab that is only left
//! keeps it.
//!
//! The session is asked with `inline_edit` and answers with `inline_edited`, to every face: the id is this window's
//! own (`ca-cli/src/ide_inline.rs`).

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use floem::context::PaintCx;
use floem::event::EventListener;
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::{Point, Rect, Vec2};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::TextOverflow;
use floem::text::{Attrs, AttrsList, FamilyOwned, LineHeightValue, TextLayout};
use floem::views::editor::Editor;
use floem::views::editor::command::CommandExecuted;
use floem::views::editor::core::buffer::rope_text::{RopeText, RopeTextRef};
use floem::views::editor::core::cursor::CursorMode;
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::core::xi_rope::Rope;
use floem::views::editor::id::EditorId;
use floem::views::editor::keypress::KeypressMap;
use floem::views::editor::keypress::key::KeyInput;
use floem::views::editor::text::{Document, SimpleStyling, WrapMethod};
use floem::views::editor::text_document::TextDocument;
use floem::views::{
    Decorators, VirtualDirection, VirtualItemSize, clip, dyn_container, empty, h_stack, label, scroll, stack,
    text_editor_keys, v_stack, virtual_stack,
};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer;
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::decor::{Mark, Tint};
use crate::editor::folding;
use crate::menus::{self, Menu, item};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, button, look, toast};

pub const EDIT: &str = "codeArena.editInPlace";

/// The owner of the marks.
const OWNER: &str = "inline-edit";
/// The most lines and characters that are asked about, as the session has it.
const MOST_LINES: usize = 400;
const MOST_CHARS: usize = 24_000;
/// How much of the text before and after goes with them, in bytes: more than the model is given, so that the session
/// sees a secret whole before it cuts them.
const BEFORE: usize = 12_000;
const AFTER: usize = 4_000;
/// The most lines, red and green, that are shown in the text itself; more are in a card.
const IN_TEXT: usize = 40;
/// The most characters of a line that are drawn.
const DRAWN: usize = 1_000;
/// The card's rows, and how high it is at most.
const ROW: f64 = 18.0;
const CARD: f64 = 260.0;
/// The panel's width at most.
const WIDTH: f64 = 560.0;

const CHANGED: &str = "The file changed meanwhile, so the edit in place was closed. It changed nothing.";

/// What is being edited in place: whole lines of an open file, as they were when it began.
struct Open {
    /// This window's number of it.
    n: u64,
    path: String,
    doc: Rc<TextDocument>,
    /// The file's text then: another one ends this.
    text: Rope,
    /// The lines, from 0, the last one included, and where they are in the text.
    lines: (usize, usize),
    at: Range<usize>,
    old: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The box is open.
    Asking,
    /// The session was asked, with this number.
    Waiting(u64),
    /// The proposal is shown.
    Shown,
}

/// A proposal: the new text for the lines, and what of them it changes.
#[derive(Debug, PartialEq, Eq)]
pub struct Proposal {
    pub new: String,
    /// The lines of the old text it takes away, from 0 (none: between two lines), and the new ones in their stead.
    pub gone: Range<usize>,
    pub rows: Vec<String>,
    /// The bytes at the start and at the end of the old and the new text that are the same.
    pub same: (usize, usize),
}

/// What of `old` the text `new` changes: the lines between those that are the same at the start and at the end.
pub fn compared(old: &str, new: &str) -> Proposal {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let bytes = |l: &[&str]| l.iter().map(|l| l.len()).sum();
    Proposal {
        new: new.to_string(),
        gone: start..a.len() - end,
        rows: b[start..b.len() - end].iter().map(|l| l.trim_end_matches(['\n', '\r']).to_string()).collect(),
        same: (bytes(&a[..start]), bytes(&a[a.len() - end..])),
    }
}

/// The whole lines a selection takes, from 0; one that ends at a line's start leaves that line out.
fn lines_of(t: &RopeTextRef, from: usize, to: usize) -> (usize, usize) {
    let a = t.line_of_offset(from);
    let mut b = t.line_of_offset(to);
    if b > a && t.offset_of_line(b) == to {
        b -= 1;
    }
    (a, b)
}

/// Where a line begins; the text's end past the last.
fn start_of(t: &RopeTextRef, line: usize) -> usize {
    if line > t.last_line() { t.len() } else { t.offset_of_line(line) }
}

/// This part's state.
#[derive(Clone, Copy)]
struct Me {
    open: RwSignal<Option<Rc<Open>>>,
    step: RwSignal<Step>,
    /// What the person wrote in the box, kept for Try again.
    words: RwSignal<String>,
    error: RwSignal<String>,
    shown: RwSignal<Option<Rc<Proposal>>>,
    /// The editor that has the box: with the file in two groups, the one it was asked in.
    host: RwSignal<Option<EditorId>>,
    /// Whether the box takes the keys when it is made: not from what the person does elsewhere meanwhile.
    grabs: RwSignal<bool>,
    /// The panel's height, as laid out.
    height: RwSignal<f64>,
    /// The editors on screen that draw what is edited in place ([`follow`]).
    editors: RwSignal<Vec<Editor>>,
}

impl crate::ext::State for Me {
    fn new(ui: Ui) -> Me {
        Me {
            open: ui.scope.create_rw_signal(None),
            step: ui.scope.create_rw_signal(Step::Asking),
            words: ui.scope.create_rw_signal(String::new()),
            error: ui.scope.create_rw_signal(String::new()),
            shown: ui.scope.create_rw_signal(None),
            host: ui.scope.create_rw_signal(None),
            grabs: ui.scope.create_rw_signal(true),
            height: ui.scope.create_rw_signal(0.0),
            editors: ui.scope.create_rw_signal(Vec::new()),
        }
    }
}

fn set_if<T: PartialEq + 'static>(s: RwSignal<T>, v: T) {
    if s.with_untracked(|old| *old != v) {
        s.set(v);
    }
}

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// When the session was asked last.
    static ASKED: Cell<Option<Instant>> = const { Cell::new(None) };
    /// What tells this window's requests from another's.
    static WINDOW: String = {
        use std::hash::{BuildHasher, Hasher};
        let h = std::collections::hash_map::RandomState::new().build_hasher();
        format!("{:x}-{:x}", std::process::id(), h.finish())
    };
}

fn next() -> u64 {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

fn id_of(n: u64) -> String {
    WINDOW.with(|w| format!("{w}-{n}"))
}

/// The editor of that number, where it draws an edit in place: a tab's own. The merge editor's result, a side of a
/// compare and the settings' JSON do not, though a group may hold them as its editor, and nothing would be seen there.
fn drawn_in(ui: Ui, id: EditorId) -> Option<Editor> {
    ui.state::<Me>()
        .editors
        .with_untracked(|all| all.iter().find(|e| e.id() == id && e.cursor.try_get_untracked().is_some()).cloned())
}

/// The editor with the keys, when it is a tab's, of a file's text that may be changed.
fn live(ui: Ui) -> Option<(crate::state::Tab, Editor)> {
    let (path, editor) = ui.live.get_untracked()?;
    let tab = ui.tab(&path).filter(|t| t.is_file() && !t.file.is_empty())?;
    drawn_in(ui, editor.id())?;
    (editor.read_only.try_get_untracked() == Some(false)).then_some((tab, editor))
}

/// The editor that has the box, while it is on screen.
fn host(ui: Ui) -> Option<Editor> {
    drawn_in(ui, ui.state::<Me>().host.get_untracked()?)
}

fn wraps(editor: &Editor) -> bool {
    editor.es.with_untracked(|s| s.wrap_method()) != WrapMethod::None
}

/// Ctrl+I: the box under the lines chosen. With a proposal shown, its box again.
fn start(ui: Ui, send: &Send) {
    let me = ui.state::<Me>();
    let Some((tab, editor)) = live(ui) else { return };
    if let Some(open) = me.open.get_untracked() {
        if open.path == tab.path && me.step.get_untracked() == Step::Shown {
            again(ui);
            return;
        }
        end(ui, send);
    }
    let chosen = editor.cursor.with_untracked(|c| match &c.mode {
        CursorMode::Insert(sel) => match sel.regions() {
            [r] => Some((r.min(), r.max())),
            _ => None,
        },
        _ => Some((c.offset(), c.offset())),
    });
    let Some((from, to)) = chosen else {
        toast::info(ui, "Edit in Place takes one selection: there are several cursors.");
        return;
    };
    let text = tab.doc.text();
    let t = RopeTextRef::new(&text);
    let (a, b) = lines_of(&t, from.min(t.len()), to.min(t.len()));
    let at = t.offset_of_line(a)..start_of(&t, b + 1);
    // Their bytes first: only as many as may be sent are read.
    if b - a >= MOST_LINES || at.len() > 4 * MOST_CHARS || text.slice_to_cow(at.clone()).chars().count() > MOST_CHARS {
        toast::info(
            ui,
            &format!("Choose fewer lines to edit in place: {MOST_LINES} lines or {MOST_CHARS} characters at most."),
        );
        return;
    }
    let old = text.slice_to_cow(at.clone()).to_string();
    folding::open_lines(ui, &tab.path, a, b);
    let open = Open { n: next(), path: tab.path.clone(), doc: tab.doc.clone(), text, lines: (a, b), at, old };
    set_if(me.words, String::new());
    set_if(me.error, String::new());
    set_if(me.shown, None);
    me.step.set(Step::Asking);
    me.grabs.set(true);
    me.host.set(Some(editor.id()));
    me.open.set(Some(Rc::new(open)));
    draw(ui);
}

/// The words asked of the session.
fn ask(ui: Ui, send: &Send, words: &str) {
    let me = ui.state::<Me>();
    let Some(open) = me.open.get_untracked() else { return };
    me.words.set(words.to_string());
    if words.trim().is_empty() {
        return;
    }
    let t = RopeTextRef::new(&open.text);
    // From and to a line's start, so no character is cut.
    let from = match open.at.start.saturating_sub(BEFORE) {
        0 => 0,
        n => start_of(&t, t.line_of_offset(n) + 1).min(open.at.start),
    };
    let to = match open.at.end + AFTER {
        n if n >= t.len() => t.len(),
        n => t.offset_of_line(t.line_of_offset(n)).max(open.at.end),
    };
    let n = next();
    set_if(me.error, String::new());
    me.step.set(Step::Waiting(n));
    ASKED.with(|at| at.set(Some(Instant::now())));
    send(json!({
        "type": "inline_edit", "id": id_of(n), "path": ui.tab(&open.path).map_or(open.path.clone(), |t| t.file),
        "language": crate::language::id(ui, &open.path), "instruction": words,
        "before": open.text.slice_to_cow(from..open.at.start), "text": open.old,
        "after": open.text.slice_to_cow(open.at.end..to),
    }));
    // Escape is the editor's from here.
    if let Some(e) = whose(ui, &open.path) {
        crate::editor::focus(&e);
    }
}

/// The editor of that file that takes the keys, and the caret, after the box: the one with the keys, else the one that
/// has the box (another group's editor may have had the keys before the box was clicked).
fn whose(ui: Ui, path: &str) -> Option<Editor> {
    let live = ui.live.get_untracked().filter(|(p, e)| p == path && drawn_in(ui, e.id()).is_some()).map(|(_, e)| e);
    live.or_else(|| host(ui))
}

/// The box again, with the words as they were.
fn again(ui: Ui) {
    open_again(ui, true);
}

fn open_again(ui: Ui, grabs: bool) {
    let me = ui.state::<Me>();
    if me.open.with_untracked(Option::is_none) {
        return;
    }
    me.grabs.set(grabs);
    set_if(me.shown, None);
    me.step.set(Step::Asking);
    draw(ui);
}

/// What was asked is waited for no more: the box again.
fn stop(ui: Ui, send: &Send) {
    let me = ui.state::<Me>();
    if let Step::Waiting(n) = me.step.get_untracked() {
        send(json!({"type": "inline_edit_stop", "id": id_of(n)}));
        again(ui);
    }
}

/// It ends, and leaves nothing: no mark, no empty row, no request.
fn end(ui: Ui, send: &Send) {
    let me = ui.state::<Me>();
    let Some(open) = me.open.get_untracked() else { return };
    if let Step::Waiting(n) = me.step.get_untracked() {
        send(json!({"type": "inline_edit_stop", "id": id_of(n)}));
    }
    me.open.set(None);
    set_if(me.shown, None);
    set_if(me.host, None);
    me.step.set(Step::Asking);
    crate::decor::clear(ui, OWNER, &open.path);
    folding::set_fillers(&open.path, Vec::new());
}

/// Reject, or Escape.
fn reject(ui: Ui, send: &Send) {
    let editor = ui.state::<Me>().open.get_untracked().and_then(|o| whose(ui, &o.path));
    end(ui, send);
    if let Some(e) = editor {
        crate::editor::focus(&e);
    }
}

/// The proposal put in the place of the lines, as one edit; nothing where they are not as they were.
fn accept(ui: Ui, send: &Send) {
    let me = ui.state::<Me>();
    let (Some(open), Some(p)) = (me.open.get_untracked(), me.shown.get_untracked()) else { return };
    let tab = ui.tab(&open.path).filter(|t| Rc::ptr_eq(&t.doc, &open.doc));
    let editor = whose(ui, &open.path);
    // Closed first: the edit is not one that ends it.
    end(ui, send);
    let now = open.doc.text();
    if tab.is_none() || !(now.ptr_eq(&open.text) || now.to_string() == open.text.to_string()) {
        toast::error(ui, CHANGED);
        return;
    }
    let (from, to) = (open.at.start + p.same.0, open.at.end - p.same.1);
    let new = &p.new[p.same.0..p.new.len() - p.same.1];
    let mut edits = std::iter::once((Selection::region(from, to), new));
    open.doc.edit(&mut edits, EditType::Other);
    if let Some(e) = editor {
        e.cursor.update(|c| c.set_insert(Selection::caret(from)));
        crate::editor::focus(&e);
    }
}

fn waits(ui: Ui) -> bool {
    matches!(ui.state::<Me>().step.get_untracked(), Step::Waiting(_))
}

/// Whether that is the request waited for.
fn waits_for(ui: Ui, id: &Value) -> bool {
    matches!(ui.state::<Me>().step.get_untracked(), Step::Waiting(n) if id.as_str() == Some(id_of(n).as_str()))
}

/// An answer of the session's, when it is the one waited for.
fn answered(ui: Ui, m: &Value) {
    let me = ui.state::<Me>();
    let Some(open) = me.open.get_untracked().filter(|_| waits_for(ui, &m["id"])) else { return };
    let Some(new) = m["text"].as_str() else {
        failed(ui, m["error"].as_str().unwrap_or("The session gave no answer."));
        return;
    };
    if new == open.old {
        failed(ui, "The model changed nothing. Say it another way.");
        return;
    }
    me.shown.set(Some(Rc::new(compared(&open.old, new))));
    me.step.set(Step::Shown);
    draw(ui);
}

/// Why there is no proposal, over the box with the words as they were. It takes the keys from the file's editor alone:
/// a person who writes to the agent meanwhile goes on there.
fn failed(ui: Ui, why: &str) {
    let me = ui.state::<Me>();
    set_if(me.error, why.to_string());
    let here = ui.live.with_untracked(|l| l.as_ref().is_some_and(|(_, e)| Some(e.id()) == me.host.get_untracked()));
    let waited = ASKED.with(Cell::get).map_or(Duration::MAX, |at| at.elapsed());
    open_again(ui, here && takes_keys(crate::keymap::focus(), waited));
}

/// Whether the box takes the keys from what has them, that long after it was asked. What has them says so a moment
/// after it is given them, so an answer that fails at once finds the box still said to have them. Afterwards only the
/// file's editor gives them up: the chat's box says nothing of itself.
fn takes_keys(now: crate::keymap::Focus, waited: Duration) -> bool {
    now == crate::keymap::Focus::Editor || waited < Duration::from_millis(300)
}

/// Whether the proposal is shown in the text itself, not in a card.
fn in_text(p: &Proposal, wraps: bool) -> bool {
    !wraps && p.gone.len() + p.rows.len() <= IN_TEXT
}

/// The empty rows a proposal and the panel need, each run by the line it is above.
fn fillers(lines: (usize, usize), p: Option<&Proposal>, panel: usize) -> Vec<(usize, usize)> {
    let mut all = Vec::new();
    if let Some(p) = p.filter(|p| !p.rows.is_empty()) {
        all.push((lines.0 + p.gone.end, p.rows.len()));
    }
    all.push((lines.1 + 1, panel));
    all
}

/// How many rows the panel takes.
fn panel_rows(height: f64, line: f64) -> usize {
    ((height + 6.0) / line.max(1.0)).ceil().max(1.0) as usize
}

/// The lines' marks and the empty rows, given for the step it is at.
fn draw(ui: Ui) {
    let me = ui.state::<Me>();
    let Some(open) = me.open.get_untracked() else { return };
    let p = me.shown.get_untracked();
    let gone = p.as_ref().map(|p| open.lines.0 + p.gone.start..open.lines.0 + p.gone.end);
    let marks = (open.lines.0..=open.lines.1).filter_map(|line| match &gone {
        None => Some(Mark::Line { line, bg: Tint::Theme(|c| c.fold_bg) }),
        Some(gone) => gone.contains(&line).then_some(Mark::Line { line, bg: Tint::Theme(|c| c.diff_removed) }),
    });
    crate::decor::set(ui, OWNER, &open.path, marks.collect());
    // Off screen it is drawn again once it is shown (`follow`).
    let host = host(ui);
    let line = host.as_ref().map_or(20.0, |e| e.line_height(0).into());
    let p = p.filter(|p| in_text(p, host.as_ref().is_some_and(wraps)));
    let rows = panel_rows(me.height.get_untracked(), line);
    folding::set_fillers(&open.path, fillers(open.lines, p.as_deref(), rows));
}

/// A key pressed in an editor: Escape and, with a proposal shown, Ctrl+Enter (Cmd+Enter), of the file it is of.
pub fn key(ui: Ui, key: &Key, mods: Modifiers) -> bool {
    let me = ui.state::<Me>();
    if me.open.with_untracked(Option::is_none) {
        return false;
    }
    let of_it = me.open.with_untracked(|o| {
        ui.live.with_untracked(|l| {
            // Not in one that does not show it: nobody accepts what is not seen.
            o.as_ref().zip(l.as_ref()).is_some_and(|(o, (path, e))| o.path == *path && drawn_in(ui, e.id()).is_some())
        })
    });
    let Some(send) = ui.out.get_untracked().filter(|_| of_it) else { return false };
    match key {
        Key::Named(NamedKey::Escape) if mods.is_empty() => reject(ui, &send),
        Key::Named(NamedKey::Enter)
            if (mods == Modifiers::CONTROL || mods == Modifiers::META) && me.step.get_untracked() == Step::Shown =>
        {
            accept(ui, &send)
        }
        _ => return false,
    }
    true
}

// ==== Drawn ====

/// Where the lines asked about end in an editor's text, before the panel's rows; and where the green rows begin.
fn places(open: &Open, p: Option<&Proposal>, e: &Editor, panel: usize) -> (f64, f64) {
    let line = f64::from(e.line_height(0));
    match folding::followed(&open.path, e) {
        Some(map) => {
            let bottom = map.row_of_line(open.lines.1 + 1).saturating_sub(panel);
            let green = p.map_or(bottom, |p| {
                let under = open.lines.0 + p.gone.end;
                let rest = if under == open.lines.1 + 1 { panel } else { 0 };
                map.row_of_line(under).saturating_sub(p.rows.len() + rest)
            });
            (bottom as f64 * line, green as f64 * line)
        }
        None => {
            let y = wrapped_end(open, e, line);
            (y, y)
        }
    }
}

/// Where the lines asked about end in an editor that wraps its lines. Only the rows on screen are looked at: past them
/// it is the edge they are beyond.
fn wrapped_end(open: &Open, e: &Editor, line: f64) -> f64 {
    // The last line's own end, before its break.
    let end = open.at.end - usize::from(open.old.ends_with('\n'));
    e.screen_lines.with_untracked(|rows| {
        let mut y = None;
        for row in rows.iter_line_info() {
            if row.vline_info.interval.start > end {
                break;
            }
            y = Some(row.vline_y + line);
        }
        y.unwrap_or_else(|| e.viewport.with_untracked(|v| v.y0))
    })
}

/// How far under the editor's top the panel is: `y` is that of the lines' end. Lines that wrap have no empty rows kept
/// for it, so there it stays in the editor's height, over the text where it must.
fn panel_top(y: f64, height: f64, room: f64, wraps: bool) -> f64 {
    if wraps { (y + 4.0).min(room - height - 8.0).max(0.0) } else { y + 4.0 }
}

/// An editor of a file with what is edited in place in it: the green rows under its text (its lines are drawn without
/// a background), and the panel over it. While nothing is, neither does anything.
pub fn follow<V: IntoView + 'static>(ui: Ui, view: V, editor: &Editor, path: &str) -> impl IntoView + use<V> {
    let me = ui.state::<Me>();
    let origin = floem::reactive::create_rw_signal(Point::ZERO);
    let size = floem::reactive::create_rw_signal(0.0);
    let rows = Rows {
        id: ViewId::new(),
        ui,
        editor: editor.clone(),
        path: path.to_string(),
        origin,
        laid: RefCell::new(None),
    };
    let id = rows.id;
    let (viewport, screen, colors, window_origin) =
        (editor.viewport, editor.screen_lines, ui.colors, editor.window_origin);
    create_effect(move |was: Option<bool>| {
        // Followed only while there is something to draw.
        let on = me.shown.with(Option::is_some);
        if on {
            viewport.track();
            screen.track();
            colors.track();
            window_origin.track();
            origin.track();
        }
        if on || was == Some(true) {
            id.request_paint();
        }
        on
    });
    me.editors.update(|all| all.push(editor.clone()));
    // The editor that had the panel gone (its group closed, the tab left and shown again): this one has it now.
    let eid = editor.id();
    let of = path.to_string();
    create_effect(move |_| {
        if me.host.get().is_none() && me.open.with_untracked(|o| o.as_ref().is_some_and(|o| o.path == of)) {
            me.host.set(Some(eid));
        }
    });
    let of = path.to_string();
    let es = editor.es;
    // Whether the lines wrap too: the proposal is in the card then, in the text else.
    let here = create_memo(move |_| {
        (me.host.get() == Some(eid))
            .then(|| me.open.with(|o| o.as_ref().filter(|o| o.path == of).map(|o| o.n)))
            .flatten()
            .map(|n| (n, me.step.get(), es.with(|s| s.wrap_method()) != WrapMethod::None))
    });
    create_effect(move |_| {
        if here.get().is_some() {
            floem::reactive::untrack(|| draw(ui));
        }
    });
    let (e, shown_in) = (editor.clone(), editor.clone());
    let panel = dyn_container(
        move || here.get(),
        move |now| match now {
            Some((_, step, _)) => panel(ui, step, &shown_in),
            None => empty().into_any(),
        },
    )
    .on_resize(move |r| {
        if me.host.get_untracked() == Some(eid) && (me.height.get_untracked() - r.height()).abs() > 0.5 {
            me.height.set(r.height());
            draw(ui);
            in_view(ui, eid);
        }
    })
    .style(move |s| {
        // Nothing else is followed while there is no panel: every scroll would style this again.
        let Some(open) = me.open.get().filter(|_| here.with(Option::is_some)) else { return s.hide() };
        let (Some(o), Some(v)) = (e.window_origin.try_get(), e.viewport.try_get()) else { return s.hide() };
        let (line, height, wraps) = (f64::from(e.line_height(0)), me.height.get(), wraps(&e));
        if wraps {
            e.screen_lines.track();
        }
        let y = places(&open, None, &e, panel_rows(height, line)).0 - v.y0;
        let y = panel_top(y, height, v.height(), wraps) + o.y - origin.get().y;
        let left = o.x - origin.get().x + 4.0;
        // The minimap lies over the right of this view, and the ruler is at its end.
        let right = crate::editor::minimap::room(&e) + crate::decor::RULER;
        let width = (size.get() - right - left - 8.0).clamp(160.0, WIDTH);
        s.absolute().inset_left(left).inset_top(y).width(width)
    });
    // Cut at the editor's edges: scrolled, the panel goes under the tabs, not over them.
    clip(
        stack((rows.style(|s| s.absolute().size_full()), view.into_view().style(|s| s.size_full()), panel))
            .on_move(move |p| origin.set(p))
            .on_resize(move |r| set_if(size, r.width()))
            .style(|s| s.size_full()),
    )
    .on_cleanup(move || {
        me.editors.try_update(|all| all.retain(|e| e.id() != eid));
        if me.host.try_get_untracked().flatten() == Some(eid) {
            me.host.set(None);
        }
    })
    .style(|s| s.size_full())
}

/// The panel scrolled to where it is seen, when it is under the editor's end; the box just opened, when it is over the
/// editor's top too.
fn in_view(ui: Ui, eid: EditorId) {
    floem::action::exec_after(Duration::from_millis(30), move |_| {
        let me = ui.state::<Me>();
        let Some(open) = me.open.get_untracked() else { return };
        let Some((_, e)) = ui.live.get_untracked().filter(|(p, e)| *p == open.path && e.id() == eid) else { return };
        let Some(v) = e.viewport.try_get_untracked() else { return };
        let height = me.height.get_untracked();
        let y = places(&open, None, &e, panel_rows(height, e.line_height(0).into())).0;
        let under = y + height + 12.0 - v.y1;
        if under > 0.0 {
            e.scroll_to.set(Some(Vec2::new(v.x0, (v.y0 + under).min(y).max(0.0))));
        } else if y < v.y0 && me.step.get_untracked() == Step::Asking && me.grabs.get_untracked() {
            e.scroll_to.set(Some(Vec2::new(v.x0, (y - v.height() / 2.0).max(0.0))));
        }
    });
}

/// The new lines, in the rows kept for them: those on screen are drawn, none is laid out twice.
struct Rows {
    id: ViewId,
    ui: Ui,
    editor: Editor,
    path: String,
    origin: RwSignal<Point>,
    laid: RefCell<Option<Laid>>,
}

/// The rows' text as laid out for one proposal, colour and size.
struct Laid {
    of: Rc<Proposal>,
    look: (floem::peniko::Color, usize),
    rows: Vec<TextLayout>,
}

/// A line as it is drawn: its tabs as spaces, a very long one cut.
fn drawn(text: &str, tab: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    for c in text.chars().take(DRAWN) {
        if c == '\t' {
            let n = tab.max(1) - col % tab.max(1);
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    if text.chars().nth(DRAWN).is_some() {
        out.push('…');
    }
    out
}

impl View for Rows {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let me = self.ui.state::<Me>();
        let (Some(open), Some(p)) = (me.open.get_untracked(), me.shown.get_untracked()) else {
            self.laid.replace(None);
            return;
        };
        let e = &self.editor;
        if open.path != self.path || !in_text(&p, wraps(e)) {
            return;
        }
        let Some(size) = self.id.get_size() else { return };
        let c = self.ui.colors.get_untracked();
        let style = e.style();
        let (font, line) = (style.font_size(e.id(), 0), f64::from(e.line_height(0)));
        let look = (c.editor_fg, font);
        let mut laid = self.laid.borrow_mut();
        if laid.as_ref().is_none_or(|l| !Rc::ptr_eq(&l.of, &p) || l.look != look) {
            let family = style.font_family(e.id(), 0);
            let attrs = Attrs::new()
                .family(&family)
                .font_size(font as f32)
                .line_height(LineHeightValue::Px(line as f32))
                .color(c.editor_fg);
            let tab = style.tab_width(e.id(), 0);
            let lay = |text: &String| {
                let mut l = TextLayout::new();
                l.set_text(&drawn(text, tab), AttrsList::new(attrs));
                l
            };
            *laid = Some(Laid { of: p.clone(), look, rows: p.rows.iter().map(lay).collect() });
        }
        let Some(laid) = laid.as_ref() else { return };
        let (v, o) = (e.viewport.get_untracked(), e.window_origin.get_untracked() - self.origin.get_untracked());
        let top = places(&open, Some(&p), e, panel_rows(me.height.get_untracked(), line)).1 - v.y0 + o.y;
        cx.save();
        cx.clip(&Rect::new(o.x, o.y, size.width, size.height));
        for (i, l) in laid.rows.iter().enumerate() {
            let y = top + i as f64 * line;
            if y + line < 0.0 || y > size.height {
                continue;
            }
            cx.fill(&Rect::new(o.x, y, size.width, y + line), c.diff_added, 0.0);
            cx.draw_text(l, Point::new(o.x - v.x0, y));
        }
        cx.restore();
    }
}

/// The panel under the lines, by the step it is at.
fn panel(ui: Ui, step: Step, editor: &Editor) -> AnyView {
    let t = ui.colors;
    let me = ui.state::<Me>();
    let with = move |f: fn(Ui, &Send)| {
        move || {
            if let Some(send) = ui.out.get_untracked() {
                f(ui, &send);
            }
        }
    };
    let quiet = move |text: String| {
        label(move || text.clone())
            .style(move |s| s.font_size(11.0).color(t.get().desc).min_width(0.0).text_overflow(TextOverflow::Wrap))
    };
    let body = match step {
        Step::Asking => {
            let error = label(move || me.error.get()).style(move |s| {
                s.color(t.get().error)
                    .line_height(1.4)
                    .min_width(0.0)
                    .text_overflow(TextOverflow::Wrap)
                    .apply_if(me.error.with(String::is_empty), |s| s.hide())
            });
            v_stack((error, input(ui), quiet("What to do with these lines? Enter asks, Escape closes.".into())))
                .into_any()
        }
        Step::Waiting(_) => h_stack((
            label(move || format!("Working: {}", me.words.get()))
                .style(move |s| s.color(t.get().desc).min_width(0.0).flex_grow(1.0_f32).text_ellipsis()),
            button(t, "Stop", false, with(stop)),
        ))
        .style(|s| s.items_center().gap(look::GAP_SM).width_full())
        .into_any(),
        Step::Shown => {
            let card = match (me.open.get_untracked(), me.shown.get_untracked()) {
                (Some(open), Some(p)) if !in_text(&p, wraps(editor)) => card(ui, &open, &p),
                _ => empty().style(|s| s.hide()).into_any(),
            };
            let accept_keys = if crate::keymap::os() == crate::keymap::Os::Mac { "Cmd+Enter" } else { "Ctrl+Enter" };
            let none_new = me.shown.with_untracked(|p| p.as_ref().is_some_and(|p| p.rows.is_empty()));
            let said = if none_new { "The red lines go. " } else { "" };
            let bar = h_stack((
                button(t, "Accept", true, with(accept)),
                button(t, "Reject", false, with(reject)),
                button(t, "Try again", false, with(|ui, _| again(ui))),
                quiet(format!("{said}{accept_keys} accepts, Escape rejects")),
            ))
            .style(|s| s.items_center().gap(look::GAP_SM).flex_wrap(floem::style::FlexWrap::Wrap));
            v_stack((card, bar)).into_any()
        }
    };
    v_stack((body.style(|s| s.width_full().min_width(0.0).gap(4.0)),))
        // A press in it is not one in the text under it.
        .on_event_stop(EventListener::PointerDown, |_| {})
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .padding(look::GAP_SM)
                .font_size(look::TEXT_SM)
                .color(c.fg)
                .background(c.widget)
                .border(1.0)
                .border_color(c.widget_border)
                .border_radius(look::R_LG);
            look::lift(s, &c, look::Lift::Low)
        })
        .into_any()
}

/// The box the words are written in: Enter asks, Escape closes it.
fn input(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let me = ui.state::<Me>();
    let map = Rc::new(KeypressMap::default());
    let styling = SimpleStyling::builder()
        .font_size(13)
        .line_height(20.0)
        .font_family(FamilyOwned::parse_list(&crate::widgets::UI_FONT).collect())
        .wrap(WrapMethod::None)
        .build();
    let (words, grabs) = (me.words.get_untracked(), me.grabs.get_untracked());
    let len = words.len();
    let field = text_editor_keys(words, move |editor, press, mods| {
        let KeyInput::Keyboard(key, _) = &press.key else {
            return crate::editor::keys::default_key(&map, editor, press, mods);
        };
        let send = ui.out.get_untracked();
        match (key, send) {
            (Key::Named(NamedKey::Escape), Some(send)) => reject(ui, &send),
            (Key::Named(NamedKey::Enter), Some(send)) => {
                let words = editor.with_untracked(|e| e.doc().text().to_string());
                ask(ui, &send, &words);
            }
            (Key::Named(NamedKey::Tab | NamedKey::Escape | NamedKey::Enter), _) => {}
            _ => return crate::editor::keys::default_key(&map, editor, press, mods),
        }
        CommandExecuted::Yes
    })
    .styling(styling)
    .editor_style(move |s| {
        let c = t.get();
        s.hide_gutter(true).cursor_surrounding_lines(0).selection_color(c.selection).cursor_color(c.cursor)
    });
    let editor = field.editor().clone();
    editor.cursor.update(|c| c.set_insert(Selection::region(0, len)));
    // Kept as they are written: the tab may be left with the box open.
    let doc = Rc::downgrade(&editor.doc());
    let field = field.update(move |_| {
        if let Some(doc) = doc.upgrade() {
            me.words.set(doc.text().to_string());
        }
    });
    if grabs {
        floem::action::exec_after(Duration::from_millis(10), move |_| crate::editor::focus(&editor));
    }
    crate::keymap::tracked(field, crate::keymap::Focus::Input).style(move |s| {
        let c = t.get();
        s.width_full()
            .min_width(0.0)
            .height(look::H_LG)
            .padding_horiz(4.0)
            .background(c.input_bg)
            .color(c.fg)
            .border(1.0)
            .border_color(c.focus)
    })
}

/// The lines taken away and those put in, in a card that scrolls: only the rows seen are made.
fn card(ui: Ui, open: &Open, p: &Proposal) -> AnyView {
    let t = ui.colors;
    let old = open.old.split_inclusive('\n').skip(p.gone.start).take(p.gone.len());
    let rows: im::Vector<(usize, bool, String)> = old
        .map(|l| (false, drawn(l.trim_end_matches(['\n', '\r']), 4)))
        .chain(p.rows.iter().map(|l| (true, drawn(l, 4))))
        .enumerate()
        .map(|(i, (new, l))| (i, new, l))
        .collect();
    let height = (rows.len() as f64 * ROW).min(CARD);
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| ROW)),
        move || rows.clone(),
        |r| r.0,
        move |(_, new, text)| {
            h_stack((
                label(move || if new { "+" } else { "-" }).style(|s| s.width(16.0).flex_shrink(0.0_f32)),
                label(move || text.clone()),
            ))
            .style(move |s| {
                let c = t.get();
                s.height(ROW)
                    .min_width_full()
                    .items_center()
                    .background(if new { c.diff_added } else { c.diff_removed })
                    .color(c.editor_fg)
            })
        },
    )
    .style(|s| s.flex_col().min_width_full());
    scroll(list)
        .style(move |s| {
            s.width_full()
                .height(height)
                .background(t.get().editor_bg)
                .border_radius(look::R_SM)
                .font_family(MONO_FONT.clone())
                .font_size(12.0)
        })
        .into_any()
}

/// What it adds to the window's registries, once at start: the command, its key and its row in the editor's menu; and
/// it ends when its file's text or tab is another.
pub fn register(ui: Ui, send: &Send) {
    let me = ui.state::<Me>();
    commands::add(
        // Its key is in the keymap's table, for the editor alone: in a terminal Ctrl+I is Tab.
        command(EDIT, "Code Arena", "Edit in Place", start).when(|ui| live(ui).is_some()),
    );
    menus::add(Menu::EditorContext, item(EDIT).title("Code Arena: Edit in Place").group("1_chat").order(4));
    let send = send.clone();
    ui.scope.create_effect(move |_| {
        ui.edited.track();
        ui.tabs.track();
        let Some(open) = me.open.get_untracked() else { return };
        let tab = ui.tab(&open.path);
        let closed = tab.is_none();
        // The text itself is not read: one that was edited is another rope.
        if tab.is_some_and(|t| Rc::ptr_eq(&t.doc, &open.doc)) && open.doc.text().ptr_eq(&open.text) {
            return;
        }
        end(ui, &send);
        if !closed {
            toast::info(ui, CHANGED);
        }
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "inline_edited" => answered(ui, m),
        // The link to the host is down, or the session does not take it now: said where it was asked.
        "refused" if m["of"] == "inline_edit" && waits_for(ui, &m["id"]) => {
            failed(ui, m["reason"].as_str().unwrap_or("The session did not take it."));
        }
        // The host's driver went with the link: what was asked of it is not answered.
        "remote_link" if matches!(m["state"].as_str(), Some("lost" | "failed")) && waits(ui) => {
            failed(ui, "The link to the host dropped. Ask again once it is up.");
        }
        "driver_stopped" if waits(ui) => failed(ui, "The session stopped before it answered."),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    type Asked = Rc<RefCell<Vec<Value>>>;

    /// A window with a file open in an editor, and what it sent.
    fn window(path: &str, text: &str) -> (Ui, Send, Asked, Editor) {
        crate::icons::load();
        let ui = Ui::new();
        let sent: Asked = Rc::default();
        let to = sent.clone();
        let send: Send = Rc::new(move |m| to.borrow_mut().push(m));
        ui.out.set(Some(send.clone()));
        register(ui, &send);
        ui.take(&json!({"type": "file", "path": path, "text": text, "modified": 1}), &send);
        let doc = ui.tab(path).expect("open").doc;
        folding::attach(ui, path, &doc);
        let editor = Editor::new(ui.scope, doc, Rc::new(SimpleStyling::new()), false);
        ui.state::<Me>().editors.update(|all| all.push(editor.clone()));
        ui.live.set(Some((path.to_string(), editor.clone())));
        (ui, send, sent, editor)
    }

    fn choose(e: &Editor, from: usize, to: usize) {
        e.cursor.update(|c| c.set_insert(Selection::region(from, to)));
    }

    fn text(ui: Ui, path: &str) -> String {
        ui.tab(path).expect("open").doc.text().to_string()
    }

    fn undo(e: &Editor) {
        let undo = floem::views::editor::command::Command::Edit(floem::views::editor::core::command::EditCommand::Undo);
        e.doc().run_command(e, &undo, None, Modifiers::empty());
    }

    /// The last thing asked of the session.
    fn last(sent: &Asked) -> Value {
        sent.borrow().iter().rev().find(|m| m["type"] == "inline_edit").cloned().expect("asked")
    }

    fn answer(ui: Ui, send: &Send, id: &Value, text: &str) {
        ui.take(&json!({"type": "inline_edited", "id": id, "path": "x", "text": text}), send);
    }

    fn nothing_left(ui: Ui, path: &str) -> bool {
        let me = ui.state::<Me>();
        me.open.with_untracked(Option::is_none)
            && me.shown.with_untracked(Option::is_none)
            && folding::map(path).is_none_or(|m| m.filled() == 0)
            && crate::decor::of(path).is_none_or(|m| m.lines.is_empty())
    }

    const TEXT: &str = "one\ntwo\nthree\nfour\n";

    #[test]
    fn a_selection_grows_to_whole_lines_and_is_asked_about_with_the_text_around_it() {
        let (ui, send, sent, e) = window("ie/a.rs", TEXT);
        // From the middle of "two" to the start of "four": the lines "two" and "three".
        choose(&e, 5, 14);
        start(ui, &send);
        ask(ui, &send, "   ");
        assert!(sent.borrow().iter().all(|m| m["type"] != "inline_edit"), "no words, nothing asked");
        ask(ui, &send, "shout");
        let m = last(&sent);
        assert_eq!(
            (&m["before"], &m["text"], &m["after"]),
            (&json!("one\n"), &json!("two\nthree\n"), &json!("four\n"))
        );
        assert_eq!((&m["path"], &m["instruction"]), (&json!("ie/a.rs"), &json!("shout")));
        assert_eq!(text(ui, "ie/a.rs"), TEXT);
    }

    #[test]
    fn only_accept_changes_the_text_and_one_undo_takes_it_back() {
        let (ui, send, sent, e) = window("ie/b.rs", TEXT);
        choose(&e, 5, 5);
        start(ui, &send);
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "TWO\n2\n");
        assert_eq!(text(ui, "ie/b.rs"), TEXT);
        // An editor that was never drawn wraps its lines, so the new ones are in the card and the bar alone has rows.
        assert!(folding::map("ie/b.rs").is_some_and(|m| m.filled() > 0), "rows for the bar");
        assert!(key(ui, &Key::Named(NamedKey::Enter), Modifiers::CONTROL));
        assert_eq!(text(ui, "ie/b.rs"), "one\nTWO\n2\nthree\nfour\n");
        assert!(nothing_left(ui, "ie/b.rs"));
        undo(&e);
        assert_eq!(text(ui, "ie/b.rs"), TEXT);
        // What was typed just before is another step, and so is what is typed after.
        e.doc().edit(&mut std::iter::once((Selection::caret(0), "x")), EditType::InsertChars);
        choose(&e, 0, 0);
        start(ui, &send);
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "XONE\n");
        accept(ui, &send);
        e.doc().edit(&mut std::iter::once((Selection::caret(0), "y")), EditType::InsertChars);
        assert_eq!(text(ui, "ie/b.rs"), "yXONE\ntwo\nthree\nfour\n");
        undo(&e);
        assert_eq!(text(ui, "ie/b.rs"), "XONE\ntwo\nthree\nfour\n");
        undo(&e);
        assert_eq!(text(ui, "ie/b.rs"), "xone\ntwo\nthree\nfour\n");
    }

    #[test]
    fn all_of_a_text_may_go_and_one_written_from_right_to_left_is_put_in_whole() {
        let (ui, send, sent, e) = window("ie/l.rs", "\tone\n\tسلام دنیا");
        choose(&e, 0, 7);
        start(ui, &send);
        ask(ui, &send, "shout");
        assert_eq!(last(&sent)["text"], "\tone\n\tسلام دنیا");
        answer(ui, &send, &last(&sent)["id"], "\tone\n\tسلام جهان");
        assert_eq!(ui.state::<Me>().shown.with_untracked(|p| p.as_ref().map(|p| p.gone.clone())), Some(1..2));
        accept(ui, &send);
        assert_eq!(text(ui, "ie/l.rs"), "\tone\n\tسلام جهان");
        choose(&e, 0, 7);
        start(ui, &send);
        ask(ui, &send, "delete them");
        answer(ui, &send, &last(&sent)["id"], "");
        accept(ui, &send);
        assert_eq!(text(ui, "ie/l.rs"), "");
        undo(&e);
        assert_eq!(text(ui, "ie/l.rs"), "\tone\n\tسلام جهان");
    }

    #[test]
    fn an_answer_that_fails_takes_the_keys_from_the_files_own_editor_alone() {
        let (ui, send, sent, e) = window("ie/m.rs", TEXT);
        choose(&e, 0, 0);
        let me = ui.state::<Me>();
        start(ui, &send);
        ask(ui, &send, "shout");
        // Another file's editor has the keys.
        ui.live.set(None);
        ui.take(&json!({"type": "inline_edited", "id": last(&sent)["id"], "error": "No."}), &send);
        assert_eq!((me.step.get_untracked(), me.grabs.get_untracked()), (Step::Asking, false));
        // Asked for by the person, the box takes them.
        again(ui);
        assert!(me.grabs.get_untracked());
        use crate::keymap::Focus;
        let later = Duration::from_secs(2);
        assert!(takes_keys(Focus::Editor, later) && takes_keys(Focus::None, Duration::ZERO));
        assert!([Focus::None, Focus::Input, Focus::Terminal].into_iter().all(|f| !takes_keys(f, later)));
    }

    #[test]
    fn where_lines_wrap_the_panel_stays_in_the_editor() {
        assert_eq!(panel_top(900.0, 60.0, 400.0, false), 904.0, "its rows are scrolled with the text");
        assert_eq!(panel_top(100.0, 60.0, 400.0, true), 104.0);
        assert_eq!(panel_top(390.0, 60.0, 400.0, true), 332.0);
        assert_eq!(panel_top(10.0, 60.0, 40.0, true), 0.0);
    }

    #[test]
    fn escape_leaves_nothing_and_ends_what_is_asked() {
        let (ui, send, sent, e) = window("ie/c.rs", TEXT);
        let escape = Key::Named(NamedKey::Escape);
        assert!(!key(ui, &escape, Modifiers::empty()), "the editor's own while nothing is open");
        choose(&e, 0, 0);
        start(ui, &send);
        assert!(!nothing_left(ui, "ie/c.rs"));
        ask(ui, &send, "shout");
        let id = last(&sent)["id"].clone();
        assert!(!key(ui, &Key::Named(NamedKey::Enter), Modifiers::CONTROL), "nothing to accept yet");
        assert!(key(ui, &escape, Modifiers::empty()));
        assert_eq!(sent.borrow().last(), Some(&json!({"type": "inline_edit_stop", "id": id})));
        // An answer that was on its way is let go.
        answer(ui, &send, &id, "ONE\n");
        assert!(nothing_left(ui, "ie/c.rs"));
        // And a proposal that is rejected.
        start(ui, &send);
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "ONE\n");
        assert!(key(ui, &escape, Modifiers::empty()));
        assert!(nothing_left(ui, "ie/c.rs"));
        assert_eq!(text(ui, "ie/c.rs"), TEXT);
    }

    #[test]
    fn an_answer_to_another_window_or_to_an_earlier_question_is_passed_over() {
        let (ui, send, sent, e) = window("ie/d.rs", TEXT);
        choose(&e, 0, 0);
        start(ui, &send);
        ask(ui, &send, "shout");
        let first = last(&sent)["id"].clone();
        answer(ui, &send, &json!("other-1"), "X\n");
        stop(ui, &send);
        ask(ui, &send, "whisper");
        assert_ne!(last(&sent)["id"], first);
        answer(ui, &send, &first, "X\n");
        assert!(ui.state::<Me>().shown.with_untracked(Option::is_none));
        assert_eq!(ui.state::<Me>().words.get_untracked(), "whisper");
    }

    #[test]
    fn a_text_changed_meanwhile_ends_it_and_is_never_written_over() {
        let (ui, send, sent, e) = window("ie/e.rs", TEXT);
        choose(&e, 5, 5);
        start(ui, &send);
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "TWO\n");
        // Typed before the lines: they are elsewhere now.
        e.doc().edit(&mut std::iter::once((Selection::caret(0), "zero\n")), EditType::InsertChars);
        accept(ui, &send);
        assert_eq!(text(ui, "ie/e.rs"), "zero\none\ntwo\nthree\nfour\n");
        assert!(nothing_left(ui, "ie/e.rs"));
        // Any edit ends it by itself, an undo too.
        start(ui, &send);
        e.doc().edit(&mut std::iter::once((Selection::caret(0), "x")), EditType::InsertChars);
        assert!(nothing_left(ui, "ie/e.rs"));
        start(ui, &send);
        undo(&e);
        assert!(nothing_left(ui, "ie/e.rs"));
    }

    #[test]
    fn the_file_read_again_from_the_disk_ends_it() {
        let (ui, send, sent, e) = window("ie/k.rs", TEXT);
        choose(&e, 5, 5);
        start(ui, &send);
        ask(ui, &send, "shout");
        let id = last(&sent)["id"].clone();
        ui.take(&json!({"type": "file", "path": "ie/k.rs", "text": "two\none\n", "modified": 2}), &send);
        assert_eq!(text(ui, "ie/k.rs"), "two\none\n");
        assert!(nothing_left(ui, "ie/k.rs"));
        answer(ui, &send, &id, "TWO\n");
        assert!(nothing_left(ui, "ie/k.rs"));
        assert_eq!(text(ui, "ie/k.rs"), "two\none\n");
    }

    #[test]
    fn its_file_s_tab_closed_ends_it() {
        let (ui, send, sent, e) = window("ie/f.rs", TEXT);
        choose(&e, 5, 5);
        start(ui, &send);
        ask(ui, &send, "shout");
        ui.live.set(None);
        ui.tabs.update(|t| t.clear());
        assert_eq!(sent.borrow().last().map(|m| m["type"].clone()), Some(json!("inline_edit_stop")));
        assert!(nothing_left(ui, "ie/f.rs"));
    }

    #[test]
    fn an_error_and_a_refusal_open_the_box_again_with_the_words() {
        let (ui, send, sent, e) = window("ie/g.rs", TEXT);
        choose(&e, 0, 0);
        start(ui, &send);
        ask(ui, &send, "shout");
        let id = last(&sent)["id"].clone();
        ui.take(&json!({"type": "inline_edited", "id": id, "path": "ie/g.rs", "error": "No."}), &send);
        let me = ui.state::<Me>();
        assert_eq!((me.step.get_untracked(), me.error.get_untracked().as_str()), (Step::Asking, "No."));
        assert_eq!(me.words.get_untracked(), "shout");
        ask(ui, &send, "shout");
        let refused = |id: &Value| json!({"type": "refused", "of": "inline_edit", "id": id, "down": true, "reason": "The link is down."});
        ui.take(&refused(&json!("other-1")), &send);
        assert!(waits(ui), "another window's");
        ui.take(&refused(&last(&sent)["id"]), &send);
        assert_eq!((me.step.get_untracked(), me.error.get_untracked().as_str()), (Step::Asking, "The link is down."));
        // The link drops while it is waited for.
        ask(ui, &send, "shout");
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "lost"}), &send);
        assert_eq!(me.step.get_untracked(), Step::Asking);
        assert!(me.error.with_untracked(|e| e.contains("dropped")));
        // The session's process ends while it is waited for.
        ask(ui, &send, "shout");
        ui.take(&json!({"type": "driver_stopped"}), &send);
        assert_eq!(me.step.get_untracked(), Step::Asking);
        assert!(me.error.with_untracked(|e| e.contains("stopped")));
        // The same text is no proposal.
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "one\n");
        assert_eq!(me.step.get_untracked(), Step::Asking);
    }

    #[test]
    fn what_is_not_one_selection_of_a_file_that_may_be_changed_is_not_begun() {
        let (ui, send, _, e) = window("ie/h.rs", TEXT);
        let mut two = Selection::caret(0);
        two.add_region(floem::views::editor::core::selection::SelRegion::caret(6));
        e.cursor.update(|c| c.set_insert(two));
        start(ui, &send);
        assert!(nothing_left(ui, "ie/h.rs"));
        choose(&e, 0, 0);
        e.read_only.set(true);
        start(ui, &send);
        assert!(nothing_left(ui, "ie/h.rs"));
        let (ui, send, _, e) = window("ie/i.rs", &"x\n".repeat(MOST_LINES + 1));
        choose(&e, 0, 2 * (MOST_LINES + 1));
        start(ui, &send);
        assert!(nothing_left(ui, "ie/i.rs"));
    }

    /// The merge editor's result as a group has it: the file's own text and path, in an editor that draws no edit in
    /// place.
    fn result(ui: Ui, path: &str) -> Editor {
        let doc = ui.tab(path).expect("open").doc;
        let result = Editor::new(ui.scope, doc, Rc::new(SimpleStyling::new()), false);
        crate::editor::groups::groups(ui).editors.update(|e| {
            e.insert(crate::editor::groups::focused(ui), (path.to_string(), result.clone()));
        });
        ui.live.set(Some((path.to_string(), result.clone())));
        result
    }

    #[test]
    fn in_an_editor_that_does_not_draw_it_nothing_is_begun_and_no_key_accepts() {
        let (ui, send, sent, e) = window("ie/o.rs", TEXT);
        let merge = result(ui, "ie/o.rs");
        choose(&merge, 0, 0);
        assert!(live(ui).is_none(), "not offered");
        start(ui, &send);
        assert!(nothing_left(ui, "ie/o.rs"));
        // A proposal shown in the file's tab, and the result has the keys: they are its own.
        ui.live.set(Some(("ie/o.rs".into(), e.clone())));
        choose(&e, 0, 0);
        start(ui, &send);
        ask(ui, &send, "shout");
        answer(ui, &send, &last(&sent)["id"], "ONE\n");
        result(ui, "ie/o.rs");
        assert!(!key(ui, &Key::Named(NamedKey::Enter), Modifiers::CONTROL));
        assert!(!key(ui, &Key::Named(NamedKey::Escape), Modifiers::empty()));
        assert_eq!(text(ui, "ie/o.rs"), TEXT);
        assert!(ui.state::<Me>().shown.with_untracked(Option::is_some));
    }

    #[test]
    fn its_view_alone_makes_an_editor_one_that_draws_it() {
        let (ui, ..) = window("ie/p.rs", TEXT);
        let me = ui.state::<Me>();
        me.editors.set(Vec::new());
        assert!(live(ui).is_none());
        let (_, e) = ui.live.get_untracked().expect("live");
        let _view = follow(ui, empty(), &e, "ie/p.rs");
        assert!(live(ui).is_some());
    }

    #[test]
    fn the_caret_goes_to_the_editor_with_the_box_where_another_file_had_the_keys() {
        let (ui, send, sent, e) = window("ie/q.rs", TEXT);
        choose(&e, 14, 14);
        start(ui, &send);
        ask(ui, &send, "delete it");
        answer(ui, &send, &last(&sent)["id"], "");
        ui.take(&json!({"type": "file", "path": "ie/r.rs", "text": "", "modified": 1}), &send);
        let other = Editor::new(ui.scope, ui.tab("ie/r.rs").expect("open").doc, Rc::new(SimpleStyling::new()), false);
        ui.live.set(Some(("ie/r.rs".into(), other)));
        choose(&e, 19, 19);
        accept(ui, &send);
        assert_eq!(text(ui, "ie/q.rs"), "one\ntwo\nthree\n");
        assert_eq!(e.cursor.with_untracked(|c| c.offset()), 14, "not past the text's end");
    }

    #[test]
    fn windows_line_ends_and_a_last_line_without_one_stay_as_they_are() {
        let (ui, send, sent, e) = window("ie/j.rs", "a\r\nb\r\nc");
        choose(&e, 3, 8);
        start(ui, &send);
        ask(ui, &send, "shout");
        assert_eq!(last(&sent)["text"], "b\r\nc");
        answer(ui, &send, &last(&sent)["id"], "b\r\nC\r\nD");
        let p = ui.state::<Me>().shown.get_untracked().expect("shown");
        assert_eq!((p.gone.clone(), p.rows.clone()), (1..2, vec!["C".to_string(), "D".to_string()]));
        accept(ui, &send);
        assert_eq!(text(ui, "ie/j.rs"), "a\r\nb\r\nC\r\nD");
    }

    #[test]
    fn a_proposal_says_only_the_lines_it_changes() {
        let p = compared("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!((p.gone, p.rows, p.same), (1..2, vec!["B".to_string()], (2, 2)));
        // Only put in, only taken away, and all of it away.
        assert_eq!((compared("a\nb\n", "a\nx\nb\n").gone, compared("a\nb\n", "a\nx\nb\n").rows.len()), (1..1, 1));
        assert_eq!((compared("a\nx\nb\n", "a\nb\n").gone, compared("a\nx\nb\n", "a\nb\n").rows.len()), (1..2, 0));
        assert_eq!((compared("a\nb\n", "").gone, compared("a\nb\n", "").rows.len()), (0..2, 0));
        // The same line twice is not counted from both ends.
        let p = compared("a\n", "a\na\n");
        assert_eq!((p.gone, p.rows.len(), p.same), (1..1, 1, (2, 0)));
        // The rows: under the lines taken away, then the panel's under the last line asked about.
        let p = compared("a\nb\nc\n", "a\nB\nX\nc\n");
        assert_eq!(fillers((10, 12), Some(&p), 3), vec![(12, 2), (13, 3)]);
        assert_eq!(fillers((10, 12), None, 2), vec![(13, 2)]);
        assert!(in_text(&p, false) && !in_text(&p, true));
        assert!(!in_text(&compared("", &"x\n".repeat(IN_TEXT + 1)), false));
    }

    #[test]
    fn its_key_is_a_file_editors_and_the_shells_own_in_a_terminal() {
        let (ui, ..) = window("ie/n.rs", TEXT);
        let i = Key::Character("i".into());
        let focus = |editor: bool| {
            crate::keymap::context_key("editorTextFocus", move |_| json!(editor));
            crate::keymap::context_key("terminalFocus", move |_| json!(!editor));
        };
        focus(true);
        assert_eq!(crate::keymap::command_of(ui, &i, Modifiers::CONTROL).as_deref(), Some(EDIT));
        focus(false);
        assert_eq!(crate::keymap::command_of(ui, &i, Modifiers::CONTROL), None);
        assert!(!crate::keys_hook::terminal(ui, &i, Modifiers::CONTROL), "Tab, for the shell");
    }

    #[test]
    fn a_drawn_line_has_its_tabs_as_spaces_and_an_end() {
        assert_eq!(drawn("\ta\tb", 4), "    a   b");
        let long = drawn(&"x".repeat(DRAWN + 5), 4);
        assert!(long.ends_with('…') && long.chars().count() == DRAWN + 1);
    }
}
