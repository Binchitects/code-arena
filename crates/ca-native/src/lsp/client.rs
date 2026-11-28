//! The language servers' client: JSON-RPC over the session's `lsp_send` and `lsp_msg` (`ide_lsp.rs` in the driver
//! is the contract). The driver lists the servers (`lsp_servers`); the first found and not turned off for a
//! language starts once a file of it is open in a trusted folder, is initialized (the client's capabilities, what
//! other parts add with `add_capabilities`), told `initialized` and its settings, and from then on is asked and
//! told what the parts want: `request`, `notify`, `cancel`. What it asks of the window is answered here:
//! `workspace/configuration` from the settings the driver gives it, `workspace/workspaceFolders`, progress tokens
//! and registrations, `window/showMessageRequest` as a notification with its buttons; its log goes to the Output
//! view, its messages to notifications, its `$/progress` to the status bar. Another part takes a notification
//! (`on_notification`, published diagnostics) or a request (`on_request`, `workspace/applyEdit`) of its own.
//!
//! A server that ends by itself after it answered is started again when the driver says so (three times in three
//! minutes); one that failed, or that another window took over, starts again only by Restart Language Server.
//! Each window is its own client (`client` in every message), so two windows of a folder never answer each
//! other's server. What every part has (`register`, `take`) is said in `ext.rs`.

// The API is for the language server parts to come (completion, navigation, actions).
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::{Value, json};

use crate::state::{Send, Ui};
use crate::widgets::toast;

/// Restart Language Server: the one of the file shown (or of the Output's channel), stopped and started again.
pub const RESTART: &str = "codeArena.languageServer.restart";
/// Show Language Server Log: the Output view on its channel.
pub const SHOW_LOG: &str = "codeArena.languageServer.showLog";

/// The id the language servers' suggestions are provided under (`complete::provide`): where it is added and a
/// server suggests, the words of the open documents step aside.
pub const COMPLETION: &str = "lsp";

/// JSON-RPC's errors: no such method, and a request the server no longer runs to answer.
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const NOT_RUNNING: i64 = -32803;

/// A server the driver knows, as `lsp_servers` lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
    pub found: bool,
    pub path: String,
    pub version: String,
    /// Why it is not found or cannot run.
    pub reason: String,
    /// How to get it.
    pub install: String,
    /// The driver's word: running, stopped, failed, off, missing or restricted.
    pub state: String,
    /// What `workspace/configuration` is answered with.
    pub settings: Value,
}

impl Server {
    pub fn from_json(v: &Value) -> Server {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Server {
            id: s("id"),
            name: if s("name").is_empty() { s("id") } else { s("name") },
            languages: v["languages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l.as_str())
                .map(String::from)
                .collect(),
            found: v["found"].as_bool().unwrap_or(false),
            path: s("path"),
            version: s("version"),
            reason: s("reason"),
            install: s("install"),
            state: s("state"),
            settings: v["settings"].clone(),
        }
    }

    pub fn serves(&self, language: &str) -> bool {
        self.languages.iter().any(|l| l == language)
    }
}

/// Where a language's server is, as the window shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Ready,
    Failed,
    Restricted,
    Taken,
    Missing,
    Off,
}

impl Phase {
    /// What it says, in words.
    pub fn words(self) -> &'static str {
        match self {
            Phase::Starting => "starting",
            Phase::Ready => "ready",
            Phase::Failed => "failed",
            Phase::Restricted => "off until the folder is trusted",
            Phase::Taken => "in use by another window",
            Phase::Missing => "not installed",
            Phase::Off => "off",
        }
    }

    /// Whether it runs, or is on its way to.
    pub fn is_live(self) -> bool {
        matches!(self, Phase::Starting | Phase::Ready)
    }
}

/// A server's status: its phase, why (`detail`), what it is doing (`progress`).
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub version: String,
    pub phase: Phase,
    pub detail: String,
    pub progress: String,
    pub install: String,
}

impl Status {
    fn of(s: &Server, phase: Phase, detail: &str) -> Status {
        Status {
            id: s.id.clone(),
            name: s.name.clone(),
            version: s.version.clone(),
            phase,
            detail: detail.to_string(),
            progress: String::new(),
            install: s.install.clone(),
        }
    }

    /// Its phase in words, with what it does while it is ready.
    pub fn words(&self) -> String {
        if self.phase == Phase::Ready && !self.progress.is_empty() {
            format!("ready, {}", self.progress)
        } else {
            self.phase.words().to_string()
        }
    }
}

/// What a message from a server is.
#[derive(Debug, PartialEq)]
pub enum Kind<'a> {
    Request { id: &'a Value, method: &'a str },
    Notification { method: &'a str },
    Response { id: &'a Value },
    Invalid,
}

/// A message's kind: an id and a method ask, a method alone tells, an id alone answers.
pub fn kind(msg: &Value) -> Kind<'_> {
    let id = msg.get("id").filter(|i| i.is_number() || i.is_string());
    match (id, msg["method"].as_str()) {
        (Some(id), Some(method)) => Kind::Request { id, method },
        (None, Some(method)) => Kind::Notification { method },
        (Some(id), None) if msg.get("result").is_some() || msg.get("error").is_some() => Kind::Response { id },
        _ => Kind::Invalid,
    }
}

/// The value of a dotted section of a server's settings, nested (`{"yaml": {"format": …}}`) or flat
/// (`{"yaml.format.enable": true}`); null when it has none. An empty section is all of them.
pub fn section(settings: &Value, name: &str) -> Value {
    if name.is_empty() {
        return settings.clone();
    }
    let mut at = settings;
    let mut nested = true;
    for part in name.split('.') {
        match at.get(part) {
            Some(v) => at = v,
            None => {
                nested = false;
                break;
            }
        }
    }
    if nested {
        return at.clone();
    }
    if let Some(v) = settings.get(name) {
        return v.clone();
    }
    // Flat keys under it, made into the object they stand for.
    let prefix = format!("{name}.");
    let mut out = json!({});
    let mut any = false;
    for (k, v) in settings.as_object().into_iter().flatten() {
        let Some(rest) = k.strip_prefix(&prefix) else { continue };
        any = true;
        let mut o = &mut out;
        let parts: Vec<&str> = rest.split('.').collect();
        for (i, p) in parts.iter().enumerate() {
            if i + 1 == parts.len() {
                o[*p] = v.clone();
            } else {
                if !o[*p].is_object() {
                    o[*p] = json!({});
                }
                o = &mut o[*p];
            }
        }
    }
    if any { out } else { Value::Null }
}

/// The answer to `workspace/configuration`: each item's section of the settings, in order.
pub fn configuration(settings: &Value, params: &Value) -> Value {
    Value::Array(
        params["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|it| section(settings, it["section"].as_str().unwrap_or("")))
            .collect(),
    )
}

/// What `$/progress` says, as the status bar puts it: its title, its message, its percentage.
pub fn progress_text(title: &str, value: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !title.is_empty() {
        parts.push(title.to_string());
    }
    if let Some(m) = value["message"].as_str().filter(|m| !m.is_empty()) {
        parts.push(m.to_string());
    }
    if let Some(p) = value["percentage"].as_f64() {
        parts.push(format!("{}%", p.round() as i64));
    }
    parts.join(" ")
}

/// The capabilities every server is told the window has; the other parts add theirs (`add_capabilities`).
pub fn base_capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-16"]},
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "didChangeConfiguration": {"dynamicRegistration": false},
            "didChangeWatchedFiles": {"dynamicRegistration": true, "relativePatternSupport": false}
        },
        "textDocument": {
            "synchronization": {"dynamicRegistration": false, "willSave": false, "willSaveWaitUntil": false, "didSave": true}
        },
        "window": {
            "workDoneProgress": true,
            "showMessage": {"messageActionItem": {"additionalPropertiesSupport": false}}
        }
    })
}

/// What is done with a request's answer: its result, or its error.
pub type Done = Box<dyn FnOnce(Ui, &Send, Result<Value, Value>)>;
type AddCapabilities = Rc<dyn Fn(&mut Value)>;
type OnNotification = Rc<dyn Fn(Ui, &Send, &str, &Value)>;
type OnRequest = Rc<dyn Fn(Ui, &Send, &str, &Value, &Value)>;

thread_local! {
    static CAPABILITIES: RefCell<Vec<AddCapabilities>> = const { RefCell::new(Vec::new()) };
    static NOTIFICATIONS: RefCell<Vec<(&'static str, OnNotification)>> = const { RefCell::new(Vec::new()) };
    static REQUESTS: RefCell<Vec<(&'static str, OnRequest)>> = const { RefCell::new(Vec::new()) };
    static WINDOWS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Adds to the capabilities every server is told at its start (a part's `register`: completion, hover).
pub fn add_capabilities(add: impl Fn(&mut Value) + 'static) {
    CAPABILITIES.with(|c| c.borrow_mut().push(Rc::new(add)));
}

/// The capabilities a server is told: the base, then each part's.
pub fn capabilities_told() -> Value {
    let mut caps = base_capabilities();
    let adds: Vec<_> = CAPABILITIES.with(|c| c.borrow().clone());
    for add in adds {
        add(&mut caps);
    }
    caps
}

/// A notification of a server's that another part takes (`textDocument/publishDiagnostics`): given the server's
/// id and the params. The same method again takes the first's place.
pub fn on_notification(method: &'static str, f: impl Fn(Ui, &Send, &str, &Value) + 'static) {
    NOTIFICATIONS.with(|n| {
        let mut n = n.borrow_mut();
        n.retain(|(m, _)| *m != method);
        n.push((method, Rc::new(f)));
    });
}

/// A request of a server's that another part answers (`workspace/applyEdit`), given the server's id, the request's
/// id and the params; it answers with `reply`, then or later.
pub fn on_request(method: &'static str, f: impl Fn(Ui, &Send, &str, &Value, &Value) + 'static) {
    REQUESTS.with(|n| {
        let mut n = n.borrow_mut();
        n.retain(|(m, _)| *m != method);
        n.push((method, Rc::new(f)));
    });
}

/// A server running for this window: initialized or on its way, its requests waiting for answers.
struct Conn {
    ready: bool,
    next: i64,
    pending: HashMap<String, Done>,
    /// What is sent once it is initialized.
    queue: Vec<Value>,
    caps: Rc<Value>,
    /// The methods it registered for (`workspace/didChangeWatchedFiles`).
    registered: HashSet<String>,
    /// Its work in progress, by token: the title and the words now.
    progress: Vec<(String, String, String)>,
    settings: Value,
}

impl Conn {
    fn new(settings: Value) -> Conn {
        Conn {
            ready: false,
            next: 1,
            pending: HashMap::new(),
            queue: Vec::new(),
            caps: Rc::new(Value::Null),
            registered: HashSet::new(),
            progress: Vec::new(),
            settings,
        }
    }
}

#[derive(Default)]
struct Conns {
    by: HashMap<String, Conn>,
}

/// The window's client: the servers the driver lists, each one's status, and those running for it.
#[derive(Clone, Copy)]
pub struct Clients {
    /// The driver's list; none until it has said.
    pub servers: RwSignal<Option<Rc<Vec<Server>>>>,
    /// Each server's status, by id (set only when one changes).
    pub status: RwSignal<Rc<HashMap<String, Status>>>,
    /// This window's name to the driver.
    pub client: RwSignal<String>,
    asked: RwSignal<bool>,
    conns: RwSignal<Rc<RefCell<Conns>>>,
}

impl crate::ext::State for Clients {
    fn new(ui: Ui) -> Self {
        // Not kept anywhere: a later run of the window is another client, never one a server thinks it knows.
        let n = WINDOWS.with(|w| {
            w.set(w.get() + 1);
            w.get()
        });
        Clients {
            servers: ui.scope.create_rw_signal(None),
            status: ui.scope.create_rw_signal(Rc::new(HashMap::new())),
            client: ui.scope.create_rw_signal(format!("native-{}-{n}", std::process::id())),
            asked: ui.scope.create_rw_signal(false),
            conns: ui.scope.create_rw_signal(Rc::new(RefCell::new(Conns::default()))),
        }
    }
}

fn conns(ui: Ui) -> Rc<RefCell<Conns>> {
    ui.state::<Clients>().conns.get_untracked()
}

fn me(ui: Ui) -> String {
    ui.state::<Clients>().client.get_untracked()
}

/// The server the driver lists for a language: the first found and not off, else the first not off, else the
/// first (which says why none runs).
pub fn pick(servers: &[Server], language: &str) -> Option<Server> {
    let listed: Vec<&Server> = servers.iter().filter(|s| s.serves(language)).collect();
    let on: Vec<&Server> = listed.iter().copied().filter(|s| s.state != "off").collect();
    on.iter().find(|s| s.found).or(on.first()).or(listed.first()).map(|s| (*s).clone())
}

/// The status of the server for a language, followed; none when the driver knows none for it.
pub fn status_for(ui: Ui, language: &str) -> Option<Status> {
    let c = ui.state::<Clients>();
    let server = c.servers.with(|s| s.as_ref().and_then(|s| pick(s, language)))?;
    c.status.with(|st| st.get(&server.id).cloned())
}

/// A server's status now, not followed.
pub fn status_of(ui: Ui, id: &str) -> Option<Status> {
    ui.state::<Clients>().status.with_untracked(|s| s.get(id).cloned())
}

/// The server the driver lists by id, not followed.
pub fn server(ui: Ui, id: &str) -> Option<Server> {
    ui.state::<Clients>().servers.with_untracked(|s| s.as_ref().and_then(|s| s.iter().find(|x| x.id == id).cloned()))
}

fn set_status(ui: Ui, status: Status) {
    let s = ui.state::<Clients>().status;
    if s.with_untracked(|m| m.get(&status.id) == Some(&status)) {
        return;
    }
    s.update(|m| {
        Rc::make_mut(m).insert(status.id.clone(), status);
    });
}

fn change_status(ui: Ui, id: &str, f: impl FnOnce(&mut Status)) {
    if let Some(mut s) = status_of(ui, id) {
        f(&mut s);
        set_status(ui, s);
    }
}

/// The id of the server that is ready for a language, not followed.
pub fn ready_for(ui: Ui, language: &str) -> Option<String> {
    let id = ui.state::<Clients>().servers.with_untracked(|s| s.as_ref().and_then(|s| pick(s, language)))?.id;
    conns(ui).borrow().by.get(&id).filter(|c| c.ready).map(|_| id)
}

/// The ready server of a file's language (`language::now`), not followed.
pub fn server_for(ui: Ui, path: &str) -> Option<String> {
    ready_for(ui, crate::language::now(ui, path))
}

/// What a ready server said it can do (its `initialize` result's `capabilities`).
pub fn capabilities(ui: Ui, id: &str) -> Option<Rc<Value>> {
    conns(ui).borrow().by.get(id).filter(|c| c.ready).map(|c| c.caps.clone())
}

/// Whether the ready server of a file's language has a capability (`completionProvider`, `hoverProvider`).
pub fn serves(ui: Ui, path: &str, capability: &str) -> bool {
    let Some(id) = server_for(ui, path) else { return false };
    capabilities(ui, &id).is_some_and(|c| !c[capability].is_null() && c[capability] != false)
}

/// Whether a ready server registered for a method (`client/registerCapability`).
pub fn registered(ui: Ui, id: &str, method: &str) -> bool {
    conns(ui).borrow().by.get(id).is_some_and(|c| c.ready && c.registered.contains(method))
}

/// The servers ready for this window, by id.
pub fn ready_servers(ui: Ui) -> Vec<String> {
    conns(ui).borrow().by.iter().filter(|(_, c)| c.ready).map(|(id, _)| id.clone()).collect()
}

fn to_server(ui: Ui, send: &Send, id: &str, msg: Value) {
    send(json!({"type": "lsp_send", "server": id, "client": me(ui), "msg": msg}));
}

/// Asks a server: its answer, or its error, goes to `done`. Sent once it is initialized; none (and `done` is
/// dropped) when it does not run for this window. The request's id, to `cancel` it.
pub fn request(
    ui: Ui,
    send: &Send,
    id: &str,
    method: &str,
    params: Value,
    done: impl FnOnce(Ui, &Send, Result<Value, Value>) + 'static,
) -> Option<i64> {
    let conns = conns(ui);
    let mut c = conns.borrow_mut();
    let conn = c.by.get_mut(id)?;
    let n = conn.next;
    conn.next += 1;
    conn.pending.insert(json!(n).to_string(), Box::new(done));
    let msg = json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params});
    if conn.ready {
        drop(c);
        to_server(ui, send, id, msg);
    } else {
        conn.queue.push(msg);
    }
    Some(n)
}

/// Tells a server (sent once it is initialized; dropped when it does not run for this window).
pub fn notify(ui: Ui, send: &Send, id: &str, method: &str, params: Value) {
    let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
    let conns = conns(ui);
    let mut c = conns.borrow_mut();
    let Some(conn) = c.by.get_mut(id) else { return };
    if conn.ready {
        drop(c);
        to_server(ui, send, id, msg);
    } else {
        conn.queue.push(msg);
    }
}

/// A request no longer wanted: the server is told, and its answer is dropped.
pub fn cancel(ui: Ui, send: &Send, id: &str, request: i64) {
    let was = conns(ui).borrow_mut().by.get_mut(id).and_then(|c| c.pending.remove(&json!(request).to_string()));
    if was.is_some() {
        notify(ui, send, id, "$/cancelRequest", json!({"id": request}));
    }
}

/// Answers a server's request (`on_request`'s).
pub fn reply(ui: Ui, send: &Send, id: &str, request: &Value, result: Result<Value, Value>) {
    let msg = match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": request, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": request, "error": e}),
    };
    to_server(ui, send, id, msg);
}

/// Asks the driver for its list of servers again (the trust, the settings or the folder changed).
pub fn list(ui: Ui, send: &Send) {
    ui.state::<Clients>().asked.set(true);
    send(json!({"type": "lsp_servers"}));
}

/// Starts what the open files' languages want, and says why for the others: none runs in a folder not trusted,
/// one that failed or was taken over waits for Restart. Asks for the list first, once.
pub fn consider(ui: Ui, send: &Send, languages: &[&str]) {
    let c = ui.state::<Clients>();
    let Some(servers) = c.servers.get_untracked() else {
        if !languages.is_empty() && !c.asked.get_untracked() {
            list(ui, send);
        }
        return;
    };
    let restricted = crate::trust::restricted(ui);
    for lang in languages {
        let Some(s) = pick(&servers, lang) else { continue };
        let now = status_of(ui, &s.id).map(|s| s.phase);
        if now.is_some_and(|p| p.is_live() || p == Phase::Failed || p == Phase::Taken) {
            continue;
        }
        if s.state == "off" {
            set_status(ui, Status::of(&s, Phase::Off, "Turned off in the settings."));
        } else if !s.found || s.state == "missing" {
            let why = if s.reason.is_empty() { "It is not installed." } else { &s.reason };
            // Its log says why, once (each list comes here again): Show Language Server Log otherwise opens an
            // empty channel.
            if !super::super::output::last_says(ui, &s.id, why) {
                super::super::output::log(ui, &s.id, &s.name, why);
            }
            set_status(ui, Status::of(&s, Phase::Missing, why));
        } else if restricted || s.state == "restricted" {
            let why = "Language servers run the folder's code: they start once you trust the folder.";
            set_status(ui, Status::of(&s, Phase::Restricted, why));
        } else if now != Some(Phase::Off) {
            start(ui, send, &s);
        }
    }
}

fn start(ui: Ui, send: &Send, s: &Server) {
    let path = if s.path.is_empty() { String::new() } else { format!(" ({})", s.path) };
    super::super::output::log(ui, &s.id, &s.name, &format!("Starting {}{path}.", s.name));
    set_status(ui, Status::of(s, Phase::Starting, ""));
    send(json!({"type": "lsp_start", "server": s.id, "client": me(ui)}));
}

/// Restart Language Server for a server: whatever it was waiting for fails, it stops and starts again, and the
/// open files are opened in it again once it is initialized.
pub fn restart(ui: Ui, send: &Send, id: &str) {
    let Some(s) = server(ui, id) else { return };
    if !s.found {
        return;
    }
    gone(ui, send, id, "The language server is restarting.");
    super::super::output::log(ui, id, &s.name, &format!("Restarting {}.", s.name));
    set_status(ui, Status::of(&s, Phase::Starting, ""));
    send(json!({"type": "lsp_restart", "server": id, "client": me(ui)}));
}

/// A server no longer runs for this window: its requests fail, its documents are forgotten.
fn gone(ui: Ui, send: &Send, id: &str, why: &str) {
    let conn = conns(ui).borrow_mut().by.remove(id);
    let Some(conn) = conn else { return };
    let error = json!({"code": NOT_RUNNING, "message": why});
    for (_, done) in conn.pending {
        done(ui, send, Err(error.clone()));
    }
    super::sync::ended(ui, id);
    super::actions::ended(ui, id);
}

/// The server runs for this window: it is initialized, with what comes before it sent after.
fn initialize(ui: Ui, send: &Send, id: &str) {
    if conns(ui).borrow().by.contains_key(id) {
        return;
    }
    let settings = server(ui, id).map(|s| s.settings).unwrap_or(Value::Null);
    conns(ui).borrow_mut().by.insert(id.to_string(), Conn::new(settings));
    let folder = ui.folder.get_untracked();
    let name = folder.rsplit(['/', '\\']).find(|p| !p.is_empty()).unwrap_or("folder").to_string();
    let params = json!({
        "processId": null,
        "clientInfo": {"name": "Code Arena", "version": env!("CARGO_PKG_VERSION")},
        "locale": "en",
        "rootUri": "file:///",
        "workspaceFolders": [{"uri": "file:///", "name": name}],
        "capabilities": capabilities_told(),
        "trace": "off"
    });
    let n = {
        let conns = conns(ui);
        let mut c = conns.borrow_mut();
        let Some(conn) = c.by.get_mut(id) else { return };
        let n = conn.next;
        conn.next += 1;
        let server_id = id.to_string();
        conn.pending.insert(
            json!(n).to_string(),
            Box::new(move |ui: Ui, send: &Send, r: Result<Value, Value>| initialized(ui, send, &server_id, r)),
        );
        n
    };
    to_server(ui, send, id, json!({"jsonrpc": "2.0", "id": n, "method": "initialize", "params": params}));
}

/// The answer to `initialize`: the server is ready, told so and its settings, then what waited is sent and the
/// open files of its languages are opened in it.
fn initialized(ui: Ui, send: &Send, id: &str, r: Result<Value, Value>) {
    let Some(s) = server(ui, id) else { return };
    let result = match r {
        Ok(result) => result,
        Err(e) => {
            let why = e["message"].as_str().unwrap_or("It did not start.").to_string();
            super::super::output::log(ui, id, &s.name, &format!("Initialize failed: {why}"));
            gone(ui, send, id, &why);
            send(json!({"type": "lsp_stop", "server": id, "client": me(ui)}));
            set_status(ui, Status::of(&s, Phase::Failed, &why));
            return;
        }
    };
    let (queue, settings) = {
        let conns = conns(ui);
        let mut c = conns.borrow_mut();
        let Some(conn) = c.by.get_mut(id) else { return };
        conn.ready = true;
        conn.caps = Rc::new(result["capabilities"].clone());
        (std::mem::take(&mut conn.queue), conn.settings.clone())
    };
    to_server(ui, send, id, json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    let config = if settings.is_null() { json!({}) } else { settings };
    let told = json!({"jsonrpc": "2.0", "method": "workspace/didChangeConfiguration", "params": {"settings": config}});
    to_server(ui, send, id, told);
    for msg in queue {
        to_server(ui, send, id, msg);
    }
    let named = result["serverInfo"]["name"].as_str().map(|n| {
        let v = result["serverInfo"]["version"].as_str().map(|v| format!(" {v}")).unwrap_or_default();
        format!("{n}{v}")
    });
    super::super::output::log(ui, id, &s.name, &format!("{} is ready.", named.unwrap_or(s.name.clone())));
    set_status(ui, Status::of(&s, Phase::Ready, ""));
    super::sync::ready(ui, send, id);
}

/// The driver's new list: kept, a running server told its settings when they changed, and what is not running
/// said again from it.
fn listed(ui: Ui, send: &Send, m: &Value) {
    let servers: Vec<Server> = m["items"].as_array().into_iter().flatten().map(Server::from_json).collect();
    let c = ui.state::<Clients>();
    for s in &servers {
        let changed = {
            let conns = conns(ui);
            let mut cs = conns.borrow_mut();
            match cs.by.get_mut(&s.id) {
                Some(conn) if conn.settings != s.settings => {
                    conn.settings = s.settings.clone();
                    conn.ready
                }
                _ => false,
            }
        };
        if changed {
            let settings = if s.settings.is_null() { json!({}) } else { s.settings.clone() };
            notify(ui, send, &s.id, "workspace/didChangeConfiguration", json!({"settings": settings}));
        }
    }
    // What does not run is looked at again (the trust or the settings may have changed it).
    // One that failed or was taken over stays so: only Restart, or another folder, starts it again.
    let kept = |p: Phase| p.is_live() || p == Phase::Failed || p == Phase::Taken;
    let keep: Vec<Status> = c.status.with_untracked(|st| st.values().filter(|s| kept(s.phase)).cloned().collect());
    let next: HashMap<String, Status> = keep.into_iter().map(|s| (s.id.clone(), s)).collect();
    if c.status.with_untracked(|st| **st != next) {
        c.status.set(Rc::new(next));
    }
    if c.servers.with_untracked(|s| s.as_deref() != Some(&servers)) {
        c.servers.set(Some(Rc::new(servers)));
    }
    // The same list again is looked at too: what it cleared is said again.
    super::sync::again(ui, send);
}

/// The driver's answer to a start, a restart or a stop, or its word that a server ended.
fn state(ui: Ui, send: &Send, m: &Value) {
    let id = m["server"].as_str().unwrap_or("");
    let ours = m["client"].as_str() == Some(me(ui).as_str());
    let Some(s) = server(ui, id) else { return };
    let said = m["state"].as_str().unwrap_or("");
    let error = m["error"].as_str().unwrap_or("");
    if !ours {
        return;
    }
    if said == "running" {
        if status_of(ui, id).is_some_and(|st| st.phase == Phase::Starting) {
            initialize(ui, send, id);
        }
        return;
    }
    if said == "taken" {
        gone(ui, send, id, "Another window took the language server over.");
        let why = "Another window of this folder took this language server over: Restart takes it back.";
        set_status(ui, Status::of(&s, Phase::Taken, why));
        return;
    }
    // A start refused.
    if let Some(k) = m["kind"].as_str() {
        gone(ui, send, id, error);
        let (phase, why) = match k {
            "not_trusted" => {
                (Phase::Restricted, "Language servers run the folder's code: they start once you trust the folder.")
            }
            "missing" => (Phase::Missing, if error.is_empty() { "It is not installed." } else { error }),
            "off" => (Phase::Off, "Turned off in the settings."),
            "too_many" => {
                (Phase::Failed, if error.is_empty() { "Too many language servers are running." } else { error })
            }
            _ => (Phase::Failed, if error.is_empty() { "It did not start." } else { error }),
        };
        super::super::output::log(ui, id, &s.name, why);
        let mut st = Status::of(&s, phase, why);
        if let Some(i) = m["install"].as_str() {
            st.install = i.to_string();
        }
        set_status(ui, st);
        if phase == Phase::Failed {
            send(json!({"type": "lsp_log", "server": id}));
        }
    }
}

/// The last message of a server's run: why it ended, and what is done about it.
fn ended(ui: Ui, send: &Send, id: &str, p: &Value) {
    let Some(s) = server(ui, id) else { return };
    let reason = p["reason"].as_str().unwrap_or("It ended.").to_string();
    // A restart asked for here: what ended is the run before it (the next one's start is coming).
    let restarting =
        status_of(ui, id).is_some_and(|st| st.phase == Phase::Starting) && !conns(ui).borrow().by.contains_key(id);
    super::super::output::log(ui, id, &s.name, &reason);
    gone(ui, send, id, &reason);
    if restarting {
        return;
    }
    if p["takenOver"] == true {
        let why = "Another window of this folder took this language server over: Restart takes it back.";
        set_status(ui, Status::of(&s, Phase::Taken, why));
    } else if p["restart"] == true {
        start(ui, send, &s);
    } else if p["stopped"] == true {
        let phase = if crate::trust::restricted(ui) { Phase::Restricted } else { Phase::Off };
        set_status(ui, Status::of(&s, phase, &reason));
    } else {
        set_status(ui, Status::of(&s, Phase::Failed, &reason));
        send(json!({"type": "lsp_log", "server": id}));
    }
}

/// A server's request of the window, answered.
fn asked(ui: Ui, send: &Send, id: &str, rid: &Value, method: &str, params: &Value) {
    let answer = |r: Result<Value, Value>| reply(ui, send, id, rid, r);
    match method {
        "workspace/configuration" => {
            let settings = conns(ui).borrow().by.get(id).map(|c| c.settings.clone()).unwrap_or(Value::Null);
            answer(Ok(configuration(&settings, params)));
        }
        "workspace/workspaceFolders" => {
            let folder = ui.folder.get_untracked();
            let name = folder.rsplit(['/', '\\']).find(|p| !p.is_empty()).unwrap_or("folder").to_string();
            answer(Ok(json!([{"uri": "file:///", "name": name}])));
        }
        "window/workDoneProgress/create" => answer(Ok(Value::Null)),
        "client/registerCapability" | "client/unregisterCapability" => {
            let add = method == "client/registerCapability";
            let key = if add { "registrations" } else { "unregisterations" };
            if let Some(conn) = conns(ui).borrow_mut().by.get_mut(id) {
                for r in params[key].as_array().into_iter().flatten() {
                    let Some(m) = r["method"].as_str() else { continue };
                    if add {
                        conn.registered.insert(m.to_string());
                    } else {
                        conn.registered.remove(m);
                    }
                }
            }
            answer(Ok(Value::Null));
        }
        "window/showMessageRequest" => {
            let Some(s) = server(ui, id) else { return answer(Ok(Value::Null)) };
            let text = params["message"].as_str().unwrap_or("");
            let mut t = toast::of(severity(params["type"].as_i64().unwrap_or(3)), text).source(&s.name).sticky();
            for a in params["actions"].as_array().into_iter().flatten() {
                let Some(title) = a["title"].as_str() else { continue };
                let (server, rid, item) = (id.to_string(), rid.clone(), a.clone());
                t = t.action(title, move |ui, send| reply(ui, send, &server, &rid, Ok(item.clone())));
            }
            toast::show(ui, t);
            if params["actions"].as_array().is_none_or(|a| a.is_empty()) {
                answer(Ok(Value::Null));
            }
        }
        _ => {
            let handler = REQUESTS.with(|r| r.borrow().iter().find(|(m, _)| *m == method).map(|(_, f)| f.clone()));
            match handler {
                Some(f) => f(ui, send, id, rid, params),
                None => answer(Err(json!({"code": METHOD_NOT_FOUND, "message": format!("Unhandled method {method}")}))),
            }
        }
    }
}

fn severity(kind: i64) -> toast::Severity {
    match kind {
        1 => toast::Severity::Error,
        2 => toast::Severity::Warning,
        _ => toast::Severity::Info,
    }
}

/// The words of `window/logMessage`'s kind, as VS Code's output channels put them.
pub fn log_kind(kind: i64) -> &'static str {
    match kind {
        1 => "Error",
        2 => "Warn ",
        3 => "Info ",
        _ => "Trace",
    }
}

/// A server's notification, taken in.
fn told(ui: Ui, send: &Send, id: &str, method: &str, params: &Value) {
    let name = server(ui, id).map(|s| s.name).unwrap_or_else(|| id.to_string());
    match method {
        "codeArena/ended" => ended(ui, send, id, params),
        "window/logMessage" => {
            let kind = log_kind(params["type"].as_i64().unwrap_or(4));
            let text = params["message"].as_str().unwrap_or("");
            super::super::output::log(ui, id, &name, &format!("{kind} - {text}"));
        }
        "window/showMessage" => {
            let kind = params["type"].as_i64().unwrap_or(3);
            let text = params["message"].as_str().unwrap_or("");
            if kind >= 4 {
                super::super::output::log(ui, id, &name, text);
            } else {
                toast::show(ui, toast::of(severity(kind), text).source(&name));
            }
        }
        "$/progress" => progress(ui, id, params),
        _ => {
            let handler = NOTIFICATIONS.with(|n| n.borrow().iter().find(|(m, _)| *m == method).map(|(_, f)| f.clone()));
            if let Some(f) = handler {
                f(ui, send, id, params);
            }
        }
    }
}

/// `$/progress`: the work a server does, in its status (the first work going on).
fn progress(ui: Ui, id: &str, p: &Value) {
    let token = p["token"].to_string();
    let v = &p["value"];
    let text = {
        let conns = conns(ui);
        let mut c = conns.borrow_mut();
        let Some(conn) = c.by.get_mut(id) else { return };
        match v["kind"].as_str() {
            Some("begin") => {
                let title = v["title"].as_str().unwrap_or("").to_string();
                let words = progress_text(&title, v);
                conn.progress.retain(|(t, _, _)| *t != token);
                conn.progress.push((token, title, words));
            }
            Some("report") => {
                if let Some(w) = conn.progress.iter_mut().find(|(t, _, _)| *t == token) {
                    w.2 = progress_text(&w.1, v);
                }
            }
            Some("end") => conn.progress.retain(|(t, _, _)| *t != token),
            _ => return,
        }
        conn.progress.first().map(|(_, _, w)| w.clone()).unwrap_or_default()
    };
    change_status(ui, id, |s| s.progress = text);
}

/// A message from a server, for this window.
fn message(ui: Ui, send: &Send, id: &str, msg: &Value) {
    match kind(msg) {
        Kind::Response { id: rid } => {
            // Taken out before it is called: what it does may ask again.
            let done = conns(ui).borrow_mut().by.get_mut(id).and_then(|c| c.pending.remove(&rid.to_string()));
            if let Some(done) = done {
                let r = match msg.get("error") {
                    Some(e) if !e.is_null() => Err(e.clone()),
                    _ => Ok(msg["result"].clone()),
                };
                done(ui, send, r);
            }
        }
        Kind::Request { id: rid, method } => asked(ui, send, id, rid, method, &msg["params"]),
        Kind::Notification { method } => told(ui, send, id, method, &msg["params"]),
        Kind::Invalid => {}
    }
}

/// The server of the file shown, else the one the Output view shows.
pub fn current(ui: Ui) -> Option<String> {
    let from_file = ui.active.get_untracked().and_then(|p| {
        let lang = crate::language::now(ui, &p);
        ui.state::<Clients>().servers.with_untracked(|s| s.as_ref().and_then(|s| pick(s, lang)))
    });
    from_file.map(|s| s.id).or_else(|| super::super::output::shown(ui))
}

/// What it adds to the window's registries, once at start: Restart Language Server and Show Language Server Log,
/// and the list asked again when the trust, the folder or the settings of the servers change.
pub fn register(ui: Ui, send: &Send) {
    use crate::commands::{add, command};
    add(command(RESTART, "Language Server", "Restart Language Server", |ui, send| {
        if let Some(id) = current(ui) {
            restart(ui, send, &id);
        }
    })
    .enabled(|ui| current(ui).is_some()));
    add(command(SHOW_LOG, "Language Server", "Show Language Server Log", |ui, send| {
        let id = current(ui);
        super::super::output::show(ui, send, id.as_deref());
    }));
    crate::complete::words_aside(|ui, path| {
        crate::complete::provided(COMPLETION) && serves(ui, path, "completionProvider")
    });
    let send = send.clone();
    let servers = crate::settings::memo(ui, "languageServers", || None);
    let enabled = crate::settings::memo(ui, "codeArena.languageServers.enabled", || None);
    ui.state::<crate::trust::Trust>();
    ui.scope.create_effect(move |before: Option<(bool, String, Value, Value)>| {
        let now = (crate::trust::restricted(ui), ui.folder.get(), servers.get(), enabled.get());
        let c = ui.state::<Clients>();
        // Another folder: what failed or was taken over in the one before is forgotten.
        if before.as_ref().is_some_and(|b| b.1 != now.1) {
            let live: HashMap<String, Status> = c.status.with_untracked(|st| {
                st.iter().filter(|(_, s)| s.phase.is_live()).map(|(k, v)| (k.clone(), v.clone())).collect()
            });
            if c.status.with_untracked(|st| **st != live) {
                c.status.set(Rc::new(live));
            }
        }
        if before.as_ref().is_some_and(|b| *b != now) && c.asked.get_untracked() {
            list(ui, &send);
        }
        now
    });
}

/// The session's messages that are this part's: the list of servers, their states, their messages for this
/// window (`lsp_msg`), and `behind` (messages lost: the servers are restarted). Never taken away.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "lsp_servers" => listed(ui, send, m),
        "lsp_state" => state(ui, send, m),
        "lsp_msg" if m["client"].as_str() == Some(me(ui).as_str()) => {
            message(ui, send, m["server"].as_str().unwrap_or(""), &m["msg"]);
        }
        "behind" => {
            let running: Vec<String> = conns(ui).borrow().by.keys().cloned().collect();
            for id in running {
                restart(ui, send, &id);
            }
        }
        _ => {}
    }
    false
}

/// A server brought to ready for a test: listed, started, initialized with these capabilities, `file` opened (its
/// `didOpen` sent). What was sent is left in the window's out.
#[cfg(test)]
pub(crate) fn ready_for_test(ui: Ui, send: &Send, server: &str, language: &str, caps: Value) {
    let item = json!({"id": server, "name": server, "languages": [language], "found": true, "state": "stopped",
        "settings": {}});
    ui.take(&json!({"type": "lsp_servers", "items": [item], "trusted": true}), send);
    ui.take(&json!({"type": "lsp_state", "server": server, "client": me(ui), "state": "running"}), send);
    let init = conns(ui).borrow().by.get(server).map(|c| c.next - 1).unwrap_or(0);
    let answer = json!({"id": init, "result": {"capabilities": caps}});
    ui.take(&json!({"type": "lsp_msg", "server": server, "client": me(ui), "msg": answer}), send);
}

/// A server's message to this window, for a test.
#[cfg(test)]
pub(crate) fn from_server_for_test(ui: Ui, send: &Send, server: &str, msg: Value) {
    ui.take(&json!({"type": "lsp_msg", "server": server, "client": me(ui), "msg": msg}), send);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_a_request_a_notification_or_an_answer() {
        assert_eq!(kind(&json!({"id": 1, "method": "a"})), Kind::Request { id: &json!(1), method: "a" });
        assert_eq!(kind(&json!({"id": "x", "method": "a"})), Kind::Request { id: &json!("x"), method: "a" });
        assert_eq!(kind(&json!({"method": "b", "params": {}})), Kind::Notification { method: "b" });
        assert_eq!(kind(&json!({"id": 2, "result": null})), Kind::Response { id: &json!(2) });
        assert_eq!(kind(&json!({"id": 2, "error": {"code": 1}})), Kind::Response { id: &json!(2) });
        assert_eq!(kind(&json!({"id": 2})), Kind::Invalid);
    }

    #[test]
    fn a_section_of_the_settings_is_found_nested_or_flat() {
        let s = json!({"yaml": {"format": {"enable": true}}, "yaml.schemaStore.enable": false, "python": 1});
        assert_eq!(section(&s, "yaml.format"), json!({"enable": true}));
        assert_eq!(section(&s, "yaml.schemaStore.enable"), json!(false));
        assert_eq!(section(&s, "yaml.schemaStore"), json!({"enable": false}));
        assert_eq!(section(&s, "rust-analyzer"), Value::Null);
        assert_eq!(section(&s, ""), s);
        let asked = json!({"items": [{"section": "python"}, {"scopeUri": "file:///a.py"}, {"section": "none"}]});
        assert_eq!(configuration(&s, &asked), json!([1, s, null]));
    }

    #[test]
    fn progress_says_its_title_message_and_percentage() {
        assert_eq!(progress_text("Indexing", &json!({"message": "3/10", "percentage": 29.6})), "Indexing 3/10 30%");
        assert_eq!(progress_text("", &json!({"message": "x"})), "x");
    }

    #[test]
    fn a_language_is_served_by_the_first_found_server_not_off() {
        let s = |id: &str, found: bool, state: &str| Server {
            id: id.into(),
            languages: vec!["python".into()],
            found,
            state: state.into(),
            ..Server::default()
        };
        let list = [s("pyright", false, "missing"), s("basedpyright", true, "off"), s("pylsp", true, "stopped")];
        assert_eq!(pick(&list, "python").map(|s| s.id), Some("pylsp".into()));
        assert_eq!(pick(&list[..2], "python").map(|s| s.id), Some("pyright".into()));
        assert_eq!(pick(&list, "go"), None);
    }

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v: Value| to.borrow_mut().push(v));
        ui.out.set(Some(send.clone()));
        super::super::sync::register(ui, &send);
        (ui, send, asked)
    }

    /// What was sent since the last look.
    fn sent(asked: &Rc<RefCell<Vec<Value>>>) -> Vec<Value> {
        std::mem::take(&mut *asked.borrow_mut())
    }

    fn to_server(all: &[Value], method: &str) -> Vec<Value> {
        all.iter()
            .filter(|m| m["type"] == "lsp_send" && m["msg"]["method"] == method)
            .map(|m| m["msg"].clone())
            .collect()
    }

    fn from_server(ui: Ui, send: &Send, msg: Value) {
        ui.take(&json!({"type": "lsp_msg", "server": "rust-analyzer", "client": me(ui), "msg": msg}), send);
    }

    #[test]
    fn a_file_starts_its_server_which_is_initialized_told_the_file_and_its_edits() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "file", "path": "src/main.rs", "text": "fn main() {}\n", "modified": 1}), &send);
        assert!(sent(&asked).iter().any(|m| m["type"] == "lsp_servers"), "the list asked for");
        let settings = json!({"rust-analyzer": {"check": {"command": "clippy"}}});
        let item = json!({"id": "rust-analyzer", "name": "rust-analyzer", "languages": ["rust"], "found": true,
            "state": "stopped", "settings": settings});
        ui.take(&json!({"type": "lsp_servers", "items": [item.clone()], "trusted": true}), &send);
        let all = sent(&asked);
        let start = all.iter().find(|m| m["type"] == "lsp_start").expect("started");
        assert_eq!(start["client"], json!(me(ui)));
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.phase), Some(Phase::Starting));

        ui.take(&json!({"type": "lsp_state", "server": "rust-analyzer", "client": me(ui), "state": "running"}), &send);
        let init = to_server(&sent(&asked), "initialize");
        assert_eq!(init.len(), 1);
        assert_eq!(init[0]["params"]["capabilities"]["general"]["positionEncodings"], json!(["utf-16"]));
        // Asked before it is ready: sent once it is.
        let answer = Rc::new(RefCell::new(None));
        let got = answer.clone();
        request(ui, &send, "rust-analyzer", "textDocument/hover", json!({}), move |_, _, r| {
            *got.borrow_mut() = Some(r)
        });
        assert!(to_server(&sent(&asked), "textDocument/hover").is_empty());

        let caps =
            json!({"textDocumentSync": {"openClose": true, "change": 2, "save": true}, "completionProvider": {}});
        from_server(ui, &send, json!({"id": init[0]["id"], "result": {"capabilities": caps}}));
        let all = sent(&asked);
        assert_eq!(to_server(&all, "initialized").len(), 1);
        assert_eq!(to_server(&all, "workspace/didChangeConfiguration")[0]["params"]["settings"], settings);
        let opened = to_server(&all, "textDocument/didOpen");
        assert_eq!(opened[0]["params"]["textDocument"]["uri"], "file:///src/main.rs");
        assert_eq!(opened[0]["params"]["textDocument"]["languageId"], "rust");
        let hover = to_server(&all, "textDocument/hover");
        assert_eq!(hover.len(), 1);
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.phase), Some(Phase::Ready));
        assert!(serves(ui, "src/main.rs", "completionProvider"));
        from_server(ui, &send, json!({"id": hover[0]["id"], "result": {"contents": "x"}}));
        assert_eq!(*answer.borrow(), Some(Ok(json!({"contents": "x"}))));

        use floem::views::editor::core::editor::EditType;
        use floem::views::editor::core::selection::Selection;
        use floem::views::editor::text::Document;
        let doc = ui.tab("src/main.rs").expect("open").doc;
        doc.edit_single(Selection::caret(3), "my_", EditType::InsertChars);
        super::super::sync::flush(ui, &send, "src/main.rs");
        let changed = to_server(&sent(&asked), "textDocument/didChange");
        assert_eq!(changed[0]["params"]["textDocument"]["version"], 2);
        let range = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 3}});
        assert_eq!(changed[0]["params"]["contentChanges"], json!([{"range": range, "text": "my_"}]));
        ui.take(&json!({"type": "saved", "path": "src/main.rs", "modified": 2}), &send);
        assert_eq!(to_server(&sent(&asked), "textDocument/didSave").len(), 1);
        // Read again from disk, as long as it was: the server has the new text.
        ui.take(&json!({"type": "file", "path": "src/main.rs", "text": "fn my_mann() {}\n", "modified": 3}), &send);
        assert_eq!(ui.tab("src/main.rs").expect("open").text(), "fn my_mann() {}\n");
        super::super::sync::flush(ui, &send, "src/main.rs");
        let changed = to_server(&sent(&asked), "textDocument/didChange");
        assert_eq!(changed.len(), 1, "told");
        assert_eq!(changed[0]["params"]["textDocument"]["version"], 3);

        // What it asks of the window.
        let config = json!({"items": [{"section": "rust-analyzer"}]});
        from_server(ui, &send, json!({"id": 7, "method": "workspace/configuration", "params": config}));
        from_server(ui, &send, json!({"id": "u", "method": "experimental/unknown", "params": {}}));
        let replies: Vec<Value> = sent(&asked).into_iter().map(|m| m["msg"].clone()).collect();
        assert_eq!(replies[0], json!({"jsonrpc": "2.0", "id": 7, "result": [settings["rust-analyzer"]]}));
        assert_eq!(replies[1]["error"]["code"], METHOD_NOT_FOUND);
        let begin = json!({"token": 1, "value": {"kind": "begin", "title": "Indexing", "percentage": 10}});
        from_server(ui, &send, json!({"method": "$/progress", "params": begin}));
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.progress), Some("Indexing 10%".into()));

        // It ended by itself after it ran: started again, and the file opened in it again once it is ready.
        let crashed = json!({"reason": "It crashed.", "restart": true});
        from_server(ui, &send, json!({"method": "codeArena/ended", "params": crashed}));
        assert!(sent(&asked).iter().any(|m| m["type"] == "lsp_start"));
        ui.take(&json!({"type": "lsp_state", "server": "rust-analyzer", "client": me(ui), "state": "running"}), &send);
        let init = to_server(&sent(&asked), "initialize");
        from_server(ui, &send, json!({"id": init[0]["id"], "result": {"capabilities": caps}}));
        assert_eq!(to_server(&sent(&asked), "textDocument/didOpen").len(), 1);

        // Another window took it over: it waits for Restart.
        let taken = json!({"reason": "Taken.", "takenOver": true});
        from_server(ui, &send, json!({"method": "codeArena/ended", "params": taken}));
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.phase), Some(Phase::Taken));
        consider(ui, &send, &["rust"]);
        assert!(!sent(&asked).iter().any(|m| m["type"] == "lsp_start"), "not taken back by itself");
        // The same list again (another window asked for it): still taken.
        ui.take(&json!({"type": "lsp_servers", "items": [item.clone()], "trusted": true}), &send);
        consider(ui, &send, &["rust"]);
        assert!(!sent(&asked).iter().any(|m| m["type"] == "lsp_start"), "not taken back by a list");
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.phase), Some(Phase::Taken));
        restart(ui, &send, "rust-analyzer");
        assert!(sent(&asked).iter().any(|m| m["type"] == "lsp_restart"));
    }

    #[test]
    fn a_server_not_installed_is_said_so_whatever_lists_come() {
        let (ui, send, _asked) = window();
        ui.take(&json!({"type": "file", "path": "a.py", "text": "x = 1\n", "modified": 1}), &send);
        let item = json!({"id": "pyright", "name": "Pyright", "languages": ["python"], "found": false,
            "state": "missing", "reason": "pyright-langserver is not on the PATH.", "install": "npm i -g pyright"});
        for _ in 0..2 {
            ui.take(&json!({"type": "lsp_servers", "items": [item.clone()]}), &send);
            let s = status_of(ui, "pyright").expect("said");
            assert_eq!((s.phase, s.detail.as_str()), (Phase::Missing, "pyright-langserver is not on the PATH."));
        }
        // Its log says why, once for the two lists.
        let log = crate::output::lines(ui, "pyright");
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].ends_with("] pyright-langserver is not on the PATH."), "{log:?}");
        // A reason of several lines, and one ending in a line end, is said once too.
        for reason in ["It failed:\nnot found\n", "Not here.\n"] {
            let item = json!({"id": "ruff", "name": "Ruff", "languages": ["python"], "found": false,
                "state": "missing", "reason": reason});
            for _ in 0..2 {
                ui.take(&json!({"type": "lsp_servers", "items": [item.clone()]}), &send);
            }
        }
        assert_eq!(crate::output::lines(ui, "ruff").len(), 3, "{:?}", crate::output::lines(ui, "ruff"));
    }

    #[test]
    fn a_folder_not_trusted_starts_nothing_and_a_refused_start_says_why() {
        let (ui, send, asked) = window();
        let item = |state: &str| json!({"id": "rust-analyzer", "name": "rust-analyzer", "languages": ["rust"], "found": true, "state": state});
        ui.take(&json!({"type": "lsp_servers", "items": [item("restricted")]}), &send);
        consider(ui, &send, &["rust"]);
        assert_eq!(status_of(ui, "rust-analyzer").map(|s| s.phase), Some(Phase::Restricted));
        assert!(!sent(&asked).iter().any(|m| m["type"] == "lsp_start"));
        ui.take(&json!({"type": "lsp_servers", "items": [item("stopped")]}), &send);
        consider(ui, &send, &["rust"]);
        assert!(sent(&asked).iter().any(|m| m["type"] == "lsp_start"));
        let refused = json!({"type": "lsp_state", "server": "rust-analyzer", "client": me(ui), "state": "failed",
            "kind": "too_many", "error": "Six language servers run already."});
        ui.take(&refused, &send);
        let s = status_of(ui, "rust-analyzer").expect("said");
        assert_eq!((s.phase, s.detail.as_str()), (Phase::Failed, "Six language servers run already."));
        // Another window's messages are not this one's.
        ui.take(&json!({"type": "lsp_state", "server": "rust-analyzer", "client": "other", "state": "running"}), &send);
        assert!(!sent(&asked).iter().any(|m| m["type"] == "lsp_send"));
    }
}
