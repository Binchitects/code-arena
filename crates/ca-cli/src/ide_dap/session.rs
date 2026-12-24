//! The debug sessions running: each a debug adapter (a process of its own on its standard input and output, or one
//! reached over TCP) whose Debug Adapter Protocol messages are relayed both ways between it and the windows.
//!
//! The windows number their requests each for themselves; the adapter is given the session's own numbers, in the
//! order they are written, and each response goes back with the number its window sent (`client` says which window
//! asked). Events go to every window. What a window that comes back (after `behind`, or a new one) needs to show
//! the session is kept: its state, the adapter's capabilities, where it stopped, its threads, its last 256 KB of
//! output, its exit code (the snapshot).
//!
//! The adapter's own requests are answered here: `runInTerminal` starts the program in a terminal of the window's
//! (`Side::term_start`, kind "debug"), anything else is refused. Every source path the adapter names (a stack, a
//! breakpoint, a loaded source) is kept, so that a file outside the folder it named may be read (`debug_source`).
//!
//! One thread reads the adapter, one writes to it: nothing here waits on the driver's loop.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

use super::adapters::{Found, PORT};
use crate::ide_ext::send;
use crate::ide_files::Side;

/// The most sessions running at once.
pub const MOST: usize = 8;

/// The output kept for a window that comes back.
pub const OUTPUT_KEPT: usize = 256 * 1024;

/// How long a stop waits for the adapter to end by itself before it is killed.
pub const STOP_WAIT: Duration = Duration::from_secs(3);

/// How long a stop waits, once the adapter is killed, for it to be gone.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// How long an adapter that listens on a port has to answer there.
pub const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// The most an adapter sends in one message.
const MOST_FROM_ADAPTER: usize = 32 * 1024 * 1024;

/// The most source paths kept of what the adapter named.
const MOST_NAMED: usize = 10_000;

/// The lines of the adapter's standard error kept, said when it ends before the session does.
const SAID_LINES: usize = 20;

/// How long an adapter that ended as one that failed to start is waited for until all it said is read.
const LAST_WORDS: Duration = Duration::from_secs(3);

/// Responses that move the program on: it runs once they succeed (an adapter need not say "continued").
const RESUMES: &[&str] = &["continue", "next", "stepIn", "stepOut", "stepBack", "reverseContinue", "goto"];

/// Responses with no source in them worth walking.
const SOURCELESS: &[&str] = &["variables", "evaluate", "readMemory", "disassemble", "completions"];

/// What a session is, as it started.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub name: String,
    /// The adapter's id (`adapters::CATALOG`).
    pub adapter: String,
    /// The type it is told (initialize's `adapterID`).
    pub kind: String,
    /// The configuration as the adapter takes it (launch's or attach's arguments).
    pub configuration: Map<String, Value>,
    /// The compound it was started with, if any.
    pub compound: Option<String>,
    /// Whether the compound's sessions stop together.
    pub stop_all: bool,
    /// The window that started it, which makes its handshake.
    pub client: Option<String>,
    /// The key the window's `debug_start` was sent with.
    pub asked: Value,
    /// The folder, the terminal's working directory for `runInTerminal` when it names none.
    pub root: PathBuf,
}

impl Launch {
    fn launched(&self) -> bool {
        self.configuration.get("request").and_then(Value::as_str) != Some("attach")
    }
}

/// Who asked the adapter something: a window (and its own number for it), or the session itself; and how many
/// times the program had stopped then (a step answered after the stop it led to does not mean running).
#[derive(Clone, Debug)]
struct Asked {
    client: Option<String>,
    their: i64,
    command: String,
    own: bool,
    stops: u64,
}

/// A session's state, as the relay keeps it.
#[derive(Debug, Default)]
pub struct Relay {
    seq: i64,
    asked: HashMap<i64, Asked>,
    output: VecDeque<Value>,
    output_bytes: usize,
    threads: BTreeMap<i64, Value>,
    named: HashSet<PathBuf>,
    capabilities: Option<Value>,
    stopped: Option<Value>,
    exit_code: Option<i64>,
    stops: u64,
    saw_exited: bool,
    saw_terminated: bool,
    stopping: bool,
    over: bool,
    error: Option<String>,
    state: &'static str,
}

/// What a message of the adapter's leads to.
#[derive(Debug, Default, PartialEq)]
pub struct Taken {
    /// For the windows (`dap_msg`), with the window it is for (none: all).
    pub out: Vec<(Option<String>, Value)>,
    /// The session's state changed to this.
    pub state: Option<&'static str>,
    /// A request of the adapter's the session answers: `runInTerminal`'s arguments, by its number.
    pub run: Option<(i64, Value)>,
    /// The answer to write to the adapter at once (not numbered yet).
    pub reply: Option<Value>,
    /// A response to one of the session's own requests (terminate, disconnect).
    pub own: Option<Value>,
}

fn failed(request_seq: i64, command: &str, why: &str) -> Value {
    json!({"seq": 0, "type": "response", "request_seq": request_seq, "command": command, "success": false, "message": why})
}

fn event(name: &str, body: Value) -> Value {
    json!({"seq": 0, "type": "event", "event": name, "body": body})
}

impl Relay {
    pub fn new() -> Relay {
        Relay { state: "starting", ..Relay::default() }
    }

    /// A window's message with the session's number for it, as the adapter takes it; `Err` is what the window is
    /// answered instead (the session has ended), or nothing (it is no request).
    pub fn window_said(&mut self, client: Option<&str>, mut m: Value, launch: &Launch) -> Result<Value, Option<Value>> {
        if m["type"] != "request" {
            return Err(None);
        }
        let their = m["seq"].as_i64().unwrap_or(0);
        let command = m["command"].as_str().unwrap_or("").to_string();
        if self.over {
            return Err(Some(failed(their, &command, "The debug session has ended.")));
        }
        match command.as_str() {
            // The given-up request, by the number the adapter knows it by; another window's is not this one's.
            "cancel" if m["arguments"]["requestId"].is_i64() => {
                let theirs = m["arguments"]["requestId"].as_i64();
                let ours = self
                    .asked
                    .iter()
                    .find(|(_, a)| a.client.as_deref() == client && Some(a.their) == theirs && !a.own)
                    .map(|(k, _)| *k);
                match ours {
                    Some(k) => m["arguments"]["requestId"] = json!(k),
                    None => {
                        if let Some(a) = m["arguments"].as_object_mut() {
                            a.remove("requestId");
                        }
                    }
                }
            }
            // What this client is said to do is what the driver does for it.
            "initialize" => {
                if !m["arguments"].is_object() {
                    m["arguments"] = json!({});
                }
                m["arguments"]["adapterID"] = json!(launch.kind);
                m["arguments"]["supportsRunInTerminalRequest"] = json!(true);
                m["arguments"]["supportsStartDebuggingRequest"] = json!(false);
                m["arguments"]["supportsArgsCanBeInterpretedByShell"] = json!(false);
            }
            _ => {}
        }
        let stops = self.stops;
        let seq = self.next();
        self.asked.insert(seq, Asked { client: client.map(String::from), their, command, own: false, stops });
        m["seq"] = json!(seq);
        Ok(m)
    }

    /// A request of the session's own (terminate, disconnect), numbered.
    pub fn own(&mut self, command: &str, arguments: Value) -> Option<Value> {
        if self.over {
            return None;
        }
        let stops = self.stops;
        let seq = self.next();
        self.asked.insert(seq, Asked { client: None, their: 0, command: command.into(), own: true, stops });
        Some(json!({"seq": seq, "type": "request", "command": command, "arguments": arguments}))
    }

    /// The next number of the session's, for a message about to be written.
    pub fn next(&mut self) -> i64 {
        self.seq += 1;
        self.seq
    }

    fn set_state(&mut self, state: &'static str, t: &mut Taken) {
        if self.state == state || self.state == "ended" {
            return;
        }
        self.state = state;
        t.state = Some(state);
    }

    /// A message of the adapter's, passed on.
    pub fn adapter_said(&mut self, mut m: Value) -> Taken {
        let mut t = Taken::default();
        match m["type"].as_str().unwrap_or("") {
            "response" => {
                let Some(asked) = self.asked.remove(&m["request_seq"].as_i64().unwrap_or(-1)) else { return t };
                let ok = m["success"] == true;
                if !SOURCELESS.contains(&asked.command.as_str()) {
                    self.name(&m["body"], 0);
                }
                if ok && asked.command == "initialize" {
                    self.capabilities = Some(if m["body"].is_object() { m["body"].clone() } else { json!({}) });
                }
                let command = asked.command.clone();
                if asked.own {
                    t.own = Some(m);
                } else {
                    m["request_seq"] = json!(asked.their);
                    t.out.push((asked.client.clone(), m));
                }
                if ok
                    && matches!(command.as_str(), "configurationDone" | "launch" | "attach")
                    && self.state == "starting"
                {
                    self.set_state("running", &mut t);
                } else if ok && RESUMES.contains(&command.as_str()) && asked.stops == self.stops {
                    self.stopped = None;
                    self.set_state("running", &mut t);
                }
            }
            "event" => {
                let body = m["body"].clone();
                self.name(&body, 0);
                let name = m["event"].as_str().unwrap_or("").to_string();
                if name == "progressStart" && body["requestId"].is_i64() {
                    // Tied to a request: the window that sent it is told its own number for it.
                    let asked = self.asked.get(&body["requestId"].as_i64().unwrap_or(-1)).cloned();
                    if let Some(o) = m["body"].as_object_mut() {
                        o.remove("requestId");
                    }
                    if let Some(a) = asked.filter(|a| !a.own) {
                        let mut theirs = m.clone();
                        theirs["body"]["requestId"] = json!(a.their);
                        t.out.push((a.client, theirs));
                        return t;
                    }
                }
                t.out.push((None, m.clone()));
                match name.as_str() {
                    "output" if body["category"] != "telemetry" => self.keep(m),
                    "stopped" => {
                        self.stops += 1;
                        self.stopped = Some(body);
                        self.set_state("stopped", &mut t);
                    }
                    "continued" => {
                        self.stopped = None;
                        self.set_state("running", &mut t);
                    }
                    "thread" => {
                        if let Some(id) = body["threadId"].as_i64() {
                            if body["reason"] == "exited" {
                                self.threads.remove(&id);
                            } else {
                                self.threads.insert(id, body);
                            }
                        }
                    }
                    "exited" => {
                        self.saw_exited = true;
                        self.exit_code = body["exitCode"].as_i64();
                    }
                    "terminated" => {
                        self.saw_terminated = true;
                        self.set_state("ended", &mut t);
                    }
                    _ => {}
                }
            }
            "request" => {
                let seq = m["seq"].as_i64().unwrap_or(0);
                let command = m["command"].as_str().unwrap_or("").to_string();
                if command == "runInTerminal" && !self.over {
                    t.run = Some((seq, m["arguments"].clone()));
                } else {
                    let why = match command.as_str() {
                        "startDebugging" => "Code Arena does not start child debug sessions yet.",
                        _ => "Code Arena does not answer this request.",
                    };
                    t.reply = Some(failed(seq, &command, why));
                }
            }
            _ => {}
        }
        t
    }

    /// The adapter ended (or was let go): what every window is told that it did not say, the windows' requests
    /// failed, and the session's state ended. `code` is the adapter's exit code, `said` its last words.
    pub fn end(&mut self, error: Option<String>, code: Option<i32>, said: &[String]) -> Taken {
        let mut t = Taken::default();
        if self.over {
            return t;
        }
        self.over = true;
        let mut asked: Vec<(i64, Asked)> = self.asked.drain().collect();
        asked.sort_by_key(|(k, _)| *k);
        for (_, a) in asked.into_iter().filter(|(_, a)| !a.own) {
            t.out.push((a.client, failed(a.their, &a.command, "The debug adapter ended.")));
        }
        if !self.saw_exited {
            t.out.push((None, event("exited", json!({"exitCode": -1}))));
        }
        if !self.saw_terminated {
            t.out.push((None, event("terminated", json!({}))));
        }
        let mut error = error;
        if error.is_none() && !self.stopping && (!self.saw_terminated || code.is_some_and(|c| c != 0)) {
            let how = match code {
                Some(c) => format!("The debug adapter ended (exit code {c})"),
                None => "The debug adapter ended".to_string(),
            };
            let how = if self.saw_terminated { how } else { format!("{how} before the session did") };
            error = Some(match said.is_empty() {
                true => format!("{how}."),
                false => format!("{how}:\n{}", said.join("\n")),
            });
        }
        let was = self.state;
        self.error = error;
        self.state = "ended";
        if was != "ended" || self.error.is_some() {
            t.state = Some("ended");
        }
        t
    }

    /// Whether the adapter named this file (a whole path) as a source.
    pub fn named(&self, path: &Path) -> bool {
        self.named.contains(path)
    }

    /// What a window that comes back is told: where the session is, and what it would have heard.
    pub fn snapshot(&self, id: &str, launch: &Launch) -> Value {
        json!({
            "id": id,
            "name": launch.name,
            "adapter": launch.adapter,
            "kind": launch.kind,
            "compound": launch.compound,
            "stop_all": launch.stop_all,
            "client": launch.client,
            "asked": launch.asked,
            "configuration": launch.configuration,
            "state": self.state,
            "error": self.error,
            "capabilities": self.capabilities,
            "stopped": self.stopped,
            "threads": self.threads.values().collect::<Vec<_>>(),
            "exit_code": self.exit_code,
            "output": self.output,
        })
    }

    fn keep(&mut self, output: Value) {
        let size = output.to_string().len();
        if size > OUTPUT_KEPT {
            return;
        }
        self.output.push_back(output);
        self.output_bytes += size;
        while self.output_bytes > OUTPUT_KEPT {
            let Some(first) = self.output.pop_front() else { break };
            self.output_bytes -= first.to_string().len();
        }
    }

    /// Keeps the source files a message names: each "source" object's path, and each of "sources".
    fn name(&mut self, v: &Value, depth: usize) {
        if depth > 32 || self.named.len() >= MOST_NAMED {
            return;
        }
        match v {
            Value::Object(o) => {
                for (k, x) in o {
                    if k == "source" {
                        self.source(&x["path"]);
                    } else if k == "sources" {
                        for s in x.as_array().into_iter().flatten() {
                            self.source(&s["path"]);
                        }
                    }
                    if x.is_object() || x.is_array() {
                        self.name(x, depth + 1);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.name(x, depth + 1)),
            _ => {}
        }
    }

    fn source(&mut self, path: &Value) {
        if let Some(p) = path.as_str().map(Path::new).filter(|p| p.is_absolute()) {
            self.named.insert(p.components().collect());
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// runInTerminal

/// The program a `runInTerminal` asks for, as a terminal runs it: its words, and its environment laid over the
/// terminal's (a null value takes a name away) through `env` on a system that has it.
pub fn terminal_command(args: &Value) -> Result<(PathBuf, Vec<String>), String> {
    let words: Vec<String> =
        args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    let Some((first, rest)) = words.split_first() else { return Err("runInTerminal named no program.".into()) };
    let env = args["env"].as_object().filter(|e| !e.is_empty());
    let Some(env) = env.filter(|_| cfg!(unix)) else { return Ok((PathBuf::from(first), rest.to_vec())) };
    let mut out = Vec::new();
    for (k, v) in env {
        if crate::ide_vars::NEVER.contains(&k.as_str()) || k.contains('=') || k.is_empty() {
            continue;
        }
        match v.as_str() {
            Some(v) => out.push(format!("{k}={v}")),
            None => {
                out.insert(0, k.clone());
                out.insert(0, "-u".into());
            }
        }
    }
    out.extend(words.iter().cloned());
    Ok((PathBuf::from("env"), out))
}

// ---------------------------------------------------------------------------------------------------------------
// The running sessions

/// A session: its adapter, its relay, its windows' channel.
pub struct Session {
    pub id: String,
    pub launch: Launch,
    relay: Mutex<Relay>,
    changed: Condvar,
    to_adapter: Mutex<Option<mpsc::Sender<Value>>>,
    child: Mutex<Option<Child>>,
    out: broadcast::Sender<String>,
}

impl Session {
    fn relay(&self) -> MutexGuard<'_, Relay> {
        self.relay.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, m: Value) {
        if let Some(tx) = self.to_adapter.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(m);
        }
    }

    fn said(&self, t: Taken) {
        for (client, msg) in t.out {
            send(&self.out, json!({"type": "dap_msg", "id": self.id, "client": client, "msg": msg}));
        }
        if let Some(state) = t.state {
            let error = self.relay().error.clone();
            send(
                &self.out,
                json!({"type": "debug_state", "id": self.id, "name": self.launch.name, "state": state, "error": error}),
            );
        }
        if t.own.is_some() || t.state.is_some() {
            self.changed.notify_all();
        }
    }

    /// A window's message for the adapter.
    pub fn window_said(&self, client: Option<&str>, m: Value) {
        let mut r = self.relay();
        match r.window_said(client, m, &self.launch) {
            // Numbered and queued under the relay's lock, so the adapter reads the numbers in order.
            Ok(m) => self.write(m),
            Err(Some(answer)) => {
                drop(r);
                self.said(Taken { out: vec![(client.map(String::from), answer)], ..Taken::default() });
            }
            Err(None) => {}
        }
    }

    /// The adapter's process, where it is one of ours and still runs (its number may be another's after that).
    pub fn pid(&self) -> Option<u32> {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        child.as_mut().and_then(|c| matches!(c.try_wait(), Ok(None)).then(|| c.id()))
    }

    /// The adapter's last words, where it ended before the session did.
    pub fn last_words(&self) -> Option<String> {
        self.relay().error.as_ref().and_then(|e| e.split_once(":\n")).map(|(_, said)| said.to_string())
    }

    pub fn over(&self) -> bool {
        self.relay().over
    }

    pub fn named(&self, path: &Path) -> bool {
        self.relay().named(path)
    }

    pub fn snapshot(&self) -> Value {
        self.relay().snapshot(&self.id, &self.launch)
    }

    fn own(&self, command: &str, arguments: Value) {
        let mut r = self.relay();
        if let Some(m) = r.own(command, arguments) {
            self.write(m);
        }
    }

    /// Waits until `done` holds of the relay, or the time is up.
    fn wait(&self, limit: Duration, done: impl Fn(&Relay) -> bool) {
        let until = Instant::now() + limit;
        let mut r = self.relay();
        while !done(&r) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            r = match self.changed.wait_timeout(r, left) {
                Ok((g, _)) => g,
                Err(e) => e.into_inner().0,
            };
        }
    }

    /// Ends the session: terminate (when the adapter has it), else disconnect with the program; whatever has not
    /// ended 3 s later is killed. A program attached to is let go, not ended (as VS Code's Disconnect does).
    pub fn stop(&self) {
        let launched = self.launch.launched();
        let terminate = {
            let mut r = self.relay();
            // Stopped once: a second stop (the person's, while the ended program's runs) waits for nothing.
            if r.over || r.stopping {
                return;
            }
            r.stopping = true;
            let can = r.capabilities.as_ref().is_some_and(|c| c["supportsTerminateRequest"] == true);
            launched && can && !r.saw_terminated
        };
        let start = Instant::now();
        if terminate {
            self.own("terminate", json!({}));
            self.wait(STOP_WAIT / 2, |r| r.saw_terminated || r.over);
        }
        if !self.over() {
            self.own("disconnect", json!({"terminateDebuggee": launched}));
            self.wait(STOP_WAIT.saturating_sub(start.elapsed()), |r| r.over);
        }
        self.kill();
        self.wait(KILL_WAIT, |r| r.over);
    }

    fn kill(&self) {
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            kill_group(c);
        }
        // The writer lets go of the adapter's input: one reached over TCP ends its reading so.
        self.to_adapter.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn run_in_terminal(&self, side: Option<&Side>, seq: i64, args: &Value) {
        let reply = match (terminal_command(args), side) {
            (Ok(_), None) => failed(seq, "runInTerminal", "There is no terminal here."),
            (Ok((program, words)), Some(side)) => {
                let cwd = args["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from);
                let cwd = cwd.unwrap_or_else(|| self.launch.root.clone());
                let title =
                    args["title"].as_str().map(String::from).unwrap_or_else(|| format!("Debug: {}", self.launch.name));
                side.term_start(&title, "debug", &program, &words, &cwd);
                json!({"seq": 0, "type": "response", "request_seq": seq, "command": "runInTerminal", "success": true, "body": {}})
            }
            (Err(e), _) => failed(seq, "runInTerminal", &e),
        };
        let mut r = self.relay();
        let mut reply = reply;
        reply["seq"] = json!(r.next());
        self.write(reply);
    }
}

#[cfg(unix)]
fn kill_group(c: &mut Child) {
    // The adapter was made the leader of its own group: the programs it started go with it. The system is asked itself,
    // never the `kill` program: not every one reads a group's number (`-1234`) as the group.
    if let Ok(group @ 2..) = i32::try_from(c.id()) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(group), nix::sys::signal::Signal::SIGKILL);
    }
    let _ = c.kill();
}

#[cfg(not(unix))]
fn kill_group(c: &mut Child) {
    let _ = c.kill();
}

/// The sessions of the driver, kept in `Shared::kept`.
#[derive(Default)]
pub struct Sessions {
    all: Mutex<Vec<Arc<Session>>>,
    next: AtomicU64,
}

impl Sessions {
    fn all(&self) -> MutexGuard<'_, Vec<Arc<Session>>> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn find(&self, id: &str) -> Option<Arc<Session>> {
        self.all().iter().find(|s| s.id == id).cloned()
    }

    pub fn list(&self) -> Vec<Arc<Session>> {
        self.all().clone()
    }

    pub fn running(&self) -> usize {
        self.all().iter().filter(|s| !s.over()).count()
    }

    /// Stops a session and forgets it; false when there is none.
    pub fn stop(&self, id: &str) -> bool {
        let s = {
            let mut all = self.all();
            let Some(at) = all.iter().position(|s| s.id == id) else { return false };
            all.remove(at)
        };
        s.stop();
        true
    }

    /// Stops every session, or every one of another folder than `keep`.
    pub fn stop_all(&self, keep: Option<&Path>) {
        let all: Vec<Arc<Session>> = {
            let mut all = self.all();
            let (gone, kept): (Vec<_>, Vec<_>) = all.drain(..).partition(|s| keep != Some(s.launch.root.as_path()));
            *all = kept;
            gone
        };
        let threads: Vec<_> = all.into_iter().map(|s| std::thread::spawn(move || s.stop())).collect();
        threads.into_iter().for_each(|t| drop(t.join()));
    }

    /// Starts a session over a connection made: its reader and writer threads, its id. `side`: the window's terminals,
    /// where there is a window.
    pub fn begin(
        &self,
        launch: Launch,
        conn: Conn,
        side: Option<Arc<Side>>,
        out: broadcast::Sender<String>,
    ) -> Result<Arc<Session>, String> {
        let (tx, rx) = mpsc::channel::<Value>();
        let session = {
            let mut all = self.all();
            if all.iter().filter(|s| !s.over()).count() >= MOST {
                drop(all);
                let mut conn = conn;
                if let Some(c) = conn.child.as_mut() {
                    kill_group(c);
                }
                return Err(too_many());
            }
            // Ended sessions are kept for a window to see how they ended, the newest few.
            let ended: Vec<String> = all.iter().filter(|s| s.over()).map(|s| s.id.clone()).collect();
            let drop_n = ended.len().saturating_sub(MOST - 1);
            all.retain(|s| !ended[..drop_n].contains(&s.id));
            let id = (self.next.fetch_add(1, Ordering::Relaxed) + 1).to_string();
            let s = Arc::new(Session {
                id,
                launch,
                relay: Mutex::new(Relay::new()),
                changed: Condvar::new(),
                to_adapter: Mutex::new(Some(tx)),
                child: Mutex::new(conn.child),
                out,
            });
            all.push(s.clone());
            s
        };
        let mut writer = conn.writer;
        std::thread::spawn(move || {
            for m in rx {
                if crate::ide_lsp::write_frame(&mut writer, &m.to_string()).is_err() {
                    break;
                }
            }
        });
        let said = Arc::new(Mutex::new(VecDeque::<String>::new()));
        // Whether all it said is read: at once where it says nothing that is kept.
        let all_said = Arc::new(AtomicBool::new(conn.stderr.is_none()));
        if let Some(err) = conn.stderr {
            let (said, all_said) = (said.clone(), all_said.clone());
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let mut s = said.lock().unwrap_or_else(|e| e.into_inner());
                    s.push_back(line);
                    while s.len() > SAID_LINES {
                        s.pop_front();
                    }
                }
                all_said.store(true, Ordering::SeqCst);
            });
        }
        let (s, reader) = (session.clone(), conn.reader);
        std::thread::spawn(move || read(&s, side.as_deref(), reader, &said, &all_said));
        Ok(session)
    }
}

pub fn too_many() -> String {
    format!("{MOST} debug sessions are running: stop one first.")
}

/// Reads the adapter until its output ends, then ends the session.
fn read(
    s: &Arc<Session>,
    side: Option<&Side>,
    reader: Box<dyn Read + Send>,
    said: &Mutex<VecDeque<String>>,
    all_said: &AtomicBool,
) {
    let mut r = BufReader::new(reader);
    let error = loop {
        match crate::ide_lsp::read_frame(&mut r, MOST_FROM_ADAPTER) {
            Ok(Some(m)) => {
                let t = s.relay().adapter_said(m);
                if let Some(reply) = &t.reply {
                    let mut reply = reply.clone();
                    let mut relay = s.relay();
                    reply["seq"] = json!(relay.next());
                    s.write(reply);
                }
                if let Some((seq, args)) = &t.run {
                    s.run_in_terminal(side, *seq, args);
                }
                // The program ended by itself: the adapter, which waits for its disconnect, is let go (as VS
                // Code does), off this thread, which reads its end.
                let terminated = t.state == Some("ended") && !s.relay().stopping;
                s.said(t);
                if terminated {
                    let s = s.clone();
                    std::thread::spawn(move || s.stop());
                }
            }
            Ok(None) => break None,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                break Some(format!("The debug adapter sent what is not the Debug Adapter Protocol: {e}"));
            }
            Err(_) => break None,
        }
    };
    // Its exit code and its last words, when it is ending.
    let mut code = None;
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        let mut c = s.child.lock().unwrap_or_else(|e| e.into_inner());
        match c.as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(status))) => {
                code = status.code();
                break;
            }
            Some(Ok(None)) => {}
            _ => break,
        }
        drop(c);
        std::thread::sleep(Duration::from_millis(20));
    }
    // Its last words are read beside this: waited for until all are read, which is when it and what it started have
    // ended. The time is for one that left a program running, which keeps them open.
    let words = || said.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect::<Vec<String>>();
    let until = Instant::now() + LAST_WORDS;
    while code == Some(1) && !all_said.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let t = s.relay().end(error, code, &words());
    s.said(t);
    s.kill();
    if let Some(c) = s.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = c.wait();
    }
    s.changed.notify_all();
}

// ---------------------------------------------------------------------------------------------------------------
// Reaching an adapter

/// An adapter reached: what reads it, what writes to it, its process (none for one reached at a port) and its
/// standard error.
pub struct Conn {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub child: Option<Child>,
    pub stderr: Option<std::process::ChildStderr>,
}

/// Connects to an adapter listening on 127.0.0.1, trying again until it answers or `limit` is up (or `alive`
/// says the program that was to listen ended).
pub fn connect(port: u16, limit: Duration, mut alive: impl FnMut() -> bool) -> io::Result<TcpStream> {
    let at = SocketAddr::from(([127, 0, 0, 1], port));
    let until = Instant::now() + limit;
    loop {
        match TcpStream::connect_timeout(&at, Duration::from_millis(500)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) if Instant::now() >= until || !alive() => {
                return Err(io::Error::new(e.kind(), format!("No debug adapter answered at 127.0.0.1:{port}: {e}")));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn tcp(stream: TcpStream, child: Option<Child>) -> io::Result<Conn> {
    let writer = stream.try_clone()?;
    let mut child = child;
    let stderr = child.as_mut().and_then(|c| c.stderr.take());
    Ok(Conn { reader: Box::new(stream), writer: Box::new(writer), child, stderr })
}

/// A port no program listens on now.
fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// Starts the adapter found (or reaches it at its port), in the folder, with the environment given and its
/// own.
pub fn open(found: &Found, root: &Path, env: &[(OsString, OsString)]) -> io::Result<Conn> {
    if let Some(port) = found.port {
        return tcp(connect(port, CONNECT_WAIT, || true)?, None);
    }
    let listens = found.listens();
    let port = if listens { free_port()? } else { 0 };
    let args: Vec<String> = found.args.iter().map(|a| a.replace(PORT, &port.to_string())).collect();
    let mut cmd = Command::new(&found.program);
    cmd.args(&args)
        .current_dir(root)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .envs(found.env.iter().map(|(k, v)| (k, v)))
        .stdin(if listens { Stdio::null() } else { Stdio::piped() })
        .stdout(if listens { Stdio::null() } else { Stdio::piped() })
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child =
        cmd.spawn().map_err(|e| io::Error::new(e.kind(), format!("{} did not start: {e}", found.program.display())))?;
    if listens {
        let stream = connect(port, CONNECT_WAIT, || matches!(child.try_wait(), Ok(None)));
        return match stream {
            Ok(s) => tcp(s, Some(child)),
            Err(e) => {
                kill_group(&mut child);
                let _ = child.wait();
                Err(e)
            }
        };
    }
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        kill_group(&mut child);
        return Err(io::Error::other("The debug adapter's input and output could not be had."));
    };
    let stderr = child.stderr.take();
    Ok(Conn { reader: Box::new(stdout), writer: Box::new(stdin), child: Some(child), stderr })
}

/// An adapter already listening at the port a configuration's `debugServer` names.
pub fn open_server(port: u16) -> io::Result<Conn> {
    tcp(connect(port, CONNECT_WAIT, || true)?, None)
}

#[cfg(test)]
mod tests;
