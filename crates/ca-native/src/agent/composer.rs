//! The chat's input, as the old Code Arena's: a box of several lines that grows with what is typed (to 280 px), with
//! its toolbar under the text, and a line of hints under the box before the first message where there is room for it.
//! The toolbar has few controls: Attach (a paperclip: a menu of what goes with the message) and Tools (a wrench: a
//! menu of what the agent may use), each of the rows the chat's parts add, asked as it opens; the providers' button;
//! the mode and model pickers, what says a state that is not the usual one (the wrench with a count while a tool group
//! is off), the context ring, Stop, and a round button that sends. Tab from the text goes to Attach, then on along the
//! toolbar. Enter sends, Shift+Enter begins a new line; while an answer is
//! written the message waits for it ("Queue"). ↑ and ↓ bring back what was sent before: this session's messages, then
//! what this folder sent (the terminal's too). Escape goes back to what was being typed, then stops the turn.
//!
//! While there is no thread yet the box stands in the middle of the view, three rows tall, under "What should we
//! work on?" and over three cards that each send a first message at once. It is the same box when the thread
//! begins: what is typed in it, and the keys, stay.
//!
//! What is typed is `ui.draft`, kept for the folder with the window's look (`view_state.draft`), so it is there
//! again after a restart. A message the session refuses comes back into the box.
//!
//! The rest of the window reaches the box through `chat_bridge` (installed here), and the chat's other parts add
//! what they draw to the places around it (`slots.rs`).

use std::borrow::Cow;
use std::rc::Rc;
use std::time::{Duration, Instant};

use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::Rect;
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::{CursorStyle, FlexDirection, FlexWrap, Position, TextOverflow};
use floem::text::{FamilyOwned, Weight};
use floem::views::editor::Editor;
use floem::views::editor::command::CommandExecuted;
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::mode::Mode;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::id::EditorId;
use floem::views::editor::keypress::KeypressMap;
use floem::views::editor::keypress::key::KeyInput;
use floem::views::editor::keypress::press::KeyPress;
use floem::views::editor::text::{Styling, WrapMethod};
use floem::views::{
    Decorators, container, dyn_container, empty, h_stack, h_stack_from_iter, label, stack, text_editor_keys, v_stack,
    v_stack_from_iter,
};
use floem::{AnyView, IntoView, View, ViewId};
use serde_json::{Value, json};

use super::pickers::pill;
use super::slots::{self, Menu, Slot};
use super::{control, queue_bar};
use crate::chat_bridge::{self, Bridge, Caret, Piece};
use crate::commands::{self, command};
use crate::icons::icon;
use crate::model::Kind;
use crate::scenes;
use crate::state::{Picker, Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{By, pressable};
use crate::widgets::{Theme, UI_FONT, bold, look};

/// The box's text: its size and the height of a row of it.
const FONT: usize = 13;
const ROW: f64 = 18.0;
/// The tallest the text grows before it scrolls.
const TALLEST: f64 = 280.0;
/// The rows the box has with nothing typed: in the middle of the view before there is a thread, and under one.
const ROWS_AT_FIRST: usize = 3;
const ROWS_UNDER_A_THREAD: usize = 1;
/// The widest the box and what is around it are: the thread's column.
const WIDEST: f64 = look::COLUMN;
/// From this width on, the cards stand side by side.
const CARDS_IN_A_ROW: f64 = 720.0;
/// The view's widths from which the line of hints has room: its short form, and all of it.
const HINTS_SHORT: f64 = 440.0;
const HINTS_WHOLE: f64 = 600.0;

const ASK: &str = "Ask Code Arena to read, change or run something";
/// While a program from before the queue (on another machine) writes an answer.
const ASK_OLDER: &str = "Enter: into this run";

/// What a card of the empty view sends: its icon and its words.
const FIRST_MESSAGES: [(&str, &str); 3] = [
    ("beaker", "How is this project built and tested? Run the tests and tell me what fails."),
    ("checklist", "Find the TODOs and FIXMEs in the code and sum them up by area."),
    ("diff", "Review the uncommitted changes (git diff) and point out problems."),
];

/// The modes the session takes, each with what it lets run without asking (a safe Python run is contained on Linux
/// only: see the mode picker's).
const MODES: [(&str, &str); 4] = [
    ("ask", "edits and commands ask first"),
    (
        "auto-edit",
        if cfg!(target_os = "linux") {
            "file edits and safe Python run without asking; commands ask"
        } else {
            "file edits run without asking; commands ask"
        },
    ),
    (
        "plan",
        if cfg!(target_os = "linux") {
            "read-only and safe Python; no edits, no commands"
        } else {
            "read-only: no edits, no commands"
        },
    ),
    ("yolo", "nothing asks: edits and commands run at once"),
];

/// What `mode` lets run without asking, in the words the mode switch shows ("file edits run without asking; commands
/// ask"); none for a name that is no mode.
pub(crate) fn mode_lets(mode: &str) -> Option<&'static str> {
    MODES.iter().find(|(name, _)| *name == mode).map(|(_, lets)| *lets)
}

/// The command that stops the turn, under VS Code's id.
pub const STOP: &str = "workbench.action.chat.cancel";

/// The command that chooses a mode.
pub fn mode_command(mode: &str) -> String {
    format!("codeArena.agent.mode.{mode}")
}

/// How long the folder's history is taken as it came before ↑ asks for it again.
const HISTORY_FRESH: Duration = Duration::from_secs(30);
/// The most messages sent that wait to hear whether the session took them.
const MOST_WAITING: usize = 32;
/// How long after the last key what is typed is kept for the folder.
const KEEP_AFTER: Duration = Duration::from_millis(800);

/// A message sent and not yet answered: its key, what was typed for it (empty: nothing of the box's), the message
/// as it went, and, once the session queued it behind a running answer, its number there and its words as queued.
#[derive(Clone, Debug, PartialEq)]
struct Waiting {
    key: String,
    typed: String,
    msg: Value,
    queued: Option<(u64, String)>,
}

/// The box's own state.
#[derive(Clone, Copy)]
pub struct Composer {
    /// The box on screen: its editor (none while the Agent view is not drawn).
    live: RwSignal<Option<Editor>>,
    /// The box's frame on screen (its border), for what is placed against it.
    frame: RwSignal<Option<ViewId>>,
    /// Whether the box has the keys.
    focused: RwSignal<bool>,
    /// The keys are to go to the box once it is drawn.
    focus_wanted: RwSignal<bool>,
    /// The rows the text takes as it is drawn (a long line wraps).
    rows: RwSignal<usize>,
    /// The view's width, in the steps the hints and the cards change at.
    width: RwSignal<Width>,
    /// Which message sent before is in the box (none: what the person is typing).
    at: RwSignal<Option<usize>>,
    /// What was being typed when ↑ first brought a message back.
    typing: RwSignal<String>,
    /// What this folder sent before, the newest first (the session's `history`).
    older: RwSignal<Rc<Vec<String>>>,
    /// When the folder's history was last asked for.
    asked: RwSignal<Option<Instant>>,
    /// The messages sent that the session has not answered yet, or has queued and not read yet.
    waiting: RwSignal<Vec<Waiting>>,
    /// The number of the next message sent, and what tells this window's messages from another's.
    next: RwSignal<u64>,
    window: RwSignal<u64>,
    /// What is typed as it was last kept for the folder.
    kept: RwSignal<String>,
    /// The toolbar's Attach and Tools buttons (Attach is where Tab from the text goes).
    attach: RwSignal<Option<ViewId>>,
    tools: RwSignal<Option<ViewId>>,
}

impl crate::ext::State for Composer {
    fn new(ui: Ui) -> Composer {
        let s = ui.scope;
        // Replies go to every window of the session: this one's keys begin with a number of its own.
        let window = u64::from(std::process::id())
            ^ std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or_default();
        Composer {
            live: s.create_rw_signal(None),
            frame: s.create_rw_signal(None),
            focused: s.create_rw_signal(false),
            focus_wanted: s.create_rw_signal(false),
            rows: s.create_rw_signal(1),
            width: s.create_rw_signal(Width::Narrow),
            at: s.create_rw_signal(None),
            typing: s.create_rw_signal(String::new()),
            older: s.create_rw_signal(Rc::new(Vec::new())),
            asked: s.create_rw_signal(None),
            waiting: s.create_rw_signal(Vec::new()),
            next: s.create_rw_signal(1),
            window: s.create_rw_signal(window & 0xff_ffff),
            kept: s.create_rw_signal(String::new()),
            attach: s.create_rw_signal(None),
            tools: s.create_rw_signal(None),
        }
    }
}

/// The view's width, as far as what is drawn changes with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Width {
    /// No room for the hints.
    Narrow,
    /// Room for the hints without "↑ for what you sent before".
    Hints,
    /// Room for all the hints.
    AllHints,
    /// Room for the cards side by side.
    Wide,
}

/// Whether the line of hints is drawn: only where there is room for it, and only before the first message (once
/// there is a thread the keys are known, and the line would only take room from it).
fn hint_shown(width: Width, at_first: bool) -> bool {
    at_first && width != Width::Narrow
}

fn width_of(px: f64) -> Width {
    if px >= CARDS_IN_A_ROW {
        Width::Wide
    } else if px >= HINTS_WHOLE {
        Width::AllHints
    } else if px >= HINTS_SHORT {
        Width::Hints
    } else {
        Width::Narrow
    }
}

/// The line of hints at a width (empty: there is no room for it).
fn hints(width: Width) -> &'static str {
    match width {
        Width::Narrow => "",
        Width::Hints => "Enter to send · Shift+Enter for a new line · / for skills and commands",
        Width::AllHints | Width::Wide => {
            "Enter to send · Shift+Enter for a new line · ↑ for what you sent before · / for skills and commands"
        }
    }
}

/// How tall the text is drawn: its rows, no fewer than the box has with nothing typed, no taller than it grows.
fn text_height(rows: usize, least: usize) -> f64 {
    (rows.max(least) as f64 * ROW).min(TALLEST)
}

/// A name with its first letter a capital, as the modes are named.
fn capital(s: &str) -> String {
    let mut rest = s.chars();
    rest.next().map(|c| c.to_uppercase().chain(rest).collect()).unwrap_or_default()
}

/// The line under "What should we work on?": the project and the mode in force.
fn welcome_line(folder: &str, mode: &str) -> String {
    let project = folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or("");
    let place = if project.is_empty() { "this folder" } else { project };
    let what = format!("Code Arena reads and changes the code in {place}, and runs commands.");
    match mode_lets(mode) {
        Some(lets) => format!("{what} Mode {}: {lets}.", capital(mode)),
        None => what,
    }
}

/// One list for ↑, the newest first: this session's messages, then the folder's; none empty, and a text sent
/// twice once, where it was sent last.
fn recall_list(here: &[String], older: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for text in here.iter().chain(older).map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if !all.iter().any(|had| had == text) {
            all.push(text.to_string());
        }
    }
    all
}

/// A key that may step through what was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recall {
    Up,
    Down,
    Escape,
}

/// Where the caret is, for ↑ and ↓: on the text's first row as drawn, on its last, and whether the box holds a
/// one-line message just brought back, untouched (the arrows then step on at once, wrapped or not).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Place {
    first_row: bool,
    last_row: bool,
    untouched: bool,
}

/// What a key does to which message is in the box: none when the key is the box's own (the caret moves);
/// else the message to show (none: what was being typed).
fn recall_step(key: Recall, at: Option<usize>, count: usize, place: Place) -> Option<Option<usize>> {
    match key {
        Recall::Escape => at.map(|_| None),
        Recall::Up => {
            let next = at.map_or(0, |at| at + 1);
            (next < count && (place.untouched || place.first_row)).then_some(Some(next))
        }
        Recall::Down => {
            let at = at?;
            (place.untouched || place.last_row).then_some(at.checked_sub(1))
        }
    }
}

/// This session's own messages, the newest first: what the person typed, not what the session said to itself.
fn sent_here(ui: Ui) -> Vec<String> {
    let mut here = queue_bar::words(ui);
    here.extend(ui.items.with_untracked(|items| {
        items
            .iter()
            .rev()
            .filter_map(|item| match &item.kind {
                Kind::User(q) | Kind::Queued { question: q, .. } if !q.carried && !q.note => {
                    Some(if q.typed.is_empty() { q.text.clone() } else { q.typed.clone() })
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    }));
    here
}

/// The editor of the box on screen. One whose signals are gone (its view's scope disposed with no cleanup run) is
/// none.
fn on_screen(ui: Ui) -> Option<Editor> {
    ui.state::<Composer>().live.get_untracked().filter(|e| e.cursor.try_get_untracked().is_some())
}

/// The box's text as it is now.
pub(crate) fn text(ui: Ui) -> String {
    match on_screen(ui) {
        Some(editor) => editor.text().to_string(),
        None => ui.draft.get_untracked(),
    }
}

/// A part of an editor's text made another, the caret put after it.
fn edit(editor: &Editor, from: usize, to: usize, with: &str) {
    let len = editor.text().len();
    let to = to.min(len);
    let from = from.min(to);
    editor.doc().edit_single(Selection::region(from, to), with, EditType::Other);
    editor.cursor.update(|c| c.set_insert(Selection::caret(from + with.len())));
}

/// The box's text made this, the caret at its end.
fn set_text(ui: Ui, new: &str) {
    if let Some(editor) = on_screen(ui) {
        let len = editor.text().len();
        edit(&editor, 0, len, new);
    }
    if ui.draft.with_untracked(|d| d != new) {
        ui.draft.set(new.to_string());
    }
}

/// Words put after what the box holds, the caret or the selection left where it is: the person may be typing.
fn append(ui: Ui, more: &str) {
    if let Some(editor) = on_screen(ui) {
        let (offset, chosen) = editor.cursor.with_untracked(|c| (c.offset(), c.get_selection()));
        let len = editor.text().len();
        editor.doc().edit_single(Selection::region(len, len), more, EditType::Other);
        let kept = match chosen {
            Some((a, z)) if a != z => Selection::region(a, z),
            _ => Selection::caret(offset),
        };
        editor.cursor.update(|c| c.set_insert(kept));
        let now = editor.text().to_string();
        if ui.draft.with_untracked(|d| *d != now) {
            ui.draft.set(now);
        }
    } else {
        ui.draft.update(|d| d.push_str(more));
    }
}

/// A part of the box's text (from, to, in bytes) made another.
fn replace(ui: Ui, from: usize, to: usize, with: &str) {
    match on_screen(ui) {
        Some(editor) => edit(&editor, from, to, with),
        None => ui.draft.update(|d| {
            let to = to.min(d.len());
            let from = from.min(to);
            if d.is_char_boundary(from) && d.is_char_boundary(to) {
                d.replace_range(from..to, with);
            }
        }),
    }
}

/// The keys go to the box, now if it is drawn, else once it is.
fn focus_soon(ui: Ui) {
    ui.state::<Composer>().focus_wanted.set(true);
    floem::action::exec_after(Duration::from_millis(30), move |_| focus_now(ui));
}

fn focus_now(ui: Ui) {
    let me = ui.state::<Composer>();
    if me.focus_wanted.get_untracked()
        && let Some(id) = on_screen(ui).and_then(|e| e.editor_view_id.get_untracked())
    {
        me.focus_wanted.set(false);
        id.request_focus();
    }
}

/// A press on the scene under an empty chat's box: the box has the keys after it when it had them before.
pub fn keep_keys(ui: Ui) {
    if ui.state::<Composer>().focused.get_untracked() {
        focus_soon(ui);
    }
}

/// The chat shown, the keys in its box.
fn open_chat(ui: Ui) {
    ui.reveal(crate::layout::View::Agent);
    focus_soon(ui);
}

/// A message goes to the session: these words with what the chat's parts send with the next message (a quote,
/// lines of files, attachments). `typed`: what is put back in the box if the session refuses it. False: there was
/// nothing to send. `other`: the way the setting does not say (into the running answer, or queued for after it).
fn say(ui: Ui, send: &Send, words: &str, typed: &str, other: bool) -> bool {
    let me = ui.state::<Composer>();
    let n = me.next.get_untracked();
    let key = format!("{:x}-{n}", me.window.get_untracked());
    let mut msg = json!({"type": "send", "text": words.trim(), "key": key});
    if let Some(when) = queue_bar::when(ui, other) {
        msg["when"] = json!(when);
    }
    chat_bridge::fill(ui, &mut msg);
    if msg["text"].as_str().is_none_or(|t| t.trim().is_empty()) {
        // No part gave it words: what they took out of the box goes back.
        chat_bridge::came_back(ui, &msg);
        return false;
    }
    me.next.set(n + 1);
    me.waiting.update(|w| {
        w.push(Waiting { key, typed: typed.to_string(), msg: msg.clone(), queued: None });
        if w.len() > MOST_WAITING {
            w.remove(0);
        }
    });
    send(msg);
    super::thread::follow(ui);
    true
}

/// What is in the box is sent (while an answer is written: the way the setting says, or with `other` the other), and
/// the box emptied.
fn submit(ui: Ui, send: &Send, other: bool) {
    let typed = text(ui).trim().to_string();
    if (typed.is_empty() && !chat_bridge::more(ui)) || !chat_bridge::ready(ui) {
        return;
    }
    if say(ui, send, &typed, &typed, other) {
        set_text(ui, "");
        let me = ui.state::<Composer>();
        me.at.set(None);
        me.typing.set(String::new());
    }
}

/// The folder's history asked for: now, or unless it came a moment ago.
fn ask_history(ui: Ui, send: &Send, now: bool) {
    let me = ui.state::<Composer>();
    if now || me.asked.get_untracked().is_none_or(|at| at.elapsed() > HISTORY_FRESH) {
        me.asked.set(Some(Instant::now()));
        send(json!({"type": "history"}));
    }
}

/// ↑, ↓ or Escape in the box: true when it stepped through what was sent before.
fn recall(ui: Ui, send: &Send, key: Recall, place: Place) -> bool {
    let me = ui.state::<Composer>();
    let at = me.at.get_untracked();
    if at.is_none() && key == Recall::Up {
        ask_history(ui, send, false);
    }
    let list = recall_list(&sent_here(ui), &me.older.get_untracked());
    let Some(next) = recall_step(key, at, list.len(), place) else { return false };
    if at.is_none() {
        me.typing.set(text(ui));
    }
    let shown = match next {
        Some(n) => list[n].clone(),
        None => me.typing.get_untracked(),
    };
    me.at.set(next);
    set_text(ui, &shown);
    true
}

/// Where the caret is in an editor, for ↑ and ↓ (`shown`: the message brought back that the box holds, if any).
/// None while words are chosen: the arrows are the box's own then.
fn place_in(editor: &Editor, shown: Option<&str>) -> Option<Place> {
    let (offset, affinity, chosen) = editor.cursor.with_untracked(|c| (c.offset(), c.affinity, c.get_selection()));
    if chosen.is_some_and(|(from, to)| from != to) {
        return None;
    }
    let text = editor.text().to_string();
    let row = editor.vline_of_offset(offset, affinity).get();
    Some(Place {
        first_row: row == 0,
        last_row: row == editor.last_vline().get(),
        untouched: shown.is_some_and(|s| s == text && offset == text.len() && !text.contains('\n')),
    })
}

/// A key as the editor's own keymap has it.
fn own_key(map: &KeypressMap, editor: &Editor, press: &KeyPress, mods: Modifiers) -> CommandExecuted {
    let command = map.keymaps.get(press).or_else(|| {
        let insert = editor.cursor.with_untracked(|c| c.get_mode()) == Mode::Insert;
        let mut press = press.clone();
        press.mods.set(Modifiers::SHIFT, false);
        if insert { map.keymaps.get(&press) } else { None }
    });
    match command {
        Some(command) => editor.doc().run_command(editor, command, Some(1), mods),
        None => CommandExecuted::No,
    }
}

/// A key pressed in the box. The chat's parts are offered it first (a menu open over the box); then Enter sends
/// (while an answer is written, Ctrl+Enter sends the other way),
/// ↑ and ↓ step through what was sent, Escape goes back to what was typed or stops the turn; the rest is the
/// editor's, and what it does not take with Ctrl or Alt held is the workbench's. While an input method composes,
/// every key is its own.
fn key_in_box(ui: Ui, send: &Send, map: &KeypressMap, editor: &Editor, press: &KeyPress, mods: Modifiers) -> bool {
    let KeyInput::Keyboard(key, _) = &press.key else {
        return own_key(map, editor, press, mods) == CommandExecuted::Yes;
    };
    let composing = editor.doc().preedit().preedit.with_untracked(|p| p.is_some());
    if !composing {
        if chat_bridge::key(ui, send, key, mods) {
            return true;
        }
        let held = Modifiers::CONTROL | Modifiers::ALT | Modifiers::META | Modifiers::SHIFT;
        // Ctrl+Enter (Cmd+Enter): the way Enter does not send. With nothing running and nothing queued it is no key of
        // the box's.
        if *key == Key::Named(NamedKey::Enter)
            && (mods & held == Modifiers::CONTROL || mods & held == Modifiers::META)
            && queue_bar::when(ui, true).is_some()
        {
            submit(ui, send, true);
            return true;
        }
        if !mods.intersects(held) {
            let me = ui.state::<Composer>();
            let stepped = |which: Recall| {
                let list = recall_list(&sent_here(ui), &me.older.get_untracked());
                let shown = me.at.get_untracked().and_then(|at| list.get(at).cloned());
                place_in(editor, shown.as_deref()).is_some_and(|place| recall(ui, send, which, place))
            };
            match key {
                Key::Named(NamedKey::Enter) => {
                    submit(ui, send, false);
                    return true;
                }
                // A tab is no part of a message: the menus over the box had it first, and else it takes the keys on
                // to the toolbar's controls, Attach first (the box otherwise keeps them for ever).
                Key::Named(NamedKey::Tab) => {
                    match me.attach.get_untracked().or(me.tools.get_untracked()) {
                        // As Tab moves them: its ring shows.
                        Some(first) => first.request_focus_within(),
                        None => {
                            super::pickers::focus_first(ui);
                        }
                    }
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) if stepped(Recall::Up) => return true,
                Key::Named(NamedKey::ArrowDown) if stepped(Recall::Down) => return true,
                Key::Named(NamedKey::Escape) => {
                    if !stepped(Recall::Escape) {
                        if ui.running.get_untracked() {
                            send(json!({"type": "stop"}));
                        } else {
                            crate::workbench::key(ui, send, key, mods);
                        }
                    }
                    return true;
                }
                _ => {}
            }
        }
    }
    match own_key(map, editor, press, mods) {
        CommandExecuted::No => {
            if !composing && crate::keys_hook::editor(ui, key, mods) {
                crate::workbench::key(ui, send, key, mods);
            }
            false
        }
        _ => true,
    }
}

/// The box's text as it is styled: the workbench's font, and a caret only while the box has the keys.
pub(super) struct BoxText {
    family: Vec<FamilyOwned>,
    focused: RwSignal<bool>,
}

impl BoxText {
    pub(super) fn new(focused: RwSignal<bool>) -> Self {
        BoxText { family: FamilyOwned::parse_list(&UI_FONT).collect(), focused }
    }
}

impl Styling for BoxText {
    fn id(&self) -> u64 {
        0
    }

    fn font_size(&self, _: EditorId, _: usize) -> usize {
        FONT
    }

    fn line_height(&self, _: EditorId, _: usize) -> f32 {
        ROW as f32
    }

    fn font_family(&self, _: EditorId, _: usize) -> Cow<'_, [FamilyOwned]> {
        Cow::Borrowed(&self.family)
    }

    fn weight(&self, _: EditorId, _: usize) -> Weight {
        Weight::NORMAL
    }

    fn paint_caret(&self, _: EditorId, _: usize) -> bool {
        self.focused.get_untracked()
    }
}

/// What the thread's place shows while there is no thread yet: the question and, under it, the project and the
/// mode. The box stands right under it (`input`), then the cards. Where the place is lower than the words (a short
/// window, a large scale), they are cut at its top, as VS Code's are, instead of being drawn over the view's title.
pub(super) fn welcome(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let words = v_stack((
        label(|| "What should we work on?").style(move |s| bold(s).font_size(20.0).color(t.get().fg)),
        label(move || welcome_line(&ui.folder.get(), &ui.mode.get())).style(move |s| {
            s.color(t.get().desc)
                .margin_top(8.0)
                .line_height(1.5)
                .max_width_pct(100.0)
                .text_overflow(TextOverflow::Wrap)
        }),
    ))
    .style(|s| s.items_center().width_full().min_width(0.0).max_width(WIDEST));
    let place = container(words).style(|s| {
        s.size_full()
            .min_height(0.0)
            .min_width(0.0)
            .items_end()
            .justify_center()
            .padding_horiz(16.0)
            .padding_bottom(10.0)
    });
    floem::views::clip(place).style(|s| s.size_full().min_height(0.0).min_width(0.0))
}

/// A round button of the box's toolbar: the one that sends (`primary`), or Stop. Dimmed while it is not `lit`.
fn round(
    t: Theme,
    name: &'static str,
    primary: bool,
    lit: impl Fn() -> bool + 'static,
    on: impl Fn() + 'static,
) -> impl IntoView {
    pressable(container(icon(name, 14.0)), on).style(move |s| {
        let c = t.get();
        let (bg, fg, hover) = if primary {
            (c.button_bg, c.button_fg, c.button_hover)
        } else {
            (c.button2_bg, c.button2_fg, c.button2_hover)
        };
        // R_XL is half the height: a circle.
        let s = s.width(look::H_MD).height(look::H_MD).items_center().justify_center().border_radius(look::R_XL);
        // The second colour is the box's own in most themes: a ring tells the button from it.
        let s = s.apply_if(!primary, |s| s.border(1.0).border_color(c.icon.multiply_alpha(0.35)));
        let s = if primary { look::focus_ring_on_accent(s, &c) } else { look::focus_ring(s, &c) };
        if lit() {
            s.color(fg).background(bg).cursor(CursorStyle::Pointer).hover(|s| s.background(hover))
        } else {
            s.color(fg.multiply_alpha(0.5)).background(bg.multiply_alpha(0.4))
        }
    })
}

/// Whether a button of the two ways has its name beside its icon. The queue's has it at every width: of two icons
/// alone nobody knows which one keeps the message for later. The other is the arrow that has always sent, and is named
/// where there is room.
fn way_named(queue: bool, width: Width) -> bool {
    queue || width != Width::Narrow
}

/// A button of the two ways a message goes while an answer is written: into the queue (`queue`) or into this run. Its
/// words beside its icon where the view has room; its name and its key in the tooltip always. `other`: Enter does the
/// other one.
fn way(ui: Ui, send: Send, queue: bool, other: bool) -> impl IntoView {
    let (t, me) = (ui.colors, ui.state::<Composer>());
    let name = if queue { queue_bar::QUEUE } else { queue_bar::INTO };
    let words =
        label(move || name).style(move |s| s.font_size(12.0).apply_if(!way_named(queue, me.width.get()), |s| s.hide()));
    let face = h_stack((icon(if queue { "list-ordered" } else { "arrow-up" }, 14.0), words)).style(|s| s.gap(4.0));
    let button = pressable(face.style(|s| s.items_center()), move || {
        submit(ui, &send, other);
        focus_soon(ui);
    })
    .style(move |s| {
        let c = t.get();
        let s = s.height(look::H_MD).min_width(look::H_MD).items_center().justify_center().border_radius(look::R_XL);
        let s = if way_named(queue, me.width.get()) { s.padding_horiz(8.0) } else { s };
        let s = s.cursor(CursorStyle::Pointer).selectable(false);
        if other {
            let s =
                s.border(1.0).border_color(c.icon.multiply_alpha(0.35)).color(c.button2_fg).background(c.button2_bg);
            look::focus_ring(s, &c).hover(|s| s.background(c.button2_hover))
        } else {
            let s = s.color(c.button_fg).background(c.button_bg);
            look::focus_ring_on_accent(s, &c).hover(|s| s.background(c.button_hover))
        }
    });
    let key = if other { queue_bar::OTHER_KEY } else { "Enter" };
    let what = if queue { "a turn of its own, once this work is over" } else { "read at the next step" };
    tooltip(button, move || label(move || format!("{name} ({key}): {what}")))
}

/// A toolbar menu's button, once built: where the keys go when what they would go back to is gone.
pub(super) fn menu_button(ui: Ui, which: Menu) -> Option<ViewId> {
    let me = ui.state::<Composer>();
    match which {
        Menu::Attach => me.attach.get_untracked(),
        Menu::Tools => me.tools.get_untracked(),
    }
}

/// A toolbar button that opens a menu of the rows the chat's parts add to it (`slots::add_menu`), asked for as it
/// opens; none when no part adds any. An icon alone, as the toolbar's other buttons, with its name in the tooltip.
/// Opened by the pointer, the keys go back to the box (`back`) once it closes; by the keys, to it.
fn menu_of_button(ui: Ui, send: &Send, back: ViewId, which: Menu) -> AnyView {
    if !slots::has_menu(which) {
        return empty().style(|s| s.hide()).into_any();
    }
    let me = ui.state::<Composer>();
    let own = match which {
        Menu::Attach => me.attach,
        Menu::Tools => me.tools,
    };
    let send = send.clone();
    let button = crate::widgets::action_by(ui.colors, which.glyph(), move |by| {
        let Some(id) = own.get_untracked() else { return };
        let back = if by == By::Pointer { back } else { id };
        let at = slots::Opened { button: id, back };
        crate::widgets::popup::open(
            ui,
            crate::widgets::popup::At::under(id).back(back),
            slots::menu(ui, &send, at, which),
        );
    })
    .into_view();
    own.set(Some(button.id()));
    tooltip(button, move || label(move || which.tip())).style(|s| s.flex_shrink(0.0_f32)).into_any()
}

/// The cards under the box while there is no thread: each sends its words at once.
fn cards(ui: Ui, send: Send, at_first: impl Fn() -> bool + Copy + 'static) -> impl IntoView {
    let t = ui.colors;
    let me = ui.state::<Composer>();
    let all = FIRST_MESSAGES.map(|(name, words)| {
        let send = send.clone();
        let card = h_stack((
            icon(name, 16.0).style(move |s| s.color(t.get().link).margin_top(1.0).flex_shrink(0.0_f32)),
            label(move || words).style(|s| {
                s.font_family(UI_FONT.clone()).min_width(0.0).line_height(1.4).text_overflow(TextOverflow::Wrap)
            }),
        ));
        control(t, card, move || {
            // The keys stay in the box: what is typed there goes on.
            if say(ui, &send, words, "", false) {
                focus_soon(ui);
            }
        })
        .style(move |s| {
            let c = t.get();
            s.gap(8.0)
                .padding(10.0)
                .min_width(0.0)
                .flex_grow(1.0_f32)
                .flex_basis(0.0)
                .border_radius(look::R_LG)
                .background(c.widget)
                // The window's text colour: in the secondary one they read as switched off.
                .color(c.fg)
                .selectable(false)
                .hover(|s| s.background(c.list_hover))
        })
        .into_any()
    });
    let row = h_stack_from_iter(all).style(move |s| {
        let side_by_side = me.width.get() == Width::Wide;
        s.gap(8.0).flex_grow(1.0_f32).min_width(0.0).max_width(WIDEST).flex_direction(if side_by_side {
            FlexDirection::Row
        } else {
            FlexDirection::Column
        })
    });
    container(row).style(move |s| {
        let s = s.width_full().min_width(0.0).justify_center().padding_horiz(12.0).padding_bottom(12.0);
        if at_first() { s } else { s.hide() }
    })
}

/// The box: its text, with what is sent with the message over it and its toolbar under it; under the box the
/// hints and, while there is no thread, the cards. With it comes the view the keys go back to when a picker's
/// menu closes.
/// The box's menu, as VS Code's chat input: Cut and Copy (dimmed with nothing selected), Paste (a file's path
/// pasted as an attachment, as Ctrl+V does), Select All.
pub fn menu_of(ui: Ui, send: &Send, editor: &Editor) -> Vec<crate::widgets::popup::Item> {
    use crate::widgets::popup::entry;
    use floem::views::editor::command::Command;
    use floem::views::editor::core::command::{EditCommand, MultiSelectionCommand};
    let run = |cmd: Command| {
        let editor = editor.clone();
        move || {
            editor.doc().run_command(&editor, &cmd, Some(1), Modifiers::empty());
        }
    };
    let selected = editor.cursor.with_untracked(|c| c.get_selection().is_some_and(|(a, z)| a != z));
    let (send, pasted) = (send.clone(), run(Command::Edit(EditCommand::ClipboardPaste)));
    vec![
        entry("Cut", run(Command::Edit(EditCommand::ClipboardCut))).keys("Ctrl+X").enabled(selected).into(),
        entry("Copy", run(Command::Edit(EditCommand::ClipboardCopy))).keys("Ctrl+C").enabled(selected).into(),
        entry("Paste", move || {
            if !chat_bridge::key(ui, &send, &Key::Character("v".into()), Modifiers::CONTROL) {
                pasted();
            }
        })
        .keys("Ctrl+V")
        .into(),
        crate::widgets::popup::line(),
        entry("Select All", run(Command::MultiSelection(MultiSelectionCommand::SelectAll))).keys("Ctrl+A").into(),
    ]
}

pub(super) fn input(ui: Ui, send: Send, anchor: RwSignal<Rect>) -> (AnyView, ViewId) {
    let t = ui.colors;
    let me = ui.state::<Composer>();
    let focused = me.focused;
    if focused.get_untracked() {
        focused.set(false);
    }
    // Whether there is a thread, told only when that changes.
    let none_yet = create_memo(move |_| ui.items.with(|l| l.is_empty()));
    let at_first = move || none_yet.get();
    // A turn that begins closes a picker left open.
    create_effect(move |_| {
        if ui.running.get() {
            ui.picker.set(None);
        }
    });
    // Whether there is something to send: words, or what a part of the chat sends without any. And whether an
    // answer is being written, told only when that changes (the session says it with every status).
    let can_send = create_memo(move |_| {
        (ui.draft.with(|d| !d.trim().is_empty()) || chat_bridge::more(ui)) && chat_bridge::ready(ui)
    });
    let running = create_memo(move |_| ui.running.get());

    let map = KeypressMap::default();
    let keys = send.clone();
    let field = text_editor_keys(ui.draft.get_untracked(), move |editor, press, mods| {
        let editor = editor.get_untracked();
        if key_in_box(ui, &keys, &map, &editor, press, mods) { CommandExecuted::Yes } else { CommandExecuted::No }
    })
    .styling(BoxText::new(focused))
    .editor_style(move |s| {
        let c = t.get();
        s.hide_gutter(true)
            .wrap_method(WrapMethod::EditorWidth)
            .cursor_color(c.cursor)
            .selection_color(c.selection)
            .phantom_color(c.input_fg)
            .placeholder_color(c.placeholder)
            .preedit_underline_color(c.input_fg)
    })
    .style(move |s| {
        let c = t.get();
        let least = if at_first() { ROWS_AT_FIRST } else { ROWS_UNDER_A_THREAD };
        s.width_full()
            .height(text_height(me.rows.get(), least))
            .background(Color::TRANSPARENT)
            .set(floem::views::editor::Foreground, c.input_fg)
            .color(c.input_fg)
    });
    let editor = field.editor().clone();
    let back = editor.editor_view_id.get_untracked().unwrap_or_else(|| field.id());
    let id = editor.id();
    me.live.set(Some(editor.clone()));
    // The caret at the end of what was typed before the box was drawn.
    editor.cursor.update(|c| c.set_insert(Selection::caret(editor.text().len())));
    {
        // What is typed is the window's draft, and a draft set from outside the box is its text.
        let (ed, rev) = (editor.clone(), editor.doc().cache_rev());
        create_effect(move |_| {
            rev.track();
            let now = ed.text().to_string();
            if ui.draft.with_untracked(|d| *d != now) {
                ui.draft.set(now);
            }
        });
        let ed = editor.clone();
        create_effect(move |_| {
            let want = ui.draft.get();
            if ed.text().to_string() != want {
                let len = ed.text().len();
                edit(&ed, 0, len, &want);
            }
        });
        // The rows the text takes, as the editor lays it out (told when it is another number only).
        let (ed, rev) = (editor.clone(), editor.doc().cache_rev());
        create_effect(move |_| {
            rev.track();
            ed.screen_lines.track();
            ed.viewport.track();
            let rows = ed.last_vline().get() + 1;
            if me.rows.get_untracked() != rows {
                me.rows.set(rows);
            }
        });
        // Whether the box has the keys: its border and its caret say so.
        let (gained, lost, ed) = (editor.editor_view_focused, editor.editor_view_focus_lost, editor.clone());
        create_effect(move |before: Option<()>| {
            gained.track();
            if before.is_some() && !focused.get_untracked() {
                focused.set(true);
            }
        });
        create_effect(move |before: Option<()>| {
            lost.track();
            if before.is_some() && focused.get_untracked() {
                focused.set(false);
            }
        });
        create_effect(move |_| {
            focused.track();
            if let Some(view) = ed.editor_view_id.get_untracked() {
                view.request_paint();
            }
        });
    }
    if me.focus_wanted.get_untracked() {
        floem::action::exec_after(Duration::from_millis(30), move |_| focus_now(ui));
    }
    // Its right-click menu, opened as the pointer's other button goes down (the editor takes the press).
    let (menu_send, menu_editor, field_id) = (send.clone(), editor.clone(), field.id());
    let field = field.on_event_cont(floem::event::EventListener::PointerDown, move |e| {
        if matches!(e, floem::event::Event::PointerDown(p) if p.button.is_secondary()) {
            let at = crate::widgets::popup::At::pointer(field_id, e).back(back);
            crate::widgets::popup::open(ui, at, menu_of(ui, &menu_send, &menu_editor));
        }
    });
    let field = field.on_cleanup(move || {
        // Gone from the screen (and not for the next one, which is drawn before this one goes).
        if me.live.with_untracked(|l| l.as_ref().is_some_and(|e| e.id() == id)) {
            me.live.set(None);
        }
    });
    // What the empty box says, under the text (the text's place is clear, so a press on it is the editor's).
    let composing = editor.doc().preedit().preedit;
    let (queues, knows) = (ui.state::<queue_bar::Bar>().enter_queues, ui.state::<queue_bar::Bar>().knows);
    let ask = label(move || match (running.get(), knows.get()) {
        (true, true) => queue_bar::ask_meanwhile(queues.get()),
        (true, false) => ASK_OLDER.into(),
        _ => ASK.into(),
    })
    .style(move |s| {
        let c = t.get();
        let s = s
            .position(Position::Absolute)
            .inset_left(0.0)
            .inset_top(0.0)
            .width_full()
            .font_size(FONT as f32)
            .line_height((ROW / FONT as f64) as f32)
            .color(c.placeholder)
            .selectable(false);
        let s = if at_first() {
            s.text_overflow(TextOverflow::Wrap)
        } else {
            s.height(ROW).text_overflow(TextOverflow::Ellipsis)
        };
        if ui.draft.with(|d| d.is_empty()) && composing.with(|p| p.is_none()) { s } else { s.hide() }
    });
    // A press anywhere on the text's place gives the box the keys: a box drawn again (a new session's, in the middle)
    // can take presses on only part of it at first, and the rest of a press went nowhere.
    let typed = stack((ask, field))
        .on_event_cont(floem::event::EventListener::PointerDown, move |_| {
            if !focused.get_untracked() {
                me.focus_wanted.set(true);
                focus_now(ui);
            }
        })
        .style(|s| s.width_full().min_width(0.0).margin_horiz(2.0).margin_vert(3.0));
    // The text, with what is sent with the message over it (no gap of the box's between them: what is there brings
    // its own space, and nothing takes none).
    let text = match slots::column(ui, &send, Slot::BoxTop) {
        Some(over) => v_stack((over, typed)).style(|s| s.width_full().min_width(0.0)).into_any(),
        None => typed.into_any(),
    };
    let stop = {
        let send = send.clone();
        let button = round(t, "debug-stop", false, || true, move || send(json!({"type": "stop"})));
        tooltip(button, || label(|| "Stop")).style(move |s| if running.get() { s } else { s.hide() })
    };
    let go = {
        let send = send.clone();
        let button = round(
            t,
            "arrow-up",
            true,
            move || can_send.get(),
            move || {
                // The keys stay in the box, as when Enter sends.
                submit(ui, &send, false);
                focus_soon(ui);
            },
        );
        tooltip(button, || label(|| "Send")).style(move |s| if running.get() { s.hide() } else { s })
    };
    // While an answer is written there are two, once there is something to send: each says what it does, the one Enter
    // does is the last and in the first colour.
    let ways = {
        let send = send.clone();
        dyn_container(
            move || (queues.get(), knows.get()),
            move |(queues, knows)| {
                let one = |other: bool| way(ui, send.clone(), queues != other, other);
                if !knows {
                    return one(false).into_any();
                }
                h_stack((one(true), one(false))).style(|s| s.gap(4.0).items_center()).into_any()
            },
        )
        .style(move |s| if running.get() && can_send.get() { s } else { s.hide() })
    };
    // The toolbar: Attach, Tools, what the parts add before the pickers, the pickers, then what other parts add after them, the room between, what they add before
    // the buttons, and they. Where one row has no room for all of it, the pickers keep a row and the rest goes under.
    let attach = menu_of_button(ui, &send, back, Menu::Attach);
    let tools_menu = menu_of_button(ui, &send, back, Menu::Tools);
    let lead = slots::row(ui, &send, Slot::BoxLead).map(|v| v.style(|s| s.flex_shrink(0.0_f32)).into_any());
    let pickers =
        // The model's button is its name; the level of thinking is chosen in its menu.
        h_stack((pill(ui, Picker::Mode, anchor), pill(ui, Picker::Model, anchor)))
            .style(|s| s.flex_wrap(FlexWrap::Wrap).gap(2.0).items_center().min_width(0.0).max_width_pct(100.0));
    // The buttons keep their size.
    let whole = |v: AnyView| v.style(|s| s.flex_shrink(0.0_f32)).into_any();
    let mut tools: Vec<AnyView> = slots::row(ui, &send, Slot::BoxLeft).into_iter().map(whole).collect();
    tools.push(empty().style(|s| s.flex_grow(1.0_f32)).into_any());
    tools.extend(slots::row(ui, &send, Slot::BoxRight).into_iter().map(whole));
    tools.push(whole(stop.into_any()));
    tools.push(whole(ways.into_any()));
    tools.push(whole(go.into_any()));
    let tools = h_stack_from_iter(tools).style(|s| s.flex_grow(1.0_f32).gap(2.0).items_center().min_width(0.0));
    // The toolbar's own font: the pills' words were otherwise at times drawn in the editor's.
    let mut head: Vec<AnyView> = vec![attach, tools_menu];
    head.extend(lead);
    head.push(pickers.into_any());
    head.push(tools.into_any());
    let toolbar = h_stack_from_iter(head).style(|s| {
        s.font_family(UI_FONT.clone()).flex_wrap(FlexWrap::Wrap).gap(2.0).items_center().width_full().min_width(0.0)
    });
    let dropping = send.clone();
    let frame = v_stack_from_iter([text, toolbar.into_any()]);
    // Files dropped on the box from the system go to the part that attaches them.
    let frame = frame.on_event_cont(floem::event::EventListener::DroppedFile, move |e| {
        if let floem::event::Event::DroppedFile(f) = e {
            chat_bridge::dropped(ui, &dropping, &f.path);
        }
    });
    let frame = frame.style(move |s| {
        let c = t.get();
        let s = s
            .flex_grow(1.0_f32)
            .min_width(0.0)
            .padding(8.0)
            .gap(4.0)
            .border(1.0)
            .border_color(if focused.get() { c.focus } else { c.widget_border })
            .border_radius(look::R_XL)
            .background(c.input_bg)
            .max_width(WIDEST);
        look::lift(s, &c, look::Lift::Low)
    });
    me.frame.set(Some(frame.id()));
    let hint = label(move || hints(me.width.get())).style(move |s| {
        let s = s.font_family(UI_FONT.clone()).font_size(11.0).color(t.get().desc).padding_horiz(8.0).selectable(false);
        if hint_shown(me.width.get(), at_first()) { s } else { s.hide() }
    });
    let boxed = v_stack((container(frame).style(|s| s.width_full().min_width(0.0).justify_center()), hint))
        .style(|s| s.width_full().min_width(0.0).items_center().gap(6.0).padding(12.0).padding_top(6.0));
    // As much room as the words over the box have, and nothing in it: the scene's place. (Beside the words it would
    // have what they leave, which in a low window is nothing.)
    let room = dyn_container(
        move || none_yet.get(),
        move |none| if none { scenes::layer(ui, scenes::Place::Chat) } else { empty().into_any() },
    )
    .style(
        move |s| if at_first() { s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full() } else { s.hide() },
    );
    let all = v_stack((boxed, cards(ui, send.clone(), at_first), room))
        .on_resize(move |rect| {
            let width = width_of(rect.width());
            if me.width.get_untracked() != width {
                me.width.set(width);
            }
        })
        .style(move |s| {
            let s = s.width_full().min_width(0.0).flex_shrink(0.0_f32);
            if at_first() { s.flex_grow(1.0_f32) } else { s }
        });
    (all.into_any(), back)
}

/// The lines of a file sent with the next message, when no part of the chat keeps them: named at the start of
/// the box, as a mention of them is typed.
fn mention_of(piece: &Piece) -> String {
    let lines =
        if piece.start == piece.end { piece.start.to_string() } else { format!("{}-{}", piece.start, piece.end) };
    let path = if piece.path.contains(' ') { format!("\"{}\"", piece.path) } else { piece.path.clone() };
    format!("@{path}:{lines} ")
}

/// Where the caret is in the box and in the window.
fn caret(ui: Ui) -> Option<Caret> {
    let editor = on_screen(ui)?;
    let (offset, affinity) = editor.cursor.with_untracked(|c| (c.offset(), c.affinity));
    let (above, below) = editor.points_of_offset(offset, affinity);
    let (origin, seen) = (editor.window_origin.get_untracked(), editor.viewport.get_untracked());
    let (x, top, bottom) = (origin.x + above.x - seen.x0, origin.y + above.y - seen.y0, origin.y + below.y - seen.y0);
    Some(Caret { offset, rect: Rect::new(x, top, x + 1.0, bottom) })
}

/// What is typed is kept for the folder with the window's look, a moment after the last key, while a turn runs too,
/// so that it is there again when the window is opened again. `later` is the window's timer.
fn keep_draft(ui: Ui, send: Send, later: impl Fn(Duration, Box<dyn FnOnce()>) + 'static) {
    let me = ui.state::<Composer>();
    create_effect(move |_| {
        let typed = ui.draft.get();
        if !ui.loaded.get() || me.kept.with_untracked(|k| *k == typed) {
            return;
        }
        let send = send.clone();
        later(
            KEEP_AFTER,
            Box::new(move || {
                let still = ui.draft.with_untracked(|d| *d == typed);
                if still && me.kept.with_untracked(|k| *k != typed) {
                    me.kept.set(typed);
                    send(json!({"type": "keep_view_state", "state": ui.view_state()}));
                }
            }),
        );
    });
}

/// What it adds to the window's registries, once at start: how the rest of the window reaches the box, and the
/// chat's commands (Open Chat with the keys in the box, Stop the Turn, a mode chosen).
pub fn register(ui: Ui, send: &Send) {
    chat_bridge::install(Bridge {
        put_in_box: Rc::new(set_text),
        insert_at_start: Rc::new(|ui, text| replace(ui, 0, 0, text)),
        add_piece: Rc::new(|ui, piece| replace(ui, 0, 0, &mention_of(&piece))),
        ask_now: Rc::new(|ui, send, text| {
            say(ui, send, text, "", false);
        }),
        tell_run: Rc::new(|ui, send, text| {
            say(ui, send, text, "", queue_bar::enter_queues(ui));
        }),
        focus: Rc::new(open_chat),
        caret: Rc::new(caret),
        place: Rc::new(|ui| ui.state::<Composer>().frame.get_untracked().map(|frame| frame.layout_rect())),
        replace: Rc::new(replace),
    });
    commands::add(command(crate::workbench::SHOW_AGENT, "Chat", "Open Chat", |ui, _| open_chat(ui)).keys("Ctrl+Alt+I"));
    commands::add(
        command(STOP, "Agent", "Stop the Turn", |_, send| send(json!({"type": "stop"})))
            .keys("Ctrl+Escape")
            .enabled(|ui| ui.running.get_untracked()),
    );
    for (mode, _) in MODES {
        commands::add(command(&mode_command(mode), "Agent", &format!("Mode {mode}"), move |_, send| {
            send(json!({"type": "mode", "mode": mode}))
        }));
    }
    keep_draft(ui, send.clone(), |after, then| {
        floem::action::exec_after(after, move |_| then());
    });
}

/// The session's messages that are the box's, taken in: the folder's history, what was typed when the window was
/// last open, and what became of a message sent. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let me = ui.state::<Composer>();
    let key = m["key"].as_str().unwrap_or("");
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            // What was typed when the window was last open, once, into a box nothing is typed in yet.
            if !ui.loaded.get_untracked()
                && let Some(typed) = m["view_state"]["draft"].as_str().filter(|d| !d.is_empty())
                && text(ui).is_empty()
            {
                me.kept.set(typed.to_string());
                set_text(ui, typed);
            }
            ask_history(ui, send, true);
        }
        "history" => {
            let items: Vec<String> =
                m["items"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            if me.older.with_untracked(|o| **o != items) {
                me.older.set(Rc::new(items));
            }
        }
        // The session took the message: as a question (one it queued too, as a turn of its own), or it answered it
        // itself (`took`: a `!command`, a command of the chat's).
        "user" | "took" => {
            let read: Vec<u64> = m["queued"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
            let taken = |w: &Waiting| {
                (!key.is_empty() && w.key == key) || w.queued.as_ref().is_some_and(|q| read.contains(&q.0))
            };
            if me.waiting.with_untracked(|w| w.iter().any(taken)) {
                me.waiting.update(|w| w.retain(|w| !taken(w)));
            }
        }
        // It waits for the answer to read it: kept until it is read or taken back, so a link to a host that drops
        // first gives its words back.
        "queued" if !key.is_empty() => {
            if let Some(at) = me.waiting.with_untracked(|w| w.iter().position(|w| w.key == key)) {
                let words = m["text"].as_str().unwrap_or("").to_string();
                me.waiting.update(|w| match m["id"].as_u64() {
                    Some(id) => w[at].queued = Some((id, words)),
                    None => {
                        w.remove(at);
                    }
                });
            }
        }
        // The answer read one at its step (`took_in`), or what waits now (`queue`: the others were taken back, or
        // read as a turn of their own); one whose words were changed meanwhile gives back the words as changed.
        "took_in" | "queue" => {
            if me.waiting.with_untracked(|w| w.iter().any(|w| w.queued.is_some())) {
                let read = m["id"].as_u64().filter(|_| m["type"] == "took_in");
                let items = m["items"].as_array().filter(|_| m["type"] == "queue");
                me.waiting.update(|w| w.retain_mut(|w| still_queued(w, read, items)));
            }
        }
        // It did not: the words go back into the box, after what is typed there (a draft begun meanwhile, words given
        // back before them, as they were sent), and what the chat's parts sent with them to each.
        "refused" if m["of"] == "send" && !key.is_empty() => {
            let back = me.waiting.with_untracked(|w| w.iter().find(|w| w.key == key).cloned());
            if let Some(back) = back {
                me.waiting.update(|w| w.retain(|w| w.key != key));
                let now = text(ui);
                match back.typed.as_str() {
                    "" => {}
                    typed if now.is_empty() => set_text(ui, typed),
                    // Typed again already: not twice.
                    typed if now.trim() == typed.trim() => {}
                    typed => append(ui, &format!("\n\n{typed}")),
                }
                chat_bridge::came_back(ui, &back.msg);
            }
        }
        _ => {}
    }
    false
}

/// Whether a message sent still waits once the answer read the queued one numbered `read`, or once `items` is what
/// waits; one still queued whose words were changed there gives back the words as changed.
fn still_queued(w: &mut Waiting, read: Option<u64>, items: Option<&Vec<Value>>) -> bool {
    let Some((id, words)) = &w.queued else { return true };
    if read == Some(*id) {
        return false;
    }
    let Some(items) = items else { return true };
    let Some(item) = items.iter().find(|i| i["id"].as_u64() == Some(*id)) else { return false };
    if let Some(now) = item["text"].as_str().filter(|t| t != words) {
        w.typed = now.to_string();
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use floem::reactive::create_rw_signal;

    use super::*;
    use crate::model::Question;

    fn sender() -> (Send, Rc<RefCell<Vec<Value>>>) {
        let said = Rc::new(RefCell::new(Vec::new()));
        let to = said.clone();
        (Rc::new(move |v| to.borrow_mut().push(v)), said)
    }

    fn list(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn the_queues_button_says_queue_at_every_width() {
        for width in [Width::Narrow, Width::Hints, Width::AllHints, Width::Wide] {
            assert!(way_named(true, width), "{width:?}");
            assert_eq!(way_named(false, width), width != Width::Narrow, "{width:?}");
        }
    }

    #[test]
    fn while_an_answer_is_written_enter_sends_one_way_and_ctrl_enter_the_other() {
        let ui = Ui::new();
        let (send, said) = sender();
        let go = |words: &str, other| {
            ui.draft.set(words.into());
            submit(ui, &send, other);
            said.borrow().last().cloned().unwrap_or_default()
        };
        assert!(go("at rest", false).get("when").is_none(), "at rest it is sent as ever");
        ui.running.set(true);
        // A program from before the queue has one way, and is asked for no other.
        assert!(go("to an older one", false).get("when").is_none());
        assert!(queue_bar::when(ui, true).is_none(), "the other key is no key of the box's");
        ui.take(&json!({"type": "status", "running": true, "while_working": "steer"}), &send);
        assert_eq!(go("into it", false)["when"], "now");
        assert_eq!(go("after it", true)["when"], "after");
        ui.take(&json!({"type": "status", "running": true, "while_working": "queue"}), &send);
        assert_eq!(go("after it", false)["when"], "after");
        let into = go("into it", true);
        assert_eq!(into["when"], "now");
        // The queue is full: the words come back into the box.
        take(ui, &json!({"type": "refused", "of": "send", "key": into["key"], "reason": "100 wait already."}), &send);
        assert_eq!(ui.draft.get_untracked(), "into it");
        // A question asked at once goes the way Enter sends.
        register(ui, &send);
        chat_bridge::ask_now(ui, &send, "Explain this");
        assert_eq!(said.borrow().last().expect("sent")["when"], "after");
        // What is told to the run goes into it all the same.
        chat_bridge::tell_run(ui, &send, "Mind the tests");
        assert_eq!(said.borrow().last().expect("sent")["when"], "now");
        // Another program's state, from before the queue.
        ui.take(&json!({"type": "state", "messages": [], "running": true}), &send);
        assert!(go("again", false).get("when").is_none());
    }

    #[test]
    fn the_welcome_words_are_cut_at_their_place_and_not_drawn_over_the_views_title() {
        // The place is a clip: what does not fit is not drawn outside it (the words sit at its foot, so they ran
        // up over the Agent view's title when the place was lower than they are).
        let place = welcome(Ui::new()).into_view();
        assert_eq!(floem::View::debug_name(&place), "Clip");
    }

    #[test]
    fn the_text_grows_with_its_rows_from_what_the_box_has_empty_to_where_it_scrolls() {
        assert_eq!(text_height(1, ROWS_UNDER_A_THREAD), 18.0);
        assert_eq!(text_height(1, ROWS_AT_FIRST), 54.0);
        assert_eq!(text_height(4, ROWS_AT_FIRST), 72.0);
        assert_eq!(text_height(15, ROWS_UNDER_A_THREAD), 270.0);
        assert_eq!(text_height(16, ROWS_UNDER_A_THREAD), TALLEST);
        assert_eq!(text_height(400, ROWS_AT_FIRST), TALLEST);
    }

    #[test]
    fn the_hints_lose_parts_as_the_view_narrows_and_the_cards_stand_side_by_side_when_it_is_wide() {
        assert_eq!(hints(width_of(380.0)), "");
        assert_eq!(hints(width_of(460.0)), "Enter to send · Shift+Enter for a new line · / for skills and commands");
        assert!(hints(width_of(640.0)).contains("↑ for what you sent before"));
        assert_eq!(hints(width_of(640.0)), hints(width_of(900.0)));
        assert_eq!((width_of(719.0), width_of(720.0)), (Width::AllHints, Width::Wide));
    }

    #[test]
    fn the_hints_are_there_only_before_the_first_message_and_where_there_is_room() {
        assert!(hint_shown(width_of(640.0), true));
        assert!(!hint_shown(width_of(640.0), false), "a thread begun: the keys are known");
        assert!(!hint_shown(width_of(380.0), true), "no room");
        assert!(!hint_shown(width_of(900.0), false));
    }

    #[test]
    fn the_empty_view_names_the_project_and_the_mode() {
        assert_eq!(
            welcome_line("/home/me/shop", "ask"),
            "Code Arena reads and changes the code in shop, and runs commands. Mode Ask: edits and commands ask first."
        );
        assert!(
            welcome_line("C:\\work\\shop\\", "auto-edit").contains("in shop, and runs commands. Mode Auto-edit: file")
        );
        assert!(
            welcome_line("/src/shop", "yolo").ends_with("Mode Yolo: nothing asks: edits and commands run at once.")
        );
        // Before the session has said where it is and in which mode.
        assert_eq!(welcome_line("", ""), "Code Arena reads and changes the code in this folder, and runs commands.");
        for (name, _) in FIRST_MESSAGES {
            assert!(crate::icons::known(name), "{name}");
        }
        assert!(crate::icons::known("arrow-up") && crate::icons::known("debug-stop"));
    }

    #[test]
    fn what_was_sent_is_one_list_the_newest_first_each_text_once() {
        let here = list(&["fix the test", "  ", "run it"]);
        let older = list(&["run it", "/compact", "fix the test ", "hello"]);
        assert_eq!(recall_list(&here, &older), ["fix the test", "run it", "/compact", "hello"]);
        assert!(recall_list(&[], &[]).is_empty());
    }

    #[test]
    fn up_and_down_step_through_what_was_sent_only_from_the_first_and_last_rows() {
        let on = |first_row, last_row, untouched| Place { first_row, last_row, untouched };
        let (first, last, both) = (on(true, false, false), on(false, true, false), on(true, true, false));
        let middle = Place::default();
        // From what is typed: ↑ on the first row brings the newest back; elsewhere it moves the caret.
        assert_eq!(recall_step(Recall::Up, None, 3, both), Some(Some(0)));
        assert_eq!(recall_step(Recall::Up, None, 3, first), Some(Some(0)));
        assert_eq!(recall_step(Recall::Up, None, 3, last), None);
        assert_eq!(recall_step(Recall::Up, None, 3, middle), None);
        // Nothing was sent: the box's own key.
        assert_eq!(recall_step(Recall::Up, None, 0, both), None);
        // On to the older ones, and no further than the oldest.
        assert_eq!(recall_step(Recall::Up, Some(0), 3, both), Some(Some(1)));
        assert_eq!(recall_step(Recall::Up, Some(2), 3, both), None);
        // A message of one line just brought back steps on at once, though it wraps.
        assert_eq!(recall_step(Recall::Up, Some(0), 3, on(false, true, true)), Some(Some(1)));
        assert_eq!(recall_step(Recall::Down, Some(1), 3, on(true, false, true)), Some(Some(0)));
        // ↓ from the last row goes toward the newest, then to what was being typed; typing, it is the box's own.
        assert_eq!(recall_step(Recall::Down, Some(2), 3, last), Some(Some(1)));
        assert_eq!(recall_step(Recall::Down, Some(0), 3, both), Some(None));
        assert_eq!(recall_step(Recall::Down, Some(1), 3, first), None);
        assert_eq!(recall_step(Recall::Down, None, 3, both), None);
        // Escape goes straight back to what was being typed; with nothing brought back it is not the list's.
        assert_eq!(recall_step(Recall::Escape, Some(2), 3, middle), Some(None));
        assert_eq!(recall_step(Recall::Escape, None, 3, both), None);
    }

    #[test]
    fn the_arrows_bring_back_this_sessions_messages_then_the_folders_and_escape_what_was_typed() {
        let ui = Ui::new();
        let (send, said) = sender();
        ui.push(Kind::User(Question::of("first here")));
        ui.push(Kind::Notice("a notice".into()));
        ui.push(Kind::User(Question { text: "the plan's review".into(), carried: true, ..Question::default() }));
        ui.push(Kind::User(Question {
            text: "@a.rs second".into(),
            typed: "second here".into(),
            ..Question::default()
        }));
        ui.push(Kind::Queued { id: Value::Null, question: Question::of("queued here"), later: false });
        assert_eq!(sent_here(ui), ["queued here", "second here", "first here"]);
        take(ui, &json!({"type": "history", "items": ["from the terminal", "first here", "older"]}), &send);
        let both = Place { first_row: true, last_row: true, untouched: false };
        ui.draft.set("half a thought".into());
        let shown = |key| {
            assert!(recall(ui, &send, key, both));
            ui.draft.get_untracked()
        };
        assert_eq!(shown(Recall::Up), "queued here");
        // The folder's history was asked for as ↑ began.
        assert_eq!(*said.borrow(), [json!({"type": "history"})]);
        assert_eq!(shown(Recall::Up), "second here");
        assert_eq!(shown(Recall::Up), "first here");
        assert_eq!(shown(Recall::Up), "from the terminal");
        assert_eq!(shown(Recall::Up), "older");
        assert!(!recall(ui, &send, Recall::Up, both), "nothing older: the box's own key");
        assert_eq!(shown(Recall::Down), "from the terminal");
        assert_eq!(shown(Recall::Escape), "half a thought");
        assert!(!recall(ui, &send, Recall::Down, both) && !recall(ui, &send, Recall::Escape, both));
        // ↓ all the way gives what was being typed back too; asked a moment ago, the history is not asked again.
        assert_eq!(shown(Recall::Up), "queued here");
        assert_eq!(shown(Recall::Down), "half a thought");
        assert_eq!(said.borrow().len(), 1);
    }

    #[test]
    fn enter_sends_what_is_typed_with_a_key_of_this_windows_and_empties_the_box() {
        let ui = Ui::new();
        let (send, said) = sender();
        submit(ui, &send, false);
        ui.draft.set("   ".into());
        submit(ui, &send, false);
        assert!(said.borrow().is_empty(), "nothing typed, nothing sent");
        ui.draft.set("  fix the test \n".into());
        submit(ui, &send, false);
        ui.draft.set("and run it".into());
        submit(ui, &send, false);
        let sent = said.borrow().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!((&sent[0]["type"], &sent[0]["text"]), (&json!("send"), &json!("fix the test")));
        let keys: Vec<&str> = sent.iter().filter_map(|m| m["key"].as_str()).collect();
        assert!(keys.len() == 2 && keys[0].ends_with("-1") && keys[1].ends_with("-2"), "{keys:?}");
        assert!(ui.draft.get_untracked().is_empty());
        // Another window of the session has other keys.
        let other = Ui::new();
        other.state::<Composer>().window.set(ui.state::<Composer>().window.get_untracked() + 1);
        other.draft.set("fix the test".into());
        submit(other, &send, false);
        assert_ne!(said.borrow()[2]["key"], sent[0]["key"]);
    }

    #[test]
    fn a_message_the_session_refuses_comes_back_into_the_box_with_what_went_with_it() {
        let ui = Ui::new();
        let (send, said) = sender();
        // A part of the chat with lines of a file waiting to be sent: they go with the message, with or without
        // words, and come back with it.
        ui.message.set("a.rs:1-2".into());
        chat_bridge::sent_with(
            "test.pieces",
            20,
            chat_bridge::with(|ui, msg| {
                let lines = ui.message.get_untracked();
                if !lines.is_empty() {
                    msg["context"] = json!([lines]);
                    if msg["text"] == "" {
                        msg["text"] = json!("Look at these lines.");
                    }
                    ui.message.set(String::new());
                }
            })
            .more(|ui| !ui.message.get_untracked().is_empty())
            .back(|ui, msg| ui.message.set(msg["context"][0].as_str().unwrap_or("").to_string())),
        );
        submit(ui, &send, false);
        let first = said.borrow()[0].clone();
        assert_eq!((&first["text"], &first["context"]), (&json!("Look at these lines."), &json!(["a.rs:1-2"])));
        assert!(ui.message.get_untracked().is_empty());
        take(ui, &json!({"type": "refused", "of": "send", "reason": "Too much waits.", "key": first["key"]}), &send);
        assert_eq!(ui.message.get_untracked(), "a.rs:1-2", "the lines are back");
        assert!(ui.draft.get_untracked().is_empty(), "no words were typed for it");
        // With words: they come back too. One the session took is forgotten: a refusal named for it does nothing.
        ui.draft.set("explain them".into());
        submit(ui, &send, false);
        ui.draft.set("and this".into());
        submit(ui, &send, false);
        let (second, third) = (said.borrow()[1].clone(), said.borrow()[2].clone());
        assert_eq!((&second["text"], &second["context"]), (&json!("explain them"), &json!(["a.rs:1-2"])));
        assert_eq!(third["context"], Value::Null);
        take(ui, &json!({"type": "user", "text": "and this", "q": 2, "key": third["key"]}), &send);
        take(ui, &json!({"type": "refused", "of": "send", "key": third["key"]}), &send);
        assert!(ui.draft.get_untracked().is_empty());
        take(ui, &json!({"type": "refused", "of": "send", "key": second["key"]}), &send);
        assert_eq!(ui.draft.get_untracked(), "explain them");
        assert_eq!(ui.message.get_untracked(), "a.rs:1-2");
        // Another window's message refused, a refusal of something else: not this box's.
        ui.draft.set(String::new());
        take(ui, &json!({"type": "refused", "of": "send", "key": "ffff-1"}), &send);
        take(ui, &json!({"type": "refused", "of": "rewind", "q": 1}), &send);
        assert!(ui.draft.get_untracked().is_empty());
        // More typed since: the words that come back do not take its place, they go after it.
        ui.draft.set("typed first".into());
        submit(ui, &send, false);
        ui.draft.set("typed since".into());
        let fourth = said.borrow()[3].clone();
        take(ui, &json!({"type": "queued", "text": "x", "key": "ffff-9"}), &send);
        take(ui, &json!({"type": "refused", "of": "send", "key": fourth["key"]}), &send);
        assert_eq!(ui.draft.get_untracked(), "typed since\n\ntyped first");
        assert_eq!(ui.message.get_untracked(), "a.rs:1-2");
        // A part that says there is something to send and then gives no words: nothing goes, nothing is lost.
        chat_bridge::sent_with("test.pieces", 20, chat_bridge::with(|_, _| {}).more(|_| true));
        ui.draft.set(String::new());
        submit(ui, &send, false);
        assert_eq!(said.borrow().len(), 4);
    }

    #[test]
    fn a_message_queued_behind_the_answer_comes_back_when_it_is_refused_before_the_answer_read_it() {
        let ui = Ui::new();
        let (send, said) = sender();
        for words in ["and the tests", "then commit", "read already"] {
            ui.draft.set(words.into());
            submit(ui, &send, false);
        }
        let keys: Vec<Value> = said.borrow().iter().map(|m| m["key"].clone()).collect();
        for (n, k) in keys.iter().enumerate() {
            take(ui, &json!({"type": "queued", "text": "x", "key": k, "id": n + 1}), &send);
        }
        // The answer reads the third at its next step; the second's words are changed while it waits.
        take(ui, &json!({"type": "took_in", "id": 3, "q": 1, "text": "read already"}), &send);
        let items = json!([{"id": 1, "text": "and the tests"}, {"id": 2, "text": "then commit and push"}]);
        take(ui, &json!({"type": "queue", "id": 2, "items": items}), &send);
        // The link to the host drops: what was not read comes back, in order, and nothing of what was.
        for k in &keys {
            take(ui, &json!({"type": "refused", "of": "send", "key": k}), &send);
        }
        assert_eq!(ui.draft.get_untracked(), "and the tests\n\nthen commit and push");
        // One taken back from the queue is the person's doing: it does not come back.
        ui.draft.set("gone".into());
        submit(ui, &send, false);
        let k = said.borrow().last().map(|m| m["key"].clone()).unwrap_or_default();
        take(ui, &json!({"type": "queued", "text": "gone", "key": k, "id": 4}), &send);
        take(ui, &json!({"type": "queue", "id": 4, "items": []}), &send);
        take(ui, &json!({"type": "refused", "of": "send", "key": k}), &send);
        assert!(ui.draft.get_untracked().is_empty());
        // Queued, and the next message begun while it waits: at the drop its words go after the draft, not lost.
        for words in ["run the linter", "then the tests"] {
            ui.draft.set(words.into());
            submit(ui, &send, false);
        }
        let keys: Vec<Value> = said.borrow().iter().rev().take(2).rev().map(|m| m["key"].clone()).collect();
        for (n, k) in keys.iter().enumerate() {
            take(ui, &json!({"type": "queued", "text": "x", "key": k, "id": n + 5}), &send);
        }
        ui.draft.set("and wh".into());
        for k in &keys {
            take(ui, &json!({"type": "refused", "of": "send", "key": k, "reason": "The link dropped."}), &send);
        }
        assert_eq!(ui.draft.get_untracked(), "and wh\n\nrun the linter\n\nthen the tests");
        // Typed again already: the words are not put there twice.
        ui.draft.set("again".into());
        submit(ui, &send, false);
        let k = said.borrow().last().map(|m| m["key"].clone()).unwrap_or_default();
        ui.draft.set("again".into());
        take(ui, &json!({"type": "refused", "of": "send", "key": k}), &send);
        assert_eq!(ui.draft.get_untracked(), "again");
    }

    #[test]
    fn what_was_typed_is_kept_with_the_windows_look_and_is_back_when_the_window_opens_again() {
        type Timers = Rc<RefCell<Vec<Box<dyn FnOnce()>>>>;
        let ui = Ui::new();
        let (send, said) = sender();
        let timers: Timers = Rc::default();
        let to = timers.clone();
        keep_draft(ui, send.clone(), move |_, then| to.borrow_mut().push(then));
        let ring = || {
            let due: Vec<_> = timers.borrow_mut().drain(..).collect();
            due.into_iter().for_each(|then| then());
        };
        let kept = || said.borrow().iter().filter(|m| m["type"] == "keep_view_state").cloned().collect::<Vec<_>>();
        // Before the session's state has come nothing is kept: the draft it brings is not there yet.
        ui.draft.set("too early".into());
        ring();
        assert!(kept().is_empty());
        ui.draft.set(String::new());
        take(ui, &json!({"type": "state", "view_state": {"draft": "half a thought"}}), &send);
        assert_eq!(ui.draft.get_untracked(), "half a thought");
        assert!(said.borrow().contains(&json!({"type": "history"})));
        ui.loaded.set(true);
        ring();
        assert!(kept().is_empty(), "what came back is what is kept already");
        // Typed on: kept once, a moment after the last key, as the window's look with the draft in it.
        ui.draft.set("half a thought, and".into());
        ui.draft.set("half a thought, and more".into());
        ring();
        assert_eq!(kept().len(), 1);
        assert_eq!(kept()[0]["state"]["draft"], "half a thought, and more");
        assert!(kept()[0]["state"]["dock"].is_object(), "with the rest of the look");
        // While a turn runs it is kept too (a long ask written meanwhile); sent, the box is kept empty.
        ui.running.set(true);
        ui.draft.set("and while it works".into());
        ring();
        assert_eq!((kept().len(), &kept()[1]["state"]["draft"]), (2, &json!("and while it works")));
        ui.draft.set(String::new());
        ring();
        assert_eq!((kept().len(), &kept()[2]["state"]["draft"]), (3, &json!("")));
        ui.running.set(false);
        // A later state (the session went back, another window asked) does not put an old draft over the box.
        ui.draft.set("new words".into());
        take(ui, &json!({"type": "state", "view_state": {"draft": "half a thought"}}), &send);
        assert_eq!(ui.draft.get_untracked(), "new words");
    }

    #[test]
    fn the_rest_of_the_window_reaches_the_box_and_the_chats_commands_are_there() {
        let ui = Ui::new();
        let (send, said) = sender();
        register(ui, &send);
        assert!(chat_bridge::installed());
        chat_bridge::put_in_box(ui, "the parser");
        chat_bridge::insert_at_start(ui, "/explain ");
        assert_eq!(ui.draft.get_untracked(), "/explain the parser");
        chat_bridge::replace(ui, 0, 8, "/fix");
        assert_eq!(ui.draft.get_untracked(), "/fix the parser");
        // Lines of a file with no part to keep them: named at the start, as a mention is typed.
        chat_bridge::add_piece(ui, Piece { path: "src/my cart.rs".into(), start: 12, end: 14, text: String::new() });
        chat_bridge::add_piece(ui, Piece { path: "a.rs".into(), start: 3, end: 3, text: String::new() });
        assert_eq!(ui.draft.get_untracked(), "@a.rs:3 @\"src/my cart.rs\":12-14 /fix the parser");
        // A question asked at once leaves what is typed alone.
        chat_bridge::ask_now(ui, &send, "Explain this");
        assert_eq!(said.borrow().last().expect("sent")["text"], "Explain this");
        assert_eq!(ui.draft.get_untracked(), "@a.rs:3 @\"src/my cart.rs\":12-14 /fix the parser");
        // Not drawn: no caret and no place to put a menu against.
        assert!(chat_bridge::caret(ui).is_none() && chat_bridge::place(ui).is_none());
        // Open Chat, under VS Code's id and key, shows the chat; Stop the Turn runs only while a turn does.
        let open = commands::find(crate::workbench::SHOW_AGENT).expect("Open Chat");
        assert_eq!((open.label().as_str(), open.shown_keys()), ("Chat: Open Chat", "Ctrl+Alt+I"));
        ui.toggle_view(crate::layout::View::Agent);
        assert!(!ui.view_shown(crate::layout::View::Agent));
        assert!(commands::run(ui, &send, crate::workbench::SHOW_AGENT));
        assert!(ui.view_shown(crate::layout::View::Agent));
        let stop = commands::find(STOP).expect("Stop the Turn");
        assert_eq!((stop.label().as_str(), stop.shown_keys()), ("Agent: Stop the Turn", "Ctrl+Escape"));
        let stops = || said.borrow().iter().filter(|m| m["type"] == "stop").count();
        assert!(!commands::run(ui, &send, STOP) && stops() == 0);
        ui.running.set(true);
        assert!(commands::run(ui, &send, STOP) && stops() == 1);
        for (mode, _) in MODES {
            let chosen = commands::find(&mode_command(mode)).expect("a mode's command");
            assert_eq!(chosen.label(), format!("Agent: Mode {mode}"));
            assert!(commands::run(ui, &send, &mode_command(mode)));
            assert_eq!(*said.borrow().last().expect("sent"), json!({"type": "mode", "mode": mode}));
        }
    }

    /// The rows each toolbar menu holds, as the window's parts register them (all of them, as at start).
    fn menus_of(ui: Ui, send: &Send) -> (Vec<String>, Vec<String>) {
        crate::ext::register(ui, send);
        let at = slots::Opened { button: ViewId::new(), back: ViewId::new() };
        let said = |m| crate::widgets::popup::said(&slots::menu(ui, send, at, m));
        (said(Menu::Attach), said(Menu::Tools))
    }

    #[test]
    fn the_toolbar_has_an_attach_menu_and_a_tools_menu_each_with_its_own_rows_only() {
        let ui = Ui::new();
        let (send, _) = sender();
        ui.state::<crate::agent::attach::Attach>().arena.set(true);
        ui.state::<crate::agent::tools_picker::Tools>().groups.set(vec![
            crate::agent::tools_picker::Group { id: "own".into(), on: true, locked: true, ..Default::default() },
            crate::agent::tools_picker::Group { id: "a".into(), on: false, ..Default::default() },
        ]);
        let (attach, tools) = menus_of(ui, &send);
        assert_eq!(attach, ["Attach Files…"]);
        assert_eq!(tools, ["Tools… (1 of 2 on)", "MCP Servers…", "Team Mode (many more tokens)"]);
        assert_eq!(slots::menu_ids(Menu::Attach), ["attach", "pieces"]);
        assert_eq!(slots::menu_ids(Menu::Tools), ["tools", "mcp", "team"]);
        // Separate concerns: no part adds to both, and neither menu offers providers or thinking.
        for id in slots::menu_ids(Menu::Attach) {
            assert!(!slots::menu_ids(Menu::Tools).contains(&id), "{id} is in both menus");
        }
        for row in attach.iter().chain(&tools) {
            assert!(!row.contains("Provider") && !row.contains("Thinking"), "{row}");
        }
        assert!(attach.iter().all(|r| !tools.contains(r)));
        // The providers have no button in the toolbar: their row is in the More menu and their command in the palette.
        assert!(slots::ids(Slot::BoxLead).is_empty());
        assert_eq!(slots::ids(Slot::BoxLeft), ["tools.picker"]);
    }

    #[test]
    fn the_attach_menu_is_never_empty_and_the_tools_menu_has_no_tool_row_while_the_model_calls_no_tools() {
        let ui = Ui::new();
        let (send, _) = sender();
        let (attach, _) = menus_of(ui, &send);
        assert_eq!(attach, ["Attach Files… (needs Arena) (dimmed)"]);
        ui.model.set("plain".into());
        ui.state::<crate::agent::pickers::Pickers>().infos.set(vec![crate::agent::pickers::ModelRow {
            id: "plain".into(),
            tools: false,
            ..Default::default()
        }]);
        ui.state::<crate::agent::tools_picker::Tools>().groups.set(vec![crate::agent::tools_picker::Group {
            id: "a".into(),
            on: true,
            ..Default::default()
        }]);
        let (_, tools) = menus_of(ui, &send);
        assert_eq!(tools, ["MCP Servers…", "Team Mode (many more tokens)"]);
    }

    #[test]
    fn the_two_buttons_are_a_paperclip_named_attach_and_a_wrench_named_tools_and_the_old_plus_is_gone() {
        assert_eq!(Menu::ALL.map(|m| (m.glyph(), m.tip())), [("attach", "Attach"), ("tools", "Tools")]);
        // No toolbar button draws the "add" glyph, and the composer keeps no "+" button's state.
        let source = include_str!("composer.rs");
        let (add, plus) = (format!("action_by(ui.colors, \"{}\"", "add"), format!("fn {}(", "plus"));
        assert!(!source.contains(&add) && !source.contains(&plus));
        assert!(!source.contains(&format!("{}: RwSignal", "plus")));
    }

    #[test]
    fn a_box_whose_signals_are_gone_is_no_box() {
        crate::icons::load();
        let ui = Ui::new();
        let (send, _said) = sender();
        ui.draft.set("kept".into());
        let shown = ui.scope.create_child();
        let _box = floem::reactive::with_scope(shown, || input(ui, send.clone(), create_rw_signal(Rect::ZERO)));
        shown.dispose();
        append(ui, " and more");
        focus_soon(ui);
        floem::action::run_timers();
        assert!(caret(ui).is_none());
        assert_eq!(text(ui), "kept and more");
    }

    #[test]
    fn the_box_is_built_with_what_was_typed_and_follows_the_draft_both_ways() {
        // A font to lay text out with, where the machine has none.
        crate::icons::load();
        let ui = Ui::new();
        let (send, said) = sender();
        ui.draft.set("typed before the view was drawn".into());
        let _welcome = welcome(ui).into_view();
        let (_view, back) = input(ui, send.clone(), create_rw_signal(Rect::ZERO));
        let me = ui.state::<Composer>();
        let editor = me.live.get_untracked().expect("the box is drawn");
        // The box as wide as it is drawn: it wraps at its width, and a box never laid out is 0 px wide, so its rows
        // would hang on the fonts of the machine the test runs on (one glyph a row where they are found).
        editor.viewport.set(Rect::new(0.0, 0.0, 600.0, 120.0));
        assert_eq!(editor.editor_view_id.get_untracked(), Some(back));
        assert_eq!(text(ui), "typed before the view was drawn");
        assert_eq!(editor.cursor.with_untracked(|c| c.offset()), text(ui).len());
        // Set from outside the box (a part of the window), typed in the box, replaced by a part.
        ui.draft.set("from outside".into());
        assert_eq!(editor.text().to_string(), "from outside");
        editor.doc().edit_single(Selection::caret(0), "typed ", EditType::InsertChars);
        assert_eq!(ui.draft.get_untracked(), "typed from outside");
        replace(ui, 0, 5, "@src/main.rs");
        assert_eq!(ui.draft.get_untracked(), "@src/main.rs from outside");
        assert_eq!(caret(ui).map(|c| c.offset), Some("@src/main.rs".len()));
        // ↑ on a text of one row brings the last message back; Enter sends what the box holds and empties it.
        ui.push(Kind::User(Question::of("sent before")));
        let place = place_in(&editor, None).expect("a caret");
        assert!(place.first_row && place.last_row && !place.untouched);
        assert!(recall(ui, &send, Recall::Up, place));
        assert_eq!(editor.text().to_string(), "sent before");
        assert!(place_in(&editor, Some("sent before")).is_some_and(|p| p.untouched));
        submit(ui, &send, false);
        assert_eq!(said.borrow().last().expect("sent")["text"], "sent before");
        assert!(editor.text().is_empty() && ui.draft.get_untracked().is_empty());
        // Words chosen: the arrows are the box's own.
        ui.draft.set("two words".into());
        editor.cursor.update(|c| c.set_insert(Selection::region(0, 3)));
        assert!(place_in(&editor, None).is_none());
        // Words given back while a draft is typed go after it, the caret left where the person is typing.
        ui.draft.set("sent".into());
        submit(ui, &send, false);
        let key = said.borrow().last().expect("sent")["key"].clone();
        ui.draft.set("half typed".into());
        editor.cursor.update(|c| c.set_insert(Selection::caret(4)));
        take(ui, &json!({"type": "refused", "of": "send", "key": key}), &send);
        assert_eq!(editor.text().to_string(), "half typed\n\nsent");
        assert_eq!(ui.draft.get_untracked(), "half typed\n\nsent");
        assert_eq!(editor.cursor.with_untracked(|c| c.offset()), 4);
    }

    #[test]
    fn the_boxs_menu_cuts_and_copies_only_a_selection_and_selects_all() {
        // A font for the editor's lines to be laid out in.
        crate::icons::load();
        use crate::widgets::popup;
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let ed = floem::views::text_editor("fix the cart");
        let editor = ed.editor().clone();
        assert_eq!(
            popup::said(&menu_of(ui, &send, &editor)),
            ["Cut Ctrl+X (dimmed)", "Copy Ctrl+C (dimmed)", "Paste Ctrl+V", "-", "Select All Ctrl+A"]
        );
        popup::choose(&menu_of(ui, &send, &editor), "Select All");
        let all = editor.cursor.with_untracked(|c| c.get_selection());
        assert_eq!(all.map(|(a, z)| (a.min(z), a.max(z))), Some((0, 12)));
        assert_eq!(popup::said(&menu_of(ui, &send, &editor))[..2], ["Cut Ctrl+X", "Copy Ctrl+C"]);
    }
}
