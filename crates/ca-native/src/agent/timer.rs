//! How long the running turn has run: since when, as the session says it (`turn_start{at}`, and `state`'s
//! `turn_started_at` to a window that comes while it runs), so a window opened mid-turn counts from the turn's own
//! start. The session says its own clock with them (`now`; a `turn_start` as it happens says none: it began just
//! now), and the window counts the time between back from its own clock: a window on another machine, whose clock is
//! off, still counts right. The thread's line under the turn and the status bar say it, each on the clock it already
//! ticks with: only their label changes, once a second.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::Value;

use crate::state::{Send, Ui};

/// When the running turn began, in milliseconds since the epoch on this window's clock (none: no turn runs).
#[derive(Clone, Copy)]
struct Timer {
    began: RwSignal<Option<u64>>,
}

impl crate::ext::State for Timer {
    fn new(ui: Ui) -> Self {
        Timer { began: ui.scope.create_rw_signal(None) }
    }
}

/// Now, in milliseconds since the epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// How long it has run, as it ticks: whole seconds gone by ("0 s", "12 s", "1 min 5 s").
pub fn running_words(began: u64, now: u64) -> String {
    let s = now.saturating_sub(began) / 1000;
    if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) }
}

/// How long the running turn has run now (none: no turn runs). Read untracked: the caller's own tick redraws it.
pub fn running(ui: Ui) -> Option<String> {
    ui.state::<Timer>().began.get_untracked().map(|b| running_words(b, now_ms()))
}

/// When the turn began on this window's clock: as long before now as the session's clock says it began before its
/// own now (`at` and `now` on its clock; either not said: just now).
fn began_of(at: &Value, now: &Value) -> u64 {
    let since = at.as_u64().zip(now.as_u64()).map_or(0, |(at, now)| now.saturating_sub(at));
    now_ms().saturating_sub(since)
}

pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that say when a turn began or ended, taken in. Never taken away (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    let began = ui.state::<Timer>().began;
    let to = match m["type"].as_str().unwrap_or("") {
        "turn_start" => Some(began_of(&m["at"], &m["now"])),
        "state" if m["running"] == true => match m.get("turn_started_at") {
            Some(at) => Some(began_of(at, &m["now"])),
            None => Some(began.get_untracked().unwrap_or_else(now_ms)),
        },
        "state" | "turn_end" => None,
        _ => return false,
    };
    if began.with_untracked(|b| *b != to) {
        began.set(to);
    }
    false
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_running_turn_counts_from_its_own_start_on_the_windows_clock_and_a_window_that_comes_later_too() {
        assert_eq!(running_words(1_000, 1_999), "0 s");
        assert_eq!(running_words(1_000, 13_500), "12 s");
        assert_eq!(running_words(0, 65_000), "1 min 5 s");
        assert_eq!(running_words(5_000, 1_000), "0 s", "a clock behind the session's");
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let began = ui.state::<Timer>().began;
        // As it happens: from now, whatever the session's clock says.
        let before = now_ms();
        take(ui, &json!({"type": "turn_start", "at": 42}), &send);
        assert!(began.get_untracked().is_some_and(|b| b >= before));
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(running(ui), None);
        // A window that comes while the turn runs, on a machine whose clock is an hour behind the session's: from
        // when it began, counted on its own clock.
        let theirs = now_ms() + 3_600_000;
        take(ui, &json!({"type": "state", "running": true, "turn_started_at": theirs - 12_000, "now": theirs}), &send);
        assert_eq!(running(ui).as_deref(), Some("12 s"));
        // The turn so far said again after it: the same start.
        take(ui, &json!({"type": "turn_start", "at": theirs - 12_000, "now": theirs + 50, "replay": true}), &send);
        assert_eq!(running(ui).as_deref(), Some("12 s"));
        // Its thread again while it runs (a session before said no start): the start it knows stays.
        let kept = began.get_untracked();
        take(ui, &json!({"type": "state", "running": true}), &send);
        assert_eq!(began.get_untracked(), kept);
        take(ui, &json!({"type": "state", "running": false}), &send);
        assert_eq!(began.get_untracked(), None);
    }
}
