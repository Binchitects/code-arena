//! The session's MCP servers: Arena's tools, Core Intel's, Context7's when `mcp.context7` is on, and the person's
//! own (`mcpServers`). They connect in the background; a session waits a few seconds for them, and one that answers
//! later joins when it does. A server that went away is connected again at the next call; a call is sent again on
//! the new connection only when it never reached the server, or changes nothing. A server that says its tools changed
//! is listed again: what it adds joins as a late server's tools do (after what the model was sent, never in its
//! place), the model is told what was added, taken away or changed, and a changed tool asks or not as it now says.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_agent::Joined;
use ca_core::Secret;
use ca_llm::ToolDef;
use ca_mcp::{Client, McpError, Report, StdioSpec, ToolInfo};
use ca_settings::env::{expand_with, named};
use ca_settings::schema;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use crate::app::App;

/// How to reach one server.
#[derive(Clone)]
pub enum Spec {
    Http {
        url: String,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<ca_mcp::LiveHeaders>,
        ca: Option<PathBuf>,
    },
    Stdio(StdioSpec),
}

/// Where a server stands, for `/mcp` and the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected {
        tools: usize,
        /// The MCP revision agreed with it (none: it did not say).
        protocol: Option<String>,
    },
    /// The Arena has no such endpoint: said once, quietly.
    Unavailable(String),
    Failed(String),
}

/// Finds a server's key where it is kept (the keyring) when it first connects; none connects without one.
pub type FindKey = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Secret>> + Send>> + Send + Sync>;

#[derive(Clone)]
pub struct Server {
    pub name: String,
    pub title: String,
    pub spec: Spec,
    /// Tools named `mcp__<name>__<tool>` (the person's own); Arena's and Core Intel's keep their names.
    pub prefixed: bool,
    pub trusted: bool,
    pub state: Arc<Mutex<State>>,
    /// When it is tried again by itself, while it is not connected and will be.
    pub next_try: Arc<Mutex<Option<std::time::SystemTime>>>,
    /// The Arena it is on: the start does not wait for it while that one is silent.
    on_arena: Option<ca_arena::ArenaClient>,
    /// Wakes its connecting to try again now (the IDE's Try again).
    pub wake: Arc<Notify>,
    /// Its tools that only read, whatever it says of them (a preset's own, by name): they never ask.
    reads: &'static [&'static str],
    /// Words added to each of its tools' descriptions, for the model (a preset's).
    hint: Option<&'static str>,
    /// Where its key is found when its spec has none (the keyring): looked for once.
    find_key: Option<FindKey>,
    found_key: Arc<tokio::sync::OnceCell<Option<Secret>>>,
    /// Woken when the server says its tools changed.
    changed: Arc<Notify>,
    /// Its tools as it lists them now, by their names on it: whether each asks, and how long it may stay quiet.
    listed: Arc<Mutex<HashMap<String, (Kind, Duration)>>>,
    conn: Arc<tokio::sync::Mutex<Option<Client>>>,
}

pub type Servers = Arc<Vec<Server>>;

/// What a server gave when it connected.
struct Opened {
    tools: Vec<ToolInfo>,
    instructions: Option<String>,
    protocol: Option<String>,
}

impl Server {
    fn new(name: &str, title: &str, spec: Spec, prefixed: bool, trusted: bool) -> Self {
        Server {
            name: name.into(),
            title: title.into(),
            spec,
            prefixed,
            trusted,
            state: Arc::new(Mutex::new(State::Connecting)),
            next_try: Arc::new(Mutex::new(None)),
            on_arena: None,
            wake: Arc::new(Notify::new()),
            reads: &[],
            hint: None,
            find_key: None,
            found_key: Arc::new(tokio::sync::OnceCell::new()),
            changed: Arc::new(Notify::new()),
            listed: Arc::default(),
            conn: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// Whether a tool it lists asks, and how long it may stay quiet: what the server says changes nothing never
    /// asks, nor a preset's tool known to read only; the rest ask as commands do (a trusted server's run without
    /// asking by a kept rule, and plan mode still refuses them).
    fn kind_of(&self, t: &ToolInfo) -> (Kind, Duration) {
        let kind = if t.read_only || self.reads.contains(&t.name.as_str()) { Kind::Read } else { Kind::Shell };
        (kind, t.timeout.unwrap_or(ca_mcp::DEADLINE))
    }

    /// Takes in its tools as it lists them now, all of them.
    fn listing(&self, tools: &[ToolInfo]) {
        let now = tools.iter().map(|t| (t.name.clone(), self.kind_of(t))).collect();
        if let Ok(mut m) = self.listed.lock() {
            *m = now;
        }
    }

    /// How a tool of it is called now; one it no longer lists asks.
    fn listed_as(&self, remote: &str) -> (Kind, Duration) {
        self.listed.lock().ok().and_then(|m| m.get(remote).copied()).unwrap_or((Kind::Shell, ca_mcp::DEADLINE))
    }

    fn set(&self, s: State) {
        if let Ok(mut g) = self.state.lock() {
            *g = s;
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or(State::Connecting)
    }

    /// When it is tried again by itself; none when it is not.
    pub fn next_try(&self) -> Option<std::time::SystemTime> {
        self.next_try.lock().ok().and_then(|t| *t)
    }

    fn set_next(&self, t: Option<std::time::SystemTime>) {
        if let Ok(mut g) = self.next_try.lock() {
            *g = t;
        }
    }

    /// Tries it again now, when it is not connected; true when it was waiting to.
    pub fn retry(&self) -> bool {
        if matches!(self.state(), State::Connected { .. } | State::Connecting) {
            return false;
        }
        self.wake.notify_one();
        true
    }

    /// Why it is not connected, without what may be secret in an address the error names.
    pub fn shown_error(&self, text: &str) -> String {
        match &self.spec {
            Spec::Http { url, .. } => plain_error(Some(url), text),
            Spec::Stdio(_) => plain_error(None, text),
        }
    }

    /// Where it is reached, for the faces: an address without what may be secret in it (its user, password and
    /// query), or the command alone (never its arguments or environment).
    pub fn shown_url(&self) -> String {
        match &self.spec {
            Spec::Http { url, .. } => plain_url(url),
            Spec::Stdio(s) => s.command.clone(),
        }
    }

    /// Connects and agrees the protocol: its key found first when it is kept elsewhere, its tools' changes heard.
    async fn connect(&self) -> Result<Client, McpError> {
        let mut c = match &self.spec {
            Spec::Http { url, key, headers, live, ca } => {
                let key = match (key, &self.find_key) {
                    (Some(k), _) => Some(k.clone()),
                    (None, Some(find)) => self.found_key.get_or_init(|| find()).await.clone(),
                    (None, None) => None,
                };
                Client::http_live(url, key, headers.clone(), live.clone(), ca.as_deref())?
            }
            Spec::Stdio(s) => Client::stdio(s.clone()).await?,
        };
        c.on_tools_changed(self.changed.clone());
        c.initialize().await?;
        Ok(c)
    }

    /// Connects (again) and lists the tools.
    async fn open(&self) -> Result<Opened, McpError> {
        let mut c = self.connect().await?;
        let tools = c.list_tools().await?;
        let opened = Opened { tools, instructions: c.instructions.clone(), protocol: c.protocol.clone() };
        *self.conn.lock().await = Some(c);
        Ok(opened)
    }

    /// A call; its progress reports to `progress`. When the server went away it is connected again for the next
    /// call, and this one is sent again once on the new connection when it never reached the server, or when it
    /// changes nothing (`read_only`): one the server may have taken (its answer lost on the way, a proxy's 502 or 504)
    /// may have done its work.
    async fn call(
        &self,
        tool: &str,
        args: Value,
        idle: Duration,
        read_only: bool,
        progress: ca_mcp::Progress<'_>,
    ) -> Result<ca_mcp::CallResult, McpError> {
        for attempt in 0..2 {
            let mut guard = self.conn.lock().await;
            if guard.is_none() {
                let c = self.connect().await?;
                // The revision agreed this time is the one shown.
                if let State::Connected { tools, .. } = self.state() {
                    self.set(State::Connected { tools, protocol: c.protocol.clone() });
                }
                *guard = Some(c);
            }
            let Some(c) = guard.as_mut() else { continue };
            match c.call_tool(tool, args.clone(), idle, &mut *progress).await {
                Err(e) if e.gone() => {
                    *guard = None;
                    if attempt > 0 || !(e.untaken() || read_only) {
                        return Err(e);
                    }
                }
                r => {
                    // A server that failed the call and is gone (stuck, and deaf to a ping) is let go now: the next
                    // call starts a new one.
                    if r.is_err() && c.gone() {
                        *guard = None;
                    }
                    return r;
                }
            }
        }
        Err(McpError::Ended(self.name.clone()))
    }
}

/// Ends the sessions the servers keep (HTTP's DELETE), each within `within`: when the IDE or the chat ends.
pub async fn close(servers: &Servers, within: Duration) {
    let mut all = tokio::task::JoinSet::new();
    for s in servers.iter() {
        let conn = s.conn.clone();
        all.spawn(async move {
            let mut g = conn.lock().await;
            if let Some(c) = g.as_mut() {
                c.close().await;
            }
            *g = None;
        });
    }
    // Those not done by then are let go (their sessions end when the server times them out).
    let _ = tokio::time::timeout(within, async { while all.join_next().await.is_some() {} }).await;
}

/// Context7's MCP server, as its docs give it for clients that reach it over HTTP.
pub const CONTEXT7_URL: &str = "https://mcp.context7.com/mcp";

/// Context7's tools that only look docs up: they never ask, whatever the server says. (`get-library-docs` is the
/// older name of `query-docs`.) Any other tool it lists asks as a command does.
const CONTEXT7_READS: &[&str] = &["resolve-library-id", "query-docs", "get-library-docs"];

/// What the model is told of Context7's tools, after their own descriptions.
const CONTEXT7_HINT: &str = "(Context7: use it for the current documentation and code examples of a library, framework, SDK or API, before writing or fixing code that uses it, and when unsure of an API: resolve-library-id first, then query-docs.)";

/// Where Context7's key is kept in the keyring: service `code-arena-mcp`, its `server` being `context7`.
const KEY_SERVICE: &str = "code-arena-mcp";

/// The key kept in the system's keyring for a server, looked up when it first connects (a few seconds at most).
fn keyring_key(server: &'static str) -> FindKey {
    Arc::new(move || {
        Box::pin(async move {
            let k = ca_tools::vm::login::Keyring::here()?;
            let r = ca_tools::vm::run::exec(&k.lookup_in(KEY_SERVICE, "server", server), Duration::from_secs(5)).await;
            let key = r.out.trim();
            (r.ok() && !key.is_empty()).then(|| Secret::new(key))
        })
    })
}

/// The Context7 preset at `url`: its key from the environment when given, else from `find_key` when it connects;
/// with none, no `Authorization` is sent at all (Context7 serves anyone, at a lower rate).
fn context7(url: &str, key: Option<Secret>, find_key: Option<FindKey>, ca: Option<PathBuf>) -> Server {
    let mut s = Server::new(
        "context7",
        "Context7",
        Spec::Http { url: url.into(), key, headers: vec![], live: None, ca },
        true,
        false,
    );
    s.reads = CONTEXT7_READS;
    s.hint = Some(CONTEXT7_HINT);
    s.find_key = find_key;
    s
}

/// The Context7 preset when `mcp.context7` is on, unless the person has their own server of that name (theirs is
/// used, or kept off when they turned it off: said in the note).
fn context7_preset(
    on: bool,
    own: &[(String, Value)],
    key: Option<&str>,
    find_key: Option<FindKey>,
    ca: Option<PathBuf>,
) -> (Option<Server>, Option<String>) {
    if !on {
        return (None, None);
    }
    if let Some((_, v)) = own.iter().find(|(n, _)| n == "context7") {
        let note = (v.get("disabled").and_then(Value::as_bool) == Some(true)).then(|| {
            "mcp.context7 is on, but your own MCP server \"context7\" is turned off and stands for it: neither runs."
                .to_string()
        });
        return (None, note);
    }
    let key = key.map(str::trim).filter(|k| !k.is_empty()).map(Secret::new);
    let find_key = if key.is_some() { None } else { find_key };
    (Some(context7(CONTEXT7_URL, key, find_key, ca)), None)
}

/// A person's own server as `mcpServers` gives it: how to reach it, and the variables it names that are not set. A
/// header naming one is not sent (a `Bearer ${TOKEN}` with no token sends no `Authorization`, not `Bearer `). `Err`
/// says why it is skipped.
fn own_spec(
    name: &str,
    v: &Value,
    var: &dyn Fn(&str) -> Option<String>,
    ca: Option<PathBuf>,
) -> Result<(Spec, Vec<String>), String> {
    let expand = |s: &str| expand_with(s, var);
    let mut missing = Vec::new();
    let spec = if let Some(url) = v.get("url").and_then(Value::as_str) {
        let headers = v
            .get("headers")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(k, h)| {
                let (text, m) = expand(h.as_str()?);
                if !m.is_empty() {
                    missing.extend(m);
                    return None;
                }
                Some((k.clone(), Secret::new(text)))
            })
            .collect();
        Spec::Http { url: expand(url).0, key: None, headers, live: None, ca }
    } else if let Some(cmd) = v.get("command").and_then(Value::as_str) {
        let args = v
            .get("args")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(|s| expand(s).0))
            .collect();
        let env = v
            .get("env")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(k, e)| match e.as_str() {
                Some(s) => {
                    let (text, m) = expand(s);
                    missing.extend(m);
                    (k.clone(), Some(text))
                }
                None => (k.clone(), None),
            })
            .collect();
        let cwd = v.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        Spec::Stdio(StdioSpec { name: name.to_string(), command: cmd.into(), args, env, cwd })
    } else {
        return Err(format!("The MCP server {name:?} has neither a command nor a url: it is skipped."));
    };
    Ok((spec, missing))
}

/// The servers this session has, from the connection and the settings.
pub fn configured(
    app: &App,
    reserved: &[String],
    chat_scope: Option<ca_sync::ChatScope>,
) -> (Vec<Server>, Vec<String>) {
    let mut out = Vec::new();
    let mut notes = Vec::new();
    let c = &app.connection;
    // The scope named to Arena and to Core Intel on every request: the one the session's chat in Arena is locked to (its
    // project's, or one its person chose on the web), else the project's setting.
    let setting =
        app.settings.string(&schema::CORE_INTEL_SCOPE).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let scope: ca_mcp::LiveHeaders = Arc::new(move || {
        let locked = chat_scope.as_ref().and_then(|s| s.read().ok()?.clone());
        locked.or_else(|| setting.clone()).map(|s| vec![("Core-Intel-Scope".to_string(), s)]).unwrap_or_default()
    });
    if c.signed_in()
        && app.settings.bool(&schema::ARENA_TOOLS)
        && let Some(url) = c.mcp_url()
    {
        let on_arena = app.arena().ok().filter(|a| url.starts_with(a.base()));
        let mut server = Server::new(
            "arena",
            "Arena's tools",
            Spec::Http {
                url,
                key: c.api_key.clone(),
                headers: Vec::new(),
                live: Some(scope.clone()),
                ca: c.ca.clone(),
            },
            false,
            false,
        );
        server.on_arena = on_arena;
        out.push(server);
    }
    if c.signed_in()
        && app.settings.bool(&schema::CORE_INTEL_TOOLS)
        && let Some(url) = c.core_intel_url()
    {
        out.push(Server::new(
            "core-intel",
            "Core Intel's tools",
            Spec::Http {
                url,
                key: c.api_key.clone(),
                headers: Vec::new(),
                live: Some(scope.clone()),
                ca: c.ca.clone(),
            },
            false,
            false,
        ));
    }
    let mut own: Vec<(String, Value)> = app
        .settings
        .value(&schema::MCP_SERVERS)
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let agents = app.agents();
    for p in crate::plugins::enabled(&app.paths.data, &app.settings.strings(&schema::PLUGINS), &agents) {
        own.extend(crate::plugins::servers(&p, &agents));
    }
    let var = |name: &str| named(name);
    for (name, v) in &own {
        let name = name.as_str();
        if v.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if reserved.iter().any(|r| r == name) || name == "arena" || name == "core-intel" {
            notes.push(format!("The MCP server {name:?} has a name Code Arena keeps for its own: give it another."));
            continue;
        }
        let trusted = v.get("trust").and_then(Value::as_bool) == Some(true);
        let (spec, missing) = match own_spec(name, v, &var, c.ca.clone()) {
            Ok(s) => s,
            Err(note) => {
                notes.push(note);
                continue;
            }
        };
        if !missing.is_empty() {
            notes.push(format!(
                "The MCP server {name:?} names variables that are not set: {} (a header that names one is not sent).",
                missing.join(", ")
            ));
        }
        out.push(Server::new(name, name, spec, true, trusted));
    }
    let (preset, note) = context7_preset(
        app.settings.bool(&schema::CONTEXT7),
        &own,
        app.settings.env().get("CONTEXT7_API_KEY"),
        Some(keyring_key("context7")),
        c.ca.clone(),
    );
    out.extend(preset);
    notes.extend(note);
    (out, notes)
}

/// One server's tool, as the agent calls it: whether it asks, and how long it may stay quiet, as the server lists it
/// now.
pub struct McpTool {
    server: Server,
    remote: String,
    def: ToolDef,
    media_dir: PathBuf,
    arena_tool: Option<String>,
}

/// How often a call's progress is shown at most: a chatty server costs the window no more than this.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

#[async_trait::async_trait]
impl Tool for McpTool {
    fn def(&self) -> ToolDef {
        self.def.clone()
    }
    fn kind(&self) -> Kind {
        self.server.listed_as(&self.remote).0
    }
    fn subject(&self, args: &Value) -> String {
        let s = args.to_string();
        if s.chars().count() > 200 { format!("{}…", s.chars().take(200).collect::<String>()) } else { s }
    }
    fn group(&self) -> String {
        self.server.name.clone()
    }
    fn arena_tool(&self) -> Option<String> {
        self.arena_tool.clone()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        // The server's progress reports, shown on the call (at most ten a second; the last one always).
        let shown = ctx.progress.clone().zip(ctx.call.clone());
        let mut last: Option<Instant> = None;
        let mut report = |r: &Report| {
            let Some((show, id)) = &shown else { return };
            let now = Instant::now();
            let done = r.total.is_some_and(|t| r.progress >= t);
            if !done && last.is_some_and(|l| now.duration_since(l) < PROGRESS_EVERY) {
                return;
            }
            last = Some(now);
            (show.0)(id, r.progress, r.total, &r.message);
        };
        // Dropped before its answer (the person stopped it), the call is told to the server as given up.
        let (kind, idle) = self.server.listed_as(&self.remote);
        match self.server.call(&self.remote, args, idle, kind == Kind::Read, &mut report).await {
            Err(McpError::Timeout(s)) => Output::error(format!(
                "{} did not answer for {s} s: the call was given up, and the server told.",
                self.server.title
            )),
            Err(e) => Output::error(format!("{}: {e}", self.server.title)),
            Ok(r) => {
                let mut text = r.text;
                for (i, m) in r.media.iter().enumerate() {
                    match save_media(&self.media_dir, &self.def.name, i, m) {
                        Ok(p) => text.push_str(&format!(
                            "\n(Saved {} as {}: tell the person where it is.)",
                            m.mime,
                            p.display()
                        )),
                        Err(e) => text.push_str(&format!("\n(A {} came back but could not be saved: {e})", m.mime)),
                    }
                }
                let mut o = if r.is_error { Output::error(text) } else { Output::ok(text) };
                if o.text.is_empty() {
                    o.text = "(no output)".into();
                }
                o
            }
        }
    }
}

/// What a tool returned, kept under `.code-arena/media/` (git-ignored), named after the tool and the time.
fn save_media(dir: &std::path::Path, tool: &str, n: usize, m: &ca_mcp::Media) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n")?;
    }
    let ext = match m.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "video/mp4" => "mp4",
        "application/pdf" => "pdf",
        _ => "bin",
    };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let suffix = if n > 0 { format!("-{}", n + 1) } else { String::new() };
    let safe: String =
        tool.chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let path = dir.join(format!("{safe}-{stamp}{suffix}.{ext}"));
    std::fs::write(&path, &m.bytes)?;
    Ok(path)
}

/// The lines that list tools not sent whole, for the model to load.
fn listed_lines(tools: &[Arc<dyn Tool>]) -> String {
    let mut s = String::new();
    for t in tools {
        let d = t.def();
        let first = d.description.lines().next().unwrap_or("").chars().take(120).collect::<String>();
        s.push_str(&format!("- {}: {first}\n", d.name));
    }
    s
}

/// Keeps a text whole and names it for `read_result`.
pub type KeepNote = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What a server's note may take in a small window, and where the whole of a shortened one is kept.
#[derive(Clone)]
pub struct Room {
    /// Characters, for each server.
    pub chars: usize,
    /// Where the whole note is kept.
    pub keep: KeepNote,
}

/// `full` where there is room for it (or no limit); else it is kept whole aside and the model reads it short: `head`,
/// the tools by their names only, and as much of the server's instructions as still fits.
fn within(
    full: String,
    room: Option<&Room>,
    head: &str,
    instructions: Option<&str>,
    listed: &[Arc<dyn Tool>],
) -> String {
    let Some(room) = room.filter(|r| full.chars().count() > r.chars) else { return full };
    let end = match (room.keep)(&full) {
        Some(h) => format!(" This is short for this window: read_result {{\"id\":\"{h}\"}} reads the whole note.)"),
        None => " This is short for this window.)".to_string(),
    };
    let left = room.chars.saturating_sub(head.chars().count() + end.chars().count());
    let mut names = String::new();
    for (i, t) in listed.iter().enumerate() {
        let name = t.def().name;
        let before = if i == 0 {
            " These of its tools are listed, not loaded: call load_tools with the names you need (or call one by name): "
        } else {
            ", "
        };
        // `load_tools` names the first of them too, so a list past the room is counted.
        if names.len() + before.len() + name.len() + COUNT_CHARS > left {
            names.push_str(&match i {
                0 => format!(" {} of its tools are listed, not loaded: load_tools loads them by name", listed.len()),
                _ => format!(", and {} more", listed.len() - i),
            });
            break;
        }
        names.push_str(before);
        names.push_str(&name);
    }
    if !names.is_empty() {
        names.push('.');
    }
    let mut s = head.to_string();
    let said = " Its instructions, cut: ";
    let left = left.saturating_sub(names.chars().count() + said.len());
    if let Some(i) = instructions.map(str::trim).filter(|i| !i.is_empty())
        && left >= LEAST_INSTRUCTIONS
    {
        s.push_str(said);
        s.push_str(&ca_agent::instructions::cut_at_boundary(i, left));
    }
    s.push_str(&names);
    s.push_str(&end);
    s
}

/// Room kept for the count of the names that did not fit, and the full stop.
const COUNT_CHARS: usize = 20;

/// Fewer characters of a server's instructions than this say nothing: they are left to the whole note.
const LEAST_INSTRUCTIONS: usize = 200;

/// The note that lists tools not sent whole.
fn deferred_note(server: &Server, tools: &[Arc<dyn Tool>], instructions: Option<&str>) -> String {
    let mut s = format!("(Code Arena: {} joined.", server.title);
    if let Some(i) = instructions.filter(|i| !i.trim().is_empty()) {
        s.push_str(&format!(" Its instructions: {}", i.trim()));
    }
    if !tools.is_empty() {
        s.push_str(" These of its tools are listed, not loaded: call load_tools with their names to use them (or call one by name).\n");
        s.push_str(&listed_lines(tools));
    }
    s.push(')');
    s
}

/// What every server's joining takes.
#[derive(Clone)]
struct Joining {
    tx: mpsc::UnboundedSender<Joined>,
    names: Arc<Mutex<Vec<String>>>,
    on_demand: usize,
    media_dir: PathBuf,
    room: Option<Room>,
}

impl Joining {
    /// A connected server's tools and note, its tools' names claimed now; its changes are watched from here on.
    fn join(&self, s: &Server, opened: Opened) -> Joined {
        let Opened { tools, instructions, .. } = opened;
        let made = make_tools(s, tools.clone(), &self.names, &self.media_dir);
        let chars: usize =
            made.iter().map(|(_, t)| t.def().description.len() + t.def().parameters.to_string().len()).sum();
        let deferring = self.on_demand > 0 && chars > self.on_demand;
        let made: Vec<Arc<dyn Tool>> = made.into_iter().map(|(_, t)| t).collect();
        let (sent, listed) = if deferring { (vec![], made) } else { (made, vec![]) };
        let note = (instructions.is_some() || !listed.is_empty()).then(|| {
            let full = deferred_note(s, &listed, instructions.as_deref());
            let head = format!("(Code Arena: {} joined.", s.title);
            within(full, self.room.as_ref(), &head, instructions.as_deref(), &listed)
        });
        watch_tools(s, tools, self.clone(), deferring);
        Joined { tools: sent, deferred: listed, note, changed: false }
    }
}

/// Returns when `arena` is found silent: never where there is none.
async fn silent(arena: Option<&ca_arena::ArenaClient>) {
    match arena {
        Some(a) => a.went_silent().await,
        None => std::future::pending().await,
    }
}

/// Connects every server in the background. Those that answer within `wait` are in the first list, in the order they
/// are configured, and claim their tools' names in that order (so that the request starts the same from run to run);
/// the rest join the agent through the channel when they connect, as do the tools a server adds later.
pub async fn start(
    servers: Servers,
    taken: Vec<String>,
    wait: Duration,
    on_demand: usize,
    media_dir: PathBuf,
    room: Option<Room>,
) -> (Vec<Joined>, mpsc::UnboundedReceiver<Joined>) {
    let (tx, rx) = mpsc::unbounded_channel();
    // Each server says once that its first try is over, connected or not: the wait ends when all have.
    let (settled_tx, mut settled) = mpsc::unbounded_channel::<()>();
    let joining = Joining { tx, names: Arc::new(Mutex::new(taken)), on_demand, media_dir, room };
    // Those that connect while they are waited for are held here until the wait is over; none after it.
    let held = Arc::new(Mutex::new(Some(Vec::<(usize, Server, Opened)>::new())));
    for (order, s) in servers.iter().enumerate() {
        let s = s.clone();
        let settled_tx = settled_tx.clone();
        let joining = joining.clone();
        let held = held.clone();
        tokio::spawn(async move {
            let mut delay = Duration::from_secs(5);
            let mut first_try = true;
            loop {
                let mut opening = std::pin::pin!(s.open());
                let opened = loop {
                    tokio::select! {
                        biased;
                        r = &mut opening => break r,
                        // It goes on connecting, to join when it does.
                        () = silent(s.on_arena.as_ref()), if first_try => {
                            first_try = false;
                            let _ = settled_tx.send(());
                        }
                    }
                };
                match opened {
                    Ok(opened) => {
                        s.set(State::Connected { tools: opened.tools.len(), protocol: opened.protocol.clone() });
                        if let Ok(mut held) = held.lock() {
                            match held.as_mut() {
                                Some(waiting) => waiting.push((order, s.clone(), opened)),
                                None => {
                                    let _ = joining.tx.send(joining.join(&s, opened));
                                }
                            }
                        }
                        if first_try {
                            let _ = settled_tx.send(());
                        }
                        return;
                    }
                    Err(e) => {
                        // A server that is not there, refused, or speaks no revision Code Arena does is tried again
                        // only when asked; the rest by themselves, each wait longer, and sooner when asked.
                        let by_itself = !matches!(
                            e,
                            McpError::NotThere { .. } | McpError::Refused { .. } | McpError::Version { .. }
                        );
                        s.set(match e {
                            McpError::NotThere { .. } => State::Unavailable(e.to_string()),
                            _ => State::Failed(e.to_string()),
                        });
                        if first_try {
                            first_try = false;
                            let _ = settled_tx.send(());
                        }
                        if by_itself {
                            s.set_next(Some(std::time::SystemTime::now() + delay));
                            tokio::select! {
                                _ = tokio::time::sleep(delay) => delay = (delay * 2).min(Duration::from_secs(300)),
                                _ = s.wake.notified() => {}
                            }
                        } else {
                            s.wake.notified().await;
                        }
                        s.set_next(None);
                        s.set(State::Connecting);
                    }
                }
            }
        });
    }
    drop(settled_tx);
    let mut left = servers.len();
    let deadline = tokio::time::Instant::now() + wait;
    while left > 0 {
        tokio::select! {
            Some(()) = settled.recv() => left -= 1,
            _ = tokio::time::sleep_until(deadline) => break,
        }
    }
    // What connected meanwhile is the first list; the rest joins later. The lock is kept while these claim their
    // names, so that one connecting just now claims after them.
    let mut first = Vec::new();
    if let Ok(mut held) = held.lock() {
        let mut waiting = held.take().unwrap_or_default();
        waiting.sort_by_key(|(order, ..)| *order);
        first.extend(waiting.into_iter().map(|(_, s, opened)| joining.join(&s, opened)));
    }
    (first, rx)
}

/// How a server's tools changed between two listings, by their names on the server.
#[derive(Debug, Default, PartialEq)]
struct Change {
    added: Vec<String>,
    removed: Vec<String>,
    changed: Vec<String>,
}

impl Change {
    fn of(was: &[ToolInfo], now: &[ToolInfo]) -> Change {
        let before: HashMap<&str, &ToolInfo> = was.iter().map(|t| (t.name.as_str(), t)).collect();
        let after: HashMap<&str, &ToolInfo> = now.iter().map(|t| (t.name.as_str(), t)).collect();
        Change {
            added: now.iter().filter(|t| !before.contains_key(t.name.as_str())).map(|t| t.name.clone()).collect(),
            removed: was.iter().filter(|t| !after.contains_key(t.name.as_str())).map(|t| t.name.clone()).collect(),
            changed: now
                .iter()
                .filter(|t| before.get(t.name.as_str()).is_some_and(|b| *b != *t))
                .map(|t| t.name.clone())
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// The name the model calls a server's tool by.
fn called(s: &Server, remote: &str) -> String {
    if s.prefixed { format!("mcp__{}__{remote}", s.name) } else { remote.to_string() }
}

/// What the model is told when a server's tools changed: what it added (sent from the next request on, or listed to
/// load), what it took away (still listed to the model, but a call fails) and what it changed (as it says it now).
fn change_note(s: &Server, change: &Change, now: &[ToolInfo], listed: &[Arc<dyn Tool>]) -> String {
    let names = |v: &[String]| v.iter().map(|n| called(s, n)).collect::<Vec<_>>().join(", ");
    let mut n = format!("(Code Arena: {}'s tools changed.", s.title);
    if !change.added.is_empty() {
        n.push_str(&format!(" New: {}.", names(&change.added)));
    }
    if !change.removed.is_empty() {
        n.push_str(&format!(" Taken away (a call to one fails now): {}.", names(&change.removed)));
    }
    for name in &change.changed {
        let Some(t) = now.iter().find(|t| &t.name == name) else { continue };
        let about: String = t.description.chars().take(300).collect();
        let args: String = t.input_schema.to_string().chars().take(600).collect();
        n.push_str(&format!(" Changed: {}, now \"{about}\", taking {args}.", called(s, name)));
    }
    if !listed.is_empty() {
        n.push_str(" The new ones are listed, not loaded: call load_tools with their names to use them.\n");
        n.push_str(&listed_lines(listed));
    }
    n.push(')');
    n
}

/// The start of a change's note where it is cut short: the tools taken away or changed are still named (the new
/// ones follow as those listed), in at most `most` characters each, the rest counted.
fn change_head(s: &Server, change: &Change, most: usize) -> String {
    let mut head = format!("(Code Arena: {}'s tools changed.", s.title);
    let told = [(" Taken away (a call to one fails now): ", &change.removed), (" Changed: ", &change.changed)];
    for (what, names) in told {
        let mut said = String::new();
        for (i, n) in names.iter().enumerate() {
            let n = called(s, n);
            if said.len() + n.len() > most {
                said.push_str(&format!("{}{} more", if i == 0 { "" } else { ", and " }, names.len() - i));
                break;
            }
            said.push_str(if i == 0 { "" } else { ", " });
            said.push_str(&n);
        }
        if !said.is_empty() {
            head.push_str(&format!("{what}{said}."));
        }
    }
    head
}

/// Lists a server's tools again whenever it says they changed, while its connection is kept (the session's): the
/// tools it adds join, and the model is told of the change. Nothing it was sent is rewritten.
fn watch_tools(s: &Server, known: Vec<ToolInfo>, joining: Joining, deferring: bool) {
    let Joining { tx, names, media_dir, room, .. } = joining;
    // The connection is not kept alive by the watching: a session that ends lets it go.
    let conn = Arc::downgrade(&s.conn);
    let mut template = s.clone();
    template.conn = Arc::new(tokio::sync::Mutex::new(None));
    let changed = s.changed.clone();
    tokio::spawn(async move {
        let mut known = known;
        loop {
            tokio::select! {
                _ = changed.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(60)) => {
                    if conn.strong_count() == 0 {
                        return;
                    }
                    continue;
                }
            }
            let Some(strong) = conn.upgrade() else { return };
            let listed = match strong.lock().await.as_mut() {
                Some(c) => c.list_tools().await,
                None => continue,
            };
            let Ok(now) = listed else { continue };
            let mut s = template.clone();
            s.conn = strong;
            if let State::Connected { protocol, .. } = s.state() {
                s.set(State::Connected { tools: now.len(), protocol });
            }
            let change = Change::of(&known, &now);
            if change.is_empty() {
                continue;
            }
            // A tool that changed asks or not as it says now; one taken away asks.
            s.listing(&now);
            let added: Vec<ToolInfo> = now.iter().filter(|t| change.added.contains(&t.name)).cloned().collect();
            let made: Vec<Arc<dyn Tool>> =
                make_tools(&s, added, &names, &media_dir).into_iter().map(|(_, t)| t).collect();
            let (tools, deferred) = if deferring { (vec![], made) } else { (made, vec![]) };
            let head = change_head(&s, &change, room.as_ref().map_or(0, |r| r.chars / 4));
            let note = within(change_note(&s, &change, &now, &deferred), room.as_ref(), &head, None, &deferred);
            if tx.send(Joined { tools, deferred, note: Some(note), changed: true }).is_err() {
                return;
            }
            known = now;
        }
    });
}

/// The server's tools as the agent calls them, each with its name on the server.
fn make_tools(
    s: &Server,
    tools: Vec<ToolInfo>,
    names: &Arc<Mutex<Vec<String>>>,
    media_dir: &std::path::Path,
) -> Vec<(String, Arc<dyn Tool>)> {
    let mut out: Vec<(String, Arc<dyn Tool>)> = Vec::new();
    let Ok(mut taken) = names.lock() else { return out };
    for t in tools {
        let name = if s.prefixed {
            called(s, &t.name)
        } else if taken.contains(&t.name) {
            // Core Intel's own copy of a tool Arena serves is left out: no tool comes twice.
            if s.name == "core-intel" {
                continue;
            }
            format!("arena_{}", t.name)
        } else {
            t.name.clone()
        };
        if taken.contains(&name) {
            continue;
        }
        taken.push(name.clone());
        if let Ok(mut m) = s.listed.lock() {
            m.insert(t.name.clone(), s.kind_of(&t));
        }
        // Only Arena's own server says which of its chat tools a function is of.
        let arena_tool = if s.name == "arena" { t.arena_tool.clone() } else { None };
        let description = match s.hint {
            Some(h) if t.description.trim().is_empty() => h.to_string(),
            Some(h) => format!("{}\n\n{h}", t.description.trim_end()),
            None => t.description,
        };
        out.push((
            t.name.clone(),
            Arc::new(McpTool {
                arena_tool,
                server: s.clone(),
                remote: t.name,
                def: ToolDef { name, description, parameters: t.input_schema },
                media_dir: media_dir.to_path_buf(),
            }),
        ));
    }
    out
}

/// `/mcp`: each server, connected or not and why, and the MCP revision it speaks.
pub fn describe(servers: &Servers) -> Vec<String> {
    servers
        .iter()
        .map(|s| {
            let state = match s.state() {
                State::Connecting => "connecting".to_string(),
                State::Connected { tools, protocol: Some(p) } => format!("connected, {tools} tools, MCP {p}"),
                State::Connected { tools, protocol: None } => format!("connected, {tools} tools"),
                State::Unavailable(w) => format!("not available here ({w})"),
                State::Failed(w) => {
                    match s.next_try().and_then(|t| t.duration_since(std::time::SystemTime::now()).ok()) {
                        Some(d) => format!("not connected: {w} (trying again in {} s)", d.as_secs() + 1),
                        None => format!("not connected: {w}"),
                    }
                }
            };
            format!("{:<14} {state}", s.title)
        })
        .collect()
}

/// What a server's error says, without what may be secret in an address it names (the user, password and query):
/// its own address shown plain, and any other written as one.
pub fn plain_error(url: Option<&str>, text: &str) -> String {
    let text = match url {
        Some(u) if !u.is_empty() => text.replace(u, &plain_url(u)),
        _ => text.to_string(),
    };
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.contains("://") {
            out.push_str(&plain_url(word));
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() || matches!(c, '(' | ')' | '"' | '\'' | '<' | '>' | ',') {
            flush(&mut word, &mut out);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// An address without its user, password, query and fragment: what the faces may show of it.
pub fn plain_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or("");
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, String::new()));
            let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
            format!("{scheme}://{host}{path}")
        }
        None => url.to_string(),
    }
}

#[cfg(test)]
mod plain_tests {
    use super::plain_url;

    #[test]
    fn an_address_is_shown_without_its_user_or_query() {
        assert_eq!(plain_url("https://me:pw@host.test:8080/mcp?token=x#a"), "https://host.test:8080/mcp");
        assert_eq!(plain_url("http://host.test"), "http://host.test");
        assert_eq!(plain_url("https://host.test/a@b/c"), "https://host.test/a@b/c");
    }

    #[test]
    fn an_error_names_addresses_without_their_secrets() {
        let url = "https://me:pw@host.test/mcp?token=fake";
        assert_eq!(super::plain_error(Some(url), &format!("{url} answered 500")), "https://host.test/mcp answered 500");
        assert_eq!(
            super::plain_error(None, "error sending request for url (http://u:p@h.test/x?k=fake): refused"),
            "error sending request for url (http://h.test/x): refused"
        );
        assert_eq!(super::plain_error(None, "demo could not start: not found"), "demo could not start: not found");
    }
}

#[cfg(test)]
mod tests;
