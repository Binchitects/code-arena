//! Saving, as VS Code's: Save, Save All, Save without Formatting and Revert File; the question when a file changed
//! on disk since it was read (Overwrite, Compare); what is done to a file as it is saved (trailing whitespace, the
//! final newlines); auto save (`files.autoSave`); and hot exit (`files.hotExit`): the text of a tab not saved is kept
//! aside by the session a second after typing stops, dropped when it is saved or let go of, and put back into its
//! tab at the next start, as one edit over what is on disk.
//!
//! Exit (File > Exit, the title bar's X, the system's close of the window) asks first whether to stop a turn or jobs
//! that run, then about the changes not saved when hot exit is off or the session has stopped (which keeps nothing
//! aside), then tells the session `quit`: the window goes when the session answers `bye`, once what it started has
//! ended, or BYE_WAIT later, or at once when the session is gone.
//!
//! A save sends `save{path, text, modified}` with the time the file was read, so the session refuses it with
//! `saved{error:"changed"}` when the disk moved since; Overwrite sends it again with `force`. A tab is marked saved
//! only when its text is still what was sent (keys typed while a save is on its way keep it unsaved).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use floem::event::EventListener;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::views::editor::core::xi_rope::Rope;
use floem::views::editor::text::Document;
use floem::views::{Decorators, empty};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::layers::{self, Place};
use crate::settings;
use crate::state::{OnDisk, Send, Tab, Ui};
use crate::widgets::{dialog, toast};

pub const SAVE_ALL: &str = "workbench.action.files.saveAll";
pub const SAVE_WITHOUT_FORMATTING: &str = "workbench.action.files.saveWithoutFormatting";
pub const REVERT: &str = "workbench.action.files.revert";

/// How a tab is saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Asked for (Save, Save All): what is done to a file as it is saved is done first.
    Asked,
    /// Save without Formatting: as it is.
    AsItIs,
    /// Auto save: as it is, and a file changed on disk pauses it rather than asking.
    Auto,
    /// Overwrite: over whatever is on disk now.
    Overwrite,
    /// The Save of Exit's question: as Asked, but not formatted, since the window does not wait for a formatter.
    Exiting,
}

/// What saving keeps while the window is open.
#[derive(Clone, Copy)]
pub struct Saves {
    /// Each file's text as last sent to be saved (by its hash), and whether it was auto save's.
    sent: RwSignal<HashMap<String, (u64, bool)>>,
    /// Each file's text as last kept aside by hot exit: the document's text itself, which an edit makes another (so
    /// a tab not edited since is passed over without its text read).
    backed: RwSignal<HashMap<String, Rope>>,
    /// The texts kept aside at the last exit for files whose tabs are not open yet, put back when they come.
    pending: RwSignal<HashMap<String, String>>,
    /// Whether the kept texts were asked for (once a window).
    asked: RwSignal<bool>,
    /// Whether their answer is still to come.
    waiting: RwSignal<bool>,
    /// The quiet after the last edit that hot exit waits for, and auto save's ("afterDelay").
    backup: RwSignal<Quiet>,
    auto: RwSignal<Quiet>,
    /// The files auto save was paused for, said once each.
    paused: RwSignal<HashSet<String>>,
    /// Exit told the session `quit`: the window goes at its `bye`.
    quitting: RwSignal<bool>,
    /// Exit was told to stop the task that goes on on the host, whose link is down.
    stops_there: RwSignal<bool>,
    /// The window was told to go (once).
    left: RwSignal<bool>,
}

/// How long the window waits for the session's `bye` before it goes all the same.
const BYE_WAIT: Duration = Duration::from_secs(3);

impl crate::ext::State for Saves {
    fn new(ui: Ui) -> Self {
        Saves {
            sent: ui.scope.create_rw_signal(HashMap::new()),
            backed: ui.scope.create_rw_signal(HashMap::new()),
            pending: ui.scope.create_rw_signal(HashMap::new()),
            asked: ui.scope.create_rw_signal(false),
            waiting: ui.scope.create_rw_signal(false),
            backup: ui.scope.create_rw_signal(Quiet::default()),
            auto: ui.scope.create_rw_signal(Quiet::default()),
            paused: ui.scope.create_rw_signal(HashSet::new()),
            quitting: ui.scope.create_rw_signal(false),
            stops_there: ui.scope.create_rw_signal(false),
            left: ui.scope.create_rw_signal(false),
        }
    }
}

/// How long after the last edit hot exit keeps the tabs not saved aside.
const BACKUP_AFTER: Duration = Duration::from_secs(1);

/// The quiet after the last edit, waited for by one timer: armed at the first edit, and when it comes before the
/// last edit is old enough, armed again for what is left (not a timer a key).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Quiet {
    armed: bool,
    last: Option<Instant>,
}

impl Quiet {
    /// An edit at `now`: whether to arm the timer (none is).
    fn edited(&mut self, now: Instant) -> bool {
        self.last = Some(now);
        !std::mem::replace(&mut self.armed, true)
    }

    /// The timer came at `now`: none when the last edit is `wait` old (what waited is done now), else how long to
    /// arm it again for.
    fn due(&mut self, now: Instant, wait: Duration) -> Option<Duration> {
        let left = self.last.map_or(Duration::ZERO, |l| (l + wait).saturating_duration_since(now));
        if left.is_zero() {
            self.armed = false;
            return None;
        }
        Some(left)
    }
}

/// `then` once the edits have been quiet for `wait` (read each time the timer comes), the timer armed for `after`.
fn after_quiet(quiet: RwSignal<Quiet>, after: Duration, wait: Rc<dyn Fn() -> Duration>, then: Rc<dyn Fn()>) {
    floem::action::exec_after(after, move |_| match quiet.try_update(|q| q.due(Instant::now(), wait())) {
        Some(None) => then(),
        Some(Some(left)) => after_quiet(quiet, left, wait, then),
        None => {}
    });
}

fn hash_of(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn tell(ui: Ui, what: impl FnOnce(&Send)) {
    if let Some(send) = ui.out.get_untracked() {
        what(&send);
    }
}

/// The lines' spaces and tabs at their ends taken away (a line's `\r` stays).
pub fn trim_trailing_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let (body, cr) = match line.strip_suffix('\r') {
            Some(b) => (b, "\r"),
            None => (line, ""),
        };
        out.push_str(body.trim_end_matches([' ', '\t']));
        out.push_str(cr);
    }
    out
}

/// The line ending a file uses: `\r\n` when its first line ends so, else `\n`.
fn eol_of(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if at > 0 && text.as_bytes()[at - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

/// A file that is not empty made to end with a newline.
pub fn insert_final_newline(text: &str) -> String {
    if text.is_empty() || text.ends_with('\n') {
        return text.to_string();
    }
    format!("{text}{}", eol_of(text))
}

/// The newlines after the last one at the end of a file taken away.
pub fn trim_final_newlines(text: &str) -> String {
    let body = text.trim_end_matches(['\n', '\r']);
    if body.len() == text.len() {
        return text.to_string();
    }
    format!("{body}{}", eol_of(text))
}

/// One of what is done to a file as it is saved: its text before, its text after.
type Step = fn(&str) -> String;

/// What is done to a file as it is saved, in VS Code's order, each by its setting (a language's own value wins).
fn participants(ui: Ui, tab: &Tab) {
    let lang = crate::language::of(ui, &tab.file);
    let steps: [(bool, Step); 3] = [
        (settings::now(ui, "files.trimTrailingWhitespace", lang) == true, trim_trailing_whitespace),
        (settings::now(ui, "files.insertFinalNewline", lang) == true, insert_final_newline),
        (settings::now(ui, "files.trimFinalNewlines", lang) == true, trim_final_newlines),
    ];
    for (on, step) in steps {
        if on {
            // One edit a step: each is undone by itself.
            let old = tab.text();
            let new = step(&old);
            if new != old {
                ui.edit_to(tab, &new);
            }
        }
    }
}

/// A tab saved: a file's text sent with when it was read, a tab of a kind its kind's way.
pub fn save(ui: Ui, path: &str, send: &Send, how: How) {
    let Some(tab) = ui.tab(path) else { return };
    if tab.kind.is_some() {
        crate::editor::kinds::save(ui, send, &tab);
        return;
    }
    if !tab.is_file() {
        return;
    }
    if matches!(how, How::Asked | How::Exiting) {
        participants(ui, &tab);
    }
    // Format on save (`format.rs`) sends the file itself once its formatter answered, or its time is up.
    if how == How::Asked && crate::format::before_save(ui, &tab, send) {
        return;
    }
    write(ui, path, send, how);
}

/// A file tab's text sent to be saved as it is now, with when it was read: what `save` ends with, after what is
/// done to a file as it is saved.
pub fn write(ui: Ui, path: &str, send: &Send, how: How) {
    let Some(tab) = ui.tab(path).filter(|t| t.is_file()) else { return };
    let text = tab.text();
    ui.state::<Saves>().sent.update(|s| {
        s.insert(path.to_string(), (hash_of(&text), how == How::Auto));
    });
    // Written with the file's line ending (`indent.rs`), which its document cannot change.
    let mut m = json!({"type": "save", "path": path, "text": crate::indent::written(ui, path, text.clone())});
    if let Some(at) = ui.modified.with_untracked(|k| k.get(path).copied()) {
        m["modified"] = json!(at);
    }
    if how == How::Overwrite {
        m["force"] = json!(true);
    }
    send(m);
}

/// The paths of the file tabs with changes not saved.
fn dirty_files(ui: Ui) -> Vec<String> {
    ui.tabs.with_untracked(|t| {
        t.iter().filter(|t| t.is_file() && t.dirty.get_untracked()).map(|t| t.path.clone()).collect()
    })
}

/// Save All: every tab with changes not saved, files and tabs of a kind.
pub fn save_all(ui: Ui, send: &Send) {
    let all: Vec<String> =
        ui.tabs.with_untracked(|t| t.iter().filter(|t| t.dirty.get_untracked()).map(|t| t.path.clone()).collect());
    for p in all {
        save(ui, &p, send, How::Asked);
    }
}

/// Auto save of these files; one changed on disk is left (and said once) until the person chooses.
fn auto_save(ui: Ui, paths: Vec<String>) {
    let s = ui.state::<Saves>();
    tell(ui, |send| {
        for p in paths {
            if ui.on_disk.with_untracked(|d| d.contains_key(&p)) {
                if !s.paused.with_untracked(|x| x.contains(&p)) {
                    s.paused.update(|x| {
                        x.insert(p.clone());
                    });
                    toast::warning(ui, &format!("Auto save is paused for {}: it changed on disk.", name_of(&p)));
                }
                continue;
            }
            save(ui, &p, send, How::Auto);
        }
    });
}

/// What the person let go of in a tab (Don't Save, Revert): what hot exit kept of it goes too.
pub fn discarded(ui: Ui, path: &str, send: &Send) {
    let s = ui.state::<Saves>();
    if s.backed.with_untracked(|b| b.contains_key(path)) {
        s.backed.update(|b| {
            b.remove(path);
        });
    }
    send(json!({"type": "backup_drop", "path": path}));
}

/// Whether the texts not saved are kept aside for the next start: hot exit is on, and the session that keeps them
/// is there (once it has stopped, or while the link to its host is down, what is sent reaches nobody).
fn hot_exit(ui: Ui) -> bool {
    settings::now(ui, "files.hotExit", None) != "off" && !cut_off(ui)
}

/// Whether what the window sends reaches no session now: it has stopped, or the window is on a host whose link is
/// down.
fn cut_off(ui: Ui) -> bool {
    crate::banners::session_stopped(ui) || crate::remote::link_down(ui)
}

/// Hot exit: the text of each tab not saved that changed since it was last kept aside, sent to be kept.
fn back_up(ui: Ui) {
    if !hot_exit(ui) {
        return;
    }
    let s = ui.state::<Saves>();
    tell(ui, |send| {
        for p in dirty_files(ui) {
            let Some(tab) = ui.tab(&p) else { continue };
            let text = tab.doc.text();
            if s.backed.with_untracked(|b| b.get(&p).is_none_or(|kept| !kept.ptr_eq(&text))) {
                let whole = text.to_string();
                s.backed.update(|b| {
                    b.insert(p.clone(), text);
                });
                send(json!({"type": "backup", "path": p, "text": whole}));
            }
        }
    });
}

/// A text kept at the last exit put back into its tab, as one edit over what is on disk.
fn put_back(ui: Ui, tab: &Tab, text: &str, send: &Send) {
    if tab.text() == text {
        send(json!({"type": "backup_drop", "path": tab.path}));
        return;
    }
    ui.edit_to(tab, text);
    ui.state::<Saves>().backed.update(|b| {
        b.insert(tab.path.clone(), tab.doc.text());
    });
}

/// The open files asked how they are on disk now: those changed are read again or said to have changed.
fn stat_open(ui: Ui) {
    let paths: Vec<String> =
        ui.tabs.with_untracked(|t| t.iter().filter(|t| crate::on_disk_too(t)).map(|t| t.file.clone()).collect());
    if !paths.is_empty() {
        tell(ui, |send| send(json!({"type": "stat", "paths": paths})));
    }
}

/// A view that takes no room: it hears the window go behind (auto save, hot exit at once), come back (the open
/// files looked at on disk) and close (what is not kept aside yet sent, as far as it goes before the exit).
fn watcher(ui: Ui, _send: Send) -> AnyView {
    empty()
        .on_event_cont(EventListener::WindowLostFocus, move |_| {
            back_up(ui);
            let mode = settings::now(ui, "files.autoSave", None);
            if mode == "onWindowChange" || mode == "onFocusChange" {
                auto_save(ui, dirty_files(ui));
            }
        })
        .on_event_cont(EventListener::WindowGotFocus, move |_| stat_open(ui))
        .on_event_cont(EventListener::WindowClosed, move |_| back_up(ui))
        .style(|s| s.absolute().width(0.0).height(0.0))
        .into_any()
}

/// Exit: with a turn or jobs running, asked first whether to stop them; then `exit_saving`. Once the session was
/// told `quit`, another Exit (a second Alt+F4) does nothing more.
fn exit(ui: Ui, send: &Send) {
    if ui.state::<Saves>().quitting.get_untracked() {
        return;
    }
    if let Some((host, minutes)) = crate::remote::goes_on(ui) {
        exit_while_down(ui, send, &host, minutes);
        return;
    }
    // The agent's commands, and the background tasks this Code Arena runs: they stop with it.
    let tasks = ui.state::<crate::jobs::Jobs>().items.with_untracked(|all| {
        all.iter().filter(|j| j.kind == "sub-agent" && !j.elsewhere && crate::automation::at_work(j)).count()
    });
    let (running, jobs) = (ui.running.get_untracked(), ui.jobs.with_untracked(Vec::len) + tasks);
    if !(running || jobs > 0) || crate::banners::session_stopped(ui) {
        exit_saving(ui, send);
        return;
    }
    let send = send.clone();
    let ask = dialog::ask(&running_question(running, jobs))
        .detail("Code Arena stops them as it closes, with what they started.")
        .kind(dialog::Kind::Warning)
        .button("Stop and Exit");
    // The PET that stays says how the work stands, and brings the window back.
    let ask = if crate::pet::is_away(ui) { ask.button("Keep Working in the Background") } else { ask };
    ask.open(ui, move |a| match a.button {
        Some(0) => exit_saving(ui, &send),
        Some(1) => crate::pet::to_background(ui),
        _ => {}
    });
}

/// Exit while the link to the host is down and the task goes on there: whether it is left to, or stopped as soon as the
/// host answers (this computer brings the Stop there once the window has gone).
fn exit_while_down(ui: Ui, send: &Send, host: &str, minutes: u64) {
    let send = send.clone();
    let most = crate::remote::minutes_words(minutes);
    dialog::ask(&format!("The task on {host} goes on. Open its session there to see it."))
        .detail(&format!(
            "The link to {host} is down. Without a window the task works on for up to {most}, \
                          and a window on {host} opened here meanwhile offers it."
        ))
        .kind(dialog::Kind::Warning)
        .button("Let It Go On")
        .button("Stop It as Soon as the Host Answers")
        .open(ui, move |a| match a.button {
            // The link came back while this was asked: the window's `quit` now reaches the host and ends the task
            // there. Left to go on it cannot be, so the person is asked what Exit asks of a task that runs.
            Some(0) if crate::remote::goes_on(ui).is_none() => exit(ui, &send),
            Some(n @ (0 | 1)) => {
                ui.state::<Saves>().stops_there.set(n == 1);
                exit_saving(ui, &send);
            }
            _ => {}
        });
}

/// What Exit asks when a turn or jobs run.
fn running_question(running: bool, jobs: usize) -> String {
    let jobs_run = match jobs {
        1 => "a job is running".to_string(),
        n => format!("{n} jobs are running"),
    };
    match (running, jobs) {
        (true, 0) => "An answer is being written. Do you want to stop it and exit?".into(),
        (true, _) => format!("An answer is being written and {jobs_run}. Do you want to stop them and exit?"),
        (false, 1) => "A job is running. Do you want to stop it and exit?".into(),
        (false, _) => format!("{}. Do you want to stop them and exit?", capital(&jobs_run)),
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Exit's changes not saved: with hot exit on, what is not kept aside yet is sent; with it off, asked first. When the
/// session has stopped nothing can be saved or kept aside, and Exit says so before the changes go. Then `quit`.
fn exit_saving(ui: Ui, send: &Send) {
    let dirty = dirty_files(ui);
    if dirty.is_empty() {
        quit(ui, send);
        return;
    }
    if hot_exit(ui) {
        back_up(ui);
        quit(ui, send);
        return;
    }
    if cut_off(ui) {
        let what = match dirty.as_slice() {
            [one] => format!("your changes to {}", name_of(one)),
            _ => format!("your changes to {} files", dirty.len()),
        };
        let (title, detail) = match crate::remote::host(ui).filter(|_| !crate::banners::session_stopped(ui)) {
            Some(host) => (
                format!("The link to {host} is down: {what} cannot be saved."),
                "Wait for it to connect again (or Reconnect), or copy what you want to keep before you exit.",
            ),
            None => (
                format!("Code Arena's session has stopped: {what} cannot be saved."),
                "Copy what you want to keep before you exit.",
            ),
        };
        dialog::ask(&title)
            .detail(detail)
            .kind(dialog::Kind::Warning)
            .button("Exit Without Saving")
            .destructive()
            .open(ui, move |a| {
                if a.button == Some(0) {
                    leave(ui);
                }
            });
        return;
    }
    let send = send.clone();
    let what = match dirty.as_slice() {
        [one] => name_of(one).to_string(),
        _ => format!("the following {} files", dirty.len()),
    };
    let detail = match dirty.len() {
        1 => "Your changes will be lost if you don't save them.".to_string(),
        _ => {
            let names: Vec<&str> = dirty.iter().map(|p| name_of(p)).collect();
            format!("{}\n\nYour changes will be lost if you don't save them.", names.join("\n"))
        }
    };
    dialog::ask(&format!("Do you want to save the changes you made to {what}?"))
        .detail(&detail)
        .button(if dirty.len() == 1 { "Save" } else { "Save All" })
        .button("Don't Save")
        .open(ui, move |a| match a.button {
            Some(0) => {
                for p in &dirty {
                    save(ui, p, &send, How::Exiting);
                }
                quit(ui, &send);
            }
            Some(1) => {
                for p in &dirty {
                    discarded(ui, p, &send);
                }
                quit(ui, &send);
            }
            _ => {}
        });
}

/// The session told the IDE ends (`quit`), after the saves and backups Exit sent, which it answers first: the window
/// goes at its `bye`, when it is gone, or BYE_WAIT later; at once when it has stopped already.
fn quit(ui: Ui, send: &Send) {
    let s = ui.state::<Saves>();
    if s.quitting.get_untracked() {
        return;
    }
    s.quitting.set(true);
    stop_there(ui);
    if crate::banners::session_stopped(ui) {
        leave(ui);
        return;
    }
    send(json!({"type": "quit"}));
    floem::action::exec_after(BYE_WAIT, move |_| leave(ui));
}

/// The window's process told to bring the host the Stop the person chose, once.
fn stop_there(ui: Ui) {
    let s = ui.state::<Saves>();
    if s.stops_there.get_untracked() {
        s.stops_there.set(false);
        tell(ui, |send| send(json!({"type": "remote_stop"})));
    }
}

/// The window goes, with every window of the app.
fn leave(ui: Ui) {
    let s = ui.state::<Saves>();
    if !s.left.get_untracked() {
        stop_there(ui);
        s.left.set(true);
        floem::quit_app();
    }
}

/// VS Code's question when a save found the file changed on disk since it was read.
fn ask_conflict(ui: Ui, path: &str) {
    let path = path.to_string();
    dialog::ask(&format!("Failed to save '{}': The content of the file is newer.", name_of(&path)))
        .detail("Please compare your version with the file contents or overwrite the content of the file with your changes.")
        .button("Overwrite")
        .button("Compare")
        .open(ui, move |a| {
            // A close waiting for this save goes on only with Overwrite.
            if a.button != Some(0) && ui.close_saved.with_untracked(|c| c.as_deref() == Some(path.as_str())) {
                ui.close_saved.set(None);
            }
            match a.button {
                Some(0) => tell(ui, |send| save(ui, &path, send, How::Overwrite)),
                Some(1) => tell(ui, |send| {
                    use crate::compare::{Source, open};
                    open(ui, send, Source::Saved(path.clone()), Source::Live(path.clone()));
                }),
                _ => {}
            }
        });
}

/// What it adds to the window's registries, once at start: the commands, the File menu's items, Exit asking
/// first, what hears the window, and the timers of hot exit and auto save.
pub fn register(ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::menus::{Menu, add as menu, item};
    add(command(SAVE_ALL, "File", "Save All", save_all).keys("Ctrl+K S"));
    add(command(SAVE_WITHOUT_FORMATTING, "File", "Save without Formatting", |ui, send| {
        if let Some(p) = ui.active.get_untracked() {
            save(ui, &p, send, How::AsItIs);
        }
    })
    .keys("Ctrl+K Ctrl+Shift+S"));
    add(command(REVERT, "File", "Revert File", |ui, send| {
        if let Some(p) = ui.active.get_untracked().filter(|p| ui.tab(p).is_some_and(|t| t.is_file())) {
            ui.take_disk(&p, send);
        }
    }));
    add(command(crate::workbench::QUIT, "File", "Exit", exit).hidden());
    let bar = Menu::TitleBar;
    menu(bar(crate::menus::FILE), item(SAVE_ALL).group("1_save"));
    menu(bar(crate::menus::FILE), item(REVERT).group("2_close"));
    layers::add(Place::Over, "save.watch", 0, watcher);
    let s = ui.state::<Saves>();
    // A second after the last edit the tabs not saved are kept aside, and after files.autoSaveDelay auto save
    // ("afterDelay") saves them: one timer each for the edits before (`Quiet`). Nothing more is done per key.
    let auto_wait =
        move || Duration::from_millis(settings::now(ui, "files.autoSaveDelay", None).as_u64().unwrap_or(1000));
    ui.scope.create_effect(move |first: Option<()>| {
        ui.edited.with(|_| ());
        if first.is_none() {
            return;
        }
        let now = Instant::now();
        if s.backup.try_update(|q| q.edited(now)) == Some(true) {
            after_quiet(s.backup, BACKUP_AFTER, Rc::new(|| BACKUP_AFTER), Rc::new(move || back_up(ui)));
        }
        if settings::now(ui, "files.autoSave", None) == "afterDelay"
            && s.auto.try_update(|q| q.edited(now)) == Some(true)
        {
            let save = move || {
                if settings::now(ui, "files.autoSave", None) == "afterDelay" {
                    auto_save(ui, dirty_files(ui));
                }
            };
            after_quiet(s.auto, auto_wait(), Rc::new(auto_wait), Rc::new(save));
        }
    });
    // "onFocusChange": the editor left is saved.
    ui.scope.create_effect(move |before: Option<Option<String>>| {
        let now = ui.active.get();
        if let Some(Some(left)) = before
            && now.as_ref() != Some(&left)
            && settings::now(ui, "files.autoSave", None) == "onFocusChange"
            && ui.tab(&left).is_some_and(|t| t.is_file() && t.dirty.get_untracked())
        {
            auto_save(ui, vec![left]);
        }
        now
    });
    // Once the folder's tabs are asked for again, so are the texts kept at the last exit.
    crate::ext::after("save", after);
}

/// After the window took a message in: the kept texts asked for once the session said its state, and one put back
/// once its file's tab is there.
fn after(ui: Ui, m: &Value, send: &Send) {
    let s = ui.state::<Saves>();
    match m["type"].as_str().unwrap_or("") {
        "state" if !s.asked.get_untracked() => {
            s.asked.set(true);
            if settings::now(ui, "files.hotExit", None) != "off" {
                s.waiting.set(true);
                send(json!({"type": "backups"}));
            }
        }
        "file" if m["error"].is_null() => {
            let path = m["path"].as_str().unwrap_or("");
            if let Some(text) = s.pending.with_untracked(|p| p.get(path).cloned()) {
                s.pending.update(|p| {
                    p.remove(path);
                });
                if let Some(tab) = ui.tab(path) {
                    put_back(ui, &tab, &text, send);
                }
            }
        }
        _ => {}
    }
}

/// The session's messages of saving taken in: a save's answer, the texts kept at the last exit, an agent's edit
/// (the open files looked at on disk at once). A kept text's file that cannot be read is taken away from the rest
/// of the window (it is not opened as a tab that says why); nothing else is.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let s = ui.state::<Saves>();
    let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
    match m["type"].as_str().unwrap_or("") {
        "saved" => saved(ui, m),
        // The session has ended what it started, or is gone: the window Exit kept open goes.
        "bye" | "driver_stopped" if s.quitting.get_untracked() => leave(ui),
        // The process was asked to stop (a TERM, an INT or a HUP): Exit with nothing asked; what is not saved is kept
        // aside when hot exit is on, as at Exit.
        "stop_asked" => {
            back_up(ui);
            quit(ui, send);
        }
        // Only the answer to this window's own asking, once: another would put older texts over newer typing.
        "backups" if s.waiting.get_untracked() => {
            s.waiting.set(false);
            for file in m["unreadable"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                toast::warning(ui, &format!("Unsaved changes kept aside cannot be read: {file}"));
            }
            for it in m["items"].as_array().into_iter().flatten() {
                let (Some(path), Some(kept)) = (it["path"].as_str(), it["text"].as_str()) else { continue };
                match ui.tab(path).filter(|t| t.is_file()) {
                    Some(tab) => put_back(ui, &tab, kept, send),
                    None => {
                        s.pending.update(|p| {
                            p.insert(path.to_string(), kept.to_string());
                        });
                        send(json!({"type": "open", "path": path}));
                    }
                }
            }
        }
        "file" if m["error"].is_string() => {
            let path = text("path");
            if s.pending.with_untracked(|p| p.contains_key(&path)) {
                s.pending.update(|p| {
                    p.remove(&path);
                });
                toast::warning(ui, &format!("Could not restore your changes to {path}: {}", text("error")));
                return true;
            }
        }
        // The agent wrote a file: an open one is read again now, not at the next look.
        "tool_end"
            if m["ok"] == true
                && matches!(m["name"].as_str(), Some("edit_file" | "write_file" | "notebook_edit" | "code_change")) =>
        {
            stat_open(ui)
        }
        _ => {}
    }
    false
}

/// A save's answer: the tab marked saved when its text is still what was sent; a file changed on disk since it was
/// read asked about (or auto save paused for it); another error said.
fn saved(ui: Ui, m: &Value) {
    let s = ui.state::<Saves>();
    let path = m["path"].as_str().unwrap_or("").to_string();
    let sent = s.sent.with_untracked(|x| x.get(&path).copied());
    if sent.is_some() {
        s.sent.update(|x| {
            x.remove(&path);
        });
    }
    let closing = ui.close_saved.with_untracked(|c| c.as_deref() == Some(path.as_str()));
    match m["error"].as_str() {
        Some("changed") => {
            ui.on_disk.update(|d| {
                d.insert(path.clone(), OnDisk::Changed);
            });
            match sent {
                Some((_, true)) => auto_save(ui, vec![path]),
                _ => ask_conflict(ui, &path),
            }
        }
        Some(e) => {
            if closing {
                ui.close_saved.set(None);
            }
            ui.message.set(format!("Could not save {path}: {e}"))
        }
        None => {
            let tab = ui.tab(&path);
            // Keys typed while the save was on its way: still not saved.
            let same = match (&tab, sent) {
                (Some(t), Some((h, _))) => hash_of(&t.text()) == h,
                _ => true,
            };
            if let Some(t) = &tab
                && same
            {
                t.dirty.set(false);
            }
            if let Some(at) = m["modified"].as_u64() {
                ui.modified.update(|k| {
                    k.insert(path.clone(), at);
                });
            }
            ui.forget_on_disk(&path);
            if s.paused.with_untracked(|x| x.contains(&path)) {
                s.paused.update(|x| {
                    x.remove(&path);
                });
            }
            // The session dropped what hot exit kept of it.
            if s.backed.with_untracked(|b| b.contains_key(&path)) {
                s.backed.update(|b| {
                    b.remove(&path);
                });
            }
            ui.message.set(String::new());
            if closing && same {
                ui.close_saved.set(None);
                ui.close_now(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use floem::views::editor::core::editor::EditType;
    use floem::views::editor::core::selection::Selection;
    use std::cell::RefCell;

    /// Keys typed one after another: one timer for them all, armed again for what is left of the quiet when it
    /// comes before the last key is old enough (not a timer a key).
    #[test]
    fn keys_typed_one_after_another_wait_on_one_timer_for_the_quiet_after_the_last() {
        let mut q = Quiet::default();
        let (at, ms) = (Instant::now(), Duration::from_millis);
        assert!(q.edited(at), "the first key arms it");
        assert!((1..50).all(|n| !q.edited(at + ms(n * 10))), "none for the keys after it");
        // It comes a second after the first key: the last was 490 ms after it, so it waits that long again.
        assert_eq!(q.due(at + ms(1000), BACKUP_AFTER), Some(ms(490)));
        assert_eq!(q.due(at + ms(1490), BACKUP_AFTER), None, "quiet: done, and the next key arms it again");
        assert!(q.edited(at + ms(2000)));
    }

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v: Value| to.borrow_mut().push(v));
        ui.out.set(Some(send.clone()));
        (ui, send, asked)
    }

    fn of(asked: &Rc<RefCell<Vec<Value>>>, kind: &str) -> Vec<Value> {
        asked.borrow().iter().filter(|m| m["type"] == kind).cloned().collect()
    }

    fn type_in(ui: Ui, path: &str, text: &str) {
        ui.tab(path).expect("open").doc.edit_single(Selection::caret(0), text, EditType::InsertChars);
    }

    #[test]
    fn a_save_says_when_the_file_was_read_and_a_refused_one_is_asked_about_then_overwritten() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "mine ");
        // Read again meanwhile (asked for once more): its time is not taken while the tab has its own changes.
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "theirs\n", "modified": 9}), &send);
        save(ui, "a.rs", &send, How::AsItIs);
        assert_eq!(of(&asked, "save").last().expect("sent")["modified"], 5);
        ui.take(&json!({"type": "saved", "path": "a.rs", "error": "changed", "modified": 9}), &send);
        assert!(ui.tab("a.rs").expect("open").dirty.get_untracked(), "not saved");
        assert_eq!(ui.on_disk.get_untracked().get("a.rs"), Some(&OnDisk::Changed));
        assert!(dialog::is_open(ui), "asked: Overwrite or Compare");
        dialog::cancel(ui);
        save(ui, "a.rs", &send, How::Overwrite);
        assert_eq!(of(&asked, "save").last().expect("sent")["force"], true);
        ui.take(&json!({"type": "saved", "path": "a.rs", "modified": 10}), &send);
        assert!(!ui.tab("a.rs").expect("open").dirty.get_untracked());
        assert!(ui.on_disk.get_untracked().is_empty());
        assert_eq!(ui.modified.get_untracked().get("a.rs"), Some(&10));
    }

    #[test]
    fn keys_typed_while_a_save_is_on_its_way_keep_the_tab_unsaved() {
        let (ui, send, _) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "x");
        save(ui, "a.rs", &send, How::Auto);
        type_in(ui, "a.rs", "y");
        ui.take(&json!({"type": "saved", "path": "a.rs", "modified": 6}), &send);
        assert!(ui.tab("a.rs").expect("open").dirty.get_untracked());
        save(ui, "a.rs", &send, How::Auto);
        ui.take(&json!({"type": "saved", "path": "a.rs", "modified": 7}), &send);
        assert!(!ui.tab("a.rs").expect("open").dirty.get_untracked());
    }

    #[test]
    fn auto_save_refused_for_a_file_changed_on_disk_pauses_without_asking() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "x");
        save(ui, "a.rs", &send, How::Auto);
        ui.take(&json!({"type": "saved", "path": "a.rs", "error": "changed", "modified": 9}), &send);
        assert!(!dialog::is_open(ui));
        assert_eq!(ui.on_disk.get_untracked().get("a.rs"), Some(&OnDisk::Changed));
        let n = of(&asked, "save").len();
        auto_save(ui, vec!["a.rs".into()]);
        assert_eq!(of(&asked, "save").len(), n, "paused while the file differs on disk");
    }

    #[test]
    fn a_text_kept_at_the_last_exit_comes_back_into_its_tab_as_one_undo() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        after(ui, &json!({"type": "state"}), &send);
        assert_eq!(of(&asked, "backups").len(), 1, "asked for once");
        after(ui, &json!({"type": "state"}), &send);
        assert_eq!(of(&asked, "backups").len(), 1);
        ui.take(
            &json!({"type": "backups", "items": [
                {"path": "a.rs", "text": "one, changed\n"},
                {"path": "b.rs", "text": "b, changed\n"},
                {"path": "gone.rs", "text": "lost\n"},
            ]}),
            &send,
        );
        let a = ui.tab("a.rs").expect("open");
        assert_eq!(a.text(), "one, changed\n");
        assert!(a.dirty.get_untracked());
        // Another window's answer, later: not put over what is typed since.
        type_in(ui, "a.rs", "new ");
        ui.take(&json!({"type": "backups", "items": [{"path": "a.rs", "text": "old\n"}]}), &send);
        assert_eq!(a.text(), "new one, changed\n");
        // The others are opened, and put back once they come.
        assert!(of(&asked, "open").iter().any(|m| m["path"] == "b.rs"));
        let b = json!({"type": "file", "path": "b.rs", "text": "b\n", "modified": 5});
        ui.take(&b, &send);
        after(ui, &b, &send);
        let tab = ui.tab("b.rs").expect("open");
        assert_eq!(tab.text(), "b, changed\n");
        assert!(tab.dirty.get_untracked());
        // One that cannot be read is said, not opened as a tab.
        ui.take(&json!({"type": "file", "path": "gone.rs", "error": "not found"}), &send);
        assert!(ui.tab("gone.rs").is_none());
        // Let go of (Don't Save): what was kept goes too.
        ui.close_now("a.rs");
        assert!(of(&asked, "backup_drop").iter().any(|m| m["path"] == "a.rs"));
    }

    #[test]
    fn exit_tells_the_session_quit_once_and_the_window_goes_at_its_bye() {
        let (ui, send, asked) = window();
        let timers = floem::action::timers_armed();
        exit(ui, &send);
        assert_eq!(of(&asked, "quit").len(), 1);
        assert!(!ui.state::<Saves>().left.get_untracked(), "it waits for the session");
        assert_eq!(floem::action::timers_armed(), timers + 1, "and for BYE_WAIT at most");
        // A second close while the session ends asks nothing and says nothing more.
        exit(ui, &send);
        assert_eq!(of(&asked, "quit").len(), 1);
        assert!(!dialog::is_open(ui));
        ui.take(&json!({"type": "bye"}), &send);
        assert!(ui.state::<Saves>().left.get_untracked());
    }

    #[test]
    fn a_bye_or_a_stop_the_window_did_not_wait_for_does_not_close_it_and_a_stop_while_it_waits_does() {
        let (ui, send, _) = window();
        ui.take(&json!({"type": "bye"}), &send);
        assert!(!ui.state::<Saves>().left.get_untracked());
        let (ui, send, asked) = window();
        exit(ui, &send);
        assert_eq!(of(&asked, "quit").len(), 1);
        ui.take(&json!({"type": "driver_stopped"}), &send);
        assert!(ui.state::<Saves>().left.get_untracked(), "the session is gone: nothing more to wait for");
    }

    #[test]
    fn a_stop_asked_of_the_process_quits_with_nothing_asked_and_the_window_goes_at_its_bye() {
        let (ui, send, asked) = window();
        ui.running.set(true);
        ui.take(&json!({"type": "stop_asked"}), &send);
        assert!(!dialog::is_open(ui), "a signal asks nothing, a turn running or not");
        assert_eq!(of(&asked, "quit").len(), 1);
        ui.take(&json!({"type": "stop_asked"}), &send);
        assert_eq!(of(&asked, "quit").len(), 1, "once");
        ui.take(&json!({"type": "bye"}), &send);
        assert!(ui.state::<Saves>().left.get_untracked());
    }

    #[test]
    fn exit_asks_first_while_a_background_task_of_its_own_runs_and_not_for_another_windows() {
        let task = |more: Value| {
            let mut j = json!({"id": "sub-agent:s/yours-1", "kind": "sub-agent", "state": "running"});
            j.as_object_mut().expect("a job").extend(more.as_object().expect("more").clone());
            json!({"type": "jobs", "items": [j]})
        };
        for (more, asks) in
            [(json!({}), true), (json!({"state": "waiting"}), true), (json!({"elsewhere": true}), false)]
        {
            let (ui, send, _) = window();
            ui.take(&task(more.clone()), &send);
            exit(ui, &send);
            assert_eq!(dialog::is_open(ui), asks, "{more}");
            dialog::cancel(ui);
        }
    }

    #[test]
    fn exit_asks_first_while_a_turn_or_jobs_run_and_quits_only_when_told_to_stop_them() {
        let (ui, send, asked) = window();
        ui.running.set(true);
        ui.jobs.set(vec![(2, "npm run dev".into())]);
        exit(ui, &send);
        assert!(dialog::is_open(ui));
        assert!(of(&asked, "quit").is_empty());
        dialog::cancel(ui);
        assert!(of(&asked, "quit").is_empty(), "cancelled: the IDE goes on");
        exit(ui, &send);
        dialog::choose(ui, 0);
        assert_eq!(of(&asked, "quit").len(), 1, "Stop and Exit");
        assert_eq!(
            running_question(true, 1),
            "An answer is being written and a job is running. Do you want to stop them and exit?"
        );
        assert_eq!(running_question(true, 0), "An answer is being written. Do you want to stop it and exit?");
        assert_eq!(running_question(false, 1), "A job is running. Do you want to stop it and exit?");
        assert_eq!(running_question(false, 3), "3 jobs are running. Do you want to stop them and exit?");
    }

    #[test]
    fn once_the_session_has_stopped_nothing_is_kept_aside_and_exit_says_the_changes_cannot_be_saved() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "x");
        ui.running.set(true);
        ui.take(&json!({"type": "driver_stopped"}), &send);
        back_up(ui);
        assert!(of(&asked, "backup").is_empty(), "hot exit is off: nothing would keep it");
        exit(ui, &send);
        // Asked about the changes, not about the turn the session can no longer stop.
        assert!(dialog::is_open(ui));
        dialog::choose(ui, 0);
        assert!(of(&asked, "backup").is_empty() && of(&asked, "save").is_empty() && of(&asked, "quit").is_empty());
        assert!(ui.state::<Saves>().left.get_untracked(), "Exit Without Saving");
    }

    #[test]
    fn while_the_link_to_the_host_is_down_nothing_is_kept_aside_and_exit_says_the_changes_cannot_be_saved() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "x");
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "lost", "retry_in": 4}), &send);
        back_up(ui);
        assert!(of(&asked, "backup").is_empty(), "it would reach no session");
        exit(ui, &send);
        // Not closed on the process's `bye`: the person is asked first.
        assert!(dialog::is_open(ui));
        assert!(of(&asked, "quit").is_empty());
        dialog::choose(ui, 1);
        assert!(!ui.state::<Saves>().left.get_untracked(), "cancelled: the window stays, its text with it");
        // Once the link is up again, Exit keeps it aside and quits as it does on this computer.
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        exit(ui, &send);
        assert_eq!(of(&asked, "backup").len(), 1);
        assert_eq!(of(&asked, "quit").len(), 1);
    }

    #[test]
    fn exit_while_the_task_goes_on_without_its_link_leaves_it_or_has_it_stopped_once_the_host_answers() {
        let down = json!({"type": "remote_link", "host": "dev@box", "state": "lost", "keeps_min": 60});
        for (button, stops) in [(0, 0), (1, 1)] {
            let (ui, send, asked) = window();
            ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
            ui.running.set(true);
            ui.take(&down, &send);
            exit(ui, &send);
            assert!(dialog::is_open(ui));
            assert!(of(&asked, "quit").is_empty());
            dialog::cancel(ui);
            assert!(of(&asked, "quit").is_empty() && of(&asked, "remote_stop").is_empty(), "cancelled: it stays");
            exit(ui, &send);
            dialog::choose(ui, button);
            assert_eq!(of(&asked, "remote_stop").len(), stops);
            assert_eq!(of(&asked, "quit").len(), 1);
            // The process hears of the Stop before it hears that the window goes.
            assert_eq!(asked.borrow().last().expect("said")["type"], "quit");
        }
        // The link is back before the answer: a task left to go on would be ended by this window's `quit`, so that is
        // asked first, as of any task that runs.
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        ui.running.set(true);
        ui.take(&down, &send);
        exit(ui, &send);
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        dialog::choose(ui, 0);
        assert!(of(&asked, "quit").is_empty(), "it would have ended the task that was to go on");
        assert!(dialog::is_open(ui), "Stop and Exit is asked");
        dialog::choose(ui, 0);
        assert_eq!((of(&asked, "quit").len(), of(&asked, "remote_stop").len()), (1, 0));
        // Told to stop it, the window's `quit` does that now.
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        ui.running.set(true);
        ui.take(&down, &send);
        exit(ui, &send);
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        dialog::choose(ui, 1);
        assert_eq!(of(&asked, "quit").len(), 1);
        // Nothing goes on there: asked as before.
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "remote_link", "host": "dev@box", "state": "lost"}), &send);
        exit(ui, &send);
        assert!(!dialog::is_open(ui));
        assert_eq!(of(&asked, "quit").len(), 1);
    }

    #[test]
    fn what_is_kept_aside_is_each_text_not_saved_once() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        ui.take(&json!({"type": "file", "path": "b.rs", "text": "b\n", "modified": 5}), &send);
        type_in(ui, "a.rs", "x");
        back_up(ui);
        back_up(ui);
        let kept = of(&asked, "backup");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0], json!({"type": "backup", "path": "a.rs", "text": "xone\n"}));
        type_in(ui, "a.rs", "y");
        back_up(ui);
        assert_eq!(of(&asked, "backup").len(), 2);
    }

    #[test]
    fn save_all_saves_every_tab_not_saved() {
        let (ui, send, asked) = window();
        for p in ["a.rs", "b.rs", "c.rs"] {
            ui.take(&json!({"type": "file", "path": p, "text": "x\n", "modified": 5}), &send);
        }
        type_in(ui, "a.rs", "1");
        type_in(ui, "c.rs", "3");
        save_all(ui, &send);
        let saved: Vec<Value> = of(&asked, "save").iter().map(|m| m["path"].clone()).collect();
        assert_eq!(saved, vec![json!("a.rs"), json!("c.rs")]);
    }

    #[test]
    fn trailing_whitespace_goes_from_each_line_and_line_ends_stay() {
        assert_eq!(trim_trailing_whitespace("a  \nb\t\n  c \n"), "a\nb\n  c\n");
        assert_eq!(trim_trailing_whitespace("a \r\nb\t \r\n"), "a\r\nb\r\n");
        assert_eq!(trim_trailing_whitespace("x  "), "x");
        assert_eq!(trim_trailing_whitespace(""), "");
    }

    #[test]
    fn a_final_newline_is_put_in_the_file_s_own_line_ending() {
        assert_eq!(insert_final_newline("a\nb"), "a\nb\n");
        assert_eq!(insert_final_newline("a\r\nb"), "a\r\nb\r\n");
        assert_eq!(insert_final_newline("a\n"), "a\n");
        assert_eq!(insert_final_newline(""), "", "an empty file stays empty");
    }

    #[test]
    fn the_newlines_after_the_last_one_go() {
        assert_eq!(trim_final_newlines("a\n\n\n"), "a\n");
        assert_eq!(trim_final_newlines("a\r\n\r\n"), "a\r\n");
        assert_eq!(trim_final_newlines("a\n"), "a\n");
        assert_eq!(trim_final_newlines("a"), "a");
    }
}
