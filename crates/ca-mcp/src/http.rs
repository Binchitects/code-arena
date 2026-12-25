//! Streamable HTTP: each request a POST, its answer JSON or an event stream read as it comes (so progress reports
//! arrive while the call runs). A stream that closes or breaks before the answer is resumed by GET from its last
//! event, as often as the server asks, until it has said nothing for the call's deadline; a request the server may
//! have taken is never sent again by the transport. The server's own requests on a stream are answered by POST; its
//! session is kept, begun again when it ends, and ended (DELETE) when Code Arena is done with it. A server that says
//! it tells of its tools' changes is listened to on its GET stream, opened again when it ends or brings nothing for
//! minutes.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_core::Secret;
use futures_util::StreamExt;
use serde_json::Value;

use crate::sse::Events;
use crate::{
    Canceller, Challenge, Hub, Incoming, McpError, Progress, Refusal, RpcError, SignIn, Transport, classify, each,
    reply,
};

/// The least wait before a call's stream is opened again, whatever `retry` says: doubled each time a stream brings
/// nothing, up to [`MOST_LEAST_WAIT`], so a server that says `retry: 0` is not asked a hundred times a second.
const LEAST_WAIT: Duration = Duration::from_millis(10);
const MOST_LEAST_WAIT: Duration = Duration::from_secs(1);

/// How long the GET stream waits at most before it connects again after a failure.
const LISTEN_BACKOFF: Duration = Duration::from_secs(60);

/// How long the GET stream may bring nothing at all (not even a comment) before it is taken for a connection that
/// silently died and opened again from its last event: long, as a server may have nothing to say for hours, and
/// opening it again costs one request.
const LISTEN_IDLE: Duration = Duration::from_secs(300);

/// A transport error in words, with what caused it.
fn words(e: &reqwest::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut cur = std::error::Error::source(e);
    while let Some(s) = cur {
        let t = s.to_string();
        if !parts.iter().any(|p| p.contains(&t)) {
            parts.push(t);
        }
        cur = s.source();
    }
    parts.join(": ")
}

/// What sending a request gave, before it is read.
type Answer = Result<reqwest::Response, reqwest::Error>;

/// The first few KiB of an answer: enough for what a refusal says.
async fn start_of(mut res: reqwest::Response) -> String {
    let mut body = Vec::new();
    while body.len() < 4096
        && let Ok(Some(chunk)) = res.chunk().await
    {
        body.extend_from_slice(&chunk[..chunk.len().min(4096)]);
    }
    String::from_utf8_lossy(&body).into_owned()
}

/// What every request to the server is sent with.
struct Conn {
    url: String,
    key: Option<Secret>,
    headers: Vec<(String, Secret)>,
    live: Option<crate::LiveHeaders>,
    /// Who holds the tokens of the person's sign-in, for a server that takes one.
    sign_in: Option<Arc<dyn SignIn>>,
    /// The last of them sent: a server may repeat it in what it says of a refusal.
    sent: Mutex<Option<Secret>>,
    http: reqwest::Client,
    session: Mutex<Option<String>>,
    /// The revision agreed at `initialize`: `MCP-Protocol-Version` on every request after it.
    version: Mutex<Option<String>>,
    hub: Arc<Hub>,
}

impl Conn {
    fn session(&self) -> Option<String> {
        self.session.lock().ok().and_then(|s| s.clone())
    }

    fn set_session(&self, s: Option<String>) {
        if let Ok(mut g) = self.session.lock() {
            *g = s;
        }
    }

    fn with_headers(&self, mut r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(k) = &self.key {
            r = r.bearer_auth(k.expose());
        }
        for (name, value) in &self.headers {
            r = r.header(name.as_str(), value.expose());
        }
        // Those whose values may have changed since the last request: asked now.
        for (name, value) in self.live.as_ref().map(|l| l()).unwrap_or_default() {
            r = r.header(name, value);
        }
        if let Some(s) = self.session() {
            r = r.header("Mcp-Session-Id", s);
        }
        if let Some(v) = self.version.lock().ok().and_then(|v| v.clone()) {
            r = r.header("MCP-Protocol-Version", v);
        }
        r
    }

    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        self.with_headers(self.http.post(&self.url).header("Accept", "application/json, text/event-stream").json(body))
    }

    fn get(&self, last_event: Option<&str>) -> reqwest::RequestBuilder {
        let mut r = self.with_headers(self.http.get(&self.url).header("Accept", "text/event-stream"));
        if let Some(id) = last_event {
            r = r.header("Last-Event-ID", id);
        }
        r
    }

    /// Sends what `make` makes, with the token of the sign-in when there is one. A 401 is said to who holds the
    /// tokens, and the request sent once more when they have another: the server did nothing for the first. What
    /// signing in alone can mend is an error of its own.
    async fn send(&self, make: &(dyn Fn() -> reqwest::RequestBuilder + Send + Sync)) -> Result<Answer, McpError> {
        let Some(sign_in) = &self.sign_in else { return Ok(make().send().await) };
        let mut token = sign_in.token().await;
        let mut again = true;
        loop {
            if let Ok(mut s) = self.sent.lock() {
                s.clone_from(&token);
            }
            let r = match &token {
                Some(t) => make().bearer_auth(t.expose()),
                None => make(),
            };
            let res = match r.send().await {
                Ok(res) if matches!(res.status().as_u16(), 401 | 403) => res,
                other => return Ok(other),
            };
            let said = res.headers().get_all("www-authenticate").iter().filter_map(|v| v.to_str().ok());
            let challenge = Challenge::of(said);
            if res.status().as_u16() == 403 {
                let Some(c) = challenge.filter(|c| token.is_some() && c.wants_more()) else { return Ok(Ok(res)) };
                let scope = Some(c.scope.unwrap_or_default());
                return Err(McpError::NeedsSignIn { url: self.url.clone(), said: String::new(), scope });
            }
            let refusal = sign_in.refused(token.as_ref(), challenge.as_ref()).await;
            match refusal {
                Refusal::Again(t) if again => {
                    token = Some(t);
                    again = false;
                }
                Refusal::Again(_) | Refusal::NeedsSignIn => {
                    let text = tokio::time::timeout(Duration::from_secs(5), start_of(res)).await.unwrap_or_default();
                    return Err(match self.refusal(401, &text, false, None) {
                        McpError::Refused { url, message, .. } => {
                            McpError::NeedsSignIn { url, said: message, scope: None }
                        }
                        e => e,
                    });
                }
                // As a connection that failed: the server never took the request, and it is tried again.
                Refusal::Later(why) => return Err(McpError::Net(ca_net::NetError::Other(why))),
                Refusal::Other => return Ok(Ok(res)),
            }
        }
    }

    /// A message sent without waiting for what comes of it (a reply, a cancellation).
    fn send_later(self: &Arc<Self>, body: Value) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let me = self.clone();
        rt.spawn(async move {
            let _ = me.send(&|| me.post(&body).timeout(Duration::from_secs(30))).await;
        });
    }

    /// A server's message on a stream: progress said, its requests answered, its tools' changes told; the answer
    /// to `id`, when it is that.
    fn take(
        self: &Arc<Self>,
        msg: Value,
        id: Option<u64>,
        progress: &mut Progress<'_>,
    ) -> Option<Result<Value, McpError>> {
        match classify(&msg) {
            Incoming::Progress(_, r) => progress(&r),
            Incoming::Request(rid, method) => self.send_later(reply(&rid, &method)),
            Incoming::ToolsChanged => self.hub.tools_changed(),
            Incoming::Answer(got, answer) if Some(got) == id => {
                return Some(answer.map_err(|error| McpError::Rpc { url: self.url.clone(), error: Box::new(error) }));
            }
            _ => {}
        }
        None
    }

    /// An event's data: the answer to `id`, when it is that (what else it says is taken as [`take`](Self::take)
    /// does).
    fn answer_in(
        self: &Arc<Self>,
        data: &str,
        id: Option<u64>,
        progress: &mut Progress<'_>,
    ) -> Option<Result<Value, McpError>> {
        let v = serde_json::from_str::<Value>(data).ok()?;
        each(v).into_iter().find_map(|msg| self.take(msg, id, progress))
    }

    /// What a stream that ended in the middle of an event left, read on its own (not glued to the next stream's first
    /// event): the answer to `id`, when it is that. Read only when its data is whole, and its id is then taken, so
    /// the resumed stream does not bring it again (its progress said twice, a request of the server answered
    /// twice); else it is let go, for the resumed stream to bring whole.
    fn answer_in_cut(
        self: &Arc<Self>,
        events: &mut Events,
        id: Option<u64>,
        progress: &mut Progress<'_>,
    ) -> Option<Result<Value, McpError>> {
        let (data, event) = events.cut()?;
        let v = serde_json::from_str::<Value>(&data).ok()?;
        if event.is_some() {
            events.last_id = event;
        }
        each(v).into_iter().find_map(|msg| self.take(msg, id, progress))
    }

    /// A request that may have been taken, whose answer cannot come.
    fn lost(&self, why: String) -> McpError {
        McpError::Lost { url: self.url.clone(), why: format!("the connection was lost ({why})"), in_call: true }
    }

    fn refusal(&self, status: u16, text: &str, had_session: bool, retry_after: Option<&str>) -> McpError {
        // An error is shown and kept: the token it may repeat is not.
        let sent = self.sent.lock().ok().and_then(|s| s.clone()).filter(|s| !s.expose().is_empty());
        let text = &sent.map_or_else(|| text.to_string(), |s| text.replace(s.expose(), "…"));
        let body = serde_json::from_str::<Value>(text).ok();
        let rpc = body.as_ref().filter(|b| b.get("error").is_some_and(Value::is_object)).and_then(RpcError::of);
        match status {
            401 | 403 => {
                let message = body
                    .as_ref()
                    .and_then(|v| {
                        v.get("error").and_then(|e| {
                            e.as_str().map(str::to_string).or_else(|| e.get("message")?.as_str().map(str::to_string))
                        })
                    })
                    .unwrap_or_else(|| text.chars().take(200).collect());
                return McpError::Refused { url: self.url.clone(), status, message };
            }
            // The session it named is over: never named again (nor ended: it is).
            404 if had_session => {
                self.set_session(None);
                return McpError::SessionEnded { url: self.url.clone() };
            }
            _ => {}
        }
        if let Some(error) = rpc {
            return McpError::Rpc { url: self.url.clone(), error: Box::new(error) };
        }
        if status == 404 {
            return McpError::NotThere { url: self.url.clone() };
        }
        let mut message: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect();
        if let Some(r) = retry_after {
            message = if message.is_empty() {
                format!("try again after {r} s")
            } else {
                format!("{message} (try again after {r} s)")
            };
        }
        McpError::Status { url: self.url.clone(), status, message }
    }

    /// Ends the session, when there is one.
    async fn delete(&self) {
        if self.session().is_none() {
            return;
        }
        let end = || self.with_headers(self.http.delete(&self.url)).timeout(Duration::from_secs(5));
        let _ = tokio::time::timeout(Duration::from_secs(5), self.send(&end)).await;
        self.set_session(None);
    }
}

pub struct HttpTransport {
    conn: Arc<Conn>,
    listener: Option<tokio::task::JoinHandle<()>>,
    /// How long the GET stream may bring nothing before it is opened again ([`LISTEN_IDLE`]).
    listen_idle: Duration,
}

impl HttpTransport {
    pub fn new(
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<crate::LiveHeaders>,
        ca: Option<&Path>,
    ) -> Result<Self, McpError> {
        Ok(Self::by(ca_net::client(ca)?, url, key, headers, live))
    }

    /// The same, its requests sent by `http`.
    pub(crate) fn by(
        http: reqwest::Client,
        url: &str,
        key: Option<Secret>,
        headers: Vec<(String, Secret)>,
        live: Option<crate::LiveHeaders>,
    ) -> Self {
        let conn = Conn {
            url: url.to_string(),
            key,
            headers,
            live,
            sign_in: None,
            sent: Mutex::default(),
            http,
            session: Mutex::new(None),
            version: Mutex::new(None),
            hub: Arc::default(),
        };
        Self { conn: Arc::new(conn), listener: None, listen_idle: LISTEN_IDLE }
    }

    /// The same, the token of each request asked of `sign_in`.
    pub(crate) fn signed(mut self, sign_in: Option<Arc<dyn SignIn>>) -> Self {
        // Nobody else holds the connection yet.
        if let Some(c) = Arc::get_mut(&mut self.conn) {
            c.sign_in = sign_in;
        }
        self
    }

    /// The same, its GET stream opened again after `idle` with nothing on it.
    #[cfg(test)]
    pub(crate) fn listening_idle(mut self, idle: Duration) -> Self {
        self.listen_idle = idle;
        self
    }
}

impl Drop for HttpTransport {
    fn drop(&mut self) {
        if let Some(l) = self.listener.take() {
            l.abort();
        }
        // A session not ended yet is ended on the way out, where a runtime is there to do it.
        if self.conn.session().is_some()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let conn = self.conn.clone();
            rt.spawn(async move { conn.delete().await });
        }
    }
}

/// A response's status, its session and its wait, read before its body.
fn status_of(conn: &Conn, res: &reqwest::Response) -> (u16, Option<String>) {
    if let Some(s) = res.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
        conn.set_session(Some(s.to_string()));
    }
    let retry = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
    (res.status().as_u16(), retry)
}

#[async_trait::async_trait]
impl Transport for HttpTransport {
    async fn request(
        &mut self,
        id: u64,
        message: &Value,
        idle: Duration,
        _: &mut u64,
        mut progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let conn = self.conn.clone();
        let had_session = conn.session().is_some();
        let sent = tokio::time::timeout(idle, conn.send(&|| conn.post(message))).await;
        let res = match sent.map_err(|_| McpError::Timeout(idle.as_secs()))?? {
            // Not connected: the server never had it.
            Err(e) if e.is_connect() => return Err(McpError::Net(ca_net::explain(&e))),
            // Sent, at least in part, before it failed: the server may have taken it.
            Err(e) => return Err(conn.lost(words(&e))),
            Ok(r) => r,
        };
        let (status, retry_after) = status_of(&conn, &res);
        if !(200..300).contains(&status) {
            let text = res.text().await.unwrap_or_default();
            return Err(conn.refusal(status, &text, had_session, retry_after.as_deref()));
        }
        let labelled = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .contains("text/event-stream");
        let protocol = |m: &str| McpError::Protocol { url: conn.url.clone(), message: m.to_string() };
        let timeout = || McpError::Timeout(idle.as_secs());
        let mut stream = res.bytes_stream();
        let mut events = Events::default();
        let mut raw = Vec::new();
        // Whether it is an event stream: by its label, else by its first bytes.
        let mut streaming = labelled.then_some(true);
        // The server's last word on the call (a message on its stream, not a comment or a keep-alive): quiet for
        // `idle` since, across every stream of the call, the call is given up.
        let mut news = Instant::now();
        let mut least = LEAST_WAIT;
        loop {
            let left = idle.saturating_sub(news.elapsed());
            let chunk = match tokio::time::timeout(left, stream.next()).await.map_err(|_| timeout())? {
                Some(Ok(b)) => b,
                end => {
                    if streaming == Some(true)
                        && let Some(a) = conn.answer_in_cut(&mut events, Some(id), &mut progress)
                    {
                        return a;
                    }
                    // The stream closed or broke before the answer: an event stream with an id is resumed from its
                    // last event, after the wait it asked for. Any other's answer is lost (a JSON body cut short, a
                    // stream that cannot be resumed): the server may have done the work, so it is not sent again.
                    let Some(last) = events.last_id.clone().filter(|_| streaming == Some(true)) else {
                        match end {
                            Some(Err(e)) => return Err(conn.lost(words(&e))),
                            _ => break,
                        }
                    };
                    let wait = Duration::from_millis(events.retry.unwrap_or(1000)).max(least);
                    least = (least * 2).min(MOST_LEAST_WAIT);
                    let left = idle.saturating_sub(news.elapsed());
                    if wait >= left {
                        tokio::time::sleep(left).await;
                        return Err(timeout());
                    }
                    tokio::time::sleep(wait).await;
                    let left = idle.saturating_sub(news.elapsed());
                    let sent = tokio::time::timeout(left, conn.send(&|| conn.get(Some(&last)))).await;
                    let res = match sent.map_err(|_| timeout())? {
                        // The call was taken: whatever keeps its stream from being opened again loses its answer.
                        Err(e) => return Err(conn.lost(e.to_string())),
                        Ok(Err(e)) => return Err(conn.lost(words(&e))),
                        Ok(Ok(r)) => r,
                    };
                    let (status, retry_after) = status_of(&conn, &res);
                    if !(200..300).contains(&status) {
                        let text = res.text().await.unwrap_or_default();
                        let had = conn.session().is_some();
                        // The call was taken: a session that ended meanwhile, or a server gone, loses its answer,
                        // and the call is never sent again (it may have done its work).
                        return Err(match conn.refusal(status, &text, had, retry_after.as_deref()) {
                            McpError::SessionEnded { url } => McpError::SessionLost { url },
                            e if e.gone() => conn.lost(e.to_string()),
                            e => e,
                        });
                    }
                    stream = res.bytes_stream();
                    continue;
                }
            };
            let data = if streaming.is_none() {
                raw.extend_from_slice(&chunk);
                let start = String::from_utf8_lossy(&raw).trim_start().to_string();
                if start.is_empty() {
                    continue;
                }
                let is = start.starts_with(['{', '[']);
                streaming = Some(!is);
                if is {
                    continue;
                }
                let first = std::mem::take(&mut raw);
                events.push(&first)
            } else if streaming == Some(false) {
                raw.extend_from_slice(&chunk);
                continue;
            } else {
                events.push(&chunk)
            };
            if !data.is_empty() {
                news = Instant::now();
                least = LEAST_WAIT;
            }
            for data in data {
                if let Some(a) = conn.answer_in(&data, Some(id), &mut progress) {
                    return a;
                }
            }
        }
        // A JSON answer (what an event stream left as it ended was read above).
        for msg in serde_json::from_slice::<Value>(&raw).map(each).unwrap_or_default() {
            if let Some(a) = conn.take(msg, Some(id), &mut progress) {
                return a;
            }
        }
        Err(protocol("no answer to the request"))
    }

    async fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        let had_session = self.conn.session().is_some();
        let res = self
            .conn
            .send(&|| self.conn.post(message).timeout(Duration::from_secs(30)))
            .await?
            .map_err(|e| McpError::Net(ca_net::explain(&e)))?;
        let (status, retry_after) = status_of(&self.conn, &res);
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(self.conn.refusal(status, &res.text().await.unwrap_or_default(), had_session, retry_after.as_deref()))
        }
    }

    fn describe(&self) -> String {
        self.conn.url.clone()
    }

    fn canceller(&self) -> Canceller {
        let conn = self.conn.clone();
        Arc::new(move |_, msg| conn.send_later(msg))
    }

    fn hub(&self) -> Arc<Hub> {
        self.conn.hub.clone()
    }

    fn negotiated(&mut self, version: Option<&str>) {
        if let Ok(mut g) = self.conn.version.lock() {
            *g = version.map(str::to_string);
        }
    }

    fn restart(&mut self) {
        if let Some(l) = self.listener.take() {
            l.abort();
        }
        self.conn.set_session(None);
        self.negotiated(None);
    }

    fn listen(&mut self) {
        if self.listener.is_some() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        self.listener = Some(rt.spawn(listen(self.conn.clone(), self.listen_idle)));
    }

    async fn close(&mut self) {
        if let Some(l) = self.listener.take() {
            l.abort();
        }
        self.conn.delete().await;
    }
}

/// The server's GET stream: what it says unasked (its tools changed, a ping), until it has no such stream (405, or
/// another refusal that does not pass with time: said nowhere, as it is no fault) or Code Arena is done with it. A
/// stream that ends is opened again from its last event after the wait it asked for, and at least a second later,
/// more each time one ends soon with nothing in it; one that fails, or is refused for now (credentials that may pass,
/// busy, later), after a longer wait each time. A stream that brings nothing at all for `idle` (its connection may
/// have died silently, past what TCP's keep-alive finds, as behind a proxy) is let go and opened again at once from
/// its last event. Any other refusal (400, 404 for a session that ended, 405) ends listening: it does not pass with
/// time, and the next call that finds the session ended begins a new one, listened to again.
async fn listen(conn: Arc<Conn>, idle: Duration) {
    let mut events = Events::default();
    let mut backoff = Duration::from_secs(1);
    let mut least = Duration::from_secs(1);
    let mut nobody = |_: &crate::Report| {};
    let mut p: Progress<'_> = &mut nobody;
    loop {
        conn.answer_in_cut(&mut events, None, &mut p);
        let last = events.last_id.clone();
        let res = match conn.send(&|| conn.get(last.as_deref())).await {
            Ok(Ok(r)) => r,
            // A sign-in the person has yet to make is waited for as a server out of reach is.
            _ => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(LISTEN_BACKOFF);
                continue;
            }
        };
        let (status, _) = status_of(&conn, &res);
        let labelled = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .contains("text/event-stream");
        // Credentials refused for now (a key or a header that changes while the client lives), a timeout, a stream
        // not yet let go, too many requests: asked again later.
        let later = matches!(status, 401 | 403 | 408 | 409 | 429);
        if ((400..500).contains(&status) && !later) || ((200..300).contains(&status) && !labelled) {
            return;
        }
        if !(200..300).contains(&status) {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(LISTEN_BACKOFF);
            continue;
        }
        backoff = Duration::from_secs(1);
        let opened = Instant::now();
        let mut heard = false;
        let mut stream = res.bytes_stream();
        let quiet = loop {
            match tokio::time::timeout(idle, stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    for data in events.push(&chunk) {
                        heard = true;
                        conn.answer_in(&data, None, &mut p);
                    }
                }
                Ok(_) => break false,
                Err(_) => break true,
            }
        };
        least = if heard || opened.elapsed() >= Duration::from_secs(10) {
            Duration::from_secs(1)
        } else {
            (least * 2).min(LISTEN_BACKOFF)
        };
        // One the server ended is opened again after the wait it asked for; one let go as quiet, at once.
        if !quiet {
            tokio::time::sleep(Duration::from_millis(events.retry.unwrap_or(2000)).max(least)).await;
        }
    }
}
