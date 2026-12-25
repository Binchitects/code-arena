#![deny(missing_docs)]

//! Action functions that can be called anywhere in a Floem application
//!
//! This module includes a variety of functions that can interact with the window from which the function is being called.
//!
//! This includes, moving the window, resizing the window, adding context menus and overlays, and running a callback after a specified duration.

use std::sync::atomic::AtomicU64;

use floem_reactive::SignalWith;
use floem_winit::window::ResizeDirection;
use peniko::kurbo::{Point, Size, Vec2};

#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};
#[cfg(target_arch = "wasm32")]
use web_time::{Duration, Instant};

use crate::{
    app::{add_app_update_event, AppUpdateEvent},
    id::ViewId,
    menu::Menu,
    update::{UpdateMessage, UPDATE_MESSAGES},
    view::View,
    window_handle::{get_current_view, set_current_view},
};

#[cfg(any(feature = "rfd-async-std", feature = "rfd-tokio"))]
pub use crate::file_action::*;

pub(crate) fn add_update_message(msg: UpdateMessage) {
    let current_view = get_current_view();
    UPDATE_MESSAGES.with_borrow_mut(|msgs| {
        msgs.entry(current_view).or_default().push(msg);
    });
}

/// Code Arena: the root view of the window whose event is being taken in (the last one's, between two): where
/// [`add_overlay`] puts its layer.
pub fn current_root() -> ViewId {
    get_current_view()
}

/// Toggle whether the window is maximized or not
pub fn toggle_window_maximized() {
    add_update_message(UpdateMessage::ToggleWindowMaximized);
}

/// Set the maximized state of the window
pub fn set_window_maximized(maximized: bool) {
    add_update_message(UpdateMessage::SetWindowMaximized(maximized));
}

/// Minimize the window
pub fn minimize_window() {
    add_update_message(UpdateMessage::MinimizeWindow);
}

/// If and while the mouse is pressed, allow the window to be dragged
pub fn drag_window() {
    add_update_message(UpdateMessage::DragWindow);
}

/// If and while the mouse is pressed, allow the window to be resized
pub fn drag_resize_window(direction: ResizeDirection) {
    add_update_message(UpdateMessage::DragResizeWindow(direction));
}

/// Move the window by a specified delta
pub fn set_window_delta(delta: Vec2) {
    add_update_message(UpdateMessage::SetWindowDelta(delta));
}

/// Set the window scale
///
/// This will scale all view elements in the renderer
pub fn set_window_scale(window_scale: f64) {
    add_update_message(UpdateMessage::WindowScale(window_scale));
}

/// Send a message to the application to open the Inspector for this Window
pub fn inspect() {
    add_update_message(UpdateMessage::Inspect);
}

pub(crate) struct Timer {
    pub(crate) token: TimerToken,
    pub(crate) action: Box<dyn FnOnce(TimerToken)>,
    pub(crate) deadline: Instant,
}

/// A token associated with a timer
// TODO: what is this for?
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Hash)]
pub struct TimerToken(u64);

impl TimerToken {
    /// A token that does not correspond to any timer.
    pub const INVALID: TimerToken = TimerToken(0);

    /// Create a new token.
    pub fn next() -> TimerToken {
        static TIMER_COUNTER: AtomicU64 = AtomicU64::new(0);
        TimerToken(TIMER_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    /// Create a new token from a raw value.
    pub const fn from_raw(id: u64) -> TimerToken {
        TimerToken(id)
    }

    /// Get the raw value for a token.
    pub const fn into_raw(self) -> u64 {
        self.0
    }

    /// Cancel a timer
    pub fn cancel(self) {
        add_app_update_event(AppUpdateEvent::CancelTimer { timer: self });
    }
}

thread_local! {
    static TIMERS_ARMED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static AFTER_PAINT: std::cell::RefCell<Vec<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(Vec::new()) };
    static REPAINT_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Code Arena: `then`, run on the window's timer once a window of this thread has painted the frame it asked for
/// (at once, when the updates are done and none asked for one), so work done a slice at a time lets a frame be drawn
/// between its slices (a timer armed by the slice itself comes due while the slice is laid out, and so before the
/// frame).
pub fn after_paint(then: impl FnOnce() + 'static) {
    AFTER_PAINT.with(|a| a.borrow_mut().push(Box::new(then)));
}

/// Code Arena: a window asked for a frame.
pub(crate) fn repaint_asked() {
    REPAINT_ASKED.with(|r| r.set(true));
}

/// Code Arena: a frame was painted: what waited for it is armed on the timer.
pub(crate) fn painted() {
    REPAINT_ASKED.with(|r| r.set(false));
    for then in AFTER_PAINT.with(|a| std::mem::take(&mut *a.borrow_mut())) {
        exec_after(Duration::ZERO, move |_| then());
    }
}

/// Code Arena: the windows' updates are done: with no frame asked for, what waits for one has none to wait for.
pub(crate) fn updated() {
    if !REPAINT_ASKED.with(|r| r.get()) {
        painted();
    }
}

/// Code Arena: how many timers `exec_after` has armed on this thread, so a test can count the timers a piece of
/// the window keeps running.
pub fn timers_armed() -> u64 {
    TIMERS_ARMED.with(|n| n.get())
}

/// Code Arena: the timers armed on this thread that no event loop has taken yet, run now whatever their time, and how
/// many ran. For the app's tests, which have no event loop: what a timer does after its view has gone can be tried.
pub fn run_timers() -> usize {
    let due = crate::app::APP_UPDATE_EVENTS.with(|events| {
        let mut events = events.borrow_mut();
        let (timers, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *events)
            .into_iter()
            .partition(|e| matches!(e, AppUpdateEvent::RequestTimer { .. }));
        *events = rest;
        timers
    });
    let mut ran = 0;
    for event in due {
        if let AppUpdateEvent::RequestTimer { timer } = event {
            (timer.action)(timer.token);
            ran += 1;
        }
    }
    ran
}

/// Execute a callback after a specified duration
pub fn exec_after(duration: Duration, action: impl FnOnce(TimerToken) + 'static) -> TimerToken {
    let view = get_current_view();
    let action = move |token| {
        let current_view = get_current_view();
        set_current_view(view);
        action(token);
        set_current_view(current_view);
    };

    let token = TimerToken::next();
    TIMERS_ARMED.with(|n| n.set(n.get() + 1));
    let deadline = Instant::now() + duration;
    add_app_update_event(AppUpdateEvent::RequestTimer {
        timer: Timer {
            token,
            action: Box::new(action),
            deadline,
        },
    });
    token
}

/// Debounce an action
///
/// This tracks a signal and checks if the inner value has changed by checking it's hash and will run the action only once an **uninterrupted** duration has passed
pub fn debounce_action<T, F>(signal: impl SignalWith<T> + 'static, duration: Duration, action: F)
where
    T: std::hash::Hash + 'static,
    F: Fn() + Clone + 'static,
{
    crate::reactive::create_stateful_updater(
        move |prev_opt: Option<(u64, Option<TimerToken>)>| {
            use std::hash::Hasher;
            let mut hasher = std::hash::DefaultHasher::new();
            signal.with(|v| v.hash(&mut hasher));
            let hash = hasher.finish();
            let execute = prev_opt
                .map(|(prev_hash, _)| prev_hash != hash)
                .unwrap_or(true);
            (execute, (hash, prev_opt.and_then(|(_, timer)| timer)))
        },
        move |execute, (hash, prev_timer): (u64, Option<TimerToken>)| {
            // Cancel the previous timer if it exists
            if let Some(timer) = prev_timer {
                timer.cancel();
            }
            let timer_token = if execute {
                let action = action.clone();
                Some(exec_after(duration, move |_| {
                    action();
                }))
            } else {
                None
            };
            (hash, timer_token)
        },
    );
}

/// Show a system context menu at the specified position
///
/// Platform support:
/// - Windows: Yes
/// - macOS: Yes
/// - Linux: Uses a custom Floem View
pub fn show_context_menu(menu: Menu, pos: Option<Point>) {
    add_update_message(UpdateMessage::ShowContextMenu { menu, pos });
}

/// Set the system window menu
///
/// Platform support:
/// - Windows: No
/// - macOS: Yes (not currently implemented)
/// - Linux: No
pub fn set_window_menu(menu: Menu) {
    add_update_message(UpdateMessage::WindowMenu { menu });
}

/// Set the title of the window
pub fn set_window_title(title: String) {
    add_update_message(UpdateMessage::SetWindowTitle { title });
}

/// Code Arena: the view that has the keys now, in whichever of the app's windows has them (none: no view has them).
pub fn focused_view() -> Option<ViewId> {
    crate::app_state::FOCUSED.with(|f| f.get())
}

/// Focus the window
pub fn focus_window() {
    add_update_message(UpdateMessage::FocusWindow);
}

/// Clear the app focus
pub fn clear_app_focus() {
    add_update_message(UpdateMessage::ClearAppFocus);
}

/// Set whether ime input is shown
pub fn set_ime_allowed(allowed: bool) {
    add_update_message(UpdateMessage::SetImeAllowed { allowed });
}

/// Set the ime cursor area
pub fn set_ime_cursor_area(position: Point, size: Size) {
    add_update_message(UpdateMessage::SetImeCursorArea { position, size });
}

/// Creates a new overlay on the current window.
pub fn add_overlay<V: View + 'static>(
    position: Point,
    view: impl FnOnce(ViewId) -> V + 'static,
) -> ViewId {
    let id = ViewId::new();
    add_update_message(UpdateMessage::AddOverlay {
        id,
        position,
        view: Box::new(move || Box::new(view(id))),
    });
    id
}

/// Removes an overlay from the current window.
pub fn remove_overlay(id: ViewId) {
    add_update_message(UpdateMessage::RemoveOverlay { id });
}
