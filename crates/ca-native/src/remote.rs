//! Remote - SSH, as VS Code's Remote - SSH. What every part has (`register`, `take`) is said in `ext.rs`; what
//! answers the `remote_*` messages is the window's process (`ca-cli/src/remote_window.rs`), never a session.
//!
//! Connect to Host… (the palette, the remote item at the status bar's left, the window's welcome) lists the hosts
//! of `~/.ssh/config` and those connected to before (`remote_hosts`), or takes `user@host[:port]` typed. The host is
//! probed with the person's own ssh (`remote_connect`); one with no Code Arena of this version is offered this
//! computer's static build, uploaded only on the person's yes (`remote_install`); then the host's folders are
//! picked as Open Folder picks them (`remote_folders`), and a new window opens on the one picked (`remote_open`).
//!
//! In a window on a host (`remote_link{host, state, error, retry_in}` says so from its first moment):
//! - the host in the window's title and the command center (`folder [SSH: host]`) and in the status bar's remote
//!   item ("SSH: host"), which offers Reconnect, Sign In to Arena on the host, another host and Open Folder;
//! - while the link is down, a banner that says why and when it is tried again, with Reconnect; the chat's box keeps
//!   its message until the link is up (nothing typed is sent to nobody);
//! - Sign In to Arena… signs in on the host (its session runs the sign-in, and keeps the key there);
//! - a link to the host's own localhost (a dev server's) is opened here through an SSH forward (`remote_forward`);
//! - the Ports view says the folder is on the host.

use std::cell::RefCell;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::CursorStyle;
use floem::views::{Decorators, container, h_stack, label};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::ext::State;
use crate::icons::icon;
use crate::layers::{self, Place};
use crate::state::{Send, Ui};
use crate::statusbar::{self, Side};
use crate::widgets::{dialog, quick, toast};

/// The commands, VS Code's Remote - SSH ids where it has them.
pub const CONNECT: &str = "opensshremotes.openEmptyWindow";
pub const RECONNECT: &str = "codeArena.remote.reconnect";
pub const SIGN_IN: &str = "codeArena.remote.signIn";

/// The key the host's folder picker asks with.
const KEY: &str = "remote";

/// The link of a window on a host, as `remote_link` last said it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    /// `connecting`, `up`, `lost` (connected again by itself, `retry_in` seconds later) or `failed`.
    pub state: String,
    pub error: String,
    pub retry_in: u64,
    /// Whether it was up once: the banner is for a link that dropped, not one still being made at the start.
    pub was_up: bool,
    /// Whether a try failed since the window began or the link was last up: the reason is there to be read, so
    /// nothing is drawn over it.
    pub tried: bool,
    /// Work goes on there while the link is down, for so many minutes at most from the drop (0: nothing does).
    pub keeps_min: u64,
}

#[derive(Clone, Copy)]
struct Remote {
    /// The host this window is on; none in a local window.
    host: RwSignal<Option<String>>,
    link: RwSignal<Link>,
    /// The host Connect to Host… is connecting to (its replies are this part's to act on).
    connecting: RwSignal<Option<String>>,
    /// Whether Connect to Host… asked for the hosts (their reply opens its pick).
    asked: RwSignal<bool>,
    /// The host's folder picker: its host and the folder it asked to be listed.
    picker: RwSignal<Option<(String, String)>>,
    /// The picker's host's home, as its probe said it.
    home: RwSignal<Option<String>>,
    /// The toast that says what Connect to Host… is doing, taken away when it is done.
    working: RwSignal<Option<u64>>,
    /// The toast of the last request of the person's refused while the link is down.
    refusal: RwSignal<Option<u64>>,
}

/// What the person asks for (a click, a key) that no part of the window answers when the window's process refuses
/// it while the link is down (`refused{down}`): its reason is said in a toast, one at a time. The Explorer's, Source
/// Control's and a save are answered in their own replies' shape; the window's own asks (what it shows, watches or
/// keeps, its language servers', its completions) are let go with no words, the banner saying the link is down.
const ASKED_BY_THE_PERSON: &[&str] = &[
    "open",
    "folder_open",
    "folders_add",
    "folders_remove",
    "workspace_open",
    "workspace_save_as",
    "workspace_close",
    "changes_accept",
    "changes_accept_text",
    "changes_revert",
    "media_save",
    "task_run",
    "task_stop",
    "run_start",
    "debug_start",
    "debug_stop",
    "nb_execute",
    "set_setting",
    "trust_set",
    "permission_set",
    "hooks_trust",
    "ext_install",
    "ext_uninstall",
    "ext_enable",
    "plugin_install",
    "plugin_remove",
    "plugin_set",
    "catalogue_add",
    "catalogue_refresh",
    "catalogue_remove",
    "catalogue_show",
    "catalogue_install",
    "memory_remember",
    "memory_forget",
    "skill_new",
    "skill_export",
    "snippet_new",
    "session_new",
    "session_resume",
    "session_fork",
    "queue_edit",
    "queue_cancel",
    "queue_clear",
    "queue_move",
    "queue_now",
    "queue_hold",
    "queue_continue",
    "answer",
    "question_answer",
    "skip",
    "stop",
    "job_stop",
    "stop_job",
    "loop_add",
    "loop_stop",
    "checklist_tick",
    "checklist_save",
    "checklist_delete",
    "schedule_save",
    "schedule_remove",
    "schedule_trigger",
    "schedule_confirm",
    "kept_stop",
    "review_start",
    "review_stop",
    "security_review",
    "project_new",
    "project_set",
    "project_put_session",
    "project_export",
    "provider_remove",
    "assistant_set",
    "feedback",
    "test_save",
    "vscode_import",
    "ext_trust",
    "import_apply",
];

impl State for Remote {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Remote {
            host: s.create_rw_signal(None),
            link: s.create_rw_signal(Link::default()),
            connecting: s.create_rw_signal(None),
            asked: s.create_rw_signal(false),
            picker: s.create_rw_signal(None),
            home: s.create_rw_signal(None),
            working: s.create_rw_signal(None),
            refusal: s.create_rw_signal(None),
        }
    }
}

fn me(ui: Ui) -> Remote {
    ui.state::<Remote>()
}

thread_local! {
    /// The window's host and its ear, for what is asked with no `Ui` at hand (a link opened, the sign-in's title).
    static HOST: RefCell<Option<String>> = const { RefCell::new(None) };
    static SEND: RefCell<Option<Send>> = const { RefCell::new(None) };
}

/// The host this window is on, followed (the title, the Ports view and the status bar read it).
pub fn host(ui: Ui) -> Option<String> {
    me(ui).host.get()
}

/// Whether this window is on a host, read once (as `remote_link` said it from the window's first moment).
pub fn is_on_host(ui: Ui) -> bool {
    me(ui).host.with_untracked(Option::is_some)
}

/// The host this window is on, read once.
pub fn host_now() -> Option<String> {
    HOST.with(|h| h.borrow().clone())
}

/// A link to the host's own localhost, in a window on a host, opened through an SSH forward: true when it was
/// (the window's process forwards the port and opens the link here).
pub fn forwarded(address: &str) -> bool {
    if host_now().is_none() || local_port(address).is_none() {
        return false;
    }
    SEND.with(|s| s.borrow().clone()).is_some_and(|send| {
        send(json!({"type": "remote_forward", "url": address}));
        true
    })
}

/// The port of a link to a machine's own localhost, as the window's process reads it (its scheme's when it names
/// none).
pub use ca_core::net::local_port;

/// Whether this window is on a host whose link is down now: what is sent reaches no session (Exit says what is not
/// saved, as for a session that stopped).
pub fn link_down(ui: Ui) -> bool {
    let me = me(ui);
    me.host.with_untracked(Option::is_some) && me.link.with_untracked(|l| l.state != "up")
}

/// While the link is down and work goes on there without this window: the host, and for how many minutes at most.
pub fn goes_on(ui: Ui) -> Option<(String, u64)> {
    let me = me(ui);
    let minutes = me.link.with_untracked(|l| if l.state == "up" { 0 } else { l.keeps_min });
    me.host.get_untracked().filter(|_| minutes > 0).map(|h| (h, minutes))
}

/// A number of minutes in words: whole hours from two on.
pub fn minutes_words(minutes: u64) -> String {
    match minutes {
        1 => "1 minute".into(),
        m if m >= 120 && m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// What is said of a session a window before this one left on `host`, and what its Open asks: a window that takes it up.
fn left_there(host: &str, item: &Value) -> Option<(String, Value)> {
    let session = item["session"].as_str().filter(|s| !s.is_empty())?;
    let folder = item["folder"].as_str().unwrap_or("");
    let at = if folder.is_empty() { String::new() } else { format!(" in {folder}") };
    let open = json!({"type": "remote_open", "host": host, "folder": folder, "session": session});
    Some((format!("A task you started on {host} may still run{at}."), open))
}

/// Whether the window has a reason to show why it is not on its host (followed): its shape drawn over everything
/// (`banners`) gives way to it.
pub fn says_why(ui: Ui) -> bool {
    me(ui).link.with(|l| l.tried)
}

/// What the window says while its session has not spoken yet (followed).
pub fn starting_text(ui: Ui) -> String {
    let me = me(ui);
    match me.host.get() {
        Some(h) if me.link.with(|l| l.state != "up") => format!("Connecting to {h}…"),
        _ => "Starting the session…".into(),
    }
}

impl Link {
    /// The link as `m` (`remote_link`) says it, after this one.
    fn next(&self, m: &Value) -> Link {
        let state = m["state"].as_str().unwrap_or("").to_string();
        let was_up = self.was_up || state == "up";
        let tried = state != "up" && (self.tried || matches!(state.as_str(), "lost" | "failed"));
        // One never up yet keeps its reason while it is tried again: the words are not taken away as they are read.
        let kept = if state == "connecting" && !was_up { self.error.as_str() } else { "" };
        Link {
            error: m["error"].as_str().unwrap_or(kept).to_string(),
            retry_in: m["retry_in"].as_u64().unwrap_or(0),
            was_up,
            tried,
            keeps_min: m["keeps_min"].as_u64().unwrap_or(0),
            state,
        }
    }
}

/// The most characters of a reason the banner says.
const MOST_WHY: usize = 400;

/// The words of the banner of a window whose link is down; none while it is up, or still being made at the start.
pub fn banner_text(host: &str, l: &Link) -> Option<String> {
    let why = match l.error.trim_end_matches('.') {
        "" => String::new(),
        // A host's own words may be of any length: the banner is a few lines.
        e if e.chars().count() > MOST_WHY => format!(" {}…", e.chars().take(MOST_WHY).collect::<String>()),
        e => format!(" {e}."),
    };
    if l.keeps_min > 0 {
        let on = format!("The task goes on there, for up to {}.", minutes_words(l.keeps_min));
        return match l.state.as_str() {
            "lost" if l.retry_in > 0 => {
                Some(format!("The link to {host} dropped. {on} Connecting again in {} s.", l.retry_in))
            }
            "lost" | "connecting" => Some(format!("The link to {host} dropped. {on} Connecting again.")),
            "failed" => Some(format!("Not connected to {host}.{why} {on}")),
            _ => None,
        };
    }
    match l.state.as_str() {
        // No link dropped: there was none.
        "lost" if !l.was_up && l.retry_in > 0 => {
            Some(format!("Not connected to {host}.{why} Trying again in {} s.", l.retry_in))
        }
        "lost" if !l.was_up => Some(format!("Not connected to {host}.{why} Trying again.")),
        "connecting" if !l.was_up && l.tried => Some(format!("Connecting to {host} again...{why}")),
        "lost" if l.retry_in > 0 => {
            Some(format!("The link to {host} dropped.{why} Connecting again in {} s.", l.retry_in))
        }
        "lost" => Some(format!("The link to {host} dropped.{why} Connecting again.")),
        "connecting" if l.was_up => Some(format!("Connecting to {host} again...")),
        "failed" => Some(format!("Not connected to {host}.{why}")),
        _ => None,
    }
}

/// What the status bar's remote item says.
pub fn item_text(host: Option<&str>, l: &Link) -> String {
    match host {
        None => String::new(),
        Some(h) if l.state == "up" => format!("SSH: {h}"),
        Some(h) if l.state == "connecting" && !l.was_up => format!("Opening Remote: SSH: {h}"),
        Some(h) => format!("SSH: {h} (disconnected)"),
    }
}

/// Whether the chat's box may send now: always in a local window, while the link is up in one on a host.
fn link_up(ui: Ui) -> bool {
    let me = me(ui);
    me.host.with(Option::is_none) || me.link.with(|l| l.state == "up")
}

/// Connect to Host…: the hosts asked for; the pick opens when they come.
pub fn connect(ui: Ui, send: &Send) {
    me(ui).asked.set(true);
    send(json!({"type": "remote_hosts"}));
}

fn hosts_pick(ui: Ui, send: &Send, m: &Value) {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };
    let (configured, recent) = (strings(&m["hosts"]), strings(&m["recent"]));
    let mut items: Vec<quick::Item> = recent
        .iter()
        .map(|h| quick::item(&format!("host:{h}"), h).icon("history").group("recently connected"))
        .collect();
    items.extend(
        configured
            .iter()
            .filter(|h| !recent.contains(h))
            .map(|h| quick::item(&format!("host:{h}"), h).icon("remote").group("~/.ssh/config")),
    );
    let send = send.clone();
    quick::pick("Connect to SSH Host")
        .placeholder("Select a host of ~/.ssh/config, or enter user@host[:port]")
        .items(items)
        .free(|typed| {
            let t = typed.trim();
            (!t.is_empty() && !t.contains(char::is_whitespace))
                .then(|| quick::item(&format!("host:{t}"), &format!("Connect to {t}")).icon("plug"))
        })
        .open(ui, move |item| {
            if let Some(host) = item.as_ref().and_then(|i| i.id.strip_prefix("host:")) {
                begin(ui, &send, host);
            }
        });
}

/// A host connected to: probed by the window's process, which answers `remote_connect`.
fn begin(ui: Ui, send: &Send, host: &str) {
    let me = me(ui);
    me.connecting.set(Some(host.to_string()));
    working(ui, &format!("Connecting to {host}..."));
    send(json!({"type": "remote_connect", "host": host}));
}

/// What Connect to Host… is doing said in a toast of its own (the one before taken away).
fn working(ui: Ui, text: &str) {
    done_working(ui);
    let id = toast::show(ui, toast::info_of(text).source("Remote - SSH").sticky());
    me(ui).working.set(Some(id));
}

fn done_working(ui: Ui) {
    if let Some(id) = me(ui).working.get_untracked() {
        toast::dismiss(ui, id);
        me(ui).working.set(None);
    }
}

/// A byte count as the person reads it.
fn size_text(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

/// The question asked before anything is put on a host: what, how big, where.
pub fn install_question(m: &Value) -> (String, String) {
    let host = m["host"].as_str().unwrap_or("");
    let rid = m["rid"].as_str().unwrap_or("static Linux");
    let version = env!("CARGO_PKG_VERSION");
    let others: Vec<&str> = m["others"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let has = if others.is_empty() { String::new() } else { format!(" It has {}.", others.join("; ")) };
    (
        format!("{host} has no Code Arena {version}."),
        format!(
            "Upload this computer's {rid} build ({}) to ~/.code-arena/bin on {host}? It is sent over your SSH link and \
             its SHA-256 is checked there; nothing is downloaded on the host.{has}",
            size_text(m["size"].as_u64().unwrap_or(0))
        ),
    )
}

fn connected(ui: Ui, send: &Send, m: &Value) {
    let me = me(ui);
    let host = m["host"].as_str().unwrap_or("").to_string();
    let ours = me.connecting.with_untracked(|c| c.as_deref() == Some(host.as_str()));
    let this = me.host.with_untracked(|h| h.as_deref() == Some(host.as_str()));
    if !ours && !this {
        return;
    }
    match m["status"].as_str().unwrap_or("") {
        "install" => {
            done_working(ui);
            let (question, detail) = install_question(m);
            let send = send.clone();
            dialog::ask(&question).kind(dialog::Kind::Question).detail(&detail).button("Upload").open(ui, move |a| {
                if a.yes() {
                    working(ui, &format!("Uploading Code Arena to {host}..."));
                    send(json!({"type": "remote_install", "host": host}));
                } else {
                    me.connecting.set(None);
                }
            });
        }
        "uploading" => working(ui, &format!("Uploading Code Arena to {host}...")),
        "ready" if ours && !this => {
            done_working(ui);
            me.connecting.set(None);
            let home = m["home"].as_str().filter(|h| !h.is_empty()).unwrap_or("/").to_string();
            me.home.set(Some(home.clone()));
            list(ui, send, &host, &home);
        }
        "ready" => {
            done_working(ui);
            me.connecting.set(None);
        }
        "error" => {
            done_working(ui);
            me.connecting.set(None);
            toast::error(ui, m["error"].as_str().unwrap_or("The host could not be reached."));
        }
        _ => {}
    }
}

/// A folder of the host's asked to be listed for its picker.
fn list(ui: Ui, send: &Send, host: &str, path: &str) {
    me(ui).picker.set(Some((host.to_string(), path.to_string())));
    send(json!({"type": "remote_folders", "host": host, "path": path, "key": KEY}));
}

/// The host's folder picker over a folder it listed: Open it, `..`, its folders; a whole path typed is gone to.
fn folders_pick(ui: Ui, send: &Send, m: &Value) {
    let me = me(ui);
    let host = m["host"].as_str().unwrap_or("").to_string();
    let Some((asked_host, asked)) = me.picker.get_untracked() else { return };
    if asked_host != host || (m.get("path").is_some() && m["path"] != asked.as_str()) {
        return;
    }
    if let Some(e) = m["error"].as_str() {
        me.picker.set(None);
        toast::error(ui, &format!("{host}: {e}"));
        send(json!({"type": "remote_folders_done", "host": host}));
        return;
    }
    let dir = m["dir"].as_str().unwrap_or(&asked).to_string();
    let folders: Vec<String> = m["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["dir"] == true)
        .filter_map(|e| e["name"].as_str().map(str::to_string))
        .collect();
    let home = me.home.get_untracked();
    let items = crate::open_folder::rows(&dir, m["parent"].as_str(), &folders, &[], home.as_deref());
    let send = send.clone();
    quick::pick(&format!("Open Folder on {host}"))
        .placeholder(&format!(
            "{}: type to narrow, or a whole path of {host}",
            crate::open_folder::tilde(&dir, home.as_deref())
        ))
        .items(items)
        .free(|typed| {
            crate::open_folder::is_path(typed)
                .then(|| quick::item(&format!("go:{typed}"), &format!("Go to {typed}")).icon("arrow-right"))
        })
        .most(500)
        .open(ui, move |item| {
            let id = item.map(|i| i.id).unwrap_or_default();
            if let Some(folder) = id.strip_prefix("open:") {
                me.picker.set(None);
                working(ui, &format!("Opening {folder} on {host}..."));
                send(json!({"type": "remote_open", "host": host, "folder": folder}));
            } else if let Some(path) = id.strip_prefix("go:") {
                list(ui, &send, &host, path);
            } else {
                me.picker.set(None);
                send(json!({"type": "remote_folders_done", "host": host}));
            }
        });
}

/// The remote item's pick: what a window on a host offers, or a local window's ways to a folder.
fn item_pick(ui: Ui, send: &Send) {
    let me = me(ui);
    let host = me.host.get_untracked();
    let mut rows = Vec::new();
    if let Some(h) = &host {
        if me.link.with_untracked(|l| l.state != "up") {
            rows.push(quick::item(RECONNECT, &format!("Reconnect to {h}")).icon("refresh"));
        }
        rows.push(quick::item(SIGN_IN, &format!("Sign In to Arena on {h}...")).icon("account"));
        rows.push(quick::item(CONNECT, "Connect to Another Host...").icon("remote"));
    } else {
        rows.push(quick::item(CONNECT, "Connect to Host...").icon("remote").detail("Remote-SSH"));
    }
    for (id, title, glyph) in [
        (crate::open_folder::OPEN_FOLDER, "Open Folder...", "folder-opened"),
        (crate::open_folder::OPEN_RECENT, "Open Recent...", "history"),
    ] {
        if commands::find(id).is_some() {
            rows.push(quick::item(id, title).icon(glyph).detail(&commands::keys_of(id)));
        }
    }
    let title = host.as_ref().map_or_else(|| "Local".to_string(), |h| format!("SSH: {h}"));
    let send = send.clone();
    quick::pick(&title).placeholder("Select an option to open a Remote Window").items(rows).open(ui, move |item| {
        if let Some(item) = item {
            commands::run(ui, &send, &item.id);
        }
    });
}

fn remote_item(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let me = me(ui);
    let words = label(move || item_text(me.host.get().as_deref(), &me.link.get()))
        .style(move |s| s.font_size(12.0).apply_if(me.host.with(Option::is_none), |s| s.hide()));
    let tip = crate::widgets::tip::tooltip(
        h_stack((icon("remote", statusbar::ICON), words))
            .on_click_stop(move |_| item_pick(ui, &send))
            .style(|s| s.height_full().items_center().gap(4.0)),
        move || {
            label(move || match me.host.get() {
                Some(h) => format!("Editing on {h}: Reconnect, Sign In, or another host"),
                None => "Open a Remote Window: an SSH host, or a folder of this computer".to_string(),
            })
        },
    )
    // The hover's shade over the item's green, not in its place.
    .style(move |s| {
        let c = t.get();
        s.height_full()
            .padding_horiz(10.0)
            .items_center()
            .cursor(CursorStyle::Pointer)
            .hover(|s| s.background(c.status_prominent_hover))
    });
    container(tip)
        .style(move |s| {
            let c = t.get();
            s.height_full().items_center().background(c.remote_bg).color(c.remote_fg)
        })
        .into_any()
}

/// The banner of a window whose link is down: why, when it is tried again, and Reconnect.
fn link_banner(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let me = me(ui);
    let text = move || me.host.get().and_then(|h| banner_text(&h, &me.link.get()));
    let again = crate::widgets::button(t, "Reconnect", true, move || send(json!({"type": "remote_reconnect"})));
    container(
        h_stack((
            icon("debug-disconnect", 16.0)
                .style(move |s| s.flex_shrink(0.0_f32).margin_right(6.0).color(t.get().notify_warning)),
            // Whole, on as many lines as it takes: what to do about it is at its end.
            label(move || text().unwrap_or_default())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).margin_right(8.0).font_size(12.0)),
            again.style(move |s| {
                s.flex_shrink(0.0_f32).apply_if(me.link.with(|l| l.state == "connecting"), |s| s.hide())
            }),
        ))
        .style(move |s| {
            let c = t.get();
            s.width_full()
                .min_height(crate::widgets::look::H_LG)
                .padding_horiz(8.0)
                .items_center()
                .background(c.banner_bg)
                .color(c.banner_fg)
        }),
    )
    .style(move |s| s.width_full().apply_if(text().is_none(), |s| s.hide()))
    .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, send: &Send) {
    SEND.with(|s| *s.borrow_mut() = Some(send.clone()));
    commands::add(command(CONNECT, "Remote-SSH", "Connect to Host...", connect));
    commands::add(
        command(RECONNECT, "Remote-SSH", "Reconnect", |_, send| send(json!({"type": "remote_reconnect"})))
            .when(|ui| me(ui).host.with_untracked(Option::is_some)),
    );
    commands::add(
        command(SIGN_IN, "Remote-SSH", "Sign In to Arena on the Host...", |ui, send| {
            commands::run(ui, send, crate::accounts::SIGN_IN);
        })
        .when(|ui| me(ui).host.with_untracked(Option::is_some)),
    );
    crate::menus::add(
        crate::menus::Menu::TitleBar(crate::menus::FILE),
        crate::menus::item(CONNECT).title("Connect to SSH Host...").group("1_open").order(25),
    );
    // After `status_items`: this remote item takes the place of its "Local" one.
    statusbar::add("status.remote", Side::Left, 90, remote_item);
    layers::add(Place::Banner, "remote.link", 5, link_banner);
    // A message typed while the link is down stays in the box: it would reach no session.
    crate::chat_bridge::sent_with("remote.link", 0, crate::chat_bridge::with(|_, _| {}).ready(link_up));
}

/// The window process's `remote_*` messages, taken in. Never taken away from the rest of the window (false).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let me = me(ui);
    match m["type"].as_str().unwrap_or("") {
        "remote_link" => {
            let host = m["host"].as_str().map(str::to_string);
            if me.host.with_untracked(|h| *h != host) {
                HOST.with(|h| *h.borrow_mut() = host.clone());
                me.host.set(host);
            }
            let link = me.link.with_untracked(|l| l.next(m));
            if me.link.with_untracked(|l| *l != link) {
                me.link.set(link);
            }
        }
        // Sessions that windows before this one left on its host, and that may go on there.
        "remote_left" => {
            for item in m["items"].as_array().into_iter().flatten() {
                let Some((words, open)) = left_there(m["host"].as_str().unwrap_or(""), item) else { continue };
                toast::info_of(&words)
                    .source("Remote - SSH")
                    .sticky()
                    .action("Open", move |_, send| send(open.clone()))
                    .show_in(ui);
            }
        }
        "remote_hosts" if me.asked.get_untracked() => {
            me.asked.set(false);
            hosts_pick(ui, send, m);
        }
        "remote_connect" => connected(ui, send, m),
        "remote_folders" => folders_pick(ui, send, m),
        "remote_open" => {
            done_working(ui);
            match m["error"].as_str() {
                Some(e) => toast::error(ui, e),
                None => toast::info(
                    ui,
                    &format!(
                        "{} on {} opens in a new window.",
                        m["folder"].as_str().unwrap_or(""),
                        m["host"].as_str().unwrap_or("")
                    ),
                ),
            };
        }
        // A save the window's process refused while the link is down is said where it is seen: the status bar has
        // no room for the words.
        "saved" if link_down(ui) && m["error"].as_str().is_some_and(|e| e != "changed") => {
            let path = m["path"].as_str().unwrap_or("");
            toast::error(ui, &format!("Could not save {path}: {}", m["error"].as_str().unwrap_or("")));
        }
        // A request of the person's the window's process refused while the link is down: why, where it is seen.
        "refused" if m["down"] == true && m["of"].as_str().is_some_and(|o| ASKED_BY_THE_PERSON.contains(&o)) => {
            if let Some(id) = me.refusal.get_untracked() {
                toast::dismiss(ui, id);
            }
            let reason = m["reason"].as_str().unwrap_or("The link to the host is down.");
            me.refusal.set(Some(toast::warning_of(reason).source("Remote - SSH").show_in(ui)));
        }
        // What this computer could not show of the host's (a folder in the file manager, a file it has no program
        // for) is said where it is seen, not only in the status bar.
        "media_open" | "diagram_open" if me.host.with_untracked(Option::is_some) => {
            if let Some(e) = m["error"].as_str() {
                toast::error(ui, e);
            }
        }
        "remote_forward" => {
            let url = m["url"].as_str().unwrap_or("");
            if let Some(e) = m["error"].as_str() {
                // Forwarded, and no program here opened it: where it is said, to be opened by hand.
                let at = m["local"].as_str().map(|at| format!(" It is forwarded to {at}.")).unwrap_or_default();
                toast::error(ui, &format!("{url} could not be opened here: {e}.{at}"));
            } else if let Some(at) = m["local"].as_str() {
                ui.message.set(format!("{url} is open here at {at}"));
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_to_the_host_s_own_machine_are_forwarded() {
        assert_eq!(local_port("http://localhost:5173/"), Some(5173));
        assert_eq!(local_port("https://[::1]:8443"), Some(8443));
        assert_eq!(local_port("http://web.localhost:3000/x"), Some(3000));
        assert_eq!(local_port("https://example.com:3000/"), None);
        // No port: the host's own all the same (its scheme's), never this computer's.
        assert_eq!(local_port("http://localhost/"), Some(80));
        // In a local window nothing is forwarded.
        assert!(!forwarded("http://localhost:5173/"));
    }

    #[test]
    fn the_banner_says_why_the_link_is_down_and_when_it_is_tried_again() {
        let l = |state: &str, error: &str, retry_in: u64, was_up: bool| Link {
            state: state.into(),
            error: error.into(),
            retry_in,
            was_up,
            tried: false,
            keeps_min: 0,
        };
        assert_eq!(
            banner_text("dev@box", &l("lost", "dev@box could not be reached: Connection refused", 4, true)).as_deref(),
            Some(
                "The link to dev@box dropped. dev@box could not be reached: Connection refused. Connecting again in 4 s."
            )
        );
        assert_eq!(banner_text("dev@box", &l("up", "", 0, true)), None);
        // The first link, being made, is the status bar's to say, not a banner's.
        assert_eq!(banner_text("dev@box", &l("connecting", "", 0, false)), None);
        assert_eq!(
            banner_text("dev@box", &l("connecting", "", 0, true)).as_deref(),
            Some("Connecting to dev@box again...")
        );
        assert_eq!(banner_text("b", &l("failed", "No key.", 0, false)).as_deref(), Some("Not connected to b. No key."));
        let long = banner_text("b", &l("failed", &"\u{e9}".repeat(9000), 0, false)).expect("a banner");
        assert!(long.ends_with('…') && long.chars().count() < 450, "{long}");
        assert_eq!(item_text(Some("b"), &l("up", "", 0, true)), "SSH: b");
        assert_eq!(item_text(Some("b"), &l("connecting", "", 0, false)), "Opening Remote: SSH: b");
        assert_eq!(item_text(Some("b"), &l("lost", "", 1, true)), "SSH: b (disconnected)");
        assert_eq!(item_text(None, &l("", "", 0, false)), "");
    }

    #[test]
    fn a_first_link_that_fails_shows_its_reason_until_one_is_up() {
        let mut l = Link::default();
        let mut says = |m: Value| {
            l = l.next(&m);
            (l.tried, banner_text("box", &l))
        };
        // The first try: the window's shape, with its words, and no banner.
        assert_eq!(says(json!({"state": "connecting"})), (false, None));
        let (tried, banner) = says(json!({"state": "lost", "error": "On box: no space left", "retry_in": 2}));
        assert!(tried);
        assert_eq!(banner.as_deref(), Some("Not connected to box. On box: no space left. Trying again in 2 s."));
        // Tried again, the reason stays: neither the banner nor what is behind it goes and comes.
        let (tried, banner) = says(json!({"state": "connecting"}));
        assert!(tried);
        assert_eq!(banner.as_deref(), Some("Connecting to box again... On box: no space left."));
        let (tried, banner) = says(json!({"state": "failed", "error": "No key."}));
        assert!(tried);
        assert_eq!(banner.as_deref(), Some("Not connected to box. No key."));
        assert_eq!(says(json!({"state": "up"})), (false, None));
        // One that was up and dropped says so.
        let (tried, banner) = says(json!({"state": "lost", "error": "The link dropped.", "retry_in": 0}));
        assert!(tried);
        assert_eq!(banner.as_deref(), Some("The link to box dropped. The link dropped. Connecting again."));
        assert_eq!(says(json!({"state": "connecting"})).1.as_deref(), Some("Connecting to box again..."));
    }

    #[test]
    fn the_banner_says_that_the_task_goes_on_there_and_for_how_long_at_most() {
        let l = |state: &str, retry_in: u64, keeps_min: u64| Link {
            state: state.into(),
            error: "The link dropped.".into(),
            retry_in,
            was_up: true,
            tried: true,
            keeps_min,
        };
        let says = |l: Link| banner_text("box", &l).expect("a banner");
        assert_eq!(
            says(l("lost", 0, 60)),
            "The link to box dropped. The task goes on there, for up to 60 minutes. Connecting again."
        );
        assert_eq!(
            says(l("lost", 4, 480)),
            "The link to box dropped. The task goes on there, for up to 8 hours. Connecting again in 4 s."
        );
        assert_eq!(
            says(l("connecting", 0, 1)),
            "The link to box dropped. The task goes on there, for up to 1 minute. Connecting again."
        );
        assert_eq!(
            says(l("failed", 0, 90)),
            "Not connected to box. The link dropped. The task goes on there, for up to 90 minutes."
        );
        // Nothing goes on: the words before.
        assert_eq!(says(l("lost", 0, 0)), "The link to box dropped. The link dropped. Connecting again.");
        assert_eq!(banner_text("box", &l("up", 0, 60)), None);
    }

    #[test]
    fn a_task_a_window_before_left_on_the_host_is_offered_with_its_session_to_open() {
        let item = json!({"folder": "/work/app", "session": "s1"});
        let (words, open) = left_there("dev@box", &item).expect("offered");
        assert_eq!(words, "A task you started on dev@box may still run in /work/app.");
        assert_eq!(open, json!({"type": "remote_open", "host": "dev@box", "folder": "/work/app", "session": "s1"}));
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        take(ui, &json!({"type": "remote_left", "host": "dev@box", "items": [item, {"folder": "/x"}]}), &send);
        assert_eq!(toast::count(ui), 1, "one with no session cannot be opened");
    }

    #[test]
    fn a_window_on_a_host_knows_it_and_its_box_waits_for_the_link() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        assert!(link_up(ui));
        take(ui, &json!({"type": "remote_link", "host": "dev@box", "state": "connecting"}), &send);
        assert_eq!(me(ui).host.get_untracked().as_deref(), Some("dev@box"));
        assert!(!link_up(ui));
        take(ui, &json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
        assert!(link_up(ui));
        assert!(!link_down(ui));
        take(ui, &json!({"type": "remote_link", "host": "dev@box", "state": "lost", "retry_in": 2}), &send);
        assert!(!link_up(ui));
        assert!(link_down(ui), "Exit says what is not saved");
        let refused = json!({"type": "saved", "path": "a.rs", "error": "the link to dev@box is down."});
        assert!(!take(ui, &refused, &send), "the save's own part takes it too");
        assert!(me(ui).link.get_untracked().was_up);
    }

    #[test]
    fn a_request_of_the_person_s_refused_while_the_link_is_down_says_why_and_the_window_s_own_say_nothing() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let toasts = || toast::count(ui);
        let down = |of: &str| {
            json!({"type": "refused", "of": of, "reason": format!("The link to dev@box is down: ask again ({of})."),
                   "down": true})
        };
        // The window's own asks: no words.
        for of in
            ["ls", "stat", "watch", "state", "keep_view_state", "lsp_send", "complete", "complete_stop", "git_status"]
        {
            take(ui, &down(of), &send);
        }
        assert_eq!(toasts(), 0);
        // The person's: one toast, the last one's reason in place of the one before.
        take(ui, &down("open"), &send);
        assert_eq!(toasts(), 1);
        take(ui, &down("task_run"), &send);
        assert_eq!(toasts(), 1);
        // An answer to the agent's question, as one to a call's: the card stays, so it is said why.
        assert!(ASKED_BY_THE_PERSON.contains(&"answer") && ASKED_BY_THE_PERSON.contains(&"question_answer"));
        assert!(ASKED_BY_THE_PERSON.contains(&"kept_stop"), "a Stop that did nothing says why");
        // One the host's driver refused says it in the thread already.
        let by_the_driver = json!({"type": "refused", "of": "open", "reason": "Not now."});
        take(ui, &by_the_driver, &send);
        assert_eq!(toasts(), 1);
    }

    #[test]
    fn nothing_is_uploaded_until_the_person_says_yes() {
        let ui = Ui::new();
        let said = std::rc::Rc::new(RefCell::new(Vec::<Value>::new()));
        let s = said.clone();
        let send: Send = std::rc::Rc::new(move |v| s.borrow_mut().push(v));
        begin(ui, &send, "dev@box");
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_connect", "host": "dev@box"})));
        let install = json!({"type": "remote_connect", "host": "dev@box", "status": "install", "rid": "linux-x64-static",
                             "size": 31_457_280, "others": ["/usr/bin/code-arena: code-arena 0.7.0"]});
        let (q, detail) = install_question(&install);
        assert_eq!(q, format!("dev@box has no Code Arena {}.", env!("CARGO_PKG_VERSION")));
        assert!(
            detail.contains("linux-x64-static build (30.0 MB)") && detail.contains("nothing is downloaded"),
            "{detail}"
        );
        assert!(detail.contains("It has /usr/bin/code-arena: code-arena 0.7.0."), "{detail}");
        // A reply for a host nobody here connects to is passed over.
        take(ui, &json!({"type": "remote_connect", "host": "other", "status": "install"}), &send);
        assert!(!dialog::is_open(ui));
        take(ui, &install, &send);
        assert!(dialog::is_open(ui));
        let before = said.borrow().len();
        dialog::cancel(ui);
        assert_eq!(said.borrow().len(), before, "nothing was sent");
        assert!(me(ui).connecting.get_untracked().is_none());
        begin(ui, &send, "dev@box");
        take(ui, &install, &send);
        dialog::choose(ui, 0);
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_install", "host": "dev@box"})));
        // Ready, the host's folders are asked for from its home.
        take(ui, &json!({"type": "remote_connect", "host": "dev@box", "status": "ready", "home": "/home/dev"}), &send);
        assert_eq!(
            said.borrow().last(),
            Some(&json!({"type": "remote_folders", "host": "dev@box", "path": "/home/dev", "key": KEY}))
        );
        take(
            ui,
            &json!({"type": "remote_folders", "host": "dev@box", "path": "/home/dev", "dir": "/home/dev",
                    "parent": "/home", "entries": [{"name": "app", "dir": true}, {"name": "x.txt", "dir": false}]}),
            &send,
        );
        assert!(quick::is_open(ui));
    }
}
