//! The language servers running: each one a process of its own, its JSON-RPC messages relayed both ways between
//! it and the window, framed as the Language Server Protocol frames them (`Content-Length`) on its standard input
//! and output, and its last 200 lines of standard error kept for its log.
//!
//! Each server id has a thread of its own that does what is asked of it in order (start, the window's messages,
//! stop), so a `didOpen` sent right after `lsp_start` reaches the server after its start, and a `didChange` after
//! the `didOpen` before it. Nothing here waits on the driver's loop.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ca_tools::sandbox::Sandbox;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::agent::{self, Asking, Busy};
use super::catalog::{self, Found, Look, Versions};
use super::shown::Shown;
use super::uris::{Uris, file_uri};
use crate::ide_ext::send;

/// The most servers running at once.
pub const MOST: usize = 6;

/// How long a server stopping has to end by itself (shutdown, then exit) before it is killed.
pub const STOP_WAIT: Duration = Duration::from_secs(2);

/// The lines of a server's standard error kept for its log.
pub const LOG_LINES: usize = 200;

/// How often a server that ends by itself is started again, and in how long.
pub const RESTARTS: (usize, Duration) = (3, Duration::from_secs(180));

/// The most a server sends in one message.
const MOST_FROM_SERVER: usize = 64 * 1024 * 1024;

/// The most the window sends in one message (a file of 5 MB opened, and then some).
const MOST_FROM_WINDOW: usize = 16 * 1024 * 1024;

/// The messages that may wait for the faces before a server is made to wait: the faces' queue holds 4096.
const WAITING: usize = 2048;

/// The id of the shutdown request the driver sends a server it stops.
const SHUTDOWN_ID: &str = "codeArena/shutdown";

/// What a window is told when another took its server over.
pub const TAKEN_OVER: &str = "Another window took this language server over.";

/// What is asked once a start is to be done, off the driver's loop: the settings, the folder's trust, the sandbox.
pub struct Asked {
    /// The `languageServers` setting.
    pub setting: Value,
    /// The ids the `codeArena.languageServers.*` settings turn off.
    pub off: Vec<String>,
    pub trusted: bool,
    /// The sandbox the servers run in (none: as the driver), or why there must be one and is none.
    pub sandbox: Result<Option<Sandbox>, String>,
}

/// The folder the servers are for, and how what a start needs is asked.
#[derive(Clone)]
pub struct Setup {
    pub root: PathBuf,
    pub data: PathBuf,
    pub home: Option<PathBuf>,
    /// The environment's harmless names, passed on to the servers.
    pub env: Vec<(OsString, OsString)>,
    pub ask: Arc<dyn Fn() -> Asked + Send + Sync>,
}

impl Setup {
    fn look(&self) -> Look<'_> {
        Look { root: &self.root, home: self.home.as_deref(), env: &self.env }
    }
}

/// What a server's thread is asked to do.
enum Cmd {
    Start {
        client: Option<String>,
        setup: Setup,
        restart: bool,
    },
    Send {
        client: Option<String>,
        msg: Value,
    },
    Stop {
        why: String,
        reply: bool,
        client: Option<String>,
        /// Let go of once the server has ended: what waits for that hears it.
        ended: Option<mpsc::Sender<()>>,
    },
    /// Its process's output ended (the run of this number).
    Ended {
        run: u64,
        error: Option<String>,
    },
}

/// Every server's thread, and what the listing and the log read of them.
#[derive(Default)]
pub struct Servers {
    inner: Mutex<Inner>,
    pub versions: Versions,
}

#[derive(Default)]
struct Inner {
    threads: HashMap<String, mpsc::Sender<Cmd>>,
    info: HashMap<String, Info>,
}

/// What is known of one server.
#[derive(Default)]
struct Info {
    /// Its window and folder while it runs.
    running: Option<(Option<String>, PathBuf)>,
    /// The standard error of the one running, else of the last that ran.
    said: Option<Arc<Mutex<Said>>>,
    exit: Option<i32>,
    /// Why its last start was refused, until one starts.
    refused: Option<String>,
    /// Why it ended by itself and is not started again.
    failed: Option<String>,
    /// When it ended by itself lately.
    crashes: Vec<Instant>,
    /// What the agent's diagnostics read of the run, while it runs.
    watch: Option<Arc<Watch>>,
}

/// The last lines a server wrote to standard error.
#[derive(Default)]
pub struct Said(VecDeque<String>);

impl Said {
    fn push(&mut self, line: String) {
        if self.0.len() == LOG_LINES {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }

    fn lines(&self) -> Vec<String> {
        self.0.iter().cloned().collect()
    }
}

/// One server as the listing shows it.
pub struct Seen {
    /// running, stopped or failed.
    pub state: &'static str,
    pub client: Option<String>,
    pub failed: Option<String>,
}

impl Servers {
    fn thread(self: &Arc<Self>, id: &str, out: &broadcast::Sender<String>) -> mpsc::Sender<Cmd> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = inner.threads.get(id) {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        inner.threads.insert(id.to_string(), tx.clone());
        let (me, id, out, back) = (self.clone(), id.to_string(), out.clone(), tx.clone());
        std::thread::Builder::new()
            .name(format!("lsp {id}"))
            .spawn(move || Worker { servers: me, id, out, tx: back, run: None, number: 0 }.serve(rx))
            .ok();
        tx
    }

    /// Starts a server for a window (or answers that it runs). Another window's server of the same id is taken
    /// over: that window is told, and its server stopped.
    pub fn start(self: &Arc<Self>, id: &str, client: Option<String>, setup: Setup, out: &broadcast::Sender<String>) {
        let _ = self.thread(id, out).send(Cmd::Start { client, setup, restart: false });
    }

    /// Stops a server and starts it again, its count of ends forgotten.
    pub fn restart(self: &Arc<Self>, id: &str, client: Option<String>, setup: Setup, out: &broadcast::Sender<String>) {
        self.with(id, |i| i.crashes.clear());
        let _ = self.thread(id, out).send(Cmd::Start { client, setup, restart: true });
    }

    /// Stops a server; `reply`: its `lsp_state` is said.
    pub fn stop(self: &Arc<Self>, id: &str, client: Option<String>, out: &broadcast::Sender<String>) {
        let _ = self.thread(id, out).send(Cmd::Stop { why: "Stopped.".into(), reply: true, client, ended: None });
    }

    /// A window's message for a server; a request to one that does not run is answered with an error.
    pub fn relay(self: &Arc<Self>, id: &str, client: Option<String>, msg: Value, out: &broadcast::Sender<String>) {
        let tx = self.inner.lock().unwrap_or_else(|e| e.into_inner()).threads.get(id).cloned();
        match tx {
            Some(tx) => {
                let _ = tx.send(Cmd::Send { client, msg });
            }
            None => not_running(out, id, client.as_deref(), &msg),
        }
    }

    /// Stops every server, or those of another folder than `keep`, their windows told why.
    pub fn stop_all(&self, why: &str, keep: Option<&Path>) {
        self.stopping(why, keep);
    }

    /// Stops every server and waits until each has ended (or been killed): the IDE ends, and a server, which leads a
    /// group of its own, would outlive it. A server's stop takes `STOP_WAIT` and a second at most, one that answers
    /// nothing is killed then, and they stop side by side.
    pub fn stop_all_ended(&self, why: &str) {
        let until = Instant::now() + STOP_WAIT + Duration::from_secs(2);
        for ended in self.stopping(why, None) {
            let _ = ended.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }

    /// What `stop_all` asks: each server's thread told to stop it, and what hears each one's end. With none kept, one
    /// that does not run yet is told too: its start may wait before this, and nobody would stop it later.
    fn stopping(&self, why: &str, keep: Option<&Path>) -> Vec<mpsc::Receiver<()>> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut all = Vec::new();
        for (id, tx) in &inner.threads {
            let running = inner.info.get(id).and_then(|i| i.running.as_ref());
            if keep.is_none() || running.is_some_and(|(_, root)| keep != Some(root.as_path())) {
                let (ended, heard) = mpsc::channel();
                let _ = tx.send(Cmd::Stop { why: why.to_string(), reply: false, client: None, ended: Some(ended) });
                all.push(heard);
            }
        }
        all
    }

    /// The ids running.
    pub fn running(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut ids: Vec<String> =
            inner.info.iter().filter(|(_, i)| i.running.is_some()).map(|(id, _)| id.clone()).collect();
        ids.sort();
        ids
    }

    /// What the diagnostics read of each server running, by id: none (and no wait) when none runs.
    pub fn watches(&self) -> Vec<Arc<Watch>> {
        self.watches_named().into_iter().map(|(_, w)| w).collect()
    }

    /// The same, each with its server's id.
    pub fn watches_named(&self) -> Vec<(String, Arc<Watch>)> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut all: Vec<(String, Arc<Watch>)> = inner
            .info
            .iter()
            .filter(|(_, i)| i.running.is_some())
            .filter_map(|(id, i)| i.watch.clone().map(|w| (id.clone(), w)))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// A watch taken for a running server, for a test that plays the server itself.
    #[cfg(test)]
    pub fn adopt(&self, id: &str, root: &Path, watch: Arc<Watch>) {
        self.with(id, |i| {
            i.running = Some((None, root.to_path_buf()));
            i.watch = Some(watch);
        });
    }

    pub fn seen(&self, id: &str) -> Seen {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let i = inner.info.get(id);
        let running = i.and_then(|i| i.running.as_ref());
        let failed = i.and_then(|i| i.failed.clone().or_else(|| i.refused.clone()));
        Seen {
            state: if running.is_some() {
                "running"
            } else if failed.is_some() {
                "failed"
            } else {
                "stopped"
            },
            client: running.and_then(|(c, _)| c.clone()),
            failed,
        }
    }

    /// A server's log: `{lines, exit, refused, running}` of the one running, else the last that ran.
    pub fn log(&self, id: &str) -> Value {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let i = inner.info.get(id);
        let lines = i.and_then(|i| i.said.as_ref()).map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).lines());
        json!({
            "lines": lines.unwrap_or_default(),
            "exit": i.and_then(|i| i.exit),
            "refused": i.and_then(|i| i.refused.clone()),
            "running": i.is_some_and(|i| i.running.is_some()),
        })
    }

    fn with<T>(&self, id: &str, f: impl FnOnce(&mut Info) -> T) -> T {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        f(inner.info.entry(id.to_string()).or_default())
    }
}

/// A request to a server that does not run, answered as the protocol answers a failed one; a notification goes
/// nowhere.
fn not_running(out: &broadcast::Sender<String>, id: &str, client: Option<&str>, msg: &Value) {
    refused(out, id, client, msg, -32803, &format!("The language server {id} is not running."));
}

/// A window's request answered with an error in the server's place.
fn refused(out: &broadcast::Sender<String>, id: &str, client: Option<&str>, msg: &Value, code: i64, why: &str) {
    if msg.get("method").is_some() && msg.get("id").is_some_and(|i| !i.is_null()) {
        let error = json!({"code": code, "message": why});
        let reply = json!({"jsonrpc": "2.0", "id": msg["id"], "error": error});
        send(out, json!({"type": "lsp_msg", "server": id, "client": client, "msg": reply}));
    }
}

/// One server's thread.
struct Worker {
    servers: Arc<Servers>,
    id: String,
    out: broadcast::Sender<String>,
    tx: mpsc::Sender<Cmd>,
    run: Option<Run>,
    number: u64,
}

/// One server running.
struct Run {
    number: u64,
    child: Child,
    /// What it was started with, its sandbox's arguments among them.
    args: Vec<String>,
    /// Whether all it said on its standard error is read.
    all_said: Arc<AtomicBool>,
    to: mpsc::Sender<Option<Value>>,
    uris: Arc<Uris>,
    client: Option<String>,
    root: PathBuf,
    found: Found,
    sandboxed: bool,
    /// It answered initialize.
    ready: Arc<AtomicBool>,
    initialize: Arc<Mutex<Option<Value>>>,
    stopping: Arc<AtomicBool>,
    shut_down: Arc<AtomicBool>,
    said: Arc<Mutex<Said>>,
    watch: Arc<Watch>,
}

/// Why a start was refused: the kind the window tells apart, and the words.
struct Refusal {
    kind: &'static str,
    state: &'static str,
    error: String,
    install: Option<String>,
}

impl Worker {
    fn serve(mut self, rx: mpsc::Receiver<Cmd>) {
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Start { client, setup, restart } => self.start(client, setup, restart),
                Cmd::Send { client, msg } => self.relay(client, msg),
                // `_ended` is let go of when this is done: the server has ended by then.
                Cmd::Stop { why, reply, client, ended: _ended } => {
                    let was = self.run.as_ref().map(|r| r.client.clone());
                    if self.run.is_some() {
                        self.stop(&why, false);
                    }
                    if reply {
                        self.state(json!({"state": "stopped"}), was.unwrap_or(client).as_deref());
                    }
                }
                Cmd::Ended { run, error } => {
                    if self.run.as_ref().is_some_and(|r| r.number == run) {
                        self.ended(error);
                    }
                }
            }
        }
    }

    /// Says this server's `lsp_state` to the faces.
    fn state(&self, mut v: Value, client: Option<&str>) {
        v["type"] = json!("lsp_state");
        v["server"] = json!(self.id);
        v["client"] = json!(client);
        send(&self.out, v);
    }

    fn start(&mut self, client: Option<String>, setup: Setup, restart: bool) {
        if let Some(run) = &self.run {
            let same = run.client == client && run.root == setup.root;
            if same && !restart {
                let v = json!({"state": "running", "pid": run.child.id(), "sandboxed": run.sandboxed, "path": run.found.program.display().to_string()});
                self.state(v, client.as_deref());
                return;
            }
            let why = if run.client != client && run.root == setup.root { TAKEN_OVER } else { "Restarted." };
            self.stop(why, why == TAKEN_OVER);
        }
        match self.launch(client.clone(), &setup) {
            Ok(()) => {
                let run = self.run.as_ref().expect("started");
                let v = json!({"state": "running", "pid": run.child.id(), "sandboxed": run.sandboxed, "path": run.found.program.display().to_string()});
                self.state(v, client.as_deref());
            }
            Err(r) => {
                if r.kind != "not_trusted" {
                    self.servers.with(&self.id, |i| i.refused = Some(r.error.clone()));
                }
                let v = json!({"state": r.state, "kind": r.kind, "error": r.error, "install": r.install});
                self.state(v, client.as_deref());
            }
        }
    }

    fn launch(&mut self, client: Option<String>, setup: &Setup) -> Result<(), Refusal> {
        let refuse = |kind, state, error: String| Refusal { kind, state, error, install: None };
        let asked = (setup.ask)();
        if !asked.trusted {
            // As VS Code's Restricted Mode: a language server runs the folder's code (tsserver plugins, build
            // scripts, go list).
            return Err(refuse(
                "not_trusted",
                "restricted",
                "Language servers run this folder's code: trust the folder to start them.".into(),
            ));
        }
        let entries = catalog::entries(&asked.setting);
        let Some(entry) = entries.iter().find(|e| e.id == self.id) else {
            return Err(refuse("missing", "missing", format!("There is no language server \"{}\".", self.id)));
        };
        if asked.off.contains(&self.id) {
            return Err(refuse(
                "off",
                "off",
                format!("Turned off in the settings (codeArena.languageServers.{}.enabled).", self.id),
            ));
        }
        let found = catalog::find(entry, &setup.look()).map_err(|error| Refusal {
            kind: "missing",
            state: "missing",
            install: (!entry.own.as_ref().is_some_and(|o| o.disabled)).then(|| catalog::install(&self.id)),
            error,
        })?;
        if self.servers.running().iter().filter(|r| **r != self.id).count() >= MOST {
            return Err(refuse(
                "too_many",
                "failed",
                format!("{MOST} language servers are running: stop one first (Stop Language Server)."),
            ));
        }
        let sandbox = asked.sandbox.map_err(|e| refuse("failed", "failed", e))?;
        let (mut child, args) = spawn(&found, &setup.root, &setup.env, sandbox.as_ref())
            .map_err(|e| refuse("failed", "failed", format!("{} could not be started: {e}", found.name)))?;
        self.number += 1;
        let number = self.number;
        let said = Arc::new(Mutex::new(Said::default()));
        let (to, written) = mpsc::channel::<Option<Value>>();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let name = found.name.clone();
        let said_w = said.clone();
        std::thread::spawn(move || write_all(stdin, written, &name, &said_w));
        // Whether all it said is read: at once where it says nothing that is kept.
        let all_said = Arc::new(AtomicBool::new(true));
        if let Some(err) = child.stderr.take() {
            all_said.store(false, Ordering::SeqCst);
            let (said, all_said) = (said.clone(), all_said.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                    let line = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                    said.lock().unwrap_or_else(|e| e.into_inner()).push(line);
                }
                all_said.store(true, Ordering::SeqCst);
            });
        }
        let uris = Arc::new(Uris::new(&setup.root));
        let ready: Arc<AtomicBool> = Arc::default();
        let watch = Arc::new(Watch::new(entry.languages.clone(), uris.clone(), to.clone(), ready.clone()));
        let run = Run {
            number,
            to,
            uris,
            client: client.clone(),
            root: setup.root.clone(),
            sandboxed: sandbox.is_some(),
            ready,
            initialize: Arc::default(),
            stopping: Arc::default(),
            shut_down: Arc::default(),
            said: said.clone(),
            watch: watch.clone(),
            found,
            child,
            args,
            all_said,
        };
        if let Some(stdout) = stdout {
            let reading = Reading {
                id: self.id.clone(),
                client,
                out: self.out.clone(),
                tx: self.tx.clone(),
                number,
                uris: run.uris.clone(),
                ready: run.ready.clone(),
                initialize: run.initialize.clone(),
                stopping: run.stopping.clone(),
                shut_down: run.shut_down.clone(),
                watch: run.watch.clone(),
            };
            std::thread::spawn(move || reading.read(stdout));
        }
        self.servers.with(&self.id, |i| {
            i.running = Some((run.client.clone(), run.root.clone()));
            i.watch = Some(watch);
            i.said = Some(said);
            i.exit = None;
            i.refused = None;
            i.failed = None;
        });
        self.run = Some(run);
        Ok(())
    }

    /// A window's message for the server: its URIs as the server's, and an initialize given what the driver
    /// decides.
    fn relay(&mut self, client: Option<String>, mut msg: Value) {
        let Some(run) = self.run.as_ref().filter(|r| r.client == client) else {
            return not_running(&self.out, &self.id, client.as_deref(), &msg);
        };
        if !msg.is_object() {
            return;
        }
        // The driver's own requests are told apart by their ids: the window may neither use one nor cancel one.
        if agent::is_drivers(&msg["params"]["id"]) && msg["method"] == "$/cancelRequest" {
            return;
        }
        if msg.get("method").is_some() && agent::is_drivers(&msg["id"]) {
            let why = "Request ids that begin with codeArena/ are Code Arena's own.";
            return refused(&self.out, &self.id, client.as_deref(), &msg, -32600, why);
        }
        run.watch.window_said(&msg);
        run.uris.to_server(&mut msg);
        if msg["method"] == "initialize" && msg.get("id").is_some() {
            *run.initialize.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg["id"].clone());
            initialize(&mut msg, &run.root, &run.found, run.sandboxed);
        }
        let _ = run.to.send(Some(msg));
    }

    /// Stops the server, as a client that is done does: shutdown, then exit; whatever is left 2 s later (at least
    /// 1 s after exit) is killed with every process it started. Its window is told why, last.
    fn stop(&mut self, why: &str, taken: bool) {
        let Some(mut run) = self.run.take() else { return };
        run.stopping.store(true, Ordering::SeqCst);
        let clock = Instant::now();
        let left = || STOP_WAIT.saturating_sub(clock.elapsed());
        let exited = |run: &mut Run| run.child.try_wait().ok().flatten().is_some();
        if !exited(&mut run) {
            let _ = run.to.send(Some(json!({"jsonrpc": "2.0", "id": SHUTDOWN_ID, "method": "shutdown"})));
            wait(left(), || run.shut_down.load(Ordering::SeqCst));
            let _ = run.to.send(Some(json!({"jsonrpc": "2.0", "method": "exit"})));
            let _ = run.to.send(None);
            wait(left().max(Duration::from_secs(1)), || exited(&mut run));
        }
        let code = finish(&mut run.child);
        run.watch.end();
        self.servers.with(&self.id, |i| {
            i.running = None;
            i.watch = None;
            i.exit = code;
        });
        self.ended_said(&run, why, code, true, taken, false);
    }

    /// Its output ended without being stopped: it ended by itself, or wrote what is not the protocol.
    fn ended(&mut self, error: Option<String>) {
        let Some(mut run) = self.run.take() else { return };
        let _ = run.to.send(None);
        wait(Duration::from_secs(1), || run.child.try_wait().ok().flatten().is_some());
        let code = finish(&mut run.child);
        run.watch.end();
        let ready = run.ready.load(Ordering::SeqCst);
        if !ready && code == Some(1) && run.sandboxed {
            // Its last words are read beside this: waited for until all are read, which is when it and what it started
            // have ended (they were killed just now).
            wait(Duration::from_secs(3), || run.all_said.load(Ordering::SeqCst));
        }
        // Its sandbox could not be made for a socket that went just then: it is started again, as after a crash.
        let all = run.said.lock().unwrap_or_else(|e| e.into_inner()).lines();
        let never_ran = ca_tools::sandbox::never_ran(&run.args, code, &all.join("\n"));
        let last: Vec<String> = {
            let said = all;
            said.into_iter()
                .rev()
                .filter(|l| !l.trim().is_empty())
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        };
        let mut reason = error.unwrap_or_else(|| match code {
            Some(c) => format!("The language server ended (exit code {c})."),
            None => "The language server ended.".into(),
        });
        if !last.is_empty() {
            reason = format!("{reason} {}", last.join(" "));
        }
        let again = self.servers.with(&self.id, |i| {
            let now = Instant::now();
            i.crashes.retain(|t| now.duration_since(*t) < RESTARTS.1);
            i.crashes.push(now);
            i.running = None;
            i.watch = None;
            i.exit = code;
            let again = (ready || never_ran) && i.crashes.len() <= RESTARTS.0;
            if !again {
                i.failed = Some(reason.clone());
            }
            again
        });
        self.ended_said(&run, &reason, code, false, false, again);
    }

    /// `codeArena/ended` for the server's window, and its `lsp_state` for every face.
    fn ended_said(&self, run: &Run, reason: &str, code: Option<i32>, stopped: bool, taken: bool, again: bool) {
        let params =
            json!({"reason": reason, "exitCode": code, "takenOver": taken, "stopped": stopped, "restart": again});
        let msg = json!({"jsonrpc": "2.0", "method": "codeArena/ended", "params": params});
        send(&self.out, json!({"type": "lsp_msg", "server": self.id, "client": run.client, "msg": msg}));
        let state = match () {
            _ if taken => "taken",
            _ if stopped || again => "stopped",
            _ => "failed",
        };
        let v = json!({"state": state, "error": (!stopped).then_some(reason), "exit": code, "restart": again});
        self.state(v, run.client.as_deref());
    }
}

/// Waits until `done` or the time is up.
fn wait(limit: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + limit;
    while !done() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Kills what is left of a server (its process group, everything it started) and says its exit code.
fn finish(child: &mut Child) -> Option<i32> {
    if child.try_wait().ok().flatten().is_none() {
        #[cfg(unix)]
        let _ =
            nix::sys::signal::killpg(nix::unistd::Pid::from_raw(child.id() as i32), nix::sys::signal::Signal::SIGKILL);
        let _ = child.kill();
    }
    child.wait().ok().and_then(|s| s.code())
}

/// What the driver decides of initialize: the folder, the process id, the options; the window chooses none.
pub fn initialize(msg: &mut Value, root: &Path, found: &Found, sandboxed: bool) {
    if !msg["params"].is_object() {
        msg["params"] = json!({});
    }
    let uri = file_uri(root);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string());
    let p = &mut msg["params"];
    // In the sandbox's own process namespace the driver's process id means nothing: a server that watches it would
    // end at once.
    p["processId"] = if sandboxed { Value::Null } else { json!(std::process::id()) };
    p["rootUri"] = json!(uri);
    p["rootPath"] = json!(root.display().to_string());
    p["workspaceFolders"] = json!([{"uri": uri, "name": name}]);
    p["initializationOptions"] = Value::Object(found.options.clone());
}

/// Starts a server's process in the folder: in the sandbox when there is one (the folder and the build tools'
/// caches writable, the secrets hidden, no network), with the environment's harmless names and what the server
/// adds, in a process group of its own. With it, the arguments it was started with.
fn spawn(
    found: &Found,
    root: &Path,
    env: &[(OsString, OsString)],
    sandbox: Option<&Sandbox>,
) -> io::Result<(Child, Vec<String>)> {
    let program = found.program.display().to_string();
    let (program, args) = match sandbox {
        Some(s) => {
            let mut s = s.clone();
            s.network = false;
            let mut readable: Vec<PathBuf> = vec![root.to_path_buf()];
            for a in std::iter::once(&program).chain(&found.args) {
                let p = Path::new(a);
                if p.is_absolute()
                    && p.is_file()
                    && let Some(dir) = p.parent()
                {
                    readable.push(dir.to_path_buf());
                }
            }
            s.wrap_reading(&program, &found.args, root, &readable)
        }
        None => (program, found.args.clone()),
    };
    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .current_dir(root)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env("NO_COLOR", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in &found.env {
        match value {
            Some(v) => cmd.env(name, v),
            None => cmd.env_remove(name),
        };
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd.spawn().map(|child| (child, args))
}

/// Writes the window's messages to the server, framed, until told to close its input.
fn write_all(
    stdin: Option<std::process::ChildStdin>,
    rx: mpsc::Receiver<Option<Value>>,
    name: &str,
    said: &Mutex<Said>,
) {
    let Some(mut stdin) = stdin else { return };
    while let Ok(Some(msg)) = rx.recv() {
        let body = msg.to_string();
        if body.len() > MOST_FROM_WINDOW {
            let line =
                format!("[Code Arena] A message of {} MB for {name} was not sent: at most 16 MB go.", body.len() >> 20);
            said.lock().unwrap_or_else(|e| e.into_inner()).push(line);
            continue;
        }
        if write_frame(&mut stdin, &body).is_err() {
            // The server is gone: its reader ends the run, and tells the window.
            break;
        }
    }
}

/// One message, framed.
pub fn write_frame(w: &mut impl Write, body: &str) -> io::Result<()> {
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(body.as_bytes())?;
    w.flush()
}

/// The next message of a server's, or None at the end of its output. A frame that is not the protocol's is an
/// error of kind `InvalidData`; a body that is not JSON is skipped.
pub fn read_frame(r: &mut impl BufRead, most: usize) -> io::Result<Option<Value>> {
    loop {
        let mut length: Option<usize> = None;
        let mut any = false;
        loop {
            let mut line = Vec::new();
            if r.by_ref().take(8192).read_until(b'\n', &mut line)? == 0 {
                return if any {
                    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the output ended in a header"))
                } else {
                    Ok(None)
                };
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end_matches(['\r', '\n']);
            if text.is_empty() {
                if any {
                    break;
                }
                continue;
            }
            any = true;
            let (name, value) = text.split_once(':').ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, format!("a header that is not one: {text}"))
            })?;
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            }
        }
        let length =
            length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a message without Content-Length"))?;
        if length > most {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a message of {} MB, past {} MB", length >> 20, most >> 20),
            ));
        }
        let mut body = vec![0; length];
        r.read_exact(&mut body)?;
        if let Ok(v) = serde_json::from_slice::<Value>(&body) {
            return Ok(Some(v));
        }
    }
}

/// What reads a server's output.
struct Reading {
    id: String,
    client: Option<String>,
    out: broadcast::Sender<String>,
    tx: mpsc::Sender<Cmd>,
    number: u64,
    uris: Arc<Uris>,
    ready: Arc<AtomicBool>,
    initialize: Arc<Mutex<Option<Value>>>,
    stopping: Arc<AtomicBool>,
    shut_down: Arc<AtomicBool>,
    watch: Arc<Watch>,
}

impl Reading {
    fn read(self, stdout: impl Read) {
        let mut r = BufReader::new(stdout);
        let error = loop {
            match read_frame(&mut r, MOST_FROM_SERVER) {
                Ok(Some(mut msg)) => {
                    if msg["id"] == SHUTDOWN_ID && msg.get("method").is_none() {
                        self.shut_down.store(true, Ordering::SeqCst);
                        continue;
                    }
                    if self.watch.asking.answered(&msg) {
                        // The answer to a request of the agent's, however late: never the window's.
                        continue;
                    }
                    if self.stopping.load(Ordering::SeqCst) {
                        // What it says while it stops goes nowhere: its window is gone, or is being told.
                        continue;
                    }
                    if msg.get("method").is_none()
                        && msg.get("result").is_some()
                        && self.initialize.lock().unwrap_or_else(|e| e.into_inner()).as_ref() == msg.get("id")
                    {
                        self.ready.store(true, Ordering::SeqCst);
                    }
                    self.watch.server_said(&msg);
                    self.uris.to_window(&mut msg);
                    // The faces' queue is not let overflow: a face that falls behind loses messages.
                    wait(Duration::from_secs(10), || self.out.len() < WAITING);
                    send(&self.out, json!({"type": "lsp_msg", "server": self.id, "client": self.client, "msg": msg}));
                }
                Ok(None) => break None,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    break Some(format!("The language server sent what is not the Language Server Protocol: {e}."));
                }
                Err(_) => break None,
            }
        };
        let _ = self.tx.send(Cmd::Ended { run: self.number, error });
    }
}

/// The most documents the driver keeps open in a server for the agent's files.
const OWNED_MOST: usize = 32;

/// The largest file the driver tells a server of.
pub const MOST_TEXT: u64 = 2 * 1024 * 1024;

/// What the agent's diagnostics read of one server's run: the documents the window has open (the window owns their
/// versions, so the driver never sends changes to them), the documents the driver itself opened for the agent's
/// files, and the diagnostics the server published, each by the window's form of the file's URI.
pub struct Watch {
    pub languages: Vec<String>,
    uris: Arc<Uris>,
    to: mpsc::Sender<Option<Value>>,
    ready: Arc<AtomicBool>,
    gone: AtomicBool,
    /// When it was started.
    pub born: Instant,
    /// The same by the clock files are dated with.
    born_at: std::time::SystemTime,
    state: Mutex<WatchState>,
    news: tokio::sync::Notify,
    /// The agent's requests of the server.
    pub asking: Asking,
    /// What the server says it is still at.
    pub busy: Busy,
}

#[derive(Default)]
struct WatchState {
    /// Counts every publication: what was published before a call began is not its answer.
    seq: u64,
    window: HashMap<String, InWindow>,
    /// The documents the driver opened, oldest first.
    owned: VecDeque<Owned>,
    published: HashMap<String, Published>,
    /// The files the server was told changed on disk, as they were then.
    looked: HashMap<String, Stamp>,
}

/// A document the window has open.
#[derive(Default)]
struct InWindow {
    /// The version last sent.
    version: i64,
    text: Shown,
    /// The count of publications when the window last changed it: an earlier one is of another text.
    since: u64,
}

/// A document the driver opened in the server.
struct Owned {
    uri: String,
    /// The version last sent.
    version: i64,
    /// The count of publications when that was sent.
    since: u64,
    /// The file as it was when that was read, where it is known.
    stamp: Option<Stamp>,
    /// Of the text last sent: whether the server has a given text.
    print: u64,
}

/// A text's print, to tell it from another.
fn print_of(text: &str) -> u64 {
    ca_tools::code_index::fnv(text.as_bytes())
}

/// A file's length and time of change: whether it is still as it was read.
pub type Stamp = (u64, std::time::SystemTime);

/// When a file came to be as it is, by the clock files are dated with: one put in its place with the date it had before
/// (`mv`, `cp -p`, an archive) is not as old as it says. Unix keeps that moment too; elsewhere its own date is all.
fn changed_at(m: &std::fs::Metadata) -> Option<Stamp> {
    #[allow(unused_mut)]
    let mut at = m.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (secs, nanos) = (u64::try_from(m.ctime()).ok()?, u32::try_from(m.ctime_nsec()).ok()?);
        at = at.max(std::time::UNIX_EPOCH + Duration::new(secs, nanos));
    }
    Some((m.len(), at))
}

/// A file's bytes as the text a server is told: without the mark some files begin with, which is no part of the text
/// (`ca_tools::text::decode` leaves it out too, so that places on the first line are the same for both).
pub fn text_from(bytes: Vec<u8>) -> Option<String> {
    let mut text = String::from_utf8(bytes).ok()?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    Some(text)
}

/// What the server knows of a file it was told of: what is published after `seq`, of `version` or a later one, is of
/// this text.
#[derive(Debug, Clone, Copy)]
pub struct Told {
    pub seq: u64,
    pub version: Option<i64>,
    /// Something was sent: the server looks at the file anew.
    pub fresh: bool,
}

struct Published {
    seq: u64,
    version: Option<i64>,
    items: Vec<Value>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Watch")
    }
}

impl Watch {
    pub fn new(
        languages: Vec<String>,
        uris: Arc<Uris>,
        to: mpsc::Sender<Option<Value>>,
        ready: Arc<AtomicBool>,
    ) -> Watch {
        Watch {
            languages,
            uris,
            asking: Asking::new(to.clone()),
            busy: Busy::default(),
            to,
            ready,
            gone: AtomicBool::new(false),
            born: Instant::now(),
            born_at: std::time::SystemTime::now(),
            state: Mutex::default(),
            news: tokio::sync::Notify::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The window's URI of a full path of the folder (anything else: none).
    pub fn key(&self, full: &Path) -> Option<String> {
        let key = self.uris.window_uri(&file_uri(full));
        key.starts_with("file:///").then_some(key)
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst) && !self.gone.load(Ordering::SeqCst)
    }

    /// The server ended: what waits for it is answered at once, with nothing.
    pub fn end(&self) {
        self.gone.store(true, Ordering::SeqCst);
        self.asking.end();
        self.news.notify_waiters();
    }

    /// A message of the window's, before its URIs are the server's: the documents it opens, changes and closes.
    /// A document the window opens that the driver had opened is closed for the driver first.
    pub fn window_said(&self, msg: &Value) {
        let method = msg["method"].as_str().unwrap_or("");
        let doc = &msg["params"]["textDocument"];
        let Some(uri) = doc["uri"].as_str() else { return };
        let mut st = self.state();
        match method {
            "textDocument/didOpen" => {
                let text = Shown::new(doc["text"].as_str().unwrap_or(""));
                let version = doc["version"].as_i64().unwrap_or(0);
                st.window.insert(uri.to_string(), InWindow { version, text, since: 0 });
                if let Some(at) = st.owned.iter().position(|o| o.uri == uri) {
                    st.owned.remove(at);
                    self.close(uri);
                }
            }
            "textDocument/didChange" => {
                let since = st.seq;
                let open = st.window.entry(uri.to_string()).or_default();
                open.version = doc["version"].as_i64().unwrap_or(0);
                open.since = since;
                open.text.changed(&msg["params"]["contentChanges"]);
            }
            "textDocument/didClose" => {
                st.window.remove(uri);
                st.published.remove(uri);
            }
            _ => {}
        }
    }

    /// A message of the server's, before its URIs are the window's: what it publishes.
    pub fn server_said(&self, msg: &Value) {
        if msg["method"] == "$/progress" {
            self.busy.said(&msg["params"]);
            return;
        }
        if msg["method"] != "textDocument/publishDiagnostics" {
            return;
        }
        let p = &msg["params"];
        let Some(uri) = p["uri"].as_str() else { return };
        let key = self.uris.window_uri(uri);
        let items = p["diagnostics"].as_array().cloned().unwrap_or_default();
        let mut st = self.state();
        st.seq += 1;
        let seq = st.seq;
        st.published.insert(key, Published { seq, version: p["version"].as_i64(), items });
        drop(st);
        self.news.notify_waiters();
    }

    /// Closes a document of the driver's in the server (what it published for it is dropped by the caller).
    fn close(&self, window_uri: &str) {
        let uri = self.uris.server_uri(window_uri);
        let _ = self.to.send(Some(
            json!({"jsonrpc": "2.0", "method": "textDocument/didClose", "params": {"textDocument": {"uri": uri}}}),
        ));
    }

    /// The server is told of a file the agent wrote. A file the window has open is the window's own to tell (it
    /// reloads it and sends the change: the driver sends the server the files changed on disk, as the window does for
    /// those it follows); any other is opened or changed by the driver, with the whole text.
    pub fn agent_wrote(&self, key: &str, language: &str, text: &str) -> Option<Told> {
        // The window may open the file between the two looks: it is the window's then.
        self.window_wrote(key).or_else(|| self.tell(key, language, text, None)).or_else(|| self.window_wrote(key))
    }

    /// Whether the driver has this very text of a document in the server.
    pub fn has(&self, key: &str, text: &str) -> bool {
        self.state().owned.iter().any(|o| o.uri == key && o.print == print_of(text))
    }

    /// The version of a document the server was told last: the window's, or the driver's. None for one it reads from
    /// the disk itself.
    pub fn version(&self, key: &str) -> Option<i64> {
        let st = self.state();
        let window = st.window.get(key).map(|w| w.version);
        window.or_else(|| st.owned.iter().find(|o| o.uri == key).map(|o| o.version))
    }

    /// Where the count of publications stands.
    pub fn mark(&self) -> u64 {
        self.state().seq
    }

    /// Files the agent changed, made or took away, for the server to look at again (`type` of the protocol: 1 made,
    /// 2 changed, 3 gone).
    pub fn files_changed(&self, files: &[(PathBuf, u8)]) {
        let changes: Vec<Value> = files
            .iter()
            .filter_map(|(f, kind)| Some(json!({"uri": self.uris.server_uri(&self.key(f)?), "type": kind})))
            .collect();
        let params = json!({"changes": changes});
        {
            let mut st = self.state();
            for (f, _) in files {
                let Some(key) = self.key(f) else { continue };
                match std::fs::metadata(f).ok().and_then(|m| changed_at(&m)) {
                    Some(now) => st.looked.insert(key, now),
                    None => st.looked.remove(&key),
                };
            }
        }
        self.notify("workspace/didChangeWatchedFiles", params);
    }

    /// Of these files, those the server may know as they were and not as they are: it reads them from the disk itself,
    /// and they changed since it was started and since it was last told of them.
    pub fn stale(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let old = |f: &&PathBuf| {
            let Some(key) = self.key(f) else { return false };
            let Some(now) = std::fs::metadata(f).ok().and_then(|m| changed_at(&m)) else { return false };
            let st = self.state();
            let told = st.window.contains_key(&key) || st.owned.iter().any(|o| o.uri == key);
            !told && now.1 > self.born_at && st.looked.get(&key) != Some(&now)
        };
        files.iter().filter(old).cloned().collect()
    }

    /// Whether what the server last published for a document says which version it is of.
    pub fn versioned(&self, key: &str) -> bool {
        self.state().published.get(key).is_some_and(|p| p.version.is_some())
    }

    /// A notification of the driver's own, after everything sent before it.
    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.to.send(Some(json!({"jsonrpc": "2.0", "method": method, "params": params})));
    }

    /// The file is open in the window and was written on disk: the server is told that it changed there. None for a
    /// file the window has not open.
    fn window_wrote(&self, key: &str) -> Option<Told> {
        let st = self.state();
        st.window.contains_key(key).then(|| {
            let change = json!({"changes": [{"uri": self.uris.server_uri(key), "type": 2}]});
            let _ = self
                .to
                .send(Some(json!({"jsonrpc": "2.0", "method": "workspace/didChangeWatchedFiles", "params": change})));
            Told { seq: st.seq, version: None, fresh: true }
        })
    }

    /// The whole text of a file the window has not open, for the server: opened, or changed where the driver opened it
    /// before. A file whose `stamp` is the one it was told with is as it was: nothing is sent. None, and nothing sent,
    /// for a file the window has open (by now: the text was read from the disk meanwhile): a second `didOpen` of it, or
    /// the disk's text over the window's, would leave the server with another text than the window shows.
    pub fn tell(&self, key: &str, language: &str, text: &str, stamp: Option<Stamp>) -> Option<Told> {
        let mut st = self.state();
        if st.window.contains_key(key) {
            return None;
        }
        let seq = st.seq;
        let server_uri = self.uris.server_uri(key);
        if let Some(o) = st.owned.iter_mut().find(|o| o.uri == key) {
            if stamp.is_some() && o.stamp == stamp {
                return Some(Told { seq: o.since, version: Some(o.version), fresh: false });
            }
            o.version += 1;
            o.since = seq;
            o.stamp = stamp;
            o.print = print_of(text);
            let version = o.version;
            let params =
                json!({"textDocument": {"uri": server_uri, "version": version}, "contentChanges": [{"text": text}]});
            let _ = self.to.send(Some(json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": params})));
            return Some(Told { seq, version: Some(version), fresh: true });
        }
        let doc = json!({"uri": server_uri, "languageId": language, "version": 1, "text": text});
        let _ = self
            .to
            .send(Some(json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": doc}})));
        st.owned.push_back(Owned { uri: key.to_string(), version: 1, since: seq, stamp, print: print_of(text) });
        while st.owned.len() > OWNED_MOST {
            if let Some(old) = st.owned.pop_front() {
                st.published.remove(&old.uri);
                self.close(&old.uri);
            }
        }
        Some(Told { seq, version: Some(1), fresh: true })
    }

    /// The driver's documents in the server, each with its file and how that was when it was last read.
    pub fn owned(&self) -> Vec<(String, PathBuf, Option<Stamp>)> {
        let st = self.state();
        st.owned.iter().filter_map(|o| Some((o.uri.clone(), self.uris.window_path(&o.uri)?, o.stamp))).collect()
    }

    /// A document of the driver's whose file is gone is closed.
    pub fn forget(&self, key: &str) {
        let mut st = self.state();
        if let Some(at) = st.owned.iter().position(|o| o.uri == key) {
            st.owned.remove(at);
            st.published.remove(key);
            self.close(key);
        }
    }

    /// The full path a URI of the server's names: none for one that is no file's.
    pub fn path(&self, uri: &str) -> Option<PathBuf> {
        self.uris.window_path(&self.uris.window_uri(uri))
    }

    /// What the server knows of a document the window has open, and its text (none where it is not known any more);
    /// none for one it has not.
    pub fn open_in_window(&self, key: &str) -> Option<(Told, Option<String>)> {
        let mut st = self.state();
        let open = st.window.get_mut(key)?;
        Some((Told { seq: open.since, version: Some(open.version), fresh: false }, open.text.text()))
    }

    /// What is published for a document after it was told as `told`, waited for until `until`, with its number: a later
    /// publication's is higher.
    pub async fn published(&self, key: &str, told: &Told, until: tokio::time::Instant) -> Option<(u64, Vec<Value>)> {
        loop {
            let news = self.news.notified();
            tokio::pin!(news);
            news.as_mut().enable();
            {
                let st = self.state();
                if let Some(p) = st.published.get(key)
                    && p.seq > told.seq
                    && told.version.is_none_or(|v| p.version.is_none_or(|pv| pv >= v))
                {
                    return Some((p.seq, p.items.clone()));
                }
            }
            if !self.ready() || tokio::time::timeout_at(until, news).await.is_err() {
                return None;
            }
        }
    }

    /// The server's URI of a document's.
    pub fn server_uri(&self, key: &str) -> String {
        self.uris.server_uri(key)
    }

    /// What is published for a document now, whatever text of it that is of.
    pub fn last_published(&self, key: &str) -> Option<Vec<Value>> {
        self.state().published.get(key).map(|p| p.items.clone())
    }

    /// What is published for every file of the folder.
    pub fn all_published(&self) -> Vec<(PathBuf, Vec<Value>)> {
        let st = self.state();
        let inside = st.published.iter().filter(|(uri, _)| uri.starts_with("file:///"));
        inside.filter_map(|(uri, p)| Some((self.uris.window_path(uri)?, p.items.clone()))).collect()
    }
}
