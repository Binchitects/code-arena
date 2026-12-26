//! What the agent tells the person while they look elsewhere: it waits for them (a call to allow), it is ready (the
//! turn ended), or the turn failed. While the window is not in front or the Agent view is not on screen, each is a
//! bubble in the window's corner ("Code Arena tells you", four at most), answered there: Allow, Always or Deny; a
//! reply sent at once. Ready and failed go by themselves after 20 seconds; a click on a bubble's title shows the Agent
//! view. While the window is hidden (minimized), and once Desktop Notifications is on in the Manage menu, the desktop
//! says it too (`notify-send`, `osascript`, PowerShell), and the window asks for the person's attention whenever a
//! bubble comes while it is not in front.
//!
//! The session is told whether the person is at the window (`in_front{front}`: it is in front and was used in the last
//! two minutes), at its start and when that changes, for the notices it may push to them elsewhere.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_stack, empty, h_stack, label, text_input, v_stack};
use floem::{AnyView, IntoView, Urgency, View as _, ViewId, WindowIdExt};
use serde_json::{Value, json};

use crate::icons::icon;
use crate::layers::{self, Place};
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::{bold, button};

/// The Manage menu's Desktop Notifications: turned on, or off.
pub const TOGGLE_DESKTOP: &str = "codeArena.toggleDesktopNotifications";

/// The bubbles in the corner at most, the newest kept.
const MOST: usize = 4;
/// How long a bubble that asks nothing stays.
const QUIET: Duration = Duration::from_secs(20);
const WIDTH: f64 = 320.0;
/// What a desktop notification says at most, in characters.
#[cfg(test)]
const DESKTOP_MOST: usize = ca_core::desktop::MOST;

/// What a bubble is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// A call waits for a yes: its number, as the session's `ask` says it.
    Waiting {
        call: u64,
    },
    /// The agent asks the person something: its number, of the same count as the calls'.
    Asks {
        id: u64,
    },
    Ready,
    Failed,
}

/// A bubble: what it is about, what it says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: u64,
    pub what: What,
    pub title: String,
    pub detail: String,
}

/// Where the ids of virtual machines' sign-ins begin among the waiting bubbles' (far past any call's).
const VM_LOGIN: u64 = 1 << 48;
/// Where those of a watch's question before a push begin (`/pr watch`), which waits on beside the turns.
const WATCH: u64 = 1 << 49;

/// What a message from the session tells the person, when it tells them anything: a call to allow, the turn ended
/// (a turn the person stopped tells them nothing).
pub fn said(m: &Value) -> Option<(What, String, String)> {
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    match m["type"].as_str().unwrap_or("") {
        "ask" => Some((
            What::Waiting { call: m["id"].as_u64().unwrap_or(0) },
            format!("Waiting for you: {}", s("tool")),
            s("subject"),
        )),
        "question" => {
            let all = m["questions"].as_array().map_or(&[][..], Vec::as_slice);
            let first = all.first().and_then(|q| q["question"].as_str()).unwrap_or("").to_string();
            let more = if all.len() > 1 { format!(" (and {} more)", all.len() - 1) } else { String::new() };
            Some((
                What::Asks { id: m["id"].as_u64().unwrap_or(0) },
                "Waiting for you: the agent asks".into(),
                first + &more,
            ))
        }
        // A virtual machine's sign-in (`vm_login.rs`), told apart from the calls by its own range of ids.
        "vm_login" => Some((
            What::Waiting { call: VM_LOGIN + m["id"].as_u64().unwrap_or(0) },
            format!("Waiting for you: sign in to {}", s("vm")),
            format!("The agent's tools need the guest's user and password ({}).", s("hypervisor")),
        )),
        "pr_watch" if m["state"] == "question" => Some((
            What::Asks { id: WATCH + m["id"].as_u64().unwrap_or(0) },
            "Waiting for you: a fix is to be pushed".into(),
            m["proposal"]["asks"].as_str().unwrap_or("Push the fix?").to_string(),
        )),
        "turn_end" if m["ok"] == true => Some((
            What::Ready,
            "Ready: the agent finished".into(),
            "Its answer is in the chat; reply here, or open it.".into(),
        )),
        "turn_end" if m["stopped"] == true => None,
        "turn_end" => {
            let error = s("error");
            Some((
                What::Failed,
                "The turn failed".into(),
                if error.is_empty() { "The turn failed.".into() } else { error },
            ))
        }
        _ => None,
    }
}

/// The number of the question that this message says is over, here or on another face; none: it ends none. A watch's
/// may ask again.
pub fn closes(m: &Value) -> Option<u64> {
    let id = m["id"].as_u64().unwrap_or(0);
    match m["type"].as_str().unwrap_or("") {
        "answered" | "question_closed" => Some(id),
        "vm_login_done" => Some(VM_LOGIN + id),
        "pr_watch" if m["state"] != "question" => Some(WATCH + id),
        _ => None,
    }
}

/// Whether a question of that number goes with the turn it was asked in: a watch's is no turn's.
pub fn of_a_turn(n: Option<u64>) -> bool {
    n.is_some_and(|n| n < WATCH)
}

impl What {
    /// The number of what waits for the person's word (none: it only tells).
    fn waits(&self) -> Option<u64> {
        match self {
            What::Waiting { call: n } | What::Asks { id: n } => Some(*n),
            What::Ready | What::Failed => None,
        }
    }
}

/// A bubble put in the corner: in the place of one about the same call, the oldest gone past four.
pub fn put(list: &mut Vec<Notice>, n: Notice) {
    list.retain(|x| x.what.waits().is_none() || x.what.waits() != n.what.waits());
    list.push(n);
    let over = list.len().saturating_sub(MOST);
    list.drain(..over);
}

/// Whether the person sees the chat now: the window in front, the Agent view on screen. The thread says it then.
pub fn looking(window_focused: bool, agent_shown: bool) -> bool {
    window_focused && agent_shown
}

/// The program that says a notification on this desktop, and its arguments (`ca_core::desktop`, which the terminal's
/// chat uses too).
pub use ca_core::desktop::command as desktop_command;

/// The corner's bubbles and what they need to know.
#[derive(Clone, Copy)]
pub struct Notices {
    list: RwSignal<Vec<Notice>>,
    /// The calls answered (here, in the thread, on another face) or gone with their turn: never asked of again.
    done: RwSignal<HashSet<u64>>,
    /// Whether the window is in front; taken to be until it says otherwise.
    focused: RwSignal<bool>,
    /// The window's attention asked for, to be given back when it comes to the front.
    attention: RwSignal<bool>,
    /// A view of the window's, which knows the window.
    watcher: RwSignal<Option<ViewId>>,
    /// The bubbles a reply is being written in (its field has the keys, or words): they wait while it is.
    kept: RwSignal<HashSet<u64>>,
    next: RwSignal<u64>,
    /// Whether the session was last told that the person is at the window, and when they last used it.
    at_it: RwSignal<bool>,
    used: RwSignal<Instant>,
    /// A look at whether they still use it is due.
    look_due: RwSignal<bool>,
}

impl crate::ext::State for Notices {
    fn new(ui: Ui) -> Self {
        Notices {
            list: ui.scope.create_rw_signal(Vec::new()),
            done: ui.scope.create_rw_signal(HashSet::new()),
            focused: ui.scope.create_rw_signal(true),
            attention: ui.scope.create_rw_signal(false),
            watcher: ui.scope.create_rw_signal(None),
            kept: ui.scope.create_rw_signal(HashSet::new()),
            next: ui.scope.create_rw_signal(1),
            at_it: ui.scope.create_rw_signal(false),
            used: ui.scope.create_rw_signal(Instant::now()),
            look_due: ui.scope.create_rw_signal(false),
        }
    }
}

/// The bubbles in the corner now (for the tests).
#[cfg(test)]
fn bubbles(ui: Ui) -> Vec<Notice> {
    ui.state::<Notices>().list.get_untracked()
}

/// A bubble gone, if it is there.
pub fn drop_notice(ui: Ui, id: u64) {
    let s = ui.state::<Notices>();
    if s.list.with_untracked(|l| l.iter().any(|n| n.id == id)) {
        s.list.update(|l| l.retain(|n| n.id != id));
    }
    keep(ui, id, false);
}

/// A bubble's reply being written in it, or not.
fn keep(ui: Ui, id: u64, kept: bool) {
    let s = ui.state::<Notices>();
    if s.kept.with_untracked(|k| k.contains(&id)) != kept {
        s.kept.update(|k| {
            if kept {
                k.insert(id);
            } else {
                k.remove(&id);
            }
        });
    }
}

/// A quiet bubble's time up: it goes, unless a reply is being written in it, when it waits as long again.
fn fade(ui: Ui, id: u64) {
    let s = ui.state::<Notices>();
    if !s.list.with_untracked(|l| l.iter().any(|n| n.id == id)) {
        keep(ui, id, false);
    } else if s.kept.with_untracked(|k| k.contains(&id)) {
        floem::action::exec_after(QUIET, move |_| fade(ui, id));
    } else {
        drop_notice(ui, id);
    }
}

/// A call answered: never asked of again, its bubble gone.
fn answered(ui: Ui, call: u64) {
    let s = ui.state::<Notices>();
    if s.done.with_untracked(|d| !d.contains(&call)) {
        s.done.update(|d| {
            d.insert(call);
        });
    }
    let of = |n: &Notice| n.what.waits() == Some(call);
    if s.list.with_untracked(|l| l.iter().any(of)) {
        s.list.update(|l| l.retain(|n| !of(n)));
    }
}

/// How long the window in front is not used before the person seems away from it.
const IDLE: Duration = Duration::from_secs(120);

/// The session told whether the person is at the window, when that is another answer than the last.
fn seat(ui: Ui, send: &Send, at_it: bool) {
    let s = ui.state::<Notices>();
    if s.at_it.get_untracked() != at_it {
        s.at_it.set(at_it);
        send(json!({"type": "in_front", "front": at_it}));
    }
}

/// The person used the window (a key, the pointer), or it came to the front: they are at it, until it goes behind or
/// is not used for a while. Called as often as the pointer moves: it keeps the time, and no more once that was said.
pub fn used(ui: Ui, send: &Send) {
    let s = ui.state::<Notices>();
    s.used.set(Instant::now());
    if s.at_it.get_untracked() {
        return;
    }
    seat(ui, send, true);
    if !s.look_due.get_untracked() {
        s.look_due.set(true);
        look_after(ui, send.clone(), IDLE);
    }
}

fn look_after(ui: Ui, send: Send, after: Duration) {
    floem::action::exec_after(after, move |_| {
        let s = ui.state::<Notices>();
        let idle = s.used.get_untracked().elapsed();
        if s.at_it.get_untracked() && idle < IDLE {
            return look_after(ui, send, IDLE - idle);
        }
        s.look_due.set(false);
        seat(ui, &send, false);
    });
}

/// The window, or one of its views' own, went behind.
pub fn behind(ui: Ui, send: &Send) {
    seat(ui, send, false);
}

/// Said to the person, unless they look at the chat.
fn tell(ui: Ui, what: What, title: String, detail: String) {
    let s = ui.state::<Notices>();
    if looking(s.focused.get_untracked(), ui.view_shown(View::Agent)) {
        return;
    }
    if let Some(call) = what.waits()
        && s.done.with_untracked(|d| d.contains(&call))
    {
        return;
    }
    let id = s.next.get_untracked();
    s.next.set(id + 1);
    let quiet = what.waits().is_none();
    s.list.update(|l| put(l, Notice { id, what, title: title.clone(), detail: detail.clone() }));
    if quiet {
        floem::action::exec_after(QUIET, move |_| fade(ui, id));
    }
    tell_desktop(ui, &title, &detail);
}

/// The window's attention asked for while it is not in front, and the desktop told while it is hidden and the
/// person has Desktop Notifications on.
fn tell_desktop(ui: Ui, title: &str, detail: &str) {
    let on = crate::settings::now(ui, "codeArena.desktopNotifications", None) == true;
    attention(ui, title, detail, |hidden, _| on && hidden);
}

/// Somebody waits for the person's answer and nothing else tells them (a phone that asks to be let in): the window's
/// attention asked for, and the desktop told, whatever Desktop Notifications say, unless the window is in front.
pub fn call(ui: Ui, title: &str, detail: &str) {
    attention(ui, title, detail, |hidden, in_front| hidden || !in_front);
}

/// The window's attention asked for while it is not in front, and the desktop told when `desktop` says so of a window
/// that is hidden, and that is in front.
fn attention(ui: Ui, title: &str, detail: &str, desktop: impl Fn(bool, bool) -> bool) {
    let s = ui.state::<Notices>();
    let Some(window) = s.watcher.get_untracked().and_then(|v| v.window_id()) else { return };
    if !s.focused.get_untracked() {
        window.request_attention(Urgency::Informational);
        if !s.attention.get_untracked() {
            s.attention.set(true);
        }
    }
    if !desktop(window.is_minimized() || !window.is_visible(), s.focused.get_untracked()) {
        return;
    }
    if let Some((program, args)) = desktop_command(std::env::consts::OS, title, detail) {
        std::thread::spawn(move || {
            let _ = std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }
}

/// The chat shown, and its bubble gone.
fn open_chat(ui: Ui, id: u64) {
    drop_notice(ui, id);
    ui.reveal(View::Agent);
    crate::chat_bridge::focus(ui);
}

/// A bubble drawn: its icon, title and detail (a click shows the chat), a cross; then Allow, Always, Deny for a call,
/// a reply for a finished turn.
fn bubble(ui: Ui, send: Send, n: Notice) -> impl IntoView {
    let t = ui.colors;
    let id = n.id;
    let mark = match n.what {
        What::Waiting { .. } => "shield",
        What::Asks { .. } => "question",
        What::Ready => "pass",
        What::Failed => "error",
    };
    let what = n.what.clone();
    let (title, detail) = (n.title.clone(), n.detail.clone());
    let no_detail = detail.is_empty();
    let head = h_stack((
        icon(mark, 16.0).style(move |s| {
            let c = t.get();
            let colour = match what {
                What::Waiting { .. } | What::Asks { .. } => c.notify_warning,
                What::Ready => c.ok,
                What::Failed => c.notify_error,
            };
            s.margin_top(2.0).flex_shrink(0.0_f32).color(colour)
        }),
        v_stack((
            label(move || title.clone()).style(|s| bold(s).text_overflow(TextOverflow::Wrap)),
            label(move || detail.clone()).style(move |s| {
                s.font_size(12.0)
                    .color(t.get().desc)
                    .text_overflow(TextOverflow::Wrap)
                    .apply_if(no_detail, |s| s.hide())
            }),
        ))
        .on_click_stop(move |_| open_chat(ui, id))
        .style(|s| {
            s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).gap(2.0).margin_left(8.0).cursor(CursorStyle::Pointer)
        }),
        container(icon("close", 16.0)).on_click_stop(move |_| drop_notice(ui, id)).style(move |s| {
            let c = t.get();
            s.width(crate::widgets::look::H_MD)
                .height(crate::widgets::look::H_MD)
                .margin_left(4.0)
                .flex_shrink(0.0_f32)
                .items_center()
                .justify_center()
                .border_radius(crate::widgets::look::R_MD)
                .cursor(CursorStyle::Pointer)
                .color(c.icon)
                .hover(|s| s.background(c.toolbar_hover))
        }),
    ))
    .style(|s| s.width_full().items_start());
    let foot = match n.what {
        What::Waiting { call } => {
            let reply = move |a: &'static str| {
                let send = send.clone();
                move || {
                    answered(ui, call);
                    send(json!({"type": "answer", "id": call, "answer": a}));
                }
            };
            h_stack((
                button(t, "Allow", true, reply("yes")),
                button(t, "Always", false, reply("always")),
                button(t, "Deny", false, reply("no")),
            ))
            .style(|s| s.gap(6.0).margin_top(8.0))
            .into_any()
        }
        What::Ready => {
            let text = floem::reactive::create_rw_signal(String::new());
            let go = {
                let send = send.clone();
                move || {
                    let said = text.get_untracked().trim().to_string();
                    if !said.is_empty() {
                        drop_notice(ui, id);
                        crate::chat_bridge::ask_now(ui, &send, &said);
                    }
                }
            };
            let enter = go.clone();
            let input = text_input(text)
                .placeholder("Reply…")
                .on_event(EventListener::KeyDown, move |e| {
                    if let Event::KeyDown(k) = e {
                        match &k.key.logical_key {
                            Key::Named(NamedKey::Enter) => enter(),
                            Key::Named(NamedKey::Escape) => drop_notice(ui, id),
                            _ => {}
                        }
                    }
                    // The reply's keys are its own, none the workbench's.
                    EventPropagation::Stop
                })
                .on_event_cont(EventListener::FocusGained, move |_| keep(ui, id, true))
                .on_event_cont(EventListener::FocusLost, move |_| {
                    keep(ui, id, !text.with_untracked(|t| t.trim().is_empty()))
                })
                .style(move |s| {
                    let c = t.get();
                    let s = s
                        .flex_grow(1.0_f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .height(crate::widgets::look::H_LG)
                        .padding_horiz(6.0)
                        .font_size(13.0)
                        .border(1.0)
                        .border_radius(crate::widgets::look::R_MD)
                        .border_color(c.input_border)
                        .background(c.input_bg)
                        .color(c.input_fg)
                        .cursor_color(floem::peniko::Brush::Solid(c.cursor));
                    crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
                });
            h_stack((input, button(t, "Send", true, go)))
                .style(|s| s.gap(6.0).items_center().margin_top(8.0))
                .into_any()
        }
        // Its options are in the thread's card, with what each means.
        What::Asks { .. } => {
            h_stack((button(t, "Answer", true, move || open_chat(ui, id)),)).style(|s| s.margin_top(8.0)).into_any()
        }
        What::Failed => empty().style(|s| s.hide()).into_any(),
    };
    v_stack((head, foot)).style(move |s| {
        let c = t.get();
        s.width_full()
            .margin_top(8.0)
            .padding(10.0)
            .font_size(13.0)
            .color(c.notify_fg)
            .border(1.0)
            .border_color(c.notify_outline)
            .border_radius(crate::widgets::look::R_LG)
            .background(c.notify_bg)
            .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Menu))
    })
}

/// The corner: the bubbles, newest last; it takes no room while there are none.
fn corner(ui: Ui, send: Send) -> AnyView {
    let s = ui.state::<Notices>();
    let none = ui.scope.create_memo(move |_| s.list.with(Vec::is_empty));
    dyn_stack(move || s.list.get(), |n: &Notice| n.id, move |n| bubble(ui, send.clone(), n))
        .style(move |st| {
            st.flex_col()
                .absolute()
                .inset_right(8.0)
                .inset_bottom(30.0)
                .width(WIDTH)
                .max_width((ui.window.get().0 - 16.0).max(100.0))
                .apply_if(none.get(), |st| st.hide())
        })
        .into_any()
}

/// A view that takes no room and is never hidden: it hears the window come to the front and go behind, and knows
/// the window.
fn watcher(ui: Ui, send: Send) -> AnyView {
    let s = ui.state::<Notices>();
    // In front until it says otherwise.
    used(ui, &send);
    let (came, went) = (send.clone(), send);
    let v = empty();
    let vid = v.id();
    s.watcher.set(Some(vid));
    v.on_event_cont(EventListener::WindowGotFocus, move |_| {
        used(ui, &came);
        if !s.focused.get_untracked() {
            s.focused.set(true);
        }
        if s.attention.get_untracked() {
            s.attention.set(false);
            if let Some(w) = vid.window_id() {
                w.request_attention(Urgency::Default);
            }
        }
    })
    .on_event_cont(EventListener::WindowLostFocus, move |_| {
        behind(ui, &went);
        if s.focused.get_untracked() {
            s.focused.set(false);
        }
    })
    .style(|s| s.absolute().width(0.0).height(0.0))
    .into_any()
}

/// What it adds to the window's registries, once at start: the corner over the window (above the toasts, so a call
/// to allow is never under one), what hears the window's focus, and the Manage menu's Desktop Notifications.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::menus::{Menu, item};
    layers::add(Place::Over, "notify.watch", 0, watcher);
    layers::add(Place::Over, "notify.bubbles", 55, corner);
    add(command(TOGGLE_DESKTOP, "Code Arena", "Toggle Desktop Notifications", |ui, send| {
        let on = crate::settings::now(ui, "codeArena.desktopNotifications", None) == true;
        send(json!({"type": "set_setting", "key": "codeArena.desktopNotifications", "value": !on}));
    }));
    crate::menus::add(
        Menu::Manage,
        item(TOGGLE_DESKTOP)
            .title("Desktop Notifications")
            .group("6_notifications")
            .checked(|ui| crate::settings::now(ui, "codeArena.desktopNotifications", None) == true),
    );
}

/// The session's messages that tell the person something (a call to allow, the turn's end), and those that answer
/// a call, taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        // A session's first word, or one of another driver's (a host's link made again): it is told where they are.
        "state" => send(json!({"type": "in_front", "front": ui.state::<Notices>().at_it.get_untracked()})),
        "answered" | "question_closed" | "vm_login_done" => answered(ui, closes(m).unwrap_or(0)),
        // The question was answered, here or on another face, or the watch has ended. It may ask again.
        "pr_watch" if m["state"] != "question" => {
            let gone = closes(m);
            let s = ui.state::<Notices>();
            if s.list.with_untracked(|l| l.iter().any(|n| n.what.waits() == gone)) {
                s.list.update(|l| l.retain(|n| n.what.waits() != gone));
            }
        }
        // The turn that made the fix ended a moment ago: the question is told of in place of its end, not beside it.
        "pr_watch" => {
            let s = ui.state::<Notices>();
            let ended = |n: &Notice| n.what == What::Ready && !s.kept.with_untracked(|k| k.contains(&n.id));
            if s.list.with_untracked(|l| l.iter().any(ended)) {
                s.list.update(|l| l.retain(|n| !ended(n)));
            }
        }
        "turn_end" => {
            // The calls not answered are no longer asked (the thread says so): their bubbles go. A watch's question
            // is no turn's.
            let waiting: Vec<u64> = ui
                .state::<Notices>()
                .list
                .with_untracked(|l| l.iter().filter_map(|n| n.what.waits()).filter(|n| of_a_turn(Some(*n))).collect());
            for call in waiting {
                answered(ui, call);
            }
        }
        _ => {}
    }
    if let Some((what, title, detail)) = said(m) {
        tell(ui, what, title, detail);
    }
    false
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn notice(id: u64, what: What) -> Notice {
        Notice { id, what, title: String::new(), detail: String::new() }
    }

    #[test]
    fn what_the_session_says_is_told_as_vs_code_words_say_it() {
        let ask = said(&json!({"type": "ask", "id": 7, "tool": "run_shell", "subject": "ls"})).expect("said");
        assert_eq!(ask, (What::Waiting { call: 7 }, "Waiting for you: run_shell".into(), "ls".into()));
        assert_eq!(said(&json!({"type": "turn_end", "ok": true})).expect("said").1, "Ready: the agent finished");
        let failed = said(&json!({"type": "turn_end", "ok": false, "error": "no model"})).expect("said");
        assert_eq!((failed.0, failed.2.as_str()), (What::Failed, "no model"));
        assert_eq!(said(&json!({"type": "turn_end", "ok": false})).expect("said").2, "The turn failed.");
        assert!(
            said(&json!({"type": "turn_end", "ok": false, "stopped": true})).is_none(),
            "a stop is the person's own"
        );
        assert!(said(&json!({"type": "text", "text": "hi"})).is_none());
    }

    #[test]
    fn four_bubbles_at_most_and_one_per_call() {
        let mut l = Vec::new();
        for id in 1..=5 {
            put(&mut l, notice(id, What::Ready));
        }
        assert_eq!(l.iter().map(|n| n.id).collect::<Vec<_>>(), [2, 3, 4, 5]);
        put(&mut l, notice(6, What::Waiting { call: 9 }));
        put(&mut l, notice(7, What::Waiting { call: 9 }));
        assert_eq!(l.iter().map(|n| n.id).collect::<Vec<_>>(), [3, 4, 5, 7]);
    }

    #[test]
    fn the_chat_looked_at_only_with_the_window_in_front_and_the_view_shown() {
        assert!(looking(true, true));
        assert!(!looking(false, true) && !looking(true, false) && !looking(false, false));
    }

    #[test]
    fn each_desktop_has_its_command_with_the_words_quoted() {
        let (p, a) = desktop_command("linux", "Ready: the agent finished", "it's \"done\"").expect("said");
        assert_eq!(p, "notify-send");
        assert_eq!(a, ["--app-name=Code Arena", "--", "Ready: the agent finished", "it's \"done\""]);
        let (p, a) = desktop_command("macos", "Waiting for you: run_shell", "say \"hi\" \\ there").expect("said");
        assert_eq!(p, "osascript");
        assert_eq!(
            a[1],
            "display notification \"say \\\"hi\\\" \\\\ there\" with title \"Code Arena\" subtitle \"Waiting for you: run_shell\""
        );
        let (p, a) = desktop_command("windows", "The turn failed", "it's gone").expect("said");
        assert_eq!(p, "powershell");
        assert!(a[3].contains("CreateTextNode('The turn failed')") && a[3].contains("CreateTextNode('it''s gone')"));
        assert!(desktop_command("plan9", "a", "b").is_none());
        // Cut by characters: a long error that is not ASCII does not break in a character.
        let long = "é".repeat(300);
        let (_, a) = desktop_command("linux", "t", &long).expect("said");
        assert_eq!(a[3].chars().count(), DESKTOP_MOST);
    }

    #[test]
    fn a_bubble_is_raised_while_the_chat_is_not_looked_at_and_goes_when_answered() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        layout_hidden(ui);
        take(ui, &json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls"}), &send);
        assert_eq!(bubbles(ui).len(), 1);
        take(ui, &json!({"type": "answered", "id": 3, "answer": "yes"}), &send);
        assert!(bubbles(ui).is_empty());
        // Answered once, never asked again (a face that came back says it again).
        take(ui, &json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls"}), &send);
        assert!(bubbles(ui).is_empty());
        // A call not answered goes with its turn, which tells its end.
        take(ui, &json!({"type": "ask", "id": 4, "tool": "edit_file", "subject": "a.rs"}), &send);
        // The agent's own question, said again to a face that came back: one bubble, gone once it is over.
        let question =
            json!({"type": "question", "id": 5, "questions": [{"question": "Which?"}, {"question": "Why?"}]});
        take(ui, &question, &send);
        take(ui, &question, &send);
        assert_eq!(bubbles(ui).iter().map(|n| n.detail.clone()).collect::<Vec<_>>(), ["a.rs", "Which? (and 1 more)"]);
        take(ui, &json!({"type": "question_closed", "id": 5, "skipped": true}), &send);
        assert_eq!(bubbles(ui).len(), 1);
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        assert_eq!(bubbles(ui).iter().map(|n| n.what.clone()).collect::<Vec<_>>(), [What::Ready]);
    }

    #[test]
    fn a_watchs_question_has_a_bubble_that_outlives_turns_and_goes_once_it_is_answered() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        layout_hidden(ui);
        let asks = json!({"type": "pr_watch", "id": 1, "state": "question", "proposal": {"asks": "Push the fix?"}});
        take(ui, &asks, &send);
        take(ui, &json!({"type": "turn_end", "ok": false, "stopped": true}), &send);
        assert_eq!(bubbles(ui).iter().map(|n| n.detail.as_str()).collect::<Vec<_>>(), ["Push the fix?"]);
        for state in ["pushing", "ended"] {
            take(ui, &json!({"type": "pr_watch", "id": 1, "state": state}), &send);
            assert!(bubbles(ui).is_empty(), "{state}");
            // The next fix of the same watch is asked about as well.
            take(ui, &asks, &send);
            assert_eq!(bubbles(ui).len(), 1);
        }
        // The end of the turn that made the fix has no bubble beside it.
        take(ui, &json!({"type": "pr_watch", "id": 1, "state": "fixing"}), &send);
        ui.state::<Notices>().list.update(|l| put(l, notice(99, What::Ready)));
        assert_eq!(bubbles(ui).len(), 1);
        take(ui, &asks, &send);
        assert_eq!(bubbles(ui).iter().map(|n| n.detail.as_str()).collect::<Vec<_>>(), ["Push the fix?"]);
    }

    #[test]
    fn a_finished_turns_bubble_waits_while_a_reply_is_written_in_it() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        layout_hidden(ui);
        take(ui, &json!({"type": "turn_end", "ok": true}), &send);
        let id = bubbles(ui)[0].id;
        keep(ui, id, true);
        fade(ui, id);
        assert_eq!(bubbles(ui).len(), 1);
        keep(ui, id, false);
        fade(ui, id);
        assert!(bubbles(ui).is_empty());
    }

    #[test]
    fn the_session_is_told_whether_the_person_is_at_the_window_only_when_that_changes() {
        let ui = Ui::new();
        let sent = Rc::new(std::cell::RefCell::new(Vec::new()));
        let kept = sent.clone();
        let send: Send = Rc::new(move |m| kept.borrow_mut().push(m["front"].clone()));
        // A look is due already: the timer is the window's.
        ui.state::<Notices>().look_due.set(true);
        for _ in 0..3 {
            used(ui, &send);
        }
        assert_eq!(*sent.borrow(), [json!(true)]);
        behind(ui, &send);
        behind(ui, &send);
        assert_eq!(*sent.borrow(), [json!(true), json!(false)]);
        // Another driver is told where they are.
        take(ui, &json!({"type": "state"}), &send);
        assert_eq!(sent.borrow().last(), Some(&json!(false)));
        used(ui, &send);
        assert_eq!(sent.borrow().len(), 4);
    }

    #[test]
    fn nothing_is_raised_while_the_chat_is_looked_at() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        ui.reveal(View::Agent);
        assert!(ui.view_shown(View::Agent));
        take(ui, &json!({"type": "turn_end", "ok": false, "error": "x"}), &send);
        assert!(bubbles(ui).is_empty());
        ui.state::<Notices>().focused.set(false);
        take(ui, &json!({"type": "turn_end", "ok": false, "error": "x"}), &send);
        assert_eq!(bubbles(ui).len(), 1);
    }

    #[test]
    fn the_manage_menu_checks_desktop_notifications_by_the_setting() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        register(ui, &send);
        let row = crate::menus::rows(ui, crate::menus::Menu::Manage).into_iter().find_map(|r| match r {
            crate::menus::Row::Entry { title, checked, command, .. } if title == "Desktop Notifications" => {
                Some((checked, command))
            }
            _ => None,
        });
        assert_eq!(row, Some((false, Some(TOGGLE_DESKTOP.to_string()))));
    }

    /// The Agent view off screen.
    fn layout_hidden(ui: Ui) {
        if ui.view_shown(View::Agent) {
            ui.toggle_view(View::Agent);
        }
        assert!(!ui.view_shown(View::Agent));
    }
}
