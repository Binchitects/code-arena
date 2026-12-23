//! A request's actions, under its bubble while the pointer is over it, as VS Code's chat has them on a request:
//!
//! - Copy: the words as they were typed (a check for 1.5 s once copied).
//! - Edit: the words in a box in the request's place, with the quote it replies to as a chip (taken away with ×),
//!   Cancel and Send. Sent, the conversation and the files go back to before it and it is asked in its new words.
//! - Answer again: a menu: the same, shorter, longer, with another model or other thinking (for that answer only),
//!   and with the files as they were (when its turn changed files). The files stay as they are otherwise.
//! - Rewind to here: "Rewind to here?" with what goes ("N messages go", the files put back or removed), and the
//!   choice of the conversation and the code, only the conversation or only the code (the code ones only when
//!   this run kept the files as they were). Once the conversation is back, the request's words (and its quote) are
//!   in the box again.
//!
//! Only a request the session numbered (`q`) can be edited, answered again or rewound to, and none while an answer
//! is written: "Wait for the answer, or stop it, to ask again." The session's side is in the driver's
//! `ide_chat/rewind.rs` (`rewind_preview`, `rewound`, `again`'s fields).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use floem::action::exec_after;
use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, empty, h_stack, label, text_input, v_stack};
use floem::{AnyView, IntoView, View, ViewId};
use serde_json::{Value, json};

use super::slots::{ItemSlot, add_item};
use crate::chat_bridge;
use crate::ext::State;
use crate::icons::icon;
use crate::model::{Item, Kind, Question};
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{self, dialog, look, popup, pressable, toast};

/// What is said when one is asked while an answer is written.
const BUSY: &str = "Wait for the answer, or stop it, to ask again.";

/// The words the menu and the dialog use.
const REWIND: &str = "Rewind to here";

/// A rewind asked about: the key its preview and its end are said with, and the words to give back to the box.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    key: String,
    q: u64,
    words: String,
    quote: String,
}

/// The actions' state in a window.
#[derive(Clone, Copy)]
struct Actions {
    /// The item the pointer is over; over a step of an answer, its turn's last step too (the one with the footer); the
    /// item one of whose actions has the keys, and which of its actions (read untracked only).
    hovered: RwSignal<Option<u64>>,
    foot: RwSignal<Option<u64>>,
    focused: RwSignal<Option<u64>>,
    keys: RwSignal<Option<ViewId>>,
    /// The request being edited, its words and the quote it keeps (empty: taken away).
    editing: RwSignal<Option<u64>>,
    words: RwSignal<String>,
    quote: RwSignal<String>,
    /// The request whose words were just copied.
    copied: RwSignal<Option<u64>>,
    /// The rewind waiting on the session.
    asked: RwSignal<Option<Asked>>,
    next: RwSignal<u64>,
}

impl State for Actions {
    fn new(ui: Ui) -> Self {
        Actions {
            hovered: ui.scope.create_rw_signal(None),
            foot: ui.scope.create_rw_signal(None),
            focused: ui.scope.create_rw_signal(None),
            keys: ui.scope.create_rw_signal(None),
            editing: ui.scope.create_rw_signal(None),
            words: ui.scope.create_rw_signal(String::new()),
            quote: ui.scope.create_rw_signal(String::new()),
            copied: ui.scope.create_rw_signal(None),
            asked: ui.scope.create_rw_signal(None),
            next: ui.scope.create_rw_signal(1),
        }
    }
}

/// A way to answer again, from the menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Again {
    Same,
    Shorter,
    Longer,
    Model(String),
    Thinking(String),
    /// The same, the files put back as they were before it.
    Files,
}

/// What asks question `q` again that way.
pub fn again_message(q: u64, how: &Again) -> Value {
    let mut m = json!({"type": "again", "q": q, "files": false});
    match how {
        Again::Same => {}
        Again::Shorter => m["length"] = json!("shorter"),
        Again::Longer => m["length"] = json!("longer"),
        Again::Model(name) => m["model"] = json!(name),
        Again::Thinking(level) => m["thinking"] = json!(level),
        Again::Files => m["files"] = json!(true),
    }
    m
}

/// What asks question `q` again in new words, the quote kept or not (an empty one is taken away). None when there
/// are no words.
pub fn edit_message(q: u64, words: &str, quote: &str) -> Option<Value> {
    let words = words.trim();
    (!words.is_empty()).then(|| json!({"type": "again", "q": q, "text": words, "quote": quote, "files": true}))
}

/// The dialog's choices, by what each says to the session: the code ones only when its files were kept.
pub fn rewind_choices(checkpoint: bool) -> Vec<(&'static str, &'static str)> {
    let all = [("Conversation and code", "both"), ("Only the conversation", "chat"), ("Only the code", "code")];
    all.into_iter().filter(|(_, what)| checkpoint || *what == "chat").collect()
}

/// What the dialog says goes, from the session's `rewind_preview`.
pub fn preview_detail(m: &Value) -> String {
    let mut lines = Vec::new();
    let n = m["messages"].as_u64().unwrap_or(0);
    lines.push(match n {
        1 => "1 message goes: this question.".to_string(),
        n => format!("{n} messages go: this question and all after it."),
    });
    let files = m["files"].as_array().cloned().unwrap_or_default();
    if m["checkpoint"] != true {
        lines.push("The code cannot be put back: its files are not kept.".into());
    } else if files.is_empty() {
        lines.push("No file would change.".into());
    } else {
        let one = |f: &&Value| {
            let what = if f["removed"] == true { "removed" } else { "put back" };
            format!("{} ({what})", f["path"].as_str().unwrap_or(""))
        };
        // One changed since stays as it is, and is said below only: named here too, it would seem to be put back.
        let reached: Vec<&Value> = files.iter().filter(|f| f["changed"] != true).collect();
        let n = reached.len();
        if n > 0 {
            let names: Vec<String> = reached.iter().take(8).map(one).collect();
            let more = if n > 8 { format!(" and {} more", n - 8) } else { String::new() };
            let s = if n == 1 { "" } else { "s" };
            lines.push(format!("{n} file{s} would change: {}{more}.", names.join(", ")));
        }
        let theirs: Vec<&str> =
            files.iter().filter(|f| f["changed"] == true).filter_map(|f| f["path"].as_str()).collect();
        if !theirs.is_empty() {
            let more = if theirs.len() > 8 { format!(" and {} more", theirs.len() - 8) } else { String::new() };
            lines.push(format!(
                "Changed since the agent wrote them, by you or a command: {}{more}. They stay as they are unless you say otherwise below.",
                theirs[..theirs.len().min(8)].join(", ")
            ));
        }
    }
    let lost: Vec<&str> =
        m["lost"].as_array().map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if !lost.is_empty() {
        lines.push(format!("Not kept (it may hold secrets, or is too big), so not put back: {}.", lost.join(", ")));
    }
    lines.push("What commands changed is not put back.".into());
    lines.join("\n")
}

/// Whether a file the rewind reaches was changed since the agent wrote it.
fn changed_since(m: &Value) -> bool {
    m["files"].as_array().is_some_and(|l| l.iter().any(|f| f["changed"] == true))
}

/// Whether the turn of the request at `id` changed files: an edit of one of its answers did.
pub fn turn_changed_files(items: &[Item], id: u64) -> bool {
    let Some(at) = items.iter().position(|i| i.id == id) else { return false };
    items[at + 1..].iter().take_while(|i| !matches!(i.kind, Kind::User(_))).any(|i| match &i.kind {
        Kind::Assistant(a) => a.tools.with_untracked(|t| t.iter().any(|t| t.ok && t.diff.is_some())),
        _ => false,
    })
}

/// The request an item is, when it can have actions (a note has none).
fn request(item: &Item) -> Option<&Question> {
    match &item.kind {
        Kind::User(q) if !q.note => Some(q),
        _ => None,
    }
}

/// The words a request's bubble shows: as typed.
fn typed(q: &Question) -> String {
    if q.typed.is_empty() { q.text.clone() } else { q.typed.clone() }
}

/// A request or a step of an answer of the thread as one its actions show over: the pointer coming in and going out
/// of it. Over any step of an answer, the footer under its turn's last step is drawn (`foot_of`, worked out once as
/// the pointer comes in). With actions (`acts`), their row is the space to what follows, in place of the thread's gap,
/// so the request stays with its answer; not under the last item, which would then end past the list.
pub(super) fn hovering(ui: Ui, id: u64, acts: bool, view: AnyView) -> AnyView {
    let a = ui.state::<Actions>();
    let tight = create_memo(move |_| {
        acts && a.editing.get() != Some(id) && ui.items.with(|l| l.last().is_some_and(|i| i.id != id))
    });
    container(view)
        .on_event_cont(EventListener::PointerEnter, move |_| {
            if a.hovered.get_untracked() != Some(id) {
                let foot = ui.items.with_untracked(|l| foot_of(l, id));
                floem::reactive::batch(|| {
                    a.hovered.set(Some(id));
                    if a.foot.get_untracked() != foot {
                        a.foot.set(foot);
                    }
                });
            }
        })
        .on_event_cont(EventListener::PointerLeave, move |_| {
            // Gone into the next item before it left this one: that one's.
            if a.hovered.get_untracked() == Some(id) {
                floem::reactive::batch(|| {
                    a.hovered.set(None);
                    if a.foot.get_untracked().is_some() {
                        a.foot.set(None);
                    }
                });
            }
        })
        .style(move |s| s.width_full().min_width(0.0).apply_if(tight.get(), |s| s.margin_bottom(-super::thread::GAP)))
        .into_any()
}

/// The step whose footer a step of an answer at `id` lights under the pointer: its turn's last step (none: not a step
/// of an answer).
pub(super) fn foot_of(items: &[Item], id: u64) -> Option<u64> {
    let at = items.iter().rposition(|i| i.id == id)?;
    if !matches!(items[at].kind, Kind::Assistant(_)) {
        return None;
    }
    items[crate::model::turn_of(items, at)].iter().rev().find(|i| matches!(i.kind, Kind::Assistant(_))).map(|i| i.id)
}

/// Whether the item `id`'s actions are drawn: the pointer is over it, or (an answer's last step) over any step of its
/// turn (`hovering`), or the keys are on one of them (`keyed`). Tracked. A request's row and an answer's footer read it.
pub(super) fn seen(ui: Ui, id: u64) -> bool {
    let a = ui.state::<Actions>();
    a.hovered.get() == Some(id) || a.foot.get() == Some(id) || a.focused.get() == Some(id)
}

/// An action of the item `id` that, given the keys, draws that item's actions (`seen`) while it has them.
pub(super) fn keyed(ui: Ui, id: u64, view: impl IntoView + 'static) -> impl IntoView {
    let a = ui.state::<Actions>();
    let view = view.into_view();
    let me = view.id();
    view.on_event_cont(EventListener::FocusGained, move |_| keys_gained(a, id, me))
        .on_event_cont(EventListener::FocusLost, move |_| keys_lost(a, me))
}

/// The keys came to the action `view` of the item `id`.
fn keys_gained(a: Actions, id: u64, view: ViewId) {
    a.keys.set(Some(view));
    if a.focused.get_untracked() != Some(id) {
        a.focused.set(Some(id));
    }
}

/// The keys left the action `view`. Floem tells the view that takes them first, then the one that lost them: from one
/// action of an item to another (copy to a thumb) the item keeps them, so only the action that has them lets go.
fn keys_lost(a: Actions, view: ViewId) {
    if a.keys.get_untracked() == Some(view) {
        a.keys.set(None);
        a.focused.set(None);
    }
}

/// What it adds to the window's registries, once at start: the actions under a request.
pub fn register(_ui: Ui, _send: &Send) {
    add_item(ItemSlot::QuestionFoot, "question.actions", 30, |ui, send, item| match request(item) {
        Some(q) => under(ui, send, item.id, q.clone()).into_any(),
        None => empty().style(|s| s.hide()).into_any(),
    });
}

/// Under a request: its actions, or the box it is edited in.
fn under(ui: Ui, send: Send, id: u64, q: Question) -> impl IntoView {
    let a = ui.state::<Actions>();
    let editing = create_memo(move |_| a.editing.get() == Some(id));
    dyn_container(
        move || editing.get(),
        move |on| if on { editor(ui, send.clone(), q.q).into_any() } else { row(ui, send.clone(), id, &q).into_any() },
    )
    .style(|s| s.width_full())
}

/// An action with its tooltip.
fn tipped(view: impl IntoView + 'static, tip: impl Fn() -> String + 'static) -> impl IntoView {
    let tip = Rc::new(tip);
    tooltip(view, move || {
        let tip = tip.clone();
        label(move || tip())
    })
}

/// An action of a request's row: there for the keys always, drawn while the row is (`seen`), greyed while `dim`.
fn button(
    ui: Ui,
    id: u64,
    glyph: impl Fn() -> &'static str + 'static,
    dim: impl Fn() -> bool + 'static,
    on: impl Fn() + 'static,
) -> impl IntoView {
    let t = ui.colors;
    let seen = move || seen(ui, id);
    // The glyph is left out, not painted clear: a clear icon is drawn black by one of the renderers.
    let shown = dyn_container(glyph, |name| icon(name, look::ICON)).style(move |s| s.apply_if(!seen(), |s| s.hide()));
    keyed(ui, id, pressable(container(shown), on)).style(move |s| {
        let c = t.get();
        let color = if dim() { widgets::mix(c.icon, c.side_bg, look::DISABLED) } else { c.icon };
        let s = s
            .width(look::H_MD)
            .height(look::H_MD)
            .items_center()
            .justify_center()
            .border_radius(look::R_MD)
            .color(color)
            .cursor(CursorStyle::Pointer)
            .apply_if(seen(), |s| s.hover(|s| s.background(c.toolbar_hover)));
        look::focus_ring(s, &c)
    })
}

/// The row of actions: at the right, drawn while the pointer is over the request or the keys are on one of them (its
/// room always kept, so the thread does not move).
fn row(ui: Ui, send: Send, id: u64, q: &Question) -> impl IntoView {
    let a = ui.state::<Actions>();
    let words = typed(q);
    let copied = create_memo(move |_| a.copied.get() == Some(id));
    let copy = {
        let words = words.clone();
        button(
            ui,
            id,
            move || if copied.get() { "check" } else { "copy" },
            || false,
            move || {
                let _ = floem::Clipboard::set_contents(words.clone());
                a.copied.set(Some(id));
                exec_after(Duration::from_millis(1500), move |_| {
                    if a.copied.try_get_untracked() == Some(Some(id)) {
                        a.copied.set(None);
                    }
                });
            },
        )
    };
    let copy = tipped(copy, move || if copied.get_untracked() { "Copied".into() } else { "Copy".into() });
    let n = q.q;
    let numbered = n > 0;
    let busy = move || ui.running.get();
    // A question a compaction covers is not asked again: Edit and Answer again say so.
    let covered = move |asks: bool| asks && super::compaction::covers(ui, n);
    let covered_now = move |asks: bool| asks && super::compaction::covers_now(ui, n);
    // Each of the others, dimmed while an answer is written (and saying why when pressed).
    let gated = move |name: &'static str, tip: &'static str, asks: bool, run: Rc<dyn Fn()>| {
        let dim = move || busy() || covered(asks);
        let button = button(
            ui,
            id,
            move || name,
            dim,
            move || {
                if ui.running.get_untracked() {
                    busy_said(ui)
                } else if covered_now(asks) {
                    toast::info(ui, super::compaction::COVERED);
                } else {
                    run()
                }
            },
        );
        tipped(button, move || {
            if ui.running.get_untracked() {
                BUSY.into()
            } else if covered_now(asks) {
                super::compaction::COVERED.into()
            } else {
                tip.into()
            }
        })
        .style(move |s| s.apply_if(!numbered, |s| s.hide()))
    };
    let (quote, edit_words) = (q.quote.clone(), words.clone());
    let edit = gated(
        "edit",
        "Edit: ask it again in new words (what came after it goes, and the files are put back)",
        true,
        Rc::new(move || {
            a.words.set(edit_words.clone());
            a.quote.set(quote.clone());
            a.editing.set(Some(id));
        }),
    );
    let place: Rc<Cell<Option<ViewId>>> = Rc::new(Cell::new(None));
    let again = {
        let (send, place) = (send.clone(), place.clone());
        gated(
            "refresh",
            "Answer again",
            true,
            Rc::new(move || {
                if let Some(at) = place.get() {
                    again_menu(ui, send.clone(), id, n, at);
                }
            }),
        )
    };
    let again = container(again);
    place.set(Some(again.id()));
    let (quote, rewind_words) = (q.quote.clone(), words);
    let rewind =
        gated("discard", REWIND, false, Rc::new(move || ask_rewind(ui, &send, n, rewind_words.clone(), quote.clone())));
    h_stack((copy, edit, again, rewind))
        .style(|s| s.width_full().height(look::H_MD).gap(2.0).justify_end().items_center())
}

fn busy_said(ui: Ui) {
    toast::info(ui, BUSY);
}

/// The Answer again menu, under its button.
fn again_menu(ui: Ui, send: Send, id: u64, q: u64, at: ViewId) {
    let go = |how: Again| {
        let send = send.clone();
        move || send(again_message(q, &how))
    };
    let models: Vec<popup::Item> = ui
        .models
        .get_untracked()
        .into_iter()
        .map(|m| popup::entry(&m, go(Again::Model(m.clone()))).radio(m == ui.model.get_untracked()).into())
        .collect();
    let now = ui.thinking.get_untracked();
    let levels: Vec<popup::Item> = super::pickers::levels_offered(ui)
        .into_iter()
        .map(|(l, name)| popup::entry(&name, go(Again::Thinking(l.clone()))).radio(l == now).into())
        .collect();
    let changed = ui.items.with_untracked(|l| turn_changed_files(l, id));
    let mut items: Vec<popup::Item> = vec![
        popup::entry("Answer Again", go(Again::Same)).into(),
        popup::entry("Shorter", go(Again::Shorter)).into(),
        popup::entry("Longer", go(Again::Longer)).into(),
        popup::line(),
    ];
    if !models.is_empty() {
        items.push(popup::submenu("With Another Model", models).into());
    }
    items.push(popup::submenu("With Thinking", levels).into());
    items.push(popup::line());
    items.push(popup::entry("With the Files as They Were", go(Again::Files)).enabled(changed).into());
    popup::open(ui, popup::At::under(at), items);
}

/// Asks the session what going back to before question `q` would do; the dialog opens with its answer.
fn ask_rewind(ui: Ui, send: &Send, q: u64, words: String, quote: String) {
    let a = ui.state::<Actions>();
    let n = a.next.get_untracked();
    a.next.set(n + 1);
    let key = format!("rewind-{n}");
    a.asked.set(Some(Asked { key: key.clone(), q, words, quote }));
    send(json!({"type": "rewind_preview", "q": q, "key": key}));
}

/// "Rewind to here?" with what goes, and the choice of what goes back.
fn rewind_dialog(ui: Ui, send: Send, m: &Value, asked: Asked) {
    let choices = rewind_choices(m["checkpoint"] == true);
    let mut d = dialog::ask(&format!("{REWIND}?")).detail(&preview_detail(m)).kind(dialog::Kind::Warning);
    for (label, _) in &choices {
        d = d.button(label);
    }
    if changed_since(m) {
        d = d.checkbox("Put back the files changed since, too: those changes are lost", false);
    }
    let a = ui.state::<Actions>();
    d.open(ui, move |answer| {
        let Some((_, what)) = answer.button.and_then(|b| choices.get(b)) else {
            a.asked.set(None);
            return;
        };
        let mut m = json!({"type": "rewind", "q": asked.q, "what": what, "key": asked.key});
        if answer.checked {
            m["changed"] = json!("overwrite");
        }
        send(m);
    });
}

/// The editor in a request's place: its words in a box, the quote as a chip, Cancel and Send.
fn editor(ui: Ui, send: Send, q: u64) -> impl IntoView {
    let (a, t) = (ui.state::<Actions>(), ui.colors);
    let cancel = move || a.editing.set(None);
    let go = {
        let send = send.clone();
        Rc::new(move || {
            if ui.running.get_untracked() {
                busy_said(ui);
                return;
            }
            if let Some(m) = edit_message(q, &a.words.get_untracked(), &a.quote.get_untracked()) {
                a.editing.set(None);
                send(m);
            }
        })
    };
    let chip = h_stack((
        icon("quote", 14.0).style(move |s| s.color(t.get().icon).flex_shrink(0.0_f32)),
        label(move || a.quote.get().lines().next().unwrap_or("").chars().take(80).collect::<String>())
            .style(|s| s.font_size(12.0).text_ellipsis().min_width(0.0).flex_grow(1.0_f32)),
        widgets::action(t, "close", move || a.quote.set(String::new())),
    ))
    .style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .padding_left(6.0)
            .border(1.0)
            .border_radius(look::R_SM)
            .border_color(c.widget_border)
            .color(c.desc)
            .max_width_full()
            .apply_if(a.quote.with(String::is_empty), |s| s.hide())
    });
    let input = text_input(a.words);
    let input_id = input.id();
    exec_after(Duration::from_millis(0), move |_| input_id.request_focus());
    let enter = go.clone();
    let input = input
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            match &k.key.logical_key {
                Key::Named(NamedKey::Enter) if !k.modifiers.shift() => enter(),
                Key::Named(NamedKey::Escape) => cancel(),
                _ => {}
            }
            // No key goes on to the workbench's own while the words are edited.
            EventPropagation::Stop
        })
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .padding_horiz(8.0)
                .padding_vert(6.0)
                .font_size(13.0)
                .border(1.0)
                .border_radius(look::R_MD)
                .border_color(c.focus)
                .background(c.input_bg)
                .color(c.input_fg);
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        });
    let buttons = h_stack((
        label(|| "A new version of the question: what came after it goes.").style(move |s| {
            s.font_size(11.0).color(t.get().desc).flex_grow(1.0_f32).text_overflow(TextOverflow::Wrap).min_width(0.0)
        }),
        widgets::button(t, "Cancel", false, cancel),
        widgets::button(t, "Send", true, move || go()),
    ))
    .style(|s| s.gap(8.0).items_center().width_full());
    v_stack((chip, input, buttons))
        .style(move |s| {
            let c = t.get();
            s.gap(6.0)
                .width_full()
                .padding(8.0)
                .border_radius(look::R_LG)
                .background(c.chat_request)
                .cursor(CursorStyle::Text)
        })
        .on_event_stop(EventListener::PointerDown, |_| {})
}

/// The session's messages for the actions: the preview of a rewind asked from here, its end, and an again or a
/// rewind refused. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let a = ui.state::<Actions>();
    let key = m["key"].as_str().unwrap_or("");
    let mine = || a.asked.with_untracked(|w| w.as_ref().filter(|w| !key.is_empty() && w.key == key).cloned());
    match m["type"].as_str().unwrap_or("") {
        "rewind_preview" => {
            if let Some(asked) = mine() {
                rewind_dialog(ui, send.clone(), m, asked);
            }
        }
        "rewound" => {
            if let Some(asked) = mine() {
                a.asked.set(None);
                if m["chat"] == true {
                    if ui.draft.with_untracked(|d| d.trim().is_empty()) {
                        chat_bridge::put_in_box(ui, &asked.words);
                    }
                    if !asked.quote.is_empty() {
                        chat_bridge::came_back(ui, &json!({"quote": asked.quote}));
                    }
                    chat_bridge::focus(ui);
                    toast::info(ui, "Rewound: the question is back in the box, to send again or change.");
                } else {
                    toast::info(ui, "Rewound: the chat says which files were put back.");
                }
            }
        }
        "refused" if matches!(m["of"].as_str(), Some("again" | "rewind")) => {
            a.asked.set(None);
            toast::warning(ui, m["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or(BUSY));
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_going_from_one_action_of_an_answer_to_the_next_keep_its_footer_drawn() {
        let ui = Ui::new();
        let a = ui.state::<Actions>();
        let (copy, thumb, info, other) = (ViewId::new(), ViewId::new(), ViewId::new(), ViewId::new());
        keys_gained(a, 5, copy);
        assert!(seen(ui, 5));
        // Floem's order: the view that takes the keys is told first, then the one that lost them.
        keys_gained(a, 5, thumb);
        keys_lost(a, copy);
        assert!(seen(ui, 5), "copy to the thumb: still drawn");
        keys_gained(a, 5, info);
        keys_lost(a, thumb);
        assert!(seen(ui, 5), "the thumb to info: still drawn");
        // To another item's action: this one's goes, that one's is drawn.
        keys_gained(a, 9, other);
        keys_lost(a, info);
        assert!(!seen(ui, 5) && seen(ui, 9));
        // Out of the thread (the chat box): none.
        keys_lost(a, other);
        assert!(!seen(ui, 9));
    }

    #[test]
    fn any_step_of_an_answer_lights_the_footer_under_its_turns_last_step() {
        let ui = Ui::new();
        let step = || Item { id: ui.id(), kind: Kind::assistant(ui.scope) };
        let ask = |text: &str| Item { id: ui.id(), kind: Kind::User(Question::of(text)) };
        let l = vec![ask("go"), step(), step(), step(), ask("more"), step(), step()];
        let id = |n: usize| l[n].id;
        for n in 1..=3 {
            assert_eq!(foot_of(&l, id(n)), Some(id(3)), "step {n} of the first turn");
        }
        assert_eq!(foot_of(&l, id(5)), Some(id(6)));
        assert_eq!(foot_of(&l, id(6)), Some(id(6)));
        assert_eq!(foot_of(&l, id(0)), None, "a request lights no footer");
        assert_eq!(foot_of(&l, 12345), None);
        // The pointer over the first step: the turn's last step's footer is drawn, the request's row is not.
        let a = ui.state::<Actions>();
        a.hovered.set(Some(id(1)));
        a.foot.set(foot_of(&l, id(1)));
        assert!(seen(ui, id(3)) && seen(ui, id(1)) && !seen(ui, id(6)) && !seen(ui, id(0)));
    }

    #[test]
    fn each_way_of_answering_again_says_so_to_the_session() {
        assert_eq!(again_message(3, &Again::Same), json!({"type": "again", "q": 3, "files": false}));
        assert_eq!(again_message(3, &Again::Shorter)["length"], "shorter");
        assert_eq!(again_message(3, &Again::Longer)["length"], "longer");
        assert_eq!(again_message(3, &Again::Model("big".into()))["model"], "big");
        assert_eq!(again_message(3, &Again::Thinking("high".into()))["thinking"], "high");
        assert_eq!(again_message(3, &Again::Files)["files"], true);
        assert_eq!(
            edit_message(2, "  new words ", ""),
            Some(json!({"type": "again", "q": 2, "text": "new words", "quote": "", "files": true}))
        );
        assert_eq!(edit_message(2, "  ", "the part"), None);
    }

    #[test]
    fn the_code_can_be_put_back_only_when_its_files_were_kept() {
        let whats = |c| rewind_choices(c).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        assert_eq!(whats(true), ["both", "chat", "code"]);
        assert_eq!(whats(false), ["chat"]);
    }

    #[test]
    fn the_rewind_says_what_goes_and_what_the_files_become() {
        let m = json!({"messages": 4, "checkpoint": true, "lost": [],
            "files": [{"path": "src/a.rs", "removed": false}, {"path": "new.rs", "removed": true}]});
        let d = preview_detail(&m);
        assert!(d.starts_with("4 messages go: this question and all after it.\n"), "{d}");
        assert!(d.contains("2 files would change: src/a.rs (put back), new.rs (removed)."), "{d}");
        assert!(d.ends_with("What commands changed is not put back."));
        assert!(!changed_since(&m) && !d.contains("Changed since"), "{d}");
        let m =
            json!({"messages": 4, "checkpoint": true, "files": [{"path": "a.rs", "removed": false, "changed": true}]});
        assert!(changed_since(&m) && preview_detail(&m).contains("by you or a command: a.rs."));
        assert!(!preview_detail(&m).contains("would change"), "one that stays is not said to be put back too");
        let d = preview_detail(&json!({"messages": 1, "checkpoint": false, "files": [], "lost": ["big.bin"]}));
        assert!(d.contains("1 message goes") && d.contains("cannot be put back") && d.contains("big.bin"), "{d}");
        assert!(
            preview_detail(&json!({"messages": 2, "checkpoint": true, "files": []})).contains("No file would change")
        );
    }

    #[test]
    fn a_turn_changed_files_when_an_edit_of_its_answer_did() {
        let ui = Ui::new();
        let kind = Kind::assistant(ui.scope);
        let Kind::Assistant(answer) = kind.clone() else { unreachable!() };
        let items = vec![
            Item { id: 1, kind: Kind::User(Question::of("first")) },
            Item { id: 2, kind },
            Item { id: 3, kind: Kind::User(Question::of("second")) },
        ];
        assert!(!turn_changed_files(&items, 1));
        answer.tools.update(|t| {
            t.push(crate::model::Tool { ok: true, diff: Some(Rc::new(Default::default())), ..Default::default() })
        });
        assert!(turn_changed_files(&items, 1));
        assert!(!turn_changed_files(&items, 3), "the next turn changed none");
    }
}
