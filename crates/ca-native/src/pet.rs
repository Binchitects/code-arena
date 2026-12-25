//! The PET: a small window of its own that stays on top of the others (no frame; dragged by its title), with the
//! jobs at work as the driver lists them (`jobs.rs`), each opened in the IDE with a press (a schedule's or an Arena
//! run as its row of Runs, a background task in the Tasks view; a command, a task, a debug session or a loop only
//! shows the main window); one that waits on a question says it and what its call was asked with, with Allow once
//! and Deny (`job_answer`: that one call, never more, so an answer here never widens the mode); and a quick task
//! (`agent_task_new`, the Tasks view's own, which the driver refuses in plan mode when it may change files and
//! allows one such task at a time: the PET says what the driver said).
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
use crate::widgets::{MONO_FONT, action, caps, toast};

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

/// What a change of its window's state has done.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Do {
    Nothing,
    /// A window asked of the system.
    Make,
    /// This window closed.
    Close(WindowId),
}

impl Shown {
    /// Shown or hidden (View: Toggle PET, `code-arena pet`, its own close): hidden at once in what it says, so a
    /// toggle pressed again before the system has made or closed its window does the other again.
    fn toggled(self) -> (Shown, Do) {
        match self {
            Shown::Closed => (Shown::Opening, Do::Make),
            Shown::Opening => (Shown::Closed, Do::Nothing),
            Shown::Open(w) => (Shown::Closed, Do::Close(w)),
        }
    }

    /// Hidden, whatever it is (the setting turned off).
    fn hidden(self) -> (Shown, Do) {
        match self {
            Shown::Closed => (Shown::Closed, Do::Nothing),
            s => s.toggled(),
        }
    }

    /// The system made window `w`: it is the PET when one was asked for and is not yet; else it goes at once (hidden
    /// again before it was made, or a second asked for meanwhile).
    fn made(self, w: WindowId) -> (Shown, Do) {
        match self {
            Shown::Opening => (Shown::Open(w), Do::Nothing),
            s => (s, Do::Close(w)),
        }
    }

    /// Window `w` has closed: with it the PET is gone when it was the PET. True when none is shown or asked for, so
    /// the main window, if hidden, is shown again (not when the PET was shown again meanwhile).
    fn closed(self, w: WindowId) -> (Shown, bool) {
        let now = if self == Shown::Open(w) { Shown::Closed } else { self };
        (now, now == Shown::Closed)
    }
}

/// Its window's state moved by `f`; what that has done.
fn shift<T>(f: impl FnOnce(Shown) -> (Shown, T)) -> T {
    WINDOW.with(|w| {
        let (now, done) = f(w.get());
        w.set(now);
        done
    })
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
                act(ui, &send, shift(Shown::hidden));
            } else if HOLDER.with(Cell::get) && !STARTED.with(|s| s.replace(true)) {
                open(ui, &send);
            }
        });
    });
}

/// Shown when it is hidden, hidden when it is shown.
fn toggle(ui: Ui, send: &Send) {
    act(ui, send, shift(Shown::toggled));
}

/// What a change of state has to do done.
fn act(ui: Ui, send: &Send, d: Do) {
    match d {
        Do::Nothing => {}
        Do::Make => make(ui, send),
        Do::Close(w) => floem::close_window(w),
    }
}

/// Whether closing the main window hides it instead of ending the IDE: while the PET is shown.
pub fn keeps_alive() -> bool {
    matches!(WINDOW.with(Cell::get), Shown::Open(_))
}

/// Whether the windows are Wayland's, as the window library chooses: where its variable says something.
fn on_wayland(linux: bool, display: Option<std::ffi::OsString>) -> bool {
    linux && display.is_some_and(|d| !d.is_empty())
}

/// The main window's close (its title bar's, or the system's), taken here while the PET is shown: the window is
/// hidden and the IDE goes on. False when the close is File > Exit's to do. Wayland lets no app hide its window, so
/// that there the close button did nothing: it is minimized there.
pub fn hides_main(ui: Ui) -> bool {
    let Some(m) = MAIN.with(Cell::get).filter(|_| keeps_alive()) else { return false };
    if on_wayland(cfg!(target_os = "linux"), std::env::var_os("WAYLAND_DISPLAY")) {
        m.minimized(true);
    } else {
        m.set_visible(false);
    }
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

/// The main window, hidden while the PET was shown, shown again now that none is: not when the PET was asked for
/// again meanwhile (that one is shown instead).
fn back_to_main(ui: Ui) {
    if WINDOW.with(Cell::get) == Shown::Closed && ui.state::<Pet>().hidden.get_untracked() {
        show_main(ui);
    }
}

/// Shown, when it is not.
fn open(ui: Ui, send: &Send) {
    if WINDOW.with(Cell::get) == Shown::Closed {
        toggle(ui, send);
    }
}

/// Its window asked of the system: on the monitor of the main window (in from that window's own top right corner
/// when the system names no monitor), the first time.
fn make(ui: Ui, send: &Send) {
    let main = MAIN.with(Cell::get);
    let monitors = main.map(|m| m.all_monitor_bounds()).unwrap_or_default();
    let home = main.and_then(|m| m.monitor_bounds().or_else(|| m.bounds_on_screen_including_frame()));
    let at =
        crate::places::place_of(ui, KEY, SIZE, &monitors, home, |m| Point::new(m.x1 - SIZE.width - IN.x, m.y0 + IN.y));
    let config = WindowConfig::default()
        .title("PET — Code Arena")
        .size(SIZE)
        .position(at)
        .undecorated(true)
        .resizable(false)
        .window_level(WindowLevel::AlwaysOnTop);
    let config = crate::window_icon::branded(config);
    let send = send.clone();
    floem::new_window(
        move |wid| {
            // Hidden again before the system made it, or one made already: it goes at once.
            if let Do::Close(w) = shift(|s| s.made(wid)) {
                floem::close_window(w);
                return empty().into_any();
            }
            crate::automation::watching(ui, true);
            send(json!({"type": "jobs"}));
            let body = crate::places::watch(ui, send.clone(), KEY, view(ui, send.clone()));
            crate::widgets::tip::window(ui.colors, body)
                .on_event_cont(EventListener::KeyDown, |_| crate::widgets::tip::hide())
                .on_event_cont(EventListener::WindowClosed, move |_| {
                    crate::automation::watching(ui, false);
                    let none = shift(|s| s.closed(wid));
                    // The IDE is never left with no window shown. On the window's timer: a window's change is made
                    // when the app next handles its windows, which a hidden window alone never has it do. Not when
                    // the PET was asked for again meanwhile: that one is shown instead.
                    if none && ui.state::<Pet>().hidden.get_untracked() {
                        floem::action::exec_after(std::time::Duration::ZERO, move |_| back_to_main(ui));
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

/// Hidden (its own close button).
fn close(ui: Ui, send: &Send) {
    act(ui, send, shift(Shown::hidden));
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

/// A job opened where the IDE shows it, the main window brought to the front first: a schedule's or an Arena run
/// as its row of Runs (the Automation view's), opened; a background task in the Tasks view (`job_open`); the others
/// (a command, a task, a debug session, a loop) have no place of their own there, and only the main window is shown.
fn open_job(ui: Ui, send: &Send, j: &Job) {
    show_main(ui);
    match j.kind.as_str() {
        "schedule" | "arena" => crate::automation::show_run(ui, send, j),
        _ => send(json!({"type": "job_open", "id": j.id})),
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What a job's row shows under its question: what the call was asked with (what Allow once lets run, as the Runs
/// row shows it; with the main window hidden, the PET is the only place it is seen), and the answers, yes then no,
/// where it can be answered here.
fn under_question(j: &Job) -> (Option<String>, Option<(Value, Value)>) {
    let answers = crate::automation::answer_message(j, true).zip(crate::automation::answer_message(j, false));
    (crate::automation::asked_with(j), answers)
}

/// What a job's row is drawn from, so it is drawn again when any of it changes: what the call was asked with too.
fn row_key(j: &Job) -> String {
    format!("{}|{}|{:?}|{:?}|{:?}", j.id, j.state, j.ask, j.question, crate::automation::asked_with(j))
}

/// A row's small lines, wrapped, as the Runs row's are.
fn small(s: floem::style::Style) -> floem::style::Style {
    s.font_size(12.0).line_height(1.4).padding_left(20.0).min_width(0.0).text_overflow(TextOverflow::Wrap)
}

/// A job's row: where it stands, what it waits on and what the call was asked with, with Allow once and Deny, and
/// Open.
fn row(ui: Ui, send: Send, j: Job) -> AnyView {
    let t = ui.colors;
    let line = crate::automation::state_line(&j, now_ms());
    let question = j.question.clone().unwrap_or_default();
    let waits = j.state == "waiting";
    let (asked, answers) = under_question(&j);
    let no_asked = asked.is_none();
    let asked = asked.unwrap_or_default();
    let answers: AnyView = match answers {
        Some((yes, no)) => {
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
    let opens = send.clone();
    let title = j.title.clone();
    v_stack((
        h_stack((
            icon(crate::automation::state_icon(&j.state), 14.0).style(move |s| s.color(t.get().icon)),
            label(move || title.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
            action(t, "go-to-file", move || open_job(ui, &opens, &j)),
        ))
        .style(|s| s.gap(6.0).items_center().width_full()),
        label(move || line.clone()).style(move |s| {
            let c = t.get();
            small(s).color(if waits { c.warning } else { c.desc })
        }),
        label(move || question.clone()).style(move |s| small(s).apply_if(!waits, |s| s.hide())),
        label(move || asked.clone())
            .style(move |s| small(s).font_family(MONO_FONT.clone()).apply_if(no_asked, |s| s.hide())),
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
        action(t, "close", {
            let send = send.clone();
            move || close(ui, &send)
        }),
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
        dyn_stack(move || busy.get(), row_key, move |j| row(ui, send.clone(), j)).style(|s| s.flex_col().width_full()),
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
    fn a_window_is_waylands_where_the_window_library_takes_it_so() {
        assert!(on_wayland(true, Some("wayland-0".into())));
        assert!(!on_wayland(true, Some("".into())) && !on_wayland(true, None));
        assert!(!on_wayland(false, Some("wayland-0".into())), "only Linux has it");
    }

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
        assert!(under_question(&shown[0]).1.is_some());
        assert!(under_question(&shown[2]).1.is_none(), "Arena's question is Arena's");
        // Allow once is that one call: no more is sent than its number (no "always", no mode).
        let (yes, no) = under_question(&shown[0]).1.expect("answers");
        assert_eq!(yes.as_object().map(|o| o.len()), Some(4));
        assert_eq!((yes["answer"].as_str(), no["answer"].as_str()), (Some("yes"), Some("no")));
        assert_eq!(crate::automation::state_line(&shown[1], 0).split(" \u{b7} ").next(), Some("Command"));
    }

    #[test]
    fn a_waiting_job_shows_what_its_call_was_asked_with_beside_its_answers() {
        let m = json!({"items": [
            {"id": "sub-agent:s/yours-1", "kind": "sub-agent", "title": "Fix it", "state": "waiting",
             "question": "Allow edit_file to change this file? src/main.rs", "ask": 3,
             "arguments": {"path": "src/main.rs", "content": "fn main() {}\n"}},
            {"id": "shell:1", "kind": "shell", "title": "make", "state": "running", "arguments": {"command": "make"}},
        ]});
        let all = crate::jobs::listed(&m);
        let (asked, answers) = under_question(&all[0]);
        let asked = asked.expect("what Allow once lets run");
        assert!(asked.contains("src/main.rs") && asked.contains("fn main() {}"), "{asked}");
        assert!(answers.is_some(), "beside Allow once and Deny");
        assert_eq!(under_question(&all[1]), (None, None), "at work, it waits on nothing");
        // Asked again with other arguments: its row is drawn again.
        let other = Job { arguments: json!({"path": "src/lib.rs", "content": "pub fn f() {}\n"}), ..all[0].clone() };
        assert_ne!(row_key(&all[0]), row_key(&other));
    }

    /// The states a run of presses goes through, and what each did.
    fn run(from: Shown, steps: &[&dyn Fn(Shown) -> (Shown, Do)]) -> (Shown, Vec<Do>) {
        steps.iter().fold((from, Vec::new()), |(s, mut done), f| {
            let (now, d) = f(s);
            done.push(d);
            (now, done)
        })
    }

    #[test]
    fn a_toggle_pressed_twice_before_its_window_is_made_leaves_none_and_three_times_one() {
        let (w1, w2) = (WindowId::from(7), WindowId::from(8));
        let toggle = &|s: Shown| s.toggled();
        // Twice: one window asked for, and it goes as soon as it is made.
        let (s, done) = run(Shown::Closed, &[toggle, toggle, &|s: Shown| s.made(w1)]);
        assert_eq!((s, done), (Shown::Closed, vec![Do::Make, Do::Nothing, Do::Close(w1)]));
        // Three times: two asked for, the first made is the PET and the second goes.
        let (s, done) = run(Shown::Closed, &[toggle, toggle, toggle, &|s: Shown| s.made(w1), &|s: Shown| s.made(w2)]);
        assert_eq!((s, done), (Shown::Open(w1), vec![Do::Make, Do::Nothing, Do::Make, Do::Nothing, Do::Close(w2)]));
        // Turned off while it is asked for, or while none is: none, nothing more asked of the system.
        assert_eq!(Shown::Opening.hidden(), (Shown::Closed, Do::Nothing));
        assert_eq!(Shown::Closed.hidden(), (Shown::Closed, Do::Nothing));
        assert_eq!(Shown::Open(w1).hidden(), (Shown::Closed, Do::Close(w1)));
    }

    #[test]
    fn hidden_and_shown_again_before_the_old_window_closed_the_new_one_stays_and_the_main_window_stays_hidden() {
        let (w1, w2) = (WindowId::from(7), WindowId::from(8));
        // Hidden: no PET from that moment, so a press meanwhile shows a new one rather than closing it twice.
        let (s, d) = Shown::Open(w1).toggled();
        assert_eq!((s, d), (Shown::Closed, Do::Close(w1)));
        let (s, d) = s.toggled();
        assert_eq!((s, d), (Shown::Opening, Do::Make));
        // The old one's close, before the new one is made or after: the new one is left, and the main window, hidden,
        // is not shown again (a PET is there).
        assert_eq!(s.closed(w1), (Shown::Opening, false));
        let (s, _) = s.made(w2);
        assert_eq!(s.closed(w1), (Shown::Open(w2), false));
        // Its own close, none asked for since: none, and the main window comes back.
        assert_eq!(Shown::Closed.closed(w2), (Shown::Closed, true));
        assert_eq!(Shown::Open(w2).closed(w2), (Shown::Closed, true));
    }

    #[test]
    fn a_job_opened_from_the_pet_is_a_run_s_row_or_the_driver_s_job_open() {
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        ui.state::<Pet>().hidden.set(true);
        let job =
            |id: &str, kind: &str| Job { id: id.into(), kind: kind.into(), state: "waiting".into(), ..Job::default() };
        // An Arena run: its row of Runs, opened (its steps read), the main window no longer said hidden.
        open_job(ui, &send, &job("arena:r1", "arena"));
        assert_eq!(*asked.borrow(), vec![json!({"type": "arena_agent_run_get", "run": "r1"})]);
        assert!(!ui.state::<Pet>().hidden.get_untracked(), "the main window shown");
        // A background task: the driver opens it in the Tasks view.
        asked.borrow_mut().clear();
        open_job(ui, &send, &job("sub-agent:s/yours-1", "sub-agent"));
        assert_eq!(*asked.borrow(), vec![json!({"type": "job_open", "id": "sub-agent:s/yours-1"})]);
    }

    #[test]
    fn the_main_window_comes_back_only_when_no_pet_was_asked_for_again_meanwhile() {
        let ui = Ui::new();
        let hidden = ui.state::<Pet>().hidden;
        hidden.set(true);
        // The old PET's close came, then a toggle asked for a new one before the window's timer ran.
        WINDOW.with(|w| w.set(Shown::Opening));
        back_to_main(ui);
        assert!(hidden.get_untracked(), "the new PET is shown instead");
        WINDOW.with(|w| w.set(Shown::Closed));
        back_to_main(ui);
        assert!(!hidden.get_untracked(), "none: the main window again");
    }

    #[test]
    fn the_main_window_s_close_is_exit_s_until_the_pet_is_shown() {
        WINDOW.with(|w| w.set(Shown::Opening));
        assert!(!keeps_alive(), "the main window's close ends the IDE until the PET is shown");
        assert!(!hides_main(Ui::new()), "no PET shown: the main window's close is Exit's");
        WINDOW.with(|w| w.set(Shown::Open(WindowId::from(7))));
        assert!(keeps_alive());
        assert_eq!(shift(Shown::toggled), Do::Close(WindowId::from(7)));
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
