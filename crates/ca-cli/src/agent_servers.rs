//! The language servers of a session with no window (the terminal's chat, `-p`, an editor over ACP): they say what is
//! wrong in a file the agent wrote, answer `code_nav` and work out `code_change`, as the window's do in the IDE.
//!
//! They are the servers `ide_lsp` knows, started as it starts them (its catalog and settings, its sandbox without the
//! network, none of the driver's keys), with this file in the window's place: it sends initialize and answers what a
//! server asks. A server is started at the first edit or question about a file of its language, and
//!
//! - only in a folder the person trusts (`/trust`, `code-arena trust`, or the window), as it runs the folder's code;
//! - only one that is installed: nothing is fetched;
//! - at most [`MOST`] at once, where one for data (JSON, CSS, HTML, YAML, shell) gives way to one for code;
//! - none with under [`LEAST_FREE`] of free memory, where that is known (Linux says it);
//! - none with `tools.languageServers` off, nor in benchmark mode unless that setting is given as auto.
//!
//! An edit never waits for a start: the parser checks it, and the next ones find the server there. A question about code
//! waits for one within the time it has. Every server is stopped with the session, and all at the end of the process
//! ([`kill_all`]); one left behind by a kill sees its input close and ends.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use ca_settings::schema;
use ca_tools::code_change::{Changer, Edits, Fix, No, Wrote};
use ca_tools::code_nav::{About, Found, Navigator, Problem, Said};
use ca_tools::diagnostics::{Answer, Change, Diagnostics};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, broadcast};

use crate::app::App;
use crate::ide_lsp::agent::Nav;
use crate::ide_lsp::catalog;
use crate::ide_lsp::diagnose::{Lsp, language};
use crate::ide_lsp::relay::{Servers, Setup};

/// The most servers of a session at once.
pub const MOST: usize = 2;

/// The free memory a server is started with at least: one of a big project takes a gigabyte or more.
pub const LEAST_FREE: u64 = 2 << 30;

/// How long a question about code waits for a server that is starting.
const START_WAIT: Duration = Duration::from_secs(4);

/// The id of the driver's initialize.
const INITIALIZE: &str = "arena/initialize";

/// The languages whose servers give way to one for code.
const DATA: &[&str] = &["json", "jsonc", "css", "scss", "less", "html", "yaml", "shellscript"];

/// What became of a language's server.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// It is being looked for, or was started and has not answered initialize.
    Starting,
    /// This server is up.
    Up(String),
    /// There is none, and why.
    None(String),
}

/// The session's servers.
pub struct Own {
    root: PathBuf,
    setup: Setup,
    servers: Arc<Servers>,
    lsp: Lsp,
    nav: Nav,
    out: broadcast::Sender<String>,
    /// How much memory is free, where this computer says it.
    free: fn() -> Option<u64>,
    wait: Duration,
    state: Mutex<HashMap<String, State>>,
    /// The server chosen for each language and the settings each is answered with.
    chosen: Mutex<HashMap<String, Chosen>>,
    news: Notify,
    /// A server that only the folder's trust kept from starting ([`Diagnostics::waits_for_trust`]).
    waits: Mutex<Option<String>>,
    me: Weak<Own>,
}

#[derive(Clone)]
struct Chosen {
    languages: Vec<String>,
    settings: Map<String, Value>,
}

/// Every session's servers, for the end of the process: those of a session that ended just now too, whose servers are
/// still being stopped.
static ALL: Mutex<Vec<Weak<Servers>>> = Mutex::new(Vec::new());

/// Every server of every session stopped, and ended when this returns (4 seconds at most).
pub fn kill_all() {
    let all: Vec<_> = ALL.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    let end = |s: Arc<Servers>| std::thread::spawn(move || s.stop_all_ended("Code Arena is closing."));
    let ends: Vec<_> = all.into_iter().filter_map(|w| w.upgrade()).map(end).collect();
    ends.into_iter().for_each(|t| drop(t.join()));
}

/// The memory free for a new program.
fn free_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.split_whitespace().next()?.parse::<u64>().ok().map(|kb| kb * 1024)
}

/// The session's tools given its servers. In the IDE each turn gives them the window's in their place, and none of these
/// is started.
pub fn attach(app: &App, ctx: &mut ca_tools::Context) {
    let off = app.settings.string(&schema::LANGUAGE_SERVERS).as_deref() == Some("off")
        || (crate::bench::on() && !app.settings.given(&schema::LANGUAGE_SERVERS));
    if off {
        return;
    }
    let (settings, paths, ws) = (Arc::new(app.settings.clone()), app.paths.clone(), ctx.workspace.clone());
    let setup = Setup {
        root: ws.root().to_path_buf(),
        data: app.paths.data.clone(),
        home: dirs::home_dir(),
        env: crate::ide_lsp::passed(),
        ask: Arc::new(move || crate::ide_lsp::asked_of(&settings, &paths, &ws)),
    };
    let own = Own::new(setup, free_memory);
    ctx.diagnostics = Some(own.clone());
    ctx.navigator = Some(own);
}

impl std::fmt::Debug for Own {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Own")
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        self.servers.stop_all("The session ended.", None);
    }
}

impl Own {
    pub fn new(setup: Setup, free: fn() -> Option<u64>) -> Arc<Own> {
        let servers = Arc::new(Servers::default());
        let own = Arc::new_cyclic(|me| Own {
            root: setup.root.clone(),
            lsp: Lsp::new(servers.clone(), setup.root.clone()),
            nav: Nav::new(servers.clone()),
            setup,
            servers,
            out: broadcast::channel(4096).0,
            free,
            wait: START_WAIT,
            state: Mutex::default(),
            chosen: Mutex::default(),
            news: Notify::new(),
            waits: Mutex::default(),
            me: me.clone(),
        });
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(&own.servers));
        own
    }

    fn states(&self) -> std::sync::MutexGuard<'_, HashMap<String, State>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn chosen(&self) -> std::sync::MutexGuard<'_, HashMap<String, Chosen>> {
        self.chosen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn say(&self, languages: &[String], state: State) {
        let mut all = self.states();
        for l in languages {
            all.insert(l.clone(), state.clone());
        }
        drop(all);
        self.news.notify_waiters();
    }

    fn full(&self, path: &Path) -> PathBuf {
        if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) }
    }

    /// The state of a language's server; asked for the first time, it is looked for and started on a thread of its own.
    fn wake(&self, lang: &str) -> State {
        let mut all = self.states();
        if let Some(s) = all.get(lang) {
            return s.clone();
        }
        all.insert(lang.to_string(), State::Starting);
        drop(all);
        let (me, lang) = (self.me.clone(), lang.to_string());
        std::thread::spawn(move || {
            let Some(own) = me.upgrade() else { return };
            if let Err(why) = own.start(&lang) {
                own.say(&[lang], State::None(why));
            }
        });
        State::Starting
    }

    /// Finds the server of a language and starts it. Blocking.
    fn start(&self, lang: &str) -> Result<(), String> {
        let asked = (self.setup.ask)();
        let none = || format!("no language server is installed for {lang} files");
        let entries = catalog::entries(&asked.setting);
        let mut serving = entries.iter().filter(|e| e.languages.iter().any(|l| l == lang)).peekable();
        if serving.peek().is_none() {
            return Err(none());
        }
        let look = catalog::Look { root: &self.setup.root, home: self.setup.home.as_deref(), env: &self.setup.env };
        let on = serving.filter(|e| !asked.off.contains(&e.id));
        let (id, languages, settings) = on
            .filter_map(|e| Some((e.id.clone(), e.languages.clone(), catalog::find(e, &look).ok()?.settings)))
            .next()
            .ok_or_else(none)?;
        if !asked.trusted {
            self.waits.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(id);
            return Err("the folder is not trusted, and a language server runs its code".into());
        }
        if (self.free)().is_some_and(|f| f < LEAST_FREE) {
            return Err(format!("{id} was not started: free memory is short"));
        }
        {
            let mut chosen = self.chosen();
            if chosen.contains_key(&id) {
                // Asked for by two of its languages at once: the one that is starting serves both.
                return Ok(());
            }
            if chosen.len() >= MOST {
                let data = |c: &Chosen| c.languages.iter().all(|l| DATA.contains(&l.as_str()));
                let least = chosen.iter().find(|(_, c)| data(c)).map(|(id, _)| id.clone());
                let Some(least) = least.filter(|_| !DATA.contains(&lang)) else {
                    let running: Vec<&str> = chosen.keys().map(String::as_str).collect();
                    return Err(format!("{id} was not started: {} run, the most at once", running.join(" and ")));
                };
                if let Some(c) = chosen.remove(&least) {
                    self.say(&c.languages, State::None(format!("{least} gave way to {id}")));
                }
                self.servers.stop(&least, None, &self.out);
            }
            chosen.insert(id.clone(), Chosen { languages: languages.clone(), settings });
        }
        // Taken back since it was looked at: `trust_changed` may not have seen this server yet.
        if !(self.setup.ask)().trusted {
            self.chosen().remove(&id);
            return Err("the folder is not trusted, and a language server runs its code".into());
        }
        self.say(&languages, State::Starting);
        let rx = self.out.subscribe();
        let (me, of) = (self.me.clone(), id.clone());
        std::thread::spawn(move || listen(me, rx, &of));
        self.launch(&id);
        if !self.chosen().contains_key(&id) && !(self.setup.ask)().trusted {
            // Taken back as it started, before there was a server to stop.
            self.servers.stop(&id, None, &self.out);
            let why = "the folder is not trusted, and a language server runs its code";
            self.say(&languages, State::None(why.into()));
        }
        Ok(())
    }

    fn launch(&self, id: &str) {
        self.servers.start(id, None, self.setup.clone(), &self.out);
        let params = json!({"capabilities": capabilities(), "clientInfo": {"name": "Code Arena"}});
        let init = json!({"jsonrpc": "2.0", "id": INITIALIZE, "method": "initialize", "params": params});
        self.servers.relay(id, None, init, &self.out);
    }

    /// What a server said: false once it is not to be heard any more.
    fn heard(&self, id: &str, v: &Value) -> bool {
        let Some(chosen) = self.chosen().get(id).cloned() else { return false };
        if v["type"] == "lsp_state" {
            // Refused at its start: it never ran.
            if v["state"] != "running"
                && v["kind"].is_string()
                && let Some(why) = v["error"].as_str()
            {
                self.gone(id, &chosen, why.trim_end_matches('.').to_string());
                return false;
            }
            return true;
        }
        let msg = &v["msg"];
        match msg["method"].as_str() {
            Some("codeArena/ended") => {
                let p = &msg["params"];
                if p["restart"] == true {
                    self.say(&chosen.languages, State::Starting);
                    self.launch(id);
                    return true;
                }
                let why = p["reason"].as_str().unwrap_or("it ended").trim_end_matches('.').to_string();
                self.gone(id, &chosen, format!("{id}: {why}"));
                false
            }
            Some(method) if !msg["id"].is_null() => {
                self.servers.relay(id, None, self.answer(method, msg, &chosen.settings), &self.out);
                true
            }
            Some(_) => true,
            None if msg["id"] == INITIALIZE => {
                let watch = self.servers.watches_named().into_iter().find(|(i, _)| i == id).map(|(_, w)| w);
                if let Some(w) = watch.filter(|_| msg.get("result").is_some()) {
                    // Before anything else is told: nothing uses the server until it is up.
                    w.notify("initialized", json!({}));
                    w.notify("workspace/didChangeConfiguration", json!({"settings": chosen.settings}));
                    self.say(&chosen.languages, State::Up(id.to_string()));
                } else {
                    self.servers.stop(id, None, &self.out);
                    self.gone(id, &chosen, format!("{id} refused to start"));
                    return false;
                }
                true
            }
            None => true,
        }
    }

    fn gone(&self, id: &str, chosen: &Chosen, why: String) {
        self.chosen().remove(id);
        self.say(&chosen.languages, State::None(why));
    }

    /// What a server asks of its window, answered where there is none.
    fn answer(&self, method: &str, msg: &Value, settings: &Map<String, Value>) -> Value {
        let params = &msg["params"];
        let result = match method {
            "workspace/configuration" => {
                let one = |i: &Value| section(settings, i["section"].as_str().unwrap_or(""));
                Value::Array(params["items"].as_array().into_iter().flatten().map(one).collect())
            }
            // `file:///` is the folder, in the form the relay takes a window's addresses in.
            "workspace/workspaceFolders" => json!([{"uri": "file:///", "name": "folder"}]),
            "workspace/applyEdit" => {
                json!({"applied": false, "failureReason": "Code Arena makes no edit of a server's own."})
            }
            "window/showDocument" => json!({"success": false}),
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest" => Value::Null,
            m if m.ends_with("/refresh") => Value::Null,
            m => {
                let why = format!("{m} is not known here");
                return json!({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": why}});
            }
        };
        json!({"jsonrpc": "2.0", "id": msg["id"], "result": result})
    }

    /// The server of a file up, waited for as long as a question may; or why there is none.
    async fn up(&self, file: &Path) -> Result<(), String> {
        let lang = language(file);
        let until = tokio::time::Instant::now() + self.wait;
        loop {
            let news = self.news.notified();
            tokio::pin!(news);
            news.as_mut().enable();
            match self.wake(&lang) {
                State::Up(_) => return Ok(()),
                State::None(why) => return Err(why),
                State::Starting => {
                    if tokio::time::timeout_at(until, news).await.is_err() {
                        return Err(format!("the language server for {lang} files is still starting"));
                    }
                }
            }
        }
    }
}

/// Hears what one server says until it ends for good, or the session does.
fn listen(own: Weak<Own>, mut rx: broadcast::Receiver<String>, id: &str) {
    loop {
        let text = match rx.blocking_recv() {
            Ok(t) => t,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(own) = own.upgrade() else { return };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        if v["server"] == id && !own.heard(id, &v) {
            return;
        }
    }
}

/// The part of a server's settings it asks for: `yaml.schemaStore`, or all of them.
fn section(settings: &Map<String, Value>, name: &str) -> Value {
    if name.is_empty() {
        return Value::Object(settings.clone());
    }
    let mut parts = name.split('.');
    let mut at = parts.next().and_then(|p| settings.get(p));
    for p in parts {
        at = at.and_then(|v| v.get(p));
    }
    at.cloned().unwrap_or(Value::Null)
}

/// What a server may use here: what the agent's questions, checks and changes need.
fn capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-16"]},
        "window": {"workDoneProgress": true},
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "didChangeConfiguration": {},
            "didChangeWatchedFiles": {"dynamicRegistration": false},
            "workspaceEdit": {"documentChanges": true, "resourceOperations": ["rename"]},
            "fileOperations": {"willRename": true}
        },
        "textDocument": {
            "synchronization": {"didSave": false},
            "publishDiagnostics": {"versionSupport": true, "relatedInformation": false},
            "definition": {"linkSupport": true},
            "references": {},
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "rename": {"prepareSupport": false},
            "codeAction": {
                "isPreferredSupport": true,
                "disabledSupport": true,
                "dataSupport": true,
                "resolveSupport": {"properties": ["edit"]},
                "codeActionLiteralSupport": {"codeActionKind": {"valueSet": ["quickfix"]}}
            }
        }
    })
}

#[async_trait::async_trait]
impl Diagnostics for Own {
    async fn after_write(&self, path: &Path) -> Option<String> {
        match self.wake(&language(&self.full(path))) {
            State::Up(_) => self.lsp.after_write(path).await,
            _ => None,
        }
    }

    async fn checked(&self, path: &Path, change: &Change<'_>) -> Answer {
        match self.wake(&language(&self.full(path))) {
            State::Up(_) => self.lsp.checked(path, change).await,
            // The parser has the word meanwhile: a start holds no edit up.
            _ => Answer::Silent,
        }
    }

    fn trusted(&self) -> bool {
        (self.setup.ask)().trusted
    }

    fn trust_changed(&self) {
        if !self.trusted() {
            // Taken from the list first, so that their end is not heard as a crash and they are not started again.
            let all: Vec<String> = self.chosen().drain().map(|(id, _)| id).collect();
            for id in all {
                self.servers.stop(&id, None, &self.out);
            }
        }
        // Every language is looked at anew when it is next asked about: a server that runs is found running.
        let running: Vec<String> = self.chosen().values().flat_map(|c| c.languages.clone()).collect();
        self.states().retain(|l, _| running.contains(l));
        self.news.notify_waiters();
    }

    fn waits_for_trust(&self) -> Option<String> {
        self.waits.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[async_trait::async_trait]
impl Navigator for Own {
    fn serves(&self, file: &Path) -> bool {
        !matches!(self.wake(&language(file)), State::None(_))
    }

    async fn symbol(
        &self,
        about: About,
        file: &Path,
        symbol: &str,
        near: Option<usize>,
    ) -> Result<Said<Found>, String> {
        self.up(file).await?;
        self.nav.symbol(about, file, symbol, near).await
    }

    async fn problems(&self, file: Option<&Path>) -> Result<Said<Vec<Problem>>, String> {
        if let Some(f) = file {
            self.up(f).await?;
        }
        self.nav.problems(file).await
    }

    fn changer(&self) -> Option<&dyn Changer> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl Changer for Own {
    async fn rename(&self, file: &Path, symbol: &str, near: Option<usize>, to: &str) -> Result<Said<Edits>, No> {
        self.up(file).await.map_err(No::Server)?;
        self.nav.rename(file, symbol, near, to).await
    }

    async fn rename_file(&self, from: &Path, to: &Path) -> Result<Said<Edits>, No> {
        self.up(from).await.map_err(No::Server)?;
        self.nav.rename_file(from, to).await
    }

    async fn fixes(&self, file: &Path, line: usize) -> Result<Said<Vec<Fix>>, No> {
        self.up(file).await.map_err(No::Server)?;
        self.nav.fixes(file, line).await
    }

    fn wrote(&self, files: &[(PathBuf, Wrote)]) {
        self.nav.wrote(files);
    }
}

/// The installed language servers, for `code-arena doctor`.
pub fn found(app: &App, root: &Path) -> String {
    let setting = app.settings.ide("languageServers", None);
    let env = crate::ide_lsp::passed();
    let home = dirs::home_dir();
    let look = catalog::Look { root, home: home.as_deref(), env: &env };
    let entries = catalog::entries(&setting);
    let here: Vec<&str> = entries.iter().filter(|e| catalog::find(e, &look).is_ok()).map(|e| e.id.as_str()).collect();
    let mode = app.settings.string(&schema::LANGUAGE_SERVERS).unwrap_or_else(|| "auto".into());
    let trusted = crate::ide_trust::trusted(&app.paths.data, root);
    let why = match (mode.as_str(), trusted) {
        ("off", _) => " (tools.languageServers is off: used in the window alone)",
        (_, false) => " (none starts here: the folder is not trusted; code-arena trust)",
        _ => "",
    };
    let said = if here.is_empty() { "none installed".to_string() } else { here.join(", ") };
    format!("servers   {said}{why}")
}

#[cfg(test)]
#[path = "agent_servers/tests.rs"]
mod tests;
