//! Arena's own way, with no computer: signing in ([`signin`]), its address and certificate in somebody's own network
//! ([`connect`], [`cert`]), its chats ([`chats`]), a message and its answer
//! ([`answer`]), and here how an Arena is reached and who holds the key while it is used.
//!
//! The key lies on the disk only as bytes the keystore closed. It is opened when Arena is first needed, and let go
//! [`Times::let_go`] after the last request, or at once when the app locks or goes behind with no answer under way.

pub mod answer;
pub mod cert;
pub mod chats;
pub mod connect;
mod look;
pub mod signin;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ca_arena::ArenaClient;
use ca_core::Secret;
use ca_llm::Gateway;
use ca_net::NetError;
use ca_net::way::{self, System, Way};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::words;
use crate::{Core, held};
use chats::ChatError;

pub const PAGE: &[&str] = &["arena_models", "arena_new", "arena_model", "arena_again", "arena_keep"];

/// How long things take or wait. The tests have shorter ones.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Times {
    /// The clients are let go this long after the last request.
    pub let_go: Duration,
    /// Signing in waits this long for a code, or for a look at a certificate.
    pub person: Duration,
    /// What came of an answer is written down this often, and Arena is given it as a draft this often.
    pub keep: Duration,
    pub draft: Duration,
    /// A held turn is held anew (Arena lets go of it after 90 s).
    pub renew: Duration,
    /// The first wait before something is tried again; each next one is twice as long.
    pub again: Duration,
    /// The list is asked for this often while Arena does not say by itself what changed, or a chat is looked at.
    pub look: Duration,
    /// Changes that come within this are one.
    pub together: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times {
            let_go: Duration::from_secs(120),
            person: Duration::from_secs(300),
            keep: Duration::from_secs(1),
            draft: Duration::from_secs(5),
            renew: Duration::from_secs(30),
            again: Duration::from_secs(1),
            look: Duration::from_secs(20),
            together: Duration::from_millis(500),
        }
    }
}

/// What is held in memory: the clients while they are used, the answers that come, who holds which chat.
#[derive(Default)]
pub struct Arena {
    pub(crate) times: Times,
    state: Mutex<State>,
    /// One opens the key at a time.
    opening: tokio::sync::Mutex<()>,
    /// Who is signed in is written down, or taken off the disk, by one at a time.
    accounts: tokio::sync::Mutex<()>,
    /// The kept copy is written by one at a time, so that what is written last is what is true.
    writes: tokio::sync::Mutex<()>,
    /// What was kept before a kill, read once.
    loaded: tokio::sync::OnceCell<()>,
    /// What was interrupted is looked at by one at a time.
    settling: tokio::sync::Mutex<()>,
    /// The app went behind or to the front, locked itself, was signed out.
    turned: Notify,
}

#[derive(Default)]
struct State {
    signin: Option<signin::Going>,
    /// Signings-in so far: one that is not the last does nothing more.
    signins: u64,
    /// How often the screen of a sign-in was opened, used or left: a form that was asked for before is not drawn.
    screens: u64,
    account: Seen,
    /// What the person gives on the way to an Arena, and what a computer said of its own.
    given: connect::Given,
    open: Option<Open>,
    /// Somebody waits to let the clients go.
    leaving: bool,
    behind: bool,
    locked: bool,
    /// The list is looked after while the app is in front.
    looking: bool,
    /// See [`answer`]: a chat's turn is held, or let go, by one at a time.
    holding: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Since when Arena does not answer.
    away: Option<i64>,
    /// Arena does not take this phone's key any more.
    refused: bool,
    /// It answered, or was found away, since the engine began or the phone was signed in: until then nobody knows.
    heard: bool,
    chats: HashMap<String, chats::Chat>,
    /// The chat the page shows.
    followed: Option<String>,
    /// Chats held by this phone, and until when (by the wall clock).
    holds: HashMap<String, i64>,
    /// The page's names for the words of new chats, and the row each has once it is made.
    news: HashMap<String, Option<String>>,
    /// Rows something is kept for whose chat the list does not know yet.
    unplaced: Vec<String>,
}

/// Whether the file of the sign-in was read yet, and what was in it.
#[derive(Default)]
enum Seen {
    #[default]
    NotYet,
    Nobody,
    In(Arc<signin::Account>),
}

struct Open {
    clients: Clients,
    used: Instant,
}

/// Who asks Arena and its gateway. Held only while something is asked.
#[derive(Clone)]
pub struct Clients {
    pub arena: ArenaClient,
    pub gateway: Gateway,
}

impl State {
    /// Nobody looks at the app and no answer is under way: then the key is let go at once.
    fn is_idle(&self) -> bool {
        (self.locked || self.behind) && !self.chats.values().any(chats::Chat::runs)
    }
}

impl Arena {
    fn state(&self) -> MutexGuard<'_, State> {
        held(&self.state)
    }

    /// What became of a request: whether Arena answers, and whether it takes this phone's key.
    fn reached(&self, core: &Core, went: Result<(), &ca_arena::ArenaError>) {
        let changed = {
            let mut state = self.state();
            let before = (state.away, state.refused, state.heard);
            state.heard = true;
            match went {
                Err(ca_arena::ArenaError::Net(_)) => {
                    state.away.get_or_insert_with(|| core.clock.now());
                }
                // Any answer is one.
                Err(ca_arena::ArenaError::Key(_)) => (state.away, state.refused) = (None, true),
                Ok(()) => (state.away, state.refused) = (None, false),
                Err(_) => state.away = None,
            }
            before != (state.away, state.refused, state.heard)
        };
        if changed {
            stands_anew(core);
        }
    }

    /// Whether the key is in memory: for the tests of when it is let go.
    #[cfg(test)]
    fn is_open(&self) -> bool {
        self.state().open.is_some()
    }
}

/// How Arena stands, for the line at the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Stands {
    /// The phone is not signed in, or nobody knows yet whether Arena answers.
    Unknown,
    Answers,
    Away(i64),
    /// It does not take this phone's key any more.
    Refuses,
}

/// Whether it was looked who is signed in: before that nobody can say how Arena stands.
pub(crate) fn is_read(core: &Core) -> bool {
    !matches!(core.arena.state().account, Seen::NotYet)
}

/// How Arena stands, for the page's `app_state.arena` and for its line at the top.
pub(crate) fn standing(core: &Core) -> (Value, Stands) {
    let state = core.arena.state();
    let stands = match (&state.account, state.away) {
        (Seen::NotYet | Seen::Nobody, _) => Stands::Unknown,
        _ if state.refused => Stands::Refuses,
        (_, Some(since)) => Stands::Away(since),
        _ if state.heard => Stands::Answers,
        _ => Stands::Unknown,
    };
    (told(&state), stands)
}

fn told(state: &State) -> Value {
    let mut m = json!({"known": matches!(state.account, Seen::In(_))});
    if let Seen::In(a) = &state.account {
        m["name"] = json!(a.place.host());
        if !state.heard {
            m["unheard"] = json!(true);
        }
    }
    if let Some(since) = state.away {
        (m["away"], m["since"]) = (json!(true), json!(since));
    }
    if state.refused {
        m["refused"] = json!(true);
    }
    m
}

/// Whether an answer comes from Arena now, for the lasting notice.
pub(crate) fn answers(core: &Core) -> bool {
    core.arena.state().chats.values().any(chats::Chat::runs)
}

/// Why nothing goes through Arena though it answers and the phone is signed in.
pub fn wrong(core: &Core) -> Option<&'static str> {
    core.arena.state().refused.then_some(words::arena::KEY_REFUSED)
}

/// Why a chat that is in Arena alone takes nothing now.
pub(crate) async fn why_not(core: &Arc<Core>) -> &'static str {
    if signin::account(core).await.is_none() {
        return words::arena::NOT_SIGNED_IN;
    }
    wrong(core).unwrap_or(words::lists::ARENA_AWAY)
}

/// What [`standing`] or [`wrong`] say is another thing now: the page is told how things stand. Never called with
/// Arena's own lock held, as the page's line asks for it.
fn stands_anew(core: &Core) {
    crate::page::state(core);
}

/// The page shows no chat of Arena's any more (`phone_leave`, or a session of the computer's is followed).
pub fn left(core: &Core) -> Option<String> {
    core.arena.state().followed.take()
}

/// The clients, the key opened for them if it is not: what every request begins with. A locked app opens no key; one
/// that is open while an answer comes is used to the answer's end, and for what waits behind it.
pub(crate) async fn clients(core: &Arc<Core>) -> Result<Clients, ChatError> {
    let arena = &core.arena;
    let _one = arena.opening.lock().await;
    {
        let mut state = arena.state();
        if let Some(open) = &mut state.open {
            open.used = Instant::now();
            return Ok(open.clients.clone());
        }
        if state.locked {
            return Err(ChatError::Locked);
        }
    }
    let account = signin::account(core).await.ok_or(ChatError::NotSignedIn)?;
    let clients = open(core, &account).await?;
    let mut state = arena.state();
    // Signed out, signed in anew or locked while the keystore was asked: this key is nobody's any more.
    if state.locked {
        return Err(ChatError::Locked);
    }
    if !matches!(&state.account, Seen::In(now) if Arc::ptr_eq(now, &account)) {
        return Err(ChatError::NotSignedIn);
    }
    state.open = Some(Open { clients: clients.clone(), used: Instant::now() });
    let first = !std::mem::replace(&mut state.leaving, true);
    drop(state);
    if first {
        let own = core.clone();
        core.run(async move { let_go(&own).await });
    }
    Ok(clients)
}

/// Clients with an account's own key, which the keystore opens.
async fn open(core: &Arc<Core>, account: &signin::Account) -> Result<Clients, ChatError> {
    let key = core.calls.open(account.closed.clone()).await.map_err(ChatError::Keystore)?;
    let key = std::str::from_utf8(&key).map(Secret::new).map_err(|_| ChatError::Keystore(crate::No::Fault))?;
    with_key(core, &account.place, key).await
}

/// Clients with this key, made on a thread that may read the phone's certificates.
async fn with_key(core: &Arc<Core>, place: &Place, key: Secret) -> Result<Clients, ChatError> {
    let (own, place) = (core.clone(), place.clone());
    let made = tokio::task::spawn_blocking(move || place.clients(&own, &key)).await;
    let (arena, mut gateway) = made
        .unwrap_or_else(|e| Err(NetError::Other(e.to_string())))
        .map_err(|e| ChatError::Arena(ca_arena::ArenaError::Net(e)))?;
    // A person looks at the phone and waits: soon tried again, and soon said.
    gateway.retries = 2;
    gateway.retry_delay = core.arena.times.again;
    gateway.stall = Duration::from_secs(180);
    Ok(Clients { arena, gateway })
}

/// Lets the clients go once nothing was asked with them for long enough.
async fn let_go(core: &Arc<Core>) {
    let after = core.arena.times.let_go;
    loop {
        let wait = {
            let mut state = core.arena.state();
            let busy = state.looking || state.chats.values().any(chats::Chat::runs);
            match &mut state.open {
                None => {
                    state.leaving = false;
                    return;
                }
                Some(open) if busy => {
                    open.used = Instant::now();
                    after
                }
                Some(open) if open.used.elapsed() >= after => {
                    state.open = None;
                    state.leaving = false;
                    return;
                }
                Some(open) => after.saturating_sub(open.used.elapsed()),
            }
        };
        tokio::time::sleep(wait).await;
    }
}

/// How an Arena is reached.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// `https://DOMAIN`.
    pub url: String,
    /// `https://gateway.DOMAIN`.
    pub gateway: String,
    /// The IP address its two names are at; none: the phone looks the names up.
    pub address: Option<IpAddr>,
    /// The one CA trusted beside the system's, in PEM. A sign-in that 2.13.0 kept may hold the several of a computer's
    /// file.
    pub ca: Option<Vec<u8>>,
    /// A server's own certificate (DER), which counts as exactly that one. Never beside `ca`.
    pub own: Option<Vec<u8>>,
    /// The person set the address, or emptied it: what a computer knows does not change it.
    pub mine_address: bool,
    /// The person gave the certificate, or said yes to it; with no certificate they took it away.
    pub mine_cert: bool,
    /// The computer that knows this Arena, by its name.
    pub from: Option<String>,
}

/// Why a typed address is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoPlace {
    #[error("not an address")]
    NoAddress,
    /// A key would go over the network for everybody to read.
    #[error("not https")]
    Plain,
    /// A number and no name: it has no gateway, and no certificate is made out to it.
    #[error("no name")]
    NoName,
}

/// The host of `https://HOST:PORT/…`, and the port when one is said. Of an address that [`plain`] made, which holds
/// nothing else before its path.
fn host_of(url: &str) -> (&str, Option<u16>) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split('/').next().unwrap_or("");
    // An IPv6 address stands in brackets, and has colons of its own.
    let name = rest.find(']').map_or(0, |at| at + 1);
    match rest[name..].rsplit_once(':') {
        Some((host, port)) => (&rest[..name + host.len()], port.parse().ok()),
        None => (rest, None),
    }
}

/// An address written anew from what the client itself reads in it: its host, its port and its path, so that the name
/// that is shown, looked up and held against the certificate is the one that is asked. None for one with a name and
/// password before the host, or a question or a mark after it: in `https://arena.home:x@elsewhere.example` the part
/// before the `@` only looks like the host.
fn plain(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    let host = url.host_str().filter(|h| !h.is_empty())?;
    let bare = url.username().is_empty() && url.password().is_none() && url.query().is_none();
    if !bare || url.fragment().is_some() || address.contains(['\\', '?', '#', '@']) {
        return None;
    }
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{host}{port}{}", url.scheme(), url.path().trim_end_matches('/')))
}

impl Place {
    /// The name a person knows it by.
    pub fn host(&self) -> &str {
        host_of(&self.url).0
    }

    /// An Arena by its name as it was typed (`llm.example`), or as the computer told it with its gateway.
    pub fn of(url: &str, gateway: Option<&str>) -> Result<Place, NoPlace> {
        let url = ca_settings::connection::normalize_url(url).map_err(|_| NoPlace::NoAddress)?;
        let gateway = gateway.map(str::to_string);
        let known = ca_settings::Connection { url: Some(url.clone()), gateway, ..Default::default() };
        let gateway = known.gateway_url().ok_or(NoPlace::NoName)?;
        if !url.starts_with("https://") || !gateway.starts_with("https://") {
            return Err(NoPlace::Plain);
        }
        let (url, gateway) = plain(&url).zip(plain(&gateway)).ok_or(NoPlace::NoAddress)?;
        Ok(Place { url, gateway, ..Place::default() })
    }

    /// The way there: https alone, no redirect, no proxy, this phone's own certificates and the one that was given for
    /// this Arena. Reads the phone's certificates the first time: not on a thread of the runtime.
    pub fn way(&self, core: &Core) -> Way {
        let names = self.hosts().map(str::to_string);
        Way {
            system: System::Read(core.roots()),
            ca: self.ca.clone(),
            own: self.own.clone(),
            addresses: self.address.map(|a| names.map(|n| (n, a)).into()).unwrap_or_default(),
        }
    }

    /// Who asks this Arena and its gateway with the phone's key, both by the one way. Held only while they are used.
    pub fn clients(&self, core: &Core, key: &Secret) -> Result<(ArenaClient, Gateway), NetError> {
        let http = way::client_for(&self.way(core))?;
        let arena = ArenaClient::with_client(&self.url, Some(key.clone()), http.clone());
        Ok((arena, Gateway::with_client(&self.gateway, key.clone(), http)))
    }
}

/// Once at the engine's start: reads this phone's certificates and makes a client with them, so that a phone whose
/// certificates cannot be read is told so before a password is typed. Then what a kill interrupted is looked at.
pub(crate) async fn begin(core: &Arc<Core>) {
    // Signed out, and killed before the chats were forgotten: they are nobody's here any more.
    if signin::account(core).await.is_none()
        && core.keep.sources().await.is_ok_and(|s| s.iter().any(|(id, _)| id == crate::keep::ARENA))
    {
        chats::forget(core).await;
    }
    chats::load(core).await;
    if !core.setup.certs.is_empty() {
        let own = core.clone();
        let made = tokio::task::spawn_blocking(move || {
            !own.roots().is_empty() && way::client_for(&Place::default().way(&own)).is_ok()
        });
        if !made.await.unwrap_or(false) {
            core.calls.shell(&json!({"type": "show_signin", "state": "ready", "text": words::arena::NO_CERTIFICATES}));
        }
    }
    if signin::account(core).await.is_some() {
        look::after(core);
        answer::settle(core).await;
    }
}

/// The app came to the front or went behind, locked itself, or the network changed: the clients are let go, or what was
/// interrupted is looked at again.
pub async fn shell(core: &Arc<Core>, m: &Value) {
    let arena = &core.arena;
    let again = {
        let mut state = arena.state();
        match m["type"].as_str() {
            Some("shell_front") => state.behind = m["front"] != true,
            Some("shell_locked") => state.locked = m["locked"] == true,
            _ => {}
        }
        // With an answer under way they go once it is over.
        if state.is_idle() {
            state.open = None;
        }
        !state.behind && !state.locked && m["up"] != false
    };
    arena.turned.notify_waiters();
    if again {
        let own = core.clone();
        core.run(async move {
            if signin::account(&own).await.is_some() {
                look::after(&own);
                answer::settle(&own).await;
            }
        });
    }
}

/// [`PAGE`], and `page::ARENA_TOO` for a row that goes through Arena.
pub async fn page(core: &Arc<Core>, m: &Value) {
    chats::load(core).await;
    let own = core.clone();
    let m = m.clone();
    match m["type"].as_str().unwrap_or("") {
        "arena_models" => core.run(async move { chats::models(&own, &m).await }),
        "arena_new" => answer::begin_chat(core, &m).await,
        name => {
            let row = m["row"].as_str().unwrap_or("");
            let Some(chat) = chats::chat_of(core, row) else { return core.note(&m, words::arena::NO_CHAT) };
            match name {
                "arena_model" => chats::choose(core, &chat, &m).await,
                "phone_follow" => chats::follow(core, &chat, &m).await,
                "state" => core.run(async move { chats::state(&own, &chat).await }),
                _ => answer::page(core, &chat, &m).await,
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod places {
    use super::*;

    #[test]
    fn an_arena_is_a_name_and_https() {
        let p = Place::of("llm.example", None).unwrap();
        assert_eq!((p.url.as_str(), p.gateway.as_str()), ("https://llm.example", "https://gateway.llm.example"));
        let p = Place::of("https://llm.example/", Some("https://g.example/v1")).unwrap();
        assert_eq!(p.gateway, "https://g.example");
        assert_eq!(Place::of("http://llm.example", None), Err(NoPlace::Plain));
        assert_eq!(Place::of("192.168.1.20", None), Err(NoPlace::NoName));
        assert_eq!(Place::of("https://", None), Err(NoPlace::NoAddress));
    }

    /// What stands before an `@` is not the host, whatever it looks like: the client would ask the one after it, and
    /// the name before it would be shown and held against the certificate.
    #[test]
    fn an_address_that_names_one_host_and_asks_another_is_none() {
        let honest = "https://gateway.arena.home";
        for url in [
            "https://arena.home:x@elsewhere.example",
            "https://arena.home:443@elsewhere.example",
            "https://arena.home@elsewhere.example",
            "arena.home:x@elsewhere.example",
            "https://arena.home\\@elsewhere.example",
            "https://arena.home?@elsewhere.example",
            "https://arena.home#@elsewhere.example",
        ] {
            assert_eq!(Place::of(url, None), Err(NoPlace::NoAddress), "{url}");
            assert_eq!(Place::of(url, Some(honest)), Err(NoPlace::NoAddress), "{url}");
            let gateway = url.replace("arena.home", "gateway.arena.home");
            let why = if gateway.starts_with("https://") { NoPlace::NoAddress } else { NoPlace::Plain };
            assert_eq!(Place::of("arena.home", Some(&gateway)), Err(why), "{gateway}");
        }
    }

    /// The names that are shown and held against the certificate are the ones the client asks.
    #[test]
    fn the_names_of_an_arena_are_those_its_client_asks() {
        for (url, gateway, hosts) in [
            ("Arena.Home:8443/", None, ["arena.home", "gateway.arena.home"]),
            ("https://arena.home/", Some("https://[fd00::5]/v1"), ["arena.home", "[fd00::5]"]),
            ("https://arena.home", Some("https://[fd00::5]:8443"), ["arena.home", "[fd00::5]"]),
            ("https://b\u{fc}cher.example", None, ["xn--bcher-kva.example", "gateway.xn--bcher-kva.example"]),
        ] {
            let p = Place::of(url, gateway).unwrap();
            assert_eq!(p.hosts(), hosts, "{url}");
            for (address, host) in [&p.url, &p.gateway].into_iter().zip(hosts) {
                let asked = url::Url::parse(address).unwrap();
                assert_eq!(asked.host_str(), Some(host), "{address}");
                assert_eq!(asked.port(), host_of(address).1, "{address}");
            }
        }
        let p = Place::of("https://arena.home:8443/", Some("https://g.example/llm/v1")).unwrap();
        assert_eq!((p.url.as_str(), p.gateway.as_str()), ("https://arena.home:8443", "https://g.example/llm"));
    }
}
