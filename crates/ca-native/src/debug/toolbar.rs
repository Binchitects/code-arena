//! The debug toolbar, as VS Code's: while a session runs, Continue (or Pause while the program runs), Step Over,
//! Step Into, Step Out, Restart and Stop (Disconnect for a session that attached), with their keys F5, F6, F10, F11,
//! Shift+F11, Ctrl+Shift+F5 and Shift+F5. Where it is drawn is `debug.toolBarLocation`'s: `floating` (the default)
//! over the window at the top, dragged across by its gripper; `docked` in the Run and Debug view's head (`bar`);
//! `hidden` nowhere (the keys still work). `commandCenter` is drawn floating. A step is asked of the thread chosen in
//! the Call Stack, else of the one that stopped. What every part has (`register`, `take`) is said in `ext.rs`.

use floem::event::{Event, EventListener};
use floem::reactive::{Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::CursorStyle;
use floem::views::{Decorators, container, h_stack, label};
use floem::{AnyView, IntoView, View};
use serde_json::{Value, json};

use crate::commands::{add, command};
use crate::debug::session::{self, ENDED, STOPPED};
use crate::icons::icon;
use crate::layers::{self, Place};
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;

pub const CONTINUE: &str = "workbench.action.debug.continue";
pub const PAUSE: &str = "workbench.action.debug.pause";
pub const STEP_OVER: &str = "workbench.action.debug.stepOver";
pub const STEP_INTO: &str = "workbench.action.debug.stepInto";
pub const STEP_OUT: &str = "workbench.action.debug.stepOut";

/// The title bar's height: the floating toolbar sits just under it.
const UNDER_TITLE: f64 = 35.0;
/// A button's square, and the gripper's width.
const BUTTON: f64 = crate::widgets::look::H_MD;
const GRIPPER: f64 = 16.0;

/// What the toolbar shows of the session in focus.
#[derive(Clone, Debug, PartialEq)]
pub struct Now {
    pub id: String,
    pub state: String,
    pub attach: bool,
}

/// One button: its command, codicon, words and whether it may be pressed now.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub command: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub enabled: bool,
}

/// The buttons for a session in the state given, in VS Code's order.
pub fn buttons(state: &str, attach: bool) -> Vec<Button> {
    let stopped = state == STOPPED;
    let b = |command, icon, title, enabled| Button { command, icon, title, enabled };
    vec![
        if stopped {
            b(CONTINUE, "debug-continue", "Continue (F5)", true)
        } else {
            b(PAUSE, "debug-pause", "Pause (F6)", state == session::RUNNING)
        },
        b(STEP_OVER, "debug-step-over", "Step Over (F10)", stopped),
        b(STEP_INTO, "debug-step-into", "Step Into (F11)", stopped),
        b(STEP_OUT, "debug-step-out", "Step Out (Shift+F11)", stopped),
        b(session::RESTART, "debug-restart", "Restart (Ctrl+Shift+F5)", true),
        if attach {
            b(session::STOP, "debug-disconnect", "Disconnect (Shift+F5)", true)
        } else {
            b(session::STOP, "debug-stop", "Stop (Shift+F5)", true)
        },
    ]
}

/// The session the toolbar is of, followed: the one in focus, else the last that has not ended.
pub fn now(ui: Ui) -> Memo<Option<Now>> {
    let d = session::state(ui);
    create_memo(move |_| {
        let focused = d.focused.get();
        d.sessions.with(|all| {
            let live = |s: &&session::Session| s.state.get() != ENDED;
            let s = focused
                .and_then(|id| all.iter().find(|s| s.id == id).filter(live))
                .or_else(|| all.iter().rev().find(live))?;
            Some(Now { id: s.id.clone(), state: s.state.get(), attach: s.configuration["request"] == "attach" })
        })
    })
}

/// The thread a step is asked of: the one chosen in the Call Stack, else the one that stopped.
fn thread_of(ui: Ui, s: &session::Session) -> Option<i64> {
    crate::run_debug::chosen_thread(ui, &s.id)
        .or_else(|| s.stopped.with_untracked(|b| b.as_ref().and_then(|b| b["threadId"].as_i64())))
        .or_else(|| s.threads.with_untracked(|t| t.first().and_then(|t| t["threadId"].as_i64())))
}

/// A request that moves the stopped program on, of the session in focus.
fn resume(ui: Ui, send: &Send, what: &str) {
    let Some(s) = session::focused(ui) else { return };
    if s.state.get_untracked() != STOPPED {
        return;
    }
    let Some(thread) = thread_of(ui, &s) else { return };
    let mut args = json!({"threadId": thread});
    if what != "continue" && s.capabilities.with_untracked(|c| c["supportsSteppingGranularity"] == true) {
        args["granularity"] = json!("statement");
    }
    let what = what.to_string();
    let before = s.stopped.get_untracked();
    session::request(ui, send, &s.id.clone(), &what.clone(), args, move |ui, _, r| {
        if r["success"] == true {
            // Adapters need not send `continued` for the client's own request: the stop is let go here, so the
            // editor's stopped line and inline values go with it (not a stop that came in before the reply).
            if s.stopped.with_untracked(|now| now.is_some() && *now == before) {
                s.stopped.set(None);
            }
            crate::run_debug::resumed(ui, &s.id);
        } else if let Some(why) = r["message"].as_str() {
            crate::widgets::toast::error_of(&format!("{what}: {why}")).source("Debug").show_in(ui);
        }
    });
}

/// Pause: the thread chosen, else the first the adapter lists.
fn pause(ui: Ui, send: &Send) {
    let Some(s) = session::focused(ui) else { return };
    if s.state.get_untracked() == STOPPED || s.ended() {
        return;
    }
    match thread_of(ui, &s) {
        Some(thread) => session::request(ui, send, &s.id, "pause", json!({"threadId": thread}), |_, _, _| {}),
        None => {
            let id = s.id.clone();
            session::request(ui, send, &s.id, "threads", json!({}), move |ui, send, r| {
                let first = r["body"]["threads"].as_array().and_then(|t| t.first()).and_then(|t| t["id"].as_i64());
                if let Some(thread) = first {
                    session::request(ui, send, &id, "pause", json!({"threadId": thread}), |_, _, _| {});
                }
            });
        }
    }
}

fn stopped(ui: Ui) -> bool {
    session::focused(ui).is_some_and(|s| s.state.get_untracked() == STOPPED)
}

fn running(ui: Ui) -> bool {
    session::focused(ui).is_some_and(|s| s.state.get_untracked() == session::RUNNING)
}

/// What it adds to the window's registries, once at start: the stepping commands and the floating toolbar.
pub fn register(_ui: Ui, _send: &Send) {
    add(command(CONTINUE, "Debug", "Continue", |ui, send| resume(ui, send, "continue")).enabled(stopped));
    add(command(PAUSE, "Debug", "Pause", pause).enabled(running));
    add(command(STEP_OVER, "Debug", "Step Over", |ui, send| resume(ui, send, "next")).enabled(stopped));
    add(command(STEP_INTO, "Debug", "Step Into", |ui, send| resume(ui, send, "stepIn")).enabled(stopped));
    add(command(STEP_OUT, "Debug", "Step Out", |ui, send| resume(ui, send, "stepOut")).enabled(stopped));
    let run = crate::menus::Menu::TitleBar(crate::menus::RUN);
    for (n, id) in [CONTINUE, STEP_OVER, STEP_INTO, STEP_OUT].into_iter().enumerate() {
        crate::menus::add(run, crate::menus::item(id).group("2_step").order(n as i32 + 1));
    }
    layers::add(Place::Over, "debug.toolbar", 15, |ui, send| floating(ui, send).into_any());
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

/// Where `debug.toolBarLocation` puts the toolbar now, followed.
pub fn location(ui: Ui) -> String {
    let at = crate::settings::setting(ui, "debug.toolBarLocation", None);
    match at.as_str() {
        Some("docked") => "docked".into(),
        Some("hidden") => "hidden".into(),
        _ => "floating".into(),
    }
}

/// The toolbar's buttons in a row, of the session `now` says (for the floating toolbar and the docked one).
pub fn bar(ui: Ui, send: Send, now: Memo<Option<Now>>) -> impl IntoView {
    let t = ui.colors;
    let slot = move |at: usize| {
        let send = send.clone();
        let of = move || now.with(|n| n.as_ref().map(|n| buttons(&n.state, n.attach)[at].clone()));
        // Two buttons share the first place (Continue and Pause) and the last (Stop and Disconnect): each slot
        // draws the icon of the one there now.
        // Keyed by the icon alone: the slot is drawn again only when its icon changes.
        let name = create_memo(move |_| of().map(|b| b.icon).unwrap_or("debug-pause"));
        let glyph = floem::views::dyn_container(move || name.get(), move |name| icon(name, 16.0).into_any());
        let tip = move || label(move || of().map(|b| b.title).unwrap_or(""));
        tooltip(
            container(glyph)
                .on_click_stop(move |_| {
                    if let Some(b) = of().filter(|b| b.enabled) {
                        crate::commands::run(ui, &send, b.command);
                    }
                })
                .style(move |s| {
                    let c = t.get();
                    let b = of();
                    let enabled = b.as_ref().is_some_and(|b| b.enabled);
                    let colour = match b.map(|b| b.command) {
                        Some(session::RESTART) => c.debug_restart,
                        Some(session::STOP) => c.debug_stop,
                        _ => c.debug_step,
                    };
                    s.width(BUTTON)
                        .height(BUTTON)
                        .items_center()
                        .justify_center()
                        .border_radius(crate::widgets::look::R_MD)
                        .color(if enabled { colour } else { crate::widgets::mix(colour, c.debug_toolbar_bg, 0.6) })
                        .apply_if(enabled, |s| s.cursor(CursorStyle::Pointer).hover(|s| s.background(c.toolbar_hover)))
                }),
            tip,
        )
    };
    h_stack((slot(0), slot(1), slot(2), slot(3), slot(4), slot(5))).style(|s| s.items_center().gap(2.0))
}

/// The floating toolbar: under the title bar, at the middle unless dragged, while a session runs.
fn floating(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let now = now(ui);
    let shown = create_memo(move |_| now.with(Option::is_some) && location(ui) == "floating");
    let moved: RwSignal<f64> = ui.scope.create_rw_signal(0.0);
    let down: RwSignal<Option<(f64, f64)>> = ui.scope.create_rw_signal(None);
    let gripper = icon("gripper", 16.0);
    let grip_id = gripper.id();
    let window_x = move |p: floem::kurbo::Point| grip_id.layout_rect().origin().x + p.x;
    let grip = gripper
        .on_event_stop(EventListener::PointerDown, move |e| {
            if let Event::PointerDown(p) = e {
                down.set(Some((window_x(p.pos), moved.get_untracked())));
                grip_id.request_active();
            }
        })
        .on_event_stop(EventListener::PointerMove, move |e| {
            if let (Event::PointerMove(p), Some((from, start))) = (e, down.get_untracked()) {
                moved.set(start + window_x(p.pos) - from);
            }
        })
        .on_event_stop(EventListener::PointerUp, move |_| down.set(None))
        .style(move |s| s.width(GRIPPER).color(t.get().icon).cursor(CursorStyle::Pointer));
    let width = GRIPPER + 6.0 * BUTTON + 5.0 * 2.0 + 2.0 * 6.0;
    h_stack((grip, bar(ui, send, now)))
        .style(move |s| {
            let c = t.get();
            let window = crate::widgets::window_size(ui, None).width;
            let left = ((window - width) / 2.0 + moved.get()).clamp(0.0, (window - width).max(0.0));
            s.absolute()
                .inset_top(UNDER_TITLE)
                .inset_left(left)
                .width(width)
                .height(BUTTON + 6.0)
                .padding_horiz(6.0)
                .gap(2.0)
                .items_center()
                .border_radius(crate::widgets::look::R_LG)
                .background(c.debug_toolbar_bg)
                .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Menu))
                .z_index(90)
                .apply_if(!shown.get(), |s| s.hide())
        })
        .into_any()
}

/// The same toolbar for the Run and Debug view's head, shown while it is docked and a session runs.
pub fn docked(ui: Ui, send: Send) -> AnyView {
    let now = now(ui);
    let shown = create_memo(move |_| now.with(Option::is_some) && location(ui) == "docked");
    bar(ui, send, now).style(move |s| s.apply_if(!shown.get(), |s| s.hide())).into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_follow_the_state_and_the_request() {
        let ids = |state, attach| buttons(state, attach).iter().map(|b| (b.command, b.enabled)).collect::<Vec<_>>();
        assert_eq!(
            ids(STOPPED, false),
            [
                (CONTINUE, true),
                (STEP_OVER, true),
                (STEP_INTO, true),
                (STEP_OUT, true),
                (session::RESTART, true),
                (session::STOP, true)
            ]
        );
        let running = ids(session::RUNNING, false);
        assert_eq!(running[0], (PAUSE, true));
        assert!(running[1..4].iter().all(|(_, on)| !on));
        assert_eq!(ids(session::STARTING, false)[0], (PAUSE, false));
        assert_eq!(buttons(STOPPED, true)[5].icon, "debug-disconnect");
        assert_eq!(buttons(STOPPED, false)[5].title, "Stop (Shift+F5)");
    }

    #[test]
    fn a_step_the_adapter_took_lets_go_of_the_stop_though_no_continued_event_comes() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let seen = sent.clone();
        let send: Send = Rc::new(move |v| seen.borrow_mut().push(v));
        let me = session::client(ui);
        let take = |m: Value| session::take(ui, &m, &send);
        take(json!({"type": "debug_started", "client": me, "id": "s1", "name": "App", "kind": "debugpy",
            "configuration": {"request": "launch"}}));
        take(json!({"type": "debug_state", "id": "s1", "state": STOPPED}));
        take(json!({"type": "dap_msg", "id": "s1",
            "msg": {"type": "event", "event": "stopped", "body": {"reason": "breakpoint", "threadId": 1}}}));
        let s = session::focused(ui).expect("focused");
        assert!(s.stopped.with_untracked(Option::is_some));
        resume(ui, &send, "next");
        let asked = sent.borrow().iter().rev().find(|m| m["msg"]["command"] == "next").cloned().expect("next");
        assert_eq!(asked["msg"]["arguments"]["threadId"], 1);
        take(json!({"type": "dap_msg", "client": me, "id": "s1",
            "msg": {"type": "response", "request_seq": asked["msg"]["seq"], "success": true, "body": {}}}));
        assert!(s.stopped.with_untracked(Option::is_none), "the stopped line goes");
    }
}
