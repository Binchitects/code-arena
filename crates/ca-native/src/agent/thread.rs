//! The thread: the requests, the answers, the notices and the agent's questions, one after the other.
//!
//! It follows new content only while it is read at its end (within [`NEAR_END`] px of the bottom); scrolled up, it
//! stays where it is and 'Jump to the latest' takes it back down. Its top offers 'Show earlier (N more turns)' while
//! the session has turns before those drawn: each press asks the session for the 30 turns before
//! (`older{before_turn}`) and puts them above, the place read kept. A long session keeps views for its last steps
//! only (a request, or a step of an answer: its words and then its calls): while the thread is read at its end, the
//! steps before those that weigh [`DRAWN_MOST`] together stay in the thread (Copy All has them) but are not drawn, so
//! one turn of hundreds of steps is cut within it too, never in the step being written nor before a question or a
//! call still waited on. 'Show earlier (N more steps)' (or turns), or reading back up to the top, draws them again
//! before the session is asked for more. Read back while a long turn goes on, the steps that come past some under the
//! viewport are kept, not built: 'N newer steps · Show' under those drawn builds the next of them, the place read
//! kept, and 'Jump to the latest' (shown while any is kept) the turn's last. Under the last item, while a turn runs:
//! 'Working…' until the answer begins, a blinking block while it is written, 'Waiting for the model…' between its
//! steps. What Code Arena says during a turn (a retry, a wait) is a warning line atop the answer; a failed turn's
//! reason is the last line of the thread (`answer.rs`).
//!
//! A face that comes while a turn runs is sent the thread before the turn (`state{running: true}`) and then every
//! message of the turn so far again (`replay: true`): they are taken as they came, so it sees the turn from its start.
//!
//! Only the person scrolling it up (their wheel or touchpad, the scroll bar) stops it following. What else moves its
//! viewport (a view in it given the keys and panned to, a clamp to a new height, its scroll view built again when its
//! dock group shows another view and it again) does not; built again, it is resumed as the person left it. A view in
//! it panned to while no turn runs stays seen until the thread grows; while one runs, the thread goes back to its end.
//! Scrolling it by keys, if it comes, must be marked the person's in the scroll view (`Scroll::on_scroll_by`).

use floem::kurbo::{Point, Rect};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, Position, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, h_stack, label, scroll, stack, v_stack};
use floem::{IntoView, View as _, ViewId};
use serde_json::{Value, json};
use std::collections::HashMap;

use super::control;
use crate::icons::icon;
use crate::model::{Item, Kind, turn_of};
use crate::state::{Send, Ui};
use crate::widgets::look;
use crate::widgets::popup;

/// How near the bottom (px) the thread is still read at its end, and so follows what comes.
pub const NEAR_END: f64 = 80.0;

/// The space between the thread's rows.
pub(super) const GAP: f64 = 16.0;

/// The room at either side of the thread's column.
const EDGE: f64 = 16.0;

/// How much of the error's colour tints a failed turn's row (as the web page's `.error`).
const ERROR_TINT: f32 = 0.08;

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
    /// Where what was read was before steps or turns were put above it: the place is kept by how far that moves.
    above: RwSignal<Option<Place>>,
    /// What was put above is not laid out yet: the person scrolling meanwhile does not take the place back, it is
    /// kept from where they scrolled to.
    pending: RwSignal<bool>,
    /// The turns before those drawn, the first one drawn, and the page asked for (by its `before_turn`).
    earlier: RwSignal<i64>,
    first_turn: RwSignal<i64>,
    asked: RwSignal<Option<i64>>,
    /// The first item drawn, by its id (none: all of them). The items before it are kept, not drawn.
    from: RwSignal<Option<u64>>,
    /// The last item drawn, by its id, while the thread is read back (none: to the end). The steps that came after it
    /// once [`TAIL_MOST`] blocks were drawn under the viewport are kept, not built: 'N newer steps · Show' under them
    /// builds the next of them ([`show_newer`]), and 'Jump to the latest' or a question sent the last of them
    /// ([`release`]). An agent's question after it is drawn all the same.
    until: RwSignal<Option<u64>>,
    /// Turns above were let go while the thread was read at its end: until it is laid out without them, the
    /// viewport held at the old end is not the person scrolling, and it goes to the new end.
    trimming: RwSignal<bool>,
    /// The thread was just made again (`state`): until `from` names where it is drawn from, only its last steps are
    /// drawn, so the steps before them are never built, and above them only those still built from the item drawn
    /// first before (`again`) if it is found again ([`first_drawn`]).
    made: RwSignal<bool>,
    /// The first item drawn before the thread was made again (none: none was).
    again: RwSignal<Option<u64>>,
    /// The thread was made again and is followed: once laid out, steps before those drawn by their weight are drawn
    /// too until those drawn cover the viewport and a screen above it ([`fill`]).
    fill: RwSignal<bool>,
    /// The scroll view was built again while the thread was read back: where it was read (its viewport's top), gone
    /// back to at each pass the new view is laid out in, until it is there, the person scrolls or presses in it, the
    /// thread follows on, or something else moves its viewport (a view in it given the keys and panned to).
    restore: RwSignal<Option<f64>>,
    /// An item drawn already is gone to (a quote's answer): the viewport's next move away from the end that is not the
    /// person's is the scroll view panning to it, and the thread follows no more. Until the item is flashed.
    going: RwSignal<bool>,
    /// Read back at the person's press on 'Show' over an answer's earlier blocks: until they read it at its end again
    /// themselves, a viewport that comes to the end otherwise does not (the blocks shown would go).
    shown: RwSignal<bool>,
    phase: RwSignal<Phase>,
    /// The block's blink and the dots' count, and whether their timer runs.
    tick: RwSignal<u32>,
    ticking: RwSignal<bool>,
    /// The view of each item drawn, by the item's id: how high it is laid out is read from it when steps are let go
    /// (read untracked only: nothing is told when it changes).
    views: RwSignal<HashMap<u64, ViewId>>,
    /// The list the items are drawn in, where an item's place in the thread is read from.
    stack: RwSignal<Option<ViewId>>,
}

/// Where the place read is kept from while steps or turns are put above it: the first item drawn before them (none:
/// its view is not known) and how far down the thread's list it was laid out, and the content's height then.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    at: Option<u64>,
    y: f64,
    content: f64,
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
            pending: s.create_rw_signal(false),
            earlier: s.create_rw_signal(0),
            first_turn: s.create_rw_signal(1),
            asked: s.create_rw_signal(None),
            from: s.create_rw_signal(None),
            until: s.create_rw_signal(None),
            trimming: s.create_rw_signal(false),
            made: s.create_rw_signal(false),
            again: s.create_rw_signal(None),
            fill: s.create_rw_signal(false),
            restore: s.create_rw_signal(None),
            going: s.create_rw_signal(false),
            shown: s.create_rw_signal(false),
            phase: s.create_rw_signal(Phase::Idle),
            tick: s.create_rw_signal(0),
            ticking: s.create_rw_signal(false),
            views: s.create_rw_signal(HashMap::new()),
            stack: s.create_rw_signal(None),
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

/// Whether the thread still follows after its viewport changed, moved by the person (`hand`: their wheel or touchpad,
/// the scroll bar) or not. A viewport that only changed size (a bar shown over the box, the window made smaller)
/// keeps it. Moved up by the person, it follows no more, however near the end: one wheel step up while an answer
/// streams is the person reading back, and the next piece must not pull them down again (only a top held at the very
/// end by the content shrinking under it is not a step up). Moved up otherwise (a view in it given the keys and panned
/// to, a clamp to a stale height, a scroll view built again starting at its top), it still follows (whether it goes
/// back to the end at once is [`Follow::moved`]'s). Moved down, it follows again once within [`NEAR_END`] of the end.
pub fn stays(stick: bool, hand: bool, old_top: f64, top: f64, seen: f64, content: f64) -> bool {
    if (top - old_top).abs() < 0.5 {
        stick || near_end(top, seen, content)
    } else if top < old_top {
        stick && (!hand || content - (top + seen) <= 1.0)
    } else {
        stick || near_end(top, seen, content)
    }
}

/// Where the viewport goes when the content is laid out `new` high: to the end when it is read there, else kept by
/// how far what was read moved down (`moved`: what was put above it), else nowhere.
pub fn scrolled(top: f64, stick: bool, moved: Option<f64>, new: f64) -> Option<f64> {
    match moved {
        _ if stick => Some(new),
        Some(by) => Some(top + by),
        None => None,
    }
}

/// How much the steps drawn weigh at most ([`weight`]: as the bytes of plain prose whose views weigh as much, some
/// 0.8 KB of views a byte), some 40 MB of views: a few screens of paragraphs, fewer of tables or small code blocks.
/// The last step is always drawn, but an answer builds views for its last blocks within [`ANSWER_MOST`] only.
pub const DRAWN_MOST: usize = 48 * 1024;

/// How much the blocks an answer builds views for weigh at most (`prose::Cap`): one answer of 1 MB is drawn from its
/// last blocks, as the thread is from its last steps.
pub const ANSWER_MOST: usize = DRAWN_MOST;

/// What an answer of the thread builds of its blocks: those the thread's own weight would draw, read at its end or
/// back as the thread is ([`Follow::stick`]); 'Show' over them reads the thread back.
pub(super) fn cap(ui: Ui) -> crate::prose::Cap {
    let f = ui.state::<Follow>();
    crate::prose::Cap {
        most: ANSWER_MOST,
        follows: std::rc::Rc::new(move || f.stick.get()),
        read_back: std::rc::Rc::new(move || {
            change(f.shown, true);
            change(f.stick, false);
            change(f.above, None);
        }),
    }
}

/// CODE_ARENA_MEMDIAG: the thread's items and their weight, those drawn and their weight, and the views kept by id.
pub(crate) fn memdiag(ui: Ui) -> (usize, usize, usize, usize, usize) {
    let f = ui.state::<Follow>();
    ui.items.with_untracked(|l| {
        let now = first_drawn(f, l).min(l.len());
        let end = drawn_end(l, now, f.until.get_untracked());
        (
            l.len(),
            l.iter().map(weight).sum(),
            end - now,
            l[now..end].iter().map(weight).sum(),
            f.views.with_untracked(HashMap::len),
        )
    })
}

/// What an item weighs besides its words (its box, its bar, its footer), and each call's card besides its output.
const PER_ITEM: usize = 512;
const PER_CALL: usize = 1024;

/// What an item's views weigh, as the bytes of plain prose whose views weigh as much: an answer's words by the views
/// of their blocks ([`crate::markdown::weigh`]: a table or small code blocks weigh many times their bytes), the rest
/// by their bytes.
pub fn weight(i: &Item) -> usize {
    PER_ITEM
        + match &i.kind {
            Kind::User(q) | Kind::Queued { question: q, .. } => q.text.len(),
            Kind::Assistant(a) => {
                let calls =
                    a.tools.with_untracked(|t| t.iter().map(|t| PER_CALL + t.text.len().min(4096)).sum::<usize>());
                a.text.with_untracked(|t| crate::markdown::weigh(t)) + a.reasoning.with_untracked(String::len) + calls
            }
            Kind::Notice(t) | Kind::Error(t) => t.len(),
            _ => 0,
        }
}

/// Where the thread's turns begin before `end`: at its first item, and at each request that begins one.
fn starts(items: &[Item], end: usize) -> Vec<usize> {
    items[..end].iter().enumerate().filter(|(n, i)| *n == 0 || i.begins_turn()).map(|(n, _)| n).collect()
}

/// Whether an item begins a step of the thread: a request, or an answer's step, but one whose calls are in the line of
/// the step before it (`Answer::follows`), which goes with that step, so a line is never cut from the step it is in.
fn begins_step(i: &Item) -> bool {
    match &i.kind {
        Kind::User(_) => true,
        Kind::Assistant(a) => !a.follows.get_untracked(),
        _ => false,
    }
}

/// Where the thread's steps begin before `end`: at its first item, at each request and at each answer (a step of
/// its turn: its words, then its calls). What comes between them (a notice, the agent's question, a compaction's
/// mark, a step of calls only whose calls join the line before it) goes with the step before it. The thread is
/// drawn, weighed and let go of by these.
fn steps(items: &[Item], end: usize) -> Vec<usize> {
    items[..end].iter().enumerate().filter(|(n, i)| *n == 0 || begins_step(i)).map(|(n, _)| n).collect()
}

/// Where the step that item `n` is part of begins.
fn step_at(items: &[Item], n: usize) -> usize {
    items[..=n].iter().rposition(begins_step).unwrap_or(0)
}

/// The first of the last whole steps before `end` that weigh at most `most` together (one step at least).
fn last_steps(items: &[Item], end: usize, most: usize) -> usize {
    let (mut first, mut sum) = (end, 0);
    let starts = steps(items, end);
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

/// Where the items drawn from `now` end: after the one `until` names (none: at the end). One gone (a request that
/// waited, taken in) ends them before the first item made after it (items are made in order), never at the end.
pub fn drawn_end(items: &[Item], now: usize, until: Option<u64>) -> usize {
    let Some(u) = until else { return items.len() };
    let now = now.min(items.len());
    let end = match items.iter().position(|i| i.id == u) {
        Some(n) => n + 1,
        None => items[now..].iter().position(|i| i.id > u).map_or(items.len(), |k| now + k),
    };
    end.max(now)
}

/// The items the thread's list draws: from `now` to `end`, and after them the agent's questions, kept or not (one
/// waits for the person, who must see it once they scroll down to it).
fn drawn_items(items: &[Item], now: usize, end: usize) -> Vec<Item> {
    let mut drawn = items[now..end].to_vec();
    drawn.extend(items[end..].iter().filter(|i| i.kind.asks()).cloned());
    drawn
}

/// How many blocks drawn under the viewport, while the thread is read back, stop the steps that come after them from
/// being built: some 30 steps of a paragraph and a call.
pub const TAIL_MOST: usize = 96;

/// What a block of [`blocks`] weighs ([`crate::markdown::weigh`]): a paragraph of a few hundred bytes.
const PER_BLOCK: usize = 640;

/// What an item's views are, roughly, in blocks: its box, its words by what their views weigh (a paragraph is a
/// block, a small code block two, a table's cells some four to a block), its thinking, each of its calls.
pub fn blocks(i: &Item) -> usize {
    let words = |t: &str| crate::markdown::weigh(t).div_ceil(PER_BLOCK);
    1 + match &i.kind {
        Kind::User(q) | Kind::Queued { question: q, .. } => words(&q.text),
        Kind::Assistant(a) => {
            a.text.with_untracked(|t| words(t))
                + a.reasoning.with_untracked(|r| usize::from(!r.is_empty()))
                + a.tools.with_untracked(Vec::len)
        }
        Kind::Notice(t) | Kind::Error(t) => words(t),
        _ => 0,
    }
}

/// Whether the items drawn from `now` to `end` are at least `most` blocks under the viewport (`under`: an item is
/// under it, or not laid out yet), counted from the end up to the first that is not.
pub fn full_under(items: &[Item], now: usize, end: usize, most: usize, under: impl Fn(&Item) -> bool) -> bool {
    let mut sum = 0;
    for i in items[now..end].iter().rev() {
        if !under(i) {
            return false;
        }
        sum += blocks(i);
        if sum >= most {
            return true;
        }
    }
    false
}

/// The steps kept under those drawn (the items from `end` on, but the agent's questions, drawn all the same, and the
/// requests waiting): how many, the step the last drawn item is part of counted when its rest is kept.
pub fn kept_after(items: &[Item], end: usize) -> usize {
    let kept =
        || items[end.min(items.len())..].iter().filter(|i| !i.kind.asks() && !matches!(i.kind, Kind::Queued { .. }));
    let Some(first) = kept().next() else { return 0 };
    kept().filter(|i| begins_step(i)).count() + usize::from(!begins_step(first))
}

/// The thread's last item that is kept when it comes after those drawn (none: none is): not an agent's question nor a
/// request waiting, drawn or gone all the same.
fn last_kept(items: &[Item]) -> Option<u64> {
    items.iter().rev().find(|i| !i.kind.asks() && !matches!(i.kind, Kind::Queued { .. })).map(|i| i.id)
}

/// Where the items drawn end once 'N newer steps · Show' is pressed over the steps kept from `end` on: the whole steps
/// after it that are `most` blocks (one step at least), as the item that ends them names it (none: to the thread's end).
pub fn newer_until(items: &[Item], end: usize, most: usize) -> Option<u64> {
    let mut sum = 0;
    for n in end..items.len() {
        if n > end && sum >= most && begins_step(&items[n]) {
            // Never a request that waits: it goes once taken in.
            return items[end..n].iter().rev().find(|i| !matches!(i.kind, Kind::Queued { .. })).map(|i| i.id);
        }
        sum += blocks(&items[n]);
    }
    None
}

/// Where the items drawn begin at the latest: at the step of the first item still waited on (the agent's question
/// not answered, a call of the last turn not ended), which is drawn as long as it waits; at the end when none is.
fn waited(items: &[Item]) -> usize {
    let turn = items.iter().rposition(Item::begins_turn).unwrap_or(0);
    items
        .iter()
        .enumerate()
        .position(|(n, i)| match &i.kind {
            Kind::Ask { answer, .. } => answer.with_untracked(Option::is_none),
            Kind::Questions { .. } => true,
            Kind::Assistant(a) => n >= turn && a.tools.with_untracked(|t| t.iter().any(|t| !t.done)),
            _ => false,
        })
        .map_or(items.len(), |n| step_at(items, n))
}

/// Where the items drawn begin once the thread is trimmed: its last steps that weigh `most` (never before `at`,
/// where they begin now: what is not drawn stays so until asked for), and never after one still waited on.
pub fn trimmed(items: &[Item], at: usize, most: usize) -> usize {
    last_steps(items, items.len(), most).max(at).min(waited(items))
}

/// Where the items drawn begin once 'Show earlier' is pressed over steps kept: the steps before `at` that weigh
/// `most` drawn too.
pub fn revealed(items: &[Item], at: usize, most: usize) -> usize {
    last_steps(items, at, most)
}

/// The turns kept before `at`, not drawn (one drawn from within counts).
pub fn kept_turns(items: &[Item], at: usize) -> i64 {
    starts(items, at).len() as i64
}

/// The steps kept before `at` of the turn it is drawn from within (none: it is drawn from a turn's start). A message
/// read meanwhile is within the turn ([`turn_of`]).
pub fn kept_steps(items: &[Item], at: usize) -> i64 {
    if at == 0 || at >= items.len() {
        return 0;
    }
    let turn = turn_of(items, at);
    items[turn.start..at].iter().filter(|i| matches!(i.kind, Kind::Assistant(_)) && begins_step(i)).count() as i64
}

/// What names the `at`-th item as the first drawn.
fn from_at(items: &[Item], at: usize) -> Option<u64> {
    items.get(at).filter(|_| at > 0).map(|i| i.id)
}

/// Where the items drawn begin; in a thread just made again, at its last steps by their weight already, and above
/// them the whole steps whose items all have their views, back to the item drawn first before it was made again (if
/// that is found again): what was drawn above the last steps (a thread made again drawn until it covers two screens
/// or all of it, steps read back) keeps its views, laid out, opened, folded. An item with no view (made new by the
/// thread made again) ends that, so nothing new is built above the weight's cut: [`fill`] draws more once laid out.
fn first_drawn(f: Follow, items: &[Item]) -> usize {
    if !f.made.get_untracked() {
        return drawn_at(items, f.from.get_untracked());
    }
    let last = trimmed(items, 0, DRAWN_MOST);
    // Not found (another session's, a step said again otherwise): by weight alone, never from the first.
    let Some(again) = f.again.get_untracked().and_then(|id| items.iter().position(|i| i.id == id)) else {
        return last;
    };
    let starts = steps(items, last);
    f.views.with_untracked(|v| {
        let mut first = last;
        for &s in starts.iter().rev() {
            if s < again || !items[s..first].iter().all(|i| v.contains_key(&i.id)) {
                break;
            }
            first = s;
        }
        first
    })
}

/// Where the items drawn (from `now` on) may begin at the latest so that those from there cover `px` of the thread's
/// end as laid out (`height`: how high an item drawn is): at the step of the item that reaches `px` above the end.
/// What is read at the end and a screen above it is never let go, however much it weighs. An item not laid out yet
/// counts nothing, so more is kept, never less.
pub fn on_screen(items: &[Item], now: usize, px: f64, height: impl Fn(&Item) -> f64) -> usize {
    if px <= 0.0 {
        return items.len();
    }
    let mut sum = 0.0;
    for n in (now..items.len()).rev() {
        // One laid out nowhere (not laid out yet, or taking no room: a step whose calls are in the line before it)
        // takes no gap either.
        let h = height(&items[n]);
        if h > 0.0 {
            sum += h + GAP;
        }
        if sum >= px {
            return step_at(items, n).max(now);
        }
    }
    now
}

/// How far down the thread's list the item `id` is laid out (none: not drawn, or not laid out yet).
fn offset(f: Follow, id: u64) -> Option<f64> {
    let item = f.views.with_untracked(|v| v.get(&id).copied())?;
    let stack = f.stack.get_untracked()?;
    Some(f64::from(stack.get_layout()?.location.y) + f64::from(item.get_layout()?.location.y))
}

/// How high the item `id` is laid out (0: not drawn, or not laid out yet).
fn laid(f: Follow, id: u64) -> f64 {
    #[cfg(test)]
    if let Some(h) = tests::HEIGHT.get() {
        return h;
    }
    f.views.with_untracked(|v| v.get(&id).and_then(ViewId::get_size).map_or(0.0, |s| s.height))
}

/// Where the items drawn begin once trimmed from `now` (where they begin now): the last steps that weigh the most,
/// but never past what covers the viewport and a screen above it (`seen` high, read at the end).
fn trim_to(items: &[Item], now: usize, seen: f64, height: impl Fn(&Item) -> f64) -> usize {
    trimmed(items, now, DRAWN_MOST).min(on_screen(items, now, 2.0 * seen, height))
}

/// While the thread is read at its end, only its last steps are drawn (a turn begun, a step of it ended, the turn
/// ended, the thread made again). Steps go only once those drawn weigh `slack` more than the most: while a turn runs,
/// some at a time, not one at each step. Never those on screen or a screen above it ([`on_screen`]).
///
/// Read back, nothing above the viewport goes (the place read would move): the steps that come are kept, not built,
/// past some under it ([`hold`]). Read at its end again ('Jump to the latest', a question sent), those kept are built
/// from their last steps ([`release`]).
fn trim(ui: Ui, slack: usize) {
    let f = ui.state::<Follow>();
    crate::memdiag::bump(&crate::memdiag::TRIM_CALLS);
    if !f.stick.get_untracked() {
        crate::memdiag::bump(&crate::memdiag::TRIM_UNPINNED);
        hold(ui);
        return;
    }
    if release(ui) {
        return;
    }
    if f.above.get_untracked().is_some() || f.asked.get_untracked().is_some() {
        crate::memdiag::bump(&crate::memdiag::TRIM_UNPINNED);
        return;
    }
    let seen = f.seen.get_untracked();
    let (now, at, drawn) = ui.items.with_untracked(|l| {
        let now = first_drawn(f, l);
        let at = trim_to(l, now, seen, |i| laid(f, i.id));
        let drawn = if slack > 0 && at > now { l[now..].iter().map(weight).sum() } else { 0 };
        (now, at, drawn)
    });
    if slack > 0 && at > now && drawn <= DRAWN_MOST + slack {
        return;
    }
    let from = ui.items.with_untracked(|l| from_at(l, at));
    // Held at the old end only while views really go: a thread made again drew its last turns already, and is laid
    // out at no other height for being named so.
    if at > now {
        f.trimming.set(true);
        let_go(ui, now..at);
    }
    change(f.from, from);
}

/// The views of the items in `range` are let go: no longer read.
fn let_go(ui: Ui, range: std::ops::Range<usize>) {
    let f = ui.state::<Follow>();
    ui.items.with_untracked(|l| {
        f.views.update(|v| {
            for i in l.get(range).unwrap_or(&[]) {
                v.remove(&i.id);
            }
        })
    });
}

/// Read back while steps come: once those drawn under the viewport are [`TAIL_MOST`] blocks, the steps after them are
/// kept, not built, until 'N newer steps · Show' builds the next of them or the thread is read at its end again.
/// Nothing above the viewport changes, so the place read does not move.
fn hold(ui: Ui) {
    let f = ui.state::<Follow>();
    if f.stick.get_untracked() || f.until.get_untracked().is_some() {
        return;
    }
    let bottom = f.top.get_untracked() + f.seen.get_untracked();
    let last = ui.items.with_untracked(|l| {
        let now = first_drawn(f, l);
        let under = |i: &Item| laid(f, i.id) <= 0.0 || offset(f, i.id).is_none_or(|y| y >= bottom);
        // The last drawn is never a request that waits (it goes once taken in), nor the agent's question (drawn after
        // what is drawn all the same): what is kept after it is counted from the item [`last_kept`] names.
        full_under(l, now, l.len(), TAIL_MOST, under).then(|| last_kept(l)).flatten()
    });
    if last.is_some() {
        f.until.set(last);
    }
}

/// Read at its end again (the person pressed 'Jump to the latest', sent a question):
/// what was kept is built from its last steps by their weight, never all of it, what was drawn before them is let go,
/// and the thread goes to its end; [`fill`] draws more once laid out while they cover less than two screens. False:
/// nothing was kept.
fn release(ui: Ui) -> bool {
    let f = ui.state::<Follow>();
    if f.until.get_untracked().is_none() {
        return false;
    }
    // By weight alone: the steps kept are laid out nowhere, so what covers the screen ([`on_screen`]) would be all of
    // them.
    let (now, at, from) = ui.items.with_untracked(|l| {
        let now = first_drawn(f, l);
        let at = trimmed(l, now, DRAWN_MOST);
        (now, at, from_at(l, at))
    });
    if at > now {
        f.trimming.set(true);
        let_go(ui, now..at);
    }
    // At once: the list never draws from the old first item to the end. A page of earlier turns asked for is not
    // put above when it comes (it would draw the thread from its first item to the end).
    floem::reactive::batch(|| {
        change(f.from, from);
        f.until.set(None);
        change(f.asked, None);
    });
    f.fill.set(true);
    f.follow_on();
    true
}

/// An item of the thread is gone to at the person's press (a step of an answer, for a quote), so what they asked to
/// read is not left for the end. Not drawn, it is drawn from its step on, above what is drawn: the thread follows no
/// more, and the place read is kept until the scroll view pans to it. Drawn, the thread follows no more only if the
/// scroll view pans to it away from the end (it judges by the answer's own box, as it is laid out then): in view, it
/// moves nothing, and the thread still follows ([`gone_to`] once it is flashed). The move to it is not the person's,
/// and draws nothing more.
/// Kept under what is drawn (read back while steps came), its step alone is drawn, what was drawn let go: the
/// scroll view pans to it, and 'Jump to the latest' builds the thread's end.
pub(super) fn draw_item(ui: Ui, id: u64) {
    let f = ui.state::<Follow>();
    let to = ui.items.with_untracked(|l| {
        let n = l.iter().position(|i| i.id == id)?;
        let now = drawn_at(l, f.from.get_untracked());
        if n < now {
            return Some(Go::Above(from_at(l, step_at(l, n))));
        }
        let end = drawn_end(l, now, f.until.get_untracked());
        if n < end || l[n].kind.asks() {
            return None;
        }
        let s = step_at(l, n);
        let e = steps(l, l.len()).into_iter().find(|&k| k > n).unwrap_or(l.len());
        Some(Go::Kept { now, s, from: from_at(l, s), until: l[e - 1].id })
    });
    match to {
        Some(Go::Above(from)) => {
            change(f.stick, false);
            put_above(ui);
            change(f.from, from);
        }
        Some(Go::Kept { now, s, from, until }) => {
            change(f.stick, false);
            change(f.above, None);
            change(f.pending, false);
            let_go(ui, now..s.max(now));
            floem::reactive::batch(|| {
                change(f.from, from);
                f.until.set(Some(until));
            });
            change(f.going, true);
        }
        None => change(f.going, true),
    }
}

/// Where an item gone to is drawn from: above those drawn (from its step), or kept under them (its step alone).
enum Go {
    Above(Option<u64>),
    Kept { now: usize, s: usize, from: Option<u64>, until: u64 },
}

/// The item gone to was flashed: the scroll view panned to it by now, or it was in view. A move of the viewport is no
/// longer taken for that pan.
pub(super) fn gone_to(ui: Ui) {
    change(ui.state::<Follow>().going, false);
}

/// The phase a message of the session leads to (none: it does not change it).
pub fn phase_of(m: &Value, now: Phase) -> Option<Phase> {
    Some(match m["type"].as_str()? {
        "turn_start" => Phase::Working,
        "turn_end" => Phase::Idle,
        "text" if now != Phase::Idle => Phase::Writing,
        // A call or a question card shows itself how it stands.
        "tool_start" | "tool_waiting" | "ask" | "question" if now != Phase::Idle => Phase::Calling,
        "step_end" if now != Phase::Idle => Phase::Waiting,
        _ => return None,
    })
}

/// 'Show earlier (N more turns)'; drawn from within a turn, 'Show earlier (N more steps)', its steps kept before.
pub fn earlier_words(turns: i64, steps: i64) -> String {
    match (turns, steps) {
        (_, 1) => "Show earlier (1 more step)".into(),
        (_, s) if s > 1 => format!("Show earlier ({s} more steps)"),
        (1, _) => "Show earlier (1 more turn)".into(),
        (n, _) => format!("Show earlier ({n} more turns)"),
    }
}

impl Follow {
    fn scroll_to(self, y: f64) {
        let (n, _) = self.to.get_untracked();
        self.to.set((n + 1, y));
    }

    /// The content laid out `new` high: where the viewport goes (none: it stays).
    fn resized(self, new: f64) -> Option<f64> {
        self.resized_by(new, |id| offset(self, id))
    }

    /// The same, an item's place in the list read by `at`. What was put above is laid out in more than one pass (its
    /// words wrap once their width is known), and what grows under it meanwhile (words streamed, a call's card) is no
    /// part of it: the place is kept by how far the item read before it moved down in each pass, until the person
    /// scrolls. With that item not known, by all the content added. Followed, none is kept: to the end.
    fn resized_by(self, new: f64, at: impl Fn(u64) -> Option<f64>) -> Option<f64> {
        change(self.pending, false);
        if (new - self.content.get_untracked()).abs() < 0.5 {
            return None;
        }
        if self.trimming.get_untracked() {
            self.trimming.set(false);
            self.content.set(new);
            change(self.stick, true);
            return Some(new);
        }
        let stick = self.stick.get_untracked();
        let moved = self.above.get_untracked().map(|p| {
            let now = p.at.and_then(&at);
            let by = now.map_or(new - p.content, |y| y - p.y);
            (by, Place { y: now.unwrap_or(p.y), content: new, ..p })
        });
        self.content.set(new);
        let Some((by, place)) = moved.filter(|_| !stick) else {
            change(self.above, None);
            return scrolled(self.top.get_untracked(), stick, None, new);
        };
        self.above.set(Some(place));
        if by.abs() < 0.5 {
            return None;
        }
        let to = scrolled(self.top.get_untracked(), stick, Some(by), new);
        if let Some(y) = to {
            change(self.top, y);
        }
        to
    }

    /// The viewport moved or changed size (`r`, as the scroll view says it; by the person: `hand`), within content
    /// `laid` high as it is laid out now: whether it still follows, and where it goes (none: it stays).
    fn moved(self, r: Rect, laid: f64, hand: bool) -> Option<f64> {
        let old = self.top.get_untracked();
        let seen = self.seen.get_untracked();
        let first = seen <= 0.0;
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
            if !self.pending.get_untracked() {
                change(self.above, None);
            }
        }
        let was = self.stick.get_untracked();
        // While steps are kept under what is drawn (read back while they came, a step kept gone to), the end of what
        // is drawn is not the thread's end: no viewport that comes there reads it at its end again, not even the
        // person's own scroll (that would jump past every step kept, with nothing said): 'N newer steps · Show' builds
        // the next of them, 'Jump to the latest' the end. After 'Show' over an answer's earlier blocks, only the
        // person's own scroll to the end reads it there again, never a viewport that comes to it otherwise (the list
        // laid out short, clamped, the window made larger).
        let kept = self.until.get_untracked().is_some();
        let stick = stays(was, hand, old, r.y0, r.height(), laid) && (was || !self.held() || (hand && !kept));
        change(self.stick, stick);
        if stick {
            change(self.shown, false);
        }
        // Followed, but the viewport changed size (a bar over the box, the window), was moved down short of the end, is
        // a new scroll view's first, or was moved up by other than the person while a turn runs (what streams is
        // followed): to the end again. Moved up by other than the person while no turn runs (a view in it given the
        // keys and panned to, the Edit box of the last question under a long answer), it stays where the view is seen:
        // nothing comes meanwhile, and what grows next takes it to the end ([`Follow::resized`]).
        let panned = !hand && r.y0 < old - 0.5 && !first && self.phase.get_untracked() == Phase::Idle;
        // A viewport made shorter goes to the end however little it lost: the box grows a line at a time, each less
        // than NEAR_END, and the last lines would end under it.
        let shrunk = !first && r.height() < seen - 0.5 && laid - r.y1 > 0.5;
        (stick && !panned && (shrunk || !near_end(r.y0, r.height(), laid))).then_some(laid)
    }

    /// Read back so that only the person reads it at its end again: steps are kept under what is drawn, or an
    /// answer's earlier blocks were shown.
    fn held(self) -> bool {
        self.until.get_untracked().is_some() || self.shown.get_untracked()
    }

    /// Whether 'Jump to the latest' is shown (tracked): scrolled up from the end, or steps kept under what is drawn
    /// (a step kept gone to is drawn alone, and may be shorter than the viewport).
    fn away(self) -> bool {
        self.until.with(Option::is_some) || (!self.stick.get() && self.content.get() > self.seen.get() + NEAR_END)
    }

    /// To the end, and following again.
    fn follow_on(self) {
        change(self.stick, true);
        change(self.shown, false);
        change(self.restore, None);
        change(self.going, false);
        self.scroll_to(self.content.get_untracked().max(1.0e7));
    }

    /// The thread's scroll view was built again (the Agent's dock group showed another of its views and this one
    /// again, the view moved or docked elsewhere): a new viewport at the top of a list laid out anew, while this state
    /// still holds where the old one was. What the person left is resumed, not taken from that first viewport:
    /// followed, the thread goes to its end and follows on; read back, it goes back to where it was read ([`restore`])
    /// as the new view is laid out. Nothing is kept from what was put above (its layout is gone). An item being gone to
    /// still is (Show in chat reveals the thread and goes to a step in one press, before the view is built again): the
    /// new view is flashed and pans to it once laid out, which is not taken for a move back to the end.
    fn rebuilt(self) {
        let (stick, top) = (self.stick.get_untracked(), self.top.get_untracked());
        change(self.above, None);
        change(self.pending, false);
        // Laid out anew: its first height is told as new, and its first viewport as the first.
        self.content.set(0.0);
        self.seen.set(0.0);
        if stick {
            change(self.restore, None);
            self.scroll_to(1.0e7);
        } else {
            self.restore.set(Some(top));
            self.scroll_to(top);
        }
    }
}

/// What is sent from the box is read where it is answered: the thread goes to its end and follows again (a command's
/// answer, which has no question in the thread, is seen too).
pub(super) fn follow(ui: Ui) {
    if !release(ui) {
        ui.state::<Follow>().follow_on();
    }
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
            let items = dyn_stack(
                move || {
                    f.from.track();
                    let until = f.until.get();
                    ui.items.with(|l| {
                        let now = first_drawn(f, l);
                        drawn_items(l, now, drawn_end(l, now, until))
                    })
                },
                |i: &Item| i.id,
                move |i: Item| {
                    let id = i.id;
                    let view = item(ui, i, send.clone()).into_any();
                    let at = view.id();
                    f.views.update(|v| {
                        v.insert(id, at);
                    });
                    view
                },
            )
            .style(|s| s.flex_col().width_full().gap(GAP));
            f.stack.set(Some(items.id()));
            let list = v_stack((earlier_row(ui, ask), items, newer_row(ui), tail(ui)))
                .on_resize(move |r: Rect| list_laid(ui, r.height()))
                .style(|s| {
                    s.flex_col()
                        .width_full()
                        .min_width(0.0)
                        .max_width(look::COLUMN + 2.0 * EDGE)
                        .padding_horiz(EDGE)
                        .padding_vert(12.0)
                        .gap(GAP)
                });
            let list_id = list.id();
            // The column, centred in a wider panel; the scroll bar stays at the panel's edge.
            let list = floem::views::container(list).style(|s| s.width_full().min_width(0.0).justify_center());
            // Built again (shown again in its dock group, moved): resumed as the person left it, once laid out.
            f.rebuilt();
            let view = scroll(list)
                // A press in the thread (a block's Wrap Lines, a selection) is the person's: the place is no longer
                // kept from what was put above, nor gone back to in a view built again.
                .on_event_cont(floem::event::EventListener::PointerDown, move |_| {
                    change(f.above, None);
                    change(f.restore, None);
                })
                // Told whether the person moved it (their wheel or touchpad, the scroll bar): only they stop it
                // following.
                .on_scroll_by(move |r: Rect, hand| scrolled_to(ui, r, list_id.get_size(), hand))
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

/// The thread's list laid out `height` high: where the viewport goes, and in a thread made again, whether more of it is
/// drawn ([`fill`]).
fn list_laid(ui: Ui, height: f64) {
    let f = ui.state::<Follow>();
    if let Some(y) = f.resized(height) {
        f.scroll_to(y);
    } else if let Some(at) = f.restore.get_untracked()
        && (f.top.get_untracked() - at).abs() >= 1.0
    {
        // Built again while read back, laid out in more than one pass (its words wrap once their width is known, a
        // picture comes): where it was read, again at each pass until the viewport is there. Laid out shorter than
        // that (at another width), the viewport is held at the end, and goes down with what grows until it is there.
        f.scroll_to(at);
    }
    fill(ui);
}

/// A thread made again (`state`: a session opened again, a face that came late) is drawn from its last steps by their
/// weight before any of it is laid out, and a few heavy steps can be a short part of a screen (a call's output weighs
/// up to 4 KB, and its card is a line). Once it is laid out, the steps before them are drawn too, as many as the
/// steps drawn are high on average but never more than weigh [`DRAWN_MOST`] at a pass (the steps above can be of
/// another kind: a long answer is thousands of px), and again at each pass laid out, until those drawn cover the
/// viewport and a screen above it, as a trim keeps them ([`on_screen`]), or none is kept. Only while it is followed:
/// the person scrolling ends it.
fn fill(ui: Ui) {
    let f = ui.state::<Follow>();
    if !f.fill.get_untracked() {
        return;
    }
    let (seen, content) = (f.seen.get_untracked(), f.content.get_untracked());
    // Not in a viewport yet: once it is.
    if seen <= 0.0 || content <= 0.0 {
        return;
    }
    let more = (f.stick.get_untracked() && f.asked.get_untracked().is_none() && content < 2.0 * seen)
        .then(|| {
            ui.items.with_untracked(|l| {
                let at = drawn_at(l, f.from.get_untracked());
                let kept = steps(l, at);
                let drawn = steps(l, l.len()).len() - kept.len();
                let each = content / drawn.max(1) as f64;
                let more = ((2.0 * seen - content) / each).ceil().max(1.0) as usize;
                // By count, at most the most by weight: the next pass laid out measures again.
                (at > 0).then(|| from_at(l, kept[kept.len().saturating_sub(more)].max(revealed(l, at, DRAWN_MOST))))
            })
        })
        .flatten();
    match more {
        Some(from) => change(f.from, from),
        None => f.fill.set(false),
    }
}

/// The thread made again is drawn from where it is: the views kept are those of the items it draws (an item made
/// from the same messages as before is that item, and its view is kept as it was: not built again, so not told
/// again; the others' are gone), and `from` names its first, as the list reads it, before anything trims it.
fn made_again(ui: Ui) {
    let f = ui.state::<Follow>();
    let (at, drawn): (usize, std::collections::HashSet<u64>) = ui.items.with_untracked(|l| {
        let at = first_drawn(f, l);
        (at, l[at..].iter().map(|i| i.id).collect())
    });
    f.views.update(|v| v.retain(|id, _| drawn.contains(id)));
    // No longer made: what the list draws is what `from` says, so a trim that cuts it lets those views go.
    f.made.set(false);
    change(f.from, ui.items.with_untracked(|l| from_at(l, at)));
}

/// The thread's viewport moved or changed size (`r`; by the person: `hand`), within the list as laid out now (`size`;
/// none: not laid out, its height as last told): whether it still follows and where it goes; read back by the person
/// up to within a screen of its top, the steps kept above are drawn (the session's earlier turns are asked for by
/// 'Show earlier' only).
///
/// The height is the list's as laid out when the scroll view holds the viewport within it: the scroll view says where
/// it is before the list says its new height (`on_resize`, after it), so the height last told is a pass old when the
/// list shrank under it.
fn scrolled_to(ui: Ui, r: Rect, size: Option<floem::kurbo::Size>, hand: bool) {
    let f = ui.state::<Follow>();
    let laid = size.map_or(f.content.get_untracked(), |s| s.height);
    // A scroll view built again while read back, being laid out: its moves are its own until it is where it was read.
    if let Some(at) = f.restore.get_untracked() {
        if !hand {
            let (first, old) = (f.seen.get_untracked() <= 0.0, f.top.get_untracked());
            change(f.top, r.y0);
            change(f.seen, r.height());
            // Where the scroll view holds a viewport sent there: at the place, or at the end of a list too short for
            // it. Its first viewport is at the top; one that only changed size (the box's draft wrapped, the view
            // given its size late) did not move. Anywhere else, something else moved it (a view given the keys and
            // panned to, the place kept from what was put above): the place is gone back to no more.
            let held = (r.y0 - at.min(laid - r.height()).max(0.0)).abs() < 1.0 || (r.y0 - old).abs() < 0.5;
            if (r.y0 - at).abs() < 1.0 || !(first || held) {
                f.restore.set(None);
            }
            return;
        }
        f.restore.set(None);
    }
    // An item drawn already being gone to, and the scroll view pans to it away from the end: the thread follows no
    // more, so it is not taken back to the end from what the person asked to read. Not a scroll view's first viewport
    // (built again, at its top before it is sent to the end): that is no pan.
    if !hand
        && f.going.get_untracked()
        && f.seen.get_untracked() > 0.0
        && (r.y0 - f.top.get_untracked()).abs() >= 0.5
        && !near_end(r.y0, r.height(), laid)
    {
        f.going.set(false);
        change(f.stick, false);
    }
    if hand {
        change(f.going, false);
        // Held with nothing kept after what is drawn (the tail filled as it came, nothing after it yet, an agent's
        // question last or not): no 'N newer steps · Show' stands there, and the person's scroll to the end reads it
        // there again.
        if let Some(until) = f.until.get_untracked()
            && ui.items.with_untracked(|l| kept_from(f, l, until) == 0)
        {
            f.until.set(None);
        }
    }
    // Only the person moving up reads back: a clamp to content that shrank, a view panned to as it takes the keys, a
    // quote's answer gone to draw nothing more.
    let up = hand && r.y0 < f.top.get_untracked() - 0.5;
    let first = f.seen.get_untracked() <= 0.0;
    let was = f.stick.get_untracked();
    if let Some(y) = f.moved(r, laid, hand) {
        f.scroll_to(y);
    }
    // Read at its end again while steps after what is drawn were kept, they are built. (Scrolling down to what is
    // drawn does not read it there while they are kept: 'N newer steps · Show' is there.)
    if f.stick.get_untracked() && release(ui) {
        return;
    }
    // Read at its end again by the person's own scroll, nothing kept, no turn running: no message comes to let go of
    // what was built while it was read back ('N newer steps · Show' pressed to the end, steps shown above), so it
    // goes now, as 'Jump to the latest' lets it go.
    if hand && !was && f.stick.get_untracked() && f.phase.get_untracked() == Phase::Idle {
        trim(ui, 0);
    }
    // Its first viewport: a thread made again draws more if it covers too little of it; scrolled up, it does not.
    if first || !f.stick.get_untracked() {
        fill(ui);
    }
    if up && r.y0 < r.height() && !f.stick.get_untracked() && !f.pending.get_untracked() {
        reveal(ui);
    }
}

/// Views are put above those drawn: the place read is kept by the first drawn now, once they are laid out. Some put
/// above before and not laid out yet (a wheel's reveal, then 'Show earlier' or a quote gone to in the same frame): it
/// is still kept by the item it was, which is laid out where it was read; the first drawn now is not laid out yet.
fn put_above(ui: Ui) {
    let f = ui.state::<Follow>();
    if f.pending.get_untracked() && f.above.get_untracked().is_some() {
        return;
    }
    let first = ui.items.with_untracked(|l| l.get(drawn_at(l, f.from.get_untracked())).map(|i| i.id));
    let laid = first.and_then(|id| Some((id, offset(f, id)?)));
    let content = f.content.get_untracked();
    f.above.set(Some(Place { at: laid.map(|(id, _)| id), y: laid.map_or(0.0, |(_, y)| y), content }));
    f.pending.set(true);
}

/// 'Show earlier (N more turns)' over the first turn drawn, while there are turns before it.
fn earlier_row(ui: Ui, send: Send) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    // The turns kept here before those drawn (and the steps of one drawn from within), and the session's before.
    let kept = floem::reactive::create_memo(move |_| {
        let from = f.from.get();
        ui.items.with(|l| {
            let at = drawn_at(l, from);
            (kept_turns(l, at), kept_steps(l, at))
        })
    });
    let words = move || {
        let (turns, steps) = kept.get();
        if f.asked.get().is_some() { "Loading…".to_string() } else { earlier_words(f.earlier.get() + turns, steps) }
    };
    control(t, label(words), move || show_earlier(ui, &send)).style(move |s| {
        let t = t.get();
        s.apply_if(f.earlier.get() + kept.get().0 <= 0, |s| s.hide())
            .margin_horiz(floem::unit::PxPctAuto::Auto)
            .font_size(12.0)
            .color(t.link)
            .hover(|s| s.color(t.link_active))
    })
}

/// The steps kept here before those drawn that weigh the most, drawn (the place read kept). False: none is kept.
fn reveal(ui: Ui) -> bool {
    let f = ui.state::<Follow>();
    if f.asked.get_untracked().is_some() {
        return false;
    }
    let kept = ui.items.with_untracked(|l| {
        let at = drawn_at(l, f.from.get_untracked());
        let to = revealed(l, at, DRAWN_MOST);
        (to < at).then(|| from_at(l, to))
    });
    let Some(from) = kept else { return false };
    put_above(ui);
    change(f.from, from);
    true
}

/// 'Show earlier' pressed: the steps kept here before those drawn are drawn (the place read kept), else the session
/// is asked for the page before the first.
fn show_earlier(ui: Ui, send: &Send) {
    let f = ui.state::<Follow>();
    if f.asked.get_untracked().is_some() || reveal(ui) {
        return;
    }
    let before = f.first_turn.get_untracked();
    f.asked.set(Some(before));
    send(json!({"type": "older", "before_turn": before}));
}

/// The steps kept under those drawn while the thread is read back (none but while some are kept), followed.
fn kept_under(ui: Ui) -> floem::reactive::Memo<usize> {
    let f = ui.state::<Follow>();
    floem::reactive::create_memo(move |_| {
        let Some(until) = f.until.get() else { return 0 };
        f.from.track();
        ui.items.with(|l| kept_from(f, l, until))
    })
}

/// The steps kept under those drawn while they end at the item `until` names.
fn kept_from(f: Follow, items: &[Item], until: u64) -> usize {
    kept_after(items, drawn_end(items, first_drawn(f, items), Some(until)))
}

/// 'N newer steps · Show', under the steps drawn while steps that came after them are kept (read back while they
/// came): the next of them, some [`TAIL_MOST`] blocks, are built under those drawn, so the place read does not move.
/// Room is kept under it for 'Jump to the latest', drawn over the thread's bottom meanwhile.
fn newer_row(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let kept = kept_under(ui);
    let words = move || match kept.get() {
        1 => "1 newer step · Show".to_string(),
        n => format!("{n} newer steps · Show"),
    };
    crate::widgets::pressable(label(words), move || show_newer(ui)).style(move |s| {
        look::quiet_row(s, &t.get()).margin_bottom(look::H_MD + 8.0).apply_if(kept.get() == 0, |s| s.hide())
    })
}

/// 'N newer steps · Show' pressed: the next steps kept are built under those drawn, the thread still read back where
/// it is; the last of them built, none is kept.
fn show_newer(ui: Ui) {
    let f = ui.state::<Follow>();
    let Some(until) = f.until.get_untracked() else { return };
    let next = ui.items.with_untracked(|l| {
        let now = first_drawn(f, l);
        newer_until(l, drawn_end(l, now, Some(until)), TAIL_MOST)
    });
    f.until.set(next);
}

/// 'Jump to the latest', over the thread's bottom while it is scrolled up from its end.
fn jump(ui: Ui) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    let away = floem::reactive::create_memo(move |_| f.away());
    // Back at the end, the steps read back up to are let go again, as when the turn's next step ends.
    let back = move || {
        change(f.above, None);
        change(f.pending, false);
        f.follow_on();
        trim(ui, 0);
    };
    control(t, h_stack((icon("arrow-down", 14.0), label(|| "Jump to the latest"))), back).style(move |s| {
        let t = t.get();
        s.apply_if(!away.get(), |s| s.hide())
            .position(Position::Absolute)
            .inset_bottom(10.0)
            .inset_left_pct(50.0)
            .margin_left(-70.0)
            .width(140.0)
            .height(look::H_MD)
            .justify_center()
            .items_center()
            .gap(4.0)
            .font_size(12.0)
            // R_XL is half the height: a pill.
            .border_radius(look::R_XL)
            .border(1.0)
            .border_color(t.widget_border)
            .background(t.button2_bg)
            .color(t.button2_fg)
            .cursor(CursorStyle::Pointer)
            .hover(|s| s.background(t.button2_hover))
    })
}

/// Under the last item while a turn runs: 'Working… 12 s', the block of words being written, 'Waiting for the
/// model… 12 s' (how long the turn has run, moved on by the same tick).
fn tail(ui: Ui) -> impl IntoView {
    let (f, t) = (ui.state::<Follow>(), ui.colors);
    let kept = kept_under(ui);
    let took = move || super::timer::running(ui).map(|w| format!("  {w}")).unwrap_or_default();
    let words = move || match f.phase.get() {
        Phase::Idle | Phase::Calling => String::new(),
        Phase::Working => {
            f.tick.track();
            format!("Working…{}", took())
        }
        Phase::Writing => if f.tick.get() % 2 == 0 { "▋" } else { " " }.into(),
        Phase::Waiting => format!("Waiting for the model{:<3}{}", ".".repeat(1 + (f.tick.get() % 3) as usize), took()),
    };
    label(words).style(move |s| {
        let t = t.get();
        s.apply_if(tail_hidden(ui, kept), |s| s.hide()).font_size(12.0).color(t.desc).min_height(16.0)
    })
}

/// Whether the tail is hidden (tracked): no turn runs, or it waits on a call; or steps are kept under those drawn
/// (`kept`: it says where the thread's end stands, and that is not under them). Held with none kept yet, it is shown.
fn tail_hidden(ui: Ui, kept: floem::reactive::Memo<usize>) -> bool {
    let f = ui.state::<Follow>();
    matches!(f.phase.get(), Phase::Idle | Phase::Calling) || kept.get() > 0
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

/// Every message as Copy All gives them, as VS Code's: each after who said it, a blank line between two. An
/// answer's steps are one message: their words one after another, after the model that wrote its last.
pub fn all_text(items: &[Item]) -> String {
    let mut said: Vec<(String, String)> = Vec::new();
    let mut answering = false;
    for i in items {
        match &i.kind {
            Kind::User(q) => {
                answering = false;
                if !q.note {
                    said.push(("You".into(), words_of(i).unwrap_or_default()));
                }
            }
            Kind::Assistant(a) => {
                if !answering {
                    said.push(("Agent".into(), String::new()));
                    answering = true;
                }
                if let Some((who, all)) = said.last_mut() {
                    a.model.with_untracked(|m| {
                        if !m.is_empty() {
                            who.clone_from(m);
                        }
                    });
                    a.text.with_untracked(|t| add_words(all, t));
                }
            }
            _ => {}
        }
    }
    said.iter().map(|(who, words)| format!("{who}: {}", words.trim_end())).collect::<Vec<_>>().join("\n\n")
}

/// A step's words after those of the steps before it, a blank line between.
fn add_words(all: &mut String, words: &str) {
    let words = words.trim_end();
    if !words.is_empty() {
        if !all.is_empty() {
            all.push_str("\n\n");
        }
        all.push_str(words);
    }
}

/// The words of the answer that the step `id` is part of: its turn's steps, from its request to the next, a message
/// read meanwhile within it ([`turn_of`]; none: no such item).
pub fn answer_words(items: &[Item], id: u64) -> Option<String> {
    let at = items.iter().position(|i| i.id == id)?;
    let mut all = String::new();
    for i in &items[turn_of(items, at)] {
        if let Kind::Assistant(a) = &i.kind {
            a.text.with_untracked(|t| add_words(&mut all, t));
        }
    }
    Some(all)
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
            let acts = !question.note;
            let own = with_menu(ui, i.id, super::question::bubble(ui, question).into_any());
            let around = around_item(ui, &send, ItemSlot::QuestionTop, own, ItemSlot::QuestionFoot, &i);
            super::actions::hovering(ui, i.id, acts, around)
        }
        Kind::Assistant(answer) => {
            // A step whose calls are all in the line of the step before it, and that says nothing, takes no room (but
            // the last of a turn that is over, which has what is under a turn under it), and has no views of its own
            // meanwhile: a run of hundreds of such steps is one step of the thread, never let go while it is the last,
            // so each would keep its views. What is open in it is its signals', so it is built as it was left.
            let me = i.clone();
            let drawn = floem::reactive::create_memo(move |_| super::tools::drawn(ui, &me));
            let views = dyn_container(
                move || drawn.get(),
                move |drawn| {
                    if !drawn {
                        return floem::views::empty().into_any();
                    }
                    let flashed = super::answer::view(ui, answer, send.clone()).into_any();
                    let own = super::question::flashable(ui, i.id, flashed);
                    let all =
                        around_item(ui, &send, ItemSlot::AnswerTop, with_menu(ui, i.id, own), ItemSlot::AnswerFoot, &i);
                    // The pointer over it draws its footer's actions (`answer.rs`), as a request's.
                    super::actions::hovering(ui, i.id, false, all)
                },
            )
            .style(|s| s.width_full().min_width(0.0));
            floem::views::container(views)
                .style(move |s| s.width_full().min_width(0.0).apply_if(!drawn.get(), |s| s.hide()))
                .into_any()
        }
        Kind::Compaction { .. } => super::compaction::view(ui, send, &i),
        Kind::Notice(text) => label(move || text.clone())
            .style(move |s| s.color(t.get().desc).font_size(12.0).line_height(1.4).text_overflow(TextOverflow::Wrap))
            .into_any(),
        // A calm row tinted with the error's colour (over either dock's background, so not mixed into one), its
        // words whole.
        Kind::Error(text) => h_stack((
            icon("error", 16.0).style(move |s| s.color(t.get().error).flex_shrink(0.0_f32)),
            label(move || text.clone()).style(move |s| {
                s.color(t.get().error).min_width(0.0).line_height(1.4).text_overflow(TextOverflow::Wrap)
            }),
        ))
        .style(move |s| {
            s.gap(6.0)
                .items_start()
                .width_full()
                .min_width(0.0)
                .padding_vert(8.0)
                .padding_horiz(10.0)
                .border_radius(look::R_LG)
                .background(t.get().error.multiply_alpha(ERROR_TINT))
        })
        .into_any(),
        Kind::Ask { id, asked, answer } => super::ask::card(ui, send, id, asked, answer).into_any(),
        Kind::Questions { id, asked } => super::ask_person::card(ui, send, id, asked),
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
    crate::ext::after("thread", |ui, m, _| match m["type"].as_str() {
        Some("state" | "user" | "turn_end") => {
            if m["type"] == "state" {
                made_again(ui);
            }
            trim(ui, 0);
        }
        // A step of the running turn ended: its oldest steps go, a quarter of the most at a time.
        Some("step_end") => trim(ui, DRAWN_MOST / 4),
        _ => {}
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
    match m["type"].as_str().unwrap_or("") {
        "notice" => {
            let t = s("text");
            // A request taken in mid-turn is drawn as its bubble; a skipped thinking by its block ("Answering
            // now…"), whose answer then goes on in the same item.
            if (t.starts_with("› ") && t.ends_with("(sent while it worked)")) || t.starts_with("Thinking skipped") {
                return false;
            }
            // During a turn, over the step being written; else (between two steps too) a line of its own.
            let writing = ui.last_step().and_then(|i| match i.kind {
                Kind::Assistant(a) if !a.ended.get_untracked() => Some(a),
                _ => None,
            });
            let starting = ui.items.with_untracked(|l| matches!(l.last(), Some(Item { kind: Kind::User(_), .. })));
            match writing {
                Some(answer) if f.phase.get_untracked() != Phase::Idle => answer.notices.update(|l| l.push(t)),
                // Before the turn's first step: over it.
                None if f.phase.get_untracked() != Phase::Idle && starting => {
                    if let Kind::Assistant(answer) = ui.step().kind {
                        answer.notices.update(|l| l.push(t));
                    }
                }
                _ => ui.push(Kind::Notice(t)),
            }
        }
        // The thread made again: from its end, with what comes before it.
        "state" => {
            change(f.earlier, m["earlier"].as_i64().unwrap_or(0));
            change(f.first_turn, m["first_turn"].as_i64().unwrap_or(1));
            change(f.asked, None);
            change(f.above, None);
            change(f.pending, false);
            // Made first: what draws the thread, told `from` is gone, still holds the old items, and must draw only
            // their last steps, never every step kept, and above them those still built from the item drawn first
            // now if it is found again ([`first_drawn`]). Once the thread holds the new items, `from` says it again.
            let first = ui.items.with_untracked(|l| l.get(drawn_at(l, f.from.get_untracked())).map(|i| i.id));
            f.again.set(first);
            f.made.set(true);
            f.fill.set(true);
            // At once: the list is not built from the old items to the end before it is told `from` is gone.
            floem::reactive::batch(|| {
                change(f.until, None);
                change(f.from, None);
            });
            change(f.phase, if m["running"] == true { Phase::Working } else { Phase::Idle });
            f.follow_on();
        }
        // A question sent from here is read where it is answered.
        "user" if m["replay"] != true && m["carried"] != true => f.follow_on(),
        "older" if f.asked.get_untracked().is_some() && m["before_turn"].as_i64() == f.asked.get_untracked() => {
            let mut older = super::stream::older_of(ui, m);
            let earlier = m["earlier"].as_i64().unwrap_or(0);
            change(f.earlier, earlier);
            change(f.first_turn, m["first_turn"].as_i64().unwrap_or(1));
            f.asked.set(None);
            if !older.is_empty() {
                put_above(ui);
                // Asked for only once every turn kept was drawn: all of them are, the earlier ones too.
                change(f.from, None);
                ui.items.update(|l| {
                    older.append(l);
                    *l = older;
                });
                // The lines worked out over the whole thread: a step of calls only first in what was drawn joins the
                // line of the older page's last step as it would have, read whole.
                ui.items.with_untracked(|l| super::tools::join_all(l));
            }
        }
        _ => {}
    }
    // Followed (a question sent from here too), no place read is kept: the thread goes to its end, and its steps may
    // go again. Read back, the place is kept through what more is said, which grows under it.
    if f.stick.get_untracked()
        && matches!(m["type"].as_str(), Some("text" | "reasoning" | "user" | "tool_start" | "turn_end" | "notice"))
    {
        change(f.above, None);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How high each item is laid out in a test (none: as its view says, which a test has not laid out).
        pub static HEIGHT: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    }

    /// The list as laid out `h` high.
    fn laid_out(h: f64) -> Option<floem::kurbo::Size> {
        Some(floem::kurbo::Size::new(800.0, h))
    }

    #[test]
    fn earlier_turns_keep_the_place_read_through_each_pass_of_their_layout() {
        let f = Ui::new().state::<Follow>();
        // Put above a thread 2000 high read from its top: laid out 30000 high, then wrapped to 31000, then 'Show
        // earlier' gone (34 less). Each pass moves the place by what it changed.
        change(f.stick, false);
        f.content.set(2000.0);
        f.above.set(Some(Place { at: None, y: 0.0, content: 2000.0 }));
        assert_eq!(f.resized(30000.0), Some(28000.0));
        assert_eq!(f.resized(31000.0), Some(29000.0));
        assert_eq!(f.resized(30966.0), Some(28966.0));
        // The person scrolled (or more was said): content that grows no longer moves the place.
        f.above.set(None);
        assert_eq!(f.resized(32000.0), None);
    }

    #[test]
    fn the_place_read_is_kept_by_the_item_read_before_not_by_what_grows_under_it() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let f = ui.state::<Follow>();
        // Read 500 px down a thread 2000 high, scrolled up from its end; steps are put above the first drawn (item 9,
        // 40 px down the list).
        change(f.stick, false);
        f.content.set(2000.0);
        f.top.set(500.0);
        f.above.set(Some(Place { at: Some(9), y: 40.0, content: 2000.0 }));
        f.pending.set(true);
        let at = |y: f64| move |id: u64| (id == 9).then_some(y);
        // Laid out: 3000 px of steps above it, and in the same pass a call's card 200 px high opened under it.
        assert_eq!(f.resized_by(5200.0, at(3040.0)), Some(3500.0));
        // More said: the place is still kept. The steps' words wrap in a second pass (300 px more above it) while more
        // streams under it (100 px).
        take(ui, &json!({"type": "text", "delta": "More."}), &send);
        assert_eq!(f.resized_by(5600.0, at(3340.0)), Some(3800.0));
        // Only more under it: what is read stays where it is.
        assert_eq!(f.resized_by(5900.0, at(3340.0)), None);
        assert_eq!(f.top.get_untracked(), 3800.0);
        // That item's view not known: by all the content added.
        f.above.set(Some(Place { at: Some(9), y: 3340.0, content: 5900.0 }));
        assert_eq!(f.resized_by(6000.0, |_| None), Some(3900.0));
        // Followed: no place kept, to the end.
        change(f.stick, true);
        assert_eq!(f.resized_by(6500.0, at(3340.0)), Some(6500.0));
        assert_eq!(f.above.get_untracked(), None);
    }

    #[test]
    fn the_thread_follows_only_while_it_is_read_within_80_px_of_its_end() {
        assert!(near_end(920.0, 500.0, 1500.0), "80 px short of the end");
        assert!(!near_end(900.0, 500.0, 1500.0), "100 px up");
        assert!(near_end(0.0, 500.0, 300.0), "all of it seen");
        // It grows: to the new end while read there, nowhere when scrolled up.
        assert_eq!(scrolled(1000.0, true, None, 1800.0), Some(1800.0));
        assert_eq!(scrolled(200.0, false, None, 1800.0), None);
        // Turns put above what is read: the place is kept by how far that moved down; followed, to the end.
        assert_eq!(scrolled(40.0, false, Some(2500.0), 4000.0), Some(2540.0));
        assert_eq!(scrolled(0.0, true, Some(2500.0), 4000.0), Some(4000.0));
        // A bar over the box makes the viewport 120 px shorter: still followed. Scrolled up by the person: not.
        assert!(stays(true, false, 1000.0, 1000.0, 380.0, 1500.0));
        assert!(!stays(true, true, 1000.0, 700.0, 500.0, 1500.0));
        assert!(stays(false, true, 700.0, 960.0, 500.0, 1500.0), "back down at the end: followed again");
        // One wheel step up (40 px) while following, still within 80 px of the end: it follows no more, so the next
        // streamed piece does not pull the reader down again.
        assert!(!stays(true, true, 1000.0, 960.0, 500.0, 1500.0));
        // The content shrank under a followed thread, its top held at the very end: still followed.
        assert!(stays(true, true, 1000.0, 900.0, 500.0, 1400.0));
        // Scrolled up, more streamed below: not followed until the reader comes back down.
        assert!(!stays(false, false, 960.0, 960.0, 500.0, 1800.0));
        // Moved up by other than the person (a view panned to as it takes the keys, a clamp, a new scroll view at its
        // top), however far: still followed. Not followed, such a move does not follow either.
        assert!(stays(true, false, 1000.0, 0.0, 500.0, 1500.0));
        assert!(!stays(false, false, 1000.0, 300.0, 500.0, 1500.0));
    }

    /// A rect of the viewport at `top`, `seen` high.
    fn viewport(top: f64, seen: f64) -> Rect {
        Rect::new(0.0, top, 800.0, top + seen)
    }

    #[test]
    fn a_followed_thread_stays_followed_over_many_steps_though_it_shrinks_before_its_new_height_is_told() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let seen = 624.0;
        // The scroll view says where the viewport is, with the list as laid out then (as `on_scroll` does), and
        // whether the person moved it: whether the thread was then sent somewhere.
        let by = |top: f64, laid: f64, hand: bool| {
            let (asked, _) = f.to.get_untracked();
            scrolled_to(ui, viewport(top, seen), laid_out(laid), hand);
            f.to.get_untracked().0 != asked
        };
        let scrolled = |top: f64, laid: f64| by(top, laid, false);
        // A thread taller than its viewport, read at its end.
        let mut content = 2000.0;
        assert_eq!(f.resized(content), Some(content));
        assert!(!scrolled(content - seen, content));
        for step in 0..300 {
            // A paragraph streams: the list grows, says so, and is taken to its end; the scroll view says where.
            for _ in 0..5 {
                content += 19.5;
                let y = f.resized(content).expect("followed: to the new end");
                assert!(!scrolled(y - seen, content));
            }
            // Its call begins and the line under the thread goes (48 px less): the scroll view holds the viewport
            // within the shorter content and says so first, with the list as laid out; the list's new height is told
            // after it.
            content -= 48.0;
            assert!(!scrolled(content - seen, content));
            assert_eq!(f.resized(content), Some(content));
            // Two ended calls fold into one line (30 px less), told the same way.
            content -= 30.0;
            scrolled(content - seen, content);
            f.resized(content);
            assert!(f.stick.get_untracked(), "followed after step {step}");
        }
        // One wheel step up is still the person reading back.
        assert!(!by(content - seen - 40.0, content, true));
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
    fn a_long_thread_draws_only_its_last_steps_by_their_weight_and_whole() {
        let ui = Ui::new();
        // Six turns of 20 KB answers: the last two (41 KB) are drawn, a third would weigh more than 48 KB.
        let l = turns(ui, 6, 20 * 1024);
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), 8);
        assert_eq!(kept_turns(&l, 8), 4);
        // What is not drawn stays so until asked for; 'Show earlier' draws as much again before.
        assert_eq!(trimmed(&l, 10, DRAWN_MOST), 10);
        assert_eq!(revealed(&l, 8, DRAWN_MOST), 4);
        assert_eq!(revealed(&l, 2, DRAWN_MOST), 0);
        // Short turns are all drawn; one step heavier than the most is drawn all the same, its request not.
        assert_eq!(trimmed(&turns(ui, 30, 300), 0, DRAWN_MOST), 0);
        let one = turns(ui, 3, 100 * 1024);
        assert_eq!(trimmed(&one, 0, DRAWN_MOST), 5);
        assert_eq!(drawn_at(&one, Some(5)), 4);
        assert_eq!(drawn_at(&one, Some(99)), 0, "an item gone: all are drawn");
        assert_eq!(trimmed(&[], 0, DRAWN_MOST), 0);
    }

    #[test]
    fn a_line_of_calls_is_never_cut_from_the_step_it_is_drawn_in_when_steps_are_let_go_or_drawn_again() {
        let ui = Ui::new();
        let step = |words: &str, output: usize| {
            let item = Item { id: ui.id(), kind: Kind::assistant(ui.scope) };
            if let Kind::Assistant(a) = &item.kind {
                a.text.set(words.into());
                a.tools.set(vec![crate::model::Tool {
                    name: "run_shell".into(),
                    done: true,
                    ok: true,
                    text: "x".repeat(output),
                    ..Default::default()
                }]);
            }
            item
        };
        // A step with words, then six of calls only (each 4 KB of output): one line, drawn in the first.
        let mut l =
            vec![Item { id: ui.id(), kind: Kind::User(crate::model::Question::of("go")) }, step("Looking.", 4096)];
        l.extend((0..6).map(|_| step("", 4096)));
        l.push(step("Done.", 10));
        super::super::tools::join_all(&l);
        assert_eq!(steps(&l, l.len()), [0, 1, 8], "the steps that join a line go with the step it is in");
        assert_eq!((step_at(&l, 5), kept_steps(&l, 8)), (1, 1));
        // Let go down to 10 KB: the line's step is let go whole, never from within the line.
        let at = trimmed(&l, 0, 10 * 1024);
        assert!(at == 1 || at == 8, "drawn from {at}");
        assert_eq!(revealed(&l, 8, 10 * 1024), 1, "drawn again whole");
    }

    #[test]
    fn a_steps_lines_open_state_is_as_it_was_left_once_the_step_is_let_go_and_drawn_again() {
        use std::rc::Rc;
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let drawn = || ui.items.with_untracked(|l| l[drawn_at(l, f.from.get_untracked())..].len());
        let l = turns(ui, 6, 20 * 1024);
        // The first turn's answer: its line opened by the person, its second card too.
        let Kind::Assistant(first) = l[1].kind else { panic!("an answer") };
        first.tools.set(vec![
            crate::model::Tool {
                name: "run_shell".into(),
                done: true,
                ok: true,
                ..Default::default()
            };
            2
        ]);
        first.open.set(Some(true));
        first.cards.update(|c| {
            c.insert(1);
        });
        ui.items.set(l);
        // Read at its end: the turn ends and its oldest steps are let go (their views gone), then drawn again.
        change(f.stick, true);
        f.content.set(90000.0);
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(drawn(), 4, "the first turn let go");
        change(f.stick, false);
        f.above.set(None);
        show_earlier(ui, &send);
        f.above.set(None);
        show_earlier(ui, &send);
        assert_eq!(drawn(), 12, "drawn again");
        assert_eq!(
            (first.open.get_untracked(), first.cards.get_untracked().into_iter().collect::<Vec<_>>()),
            (Some(true), vec![1])
        );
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
        // All its turns are drawn, each built (its view known).
        f.views.set(ui.items.with_untracked(|l| l.iter().map(|i| (i.id, ViewId::new())).collect()));
        take(ui, &json!({"type": "state", "earlier": 0, "first_turn": 1}), &send);
        // Found again: drawn still (not built again) until it is trimmed, which with no viewport yet keeps its last
        // turns by weight, and lets the others' views go.
        assert_eq!((f.from.get_untracked(), ui.items.with_untracked(|l| first_drawn(f, l))), (None, 0));
        crate::ext::taken(ui, &json!({"type": "state"}), &send);
        assert_eq!((drawn(), f.views.with_untracked(HashMap::len)), (4, 4));
        assert!(f.trimming.get_untracked(), "views went");
        // An answer quoted from a turn no longer drawn is gone to: its step and those after it are drawn again.
        draw_item(ui, 4);
        assert_eq!((drawn(), f.from.get_untracked()), (9, Some(4)));
        assert!(f.above.get_untracked().is_some(), "the place read is kept");
        draw_item(ui, 12);
        assert_eq!(drawn(), 9, "one drawn already: nothing changes");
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
    fn show_earlier_says_how_many_turns_are_left_or_steps_of_the_turn_drawn_from_within() {
        assert_eq!(earlier_words(1, 0), "Show earlier (1 more turn)");
        assert_eq!(earlier_words(42, 0), "Show earlier (42 more turns)");
        assert_eq!(earlier_words(2, 1), "Show earlier (1 more step)");
        assert_eq!(earlier_words(2, 280), "Show earlier (280 more steps)");
    }

    #[test]
    fn what_code_arena_says_during_a_turn_goes_over_the_step_it_is_said_in_or_between_two_steps() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "notice", "text": "Retrying in 2 s."}));
        take(json!({"type": "text", "delta": "First."}));
        take(json!({"type": "notice", "text": "Cut at the output limit."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "run_shell", "subject": "ls"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "run_shell", "ok": true, "text": "a"}));
        take(json!({"type": "notice", "text": "Compacting this turn's earlier steps."}));
        take(json!({"type": "text", "delta": "Second."}));
        let shown: Vec<String> = ui.items.with_untracked(|l| {
            l.iter()
                .map(|i| match &i.kind {
                    Kind::User(_) => "?".to_string(),
                    Kind::Assistant(a) => format!("{} {:?}", a.text.get_untracked(), a.notices.get_untracked()),
                    Kind::Notice(t) => format!("notice: {t}"),
                    _ => "other".into(),
                })
                .collect()
        });
        assert_eq!(
            shown,
            [
                "?",
                r#"First. ["Retrying in 2 s.", "Cut at the output limit."]"#,
                "notice: Compacting this turn's earlier steps.",
                "Second. []"
            ]
        );
    }

    /// One turn of `n` steps as it streams, each its words, its end and its call: what the session says.
    fn long_turn(ui: Ui, send: &Send, n: usize, each: impl FnMut(usize)) {
        long_turn_of(ui, send, n, 1, 300, each);
    }

    /// The same, each step's `calls` calls giving `output` bytes each.
    fn long_turn_of(ui: Ui, send: &Send, n: usize, calls: usize, output: usize, mut each: impl FnMut(usize)) {
        let take = |m: Value| ui.take(&m, send);
        take(json!({"type": "user", "text": format!("longturn {n}"), "q": 1}));
        take(json!({"type": "turn_start"}));
        for s in 1..=n {
            for _ in 0..5 {
                take(json!({"type": "text", "delta": "w".repeat(50)}));
            }
            each(s);
            take(json!({"type": "step_end"}));
            for c in 0..calls {
                let id = format!("lt-{s}-{c}");
                take(json!({"type": "tool_start", "id": id, "name": "run_shell", "subject": "ls"}));
                take(
                    json!({"type": "tool_end", "id": id, "name": "run_shell", "ok": true, "text": "o".repeat(output)}),
                );
            }
        }
    }

    #[test]
    fn steps_that_weigh_much_but_draw_little_are_kept_while_on_screen_or_a_screen_above_it() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        // A viewport 620 high, each item laid out 60 high (a paragraph and a line of folded calls): a step of five
        // calls of 4 KB each weighs some 26 KB, so by weight alone two steps would be drawn, 150 px of 620.
        let seen = 620.0;
        f.seen.set(seen);
        HEIGHT.set(Some(60.0));
        let covered = || {
            let (at, _) = drawn_of(ui);
            let drawn = ui.items.with_untracked(|l| l.len() - at);
            (drawn as f64 * (60.0 + GAP), at)
        };
        let mut trimmed_once = false;
        long_turn_of(ui, &send, 120, 5, 4096, |_| {
            let (px, at) = covered();
            trimmed_once |= at > 0;
            assert!(px >= 2.0 * seen || at == 0, "{px} px drawn from {at}: the screen and one above it");
        });
        ui.take(&json!({"type": "turn_end", "ok": true}), &send);
        let (px, at) = covered();
        assert!(trimmed_once && at > 0, "steps went all the same");
        assert!(px >= 2.0 * seen, "{px} px drawn at the end");
        // Not many more than that: what is above it still goes.
        assert!(px < 2.0 * seen + 4.0 * (60.0 + GAP), "{px} px drawn");
        // Jump to the latest lets go the same way.
        HEIGHT.set(None);
        // Laid out nowhere (not drawn yet): nothing is known to be off screen, so nothing more goes.
        let l = turns(ui, 6, 20 * 1024);
        assert_eq!(on_screen(&l, 2, 1240.0, |_| 0.0), 2);
        assert_eq!(on_screen(&l, 2, 0.0, |_| 0.0), l.len(), "no viewport yet: weight alone");
        // One tall step covers it alone: drawn from its own start (its request not).
        assert_eq!(on_screen(&l, 0, 1240.0, |i| if i.id == 12 { 5000.0 } else { 40.0 }), 11);
        assert_eq!(trim_to(&l, 0, 620.0, |i| if i.id == 12 { 5000.0 } else { 40.0 }), 8);
        // Short steps: those covering 1240 px are kept, though they weigh more than the most.
        assert_eq!(trim_to(&l, 0, 620.0, |_| 200.0), 6);
    }

    #[test]
    fn steps_that_join_a_line_and_take_no_room_do_not_count_as_on_screen() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        // A request, a step's words and its call, then 120 steps of calls only that join its line (each weighs over
        // 5 KB: together far more than the most drawn), then a step with words.
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Looking."}));
        take(json!({"type": "step_end"}));
        for s in 0..=120 {
            let id = format!("c{s}");
            take(json!({"type": "tool_start", "id": id, "name": "run_shell", "subject": "ls"}));
            take(json!({"type": "tool_end", "id": id, "name": "run_shell", "ok": true, "text": "o".repeat(4096)}));
            take(json!({"type": "step_end"}));
        }
        take(json!({"type": "text", "delta": "Next."}));
        let l = ui.items.get_untracked();
        let follows = |i: &Item| matches!(&i.kind, Kind::Assistant(a) if a.follows.get_untracked());
        assert_eq!(l.iter().filter(|i| follows(i)).count(), 120);
        // Laid out: the steps that join the line take no room (they are not drawn); the others are 60 high.
        let height = |i: &Item| if follows(i) { 0.0 } else { 60.0 };
        // A viewport 800 high: the whole thread is less than a screen, so all of it stays, the request too.
        assert_eq!(on_screen(&l, 0, 1600.0, height), 0);
        assert_eq!(trim_to(&l, 0, 800.0, height), 0);
    }

    /// How many views `id` and those in it are.
    fn views_in(id: ViewId) -> usize {
        1 + id.children().into_iter().map(views_in).sum::<usize>()
    }

    #[test]
    fn a_step_that_joins_a_line_and_takes_no_room_builds_no_views_until_it_is_drawn() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        take(json!({"type": "text", "delta": "Reading."}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c1", "name": "read_file", "subject": "a.rs"}));
        take(json!({"type": "tool_end", "id": "c1", "name": "read_file", "ok": true, "text": "a"}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "tool_start", "id": "c2", "name": "grep", "subject": "x"}));
        take(json!({"type": "tool_end", "id": "c2", "name": "grep", "ok": true, "text": "b"}));
        let step = |n: usize| {
            ui.items.with_untracked(|l| l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).nth(n).cloned())
        };
        let built = |n: usize| views_in(item(ui, step(n).expect("a step"), send.clone()).into_any().id());
        // While the turn runs, the step of calls only is in the line before it: its box and nothing in it.
        let (lead, follower) = (built(0), built(1));
        assert_eq!(follower, 3, "its box, the place of its views, and nothing");
        assert!(lead > 10, "the step it joins is built whole ({lead} views)");
        // What is under a turn's last step once it is over (the files changed, the rating), as those places say it.
        let under: RwSignal<Vec<u64>> = RwSignal::new(vec![]);
        super::super::slots::add_item(super::super::slots::ItemSlot::AnswerFoot, "under", 99, move |ui, _, i| {
            let id = i.id;
            super::super::slots::when(
                move || super::super::tools::ends(ui).with(|e| e.files.contains(&id) && e.last.contains(&id)),
                move || {
                    under.update(|u| u.push(id));
                    floem::views::empty().into_any()
                },
            )
        });
        assert_eq!(built(1), 3);
        // The turn over, it is its turn's last step, which has what is under a turn under it: built whole, with it.
        take(json!({"type": "turn_end", "ok": true}));
        assert!(built(1) > 10, "built whole once drawn");
        assert_eq!(under.get_untracked(), [step(1).expect("a step").id]);
    }

    #[test]
    fn going_to_a_quotes_answer_near_the_top_draws_nothing_more_until_the_person_scrolls_up() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let drawn = || ui.items.with_untracked(|l| l.len() - drawn_at(l, f.from.get_untracked()));
        // Six turns read at their end, the last two drawn.
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        f.trimming.set(false);
        f.resized(3000.0);
        scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
        assert_eq!(drawn(), 4);
        // A quote's answer drawn already, near the top: the move up to it draws nothing more.
        draw_item(ui, 10);
        scrolled_to(ui, viewport(100.0, 600.0), laid_out(3000.0), false);
        assert_eq!((drawn(), f.stick.get_untracked()), (4, false));
        // The person's next move up there does.
        scrolled_to(ui, viewport(60.0, 600.0), laid_out(3000.0), true);
        assert_eq!(drawn(), 8);
        // One not drawn: drawn from its step on, the place kept as it is laid out; the move up to it draws no more.
        f.resized(5000.0);
        draw_item(ui, 2);
        assert_eq!(drawn(), 11);
        let kept = f.resized(9000.0).expect("the place kept");
        scrolled_to(ui, viewport(kept, 600.0), laid_out(9000.0), false);
        scrolled_to(ui, viewport(50.0, 600.0), laid_out(9000.0), false);
        assert_eq!(drawn(), 11);
        scrolled_to(ui, viewport(20.0, 600.0), laid_out(9000.0), true);
        assert_eq!(drawn(), 12);
    }

    #[test]
    fn steps_put_above_twice_before_they_are_laid_out_keep_the_place_by_the_item_read_first() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let drawn = || ui.items.with_untracked(|l| l.len() - drawn_at(l, f.from.get_untracked()));
        // Six turns read at their end, the last two drawn (from item 9), laid out 3000 high.
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        f.trimming.set(false);
        f.resized(3000.0);
        // Wheeled up to the top: two turns put above item 9, read 40 px down the list.
        change(f.stick, false);
        f.top.set(100.0);
        let read = Place { at: Some(9), y: 40.0, content: 3000.0 };
        f.above.set(Some(read));
        f.pending.set(true);
        f.from.set(Some(5));
        // In the same frame, 'Show earlier' pressed, then a quote gone to: more put above, the place still kept by
        // item 9 (the first drawn now, 5 or 1, is not laid out yet).
        show_earlier(ui, &send);
        assert_eq!((drawn(), f.above.get_untracked()), (12, Some(read)));
        f.from.set(Some(5));
        draw_item(ui, 2);
        assert_eq!((drawn(), f.above.get_untracked()), (11, Some(read)));
        // Laid out: item 9 is 6040 px down, the place kept by the 6000 px put above it.
        assert_eq!(f.resized_by(9000.0, |id| (id == 9).then_some(6040.0)), Some(6100.0));
        // Once laid out, what is put above next is kept by the first drawn then.
        f.above.set(None);
        show_earlier(ui, &send);
        assert_eq!(f.above.get_untracked(), Some(Place { at: None, y: 0.0, content: 9000.0 }));
    }

    #[test]
    fn the_scroll_bar_dragged_up_after_a_quotes_answer_was_gone_to_draws_the_steps_kept_above() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let drawn = || ui.items.with_untracked(|l| l.len() - drawn_at(l, f.from.get_untracked()));
        // Six turns read at their end, the last two drawn, scrolled up near the top.
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        f.trimming.set(false);
        f.resized(3000.0);
        scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
        scrolled_to(ui, viewport(1500.0, 600.0), laid_out(3000.0), true);
        assert_eq!((drawn(), f.stick.get_untracked()), (4, false));
        // A quote's answer drawn and in view already: no move up to it. One drag of the scroll bar (no wheel, no press
        // told to the thread, but the scroll view says it is the person's) up to within a screen of the top draws the
        // steps kept above.
        draw_item(ui, 10);
        scrolled_to(ui, viewport(300.0, 600.0), laid_out(3000.0), true);
        assert_eq!(drawn(), 8);
    }

    /// A step the session kept: its words, and five calls that gave 4 KB each (what a call's card is drawn with at
    /// most), as a `state` says it.
    fn heavy_step(turn: u64, step: usize) -> Value {
        let calls: Vec<Value> = (0..5)
            .map(|c| {
                let id = format!("c{turn}-{step}-{c}");
                json!({"id": id, "name": "run_shell", "subject": "ls", "done": true, "ok": true, "text": "o".repeat(4000)})
            })
            .collect();
        json!({"role": "assistant", "text": "w".repeat(250), "turn": turn, "tool_calls": calls})
    }

    /// The list laid out as the window would, each item drawn `each` high, until it draws no more: how high it is.
    fn lay_out(ui: Ui, each: f64) -> f64 {
        lay_out_by(ui, |_| each).0
    }

    /// The same, each item drawn as high as `height` says: how high it is, and in how many passes.
    fn lay_out_by(ui: Ui, height: impl Fn(&Item) -> f64) -> (f64, usize) {
        let f = ui.state::<Follow>();
        for pass in 1..=50 {
            let (at, _) = drawn_of(ui);
            let before = f.from.get_untracked();
            let h = ui.items.with_untracked(|l| l[at..].iter().map(|i| height(i) + GAP).sum());
            list_laid(ui, h);
            if f.from.get_untracked() == before {
                return (h, pass);
            }
        }
        panic!("it never stops drawing more");
    }

    #[test]
    fn a_thread_made_again_of_heavy_short_steps_draws_as_many_as_cover_two_screens_once_laid_out() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        // A viewport 620 high, each step laid out 60 high (a paragraph and its five calls folded into a line): one
        // step weighs some 26 KB, so by weight alone one step (and not its request) is drawn, 76 px of 620.
        let seen = 620.0;
        f.seen.set(seen);
        HEIGHT.set(Some(60.0));
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..40).map(|s| heavy_step(1, s)));
        let state = |running: bool, messages: &[Value]| {
            json!({"type": "state", "session": "s1", "running": running, "earlier": 0, "first_turn": 1,
                "messages": messages})
        };
        // Opened again, the turn over: drawn by weight, then once laid out as many as cover two screens, no more.
        ui.take(&state(false, &messages), &send);
        assert_eq!(drawn_of(ui).0, 40, "before it is laid out: by weight");
        let px = lay_out(ui, 60.0);
        assert!(px >= 2.0 * seen && px < 2.0 * seen + 2.0 * (60.0 + GAP), "{px} px drawn");
        assert!(!f.fill.get_untracked());
        // Made again of the same messages (its items found again): the same.
        ui.take(&state(false, &messages), &send);
        let again = lay_out(ui, 60.0);
        assert!(again >= 2.0 * seen && again < 2.0 * seen + 2.0 * (60.0 + GAP), "{again} px drawn");
        // A face that comes while the next turn runs: the thread before it, then the turn's steps said again.
        ui.take(&state(true, &messages), &send);
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "more", "q": 2, "replay": true}));
        take(json!({"type": "turn_start", "replay": true}));
        for s in 0..3 {
            take(json!({"type": "text", "delta": "w".repeat(250), "replay": true}));
            take(json!({"type": "step_end", "replay": true}));
            for c in 0..5 {
                let id = format!("r{s}-{c}");
                take(json!({"type": "tool_start", "id": id, "name": "run_shell", "subject": "ls", "replay": true}));
                take(json!({"type": "tool_end", "id": id, "name": "run_shell", "ok": true, "text": "o".repeat(4000),
                    "replay": true}));
            }
        }
        let running = lay_out(ui, 60.0);
        assert!(running >= 2.0 * seen, "{running} px drawn while it runs");
        // Its next steps let go of what is above two screens again.
        for s in 3..40 {
            take(json!({"type": "text", "delta": "w".repeat(250)}));
            take(json!({"type": "step_end"}));
            take(json!({"type": "tool_start", "id": format!("n{s}"), "name": "run_shell", "subject": "ls"}));
            take(json!({"type": "tool_end", "id": format!("n{s}"), "name": "run_shell", "ok": true,
                "text": "o".repeat(4000)}));
            let px = lay_out(ui, 60.0);
            assert!(px >= 2.0 * seen, "{px} px drawn at step {s}");
        }
        assert!(drawn_of(ui).0 > 41, "earlier steps went again");
        // Scrolled up before it was laid out (no views let go meanwhile): nothing more is drawn for it.
        ui.take(&state(false, &messages), &send);
        let (at, _) = drawn_of(ui);
        f.trimming.set(false);
        change(f.stick, false);
        list_laid(ui, 76.0);
        assert_eq!((drawn_of(ui).0, f.fill.get_untracked()), (at, false));
        HEIGHT.set(None);
    }

    #[test]
    fn a_thread_made_again_draws_above_a_short_heavy_step_no_more_than_the_most_weighs_at_a_pass() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        // Ten turns of long answers (30 KB, 5000 px each), then a turn of one heavy step laid out 60 px high: by weight
        // only that step and its request are drawn, 152 px of the 1240 to cover.
        f.seen.set(620.0);
        HEIGHT.set(None);
        let mut messages: Vec<Value> = (1..=10)
            .flat_map(|n| {
                [
                    json!({"role": "user", "text": format!("turn {n}"), "q": n}),
                    json!({"role": "assistant", "text": "w".repeat(30 * 1024), "turn": n}),
                ]
            })
            .collect();
        messages.push(json!({"role": "user", "text": "longturn", "q": 11}));
        messages.push(heavy_step(11, 0));
        ui.take(&json!({"type": "state", "session": "s1", "earlier": 0, "first_turn": 1, "messages": messages}), &send);
        assert_eq!(drawn_of(ui).0, 20, "before it is laid out: by weight");
        let long = |i: &Item| match &i.kind {
            Kind::Assistant(a) if a.text.with_untracked(String::len) > 10_000 => 5000.0,
            _ => 60.0,
        };
        // Drawn as many as the steps drawn are high on average, that would be fifteen steps and seven long answers;
        // by weight, one long answer and its request, which cover two screens alone.
        let (px, passes) = lay_out_by(ui, long);
        let (at, heavy) = drawn_of(ui);
        assert_eq!((at, passes), (18, 2), "{px} px drawn, {heavy} bytes");
        assert!(px >= 2.0 * 620.0 && heavy <= 2 * DRAWN_MOST, "{px} px drawn, {heavy} bytes");
        assert!(!f.fill.get_untracked());
    }

    #[test]
    fn a_thread_made_again_of_the_same_messages_still_draws_what_was_drawn_above_its_last_steps() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        f.seen.set(620.0);
        HEIGHT.set(Some(60.0));
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..40).map(|s| heavy_step(1, s)));
        let state = |session: &str| json!({"type": "state", "session": session, "messages": messages});
        // Opened, laid out: drawn above its last step by weight until it covers two screens.
        ui.take(&state("s1"), &send);
        lay_out(ui, 60.0);
        let (filled, _) = drawn_of(ui);
        assert!(filled < 40, "more drawn once laid out");
        // Each drawn has its view, as the thread's list builds it.
        let views: HashMap<u64, ViewId> =
            ui.items.with_untracked(|l| l[filled..].iter().map(|i| (i.id, ViewId::new())).collect());
        f.views.set(views.clone());
        // Another face's sync says the same thread again: its items are found again and still drawn from where they
        // were, their views kept (not built again, nor drawn again a pass later), before any of it is laid out.
        ui.take(&state("s1"), &send);
        assert_eq!(drawn_of(ui).0, filled);
        assert_eq!(f.views.get_untracked(), views);
        assert_eq!(lay_out_by(ui, |_| 60.0).1, 1, "nothing more to draw");
        // Another session's thread: none of its items is found again, so by weight alone, never all of it.
        ui.take(&state("s2"), &send);
        assert_eq!(drawn_of(ui).0, 40);
        assert!(f.views.get_untracked().is_empty());
        HEIGHT.set(None);
    }

    #[test]
    fn a_short_thread_drawn_whole_and_said_again_is_still_drawn_whole() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        f.seen.set(620.0);
        HEIGHT.set(Some(60.0));
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..6).map(|s| heavy_step(1, s)));
        let state = json!({"type": "state", "session": "s1", "messages": messages});
        // Shorter than two screens: once laid out, all of it is drawn.
        ui.take(&state, &send);
        assert_eq!(drawn_of(ui).0, 6, "before it is laid out: by weight");
        lay_out(ui, 60.0);
        assert_eq!((drawn_of(ui).0, f.from.get_untracked()), (0, None));
        let views: HashMap<u64, ViewId> =
            ui.items.with_untracked(|l| l.iter().map(|i| (i.id, ViewId::new())).collect());
        f.views.set(views.clone());
        // Said again: all of it still drawn, its views kept.
        ui.take(&state, &send);
        assert_eq!((drawn_of(ui).0, f.views.get_untracked()), (0, views));
        HEIGHT.set(None);
    }

    /// What the thread's list reads, as it reads it (each time `from` or the items are told), its views built as it
    /// builds them: where each read draws from, what that weighs, and whether it was read as the thread made again.
    fn list_reads(ui: Ui) -> std::rc::Rc<std::cell::RefCell<Vec<(usize, usize, bool)>>> {
        let f = ui.state::<Follow>();
        let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = reads.clone();
        floem::reactive::create_effect(move |_| {
            f.from.track();
            let (at, heavy, ids) = ui.items.with(|l| {
                let at = first_drawn(f, l);
                (at, l[at..].iter().map(weight).sum::<usize>(), l[at..].iter().map(|i| i.id).collect::<Vec<_>>())
            });
            f.views.update(|v| {
                for id in ids {
                    v.entry(id).or_insert_with(ViewId::new);
                }
            });
            to.borrow_mut().push((at, heavy, f.made.get_untracked()));
        });
        reads
    }

    #[test]
    fn a_short_thread_drawn_whole_and_said_again_with_hundreds_of_steps_more_draws_only_its_last_by_weight() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        f.seen.set(620.0);
        HEIGHT.set(Some(60.0));
        let reads = list_reads(ui);
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..2).map(|s| heavy_step(1, s)));
        let state = |messages: &[Value]| json!({"type": "state", "session": "s1", "messages": messages});
        // A request and two heavy steps: once laid out, all of it is drawn, each built.
        ui.take(&state(&messages), &send);
        lay_out(ui, 60.0);
        assert_eq!(drawn_of(ui).0, 0);
        // The same session said again with 300 steps more: what is found again is drawn first no longer, as nothing
        // new is built above the last steps by weight, neither as the list reads it nor once `from` says it.
        messages.extend((2..300).map(|s| heavy_step(1, s)));
        let before = reads.borrow().len();
        ui.take(&state(&messages), &send);
        let last = ui.items.with_untracked(|l| weight(&l[l.len() - 1]));
        let read = reads.borrow()[before..].to_vec();
        assert!(read.iter().all(|&(_, heavy, _)| heavy <= DRAWN_MOST + last), "{read:?}");
        let (at, heavy) = drawn_of(ui);
        assert!(heavy <= DRAWN_MOST + last, "{heavy} bytes drawn");
        assert_eq!(read.last().map(|r| r.0), Some(at), "the list draws what `from` says");
        assert!(f.views.with_untracked(HashMap::len) <= 301 - at, "no view kept for what is not drawn");
        // Laid out, more is drawn until it covers two screens, no more.
        let px = lay_out(ui, 60.0);
        assert!((2.0 * 620.0..2.0 * 620.0 + 2.0 * (60.0 + GAP)).contains(&px), "{px} px drawn");
        assert!(!f.fill.get_untracked());
        HEIGHT.set(None);
    }

    #[test]
    fn a_thread_read_back_to_its_top_and_said_again_draws_what_from_says_and_lets_go_of_the_rest() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        f.seen.set(620.0);
        HEIGHT.set(Some(60.0));
        let reads = list_reads(ui);
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..40).map(|s| heavy_step(1, s)));
        let state = json!({"type": "state", "session": "s1", "messages": messages});
        ui.take(&state, &send);
        lay_out(ui, 60.0);
        // Read back up to its top: all 41 items drawn, each built and laid out.
        change(f.stick, false);
        change(f.from, None);
        list_laid(ui, 41.0 * (60.0 + GAP));
        assert_eq!(f.views.with_untracked(HashMap::len), 41);
        // Another face's sync says it again: followed, it is trimmed to two screens, and the list draws what `from`
        // says, the views it no longer draws let go.
        f.trimming.set(false);
        ui.take(&state, &send);
        let (at, _) = drawn_of(ui);
        assert!(at > 0 && at < 40, "trimmed to two screens: from {at}");
        assert_eq!(reads.borrow().last().map(|r| (r.0, r.2)), Some((at, false)), "the list draws what `from` says");
        assert_eq!(f.views.with_untracked(HashMap::len), 41 - at);
        assert!(f.trimming.get_untracked() && f.stick.get_untracked(), "views went: held at the old end");
        // Laid out without them: followed still.
        let h = ui.items.with_untracked(|l| l[at..].iter().map(|_| 60.0 + GAP).sum());
        assert_eq!(f.resized(h), Some(h));
        assert!(!f.trimming.get_untracked() && f.stick.get_untracked());
        // Said again as it is drawn: nothing goes, so the viewport is not held.
        ui.take(&state, &send);
        assert_eq!((drawn_of(ui).0, reads.borrow().last().map(|r| (r.0, r.2))), (at, Some((at, false))));
        assert_eq!(f.views.with_untracked(HashMap::len), 41 - at);
        assert!(!f.trimming.get_untracked());
        HEIGHT.set(None);
    }

    #[test]
    fn a_thread_made_again_keeps_the_views_of_the_items_it_found_again_and_draws() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let mut messages = vec![json!({"role": "user", "text": "longturn", "q": 1})];
        messages.extend((0..3).map(|s| heavy_step(1, s)));
        let state = |messages: &[Value]| json!({"type": "state", "session": "s1", "messages": messages});
        ui.take(&state(&messages), &send);
        let ids: Vec<u64> = ui.items.with_untracked(|l| l.iter().map(|i| i.id).collect());
        // Each drawn, its view kept as the thread's list builds it.
        let views: HashMap<u64, ViewId> = ids.iter().map(|&id| (id, ViewId::new())).collect();
        f.views.set(views.clone());
        // Made again of the same messages: its items are found again, and the list keeps the view of each it still
        // draws (by weight, the last step) without building it again, so it is still known how high it is laid out.
        ui.take(&state(&messages), &send);
        assert_eq!(ui.items.with_untracked(|l| l.iter().map(|i| i.id).collect::<Vec<_>>()), ids);
        let last = ids[3];
        assert_eq!(f.views.get_untracked(), HashMap::from([(last, views[&last])]));
        // Made of its request and first step only: that step is found again, but its view went when it was no longer
        // drawn, so none is kept (the list builds it again, and so tells it).
        ui.take(&state(&messages[..2]), &send);
        assert!(f.views.get_untracked().is_empty());
    }

    /// Where the drawn items begin, and the weight of those drawn.
    fn drawn_of(ui: Ui) -> (usize, usize) {
        let f = ui.state::<Follow>();
        ui.items.with_untracked(|l| {
            let at = drawn_at(l, f.from.get_untracked());
            (at, l[at..].iter().map(weight).sum())
        })
    }

    #[test]
    fn a_turn_of_300_steps_draws_only_its_newest_steps_within_the_most_and_never_the_step_being_written_cut() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let mut most = 0;
        long_turn(ui, &send, 300, |_| {
            // The step being written, its words just streamed: the turn's last step, and drawn, whatever is let go.
            let (at, _) = drawn_of(ui);
            let (writing, last) = ui.items.with_untracked(|l| {
                let writing = l.iter().rposition(|i| matches!(i.kind, Kind::Assistant(_))).expect("a step");
                let Kind::Assistant(a) = &l[writing].kind else { unreachable!() };
                assert_eq!(a.text.with_untracked(String::len), 250, "the step streamed into is the last answer");
                assert!(!a.ended.get_untracked(), "it is being written");
                (writing, l.len() - 1)
            });
            assert!(at <= writing, "the step being written is drawn: drawn from {at}, it is {writing}");
            most = most.max(last - at);
        });
        let (at, heavy) = drawn_of(ui);
        let (items, first) = ui.items.with_untracked(|l| (l.len(), l[at].kind.clone()));
        assert_eq!(items, 301, "the request and its 300 steps, all kept");
        assert!(matches!(first, Kind::Assistant(_)), "drawn from a step, within the turn");
        assert!(heavy <= DRAWN_MOST + DRAWN_MOST / 4, "{heavy} drawn");
        assert!(items - at < 40, "only the newest steps drawn: {}", items - at);
        assert!(most < 40, "let go while the turn ran, not at its end only: {most} drawn at most");
        // 'Show earlier' says the steps of the turn kept before those drawn.
        let f = ui.state::<Follow>();
        let steps = ui.items.with_untracked(|l| kept_steps(l, drawn_at(l, f.from.get_untracked())));
        assert_eq!(steps, at as i64 - 1);
        // The turn ends read at its end: its last steps are drawn, within the most.
        ui.take(&json!({"type": "turn_end", "ok": true}), &send);
        let (_, heavy) = drawn_of(ui);
        assert!(heavy <= DRAWN_MOST, "{heavy} drawn at the end");
    }

    #[test]
    fn a_question_or_a_call_waited_on_is_never_let_go_and_one_heavy_step_is_drawn_whole() {
        let ui = Ui::new();
        let answer = |words: usize| {
            let kind = Kind::assistant(ui.scope);
            if let Kind::Assistant(a) = &kind {
                a.text.set("w".repeat(words));
            }
            kind
        };
        let mut l = vec![Item { id: 1, kind: Kind::User(crate::model::Question::of("go")) }];
        for n in 0..60 {
            l.push(Item { id: 2 + n, kind: answer(2048) });
        }
        let all = trimmed(&l, 0, DRAWN_MOST);
        assert!(all > 30, "the newest steps only");
        // A call of step 10 waits for the person: drawn from that step on, though it weighs more than the most.
        if let Kind::Assistant(a) = &l[10].kind {
            a.tools.set(vec![crate::model::Tool { status: "waiting".into(), ..Default::default() }]);
        }
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), 10);
        // The agent's question after step 20, not answered: from step 20 on (it goes with the step before it).
        if let Kind::Assistant(a) = &l[10].kind {
            a.tools.update(|t| t[0].done = true);
        }
        let asked = Kind::Ask { id: 7, asked: Default::default(), answer: ui.scope.create_rw_signal(None) };
        l.insert(21, Item { id: 900, kind: asked });
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), 20);
        if let Kind::Ask { answer, .. } = &l[21].kind {
            answer.set(Some("yes".into()));
        }
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), all + 1);
        // The step being written heavier than the most: by weight, drawn alone, whole (what is on screen above it
        // is kept all the same, by the trim's other bound: [`on_screen`]).
        l.push(Item { id: 999, kind: answer(100 * 1024) });
        assert_eq!(trimmed(&l, 0, DRAWN_MOST), l.len() - 1);
    }

    #[test]
    fn reading_back_up_to_the_top_draws_the_steps_kept_above_and_keeps_the_place_through_more_scrolling() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        long_turn(ui, &send, 120, |_| {});
        ui.take(&json!({"type": "turn_end", "ok": true}), &send);
        let (at, _) = drawn_of(ui);
        assert!(at > 1);
        // Laid out 5000 high, read at its end.
        f.trimming.set(false);
        f.resized(5000.0);
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), false);
        // Scrolled up a little, then the content shrinks under it to within a screen of the top (a card folds): the
        // viewport held within it moved up by itself, and nothing more is drawn for it.
        scrolled_to(ui, viewport(4300.0, 600.0), laid_out(5000.0), true);
        assert!(!f.stick.get_untracked());
        scrolled_to(ui, viewport(300.0, 600.0), laid_out(900.0), false);
        assert_eq!(drawn_of(ui).0, at, "a clamp is not the person reading back");
        f.resized(900.0);
        f.resized(5000.0);
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        // A wheel step up far from the top: nothing more drawn.
        scrolled_to(ui, viewport(3000.0, 600.0), laid_out(5000.0), true);
        assert_eq!((drawn_of(ui).0, f.stick.get_untracked()), (at, false));
        // Within a screen of the top: the steps kept above are drawn, the place to be kept.
        scrolled_to(ui, viewport(400.0, 600.0), laid_out(5000.0), true);
        let (more, _) = drawn_of(ui);
        assert!(more < at, "earlier steps drawn");
        // Wheeled again before they are laid out: the place is kept from where it was wheeled to, and no more is
        // drawn until they are.
        scrolled_to(ui, viewport(360.0, 600.0), laid_out(5000.0), true);
        assert_eq!(drawn_of(ui).0, more);
        assert_eq!(f.resized(9000.0), Some(4360.0));
        // Laid out: wheeled up to the top again, more of them.
        scrolled_to(ui, viewport(4300.0, 600.0), laid_out(9000.0), true);
        scrolled_to(ui, viewport(200.0, 600.0), laid_out(9000.0), true);
        assert!(drawn_of(ui).0 < more);
    }

    #[test]
    fn a_messages_menu_copies_its_words_or_the_whole_thread() {
        use crate::widgets::popup;
        let ui = Ui::new();
        let step = |words: &str, model: &str| {
            let kind = Kind::assistant(ui.scope);
            if let Kind::Assistant(a) = &kind {
                a.text.set(words.into());
                a.model.set(model.into());
            }
            kind
        };
        let asked = Kind::User(crate::model::Question::of("How?"));
        let (first, last) = (step("Use a map.\n", ""), step("Then sort it.", "gpt-x"));
        ui.items.set(vec![Item { id: 1, kind: asked }, Item { id: 2, kind: first }, Item { id: 3, kind: last }]);
        let menu = menu_of(ui, 2);
        assert_eq!(popup::said(&menu), ["Copy", "Copy All"]);
        popup::choose(&menu, "Copy");
        assert_eq!(popup::copied().as_deref(), Some("Use a map.\n"));
        // The answer's steps are one message, after the model that wrote it.
        popup::choose(&menu, "Copy All");
        assert_eq!(popup::copied().as_deref(), Some("You: How?\n\ngpt-x: Use a map.\n\nThen sort it."));
        let words = ui.items.with_untracked(|l| answer_words(l, 3));
        assert_eq!(words.as_deref(), Some("Use a map.\n\nThen sort it."));
        // A message read while it worked is within the turn: Copy under its last step has the steps before it too.
        let mut read = crate::model::Question::of("And the tests?");
        read.taken_in = true;
        ui.items.update(|l| {
            l.insert(2, Item { id: 4, kind: Kind::User(read) });
            l.push(Item { id: 5, kind: Kind::User(crate::model::Question::of("Next?")) });
        });
        let words = ui.items.with_untracked(|l| answer_words(l, 3));
        assert_eq!(words.as_deref(), Some("Use a map.\n\nThen sort it."));
        assert_eq!(ui.items.with_untracked(|l| (kept_steps(l, 2), kept_steps(l, 3), kept_steps(l, 4))), (1, 1, 0));
        // A note of Code Arena's that is a turn's request (a loop's report) begins a turn of its own: Copy under its
        // answer has that answer's words only.
        let mut report = crate::model::Question::of("(Code Arena: loop 2's run 1 (tests) reports:\nall pass)");
        report.note = true;
        ui.items.update(|l| {
            l.push(Item { id: 6, kind: Kind::User(report) });
            l.push(Item { id: 7, kind: step("The tests pass.", "") });
        });
        assert_eq!(ui.items.with_untracked(|l| answer_words(l, 7)).as_deref(), Some("The tests pass."));
        assert_eq!(ui.items.with_untracked(|l| (kept_steps(l, 6), kept_turns(l, 6))), (0, 3));
        popup::choose(&menu_of(ui, 1), "Copy");
        assert_eq!(popup::copied().as_deref(), Some("How?"));
        assert_eq!(popup::said(&menu_of(ui, 9)), ["Copy (dimmed)", "Copy All"]);
    }

    /// Six turns read at their end, the last two drawn, laid out `content` high in a viewport 600 high.
    fn read_at_its_end(ui: Ui, send: &Send, content: f64) {
        let f = ui.state::<Follow>();
        ui.items.set(turns(ui, 6, 20 * 1024));
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), send);
        f.trimming.set(false);
        f.resized(content);
        scrolled_to(ui, viewport(content - 600.0, 600.0), laid_out(content), false);
        assert!(f.stick.get_untracked());
    }

    /// Where the thread was last sent (none: nowhere since `since`, the count it was at).
    fn sent_since(f: Follow, since: u64) -> Option<f64> {
        let (n, y) = f.to.get_untracked();
        (n > since).then_some(y)
    }

    #[test]
    fn a_followed_thread_whose_scroll_view_is_built_again_stays_followed_and_goes_to_its_end() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 5600.0);
        let drawn = drawn_of(ui).0;
        // The Agent's dock group shows Sessions and then the Agent again (or the view is docked elsewhere): a new
        // scroll view, its viewport at 0 while the state still says 5000. It is sent to the end.
        f.rebuilt();
        let (n, y) = f.to.get_untracked();
        assert!(y >= 5600.0, "to the end: {y}");
        // Its first layout: the scroll view holds its viewport within the list at the top (its words not wrapped yet,
        // 3000 high), not the person's move; then the list says its height.
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(3000.0), false);
        assert!(f.stick.get_untracked(), "a new viewport at the top is no reading back");
        assert_eq!(sent_since(f, n), Some(3000.0), "to the end of what is laid out");
        list_laid(ui, 3000.0);
        scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
        // The words wrap in a second pass: to the new end, still followed, nothing more drawn above.
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 5600.0);
        assert_eq!(sent_since(f, n), Some(5600.0));
        scrolled_to(ui, viewport(5000.0, 600.0), laid_out(5600.0), false);
        assert!(f.stick.get_untracked());
        assert_eq!((drawn_of(ui).0, f.restore.get_untracked()), (drawn, None));
        // An answer streams on: followed.
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 5700.0);
        assert_eq!(sent_since(f, n), Some(5700.0));
    }

    #[test]
    fn a_thread_read_back_whose_scroll_view_is_built_again_goes_back_to_where_it_was_read() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 5600.0);
        let drawn = drawn_of(ui).0;
        // The person wheels up to 2000.
        scrolled_to(ui, viewport(2000.0, 600.0), laid_out(5600.0), true);
        assert!(!f.stick.get_untracked());
        // Built again: sent back to 2000, its own moves meanwhile neither following nor reading back.
        f.rebuilt();
        assert_eq!((f.to.get_untracked().1, f.restore.get_untracked()), (2000.0, Some(2000.0)));
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(1500.0), false);
        assert_eq!(drawn_of(ui).0, drawn, "the new viewport at the top draws nothing above");
        // Laid out 1500 high at first: the place is asked for again; held at that list's end, near it, it does not
        // follow.
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 1500.0);
        assert_eq!(sent_since(f, n), Some(2000.0));
        scrolled_to(ui, viewport(900.0, 600.0), laid_out(1500.0), false);
        assert!(!f.stick.get_untracked(), "a viewport held at the first pass's end is not the person going there");
        // The viewport made shorter at that top meanwhile (the box's draft wraps a pass late): still gone back to.
        scrolled_to(ui, viewport(900.0, 580.0), laid_out(1500.0), false);
        assert_eq!(f.restore.get_untracked(), Some(2000.0));
        // Wrapped, 5600 high: there at last.
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 5600.0);
        assert_eq!(sent_since(f, n), Some(2000.0));
        scrolled_to(ui, viewport(2000.0, 600.0), laid_out(5600.0), false);
        assert_eq!(f.restore.get_untracked(), None);
        assert_eq!((f.top.get_untracked(), f.stick.get_untracked(), drawn_of(ui).0), (2000.0, false, drawn));
        // More streams under it: it stays where it is read.
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 5700.0);
        assert_eq!(sent_since(f, n), None);
        // Built again where the thread is laid out shorter (a wider dock): held at its end, the place is asked for
        // again as what comes late is laid out (a picture, a block), however late, until it is reached; then no more.
        f.rebuilt();
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(2400.0), false);
        list_laid(ui, 2400.0);
        scrolled_to(ui, viewport(1800.0, 600.0), laid_out(2400.0), false);
        assert_eq!(f.restore.get_untracked(), Some(2000.0));
        for (grown, held) in [(2500.0, 1900.0), (2560.0, 1960.0)] {
            let (n, _) = f.to.get_untracked();
            list_laid(ui, grown);
            assert_eq!(sent_since(f, n), Some(2000.0));
            scrolled_to(ui, viewport(held, 600.0), laid_out(grown), false);
            assert_eq!((f.restore.get_untracked(), f.stick.get_untracked()), (Some(2000.0), false));
        }
        list_laid(ui, 2700.0);
        scrolled_to(ui, viewport(2000.0, 600.0), laid_out(2700.0), false);
        assert_eq!(f.restore.get_untracked(), None);
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 2800.0);
        assert_eq!(sent_since(f, n), None);
        assert!(!f.stick.get_untracked());
        // Built again, and before it is there a view in it takes the keys and is panned to (not the place, nor the
        // end): the place is gone back to no more, and the view given the keys stays seen.
        f.rebuilt();
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(1500.0), false);
        list_laid(ui, 1500.0);
        scrolled_to(ui, viewport(900.0, 600.0), laid_out(1500.0), false);
        scrolled_to(ui, viewport(700.0, 600.0), laid_out(1500.0), false);
        assert_eq!(f.restore.get_untracked(), None);
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 2800.0);
        assert_eq!((sent_since(f, n), f.top.get_untracked(), f.stick.get_untracked()), (None, 700.0, false));
        // Built again, and the person wheels before it is back: theirs is where it is read.
        f.rebuilt();
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(2500.0), false);
        scrolled_to(ui, viewport(40.0, 600.0), laid_out(2500.0), true);
        assert_eq!(f.restore.get_untracked(), None);
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 2600.0);
        assert_eq!(sent_since(f, n), None);
    }

    #[test]
    fn only_the_persons_own_move_up_stops_the_thread_following() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 3000.0);
        let drawn = drawn_of(ui).0;
        // While a turn runs, a view in the thread takes the keys (a queued message's Edit) and is panned to 200 px up;
        // a clamp to a stale height moves it up too: still followed, and back to the end each time (what streams is
        // followed), nothing drawn above.
        f.phase.set(Phase::Writing);
        for top in [2200.0, 1800.0, 100.0] {
            let (n, _) = f.to.get_untracked();
            scrolled_to(ui, viewport(top, 600.0), laid_out(3000.0), false);
            assert!(f.stick.get_untracked(), "a move up to {top} not the person's");
            assert_eq!(sent_since(f, n), Some(3000.0));
            scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
        }
        assert_eq!(drawn_of(ui).0, drawn);
        f.phase.set(Phase::Idle);
        // One wheel step up (or a touchpad's, the scroll bar dragged or its track pressed): the person reading back.
        let (n, _) = f.to.get_untracked();
        scrolled_to(ui, viewport(2360.0, 600.0), laid_out(3000.0), true);
        assert!(!f.stick.get_untracked());
        assert_eq!(sent_since(f, n), None);
        // More streams: it stays where it is read.
        list_laid(ui, 3100.0);
        assert_eq!(sent_since(f, n), None);
        // Back down within 80 px of the end by the person: followed again.
        scrolled_to(ui, viewport(2440.0, 600.0), laid_out(3100.0), true);
        assert!(f.stick.get_untracked());
        // Read back, and a request sent: to the end, followed.
        scrolled_to(ui, viewport(1000.0, 600.0), laid_out(3100.0), true);
        assert!(!f.stick.get_untracked());
        let (n, _) = f.to.get_untracked();
        follow(ui);
        assert!(f.stick.get_untracked());
        assert!(sent_since(f, n).is_some_and(|y| y >= 3100.0));
    }

    #[test]
    fn a_quotes_answer_the_thread_pans_to_is_read_where_it_is_and_one_in_view_leaves_the_thread_following() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 3000.0);
        // An answer drawn already, in view (or its own box in view though what is around it is not): nothing moves,
        // and the thread still follows, once it is flashed too; a later move up not the person's leaves it following.
        draw_item(ui, 12);
        assert!(f.stick.get_untracked());
        gone_to(ui);
        scrolled_to(ui, viewport(2200.0, 600.0), laid_out(3000.0), false);
        assert!(f.stick.get_untracked());
        list_laid(ui, 3100.0);
        scrolled_to(ui, viewport(2500.0, 600.0), laid_out(3100.0), false);
        // One the scroll view pans to, up away from the end, while a turn runs: the thread follows no more, and the
        // viewport stays there as more streams.
        f.phase.set(Phase::Writing);
        draw_item(ui, 12);
        let (n, _) = f.to.get_untracked();
        scrolled_to(ui, viewport(1200.0, 600.0), laid_out(3100.0), false);
        assert_eq!((f.stick.get_untracked(), f.going.get_untracked(), sent_since(f, n)), (false, false, None));
        list_laid(ui, 3200.0);
        assert_eq!(sent_since(f, n), None);
        // Followed again, and gone to one the person then wheels away from before the pan: the wheel is theirs, and
        // the pan is not looked for after it.
        follow(ui);
        scrolled_to(ui, viewport(2600.0, 600.0), laid_out(3200.0), false);
        draw_item(ui, 12);
        scrolled_to(ui, viewport(2560.0, 600.0), laid_out(3200.0), true);
        assert_eq!((f.stick.get_untracked(), f.going.get_untracked()), (false, false));
        // One not drawn: drawn above, and the thread follows no more at once (the place read is kept as it is laid
        // out, until the scroll view pans to it).
        follow(ui);
        scrolled_to(ui, viewport(2600.0, 600.0), laid_out(3200.0), false);
        assert!(f.stick.get_untracked());
        draw_item(ui, 2);
        assert!(!f.stick.get_untracked());
    }

    #[test]
    fn a_step_gone_to_as_the_thread_is_built_again_is_read_where_it_is_panned_to() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        // Show in chat from the Commands list, while the thread is not on screen (the Tasks view in its dock group):
        // a step drawn already is gone to, then the thread is built again, sent to its end, and panned to the step.
        let shown_in_chat = |phase: Phase| {
            read_at_its_end(ui, &send, 3000.0);
            f.phase.set(phase);
            draw_item(ui, 12);
            let _again = thread(ui, send.clone()).into_view();
            scrolled_to(ui, viewport(0.0, 600.0), laid_out(3000.0), false);
            assert!(f.stick.get_untracked(), "a new viewport at its top is no pan");
            list_laid(ui, 3000.0);
            scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
            assert!(f.stick.get_untracked());
        };
        for phase in [Phase::Writing, Phase::Idle] {
            shown_in_chat(phase);
            let (n, _) = f.to.get_untracked();
            scrolled_to(ui, viewport(1200.0, 600.0), laid_out(3000.0), false);
            assert_eq!((f.stick.get_untracked(), sent_since(f, n)), (false, None), "read where panned to ({phase:?})");
            // More is laid out (words wrap, more streams): it stays where it is read.
            list_laid(ui, 3100.0);
            assert_eq!(sent_since(f, n), None, "{phase:?}");
            follow(ui);
        }
        // A step in view at the end: nothing pans, and once it is flashed the thread still follows.
        shown_in_chat(Phase::Writing);
        gone_to(ui);
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 3100.0);
        assert_eq!((f.stick.get_untracked(), sent_since(f, n)), (true, Some(3100.0)));
    }

    #[test]
    fn the_thread_built_again_goes_to_its_end_followed_and_to_where_it_was_read_read_back() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 3000.0);
        let _first = thread(ui, send.clone()).into_view();
        // Followed: the Agent's dock group shows another view and it again, and its view is built again.
        let (n, _) = f.to.get_untracked();
        let _again = thread(ui, send.clone()).into_view();
        assert!(sent_since(f, n).is_some_and(|y| y >= 3000.0));
        assert!(f.stick.get_untracked());
        // Its first viewport, at the top: still followed, to the end.
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(3000.0), false);
        list_laid(ui, 3000.0);
        scrolled_to(ui, viewport(2400.0, 600.0), laid_out(3000.0), false);
        // Read back by the person, and built again: back to where it was read.
        scrolled_to(ui, viewport(1000.0, 600.0), laid_out(3000.0), true);
        let (n, _) = f.to.get_untracked();
        let _third = thread(ui, send.clone()).into_view();
        assert_eq!((sent_since(f, n), f.restore.get_untracked()), (Some(1000.0), Some(1000.0)));
        assert!(!f.stick.get_untracked());
    }

    #[test]
    fn a_view_panned_to_as_it_takes_the_keys_while_no_turn_runs_stays_seen_and_what_grows_next_is_followed() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        read_at_its_end(ui, &send, 3000.0);
        assert_eq!(f.phase.get_untracked(), Phase::Idle);
        // The last question's Edit box opens under an answer a screen tall, and takes the keys: the scroll view pans
        // up 500 px to it. Its top stays, and the thread still follows.
        let (n, _) = f.to.get_untracked();
        scrolled_to(ui, viewport(1900.0, 600.0), laid_out(3000.0), false);
        assert_eq!((f.top.get_untracked(), f.stick.get_untracked(), sent_since(f, n)), (1900.0, true, None));
        // The viewport changes size meanwhile at that top (a bar over the box): followed, to the end.
        scrolled_to(ui, viewport(1900.0, 480.0), laid_out(3000.0), false);
        assert_eq!(sent_since(f, n), Some(3000.0));
        scrolled_to(ui, viewport(2520.0, 480.0), laid_out(3000.0), false);
        // Panned up again, and then the thread grows (a request sent, a turn's first words): to the new end.
        scrolled_to(ui, viewport(1900.0, 480.0), laid_out(3000.0), false);
        let (n, _) = f.to.get_untracked();
        list_laid(ui, 3040.0);
        assert_eq!((sent_since(f, n), f.stick.get_untracked()), (Some(3040.0), true));
    }

    #[test]
    fn what_grows_or_changes_size_while_followed_is_followed_and_a_turn_follows_on_as_it_was() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "go", "q": 1}));
        take(json!({"type": "turn_start"}));
        let mut content = 2000.0;
        f.resized(content);
        scrolled_to(ui, viewport(content - 600.0, 600.0), laid_out(content), false);
        // Words streamed within a step, a call's output growing, a card opened, a compaction's mark: the list grows,
        // and the thread goes to its new end each time; a card folded: it shrinks, held at the end.
        for grown in [19.5, 300.0, 120.0, 48.0, -80.0] {
            content += grown;
            let (n, _) = f.to.get_untracked();
            list_laid(ui, content);
            assert_eq!(sent_since(f, n), Some(content));
            scrolled_to(ui, viewport(content - 600.0, 600.0), laid_out(content), false);
            assert!(f.stick.get_untracked());
        }
        // The window made smaller, a bar shown over the box: the viewport 120 px shorter at the same top, to the end.
        let (n, _) = f.to.get_untracked();
        scrolled_to(ui, viewport(content - 600.0, 480.0), laid_out(content), false);
        assert_eq!((f.stick.get_untracked(), sent_since(f, n)), (true, Some(content)));
        scrolled_to(ui, viewport(content - 480.0, 480.0), laid_out(content), false);
        // The box grows a line at a time, each less than NEAR_END: to the end at each, or the last lines end under it.
        for seen in [462.0, 444.0, 426.0] {
            let (n, _) = f.to.get_untracked();
            scrolled_to(ui, viewport(content - seen - 18.0, seen), laid_out(content), false);
            assert_eq!((f.stick.get_untracked(), sent_since(f, n)), (true, Some(content)), "{seen}");
            scrolled_to(ui, viewport(content - seen, seen), laid_out(content), false);
        }
        scrolled_to(ui, viewport(content - 480.0, 480.0), laid_out(content), false);
        // The next turn, said by the session (a goal's, a loop's): followed on, as it was.
        take(json!({"type": "turn_end", "ok": true}));
        take(json!({"type": "user", "text": "next", "q": 2, "carried": true}));
        take(json!({"type": "turn_start"}));
        assert!(f.stick.get_untracked());
        // Read back by the person: the next such turn does not take them down, nor the window changing size.
        scrolled_to(ui, viewport(500.0, 480.0), laid_out(content), true);
        take(json!({"type": "turn_end", "ok": true}));
        take(json!({"type": "user", "text": "again", "q": 3, "carried": true}));
        take(json!({"type": "turn_start"}));
        let (n, _) = f.to.get_untracked();
        scrolled_to(ui, viewport(500.0, 600.0), laid_out(content), false);
        list_laid(ui, content + 200.0);
        assert_eq!((f.stick.get_untracked(), sent_since(f, n)), (false, None));
        // A request the person sent (the session says it back): to the end, followed.
        take(json!({"type": "user", "text": "mine", "q": 4}));
        assert!(f.stick.get_untracked());
        assert!(sent_since(f, n).is_some_and(|y| y >= content));
        // Read back, then the session resumed (the thread made again): to the end, followed.
        scrolled_to(ui, viewport(100.0, 600.0), laid_out(content + 200.0), true);
        assert!(!f.stick.get_untracked());
        take(json!({"type": "state", "session": "s1", "messages": []}));
        assert!(f.stick.get_untracked());
    }

    /// A step of calls only first in what was read back joins the line of the last step of an older page put before
    /// it, as it would were the thread read whole.
    #[test]
    fn a_step_of_calls_only_first_in_the_thread_joins_the_line_of_an_older_pages_last_step() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let kept = |text: &str, id: &str| json!({"role": "assistant", "text": text, "tool_calls": [{"id": id, "name": "grep", "done": true, "ok": true}]});
        ui.take(&json!({"type": "state", "messages": [kept("", "c2")], "earlier": 1, "first_turn": 2}), &send);
        let steps = || -> Vec<crate::model::Answer> {
            ui.items.with_untracked(|l| {
                l.iter()
                    .filter_map(|i| match &i.kind {
                        Kind::Assistant(a) => Some(*a),
                        _ => None,
                    })
                    .collect()
            })
        };
        assert!(!steps()[0].follows.get_untracked(), "alone, it leads its line");
        ui.state::<Follow>().asked.set(Some(2));
        let page = json!({"type": "older", "before_turn": 2, "earlier": 0, "first_turn": 1,
            "messages": [{"role": "user", "text": "go", "q": 1}, kept("Looking.", "c1")]});
        ui.take(&page, &send);
        let [lead, follower] = steps()[..] else { panic!("two steps: {}", steps().len()) };
        assert!(follower.follows.get_untracked() && !lead.follows.get_untracked());
        assert!(lead.joined.get_untracked() == [follower], "its leader is told of it");
    }

    /// A step of a long turn as the fake model writes them: a paragraph of some 270 bytes and one call.
    fn long_step(ui: Ui) -> Item {
        let item = Item { id: ui.id(), kind: Kind::assistant(ui.scope) };
        if let Kind::Assistant(a) = &item.kind {
            a.text.set("Next I check what the last call showed against what the task asks. ".repeat(4));
            a.tools.set(vec![crate::model::Tool {
                name: "run_shell".into(),
                done: true,
                ok: true,
                text: "ok".into(),
                ..Default::default()
            }]);
        }
        item
    }

    /// A long turn begun and read back from its 20th step: its window, the steps' sender, and each count of items the
    /// thread's list would draw as it is told (the list's own reading of `from` and `until`).
    fn read_back_turn(ui: Ui) -> (Send, std::rc::Rc<std::cell::RefCell<Vec<usize>>>) {
        use std::rc::Rc;
        let send: Send = Rc::new(|_| {});
        register(ui, &send);
        let f = ui.state::<Follow>();
        let mut l = vec![Item { id: ui.id(), kind: Kind::User(crate::model::Question::of("longturn 1200")) }];
        l.extend((0..20).map(|_| long_step(ui)));
        ui.items.set(l);
        let counts = Rc::new(std::cell::RefCell::new(Vec::new()));
        let runs = counts.clone();
        floem::reactive::create_effect(move |_| {
            f.from.track();
            let until = f.until.get();
            runs.borrow_mut().push(ui.items.with(|l| {
                let now = first_drawn(f, l);
                drawn_items(l, now, drawn_end(l, now, until)).len()
            }));
        });
        // Scrolled up by the person, a screen from the top of a thread 5000 px high.
        f.content.set(5000.0);
        f.seen.set(600.0);
        f.top.set(600.0);
        change(f.stick, false);
        (send, counts)
    }

    /// `n` more steps of the turn, each ended.
    fn more_steps(ui: Ui, send: &Send, n: usize) {
        for _ in 0..n {
            let step = long_step(ui);
            ui.items.update(|l| l.push(step));
            crate::ext::taken(ui, &json!({"type": "step_end"}), send);
        }
    }

    #[test]
    fn a_step_is_some_blocks_and_the_items_drawn_end_where_the_thread_was_left_read_back() {
        let ui = Ui::new();
        // A paragraph and a call, in its box: three blocks; a table of 20 rows of two cells is its 40 cells' views,
        // some ten blocks, and a line more of it, the more.
        assert_eq!(blocks(&long_step(ui)), 3);
        let table = Item { id: ui.id(), kind: Kind::Notice(format!("intro\n\n{}", "| a | b |\n".repeat(20))) };
        assert_eq!(blocks(&table), 1 + 11);
        let l: Vec<Item> = (0..10).map(|_| long_step(ui)).collect();
        let id = |n: usize| l[n].id;
        assert_eq!(drawn_end(&l, 2, None), 10);
        assert_eq!(drawn_end(&l, 2, Some(id(5))), 6);
        // The item named gone: before the first made after it, never to the end.
        let mut gone = l.clone();
        gone.remove(5);
        assert_eq!(drawn_end(&gone, 2, Some(id(5))), 5);
        assert_eq!(drawn_end(&l, 7, Some(id(5))), 7, "never before the first drawn");
        // Under the viewport from the 6th on: 12 blocks there, so 12 is full and 13 is not.
        let under = |i: &Item| l.iter().position(|j| j.id == i.id).is_some_and(|n| n >= 6);
        assert!(full_under(&l, 0, 10, 12, under));
        assert!(!full_under(&l, 0, 10, 13, under));
    }

    #[test]
    fn a_thread_read_back_through_a_long_turn_stops_building_its_new_steps_and_builds_its_last_when_read_at_its_end() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 1200);
        let held = TAIL_MOST.div_ceil(3) + 1;
        // Built: what was drawn when the person scrolled up and some 30 steps more; the rest is kept.
        assert_eq!(ui.items.with_untracked(Vec::len), 1221);
        let most = *counts.borrow().iter().max().expect("drawn");
        assert!(most <= 21 + held, "never more than {} items built: {:?}", 21 + held, most);
        assert!(f.until.get_untracked().is_some() && !f.stick.get_untracked());
        assert_eq!(f.from.get_untracked(), None, "nothing above the viewport went");
        // The turn ends read back: still kept.
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert!(f.until.get_untracked().is_some());
        // 'Jump to the latest': the turn's last steps by their weight are built, never the 1200 kept, and the thread
        // goes to its end.
        counts.borrow_mut().clear();
        change(f.above, None);
        f.follow_on();
        trim(ui, 0);
        let (len, at) = ui.items.with_untracked(|l| (l.len(), first_drawn(f, l)));
        assert!(f.until.get_untracked().is_none() && f.stick.get_untracked() && f.fill.get_untracked());
        assert!(len - at <= DRAWN_MOST / weight(&long_step(ui)) + 1, "the last steps drawn: {}", len - at);
        assert!(counts.borrow().iter().all(|&n| n <= 40), "never all of them built at once: {:?}", counts.borrow());
        assert_eq!(f.to.get_untracked().1, 1.0e7, "to the end");
    }

    #[test]
    fn a_thread_read_back_is_built_at_its_end_when_jumped_to_or_a_question_is_sent_never_by_scrolling_down() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        // Scrolled down by the person to the end of what is drawn: no jump past the steps kept. Nothing more is
        // built, nothing let go, the thread not followed, the place read kept, 'Jump to the latest' still shown.
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        assert!(f.until.get_untracked().is_some());
        let (before, to) = (*counts.borrow().last().expect("drawn"), f.to.get_untracked());
        let drawn = || {
            ui.items.with_untracked(|l| {
                let now = first_drawn(f, l);
                (now, drawn_end(l, now, f.until.get_untracked()))
            })
        };
        let (now, end) = drawn();
        for _ in 0..3 {
            scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        }
        assert!(f.until.get_untracked().is_some() && !f.stick.get_untracked() && f.away());
        assert_eq!((*counts.borrow().last().expect("drawn"), f.to.get_untracked(), drawn()), (before, to, (now, end)));
        // 'N newer steps · Show' there says how many are kept.
        let kept = ui.items.with_untracked(|l| kept_after(l, end));
        assert_eq!(kept, ui.items.with_untracked(Vec::len) - end, "a step an item, each kept");
        assert!(kept > 250, "{kept}");
        // Pressed: the next of them, some TAIL_MOST blocks of whole steps, are built under those drawn; nothing above
        // goes, the viewport is not moved, the thread still read back with 'Jump to the latest'.
        let mut shown = 0;
        while f.until.get_untracked().is_some() {
            let (now, end) = drawn();
            counts.borrow_mut().clear();
            show_newer(ui);
            let (now2, end2) = drawn();
            assert_eq!(now2, now, "nothing above goes");
            let built = end2 - end;
            assert!(built >= 1 && built <= TAIL_MOST.div_ceil(3) + 1, "one chunk at a press: {built}");
            assert!(counts.borrow().iter().all(|&n| n <= end2 - now2 + 1), "{:?}", counts.borrow());
            assert!(!f.stick.get_untracked() && f.to.get_untracked() == to, "the place read kept");
            shown += 1;
            if f.until.get_untracked().is_none() {
                break;
            }
            // Scrolled down to it again while some are still kept: still no jump.
            scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
            assert!(!f.stick.get_untracked());
            assert!(shown < 20, "it ends");
        }
        assert!(shown >= 8, "some 32 steps a press, not all at once: {shown}");
        assert_eq!(drawn().1, ui.items.with_untracked(Vec::len), "all of them shown, the last press to the end");
        // Read at its end now (none kept), the person's own scroll there follows again.
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        assert!(f.stick.get_untracked());
        // 'Jump to the latest' while some are kept builds the end, never all of them at once.
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        show_newer(ui);
        counts.borrow_mut().clear();
        change(f.above, None);
        f.follow_on();
        trim(ui, 0);
        assert!(f.until.get_untracked().is_none() && f.stick.get_untracked());
        assert!(counts.borrow().iter().all(|&n| n <= 40), "never all of them built at once: {:?}", counts.borrow());
        assert!(ui.items.with_untracked(|l| drawn_at(l, f.from.get_untracked()) > 200), "its last steps");
        // A question sent from the box.
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        counts.borrow_mut().clear();
        follow(ui);
        assert!(f.until.get_untracked().is_none() && f.stick.get_untracked());
        assert!(counts.borrow().iter().all(|&n| n <= 40), "{:?}", counts.borrow());
        // Read back, a wheel notch up builds nothing more and lets nothing go.
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        let before = *counts.borrow().last().expect("drawn");
        scrolled_to(ui, viewport(560.0, 600.0), laid_out(5000.0), true);
        assert!(f.until.get_untracked().is_some() && !f.stick.get_untracked());
        assert_eq!(*counts.borrow().last().expect("drawn"), before);
    }

    #[test]
    fn a_thread_held_at_its_last_item_with_nothing_kept_yet_follows_again_when_scrolled_to_its_end() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        // The steps that come until the tail under the viewport is full: held at the last of them, none kept yet.
        let mut n = 0;
        while f.until.get_untracked().is_none() {
            more_steps(ui, &send, 1);
            n += 1;
            assert!(n < 100, "held at last");
        }
        assert_eq!(f.until.get_untracked(), ui.items.with_untracked(|l| last_kept(l)));
        assert_eq!(ui.items.with_untracked(|l| kept_after(l, l.len())), 0);
        // The turn ends there; the person scrolls to the end: no row stands there, so it follows again.
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        let before = *counts.borrow().last().expect("drawn");
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        assert!(f.until.get_untracked().is_none() && f.stick.get_untracked());
        assert_eq!(*counts.borrow().last().expect("drawn"), before, "nothing more built: all was drawn");
        // Held with one step kept after it: the scroll to the end does not follow (the row is there).
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _) = read_back_turn(ui);
        while f.until.get_untracked().is_none() {
            more_steps(ui, &send, 1);
        }
        more_steps(ui, &send, 1);
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        assert!(f.until.get_untracked().is_some() && !f.stick.get_untracked());
    }

    /// How many steps come to a thread read back before it is held (the tail under the viewport full).
    fn steps_to_hold() -> usize {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _) = read_back_turn(ui);
        let mut n = 0;
        while f.until.get_untracked().is_none() {
            more_steps(ui, &send, 1);
            n += 1;
            assert!(n < 100, "held at last");
        }
        n
    }

    #[test]
    fn a_thread_held_with_the_agents_question_last_follows_again_when_scrolled_to_its_end() {
        let n = steps_to_hold();
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _) = read_back_turn(ui);
        more_steps(ui, &send, n - 1);
        // The next step's call waits, is asked about, allowed, runs and ends, and then the step ends: it is held
        // there, the question the thread's last item.
        let step = long_step(ui);
        ui.items.update(|l| l.push(step));
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "tool_waiting", "id": "c9", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "rm -rf build", "question": "Run this?"}));
        take(json!({"type": "answered", "id": 7, "answer": "yes"}));
        take(json!({"type": "tool_start", "id": "c9", "name": "run_shell", "subject": "rm -rf build"}));
        take(json!({"type": "tool_end", "id": "c9", "name": "run_shell", "ok": true, "text": "ok"}));
        assert!(f.until.get_untracked().is_none(), "not held before the step ends");
        take(json!({"type": "step_end"}));
        assert!(ui.items.with_untracked(|l| matches!(l.last().map(|i| &i.kind), Some(Kind::Ask { .. }))));
        assert!(f.until.get_untracked().is_some() && !f.stick.get_untracked());
        assert_eq!(kept_under(ui).get_untracked(), 0, "nothing kept: no 'N newer steps · Show'");
        // The person scrolls to the end: it follows again.
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        assert!(f.until.get_untracked().is_none() && f.stick.get_untracked());
    }

    #[test]
    fn the_tail_says_the_turn_works_while_held_with_nothing_kept_and_not_over_steps_kept() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _) = read_back_turn(ui);
        while f.until.get_untracked().is_none() {
            more_steps(ui, &send, 1);
        }
        change(f.phase, Phase::Working);
        let kept = kept_under(ui);
        assert_eq!(kept.get_untracked(), 0);
        assert!(!tail_hidden(ui, kept), "'Working…' under the thread's last step");
        // One step kept after it: 'N newer steps · Show' stands there, not the tail.
        more_steps(ui, &send, 1);
        assert_eq!(kept.get_untracked(), 1);
        assert!(tail_hidden(ui, kept));
    }

    #[test]
    fn a_thread_shown_to_its_end_after_its_turn_ended_lets_its_steps_go_when_scrolled_to_its_end() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        crate::ext::taken(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(f.phase.get_untracked(), Phase::Idle);
        // 'N newer steps · Show' pressed until every step is built: none is kept, and no message comes to trim them.
        let mut presses = 0;
        while f.until.get_untracked().is_some() {
            show_newer(ui);
            presses += 1;
            assert!(presses < 20, "it ends");
        }
        assert_eq!(f.from.get_untracked(), None, "built from the first");
        // The person's own scroll to the end follows again and lets the steps above the last ones go.
        HEIGHT.set(Some(60.0));
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        HEIGHT.set(None);
        assert!(f.stick.get_untracked());
        let (len, at) = ui.items.with_untracked(|l| (l.len(), first_drawn(f, l)));
        assert!(at > 0, "steps let go");
        assert!(len - at <= DRAWN_MOST / weight(&long_step(ui)) + 1, "the last steps drawn: {}", len - at);
    }

    #[test]
    fn a_question_after_the_steps_drawn_is_drawn_and_a_step_kept_gone_to_is_drawn_alone() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, _counts) = read_back_turn(ui);
        more_steps(ui, &send, 100);
        let ask = Item {
            id: ui.id(),
            kind: Kind::Ask { id: 7, asked: Default::default(), answer: ui.scope.create_rw_signal(None) },
        };
        let ask_id = ask.id;
        ui.items.update(|l| l.push(ask));
        let drawn = || {
            ui.items.with_untracked(|l| {
                let now = first_drawn(f, l);
                drawn_items(l, now, drawn_end(l, now, f.until.get_untracked())).iter().map(|i| i.id).collect::<Vec<_>>()
            })
        };
        assert_eq!(drawn().last(), Some(&ask_id), "the agent's question is drawn");
        assert!(drawn().len() < 60);
        // A step kept (shown in chat from elsewhere) is gone to: its step alone is drawn, the thread not followed.
        let kept = ui.items.with_untracked(|l| l[90].id);
        draw_item(ui, kept);
        assert_eq!(drawn(), [kept, ask_id]);
        assert!(!f.stick.get_untracked() && f.going.get_untracked());
        // Laid out shorter than the viewport: the scroll view clamps it to the top, then tells it again where it is,
        // at the end of what is drawn. Neither is the person's: the go-to is kept, 'Jump to the latest' shown, and
        // a step ended meanwhile builds nothing.
        f.content.set(400.0);
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(400.0), false);
        scrolled_to(ui, viewport(0.0, 600.0), laid_out(400.0), false);
        more_steps(ui, &send, 1);
        assert!(!f.stick.get_untracked() && f.until.get_untracked().is_some());
        assert!(f.away(), "'Jump to the latest' is shown though what is drawn is shorter than the viewport");
        assert_eq!(drawn(), [kept, ask_id]);
        // 'Jump to the latest' builds the end.
        f.follow_on();
        trim(ui, 0);
        assert!(f.until.get_untracked().is_none());
        assert!(drawn().contains(&ask_id));
        assert_eq!(drawn().last().copied(), ui.items.with_untracked(|l| l.last().map(|i| i.id)), "to the end");
    }

    #[test]
    fn a_thread_made_again_while_a_step_kept_is_gone_to_is_drawn_again_once() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 100);
        let kept = ui.items.with_untracked(|l| l[90].id);
        draw_item(ui, kept);
        assert!(f.from.get_untracked().is_some() && f.until.get_untracked().is_some());
        counts.borrow_mut().clear();
        take(ui, &json!({"type": "state", "earlier": 0, "first_turn": 1}), &send);
        assert!(f.from.get_untracked().is_none() && f.until.get_untracked().is_none());
        assert_eq!(counts.borrow().len(), 1, "drawn once, never from the old first item to the end");
    }

    #[test]
    fn earlier_turns_asked_for_before_the_thread_read_back_is_built_at_its_end_are_not_put_above_it() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let (send, counts) = read_back_turn(ui);
        more_steps(ui, &send, 300);
        // 'Show earlier' at the top (every item kept is drawn, the session is asked), then 'Jump to the latest'
        // before the page comes.
        change(f.earlier, 1);
        show_earlier(ui, &send);
        assert_eq!(f.asked.get_untracked(), Some(1));
        counts.borrow_mut().clear();
        f.follow_on();
        trim(ui, 0);
        assert_eq!(f.asked.get_untracked(), None);
        let page = json!({"type": "older", "before_turn": 1, "earlier": 0, "first_turn": 1,
            "messages": [{"role": "user", "text": "go", "q": 1}, {"role": "assistant", "text": "Looking."}]});
        take(ui, &page, &send);
        assert_eq!(ui.items.with_untracked(Vec::len), 321, "the page is not put above");
        assert!(counts.borrow().iter().all(|&n| n <= 40), "never all of them built at once: {:?}", counts.borrow());
    }

    #[test]
    fn an_answers_blocks_follow_as_the_thread_does_and_show_reads_it_back() {
        let ui = Ui::new();
        let f = ui.state::<Follow>();
        let cap = cap(ui);
        assert_eq!(cap.most, ANSWER_MOST);
        assert!((cap.follows)(), "a thread is read at its end at first");
        change(f.stick, false);
        assert!(!(cap.follows)());
        change(f.stick, true);
        f.above.set(Some(Place { at: None, y: 0.0, content: 100.0 }));
        // 'Show' over an answer's earlier blocks: the thread is read back, and no place is kept from before.
        (cap.read_back)();
        assert!(!f.stick.get_untracked());
        assert_eq!(f.above.get_untracked(), None);
        // Read at the end of a thread 5000 px high when 'Show' was pressed: the scroll view telling that viewport
        // again (laid out, made larger) is not the person reading it at its end, and the blocks shown stay.
        f.content.set(5000.0);
        f.seen.set(600.0);
        f.top.set(4400.0);
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), false);
        scrolled_to(ui, viewport(4380.0, 620.0), laid_out(5000.0), false);
        assert!(!(cap.follows)(), "still read back");
        // The person scrolling to the end reads it there again, and the next viewport that comes there follows too.
        scrolled_to(ui, viewport(4400.0, 600.0), laid_out(5000.0), true);
        assert!((cap.follows)() && !f.shown.get_untracked());
        change(f.stick, true);
        // A turn's answer of small code blocks weighs by its views: far more than its bytes, so fewer steps are drawn.
        let answer = |text: String| {
            let kind = Kind::assistant(ui.scope);
            if let Kind::Assistant(a) = &kind {
                a.text.set(text);
            }
            Item { id: ui.id(), kind }
        };
        let codes: String = (0..20).map(|k| format!("```rust\nfn f{k}() {{\n    g({k});\n}}\n```\n\n")).collect();
        let prose = "word ".repeat(codes.len() / 5);
        assert!(weight(&answer(codes.clone())) > 8 * codes.len(), "{}", weight(&answer(codes.clone())));
        assert!(weight(&answer(prose.clone())) < 2 * prose.len());
        // An answer drawn from its last blocks only is copied whole all the same: its words, not its views.
        let long = codes.repeat(50);
        let l = vec![Item { id: 1, kind: Kind::User(crate::model::Question::of("go")) }, answer(long.clone())];
        assert!(weight(&l[1]) > 4 * ANSWER_MOST, "far more than an answer builds views for");
        assert_eq!(answer_words(&l, l[1].id).as_deref(), Some(long.trim_end()));
    }
}
