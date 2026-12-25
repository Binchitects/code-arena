//! The Sessions view's All Folders: the sessions of every folder, newest first, each with what it does (working,
//! waiting for you, idle, interrupted), its folder, what it cost and how long ago it was worked in. Words typed narrow
//! it by title and folder, and a state chosen shows that one alone. A click opens the session in a window of its own;
//! one a program has open says where instead.
//!
//! The list is asked for again every few seconds while it is shown, and drawn again only where a row changed. The
//! session's side is the driver's `ide_overview.rs`.

use std::time::Duration;

use floem::IntoView;
use floem::action::exec_after;
use floem::event::EventListener;
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_rw_signal};
use floem::style::CursorStyle;
use floem::views::{
    Decorators, VirtualDirection, VirtualItemSize, container, h_stack, h_stack_from_iter, label, scroll, text_input,
    v_stack, virtual_stack,
};
use serde_json::{Value, json};

use crate::icons::icon;
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::toast;

/// All Folders shown in the Sessions view.
pub const SHOW: &str = "codeArena.sessions.showAll";

/// How often the list is asked for while it is shown.
const EVERY: Duration = Duration::from_secs(3);
/// How long after the last key a search goes out.
const PAUSE: Duration = Duration::from_millis(300);

/// The states to choose from, by their names and their words; the first is every one.
const STATES: [(&str, &str); 5] =
    [("", "All"), ("working", "Working"), ("waiting", "Waiting"), ("interrupted", "Interrupted"), ("idle", "Idle")];

/// A session as the list shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub state: String,
    pub age: String,
    pub cost: String,
    /// What has it open: `terminal`, `window`… (empty for a program that does not say); none while nothing has.
    pub open: Option<String>,
    /// The one worked in here.
    pub current: bool,
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Session(Session),
    /// A line said in the list's place, or under it.
    Note(&'static str),
}

impl Row {
    /// What the list knows the row by: another key draws it again.
    fn key(&self) -> String {
        match self {
            Row::Session(s) => {
                format!("s{}|{}|{}|{}|{}|{:?}|{}", s.id, s.title, s.state, s.age, s.cost, s.open, s.current)
            }
            Row::Note(n) => format!("n{n}"),
        }
    }
}

/// The rows of a `sessions_all` message.
pub fn rows_of(m: &Value) -> Vec<Row> {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let mut out: Vec<Row> = m["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            Row::Session(Session {
                id: text(&v["id"]),
                title: text(&v["title"]),
                folder: text(&v["folder"]),
                state: text(&v["state"]),
                age: text(&v["age"]),
                cost: text(&v["cost"]["words"]),
                open: v["open"].is_object().then(|| text(&v["open"]["face"])),
                current: v["current"] == true,
            })
        })
        .collect();
    if out.is_empty() {
        out.push(Row::Note("No sessions found."));
    } else if m["more"] == true {
        out.push(Row::Note("There are more: type words to narrow the list."));
    }
    out
}

/// A state's icon and words.
fn state_look(state: &str) -> (&'static str, &'static str) {
    match state {
        "working" => ("sync", "Working"),
        "waiting" => ("bell-dot", "Waiting for you"),
        "interrupted" => ("warning", "Interrupted"),
        _ => ("comment-discussion", "Idle"),
    }
}

/// A folder's own name.
fn name_of(folder: &str) -> &str {
    folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(folder)
}

/// What the pointer resting on a row says.
pub fn tip(s: &Session) -> String {
    let title = if s.title.trim().is_empty() { "New Session" } else { &s.title };
    let mut parts = vec![crate::bidi::isolate(title), state_look(&s.state).1.to_string(), s.folder.clone()];
    if s.current {
        parts.push("open here".into());
    } else if let Some(face) = &s.open {
        parts.push(match face.as_str() {
            "" => "open in another program".into(),
            "run" => "a run at work".into(),
            "served task" => "a task another agent gave".into(),
            "editor" => "open in an editor".into(),
            "pet" => "the PET's own".into(),
            "phone" => "open on a phone".into(),
            face => format!("open in a {face}"),
        });
    }
    if !s.cost.is_empty() {
        parts.push(s.cost.clone());
    }
    parts.push(s.id.clone());
    parts.join(" · ")
}

/// The view's state in a window.
#[derive(Clone, Copy)]
pub struct Overview {
    /// All Folders is shown, not this folder's sessions.
    pub on: RwSignal<bool>,
    rows: RwSignal<Vec<Row>>,
    words: RwSignal<String>,
    /// The state chosen (empty: every one).
    state: RwSignal<&'static str>,
    /// Counts the lists shown: what waits to ask again ends with the one it asks for.
    shown: RwSignal<u64>,
    typed: RwSignal<u64>,
}

impl crate::ext::State for Overview {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Overview {
            on: s.create_rw_signal(false),
            rows: s.create_rw_signal(Vec::new()),
            words: s.create_rw_signal(String::new()),
            state: s.create_rw_signal(""),
            shown: s.create_rw_signal(0),
            typed: s.create_rw_signal(0),
        }
    }
}

/// What the list is asked for with.
fn ask(st: Overview, send: &Send) {
    let words = st.words.with_untracked(|w| w.trim().to_string());
    let mut m = json!({"type": "sessions_all", "words": words});
    let state = st.state.get_untracked();
    if !state.is_empty() {
        m["state"] = json!(state);
    }
    send(m);
}

/// Whether an answer is to what is asked for now.
fn answers(m: &Value, words: &str, state: &str) -> bool {
    m["words"].as_str().unwrap_or("") == words.trim() && m["state"].as_str().unwrap_or("") == state
}

/// Whether the person has the Sessions view before them: a part hidden (Ctrl+B, Zen mode) keeps its content made, and
/// one in a window of its own is in no part.
fn on_screen(ui: Ui) -> bool {
    ui.view_shown(View::Sessions) || ui.drawn().with_untracked(|d| d.floating.contains(&View::Sessions))
}

fn again(ui: Ui, st: Overview, send: Send, shown: u64) {
    exec_after(EVERY, move |_| {
        if st.shown.get_untracked() == shown {
            if on_screen(ui) {
                ask(st, &send);
            }
            again(ui, st, send, shown);
        }
    });
}

/// The two lists of the Sessions view, to choose from.
pub fn tabs(ui: Ui) -> impl IntoView {
    let st = ui.state::<Overview>();
    let tab = move |all: bool, words: &'static str| {
        choice(
            ui,
            words,
            move || st.on.get() == all,
            move || {
                if st.on.get_untracked() != all {
                    st.on.set(all);
                }
            },
        )
    };
    h_stack((tab(false, "This Folder"), tab(true, "All Folders")))
        .style(|s| s.width_full().gap(4.0).padding_horiz(12.0).padding_top(6.0))
}

/// A word to click, marked while it is the one chosen.
fn choice(ui: Ui, words: &'static str, on: impl Fn() -> bool + 'static, click: impl Fn() + 'static) -> impl IntoView {
    let t = ui.colors;
    label(move || words).on_click_stop(move |_| click()).style(move |s| {
        let c = t.get();
        let s = s
            .height(crate::widgets::look::H_MD)
            .items_center()
            .padding_horiz(8.0)
            .border_radius(crate::widgets::look::R_MD)
            .font_size(12.0)
            .selectable(false)
            .cursor(CursorStyle::Pointer);
        if on() {
            s.background(c.list_inactive).color(c.side_fg)
        } else {
            s.color(c.desc).hover(|s| s.background(c.list_hover))
        }
    })
}

/// All Folders.
pub fn view(ui: Ui, send: Send) -> floem::AnyView {
    let (t, st) = (ui.colors, ui.state::<Overview>());
    st.shown.update(|n| *n += 1);
    ask(st, &send);
    again(ui, st, send.clone(), st.shown.get_untracked());
    {
        let send = send.clone();
        create_effect(move |first: Option<()>| {
            st.words.track();
            if first.is_none() {
                return;
            }
            st.typed.update(|n| *n += 1);
            let (typed, send) = (st.typed.get_untracked(), send.clone());
            exec_after(PAUSE, move |_| {
                if st.typed.get_untracked() == typed {
                    ask(st, &send);
                }
            });
        });
    }
    let focused = create_rw_signal(false);
    let search = text_input(st.words)
        .placeholder("Filter by title or folder")
        .on_event_cont(EventListener::FocusGained, move |_| focused.set(true))
        .on_event_cont(EventListener::FocusLost, move |_| focused.set(false))
        .style(move |s| {
            let c = t.get();
            let s = s
                .flex_grow(1.0_f32)
                .min_width(0.0)
                .height(crate::widgets::look::H_LG)
                .padding_horiz(6.0)
                .border(1.0)
                .border_radius(crate::widgets::look::R_MD)
                .border_color(if focused.get() { c.focus } else { c.input_border })
                .background(c.input_bg)
                .color(c.input_fg)
                .cursor_color(floem::peniko::Brush::Solid(c.cursor));
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        });
    let states = {
        let send = send.clone();
        h_stack_from_iter(STATES.into_iter().map(move |(state, words)| {
            let send = send.clone();
            choice(
                ui,
                words,
                move || st.state.get() == state,
                move || {
                    st.state.set(state);
                    ask(st, &send);
                },
            )
        }))
    };
    let top = v_stack((search, states.style(|s| s.gap(2.0).flex_wrap(floem::style::FlexWrap::Wrap))))
        .style(|s| s.width_full().gap(4.0).padding_horiz(12.0).padding_vert(6.0));
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| 22.0)),
        move || st.rows.get().into_iter().collect::<im::Vector<_>>(),
        Row::key,
        move |row| match row {
            Row::Session(s) => session_row(ui, send.clone(), s).into_any(),
            Row::Note(n) => label(move || n)
                .style(move |s| {
                    s.padding_horiz(20.0).height(crate::widgets::look::ROW).items_center().color(t.get().desc)
                })
                .into_any(),
        },
    )
    .style(|s| s.flex_col().width_full());
    v_stack((top, scroll(list).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).width_full())))
        .on_cleanup(move || st.shown.update(|n| *n += 1))
        .style(move |s| s.size_full().min_height(0.0).color(t.get().side_fg))
        .into_any()
}

fn session_row(ui: Ui, send: Send, s: Session) -> impl IntoView {
    let t = ui.colors;
    let said = tip(&s);
    let (glyph, _) = state_look(&s.state);
    let (alarm, works) = (matches!(s.state.as_str(), "waiting" | "interrupted"), s.state == "working");
    let title = if s.title.trim().is_empty() { "New Session".to_string() } else { s.title.clone() };
    let folder = name_of(&s.folder).to_string();
    let (cost, age, id, current) = (s.cost.clone(), s.age.clone(), s.id.clone(), s.current);
    let quiet = move |text: String| {
        label(move || text.clone()).style(move |s| s.font_size(11.0).color(t.get().desc).flex_shrink(0.0_f32))
    };
    let row = h_stack((
        container(icon(glyph, 14.0)).style(move |s| {
            let c = t.get();
            let s = s.width(16.0).items_center().justify_center().flex_shrink(0.0_f32);
            if alarm {
                s.color(c.warning)
            } else if works {
                s.color(c.progress)
            } else {
                s.color(c.desc)
            }
        }),
        label(move || title.clone()).style(move |s| {
            let s = s.min_width(0.0).flex_grow(1.0_f32).text_ellipsis();
            if current { s.font_bold() } else { s }
        }),
        label(move || folder.clone()).style(move |s| {
            s.font_size(11.0).max_width(120.0).flex_shrink(0.0_f32).text_ellipsis().color(t.get().desc)
        }),
        quiet(cost),
        quiet(age),
    ))
    .on_click_stop(move |_| {
        if current {
            toast::info(ui, "It is the session open here.");
        } else {
            send(json!({"type": "session_window", "id": id}));
        }
    })
    .style(move |s| {
        let c = t.get();
        s.height(crate::widgets::look::ROW)
            .width_full()
            .items_center()
            .gap(6.0)
            .padding_left(14.0)
            .padding_right(8.0)
            .font_size(13.0)
            .selectable(false)
            .cursor(CursorStyle::Pointer)
            .apply_if(current, |s| s.background(c.list_inactive))
            .hover(|s| s.background(c.list_hover))
    });
    tooltip(row, move || {
        let said = said.clone();
        label(move || said.clone())
    })
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    add(command(SHOW, "Sessions", "Show the Sessions of All Folders", |ui, _| {
        ui.state::<Overview>().on.set(true);
        ui.reveal(View::Sessions);
    })
    .when(|ui| ui.available(View::Sessions)));
}

/// The session's messages that are this part's, taken in.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "sessions_all" => {
            let st = ui.state::<Overview>();
            if st.words.with_untracked(|w| answers(m, w, st.state.get_untracked())) {
                let rows = rows_of(m);
                if st.rows.with_untracked(|r| *r != rows) {
                    st.rows.set(rows);
                }
            }
        }
        "session_window" => {
            if let Some(why) = m["error"].as_str() {
                toast::info(ui, why);
            } else {
                toast::info(ui, "It opens in a window of its own.");
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Value {
        json!({"type": "sessions_all", "words": "fix", "state": null, "more": true, "all": true, "items": [
            {"id": "a", "title": "Fix the cart", "folder": "/w/shop", "state": "waiting", "age": "2m", "current": false,
             "open": {"pid": 7, "face": "terminal"}, "cost": {"words": "$0.30"}},
            {"id": "b", "title": "", "folder": "/w/site", "state": "interrupted", "age": "3d", "current": true}]})
    }

    #[test]
    fn the_list_is_read_whole_and_says_when_there_is_more_or_none() {
        let rows = rows_of(&message());
        let Row::Session(a) = &rows[0] else { panic!("a session") };
        assert_eq!((a.cost.as_str(), a.open.as_deref(), a.state.as_str()), ("$0.30", Some("terminal"), "waiting"));
        assert!(matches!(rows[2], Row::Note(n) if n.contains("more")));
        assert_eq!(rows_of(&json!({"items": []})), [Row::Note("No sessions found.")]);
    }

    #[test]
    fn a_row_says_where_it_is_and_what_has_it_open_and_is_drawn_again_when_its_state_changes() {
        let rows = rows_of(&message());
        let (Row::Session(a), Row::Session(b)) = (&rows[0], &rows[1]) else { panic!("sessions") };
        assert_eq!(tip(a), "Fix the cart · Waiting for you · /w/shop · open in a terminal · $0.30 · a");
        assert_eq!(tip(b), "New Session · Interrupted · /w/site · open here · b");
        let run = Session { open: Some("run".into()), ..a.clone() };
        assert!(tip(&run).contains(" · a run at work · "));
        let done = Session { state: "idle".into(), ..a.clone() };
        assert_ne!(rows[0].key(), Row::Session(done).key());
        assert_eq!((name_of("/w/shop/"), name_of("C:\\w\\shop"), name_of("shop")), ("shop", "shop", "shop"));
    }

    #[test]
    fn the_list_is_asked_for_again_only_while_the_view_is_on_screen() {
        crate::layout::ready_as_written();
        let ui = Ui::new();
        ui.reveal(View::Sessions);
        assert!(on_screen(ui));
        ui.toggle_group_of(View::Sessions);
        assert!(!on_screen(ui), "its part is hidden");
        ui.reveal(View::Sessions);
        ui.reveal(View::Files);
        assert!(!on_screen(ui), "another view is in its place");
        // In a window of its own.
        ui.dock.update(|d| *d = d.floated(View::Sessions));
        assert!(!ui.view_shown(View::Sessions) && on_screen(ui));
    }

    #[test]
    fn an_answer_to_other_words_or_another_state_is_passed_over() {
        let m = message();
        assert!(answers(&m, " fix ", ""));
        assert!(!answers(&m, "fi", "") && !answers(&m, "fix", "idle"));
        assert!(answers(&json!({"words": "", "state": "idle"}), "", "idle"));
    }
}
