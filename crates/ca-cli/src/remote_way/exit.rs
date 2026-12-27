//! This computer's end of what a host asks: the gateway, Arena, their tools, or a provider of the person's own, each by
//! its name alone. The address, the key and the certificates are this computer's, and are put on here.
//!
//! The host is not trusted. What it may ask is what stands in the lists below ([`GATEWAY`], [`PROVIDER`], [`ARENA`],
//! [`ASKED`]): a path that is in none, a query's key that its row does not name, a chat that is not one of its own, is
//! refused; a header that is not listed is left out. Nothing it wrote is passed on as it stands: the address is built
//! here again, from the row and the few words in it that may be anything.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use futures_util::StreamExt as _;
use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use super::channels::{Channel, Got, Rx, Tx};
use super::{Own, Signed, To};

/// The requests one window's host has under way at once.
pub const MOST_ASKED: usize = 16;
/// The most data one request holds, and one answer.
pub const MOST_BODY: u64 = 100 * 1024 * 1024;
/// The longest value of a query's key, or of a header.
const MOST_VALUE: usize = 4096;
/// How many different requests that were refused are said in the log for one window.
const MOST_SAID: usize = 16;

/// Said for what a host may not ask.
pub const NOT_FROM_A_HOST: &str = "Not from a window on a host: do it in a window on this computer.";
/// Said for a chat that is not the host's.
const NOT_ITS_CHAT: &str =
    "This chat was not begun or opened in a window on this host: open it in a window on this computer.";

/// How much a host may ask, as the person chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum May {
    Nothing,
    /// Models, and what a chat of its own needs of Arena.
    Models,
    /// Arena's and Core Intel's tools and the memories too.
    Tools,
}

/// What is done with an answer besides sending it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Nothing,
    /// Arena's own words, with Core Intel's address in them, are kept as when this computer asks.
    Info,
    /// What the host may not use is taken out of the list.
    Features,
    /// The chat made is the host's from now on.
    NewChat,
    /// The file sent is.
    NewFile,
    /// The files its messages name are.
    Files,
}

/// A path that may be asked. `{chat}` stands for a chat of the host's, `{file}` for a file of one, `{id}` for any id.
struct Row {
    method: &'static str,
    path: &'static str,
    /// The query's keys.
    query: &'static [&'static str],
    /// Only with [`May::Tools`].
    tools: bool,
    /// A session asks it by the clock, with nobody there: it is no request the person is told the number of.
    by_the_clock: bool,
    then: Then,
}

const fn row(method: &'static str, path: &'static str) -> Row {
    Row { method, path, query: &[], tools: false, by_the_clock: false, then: Then::Nothing }
}

impl Row {
    const fn query(self, query: &'static [&'static str]) -> Row {
        Row { query, ..self }
    }
    const fn with_the_tools(self) -> Row {
        Row { tools: true, ..self }
    }
    const fn by_the_clock(self) -> Row {
        Row { by_the_clock: true, ..self }
    }
    const fn then(self, then: Then) -> Row {
        Row { then, ..self }
    }
}

const GATEWAY: &[Row] = &[
    row("POST", "/v1/chat/completions"),
    row("POST", "/v1/messages"),
    row("POST", "/v1/completions"),
    row("GET", "/v1/models").by_the_clock(),
    row("GET", "/v1/model/info").by_the_clock(),
];

const PROVIDER: &[Row] = &[
    row("POST", "/v1/chat/completions"),
    row("POST", "/v1/messages"),
    row("POST", "/v1/completions"),
    row("GET", "/v1/models").by_the_clock(),
];

const ARENA: &[Row] = &[
    row("GET", "/api/info").then(Then::Info),
    row("GET", "/api/projects"),
    row("GET", "/api/projects/may"),
    row("GET", "/api/projects/{id}"),
    row("GET", "/api/projects/{id}/report").query(&["from", "to"]),
    row("GET", "/api/projects/{id}/report/export").query(&["format", "from", "to"]),
    row("GET", "/api/code-arena/me"),
    row("GET", "/api/code-arena/config").by_the_clock(),
    row("GET", "/api/code-arena/settings"),
    row("GET", "/api/code-arena/preferences").by_the_clock(),
    row("GET", "/api/code-arena/capabilities").then(Then::Features),
    row("GET", "/api/code-arena/broadcasts").by_the_clock(),
    row("GET", "/api/code-arena/assistants"),
    row("GET", "/api/code-arena/skills"),
    row("GET", "/api/code-arena/checklists"),
    row("GET", "/api/code-arena/projects").query(&["repo"]),
    row("POST", "/api/code-arena/tokenize"),
    row("POST", "/api/code-arena/laya/check"),
    row("POST", "/api/feedback"),
    row("POST", "/api/chat/attachments").then(Then::NewFile),
    row("GET", "/api/chat/attachments/{file}/content"),
    row("POST", "/api/code-arena/chats").then(Then::NewChat),
    row("GET", "/api/code-arena/chats/{chat}").query(&["limit", "since", "stamp"]).then(Then::Files),
    row("POST", "/api/code-arena/chats/{chat}/messages"),
    row("PUT", "/api/code-arena/chats/{chat}/messages/{id}/feedback"),
    row("POST", "/api/code-arena/chats/{chat}/turn").then(Then::Files),
    row("DELETE", "/api/code-arena/chats/{chat}/turn"),
    row("POST", "/api/code-arena/chats/{chat}/queue/take").then(Then::Files),
    row("POST", "/api/code-arena/chats/{chat}/continued"),
    row("PUT", "/api/code-arena/chats/{chat}/draft"),
    row("GET", "/api/code-arena/chats/{chat}/plan"),
    row("PUT", "/api/code-arena/chats/{chat}/plan"),
    row("GET", "/api/code-arena/chats/{chat}/goal"),
    row("PUT", "/api/code-arena/chats/{chat}/goal"),
    row("PUT", "/api/code-arena/chats/{chat}/project"),
    row("GET", "/api/code-arena/chats/{chat}/project-work"),
    // Its other two change what the project's people share: they would outlive the line.
    row("POST", "/api/code-arena/chats/{chat}/project-work/project_plan"),
    row("GET", "/api/code-arena/chats/{chat}/checklist"),
    row("PUT", "/api/code-arena/chats/{chat}/checklist"),
    row("POST", "/api/code-arena/chats/{chat}/checklist/tick"),
    row("GET", "/api/code-arena/memories").query(&["project"]).with_the_tools(),
    row("POST", "/api/code-arena/memories/recall").with_the_tools(),
];

/// The features whose requests a host is refused, as Arena names them in its own list; `memory` too without the tools.
const NOT_FEATURES: &[&str] = &["history", "checklists.edit", "automation.agents", "automation.scheduled"];

/// Of the headers a host sends, those passed on: to anyone, to a model besides, and to a tool server besides. Arena
/// itself needs none of its own but `X-Requested-With`, which is put on here.
const ASKED: &[&str] = &["content-type", "accept", "accept-encoding"];
const ASKED_OF_MODELS: &[&str] = &["anthropic-version", "x-dashscope-cachecontrol"];
const ASKED_OF_TOOLS: &[&str] = &["mcp-session-id", "mcp-protocol-version", "last-event-id", "core-intel-scope"];
/// Of the headers of an answer, those the host's clients read; the last is a tool server's.
const ANSWERED: &[&str] = &["content-type", "content-length", "content-encoding", "retry-after", "mcp-session-id"];

/// Whether a header of a host's may go to any service at all: what is on none of the lists is not worth its way.
pub fn may_pass(name: &str) -> bool {
    [ASKED, ASKED_OF_MODELS, ASKED_OF_TOOLS].iter().any(|l| l.contains(&name))
}

/// What no chat is, and what the clients ask about to learn whether an Arena has a feature.
const NOBODY: &str = "00000000-0000-0000-0000-000000000000";

/// What the host is answered in place of what it asked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct No {
    status: u16,
    code: &'static str,
    words: String,
}

impl No {
    fn new(status: u16, code: &'static str, words: impl Into<String>) -> No {
        No { status, code, words: words.into() }
    }

    fn not_from_a_host() -> No {
        No::new(403, "not-from-a-host", NOT_FROM_A_HOST)
    }

    /// As Arena says its own refusals, which the gateway's client reads too.
    fn body(&self) -> Value {
        json!({"status": self.code, "error": self.words})
    }
}

/// A request that may be made, all of it written here.
#[derive(Debug, PartialEq)]
struct Call {
    method: Method,
    /// After the service's own address.
    path: String,
    then: Then,
    by_the_clock: bool,
    headers: Vec<(HeaderName, HeaderValue)>,
}

/// A query's keys and values.
type Query = Vec<(String, String)>;

/// A path's parts as they are meant, and its query. None: spelled in a way none of Code Arena's own is, which may mean
/// one thing here and another there.
fn spelled(path: &str) -> Option<(Vec<String>, Query)> {
    if !path.bytes().all(|b| b.is_ascii_graphic()) || path.contains(['#', '\\']) {
        return None;
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let parts = path.strip_prefix('/')?.split('/').map(|part| {
        let part = decoded(part)?;
        // `/`, `\`, `%` and controls once decoded; `//`, `.` and `..`.
        let odd = part.is_empty() || part == "." || part == "..";
        (!odd && !part.contains(['/', '\\', '%', ';']) && !part.contains(char::is_control)).then_some(part)
    });
    let query = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    Some((parts.collect::<Option<_>>()?, query))
}

fn decoded(part: &str) -> Option<String> {
    let mut out = Vec::with_capacity(part.len());
    let mut bytes = part.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [bytes.next()?, bytes.next()?];
        let hex = std::str::from_utf8(&hex).ok().filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))?;
        out.push(u8::from_str_radix(hex, 16).ok()?);
    }
    String::from_utf8(out).ok()
}

/// Whether a word may stand in a path of ours (a message's id has a `:` in it).
fn an_id(word: &str) -> bool {
    word.len() <= 128 && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
}

/// Whether what a host asks may be asked, and how: nothing is looked at but the lists and what is the host's own.
fn verdict(
    to: &To,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    may: May,
    its: &Mutex<Its>,
) -> Result<Call, No> {
    if may == May::Nothing {
        return Err(No::not_from_a_host());
    }
    let tools = matches!(to, To::ArenaTools | To::CoreIntelTools);
    let (path, then, by_the_clock) = match to {
        _ if tools => {
            // One address, asked as the protocol of tools says.
            if may != May::Tools || !path.is_empty() || !["POST", "GET", "DELETE"].contains(&method) {
                return Err(No::not_from_a_host());
            }
            (String::new(), Then::Nothing, false)
        }
        To::Gateway => listed(GATEWAY, method, path, may, its)?,
        To::Provider(_) => listed(PROVIDER, method, path, may, its)?,
        _ => listed(ARENA, method, path, may, its)?,
    };
    let more: &[&str] = match to {
        To::Gateway | To::Provider(_) => ASKED_OF_MODELS,
        _ if tools => ASKED_OF_TOOLS,
        _ => &[],
    };
    let headers = headers
        .iter()
        .filter(|(n, v)| {
            let n = n.to_ascii_lowercase();
            (ASKED.contains(&n.as_str()) || more.contains(&n.as_str())) && v.len() <= MOST_VALUE
        })
        .filter_map(|(n, v)| Some((n.parse().ok()?, v.parse().ok()?)))
        .collect();
    let method = method.parse().map_err(|_| No::not_from_a_host())?;
    Ok(Call { method, path, then, by_the_clock, headers })
}

fn listed(rows: &[Row], method: &str, path: &str, may: May, its: &Mutex<Its>) -> Result<(String, Then, bool), No> {
    let no = No::not_from_a_host;
    let (parts, query) = spelled(path).ok_or_else(no)?;
    let fits = |r: &&Row| {
        let row: Vec<&str> = r.path.split('/').skip(1).collect();
        row.len() == parts.len()
            && row.iter().zip(&parts).all(|(r, p)| if r.starts_with('{') { an_id(p) } else { r == p })
    };
    let Some(row) = rows.iter().find(|r| r.method == method && fits(r)) else {
        // Nothing is refused as if this Arena had no such thing; and what a session lets go of when it is refused once
        // (a plan or a goal taken off, the list of chats) is refused as a request that does not hold.
        let own = parts.starts_with(&["api".into(), "code-arena".into(), "chats".into()]);
        let let_go = method == "DELETE" || (method == "GET" && parts.len() == 3);
        return Err(if own && let_go { No { status: 400, ..no() } } else { no() });
    };
    if row.tools && may != May::Tools {
        return Err(no());
    }
    let mut seen = HashSet::new();
    for (k, v) in &query {
        if !row.query.contains(&k.as_str()) || !seen.insert(k) || v.len() > MOST_VALUE {
            return Err(no());
        }
    }
    let its = its.lock().unwrap_or_else(PoisonError::into_inner);
    for (r, p) in row.path.split('/').skip(1).zip(&parts) {
        let theirs = match r {
            "{chat}" => its.chats.contains(p) || (p == NOBODY && method == "GET"),
            "{file}" => its.files.contains(p),
            _ => true,
        };
        if !theirs {
            return Err(No::new(403, "not-from-a-host", NOT_ITS_CHAT));
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if !query.is_empty() {
        out.push('?');
        out.push_str(&url::form_urlencoded::Serializer::new(String::new()).extend_pairs(&query).finish());
    }
    Ok((out, row.then, row.by_the_clock))
}

/// What in Arena is this host's.
#[derive(Default)]
struct Its {
    chats: HashSet<String>,
    files: HashSet<String>,
}

/// The files the messages of an answer name.
fn files_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Array(a) => a.iter().for_each(|v| files_in(v, out)),
        Value::Object(o) => {
            for (k, v) in o {
                if k == "attachments" {
                    let ids = v.as_array().into_iter().flatten().filter_map(|a| a["id"].as_str());
                    out.extend(ids.filter(|i| an_id(i)).map(str::to_string));
                } else {
                    files_in(v, out);
                }
            }
        }
        _ => {}
    }
}

/// One window's exit.
pub struct Exit {
    own: Own,
    /// The host's label, and the data folder where its chats are kept.
    host: String,
    data: PathBuf,
    its: Mutex<Its>,
    may: Mutex<May>,
    asked: AtomicU64,
    under_way: Arc<tokio::sync::Semaphore>,
    /// The most data of a request, and of an answer.
    most: u64,
    /// What the log was told the host asked that it may not.
    said: Mutex<HashSet<String>>,
}

impl Exit {
    pub fn new(own: Own, host: String, data: PathBuf) -> Exit {
        let chats = crate::remote::known::of(&data, &host).chats.into_iter().collect();
        Exit {
            own,
            host,
            data,
            its: Mutex::new(Its { chats, files: HashSet::new() }),
            may: Mutex::new(May::Nothing),
            asked: AtomicU64::new(0),
            under_way: Arc::new(tokio::sync::Semaphore::new(MOST_ASKED)),
            most: MOST_BODY,
            said: Mutex::default(),
        }
    }

    pub fn lets(&self, may: May) {
        *self.may.lock().unwrap_or_else(PoisonError::into_inner) = may;
    }

    pub fn may(&self) -> May {
        *self.may.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How much the host asked since the window opened, but for what a session asks by the clock.
    pub fn asked(&self) -> u64 {
        self.asked.load(Ordering::Relaxed)
    }

    /// The chat is this host's from now on: made there, or opened by the person in the window.
    pub fn has_chat(&self, id: &str) {
        if !an_id(id) || !self.its.lock().unwrap_or_else(PoisonError::into_inner).chats.insert(id.to_string()) {
            return;
        }
        let (data, host, id) = (self.data.clone(), self.host.clone(), id.to_string());
        let keep = move || {
            if let Err(e) = crate::remote::known::change(&data, &host, |k| k.has_chat(&id)) {
                crate::log::line(&format!("a chat of {host}'s could not be kept as its own: {e}"));
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(keep)),
            Err(_) => keep(),
        }
    }

    /// Whether the tools alone are what a request lacks.
    fn with_the_tools(&self, to: &To, method: &str, path: &str) -> bool {
        verdict(to, method, path, &[], May::Tools, &self.its).is_ok()
    }

    /// The log's line for a request that was refused, where one is due: each different one once, [`MOST_SAID`] of them
    /// for a window, and none for what only lacks the tools (`tools`): a host's own program asks that as it begins,
    /// and would use up what is there to be seen.
    fn odd(&self, method: &str, path: &str, tools: bool) -> Option<String> {
        if tools {
            return None;
        }
        let what: String = path.split('?').next().unwrap_or("").chars().take(120).collect();
        let what = format!("{} {}", crate::remote_face::plain(method), crate::remote_face::plain(&what));
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if said.len() >= MOST_SAID || !said.insert(what.clone()) {
            return None;
        }
        let last = if said.len() == MOST_SAID { ", and no more of them are" } else { "" };
        Some(format!("{} asked what a host may not ({what}): refused, and said once{last}", self.host))
    }

    /// What the host opened a channel for, once: a request of `ask` (`{to, method, path, headers, length?}`), its body
    /// on the channel, answered there.
    pub async fn serve(&self, ask: &Value, ch: Channel) {
        let Channel { tx, rx } = ch;
        // The rest of a request that is answered already is read and dropped: the answer is still on its way.
        let mut rx = Some(rx);
        if let Err((no, mut tx)) = self.answer(ask, tx, &mut rx).await {
            tx.head(&json!({"status": no.status, "headers": [["content-type", "application/json"]]}));
            let _ = tx.send(no.body().to_string().into()).await;
            tx.end();
        }
        if let Some(mut rx) = rx {
            while !matches!(rx.next().await, Got::Error(_) | Got::Cut) {}
        }
    }

    async fn answer(&self, ask: &Value, tx: Tx, rx: &mut Option<Rx>) -> Result<(), (No, Tx)> {
        macro_rules! or_no {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(no) => return Err((no, tx)),
                }
            };
        }
        let Ok(_turn) = self.under_way.clone().try_acquire_owned() else {
            return Err((No::new(429, "too-many", format!("More than {MOST_ASKED} requests at once.")), tx));
        };
        let may = self.may();
        let to = ask["to"].as_str().and_then(To::named);
        let headers: Vec<(String, String)> = serde_json::from_value(ask["headers"].clone()).unwrap_or_default();
        let (method, path) = (ask["method"].as_str().unwrap_or(""), ask["path"].as_str().unwrap_or(""));
        let looked = to.clone().ok_or_else(No::not_from_a_host);
        let looked = looked.and_then(|to| Ok((verdict(&to, method, path, &headers, may, &self.its)?, to)));
        if looked.is_err() {
            // What the tools would let is asked by its own program too, whether or not they are let.
            let tools = may == May::Models && to.as_ref().is_some_and(|to| self.with_the_tools(to, method, path));
            if let Some(words) = self.odd(method, path, tools) {
                crate::log::line(&words);
            }
        }
        let (call, to) = or_no!(looked);
        let length = ask["length"].as_u64();
        if length.is_some_and(|n| n > self.most) {
            return Err((too_large(), tx));
        }
        if !call.by_the_clock {
            self.asked.fetch_add(1, Ordering::Relaxed);
        }
        // The sign-in as it is now, looked at for each request.
        let own = self.own.clone();
        let made = tokio::task::spawn_blocking(move || {
            let request = asked_of(&own.now(), &to, &call)?;
            let at = request.try_clone().and_then(|r| Some(r.build().ok()?.url().clone()));
            Ok((request, at, call.method, call.then))
        });
        let made = made.await.unwrap_or_else(|_| Err(No::new(502, "not-reached", "It could not be asked.")));
        let (mut request, at, method, then) = or_no!(made);
        let over = Arc::new(AtomicBool::new(false));
        if matches!(method, Method::POST | Method::PUT)
            && let Some(rx) = rx.take()
        {
            if let Some(n) = length {
                request = request.header(reqwest::header::CONTENT_LENGTH, n);
            }
            request = request.body(passed_on(rx, self.most, over.clone()));
        }
        // The host may give the request up at any time.
        let watch = tx.watch();
        let answered = tokio::select! {
            a = request.send() => a,
            () = watch.given_up() => return Ok(()),
        };
        let res = match answered {
            Ok(r) => r,
            Err(_) if over.load(Ordering::SeqCst) => return Err((too_large(), tx)),
            Err(e) => {
                let words = format!("asked from the window's computer: {}", ca_net::explain(&e));
                return Err((No::new(502, "not-reached", words), tx));
            }
        };
        // (The client that finds Core Intel at Arena's address follows one by itself.)
        if res.status().is_redirection() || at.as_ref() != Some(res.url()) {
            let words = "The answer was a redirect, which is not followed for a host.";
            return Err((No::new(502, "redirect", words), tx));
        }
        tokio::select! {
            r = self.send_back(res, then, tx) => r,
            () = watch.given_up() => Ok(()),
        }
    }

    async fn send_back(&self, res: reqwest::Response, then: Then, mut tx: Tx) -> Result<(), (No, Tx)> {
        let status = res.status();
        let mut headers = answered_with(res.headers());
        let mut left = self.most;
        let mut body = res.bytes_stream();
        if then == Then::Nothing || !status.is_success() {
            tx.head(&json!({"status": status.as_u16(), "headers": headers}));
            while let Some(piece) = body.next().await {
                match piece {
                    Ok(p) if p.len() as u64 <= left => {
                        left -= p.len() as u64;
                        if tx.send(p).await.is_err() {
                            return Ok(());
                        }
                    }
                    Ok(_) => {
                        tx.error("large");
                        return Ok(());
                    }
                    Err(_) => {
                        tx.error("cut");
                        return Ok(());
                    }
                }
            }
            tx.end();
            return Ok(());
        }
        // Read whole here first: something in it is this computer's to know.
        let mut all = Vec::new();
        while let Some(piece) = body.next().await {
            match piece {
                Ok(p) if (all.len() + p.len()) as u64 <= self.most => all.extend_from_slice(&p),
                Ok(_) => return Err((No::new(502, "large", "The answer is larger than a host is sent."), tx)),
                Err(e) => return Err((No::new(502, "cut", ca_net::explain(&e).to_string()), tx)),
            }
        }
        if let Ok(mut v) = serde_json::from_slice::<Value>(&all)
            && self.learned(then, &mut v)
        {
            all = v.to_string().into_bytes();
            headers.retain(|(n, _)| n != "content-length");
        }
        tx.head(&json!({"status": status.as_u16(), "headers": headers}));
        if tx.send(all.into()).await.is_ok() {
            tx.end();
        }
        Ok(())
    }

    /// What an answer says that is this computer's to know. True: it was changed.
    fn learned(&self, then: Then, v: &mut Value) -> bool {
        let id = || v["id"].as_str().filter(|i| an_id(i)).map(str::to_string);
        match then {
            Then::NewChat => id().into_iter().for_each(|i| self.has_chat(&i)),
            Then::NewFile | Then::Files => {
                let mut files: Vec<String> = Vec::new();
                if then == Then::NewFile {
                    files.extend(id())
                } else {
                    files_in(v, &mut files)
                }
                self.its.lock().unwrap_or_else(PoisonError::into_inner).files.extend(files);
            }
            Then::Info => {
                if let Ok(info) = serde_json::from_value(v.clone()) {
                    crate::core_intel::keep_for(&self.data, self.own.now().connection.url.as_deref(), &info);
                }
            }
            Then::Features => {
                let tools = self.may() == May::Tools;
                if let Some(names) = v.get_mut("features").and_then(Value::as_array_mut) {
                    names.retain(|n| {
                        let n = n.as_str().unwrap_or("");
                        !NOT_FEATURES.contains(&n) && (tools || n != "memory")
                    });
                    return true;
                }
            }
            Then::Nothing => {}
        }
        false
    }
}

fn too_large() -> No {
    No::new(413, "too-large", format!("A request of more than {} MB is not sent.", MOST_BODY / (1024 * 1024)))
}

/// The request itself: this computer's address for `to`, its client and its key.
fn asked_of(signed: &Signed, to: &To, call: &Call) -> Result<reqwest::RequestBuilder, No> {
    let c = &signed.connection;
    let signed_out = || No::new(401, "signed-out", "The window's computer is not signed in to Arena any more.");
    let nowhere = |what: &str| No::new(502, "no-address", format!("The window's computer knows no address of {what}."));
    let unmade = |e: ca_net::NetError| No::new(502, "not-reached", format!("asked from the window's computer: {e}"));
    let key = c.api_key.as_ref().filter(|_| c.signed_in());
    let mut client = signed.client().map_err(unmade)?;
    let mut headers = HeaderMap::new();
    let base = match to {
        To::Provider(name) => {
            let (p, key) = signed.provider(name).ok_or_else(|| {
                No::new(404, "no-provider", format!("The window's computer has no provider {name} any more."))
            })?;
            let (header, value) = match p.kind {
                ca_llm::providers::Kind::Anthropic => ("x-api-key", key.expose().to_string()),
                ca_llm::providers::Kind::OpenAi => ("authorization", format!("Bearer {}", key.expose())),
            };
            headers.insert(header, secret(&value)?);
            let request = client.request(call.method.clone(), format!("{}{}", p.url, call.path));
            return Ok(request.headers(call.headers.iter().cloned().collect()).headers(headers));
        }
        To::Gateway => c.gateway_url().ok_or_else(|| nowhere("the gateway"))?,
        To::Arena => c.url.clone().ok_or_else(signed_out)?,
        To::ArenaTools => c.mcp_url().ok_or_else(signed_out)?,
        To::CoreIntelTools => {
            let (url, by) = signed.core_intel().map_err(unmade)?;
            if let Some(by) = by {
                client = by;
            }
            url.ok_or_else(|| nowhere("Core Intel"))?
        }
    };
    let key = key.ok_or_else(signed_out)?;
    headers.insert("authorization", secret(&format!("Bearer {}", key.expose()))?);
    if *to == To::Arena {
        headers.insert("x-requested-with", HeaderValue::from_static("code-arena"));
    }
    let request = client.request(call.method.clone(), format!("{}{}", base.trim_end_matches('/'), call.path));
    // Ours last: they take the place of any of the same name.
    Ok(request.headers(call.headers.iter().cloned().collect()).headers(headers))
}

fn secret(value: &str) -> Result<HeaderValue, No> {
    let mut v = HeaderValue::from_str(value)
        .map_err(|_| No::new(401, "signed-out", "The window's computer has a key that cannot be sent."))?;
    v.set_sensitive(true);
    Ok(v)
}

fn answered_with(headers: &HeaderMap) -> Vec<(String, String)> {
    let one = |n: &str| headers.get(n)?.to_str().ok().map(str::to_string);
    let all = ANSWERED.iter().filter_map(|n| Some((n.to_string(), one(n)?)));
    all.filter(|(_, v)| v.len() <= MOST_VALUE).collect()
}

/// A request's body as it comes on the channel.
fn passed_on(mut rx: Rx, most: u64, over: Arc<AtomicBool>) -> reqwest::Body {
    let (piece, pieces) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::spawn(async move {
        let mut piece = Some(piece);
        let mut left = most;
        // To the channel's end, whatever became of the request: a server that has answered reads no more of its body,
        // and the answer is still on its way.
        loop {
            let (said, last) = match rx.next().await {
                Got::Data(d) if d.len() as u64 > left => {
                    over.store(true, Ordering::SeqCst);
                    left = 0;
                    (Err(std::io::Error::other("too large")), true)
                }
                Got::Data(d) => {
                    left -= d.len() as u64;
                    (Ok(d), false)
                }
                Got::End => {
                    piece = None;
                    continue;
                }
                Got::Head(_) => continue,
                Got::Error(_) | Got::Cut => {
                    if let Some(p) = piece {
                        let _ = p.send(Err(std::io::Error::other("given up"))).await;
                    }
                    return;
                }
            };
            if let Some(p) = &piece {
                let _ = p.send(said).await;
            }
            if last {
                piece = None;
            }
        }
    });
    reqwest::Body::wrap_stream(futures_util::stream::unfold(
        pieces,
        |mut p| async move { p.recv().await.map(|i| (i, p)) },
    ))
}

#[cfg(test)]
#[path = "exit_tests.rs"]
mod tests;
