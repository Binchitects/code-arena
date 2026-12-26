//! A stand-in Arena over TLS: its sign-in, the person's keys, the chats of `/api/code-arena` and the gateway, by the
//! rules and with the words of the server (`CodeArenaSync.cs`, `AccountEndpoints.cs`, `AnswerCache.cs`): a message sent
//! twice is known only among the children of the parent that is named, a second holder of a turn is not refused, a key's
//! refusal and a gateway's have different shapes. It listens on 127.0.0.1 and is two names at once, `arena.invalid` and
//! `gateway.arena.invalid`, with the test certificates of `ca-net`.
//!
//! Nothing here waits for a time: an answer stops where a test told it to until [`Arena::go`], and a test waits for a
//! request with [`Arena::wait`]. It names nothing of `ca_phone`: the tests inside the crate, those beside it and
//! `examples/stand-in-arena.rs` take this file in by its path.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, broadcast};

/// How long a test waits for something that must come.
pub const WAIT: Duration = Duration::from_secs(30);
pub const NAME: &str = "arena.invalid";
pub const USER: &str = "sara";
pub const PASSWORD: &str = "a password with a blank";
pub const CODE: &str = "123456";
/// How long a turn holds its chat (`TurnLease`).
const LEASE: Duration = Duration::from_secs(90);
/// The most messages one read gives and one append takes.
const MOST: usize = 500;

/// One request, as it came.
#[derive(Debug, Clone)]
pub struct Asked {
    pub method: String,
    /// With what follows the question mark.
    pub path: String,
    pub host: String,
    pub auth: Option<String>,
    pub body: Value,
}

impl Asked {
    /// `what` is `"POST /messages"`: the method, and a part of the path.
    pub fn is(&self, what: &str) -> bool {
        let (method, part) = what.split_once(' ').unwrap();
        self.method == method && self.path.contains(part)
    }
}

#[derive(Debug, Clone)]
pub struct Key {
    pub id: String,
    pub name: String,
    /// `own`: the person made it, or a sign-in; another is their main one, which no key takes back.
    pub kind: &'static str,
    pub key: String,
    pub requests_per_minute: Option<u64>,
    pub monthly_budget: Option<f64>,
    pub revoked: bool,
    asked: VecDeque<Instant>,
}

#[derive(Debug, Clone, Default)]
pub struct Message {
    pub id: String,
    pub parent: Option<String>,
    pub role: String,
    pub content: String,
    pub reference: Option<String>,
    pub model: Option<String>,
    pub tool_calls: Option<Value>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
    pub status: Option<String>,
    pub kind: Option<String>,
    /// The summary of the branch down to this message.
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub origin_ref: Option<String>,
    pub place: Option<String>,
    pub model: Option<String>,
    updated: i64,
    pub messages: Vec<Message>,
    pub leaf: Option<String>,
    /// A turn of Code Arena's holds it: this phone's or another program's.
    held: Option<Instant>,
    /// The web chat answers in it.
    pub answering: bool,
    pub draft: Option<String>,
}

impl Chat {
    pub fn is_held(&self) -> bool {
        self.held.is_some_and(|t| t > Instant::now())
    }

    /// The branch on screen, from its beginning.
    pub fn path(&self) -> Vec<&Message> {
        let mut out = Vec::new();
        let mut at = self.leaf.clone();
        while let Some(m) = at.and_then(|id| self.messages.iter().find(|m| m.id == id)) {
            out.push(m);
            at = m.parent.clone();
        }
        out.reverse();
        out
    }

    /// Role and words of the branch on screen.
    pub fn says(&self) -> Vec<(String, String)> {
        self.path().iter().map(|m| (m.role.clone(), m.content.clone())).collect()
    }

    fn stamp(&self) -> String {
        let leaf = self.leaf.as_ref().map_or("empty".to_string(), |l| l.replace('-', ""));
        match self.messages.iter().rev().find(|m| m.summary.is_some()) {
            Some(m) => format!("{leaf}.{}", m.id.replace('-', "")),
            None => leaf,
        }
    }

    fn read(&self, since: Option<&str>, limit: usize) -> Value {
        let path = self.path();
        let at = |id: &str| path.iter().position(|m| m.id == id);
        let (mut start, mut base, mut fork) = (0, None, false);
        if let Some(s) = since {
            if let Some(place) = at(s) {
                (start, base) = (place + 1, Some(s.to_string()));
            } else {
                fork = true;
                let parent = |id: &str| self.messages.iter().find(|m| m.id == id).and_then(|m| m.parent.clone());
                let mut up = parent(s);
                while let Some(u) = up {
                    if let Some(shared) = at(&u) {
                        (start, base) = (shared + 1, Some(u));
                        break;
                    }
                    up = parent(&u);
                }
            }
        }
        let given: Vec<Value> = path.iter().skip(start).take(limit).map(|m| said(m)).collect();
        let summary = path
            .iter()
            .rev()
            .find_map(|m| m.summary.as_ref().map(|t| json!({"upTo": m.id, "text": t})))
            .unwrap_or(Value::Null);
        json!({
            "id": self.id, "title": self.title, "model": self.model, "origin": "code-arena", "originPlace": self.place,
            "count": path.len(), "stamp": self.stamp(), "base": base, "fork": fork,
            "more": start + given.len() < path.len(), "summary": summary, "messages": given, "status": null,
            "ids": null, "scopeId": null,
        })
    }
}

fn said(m: &Message) -> Value {
    json!({
        "role": m.role, "content": m.content, "reasoning": null, "toolCalls": m.tool_calls, "toolCallId": m.tool_call_id,
        "name": m.name, "model": m.model, "promptTokens": null, "cachedTokens": null, "completionTokens": null,
        "at": "2026-12-20T10:00:00+00:00", "ref": m.reference, "id": m.id, "status": m.status, "kind": m.kind,
        "attachments": null, "quote": null,
    })
}

/// How an answer of the gateway's comes.
#[derive(Debug, Clone)]
pub enum Piece {
    Text(String),
    Thinking(String),
    /// Nothing more before [`Arena::go`].
    Wait,
    /// The connection is gone in the middle.
    Cut,
    /// The stream ends well and says neither why nor `[DONE]`.
    Ends,
    /// The stream says an error in place of the rest.
    Fails(String),
}

/// A request that is answered otherwise than by the rules.
#[derive(Debug, Clone)]
struct Instead {
    what: String,
    times: usize,
    how: How,
}

#[derive(Debug, Clone)]
enum How {
    Says(u16, Vec<(String, String)>, String),
    /// It is done as it was asked, and its answer never comes.
    Lost,
    /// Nothing is said for as long as the asker waits; it is done, or not.
    Silent(bool),
    /// The connection is gone and nothing is done.
    Dropped,
}

pub struct World {
    pub asked: Vec<Asked>,
    /// Requests whose asker hung up before the answer was whole.
    pub hung_up: usize,
    /// TLS handshakes that were finished, and bytes that came after one.
    pub lines: usize,
    pub bytes: usize,
    pub second_factor: bool,
    pub keys: Vec<Key>,
    /// Cookies of signed-in web sessions, and of those that still need the code.
    sessions: Vec<String>,
    halfway: Vec<String>,
    pub chats: Vec<Chat>,
    answers: VecDeque<Vec<Piece>>,
    /// The words every answer has that no test gave.
    pub usual: Vec<Piece>,
    instead: Vec<Instead>,
    next: u64,
    clock: i64,
}

impl World {
    fn id(&mut self) -> String {
        self.next += 1;
        format!("00000000-0000-4000-8000-{:012x}", self.next)
    }

    fn touch(&mut self, chat: usize) {
        self.clock += 1;
        self.chats[chat].updated = self.clock;
    }

    pub fn chat(&self, id: &str) -> &Chat {
        self.chats.iter().find(|c| c.id == id).unwrap()
    }

    fn at(&self, id: &str) -> Option<usize> {
        self.chats.iter().position(|c| c.id == id)
    }

    pub fn key(&self, name: &str) -> Option<&Key> {
        self.keys.iter().find(|k| k.name == name && !k.revoked)
    }

    fn of(&mut self, auth: Option<&str>) -> Option<&mut Key> {
        let key = auth?.strip_prefix("Bearer ")?;
        self.keys.iter_mut().find(|k| k.key == key && !k.revoked)
    }

    /// Messages put after `parent`, each the next one's parent.
    fn add(
        &mut self,
        chat: usize,
        mut parent: Option<String>,
        given: &[Value],
        ids: &mut Vec<String>,
    ) -> Option<String> {
        for m in given {
            let text = |k: &str| m[k].as_str().map(str::to_string);
            let role = text("role").unwrap();
            let one = Message {
                id: self.id(),
                parent: parent.clone(),
                content: text("content").unwrap_or_default(),
                reference: text("ref"),
                model: text("model").filter(|_| role == "assistant"),
                tool_calls: m.get("toolCalls").filter(|c| c.is_array()).cloned(),
                tool_call_id: text("toolCallId"),
                name: text("name"),
                status: text("status").filter(|s| s == "stopped"),
                kind: text("kind"),
                summary: None,
                role,
            };
            ids.push(one.id.clone());
            parent = Some(one.id.clone());
            self.chats[chat].messages.push(one);
        }
        parent
    }
}

struct Inside {
    world: Mutex<World>,
    came: Condvar,
    gate: Semaphore,
    changes: broadcast::Sender<Value>,
}

impl Inside {
    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, change: impl FnOnce(&mut World)) {
        change(&mut self.world());
        self.came.notify_all();
    }

    fn changed(&self, chat: &str, what: &str) {
        let _ = self.changes.send(json!({"type": "chat", "id": chat, "what": what}));
    }
}

/// The stand-in. It ends when it is dropped.
pub struct Arena {
    pub at: SocketAddr,
    inside: Arc<Inside>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Arena {
    fn drop(&mut self) {
        if let Some(r) = self.runtime.take() {
            r.shutdown_background();
        }
    }
}

pub fn certs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs")
}

pub fn pem(name: &str) -> Vec<u8> {
    std::fs::read(certs().join(name)).unwrap()
}

/// The certificate of the CA `name`.pem, as its bytes.
pub fn ca_der(name: &str) -> Vec<u8> {
    CertificateDer::pem_slice_iter(&pem(&format!("{name}.pem"))).next().unwrap().unwrap().to_vec()
}

impl Arena {
    /// One with the certificate for both names, signed by `ca.pem`.
    pub fn new() -> Arena {
        Arena::with("arena", &["ca"], 0)
    }

    /// One that shows the certificate `cert`, and after it the CAs `after`, as Arena's own script lays them together.
    pub fn with(cert: &str, after: &[&str], port: u16) -> Arena {
        let mut chain = pem(&format!("{cert}.pem"));
        after.iter().for_each(|ca| chain.extend(pem(&format!("{ca}.pem"))));
        let chain = CertificateDer::pem_slice_iter(&chain).collect::<Result<Vec<_>, _>>().unwrap();
        let key = PrivateKeyDer::from_pem_slice(&pem(&format!("{cert}.key"))).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(ca_net::way::crypto())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let world = World {
            asked: Vec::new(),
            hung_up: 0,
            lines: 0,
            bytes: 0,
            second_factor: false,
            keys: Vec::new(),
            sessions: Vec::new(),
            halfway: Vec::new(),
            chats: Vec::new(),
            answers: VecDeque::new(),
            usual: vec![Piece::Text("Yes, ".into()), Piece::Text("gladly.".into())],
            instead: Vec::new(),
            next: 0,
            clock: 1_796_000_000,
        };
        let inside = Arc::new(Inside {
            world: Mutex::new(world),
            came: Condvar::new(),
            gate: Semaphore::new(0),
            changes: broadcast::channel(64).0,
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("stand-in-arena")
            .enable_all()
            .build()
            .unwrap();
        let until = Instant::now() + WAIT;
        let listener = loop {
            match std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
                // The one that was there before ends in its own time.
                Err(e) if port != 0 && e.kind() == std::io::ErrorKind::AddrInUse && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                bound => break bound.unwrap(),
            }
        };
        listener.set_nonblocking(true).unwrap();
        let at = listener.local_addr().unwrap();
        let own = inside.clone();
        runtime.spawn(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            while let Ok((sock, _)) = listener.accept().await {
                let (tls, inside) = (tls.clone(), own.clone());
                tokio::spawn(async move {
                    let Ok(line) = tls.accept(sock).await else { return };
                    inside.note(|w| w.lines += 1);
                    serve(line, &inside).await;
                });
            }
        });
        Arena { at, inside, runtime: Some(runtime) }
    }

    /// `https://arena.invalid:PORT`, a name that resolves nowhere.
    pub fn url(&self) -> String {
        format!("https://{NAME}:{}", self.at.port())
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.inside.world()
    }

    // ---- what a test sets ----

    /// A key the person made in Arena, or their main one (`kind`).
    pub fn give_key(&self, kind: &'static str, key: &str) {
        let mut w = self.world();
        let id = w.id();
        w.keys.push(Key {
            id,
            name: format!("a key of kind {kind}"),
            kind,
            key: key.into(),
            requests_per_minute: None,
            monthly_budget: None,
            revoked: false,
            asked: VecDeque::new(),
        });
    }

    /// A chat with these messages, one after the other: role and words.
    pub fn give_chat(&self, title: &str, messages: &[(&str, &str)]) -> String {
        let mut w = self.world();
        let id = w.id();
        w.chats.push(Chat { id: id.clone(), title: title.into(), model: Some("qwen3".into()), ..Default::default() });
        let at = w.chats.len() - 1;
        let given: Vec<Value> = messages.iter().map(|(r, t)| json!({"role": r, "content": t})).collect();
        let leaf = w.add(at, None, &given, &mut Vec::new());
        w.chats[at].leaf = leaf;
        w.touch(at);
        id
    }

    /// Somebody else writes in a chat: after its last message.
    pub fn write(&self, chat: &str, given: &[Value]) {
        let mut w = self.world();
        let at = w.at(chat).unwrap();
        let parent = w.chats[at].leaf.clone();
        let leaf = w.add(at, parent, given, &mut Vec::new());
        w.chats[at].leaf = leaf;
        w.touch(at);
        drop(w);
        self.inside.changed(chat, "messages");
    }

    /// The web's own compaction: a summary of everything down to message `upto` (its place in the branch).
    pub fn summarize(&self, chat: &str, upto: usize, text: &str) {
        let mut w = self.world();
        let id = w.chat(chat).path()[upto].id.clone();
        let at = w.at(chat).unwrap();
        w.chats[at].messages.iter_mut().find(|m| m.id == id).unwrap().summary = Some(text.into());
    }

    /// Another program's turn holds the chat from now on, or none does any more.
    pub fn hold(&self, chat: &str, held: bool) {
        let mut w = self.world();
        let at = w.at(chat).unwrap();
        w.chats[at].held = held.then(|| Instant::now() + LEASE);
        drop(w);
        self.inside.changed(chat, "messages");
    }

    /// The gateway's next answer.
    pub fn answer(&self, pieces: Vec<Piece>) {
        self.world().answers.push_back(pieces);
    }

    /// One [`Piece::Wait`] goes on.
    pub fn go(&self) {
        self.inside.gate.add_permits(1);
    }

    /// The next `times` requests like `what` are answered so and do nothing.
    pub fn instead(&self, what: &str, times: usize, status: u16, headers: &[(&str, &str)], body: &Value) {
        let headers = headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let how = How::Says(status, headers, body.to_string());
        self.world().instead.push(Instead { what: what.into(), times, how });
    }

    /// The gateway's refusal in its own shape.
    pub fn gateway_refuses(&self, times: usize, status: u16, kind: &str, message: &str) {
        let body = json!({"error": {"message": message, "type": kind, "code": status.to_string()}});
        self.instead("POST /v1/chat/completions", times, status, &[], &body);
    }

    /// The next request like `what` is done, and its answer lost on the way.
    pub fn lose(&self, what: &str) {
        self.world().instead.push(Instead { what: what.into(), times: 1, how: How::Lost });
    }

    /// The next request like `what` is done, or not, and nothing is said about it: its asker waits.
    pub fn silent(&self, what: &str, done: bool) {
        self.world().instead.push(Instead { what: what.into(), times: 1, how: How::Silent(done) });
    }

    /// The next `times` requests like `what` are not done, and their connection is gone.
    pub fn drop_line(&self, what: &str, times: usize) {
        self.world().instead.push(Instead { what: what.into(), times, how: How::Dropped });
    }

    /// Everything is as the rules have it again.
    pub fn well(&self) {
        self.world().instead.clear();
    }

    // ---- what a test looks at ----

    /// What `find` finds, waited for: it is asked again whenever something changed.
    pub fn wait<T>(&self, what: &str, find: impl Fn(&World) -> Option<T>) -> T {
        let until = Instant::now() + WAIT;
        let mut w = self.world();
        loop {
            if let Some(found) = find(&w) {
                return found;
            }
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "Arena waited for {what}. It was asked: {:#?}", w.asked);
            w = self.inside.came.wait_timeout(w, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The first request like `what`, waited for.
    pub fn asked(&self, what: &str) -> Asked {
        self.wait(what, |w| w.asked.iter().find(|a| a.is(what)).cloned())
    }

    /// How many requests like `what` came until now.
    pub fn count(&self, what: &str) -> usize {
        self.world().asked.iter().filter(|a| a.is(what)).count()
    }

    /// Waits until `times` requests like `what` came.
    pub fn asked_times(&self, what: &str, times: usize) {
        self.wait(what, |w| (w.asked.iter().filter(|a| a.is(what)).count() >= times).then_some(()));
    }
}

// ---- the server ----

enum Reply {
    Json(u16, Value),
    With(u16, Vec<(String, String)>, String),
    Nothing,
    Answer(Vec<Piece>),
    Silence,
    Watch,
}

fn problem(status: u16, code: &str, error: &str) -> Reply {
    Reply::Json(status, json!({"status": code, "error": error}))
}

async fn serve(mut line: impl AsyncRead + AsyncWrite + Unpin, inside: &Arc<Inside>) {
    let mut had = Vec::new();
    loop {
        let Some((asked, cookie, csrf)) = request(&mut line, &mut had, inside).await else { return };
        let reply = {
            let mut w = inside.world();
            w.asked.push(asked.clone());
            let what = w.instead.iter().position(|i| i.times > 0 && asked.is(&i.what));
            let how = what.map(|i| {
                w.instead[i].times -= 1;
                w.instead[i].how.clone()
            });
            match how {
                Some(How::Says(status, headers, body)) => Some(Reply::With(status, headers, body)),
                Some(How::Dropped) => None,
                Some(How::Lost) => {
                    route(&mut w, inside, &asked, &cookie, csrf);
                    None
                }
                Some(How::Silent(done)) => {
                    if done {
                        route(&mut w, inside, &asked, &cookie, csrf);
                    }
                    Some(Reply::Silence)
                }
                None => Some(route(&mut w, inside, &asked, &cookie, csrf)),
            }
        };
        inside.came.notify_all();
        let went = match reply {
            None => return,
            Some(Reply::Json(status, body)) => {
                let kind = ("content-type".to_string(), "application/json; charset=utf-8".to_string());
                write(&mut line, status, &[kind], &body.to_string()).await
            }
            Some(Reply::With(status, mut headers, body)) => {
                headers.push(("content-type".into(), "application/json; charset=utf-8".into()));
                write(&mut line, status, &headers, &body).await
            }
            Some(Reply::Nothing) => write(&mut line, 204, &[], "").await,
            Some(Reply::Answer(pieces)) => answer(&mut line, inside, pieces).await,
            Some(Reply::Silence) => {
                let mut buf = [0u8; 1024];
                let _ = line.read(&mut buf).await;
                return;
            }
            Some(Reply::Watch) => {
                watch(&mut line, inside).await;
                return;
            }
        };
        if went.is_err() {
            inside.note(|w| w.hung_up += 1);
            return;
        }
    }
}

/// The next request, its cookie, and whether it says `X-Requested-With`.
async fn request(
    line: &mut (impl AsyncRead + Unpin),
    had: &mut Vec<u8>,
    inside: &Inside,
) -> Option<(Asked, String, bool)> {
    let mut buf = [0u8; 16 * 1024];
    let end = loop {
        if let Some(at) = had.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let n = line.read(&mut buf).await.ok().filter(|n| *n > 0)?;
        inside.note(|w| w.bytes += n);
        had.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8(had[..end].to_vec()).unwrap();
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let of = |name: &str| {
        head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    };
    let length: usize = of("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
    while had.len() < end + length {
        let n = line.read(&mut buf).await.ok().filter(|n| *n > 0)?;
        inside.note(|w| w.bytes += n);
        had.extend_from_slice(&buf[..n]);
    }
    let body = serde_json::from_slice(&had[end..end + length]).unwrap_or(Value::Null);
    had.drain(..end + length);
    let asked = Asked { method, path, host: of("host").unwrap_or_default(), auth: of("authorization"), body };
    Some((asked, of("cookie").unwrap_or_default(), of("x-requested-with").is_some()))
}

async fn write(
    line: &mut (impl AsyncWrite + Unpin),
    status: u16,
    headers: &[(String, String)],
    body: &str,
) -> std::io::Result<()> {
    let mut out = format!("HTTP/1.1 {status} Said\r\n");
    headers.iter().for_each(|(k, v)| out.push_str(&format!("{k}: {v}\r\n")));
    if status != 204 {
        out.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    out.push_str("\r\n");
    out.push_str(body);
    line.write_all(out.as_bytes()).await?;
    line.flush().await
}

async fn chunk(line: &mut (impl AsyncWrite + Unpin), text: &str) -> std::io::Result<()> {
    line.write_all(format!("{:x}\r\n{text}\r\n", text.len()).as_bytes()).await?;
    line.flush().await
}

const STREAM: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";

async fn answer(
    line: &mut (impl AsyncRead + AsyncWrite + Unpin),
    inside: &Inside,
    pieces: Vec<Piece>,
) -> std::io::Result<()> {
    let gone = || std::io::Error::from(std::io::ErrorKind::BrokenPipe);
    line.write_all(STREAM.as_bytes()).await?;
    let mut done = true;
    for p in pieces {
        let delta = match p {
            Piece::Text(t) => json!({"content": t}),
            Piece::Thinking(t) => json!({"reasoning_content": t}),
            Piece::Wait => {
                let mut buf = [0u8; 1024];
                tokio::select! {
                    permit = inside.gate.acquire() => permit.unwrap().forget(),
                    // Nothing more is asked on this line before the answer is whole.
                    _ = line.read(&mut buf) => return Err(gone()),
                }
                continue;
            }
            Piece::Cut => return Err(gone()),
            Piece::Ends => {
                done = false;
                break;
            }
            Piece::Fails(why) => {
                let e = json!({"error": {"message": why, "type": "server_error", "code": "500"}});
                chunk(line, &format!("data: {e}\n\n")).await?;
                done = false;
                break;
            }
        };
        chunk(line, &format!("data: {}\n\n", json!({"choices": [{"index": 0, "delta": delta}]}))).await?;
    }
    if done {
        let end = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
        let usage = json!({"choices": [], "usage": {"prompt_tokens": 30, "completion_tokens": 4}});
        chunk(line, &format!("data: {end}\n\ndata: {usage}\n\ndata: [DONE]\n\n")).await?;
    }
    line.write_all(b"0\r\n\r\n").await?;
    line.flush().await
}

async fn watch(line: &mut (impl AsyncRead + AsyncWrite + Unpin), inside: &Inside) {
    let mut changes = inside.changes.subscribe();
    if line.write_all(STREAM.as_bytes()).await.is_err()
        || chunk(line, "data: {\"type\":\"watching\"}\n\n").await.is_err()
    {
        return;
    }
    let mut buf = [0u8; 1024];
    loop {
        tokio::select! {
            change = changes.recv() => {
                let Ok(change) = change else { return };
                if chunk(line, &format!("data: {change}\n\n")).await.is_err() {
                    return;
                }
            }
            _ = line.read(&mut buf) => return,
        }
    }
}

/// What follows `name=` in a path's question.
fn asks(path: &str, name: &str) -> Option<String> {
    let of = path.split_once('?')?.1.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='))?;
    Some(of.replace("%3A", ":").replace("%2B", "+"))
}

fn route(w: &mut World, inside: &Inside, a: &Asked, cookie: &str, csrf: bool) -> Reply {
    let path = a.path.split('?').next().unwrap().to_string();
    if a.host.starts_with("gateway.") {
        return gateway(w, a, &path);
    }
    if path.starts_with("/api/") && a.method != "GET" && !csrf {
        return problem(400, "csrf", "This request needs the X-Requested-With header.");
    }
    if path.starts_with("/api/auth/") || path.starts_with("/api/account/") {
        return account(w, a, &path, cookie);
    }
    if !path.starts_with("/api/code-arena") {
        return problem(404, "none", "There is nothing here.");
    }
    if w.of(a.auth.as_deref()).is_none() {
        return problem(401, "key", "That key is not one of Arena's, or it was revoked.");
    }
    let rest = path.strip_prefix("/api/code-arena").unwrap();
    match (a.method.as_str(), rest) {
        ("GET", "/me") => {
            Reply::Json(200, json!({"userName": USER, "displayName": "Sara", "email": "sara@arena.invalid"}))
        }
        ("GET", "/config") => Reply::Json(
            200,
            json!({"model": "qwen3", "auto": null, "models": [
                {"name": "deep", "context": 131072, "maxOutput": 8192, "vision": false, "tools": true, "thinking": true},
                {"name": "qwen3", "context": 262144, "maxOutput": 8192, "vision": true, "tools": true, "thinking": true},
            ]}),
        ),
        ("GET", "/watch") => Reply::Watch,
        ("POST", "/sign-out") => {
            let key = w.of(a.auth.as_deref()).unwrap();
            if key.kind != "own" {
                return problem(
                    409,
                    "not_own",
                    "This key was not made by signing in: replace it on your account's page.",
                );
            }
            key.revoked = true;
            Reply::Nothing
        }
        ("GET", "/chats") => list(w, a),
        ("POST", "/chats") => make(w, a),
        _ => {
            let Some((id, what)) = rest.strip_prefix("/chats/").map(|r| r.split_once('/').unwrap_or((r, ""))) else {
                return problem(404, "none", "There is nothing here.");
            };
            let Some(at) = w.at(id) else {
                return problem(404, "gone", "That chat is not there any more: it was deleted.");
            };
            let reply = chat(w, a, at, what);
            if a.method != "GET" && what == "messages" {
                inside.changed(id, "messages");
            }
            reply
        }
    }
}

fn account(w: &mut World, a: &Asked, path: &str, cookie: &str) -> Reply {
    let text = |k: &str| a.body[k].as_str().unwrap_or("");
    let session = |of: &[String]| of.iter().any(|s| cookie.contains(s.as_str()));
    let ok = |w: &mut World, half: bool| {
        let id = w.id();
        let cookie = [("set-cookie".to_string(), format!("arena={id}; path=/; secure; httponly"))];
        if half { &mut w.halfway } else { &mut w.sessions }.push(id);
        let said = if half { json!({"status": "2fa"}) } else { json!({"status": "ok", "redirect": "/"}) };
        Reply::With(200, cookie.to_vec(), said.to_string())
    };
    match (a.method.as_str(), path) {
        ("POST", "/api/auth/login") => {
            if text("userName") != USER || text("password") != PASSWORD {
                return problem(401, "invalid", "Wrong username or password.");
            }
            let half = w.second_factor;
            ok(w, half)
        }
        ("POST", "/api/auth/login/2fa") => {
            if !session(&w.halfway) {
                return problem(401, "expired", "Sign in again.");
            }
            if text("code") != CODE {
                return problem(401, "invalid", "That code is not right.");
            }
            ok(w, false)
        }
        ("POST", "/api/auth/logout") => {
            w.sessions.retain(|s| !cookie.contains(s.as_str()));
            Reply::Nothing
        }
        _ if !session(&w.sessions) => problem(401, "signin", "Sign in."),
        ("GET", "/api/account/keys/own") => {
            let keys: Vec<Value> = w
                .keys
                .iter()
                .filter(|k| !k.revoked)
                .map(|k| json!({"id": k.id, "name": k.name, "kind": k.kind, "monthlyBudget": k.monthly_budget}))
                .collect();
            Reply::Json(200, json!({"keys": keys, "most": 20}))
        }
        ("POST", "/api/account/keys/own") => {
            let name = text("name").to_string();
            if name.is_empty() || name.encode_utf16().count() > 80 || name.chars().any(char::is_control) {
                return problem(400, "name", "Give the key a name of at most 80 characters.");
            }
            if w.keys.iter().any(|k| !k.revoked && k.kind == "own" && k.name == name) {
                return problem(409, "name_taken", "You have a key of that name.");
            }
            let id = w.id();
            let key = format!("sk-of-the-stand-in-{}", w.next);
            w.keys.push(Key {
                id: id.clone(),
                name,
                kind: "own",
                key: key.clone(),
                requests_per_minute: a.body["requestsPerMinute"].as_u64(),
                monthly_budget: a.body["monthlyBudget"].as_f64(),
                revoked: false,
                asked: VecDeque::new(),
            });
            Reply::Json(200, json!({"apiKey": key, "key": {"id": id}}))
        }
        ("DELETE", p) => match w.keys.iter_mut().find(|k| p.ends_with(&k.id)) {
            Some(k) => {
                k.revoked = true;
                Reply::Nothing
            }
            None => problem(404, "gone", "That key is not there."),
        },
        _ => problem(404, "none", "There is nothing here."),
    }
}

fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).unwrap().format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn list(w: &World, a: &Asked) -> Reply {
    let limit = asks(&a.path, "limit").and_then(|l| l.parse().ok()).unwrap_or(30usize).clamp(1, 200);
    let before = asks(&a.path, "before");
    let mut chats: Vec<&Chat> =
        w.chats.iter().filter(|c| before.as_ref().is_none_or(|b| when(c.updated) < *b)).collect();
    chats.sort_by_key(|c| -c.updated);
    let more = chats.len() > limit;
    let shown: Vec<Value> = chats
        .iter()
        .take(limit)
        .map(|c| {
            json!({"id": c.id, "title": c.title, "origin": "code-arena", "originRef": c.origin_ref, "originPlace": c.place,
                "model": c.model, "updatedAt": when(c.updated), "messages": c.path().len(), "codeArena": c.is_held()})
        })
        .collect();
    Reply::Json(200, json!({"chats": shown, "more": more, "me": {"email": "sara@arena.invalid", "name": "Sara"}}))
}

fn make(w: &mut World, a: &Asked) -> Reply {
    let text = |k: &str| a.body[k].as_str().map(str::to_string);
    let reference = text("ref");
    let known = w.chats.iter().find(|c| reference.is_some() && c.origin_ref == reference).map(|c| c.id.clone());
    let created = known.is_none();
    let id = known.unwrap_or_else(|| {
        let id = w.id();
        let title = text("title").unwrap_or_else(|| "New chat".into());
        let (place, model) = (text("place"), text("model"));
        w.chats.push(Chat { id: id.clone(), title, origin_ref: reference, place, model, ..Default::default() });
        let at = w.chats.len() - 1;
        w.touch(at);
        id
    });
    Reply::Json(200, json!({"id": id, "created": created, "projectId": null, "projectName": null, "scopeId": null}))
}

fn chat(w: &mut World, a: &Asked, at: usize, what: &str) -> Reply {
    let answering = |why: &str| problem(409, "answering", why);
    match (a.method.as_str(), what) {
        ("GET", "") => {
            let c = &w.chats[at];
            if c.answering {
                return answering("The chat is answering on the web: its messages come when the answer ends.");
            }
            if asks(&a.path, "stamp").is_some_and(|s| s == c.stamp()) {
                return Reply::Json(200, json!({"unchanged": true, "stamp": c.stamp(), "scopeId": null}));
            }
            let limit = asks(&a.path, "limit").and_then(|l| l.parse().ok()).unwrap_or(200usize).min(MOST);
            Reply::Json(200, c.read(asks(&a.path, "since").as_deref(), limit))
        }
        ("POST", "messages") => append(w, a, at),
        ("POST", "turn") => {
            if w.chats[at].answering {
                return answering("The chat is answering on the web: Code Arena's turn starts when the answer ends.");
            }
            w.chats[at].held = Some(Instant::now() + LEASE);
            Reply::Json(200, json!({"until": "2026-12-20T10:01:30+00:00"}))
        }
        ("PUT", "draft") => {
            if !w.chats[at].is_held() {
                return problem(409, "no_turn", "Code Arena's turn does not hold this chat.");
            }
            w.chats[at].draft = a.body["text"].as_str().map(str::to_string);
            Reply::Nothing
        }
        ("DELETE", "turn") => {
            (w.chats[at].held, w.chats[at].draft) = (None, None);
            Reply::Nothing
        }
        ("POST", "continued") => Reply::Nothing,
        _ => problem(404, "none", "There is nothing here."),
    }
}

/// `AppendAsync`, rule by rule, without the results of calls that go before what the web added: the phone sends none.
fn append(w: &mut World, a: &Asked, at: usize) -> Reply {
    let given: Vec<Value> = a.body["messages"].as_array().cloned().unwrap_or_default();
    if given.len() > MOST {
        return problem(400, "too_many", "At most 500 messages at once.");
    }
    if given.iter().any(|m| !matches!(m["role"].as_str(), Some("user" | "assistant" | "tool"))) {
        return problem(400, "role", "A message's role is user, assistant or tool.");
    }
    if w.chats[at].answering {
        return problem(409, "answering", "The chat is answering on the web: send again when the answer ends.");
    }
    let mut parent = a.body["parent"].as_str().map(str::to_string);
    let mut ids = Vec::new();
    let behind = |c: &Chat, parent: &Option<String>, ids: &[String]| {
        let mut read = c.read(parent.as_deref(), MOST);
        (read["status"], read["ids"]) = (json!("behind"), json!(ids));
        Reply::Json(409, read)
    };
    if parent.as_ref().is_some_and(|p| !w.chats[at].messages.iter().any(|m| m.id == *p)) {
        return behind(&w.chats[at], &parent, &ids);
    }
    let mut rest = &given[..];
    while let Some(reference) = rest.first().and_then(|m| m["ref"].as_str()) {
        let c = &w.chats[at];
        let had = c.messages.iter().find(|m| m.parent == parent && m.reference.as_deref() == Some(reference));
        let Some(had) = had else { break };
        ids.push(had.id.clone());
        parent = Some(had.id.clone());
        rest = &rest[1..];
    }
    let branch = a.body["branch"] == true;
    if !branch && parent != w.chats[at].leaf {
        return behind(&w.chats[at], &parent, &ids);
    }
    if !rest.is_empty() {
        let first = rest.iter().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str());
        let leaf = w.add(at, parent, rest, &mut ids);
        w.touch(at);
        let c = &mut w.chats[at];
        c.leaf = leaf;
        if let (Some(first), "New chat") = (first, c.title.as_str()) {
            c.title = first.lines().next().unwrap_or("").chars().take(60).collect();
        }
        if let Some(m) = rest.iter().rev().find(|m| m["role"] == "assistant") {
            c.draft = None;
            c.model = m["model"].as_str().map(str::to_string).or(c.model.take());
        }
    }
    let c = &mut w.chats[at];
    if c.is_held() {
        c.held = Some(Instant::now() + LEASE);
    }
    Reply::Json(200, json!({"ids": ids, "count": c.path().len(), "stamp": c.stamp(), "summarized": false}))
}

fn gateway(w: &mut World, a: &Asked, path: &str) -> Reply {
    let fail = |status: u16, kind: &str, message: &str| {
        Reply::Json(status, json!({"error": {"message": message, "type": kind, "code": status.to_string()}}))
    };
    let Some(key) = w.of(a.auth.as_deref()) else {
        return fail(401, "invalid_api_key", "Invalid API key: it is not one of this gateway's, or it was revoked.");
    };
    match (a.method.as_str(), path) {
        ("GET", "/v1/models") => Reply::Json(200, json!({"data": [{"id": "qwen3"}, {"id": "deep"}]})),
        ("GET", "/v1/model/info") => {
            Reply::Json(200, json!({"data": [{"model_name": "qwen3", "model_info": {"mode": "chat"}}]}))
        }
        ("POST", "/v1/chat/completions") => {
            let now = Instant::now();
            key.asked.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
            if let Some(most) = key.requests_per_minute.filter(|m| key.asked.len() as u64 >= *m) {
                let why = format!(
                    "Rate limit reached for this key: too many requests this minute. Limit type: requests. Current limit: {most}"
                );
                return fail(429, "rate_limit_error", &why);
            }
            key.asked.push_back(now);
            if !matches!(a.body["model"].as_str(), Some("qwen3" | "deep")) {
                return fail(404, "model_not_found", "The model does not exist or is not served to this key.");
            }
            let usual = w.usual.clone();
            Reply::Answer(w.answers.pop_front().unwrap_or(usual))
        }
        _ => fail(404, "invalid_request_error", "There is nothing here."),
    }
}
