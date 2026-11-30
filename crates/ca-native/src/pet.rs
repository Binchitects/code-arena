//! The PET: a small window of its own that stays on top of the others (no frame; dragged by its title), with the
//! jobs at work as the driver lists them (`jobs.rs`), each opened in the IDE with a press; one that waits on a
//! question says it, with Allow once and Deny (`job_answer`: that one call, never more, so an answer here never
//! widens the mode); and a quick task (`agent_task_new`, the Tasks view's own, which the driver refuses in plan mode
//! when it may change files and allows one such task at a time: the PET says what the driver said).
//!
//! It is off by default (`pet.enabled`). On, the IDE that holds the desktop's guard (`code-arena pet` speaks to it,
//! `ca-cli`'s `instance.rs`) opens it at start; View: Toggle PET (`codeArena.pet.toggle`) and `code-arena pet`
//! (`pet_toggle`) show or hide it, one window however often they are pressed. While it is shown, closing the main
//! window hides that window and the IDE goes on; the PET's Code Arena button (or opening a job) shows it again, and
//! its Quit is File > Exit, asked in the main window. Where it was put is kept for the person (`places.rs`), and
//! clamped to the monitors there are when it opens and when a move or a change of scale settles.

use std::cell::Cell;
use std::time::{SystemTime, UNIX_EPOCH};

use floem::event::EventListener;
use floem::kurbo::{Point, Size};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, drag_window_area, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::window::{WindowConfig, WindowId, WindowLevel};
use floem::{AnyView, IntoView, WindowIdExt};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::icons::icon;
use crate::jobs::{Job, Jobs};
use crate::settings;
use crate::state::{Send, Ui};
use crate::widgets::form::{self, Form};
use crate::widgets::{action, caps, toast};

/// The command that shows or hides it.
pub const TOGGLE: &str = "codeArena.pet.toggle";
/// Its place's key (`places.rs`).
const KEY: &str = "pet";
/// Its size.
const SIZE: Size = Size::new(320.0, 420.0);
/// Its first place, before it was ever moved: this far in from its monitor's top right corner.
const IN: Point = Point::new(24.0, 48.0);

/// Its window: none, asked for (the system has not made it yet), or open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Closed,
    Opening,
    Open(WindowId),
}

thread_local! {
    static WINDOW: Cell<Shown> = const { Cell::new(Shown::Closed) };
    /// The main window: shown again from here, and where the monitors are asked of.
    static MAIN: Cell<Option<WindowId>> = const { Cell::new(None) };
    /// Whether this IDE holds the desktop's guard, and so opens its PET at start.
    static HOLDER: Cell<bool> = const { Cell::new(false) };
    /// Whether it was opened at start already (turned off and on again later, it is not opened by itself).
    static STARTED: Cell<bool> = const { Cell::new(false) };
    /// The number of the PET's last quick task, which its reply's key carries.
    static ASKED: Cell<u64> = const { Cell::new(0) };
}

/// The main window, given once it is made.
pub fn set_main(id: WindowId) {
    MAIN.with(|m| m.set(Some(id)));
}

/// Whether this IDE holds the desktop's guard.
pub fn set_holder(holds: bool) {
    HOLDER.with(|h| h.set(holds));
}

/// The PET's own state.
#[derive(Clone, Copy)]
pub struct Pet {
    prompt: RwSignal<String>,
    edits: RwSignal<bool>,
    /// What the driver said of the last quick task: that it started, or why not (true: an error).
    said: RwSignal<Option<(bool, String)>>,
    /// Its quick task waits for the driver's word.
    busy: RwSignal<bool>,
    /// The main window was hidden by its close while the PET was shown.
    hidden: RwSignal<bool>,
    /// Its input (never shown as a dialog: its inputs are the PET's).
    form: Form,
}

impl crate::ext::State for Pet {
    fn new(ui: Ui) -> Self {
        Pet {
            prompt: ui.scope.create_rw_signal(String::new()),
            edits: ui.scope.create_rw_signal(false),
            said: ui.scope.create_rw_signal(None),
            busy: ui.scope.create_rw_signal(false),
            hidden: ui.scope.create_rw_signal(false),
            form: Form::new(ui),
        }
    }
}

fn on(ui: Ui) -> bool {
    settings::now(ui, "pet.enabled", None) == true
}

/// Its command, and its window opened at start (in the IDE that holds the guard) once the setting says it is on,
/// and closed when it is turned off.
pub fn register(ui: Ui, send: &Send) {
    commands::add(command(TOGGLE, "View", "Toggle PET", toggle).enabled(on));
    let enabled = settings::memo(ui, "pet.enabled", || None);
    let send = send.clone();
    ui.scope.create_effect(move |_| {
        let enabled = enabled.get() == true;
        floem::reactive::untrack(|| {
            if !enabled {
                close();
            } else if HOLDER.with(Cell::get) && !STARTED.with(|s| s.replace(true)) {
                open(ui, &send);
            }
        });
    });
}

/// Shown when it is hidden, hidden when it is shown.
fn toggle(ui: Ui, send: &Send) {
    match WINDOW.with(Cell::get) {
        Shown::Closed => open(ui, send),
        _ => close(),
    }
}

/// Whether closing the main window hides it instead of ending the IDE: while the PET is shown.
pub fn keeps_alive() -> bool {
    matches!(WINDOW.with(Cell::get), Shown::Open(_))
}

/// The main window's close (its title bar's, or the system's), taken here while the PET is shown: the window is
/// hidden and the IDE goes on. False when the close is File > Exit's to do.
pub fn hides_main(ui: Ui) -> bool {
    let Some(m) = MAIN.with(Cell::get).filter(|_| keeps_alive()) else { return false };
    m.set_visible(false);
    ui.state::<Pet>().hidden.set(true);
    true
}

/// The main window shown and brought to the front.
pub fn show_main(ui: Ui) {
    if let Some(m) = MAIN.with(Cell::get) {
        m.set_visible(true);
        if m.is_minimized() {
            m.minimized(false);
        }
        m.focus();
    }
    let hidden = ui.state::<Pet>().hidden;
    if hidden.get_untracked() {
        hidden.set(false);
    }
}

fn open(ui: Ui, send: &Send) {
    if WINDOW.with(Cell::get) != Shown::Closed {
        return;
    }
    WINDOW.with(|w| w.set(Shown::Opening));
    let monitors = MAIN.with(Cell::get).map(|m| m.all_monitor_bounds()).unwrap_or_default();
    let at = crate::places::place_of(ui, KEY, SIZE, &monitors, |m| Point::new(m.x1 - SIZE.width - IN.x, m.y0 + IN.y));
    let config = WindowConfig::default()
        .title("PET — Code Arena")
        .size(SIZE)
        .position(at)
        .undecorated(true)
        .resizable(false)
        .window_level(WindowLevel::AlwaysOnTop);
    let send = send.clone();
    floem::new_window(
        move |wid| {
            // Hidden again before the system made it: it goes at once (a toggle pressed twice opens none).
            if WINDOW.with(Cell::get) != Shown::Opening {
                floem::close_window(wid);
                return empty().into_any();
            }
            WINDOW.with(|w| w.set(Shown::Open(wid)));
            crate::automation::watching(ui, true);
            send(json!({"type": "jobs"}));
            let body = crate::places::watch(ui, send.clone(), KEY, view(ui, send.clone()));
            crate::widgets::tip::window(ui.colors, body)
                .on_event_cont(EventListener::KeyDown, |_| crate::widgets::tip::hide())
                .on_event_cont(EventListener::WindowClosed, move |_| {
                    crate::automation::watching(ui, false);
                    if WINDOW.with(Cell::get) == Shown::Open(wid) {
                        WINDOW.with(|w| w.set(Shown::Closed));
                    }
                    // The IDE is never left with no window shown. On the window's timer: a window's change is made
                    // when the app next handles its windows, which a hidden window alone never has it do.
                    if ui.state::<Pet>().hidden.get_untracked() {
                        floem::action::exec_after(std::time::Duration::ZERO, move |_| show_main(ui));
                    }
                })
                .style(move |s| {
                    let c = ui.colors.get();
                    s.size_full()
                        .font_family(crate::widgets::UI_FONT.clone())
                        .font_size(13.0)
                        .background(c.side_bg)
                        .color(c.side_fg)
                        .border(1.0)
                        .border_color(c.widget_border)
                })
                .into_any()
        },
        Some(config),
    );
}

/// Hidden: closed at once in what it says (the system closes the window a moment later), so a toggle pressed
/// meanwhile opens it again rather than closing it twice.
fn close() {
    if let Shown::Open(w) = WINDOW.with(|w| w.replace(Shown::Closed)) {
        floem::close_window(w);
    }
}

/// The jobs it shows: those at work, as listed (newest first).
pub fn at_work(all: &[Job]) -> Vec<Job> {
    all.iter().filter(|j| crate::automation::at_work(j)).cloned().collect()
}

/// What its Start sends: the Tasks view's own message, as typed (the driver says when it may not start), with the
/// key its reply comes back with.
pub fn quick_task(prompt: &str, edits: bool, n: u64) -> Option<Value> {
    let mut m = crate::tasks_panel::start_message(prompt, "", "", edits)?;
    m["key"] = json!(format!("pet:{n}"));
    Some(m)
}

fn start(ui: Ui, send: &Send) {
    let p = ui.state::<Pet>();
    if p.busy.get_untracked() {
        return;
    }
    let n = ASKED.with(|a| a.get() + 1);
    if let Some(m) = quick_task(&p.prompt.get_untracked(), p.edits.get_untracked(), n) {
        ASKED.with(|a| a.set(n));
        p.busy.set(true);
        send(m);
    }
}

/// The driver's word on its last quick task: what it said, and whether it started (its words then go).
fn heard(ui: Ui, m: &Value) {
    let p = ui.state::<Pet>();
    p.busy.set(false);
    match (m["error"].as_str(), m["text"].as_str()) {
        (Some(e), _) => p.said.set(Some((true, e.to_string()))),
        (None, text) => {
            p.said.set(Some((false, text.unwrap_or("Started.").to_string())));
            p.prompt.set(String::new());
        }
    }
}

/// A job opened where the IDE shows it, the main window brought to the front first.
fn open_job(ui: Ui, send: &Send, id: &str) {
    show_main(ui);
    send(json!({"type": "job_open", "id": id}));
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A job's row: where it stands, what it waits on with Allow once and Deny, and Open.
fn row(ui: Ui, send: Send, j: Job) -> AnyView {
    let t = ui.colors;
    let line = crate::automation::state_line(&j, now_ms());
    let question = j.question.clone().unwrap_or_default();
    let waits = j.state == "waiting";
    let (yes, no) = (crate::automation::answer_message(&j, true), crate::automation::answer_message(&j, false));
    let answers: AnyView = match (yes, no) {
        (Some(yes), Some(no)) => {
            let (s1, s2) = (send.clone(), send.clone());
            h_stack((
                form::button(ui, || "Allow once".into(), true, || true, move || s1(yes.clone())),
                form::button(ui, || "Deny".into(), false, || true, move || s2(no.clone())),
            ))
            .style(|s| s.gap(6.0).padding_top(4.0))
            .into_any()
        }
        _ => empty().into_any(),
    };
    let id = j.id.clone();
    let opens = send.clone();
    let title = j.title.clone();
    v_stack((
        h_stack((
            icon(crate::automation::state_icon(&j.state), 14.0).style(move |s| s.color(t.get().icon)),
            label(move || title.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
            action(t, "go-to-file", move || open_job(ui, &opens, &id)),
        ))
        .style(|s| s.gap(6.0).items_center().width_full()),
        label(move || line.clone()).style(move |s| {
            let c = t.get();
            s.font_size(12.0).color(if waits { c.warning } else { c.desc }).padding_left(20.0)
        }),
        label(move || question.clone())
            .style(move |s| s.font_size(12.0).padding_left(20.0).min_width(0.0).apply_if(!waits, |s| s.hide())),
        answers.style(|s| s.padding_left(20.0)),
    ))
    .style(move |s| {
        s.width_full().gap(2.0).padding_horiz(10.0).padding_vert(6.0).hover(|s| s.background(t.get().list_hover))
    })
    .into_any()
}

/// The PET's window: its title (dragged by), the quick task, the jobs at work.
fn view(ui: Ui, send: Send) -> impl IntoView {
    let (t, p) = (ui.colors, ui.state::<Pet>());
    let jobs = ui.state::<Jobs>().items;
    let busy = create_memo(move |_| jobs.with(|all| at_work(all)));
    let s_quit = send.clone();
    let title = h_stack((
        drag_window_area(
            label(|| "CODE ARENA PET").style(move |s| caps(s).padding_left(10.0).color(t.get().side_title)),
        )
        .style(|s| s.flex_grow(1.0_f32).height_full().items_center()),
        action(t, "window", move || show_main(ui)),
        action(t, "close", close),
        action(t, "debug-disconnect", move || {
            show_main(ui);
            commands::run(ui, &s_quit, crate::workbench::QUIT);
        }),
    ))
    .style(move |s| s.height(32.0).width_full().items_center().gap(2.0).padding_right(6.0).selectable(false));
    let go = {
        let send = send.clone();
        move || start(ui, &send)
    };
    let start_button = {
        let go = go.clone();
        form::button(ui, || "Start".into(), true, move || !p.busy.get(), go)
    };
    let quick = v_stack((
        p.form.input(ui, p.prompt, "A quick task: what to do", go),
        h_stack((
            p.form.checkbox(ui, p.edits, "May change files", "As the mode allows; not in plan mode"),
            start_button,
        ))
        .style(|s| s.gap(8.0).items_start().width_full()),
        label(move || p.said.with(|s| s.as_ref().map(|(_, w)| w.clone()).unwrap_or_default())).style(move |s| {
            let c = t.get();
            let error = p.said.with(|s| s.as_ref().is_some_and(|(e, _)| *e));
            s.font_size(12.0)
                .color(if error { c.error } else { c.desc })
                .apply_if(p.said.with(Option::is_none), |s| s.hide())
        }),
    ))
    .style(|s| s.gap(6.0).padding_horiz(10.0).padding_bottom(8.0).width_full());
    let head = label(move || format!("AT WORK ({})", busy.with(Vec::len)))
        .style(move |s| caps(s).padding_horiz(10.0).padding_vert(4.0).color(t.get().side_title));
    let none = label(|| "Nothing at work.").style(move |s| {
        s.padding_horiz(10.0).font_size(12.0).color(t.get().desc).apply_if(busy.with(|b| !b.is_empty()), |s| s.hide())
    });
    let list = scroll(
        dyn_stack(
            move || busy.get(),
            |j| format!("{}|{}|{:?}|{:?}", j.id, j.state, j.ask, j.question),
            move |j| row(ui, send.clone(), j),
        )
        .style(|s| s.flex_col().width_full()),
    )
    .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full());
    v_stack((title, quick, head, none, list))
        .style(move |s| s.size_full().cursor(CursorStyle::Default).color(t.get().side_fg))
}

/// The guard's words (`pet_toggle`, `window_show`) and the driver's word on its own quick task, taken away from the
/// parts after it; the rest is left to them.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "pet_toggle" => {
            if on(ui) {
                toggle(ui, send);
            } else {
                show_main(ui);
                toast::info(ui, "The PET is off: turn on \"pet.enabled\" in the settings to show it.");
            }
            true
        }
        "window_show" => {
            show_main(ui);
            true
        }
        "agent_task_new" if m["key"].as_str() == Some(format!("pet:{}", ASKED.with(Cell::get)).as_str()) => {
            heard(ui, m);
            // Begun: listed now, and followed while it is at work (the driver says when it waits and when it ends).
            if m["id"].is_string() {
                send(json!({"type": "jobs"}));
            }
            true
        }
        // An earlier quick task's late word, or another face's: not this one's.
        "agent_task_new" => m["key"].as_str().is_some_and(|k| k.starts_with("pet:")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_quick_task_is_the_tasks_views_message_with_its_own_key_and_its_word_is_its_own() {
        assert_eq!(
            quick_task("  Find the TODOs  ", true, 3),
            Some(json!({"type": "agent_task_new", "prompt": "Find the TODOs", "edits": true, "key": "pet:3"}))
        );
        assert_eq!(quick_task("   ", false, 4), None, "nothing to do: nothing sent");
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        ASKED.with(|a| a.set(3));
        let p = ui.state::<Pet>();
        p.busy.set(true);
        p.prompt.set("Find the TODOs".into());
        // The Tasks view's own start, and another face's: left to the Tasks view.
        assert!(!take(ui, &json!({"type": "agent_task_new", "id": "yours-1", "text": "x started."}), &send));
        assert!(p.busy.get_untracked());
        // A refusal (plan mode, one such task at a time): said as the driver said it, the words kept.
        let refused = "A task of yours that may change files is at work already: one such task runs at a time.";
        assert!(take(ui, &json!({"type": "agent_task_new", "error": refused, "key": "pet:3"}), &send));
        assert_eq!(p.said.get_untracked(), Some((true, refused.to_string())));
        assert!(!p.busy.get_untracked());
        assert_eq!(p.prompt.get_untracked(), "Find the TODOs");
        // Started: said, and the words go. A late word of an earlier one is not taken for it.
        p.busy.set(true);
        assert!(take(ui, &json!({"type": "agent_task_new", "error": "late", "key": "pet:2"}), &send));
        assert!(p.busy.get_untracked());
        assert!(take(
            ui,
            &json!({"type": "agent_task_new", "id": "yours-2", "text": "Find the TODOs started.", "key": "pet:3"}),
            &send
        ));
        assert_eq!(p.said.get_untracked(), Some((false, "Find the TODOs started.".to_string())));
        assert_eq!(p.prompt.get_untracked(), "");
        assert_eq!(*asked.borrow(), vec![json!({"type": "jobs"})], "the jobs asked for once it began, not before");
    }

    #[test]
    fn it_shows_the_jobs_at_work_and_answers_only_the_ones_that_wait_on_a_question_of_theirs() {
        let m = json!({"items": [
            {"id": "loop:2", "kind": "loop", "title": "Tidy", "state": "waiting", "question": "Run `rm -r out`?", "ask": 7},
            {"id": "shell:1", "kind": "shell", "title": "npm run dev", "state": "running"},
            {"id": "schedule:n/1", "kind": "schedule", "title": "nightly", "state": "completed"},
            {"id": "arena:r1", "kind": "arena", "title": "Triage", "state": "waiting", "question": "Approve?"},
        ]});
        let shown = at_work(&crate::jobs::listed(&m));
        assert_eq!(shown.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), ["loop:2", "shell:1", "arena:r1"]);
        assert!(crate::automation::answer_message(&shown[0], true).is_some());
        assert!(crate::automation::answer_message(&shown[2], true).is_none(), "Arena's question is Arena's");
        // Allow once is that one call: no more is sent than its number (no "always", no mode).
        let yes = crate::automation::answer_message(&shown[0], true).expect("yes");
        assert_eq!(yes.as_object().map(|o| o.len()), Some(4));
        assert_eq!(crate::automation::state_line(&shown[1], 0).split(" \u{b7} ").next(), Some("Command"));
    }

    #[test]
    fn a_toggle_pressed_twice_before_its_window_is_made_leaves_none_asked_for() {
        WINDOW.with(|w| w.set(Shown::Opening));
        assert!(!keeps_alive(), "the main window's close ends the IDE until the PET is shown");
        close();
        assert_eq!(WINDOW.with(Cell::get), Shown::Closed);
        assert!(!hides_main(Ui::new()), "no PET shown: the main window's close is Exit's");
        // Shown, then hidden: hidden at once, so a toggle pressed before the system closes it opens it again.
        WINDOW.with(|w| w.set(Shown::Open(WindowId::from(7))));
        assert!(keeps_alive());
        close();
        assert_eq!(WINDOW.with(Cell::get), Shown::Closed);
        assert!(!keeps_alive());
    }

    #[test]
    fn while_the_pet_is_shown_the_main_window_s_close_hides_it_and_showing_it_again_says_so() {
        let ui = Ui::new();
        let hidden = ui.state::<Pet>().hidden;
        WINDOW.with(|w| w.set(Shown::Open(WindowId::from(7))));
        assert!(!hides_main(ui), "no main window known: nothing to hide");
        set_main(WindowId::from(8));
        assert!(hides_main(ui));
        assert!(hidden.get_untracked(), "the PET's close shows it again");
        show_main(ui);
        assert!(!hidden.get_untracked());
        WINDOW.with(|w| w.set(Shown::Closed));
        assert!(!hides_main(ui), "the PET gone: the close is Exit's");
        assert!(!hidden.get_untracked());
    }
}
