//! The project's own check in the Problems view: its problems are the `check` source's (the store's, see
//! `problems`); this part runs it and says how it went.
//!
//! - In the view's title, Run check (`codeArena.problems.runCheck`, also in the palette), pulsing while it runs.
//! - The line under the filter: "No check found…", "No problems", "cargo check failed with exit code 101", or
//!   "3 errors · 2 warnings · ran 14:03"; under it, when the check failed and none of its output was read, its
//!   last lines as it wrote them.
//!
//! The driver is asked for the last run once for each folder the session says (`problems_get{}`); the button asks
//! it to run (`problems_run{}`). It says `problems_running{running}` as a run starts (and `kind: "not_trusted"`
//! when the folder is not trusted: the trust part shows that), then `problems{source: "check", items, command,
//! exit, ran_at, timed_out, error, unparsed}`.

use std::cell::Cell;
use std::time::Duration;

use floem::IntoView;
use floem::action::exec_after;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::TextOverflow;
use floem::views::{Decorators, h_stack, label, scroll, v_stack};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::ext::State;
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::MONO_FONT;
use crate::widgets::tip::tooltip;

/// The source its problems are said by.
pub const SOURCE: &str = "check";
/// Run the project's check.
pub const RUN: &str = "codeArena.problems.runCheck";
const RUN_TITLE: &str = "Run check";
/// Half the button's pulse.
const PULSE: Duration = Duration::from_millis(500);
/// The most lines of the unread output shown.
const MOST_LINES: usize = 200;

/// What the driver said of the last run.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ran {
    /// "" when the folder calls for no check.
    command: String,
    errors: usize,
    warnings: usize,
    infos: usize,
    exit: Option<i64>,
    /// When it ran, as the local clock said it ("14:03").
    at: String,
    timed_out: bool,
    error: String,
    unparsed: String,
}

#[derive(Clone, Copy)]
struct Kept {
    ran: RwSignal<Option<Ran>>,
    running: RwSignal<bool>,
    /// The pulse's dim half.
    dim: RwSignal<bool>,
    /// The folder the driver was asked for last.
    asked: RwSignal<String>,
}

impl State for Kept {
    fn new(ui: Ui) -> Kept {
        Kept {
            ran: ui.scope.create_rw_signal(None),
            running: ui.scope.create_rw_signal(false),
            dim: ui.scope.create_rw_signal(false),
            asked: ui.scope.create_rw_signal(String::new()),
        }
    }
}

fn kept(ui: Ui) -> Kept {
    ui.state::<Kept>()
}

fn set_if<T: PartialEq + Clone + 'static>(s: RwSignal<T>, v: T) {
    if s.with_untracked(|now| *now != v) {
        s.set(v);
    }
}

/// The local clock's "HH:MM" of an RFC 3339 time.
fn local_time(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// A `problems{source: "check"}` message read; none when no check has run.
fn ran_of(m: &Value) -> Option<Ran> {
    let at = m["ran_at"].as_str()?;
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let items = m["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    let count =
        |sev: &[&str]| items.iter().filter(|i| sev.contains(&i["severity"].as_str().unwrap_or("error"))).count();
    let unparsed: Vec<&str> = m["unparsed"].as_str().unwrap_or("").lines().collect();
    let from = unparsed.len().saturating_sub(MOST_LINES);
    Some(Ran {
        command: s("command"),
        errors: count(&["error"]),
        warnings: count(&["warning"]),
        infos: count(&["info", "hint"]),
        exit: m["exit"].as_i64(),
        at: local_time(at),
        timed_out: m["timed_out"].as_bool().unwrap_or(false),
        error: s("error"),
        unparsed: unparsed[from..].join("\n"),
    })
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// The line's words.
fn status_text(r: &Ran) -> String {
    let c = &r.command;
    if c.is_empty() {
        return "No check found. Set codeArena.checkCommand to the command that checks this project.".into();
    }
    if !r.error.is_empty() {
        return format!("{c} could not run: {}", r.error);
    }
    if r.timed_out {
        return format!("{c} was stopped after 5 minutes");
    }
    if r.errors + r.warnings + r.infos == 0 {
        return match r.exit {
            Some(0) => "No problems".into(),
            Some(code) => format!("{c} failed with exit code {code}"),
            None => format!("{c} failed"),
        };
    }
    let mut parts = vec![plural(r.errors, "error"), plural(r.warnings, "warning")];
    if r.infos > 0 {
        parts.push(plural(r.infos, "info"));
    }
    if !r.at.is_empty() {
        parts.push(format!("ran {}", r.at));
    }
    parts.join(" \u{b7} ")
}

/// The check asked to run (nothing while one runs: the driver says it runs once it does).
fn run(ui: Ui, send: &Send) {
    if !kept(ui).running.get_untracked() {
        send(json!({"type": "problems_run"}));
    }
}

/// The button's pulse while the check runs (a steady dim when motion is reduced).
fn pulse(ui: Ui, k: Kept) {
    thread_local! {
        static PULSING: Cell<bool> = const { Cell::new(false) };
    }
    if PULSING.with(|p| p.replace(true)) {
        return;
    }
    fn beat(ui: Ui, k: Kept) {
        exec_after(PULSE, move |_| {
            let on = k.running.get_untracked();
            let still = crate::accessibility::still(ui);
            set_if(k.dim, on && (still || !k.dim.get_untracked()));
            if on {
                beat(ui, k);
            } else {
                PULSING.with(|p| p.set(false));
            }
        });
    }
    set_if(k.dim, true);
    beat(ui, k);
}

/// The line under the filter, and the output no line of which was read; nothing before a check ran.
pub fn line(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let k = kept(ui);
    let ran = create_memo(move |_| k.ran.get());
    let words = label(move || ran.with(|r| r.as_ref().map(status_text).unwrap_or_default())).style(move |s| {
        s.color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0).flex_grow(1.0_f32).flex_basis(0.0)
    });
    let unparsed = create_memo(move |_| ran.with(|r| r.as_ref().map(|r| r.unparsed.clone()).unwrap_or_default()));
    let head = h_stack((icon("checklist", 14.0).style(|s| s.flex_shrink(0.0_f32).margin_top(1.0)), words))
        .style(|s| s.gap(6.0).items_start());
    let output = scroll(
        label(move || unparsed.get())
            .style(move |s| s.font_family(MONO_FONT.to_string()).font_size(12.0).color(t.get().side_fg).padding(4.0)),
    )
    .style(move |s| {
        let c = t.get();
        s.max_height(160.0)
            .width_full()
            .background(c.preformat_bg)
            .border_radius(crate::widgets::look::R_SM)
            .apply_if(unparsed.with(String::is_empty), |s| s.hide())
    });
    v_stack((head, output)).style(move |s| {
        s.gap(4.0)
            .padding_horiz(20.0)
            .padding_vert(3.0)
            .font_size(12.0)
            .color(t.get().desc)
            .apply_if(ran.with(Option::is_none), |s| s.hide())
    })
}

/// Run check, in the view's title.
pub fn action(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let k = kept(ui);
    let dim = create_memo(move |_| k.dim.get());
    let button = crate::widgets::action_dim(t, "play", move || dim.get(), move || run(ui, &send));
    tooltip(button, || label(|| RUN_TITLE))
}

/// What it adds to the window's registries, once at start: Run check in the palette.
pub fn register(ui: Ui, _send: &Send) {
    let _ = kept(ui);
    commands::add(command(RUN, "Problems", RUN_TITLE, run));
}

/// The session's messages that are this part's, taken in; none is taken away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let k = kept(ui);
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let folder = m["folder"].as_str().unwrap_or("");
            if !folder.is_empty() && k.asked.with_untracked(|a| a != folder) {
                k.asked.set(folder.to_string());
                set_if(k.ran, None);
                send(json!({"type": "problems_get"}));
            }
        }
        "problems_running" => {
            let on = m["running"].as_bool().unwrap_or(false);
            set_if(k.running, on);
            if on {
                pulse(ui, k);
            } else {
                set_if(k.dim, false);
            }
        }
        "problems" if m["source"].as_str() == Some(SOURCE) => {
            set_if(k.ran, ran_of(m));
            set_if(k.running, false);
            set_if(k.dim, false);
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    fn ran(m: Value) -> String {
        let mut m = m;
        m["ran_at"] = json!("2026-11-02T10:00:00Z");
        status_text(&ran_of(&m).expect("in the test"))
    }

    #[test]
    fn the_line_says_how_the_check_went() {
        let at = local_time("2026-11-02T10:00:00Z");
        let item = |s: &str| json!({"path": "a.c", "line": 1, "severity": s});
        assert_eq!(
            ran(
                json!({"command": "cargo check", "exit": 101, "items": [item("error"), item("error"), item("warning")]})
            ),
            format!("2 errors \u{b7} 1 warning \u{b7} ran {at}")
        );
        assert_eq!(ran(json!({"command": "go vet", "exit": 0, "items": []})), "No problems");
        assert_eq!(ran(json!({"command": "go vet", "exit": 2, "items": []})), "go vet failed with exit code 2");
        assert!(ran(json!({"command": "", "items": []})).starts_with("No check found."));
        assert_eq!(ran(json!({"command": "x", "timed_out": true, "items": []})), "x was stopped after 5 minutes");
        assert_eq!(ran(json!({"command": "x", "error": "not found", "items": []})), "x could not run: not found");
        assert_eq!(ran_of(&json!({"items": [], "ran_at": null})), None);
    }

    #[test]
    fn the_unread_output_is_cut_to_its_last_lines() {
        let long: Vec<String> = (0..250).map(|i| i.to_string()).collect();
        let r = ran_of(&json!({"command": "x", "exit": 1, "items": [], "ran_at": "", "unparsed": long.join("\n")}))
            .expect("in the test");
        assert_eq!(r.unparsed.lines().count(), MOST_LINES);
        assert!(r.unparsed.starts_with("50\n"));
    }

    #[test]
    fn the_last_run_is_asked_once_per_folder_and_a_run_pulses_until_it_ends() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let s2 = sent.clone();
        let send: Send = Rc::new(move |v| s2.borrow_mut().push(v));
        let state = json!({"type": "state", "folder": "/w"});
        take(ui, &state, &send);
        take(ui, &state, &send);
        run(ui, &send);
        let kinds: Vec<String> = sent.borrow().iter().map(|v| v["type"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(kinds, ["problems_get", "problems_run"]);
        take(ui, &json!({"type": "problems_running", "running": true}), &send);
        assert!(kept(ui).running.get_untracked() && kept(ui).dim.get_untracked());
        run(ui, &send);
        assert_eq!(sent.borrow().len(), 2, "no second run while one runs");
        let done = json!({"type": "problems", "source": "check", "items": [], "command": "x", "exit": 0,
            "ran_at": "2026-11-02T10:00:00Z"});
        take(ui, &done, &send);
        assert!(!kept(ui).running.get_untracked() && !kept(ui).dim.get_untracked());
        assert_eq!(kept(ui).ran.get_untracked().map(|r| status_text(&r)).as_deref(), Some("No problems"));
    }
}
