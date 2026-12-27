//! The IDE as a native app, drawn by Code Arena on the GPU (Floem), laid out and coloured as VS Code's workbench. It
//! speaks the very messages the browser page speaks, in-process: what the person does goes to the session's driver,
//! and what the session does comes back as JSON into reactive signals, a few milliseconds' worth a frame (`inbox`),
//! so a streamed token changes one text run and a burst never holds the window.

use std::rc::Rc;

use floem::IntoView;
use floem::reactive::{SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_rw_signal};
use floem::window::WindowConfig;
use serde_json::{Value, json};
// Kept for the parts to come (see Cargo.toml): named here so the build does not say they are not used.
use {base64 as _, globset as _, regex as _, similar as _};

// Two shapes that are not on `widgets::look`'s scale of corners.
/// A badge, a switch, a dot: round at both ends whatever its height.
pub(crate) const PILL: floem::unit::PxPct = floem::unit::PxPct::Pct(50.0);
/// A mark under 12 px (a legend's swatch, a progress bar), which the smallest control's corner would make a dot.
pub(crate) const R_MARK: f64 = 2.0;

mod accessibility;
mod accounts;
mod activity_bar;
mod agent;
mod anim;
mod assistants;
mod automation;
mod automation_opts;
mod badges;
mod banners;
mod bidi;
mod browser_view;
mod catalogue_view;
mod changes;
mod chat_bridge;
mod checklists;
mod citations;
mod colors;
mod commands;
mod compare;
mod complete;
mod context_panel;
mod debug;
mod debug_console;
mod decor;
mod diagrams;
mod diff;
mod dock;
mod docking;
mod editor;
mod explorer;
mod explorer_decor;
mod ext;
mod extensions_apply;
mod extensions_view;
mod format;
mod harness;
mod help;
mod help_text;
mod highlight;
mod icons;
mod icons_table;
mod import_view;
mod inbox;
mod indent;
mod inline_complete;
mod inline_edit;
mod jobs;
mod keymap;
mod keys_hook;
mod language;
mod layers;
mod layout;
mod layout_commands;
mod loops;
mod lsp;
mod manage;
mod markdown;
mod mcp;
mod md_preview;
mod media;
mod memdiag;
mod memory_view;
mod menus;
mod merge_editor;
mod merge_inline;
mod metrics_view;
mod model;
mod notebook;
mod notify;
mod open_folder;
mod outline;
mod output;
#[cfg(test)]
mod page_lists;
mod palette;
mod peek;
mod pet;
mod phones;
mod places;
mod plan_view;
mod ports;
mod problems;
mod project_check;
mod project_tab;
mod projects_view;
mod prose;
mod providers;
mod quick_modes;
mod remote;
mod remote_ask;
mod remote_page;
mod resolve_agent;
mod review;
mod root_password;
mod run_debug;
mod run_plain;
mod save;
mod scenes;
mod scm;
mod search;
mod security_review;
mod sessions;
mod sessions_arena;
mod sessions_overview;
mod settings;
mod skills_view;
mod snippets;
mod state;
mod status_items;
mod statusbar;
mod tasks_panel;
mod tasks_run;
mod terminal;
mod tests_view;
mod theme_menu;
mod tools_dialog;
mod trust;
mod update;
mod vm_login;
mod widgets;
mod window_icon;
mod workbench;
mod workbench_mode;
mod workspaces;

/// What a program ends with when nothing here can draw its window.
pub use floem::NO_GRAPHICS;
pub use model::summary;
/// The PET's card, a process of its own.
pub use pet::face::launch as launch_card;
use state::{Send, Ui};
/// The application id every window gives the desktop: the name of the entry `code-arena install` writes.
pub use window_icon::APP_ID;

/// What joins the native window to the session's driver: what the person does goes out on `send` (as the page's
/// messages), and what the session does comes in on `recv` (as the page receives it).
pub struct Hub {
    pub send: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    pub recv: tokio::sync::broadcast::Receiver<String>,
    /// Whether this IDE holds the desktop's guard (`code-arena pet` speaks to it): its PET opens at start.
    pub pet: bool,
}

/// The native window's own number among the driver's faces (a page's are counted from 1).
const NATIVE: u64 = 0;

/// The file the window opens once it has the session's state (`code-arena ide --open`).
static START_FILE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Asks the window that is about to open to show `path`, a file of its folder.
pub fn open_at_start(path: String) {
    *START_FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

pub(crate) fn start_file() -> Option<String> {
    START_FILE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Opens the native window and runs until it is closed. The messages come in from a thread of their own.
pub fn launch(hub: Hub) {
    let Hub { send: out, mut recv, pet } = hub;
    pet::set_holder(pet);
    let inbox = inbox::Inbox::default();
    let tx = inbox.clone();
    std::thread::spawn(move || {
        loop {
            match recv.blocking_recv() {
                Ok(text) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        tx.put(v);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => tx.put(json!({"type": "behind"})),
                // The session's messages have ended: the window says so (`banners.rs`) and stays as it is.
                Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                    tx.put(json!({"type": "driver_stopped"}));
                    break;
                }
            }
        }
    });
    // CODE_ARENA_MEMDIAG, read before any text is laid out.
    memdiag::enabled();
    icons::load();
    // Which fonts this machine has, found before the first view is drawn (the font system is busy then).
    std::sync::LazyLock::force(&widgets::UI_FONT);
    std::sync::LazyLock::force(&widgets::MONO_FONT);
    // The grammars linked off the window's thread, so the first file shown does not wait for them.
    std::thread::spawn(|| {
        std::sync::LazyLock::force(&highlight::SYNTAXES);
    });
    floem::Application::new().window(move |main| app(out, inbox, main), Some(window_config())).run();
}

/// The main window's: VS Code's own title bar, drawn by the app (the system's frame is off), as VS Code's "custom"
/// title bar. It is made no smaller than VS Code's (`WindowMinimumSize`, 400 x 270): the editor and the bars still
/// fit there once the parts beside them are hidden for want of room (`docking::fit_soon`).
fn window_config() -> WindowConfig {
    let config = WindowConfig::default().title("Code Arena").size((1280.0, 800.0));
    window_icon::branded(config.min_size(MIN_WINDOW).undecorated(true))
}

/// The least the main window may be made: VS Code's.
const MIN_WINDOW: (f64, f64) = (400.0, 270.0);

/// A thing to do a moment later, and what does it then: the window's timer (a test has its own).
type Then = Box<dyn FnOnce()>;
type Later = Rc<dyn Fn(std::time::Duration, Then)>;

/// The layout and the parts' sizes kept for the folder when they change: a moment after the last change (a sash
/// dragged sends one, not one a pixel), whether a turn runs or not (the driver keeps it at once either way).
fn keep_view_state(ui: Ui, send: Send) {
    keep_view_state_by(ui, send, window_later());
}

fn keep_view_state_by(ui: Ui, send: Send, later: Later) {
    let generation = create_rw_signal(0u64);
    let waiting = create_rw_signal(false);
    create_effect(move |_| {
        ui.dock.track();
        ui.hidden.track();
        ui.sizes.with(|m| m.values().for_each(|s| s.track()));
        ui.tabs.track();
        ui.active.track();
        crate::activity_bar::track(ui);
        crate::scm::tree::track(ui);
        crate::debug::editor::track(ui);
        crate::docking::track_places(ui);
        if ui.loaded.get_untracked() {
            // That a change waits is said before the changes are counted: the count is what tells the keeping
            // (said after it, the first change after a start waited for a second one to be kept).
            waiting.set(true);
            generation.update(|g| *g += 1);
        }
    });
    create_effect(move |_| {
        let g = generation.get();
        if !waiting.get_untracked() {
            return;
        }
        let send = send.clone();
        later(
            std::time::Duration::from_millis(500),
            Box::new(move || {
                if generation.get_untracked() == g && waiting.get_untracked() {
                    waiting.set(false);
                    send(json!({"type": "keep_view_state", "state": ui.view_state()}));
                }
            }),
        );
    });
}

/// What is on screen is watched on disk, as the page has it watched: the open files and the Explorer's open folders
/// (the session says when one changes, and lists a changed folder again).
fn watch_disk(ui: Ui, send: Send) {
    create_effect(move |_| {
        let (files, folders) = on_screen(ui);
        if ui.loaded.get() {
            send(json!({"type": "watch", "files": files, "folders": folders}));
        }
    });
}

/// Whether a tab shows a file that is read again when it changes on disk: a text's, a picture's, a notebook's.
pub(crate) fn on_disk_too(t: &state::Tab) -> bool {
    t.is_file() || t.kind == Some(media::KIND) || t.kind == Some(notebook::KIND)
}

/// What is watched on disk: the open files (a picture's tab too: it is drawn again when its file changes), and the
/// Explorer's open folders, its top first.
fn on_screen(ui: Ui) -> (Vec<String>, Vec<String>) {
    let files: Vec<String> = ui.tabs.with(|t| t.iter().filter(|t| on_disk_too(t)).map(|t| t.file.clone()).collect());
    let mut folders: Vec<String> = ui.expanded.with(|e| e.iter().cloned().collect());
    folders.sort();
    folders.insert(0, String::new());
    (files, folders)
}

/// A driver a window on a host fell behind on (a new one, once the link to the host is made again, knows nothing of
/// the window) is told what to watch, then asked how what is shown is now: the open files' stamps and the open
/// folders' lists (the top is listed again by the state). What changed before the watch is found by the asking,
/// what changes after it by the watch.
pub(crate) fn look_again(ui: Ui, send: &Send) {
    let (files, folders) = on_screen(ui);
    send(json!({"type": "watch", "files": files, "folders": folders}));
    if !files.is_empty() {
        send(json!({"type": "stat", "paths": files}));
    }
    for f in folders.iter().filter(|f| !f.is_empty()) {
        send(json!({"type": "ls", "path": f}));
    }
}

/// Each message that comes in is taken in, once, a slice of them a frame (`inbox`): the window is called by a trigger
/// when some are waiting and takes them for `budget`; after a slice, what is left and what comes in meanwhile is
/// taken once the window's next frame is drawn (`later`, the window's `after_frame`), and the keys and clicks waiting
/// are read. Taken at once, the next slice came before the frame: a timer armed as the slice was taken was due once
/// the slice was laid out, and a message come meanwhile called the window again at once, so slice after slice was
/// laid out with no frame drawn (nor a key typed meanwhile) until the last (a key typed as a terminal's output began
/// waited 120-180 ms, a long answer's words held one for all of them). What
/// taking them reads is not followed: were it, a signal a part read while it took a message would have the messages
/// taken again the next time that signal is set (an answer's words written twice). The trigger, for a test to pull
/// as the window's loop does.
fn take_incoming(
    ui: Ui,
    send: Send,
    inbox: inbox::Inbox,
    later: Later,
    budget: std::time::Duration,
) -> floem::reactive::Trigger {
    let trigger = ui.scope.create_trigger();
    // A slice was taken and the frame after it is not drawn yet: what comes meanwhile waits for that frame too.
    let drawing = Rc::new(std::cell::Cell::new(false));
    {
        let inbox = inbox.clone();
        create_effect(move |_| {
            trigger.track();
            if drawing.get() {
                return;
            }
            let slice = floem::reactive::untrack(|| inbox.take_for(budget, |m| ui.take(&m, &send)));
            if slice.taken > 0 {
                drawing.set(true);
                let drawn = drawing.clone();
                later(
                    std::time::Duration::ZERO,
                    Box::new(move || {
                        drawn.set(false);
                        trigger.notify();
                    }),
                );
            }
        });
    }
    inbox.set_wake(move || floem::ext_event::register_ext_trigger(trigger));
    trigger
}

/// The window's timer.
fn window_later() -> Later {
    Rc::new(|after, then| {
        floem::action::exec_after(after, move |_| then());
    })
}

/// How long a slice left waits for a frame that is not drawn (the window hidden, or nothing it changed shown): longer
/// than a slice is laid out and drawn in.
const FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// What is done once the window's next frame is drawn (and the events that came meanwhile handled), or `FRAME_WAIT`
/// later when none is: once, whichever comes first (the frame, first, lets that timer go).
fn after_frame() -> Later {
    Rc::new(|_, then| {
        let (painted, waited) = first_of(then);
        let fallback = floem::action::exec_after(FRAME_WAIT, move |_| waited());
        floem::action::after_paint(move || {
            fallback.cancel();
            painted();
        });
    })
}

/// `then` as two ways to it, of which only the first taken runs it.
fn first_of(then: Then) -> (impl FnOnce(), impl FnOnce()) {
    let once = Rc::new(std::cell::Cell::new(Some(then)));
    let other = once.clone();
    (move || once.take().into_iter().for_each(|then| then()), move || other.take().into_iter().for_each(|then| then()))
}

/// The system's close of the main window (Alt+F4, the window manager's Close) is File > Exit: the window goes once
/// Exit has asked what it asks and the session has ended what it started (`save.rs`); while the PET is shown it hides
/// the window instead, and the IDE goes on until the PET's Quit. A floating view's window closes as asked. Exit runs
/// on the window's next turn, not inside the system's event.
fn close_is_exit(ui: Ui, send: Send, main: floem::window::WindowId) {
    let close = ui.scope.create_trigger();
    ui.scope.create_effect(move |first: Option<()>| {
        close.track();
        if first.is_some() {
            floem::reactive::untrack(|| commands::run(ui, &send, workbench::QUIT));
        }
    });
    floem::on_close_requested(move |id| {
        if id != main {
            return true;
        }
        if pet::hides_main(ui) {
            return false;
        }
        floem::ext_event::register_ext_trigger(close);
        false
    });
}

fn app(
    out: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    inbox: inbox::Inbox,
    main: floem::window::WindowId,
) -> impl IntoView {
    let ui = Ui::new();
    memdiag::start(ui);
    let send: Send = Rc::new(move |v: Value| {
        let _ = out.send((NATIVE, v));
    });
    take_incoming(ui, send.clone(), inbox, after_frame(), inbox::BUDGET);
    ui.out.set(Some(send.clone()));
    send(json!({"type": "hello"}));
    docking::set_send(send.clone());
    // Every part's commands, menus and status bar items, before anything is drawn from them.
    ext::register(ui, &send);
    scenes::start(ui);
    keep_view_state(ui, send.clone());
    watch_disk(ui, send.clone());
    pet::set_main(main);
    close_is_exit(ui, send.clone(), main);
    workbench::view(ui, send)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use floem::reactive::SignalUpdate;

    use super::*;
    use crate::layout::View;

    #[test]
    fn the_layout_is_kept_a_moment_after_it_changes_from_its_first_change_on() {
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        // The moments later, run when the test says they have passed.
        let timers: Rc<RefCell<Vec<Then>>> = Rc::default();
        let later: Later = {
            let to = timers.clone();
            Rc::new(move |_, then| to.borrow_mut().push(then))
        };
        keep_view_state_by(ui, send, later);
        let pass = || {
            let due: Vec<Then> = timers.borrow_mut().drain(..).collect();
            due.into_iter().for_each(|then| then());
        };
        let kept = || said.borrow().iter().filter(|m| m["type"] == "keep_view_state").count();
        let hidden = || said.borrow().last().map(|m| m["state"]["hidden"].clone());
        // Until the kept layout has been read back nothing is kept: reading it back is no change.
        ui.toggle_group_of(View::Terminal);
        pass();
        assert_eq!(kept(), 0);
        ui.loaded.set(true);
        // The first change after that is kept, a moment later and not at once.
        ui.toggle_group_of(View::Files);
        assert_eq!(kept(), 0);
        pass();
        assert_eq!(kept(), 1);
        assert_eq!(hidden(), Some(json!([2, 4])));
        // Several changes within a moment are kept once, as things are after the last.
        ui.toggle_group_of(View::Files);
        ui.toggle_group_of(View::Terminal);
        pass();
        assert_eq!(kept(), 2);
        assert_eq!(hidden(), Some(json!([])));
        // A change made while a turn runs is kept as any is, a moment later: a long turn does not hold it back.
        ui.running.set(true);
        ui.toggle_group_of(View::Agent);
        assert_eq!(kept(), 2);
        pass();
        assert_eq!(kept(), 3);
        assert_eq!(hidden(), Some(json!([5])));
        ui.running.set(false);
        pass();
        assert_eq!(kept(), 3, "the turn's end is no change");
        // Nothing changed since: nothing more is kept.
        pass();
        assert_eq!(kept(), 3);
    }

    #[test]
    fn a_floating_window_moved_is_kept_with_the_look_once_it_stops() {
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let timers: Rc<RefCell<Vec<Then>>> = Rc::default();
        let later: Later = {
            let to = timers.clone();
            Rc::new(move |_, then| to.borrow_mut().push(then))
        };
        keep_view_state_by(ui, send, later);
        ui.loaded.set(true);
        // Dragged across the screen: one keep, a moment after, with where it stopped.
        for x in [10.0, 20.0, 30.0] {
            crate::docking::window_moved(
                ui,
                "float.search",
                Some(floem::kurbo::Point::new(x, 5.0)),
                None,
                (460.0, 620.0),
            );
        }
        let due: Vec<Then> = timers.borrow_mut().drain(..).collect();
        due.into_iter().for_each(|then| then());
        let kept: Vec<Value> = said.borrow().iter().filter(|m| m["type"] == "keep_view_state").cloned().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["state"]["windows"]["float.search"]["x"], json!(30.0));
    }

    #[test]
    fn a_burst_of_streamed_words_and_output_is_taken_in_a_few_messages_not_one_a_word() {
        use std::cell::Cell;

        use crate::model::Kind;
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let inbox = inbox::Inbox::default();
        // The frames drawn, when the test says one is.
        let frames: Rc<RefCell<Vec<Then>>> = Rc::default();
        let later: Later = {
            let to = frames.clone();
            Rc::new(move |_, then| to.borrow_mut().push(then))
        };
        let frame = || {
            let due: Vec<Then> = frames.borrow_mut().drain(..).collect();
            due.into_iter().for_each(|then| then());
        };
        let trigger = take_incoming(ui, send, inbox.clone(), later, inbox::BUDGET);
        inbox.put(json!({"type": "user", "text": "why", "q": 1}));
        inbox.put(json!({"type": "text", "delta": "A"}));
        trigger.notify();
        let Kind::Assistant(answer) = ui.current().kind else { panic!("an answer is being written") };
        // How many times the answer's words change, and so are read again by what draws them.
        let written = Rc::new(Cell::new(0));
        {
            let written = written.clone();
            create_effect(move |_| {
                answer.text.track();
                written.set(written.get() + 1);
            });
        }
        let taken = Rc::new(Cell::new(0));
        {
            let taken = taken.clone();
            ext::after("test.burst", move |_, _, _| taken.set(taken.get() + 1));
        }
        let start = (written.get(), taken.get());
        // The model streams 500 words and a command prints 300 lines before the window is free to take them.
        let clock = std::time::Instant::now();
        let mut words = 0;
        for n in 0..500 {
            let w = format!(" w{n}");
            words += w.len();
            inbox.put(json!({"type": "text", "delta": w}));
        }
        for n in 0..300 {
            inbox.put(json!({"type": "term_out", "id": 7, "data": format!("line {n}\r\n")}));
        }
        let mut slices = 0;
        while inbox.waiting() > 0 {
            frame();
            slices += 1;
        }
        let spent = clock.elapsed();
        let (written, taken) = (written.get() - start.0, taken.get() - start.1);
        println!(
            "burst of 800 messages: {taken} taken in over {slices} slices in {spent:?}, the answer's words written \
             {written} times"
        );
        // The words in as few pieces as they fit in (each cut between words), and the output in one message.
        let pieces = words.div_ceil(inbox::PIECE - 4);
        assert!(words > inbox::PIECE && taken > 2 && taken <= 1 + pieces, "{taken} taken, {pieces} pieces at most");
        assert_eq!(written, taken - 1, "the words written once a piece");
        assert!(answer.text.get_untracked().ends_with(" w499"));
        ext::after("test.burst", |_, _, _| {});
    }

    /// The turn's messages let go for want of room: the window asks for the state again (which says the turn so far),
    /// and its terminals, language servers and debugger are left as they are, which the session's channel left behind
    /// would have each take up again.
    #[test]
    fn the_turns_messages_let_go_ask_for_the_state_again_and_nothing_more() {
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let kinds = |said: &Rc<RefCell<Vec<Value>>>| -> Vec<String> {
            said.borrow_mut().drain(..).filter_map(|v| v["type"].as_str().map(str::to_string)).collect()
        };
        ui.take(&json!({"type": inbox::THREAD_BEHIND}), &send);
        assert_eq!(kinds(&said), ["state"]);
        ui.take(&json!({"type": "behind"}), &send);
        let all = kinds(&said);
        assert!(all.contains(&"state".to_string()) && all.contains(&"terms".to_string()), "{all:?}");
    }

    /// A driver a window on a host fell behind on (a new one, once the link to the host is made again) is told
    /// what to watch, and what is shown is looked at again: the open files and the open folders, as they are now.
    #[test]
    fn a_driver_fallen_behind_on_is_told_what_to_watch_and_what_is_shown_is_looked_at_again() {
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::<Value>::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "a\n", "modified": 5}), &send);
        ui.expanded.update(|e| {
            e.insert("src".to_string());
        });
        ui.loaded.set(true);
        said.borrow_mut().clear();
        // A local window that falls behind its driver (the one it had, which watches what it was told) asks for
        // what it shows again (its state, its terminals), not what it watches: nothing more when it is busiest.
        ui.take(&json!({"type": "behind"}), &send);
        let kinds: Vec<Value> = said.borrow().iter().map(|v| v["type"].clone()).collect();
        assert!(kinds.contains(&json!("state")), "{kinds:?}");
        assert!(!kinds.iter().any(|k| ["watch", "stat", "ls"].contains(&k.as_str().unwrap_or(""))), "{kinds:?}");
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        said.borrow_mut().clear();
        ui.take(&json!({"type": "behind"}), &send);
        let all = said.borrow().clone();
        let at = |is: &dyn Fn(&Value) -> bool| all.iter().position(is);
        let watch = at(&|v| v["type"] == "watch").unwrap_or_else(|| panic!("no watch: {all:?}"));
        assert_eq!(all[watch]["files"], json!(["a.rs"]));
        assert_eq!(all[watch]["folders"], json!(["", "src"]));
        // Asked after the watch: what changed before it is found by the asking, what changes after by the watch.
        let stat = at(&|v| v["type"] == "stat").unwrap_or_else(|| panic!("no stat: {all:?}"));
        assert_eq!(all[stat]["paths"], json!(["a.rs"]));
        let ls = at(&|v| v["type"] == "ls" && v["path"] == "src").unwrap_or_else(|| panic!("src not listed: {all:?}"));
        assert!(watch < stat && stat < ls, "{all:?}");
    }

    /// What a slice leaves waits for the next frame drawn, not for a timer that comes due while the slice is laid
    /// out: nothing runs when it is asked for, one timer is armed (for a window that draws no frame), and of the frame
    /// and that timer only the first runs it.
    #[test]
    fn what_a_slice_leaves_waits_for_the_next_frame_and_runs_once() {
        use std::cell::Cell;
        let ran = Rc::new(Cell::new(0));
        let timers = floem::action::timers_armed();
        {
            let ran = ran.clone();
            after_frame()(std::time::Duration::ZERO, Box::new(move || ran.set(ran.get() + 1)));
        }
        assert_eq!((ran.get(), floem::action::timers_armed() - timers), (0, 1), "nothing yet; the fallback armed");
        for (painted_first, n) in [(true, 1), (false, 1)] {
            let ran = Rc::new(Cell::new(0));
            let r = ran.clone();
            let (painted, waited) = first_of(Box::new(move || r.set(r.get() + 1)));
            if painted_first {
                painted();
                waited();
            } else {
                waited();
                painted();
            }
            assert_eq!(ran.get(), n);
        }
    }

    #[test]
    fn what_a_slice_leaves_is_taken_on_the_windows_timer_one_slice_a_frame() {
        use std::cell::{Cell, RefCell};
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        let inbox = inbox::Inbox::default();
        // The moments later, run when the test says a frame has passed.
        let timers: Rc<RefCell<Vec<Then>>> = Rc::default();
        let later: Later = {
            let to = timers.clone();
            Rc::new(move |_, then| to.borrow_mut().push(then))
        };
        // No time at all: a slice takes one message.
        let trigger = take_incoming(ui, send, inbox.clone(), later, std::time::Duration::ZERO);
        let taken = Rc::new(Cell::new(0));
        {
            let taken = taken.clone();
            ext::after("test.slice", move |_, m, _| {
                if m["type"] == "test-slice" {
                    taken.set(taken.get() + 1);
                }
            });
        }
        // Five messages that say five things (none is joined to another).
        for n in 0..5 {
            inbox.put(json!({"type": "test-slice", "n": n}));
        }
        trigger.notify();
        // A message come in before the frame after that slice is drawn calls the window again: it waits for the frame.
        inbox.put(json!({"type": "test-slice", "n": 5}));
        trigger.notify();
        assert_eq!(taken.get(), 1, "not taken before the frame");
        let mut armed = 0;
        let mut each_frame = vec![taken.get()];
        while !timers.borrow().is_empty() {
            let due: Vec<Then> = timers.borrow_mut().drain(..).collect();
            armed += due.len();
            assert_eq!(due.len(), 1, "one timer for what is left");
            let before = taken.get();
            due.into_iter().for_each(|then| then());
            each_frame.push(taken.get() - before);
        }
        println!("6 messages with no time to spare: taken {each_frame:?} a frame, {armed} timers armed");
        assert_eq!(each_frame, [1, 1, 1, 1, 1, 1, 0], "the frame after the last slice finds nothing left");
        assert_eq!(armed, 6, "none armed after a slice that took nothing");
        assert_eq!(inbox.waiting(), 0);
        ext::after("test.slice", |_, _, _| {});
    }
}
