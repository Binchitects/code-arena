//! The watch of a pull request's checks (`/pr watch`), over the input: a line that says where it is, with Stop, and
//! once the agent has a fix the question before its push, a card of what goes where with Push or Don't Push. No key
//! of the card presses Push. What is said of it is in the thread too, by the session.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::TextOverflow;
use floem::views::{Decorators, dyn_container, empty, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::pr_bar::{facts, facts_of, text};
use crate::state::{Send, Ui};
use crate::widgets::{bold, form, look};

/// The question before a push, as the driver says it (`pr_watch{state: "question", proposal}`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub asks: String,
    pub facts: Vec<(String, String)>,
}

/// Where the watch is, by its number. No line: nothing is watched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub id: u64,
    pub line: String,
    pub question: Option<Question>,
}

impl Shown {
    /// A `pr_watch` line, or the same in `state` (null: nothing is watched). One this window does not know is a line.
    pub fn of(m: &Value) -> Shown {
        let state = m["state"].as_str().unwrap_or("");
        if matches!(state, "" | "ended") {
            return Shown::default();
        }
        let p = &m["proposal"];
        Shown {
            id: m["id"].as_u64().unwrap_or(0),
            line: text(&m["text"]),
            question: (state == "question").then(|| Question {
                asks: p["asks"].as_str().unwrap_or("Push the fix?").to_string(),
                facts: facts_of(&p["facts"]),
            }),
        }
    }
}

pub fn answer(id: u64, yes: bool) -> Value {
    json!({"type": "pr_watch_answer", "id": id, "yes": yes})
}

#[derive(Clone, Copy)]
struct Bar(RwSignal<Shown>);

impl crate::ext::State for Bar {
    fn new(ui: Ui) -> Self {
        Bar(ui.scope.create_rw_signal(Shown::default()))
    }
}

/// Where it is, in a line, with Stop.
fn stands(ui: Ui, send: Send, line: String) -> AnyView {
    let t = ui.colors;
    h_stack((
        crate::icons::icon("git-pull-request", 14.0).style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
        label(move || line.clone()).style(|s| {
            s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis).font_size(12.0)
        }),
        form::button(ui, || "Stop".into(), false, || true, move || send(json!({"type": "pr_watch_stop"}))),
    ))
    .style(move |s| super::bar(t, s).gap(6.0).items_center().width_full())
    .into_any()
}

fn asks(ui: Ui, send: Send, id: u64, q: Question) -> AnyView {
    let t = ui.colors;
    let press = move |yes: bool| {
        let send = send.clone();
        move || {
            send(answer(id, yes));
            crate::chat_bridge::focus(ui);
        }
    };
    let buttons = h_stack((
        form::button(ui, || "Push".into(), true, || true, press(true)),
        form::button(ui, || "Don't Push".into(), false, || true, press(false)),
    ))
    .style(|s| s.gap(look::GAP_SM).items_center());
    let head = label(move || q.asks.clone()).style(move |s| bold(s).font_size(13.0));
    let inner = v_stack((head, facts(ui, q.facts), buttons))
        .style(|s| s.gap(8.0).width_full().min_width(0.0).padding_vert(4.0));
    // In a low window it scrolls, so that its buttons can be reached.
    scroll(inner)
        .style(move |s| super::bar(t, s).width_full().max_height((ui.window.get().1 * 0.6).max(160.0)))
        .into_any()
}

fn view(ui: Ui, send: Send) -> impl IntoView {
    let shown = ui.state::<Bar>().0;
    dyn_container(
        move || shown.get(),
        move |now| match now.question {
            _ if now.line.is_empty() => empty().into_any(),
            None => stands(ui, send.clone(), now.line),
            Some(q) => asks(ui, send.clone(), now.id, q),
        },
    )
    .style(move |s| s.width_full().min_width(0.0).apply_if(shown.with(|n| n.line.is_empty()), |s| s.hide()))
}

/// What it adds to the window's registries, once at start: its bar over the input.
pub fn register(_ui: Ui, _send: &Send) {
    super::slots::add(super::slots::Slot::Bars, "pr-watch", 26, |ui, send| view(ui, send).into_any());
}

/// The session's messages that are this part's, taken in.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let now = match m["type"].as_str().unwrap_or("") {
        "pr_watch" => Shown::of(m),
        "state" => Shown::of(&m["pr_watch"]),
        // The question in words, for a face that has no card for it.
        "notice" => return m["card"] == "pr_watch",
        _ => return false,
    };
    let shown = ui.state::<Bar>().0;
    if shown.with_untracked(|was| *was != now) {
        shown.set(now);
    }
    false
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn it_is_a_line_until_there_is_a_fix_to_ask_about_and_gone_once_it_has_ended() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let shown = ui.state::<Bar>().0;
        let waiting = json!({"type": "pr_watch", "id": 2, "state": "waiting", "text": "2 of 5 checks passed."});
        ui.take(&waiting, &send);
        assert_eq!(shown.get_untracked(), Shown { id: 2, line: "2 of 5 checks passed.".into(), question: None });
        let question = json!({"type": "pr_watch", "id": 2, "state": "question", "text": "It waits for your yes.",
            "proposal": {"asks": "Push the fix to pull request #7?", "facts": [{"name": "Branch", "text": "feature"}]}});
        ui.take(&json!({"type": "state", "pr_watch": question}), &send);
        let q = shown.get_untracked().question.expect("a question");
        assert_eq!((q.asks.as_str(), q.facts.len()), ("Push the fix to pull request #7?", 1));
        ui.take(&json!({"type": "pr_watch", "id": 2, "state": "ended", "text": "x", "said": "Ended."}), &send);
        assert_eq!(shown.get_untracked(), Shown::default());
        assert_eq!(answer(2, true), json!({"type": "pr_watch_answer", "id": 2, "yes": true}));
    }

    #[test]
    fn its_words_for_older_faces_are_not_shown_twice() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let before = ui.items.with_untracked(|l| l.len());
        ui.take(&json!({"type": "notice", "text": "Push it?", "card": "pr_watch"}), &send);
        assert_eq!(ui.items.with_untracked(|l| l.len()), before);
    }
}
