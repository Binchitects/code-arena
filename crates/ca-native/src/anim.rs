//! One clock for the window's moving parts: the spinners, the chat's blinking block and the sessions' beating dot.
//! It ticks every tenth of a second with a single timer, armed only while something waits for a tick, so the
//! spinners turn in step, a turn repaints the window once a tick rather than once for each spinner, and a window
//! with nothing moving arms no timer at all.

use std::time::Duration;

use floem::action::exec_after;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};

use crate::ext::State;
use crate::state::Ui;

/// How far apart the clock's ticks are.
pub const TICK: Duration = Duration::from_millis(100);

/// What waits for a tick, and at which.
struct Waiter {
    at: u64,
    then: Box<dyn FnOnce()>,
}

/// The window's clock.
#[derive(Clone, Copy)]
struct Clock {
    /// The ticks gone by.
    now: RwSignal<u64>,
    waiting: RwSignal<Vec<Waiter>>,
    /// Whether the timer for the next tick is armed.
    armed: RwSignal<bool>,
}

impl State for Clock {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Clock { now: s.create_rw_signal(0), waiting: s.create_rw_signal(Vec::new()), armed: s.create_rw_signal(false) }
    }
}

/// Calls `then` at the clock's `ticks`-th tick from now (the next one when 0). A moving part calls this again from
/// `then` for as long as it moves.
pub fn after(ui: Ui, ticks: u64, then: impl FnOnce() + 'static) {
    let c = ui.state::<Clock>();
    let at = c.now.get_untracked() + ticks.max(1);
    c.waiting.update(|w| w.push(Waiter { at, then: Box::new(then) }));
    arm(c);
}

/// The timer for the next tick, unless one is armed or nothing waits.
fn arm(c: Clock) {
    if c.armed.get_untracked() || c.waiting.with_untracked(Vec::is_empty) {
        return;
    }
    c.armed.set(true);
    exec_after(TICK, move |_| tick(c));
}

/// A tick: those it is due for are called, and the timer is armed again only if something still waits.
fn tick(c: Clock) {
    c.armed.set(false);
    let now = c.now.get_untracked() + 1;
    c.now.set(now);
    let mut due = Vec::new();
    c.waiting.update(|w| {
        let (now_due, later): (Vec<_>, Vec<_>) = std::mem::take(w).into_iter().partition(|x| x.at <= now);
        *w = later;
        due = now_due;
    });
    for w in due {
        (w.then)();
    }
    arm(c);
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use floem::action::timers_armed;

    use super::*;

    /// The clock's next tick, as its timer would give it.
    fn tick_now(ui: Ui) {
        tick(ui.state::<Clock>());
    }

    #[test]
    fn a_turns_blinking_block_and_beating_dot_move_on_one_timer_and_stop_with_it() {
        let ui = Ui::new();
        let send: crate::state::Send = Rc::new(|_| {});
        crate::sessions::register(ui, &send);
        let start = timers_armed();
        // A turn begins: the sessions' dot beats and the chat's block blinks.
        ui.running.set(true);
        crate::agent::thread::take(ui, &serde_json::json!({"type": "turn_start"}), &send);
        let begun = timers_armed() - start;
        println!("timers armed as a turn begins: {begun}");
        assert_eq!(begun, 1, "each moving part armed its own timer");
        for _ in 0..12 {
            let before = timers_armed();
            tick_now(ui);
            assert_eq!(timers_armed() - before, 1, "a tick arms one timer while the turn runs");
        }
        // The turn ends: both stop, and so does the clock.
        ui.running.set(false);
        crate::agent::thread::take(ui, &serde_json::json!({"type": "turn_end"}), &send);
        for _ in 0..6 {
            tick_now(ui);
        }
        let idle = timers_armed();
        tick_now(ui);
        assert!(!ui.state::<Clock>().armed.get_untracked() && timers_armed() == idle, "the clock runs on when idle");
    }

    #[test]
    fn moving_parts_share_one_timer_and_an_idle_window_arms_none() {
        let ui = Ui::new();
        let calls = Rc::new(Cell::new(0));
        // Five parts that move for three ticks each, one of them half as often.
        fn part(ui: Ui, every: u64, left: u32, calls: Rc<Cell<u32>>) {
            after(ui, every, move || {
                calls.set(calls.get() + 1);
                if left > 1 {
                    part(ui, every, left - 1, calls);
                }
            });
        }
        let start = timers_armed();
        for i in 0..5 {
            part(ui, if i == 0 { 2 } else { 1 }, 3, calls.clone());
        }
        assert_eq!(timers_armed() - start, 1, "five moving parts arm one timer");
        let mut ticks = 0;
        while ui.state::<Clock>().armed.get_untracked() {
            let before = timers_armed();
            tick_now(ui);
            ticks += 1;
            assert!(timers_armed() - before <= 1, "a tick arms at most one timer");
        }
        assert_eq!((calls.get(), ticks), (15, 6), "each part moved three times, the slow one over six ticks");
        assert_eq!(timers_armed() - start, 6, "one timer a tick, and none once nothing moves");
    }
}
