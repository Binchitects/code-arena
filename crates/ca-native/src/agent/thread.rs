//! The thread: the requests, the answers, the notices and the agent's questions, one after the other.
//!
//! It follows new content only while it is read at its end (within [`NEAR_END`] px of the bottom); scrolled up, it
//! stays where it is and 'Jump to the latest' takes it back down. Its top offers 'Show earlier (N more turns)' while
//! the session has turns before those drawn: each press asks the session for the 30 turns before
//! (`older{before_turn}`) and puts them above, the place read kept. A long session keeps views for its last turns
//! only: while the thread is read at its end, the turns before those that weigh [`DRAWN_MOST`] together stay in the
//! thread (Copy All has them) but are not drawn, and 'Show earlier' draws them again before it asks the session for
//! more. Under the last item, while a turn runs:
//! 'Working…' until the answer begins, a blinking block while it is written, 'Waiting for the model…' between its
//! steps. What Code Arena says during a turn (a retry, a wait) is a warning line atop the answer; a failed turn's
//! reason is the last line of the thread (`answer.rs`).
//!
//! A face that comes while a turn runs is sent the thread before the turn (`state{running: true}`) and then every
//! message of the turn so far again (`replay: true`): they are taken as they came, so it sees the turn from its start.

use floem::kurbo::{Point, Rect};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, Position, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, h_stack, label, scroll, stack, v_stack};
use floem::{IntoView, View as _};
use serde_json::{Value, json};

use crate::icons::icon;
use crate::model::{Item, Kind};
use crate::state::{Send, Ui};
use crate::widgets::popup;

/// How near the bottom (px) the thread is still read at its end, and so follows what comes.
pub const NEAR_END: f64 = 80.0;

/// The space between the thread's rows.
const GAP: f64 = 16.0;

/// Where the running turn stands, for the line under the thread.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// No turn runs.
    Idle,
    /// The turn began and nothing of the answer came yet.
    Working,
    /// Its words are being written.
    Writing,
    /// A call runs or waits for the person: its card says so, the line nothing.
    Calling,
    /// A step ended (its calls ran): the model is asked again.
    Waiting,
}

/// The thread's own state: where it is scrolled, what it holds before what is drawn, how the turn stands.
#[derive(Clone, Copy)]
struct Follow {
    /// Read at its end as last scrolled: what comes is followed.
    stick: RwSignal<bool>,
    /// The viewport's top and height, and the content's height.
    top: RwSignal<f64>,
    seen: RwSignal<f64>,
    content: RwSignal<f64>,
    /// Where to scroll, told by a new count each time.
    to: RwSignal<(u64, f64)>,
    /// The content's height before earlier turns were put above: the place is kept by what they add.
    above: RwSignal<Option<f64>>,
    /// The turns before those drawn, the first one drawn, and the page asked for (by its `before_turn`).
    earlier: RwSignal<i64>,
    first_turn: RwSignal<i64>,
    asked: RwSignal<Option<i64>>,
    /// The first item drawn, by its id (none: all of them). The items before it are kept, not drawn.
    from: RwSignal<Option<u64>>,
    /// Turns above were let go while the thread was read at its end: until it is laid out without them, the
    /// viewport held at the old end is not the person scrolling, and it goes to the new end.
    trimming: RwSignal<bool>,
    /// The thread was just made again (`state`): until it is trimmed, only its last turns are drawn, so the turns
    /// before them are never built.
    made: RwSignal<bool>,
    phase: RwSignal<Phase>,
    /// The block's blink and the dots' count, and whether their timer runs.
    tick: RwSignal<u32>,
    ticking: RwSignal<bool>,
}

impl crate::ext::State for Follow {
    fn new(ui: Ui) -> Follow {
        let s = ui.scope;
        Follow {
            stick: s.create_rw_signal(true),
            top: s.create_rw_signal(0.0),
            seen: s.create_rw_signal(0.0),
            content: s.create_rw_signal(0.0),
            to: s.create_rw_signal((0, 0.0)),
            above: s.create_rw_signal(None),
            earlier: s.create_rw_signal(0),
            first_turn: s.create_rw_signal(1),
            asked: s.create_rw_signal(None),
            from: s.create_rw_signal(None),
            trimming: s.create_rw_signal(false),
            made: s.create_rw_signal(false),
            phase: s.create_rw_signal(Phase::Idle),
            tick: s.create_rw_signal(0),
            ticking: s.create_rw_signal(false),
        }
    }
}

/// Sets a signal only when it changes (what reads it is not told of an equal value).
fn change<T: PartialEq + Clone + 'static>(s: RwSignal<T>, v: T) {
    if s.with_untracked(|old| *old != v) {
        s.set(v);
    }
}

/// Whether a viewport at `top`, `seen` high, over content `content` high, is read at its end.
pub fn near_end(top: f64, seen: f64, content: f64) -> bool {
    content - (top + seen) <= NEAR_END
}

/// Whether the thread still follows after its viewport changed. A viewport that only changed size (a bar shown over
/// the box, the window made smaller) keeps it. Moved up, it follows no more, however near the end: one wheel step up
/// while an answer streams is the person reading back, and the next piece must not pull them down again (only a top
/// held at the very end by the content shrinking under it is not a step up). Moved down, it follows again once
/// within [`NEAR_END`] of the end.
pub fn stays(stick: bool, old_top: f64, top: f64, seen: f64, content: f64) -> bool {
    if (top - old_top).abs() < 0.5 {
        stick || near_end(top, seen, content)
    } else if top < old_top {
        stick && content - (top + seen) <= 1.0
    } else {
        near_end(top, seen, content)
    }
}

/// Where the viewport goes when the content's height changes from `old` to `new`: kept by what was put above
/// (`above`: the height before), to the end when it is read there, else nowhere.
pub fn scrolled(top: f64, stick: bool, above: Option<f64>, new: f64) -> Option<f64> {
    match above {
        Some(before) => Some(top + (new - before)),
        None if stick => Some(new),
        None => None,
    }
}

/// How much the turns drawn weigh at most (in [`weight`]'s bytes): a turn's views take a few thousand times its words'
/// bytes, so this is some 200 MB of views at most, besides the last turn, which is always drawn.
pub const DRAWN_MOST: usize = 48 * 1024;

/// What an item weighs besides its words (its box, its bar, its footer), and each call's card besides its output.
const PER_ITEM: usize = 512;
const PER_CALL: usize = 1024;

/// What an item's views weigh, as the bytes of the words drawn in it.
pub fn weight(i: &Item) -> usize {
    PER_ITEM
        + match &i.kind {
            Kind::User(q) | Kind::Queued { question: q, .. } => q.text.len(),
            Kind::Assistant(a) => {
                let calls =
                    a.tools.with_untracked(|t| t.iter().map(|t| PER_CALL + t.text.len().min(4096)).sum::<usize>());
                a.text.with_untracked(String::len) + a.reasoning.with_untracked(String::len) + calls
            }
            Kind::Notice(t) | Kind::Error(t) => t.len(),
            _ => 0,
        }
}

/// Where the thread's turns begin before `end`: at its first item, and at each request.
fn starts(items: &[Item], end: usize) -> Vec<usize> {
    items[..end]
        .iter()
        .enumerate()
        .filter(|(n, i)| *n == 0 || matches!(i.kind, Kind::User(_)))
        .map(|(n, _)| n)
        .collect()
}

/// The first of the last whole turns before `end` that weigh at most `most` together (one turn at least).
fn last_turns(items: &[Item], end: usize, most: usize) -> usize {
    let (mut first, mut sum) = (end, 0);
    let starts = starts(items, end);
    for (k, &s) in starts.iter().enumerate().rev() {
        let w: usize = items[s..starts.get(k + 1).copied().unwrap_or(end)].iter().map(weight).sum();
        if first < end && sum + w > most {
            break;
        }
        (first, sum) = (s, sum + w);
    }
    first
}

/// Where the items drawn begin: at the one `from` names (none, or gone: at the first).
pub fn drawn_at(items: &[Item], from: Option<u64>) -> usize {
    from.and_then(|id| items.iter().position(|i| i.id == id)).unwrap_or(0)
}

/// Where the items drawn begin once the thread is trimmed: its last turns that weigh `most` (never before `at`,
/// where they begin now: what is not drawn stays so until asked for).
pub fn trimmed(items: &[Item], at: usize, most: usize) -> usize {
    last_turns(items, items.len(), most).max(at)
}

/// Where the items drawn begin once 'Show earlier' is pressed over turns kept: the turns before `at` that weigh
/// `most` drawn too.
pub fn revealed(items: &[Item], at: usize, most: usize) -> usize {
    last_turns(items, at, most)
}

/// The turns kept before `at`, not drawn.
pub fn kept_turns(items: &[Item], at: usize) -> i64 {
    starts(items, at).len() as i64
}

/// What names the `at`-th item as the first drawn.
fn from_at(items: &[Item], at: usize) -> Option<u64> {
    items.get(at).filter(|_| at > 0).map(|i| i.id)
}

/// Where the items drawn begin; in a thread just made again, at its last turns already.
fn first_drawn(f: Follow, items: &[Item]) -> usize {
    let at = drawn_at(items, f.from.get_untracked());
    if f.made.get_untracked() { trimmed(items, at, DRAWN_MOST) } else { at }
}

/// While the thread is read at its end, only its last turns are drawn (a turn begun, ended, the thread made again).
fn trim(ui: Ui) {
    let f = ui.state::<Follow>();
    if !f.stick.get_untracked() || f.above.get_untracked().is_some() || f.asked.get_untracked().is_some() {
        return;
    }
    let (now, at) =
        ui.items.with_untracked(|l| (first_drawn(f, l), trimmed(l, drawn_at(l, f.from.get_untracked()), DRAWN_MOST)));
    let from = ui.items.with_untracked(|l| from_at(l, at));
    // Held at the old end only while views really go: a thread made again drew its last turns already, and is laid
    // out at no other height for being named so.
    if at > now {
        f.trimming.set(true);
    }
    change(f.from, from);
}

/// An item of the thread is drawn (an answer gone to for a quote): from its turn on, the place read kept.
pub(super) fn draw_item(ui: Ui, id: u64) {
    let f = ui.state::<Follow>();
    let from = ui.items.with_untracked(|l| {
        let n = l.iter().position(|i| i.id == id)?;
        (n < drawn_at(l, f.from.get_untracked())).then(|| from_at(l, starts(l, n + 1).last().copied().unwrap_or(0)))
    });
    if let Some(from) = from {
        f.above.set(Some(f.content.get_untracked()));
        change(f.from, from);
    }
}

/// The phase a message of the session leads to (none: it does not change it).
pub fn phase_of(m: &Value, now: Phase) -> Option<Phase> {
    Some(match m["type"].as_str()? {
        "turn_start" => Phase::Working,
        "turn_end" => Phase::Idle,
        "text" if now != Phase::Idle => Phase::Writing,
        // A call or a question card shows itself how it stands.
        "tool_start" | "tool_waiting" | "ask" if now != Phase::Idle => Phase::Calling,
        "step_end" if now != Phase::Idle => Phase::Waiting,
        _ => return None,
    })
}

/// 'Show earlier (N more turns)'.
pub fn earlier_words(n: i64) -> String {
    if n == 1 { "Show earlier (1 more turn)".into() } else { format!("Show earlier ({n} more turns)") }
}

impl Follow {
    fn scroll_to(self, y: f64) {
        let (n, _) = self.to.get_untracked();
        self.to.set((n + 1, y));
    }

    /// The content laid out `new` high: where the viewport goes (none: it stays). What was put above is laid out in
    /// more than one pass (its words wrap once their width is known): the place is kept from each, until the person
    /// scrolls or more is said.
    fn resized(self, new: f64) -> Option<f64> {
        if (new - self.content.get_untracked()).abs() < 0.5 {
            return None;
        }
        if self.trimming.get_untracked() {
            self.trimming.set(false);
            self.content.set(new);
            change(self.stick, true);
            return Some(new);
        }
        let above = self.above.get_untracked();
        let to = scrolled(self.top.get_untracked(), self.stick.get_untracked(), above, new);
        self.content.set(new);
        if above.is_some() {
            self.above.set(Some(new));
            if let Some(y) = to {
                change(self.top, y);
            }
        }
        to
    }

    /// The viewport moved or changed size (`r`, as the scroll view says it), within content `laid` high as it is laid
    /// out now: whether it still follows, and where it goes (none: it stays).
    fn moved(self, r: Rect, laid: f64) -> Option<f64> {
        let old = self.top.get_untracked();
        change(self.top, r.y0);
        change(self.seen, r.height());
        // The viewport held at an end that is no longer there (turns let go) is not the person scrolling.
        if self.trimming.get_untracked() {
            return None;
        }
        // Content put above moves the place itself, and is not the person scrolling; the person scrolling takes the
        // place back.
        if self.above.get_untracked().is_some() {
            if (r.y0 - self.to.get_untracked().1).abs() < 1.0 {
                return None;
            }
            change(self.above, None);
        }
        let stick = stays(self.stick.get_untracked(), old, r.y0, r.height(), laid);
        change(self.stick, stick);
        // Followed, but the viewport changed size (a bar over the box, the window): to the end again.
        (stick && !near_end(r.y0, r.height(), laid)).then_some(laid)
    }

    /// To the end, and following again.
    fn follow_on(self) {
        change(self.stick, true);
        self.scroll_to(self.content.get_untracked().max(1.0e7));
    }
}

/// What is sent from the box is read where it is answered: the thread goes to its end and follows again (a command's
/// answer, which has no question in the thread, is seen too).
pub(super) fn follow(ui: Ui) {
    ui.state::<Follow>().follow_on();
}

pub(super) fn thread(ui: Ui, send: Send) -> impl IntoView {
    let f = ui.state::<Follow>();
    // Whether there is a thread at all, told only when that changes: the thread is built once, not again at each
    // message (Floem's dyn_container builds again whenever what it reads is set, and building it again under an
    // answer being drawn drops what the answer's blocks read).
    let empty = floem::reactive::create_memo(move |_| ui.items.with(|l| l.is_empty()));
    dyn_container(
        move || empty.get(),
        move |empty| {
            if empty {
                return super::composer::welcome(ui).into_any();
            }
            let send = send.clone();
            let ask = send.clone();
            let list = v_stack((
                earlier_row(ui, ask),
                dyn_stack(
                    move || {
                        f.from.track();
                        ui.items.with(|l| l[first_drawn(f, l)..].to_vec())
                    },
                    |i: &Item| i.id,
                    move |i: Item| item(ui, i, send.clone()),
                )
                .style(|s| s.flex_col().width_full().gap(16.0)),
                tail(ui),
            ))
            .on_resize(move |r: Rect| {
                if let Some(y) = f.resized(r.height()) {
                    f.scroll_to(y);
                }
            })
            .style(|s| s.flex_col().width_full().padding_horiz(16.0).padding_vert(12.0).gap(GAP));
            let list_id = list.id();
            let view = scroll(list)
                // A press in the thread (a block's Wrap Lines, a selection) is the person's: the place is no longer
                // kept from what was put above.
                .on_event_cont(floem::event::EventListener::PointerDown, move |_| change(f.above, None))
                .on_scroll(move |r: Rect| {
                    // The height the viewport was just held within: the list as laid out now. The scroll view says
                    // where it is before the list says its new height (`on_resize`, after it), so the height last told
                    // is a pass old when the list shrank under it.
                    let laid = list_id.get_size().map_or_else(|| f.content.get_untracked(), |s| s.height);
                    if let Some(y) = f.moved(r, laid) {
                        f.scroll_to(y);
                    }
                })
                .scroll_to(move || {
                    let (n, y) = f.to.get();
                    (n > 0).then_some(Point::new(0.0, y))
                })
                .style(|s| s.size_full());
            stack((view, jump(ui))).style(|s| s.size_full()).into_any()
        },
    )
    .style(move |s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full())
}

/// 'Show earlier (N more turns)' over the first turn drawn, while there are turns before it.
fn earlier_row(ui: Ui, send: Send) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    // The turns kept here before those drawn, and the session's before those.
    let kept = floem::reactive::create_memo(move |_| {
        let from = f.from.get();
        ui.items.with(|l| kept_turns(l, drawn_at(l, from)))
    });
    let words = move || {
        if f.asked.get().is_some() { "Loading…".to_string() } else { earlier_words(f.earlier.get() + kept.get()) }
    };
    label(words).on_click_stop(move |_| show_earlier(ui, &send)).style(move |s| {
        let t = t.get();
        s.apply_if(f.earlier.get() + kept.get() <= 0, |s| s.hide())
            .margin_horiz(floem::unit::PxPctAuto::Auto)
            .font_size(12.0)
            .color(t.link)
            .cursor(CursorStyle::Pointer)
            .hover(|s| s.color(t.link_active))
    })
}

/// 'Show earlier' pressed: the turns kept here before those drawn are drawn (the place read kept), else the session
/// is asked for the page before the first.
fn show_earlier(ui: Ui, send: &Send) {
    let f = ui.state::<Follow>();
    if f.asked.get_untracked().is_some() {
        return;
    }
    let kept = ui.items.with_untracked(|l| {
        let at = drawn_at(l, f.from.get_untracked());
        let to = revealed(l, at, DRAWN_MOST);
        (to < at).then(|| from_at(l, to))
    });
    if let Some(from) = kept {
        f.above.set(Some(f.content.get_untracked()));
        change(f.from, from);
        return;
    }
    let before = f.first_turn.get_untracked();
    f.asked.set(Some(before));
    send(json!({"type": "older", "before_turn": before}));
}

/// 'Jump to the latest', over the thread's bottom while it is scrolled up from its end.
fn jump(ui: Ui) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    let away = floem::reactive::create_memo(move |_| !f.stick.get() && f.content.get() > f.seen.get() + NEAR_END);
    h_stack((icon("arrow-down", 14.0), label(|| "Jump to the latest"))).on_click_stop(move |_| f.follow_on()).style(
        move |s| {
            let t = t.get();
            s.apply_if(!away.get(), |s| s.hide())
                .position(Position::Absolute)
                .inset_bottom(10.0)
                .inset_left_pct(50.0)
                .margin_left(-70.0)
                .width(140.0)
                .height(24.0)
                .justify_center()
                .items_center()
                .gap(4.0)
                .font_size(12.0)
                .border_radius(12.0)
                .border(1.0)
                .border_color(t.widget_border)
                .background(t.button2_bg)
                .color(t.button2_fg)
                .cursor(CursorStyle::Pointer)
                .hover(|s| s.background(t.button2_hover))
        },
    )
}

/// Under the last item while a turn runs: 'Working…', the block of words being written, 'Waiting for the model…'.
fn tail(ui: Ui) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    let words = move || match f.phase.get() {
        Phase::Idle | Phase::Calling => String::new(),
        Phase::Working => "Working…".into(),
        Phase::Writing => if f.tick.get() % 2 == 0 { "▋" } else { " " }.into(),
        Phase::Waiting => format!("Waiting for the model{}", ".".repeat(1 + (f.tick.get() % 3) as usize)),
    };
    label(words).style(move |s| {
        let t = t.get();
        s.apply_if(matches!(f.phase.get(), Phase::Idle | Phase::Calling), |s| s.hide())
            .font_size(12.0)
            .color(t.desc)
            .min_height(16.0)
    })
}

/// The block's blink and the dots' count, every half second while a turn runs.
fn tick(ui: Ui) {
    let f = ui.state::<Follow>();
    if f.phase.get_untracked() == Phase::Idle {
        f.ticking.set(false);
        return;
    }
    f.tick.update(|n| *n = n.wrapping_add(1));
    crate::anim::after(ui, 5, move || tick(ui));
}

/// A message's words as Copy gives them: a question as it was typed, an answer as the model wrote it.
fn words_of(item: &Item) -> Option<String> {
    match &item.kind {
        Kind::User(q) => Some(if q.typed.is_empty() { q.text.clone() } else { q.typed.clone() }),
        Kind::Assistant(a) => Some(a.text.get_untracked()),
        _ => None,
    }
}

/// Every message as Copy All gives them, as VS Code's: each after who said it, a blank line between two.
pub fn all_text(items: &[Item]) -> String {
    items
        .iter()
        .filter_map(|i| {
            let who = match &i.kind {
                Kind::User(q) if q.note => return None,
                Kind::User(_) => "You".to_string(),
                Kind::Assistant(a) => Some(a.model.get_untracked()).filter(|m| !m.is_empty()).unwrap_or("Agent".into()),
                _ => return None,
            };
            Some(format!("{who}: {}", words_of(i)?.trim_end()))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A message's menu, as VS Code's chat: Copy (its words), Copy All (the thread's).
pub fn menu_of(ui: Ui, id: u64) -> Vec<popup::Item> {
    let (mine, all) = ui.items.with_untracked(|l| (l.iter().find(|i| i.id == id).and_then(words_of), all_text(l)));
    vec![
        popup::entry("Copy", {
            let mine = mine.clone().unwrap_or_default();
            move || popup::copy(ui, mine.clone())
        })
        .enabled(mine.is_some())
        .into(),
        popup::entry("Copy All", move || popup::copy(ui, all.clone())).into(),
    ]
}

/// A message that opens its menu where it is right-clicked (a code block in it opens its own).
fn with_menu(ui: Ui, id: u64, view: floem::AnyView) -> floem::AnyView {
    let v = floem::views::container(view).style(|s| s.width_full().min_width(0.0));
    let at = v.id();
    v.on_secondary_click_stop(move |e| popup::open(ui, popup::At::pointer(at, e), menu_of(ui, id))).into_any()
}

fn item(ui: Ui, i: Item, send: Send) -> impl IntoView {
    use super::slots::{ItemSlot, around_item};
    let t = ui.colors;
    match i.kind.clone() {
        Kind::Queued { .. } => {
            let own = super::queue::bubble(ui, send.clone(), &i);
            around_item(ui, &send, ItemSlot::QuestionTop, own, ItemSlot::QuestionFoot, &i)
        }
        Kind::User(question) => {
            let own = with_menu(ui, i.id, super::question::bubble(ui, question).into_any());
            let around = around_item(ui, &send, ItemSlot::QuestionTop, own, ItemSlot::QuestionFoot, &i);
            super::actions::hovering(ui, i.id, around)
        }
        Kind::Assistant(answer) => {
            let own = super::question::flashable(ui, i.id, super::answer::view(ui, answer, send.clone()).into_any());
            around_item(ui, &send, ItemSlot::AnswerTop, with_menu(ui, i.id, own), ItemSlot::AnswerFoot, &i)
        }
        Kind::Compaction { .. } => super::compaction::view(ui, send, &i),
        Kind::Notice(text) => label(move || text.clone())
            .style(move |s| s.color(t.get().desc).font_size(12.0).line_height(1.4).text_overflow(TextOverflow::Wrap))
            .into_any(),
        Kind::Error(text) => h_stack((
            icon("error", 16.0).style(move |s| s.color(t.get().error)),
            label(move || text.clone())
                .style(move |s| s.color(t.get().error).min_width(0.0).text_overflow(TextOverflow::Wrap)),
        ))
        .style(|s| s.gap(6.0).width_full())
        .into_any(),
        Kind::Ask { id, asked, answer } => super::ask::card(ui, send, id, asked, answer).into_any(),
    }
}

/// What Code Arena said while an answer was written, each a warning line over it.
fn notices(ui: Ui, item: &Item) -> floem::AnyView {
    let Kind::Assistant(answer) = &item.kind else { return floem::views::empty().into_any() };
    let (list, t) = (answer.notices, ui.colors);
    dyn_stack(
        move || list.get().into_iter().enumerate().collect::<Vec<_>>(),
        |(n, _)| *n,
        move |(_, text)| {
            h_stack((
                icon("warning", 14.0).style(move |s| s.color(t.get().warning).flex_shrink(0.0_f32)),
                label(move || text.clone()).style(move |s| {
                    s.color(t.get().desc)
                        .font_size(12.0)
                        .line_height(1.4)
                        .min_width(0.0)
                        .text_overflow(TextOverflow::Wrap)
                }),
            ))
            .style(|s| s.gap(6.0).items_start().width_full())
        },
    )
    .style(move |s| s.flex_col().gap(4.0).margin_bottom(6.0).apply_if(list.with(Vec::is_empty), |s| s.hide()))
    .into_any()
}

/// What it adds to the window's registries, once at start: the notices atop an answer.
pub fn register(_ui: Ui, _send: &Send) {
    super::slots::add_item(super::slots::ItemSlot::AnswerTop, "notices", 5, |ui, _send, item| notices(ui, item));
    // Once the thread holds what a message made of it.
    crate::ext::after("thread", |ui, m, _| {
        if matches!(m["type"].as_str(), Some("state" | "user" | "turn_end")) {
            trim(ui);
            ui.state::<Follow>().made.set(false);
        }
    });
}

/// The session's messages about the thread as a whole, taken in: a notice, how the turn stands, a page of earlier
/// turns, and where the thread is scrolled when it is made again or a question is sent. Never taken away from the
/// rest of the window (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let f = ui.state::<Follow>();
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    if let Some(p) = phase_of(m, f.phase.get_untracked()) {
        change(f.phase, p);
        if p != Phase::Idle && !f.ticking.get_untracked() {
            f.ticking.set(true);
            tick(ui);
        }
    }
    // More said: what was put above is laid out by now, and the place is no longer kept from it.
    if matches!(m["type"].as_str(), Some("text" | "reasoning" | "user" | "tool_start" | "turn_end" | "notice")) {
        change(f.above, None);
    }
    match m["type"].as_str().unwrap_or("") {
        "notice" => {
            let t = s("text");
            // A request taken in mid-turn is drawn as its bubble; a skipped thinking by its block ("Answering
            // now…"), whose answer then goes on in the same item.
            if (t.starts_with("› ") && t.ends_with("(sent while it worked)")) || t.starts_with("Thinking skipped") {
                return false;
            }
            // During a turn, over the answer being written; else a line of its own.
            if f.phase.get_untracked() != Phase::Idle
                && let Kind::Assistant(answer) = ui.current().kind
            {
                answer.notices.update(|l| l.push(t));
            } else {
                ui.push(Kind::Notice(t));
            }
        }
        // The thread made again: from its end, with what comes before it.
        "state" => {
            change(f.earlier, m["earlier"].as_i64().unwrap_or(0));
            change(f.first_turn, m["first_turn"].as_i64().unwrap_or(1));
            change(f.asked, None);
            change(f.above, None);
            // Made first: what draws the thread, told `from` is gone, still holds the old items, and must draw only
            // their last turns, never every turn kept.
            f.made.set(true);
            change(f.from, None);
            change(f.phase, if m["running"] == true { Phase::Working } else { Phase::Idle });
            f.follow_on();
        }
        // A question sent from here is read where it is answered.
        "user" if m["replay"] != true && m["carried"] != true => f.follow_on(),
        "older" if f.asked.get_untracked().is_some() && m["before_turn"].as_i64() == f.asked.get_untracked() => {
            let mut older = super::stream::older_of(ui, m);
            let earlier = m["earlier"].as_i64().unwrap_or(0);
            let from = f.content.get_untracked();
            change(f.earlier, earlier);
            change(f.first_turn, m["first_turn"].as_i64().unwrap_or(1));
            f.asked.set(None);
            if !older.is_empty() {
                f.above.set(Some(from));
                // Asked for only once every turn kept was drawn: all of them are, the earlier ones too.
                change(f.from, None);
                ui.items.update(|l| {
                    older.append(l);
                    *l = older;
                });
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_turns_keep_the_place_read_through_each_pass_of_their_layout() {
        let f = Ui::new().state::<Follow>();
        // Put above a thread 2000 high read from its top: laid out 30000 high, then wrapped to 31000, then 'Show
        // earlier' gone (34 less). Each pass moves the place by what it changed.
        change(f.stick, false);
        f.content.set(2000.0);
        f.above.set(Some(2000.0));
        assert_eq!(f.resized(30000.0), Some(28000.0));
        assert_eq!(f.resized(31000.0), Some(29000.0));
        assert_eq!(f.resized(30966.0), Some(28966.0));
        // The person scrolled (or more was said): content that grows no longer moves the place.
        f.above.set(None);
        assert_eq!(f.resized(32000.0), None);
    }

    #[test]
    fn the_thread_follows_only_while_it_is_read_within_80_px_of_its_end() {
        assert!(near_end(920.0, 500.0, 1500.0), "80 px short of the end");
        assert!(!near_end(900.0, 500.0, 1500.0), "100 px up");
        assert!(near_end(0.0, 500.0, 300.0), "all of it seen");
        // It grows: to the new end while read there, nowhere when scrolled up.
        assert_eq!(scrolled(1000.0, true, None, 1800.0), Some(1800.0));
        assert_eq!(scrolled(200.0, false, None, 1800.0), None);
        // Turns put above: the place read is kept by what they add, whether following or not.
        assert_eq!(scrolled(0.0, true, Some(1500.0), 4000.0), Some(2500.0));
        assert_eq!(scrolled(40.0, false, Some(1500.0), 4000.0), Some(2540.0));
        // A bar over the box makes the viewport 120 px shorter: still followed. Scrolled up by the person: not.
        assert!(stays(true, 1000.0, 1000.0, 380.0, 1500.0));
        assert!(!stays(true, 1000.0, 700.0, 500.0, 1500.0));
        assert!(stays(false, 700.0, 960.0, 500.0, 1500.0), "back down at the end: followed again");
        // One wheel step up (40 px) while following, still within 80 px of the end: it follows no more, so the next
        // streamed piece does not pull the reader down again.
        assert!(!stays(true, 1000.0, 960.0, 500.0, 1500.0));
        // The content shrank under a followed thread, its top held at the very end: still followed.
        assert!(stays(true, 1000.0, 900.0, 500.0, 1400.0));
        // Scrolled up, more streamed below: not followed until the reader comes back down.
        assert!(!stays(false, 960.0, 960.0, 500.0, 1800.0));
    }

    /// A rect of the viewport at `top`, `seen` high.
    fn viewport(top: f64, seen: f64) -> Rect {
        Rect::new(0.0, top, 800.0, top + seen)
    }

    #[test]
    fn a_followed_thread_stays_followed_over_many_steps_though_it_shrinks_before_its_new_height_is_told() {
        let f = Ui::new().state::<Follow>();
        let seen = 624.0;
        // A thread taller than its viewport, read at its end.
        let mut content = 2000.0;
        assert_eq!(f.resized(content), Some(content));
        assert_eq!(f.moved(viewport(content - seen, seen), content), None);
        for step in 0..300 {
            // A paragraph streams: the list grows, says so, and is taken to its end; the scroll view says where.
            for _ in 0..5 {
                content += 19.5;
                let y = f.resized(content).expect("followed: to the new end");
                assert_eq!(f.moved(viewport(y - seen, seen), content), None);
            }
            // Its call begins and the line under the thread goes (48 px less): the scroll view holds the viewport
            // within the shorter content and says so first, the list's new height comes after it.
            content -= 48.0;
            assert_eq!(f.moved(viewport(content - seen, seen), content), None);
            assert_eq!(f.resized(content), Some(content));
            // Two ended calls fold into one line (30 px less), told the same way.
            content -= 30.0;
            f.moved(viewport(content - seen, seen), content);
            f.resized(content);
            assert!(f.stick.get_untracked(), "followed after step {step}");
        }
        // One wheel step up is still the person reading back.
        assert_eq!(f.moved(viewport(content - seen - 40.0, seen), content), None);
        assert!(!f.stick.get_untracked());
    }

    #[test]
    fn the_line_under_the_thread_follows_the_turn() {
        let next = |kind: &str, now| phase_of(&json!({"type": kind}), now);
        assert_eq!(next("turn_start", Phase::Idle), Some(Phase::Working));
        assert_eq!(next("text", Phase::Working), Some(Phase::Writing));
        assert_eq!(next("step_end", Phase::Writing), Some(Phase::Waiting));
        assert_eq!(next("tool_start", Phase::Waiting), Some(Phase::Calling));
        assert_eq!(next("ask", Phase::Writing), Some(Phase::Calling));
        assert_eq!(next("turn_end", Phase::Writing), Some(Phase::Idle));
        assert_eq!(next("text", Phase::Idle), None, "words outside a turn (a command's) change nothing");
        assert_eq!(next("status", Phase::Writing), None);
    }

    /// A thread of `turns` turns, each a request and an answer of `words` bytes.
    fn turns(ui: Ui, turns: u64, words: usize) -> Vec<Item> {
        (0..turns)
            .flat_map(|n| {
                let answer = Kind::assistant(ui.scope);
                if let Kind::Assistant(a) = &answer {
                    a.text.set("w".repeat(words));
                }
                let asked = Kind::User(crate::model::Question::of(format!("turn {n}")));
                [Item { id: 2 * n + 1, kind: asked }, Item { id: 2 * n + 2, kind: answer }]
            })
            .collect()
    }

    #[test]
    fn a_long_thread_draws_only_its_last_turns_by_their_weight_and_whole() {
        let ui = Ui::new();
        // Six turns of 20 KB answers: the last two (41 KB) are drawn, a third would weigh more than 48 KB.
        let l = turns(ui, 6, 20 * 1024);
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), 8);
        assert_eq!(kept_turns(&l, 8), 4);
        // What is not drawn stays so until asked for; 'Show earlier' draws as much again before.
        assert_eq!(trimmed(&l, 10, DRAWN_MOST), 10);
        assert_eq!(revealed(&l, 8, DRAWN_MOST), 4);
        assert_eq!(revealed(&l, 2, DRAWN_MOST), 0);
        // Short turns are all drawn; one turn heavier than the most is drawn all the same.
        assert_eq!(trimmed(&turns(ui, 30, 300), 0, DRAWN_MOST), 0);
        let one = turns(ui, 3, 100 * 1024);
        assert_eq!(trimmed(&one, 0, DRAWN_MOST), 4);
        assert_eq!(drawn_at(&one, Some(5)), 4);
        assert_eq!(drawn_at(&one, Some(99)), 0, "an item gone: all are drawn");
        assert_eq!(trimmed(&[], 0, DRAWN_MOST), 0);
    }

    #[test]
    fn the_thread_is_trimmed_only_while_read_at_its_end_and_show_earlier_draws_what_it_kept_first() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let ui = Ui::new();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v| to.borrow_mut().push(v));
        register(ui, &send);
        let f = ui.state::<Follow>();
        let drawn = || ui.items.with_untracked(|l| l[drawn_at(l, f.from.get_untracked())..].len());
        ui.items.set(turns(ui, 6, 20 * 1024));
        // Scrolled up, reading: nothing goes.
        change(f.stick, false);
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(drawn(), 12);
        // Read at its end: the last two turns are drawn once the turn ends; all twelve items are kept.
        change(f.stick, true);
        f.content.set(90000.0);
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!((drawn(), f.from.get_untracked()), (4, Some(9)));
        assert_eq!(ui.items.with_untracked(Vec::len), 12, "Copy All still has them");
        // Laid out without them, it is read at its new end, whatever the viewport clamped to it was told meanwhile.
        change(f.stick, false);
        assert_eq!(f.resized(30000.0), Some(30000.0));
        assert!(f.stick.get_untracked() && !f.trimming.get_untracked());
        // 'Show earlier': the kept turns are drawn back, two at a time, the place kept; the session is asked only
        // once none is kept.
        change(f.earlier, 3);
        show_earlier(ui, &send);
        assert_eq!(drawn(), 8);
        assert!(f.above.get_untracked().is_some(), "the place read is kept");
        f.above.set(None);
        show_earlier(ui, &send);
        assert_eq!((drawn(), f.from.get_untracked()), (12, None));
        assert!(asked.borrow().is_empty());
        show_earlier(ui, &send);
        assert_eq!(asked.borrow().as_slice(), [json!({"type": "older", "before_turn": 1})]);
        // The thread made again draws from its last turns (the place kept was laid out).
        f.asked.set(None);
        f.above.set(None);
        take(ui, &json!({"type": "state", "earlier": 0, "first_turn": 1}), &send);
        // Its items set, before it is trimmed: its earlier turns are not drawn even then (never built).
        assert_eq!((f.from.get_untracked(), ui.items.with_untracked(|l| first_drawn(f, l))), (None, 8));
        crate::ext::taken(ui, &json!({"type": "state"}), &send);
        assert_eq!(drawn(), 4);
        // An answer quoted from a turn no longer drawn is gone to: its turn and those after it are drawn again.
        draw_item(ui, 4);
        assert_eq!((drawn(), f.from.get_untracked()), (10, Some(3)));
        assert!(f.above.get_untracked().is_some(), "the place read is kept");
        draw_item(ui, 12);
        assert_eq!(drawn(), 10, "one drawn already: nothing changes");
    }

    #[test]
    fn a_trimmed_thread_made_again_never_draws_its_kept_turns_and_is_not_held_at_an_old_end() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        // A long thread read at its end, trimmed to its last two turns.
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(f.from.get_untracked(), Some(9));
        f.trimming.set(false);
        // What the thread's list reads, as it reads it: each time it is told, how many items it would draw.
        let drawn = Rc::new(RefCell::new(Vec::new()));
        let runs = drawn.clone();
        floem::reactive::create_effect(move |_| {
            f.from.track();
            runs.borrow_mut().push(ui.items.with(|l| l.len() - first_drawn(f, l)));
        });
        // Made again (a session switched, a question edited): the message, the window's items set, then the trim.
        take(ui, &json!({"type": "state", "earlier": 0, "first_turn": 1}), &send);
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "state"}), &send);
        assert!(drawn.borrow().len() > 2, "told of each change");
        assert!(drawn.borrow().iter().all(|&n| n <= 4), "never more than the last two turns: {:?}", drawn.borrow());
        assert_eq!(f.from.get_untracked(), Some(9));
        // No view went: the viewport is the person's at once, not held for a layout that need not come.
        assert!(!f.trimming.get_untracked());
    }

    #[test]
    fn show_earlier_says_how_many_turns_are_left() {
        assert_eq!(earlier_words(1), "Show earlier (1 more turn)");
        assert_eq!(earlier_words(42), "Show earlier (42 more turns)");
    }

    #[test]
    fn a_messages_menu_copies_its_words_or_the_whole_thread() {
        use crate::widgets::popup;
        let ui = Ui::new();
        let answer = Kind::assistant(ui.scope);
        if let Kind::Assistant(a) = &answer {
            a.text.set("Use a map.\n".into());
            a.model.set("gpt-x".into());
        }
        let asked = Kind::User(crate::model::Question::of("How?"));
        ui.items.set(vec![Item { id: 1, kind: asked }, Item { id: 2, kind: answer }]);
        let menu = menu_of(ui, 2);
        assert_eq!(popup::said(&menu), ["Copy", "Copy All"]);
        popup::choose(&menu, "Copy");
        assert_eq!(popup::copied().as_deref(), Some("Use a map.\n"));
        popup::choose(&menu, "Copy All");
        assert_eq!(popup::copied().as_deref(), Some("You: How?\n\ngpt-x: Use a map."));
        popup::choose(&menu_of(ui, 1), "Copy");
        assert_eq!(popup::copied().as_deref(), Some("How?"));
        assert_eq!(popup::said(&menu_of(ui, 9)), ["Copy (dimmed)", "Copy All"]);
    }
}
