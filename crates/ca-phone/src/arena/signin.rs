//! Signing in to Arena with a password and a second factor, or with a key made there and pasted; the key's own limits;
//! a CA nobody here knows; the key kept closed ([`Folder::arena`](crate::Folder::arena)) and taken back.
//!
//! One signing-in is one piece of work that waits where a person is asked: for a code, or for their look at a
//! certificate. Until then the password lies in memory alone. Before a CA is trusted, nothing goes to that Arena but a
//! TLS handshake that ends without a request.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_arena::ArenaError;
use ca_arena::signin::{KeyLimits, PasswordSignIn, Step};
use ca_core::{Secret, durable};
use ca_net::{NetError, way};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest as _;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::cert::{Cert, Counts};
use super::connect::{self, from_computer};
use super::{Place, Seen, chats, clients, look};
use crate::words::arena as words;
use crate::{Core, Zeroizing, held};

/// What a key made here may do at most, unless the person says another budget.
const REQUESTS: u32 = 20;
const BUDGET: f64 = 10.0;
/// A key's name has at most this many characters in Arena.
const NAME: usize = 80;
/// How long the computer, a handshake, or the revoking of a key is waited for.
const SOON: Duration = Duration::from_secs(15);

/// Who is signed in: what is in `arena.wrapped`, and the certificate beside it.
#[derive(Debug, Clone)]
pub struct Account {
    pub place: Place,
    pub user: Option<String>,
    /// The key's name in Arena, of one made here.
    pub key_name: Option<String>,
    /// The key as the keystore closed it.
    pub closed: Vec<u8>,
}

/// `arena.wrapped`.
#[derive(Serialize, Deserialize)]
struct Written {
    /// 1: as 2.13.0 wrote it, with no number of the certificate: the file beside it is that sign-in's, whichever it is.
    /// 2: a sign-in without a number has no certificate.
    v: u32,
    url: String,
    gateway: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    address: Option<IpAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    closed: String,
    /// The number of the file beside it. Another one was half changed when the app was killed, and counts for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cert: Option<String>,
    /// It is a server's own, and no CA.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    own: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mine_address: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mine_cert: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
}

/// What the person says while a signing-in waits.
enum Said {
    Code(Secret),
    Ca { sha256: String, trust: bool },
}

/// The signing-in that is under way.
pub(super) struct Going {
    says: UnboundedSender<Said>,
    /// Its key is being written down: it is gone through with, whatever the person does now.
    kept: bool,
    /// The person left its screen after that: nothing of it is told any more.
    left: bool,
}

enum With {
    Password { user: String, password: Secret, budget: f64 },
    Key(Secret),
}

/// Why a signing-in ended: a sentence, or none when another one took its place.
enum End {
    Text(String),
    Quiet,
}

impl From<&str> for End {
    fn from(text: &str) -> End {
        End::Text(text.to_string())
    }
}

fn show(core: &Core, state: &str, text: Option<&str>) {
    core.calls.shell(&json!({"type": "show_signin", "state": state, "text": text}));
}

/// What signing-in number `number` has for the shell: told while it is the last and its screen is there, and looked at
/// and told under the one lock, so that nothing of it comes after the shell said that the person left.
fn tell(core: &Core, number: u64, m: &Value) {
    let state = core.arena.state();
    if state.signins == number && !state.signin.as_ref().is_some_and(|g| g.left) {
        core.calls.shell(m);
    }
}

fn at(core: &Core, number: u64, state: &str, text: Option<&str>) {
    tell(core, number, &json!({"type": "show_signin", "state": state, "text": text}));
}

/// `shell_signin`, `shell_signin_code`, `shell_key`, `shell_ca`. `secret` is overwritten when it is dropped.
pub async fn shell(core: &Arc<Core>, m: &Value, secret: Option<Zeroizing<Vec<u8>>>) {
    let secret = secret.and_then(|s| std::str::from_utf8(&s).ok().map(|s| Secret::new(s.trim_matches(['\r', '\n']))));
    let with = match m["type"].as_str() {
        Some("shell_signin_code") => {
            if !secret.is_some_and(|code| say(core, Said::Code(code))) {
                show(core, "failed", Some(words::NOBODY_SIGNS_IN));
            }
            return;
        }
        Some("shell_ca") => {
            let sha256 = m["sha256"].as_str().unwrap_or("").to_string();
            say(core, Said::Ca { sha256, trust: m["trust"] == true });
            return;
        }
        Some("shell_key") => match secret.filter(|k| is_a_key(k.expose())) {
            Some(key) => With::Key(key),
            None => return show(core, "failed", Some(words::NO_KEY)),
        },
        _ => {
            let user = m["user"].as_str().unwrap_or("").trim().to_string();
            let Some(password) = secret.filter(|p| !p.is_empty() && !user.is_empty()) else {
                return show(core, "failed", Some(words::NO_PASSWORD));
            };
            let budget = m["budget"].as_f64().unwrap_or(BUDGET);
            if budget <= 0.0 {
                return show(core, "failed", Some(words::BAD_BUDGET));
            }
            With::Password { user, password, budget }
        }
    };
    let (says, said) = unbounded_channel();
    let number = {
        let mut state = core.arena.state();
        state.signins += 1;
        state.screens += 1;
        // One before it that still waits for the person ends here, as nobody can say anything to it any more.
        state.signin = Some(Going { says, kept: false, left: false });
        state.signins
    };
    at(core, number, "working", None);
    let (own, m) = (core.clone(), m.clone());
    core.run(async move {
        let ended = sign_in(&own, &m, with, said, number).await;
        match &ended {
            Ok(text) => at(&own, number, "done", *text),
            Err(End::Text(text)) => at(&own, number, "failed", Some(text)),
            Err(End::Quiet) => {}
        }
        {
            let mut state = own.arena.state();
            if state.signins == number {
                state.signin = None;
            }
        }
        if ended.is_ok() {
            // Who is signed in stands in the settings too.
            crate::page::settings(&own).await;
            chats::load(&own).await;
            look::after(&own);
        }
    });
}

/// The person left the screen of a sign-in (`shell_signin_end`): the one under way is given up. What it waits for ends,
/// a key Arena makes for it all the same is taken back there ([`keep`]), and nothing more is told of it. One whose key
/// is being written down is gone through with.
pub(crate) fn end(core: &Core) {
    let mut state = core.arena.state();
    state.screens += 1;
    state.given.leave();
    match &mut state.signin {
        Some(going) if going.kept => going.left = true,
        Some(_) => {
            state.signins += 1;
            state.signin = None;
        }
        None => {}
    }
}

/// Handed to the signing-in that waits; whether there is one.
fn say(core: &Core, said: Said) -> bool {
    core.arena.state().signin.as_ref().is_some_and(|g| g.says.send(said).is_ok())
}

fn is_last(core: &Core, number: u64) -> bool {
    core.arena.state().signins == number
}

/// A key goes into a header: one word of plain signs.
fn is_a_key(key: &str) -> bool {
    (8..=512).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

async fn sign_in(
    core: &Arc<Core>,
    m: &Value,
    with: With,
    mut said: UnboundedReceiver<Said>,
    number: u64,
) -> Result<Option<&'static str>, End> {
    let mut place = connect::place(core, m).await.map_err(End::Text)?;
    // The person gave it for this very sign-in: when another one answers that is said, and none is offered in its place.
    let given = m["cert"].as_str().is_some_and(connect::is_a_number);
    let (key, user, key_name) = match with {
        With::Password { user, password, budget } => {
            let web = loop {
                let web = web(core, &place).await?;
                match web.password(&user, &password).await {
                    Ok(Step::SignedIn) => break web,
                    Ok(Step::SecondFactor) => {
                        second_factor(core, &web, &mut said, number).await?;
                        break web;
                    }
                    Err(ArenaError::Net(NetError::Certificate { .. })) => {
                        looked_at(core, &mut place, &mut said, number, given).await?;
                    }
                    Err(e) => return Err(words::signin(&e, false).into()),
                }
            };
            drop(password);
            // Another signing-in began, or somebody signed out: no key is made for this one.
            if !is_last(core, number) {
                return Err(End::Quiet);
            }
            let limits = KeyLimits { requests_per_minute: Some(REQUESTS), monthly_budget: Some(budget) };
            let machine = machine(core).await;
            let key = web.make_key_with(&machine, limits).await.map_err(|e| End::from(words::signin(&e, false)))?;
            (key, user, Some(PasswordSignIn::key_name(&machine)))
        }
        With::Key(key) => loop {
            let with = super::with_key(core, &place, key.clone()).await.map_err(|e| End::from(words::chat(&e)))?;
            match with.arena.me().await {
                Ok(me) => break (key, me.user_name, None),
                Err(ArenaError::Net(NetError::Certificate { .. })) => {
                    looked_at(core, &mut place, &mut said, number, given).await?;
                }
                Err(e) => return Err(words::pasted(&e).into()),
            }
        },
    };
    keep(core, place, user, key_name.clone(), &key, number).await?;
    let clients = clients(core).await.map_err(|e| End::from(words::chat(&e)))?;
    let answers = tokio::time::timeout(SOON, clients.gateway.models()).await.is_ok_and(|m| m.is_ok());
    Ok(match (answers, key_name) {
        (false, _) => Some(words::NO_GATEWAY),
        (true, None) => Some(words::SET_A_LIMIT),
        (true, Some(_)) => None,
    })
}

/// The form of the sign-in with what the phone was signed in to, else with what the paired computer knows, so that only
/// name and password are typed.
pub async fn form(core: &Arc<Core>) {
    let screen = {
        let mut state = core.arena.state();
        state.screens += 1;
        state.screens
    };
    let computer = from_computer(core).await;
    let before = account(core).await;
    let known = connect::known(computer.as_ref(), before.as_ref().map(|a| &a.place));
    let mut m = known.map_or(json!({}), |p| {
        let mut m = connect::told(&p, computer.as_ref());
        m["url"] = json!(p.url);
        m
    });
    (m["type"], m["state"]) = (json!("show_signin"), json!("ready"));
    // The computer may take its time: by now the person may have typed it all, or left.
    let state = core.arena.state();
    if state.screens == screen {
        core.calls.shell(&m);
    }
}

/// Who is signed in, for the shell's settings (`show_settings.arena`): never the key.
pub async fn settings(core: &Arc<Core>) -> Option<Value> {
    let a = account(core).await?;
    let computer = core.arena.state().given.computer.clone();
    let mut m = connect::told(&a.place, computer.as_ref());
    (m["url"], m["user"], m["key"]) = (json!(a.place.url), json!(a.user), json!(a.key_name));
    Some(m)
}

/// Who signs in as Arena's own page does: with cookies that live as long as it, and no key.
async fn web(core: &Arc<Core>, place: &Place) -> Result<PasswordSignIn, End> {
    let (own, place) = (core.clone(), place.clone());
    let make = move || {
        way::client_for_with_cookies(&place.way(&own)).map(|http| PasswordSignIn::with_client(&place.url, http))
    };
    let made = tokio::task::spawn_blocking(make).await.unwrap_or_else(|e| Err(NetError::Other(e.to_string())));
    made.map_err(|e| words::net(&e).into())
}

/// The next thing the person says, waited for as long as somebody may look at a phone.
async fn asked(core: &Core, said: &mut UnboundedReceiver<Said>) -> Result<Said, End> {
    match tokio::time::timeout(core.arena.times.person, said.recv()).await {
        Ok(Some(s)) => Ok(s),
        Ok(None) => Err(End::Quiet),
        Err(_) => Err(words::TOO_LATE.into()),
    }
}

/// The code, asked for until it is right or Arena takes no more.
async fn second_factor(
    core: &Core,
    web: &PasswordSignIn,
    said: &mut UnboundedReceiver<Said>,
    number: u64,
) -> Result<(), End> {
    let mut text = words::CODE;
    loop {
        at(core, number, "code", Some(text));
        let code = loop {
            if let Said::Code(code) = asked(core, said).await? {
                break code;
            }
        };
        at(core, number, "working", None);
        match web.code(&code).await {
            Ok(()) => return Ok(()),
            Err(e) if words::signin(&e, true) == words::WRONG_CODE => text = words::WRONG_CODE,
            Err(e) => return Err(words::signin(&e, true).into()),
        }
    }
}

// ---- the key ----

/// What this phone is called in Arena, in the name of its key: `Pixel 8 3fa9 (phone)`. The four signs tell two phones
/// of one name apart, as a key is found again by its name alone.
async fn machine(core: &Arc<Core>) -> String {
    let id = mark(core).await;
    let end = format!(" {} (phone)", &id[..4]);
    let room = NAME - PasswordSignIn::key_name(&end).encode_utf16().count();
    let mut name = String::new();
    for c in core.setup.name.chars().filter(|c| !c.is_control()) {
        if name.encode_utf16().count() + c.len_utf16() > room {
            break;
        }
        name.push(c);
    }
    format!("{}{end}", name.trim())
}

/// This phone's own mark: sixteen signs, made once and kept. What it writes in a chat is known by it.
pub(super) async fn mark(core: &Arc<Core>) -> String {
    let _one = core.arena.writes.lock().await;
    if let Ok(Some(mark)) = core.keep.fact("arena.mark").await
        && mark.len() == 16
        && mark.is_ascii()
    {
        return mark;
    }
    let mut bytes = [0u8; 8];
    // Where the system gives no random bytes, the time tells two phones apart too.
    if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).is_err() {
        bytes = core.clock.now().to_be_bytes();
        bytes.reverse();
    }
    let mark = hex(&bytes);
    let _ = core.keep.set_fact("arena.mark", &mark).await;
    mark
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The key closed and written down, and the one before it taken back. A key made here that cannot be kept is taken
/// back at once: nobody would know of it.
async fn keep(
    core: &Arc<Core>,
    place: Place,
    user: String,
    key_name: Option<String>,
    key: &Secret,
    number: u64,
) -> Result<(), End> {
    let kept = async {
        let closed = core.calls.close(Zeroizing::new(key.expose().as_bytes().to_vec())).await;
        let closed = closed.map_err(|_| End::from(words::KEYSTORE))?;
        // From here to where it is known in memory nobody signs out: one who wants to finds this account then.
        let _one = core.arena.accounts.lock().await;
        let before = account(core).await;
        {
            let mut state = core.arena.state();
            let last = state.signins == number;
            match &mut state.signin {
                Some(going) if last => going.kept = true,
                _ => return Err(End::Quiet),
            }
        }
        let account = Account { place: place.clone(), user: Some(user), key_name: key_name.clone(), closed };
        if write(core, &account).await.is_err() {
            if let Some(going) = &mut core.arena.state().signin {
                going.kept = false;
            }
            return Err(End::from(crate::words::NOT_KEPT));
        }
        let account = Arc::new(account);
        let mut state = core.arena.state();
        state.open = None;
        state.given.leave();
        state.account = Seen::In(account.clone());
        // It took this very key a moment ago.
        (state.away, state.refused, state.heard) = (None, false, true);
        Ok((before, account))
    };
    let (before, account) = match kept.await {
        Ok(kept) => kept,
        Err(end) => {
            let Some(name) = &key_name else { return Err(end) };
            let revoked = match super::with_key(core, &place, key.clone()).await {
                Ok(c) => tokio::time::timeout(SOON, c.arena.sign_out()).await.is_ok_and(|r| r.is_ok()),
                Err(_) => false,
            };
            return Err(match end {
                End::Text(_) if !revoked => End::Text(words::left_over(name)),
                end => end,
            });
        }
    };
    super::stands_anew(core);
    if let Some(before) = before {
        if (&before.place.url, &before.user) != (&account.place.url, &account.user) {
            chats::forget(core).await;
        }
        // The same key pasted once more is not taken back. One made here before was found by its name and is gone
        // already: Arena says that it does not know it, and that is well.
        let same = core.calls.open(before.closed.clone()).await.is_ok_and(|k| k.as_slice() == key.expose().as_bytes());
        if !same {
            let _ = revoke(core, &before).await;
        }
    }
    Ok(())
}

pub(super) async fn write(core: &Arc<Core>, a: &Account) -> std::io::Result<()> {
    let pem = a.place.ca.clone().or_else(|| a.place.own.as_deref().map(pem_of));
    let written = Written {
        v: 2,
        url: a.place.url.clone(),
        gateway: a.place.gateway.clone(),
        address: a.place.address,
        user: a.user.clone(),
        key: a.key_name.clone(),
        closed: STANDARD.encode(&a.closed),
        cert: pem.as_ref().map(|pem| hex(&sha2::Sha256::digest(pem))),
        own: a.place.own.is_some(),
        mine_address: a.place.mine_address,
        mine_cert: a.place.mine_cert,
        from: a.place.from.clone(),
    };
    let text = serde_json::to_vec(&written)?;
    let (key, ca) = (core.folder.arena(), core.folder.arena_ca());
    let write = move || {
        // The certificate first: a sign-in without it could not be used.
        match &pem {
            Some(pem) => durable::write_private(&ca, pem)?,
            None => gone(&ca)?,
        }
        durable::write_private(&key, &text)
    };
    tokio::task::spawn_blocking(write).await.unwrap_or_else(|e| Err(std::io::Error::other(e)))
}

fn gone(file: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Who is signed in: read from the disk the first time.
pub(crate) async fn account(core: &Arc<Core>) -> Option<Arc<Account>> {
    match &core.arena.state().account {
        Seen::In(a) => return Some(a.clone()),
        Seen::Nobody => return None,
        Seen::NotYet => {}
    }
    let (key, ca) = (core.folder.arena(), core.folder.arena_ca());
    let read = tokio::task::spawn_blocking(move || {
        let w: Written = serde_json::from_slice(&std::fs::read(key).ok()?).ok()?;
        let is_it = |pem: &Vec<u8>| match &w.cert {
            Some(number) => *number == hex(&sha2::Sha256::digest(pem)),
            // Left there by a sign-in that was killed before its own file was written: it was given for that one.
            None => w.v < 2,
        };
        let pem = std::fs::read(ca).ok().filter(is_it);
        let lost = w.cert.is_some() && pem.is_none();
        let first = pem.as_deref().and_then(super::cert::first);
        let (ca, own) = match (pem, first) {
            // One that is no CA was the server's own all along, though 2.13.0 kept it as a CA.
            (Some(_), Some(first)) if w.own || !first.is_marked_ca() => (None, Some(first.der)),
            (Some(_), None) if w.own => (None, None),
            (pem, _) => (pem, None),
        };
        let place = Place {
            // Written anew as the client reads them: a name before an `@` is not the host.
            url: super::plain(&w.url)?,
            gateway: super::plain(&w.gateway)?,
            address: w.address,
            ca,
            own,
            mine_address: w.mine_address,
            mine_cert: w.mine_cert && !lost,
            from: w.from,
        };
        // What another program wrote there is not asked with a key.
        let https = place.url.starts_with("https://") && place.gateway.starts_with("https://");
        let closed = STANDARD.decode(w.closed).ok().filter(|_| https)?;
        Some(Arc::new(Account { place, user: w.user, key_name: w.key, closed }))
    });
    let read = read.await.ok().flatten();
    let mut state = core.arena.state();
    if matches!(state.account, Seen::NotYet) {
        state.account = read.map_or(Seen::Nobody, Seen::In);
    }
    match &state.account {
        Seen::In(a) => Some(a.clone()),
        _ => None,
    }
}

/// What became of taking a key back.
enum Revoked {
    Yes,
    /// It is the person's main key, which no program takes back.
    NotOwn,
    No,
}

async fn revoke(core: &Arc<Core>, account: &Account) -> Revoked {
    let Ok(c) = super::open(core, account).await else { return Revoked::No };
    match tokio::time::timeout(SOON, c.arena.sign_out()).await {
        // A key Arena does not know was taken back before.
        Ok(Ok(()) | Err(ArenaError::Key(_))) => Revoked::Yes,
        Ok(Err(ArenaError::Status { code: Some(c), .. })) if c == "not_own" => Revoked::NotOwn,
        _ => Revoked::No,
    }
}

/// Signed out: the key is taken off this phone and revoked in Arena. It goes off this phone whatever Arena says: when
/// that could not be told, the person is, with the key's name. What comes back is the revoking, which may wait for Arena:
/// once it is through nothing of it is left to do, and the keystore's key it is opened with is not needed any more.
pub(crate) async fn forget(core: &Arc<Core>) -> impl Future<Output = ()> + Send + use<> {
    let going = {
        let mut state = core.arena.state();
        // What still signs in would write a key down after this.
        state.signins += 1;
        state.screens += 1;
        state.given.leave();
        state.signin.take()
    };
    drop(going);
    let one = core.arena.accounts.lock().await;
    let signed_in = account(core).await;
    let mut off = true;
    if signed_in.is_some() {
        show(core, "working", None);
        {
            let mut state = core.arena.state();
            state.account = Seen::Nobody;
            state.open = None;
            (state.away, state.refused, state.heard) = (None, false, false);
        }
        super::stands_anew(core);
        core.arena.turned.notify_waiters();
        // Off the disk first: a kill in between must not leave a phone signed in that was signed out.
        let (key, ca) = (core.folder.arena(), core.folder.arena_ca());
        off = tokio::task::spawn_blocking(move || gone(&key).and(gone(&ca))).await.is_ok_and(|r| r.is_ok());
    }
    drop(one);
    let own = core.clone();
    async move {
        let Some(account) = signed_in else { return show(&own, "ready", None) };
        chats::forget(&own).await;
        crate::list::arena_gone(&own).await;
        let text = match revoke(&own, &account).await {
            Revoked::Yes => words::SIGNED_OUT.to_string(),
            Revoked::NotOwn => words::NOT_OWN.to_string(),
            Revoked::No => words::not_revoked(account.key_name.as_deref()),
        };
        show(&own, if off { "ready" } else { "failed" }, Some(if off { &text } else { crate::words::NOT_KEPT }));
        crate::page::settings(&own).await;
    }
}

// ---- a certificate nobody here knows ----

/// Keeps the certificates that are shown and refuses them all: the handshake ends before anything is said.
#[derive(Debug)]
struct OnlyLooks {
    crypto: Arc<rustls::crypto::CryptoProvider>,
    seen: std::sync::Mutex<Vec<CertificateDer<'static>>>,
}

impl ServerCertVerifier for OnlyLooks {
    fn verify_server_cert(
        &self,
        own: &CertificateDer<'_>,
        others: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *held(&self.seen) = std::iter::once(own).chain(others).map(|c| c.clone().into_owned()).collect();
        Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto.signature_verification_algorithms.supported_schemes()
    }
}

/// The certificates that answer at `url` under its name, its own first. No request is made and nothing of the
/// person's is sent, not even a name.
pub(super) async fn shown_at(
    url: &str,
    address: Option<std::net::IpAddr>,
) -> Option<(Vec<CertificateDer<'static>>, ServerName<'static>)> {
    let (host, port) = super::host_of(url);
    let port = port.unwrap_or(443);
    let name = ServerName::try_from(host.to_string()).ok()?;
    let looks = Arc::new(OnlyLooks { crypto: way::crypto(), seen: Default::default() });
    let config = rustls::ClientConfig::builder_with_provider(way::crypto())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(looks.clone())
        .with_no_client_auth();
    let shake = async {
        let sock = match address {
            Some(a) => tokio::net::TcpStream::connect((a, port)).await?,
            None => tokio::net::TcpStream::connect((host, port)).await?,
        };
        tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name.clone(), sock).await.map(drop)
    };
    // It always ends with a refusal: this phone's own.
    let _ = tokio::time::timeout(SOON, shake).await;
    let seen = std::mem::take(&mut *held(&looks.seen));
    (!seen.is_empty()).then_some((seen, name))
}

/// Of the certificates shown, the CA that would make the whole right, the top one first (the one Arena's own page gives
/// the number of); or why none does.
fn ca_of<'a>(
    shown: &'a [CertificateDer<'static>],
    name: &ServerName<'_>,
) -> Result<&'a CertificateDer<'static>, &'static str> {
    let mut why = words::NO_CA_SHOWN;
    let own = &shown[0];
    if let Some(read) = ca_net::own::read(own).filter(|r| r.is_by_itself()) {
        if !read.named {
            return Err(words::NO_SERVER_NAME);
        }
        // It signed itself, so nobody vouches for it: it can only count as the one it is.
        return match ca_net::own::holds(own, name, UnixTime::now()) {
            Ok(()) => Ok(own),
            Err(e) => Err(why_not(&e).unwrap_or(why)),
        };
    }
    let now = UnixTime::now();
    for ca in shown.iter().rev() {
        // One that is not marked as a CA vouches for nothing: Arena's own certificate behind one that its key made.
        let Some(read) = ca_net::own::read(ca).filter(|r| r.ca) else { continue };
        if !i64::try_from(now.as_secs()).is_ok_and(|now| (read.from..=read.until).contains(&now)) {
            why = words::EXPIRED;
            continue;
        }
        let mut roots = RootCertStore::empty();
        if roots.add(ca.clone()).is_err() {
            continue;
        }
        let checks = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), way::crypto()).build();
        let Ok(checks) = checks else { continue };
        match checks.verify_server_cert(&shown[0], &shown[1..], name, &[], now) {
            Ok(_) => return Ok(ca),
            Err(e) => why = why_not(&e).unwrap_or(why),
        }
    }
    Err(why)
}

/// What is wrong with a certificate itself, whoever made it.
fn why_not(e: &rustls::Error) -> Option<&'static str> {
    let rustls::Error::InvalidCertificate(e) = e else { return None };
    match e {
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => Some(words::OTHER_NAME),
        CertificateError::Expired
        | CertificateError::ExpiredContext { .. }
        | CertificateError::NotValidYet
        | CertificateError::NotValidYetContext { .. } => Some(words::EXPIRED),
        _ => None,
    }
}

/// The CA of an Arena whose certificate this phone does not trust, or that certificate itself when nobody vouches for
/// it, shown to the person and trusted by them: from then on it is that place's. Else why it is not to be, and nothing
/// was sent.
async fn looked_at(
    core: &Arc<Core>,
    place: &mut Place,
    said: &mut UnboundedReceiver<Said>,
    number: u64,
    given: bool,
) -> Result<(), End> {
    if given {
        let why = connect::tried(core, place).await.err();
        return Err(End::Text(why.unwrap_or_else(|| words::CERTIFICATE.into())));
    }
    // One was trusted for this name already and another one answers now: looked at anew.
    let (shown, name) = shown_at(&place.url, place.address).await.ok_or(End::from(words::AWAY))?;
    let found = ca_of(&shown, &name)?;
    let cert = Cert::of(found).ok_or(End::from(words::NO_CA_SHOWN))?;
    // What makes the one that answers right is a CA, though it may carry a server's name of its own.
    let cert = if found.as_ref() == shown[0].as_ref() { cert } else { cert.as_ca() };
    let sha256 = cert.sha256();
    let text = match cert.counts {
        Counts::Ca => words::UNKNOWN_CA,
        Counts::Own => words::UNKNOWN_OWN,
    };
    let kind = (cert.counts == Counts::Own).then_some("own");
    let m = json!({"type": "show_ca", "sha256": sha256, "name": cert.name(), "text": text, "kind": kind});
    tell(core, number, &m);
    loop {
        // An answer about another certificate is no answer about this one.
        if let Said::Ca { sha256: of, trust } = asked(core, said).await?
            && of.eq_ignore_ascii_case(&sha256)
        {
            if !trust {
                return Err(words::NOT_TRUSTED.into());
            }
            at(core, number, "working", None);
            place.trusts(&cert);
            return Ok(());
        }
    }
}

pub(super) fn pem_of(der: &[u8]) -> Vec<u8> {
    let text = STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in text.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out.into_bytes()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_the_computer_says_of_its_arena_is_a_way_there_and_no_key() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../ca-cli/tests/fixtures/phone/phone_arena.jsonl");
        let said: Vec<Value> = std::fs::read_to_string(file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["m"].clone())
            .collect();
        let whole = said.iter().find(|m| m["address"].is_string()).unwrap();
        let place = connect::said_by_computer(whole).unwrap();
        assert_eq!((json!(place.url), json!(place.gateway)), (whole["url"].clone(), whole["gateway"].clone()));
        assert_eq!(json!(place.address.unwrap().to_string()), whole["address"]);
        // What stands there for a CA is none: nothing of it counts.
        assert!(whole["ca"].is_string() && place.ca.is_none() && place.own.is_none());
        let mut real = whole.clone();
        let ca = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../ca-net/tests/certs/ca.pem")).unwrap();
        real["ca"] = json!(ca);
        let place = connect::said_by_computer(&real).unwrap();
        assert_eq!(place.ca.map(|ca| String::from_utf8(ca).unwrap().trim().to_string()), Some(ca.trim().to_string()));
        assert_eq!(connect::said_by_computer(&json!({"type": "phone_arena"})), None);
    }

    #[test]
    fn a_key_is_one_word_that_fits_a_header() {
        assert!(is_a_key("sk-0123456789"));
        for not in ["", "sk", "a mark of two", "sk-0123\n456", "sk-schlüssel-1", &"k".repeat(513)] {
            assert!(!is_a_key(not), "{not:?}");
        }
    }
}
