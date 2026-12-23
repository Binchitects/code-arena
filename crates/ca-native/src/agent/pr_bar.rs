//! The pull request that is being opened (`/pr`, or Open Pull Request in Source Control), over the input: a line with
//! Stop while the branch is read and while it is sent, and between the two the question. That is a card of what
//! goes where, with the title and the body to change, and Open or Don't Open. Nothing is sent before Open is pressed,
//! and no key of the card presses it. What came of it is said in the thread by the session, and an opened one is also a
//! toast that opens its page.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_rw_signal};
use floem::style::TextOverflow;
use floem::views::editor::Editor;
use floem::views::editor::text::WrapMethod;
use floem::views::{Decorators, dyn_container, empty, h_stack, label, scroll, text_editor, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::keymap::{Focus, TakesKeys};
use crate::state::{Send, Ui};
use crate::widgets::form::{self, Form};
use crate::widgets::{bold, look, toast};

/// What is asked, as the driver says it (`pr{state: "question", proposal}`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    /// "pull request" or "merge request".
    pub kind: String,
    pub draft: bool,
    /// What goes where, each with its name.
    pub facts: Vec<(String, String)>,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum At {
    #[default]
    Nothing,
    Preparing,
    Question(Question),
    Opening,
}

/// Where it is, by its number.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub id: u64,
    pub at: At,
}

pub(super) fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// A question's facts as the driver says them.
pub(super) fn facts_of(v: &Value) -> Vec<(String, String)> {
    v.as_array().map(|all| all.iter().map(|f| (text(&f["name"]), text(&f["text"]))).collect()).unwrap_or_default()
}

impl Shown {
    /// A `pr` line, or the same in `state` (null: none is worked on).
    pub fn of(m: &Value) -> Shown {
        let p = &m["proposal"];
        let at = match m["state"].as_str().unwrap_or("") {
            "preparing" => At::Preparing,
            "opening" => At::Opening,
            "question" => At::Question(Question {
                kind: p["kind"].as_str().unwrap_or("pull request").to_string(),
                draft: p["draft"] == true,
                facts: facts_of(&p["facts"]),
                title: text(&p["title"]),
                body: text(&p["body"]),
            }),
            _ => At::Nothing,
        };
        Shown { id: m["id"].as_u64().unwrap_or(0), at }
    }
}

impl Question {
    /// "Open this draft pull request?"
    pub fn asks(&self) -> String {
        format!("Open this {}{}?", if self.draft { "draft " } else { "" }, self.kind)
    }
}

/// The yes, with the title and the body as they are now.
pub fn yes(id: u64, title: &str, body: &str) -> Value {
    json!({"type": "pr_answer", "id": id, "yes": true, "title": title.trim(), "body": body})
}

#[derive(Clone, Copy)]
struct Bar {
    shown: RwSignal<Shown>,
    title: RwSignal<String>,
    body: RwSignal<Option<Editor>>,
}

impl crate::ext::State for Bar {
    fn new(ui: Ui) -> Self {
        Bar {
            shown: ui.scope.create_rw_signal(Shown::default()),
            title: ui.scope.create_rw_signal(String::new()),
            body: ui.scope.create_rw_signal(None),
        }
    }
}

/// Asks for one of a repository of Source Control (empty: the project's own).
pub fn start(ui: Ui, send: &Send, repo: &str) {
    send(json!({"type": "pr_start", "repo": repo}));
    crate::chat_bridge::focus(ui);
}

/// A line while something runs, with Stop.
fn waits(ui: Ui, send: Send, words: &'static str) -> AnyView {
    let t = ui.colors;
    h_stack((
        crate::icons::icon("git-pull-request", 14.0).style(move |s| s.color(t.get().desc).flex_shrink(0.0_f32)),
        label(move || words).style(|s| {
            s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis).font_size(12.0)
        }),
        form::button(ui, || "Stop".into(), false, || true, move || send(json!({"type": "pr_stop"}))),
    ))
    .style(move |s| super::bar(t, s).gap(6.0).items_center().width_full())
    .into_any()
}

/// The facts of a question, each with its name before it.
pub(super) fn facts(ui: Ui, facts: Vec<(String, String)>) -> AnyView {
    let t = ui.colors;
    let facts = facts.into_iter().map(move |(name, text)| {
        h_stack((
            label(move || name.clone()).style(move |s| s.width(64.0).flex_shrink(0.0_f32).color(t.get().desc)),
            label(move || text.clone()).style(|s| {
                s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).line_height(1.4).text_overflow(TextOverflow::Wrap)
            }),
        ))
        .style(|s| s.gap(8.0).width_full().min_width(0.0).items_start())
        .into_any()
    });
    v_stack_from_iter(facts).style(|s| s.gap(2.0).width_full().min_width(0.0).font_size(12.0)).into_any()
}

fn asks(ui: Ui, send: Send, id: u64, q: Question) -> AnyView {
    let (t, st) = (ui.colors, ui.state::<Bar>());
    let heading = q.asks();
    let facts = facts(ui, q.facts);
    // The inputs' look and keys are the forms'; made anew with each question, whose inputs alone Tab goes through.
    let form = Form::new(ui);
    // Enter in the title does nothing: what is sent to a remote is sent by the button alone.
    let title = form.named(ui, "Title", form.input(ui, st.title, "", || {}));
    // In the font of the input under it, and with a caret only while it is written in.
    let focused = create_rw_signal(false);
    let body = text_editor(q.body)
        .styling(super::composer::BoxText::new(focused))
        .editor_style(move |s| {
            let c = t.get();
            s.hide_gutter(true)
                .wrap_method(WrapMethod::EditorWidth)
                .cursor_color(c.cursor)
                .selection_color(c.selection)
                .placeholder_color(c.placeholder)
        })
        .takes_keys(Focus::Input)
        .style(move |s| {
            let c = t.get();
            s.width_full()
                .height(140.0)
                .padding_horiz(6.0)
                .padding_vert(4.0)
                .border(1.0)
                .border_radius(look::R_MD)
                .border_color(c.input_border)
                .background(c.input_bg)
                .color(c.input_fg)
                .set(floem::views::editor::Foreground, c.input_fg)
        });
    let editor = body.editor().clone();
    for (told, is) in [(editor.editor_view_focused, true), (editor.editor_view_focus_lost, false)] {
        let ed = editor.clone();
        create_effect(move |before: Option<()>| {
            told.track();
            if before.is_some() {
                focused.set(is);
                if let Some(id) = ed.editor_view_id.get_untracked() {
                    id.request_paint();
                }
            }
        });
    }
    st.body.set(Some(editor));
    let body = form.named(ui, "Description", body.into_any());
    let go = {
        let send = send.clone();
        move || {
            let body = st.body.get_untracked().map(|e| e.text().to_string()).unwrap_or_default();
            send(yes(id, &st.title.get_untracked(), &body));
            crate::chat_bridge::focus(ui);
        }
    };
    let no = move || {
        send(json!({"type": "pr_answer", "id": id, "yes": false}));
        crate::chat_bridge::focus(ui);
    };
    let buttons = h_stack((
        form::button(ui, || "Open".into(), true, move || st.title.with(|w| !w.trim().is_empty()), go),
        form::button(ui, || "Don't Open".into(), false, || true, no),
    ))
    .style(|s| s.gap(look::GAP_SM).items_center());
    let head = label(move || heading.clone()).style(move |s| bold(s).font_size(13.0));
    let inner = v_stack((head, facts, title, body, buttons))
        .style(|s| s.gap(8.0).width_full().min_width(0.0).padding_vert(4.0));
    // In a low window it scrolls, so that its buttons can be reached.
    scroll(inner)
        .style(move |s| super::bar(t, s).width_full().max_height((ui.window.get().1 * 0.6).max(160.0)))
        .into_any()
}

fn view(ui: Ui, send: Send) -> impl IntoView {
    let st = ui.state::<Bar>();
    dyn_container(
        move || st.shown.get(),
        move |now| match now.at {
            At::Nothing => empty().into_any(),
            At::Preparing => waits(ui, send.clone(), "Reading the branch and writing the pull request…"),
            At::Opening => waits(ui, send.clone(), "Sending the branch and opening the pull request…"),
            At::Question(q) => asks(ui, send.clone(), now.id, q),
        },
    )
    .style(move |s| s.width_full().min_width(0.0).apply_if(st.shown.with(|n| n.at == At::Nothing), |s| s.hide()))
}

/// What it adds to the window's registries, once at start: its bar over the input.
pub fn register(_ui: Ui, _send: &Send) {
    super::slots::add(super::slots::Slot::Bars, "pr", 25, |ui, send| view(ui, send).into_any());
}

/// The session's messages that are this part's, taken in.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let now = match m["type"].as_str().unwrap_or("") {
        "pr" => Shown::of(m),
        "state" => Shown::of(&m["pr"]),
        // The question in words, for a face that has no card for it.
        "notice" => return m["card"] == "pr",
        _ => return false,
    };
    let st = ui.state::<Bar>();
    // Said again as it was (a `state`): what is being written in the card stays.
    if st.shown.with_untracked(|was| *was != now) {
        if let At::Question(q) = &now.at {
            st.title.set(q.title.clone());
        }
        st.shown.set(now);
    }
    if m["type"] == "pr" && m["state"] == "opened" {
        let url = text(&m["url"]);
        let said = if url.starts_with("https://") || url.starts_with("http://") {
            toast::info_of(&format!("Opened: {url}"))
                .action("Open in Browser", move |_, _| crate::citations::browse(&url))
        } else {
            toast::info_of(&text(&m["said"]))
        };
        toast::show(ui, said);
    }
    false
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn question(id: u64, title: &str) -> Value {
        json!({"type": "pr", "id": id, "state": "question", "proposal": {"kind": "merge request", "draft": true,
            "title": title, "body": "Why.", "facts": [{"name": "Remote", "text": "origin, https://gitlab.com/o/r"}]}})
    }

    #[test]
    fn the_question_is_a_card_whose_words_are_kept_while_they_are_changed() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let st = ui.state::<Bar>();
        ui.take(&json!({"type": "pr", "id": 3, "state": "preparing"}), &send);
        assert_eq!(st.shown.get_untracked(), Shown { id: 3, at: At::Preparing });
        ui.take(&question(3, "feat: a"), &send);
        let At::Question(q) = st.shown.get_untracked().at else { panic!("no question") };
        assert_eq!(q.asks(), "Open this draft merge request?");
        assert_eq!(q.facts, [("Remote".to_string(), "origin, https://gitlab.com/o/r".to_string())]);
        assert_eq!(st.title.get_untracked(), "feat: a");
        st.title.set("feat: mine".into());
        ui.take(&question(3, "feat: a"), &send);
        assert_eq!(st.title.get_untracked(), "feat: mine", "said again, it is the same card");
        ui.take(&question(3, "feat: another face's"), &send);
        assert_eq!(st.title.get_untracked(), "feat: another face's");
        ui.take(&json!({"type": "pr", "id": 3, "state": "closed", "said": "Not opened."}), &send);
        assert_eq!(st.shown.get_untracked().at, At::Nothing);
    }

    #[test]
    fn the_yes_carries_the_words_as_they_are_now() {
        assert_eq!(
            yes(4, " feat: b ", "One.\nTwo."),
            json!({"type": "pr_answer", "id": 4, "yes": true, "title": "feat: b", "body": "One.\nTwo."})
        );
    }

    #[test]
    fn the_words_for_older_faces_are_not_shown_twice_and_the_end_is_a_toast_with_its_page() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let before = ui.items.with_untracked(|l| l.len());
        ui.take(&json!({"type": "notice", "text": "Open this?", "card": "pr"}), &send);
        assert_eq!(ui.items.with_untracked(|l| l.len()), before);
        let toasts = toast::count(ui);
        ui.take(&json!({"type": "pr", "id": 1, "state": "opened", "url": "https://github.com/o/r/pull/1"}), &send);
        assert_eq!(toast::count(ui), toasts + 1);
    }
}
