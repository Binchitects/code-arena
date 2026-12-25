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

//!
//!
//! With `pet.background` the PET is a process of its own that stays when the IDE closes (`ca-cli`'s `resident`, the
//! card `pet/face.rs`): then the IDE opens none itself, its command asks that one, and closing the main window is
//! File > Exit again. `pet_resident` says whether it is there.
//!
//! At rest the PET is the character and its badge alone; a press opens the rest of it, and two minutes in which nobody
//! touches it close that again. From then on it moves only when the state of the work changes.
//!
//! What the window shows is `pet/card.rs`, the character on it `pet/sprite.rs`, how one is chosen `pet/choose.rs`,
//! and the card as a process of its own `pet/face.rs`.

pub(crate) mod card;
pub(crate) mod choose;
pub(crate) mod face;
mod sprite;

use std::cell::Cell;
use std::time::{Duration, Instant};

use floem::event::EventListener;
use floem::kurbo::{Point, Size};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate};
use floem::style::{Style, TextOverflow};
use floem::views::{Decorators, dyn_container, empty, h_stack, label, v_stack};
use floem::window::{WindowConfig, WindowId, WindowLevel};
use floem::{AnyView, IntoView, WindowIdExt};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::settings;
use crate::state::{Send, Ui};
use crate::widgets::form::Form;
use crate::widgets::{action, toast};

/// The command that shows or hides it.
pub const TOGGLE: &str = "codeArena.pet.toggle";
/// Its place's key (`places.rs`).
const KEY: &str = "pet";
/// Its size.
const SIZE: Size = Size::new(320.0, 480.0);
/// Its first place, before it was ever moved: this far in from its monitor's top right corner.
const IN: Point = Point::new(24.0, 48.0);

/// How long nobody touches it before it is the character alone again, and still.
const REST: Duration = Duration::from_secs(120);
/// Said where the desktop lets no program bring a window back.
pub(super) const BY_HAND: &str = "This desktop lets no program bring a minimized window back: press Code Arena's \
                                  picture in the dock, or choose it in the overview of windows.";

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
    /// When it was touched last, and whether the timer that waits for [`REST`] runs.
    static USED: Cell<(Option<Instant>, bool)> = const { Cell::new((None, false)) };
}

/// The main window, given once it is made.
pub fn set_main(id: WindowId) {
    MAIN.with(|m| m.set(Some(id)));
}

/// Whether this IDE holds the desktop's guard.
pub fn set_holder(holds: bool) {
    HOLDER.with(|h| h.set(holds));
}

/// Where the PET is, when `pet.background` gives it a process of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Away {
    /// It is this IDE's.
    No,
    /// In the process that stays.
    There,
    /// That one has ended, or could not be started; it is tried again when the person asks for the PET.
    Gone,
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
    /// All of it is shown, not the character alone.
    open: RwSignal<bool>,
    /// Nobody touched it for a while: it moves no more than its work does.
    rests: RwSignal<bool>,
    /// A word of its own under what it shows.
    note: RwSignal<Option<String>>,
    /// The process that stays has the PET.
    away: RwSignal<Away>,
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
            open: ui.scope.create_rw_signal(false),
            rests: ui.scope.create_rw_signal(false),
            note: ui.scope.create_rw_signal(None),
            away: ui.scope.create_rw_signal(Away::No),
            form: Form::new(ui),
        }
    }
}

impl Pet {
    /// The card's own window is hidden, followed.
    fn hidden_card(&self) -> bool {
        face::is_card() && self.hidden.get()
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
    if ui.state::<Pet>().away.get_untracked() != Away::No && WINDOW.with(Cell::get) == Shown::Closed {
        send(json!({"type": "pet_word"}));
        return;
    }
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

/// Whether the windows are Wayland's, as the window library chooses: where its variable says something. One that is
/// not text says nothing to it, and the windows are X11's then.
fn on_wayland(linux: bool, display: Option<std::ffi::OsString>) -> bool {
    linux && display.is_some_and(|d| d.to_str().is_some_and(|d| !d.is_empty()))
}

/// The main window's close (its title bar's, or the system's), taken here while the PET is shown: the window is
/// hidden and the IDE goes on. False when the close is File > Exit's to do. Wayland lets no app hide its window, so
/// that there the close button did nothing: it is minimized there.
pub fn hides_main(ui: Ui) -> bool {
    let Some(m) = MAIN.with(Cell::get).filter(|_| keeps_alive()) else { return false };
    put_away(ui, m);
    true
}

/// Whether the process that stays has the PET: it brings this IDE's window back when that is hidden.
pub fn is_away(ui: Ui) -> bool {
    ui.state::<Pet>().away.get_untracked() == Away::There
}

/// The main window put away while the work goes on: hidden, on Wayland minimized.
pub fn to_background(ui: Ui) {
    if let Some(m) = MAIN.with(Cell::get) {
        put_away(ui, m);
    }
}

fn put_away(ui: Ui, m: WindowId) {
    if on_wayland(cfg!(target_os = "linux"), std::env::var_os("WAYLAND_DISPLAY")) {
        m.minimized(true);
    } else {
        m.set_visible(false);
    }
    ui.state::<Pet>().hidden.set(true);
}

/// Whether this process' windows are X11's, whose keys any program of the person's can send.
pub(crate) fn on_x11() -> bool {
    cfg!(target_os = "linux") && !on_wayland(true, std::env::var_os("WAYLAND_DISPLAY"))
}

/// The size of the window a dialog is asked in, when that is not the main one: a layer is put on the window whose event
/// is being taken in, and the PET's is a small one.
pub(crate) fn asked_in() -> Option<Size> {
    let root = floem::action::current_root();
    let main = MAIN.with(Cell::get)?;
    let other = root.window_id().is_some_and(|w| w != main);
    root.get_size().filter(|s| other && s.width > 0.0 && s.height > 0.0)
}

/// The main window shown and brought to the front. In the card's own process: an IDE.
pub fn show_main(ui: Ui) {
    if face::is_card() {
        if let Some(send) = ui.out.get_untracked() {
            face::open_ide(ui, &send);
        }
        return;
    }
    if !cfg!(test) && ui.state::<Pet>().hidden.get_untracked() && !on_x11() && cfg!(target_os = "linux") {
        ui.state::<Pet>().note.set(Some(BY_HAND.into()));
    }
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
        act(ui, send, shift(Shown::toggled));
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
        .size(sprite::rest_size(ui))
        .position(at)
        .undecorated(true)
        .resizable(false)
        // As the card of the process that stays: by the processor, whatever draws the IDE's main window.
        .by_processor(true)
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
            crate::widgets::tip::window(ui.colors, root(ui, send, wid, face::no_others))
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
                .style(move |s| ground(ui, s))
                .into_any()
        },
        Some(config),
    );
}

fn ground(ui: Ui, s: Style) -> Style {
    let c = ui.colors.get();
    crate::workbench::rooted(s, &c).background(c.side_bg).color(c.side_fg).border(1.0).border_color(c.widget_border)
}

/// Touched, or shown: it opens as it is asked to, and moves.
fn used(ui: Ui) {
    let (_, runs) = USED.with(|u| u.replace((Some(Instant::now()), true)));
    let p = ui.state::<Pet>();
    if p.rests.get_untracked() {
        p.rests.set(false);
    }
    if !runs {
        rest_after(ui, REST);
    }
}

/// One timer, armed again for what is left when it was touched meanwhile, and none once it rests.
fn rest_after(ui: Ui, wait: Duration) {
    floem::action::exec_after(wait, move |_| {
        let since = USED.with(Cell::get).0.map_or(REST, |at| at.elapsed());
        if since < REST {
            return rest_after(ui, REST - since);
        }
        USED.with(|u| u.set((None, false)));
        let p = ui.state::<Pet>();
        p.rests.set(true);
        // A reminder stays in sight until the person has seen it.
        if !(face::is_card() && card::reminds(ui)) {
            p.open.set(false);
        }
    });
}

/// What its window shows, in an IDE and in the card's own process: the character and its badge, or all of it with a
/// line that closes it again. `others`: what stands under it.
fn root(ui: Ui, send: Send, wid: WindowId, others: impl Fn() -> AnyView + 'static) -> impl IntoView {
    let p = ui.state::<Pet>();
    p.open.set(false);
    p.note.set(None);
    if face::is_card() {
        face::placed(ui, wid);
    }
    used(ui);
    let size = floem::reactive::create_memo(move |_| if p.open.get() { SIZE } else { sprite::rest_size(ui) });
    floem::reactive::create_effect(move |was: Option<Size>| {
        let now = size.get();
        if was.is_some_and(|was| was != now) {
            wid.set_content_size(now);
        }
        now
    });
    let to = send.clone();
    let body = dyn_container(
        move || p.open.get(),
        move |open| {
            if !open {
                return sprite::rest(ui, to.clone(), move || p.open.set(true));
            }
            v_stack((
                card::view(ui, to.clone()).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0)),
                others(),
                foot(ui),
            ))
            .style(|s| s.size_full())
            .into_any()
        },
    )
    .style(|s| s.size_full());
    let touched = move |_: &floem::event::Event| used(ui);
    crate::places::watch(ui, send, KEY, body.style(|s| s.size_full()))
        .into_view()
        .on_event_cont(EventListener::PointerMove, touched)
        .on_event_cont(EventListener::PointerDown, touched)
        .on_event_cont(EventListener::KeyDown, touched)
        .style(|s| s.size_full())
}

/// Its last line: its own word, and what makes it the character alone again.
fn foot(ui: Ui) -> impl IntoView {
    let (p, t) = (ui.state::<Pet>(), ui.colors);
    h_stack((
        label(move || p.note.get().unwrap_or_default()).style(move |s| {
            s.flex_grow(1.0_f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .font_size(12.0)
                .color(t.get().desc)
                .text_overflow(TextOverflow::Wrap)
        }),
        action(t, "chevron-up", move || p.open.set(false)),
    ))
    .style(|s| s.width_full().gap(6.0).items_center().padding_left(10.0).padding_right(6.0).padding_vert(4.0))
}

/// Hidden (its own close button).
fn close(ui: Ui, send: &Send) {
    if face::is_card() {
        return face::hide(ui, send);
    }
    act(ui, send, shift(Shown::hidden));
}

/// The guard's words (`pet_toggle`, `window_show`) and the driver's word on its own quick task, taken away from the
/// parts after it; the rest is left to them.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "pet_resident" => {
            let there = m["there"] == true;
            ui.state::<Pet>().away.set(if there { Away::There } else { Away::Gone });
            if there {
                // It is shown there: this IDE's own goes.
                act(ui, send, shift(Shown::hidden));
            } else {
                // Nothing else brings a hidden window back now.
                if ui.state::<Pet>().hidden.get_untracked() {
                    show_main(ui);
                }
                if m["open"] == true && on(ui) {
                    open(ui, send);
                }
            }
            true
        }
        "pet_toggle" if m["own"] == true => {
            act(ui, send, shift(Shown::toggled));
            true
        }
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
        _ => face::take(ui, m, send) || card::take(ui, m, send),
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
        // The window library takes a name that is not text as none, and opens X11's windows.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            assert!(!on_wayland(true, Some(std::ffi::OsString::from_vec(vec![b'w', 0xff]))));
        }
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
