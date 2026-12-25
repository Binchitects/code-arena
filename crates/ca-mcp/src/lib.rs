//! MCP clients: streamable HTTP (Arena's tools, Core Intel's, a person's server at a URL) and stdio (a server run
//! as a child process). Each call has a deadline that the server's progress reports start again; past it the call
//! is given up and the server told, as it is when the call is dropped (the person stopped it).
//!
//! The protocol is the handshake one (`initialize`): Code Arena asks for [`LATEST`] and takes the server's answer
//! when it is one of [`SUPPORTED`]; a server that speaks only others (a stateless 2026 one among them) is refused,
//! its versions named. A server's own requests are answered: `ping`, and "method not found" for the rest.

mod challenge;
mod http;
mod media;
mod sse;
mod stdio;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_core::Secret;
use serde_json::{Value, json};
use tokio::sync::Notify;

pub use challenge::Challenge;
pub use media::{Media, decode_base64};
pub use stdio::{StdioSpec, kill_all};

/// Headers asked for at each request, whose values may change while the client lives (the scope a session's chat is
/// locked to on the web).
pub type LiveHeaders = std::sync::Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

/// Who holds the tokens of a server that takes a sign-in: asked at each request, and told of a 401.
#[async_trait::async_trait]
pub trait SignIn: Send + Sync {
    /// The token to send now, renewed first when it is about to end; none when nobody signed in.
    async fn token(&self) -> Option<Secret>;
    /// The server answered 401 to a request sent with `used` (none: with no token).
    async fn refused(&self, used: Option<&Secret>, challenge: Option<&Challenge>) -> Refusal;
}

/// What comes of a 401.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// Another token: the request is sent once more with it.
    Again(Secret),
    /// The person has to sign in.
    NeedsSignIn,
    /// The sign-in could not be renewed for now (its server is out of reach), in words: tried again later.
    Later(String),
    /// Not a matter of signing in: the server's refusal is said as it is.
    Other,
}

/// The newest revision Code Arena speaks: what it asks for.
pub const LATEST: &str = "2025-11-25";

/// Every revision Code Arena speaks, newest first: a server may answer with any of them.
pub const SUPPORTED: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Ten minutes without a word, unless the tool says it takes longer.
pub const DEADLINE: Duration = Duration::from_secs(600);

/// JSON-RPC's "method not found".
pub const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error(transparent)]
    Net(#[from] ca_net::NetError),
    #[error("{url} refused the credentials ({status}): {message}")]
    Refused { url: String, status: u16, message: String },
    /// The person has to sign in, `said` being the server's own words; `scope`: they did, and this needs more access.
    #[error("{url} needs sign-in{}", if scope.is_some() { " with more access" } else { "" })]
    NeedsSignIn { url: String, said: String, scope: Option<String> },
    #[error("{url} has no MCP endpoint (404)")]
    NotThere { url: String },
    #[error("{url} answered {status}{}", if message.is_empty() { String::new() } else { format!(": {message}") })]
    Status { url: String, status: u16, message: String },
    #[error("{url}: {message}")]
    Protocol { url: String, message: String },
    /// The server's JSON-RPC error, whole: its code and data as well as its words.
    #[error("{url}: {}", .error)]
    Rpc { url: String, error: Box<RpcError> },
    /// The server speaks no revision Code Arena does.
    #[error("{url} speaks MCP {theirs}; Code Arena speaks {}", SUPPORTED.join(", "))]
    Version { url: String, theirs: String },
    /// The server ended the session (a 404 to a request that named it): a new one begins with `initialize`.
    #[error("{url} ended the session")]
    SessionEnded { url: String },
    /// The session ended while a call ran: its answer is lost, and it is not sent again.
    #[error("{url} ended the session while the call ran: its answer is lost, and the call was not sent again")]
    SessionLost { url: String },
    /// The request reached the server, or may have, and its answer cannot come (the connection broke, the server's
    /// process ended): a call (`in_call`) is not sent again, as it may have done its work; what is not a call
    /// (`initialize`, `tools/list`) is said without speaking of one, as it is sent again on the next connection.
    #[error("{url}: {why} {}", if *in_call {
        "while the call ran: its answer is lost, and the call was not sent again"
    } else {
        "before it answered"
    })]
    Lost { url: String, why: String, in_call: bool },
    #[error("{0} could not start: {1}")]
    Spawn(String, String),
    #[error("{0} ended")]
    Ended(String),
    #[error("no answer for {0} s: the call was given up and the server told")]
    Timeout(u64),
    /// A stdio server quiet for a request's whole wait answered no ping either: it was ended, and the next request
    /// starts a new one. A call (`in_call`) is not sent again (it may have been taken, and may be what stuck it);
    /// what is not a call (`initialize`, `tools/list`) is said without speaking of one.
    #[error("{url} answered nothing for {secs} s, not even a ping, {}", if *in_call {
        "and was ended: the call was given up and not sent again; the next call starts the server again"
    } else {
        "and was ended"
    })]
    Stuck { url: String, secs: u64, in_call: bool },
}

impl McpError {
    /// The server went away (no connection, a connection lost under a call, a proxy's 502, 503 or 504, a child that
    /// ended): connect again before the next request.
    pub fn gone(&self) -> bool {
        matches!(self, McpError::Net(_) | McpError::Ended(_) | McpError::Lost { .. })
            || matches!(self, McpError::Status { status: 502..=504, .. })
    }

    /// The request never reached the server (no connection, a child already ended): it may be sent again. A proxy's
    /// 502, 503 or 504 may come after the server took it, and a connection lost under it may have been too.
    pub fn untaken(&self) -> bool {
        matches!(self, McpError::Net(_) | McpError::Ended(_))
    }
}

/// A JSON-RPC error as the server sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (error {})", self.message, self.code)?;
        if let Some(d) = self.data.as_ref().filter(|d| !d.is_null()) {
            let d = d.to_string();
            let cut: String = d.chars().take(300).collect();
            write!(f, "; data: {cut}{}", if cut.len() < d.len() { "…" } else { "" })?;
        }
        Ok(())
    }
}

impl RpcError {
    /// A JSON-RPC message's `error`, when it has one.
    pub(crate) fn of(msg: &Value) -> Option<RpcError> {
        let e = msg.get("error")?;
        Some(RpcError {
            code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: e.get("message").and_then(Value::as_str).unwrap_or("an error").to_string(),
            data: e.get("data").cloned(),
        })
    }
}

/// A tool as the server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// The server says it changes nothing (`annotations.readOnlyHint`).
    pub read_only: bool,
    /// How long it may take, when it says (`_meta`'s `arena/timeoutSeconds` or `timeoutSeconds`).
    pub timeout: Option<Duration>,
    /// Which of Arena's chat tools it is a function of (`_meta`'s `arena/tool`: web, python, core-intel…).
    pub arena_tool: Option<String>,
}

/// What a call gave: its text, and the pictures, sounds and files it returned.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CallResult {
    pub text: String,
    pub is_error: bool,
    pub media: Vec<Media>,
}

/// A progress report from the server while a call runs: so much done, of how much when it says, and its words.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub progress: f64,
    pub total: Option<f64>,
    pub message: String,
}

impl Report {
    /// The report in a few words: its own, else how far it is.
    pub fn text(&self) -> String {
        if !self.message.is_empty() {
            return self.message.clone();
        }
        match self.total {
            Some(t) if t > 0.0 => format!("{:.0}%", self.progress * 100.0 / t),
            _ => format!("{}", self.progress),
        }
    }
}

/// Where a call's progress reports go.
pub type Progress<'a> = &'a mut (dyn FnMut(&Report) + Send);

/// What the server says by itself, unasked, that the session acts on.
#[derive(Default)]
pub struct Hub {
    tools_changed: Mutex<Option<Arc<Notify>>>,
}

impl Hub {
    pub(crate) fn tools_changed(&self) {
        if let Some(n) = self.tools_changed.lock().ok().and_then(|g| g.clone()) {
            n.notify_one();
        }
    }
}

/// Sends a notification about a request without waiting (a dropped call's `notifications/cancelled`).
pub type Canceller = Arc<dyn Fn(u64, Value) + Send + Sync>;

/// One way of reaching a server.
#[async_trait::async_trait]
pub trait Transport: Send {
    /// Sends a request and waits for its answer (`result`), each progress report starting the wait again. `ids` is
    /// the session's next free id: a request the transport sends of its own while it waits (a ping) takes it and
    /// moves it on, so its id is as small as the client's own and never one of theirs.
    async fn request(
        &mut self,
        id: u64,
        message: &Value,
        idle: Duration,
        ids: &mut u64,
        progress: Progress<'_>,
    ) -> Result<Value, McpError>;
    async fn notify(&mut self, message: &Value) -> Result<(), McpError>;
    fn describe(&self) -> String;
    /// Who tells the server of a request given up, from wherever the request was dropped.
    fn canceller(&self) -> Canceller;
    /// Where what the server says unasked goes.
    fn hub(&self) -> Arc<Hub>;
    /// The revision agreed at `initialize` (none: the server did not say), for what is sent after it.
    fn negotiated(&mut self, _version: Option<&str>) {}
    /// Forgets the session and the revision, before a new `initialize`.
    fn restart(&mut self) {}
    /// Listens for what the server says unasked, when it has its own stream for it (HTTP's GET).
    fn listen(&mut self) {}
    /// Ends the session, when the server keeps one, or the server's process, when it is one.
    async fn close(&mut self) {}
    /// The server is known to be gone (a stdio server that ended): the next request fails at once, never reaching it.
    fn gone(&self) -> bool {
        false
    }
}

pub struct Client {
    transport: Box<dyn Transport>,
    next_id: u64,
    /// The server's instructions for the model, from `initialize`.
    pub instructions: Option<String>,
    pub server_name: Option<String>,
    /// The revision agreed with the server (none: it did not say which).
    pub protocol: Option<String>,
    /// What the server said it can do (`capabilities`).
    pub capabilities: Value,
}

impl Client {
    pub fn http(
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        ca: Option<&Path>,
    ) -> Result<Self, McpError> {
        Self::http_live(url, key, headers, None, ca)
    }

    /// [`http`](Self::http), with headers asked for at each request.
    pub fn http_live(
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<LiveHeaders>,
        ca: Option<&Path>,
    ) -> Result<Self, McpError> {
        Self::http_signed(url, key, headers, live, ca, None)
    }

    /// [`http_live`](Self::http_live), the token of each request asked of `sign_in`.
    pub fn http_signed(
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<LiveHeaders>,
        ca: Option<&Path>,
        sign_in: Option<Arc<dyn SignIn>>,
    ) -> Result<Self, McpError> {
        Ok(Self::over(Box::new(http::HttpTransport::new(url, key, headers, live, ca)?.signed(sign_in))))
    }

    /// [`http_live`](Self::http_live), its requests sent by a client of the caller's own (one that finds the server
    /// another way than the client all share).
    pub fn http_by(
        client: reqwest::Client,
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<LiveHeaders>,
    ) -> Self {
        Self::over(Box::new(http::HttpTransport::by(client, url, key, headers, live)))
    }

    pub async fn stdio(spec: StdioSpec) -> Result<Self, McpError> {
        Ok(Self::over(Box::new(stdio::StdioTransport::start(spec).await?)))
    }

    pub fn over(transport: Box<dyn Transport>) -> Self {
        Self { transport, next_id: 1, instructions: None, server_name: None, protocol: None, capabilities: Value::Null }
    }

    /// Wakes `n` whenever the server says its tools changed (`notifications/tools/list_changed`).
    pub fn on_tools_changed(&self, n: Arc<Notify>) {
        if let Ok(mut g) = self.transport.hub().tools_changed.lock() {
            *g = Some(n);
        }
    }

    /// The server said it tells when its tools change.
    pub fn tells_tool_changes(&self) -> bool {
        self.capabilities.pointer("/tools/listChanged").and_then(Value::as_bool) == Some(true)
    }

    async fn send(
        &mut self,
        method: &str,
        params: Value,
        idle: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut params = params;
        if let Value::Object(m) = &mut params {
            // A progress token on every request, so long calls can say how they go (with what `_meta` it has).
            let meta = m.entry("_meta").or_insert_with(|| json!({}));
            if let Value::Object(meta) = meta {
                meta.insert("progressToken".into(), json!(format!("p{id}")));
            }
        }
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        // A request dropped before its answer (the person stopped the call) is given up and the server told; never
        // `initialize`, which may not be.
        let guard = (method != "initialize").then(|| Cancel { tell: self.transport.canceller(), id, armed: true });
        let r = self.transport.request(id, &msg, idle, &mut self.next_id, progress).await;
        if let Some(mut g) = guard {
            g.armed = false;
        }
        // A request given up is told to the server without waiting (it may be the one not answering); never
        // `initialize`.
        if matches!(r, Err(McpError::Timeout(_))) && method != "initialize" {
            (self.transport.canceller())(id, cancelled(id, "no answer in time"));
        }
        r
    }

    /// A request; when the server ended the session, a new one is begun once and the request sent again.
    async fn request(
        &mut self,
        method: &str,
        params: Value,
        idle: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        match self.send(method, params.clone(), idle, progress).await {
            Err(McpError::SessionEnded { .. }) => {
                self.transport.restart();
                self.initialize().await?;
                self.send(method, params, idle, progress).await
            }
            // A new session for the next request; this one's answer stays lost.
            Err(e @ McpError::SessionLost { .. }) => {
                self.transport.restart();
                let _ = self.initialize().await;
                Err(e)
            }
            r => r,
        }
    }

    pub async fn initialize(&mut self) -> Result<(), McpError> {
        let mut asked = LATEST.to_string();
        let mut asked_again = false;
        let result = loop {
            let params = json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "code-arena", "version": ca_core::VERSION}});
            match self.send("initialize", params, Duration::from_secs(30), &mut |_| {}).await {
                Ok(r) => break r,
                // A server that names the versions it speaks: one of them asked for, once, or none in common said.
                Err(McpError::Rpc { url, error }) => {
                    let Some(theirs) = error.data.as_ref().and_then(|d| d.get("supported")).and_then(Value::as_array)
                    else {
                        return Err(McpError::Rpc { url, error });
                    };
                    let theirs: Vec<&str> = theirs.iter().filter_map(Value::as_str).collect();
                    match SUPPORTED.iter().find(|v| theirs.contains(v)) {
                        Some(v) if *v != asked && !asked_again => {
                            asked = v.to_string();
                            asked_again = true;
                        }
                        _ => return Err(McpError::Version { url, theirs: theirs.join(", ") }),
                    }
                }
                Err(e) => return Err(unanswered(e)),
            }
        };
        let protocol = result.get("protocolVersion").and_then(Value::as_str).map(str::to_string);
        if let Some(v) = &protocol
            && !SUPPORTED.contains(&v.as_str())
        {
            // A version Code Arena does not speak: the client disconnects, as the protocol says.
            self.transport.close().await;
            return Err(McpError::Version { url: self.describe(), theirs: v.clone() });
        }
        self.transport.negotiated(protocol.as_deref());
        self.protocol = protocol;
        self.capabilities = result.get("capabilities").cloned().unwrap_or(Value::Null);
        self.instructions = result.get("instructions").and_then(Value::as_str).map(str::to_string);
        self.server_name = result.pointer("/serverInfo/name").and_then(Value::as_str).map(str::to_string);
        self.transport.notify(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
        if self.tells_tool_changes() {
            self.transport.listen();
        }
        Ok(())
    }

    /// Every tool, page after page.
    pub async fn list_tools(&mut self) -> Result<Vec<ToolInfo>, McpError> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page =
                self.request("tools/list", params, Duration::from_secs(30), &mut |_| {}).await.map_err(unanswered)?;
            for t in page.get("tools").and_then(Value::as_array).into_iter().flatten() {
                let Some(name) = t.get("name").and_then(Value::as_str) else { continue };
                let meta = t.get("_meta");
                let timeout = meta
                    .and_then(|m| m.get("arena/timeoutSeconds").or_else(|| m.get("timeoutSeconds")))
                    .and_then(Value::as_u64)
                    .map(Duration::from_secs);
                tools.push(ToolInfo {
                    name: name.to_string(),
                    description: t.get("description").and_then(Value::as_str).unwrap_or_default().to_string(),
                    input_schema: t.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"})),
                    read_only: t.pointer("/annotations/readOnlyHint").and_then(Value::as_bool).unwrap_or(false),
                    timeout,
                    arena_tool: meta.and_then(|m| m.get("arena/tool")).and_then(Value::as_str).map(str::to_string),
                });
            }
            cursor = page.get("nextCursor").and_then(Value::as_str).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    /// Calls a tool. `idle`: how long it may stay quiet; a progress report starts it again.
    pub async fn call_tool(
        &mut self,
        name: &str,
        args: Value,
        idle: Duration,
        progress: Progress<'_>,
    ) -> Result<CallResult, McpError> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}), idle, progress).await?;
        Ok(media::read_result(&r))
    }

    /// A resource the result linked to (`resources/read`).
    pub async fn read_resource(&mut self, uri: &str) -> Result<Value, McpError> {
        self.request("resources/read", json!({"uri": uri}), Duration::from_secs(120), &mut |_| {}).await
    }

    /// Ends the session the server keeps, if it keeps one (HTTP's DELETE), or the server's process (stdio).
    pub async fn close(&mut self) {
        self.transport.close().await;
    }

    pub fn describe(&self) -> String {
        self.transport.describe()
    }

    /// The server is known to be gone (a stdio server that ended): the next request fails at once, never reaching
    /// it, and may be sent to a new one.
    pub fn gone(&self) -> bool {
        self.transport.gone()
    }
}

/// What lost the answer to a request that is not a call (`initialize`, `tools/list`), or ended a server stuck in one,
/// said as such: it is sent again by whoever connects again.
fn unanswered(e: McpError) -> McpError {
    match e {
        McpError::Lost { url, why, .. } => McpError::Lost { url, why, in_call: false },
        McpError::Stuck { url, secs, .. } => McpError::Stuck { url, secs, in_call: false },
        e => e,
    }
}

/// For a session's first look: an HTTP server with only the key.
pub type HttpMcp = Client;

impl Client {
    pub fn new(url: &str, key: Option<Secret>, ca: Option<&Path>) -> Result<Self, McpError> {
        Self::http(url, key, vec![], ca)
    }
}

/// A request in flight: told to the server as given up when it is dropped before its answer.
struct Cancel {
    tell: Canceller,
    id: u64,
    armed: bool,
}

impl Drop for Cancel {
    fn drop(&mut self) {
        if self.armed {
            (self.tell)(self.id, cancelled(self.id, "the person stopped the call"));
        }
    }
}

fn cancelled(id: u64, reason: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id, "reason": reason}})
}

/// A JSON-RPC message from a server.
pub(crate) enum Incoming {
    /// A progress report, with the token it names (none: it named none).
    Progress(Option<Value>, Report),
    /// The answer to a request of ours.
    Answer(u64, Result<Value, RpcError>),
    /// The server's own request: answered with [`reply`].
    Request(Value, String),
    ToolsChanged,
    Other,
}

pub(crate) fn classify(msg: &Value) -> Incoming {
    let method = msg.get("method").and_then(Value::as_str);
    if let Some(m) = method {
        // A request has an id; a notification none (and is never answered).
        if let Some(id) = msg.get("id").filter(|i| !i.is_null()) {
            return Incoming::Request(id.clone(), m.to_string());
        }
        return match m {
            "notifications/progress" => {
                let p = msg.get("params");
                let report = Report {
                    progress: p.and_then(|p| p.get("progress")).and_then(Value::as_f64).unwrap_or(0.0),
                    total: p.and_then(|p| p.get("total")).and_then(Value::as_f64),
                    message: p.and_then(|p| p.get("message")).and_then(Value::as_str).unwrap_or_default().to_string(),
                };
                Incoming::Progress(p.and_then(|p| p.get("progressToken")).cloned(), report)
            }
            "notifications/tools/list_changed" => Incoming::ToolsChanged,
            _ => Incoming::Other,
        };
    }
    if let Some(id) = msg.get("id").and_then(Value::as_u64)
        && (msg.get("result").is_some() || msg.get("error").is_some())
    {
        if let Some(e) = RpcError::of(msg) {
            return Incoming::Answer(id, Err(e));
        }
        return Incoming::Answer(id, Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
    }
    Incoming::Other
}

/// The answer to a server's own request: `ping` is answered empty; Code Arena offers nothing else (it says no
/// capabilities), so every other request is "method not found". None goes unanswered.
pub(crate) fn reply(id: &Value, method: &str) -> Value {
    if method == "ping" {
        json!({"jsonrpc": "2.0", "id": id, "result": {}})
    } else {
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": METHOD_NOT_FOUND, "message": format!("Method not found: {method}")}})
    }
}

/// A message or a batch of them (servers of 2025-03-26 may send batches), one by one.
pub(crate) fn each(v: Value) -> Vec<Value> {
    match v {
        Value::Array(a) => a,
        v => vec![v],
    }
}

/// The call a progress token is of: ours are `p<id>`.
pub(crate) fn token_id(token: &Value) -> Option<u64> {
    token.as_str()?.strip_prefix('p')?.parse().ok()
}

#[cfg(test)]
mod tests;
