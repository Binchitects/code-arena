//! The PET's card as a process of its own (`code-arena pet card`), started by the process that stays: a window with no
//! workbench. Its messages are the main window's, a JSON line each, in on stdin and out on stdout; those that begin
//! with `card_` are between these two processes alone. When stdin ends the card does.
//!
//! What the PET's parts call (`show_main`, `close`, the commands Exit and Choose PET Character) means here the IDE
//! that is open, hiding the card, and the PET's own Quit. `--question` is the same program with one question in it,
//! whole, and its two answers.

use std::cell::Cell;
use std::io::{BufRead, Write};
use std::rc::Rc;
use std::time::Duration;

use floem::event::EventListener;
use floem::kurbo::{Point, Rect, Size};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::window::{WindowConfig, WindowId, WindowLevel};
use floem::{AnyView, IntoView, WindowIdExt};
use serde_json::{Value, json};

use super::{IN, KEY, Pet, SIZE};
use crate::commands::{self, command};
use crate::jobs::{Job, Jobs};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, action, bold, caps, dialog, form, look, tip};

/// Written on the card's window before it is shown each time (its X11 hints), given its number.
pub type Hints = fn(u64);

thread_local! {
    /// This process is the card, and what its window is given before it is shown.
    static CARD: Cell<Option<Hints>> = const { Cell::new(None) };
    static WINDOW: Cell<Option<WindowId>> = const { Cell::new(None) };
}

/// Whether this process is the card's own, not an IDE's.
pub(crate) fn is_card() -> bool {
    CARD.with(Cell::get).is_some()
}

/// An IDE that is open.
#[derive(Clone, Debug, PartialEq)]
struct Other {
    id: String,
    folder: String,
    state: String,
}

/// What only the card's process knows.
#[derive(Clone, Copy)]
pub(super) struct Card {
    others: RwSignal<Vec<Other>>,
    /// The tray's icon brings it back once it is hidden.
    tray: RwSignal<bool>,
    /// The desktop lets a program bring a minimized window back.
    raises: RwSignal<bool>,
    /// When the last task it told the end of ended.
    told: RwSignal<u64>,
}

impl crate::ext::State for Card {
    fn new(ui: Ui) -> Self {
        Card {
            others: ui.scope.create_rw_signal(Vec::new()),
            tray: ui.scope.create_rw_signal(false),
            raises: ui.scope.create_rw_signal(true),
            told: ui.scope.create_rw_signal(crate::agent::timer::now_ms()),
        }
    }
}

/// The kinds the card may say, each by its name; the process that stays looks at each again. No answer to a question is
/// among them: the question's own window has its one word, `question_answer`.
fn may_say(kind: &str) -> bool {
    matches!(
        kind,
        // To the process that stays alone.
        "card_hide" | "card_quit" | "card_open" | "card_question" | "card_done" | "question_answer" | "place_keep"
        // How it looks, and the character.
        | "hello" | "state" | "settings" | "themes" | "pets" | "pet_strip" | "pet_seen"
        // The quick chat, with a file named by the desktop's dialog.
        | "pet_ask" | "pet_stop" | "pet_new" | "pet_history" | "pet_remind" | "attach_pick"
        // Its own tasks.
        | "jobs" | "job_stop" | "agent_task_new"
    )
}

/// Opens the card, or the window of one question, and runs until it is closed; what the process ends with.
pub fn launch(question: bool, hints: Hints) -> i32 {
    CARD.with(|c| c.set(Some(hints)));
    let inbox = crate::inbox::Inbox::default();
    let (first, begun) = std::sync::mpsc::channel::<Value>();
    let tx = inbox.clone();
    std::thread::spawn(move || {
        let mut first = Some(first);
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
            // Where it was put and how it looks, known before its window is made.
            match &first {
                Some(to) if m["type"] == "state" => {
                    let _ = to.send(m.clone());
                    first = None;
                    tx.put(m);
                }
                Some(to) if m["type"] == "settings" => drop(to.send(m)),
                _ => tx.put(m),
            }
        }
        tx.put(json!({"type": "card_over"}));
        // A window that hangs does not outlive the process it belongs to.
        std::thread::sleep(Duration::from_secs(3));
        std::process::exit(0);
    });
    let (out, lines) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        let mut stdout = std::io::stdout().lock();
        for m in lines {
            if writeln!(stdout, "{m}").and_then(|()| stdout.flush()).is_err() {
                return;
            }
        }
    });
    crate::icons::load();
    std::sync::LazyLock::force(&crate::widgets::UI_FONT);
    std::sync::LazyLock::force(&MONO_FONT);
    let ui = Ui::new();
    let send: Send = Rc::new(move |m: Value| {
        if m["type"].as_str().is_some_and(may_say) {
            let _ = out.send(m);
        }
    });
    ui.out.set(Some(send.clone()));
    crate::theme_menu::register(ui, &send);
    crate::accessibility::register(ui, &send);
    commands::add(command(crate::workbench::QUIT, "File", "Quit PET", quit));
    commands::add(command(super::choose::CHOOSE, "View", "Choose PET Character…", |ui, _| {
        ui.state::<Pet>().note.set(Some("In the IDE: View: Choose PET Character….".into()));
    }));
    send(json!({"type": "hello"}));
    // The settings come first, unasked; without either the card opens as a new one does.
    while let Ok(m) = begun.recv_timeout(Duration::from_secs(5)) {
        ui.take(&m, &send);
        if m["type"] == "state" {
            break;
        }
    }
    let config = if question { question_config() } else { card_config(ui) };
    let config = crate::window_icon::branded(config.aside(beside(question, hints)));
    let app = floem::Application::aside();
    let to = send.clone();
    app.window(
        move |wid| {
            WINDOW.with(|w| w.set(Some(wid)));
            crate::take_incoming(ui, to.clone(), inbox, crate::after_frame(), crate::inbox::BUDGET);
            on_close(ui, to.clone(), question);
            let body = if question {
                question_view(ui, to).into_any()
            } else {
                super::root(ui, to, wid, others(ui)).into_any()
            };
            tip::window(ui.colors, body)
                .on_resize(move |r| ui.window.set((r.width(), r.height())))
                .on_event_cont(EventListener::KeyDown, |_| tip::hide())
                .style(move |s| super::ground(ui, s))
        },
        Some(config),
    )
    .run();
    0
}

fn card_config(ui: Ui) -> WindowConfig {
    let config = WindowConfig::default()
        .title("PET — Code Arena")
        .size(super::sprite::rest_size(ui))
        .undecorated(true)
        .resizable(false)
        .window_level(WindowLevel::AlwaysOnTop);
    // The first time in from the first monitor's corner (`beside`); put right on the monitors there are by `placed`.
    match crate::places::kept(ui, KEY) {
        Some(at) => config.position(at),
        None => config,
    }
}

/// Its first place, or the one it was kept at, on a monitor there is.
pub(super) fn placed(ui: Ui, wid: WindowId) {
    if crate::places::kept(ui, KEY).is_none() {
        return;
    }
    // Its monitors are known once it is there.
    floem::action::exec_after(Duration::ZERO, move |_| pull_in(ui, wid));
}

/// Beside the person's windows: `hints` written on it, drawn by the processor.
fn beside(question: bool, hints: Hints) -> floem::window::Aside {
    let first = if question {
        |m: Rect| (m.center().to_vec2() - QUESTION_SIZE.to_vec2() / 2.0).to_point()
    } else {
        |m: Rect| Point::new(m.x1 - SIZE.width - IN.x, m.y0 + IN.y)
    };
    floem::window::Aside { hints, first }
}

fn pull_in(ui: Ui, wid: WindowId) {
    let monitors = wid.all_monitor_bounds();
    let home = wid.monitor_bounds();
    let at = crate::places::place_of(ui, KEY, SIZE, &monitors, home, |m| m.origin());
    wid.set_outer_location(at);
}

/// Alt+F4 and the window manager's close: the card is hidden, a question is left unanswered.
fn on_close(ui: Ui, send: Send, question: bool) {
    let close = ui.scope.create_trigger();
    ui.scope.create_effect(move |first: Option<()>| {
        close.track();
        if first.is_some() {
            floem::reactive::untrack(|| hide(ui, &send));
        }
    });
    floem::on_close_requested(move |_| {
        if !question {
            floem::ext_event::register_ext_trigger(close);
        }
        question
    });
}

/// The IDE that asks, else the one that is open, brought to the front, or one started.
pub(super) fn open_ide(ui: Ui, send: &Send) {
    let c = ui.state::<Card>();
    let id =
        c.others.with_untracked(|all| all.iter().find(|o| o.state == "asks").or(all.first()).map(|o| o.id.clone()));
    open(ui, send, id);
}

fn open(ui: Ui, send: &Send, id: Option<String>) {
    let there = id.is_some();
    send(json!({"type": "card_open", "id": id}));
    if there && !ui.state::<Card>().raises.get_untracked() {
        ui.state::<Pet>().note.set(Some(super::BY_HAND.into()));
    }
}

/// A waiting job of the PET's own is asked about in a window of its own; the others are only listed here, and so is one
/// that another window has or that no yes answers.
pub(super) fn open_job(ui: Ui, send: &Send, j: &Job) {
    if j.state == "waiting" && !j.elsewhere && j.ask.is_some() {
        send(json!({"type": "card_question", "id": j.id}));
    } else {
        open_ide(ui, send);
    }
}

/// The card hidden: where no icon brings it back, it is said first what that means.
pub(super) fn hide(ui: Ui, send: &Send) {
    if ui.state::<Card>().tray.get_untracked() {
        send(json!({"type": "card_hide"}));
        return;
    }
    let send = send.clone();
    // The window's own close reaches this with the character alone there.
    when_open(ui, move || {
        dialog::ask("Hide the PET? With no icon in a tray here, that ends it.")
            .detail("code-arena pet brings it back: a key of your desktop's can run that.")
            .button("Hide")
            .open(ui, move |a| {
                if a.button == Some(0) {
                    send(json!({"type": "card_hide"}));
                }
            });
    });
}

/// How long the window may take to be given the size of all of it before a question is asked in it all the same.
const OPENS: Duration = Duration::from_millis(600);

/// All of the PET shown, and `ask` called once its window is that large: a question's box takes its width from the
/// window as it is when it is asked, and in the window of the character alone it was a strip with its buttons out of
/// sight.
fn when_open(ui: Ui, ask: impl FnOnce() + 'static) {
    let large = move || ui.window.get().0 >= SIZE.width - 1.0;
    ui.state::<Pet>().open.set(true);
    if floem::reactive::untrack(large) {
        return ask();
    }
    let ask = Rc::new(Cell::new(Some(Box::new(ask) as Box<dyn FnOnce()>)));
    let late = ask.clone();
    ui.scope.create_effect(move |_| {
        if large()
            && let Some(ask) = ask.take()
        {
            floem::reactive::untrack(ask);
        }
    });
    floem::action::exec_after(OPENS, move |_| {
        if let Some(ask) = late.take() {
            ask();
        }
    });
}

/// The PET's Quit: at once, but for a task of its own that is at work.
fn quit(ui: Ui, send: &Send) {
    let works = ui.state::<Jobs>().items.with_untracked(|all| super::card::at_work(all).len());
    if works == 0 {
        send(json!({"type": "card_quit"}));
        return;
    }
    let send = send.clone();
    dialog::ask("The PET has a task of its own at work. Stop it and quit?")
        .detail("What runs in an open IDE goes on.")
        .kind(dialog::Kind::Warning)
        .button("Stop and Quit")
        .open(ui, move |a| {
            if a.button == Some(0) {
                send(json!({"type": "card_quit"}));
            }
        });
}

/// What the process that stays says to the card alone, taken in.
pub(super) fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let (p, c) = (ui.state::<Pet>(), ui.state::<Card>());
    let Some(wid) = WINDOW.with(Cell::get).filter(|_| is_card()) else { return false };
    match m["type"].as_str().unwrap_or("") {
        "card_over" => floem::quit_app(),
        "card_show" => {
            if let Some(hints) = CARD.with(Cell::get) {
                hints(wid.into());
            }
            wid.set_visible(true);
            p.hidden.set(false);
            super::used(ui);
            // What came due while it was hidden is what it shows first.
            if super::card::reminds(ui) {
                p.open.set(true);
            }
        }
        "card_hidden" => {
            p.hidden.set(true);
            if cfg!(target_os = "linux") && !super::on_x11() {
                // No window can be hidden there: this one goes, and another comes when it is shown again.
                floem::quit_app();
            } else {
                wid.set_visible(false);
            }
            // Made small only once it is hidden. The other way round, a card that is open, hidden and shown again in
            // one breath (the tray's icon pressed twice) stayed out of sight under XWayland for good: the desktop holds
            // a window's picture back from a change of its size until it is drawn anew, and a window taken away
            // meanwhile never had it given back.
            p.open.set(false);
        }
        "card_asks_quit" => {
            let send = send.clone();
            when_open(ui, move || {
                commands::run(ui, &send, crate::workbench::QUIT);
            });
        }
        // No list of ended tasks is here, as the IDE has one: how the last ended stands at the foot.
        "jobs" => {
            if let Some((at, words)) = ended(&crate::jobs::listed(m), c.told.get_untracked()) {
                c.told.set(at);
                p.note.set(Some(words));
            }
            return false;
        }
        "card_folder" => {
            let folder = m["folder"].as_str().unwrap_or("");
            p.note.set(Some(format!("Its own session works in {folder}.")));
        }
        "card_others" => {
            let of = |o: &Value, k: &str| o[k].as_str().unwrap_or("").to_string();
            let all: Vec<Other> = m["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| Other { id: of(o, "id"), folder: of(o, "folder"), state: of(o, "state") })
                .collect();
            if c.others.with_untracked(|was| *was != all) {
                c.others.set(all);
            }
            c.tray.set(m["tray"] == true);
            c.raises.set(m["raises"] != false);
        }
        _ => return false,
    }
    true
}

/// The task that ended last after `since`: when, and how it ended with the first of what it said.
fn ended(all: &[Job], since: u64) -> Option<(u64, String)> {
    let of = |j: &Job| j.ended_ms.filter(|at| j.kind == "sub-agent" && *at > since);
    let (at, j) = all.iter().filter_map(|j| Some((of(j)?, j))).max_by_key(|(at, _)| *at)?;
    let how = match j.state.as_str() {
        "completed" => "done",
        "failed" => "failed",
        _ => "stopped",
    };
    let cut = |s: &str, most: usize| {
        let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
        if line.chars().count() > most { line.chars().take(most).chain(['…']).collect() } else { line }
    };
    let said = cut(j.result.as_deref().unwrap_or(""), 160);
    let title = cut(&j.title, 40);
    Some((at, if said.is_empty() { format!("{title}: {how}.") } else { format!("{title}: {how}. {said}") }))
}

/// The IDEs that are open, a row each, under what the PET shows.
fn others(ui: Ui) -> impl Fn() -> AnyView {
    move || {
        let (t, c) = (ui.colors, ui.state::<Card>());
        let row = move |o: Other| {
            let id = o.id.clone();
            let words = format!("{} · {}", o.folder, super::sprite::said(&o.state));
            h_stack((
                label(move || words.clone()).style(|s| {
                    s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)
                }),
                action(t, "go-to-file", move || {
                    if let Some(send) = ui.out.get_untracked() {
                        open(ui, &send, Some(id.clone()));
                    }
                }),
            ))
            .style(|s| s.gap(6.0).items_center().width_full().padding_horiz(10.0))
        };
        let none = move || c.others.with(Vec::is_empty);
        v_stack((
            label(|| "OPEN").style(move |s| caps(s).padding_horiz(10.0).padding_vert(4.0).color(t.get().side_title)),
            scroll(dyn_stack(move || c.others.get(), |o| format!("{o:?}"), row).style(|s| s.flex_col().width_full()))
                .style(|s| s.width_full().max_height(72.0)),
        ))
        .style(move |s| s.width_full().flex_shrink(0.0_f32).apply_if(none(), |s| s.hide()))
        .into_any()
    }
}

// One question, whole.

const QUESTION_SIZE: Size = Size::new(560.0, 420.0);

fn question_config() -> WindowConfig {
    WindowConfig::default()
        .title("A question of the PET's own task — Code Arena")
        .size(QUESTION_SIZE)
        .window_level(WindowLevel::AlwaysOnTop)
}

/// How long its answers are not taken after it appears: a press meant for what lay there before is no answer.
const SEEN: Duration = Duration::from_millis(600);

fn question_view(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let items = ui.state::<Jobs>().items;
    let job = create_memo(move |_| items.with(|all| all.iter().find(|j| j.state == "waiting").cloned()));
    let able = create_rw_signal(false);
    dyn_container(
        move || job.get(),
        move |j| {
            let Some(j) = j else {
                return label(|| "Nothing waits for an answer.").style(|s| s.padding(16.0)).into_any();
            };
            able.set(false);
            floem::action::exec_after(SEEN, move |_| {
                if able.try_get_untracked().is_some() {
                    able.set(true);
                }
            });
            let (title, asks) = (j.title.clone(), j.question.clone().unwrap_or_default());
            let with = crate::automation::asked_with(&j).unwrap_or_default();
            let to = send.clone();
            let answer = move |yes: bool| {
                let (send, said) = (to.clone(), Rc::new(Cell::new(false)));
                move || {
                    if able.get_untracked() && !said.replace(true) {
                        send(json!({"type": "question_answer", "yes": yes}));
                    }
                }
            };
            v_stack((
                label(move || title.clone()).style(move |s| s.color(t.get().desc).text_overflow(TextOverflow::Wrap)),
                label(move || asks.clone()).style(|s| bold(s).font_size(15.0).text_overflow(TextOverflow::Wrap)),
                scroll(
                    label(move || with.clone())
                        .style(|s| s.font_family(MONO_FONT.clone()).padding(8.0).min_width(0.0).line_height(1.4)),
                )
                .style(move |s| {
                    s.flex_grow(1.0_f32)
                        .flex_basis(0.0)
                        .min_height(0.0)
                        .width_full()
                        .border(1.0)
                        .border_color(t.get().widget_border)
                }),
                h_stack((
                    pointed(ui, "Allow once", true, move || able.get(), answer(true)),
                    pointed(ui, "Deny", false, move || able.get(), answer(false)),
                ))
                .style(|s| s.gap(8.0).justify_end().width_full()),
            ))
            .style(|s| s.size_full().gap(10.0).padding(16.0).cursor(CursorStyle::Default))
            .into_any()
        },
    )
    .style(|s| s.size_full())
}

/// A button. Where any program can send a window keys (X11) only the pointer presses it, and the keys do not reach it.
pub(super) fn pointed(
    ui: Ui,
    words: &'static str,
    primary: bool,
    able: impl Fn() -> bool + Copy + 'static,
    on: impl Fn() + 'static,
) -> AnyView {
    if !super::on_x11() {
        return form::button(ui, move || words.into(), primary, able, on);
    }
    let t = ui.colors;
    // Pressed here, not only let go of here.
    let pressed = Rc::new(Cell::new(false));
    let (down, left) = (pressed.clone(), pressed.clone());
    label(move || words)
        .on_event_stop(EventListener::PointerDown, move |_| down.set(true))
        .on_event_cont(EventListener::PointerLeave, move |_| left.set(false))
        .on_event_stop(EventListener::PointerUp, move |_| {
            if pressed.replace(false) && able() {
                on();
            }
        })
        .style(move |s| {
            let c = t.get();
            let (bg, fg) = if primary { (c.button_bg, c.button_fg) } else { (c.button2_bg, c.button2_fg) };
            s.height(look::H_LG)
                .items_center()
                .padding_horiz(look::PAD_BUTTON)
                .border_radius(look::R_MD)
                .font_size(look::TEXT)
                .background(bg)
                .color(fg)
                .selectable(false)
                .cursor(CursorStyle::Pointer)
        })
        .into_any()
}

/// Nothing, for a PET that has no other IDEs to list.
pub(super) fn no_others() -> AnyView {
    empty().style(|s| s.hide()).into_any()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn card() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        fn none(_: u64) {}
        CARD.with(|c| c.set(Some(none)));
        WINDOW.with(|w| w.set(Some(WindowId::from(0))));
        let (ui, said) = (Ui::new(), Rc::new(RefCell::new(Vec::new())));
        let to = said.clone();
        let send: Send = Rc::new(move |m| to.borrow_mut().push(m));
        ui.out.set(Some(send.clone()));
        (ui, send, said)
    }

    #[test]
    fn only_the_cards_own_kinds_go_out() {
        for yes in ["hello", "card_hide", "card_done", "pet_ask", "attach_pick", "place_keep", "question_answer"] {
            assert!(may_say(yes), "{yes}");
        }
        for no in [
            "ls",
            "send",
            "set_setting",
            "mode",
            "trust_set",
            "save_user",
            "watch",
            "keep_view_state",
            "answer",
            "job_answer",
            "job_open",
            "stop",
            "pet_import",
            "pet_install",
            "pet_remove",
            "pet_word",
            "card_else",
            "",
        ] {
            assert!(!may_say(no), "{no}");
        }
    }

    #[test]
    fn the_ide_that_asks_is_opened_first_and_on_a_desktop_that_raises_nothing_it_is_said_how() {
        let (ui, send, said) = card();
        open_ide(ui, &send);
        assert_eq!(said.borrow_mut().drain(..).collect::<Vec<_>>(), [json!({"type": "card_open", "id": null})]);
        assert_eq!(ui.state::<Pet>().note.get_untracked(), None, "one is started: it comes in front");
        let others = json!({"type": "card_others", "tray": true, "raises": false, "items": [
            {"id": "1", "folder": "a", "state": "idle"}, {"id": "2", "folder": "b", "state": "asks"}]});
        assert!(take(ui, &others, &send));
        open_ide(ui, &send);
        assert_eq!(said.borrow_mut().drain(..).collect::<Vec<_>>(), [json!({"type": "card_open", "id": "2"})]);
        assert_eq!(ui.state::<Pet>().note.get_untracked().as_deref(), Some(super::super::BY_HAND));
    }

    #[test]
    fn hidden_at_once_where_an_icon_brings_it_back_and_asked_first_where_none_does() {
        let (ui, send, said) = card();
        hide(ui, &send);
        assert!(said.borrow().is_empty() && dialog::is_open(ui), "asked");
        dialog::cancel(ui);
        assert!(said.borrow().is_empty(), "kept");
        assert!(take(ui, &json!({"type": "card_others", "tray": true, "items": []}), &send));
        hide(ui, &send);
        assert_eq!(*said.borrow(), [json!({"type": "card_hide"})]);
    }

    #[test]
    fn a_question_asked_of_the_character_alone_waits_until_its_window_is_as_large_as_all_of_it() {
        let (ui, send, said) = card();
        let rest = (168.0, 184.0);
        commands::add(command(crate::workbench::QUIT, "File", "Quit PET", quit));
        // The tray's Quit, with a task of its own at work and the card as it rests.
        ui.window.set(rest);
        ui.take(&json!({"type": "jobs", "items": [{"id": "a", "kind": "sub-agent", "state": "running"}]}), &send);
        assert!(take(ui, &json!({"type": "card_asks_quit"}), &send));
        assert!(ui.state::<Pet>().open.get_untracked(), "it opens");
        assert!(!dialog::is_open(ui), "not in a window 168 wide: its buttons would be out of sight");
        ui.window.set((SIZE.width, SIZE.height));
        assert!(dialog::is_open(ui), "asked in the window as it is now");
        dialog::cancel(ui);
        // The window's own close, where no icon brings the card back.
        ui.state::<Pet>().open.set(false);
        ui.window.set(rest);
        hide(ui, &send);
        assert!(!dialog::is_open(ui) && ui.state::<Pet>().open.get_untracked());
        ui.window.set((SIZE.width, SIZE.height));
        assert!(dialog::is_open(ui) && said.borrow().is_empty());
        dialog::cancel(ui);
        // Open already: asked at once.
        take(ui, &json!({"type": "card_asks_quit"}), &send);
        assert!(dialog::is_open(ui));
        dialog::cancel(ui);
    }

    #[test]
    fn its_quit_asks_only_while_a_task_of_its_own_is_at_work() {
        let (ui, send, said) = card();
        quit(ui, &send);
        assert_eq!(said.borrow_mut().drain(..).collect::<Vec<_>>(), [json!({"type": "card_quit"})]);
        ui.take(&json!({"type": "jobs", "items": [{"id": "a", "kind": "sub-agent", "state": "running"}]}), &send);
        quit(ui, &send);
        assert!(said.borrow().is_empty() && dialog::is_open(ui));
        dialog::cancel(ui);
        assert!(said.borrow().is_empty());
    }

    #[test]
    fn how_a_task_of_its_own_ended_is_said_once_and_the_ones_before_it_came_are_not() {
        let (ui, send, _) = card();
        let since = ui.state::<Card>().told.get_untracked();
        let jobs = |items: Value| json!({"type": "jobs", "items": items});
        let note = || ui.state::<Pet>().note.get_untracked();
        let old = json!({"id": "a", "kind": "sub-agent", "title": "Old", "state": "failed", "ended_ms": since - 1});
        let shell = json!({"id": "s", "kind": "shell", "title": "make", "state": "failed", "ended_ms": since + 9});
        ui.take(&jobs(json!([old, shell])), &send);
        assert_eq!(note(), None);
        let new = json!({"id": "b", "kind": "sub-agent", "title": "Tidy up", "state": "failed", "ended_ms": since + 5,
            "result": "\n Pick a project first.\nMore."});
        ui.take(&jobs(json!([old, new])), &send);
        assert_eq!(note().as_deref(), Some("Tidy up: failed. Pick a project first."));
        ui.state::<Pet>().note.set(None);
        ui.take(&jobs(json!([old, new])), &send);
        assert_eq!(note(), None, "said once");
    }

    #[test]
    fn no_key_reaches_a_button_that_starts_or_allows_where_any_program_can_press_keys() {
        let (ui, _, _) = card();
        for (words, primary) in [("Start", true), ("Allow once", true), ("Deny", false)] {
            let view = pointed(ui, words, primary, || true, || {});
            assert_eq!(view.id().asked_tab_focus(), !super::super::on_x11(), "{words}");
        }
    }

    #[test]
    fn a_waiting_job_is_asked_about_in_its_own_window() {
        let (ui, send, said) = card();
        let waits = Job { id: "x".into(), state: "waiting".into(), ask: Some(7), ..Job::default() };
        open_job(ui, &send, &waits);
        assert_eq!(said.borrow_mut().drain(..).collect::<Vec<_>>(), [json!({"type": "card_question", "id": "x"})]);
        // Another window's, and one that is answered elsewhere: the process that stays has no question to show.
        for j in [Job { elsewhere: true, ..waits.clone() }, Job { ask: None, ..waits }] {
            open_job(ui, &send, &j);
            assert_eq!(said.borrow_mut().drain(..).collect::<Vec<_>>(), [json!({"type": "card_open", "id": null})]);
        }
    }
}
