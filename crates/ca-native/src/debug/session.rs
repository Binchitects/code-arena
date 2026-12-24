//! A debug session as the window holds it: its state, its threads, where it stopped, its output, as the adapter
//! says them. The driver starts the adapter and relays its messages (`ide_dap` there); the window speaks the Debug
//! Adapter Protocol to it as VS Code does.
//!
//! How a session starts (F5, Start Debugging; or Select and Start Debugging):
//!
//! 1. The files with changes are saved first (`debug.saveBeforeStart`), then `debug_start{name, asked, client,
//!    context}` is sent for the configuration chosen (`launch.selected`: the one picked last, else launch.json's
//!    first, else the first one found in the project). A compound's name starts each of its configurations.
//! 2. The driver may answer `debug_needs` (the inputs are asked in the quick input, as a task's are, and the start
//!    sent again with them), `debug_untrusted` (the folder is trusted first, if the person says so) or
//!    `debug_failed` (said in a toast; a missing adapter says how to get it).
//! 3. `debug_started{id, kind, configuration}` for each session: the window that asked makes the handshake.
//!    initialize; then launch or attach, not waited for (gdb answers it only after configurationDone); on the
//!    `initialized` event, what the parts registered with [`on_configure`] send (the breakpoints), the exception
//!    filters the adapter turns on by default, then configurationDone.
//!
//! The parts after this one speak to a session with [`request`] (its response comes to the closure given), hear its
//! events with [`on_event`], and stop or restart it with [`stop`] and [`restart`]. When the program stops, the top
//! frame of the thread that stopped is shown in the editor; a file outside the folder the adapter named opens
//! read-only ([`open_source`]). A window that fell behind (`behind`) asks for the sessions again and takes them
//! up from their snapshots (`debug_sessions`). What every part has (`register`, `take`) is said in `ext.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::{Map, Value, json};

use crate::commands::{add, command};
use crate::state::{Send, Ui};
use crate::widgets::dialog::{self, Kind};
use crate::widgets::{quick, toast};

pub const START: &str = "workbench.action.debug.start";
pub const SELECT_AND_START: &str = "workbench.action.debug.selectandstart";
pub const STOP: &str = "workbench.action.debug.stop";
pub const RESTART: &str = "workbench.action.debug.restart";

/// The most output events a session keeps (the Debug Console shows them).
pub const MOST_OUTPUT: usize = 5000;

/// The frames asked for when the program stops, to show the top one.
const FIRST_FRAMES: u64 = 20;

/// A session's states, as the driver says them.
pub const STARTING: &str = "starting";
#[allow(dead_code)] // For the toolbar and the views, which build on this.
pub const RUNNING: &str = "running";
#[allow(dead_code)] // For the toolbar and the views, which build on this.
pub const STOPPED: &str = "stopped";
pub const ENDED: &str = "ended";

/// One debug session.
#[derive(Clone)]
pub struct Session {
    pub id: String,
    /// The configuration's name.
    pub name: String,
    /// The adapter's id (gdb, lldb-dap, debugpy, ...).
    #[allow(dead_code)] // For the views, which build on this.
    pub adapter: String,
    /// The type it was told (initialize's `adapterID`).
    pub kind: String,
    pub compound: Option<String>,
    /// Whether the compound's sessions stop together (its `stopAll`).
    pub stop_all: bool,
    /// The configuration as the adapter took it.
    pub configuration: Value,
    /// The `debug_start` that started it, sent again by Restart.
    pub start: Value,
    pub state: RwSignal<String>,
    pub capabilities: RwSignal<Value>,
    /// The body of the last `stopped` event while it is stopped.
    pub stopped: RwSignal<Option<Value>>,
    /// Its threads, as `thread` events said them (the Call Stack asks `threads` for the whole list).
    pub threads: RwSignal<Vec<Value>>,
    /// The bodies of its `output` events, the last [`MOST_OUTPUT`].
    pub output: RwSignal<Vec<Value>>,
    pub error: RwSignal<Option<String>>,
    pub exit_code: RwSignal<Option<i64>>,
}

impl Session {
    pub fn ended(&self) -> bool {
        self.state.with_untracked(|s| s == ENDED)
    }
}

/// What answers a request: the adapter's response (`success` false when it failed or the session ended).
pub type Reply = Box<dyn FnOnce(Ui, &Send, &Value)>;
/// The requests sent and not answered yet, by session and number.
type Pending = Rc<RefCell<HashMap<(String, i64), Reply>>>;
/// What hears a session's events: the session's id and the event.
pub type Listener = Rc<dyn Fn(Ui, &Send, &str, &Value)>;
/// What a part sends between `initialized` and configurationDone: requests, each a command and its arguments.
pub type Configure = Rc<dyn Fn(Ui, &Session) -> Vec<(String, Value)>>;

thread_local! {
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    static CONFIGURE: RefCell<Vec<Configure>> = const { RefCell::new(Vec::new()) };
    static CONFIGURED: RefCell<Vec<Configured>> = const { RefCell::new(Vec::new()) };
}

/// What hears the answers to the configuration's requests: the session, the command, its arguments, the response.
pub type Configured = Rc<dyn Fn(Ui, &Send, &Session, &str, &Value, &Value)>;

/// This part's state in a window.
#[derive(Clone, Copy)]
pub struct Debug {
    pub sessions: RwSignal<Vec<Session>>,
    /// The session the toolbar and the views are of.
    pub focused: RwSignal<Option<String>>,
    /// The configuration F5 starts (`launch.selected`): the one last picked.
    pub selected: RwSignal<Option<String>>,
    /// This window, as the driver tells the windows apart.
    client: RwSignal<String>,
    seq: RwSignal<i64>,
    pending: RwSignal<Pending>,
    /// The last `debug_start` sent, sent again with the inputs or the trust it asked for.
    asked: RwSignal<Value>,
    /// Whether this window asked for the sessions (after `behind`).
    reattach: RwSignal<bool>,
}

impl crate::ext::State for Debug {
    fn new(ui: Ui) -> Self {
        thread_local! { static N: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }
        let n = N.with(|n| n.replace(n.get() + 1));
        Debug {
            sessions: ui.scope.create_rw_signal(Vec::new()),
            focused: ui.scope.create_rw_signal(None),
            selected: ui.scope.create_rw_signal(None),
            client: ui.scope.create_rw_signal(format!("native-{}-{n}", std::process::id())),
            seq: ui.scope.create_rw_signal(0),
            pending: ui.scope.create_rw_signal(Rc::default()),
            asked: ui.scope.create_rw_signal(Value::Null),
            reattach: ui.scope.create_rw_signal(false),
        }
    }
}

pub fn state(ui: Ui) -> Debug {
    ui.state::<Debug>()
}

/// A session by its id.
pub fn find(ui: Ui, id: &str) -> Option<Session> {
    state(ui).sessions.with_untracked(|s| s.iter().find(|s| s.id == id).cloned())
}

/// The session in focus: the one chosen, else the last that has not ended.
pub fn focused(ui: Ui) -> Option<Session> {
    let d = state(ui);
    let id = d.focused.get_untracked();
    d.sessions.with_untracked(|all| {
        id.and_then(|id| all.iter().find(|s| s.id == id).cloned())
            .or_else(|| all.iter().rev().find(|s| !s.ended()).cloned())
    })
}

/// Whether a session runs (VS Code's `inDebugMode`).
pub fn in_debug_mode(ui: Ui) -> bool {
    state(ui).sessions.with_untracked(|s| s.iter().any(|s| !s.ended()))
}

/// Hears every session's events (each part adds its own from its `register`).
#[allow(dead_code)] // For the toolbar, the views and the Debug Console, which build on this.
pub fn on_event(f: impl Fn(Ui, &Send, &str, &Value) + 'static) {
    LISTENERS.with(|l| l.borrow_mut().push(Rc::new(f)));
}

/// Adds what is sent once a session is initialized, before configurationDone (the breakpoints, the exception
/// filters chosen). Requests of `setExceptionBreakpoints` take the place of the adapter's default filters.
#[allow(dead_code)] // For the breakpoints, which build on this.
pub fn on_configure(f: impl Fn(Ui, &Session) -> Vec<(String, Value)> + 'static) {
    CONFIGURE.with(|c| c.borrow_mut().push(Rc::new(f)));
}

/// Hears the responses to the requests sent before configurationDone (the breakpoints verified, or not).
pub fn on_configured(f: impl Fn(Ui, &Send, &Session, &str, &Value, &Value) + 'static) {
    CONFIGURED.with(|c| c.borrow_mut().push(Rc::new(f)));
}

/// A request to a session's adapter; `reply` gets its response.
pub fn request(
    ui: Ui,
    send: &Send,
    id: &str,
    command: &str,
    arguments: Value,
    reply: impl FnOnce(Ui, &Send, &Value) + 'static,
) {
    let d = state(ui);
    let seq = d.seq.get_untracked() + 1;
    d.seq.set(seq);
    d.pending.with_untracked(|p| p.borrow_mut().insert((id.to_string(), seq), Box::new(reply)));
    let msg = json!({"seq": seq, "type": "request", "command": command, "arguments": arguments});
    send(json!({"type": "dap_send", "id": id, "client": d.client.get_untracked(), "msg": msg}));
}

/// This window, as the driver tells the windows apart (the `client` of its requests).
#[allow(dead_code)] // For the parts' tests, and the views, which build on this.
pub fn client(ui: Ui) -> String {
    state(ui).client.get_untracked()
}

/// Stops a session (and the others of its compound, when it stops them all).
pub fn stop(_ui: Ui, send: &Send, id: &str) {
    send(json!({"type": "debug_stop", "id": id}));
}

/// Restart: the session stopped, and its configuration started again.
pub fn restart(ui: Ui, send: &Send, id: &str) {
    let Some(s) = find(ui, id) else { return };
    stop(ui, send, id);
    if s.start.is_object() {
        let mut m = s.start.clone();
        // One configuration of a compound starts again alone.
        m["name"] = json!(s.name);
        start_with(ui, send, m);
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    add(command(START, "Debug", "Start Debugging", |ui, send| start(ui, send, None)));
    add(command(SELECT_AND_START, "Debug", "Select and Start Debugging", |ui, send| {
        send(json!({"type": "run_configs", "asked": format!("debug-pick:{}", state(ui).client.get_untracked())}));
    }));
    add(command(STOP, "Debug", "Stop", |ui, send| {
        if let Some(s) = focused(ui) {
            stop(ui, send, &s.id);
        }
    })
    .enabled(in_debug_mode));
    add(command(RESTART, "Debug", "Restart", |ui, send| {
        if let Some(s) = focused(ui) {
            restart(ui, send, &s.id);
        }
    })
    .enabled(in_debug_mode));
    let run = crate::menus::Menu::TitleBar(crate::menus::RUN);
    crate::menus::add(run, crate::menus::item(START).group("1_debug").order(1));
    crate::menus::add(run, crate::menus::item(STOP).group("1_debug").order(3));
    crate::menus::add(run, crate::menus::item(RESTART).group("1_debug").order(4));
    crate::keymap::context_key("inDebugMode", |ui| Value::Bool(in_debug_mode(ui)));
    crate::keymap::context_key("debugState", |ui| {
        json!(focused(ui).map(|s| s.state.get_untracked()).filter(|s| s != ENDED).unwrap_or("inactive".into()))
    });
}

/// The editor as it is now, for `${file}`, `${lineNumber}` and `${selectedText}`.
fn context(ui: Ui) -> Value {
    let Some((path, e)) = ui.live.get_untracked() else { return json!({}) };
    let Some(tab) = ui.tab(&path).filter(|t| t.is_file()) else { return json!({}) };
    let offset = e.cursor.with_untracked(|c| c.offset());
    json!({"file": tab.file, "line": e.line_of_offset(offset) + 1})
}

/// Start Debugging: the configuration given, else the one chosen, else the first there is.
pub fn start(ui: Ui, send: &Send, name: Option<&str>) {
    let name = name.map(String::from).or_else(|| state(ui).selected.get_untracked());
    match name {
        Some(name) => {
            let m = json!({"type": "debug_start", "name": name, "context": context(ui)});
            start_with(ui, send, m);
        }
        // Which there is is asked of the session.
        None => {
            send(json!({"type": "run_configs", "asked": format!("debug-start:{}", state(ui).client.get_untracked())}))
        }
    }
}

/// The configuration of this name started for a place in a file (a test's), whatever the editor shows: `${file}` and
/// `${lineNumber}` are these.
pub fn start_at(ui: Ui, send: &Send, name: &str, file: &str, line: usize) {
    start_with(ui, send, json!({"type": "debug_start", "name": name, "context": {"file": file, "line": line}}));
}

/// A start sent, its files saved first as `debug.saveBeforeStart` says.
fn start_with(ui: Ui, send: &Send, mut m: Value) {
    let how = crate::settings::now(ui, "debug.saveBeforeStart", None);
    if how.as_str() != Some("none") {
        // Sent before the start, so the session writes them first (a file formatted on save is sent once
        // its formatter answered, which may be after).
        crate::save::save_all(ui, send);
    }
    let d = state(ui);
    m["type"] = json!("debug_start");
    m["client"] = json!(d.client.get_untracked());
    m["asked"] = json!(format!("{}-{}", d.client.get_untracked(), d.seq.get_untracked() + 1));
    d.seq.update(|s| *s += 1);
    if let Some(name) = m["name"].as_str() {
        let name = name.to_string();
        if d.selected.with_untracked(|s| s.as_deref() != Some(name.as_str())) {
            d.selected.set(Some(name));
        }
    }
    d.asked.set(m.clone());
    send(m);
}

/// The last start sent again with more (its inputs, after the folder was trusted).
fn again(ui: Ui, send: &Send, more: Map<String, Value>) {
    let mut m = state(ui).asked.get_untracked();
    if !m.is_object() {
        return;
    }
    for (k, v) in more {
        m[k.as_str()] = v;
    }
    let d = state(ui);
    d.asked.set(m.clone());
    send(m);
}

/// The configuration a start without one takes: launch.json's first shown, else the first one found.
pub fn first_of(m: &Value) -> Option<String> {
    let all = m["configurations"].as_array()?;
    let shown = |source: &str| {
        all.iter().find(|c| c["source"] == source && c["hidden"] != true).and_then(|c| c["name"].as_str())
    };
    let compound =
        m["compounds"].as_array().and_then(|c| c.iter().find(|c| c["hidden"] != true)).and_then(|c| c["name"].as_str());
    shown("launch").or(compound).or_else(|| shown("detected")).map(String::from)
}

/// The configurations and compounds to pick from, as Select and Start Debugging lists them.
pub fn picks_of(m: &Value) -> Vec<quick::Item> {
    let mut out = Vec::new();
    for c in m["configurations"].as_array().into_iter().flatten().filter(|c| c["hidden"] != true) {
        let name = c["name"].as_str().unwrap_or("");
        let mut item = quick::item(name, name).icon("debug-alt");
        let what = if c["source"] == "detected" { "Detected" } else { "launch.json" };
        item = item.description(what);
        if let Some(why) = c["reason"].as_str() {
            item = item.detail(why);
        }
        out.push(item);
    }
    for c in m["compounds"].as_array().into_iter().flatten().filter(|c| c["hidden"] != true) {
        let name = c["name"].as_str().unwrap_or("");
        out.push(quick::item(name, name).icon("debug-alt").description("Compound"));
    }
    out
}

/// The session's messages that are this part's, taken in; none is taken away from the rest.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let d = state(ui);
    let me = d.client.get_untracked();
    let mine = m["client"].as_str() == Some(me.as_str());
    // A list this window asked for: its key ends with the window's own name.
    let asked = m["asked"].as_str().and_then(|a| a.strip_suffix(me.as_str())).and_then(|a| a.strip_suffix(':'));
    match m["type"].as_str().unwrap_or("") {
        "run_configs" => match asked {
            Some("debug-start") => match first_of(m) {
                Some(name) => start(ui, send, Some(&name)),
                None => {
                    toast::info_of("There is nothing to debug here: no launch.json, and no project found to run.")
                        .source("Debug")
                        .show_in(ui);
                }
            },
            Some("debug-pick") => {
                let items = picks_of(m);
                let send = send.clone();
                let words = "Select a launch configuration to start";
                quick::pick(words).placeholder(words).items(items).open(ui, move |picked| {
                    if let Some(item) = picked {
                        start(ui, &send, Some(&item.id));
                    }
                });
            }
            _ => {}
        },
        "debug_needs" if mine => {
            let inputs = m["inputs"].as_array().cloned().unwrap_or_default();
            let had = d.asked.get_untracked()["inputs"].clone();
            let send = send.clone();
            crate::tasks_run::ask_inputs(ui, &inputs, move |answers| {
                let Some(mut answers) = answers else { return };
                for (k, v) in had.as_object().into_iter().flatten() {
                    answers.entry(k.clone()).or_insert(v.clone());
                }
                let mut more = Map::new();
                more.insert("inputs".into(), Value::Object(answers));
                again(ui, &send, more);
            });
        }
        "debug_untrusted" if mine => {
            let name = m["name"].as_str().unwrap_or("").to_string();
            let send = send.clone();
            dialog::ask(&format!("Debug '{name}' in a folder you do not trust?"))
                .kind(Kind::Warning)
                .detail("Debugging runs this folder's programs, as its launch configuration says: it runs only once you trust the folder.")
                .button("Trust Folder and Debug")
                .open(ui, move |a| {
                    if a.button == Some(0) {
                        send(json!({"type": "trust_set", "trusted": true}));
                        again(ui, &send, Map::new());
                    }
                });
        }
        "debug_failed" if mine => {
            let error = m["error"].as_str().unwrap_or("The debug session did not start.");
            let mut t = toast::error_of(error).source("Debug");
            if let Some(install) = m["install"].as_str().filter(|i| !i.is_empty()) {
                let install = install.to_string();
                t = t.action("How to Install", move |ui, _| {
                    toast::info_of(&install).source("Debug").show_in(ui);
                });
            }
            t.show_in(ui);
        }
        "debug_started" => started(ui, send, m, mine),
        "debug_state" => {
            let id = m["id"].as_str().unwrap_or("");
            if let Some(s) = find(ui, id) {
                let state = m["state"].as_str().unwrap_or("").to_string();
                if s.state.with_untracked(|x| *x != state) {
                    s.state.set(state.clone());
                }
                if state == ENDED {
                    ended(ui, send, &s, m["error"].as_str());
                }
            }
        }
        "dap_msg" => dap_msg(ui, send, m, mine),
        "debug_stop" => {
            if m["ok"] == false
                && let Some(s) = find(ui, m["id"].as_str().unwrap_or(""))
                && !s.ended()
            {
                s.state.set(ENDED.into());
            }
        }
        "behind" => {
            if !d.reattach.get_untracked() {
                d.reattach.set(true);
            }
            send(json!({"type": "debug_sessions", "asked": d.client.get_untracked()}));
        }
        "debug_sessions"
            if d.reattach.get_untracked() && m["asked"].as_str() == Some(d.client.get_untracked().as_str()) =>
        {
            d.reattach.set(false);
            reattach(ui, send, m);
        }
        "debug_source" => crate::debug::session::source_came(ui, m),
        _ => {}
    }
    false
}

/// A session from what the driver said of it (`debug_started` or a snapshot).
fn session_of(ui: Ui, m: &Value, start: Value) -> Session {
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let output: Vec<Value> = m["output"].as_array().into_iter().flatten().map(|o| o["body"].clone()).collect();
    Session {
        id: s("id"),
        name: s("name"),
        adapter: s("adapter"),
        kind: s("kind"),
        compound: m["compound"].as_str().map(String::from),
        stop_all: m["stop_all"] == true,
        configuration: m["configuration"].clone(),
        start,
        state: ui.scope.create_rw_signal(m["state"].as_str().unwrap_or(STARTING).to_string()),
        capabilities: ui.scope.create_rw_signal(if m["capabilities"].is_object() {
            m["capabilities"].clone()
        } else {
            json!({})
        }),
        stopped: ui.scope.create_rw_signal(Some(m["stopped"].clone()).filter(Value::is_object)),
        threads: ui.scope.create_rw_signal(m["threads"].as_array().cloned().unwrap_or_default()),
        output: ui.scope.create_rw_signal(output),
        error: ui.scope.create_rw_signal(m["error"].as_str().map(String::from)),
        exit_code: ui.scope.create_rw_signal(m["exit_code"].as_i64()),
    }
}

/// A session started: listed (the ended ones of before let go), and, by the window that asked, spoken to.
fn started(ui: Ui, send: &Send, m: &Value, mine: bool) {
    let d = state(ui);
    let start = if mine { d.asked.get_untracked() } else { Value::Null };
    let s = session_of(ui, m, start);
    for note in m["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        toast::info_of(note).source("Debug").show_in(ui);
    }
    let id = s.id.clone();
    d.sessions.update(|all| {
        all.retain(|x| !x.ended() && x.id != id);
        all.push(s.clone());
    });
    d.focused.set(Some(id));
    if mine {
        handshake(ui, send, s);
    }
}

/// The handshake, as VS Code does it: initialize; launch or attach (not waited for); on `initialized`, the
/// configuration, then configurationDone.
fn handshake(ui: Ui, send: &Send, s: Session) {
    let args = json!({
        "clientID": "code-arena",
        "clientName": "Code Arena",
        "adapterID": s.kind,
        "pathFormat": "path",
        "linesStartAt1": true,
        "columnsStartAt1": true,
        "supportsVariableType": true,
        "supportsVariablePaging": false,
        "supportsRunInTerminalRequest": true,
        "supportsStartDebuggingRequest": false,
        "supportsInvalidatedEvent": true,
        "supportsProgressReporting": false,
        "locale": "en",
    });
    let id = s.id.clone();
    request(ui, send, &id, "initialize", args, move |ui, send, r| {
        if r["success"] != true {
            return refused(ui, send, &s, "initialize", r);
        }
        let caps = if r["body"].is_object() { r["body"].clone() } else { json!({}) };
        s.capabilities.set(caps);
        let how = if s.configuration["request"] == "attach" { "attach" } else { "launch" };
        let config = s.configuration.clone();
        let s2 = s.clone();
        request(ui, send, &s.id, how, config, move |ui, send, r| {
            if r["success"] != true {
                refused(ui, send, &s2, how, r);
            }
        });
    });
}

/// A request of the handshake the adapter refused: said, and the session stopped.
fn refused(ui: Ui, send: &Send, s: &Session, what: &str, r: &Value) {
    let why = r["body"]["error"]["format"].as_str().or(r["message"].as_str()).unwrap_or("it failed");
    if !s.ended() {
        toast::error_of(&format!("The debugger's {what} of '{}' failed: {why}", s.name)).source("Debug").show_in(ui);
    }
    stop(ui, send, &s.id);
}

/// What is sent once the adapter is initialized: the parts' requests, its default exception filters, then
/// configurationDone once all were answered.
fn configure(ui: Ui, send: &Send, s: &Session) {
    let mut asks: Vec<(String, Value)> = CONFIGURE.with(|c| c.borrow().clone()).iter().flat_map(|f| f(ui, s)).collect();
    let caps = s.capabilities.get_untracked();
    let filters = caps["exceptionBreakpointFilters"].as_array().cloned().unwrap_or_default();
    if !filters.is_empty() && !asks.iter().any(|(c, _)| c == "setExceptionBreakpoints") {
        let on: Vec<Value> = filters.iter().filter(|f| f["default"] == true).map(|f| f["filter"].clone()).collect();
        asks.push(("setExceptionBreakpoints".into(), json!({"filters": on})));
    }
    let done = caps["supportsConfigurationDoneRequest"] == true;
    let left = Rc::new(std::cell::Cell::new(asks.len()));
    let id = s.id.clone();
    let finish = Rc::new(move |ui: Ui, send: &Send| {
        if done {
            request(ui, send, &id, "configurationDone", json!({}), |_, _, _| {});
        }
    });
    if asks.is_empty() {
        return finish(ui, send);
    }
    for (command, args) in asks {
        let (left, finish) = (left.clone(), finish.clone());
        let (session, asked) = (s.clone(), args.clone());
        let heard = command.clone();
        request(ui, send, &s.id, &command, args, move |ui, send, r| {
            for f in CONFIGURED.with(|c| c.borrow().clone()) {
                f(ui, send, &session, &heard, &asked, r);
            }
            left.set(left.get().saturating_sub(1));
            if left.get() == 0 {
                finish(ui, send);
            }
        });
    }
}

/// A message of a session's adapter: a response to this window's request, or an event.
fn dap_msg(ui: Ui, send: &Send, m: &Value, mine: bool) {
    let id = m["id"].as_str().unwrap_or("").to_string();
    let msg = &m["msg"];
    match msg["type"].as_str().unwrap_or("") {
        "response" if mine => {
            let key = (id, msg["request_seq"].as_i64().unwrap_or(-1));
            let reply = state(ui).pending.with_untracked(|p| p.borrow_mut().remove(&key));
            if let Some(reply) = reply {
                reply(ui, send, msg);
            }
        }
        "event" => event(ui, send, &id, msg),
        _ => {}
    }
}

fn event(ui: Ui, send: &Send, id: &str, msg: &Value) {
    let Some(s) = find(ui, id) else { return };
    let body = &msg["body"];
    match msg["event"].as_str().unwrap_or("") {
        "initialized" => {
            if s.start.is_object() {
                configure(ui, send, &s);
            }
        }
        "stopped" => {
            s.stopped.set(Some(body.clone()));
            if state(ui).focused.with_untracked(|f| f.as_deref() != Some(id)) {
                state(ui).focused.set(Some(id.to_string()));
            }
            if s.start.is_object() {
                reveal(ui, send, &s, body);
            }
        }
        "continued" => {
            if s.stopped.with_untracked(Option::is_some) {
                s.stopped.set(None);
            }
        }
        "thread" => {
            let thread = body["threadId"].clone();
            s.threads.update(|t| {
                t.retain(|x| x["threadId"] != thread);
                if body["reason"] != "exited" {
                    t.push(body.clone());
                }
            });
        }
        "output" if body["category"] != "telemetry" => {
            s.output.update(|o| {
                o.push(body.clone());
                if o.len() > MOST_OUTPUT {
                    o.drain(..o.len() - MOST_OUTPUT);
                }
            });
        }
        "exited" => s.exit_code.set(body["exitCode"].as_i64()),
        "capabilities" => {
            let more = body["capabilities"].clone();
            s.capabilities.update(|c| {
                for (k, v) in more.as_object().into_iter().flatten() {
                    c[k.as_str()] = v.clone();
                }
            });
        }
        _ => {}
    }
    let all = LISTENERS.with(|l| l.borrow().clone());
    for f in all {
        f(ui, send, id, msg);
    }
}

/// The program stopped: the top frame of the thread that stopped shown in the editor.
fn reveal(ui: Ui, send: &Send, s: &Session, body: &Value) {
    let Some(thread) = body["threadId"].as_i64() else { return };
    let args = json!({"threadId": thread, "startFrame": 0, "levels": FIRST_FRAMES});
    let id = s.id.clone();
    request(ui, send, &s.id, "stackTrace", args, move |ui, send, r| {
        let frames = r["body"]["stackFrames"].as_array().cloned().unwrap_or_default();
        let top = frames.iter().find(|f| f["source"]["path"].is_string() && f["presentationHint"] != "subtle");
        if let Some(f) = top {
            let path = f["source"]["path"].as_str().unwrap_or("");
            open_source(ui, send, &id, path, f["line"].as_u64().unwrap_or(1) as usize);
        }
    });
}

/// A file a session named, opened at a line (from 1): one in the folder as any file, one outside it read-only, its
/// text read by the driver.
pub fn open_source(ui: Ui, send: &Send, id: &str, path: &str, line: usize) {
    match in_folder(&ui.folder.get_untracked(), path) {
        Some(rel) => ui.open_at(&rel, line, send),
        None => {
            SOURCES.with(|s| s.borrow_mut().insert(path.to_string(), line));
            send(json!({"type": "debug_source", "id": id, "path": path}));
        }
    }
}

/// A whole path as the window names a file of the folder (from its top), or none for one outside it.
pub fn in_folder(folder: &str, path: &str) -> Option<String> {
    let folder = folder.trim_end_matches(['/', '\\']);
    let rest = path.strip_prefix(folder)?;
    let rest = rest.strip_prefix('/').or_else(|| rest.strip_prefix('\\'))?;
    (!folder.is_empty() && !rest.is_empty()).then(|| rest.replace('\\', "/"))
}

thread_local! {
    /// The sources outside the folder asked for, by path, with the line to show.
    static SOURCES: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
}

/// The text of a source outside the folder, come: shown read-only.
pub fn source_came(ui: Ui, m: &Value) {
    let path = m["path"].as_str().unwrap_or("");
    let Some(line) = SOURCES.with(|s| s.borrow_mut().remove(path)) else { return };
    match m["text"].as_str() {
        Some(text) => super::source_tab::show(ui, path, text, line),
        None => {
            toast::error(ui, m["error"].as_str().unwrap_or("The source could not be read."));
        }
    }
}

/// A session ended: its waiting requests answered as failed, its error said.
fn ended(ui: Ui, send: &Send, s: &Session, error: Option<&str>) {
    let d = state(ui);
    let id = s.id.clone();
    let waiting: Vec<Reply> = d.pending.with_untracked(|p| {
        let mut p = p.borrow_mut();
        let keys: Vec<(String, i64)> = p.keys().filter(|k| k.0 == id).cloned().collect();
        keys.into_iter().filter_map(|k| p.remove(&k)).collect()
    });
    let failed = json!({"type": "response", "success": false, "message": "The debug session has ended."});
    for reply in waiting {
        reply(ui, send, &failed);
    }
    if s.stopped.with_untracked(Option::is_some) {
        s.stopped.set(None);
    }
    if let Some(e) = error {
        s.error.set(Some(e.to_string()));
        toast::error_of(e).source("Debug").show_in(ui);
    }
    // A compound that stops all together: the others of it stop too.
    if let Some(c) = &s.compound
        && s.stop_all
    {
        let others: Vec<String> = d.sessions.with_untracked(|all| {
            all.iter().filter(|x| x.compound.as_ref() == Some(c) && !x.ended()).map(|x| x.id.clone()).collect()
        });
        for o in others {
            stop(ui, send, &o);
        }
    }
    if d.focused.with_untracked(|f| f.as_deref() == Some(id.as_str())) {
        let next = d.sessions.with_untracked(|all| all.iter().rev().find(|x| !x.ended()).map(|x| x.id.clone()));
        d.focused.set(next);
    }
}

/// The sessions taken up again from their snapshots (the window fell behind): what was waiting is failed.
fn reattach(ui: Ui, send: &Send, m: &Value) {
    let d = state(ui);
    let waiting: Vec<Reply> = d.pending.with_untracked(|p| p.borrow_mut().drain().map(|(_, r)| r).collect());
    let failed = json!({"type": "response", "success": false, "message": "The window fell behind the debug session."});
    for reply in waiting {
        reply(ui, send, &failed);
    }
    let had = d.sessions.get_untracked();
    let all: Vec<Session> = m["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let start = had.iter().find(|s| s.id == item["id"]).map(|s| s.start.clone()).unwrap_or(Value::Null);
            session_of(ui, item, start)
        })
        .collect();
    let focus = d.focused.get_untracked().filter(|f| all.iter().any(|s| &s.id == f));
    d.sessions.set(all);
    if focus != d.focused.get_untracked() {
        d.focused.set(focus);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_without_a_name_takes_launch_json_s_first_shown() {
        let m = json!({"configurations": [
            {"name": "Hidden", "source": "launch", "hidden": true},
            {"name": "Found", "source": "detected"},
            {"name": "Mine", "source": "launch"},
        ], "compounds": [{"name": "Both"}]});
        assert_eq!(first_of(&m).as_deref(), Some("Mine"));
        let m = json!({"configurations": [{"name": "Found", "source": "detected"}], "compounds": []});
        assert_eq!(first_of(&m).as_deref(), Some("Found"));
        let m = json!({"configurations": [{"name": "Found", "source": "detected"}], "compounds": [{"name": "Both"}]});
        assert_eq!(first_of(&m).as_deref(), Some("Both"));
        assert_eq!(first_of(&json!({"configurations": [], "compounds": []})), None);
    }

    #[test]
    fn the_pick_lists_the_configurations_then_the_compounds() {
        let m = json!({"configurations": [
            {"name": "App", "source": "launch"},
            {"name": "Tests", "source": "detected", "reason": "No debug adapter here serves 'foo'."},
            {"name": "Gone", "source": "launch", "hidden": true},
        ], "compounds": [{"name": "All"}]});
        let ids: Vec<String> = picks_of(&m).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["App", "Tests", "All"]);
    }

    #[test]
    fn a_source_in_the_folder_is_named_from_its_top() {
        assert_eq!(in_folder("/w/app", "/w/app/src/main.c").as_deref(), Some("src/main.c"));
        assert_eq!(in_folder("/w/app/", "/w/app/main.c").as_deref(), Some("main.c"));
        assert_eq!(in_folder("/w/app", "/w/application/main.c"), None);
        assert_eq!(in_folder("/w/app", "/usr/include/stdio.h"), None);
        assert_eq!(in_folder("C:\\w", "C:\\w\\src\\a.c").as_deref(), Some("src/a.c"));
    }

    /// A window and what it sent, kept.
    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let send: Send = Rc::new(move |v| seen.borrow_mut().push(v));
        (ui, send, sent)
    }

    /// The requests sent to the adapters, by their commands.
    fn asked_of(sent: &Rc<RefCell<Vec<Value>>>) -> Vec<String> {
        let sent = sent.borrow();
        sent.iter()
            .filter(|m| m["type"] == "dap_send")
            .map(|m| m["msg"]["command"].as_str().unwrap_or("").into())
            .collect()
    }

    /// The last request of a command sent, for its seq.
    fn seq_of(sent: &Rc<RefCell<Vec<Value>>>, command: &str) -> i64 {
        let sent = sent.borrow();
        let m = sent.iter().rev().find(|m| m["type"] == "dap_send" && m["msg"]["command"] == command).expect("sent");
        m["msg"]["seq"].as_i64().expect("seq")
    }

    #[test]
    fn a_list_asked_by_another_window_is_not_this_one_s() {
        let (ui, send, sent) = window();
        let me = state(ui).client.get_untracked();
        let list = |asked: String| json!({"type": "run_configs", "asked": asked, "configurations": [{"name": "App", "source": "launch"}]});
        take(ui, &list(format!("debug-start:other-{me}")), &send);
        take(ui, &list(format!("debug-start:x{me}")), &send);
        take(ui, &list("debug-start".into()), &send);
        assert!(sent.borrow().iter().all(|m| m["type"] != "debug_start"), "{:?}", sent.borrow());
        take(ui, &list(format!("debug-start:{me}")), &send);
        let sent = sent.borrow();
        let start = sent.iter().find(|m| m["type"] == "debug_start").expect("started");
        assert_eq!((start["name"].as_str(), start["client"].as_str()), (Some("App"), Some(me.as_str())));
        assert_eq!(state(ui).selected.get_untracked().as_deref(), Some("App"));
    }

    #[test]
    fn the_window_that_asked_makes_the_handshake_as_vs_code_does() {
        let (ui, send, sent) = window();
        let me = state(ui).client.get_untracked();
        start(ui, &send, Some("App"));
        let configuration = json!({"type": "debugpy", "request": "launch", "program": "/w/a.py"});
        let started = json!({"type": "debug_started", "client": me, "id": "s1", "name": "App", "kind": "debugpy",
            "configuration": configuration});
        take(ui, &started, &send);
        assert_eq!(asked_of(&sent), ["initialize"]);
        assert_eq!(focused(ui).map(|s| s.id).as_deref(), Some("s1"));
        let caps = json!({"supportsConfigurationDoneRequest": true,
            "exceptionBreakpointFilters": [{"filter": "raised", "default": false}, {"filter": "uncaught", "default": true}]});
        let reply = |seq: i64, body: Value| {
            json!({"type": "dap_msg", "client": me, "id": "s1",
                "msg": {"type": "response", "request_seq": seq, "success": true, "body": body}})
        };
        take(ui, &reply(seq_of(&sent, "initialize"), caps), &send);
        assert_eq!(asked_of(&sent), ["initialize", "launch"], "launch is sent without waiting for initialized");
        let launch = sent.borrow().iter().rev().find(|m| m["type"] == "dap_send").cloned().expect("sent");
        assert_eq!(launch["msg"]["arguments"]["program"], "/w/a.py");
        let initialized = json!({"type": "dap_msg", "client": me, "id": "s1",
            "msg": {"type": "event", "event": "initialized", "seq": 1}});
        take(ui, &initialized, &send);
        assert_eq!(asked_of(&sent), ["initialize", "launch", "setExceptionBreakpoints"]);
        let filters = sent.borrow().iter().rev().find(|m| m["type"] == "dap_send").cloned().expect("sent");
        assert_eq!(filters["msg"]["arguments"]["filters"], json!(["uncaught"]));
        take(ui, &reply(seq_of(&sent, "setExceptionBreakpoints"), json!({})), &send);
        assert_eq!(asked_of(&sent), ["initialize", "launch", "setExceptionBreakpoints", "configurationDone"]);
    }

    #[test]
    fn another_window_s_session_is_listed_but_not_spoken_to() {
        let (ui, send, sent) = window();
        let started = json!({"type": "debug_started", "client": "elsewhere", "id": "s1", "name": "App",
            "configuration": {"request": "launch"}});
        take(ui, &started, &send);
        assert!(asked_of(&sent).is_empty());
        assert!(in_debug_mode(ui));
        let initialized = json!({"type": "dap_msg", "client": "elsewhere", "id": "s1",
            "msg": {"type": "event", "event": "initialized"}});
        take(ui, &initialized, &send);
        assert!(asked_of(&sent).is_empty(), "configured by the window that started it");
    }

    #[test]
    fn a_window_behind_takes_the_sessions_up_again_without_a_second_handshake() {
        let (ui, send, sent) = window();
        let me = state(ui).client.get_untracked();
        start(ui, &send, Some("App"));
        let started = json!({"type": "debug_started", "client": me, "id": "s1", "name": "App",
            "configuration": {"request": "launch"}});
        take(ui, &started, &send);
        let waited = Rc::new(RefCell::new(None));
        let got = waited.clone();
        request(ui, &send, "s1", "threads", json!({}), move |_, _, r| *got.borrow_mut() = Some(r.clone()));
        take(ui, &json!({"type": "behind"}), &send);
        take(ui, &json!({"type": "behind"}), &send);
        let asks = sent.borrow().iter().filter(|m| m["type"] == "debug_sessions").count();
        assert_eq!(asks, 2);
        let items = json!([{"id": "s1", "name": "App", "state": "stopped", "stopped": {"reason": "breakpoint", "threadId": 1},
            "threads": [{"id": 1, "name": "main"}]}]);
        take(ui, &json!({"type": "debug_sessions", "asked": me, "items": items}), &send);
        assert_eq!(waited.borrow().as_ref().map(|r| r["success"].clone()), Some(json!(false)));
        let s = find(ui, "s1").expect("taken up");
        assert_eq!(s.state.get_untracked(), STOPPED);
        assert!(s.stopped.get_untracked().is_some() && s.start.is_object(), "still this window's to speak to");
        assert_eq!(asked_of(&sent), ["initialize", "threads"], "no second initialize");
        let before = state(ui).sessions.get_untracked().len();
        take(ui, &json!({"type": "debug_sessions", "asked": me, "items": []}), &send);
        assert_eq!(state(ui).sessions.get_untracked().len(), before, "a list not asked for is not taken");
    }

    #[test]
    fn an_ended_session_fails_what_waited_and_lets_the_focus_go() {
        let (ui, send, _sent) = window();
        let me = state(ui).client.get_untracked();
        for id in ["s1", "s2"] {
            let started = json!({"type": "debug_started", "client": me, "id": id, "name": id,
                "configuration": {"request": "launch"}});
            take(ui, &started, &send);
        }
        let waited = Rc::new(RefCell::new(None));
        let got = waited.clone();
        request(ui, &send, "s2", "threads", json!({}), move |_, _, r| *got.borrow_mut() = Some(r.clone()));
        take(ui, &json!({"type": "debug_state", "id": "s2", "state": "ended"}), &send);
        assert_eq!(waited.borrow().as_ref().map(|r| r["success"].clone()), Some(json!(false)));
        assert_eq!(state(ui).focused.get_untracked().as_deref(), Some("s1"));
        take(ui, &json!({"type": "debug_state", "id": "s1", "state": "ended"}), &send);
        assert!(!in_debug_mode(ui));
        assert_eq!(state(ui).focused.get_untracked(), None);
    }
}
