//! The queue over the box: the messages that wait until the work is over, each then a turn of its own, in their order.
//! And which way a message goes that is sent while an answer is written: into this run, which reads it at its next
//! step (`queue.rs` draws it waiting in the thread), or into this queue (the setting `chat.whileWorking` says which way
//! Enter takes; Ctrl+Enter, Cmd+Enter on macOS, the other).
//!
//! The session has one queue and every window shows it (`queue{items, says, held?}`, the items with `after`; `state`
//! brings them to a window that comes late). A line says how it stands ("Held, as you stopped the answer: continue, or
//! clear."); each message can be changed in place, moved, sent into this run now, or removed. The list is a few lines
//! high at most and scrolls; its header folds it.

use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::control;
use crate::ext::State;
use crate::icons::icon;
use crate::model::Question;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{bold, look};

/// What each way is called, on its button and in its tooltip.
pub const INTO: &str = "Send into this run";
pub const QUEUE: &str = "Queue";

/// The key that sends the way Enter does not.
pub const OTHER_KEY: &str = if cfg!(target_os = "macos") { "Cmd+Enter" } else { "Ctrl+Enter" };

/// The list's height at most: four messages, and a part of the next so that it is seen to scroll.
const TALLEST: f64 = 118.0;

/// Which mode a message of the queue runs in, and why (the header's tooltip).
const RUNS_WITH: &str = "Each runs as a turn of its own, with the mode, the model and the project in force when its \
                         turn begins: what you chose last holds, so a queued message never brings a freer mode back.";

/// A message of the queue.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: u64,
    question: Question,
    /// Its turn had begun when Code Arena ended.
    again: bool,
    /// Code Arena was started again since: what was attached is to be attached anew.
    files_gone: bool,
}

impl Row {
    fn of(v: &Value) -> Option<Row> {
        (v["after"] == true).then(|| Row {
            id: v["id"].as_u64().unwrap_or(0),
            question: Question::from_json(v),
            again: v["again"] == true,
            files_gone: v["files_gone"] == true,
        })
    }

    /// What is said of it after its words (empty: nothing).
    fn notes(&self) -> String {
        let mut all: Vec<String> = Vec::new();
        if !self.question.quote.is_empty() {
            all.push("a quote".into());
        }
        match self.question.files.len() {
            0 => {}
            1 => all.push("1 file".into()),
            n => all.push(format!("{n} files")),
        }
        match self.question.attachments.len() {
            _ if self.files_gone => all.push("attach its files again".into()),
            0 => {}
            1 => all.push("1 attachment".into()),
            n => all.push(format!("{n} attachments")),
        }
        if self.again {
            all.push("was begun before".into());
        }
        all.join(" · ")
    }
}

/// The queue as the session said it last, and what the person does with its list.
#[derive(Clone, Copy)]
pub(super) struct Bar {
    rows: RwSignal<Rc<Vec<Row>>>,
    says: RwSignal<String>,
    held: RwSignal<bool>,
    /// Plain Enter queues while an answer is written (`chat.whileWorking`).
    pub enter_queues: RwSignal<bool>,
    /// The program has a queue: it said which way Enter takes. One from before 2.13, on another machine, says none.
    pub knows: RwSignal<bool>,
    folded: RwSignal<bool>,
    editing: RwSignal<Option<u64>>,
    draft: RwSignal<String>,
    /// The message that could not be changed or moved, and why.
    failed: RwSignal<Option<(u64, String)>>,
}

impl State for Bar {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Bar {
            rows: s.create_rw_signal(Rc::default()),
            says: s.create_rw_signal(String::new()),
            held: s.create_rw_signal(false),
            enter_queues: s.create_rw_signal(false),
            knows: s.create_rw_signal(false),
            folded: s.create_rw_signal(false),
            editing: s.create_rw_signal(None),
            draft: s.create_rw_signal(String::new()),
            failed: s.create_rw_signal(None),
        }
    }
}

/// Which way a message sent now goes, for its `when`; none: nothing runs, it is sent as ever. `other`: not the way
/// the setting says. With nothing running the other way is behind what the queue holds, if it holds anything.
pub(super) fn when(ui: Ui, other: bool) -> Option<&'static str> {
    let bar = ui.state::<Bar>();
    if !bar.knows.get_untracked() {
        return None;
    }
    if ui.running.get_untracked() {
        return Some(if bar.enter_queues.get_untracked() != other { "after" } else { "now" });
    }
    (other && bar.rows.with_untracked(|r| !r.is_empty())).then_some("after")
}

/// Whether plain Enter queues while an answer is written.
pub(super) fn enter_queues(ui: Ui) -> bool {
    ui.state::<Bar>().enter_queues.get_untracked()
}

/// What the empty box says while an answer is written: the two ways, each with its key.
pub(super) fn ask_meanwhile(enter_queues: bool) -> String {
    if enter_queues {
        format!("Enter: queue · {OTHER_KEY}: into this run")
    } else {
        format!("Enter: into this run · {OTHER_KEY}: queue")
    }
}

/// The words of the messages in the queue, the last one first, for ↑ in the box.
pub(super) fn words(ui: Ui) -> Vec<String> {
    let rows = ui.state::<Bar>().rows.get_untracked();
    rows.iter().rev().map(|r| r.question.text.clone()).collect()
}

/// What waits, as the session says it (`queue`, or `state`), taken in. The items that were in the queue and now wait
/// for the running answer are given back: the thread shows those.
pub(super) fn waiting(ui: Ui, items: &[Value], stands: &Value) -> Vec<Value> {
    let bar = ui.state::<Bar>();
    let rows: Vec<Row> = items.iter().filter_map(Row::of).collect();
    let was = bar.rows.get_untracked();
    let into_run = items
        .iter()
        .filter(|i| i["after"] != true && was.iter().any(|w| Some(w.id) == i["id"].as_u64()))
        .cloned()
        .collect();
    if let Some(id) = bar.editing.get_untracked()
        && !rows.iter().any(|r| r.id == id)
    {
        let changed = was.iter().find(|r| r.id == id).is_some_and(|r| r.question.text != bar.draft.get_untracked());
        bar.editing.set(None);
        if changed {
            crate::widgets::toast::info(ui, "The message was sent or removed before your change to it was kept.");
        }
    }
    if bar.failed.with_untracked(|f| f.as_ref().is_some_and(|(id, _)| !rows.iter().any(|r| r.id == *id))) {
        bar.failed.set(None);
    }
    // Set only when it changed: the bar is laid out again on every set.
    let says = stands["says"].as_str().unwrap_or("");
    if bar.says.with_untracked(|s| s != says) {
        bar.says.set(says.to_string());
    }
    let held = stands["held"].is_string();
    if bar.held.get_untracked() != held {
        bar.held.set(held);
    }
    if *was != rows {
        bar.rows.set(Rc::new(rows));
    }
    into_run
}

/// The session's word on which way Enter takes (`state` and `status` have it).
pub(super) fn setting(ui: Ui, m: &Value) {
    let knows = ui.state::<Bar>().knows;
    let has = m["while_working"].is_string() || m["type"] != "state" && knows.get_untracked();
    if knows.get_untracked() != has {
        knows.set(has);
    }
    if let Some(way) = m["while_working"].as_str() {
        let (bar, queues) = (ui.state::<Bar>(), way == "queue");
        if bar.enter_queues.get_untracked() != queues {
            bar.enter_queues.set(queues);
        }
    }
}

/// A message of the queue that could not be changed, and why. False: it is none of the queue's.
pub(super) fn not_changed(ui: Ui, id: Option<u64>, why: &str) -> bool {
    let bar = ui.state::<Bar>();
    let Some(id) = id.filter(|id| bar.rows.with_untracked(|r| r.iter().any(|r| r.id == *id))) else { return false };
    bar.failed.set(Some((id, why.to_string())));
    true
}

/// Before which message one is put to move it a place up or down (none: last); none at all at the list's end.
fn moved(rows: &[Row], id: u64, up: bool) -> Option<Option<u64>> {
    let at = rows.iter().position(|r| r.id == id)?;
    if up {
        Some(Some(rows.get(at.checked_sub(1)?)?.id))
    } else {
        rows.get(at + 1).map(|_| rows.get(at + 2).map(|r| r.id))
    }
}

/// What it adds to the window's registries, once at start: its bar over the input.
pub(super) fn register() {
    super::slots::add(super::slots::Slot::Bars, "queue", 50, |ui, send| view(ui, send).into_any());
}

fn view(ui: Ui, send: Send) -> impl IntoView {
    let (t, bar) = (ui.colors, ui.state::<Bar>());
    let folded = create_memo(move |_| bar.folded.get());
    let chevron = dyn_container(
        move || folded.get(),
        |f| icon(if f { "chevron-right" } else { "chevron-down" }, 14.0).into_any(),
    );
    let name = h_stack((
        chevron,
        label(|| QUEUE).style(move |s| bold(s).font_size(12.0).flex_shrink(0.0_f32)),
        label(move || bar.rows.with(|r| format!("· {}", count(r.len()))))
            .style(move |s| s.font_size(12.0).color(t.get().desc).min_width(0.0).text_ellipsis()),
    ));
    let name = control(t, name, move || bar.folded.update(|f| *f = !*f)).style(|s| s.gap(5.0).items_center());
    let name = tooltip(name, || label(|| RUNS_WITH).style(|s| s.max_width(320.0).text_overflow(TextOverflow::Wrap)))
        .style(|s| s.min_width(0.0));
    let (go, clear) = (send.clone(), send.clone());
    let go_on = control(t, label(move || if bar.held.get() { "Continue" } else { "Hold" }), move || {
        let what = if bar.held.get_untracked() { "queue_continue" } else { "queue_hold" };
        go(json!({"type": what}));
    })
    .style(move |s| {
        let c = t.get();
        let (bg, fg, hover) = if bar.held.get() {
            (c.button_bg, c.button_fg, c.button_hover)
        } else {
            (c.button2_bg, c.button2_fg, c.button2_hover)
        };
        s.padding_horiz(8.0)
            .padding_vert(1.0)
            .border_radius(look::R_SM)
            .font_size(12.0)
            .flex_shrink(0.0_f32)
            .background(bg)
            .color(fg)
            .selectable(false)
            .hover(|s| s.background(hover))
    });
    let go_on =
        tooltip(go_on, move || {
            label(move || {
                if bar.held.get() { "The queue goes on" } else { "Nothing of the queue starts until you continue it" }
            })
        });
    let clear = control(t, label(|| "Clear all"), move || clear(json!({"type": "queue_clear", "only": "after"})))
        .style(move |s| {
            let c = t.get();
            s.font_size(12.0).flex_shrink(0.0_f32).color(c.link).selectable(false)
        });
    let head = h_stack((name, empty().style(|s| s.flex_grow(1.0_f32).min_width(4.0)), go_on, clear))
        .style(|s| s.gap(8.0).items_center().width_full().min_width(0.0));
    let says = label(move || bar.says.get()).style(move |s| {
        s.font_size(11.0)
            .color(t.get().desc)
            .width_full()
            .min_width(0.0)
            .margin_top(2.0)
            .line_height(1.3)
            .text_overflow(TextOverflow::Wrap)
    });
    let rows = dyn_container(
        move || folded.get(),
        move |f| {
            if f {
                return empty().into_any();
            }
            let send = send.clone();
            let list = dyn_stack(
                move || bar.rows.get().iter().cloned().collect::<Vec<_>>(),
                // One moved keeps its view; one whose words changed is drawn again.
                |r: &Row| (r.id, r.question.text.clone(), r.notes()),
                move |r| row(ui, bar, send.clone(), r),
            )
            // Room at the right for the bar it scrolls by, which else lies over the last button.
            .style(|s| s.flex_col().width_full().min_width(0.0).padding_right(10.0));
            scroll(list).style(|s| s.width_full().margin_top(3.0).max_height(TALLEST)).into_any()
        },
    );
    v_stack((head, says, rows)).style(move |s| {
        let none = bar.rows.with(|r| r.is_empty());
        super::bar(t, s).width_full().min_width(0.0).apply_if(none, |s| s.hide())
    })
}

/// "1 message", "3 messages".
fn count(n: usize) -> String {
    format!("{n} message{}", if n == 1 { "" } else { "s" })
}

/// A message of the queue: its place, its words on one line (all of them in the tooltip), what goes with it, and what
/// can be done with it.
fn row(ui: Ui, bar: Bar, send: Send, r: Row) -> impl IntoView {
    let (t, id) = (ui.colors, r.id);
    let editing = create_memo(move |_| bar.editing.get() == Some(id));
    let place = create_memo(move |_| bar.rows.with(|l| l.iter().position(|r| r.id == id).unwrap_or(0) + 1));
    let count = create_memo(move |_| bar.rows.with(|l| l.len()));
    let running = create_memo(move |_| ui.running.get());
    let tool =
        move |name: &'static str, tip: Rc<dyn Fn() -> &'static str>, lit: Rc<dyn Fn() -> bool>, run: Box<dyn Fn()>| {
            let on = lit.clone();
            let button = control(t, icon(name, look::ICON), move || {
                if on() {
                    run();
                }
            })
            .style(move |s| {
                let c = t.get();
                let s = s.width(look::H_SM).height(look::H_SM).items_center().justify_center().color(c.icon);
                if lit() {
                    s.hover(|s| s.background(c.toolbar_hover))
                } else {
                    // Mixed with what is behind it, as one of the renderers draws no clear glyph.
                    s.color(crate::widgets::mix(c.icon, c.widget, 0.7)).cursor(CursorStyle::Default)
                }
            });
            tooltip(button, move || {
                let tip = tip.clone();
                label(move || tip())
            })
        };
    let always: Rc<dyn Fn() -> bool> = Rc::new(|| true);
    let say = |words: &'static str| -> Rc<dyn Fn() -> &'static str> { Rc::new(move || words) };
    let shift = {
        let send = send.clone();
        move |up: bool| {
            if let Some(before) = bar.rows.with_untracked(|l| moved(l, id, up)) {
                send(json!({"type": "queue_move", "id": id, "before": before}));
            }
        }
    };
    let (up, down) = (shift.clone(), shift);
    let (now, take) = (send.clone(), send.clone());
    let words = r.question.text.clone();
    let tools = h_stack((
        tool("chevron-up", say("Move up"), Rc::new(move || place.get() > 1), Box::new(move || up(true))),
        tool(
            "chevron-down",
            say("Move down"),
            Rc::new(move || place.get() < count.get()),
            Box::new(move || down(false)),
        ),
        tool(
            "play",
            Rc::new(move || if running.get() { "Send into this run now" } else { "Run this one now" }),
            always.clone(),
            Box::new(move || now(json!({"type": "queue_now", "id": id}))),
        ),
        tool(
            "edit",
            say("Change"),
            always.clone(),
            Box::new(move || {
                bar.failed.set(None);
                bar.draft.set(words.clone());
                bar.editing.set(Some(id));
            }),
        ),
        tool("close", say("Remove"), always, Box::new(move || take(json!({"type": "queue_cancel", "id": id})))),
    ))
    .style(move |s| s.flex_shrink(0.0_f32).apply_if(editing.get(), |s| s.hide()));
    let shown = {
        let words = r.question.text.clone();
        dyn_container(
            move || editing.get(),
            move |on| -> AnyView {
                if on {
                    return super::queue::field(ui, send.clone(), bar.editing, bar.draft, id, Some(id)).into_any();
                }
                let (line, whole) = (one_line(&words), tip_of(&words));
                let rtl = crate::bidi::rtl(&line);
                let line = label(move || line.clone()).style(move |s| {
                    crate::bidi::stand(s.font_size(12.0).width_full().min_width(0.0).text_ellipsis(), rtl)
                });
                tooltip(line, move || {
                    let whole = whole.clone();
                    label(move || whole.clone()).style(|s| s.max_width(420.0).text_overflow(TextOverflow::Wrap))
                })
                .style(|s| s.width_full().min_width(0.0))
                .into_any()
            },
        )
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0))
    };
    let (notes, gone) = (r.notes(), r.files_gone);
    let none = notes.is_empty();
    let notes = label(move || notes.clone()).style(move |s| {
        let c = t.get();
        s.font_size(11.0)
            .color(if gone { c.notify_warning } else { c.desc })
            .min_width(0.0)
            .max_width_pct(40.0)
            .text_ellipsis()
            .apply_if(none, |s| s.hide())
    });
    let line = h_stack((
        container(label(move || place.get().to_string()))
            .style(move |s| s.width(16.0).justify_end().flex_shrink(0.0_f32).font_size(11.0).color(t.get().desc)),
        shown,
        notes,
        tools,
    ))
    .style(|s| s.gap(6.0).items_center().width_full().min_width(0.0).min_height(24.0));
    let why = create_memo(move |_| bar.failed.get().filter(|(f, _)| *f == id).map(|(_, why)| why));
    let error = label(move || why.get().unwrap_or_default()).style(move |s| {
        s.font_size(11.0)
            .margin_left(22.0)
            .color(t.get().error)
            .min_width(0.0)
            .text_overflow(TextOverflow::Wrap)
            .apply_if(why.with(Option::is_none), |s| s.hide())
    });
    v_stack((line, error)).style(|s| s.width_full().min_width(0.0))
}

/// The most of a message its tooltip shows, in letters: a long one is not laid out whole for a pointer that passes.
const TIP_MOST: usize = 600;

/// A message's words for its tooltip: all of them, or their beginning and how much more there is.
fn tip_of(text: &str) -> String {
    match text.char_indices().nth(TIP_MOST) {
        None => text.to_string(),
        Some((at, _)) => format!("{}… ({} more letters)", &text[..at], text[at..].chars().count()),
    }
}

/// A message's words on one line: its lines joined, no longer than a line can show.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        if line.len() > 400 {
            break;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage() -> (Ui, Send, Rc<std::cell::RefCell<Vec<Value>>>) {
        let said = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = said.clone();
        (Ui::new(), Rc::new(move |m| to.borrow_mut().push(m)), said)
    }

    fn item(id: u64, text: &str) -> Value {
        json!({"id": id, "text": text, "later": true, "after": true})
    }

    fn in_thread(ui: Ui) -> Vec<String> {
        ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match &i.kind {
                    crate::model::Kind::User(q) => Some(format!("user {}", q.text)),
                    crate::model::Kind::Queued { question, .. } => Some(format!("waits {}", question.text)),
                    _ => None,
                })
                .collect()
        })
    }

    #[test]
    fn a_message_for_after_the_work_is_in_the_list_and_not_in_the_thread_until_its_turn_begins() {
        let (ui, send, _) = stage();
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "first", "q": 1}));
        take(json!({"type": "queued", "id": 1, "text": "into it"}));
        take(json!({"type": "queued", "id": 2, "text": "then this", "later": true, "after": true}));
        let steered = json!({"id": 1, "text": "into it", "later": false});
        let says = "They run one after the other when this answer is over.";
        take(
            json!({"type": "queue", "id": 2, "says": says, "items": [steered, item(2, "then this"), item(3, "last")]}),
        );
        assert_eq!(in_thread(ui), ["user first", "waits into it"]);
        assert_eq!(words(ui), ["last", "then this"]);
        let bar = ui.state::<Bar>();
        assert_eq!((bar.says.get_untracked().as_str(), bar.held.get_untracked()), (says, false));
        // Sent into this run after all: it waits in the thread now, like one sent that way at first.
        let now = json!({"id": 3, "text": "last", "later": false});
        take(json!({"type": "queue", "id": 3, "says": says, "items": [steered, now, item(2, "then this")]}));
        assert_eq!(in_thread(ui), ["user first", "waits into it", "waits last"]);
        assert_eq!(words(ui), ["then this"]);
        // Its turn: the question alone.
        take(json!({"type": "queue", "says": "", "items": []}));
        take(json!({"type": "user", "text": "then this", "q": 2, "late": true, "queued": [2]}));
        assert_eq!(in_thread(ui), ["user first", "user then this"]);
        assert!(words(ui).is_empty());
        // A window that comes late has it from the state, with why it is held; what the terminal is told in words is
        // not said twice.
        super::super::queue::register(ui, &send);
        let steered = json!({"id": 9, "text": "for this answer", "later": false});
        take(
            json!({"type": "state", "messages": [], "queued": [steered, item(4, "left over")], "while_working": "queue",
                    "queue": {"held": "left", "says": "Held: Code Arena ended before these were sent. Continue, or clear."}}),
        );
        assert_eq!(words(ui), ["left over"]);
        assert_eq!(in_thread(ui).last().map(String::as_str), Some("waits for this answer"));
        assert!(bar.held.get_untracked() && bar.enter_queues.get_untracked());
        let before = ui.items.with_untracked(|l| l.len());
        take(json!({"type": "notice", "of": "queued", "text": "1 message was queued"}));
        assert_eq!(ui.items.with_untracked(|l| l.len()), before);
    }

    #[test]
    fn a_message_goes_the_way_the_setting_says_and_with_the_other_key_the_other() {
        let (ui, send, _) = stage();
        assert_eq!((when(ui, false), when(ui, true)), (None, None), "nothing runs: as ever");
        setting(ui, &json!({"type": "state", "while_working": "steer"}));
        ui.running.set(true);
        assert_eq!((when(ui, false), when(ui, true)), (Some("now"), Some("after")));
        ui.take(&json!({"type": "status", "while_working": "queue", "running": true}), &send);
        assert_eq!((when(ui, false), when(ui, true)), (Some("after"), Some("now")));
        // Nothing runs and the queue is held: Enter sends at once, the other key puts it behind the others.
        ui.running.set(false);
        ui.take(&json!({"type": "queue", "held": "stopped", "says": "", "items": [item(1, "a")]}), &send);
        assert_eq!((when(ui, false), when(ui, true)), (None, Some("after")));
        // About 340 px at the panel's default width, some 7 px a letter at the box's size.
        for queues in [false, true] {
            assert!(ask_meanwhile(queues).chars().count() <= 45, "{}", ask_meanwhile(queues));
        }
        for name in ["chevron-up", "chevron-down", "play", "edit", "close", "list-ordered"] {
            assert!(crate::icons::known(name), "{name}");
        }
    }

    #[test]
    fn a_long_messages_tooltip_shows_its_beginning_and_says_how_much_more_there_is() {
        assert_eq!(tip_of("short"), "short");
        let exact = "ب".repeat(TIP_MOST);
        assert_eq!(tip_of(&exact), exact, "not cut inside a letter, and not when it fits");
        let tip = tip_of(&format!("{exact}{}", "x".repeat(100_000)));
        assert!(tip.starts_with(&exact) && tip.ends_with("… (100000 more letters)"), "{}", &tip[tip.len() - 40..]);
    }

    #[test]
    fn a_message_is_moved_by_naming_the_one_it_goes_before() {
        let rows: Vec<Row> = [1, 2, 3].iter().filter_map(|n| Row::of(&item(*n, "x"))).collect();
        assert_eq!(moved(&rows, 1, true), None);
        assert_eq!(moved(&rows, 1, false), Some(Some(3)));
        assert_eq!(moved(&rows, 2, true), Some(Some(1)));
        assert_eq!(moved(&rows, 2, false), Some(None), "last");
        assert_eq!(moved(&rows, 3, false), None);
        assert_eq!(moved(&rows, 9, true), None);
    }

    #[test]
    fn what_goes_with_a_message_is_said_and_what_could_not_be_done_stands_under_it() {
        let (ui, send, said) = stage();
        let mut with = item(1, "look\nat  this");
        with["quote"] = json!("a part");
        with["attachments"] = json!([{"id": "a", "name": "a.png"}]);
        let mut r = Row::of(&with).expect("of the queue");
        assert_eq!(r.notes(), "a quote · 1 attachment");
        (r.files_gone, r.again) = (true, true);
        assert_eq!(r.notes(), "a quote · attach its files again · was begun before");
        assert_eq!(one_line(&r.question.text), "look at this");
        ui.take(&json!({"type": "queue", "says": "", "items": [with]}), &send);
        ui.take(&json!({"type": "queue_error", "id": 1, "reason": "A command cannot go into this run."}), &send);
        let bar = ui.state::<Bar>();
        assert_eq!(bar.failed.get_untracked(), Some((1, "A command cannot go into this run.".into())));
        // Gone from the queue while it is being changed: the change is left, and so is what was said of it.
        bar.editing.set(Some(1));
        bar.draft.set("look at that".into());
        ui.take(&json!({"type": "queue", "says": "", "items": []}), &send);
        assert_eq!((bar.editing.get_untracked(), bar.failed.get_untracked()), (None, None));
        assert!(said.borrow().iter().all(|m| m["type"] != "queue_edit"));
        assert_eq!((count(1), count(3)), ("1 message".to_string(), "3 messages".to_string()));
    }

    #[test]
    fn the_bar_is_built_with_messages_in_it() {
        crate::icons::load();
        let (ui, send, _) = stage();
        ui.take(
            &json!({"type": "queue", "held": "person", "says": "Held", "items": [item(1, "a"), item(2, "سلام")]}),
            &send,
        );
        let _ = view(ui, send);
        ui.state::<Bar>().editing.set(Some(2));
        ui.state::<Bar>().folded.set(true);
    }
}
