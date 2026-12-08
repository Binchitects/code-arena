//! The model's completion in the editor, as ghost text taken with Tab (`complete::ghost`). Asked 300 ms after typing
//! pauses, with the 6000 characters before the caret and the 2000 after it (`complete{id, path, prefix, suffix}`, the
//! driver's `ide_complete`); the answer (`completion{id, text}`) is shown only when it is still the newest asked and
//! the caret and the text are where they were. Not asked after nothing but blanks, in a file over 1 MB, with a
//! selection, or while the agent works (asked once it is done); answers are kept for the same text around the caret,
//! and typing the ghost's own next letters keeps the rest of it without asking again. A request nothing waits for any
//! more is ended (`complete_stop{id}`): the text is edited, a turn begins, or completions are turned off. One a turn
//! ended, or one held back by it, is asked a pause after the turn, not in the moment between two turns. A failure
//! rests the asking for as long as the driver says (`retry_after`), 30 s when it does not; the rest is the asked model's
//! alone, and ends when the connection may be another (the session told whole, as after signing in or out; a provider
//! added or removed; the models listed anew). On when `codeArena.inlineCompletion.enabled` (the person's own) and
//! `editor.inlineSuggest.enabled` are; the status bar's "Complete" / "Complete off" turns it on and off, and pulses
//! while an answer is awaited.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use floem::IntoView;
use floem::action::exec_after;
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith};
use floem::style::CursorStyle;
use floem::views::editor::Editor;
use floem::views::editor::core::buffer::rope_text::RopeText;
use floem::views::editor::core::cursor::CursorMode;
use floem::views::{Decorators, h_stack, label};
use serde_json::{Value, json};

use crate::ext::State;
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::statusbar::{self, Side};
use crate::widgets::tip::tooltip;

/// How long typing must pause before a completion is asked for.
const PAUSE: Duration = Duration::from_millis(300);
/// The most of the text before the caret and after it sent, in characters.
const MOST_PREFIX: usize = 6_000;
const MOST_SUFFIX: usize = 2_000;
/// No completion in a file larger than this, in bytes.
const MOST_FILE: usize = 1_000_000;
/// How long the asking rests after the key's limit, when the gateway does not say.
const REST: Duration = Duration::from_secs(30);
/// The answers kept, the newest last.
const MOST_KEPT: usize = 32;
/// The status item's pulse while an answer is awaited.
const PULSE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct Inline {
    /// An answer is awaited.
    waiting: RwSignal<bool>,
    /// The pulse's half shown, while waiting.
    dim: RwSignal<bool>,
    /// What the last answer said that went wrong (the item's tooltip).
    error: RwSignal<String>,
}

impl State for Inline {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Inline {
            waiting: s.create_rw_signal(false),
            dim: s.create_rw_signal(false),
            error: s.create_rw_signal(String::new()),
        }
    }
}

/// A request asked: its file, the caret's offset and the edits counted then, its text's key and the model then.
#[derive(Clone)]
struct Asked {
    id: u64,
    path: String,
    offset: usize,
    edited: u64,
    key: u64,
    model: String,
}

/// A suggestion shown: its file, where it begins and its whole text (typing its next letters keeps the rest).
#[derive(Clone)]
struct Shown {
    path: String,
    start: usize,
    text: String,
}

thread_local! {
    /// The pause's count: only the last edit's timer asks.
    static PAUSED: Cell<u64> = const { Cell::new(0) };
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
    static ASKED: RefCell<Option<Asked>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static KEPT: RefCell<VecDeque<(u64, String)>> = const { RefCell::new(VecDeque::new()) };
    /// After a failure: until when nothing is asked of the model it was asked of.
    static RESTING: RefCell<Option<(Instant, String)>> = const { RefCell::new(None) };
    /// The agent was working when it was time to ask: asked once it is done.
    static PENDING: Cell<bool> = const { Cell::new(false) };
    /// The turns begun, counted: a pause begun after one is void once another begins.
    static TURNS: Cell<u64> = const { Cell::new(0) };
    /// The status item's pulse is running.
    static PULSING: Cell<bool> = const { Cell::new(false) };
}

/// Whether completions are on for a file's language.
fn enabled(ui: Ui, path: &str) -> bool {
    let lang = crate::language::of(ui, path);
    crate::settings::now(ui, "codeArena.inlineCompletion.enabled", None).as_bool() != Some(false)
        && crate::settings::now(ui, "editor.inlineSuggest.enabled", lang).as_bool() != Some(false)
}

/// The editor shown, when its cursor is a caret (no selection, one cursor).
fn live(ui: Ui) -> Option<(String, Editor, usize)> {
    let (path, editor) = ui.live.get_untracked()?;
    let caret = editor.cursor.try_with_untracked(|c| match c.map(|c| (&c.mode, c.offset())) {
        Some((CursorMode::Insert(s), at)) if s.is_caret() && s.regions().len() == 1 => Some(at),
        _ => None,
    })?;
    Some((path, editor, caret))
}

/// The last `most` characters of a text.
fn tail(text: &str, most: usize) -> &str {
    if most == 0 {
        return "";
    }
    text.char_indices().rev().nth(most - 1).map_or(text, |(at, _)| &text[at..])
}

/// The first `most` characters of a text.
fn head(text: &str, most: usize) -> &str {
    text.char_indices().nth(most).map_or(text, |(at, _)| &text[..at])
}

/// The text before the caret and after it, cut to their most (read from whole lines, then cut by characters).
fn around(editor: &Editor, offset: usize) -> (String, String) {
    let rope = editor.rope_text();
    let len = rope.len();
    let from = rope.offset_of_line(rope.line_of_offset(offset.saturating_sub(MOST_PREFIX * 4)));
    let to = rope.line_end_offset(rope.line_of_offset((offset + MOST_SUFFIX * 4).min(len)), true).max(offset);
    let before = rope.slice_to_cow(from..offset);
    let after = rope.slice_to_cow(offset..to.min(len));
    (tail(&before, MOST_PREFIX).to_string(), head(&after, MOST_SUFFIX).to_string())
}

/// What an answer is kept by: its file and the text around the caret.
fn key_of(path: &str, prefix: &str, suffix: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (path, prefix, suffix).hash(&mut h);
    h.finish()
}

fn kept(key: u64) -> Option<String> {
    KEPT.with(|k| k.borrow().iter().rev().find(|(k, _)| *k == key).map(|(_, t)| t.clone()))
}

fn keep(key: u64, text: &str) {
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        k.retain(|(had, _)| *had != key);
        k.push_back((key, text.to_string()));
        while k.len() > MOST_KEPT {
            k.pop_front();
        }
    });
}

/// What of a suggestion is left when what was typed since it began is its own start: the rest, when some is left.
fn typed_through<'a>(text: &'a str, typed: &str) -> Option<&'a str> {
    (!typed.is_empty() && typed.len() < text.len()).then(|| text.strip_prefix(typed)).flatten()
}

/// Whether the text before the caret gives the model nothing to go on.
fn blank(prefix: &str) -> bool {
    prefix.trim().is_empty()
}

/// Shows a suggestion at the caret of the editor shown.
fn show(ui: Ui, path: &str, editor: &Editor, offset: usize, start: usize, text: &str, whole: &str) {
    let (line, col) = editor.offset_to_line_col(offset);
    crate::complete::ghost(ui, path, line, col, text);
    SHOWN.with(|s| *s.borrow_mut() = Some(Shown { path: path.to_string(), start, text: whole.to_string() }));
}

fn set_if<T: PartialEq + Clone + 'static>(s: RwSignal<T>, v: T) {
    if s.with_untracked(|now| *now != v) {
        s.set(v);
    }
}

/// Ends the request being waited for, when there is one: the driver is told, and nothing is waited for here (an
/// ended request is answered by nothing).
fn stop(ui: Ui, send: &Send) -> bool {
    let Some(asked) = ASKED.with(|a| a.borrow_mut().take()) else { return false };
    send(json!({"type": "complete_stop", "id": asked.id}));
    let me = ui.state::<Inline>();
    set_if(me.waiting, false);
    set_if(me.dim, false);
    true
}

/// An edit of an open file: the ghost's next letters typed keep the rest of it; otherwise a completion is asked
/// once typing pauses (an edit not typed, such as an undo, a reload or the merge editor's buttons, asks none).
fn edited(ui: Ui, send: &Send) {
    let n = PAUSED.with(|p| {
        p.set(p.get() + 1);
        p.get()
    });
    // Its answer would be for a text that is no more.
    stop(ui, send);
    // The caret moves after the edit is told: read on the next turn of the loop.
    exec_after(Duration::ZERO, move |_| through(ui));
    if !crate::complete::typed_lately() {
        return;
    }
    let send = send.clone();
    exec_after(PAUSE, move |_| {
        if PAUSED.with(Cell::get) == n {
            ask(ui, &send);
        }
    });
}

/// The ghost's next letters typed: the rest of it shown at once.
fn through(ui: Ui) {
    let Some(shown) = SHOWN.with(|s| s.borrow().clone()) else { return };
    let Some((path, editor, offset)) = live(ui) else { return };
    // Only the ghost's own letters typed (never more than it has), from a place still between two characters.
    let boundary = editor.doc().text().at_or_prev_codepoint_boundary(shown.start) == Some(shown.start);
    let rest = (enabled(ui, &path)
        && path == shown.path
        && offset > shown.start
        && offset - shown.start < shown.text.len()
        && boundary)
        .then(|| {
            let typed = editor.rope_text().slice_to_cow(shown.start..offset).to_string();
            typed_through(&shown.text, &typed).map(str::to_string)
        })
        .flatten();
    match rest {
        Some(rest) => {
            if crate::complete::ghost_shown().is_none_or(|(p, o, t)| p != path || o != offset || t != rest) {
                show(ui, &path, &editor, offset, shown.start, &rest, &shown.text);
            }
        }
        None => {
            SHOWN.with(|s| s.borrow_mut().take());
        }
    }
}

/// What a failure left behind, forgotten: its rest and its words in the status item's tooltip.
fn forget(ui: Ui) {
    RESTING.with(|r| r.borrow_mut().take());
    set_if(ui.state::<Inline>().error, String::new());
}

/// Asks for a completion at the caret of the editor shown, when it may be asked.
fn ask(ui: Ui, send: &Send) {
    let Some((path, editor, offset)) = live(ui) else { return };
    if !enabled(ui, &path) || editor.rope_text().len() > MOST_FILE {
        return;
    }
    if crate::complete::ghost_shown().is_some_and(|(p, o, _)| p == path && o == offset) {
        return;
    }
    let model = ui.model.get_untracked();
    if let Some((until, failed)) = RESTING.with(|r| r.borrow().clone()) {
        if failed != model {
            forget(ui);
        } else if Instant::now() < until {
            return;
        }
    }
    if ui.running.get_untracked() {
        PENDING.with(|p| p.set(true));
        return;
    }
    let (prefix, suffix) = around(&editor, offset);
    if blank(&prefix) {
        return;
    }
    let key = key_of(&path, &prefix, &suffix);
    if let Some(text) = kept(key) {
        if !text.is_empty() {
            show(ui, &path, &editor, offset, offset, &text, &text);
        }
        return;
    }
    let id = NEXT_ID.with(|n| {
        n.set(n.get() + 1);
        n.get()
    });
    let asked = Asked { id, path: path.clone(), offset, edited: ui.edited.get_untracked(), key, model };
    ASKED.with(|a| *a.borrow_mut() = Some(asked));
    send(json!({"type": "complete", "id": id, "path": path, "prefix": prefix, "suffix": suffix}));
    let me = ui.state::<Inline>();
    if !me.waiting.get_untracked() {
        me.waiting.set(true);
        pulse(ui, me);
    }
}

/// The status item's pulse, while an answer is awaited (none when motion is reduced).
fn pulse(ui: Ui, me: Inline) {
    if PULSING.with(|p| p.replace(true)) {
        return;
    }
    fn beat(ui: Ui, me: Inline) {
        exec_after(PULSE, move |_| {
            let on = me.waiting.get_untracked();
            set_if(me.dim, on && !crate::accessibility::still(ui) && !me.dim.get_untracked());
            if on {
                beat(ui, me);
            } else {
                PULSING.with(|p| p.set(false));
            }
        });
    }
    beat(ui, me);
}

/// An answer: shown when it is the newest asked and the caret and the text are where they were.
fn answered(ui: Ui, m: &Value) {
    let Some(asked) = ASKED.with(|a| a.borrow().clone()) else { return };
    if m["id"].as_u64() != Some(asked.id) {
        return;
    }
    ASKED.with(|a| a.borrow_mut().take());
    let me = ui.state::<Inline>();
    set_if(me.waiting, false);
    set_if(me.dim, false);
    if let Some(error) = m["error"].as_str() {
        // Any failure rests the asking (a gateway without completions would be asked at every pause otherwise).
        let rest = m["retry_after"].as_u64().filter(|&s| s > 0).map_or(REST, Duration::from_secs);
        RESTING.with(|r| *r.borrow_mut() = Some((Instant::now() + rest, asked.model)));
        set_if(me.error, error.to_string());
        return;
    }
    set_if(me.error, String::new());
    let text = m["text"].as_str().unwrap_or("");
    keep(asked.key, text);
    let Some((path, editor, offset)) = live(ui) else { return };
    if text.is_empty()
        || !enabled(ui, &path)
        || path != asked.path
        || offset != asked.offset
        || ui.edited.get_untracked() != asked.edited
    {
        return;
    }
    show(ui, &path, &editor, offset, offset, text, text);
}

/// Turns completions on or off, as the status item does (on, inline suggestions are turned on too).
fn toggle(ui: Ui, send: &Send) {
    let on = crate::settings::now(ui, "codeArena.inlineCompletion.enabled", None).as_bool() != Some(false);
    send(json!({"type": "set_setting", "key": "codeArena.inlineCompletion.enabled", "value": !on}));
    if !on && crate::settings::now(ui, "editor.inlineSuggest.enabled", None).as_bool() == Some(false) {
        send(json!({"type": "set_setting", "key": "editor.inlineSuggest.enabled", "value": true}));
    }
    if on {
        stop(ui, send);
        SHOWN.with(|s| s.borrow_mut().take());
        PENDING.with(|p| p.set(false));
        if let Some((path, _)) = ui.live.get_untracked() {
            crate::complete::ghost_clear(ui, &path);
        }
    } else {
        // Turned on again: asked at once, not after the rest of a failure before.
        forget(ui);
    }
}

/// The status item's words and tooltip.
fn words(on: bool) -> &'static str {
    if on { "Complete" } else { "Complete off" }
}

fn tip(on: bool, error: &str) -> String {
    let said = if on {
        "Code completion is on: what you type around the cursor is sent to the model, and its answer shows as grey \
         text (Tab takes it). Click to turn it off."
    } else {
        "Code completion is off. Click to turn it on."
    };
    if error.is_empty() { said.to_string() } else { format!("{said}\n\nThe last completion failed: {error}") }
}

/// A turn that begins ends the request being waited for. What it ended or held back is asked a pause after the turn:
/// not when another turn begins meanwhile (it is asked after that one), nor when the text is edited meanwhile.
fn around_turns(ui: Ui, send: Send, later: crate::Later) {
    ui.scope.create_effect(move |was: Option<bool>| {
        let running = ui.running.get();
        if running && was != Some(true) {
            TURNS.with(|t| t.set(t.get() + 1));
            if stop(ui, &send) {
                PENDING.with(|p| p.set(true));
            }
        } else if !running && was == Some(true) && PENDING.with(Cell::get) {
            let (turns, edits) = (TURNS.with(Cell::get), PAUSED.with(Cell::get));
            let send = send.clone();
            later(
                PAUSE,
                Box::new(move || {
                    // Typing meanwhile asks by itself.
                    if TURNS.with(Cell::get) == turns
                        && PENDING.with(|p| p.replace(false))
                        && PAUSED.with(Cell::get) == edits
                    {
                        ask(ui, &send);
                    }
                }),
            );
        }
        running
    });
}

/// Turned off other than by the status item (the Settings page, a settings file): the request waited for is ended.
fn turned_off(ui: Ui, send: Send) {
    ui.scope.create_effect(move |_| {
        // Read to run again when the settings change.
        crate::settings::setting(ui, "codeArena.inlineCompletion.enabled", None);
        let path = ASKED.with(|a| a.borrow().as_ref().map(|a| a.path.clone()));
        if path.is_some_and(|path| !enabled(ui, &path)) {
            stop(ui, &send);
        }
    });
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, send: &Send) {
    {
        let send = send.clone();
        // Not on the first run: that is the effect made, not an edit.
        ui.scope.create_effect(move |was: Option<()>| {
            ui.edited.track();
            if was.is_some() {
                edited(ui, &send);
            }
        });
    }
    around_turns(ui, send.clone(), crate::window_later());
    turned_off(ui, send.clone());
    statusbar::add("status.complete", Side::Right, 270, |ui, send| {
        let t = ui.colors;
        let me = ui.state::<Inline>();
        let on = ui.scope.create_memo(move |_| {
            crate::settings::setting(ui, "codeArena.inlineCompletion.enabled", None).as_bool() != Some(false)
        });
        let editor = ui.scope.create_memo(move |_| ui.active.with(Option::is_some));
        let item = h_stack((icon("sparkle", 14.0), label(move || words(on.get()))))
            .style(|s| s.gap(4.0).items_center())
            .on_click_stop(move |_| toggle(ui, &send));
        tooltip(item, move || label(move || me.error.with(|e| tip(on.get(), e))))
            .style(move |s| {
                statusbar::item(t, s)
                    .cursor(CursorStyle::Pointer)
                    .apply_if(me.dim.get(), |s| s.color(t.get().status_fg.multiply_alpha(0.5)))
                    .apply_if(!editor.get(), |s| s.hide())
            })
            .into_any()
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "completion" => {
            answered(ui, m);
            return true;
        }
        // The connection may be another: what failed on the one before says nothing of it.
        "state" => forget(ui),
        "provider_added" | "provider_removed" if m["ok"] == true => forget(ui),
        "settings_changed" if m["models"].as_array().is_some_and(|all| !all.is_empty()) => forget(ui),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use floem::views::editor::core::selection::Selection;

    use super::*;

    /// A window with an editor shown, its caret after some text, and what it sends.
    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        // A font for the editor's lines to be laid out in.
        crate::icons::load();
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let editor = floem::views::text_editor("let x = ").editor().clone();
        editor.cursor.update(|c| c.set_insert(Selection::caret(8)));
        ui.live.set(Some(("a.rs".into(), editor)));
        (ui, send, said)
    }

    /// The types and ids of what was sent since the last time, of the completion's own messages.
    fn sent(said: &Rc<RefCell<Vec<Value>>>) -> Vec<(String, u64)> {
        said.borrow_mut()
            .drain(..)
            .filter(|m| m["type"].as_str().is_some_and(|t| t.starts_with("complete")))
            .map(|m| (m["type"].as_str().unwrap_or("").to_string(), m["id"].as_u64().unwrap_or(0)))
            .collect()
    }

    fn asks(id: u64) -> Vec<(String, u64)> {
        vec![("complete".into(), id)]
    }

    fn stops(id: u64) -> Vec<(String, u64)> {
        vec![("complete_stop".into(), id)]
    }

    #[test]
    fn a_request_no_longer_waited_for_is_ended_once_and_its_answer_ignored() {
        let (ui, send, said) = window();
        let waiting = ui.state::<Inline>().waiting;
        ask(ui, &send);
        assert_eq!((sent(&said), waiting.get_untracked()), (asks(1), true));
        assert!(stop(ui, &send));
        assert_eq!((sent(&said), waiting.get_untracked()), (stops(1), false));
        assert!(!stop(ui, &send));
        assert_eq!(sent(&said), []);
        take(ui, &json!({"type": "completion", "id": 1, "error": "late"}), &send);
        assert_eq!(ui.state::<Inline>().error.get_untracked(), "");
        assert!(RESTING.with(|r| r.borrow().is_none()));
        // An edit ends it too, typed or not.
        ask(ui, &send);
        sent(&said);
        edited(ui, &send);
        assert_eq!((sent(&said), waiting.get_untracked()), (stops(2), false));
    }

    /// Asks, and has the answer be a failure that rests the asking the longest.
    fn refused(ui: Ui, send: &Send, said: &Rc<RefCell<Vec<Value>>>, id: u64) {
        ask(ui, send);
        assert_eq!(sent(said), asks(id));
        take(ui, &json!({"type": "completion", "id": id, "error": "no", "retry_after": 600}), send);
        ask(ui, send);
        assert_eq!(sent(said), [], "resting");
    }

    #[test]
    fn a_failures_rest_is_its_models_alone() {
        let (ui, send, said) = window();
        ui.model.set("a".into());
        refused(ui, &send, &said, 1);
        // The session says the same model again, as it does around every turn.
        ui.take(&json!({"type": "status", "model": "a", "mode": "ask", "running": false}), &send);
        sent(&said);
        ask(ui, &send);
        assert_eq!(sent(&said), []);
        ui.model.set("b".into());
        ask(ui, &send);
        assert_eq!(sent(&said), asks(2));
        assert_eq!(ui.state::<Inline>().error.get_untracked(), "");
        // Changed while it was asked: its failure rests nothing for the model chosen since.
        ui.model.set("c".into());
        take(ui, &json!({"type": "completion", "id": 2, "error": "no", "retry_after": 600}), &send);
        ask(ui, &send);
        assert_eq!(sent(&said), asks(3));
    }

    #[test]
    fn a_connection_that_changed_ends_a_failures_rest() {
        let (ui, send, said) = window();
        let mut id = 0;
        for message in [
            // Signed in or out, or the window joined again.
            json!({"type": "state"}),
            json!({"type": "provider_added", "name": "p", "ok": true}),
            json!({"type": "provider_removed", "name": "p", "ok": true}),
            json!({"type": "settings_changed", "models": ["m"]}),
        ] {
            id += 1;
            refused(ui, &send, &said, id);
            assert!(!take(ui, &message, &send), "left to the parts after: {message}");
            assert_eq!(ui.state::<Inline>().error.get_untracked(), "", "{message}");
            id += 1;
            ask(ui, &send);
            assert_eq!(sent(&said), asks(id), "{message}");
            take(ui, &json!({"type": "completion", "id": id, "text": ""}), &send);
            KEPT.with(|k| k.borrow_mut().clear());
        }
        // What changes no connection leaves the rest.
        refused(ui, &send, &said, id + 1);
        for message in [
            json!({"type": "provider_added", "name": "p", "ok": false}),
            json!({"type": "provider_removed", "name": "p", "ok": false}),
            json!({"type": "settings_changed"}),
            json!({"type": "status", "model": ""}),
        ] {
            take(ui, &message, &send);
            ask(ui, &send);
            assert_eq!(sent(&said), [], "{message}");
        }
    }

    #[test]
    fn turning_completions_off_ends_the_request() {
        let (ui, send, said) = window();
        ask(ui, &send);
        sent(&said);
        toggle(ui, &send);
        assert_eq!(sent(&said), stops(1));
        assert!(!ui.state::<Inline>().waiting.get_untracked());
        // Off by the settings, not the status item.
        turned_off(ui, send.clone());
        ask(ui, &send);
        sent(&said);
        let off = json!({"type": "settings", "values": {"codeArena.inlineCompletion.enabled": false}});
        crate::settings::take(ui, &off, &send);
        assert_eq!(sent(&said), stops(2));
    }

    #[test]
    fn what_a_turn_ends_is_asked_a_pause_after_it_and_not_between_two_turns() {
        let (ui, send, said) = window();
        let timers: Rc<RefCell<Vec<crate::Then>>> = Rc::default();
        let later: crate::Later = {
            let to = timers.clone();
            Rc::new(move |_, then| to.borrow_mut().push(then))
        };
        let pass = || {
            let due: Vec<_> = timers.borrow_mut().drain(..).collect();
            due.into_iter().for_each(|then| then());
        };
        around_turns(ui, send.clone(), later);
        ask(ui, &send);
        sent(&said);
        ui.running.set(true);
        assert_eq!(sent(&said), stops(1));
        assert!(!ui.state::<Inline>().waiting.get_untracked());
        ui.running.set(false);
        assert_eq!(sent(&said), [], "not the moment the turn ends");
        // Another turn at once: the pause before it asks nothing, even once that turn is over too.
        ui.running.set(true);
        ui.running.set(false);
        let mut due: Vec<_> = timers.borrow_mut().drain(..).collect();
        assert_eq!(due.len(), 2);
        let (last, first) = (due.pop().expect("last"), due.pop().expect("first"));
        first();
        assert_eq!(sent(&said), []);
        last();
        assert_eq!(sent(&said), asks(2));
        // The text edited during the pause: its own pause asks, this one does not.
        ui.running.set(true);
        ui.running.set(false);
        sent(&said);
        PAUSED.with(|p| p.set(p.get() + 1));
        pass();
        assert_eq!(sent(&said), []);
        // Turned off during the pause: nothing is asked.
        ask(ui, &send);
        ui.running.set(true);
        ui.running.set(false);
        sent(&said);
        toggle(ui, &send);
        pass();
        assert_eq!(sent(&said), []);
    }

    #[test]
    fn the_text_around_the_caret_is_cut_by_characters() {
        assert_eq!(tail("abcdé", 2), "dé");
        assert_eq!(tail("ab", 5), "ab");
        assert_eq!(tail("ab", 0), "");
        assert_eq!(head("éabc", 2), "éa");
        assert_eq!(head("ab", 5), "ab");
    }

    #[test]
    fn nothing_is_asked_after_blanks_only() {
        assert!(blank("  \n\t"));
        assert!(blank(""));
        assert!(!blank("\n  x"));
    }

    #[test]
    fn the_ghosts_next_letters_typed_keep_the_rest() {
        assert_eq!(typed_through("foo(bar)", "fo"), Some("o(bar)"));
        assert_eq!(typed_through("foo", "x"), None);
        assert_eq!(typed_through("foo", ""), None);
        assert_eq!(typed_through("foo", "foo"), None, "all of it typed: nothing left");
    }

    #[test]
    fn answers_are_kept_by_the_text_around_the_caret_newest_last() {
        let a = key_of("a.rs", "let x = ", ";");
        assert_ne!(a, key_of("b.rs", "let x = ", ";"));
        keep(a, "1");
        assert_eq!(kept(a).as_deref(), Some("1"));
        for n in 0..MOST_KEPT as u64 {
            keep(n + 1000, "");
        }
        assert_eq!(kept(a), None, "the oldest goes first");
    }

    #[test]
    fn the_status_item_says_whether_it_is_on() {
        assert_eq!(words(true), "Complete");
        assert_eq!(words(false), "Complete off");
        assert!(tip(true, "").ends_with("Click to turn it off."));
        assert!(tip(true, "slow down").contains("The last completion failed: slow down"));
    }
}
