//! The agent's question to the person (`ask_person`): a card in the thread while it waits, with the options of each
//! question (one or several may be picked), a line for the person's own words, Send and Skip. Tab goes from one to
//! the next and Enter or Space presses it; Enter in the line sends once every question has an answer. Once it is
//! over (answered here or on another face, skipped, or its turn ended) the card goes: the call's own row says it,
//! "Asked Which database? · SQLite", worked out from the call and its result (`said_of`), so a session opened later
//! reads the same.

use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, empty, h_stack, label, text_input, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::control;
use crate::icons::icon;
use crate::keymap::{Focus, TakesKeys};
use crate::model::{Item, Kind};
use crate::state::{Send, Ui};
use crate::widgets::{bold, form, look};

/// The tool, by the name the model calls it.
pub const TOOL: &str = "ask_person";

/// How a result says that the person skipped, before what the agent is told to do then.
const SKIPPED: &str = "The person skipped it";

/// How a result says an answer the person wrote.
const OWN_WORDS: &str = "in their own words: ";

/// The mark of one that may be picked: its box or its circle.
const MARK: f64 = 16.0;

/// One question with what the person has said to it so far. Its signals are the window's own, so what was picked stays
/// while the thread lets the card go and draws it again.
#[derive(Clone, Debug, PartialEq)]
pub struct One {
    pub header: String,
    pub question: String,
    /// Each option's label, and what it means (empty: not said).
    pub options: Vec<(String, String)>,
    pub multi: bool,
    picked: RwSignal<Vec<usize>>,
    text: RwSignal<String>,
}

impl One {
    fn of(ui: Ui, q: &Value) -> One {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        One {
            header: s(&q["header"]),
            question: s(&q["question"]),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| (s(&o["label"]), s(&o["description"])))
                .filter(|(label, _)| !label.is_empty())
                .collect(),
            multi: q["multi"] == true,
            picked: ui.scope.create_rw_signal(Vec::new()),
            text: ui.scope.create_rw_signal(String::new()),
        }
    }

    /// An option pressed: where several may be picked it goes in or out; else it is the one, and pressed again none is.
    fn press(&self, n: usize) {
        self.picked.update(|p| {
            if p.contains(&n) {
                p.retain(|x| *x != n);
            } else {
                if !self.multi {
                    p.clear();
                }
                p.push(n);
                p.sort_unstable();
            }
        });
    }

    /// Whether anything is said to it (followed).
    fn said(&self) -> bool {
        self.picked.with(|p| !p.is_empty()) || self.text.with(|t| !t.trim().is_empty())
    }

    /// The answer, as the session takes it.
    fn answer(&self) -> Value {
        let picked: Vec<&str> = self.picked.with_untracked(|p| {
            p.iter().filter_map(|n| self.options.get(*n)).map(|(label, _)| label.as_str()).collect()
        });
        match self.text.with_untracked(|t| t.trim().to_string()) {
            t if t.is_empty() => json!({"picked": picked}),
            t => json!({"picked": picked, "text": t}),
        }
    }
}

/// The questions of one call.
pub type Asked = Rc<Vec<One>>;

/// What Send says: each question's answer, one left open with nothing picked. None while nothing is said at all.
fn answers(id: u64, all: &[One]) -> Option<Value> {
    all.iter().any(One::said).then(
        || json!({"type": "question_answer", "id": id, "answers": all.iter().map(One::answer).collect::<Vec<_>>()}),
    )
}

/// What the person said, from the call's result, on one line for its row: "SQLite", "SQLite, Postgres", "keep it
/// small"; "Skipped". Empty when nobody was asked.
pub fn said_of(result: &str) -> String {
    if result.starts_with(SKIPPED) {
        return "Skipped".into();
    }
    let mut lines = result.lines().peekable();
    let mut said = Vec::new();
    while let Some(l) = lines.next() {
        // An answer comes right after its question: words of the person's that look like one are not taken for one.
        if l.starts_with("Q: ")
            && let Some(a) = lines.next_if(|a| a.starts_with("A: "))
        {
            let a = a.trim_start_matches("A: ").replace(OWN_WORDS, "");
            said.push(if a.starts_with("(no answer") { "no answer".to_string() } else { a });
        }
    }
    let said = said.join(" \u{b7} ");
    if said.chars().count() > 80 { said.chars().take(79).chain(['…']).collect() } else { said }
}

/// What a call asked, in words, for its row opened: each question with its options under it. Empty when its arguments
/// hold no question.
pub(super) fn written(arguments: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    let one = |q: &Value| {
        let mut lines = vec![s(&q["question"])];
        for o in q["options"].as_array().into_iter().flatten() {
            // An option may be given as its label alone.
            let label = if o.is_string() { s(o) } else { s(&o["label"]) };
            let means = s(&o["description"]);
            lines.push(format!("\u{2022} {label}{}{means}", if means.is_empty() { "" } else { ": " }));
        }
        lines.join("\n")
    };
    let asked = arguments["questions"].as_array().into_iter().flatten().filter(|q| q["question"].is_string());
    asked.map(one).collect::<Vec<_>>().join("\n\n")
}

/// The card of a call's questions.
pub(super) fn card(ui: Ui, send: Send, id: u64, asked: Asked) -> AnyView {
    let t = ui.colors;
    let all = asked.clone();
    let can = create_memo(move |_| all.iter().any(One::said));
    // The card goes when the session says the question is over, and the keys with it: they go to the input.
    let go = {
        let (send, all) = (send.clone(), asked.clone());
        move || {
            if let Some(m) = answers(id, &all) {
                send(m);
                crate::chat_bridge::focus(ui);
            }
        }
    };
    let skip = move || {
        send(json!({"type": "question_answer", "id": id, "skipped": true}));
        crate::chat_bridge::focus(ui);
    };
    let enter = {
        let (go, all) = (go.clone(), asked.clone());
        Rc::new(move || {
            if all.iter().all(One::said) {
                go();
            }
        })
    };
    let head = h_stack((
        icon("question", 14.0).style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
        label(|| "The agent asks").style(move |s| s.color(t.get().desc).font_size(look::TEXT_SM)),
    ))
    .style(|s| s.gap(6.0).items_center());
    let mut parts = vec![head.into_any()];
    parts.extend(asked.iter().enumerate().map(|(n, q)| {
        let enter = enter.clone();
        // A little more room between two questions than between the parts of one.
        container(one(ui, q, move || enter()))
            .style(move |s| s.width_full().min_width(0.0).apply_if(n > 0, |s| s.margin_top(look::GAP)))
            .into_any()
    }));
    parts.push(
        h_stack((
            form::button(ui, || "Send".into(), true, move || can.get(), go),
            form::button(ui, || "Skip".into(), false, || true, skip),
            label(|| "Skipped, the agent chooses and says what it assumed.").style(move |s| {
                s.color(t.get().desc)
                    .font_size(look::TEXT_SM)
                    .line_height(1.4)
                    .text_overflow(TextOverflow::Wrap)
                    .min_width(0.0)
                    .flex_basis(0.0)
                    .flex_grow(1.0_f32)
            }),
        ))
        .style(|s| s.gap(look::GAP_SM).items_center().width_full().min_width(0.0))
        .into_any(),
    );
    v_stack_from_iter(parts).style(move |s| super::ask::framed(s, &t.get())).into_any()
}

/// One question: its topic, its words, its options and the line for the person's own words.
fn one(ui: Ui, q: &One, enter: impl Fn() + 'static) -> AnyView {
    let t = ui.colors;
    let (header, question) = (q.header.clone(), q.question.clone());
    let no_header = header.is_empty();
    let mut parts = vec![
        label(move || header.clone())
            .style(move |s| s.color(t.get().desc).font_size(look::TEXT_SM).apply_if(no_header, |s| s.hide()))
            .into_any(),
        label(move || question.clone())
            .style(move |s| {
                bold(s).line_height(1.4).color(t.get().fg).text_overflow(TextOverflow::Wrap).max_width_full()
            })
            .into_any(),
    ];
    if q.multi {
        parts.push(
            label(|| "Pick one or more.").style(move |s| s.color(t.get().desc).font_size(look::TEXT_SM)).into_any(),
        );
    }
    parts.extend((0..q.options.len()).map(|n| option(ui, q, n)));
    parts.push(own_words(ui, q.text, enter));
    v_stack_from_iter(parts).style(|s| s.gap(look::GAP_SM).width_full().min_width(0.0)).into_any()
}

/// An option: its mark (a circle, or a box where several may be picked), its label and what it means.
fn option(ui: Ui, q: &One, n: usize) -> AnyView {
    let t = ui.colors;
    let (words, means) = q.options[n].clone();
    let no_means = means.is_empty();
    let (picked, multi) = (q.picked, q.multi);
    let on = create_memo(move |_| picked.with(|p| p.contains(&n)));
    let inside = if multi {
        icon("check", 12.0).style(move |s| s.apply_if(!on.get(), |s| s.hide())).into_any()
    } else {
        empty()
            .style(move |s| {
                s.width(MARK / 2.0)
                    .height(MARK / 2.0)
                    .border_radius(MARK / 4.0)
                    .background(t.get().checkbox_fg)
                    .apply_if(!on.get(), |s| s.hide())
            })
            .into_any()
    };
    let mark = container(inside).style(move |s| {
        let c = t.get();
        s.width(MARK)
            .height(MARK)
            .flex_shrink(0.0_f32)
            .margin_top(1.0)
            .items_center()
            .justify_center()
            .border(1.0)
            .border_radius(if multi { look::R_SM } else { MARK / 2.0 })
            .border_color(c.checkbox_border)
            .background(c.checkbox_bg)
            .color(c.checkbox_fg)
    });
    let said = v_stack((
        label(move || words.clone()).style(move |s| {
            s.color(t.get().fg).line_height(1.4).text_overflow(TextOverflow::Wrap).max_width_full().selectable(false)
        }),
        label(move || means.clone()).style(move |s| {
            s.color(t.get().desc)
                .font_size(look::TEXT_SM)
                .line_height(1.4)
                .text_overflow(TextOverflow::Wrap)
                .max_width_full()
                .selectable(false)
                .apply_if(no_means, |s| s.hide())
        }),
    ))
    .style(|s| s.gap(1.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    let me = q.clone();
    control(t, h_stack((mark, said)), move || me.press(n))
        .style(move |s| {
            let c = t.get();
            let hover = c.list_hover;
            s.gap(look::GAP)
                .items_start()
                .width_full()
                .min_width(0.0)
                .padding_horiz(look::GAP)
                .padding_vert(look::GAP_SM)
                .apply_if(on.get(), |s| s.background(hover))
                .hover(move |s| s.background(hover))
        })
        .into_any()
}

/// The line for the person's own words: its keys are its own while it has them, but Tab, which leaves it.
fn own_words(ui: Ui, text: RwSignal<String>, enter: impl Fn() + 'static) -> AnyView {
    use floem::event::{Event, EventListener, EventPropagation};
    use floem::keyboard::{Key, NamedKey};
    let t = ui.colors;
    let focused = create_rw_signal(false);
    text_input(text)
        .placeholder("In your own words")
        .on_event(EventListener::KeyDown, move |e| match e {
            Event::KeyDown(k) if k.key.logical_key == Key::Named(NamedKey::Enter) => {
                enter();
                EventPropagation::Stop
            }
            _ => EventPropagation::Continue,
        })
        .on_event_cont(EventListener::FocusGained, move |_| focused.set(true))
        .on_event_cont(EventListener::FocusLost, move |_| focused.set(false))
        .takes_keys(Focus::Input)
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .min_width(0.0)
                .height(look::H_LG)
                .padding_horiz(6.0)
                .border(1.0)
                .border_radius(look::R_MD)
                .border_color(if focused.get() { c.focus } else { c.input_border })
                .background(c.input_bg)
                .color(c.input_fg)
                .cursor(CursorStyle::Text)
                .cursor_color(floem::peniko::Brush::Solid(c.cursor));
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        })
        .into_any()
}

/// The questions that are over leave the thread (`id` none: every one, their turn having ended).
fn gone(ui: Ui, id: Option<u64>) {
    let over = |i: &Item| matches!(&i.kind, Kind::Questions { id: q, .. } if id.is_none_or(|id| id == *q));
    if ui.items.with_untracked(|l| l.iter().any(over)) {
        ui.items.update(|l| l.retain(|i| !over(i)));
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are the agent's question to the person, taken in. Never taken away from the rest of
/// the window (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "question" => {
            let Some(id) = m["id"].as_u64() else { return false };
            let asked: Vec<One> = m["questions"].as_array().into_iter().flatten().map(|q| One::of(ui, q)).collect();
            // Said again to a face that came back: the one here goes, never two.
            gone(ui, Some(id));
            if !asked.is_empty() {
                ui.push(Kind::Questions { id, asked: Rc::new(asked) });
            }
        }
        "question_closed" => gone(ui, m["id"].as_u64()),
        "turn_end" => gone(ui, None),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::calls::{self, Group, Mode, State};
    use crate::model::Tool;

    fn two() -> Value {
        json!({"type": "question", "id": 7, "questions": [
            {"header": "Database", "question": "Which database?", "multi": false, "options": [
                {"label": "SQLite", "description": "One file."}, {"label": "Postgres"}]},
            {"header": "Parts", "question": "Which parts?", "multi": true, "options": [
                {"label": "API"}, {"label": "Page"}, {"label": "Docs"}]}]})
    }

    fn ui_with(m: &Value) -> (Ui, Send) {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        ui.take(&json!({"type": "user", "text": "go", "q": 1}), &send);
        ui.take(&json!({"type": "turn_start"}), &send);
        ui.take(m, &send);
        (ui, send)
    }

    fn cards(ui: Ui) -> Vec<Asked> {
        ui.items.with_untracked(|l| {
            l.iter()
                .filter_map(|i| match &i.kind {
                    Kind::Questions { asked, .. } => Some(asked.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    #[test]
    fn one_option_or_several_are_picked_and_the_answer_is_as_the_session_takes_it() {
        let (ui, _) = ui_with(&two());
        let all = cards(ui).remove(0);
        assert_eq!(answers(7, &all), None, "nothing said yet: there is nothing to send");
        all[0].press(0);
        all[0].press(1);
        all[1].press(2);
        all[1].press(0);
        all[1].press(1);
        all[1].press(1);
        all[1].text.set("  and keep it small ".into());
        assert_eq!(
            answers(7, &all),
            Some(json!({"type": "question_answer", "id": 7, "answers": [
                {"picked": ["Postgres"]}, {"picked": ["API", "Docs"], "text": "and keep it small"}]}))
        );
        // Pressed again it is not picked; a question left open is sent with nothing picked.
        all[0].press(1);
        assert_eq!(answers(7, &all).expect("the other is said")["answers"][0], json!({"picked": []}));
    }

    #[test]
    fn the_card_goes_when_the_question_is_over_and_is_never_there_twice() {
        let (ui, send) = ui_with(&two());
        // A face that came back is told it again.
        ui.take(&two(), &send);
        assert_eq!(cards(ui).len(), 1);
        ui.take(&json!({"type": "question_closed", "id": 6, "skipped": true}), &send);
        assert_eq!(cards(ui).len(), 1, "another question's end");
        ui.take(&json!({"type": "question_closed", "id": 7, "answers": [{"picked": ["SQLite"]}]}), &send);
        assert!(cards(ui).is_empty());
        // One whose end was not heard goes with its turn.
        ui.take(&two(), &send);
        ui.take(&json!({"type": "turn_end", "ok": false, "stopped": true}), &send);
        assert!(cards(ui).is_empty());
    }

    #[test]
    fn what_was_said_is_read_from_the_calls_result() {
        for (result, said) in [
            ("The person answered.\nQ: Which database?\nA: SQLite", "SQLite"),
            (
                "The person answered.\nQ: a?\nA: SQLite, Postgres\nQ: b?\nA: in their own words: small\nA: x",
                "SQLite, Postgres · small",
            ),
            (
                "The person answered.\nQ: a?\nA: X; in their own words: y\nQ: b?\nA: (no answer: choose what fits best)",
                "X; y · no answer",
            ),
            ("The person skipped it: choose what fits best and say what you assumed.", "Skipped"),
            ("Nobody can be asked here: choose what fits best.", ""),
        ] {
            assert_eq!(said_of(result), said, "{result}");
        }
        assert_eq!(
            written(&two()),
            "Which database?\n• SQLite: One file.\n• Postgres\n\nWhich parts?\n• API\n• Page\n• Docs"
        );
        assert_eq!(written(&json!({"questions": "none"})), "");
        assert_eq!(said_of(&format!("Q: a?\nA: {}", "é".repeat(200))).chars().count(), 80);
    }

    #[test]
    fn a_question_over_is_one_quiet_row_of_its_own_in_every_mode_and_in_a_session_opened_later() {
        let kept = |status: &str, text: &str| {
            Tool::from_json(
                &json!({"name": TOOL, "subject": "Which database?", "ok": true, "status": status, "text": text,
                        "arguments": {"questions": []}, "ms": 90_000}),
                true,
            )
        };
        let read = Tool { name: "read_file".into(), done: true, ok: true, ..Tool::default() };
        let answered = kept("done", "The person answered.\nQ: Which database?\nA: SQLite");
        let step = [read.clone(), answered.clone(), read];
        assert_eq!(calls::groups(&step, false, false), [Group::Line, Group::One(1)]);
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            assert!(calls::group_draws(&step, Group::One(1), &[State::Done], false, m, None, &[]), "{m:?}");
        }
        assert!(!calls::lines(&step[1..2]), "it has no line for others to join");
        // How long the person took is not said: the answer is.
        assert_eq!(calls::status(&answered, State::Done, 0), "SQLite");
        assert_eq!((calls::title(TOOL).as_str(), calls::icon_of(TOOL)), ("Asked", "question"));
        assert_eq!(calls::status(&kept("done", "The person skipped it: choose."), State::Done, 0), "Skipped");
    }

    #[test]
    fn while_the_card_waits_the_calls_own_row_is_not_drawn() {
        let (ui, send) =
            ui_with(&json!({"type": "tool_start", "id": "c1", "name": TOOL, "subject": "Which database?"}));
        let step = || {
            ui.items.with_untracked(|l| {
                l.iter().find_map(|i| if let Kind::Assistant(a) = &i.kind { Some(*a) } else { None }).expect("the step")
            })
        };
        assert!(super::super::tools::draws(ui, step()), "no card: its row says it");
        ui.take(&two(), &send);
        assert!(!super::super::tools::draws(ui, step()), "the card says it");
        ui.take(&json!({"type": "question_closed", "id": 7, "skipped": true}), &send);
        assert!(super::super::tools::draws(ui, step()));
    }
}
