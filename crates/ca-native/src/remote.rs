//! Remote - SSH, as VS Code's Remote - SSH. What every part has (`register`, `take`) is said in `ext.rs`; what
//! answers the `remote_*` messages is the window's process (`ca-cli/src/remote_window.rs`), never a session.
//!
//! Connect to Host… (the palette, the remote item at the status bar's left, the window's welcome) lists the hosts and
//! folders used before and the hosts of `~/.ssh/config` (`remote_hosts{recent, folders, hosts, failed}`), or takes
//! `user@host[:port]` typed. A new window opens on the one chosen at once (`remote_open`), and all the rest is said
//! and asked in that window.
//!
//! In a window on a host (`remote_link{host, state, folder, error, retry_in}` says so from its first moment):
//! - until its session is there, the page of steps (`remote_page.rs`), and ssh's own questions (`remote_ask.rs`);
//! - a host with no Code Arena of this version is offered a build, sent only on the person's yes (`remote_install`);
//! - with no folder named, the host's folders are picked as Open Folder picks them once it is `ready`
//!   (`remote_folders`), and the session begins in the one picked (`remote_start`);
//! - the host in the window's title and the command center (`folder [SSH: host]`) and in the status bar's remote
//!   item ("SSH: host"), which offers Reconnect, Sign In to Arena on the host, another host and Open Folder;
//! - while the link is down, a banner that says why and when it is tried again, with Reconnect; the chat's box keeps
//!   its message until the link is up (nothing typed is sent to nobody);
//! - Sign In to Arena… signs in on the host (its session runs the sign-in, and keeps the key there);
//! - Model for This Host… chooses how its models are asked (`remote_model`);
//! - a link to the host's own localhost (a dev server's) is opened here through an SSH forward (`remote_forward`);
//! - the Ports view says the folder is on the host.

use std::cell::RefCell;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::{CursorStyle, TextOverflow};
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
pub const MODEL: &str = "codeArena.remote.model";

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
    /// The folder of the host this window is for, as the link says it; none: the person chooses it.
    folder: RwSignal<Option<String>>,
    /// The person asked to connect since the link last dropped: a question may open a box.
    asked_to: RwSignal<bool>,
    /// What the host asks for again after a drop, while nobody asked to connect.
    wants: RwSignal<Option<&'static str>>,
    /// How this host's models are asked.
    models: RwSignal<Option<Models>>,
    /// Whether Connect to Host… asked for the hosts (their reply opens its pick).
    asked: RwSignal<bool>,
    /// The host's folder picker: its host and the folder it asked to be listed.
    picker: RwSignal<Option<(String, String)>>,
    /// The last folder the picker could list: it goes back there when another cannot be.
    good: RwSignal<Option<String>>,
    /// The host's home, as its probe said it.
    home: RwSignal<Option<String>>,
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
            folder: s.create_rw_signal(None),
            asked_to: s.create_rw_signal(false),
            wants: s.create_rw_signal(None),
            models: s.create_rw_signal(None),
            asked: s.create_rw_signal(false),
            picker: s.create_rw_signal(None),
            good: s.create_rw_signal(None),
            home: s.create_rw_signal(None),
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

/// A host's name in a sentence: without the user and the port (`sara@devbox:2222` is devbox).
pub fn short(host: &str) -> String {
    let name = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let bare = match name.strip_prefix('[') {
        Some(six) => six.split(']').next().unwrap_or(six),
        None if name.matches(':').count() == 1 => name.split(':').next().unwrap_or(name),
        None => name,
    };
    if bare.is_empty() { host.to_string() } else { bare.to_string() }
}

/// Whether a question of ssh's may open a box now: while a window's first link is made (the person opened it), and
/// after that only once they asked to connect again. A retry by itself asks nobody.
pub fn may_ask(ui: Ui, host: &str) -> bool {
    let me = me(ui);
    let this = me.host.with_untracked(|h| h.as_deref() == Some(host));
    !this || me.asked_to.get_untracked() || me.link.with_untracked(|l| !l.was_up)
}

/// A question that opened no box: the banner says what the host asks for.
pub fn asks_again(ui: Ui, kind: crate::remote_ask::Kind) {
    use crate::remote_ask::Kind;
    let what = match kind {
        Kind::Password => "your password",
        Kind::Passphrase => "your key's passphrase",
        Kind::Key => "a look at its key",
        Kind::Host | Kind::Confirm | Kind::Notice => "you",
    };
    me(ui).wants.set(Some(what));
}

/// Connect again now, as the person asks: what ssh asks may open a box.
pub fn reconnect(ui: Ui, send: &Send) {
    wanted(ui);
    send(json!({"type": "remote_reconnect"}));
}

fn wanted(ui: Ui) {
    let me = me(ui);
    if !me.asked_to.get_untracked() {
        me.asked_to.set(true);
    }
    if me.wants.with_untracked(Option::is_some) {
        me.wants.set(None);
    }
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

impl Link {
    /// The link as `m` (`remote_link`) says it, after this one.
    fn next(&self, m: &Value) -> Link {
        let state = m["state"].as_str().unwrap_or("").to_string();
        let was_up = self.was_up || state == "up";
        let tried = state != "up" && (self.tried || matches!(state.as_str(), "lost" | "failed"));
        // One never up yet keeps its reason while it is tried again: the words are not taken away as they are read.
        let kept = if state == "connecting" && !was_up { self.error.as_str() } else { "" };
        Link {
            // The last words of a program on the host may be in it.
            error: crate::remote_ask::plain_words(m["error"].as_str().unwrap_or(kept), MOST_WHY),
            retry_in: m["retry_in"].as_u64().unwrap_or(0),
            was_up,
            tried,
            keeps_min: m["keeps_min"].as_u64().unwrap_or(0),
            state,
        }
    }
}

/// The most characters of a reason the banner says: a host's own words may be of any length, the banner is a few lines.
const MOST_WHY: usize = 400;

/// The words of the banner of a window whose link is down; none while it is up, or still being made at the start.
/// `here`: its models are asked through this computer, so the model waits for the window.
pub fn banner_text(host: &str, l: &Link, here: bool) -> Option<String> {
    let why = match l.error.trim_end_matches('.') {
        "" => String::new(),
        e if e.ends_with('…') => format!(" {e}"),
        e => format!(" {e}."),
    };
    if l.keeps_min > 0 {
        let minutes = minutes_words(l.keeps_min);
        let on = if here {
            format!("Its commands go on there, for up to {minutes}; the model waits for this window.")
        } else {
            format!("The task goes on there, for up to {minutes}.")
        };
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

/// The rows of Connect to Host…: the hosts used before, each with the folders opened there; then the hosts of
/// `~/.ssh/config`. One that could not be reached the last time says why.
pub fn host_rows(m: &Value) -> Vec<quick::Item> {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
    };
    let (configured, mut recent) = (strings(&m["hosts"]), strings(&m["recent"]));
    let folders: Vec<(String, String)> = m["folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| Some((f["host"].as_str()?.to_string(), f["folder"].as_str()?.to_string())))
        .filter(|(_, f)| !f.is_empty())
        .collect();
    let failed = |h: &str| {
        m["failed"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|f| f["host"] == h)
            .and_then(|f| f["error"].as_str())
            .map(crate::remote_ask::shown_words)
            .filter(|e| !e.is_empty())
    };
    let row = |h: &str, glyph: &'static str| {
        let id = format!("host:{h}");
        match failed(h) {
            // The row has said the host's name, and is short.
            Some(why) => quick::item(&id, &format!("Reconnect to {h}"))
                .description(why.strip_prefix(h).map_or(why.as_str(), str::trim_start))
                .icon("warning"),
            None => quick::item(&id, h).icon(glyph),
        }
    };
    for (h, _) in &folders {
        if !recent.contains(h) {
            recent.push(h.clone());
        }
    }
    let mut items = Vec::new();
    for h in &recent {
        items.push(row(h, "history").group("used before"));
        for (_, f) in folders.iter().filter(|(on, _)| on == h) {
            items.push(
                quick::item(&format!("folder:{h}\n{f}"), f)
                    .description(&format!("on {h}"))
                    .icon("folder")
                    .group("used before"),
            );
        }
    }
    items.extend(configured.iter().filter(|h| !recent.contains(h)).map(|h| row(h, "remote").group("~/.ssh/config")));
    items
}

fn hosts_pick(ui: Ui, send: &Send, m: &Value) {
    let items = host_rows(m);
    let words = if items.is_empty() {
        "Type user@host, or user@host:port."
    } else {
        "Select a host or a folder, or type user@host or user@host:port"
    };
    let send = send.clone();
    quick::pick("Connect to SSH Host")
        .placeholder(words)
        .items(items)
        .free(|typed| {
            let t = typed.trim();
            (!t.is_empty() && !t.contains(char::is_whitespace))
                .then(|| quick::item(&format!("host:{t}"), &format!("Connect to {t}")).icon("plug"))
        })
        .open(ui, move |item| {
            let Some(id) = item.map(|i| i.id) else { return };
            // A window of its own at once: what is asked and what goes wrong is said there.
            if let Some(host) = id.strip_prefix("host:") {
                send(json!({"type": "remote_open", "host": host}));
            } else if let Some((host, folder)) = id.strip_prefix("folder:").and_then(|f| f.split_once('\n')) {
                send(json!({"type": "remote_open", "host": host, "folder": folder}));
            }
        });
}

/// A byte count as the person reads it, in millions of bytes.
fn size_text(n: u64) -> String {
    if n >= 1_000_000 { format!("{:.1} MB", n as f64 / 1e6) } else { format!("{} KB", n.div_ceil(1000)) }
}

/// The system a build is for, in words.
fn system_words(m: &Value) -> String {
    let word = |k: &str| m[k].as_str().unwrap_or("");
    let rid = word("rid").trim_end_matches("-static");
    match rid.split_once('-') {
        Some(("linux", arch)) => format!("Linux {arch}"),
        Some(("osx", arch)) => format!("macOS {arch}"),
        Some(("win", arch)) => format!("Windows {arch}"),
        _ => crate::remote_ask::shown_words(&format!("{} {}", word("os"), word("arch"))),
    }
}

/// The question asked before anything is put on a host: what, how big, from where, to where.
pub fn install_question(m: &Value) -> (String, String) {
    let host = short(m["host"].as_str().unwrap_or(""));
    let system = system_words(m);
    let version = env!("CARGO_PKG_VERSION");
    let others: Vec<&str> = m["others"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let others = crate::remote_ask::shown_words(&others.join("; "));
    let has = if others.is_empty() { String::new() } else { format!(" It has {others}.") };
    let size = m["size"].as_u64().filter(|s| *s > 0).map(|s| format!(" ({})", size_text(s))).unwrap_or_default();
    let what = match m["from"].as_str().unwrap_or("") {
        "" | "here" | "local" => {
            format!("Send this computer's build for {system}{size} to ~/.code-arena/bin on {host}?")
        }
        from => {
            let from = if from.eq_ignore_ascii_case("github") {
                "GitHub".into()
            } else {
                crate::remote_ask::shown_words(from)
            };
            format!(
                "Download its build for {system}{size} from {from} to this computer and send it to ~/.code-arena/bin \
                 on {host}?"
            )
        }
    };
    (
        format!("{host} has no Code Arena {version}."),
        format!("{what} Its SHA-256 is checked here and there. {host} itself needs no internet.{has}"),
    )
}

/// The tick under that question.
const TOOLS_TOO: &str = "Let the agent there use Arena's tools too (web search, Core Intel, your memory and old chats)";

/// The question itself; a no sends nothing, and the page (or the banner) offers it again.
pub fn ask_to_send(ui: Ui, send: &Send, m: &Value) {
    let host = m["host"].as_str().unwrap_or("").to_string();
    let (question, detail) = install_question(m);
    // A choice made before (Model for This Host…) is not asked again.
    let ask = dialog::ask(&question).kind(dialog::Kind::Question).detail(&detail).button("Send It");
    let chosen = me(ui).models.with_untracked(|m| m.as_ref().is_some_and(|m| !m.choice.is_empty()));
    let ask = if chosen { ask } else { ask.checkbox(TOOLS_TOO, false) };
    let send = send.clone();
    ask.open(ui, move |a| {
        if a.yes() {
            wanted(ui);
            if a.checked {
                send(json!({"type": "remote_model", "host": host, "choice": "here_tools"}));
            }
            crate::remote_page::sending(ui);
            send(json!({"type": "remote_install", "host": host}));
        }
    });
}

/// What the window's process says of its own host while it connects; another host's is not this window's.
fn connected(ui: Ui, send: &Send, m: &Value) {
    let me = me(ui);
    if me.host.with_untracked(|h| h.is_none() || h.as_deref() != m["host"].as_str()) {
        return;
    }
    match m["status"].as_str().unwrap_or("") {
        "install" => ask_to_send(ui, send, m),
        "ready" => {
            if let Some(home) = m["home"].as_str().filter(|h| !h.is_empty()) {
                me.home.set(Some(home.to_string()));
            }
            if me.folder.with_untracked(Option::is_none) && !ui.loaded.get_untracked() {
                choose_folder(ui, send);
            }
        }
        // Before the session is there the page says it, once it is there the banner has the link's own words.
        "error" if ui.loaded.get_untracked() => {
            toast::error(ui, m["error"].as_str().unwrap_or("The host could not be reached."));
        }
        _ => {}
    }
}

/// The host's folder chooser, from its home.
pub fn choose_folder(ui: Ui, send: &Send) {
    let me = me(ui);
    if let Some(host) = me.host.get_untracked() {
        let home = me.home.get_untracked().unwrap_or_else(|| "/".into());
        list(ui, send, &host, &home);
    }
}

/// A folder of the host's asked to be listed for its picker.
fn list(ui: Ui, send: &Send, host: &str, path: &str) {
    me(ui).picker.set(Some((host.to_string(), path.to_string())));
    send(json!({"type": "remote_folders", "host": host, "path": path, "key": KEY}));
}

/// The host's folder picker over a folder it listed: Open it, `..`, its folders (those that begin with a dot last), a
/// new one; a whole path typed is gone to.
fn folders_pick(ui: Ui, send: &Send, m: &Value) {
    let me = me(ui);
    let host = m["host"].as_str().unwrap_or("").to_string();
    let Some((asked_host, asked)) = me.picker.get_untracked() else { return };
    if asked_host != host || (m.get("path").is_some() && m["path"] != asked.as_str()) {
        return;
    }
    // Where the chooser was, when a folder cannot be listed: a path typed wrong does not end it.
    let good = me.good.get_untracked();
    if let Some(e) = m["error"].as_str() {
        toast::error(ui, &format!("{}: {}", short(&host), crate::remote_ask::shown_words(e)));
        match good {
            Some(dir) if dir != asked => list(ui, send, &host, &dir),
            _ => {
                me.picker.set(None);
                me.good.set(None);
                crate::remote_page::choosing(ui, true);
                send(json!({"type": "remote_folders_done", "host": host}));
            }
        }
        return;
    }
    let dir = m["dir"].as_str().unwrap_or(&asked).to_string();
    me.good.set(Some(dir.clone()));
    let folders: Vec<String> = m["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["dir"] == true)
        .filter_map(|e| e["name"].as_str().map(str::to_string))
        .collect();
    let home = me.home.get_untracked();
    let folders = crate::open_folder::dots_last(folders);
    let mut items = crate::open_folder::rows(&dir, m["parent"].as_str(), &folders, &[], home.as_deref());
    items.push(quick::item("new:", "New Folder...").icon("new-folder"));
    crate::remote_page::choosing(ui, true);
    let send = send.clone();
    let shown = crate::open_folder::tilde(&dir, home.as_deref());
    quick::pick(&crate::open_folder::title(Some(&host)))
        .placeholder(&format!("{shown}: type to narrow, or a whole path of {}", short(&host)))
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
                me.good.set(None);
                me.folder.set(Some(folder.to_string()));
                crate::remote_page::choosing(ui, false);
                wanted(ui);
                send(json!({"type": "remote_start", "host": host, "folder": folder}));
            } else if let Some(path) = id.strip_prefix("go:") {
                list(ui, &send, &host, path);
            } else if id == "new:" {
                new_folder(ui, &send, host, dir);
            } else {
                // Left: the page offers it again.
                me.picker.set(None);
                me.good.set(None);
                send(json!({"type": "remote_folders_done", "host": host}));
            }
        });
}

/// New Folder…: its name asked, made in the folder shown, and gone into.
fn new_folder(ui: Ui, send: &Send, host: String, dir: String) {
    let send = send.clone();
    quick::input("New Folder")
        .placeholder("Name")
        .prompt(&format!(
            "A new folder in {} on {}",
            crate::open_folder::tilde(&dir, me(ui).home.get_untracked().as_deref()),
            short(&host)
        ))
        .validate(|v| folder_name(v).err().map(str::to_string))
        .open(ui, move |name| match name.as_deref().map(folder_name) {
            Some(Ok(name)) => {
                let path = crate::open_folder::join(&dir, name);
                me(ui).picker.set(Some((host.clone(), path.clone())));
                send(json!({"type": "remote_folder_new", "host": host, "path": path, "key": KEY}));
            }
            // Back to the folder it was asked in.
            _ => list(ui, &send, &host, &dir),
        });
}

/// A name a folder may be given, or why not.
fn folder_name(typed: &str) -> Result<&str, &'static str> {
    let name = typed.trim();
    match name {
        "" => Err("A name is needed."),
        "." | ".." => Err("That is not a name."),
        n if n.contains('/') => Err("A name has no / in it."),
        n if n.chars().any(char::is_control) || n.len() > 255 => Err("That is not a name."),
        n => Ok(n),
    }
}

/// How a host's models are asked, as the window's process says it (`remote_model{choice, uses, own_login, asked}`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Models {
    /// What was chosen for this host (empty: nothing yet).
    choice: String,
    /// What is used now: one of the choices' words.
    uses: String,
    own_login: bool,
    /// The requests asked through this computer since the window opened.
    asked: u64,
}

impl Models {
    fn of(m: &Value) -> Models {
        let word = |k: &str| m[k].as_str().filter(|w| CHOICES.iter().any(|c| c.0 == *w)).unwrap_or("").to_string();
        Models {
            choice: word("choice"),
            uses: word("uses"),
            own_login: m["own_login"] == true,
            asked: m["asked"].as_u64().unwrap_or(0),
        }
    }

    /// Asked through this computer: the model waits while the link is down.
    fn here(&self) -> bool {
        matches!(self.uses.as_str(), "here" | "here_tools")
    }

    /// The tip's line.
    fn tip(&self, host: &str) -> Option<String> {
        let host = short(host);
        Some(match self.uses.as_str() {
            "here" | "here_tools" => {
                let asked = match self.asked {
                    0 => String::new(),
                    1 => ", 1 request".into(),
                    n => format!(", {n} requests"),
                };
                let tools = if self.uses == "here_tools" { ", with Arena's tools" } else { "" };
                format!("Models: asked through this computer{tools}{asked}")
            }
            "lend" => format!("Models: {host} asks with this computer's key"),
            "own" => format!("Models: {host}'s own login"),
            "none" => "Models: none".into(),
            _ => return None,
        })
    }
}

/// The five ways a host's models are asked: the word the window's process takes, and what the person reads.
const CHOICES: [(&str, &str, &str); 5] = [
    ("here", "Through this computer: models", "The default. Your key stays here."),
    ("here_tools", "Through this computer: models and Arena's tools", "Web search, memory, old chats."),
    ("lend", "Lend this computer's key to HOST", "HOST works on while this computer sleeps."),
    ("own", "HOST's own login", "HOST asks Arena with the key it signed in with."),
    ("none", "None", "The editor, the terminal and git, with no agent."),
];

/// What was to be opened: the address, or the port alone, which has no address or an empty one.
fn forwarded_what(m: &Value) -> String {
    let port = || format!("Port {}", m["port"].as_u64().unwrap_or(0));
    m["url"].as_str().filter(|u| !u.is_empty()).map_or_else(port, str::to_string)
}

/// Why it is not open here; and where, when it is forwarded and no program here opened it, to be opened by hand.
fn not_opened(m: &Value, what: &str, e: &str) -> String {
    let at = m["local"].as_str().map(|at| format!(" It is forwarded to {at}.")).unwrap_or_default();
    format!("{what} could not be opened here: {}.{at}", e.trim_end_matches('.'))
}

/// The person signed in on this computer from this window: the host is asked for through it from now on, or in the
/// way chosen before when that is this computer's too. The window's process then tells the session there.
pub fn signed_in_here(ui: Ui, send: &Send) {
    let Some(host) = host_now() else { return };
    let chosen = me(ui).models.with_untracked(|m| m.as_ref().map(|m| m.choice.clone()).unwrap_or_default());
    let choice = if matches!(chosen.as_str(), "here_tools" | "lend") { chosen.as_str() } else { "here" };
    send(json!({"type": "remote_model", "host": host, "choice": choice}));
}

/// Model for This Host…: the five choices, the one in force lit.
fn model_pick(ui: Ui, send: &Send) {
    let me = me(ui);
    let Some(host) = me.host.get_untracked() else { return };
    let name = short(&host);
    let now = me.models.get_untracked().unwrap_or_default();
    let rows = CHOICES
        .iter()
        .map(|(id, words, what)| {
            let mut what = what.replace("HOST", &name);
            if *id == "own" && !now.own_login {
                what = format!("{name} is not signed in yet: Sign In to Arena on the Host...");
            }
            let on = if now.uses == *id { "check" } else { "blank" };
            quick::item(id, &words.replace("HOST", &name)).description(&what).icon(on)
        })
        .collect();
    let send = send.clone();
    quick::pick("Model for This Host")
        .placeholder(&format!("How {name}'s models are asked"))
        .items(rows)
        .active(&now.uses)
        .open(ui, move |item| {
            let Some(choice) = item.map(|i| i.id) else { return };
            if choice == "lend" {
                lend(ui, &send, host);
            } else {
                send(json!({"type": "remote_model", "host": host, "choice": choice}));
            }
        });
}

/// The key is lent only once the person has read what that means.
fn lend(ui: Ui, send: &Send, host: String) {
    let name = short(&host);
    let send = send.clone();
    dialog::ask(&format!("Lend this computer's key to {name}?"))
        .kind(dialog::Kind::Warning)
        .detail(&format!(
            "{name} gets your Arena key for this session. It is not written there, but {name}'s administrator, or \
             anybody who has broken into it, can read it and use it after this window closes. A task there then works \
             on while this computer sleeps. {name} must be able to reach Arena."
        ))
        .button("Lend the Key")
        .open(ui, move |a| {
            if a.yes() {
                send(json!({"type": "remote_model", "host": host, "choice": "lend"}));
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
        rows.push(quick::item(MODEL, "Model for This Host...").icon("sparkle"));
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
                Some(h) => {
                    let models = me.models.with(|m| m.as_ref().and_then(|m| m.tip(&h)));
                    let more = models.map(|m| format!("\n{m}")).unwrap_or_default();
                    format!("Editing on {h}: Reconnect, Model, Sign In, or another host{more}")
                }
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

/// What the banner of a window whose session is there says while the link is down: what is sent to the host (followed);
/// that it asks for something again; else why, and when it is tried again.
pub fn banner_now(ui: Ui) -> Option<String> {
    let me = me(ui);
    let host = me.host.get()?;
    let link = me.link.get();
    if link.state == "up" {
        return None;
    }
    if let Some(p) = crate::remote_page::progress(ui) {
        return Some(format!("{host}: {p}"));
    }
    if let Some(what) = me.wants.get().filter(|_| link.state == "failed" || link.state == "lost") {
        return Some(format!("The link to {host} dropped. {} asks for {what} again.", short(&host)));
    }
    banner_text(&host, &link, me.models.with(|m| m.as_ref().is_some_and(Models::here)))
}

/// The banner of a window whose link is down, and Reconnect (or Cancel, or Send It…). Before the session is there the
/// page of steps has the word.
fn link_banner(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let me = me(ui);
    let text = floem::reactive::create_memo(move |_| if ui.loaded.get() { banner_now(ui) } else { None });
    let sends = move || crate::remote_page::progress(ui).is_some();
    let again = {
        let send = send.clone();
        crate::widgets::button(t, "Reconnect", true, move || reconnect(ui, &send))
    };
    let offer = {
        let send = send.clone();
        crate::widgets::button(t, "Send It...", true, move || {
            if let Some(m) = crate::remote_page::offer(ui) {
                ask_to_send(ui, &send, &m);
            }
        })
    };
    let stop = crate::widgets::button(t, "Cancel", false, move || crate::remote_page::stop(ui, &send));
    container(
        h_stack((
            icon("debug-disconnect", 16.0)
                .style(move |s| s.flex_shrink(0.0_f32).margin_right(6.0).color(t.get().notify_warning)),
            // Whole, on as many lines as it takes: what to do about it is at its end.
            label(move || text.get().unwrap_or_default()).style(|s| {
                s.flex_grow(1.0_f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .margin_right(8.0)
                    .font_size(12.0)
                    .text_overflow(TextOverflow::Wrap)
            }),
            offer.style(move |s| s.flex_shrink(0.0_f32).apply_if(!crate::remote_page::offers(ui), |s| s.hide())),
            again.style(move |s| {
                let hidden = me.link.with(|l| l.state == "connecting") || sends() || crate::remote_page::offers(ui);
                s.flex_shrink(0.0_f32).apply_if(hidden, |s| s.hide())
            }),
            stop.style(move |s| s.flex_shrink(0.0_f32).apply_if(!sends(), |s| s.hide())),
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
    .style(move |s| s.width_full().apply_if(text.with(Option::is_none), |s| s.hide()))
    .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, send: &Send) {
    SEND.with(|s| *s.borrow_mut() = Some(send.clone()));
    commands::add(command(CONNECT, "Remote-SSH", "Connect to Host...", connect));
    commands::add(
        command(RECONNECT, "Remote-SSH", "Reconnect", reconnect).when(|ui| me(ui).host.with_untracked(Option::is_some)),
    );
    commands::add(
        command(MODEL, "Remote-SSH", "Model for This Host...", model_pick)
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
            // Named by the link or chosen here; a link that names none leaves the one chosen.
            if let Some(f) = m["folder"].as_str().filter(|f| !f.is_empty())
                && me.folder.with_untracked(|was| was.as_deref() != Some(f))
            {
                me.folder.set(Some(f.to_string()));
            }
            if m["state"] == "up" {
                // Asked for and there: what a later retry by itself is asked opens no box.
                me.asked_to.set(false);
                me.wants.set(None);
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
        "remote_model" if me.host.with_untracked(|h| h.as_deref() == m["host"].as_str()) => {
            if let Some(e) = m["error"].as_str() {
                toast::error(ui, e);
            }
            let now = Some(Models::of(m));
            if me.models.with_untracked(|was| *was != now) {
                me.models.set(now);
            }
        }
        // The session is there: a chooser still open has nothing to choose.
        "state" if me.picker.with_untracked(Option::is_some) => {
            me.picker.set(None);
            me.good.set(None);
            quick::cancel(ui);
        }
        "remote_folders" => folders_pick(ui, send, m),
        "remote_open" => {
            let host = m["host"].as_str().unwrap_or("");
            match m["error"].as_str() {
                Some(e) => toast::error(ui, e),
                None => toast::info(
                    ui,
                    &match m["folder"].as_str().filter(|f| !f.is_empty()) {
                        Some(f) => format!("{f} on {host} opens in a new window."),
                        None => format!("{host} opens in a new window."),
                    },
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
            let what = forwarded_what(m);
            if let Some(e) = m["error"].as_str() {
                toast::error(ui, &not_opened(m, &what, e));
            } else if let Some(at) = m["local"].as_str() {
                ui.message.set(format!("{what} is open here at {at}"));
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
            banner_text("dev@box", &l("lost", "dev@box could not be reached: Connection refused", 4, true), false)
                .as_deref(),
            Some(
                "The link to dev@box dropped. dev@box could not be reached: Connection refused. Connecting again in 4 s."
            )
        );
        assert_eq!(banner_text("dev@box", &l("up", "", 0, true), false), None);
        // The first link, being made, is the status bar's to say, not a banner's.
        assert_eq!(banner_text("dev@box", &l("connecting", "", 0, false), false), None);
        assert_eq!(
            banner_text("dev@box", &l("connecting", "", 0, true), false).as_deref(),
            Some("Connecting to dev@box again...")
        );
        assert_eq!(
            banner_text("b", &l("failed", "No key.", 0, false), false).as_deref(),
            Some("Not connected to b. No key.")
        );
        let said = |error: String| Link::default().next(&json!({"state": "failed", "error": error}));
        let long = banner_text("b", &said("\u{e9}".repeat(9000)), false).expect("a banner");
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
            (l.tried, banner_text("box", &l, false))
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
        let says = |l: Link| banner_text("box", &l, false).expect("a banner");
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
        assert_eq!(banner_text("box", &l("up", 0, 60), false), None);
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

    /// A window on `host`, still being connected, and what it says.
    fn window_on(host: &str) -> (Ui, Send, std::rc::Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let said = std::rc::Rc::new(RefCell::new(Vec::<Value>::new()));
        let s = said.clone();
        let send: Send = std::rc::Rc::new(move |v| s.borrow_mut().push(v));
        both(ui, &json!({"type": "remote_link", "host": host, "state": "connecting", "folder": null}), &send);
        (ui, send, said)
    }

    /// Taken in by this part and by the page's, as the window gives it to both.
    fn both(ui: Ui, m: &Value, send: &Send) {
        take(ui, m, send);
        crate::remote_page::take(ui, m, send);
    }

    #[test]
    fn nothing_is_uploaded_until_the_person_says_yes() {
        let (ui, send, said) = window_on("dev@box");
        let install = json!({"type": "remote_connect", "host": "dev@box", "status": "install", "rid": "linux-x64-static",
                             "size": 18_200_000, "from": "github",
                             "others": ["/usr/bin/code-arena: code-arena 0.7.0"]});
        let (q, detail) = install_question(&install);
        assert_eq!(q, format!("box has no Code Arena {}.", env!("CARGO_PKG_VERSION")));
        assert_eq!(
            detail,
            "Download its build for Linux x64 (18.2 MB) from GitHub to this computer and send it to ~/.code-arena/bin \
             on box? Its SHA-256 is checked here and there. box itself needs no internet. It has /usr/bin/code-arena: \
             code-arena 0.7.0."
        );
        // A build that is here already, and one whose size nobody said.
        let here = json!({"host": "dev@box", "rid": "osx-arm64", "from": "here"});
        assert!(
            install_question(&here).1.starts_with("Send this computer's build for macOS arm64 to ~/.code-arena/bin")
        );
        // A reply for a host this window is not on is passed over.
        both(ui, &json!({"type": "remote_connect", "host": "other", "status": "install"}), &send);
        assert!(!dialog::is_open(ui));
        both(ui, &install, &send);
        assert!(dialog::is_open(ui));
        dialog::cancel(ui);
        assert!(said.borrow().is_empty(), "nothing was sent");
        // The page offers it again.
        let m = crate::remote_page::offer(ui).expect("still offered");
        ask_to_send(ui, &send, &m);
        dialog::choose(ui, 0);
        assert_eq!(said.borrow().as_slice(), [json!({"type": "remote_install", "host": "dev@box"})]);
        assert!(crate::remote_page::offer(ui).is_none());
        // Ready, the host's folders are asked for from its home.
        both(ui, &json!({"type": "remote_connect", "host": "dev@box", "status": "ready", "home": "/home/dev"}), &send);
        assert_eq!(
            said.borrow().last(),
            Some(&json!({"type": "remote_folders", "host": "dev@box", "path": "/home/dev", "key": KEY}))
        );
        both(
            ui,
            &json!({"type": "remote_folders", "host": "dev@box", "path": "/home/dev", "dir": "/home/dev",
                    "parent": "/home", "entries": [{"name": "app", "dir": true}, {"name": "x.txt", "dir": false}]}),
            &send,
        );
        assert!(quick::is_open(ui));
        // Left, the page offers to choose; the session's `state` closes one still open.
        quick::cancel(ui);
        assert_eq!(said.borrow().last(), Some(&json!({"type": "remote_folders_done", "host": "dev@box"})));
    }

    #[test]
    fn a_host_chosen_opens_a_window_at_once_and_a_folder_used_before_opens_there() {
        let m = json!({"type": "remote_hosts", "hosts": ["build", "dev@box"], "recent": ["dev@box"],
                       "folders": [{"host": "dev@box", "folder": "/work/app"}, {"host": "sara@old", "folder": "/x"}],
                       "failed": [{"host": "build", "error": "build could not be reached: timed out"}]});
        let rows = host_rows(&m);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            ["host:dev@box", "folder:dev@box\n/work/app", "host:sara@old", "folder:sara@old\n/x", "host:build"]
        );
        assert_eq!((rows[1].label.as_str(), rows[1].description.as_str()), ("/work/app", "on dev@box"));
        // The one that failed says why, and is connected to again from here.
        assert_eq!(
            (rows[4].label.as_str(), rows[4].description.as_str()),
            ("Reconnect to build", "could not be reached: timed out")
        );
        assert!(host_rows(&json!({"hosts": [], "recent": []})).is_empty());
    }

    #[test]
    fn a_host_s_name_in_a_sentence_has_no_user_and_no_port() {
        for (host, name) in [
            ("sara@devbox", "devbox"),
            ("sara@devbox:2222", "devbox"),
            ("devbox", "devbox"),
            ("a@b@c", "c"),
            ("sara@[2001:db8::1]:22", "2001:db8::1"),
            ("2001:db8::1", "2001:db8::1"),
        ] {
            assert_eq!(short(host), name);
        }
    }

    #[test]
    fn a_new_folder_is_named_made_and_gone_into() {
        let (ui, send, said) = window_on("dev@box");
        new_folder(ui, &send, "dev@box".into(), "/home/dev".into());
        assert!(quick::is_open(ui));
        for bad in ["", " ", ".", "..", "a/b", "a\nb"] {
            assert!(folder_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(folder_name(" app "), Ok("app"));
        // Left with no name, the folder it was asked in is shown again.
        quick::cancel(ui);
        assert_eq!(said.borrow().last().map(|m| m["path"].clone()), Some(json!("/home/dev")));
    }

    #[test]
    fn while_the_model_is_asked_through_this_computer_the_banner_says_that_it_waits() {
        let (ui, send, _) = window_on("dev@box");
        ui.loaded.set(true);
        let says = |uses: &str| {
            both(
                ui,
                &json!({"type": "remote_model", "host": "dev@box", "choice": "", "uses": uses, "asked": 214}),
                &send,
            );
            both(ui, &json!({"type": "remote_link", "host": "dev@box", "state": "up"}), &send);
            both(ui, &json!({"type": "remote_link", "host": "dev@box", "state": "lost", "keeps_min": 60}), &send);
            banner_now(ui).expect("a banner")
        };
        assert_eq!(
            says("here"),
            "The link to dev@box dropped. Its commands go on there, for up to 60 minutes; the model waits for this \
             window. Connecting again."
        );
        assert_eq!(
            says("own"),
            "The link to dev@box dropped. The task goes on there, for up to 60 minutes. Connecting again."
        );
        let tip = |uses: &str, asked: u64| {
            Models::of(&json!({"uses": uses, "asked": asked})).tip("dev@box").unwrap_or_default()
        };
        assert_eq!(tip("here", 214), "Models: asked through this computer, 214 requests");
        assert_eq!(tip("here", 0), "Models: asked through this computer");
        assert_eq!(tip("own", 0), "Models: box's own login");
        assert_eq!(tip("anything", 0), "");
    }

    #[test]
    fn a_sign_in_here_has_the_host_asked_for_through_this_computer() {
        let (ui, send, said) = window_on("dev@box");
        let model = |choice: &str| json!({"type": "remote_model", "host": "dev@box", "choice": choice, "uses": "none"});
        for (chosen, then) in [("", "here"), ("own", "here"), ("none", "here"), ("here_tools", "here_tools")] {
            take(ui, &model(chosen), &send);
            said.borrow_mut().clear();
            signed_in_here(ui, &send);
            assert_eq!(
                said.borrow().as_slice(),
                [json!({"type": "remote_model", "host": "dev@box", "choice": then})],
                "{chosen}"
            );
        }
    }

    #[test]
    fn a_port_that_is_not_opened_is_named() {
        let says = |m: Value| not_opened(&m, &forwarded_what(&m), "taken.");
        assert_eq!(says(json!({"url": "", "port": 5173})), "Port 5173 could not be opened here: taken.");
        assert_eq!(
            says(json!({"url": "http://localhost:80/", "local": "http://localhost:4000/"})),
            "http://localhost:80/ could not be opened here: taken. It is forwarded to http://localhost:4000/."
        );
    }

    #[test]
    fn this_computer_s_key_is_lent_only_once_the_person_has_read_what_that_means() {
        let (ui, send, said) = window_on("dev@box");
        lend(ui, &send, "dev@box".into());
        assert!(dialog::is_open(ui));
        dialog::cancel(ui);
        assert!(said.borrow().is_empty());
        lend(ui, &send, "dev@box".into());
        dialog::choose(ui, 0);
        assert_eq!(said.borrow().as_slice(), [json!({"type": "remote_model", "host": "dev@box", "choice": "lend"})]);
    }
}
