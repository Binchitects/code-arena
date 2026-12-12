//! An answer's rating, as the old Code Arena's web chat has it under an answer: a thumb up ("Good answer") and one
//! down ("Bad answer"), either kept at once, filled while it is the one given. The thumb also opens a box under the
//! answer for more: for a down vote a reason, for either some words and, when the session is kept with a chat in
//! Arena, whether the admins may read the chat; "Send" tells it, "Take back" takes the rating away. Every session's
//! answers can be rated: the driver keeps the rating on the answer (`rate` and `rated`) and the sync tells Arena once
//! the chat is kept there. A rating is shown again, with what was said with it, when the thread is read again.
//! The turns a note of Code Arena's starts (a job's end, a goal's next turn) are part of the answer of the question
//! before them, which has one rating, on its last step: an earlier step that holds it shows it until it is moved.
//! A goal's start is a question of its own, so its run is rated apart from the answer before it.

use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, NamedKey};
use floem::reactive::{Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::CursorStyle;
use floem::views::{
    Decorators, container, dyn_container, empty, h_stack, h_stack_from_iter, label, text_input, v_stack,
};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::control;
use crate::icons::icon;
use crate::keymap::{Focus, TakesKeys};
use crate::model::{Answer, Item, Kind, Rated};
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{button, look, pressable};

/// The reasons a down vote may give, as Arena names them and its web chat says them.
pub const REASONS: &[(&str, &str)] = &[
    ("wrong", "Wrong"),
    ("incomplete", "Incomplete"),
    ("too_long", "Too long"),
    ("unsafe", "Unsafe"),
    ("ignored_instructions", "Ignored instructions"),
    ("other", "Other"),
];

/// Whether this session's answers can be rated, and whether it is kept with a chat in Arena (the chat may be shared
/// with the admins only then), as `state` says.
#[derive(Clone, Copy)]
struct Rating {
    can: RwSignal<bool>,
    arena: RwSignal<bool>,
}

impl crate::ext::State for Rating {
    fn new(ui: Ui) -> Self {
        Rating { can: ui.scope.create_rw_signal(false), arena: ui.scope.create_rw_signal(false) }
    }
}

/// What `state.rating` says: whether answers can be rated, and whether the chat is in Arena. A driver before
/// `{can, arena}` said one bool for both.
pub fn can_of(v: &Value) -> (bool, bool) {
    match v.as_bool() {
        Some(b) => (b, b),
        None => (v["can"] == true, v["arena"] == true),
    }
}

/// The box under an answer: the thumb it is open for (none: closed), the reason chosen, the words and whether the
/// chat is shared.
#[derive(Clone, Copy)]
struct Told {
    side: RwSignal<Option<bool>>,
    reason: RwSignal<Option<&'static str>>,
    comment: RwSignal<String>,
    share: RwSignal<bool>,
}

/// What it adds to the window's registries, once at start: nothing of its own; the thumbs stand in the answer's
/// footer (`answer.rs`).
pub fn register(_ui: Ui, _send: &Send) {}

/// Whether the step `id` has thumbs: only where answers can be rated, under a turn's last step. (Tracked.)
pub(super) fn wanted(ui: Ui, id: u64, answer: Answer) -> bool {
    ui.state::<Rating>().can.get()
        && (answer.rating.with(Option::is_some)
            || ((answer.usage.with(Option::is_some) || !ui.running.get())
                && super::tools::ends(ui).with(|e| e.last.contains(&id))))
}

/// The thumbs of an answer's footer, the box one opens (under the footer), whether they are shown, and whether they
/// hold the footer drawn (the answer was rated, or the box is open).
pub(super) struct Thumbs {
    pub row: AnyView,
    pub more: AnyView,
    pub shown: Memo<bool>,
    pub held: Memo<bool>,
}

/// The session's messages that are this part's, taken in: whether answers can be rated (`state`), and a rating
/// as the driver kept it (`rated`). Never taken away from the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let (can, arena) = can_of(&m["rating"]);
            let r = ui.state::<Rating>();
            put(r.can, can);
            put(r.arena, arena);
        }
        "rated" => {
            let (Some(q), up) = (m["q"].as_u64(), m["up"].as_bool()) else { return false };
            let before_running = m["before_running"] == true;
            let (all, held) = ui.items.with_untracked(|l| (answers_of(l, q), held_by(l, q, before_running)));
            // The question's one rating is on its last step: another one that held it lets it go.
            let at = held.map(|(id, _)| id);
            for (_, a) in all.into_iter().filter(|(id, _)| Some(*id) != at) {
                put(a.rating, None);
                put(a.rated, None);
            }
            if let Some((_, a)) = held {
                put(a.rating, up);
                let said = Rated::from_json(&m["rating"]).or_else(|| up.map(|up| Rated { up, ..Rated::default() }));
                put(a.rated, said);
            }
        }
        _ => {}
    }
    false
}

/// Sets a signal only to a new value: what draws from it is drawn again only when it changed.
fn put<T: PartialEq + 'static>(s: RwSignal<T>, v: T) {
    if s.with_untracked(|now| *now != v) {
        s.set(v);
    }
}

/// The number of the question an item of the thread answers: the person's request before it, or the question a
/// note's turn before it is part of (0: the answer before the first question; none: not known). A message read at a
/// step of the answer (taken in) is no question of its own.
pub fn question_of(items: &[Item], id: u64) -> Option<u64> {
    let at = items.iter().position(|i| i.id == id)?;
    items[..at].iter().rev().find_map(|i| match &i.kind {
        Kind::User(q) if !q.taken_in => Some(asked(q)),
        _ => None,
    })?
}

/// The question a request begins the answer of: its own, or the one a note's turn is part of (none: not numbered).
fn asked(q: &crate::model::Question) -> Option<u64> {
    match q.begins_question() {
        true => Some(q.q).filter(|q| *q > 0),
        false => Some(q.within),
    }
}

/// Whether the answer at `id` is its turn's last step (the one rated): no answer after it before the next question.
/// The thread works it out for all its steps in one walk (`tools::Ends::last`); this is what that walk must say of
/// each.
#[cfg(test)]
pub fn last_of_turn(items: &[Item], id: u64) -> bool {
    let Some(at) = items.iter().position(|i| i.id == id) else { return false };
    !items[at + 1..]
        .iter()
        .take_while(|i| !matches!(&i.kind, Kind::User(q) if q.begins_question()))
        .any(|i| matches!(i.kind, Kind::Assistant(_)))
}

/// The answer of question `q` the driver keeps its rating on: the last of the answers after it.
#[cfg(test)]
fn answer_of(items: &[Item], q: u64) -> Option<Answer> {
    answers_of(items, q).pop().map(|(_, a)| a)
}

/// The steps of question `q`'s answer (each with its item's id), the turns of notes that are part of it with them.
fn answers_of(items: &[Item], q: u64) -> Vec<(u64, Answer)> {
    let mut now = None;
    let mut found = Vec::new();
    for i in items {
        match &i.kind {
            Kind::User(x) if !x.taken_in => now = asked(x),
            Kind::Assistant(a) if now == Some(q) => found.push((i.id, *a)),
            _ => {}
        }
    }
    found
}

/// The step of question `q`'s answer that holds the driver's rating: its last, or, while a note's turn of the answer
/// runs (`before_running`), the last before that turn (its steps do not hold it yet).
fn held_by(items: &[Item], q: u64, before_running: bool) -> Option<(u64, Answer)> {
    let to = match before_running {
        true => items
            .iter()
            .rposition(|i| matches!(&i.kind, Kind::User(x) if !x.taken_in && asked(x) == Some(q)))
            .unwrap_or(items.len()),
        false => items.len(),
    };
    answers_of(&items[..to], q).pop()
}

/// The rating of question `q`'s answer for the driver: up or down with what the box says (`None`: taken back).
pub fn request(q: u64, up: Option<bool>, reason: Option<&str>, comment: &str, share: bool) -> Value {
    let mut m = json!({"type": "rate", "q": q, "key": format!("rate:{q}")});
    match up {
        None => m["clear"] = json!(true),
        Some(up) => {
            m["up"] = json!(up);
            m["share"] = json!(share);
            if let Some(r) = reason.filter(|_| !up) {
                m["reason"] = json!(r);
            }
            if !comment.trim().is_empty() {
                m["comment"] = json!(comment.trim());
            }
        }
    }
    m
}

/// A thumb's tooltip: what it does, or, given, what more it offers.
pub fn tip(up: bool, given: bool) -> &'static str {
    match (up, given) {
        (true, false) => "Good answer",
        (false, false) => "Bad answer",
        (true, true) => "You liked this answer: say what was good, or take it back",
        (false, true) => "You rated this answer down: say why, or take it back",
    }
}

/// The thumbs under a finished answer (one that ended in a step of calls only too), and the box one opens. Hidden
/// while the session's answers cannot be rated and while the answer is written. Their glyphs are drawn while the
/// footer is (`lit`), or the answer was rated, or the box is open; their room is kept and Tab reaches them always.
pub(super) fn thumbs(ui: Ui, send: Send, id: u64, answer: Answer, lit: impl Fn() -> bool + Copy + 'static) -> Thumbs {
    let t = ui.colors;
    let can = ui.state::<Rating>().can;
    let Answer { text, usage, rating, rated, .. } = answer;
    // Under its turn's last step only (the thread is read last, and only when the rest holds).
    let shown = create_memo(move |_| {
        can.get()
            && (text.with(|x| !x.is_empty()) || usage.with(Option::is_some))
            && (rating.with(Option::is_some)
                || ((usage.with(Option::is_some) || !ui.running.get())
                    && super::tools::ends(ui).with(|e| e.last.contains(&id))))
    });
    // The view's own, gone with it (a turn's last step is built again when it is let go and drawn again): only
    // the view and the box in it read them.
    let told = Told {
        side: floem::reactive::create_rw_signal(None),
        reason: floem::reactive::create_rw_signal(None),
        comment: floem::reactive::create_rw_signal(String::new()),
        share: floem::reactive::create_rw_signal(false),
    };
    let q_of = move || ui.items.with_untracked(|l| question_of(l, id));
    let held = create_memo(move |_| rating.with(Option::is_some) || told.side.with(Option::is_some));
    let thumb = |up: bool| {
        let send = send.clone();
        let given = create_memo(move |_| rating.get() == Some(up));
        let name = match up {
            true => ("thumbsup", "thumbsup-filled"),
            false => ("thumbsdown", "thumbsdown-filled"),
        };
        // Left out, not painted clear, while the footer is not drawn (a clear icon is drawn black by one renderer).
        let glyph = container(dyn_container(move || given.get(), move |g| icon(if g { name.1 } else { name.0 }, 14.0)))
            .style(move |s| s.apply_if(!lit() && !held.get(), |s| s.hide()));
        let b = pressable(container(glyph), move || {
            let Some(q) = q_of() else { return };
            if told.side.get_untracked() == Some(up) {
                told.side.set(None);
                return;
            }
            // Kept at once; what the box says is more, and it opens with what was said with this side before.
            if rating.get_untracked() != Some(up) {
                rating.set(Some(up));
                rated.set(Some(Rated { up, ..Rated::default() }));
                send(request(q, Some(up), None, "", false));
            }
            let said = rated.get_untracked().filter(|r| r.up == up).unwrap_or_default();
            let reason = said.reason.as_deref().and_then(|r| REASONS.iter().find(|(v, _)| *v == r)).map(|(v, _)| *v);
            put(told.reason, reason);
            put(told.comment, said.comment);
            put(told.share, said.share);
            told.side.set(Some(up));
        })
        .style(move |s| {
            let c = t.get();
            let s = s
                .width(look::H_MD)
                .height(look::H_MD)
                .items_center()
                .justify_center()
                .border_radius(look::R_MD)
                .color(c.icon)
                .cursor(CursorStyle::Pointer)
                .hover(|s| s.background(c.toolbar_hover))
                .apply_if(told.side.get() == Some(up), |s| s.background(c.toolbar_hover));
            look::focus_ring(s, &c)
        });
        tooltip(super::actions::keyed(ui, id, b), move || label(move || tip(up, given.get())))
    };
    let row = h_stack((thumb(true), thumb(false)))
        .style(move |s| s.gap(2.0).items_center().apply_if(!shown.get(), |s| s.hide()));
    let open = create_memo(move |_| told.side.get());
    let more = dyn_container(
        move || open.get(),
        move |side| match side {
            Some(up) => boxed(ui, send.clone(), told, up, answer, q_of).into_any(),
            None => empty().into_any(),
        },
    );
    let more = more.style(move |s| s.width_full().apply_if(!shown.get(), |s| s.hide()));
    Thumbs { row: row.into_any(), more: more.into_any(), shown, held }
}

/// The box a thumb opens: what was wrong (a reason) or good, some words, whether the admins may read the chat, and
/// "Take back" and "Send".
fn boxed(
    ui: Ui,
    send: Send,
    told: Told,
    up: bool,
    answer: Answer,
    q_of: impl Fn() -> Option<u64> + Copy + 'static,
) -> AnyView {
    let t = ui.colors;
    let Answer { rating, rated, .. } = answer;
    // The chat is offered to the admins only when it is kept in Arena: a vote kept here never shares it.
    let arena = ui.state::<Rating>().arena;
    let go = {
        let send = send.clone();
        move || {
            let Some(q) = q_of() else { return };
            let words = told.comment.get_untracked();
            let (reason, share) = (told.reason.get_untracked(), told.share.get_untracked() && arena.get_untracked());
            let comment = words.trim().to_string();
            rated.set(Some(Rated { up, reason: reason.filter(|_| !up).map(str::to_string), comment, share }));
            send(request(q, Some(up), reason, &words, share));
            told.side.set(None);
        }
    };
    let back = move || {
        let Some(q) = q_of() else { return };
        put(rating, None);
        put(rated, None);
        send(request(q, None, None, "", false));
        told.side.set(None);
    };
    let title = label(move || if up { "What was good" } else { "What was wrong" })
        .style(|s| crate::widgets::bold(s.font_size(12.0)));
    let reasons = h_stack_from_iter(REASONS.iter().map(|&(value, words)| {
        let on = create_memo(move |_| told.reason.get() == Some(value));
        let pick = move || told.reason.set(if on.get_untracked() { None } else { Some(value) });
        control(t, label(move || words), pick).style(move |s| {
            let c = t.get();
            s.height(look::H_MD)
                .items_center()
                .padding_horiz(8.0)
                .border(1.0)
                // R_XL is half the height: a pill.
                .border_radius(look::R_XL)
                .border_color(if on.get() { c.focus } else { c.widget_border })
                .font_size(11.0)
                .cursor(CursorStyle::Pointer)
                .selectable(false)
                .apply_if(on.get(), |s| s.background(c.toolbar_hover))
                .hover(|s| s.background(c.toolbar_hover))
        })
    }))
    .style(move |s| s.gap(4.0).flex_wrap(floem::style::FlexWrap::Wrap).apply_if(up, |s| s.hide()));
    let on_enter = go.clone();
    let input = text_input(told.comment)
        .placeholder("Tell more (optional)")
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            match &k.key.logical_key {
                Key::Named(NamedKey::Enter) => on_enter(),
                Key::Named(NamedKey::Escape) => told.side.set(None),
                _ => return EventPropagation::Continue,
            }
            EventPropagation::Stop
        })
        .takes_keys(Focus::Input)
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .min_width(0.0)
                .height(look::H_LG)
                .padding_horiz(6.0)
                .font_size(look::TEXT_SM)
                .border(1.0)
                .border_radius(look::R_MD)
                .border_color(c.widget_border)
                .background(c.input_bg)
                .color(c.input_fg)
                .focus(|s| s.border_color(c.focus));
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        });
    let share = told.share;
    let mark = container(icon("check", 14.0).style(move |s| s.apply_if(!share.get(), |s| s.hide()))).style(move |s| {
        let c = t.get();
        s.width(18.0)
            .height(18.0)
            .flex_shrink(0.0_f32)
            .items_center()
            .justify_center()
            .border(1.0)
            .border_radius(look::R_SM)
            .border_color(c.checkbox_border)
            .background(c.checkbox_bg)
            .color(c.checkbox_fg)
    });
    let hint = if up { "went well" } else { "went wrong" };
    let said = v_stack((
        label(|| "Share this chat with the admins").style(|s| s.font_size(12.0)),
        label(move || {
            format!("They can then read it, to see what {hint}. Otherwise they see only its title, the model and your words.")
        })
        .style(move |s| s.font_size(11.0).color(t.get().desc)),
    ))
    .style(|s| s.gap(2.0).min_width(0.0).flex_shrink(1.0_f32));
    let tick = control(t, h_stack((mark, said)), move || share.update(|o| *o = !*o))
        .style(move |s| s.gap(8.0).items_start().apply_if(!arena.get(), |s| s.hide()));
    let here = label(|| "Kept with this session, and told to Arena once the chat is kept there.")
        .style(move |s| s.font_size(11.0).color(t.get().desc).apply_if(arena.get(), |s| s.hide()));
    let buttons = h_stack((
        button(t, "Take back", false, back),
        empty().style(|s| s.flex_grow(1.0_f32)),
        button(t, "Send", true, go),
    ))
    .style(|s| s.items_center().width_full());
    v_stack((title, reasons, input, tick, here, buttons))
        .style(move |s| {
            let c = t.get();
            s.gap(8.0)
                .padding(10.0)
                .width_full()
                .max_width(420.0)
                .border(1.0)
                .border_radius(look::R_LG)
                .border_color(c.widget_border)
                .background(c.widget)
                .color(c.fg)
        })
        .into_any()
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn items(ui: Ui) -> Vec<Item> {
        ui.items.get_untracked()
    }

    #[test]
    fn an_answer_is_of_the_question_before_it_and_its_rating_goes_on_the_last() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Hello."}));
        take(json!({"type": "user", "text": "and the tests?", "q": 2}));
        take(json!({"type": "text", "delta": "They pass."}));
        let l = items(ui);
        let answers: Vec<u64> =
            l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).filter_map(|i| question_of(&l, i.id)).collect();
        assert_eq!(answers, [1, 2]);
        assert!(answer_of(&l, 2).is_some_and(|a| a.text.get_untracked() == "They pass."));
        assert!(answer_of(&l, 3).is_none() && answer_of(&l, 0).is_none());
    }

    #[test]
    fn only_a_turns_last_step_is_rated_though_a_message_read_meanwhile_comes_between_its_steps() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Looking."}));
        take(json!({"type": "queued", "id": "w1", "text": "and the tests"}));
        take(json!({"type": "step_end"}));
        take(json!({"type": "took_in", "id": "w1", "q": 1, "text": "and the tests"}));
        take(json!({"type": "text", "delta": "Done."}));
        take(json!({"type": "user", "text": "thanks", "q": 2}));
        take(json!({"type": "text", "delta": "Welcome."}));
        let l = items(ui);
        let steps: Vec<(String, bool)> = l
            .iter()
            .filter_map(|i| match &i.kind {
                Kind::Assistant(a) => Some((a.text.get_untracked(), last_of_turn(&l, i.id))),
                _ => None,
            })
            .collect();
        let step = |w: &str, last| (w.to_string(), last);
        assert_eq!(steps, [step("Looking.", false), step("Done.", true), step("Welcome.", true)]);
        assert!(!last_of_turn(&l, 999), "no such item");
    }

    #[test]
    fn a_goals_next_turn_is_part_of_the_answer_of_the_question_before_it_live_and_read_again() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Hello."}));
        take(json!({"type": "turn_end"}));
        take(
            json!({"type": "user", "text": "(Code Arena) Goal (turn 2): x", "note": true, "within": 1, "carried": true}),
        );
        take(json!({"type": "text", "delta": "Working on it."}));
        let l = items(ui);
        let ids: Vec<u64> = l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).map(|i| i.id).collect();
        let (first, goal) = (ids[0], ids[1]);
        // The thumbs are under the goal's step, and say question 1, whose answer it is now.
        assert_eq!((question_of(&l, first), question_of(&l, goal)), (Some(1), Some(1)));
        assert!(!last_of_turn(&l, first) && last_of_turn(&l, goal));
        assert!(answer_of(&l, 1).is_some_and(|a| a.text.get_untracked() == "Working on it."));
        // The rating the step before held (read again so) goes to the last, as the driver keeps it.
        let answer = |id: u64| match l.iter().find(|i| i.id == id).map(|i| &i.kind) {
            Some(Kind::Assistant(a)) => *a,
            _ => panic!("no answer {id}"),
        };
        answer(first).rating.set(Some(true));
        take(json!({"type": "rated", "q": 1, "up": false}));
        assert_eq!((answer(first).rating.get_untracked(), answer(goal).rating.get_untracked()), (None, Some(false)));
        // While the goal's turn runs the driver keeps it on the step before: so does the window.
        take(json!({"type": "rated", "q": 1, "up": true, "before_running": true}));
        assert_eq!((answer(first).rating.get_untracked(), answer(goal).rating.get_untracked()), (Some(true), None));
        // A reply that says no question changes nothing.
        take(json!({"type": "rated", "up": null}));
        assert_eq!(answer(first).rating.get_untracked(), Some(true));
        // Read again from a page that begins in a goal's next turns, and in a session of a job's end only.
        let msgs = json!([
            {"role": "user", "text": "(Code Arena) Goal (turn 9): x", "note": true, "within": 4, "turn": 40},
            {"role": "assistant", "text": "Still on it.", "turn": 40},
        ]);
        ui.take(&json!({"type": "state", "messages": msgs, "rating": {"can": true, "arena": false}}), &send);
        let l = items(ui);
        let step = l.iter().find(|i| matches!(i.kind, Kind::Assistant(_))).map(|i| i.id).expect("the step");
        assert_eq!(question_of(&l, step), Some(4));
        let msgs = json!([
            {"role": "user", "text": "(Code Arena: job 1 ended)", "note": true, "within": 0, "turn": 1},
            {"role": "assistant", "text": "Seen.", "turn": 1},
        ]);
        ui.take(&json!({"type": "state", "messages": msgs, "rating": {"can": true, "arena": false}}), &send);
        let l = items(ui);
        let step = l.iter().find(|i| matches!(i.kind, Kind::Assistant(_))).map(|i| i.id).expect("the step");
        assert_eq!(question_of(&l, step), Some(0), "the answer before the first question");
        assert!(answer_of(&l, 0).is_some());
    }

    #[test]
    fn a_goals_start_is_a_question_so_its_run_and_the_answer_before_hold_a_rating_each() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Hello."}));
        take(json!({"type": "turn_end"}));
        take(json!({"type": "rated", "q": 1, "up": true}));
        take(json!({"type": "user", "text": "(Code Arena) Goal: x", "note": true, "q": 2, "carried": true}));
        take(json!({"type": "text", "delta": "A step."}));
        take(json!({"type": "turn_end"}));
        take(json!({"type": "user", "text": "(Code Arena) Goal (turn 2): x", "note": true, "within": 2}));
        take(json!({"type": "text", "delta": "Met."}));
        take(json!({"type": "turn_end"}));
        let l = items(ui);
        let ids: Vec<u64> = l.iter().filter(|i| matches!(i.kind, Kind::Assistant(_))).map(|i| i.id).collect();
        let questions: Vec<Option<u64>> = ids.iter().map(|id| question_of(&l, *id)).collect();
        assert_eq!(questions, [Some(1), Some(2), Some(2)]);
        // Thumbs under answer 1 and under the goal's last step.
        let lasts: Vec<bool> = ids.iter().map(|id| last_of_turn(&l, *id)).collect();
        assert_eq!(lasts, [true, false, true]);
        let ends = super::super::tools::Ends::of(&l, false);
        assert!(ends.under.contains(&ids[0]) && ends.under.contains(&ids[2]), "{ends:?}");
        take(json!({"type": "rated", "q": 2, "up": false}));
        let rating = |id: u64| match l.iter().find(|i| i.id == id).map(|i| &i.kind) {
            Some(Kind::Assistant(a)) => a.rating.get_untracked(),
            _ => panic!("no answer {id}"),
        };
        assert_eq!(ids.iter().map(|id| rating(*id)).collect::<Vec<_>>(), [Some(true), None, Some(false)]);
    }

    #[test]
    fn a_rating_the_driver_says_and_whether_answers_can_be_rated_are_taken_in() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Hello."}));
        take(json!({"type": "rated", "q": 1, "up": false, "key": "rate:1"}));
        let a = answer_of(&items(ui), 1).expect("the answer");
        assert_eq!(a.rating.get_untracked(), Some(false));
        take(json!({"type": "rated", "q": 1, "up": null}));
        assert_eq!(a.rating.get_untracked(), None);
        assert!(!ui.state::<Rating>().can.get_untracked());
        take(json!({"type": "state", "messages": [], "rating": true}));
        assert!(ui.state::<Rating>().can.get_untracked());
        // Every session's answers: one kept here only offers no share.
        take(json!({"type": "state", "messages": [], "rating": {"can": true, "arena": false}}));
        let r = ui.state::<Rating>();
        assert!(r.can.get_untracked() && !r.arena.get_untracked());
        assert_eq!(can_of(&json!({"can": true, "arena": true})), (true, true));
        assert_eq!(can_of(&json!(null)), (false, false));
    }

    #[test]
    fn a_rating_said_whole_is_kept_with_the_answer_for_its_box() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let take = |m: Value| ui.take(&m, &send);
        take(json!({"type": "user", "text": "hi", "q": 1}));
        take(json!({"type": "text", "delta": "Hello."}));
        take(json!({"type": "rated", "q": 1, "up": false,
                    "rating": {"up": false, "reason": "wrong", "comment": "too short", "share": false}}));
        let a = answer_of(&items(ui), 1).expect("the answer");
        let said = Rated { up: false, reason: Some("wrong".into()), comment: "too short".into(), share: false };
        assert_eq!((a.rating.get_untracked(), a.rated.get_untracked()), (Some(false), Some(said)));
        // From a driver that says only the side.
        take(json!({"type": "rated", "q": 1, "up": true}));
        assert_eq!(a.rated.get_untracked(), Some(Rated { up: true, ..Rated::default() }));
        take(json!({"type": "rated", "q": 1, "up": null, "rating": null}));
        assert_eq!((a.rating.get_untracked(), a.rated.get_untracked()), (None, None));
    }

    #[test]
    fn a_thread_read_again_shows_the_rating_kept_on_its_answer() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let msgs = json!([
            {"role": "user", "text": "hi", "q": 1, "turn": 1},
            {"role": "assistant", "text": "", "tools": ["read_file"], "turn": 1},
            {"role": "assistant", "text": "Hello.", "turn": 1, "rating": true},
            {"role": "user", "text": "and?", "q": 2, "turn": 2},
            {"role": "assistant", "text": "No.", "turn": 2,
             "rating": {"up": false, "reason": "incomplete", "comment": "why"}},
        ]);
        ui.take(&json!({"type": "state", "messages": msgs, "rating": {"can": true, "arena": false}}), &send);
        assert_eq!(answer_of(&items(ui), 1).map(|a| a.rating.get_untracked()), Some(Some(true)));
        let two = answer_of(&items(ui), 2).expect("the second answer");
        let said = Rated { up: false, reason: Some("incomplete".into()), comment: "why".into(), share: false };
        assert_eq!((two.rating.get_untracked(), two.rated.get_untracked()), (Some(false), Some(said)));
    }

    #[test]
    fn the_request_says_what_the_box_says_and_a_rating_taken_back_says_only_that() {
        assert_eq!(
            request(2, Some(false), Some("wrong"), "  not so ", true),
            json!({"type": "rate", "q": 2, "key": "rate:2", "up": false, "share": true, "reason": "wrong",
                "comment": "not so"})
        );
        assert_eq!(
            request(2, Some(true), Some("wrong"), " ", false),
            json!({"type": "rate", "q": 2, "key": "rate:2", "up": true, "share": false})
        );
        assert_eq!(request(2, None, None, "", false), json!({"type": "rate", "q": 2, "key": "rate:2", "clear": true}));
        assert_eq!((tip(true, false), tip(false, false)), ("Good answer", "Bad answer"));
    }
}
