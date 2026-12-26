//! The line to the computer: its addresses dialled in turn, TLS 1.3 with the pinned key, hello and proof, `alive`,
//! coming back; and what the page says that goes on to a session, with a session's name in the row's place.
//!
//! One task (`keep`) has the line, from the first `shell_keys` on. It is up while the app is in front and for
//! [`BEHIND`] after; then it is let go, and nothing is dialled and no timer runs until the app is in front again.
//!
//! **Nothing waits to be sent.** What is said with no line up is refused at once, and what was said and not answered
//! when a line broke is told to who said it: neither goes off by itself later. A yes does not go through [`Line::say`]
//! at all.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::pair::{Computer, Keys, Paired};
use crate::wire::names::{self, About, Field, Kind, PAGE_PASSES, TO_PAGE_PASSES, Way};
use crate::wire::{keys, limits, shape, texts};
use crate::{Core, Key, No, held, list, newer, page, pair, sheet, thread, words};

/// What of the page's this part answers beside [`PAGE_PASSES`].
pub const PAGE: &[&str] = &["page_watch"];

/// How long the line stays up behind another app.
pub const BEHIND: Duration = Duration::from_secs(30);
/// How long one address is waited for before the next is tried.
const CONNECT: Duration = Duration::from_secs(3);
/// How long an answer is waited for on a line that lives.
const ANSWER: Duration = Duration::from_secs(30);
/// After the network changed: the computer says `alive` within 5 s, so a line with nothing for this long went with the
/// old network.
const PROBE: Duration = Duration::from_secs(8);
/// The lines that may wait to be written.
const WAITING: usize = 256;
/// A line that is to be dialled again at once is so at most this often.
const AT_ONCE: Duration = Duration::from_secs(1);

/// What goes by its own part alone: signing in, the `alive` of this file, and a yes or a no (`sheet`).
const OWN: &[&str] = &["phone_hello", "phone_proof", "phone_pair", "phone_answer", "alive"];

/// What the line holds in memory: the computers, the line that is up, who waits for an answer, the open sheet.
#[derive(Default)]
pub struct Line {
    pub(crate) state: Mutex<State>,
    /// Rung when something changed that the task must look at.
    pub(crate) wake: Notify,
    /// Rung when a line is no more.
    ended: Notify,
    /// One writer of `paired.json` at a time.
    pub(crate) saving: tokio::sync::Mutex<()>,
    /// One look for a newer version at a time.
    pub(crate) looking: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub(crate) struct State {
    /// None: the file was not read yet.
    pub paired: Option<Paired>,
    pub keys: Option<Keys>,
    front: Front,
    /// The task runs.
    kept: bool,
    stands: Stands,
    up: Option<Up>,
    /// A line that pairing signed in, for the task to take over.
    pub given: Option<Given>,
    /// The computer that refused this phone: it is not dialled again by itself.
    refused: Option<String>,
    /// The network changed since the line was looked at.
    moved: bool,
    /// Dropped: the pairing under way ends.
    pub pairing: Option<watch::Sender<()>>,
    pub open: Option<(u64, sheet::Open)>,
    /// The newer version of the app that is out.
    pub newer: Option<String>,
    /// The rows whose draft the page was told since it is there.
    pub told: HashSet<String>,
    /// What the page was told of all this last.
    pub said: Option<Value>,
    next: u64,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Front {
    #[default]
    Never,
    Yes,
    Behind(Instant),
}

/// How the shown computer stands.
#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) enum Stands {
    /// Not tried, or let go with the app behind.
    #[default]
    Unknown,
    Up,
    /// The person is asked there, as this phone was long away.
    Asks,
    Away {
        since: i64,
        why: LineError,
    },
}

/// The line that is signed in.
struct Up {
    /// Its computer's id.
    of: String,
    can: Vec<String>,
    rights: Vec<String>,
    out: mpsc::Sender<Vec<u8>>,
    waits: HashMap<u64, Waits>,
    /// The page follows a session on it.
    follows: bool,
}

/// Who said something that is not answered yet.
enum Waits {
    /// A part of the engine ([`Line::ask`]).
    Engine(oneshot::Sender<Result<Value, LineError>>),
    /// The page: its message, for its `n`, `row` and `key`, and until when.
    Page(Value, Instant),
}

/// A connection whose phone is in.
pub(crate) struct Given {
    pub id: String,
    pub wire: Wire,
    pub welcome: Value,
}

/// Why the computer did not answer. `words::line` makes the sentence of it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LineError {
    #[error("no computer is paired")]
    NoComputer,
    #[error("no address of the computer answers")]
    Away,
    /// Its key is not the one of the pairing.
    #[error("another computer answers there")]
    OtherKey,
    /// Its `phone_refused`: `why` and its words.
    #[error("refused: {0}")]
    Refused(String, Option<String>),
    /// The line broke after it was said and before it was answered: nobody here knows whether it was done.
    #[error("the line broke before the answer")]
    Broke,
    /// The line lives, and no answer came.
    #[error("no answer in time")]
    Late,
    /// What it is about is no session of the computer's.
    #[error("not the computer's")]
    NotThere,
    #[error(transparent)]
    Keystore(#[from] No),
    #[error("not there yet")]
    NotYet,
}

impl Line {
    pub(crate) fn held(&self) -> MutexGuard<'_, State> {
        held(&self.state)
    }

    /// Whether the computer answers now, and what it serves (`phone_welcome.can`).
    pub fn can(&self, word: &str) -> bool {
        self.held().way().is_some_and(|u| u.can.iter().any(|c| c == word))
    }

    /// Whether the line to the shown computer is up.
    pub fn up(&self) -> bool {
        self.held().way().is_some()
    }

    /// Whether words the page sent under this key are on the line that is up, with nothing said of them yet.
    pub(crate) fn on_its_way(&self, key: &str) -> bool {
        let state = self.held();
        let waits = state.up.as_ref().map(|u| u.waits.values());
        waits.into_iter().flatten().any(|w| matches!(w, Waits::Page(said, _) if said["key"] == key))
    }

    /// The shown computer's name, for a sentence.
    pub(crate) fn name(&self) -> String {
        let state = self.held();
        let name = state.paired.as_ref().and_then(Paired::shown).map(|c| c.name.clone());
        words::line::named(name.as_deref().unwrap_or(""))
    }

    /// Says a message of `wire::names::PHONE_TO_COMPUTER`. With no line up it is an error, and never sent later.
    pub fn say(&self, m: &Value) -> Result<(), LineError> {
        self.put(m, None).map(|_| ())
    }

    /// Says one and waits for its answer: the message of the same name with the same `n`, which the line puts in itself,
    /// or a refusal of it.
    pub async fn ask(&self, m: Value) -> Result<Value, LineError> {
        let (tx, rx) = oneshot::channel();
        let n = self.put(&m, Some(Waits::Engine(tx)))?;
        match timeout(ANSWER, rx).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(LineError::Broke),
            Err(_) => {
                if let Some(up) = self.held().up.as_mut() {
                    up.waits.remove(&n);
                }
                Err(LineError::Late)
            }
        }
    }

    /// Puts a message on the line that is up, with a number of the line's own where an answer is waited for: the page
    /// counts for itself, and so do the engine's parts.
    fn put(&self, m: &Value, waits: Option<Waits>) -> Result<u64, LineError> {
        if m["type"].as_str().is_none_or(|t| OWN.contains(&t)) {
            return Err(LineError::NotYet);
        }
        let mut m = m.clone();
        let mut state = self.held();
        state.next += 1;
        let n = state.next;
        if waits.is_some() {
            m["n"] = json!(n);
        }
        let shown = state.paired.as_ref().and_then(Paired::shown).map(|c| c.id.clone()).ok_or(LineError::NoComputer)?;
        // The line to a computer that was shown before stands for a moment more: nothing is said on it.
        let up = state.up.as_mut().filter(|u| u.of == shown).ok_or(LineError::Away)?;
        let not = |why: &str| LineError::Refused(why.into(), None);
        let (_, m) = shape::read(Way::PhoneToComputer, &m).map_err(|_| not("wrong"))?;
        let said = line_of(&m);
        if said.len() > limits::LINE_TO_COMPUTER {
            // The computer would end the line for it.
            return Err(not("too_long"));
        }
        up.out.try_send(said).map_err(|_| LineError::Away)?;
        if let Some(w) = waits {
            up.waits.insert(n, w);
        }
        Ok(n)
    }
}

impl State {
    /// The line that is up, if it is the shown computer's.
    fn way(&self) -> Option<&Up> {
        self.up.as_ref().filter(|u| self.is_shown(&u.of))
    }

    fn is_shown(&self, id: &str) -> bool {
        self.paired.as_ref().is_some_and(|p| p.shown.as_deref() == Some(id))
    }

    /// How the computer stands, as `app_state` has it.
    pub fn tells(&self, m: &mut Value, now: i64) {
        let computers = self.paired.as_ref().map(|p| p.computers.as_slice()).unwrap_or_default();
        let Some(shown) = self.paired.as_ref().and_then(Paired::shown) else {
            m["computer"] = json!({"known": false});
            m["computers"] = json!([]);
            return;
        };
        let name = words::line::named(&shown.name);
        let mut side = json!({"known": true, "name": name});
        match &self.stands {
            Stands::Unknown => {}
            Stands::Up => side["away"] = json!(false),
            Stands::Asks => m["top"] = json!(words::line::asks(&name)),
            Stands::Away { since, why } => {
                side["away"] = json!(true);
                side["since"] = json!(since);
                m["top"] = json!(words::line::away(&name, *since, now, why));
            }
        }
        m["computer"] = side;
        m["computers"] = computers
            .iter()
            .map(|c| json!({"id": c.id, "name": words::line::named(&c.name), "shown": c.id == shown.id}))
            .collect();
        if let Some(up) = self.way() {
            m["can"] = json!(up.can);
            m["rights"] = json!(up.rights);
        }
    }
}

fn line_of(m: &Value) -> Vec<u8> {
    let mut line = m.to_string().into_bytes();
    line.push(b'\n');
    line
}

/// The app came to the front or went behind, the network changed, the lasting notice was ended.
pub async fn shell(core: &Arc<Core>, m: &Value) {
    let line = &core.line;
    {
        let mut state = line.held();
        match m["type"].as_str() {
            Some("shell_front") if m["front"] == true => {
                state.front = Front::Yes;
                // A computer that refused is asked once more as the person is back, and for nothing less: with a
                // phone that was long away it asks its own person each time.
                state.refused = None;
            }
            Some("shell_front") if state.front == Front::Yes => {
                state.front = Front::Behind(Instant::now());
            }
            Some("shell_network") if m["up"] == true => state.moved = true,
            _ => return,
        }
    }
    line.wake.notify_one();
}

/// The task that has the line, begun once there is something it can do.
pub(crate) fn begin(core: &Arc<Core>) {
    if !std::mem::replace(&mut core.line.held().kept, true) {
        core.run(keep(core.clone()));
    }
    core.line.wake.notify_one();
}

/// Something changed that makes a refusal of before worth another try: the task looks at once.
pub(crate) fn anew(core: &Arc<Core>) {
    core.line.held().refused = None;
    core.line.wake.notify_one();
}

/// The id of the paired computer whose rows are shown; none: none is paired.
pub fn shown(core: &Core) -> Option<String> {
    pair::known(core);
    core.line.held().paired.as_ref().and_then(|p| p.shown.clone())
}

/// The ids of the computers this phone is paired with. None: it never was with any, as there is no file of them.
pub(crate) fn paired(core: &Core) -> Option<Vec<String>> {
    if !core.folder.paired().exists() {
        return None;
    }
    pair::known(core);
    core.line.held().paired.as_ref().map(|p| p.computers.iter().map(|c| c.id.clone()).collect())
}

/// Comes back once no line to one of these computers stands: from then on nothing it said is still taken in.
pub(crate) async fn over(core: &Core, ids: &[&str]) {
    loop {
        let mut ended = std::pin::pin!(core.line.ended.notified());
        ended.as_mut().enable();
        if core.line.held().up.as_ref().is_none_or(|u| !ids.contains(&u.of.as_str())) {
            return;
        }
        ended.await;
    }
}

/// Another of the paired computers is the shown one from now on: the line to the one before ends. False: there is no
/// such computer.
pub async fn show(core: &Arc<Core>, id: &str) -> bool {
    pair::known(core);
    {
        let mut state = core.line.held();
        let Some(paired) = state.paired.as_mut().filter(|p| p.computers.iter().any(|c| c.id == id)) else {
            return false;
        };
        if paired.shown.as_deref() == Some(id) {
            return true;
        }
        paired.shown = Some(id.to_string());
        state.stands = Stands::Unknown;
        state.refused = None;
    }
    pair::save(core).await;
    core.line.wake.notify_one();
    page::state(core);
    true
}

/// What the task does next.
enum Next {
    Rest,
    Serve(Box<Given>),
    Dial(Computer, Keys),
}

/// Why a line is no more.
enum Ended {
    /// Nobody needs it now: the app is behind, another computer is shown, or this one was taken off.
    LetGo,
    /// It is dialled again at once.
    Anew,
    Lost(LineError),
}

async fn keep(core: Arc<Core>) {
    pair::known(&core);
    let mut tries = 0;
    loop {
        let began = Instant::now();
        let ended = match next(&core) {
            Next::Rest => {
                core.line.wake.notified().await;
                tries = 0;
                continue;
            }
            Next::Serve(given) => {
                tries = 0;
                serve(&core, *given).await
            }
            Next::Dial(computer, own) => {
                let mut rung = false;
                let signed = tokio::select! {
                    signed = sign_in(&core, &computer, &own) => signed,
                    _ = unwanted(&core, &computer.id, &mut rung) => continue,
                };
                match signed {
                    Ok(given) => {
                        tries = 0;
                        serve(&core, given).await
                    }
                    Err(e) => {
                        away(&core, &computer.id, e.clone());
                        if rung {
                            tries = 0;
                            continue;
                        }
                        Ended::Lost(e)
                    }
                }
            }
        };
        match ended {
            Ended::LetGo => {}
            // A computer that ends each line with "dial again" does not keep the phone busy.
            Ended::Anew => sleep_until(began + AT_ONCE).await,
            Ended::Lost(_) => {
                tokio::select! {
                    _ = sleep(limits::again(tries)) => tries = tries.saturating_add(1),
                    _ = core.line.wake.notified() => tries = 0,
                }
            }
        }
    }
}

/// Comes back when the computer that is dialled is not the one that is wanted any more. `rung`: something else changed
/// meanwhile, such as the network.
async fn unwanted(core: &Core, id: &str, rung: &mut bool) {
    loop {
        core.line.wake.notified().await;
        if !stays(&core.line.held(), id) {
            return;
        }
        *rung = true;
    }
}

fn next(core: &Core) -> Next {
    let mut state = core.line.held();
    if let Some(given) = state.given.take() {
        return Next::Serve(Box::new(given));
    }
    if !wanted(&state) {
        return Next::Rest;
    }
    let shown = state.paired.as_ref().and_then(Paired::shown);
    match (shown, &state.keys) {
        (Some(c), Some(k)) if state.refused.as_ref() != Some(&c.id) => Next::Dial(c.clone(), k.clone()),
        _ => Next::Rest,
    }
}

/// Whether somebody looks, or did a moment ago.
fn wanted(state: &State) -> bool {
    match state.front {
        Front::Never => false,
        Front::Yes => true,
        Front::Behind(since) => since.elapsed() < BEHIND,
    }
}

/// The shown computer does not answer: said once, with the time it was first so.
fn away(core: &Arc<Core>, id: &str, why: LineError) {
    {
        let mut state = core.line.held();
        if !state.is_shown(id) {
            return;
        }
        if let LineError::Refused(why, _) = &why
            && words::line::STAYS.contains(&why.as_str())
        {
            state.refused = Some(id.to_string());
        }
        let since = match state.stands {
            Stands::Away { since, .. } => since,
            _ => core.clock.now(),
        };
        state.stands = Stands::Away { since, why };
    }
    page::state(core);
}

// ---- a connection ----

type Secured = tokio_rustls::client::TlsStream<TcpStream>;

/// The far end is who the pairing code named: the SHA-256 of the key in its certificate is that one, and it holds that
/// key. No CA, name or date is asked.
#[derive(Debug)]
struct Pinned {
    computer: [u8; 32],
    crypto: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let key = rustls::server::ParsedCertificate::try_from(end)?.subject_public_key_info();
        if keys::hash(&key) == self.computer {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // TLS 1.3 alone is spoken: this is never asked.
        Err(rustls::Error::General("TLS 1.3 alone".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        end: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, end, signed, &self.crypto.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

fn tls(computer: [u8; 32]) -> Result<tokio_rustls::TlsConnector, rustls::Error> {
    let crypto = ca_net::way::crypto();
    let mut config = rustls::ClientConfig::builder_with_provider(crypto.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { computer, crypto }))
        .with_no_client_auth();
    // The key is looked at in every handshake: none is taken up from one before.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config).into())
}

/// The addresses in their turn, one at a time (the computer lets few unknown lines in at once from one address), until
/// one is the computer's.
async fn dial(computer: [u8; 32], addresses: &[IpAddr], port: u16) -> Result<(Wire, IpAddr), LineError> {
    let tls = tls(computer).map_err(|_| LineError::Away)?;
    let mut failed = LineError::Away;
    for address in addresses {
        let Ok(Ok(socket)) = timeout(CONNECT, TcpStream::connect((*address, port))).await else { continue };
        let _ = socket.set_nodelay(true);
        match timeout(limits::SIGN_IN, tls.connect(ServerName::IpAddress((*address).into()), socket)).await {
            Ok(Ok(line)) => return Ok((Wire::new(line), *address)),
            Ok(Err(e)) => {
                let inner = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>());
                if matches!(inner, Some(rustls::Error::InvalidCertificate(_))) {
                    failed = LineError::OtherKey;
                }
            }
            Err(_) => {}
        }
    }
    Err(failed)
}

/// The lines that come, each no longer than the document lets the computer's be.
struct Hears<R> {
    from: R,
    had: Vec<u8>,
    /// How much of it was looked through for a line's end.
    seen: usize,
}

impl<R: AsyncRead + Unpin> Hears<R> {
    /// The next line without its end. Dropped while it waits it loses nothing.
    async fn next(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(at) = self.had[self.seen..].iter().position(|b| *b == b'\n') {
                let end = self.seen + at + 1;
                if end > limits::LINE_TO_PHONE {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut line: Vec<u8> = self.had.drain(..end).collect();
                line.pop();
                self.seen = 0;
                return Ok(line);
            }
            self.seen = self.had.len();
            if self.had.len() >= limits::LINE_TO_PHONE {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.had.reserve(16 * 1024);
            if self.from.read_buf(&mut self.had).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

/// A connection to the computer whose key was looked at.
pub(crate) struct Wire {
    hears: Hears<ReadHalf<Secured>>,
    says: WriteHalf<Secured>,
}

impl Wire {
    fn new(line: Secured) -> Wire {
        let (from, says) = tokio::io::split(line);
        Wire { hears: Hears { from, had: Vec::new(), seen: 0 }, says }
    }

    async fn say(&mut self, m: Value) -> Result<(), LineError> {
        debug_assert!(shape::read(Way::PhoneToComputer, &m).is_ok(), "{}", m["type"]);
        write(&mut self.says, &line_of(&m)).await
    }

    /// The next message that is one, within the time after which a line is lost.
    async fn hear(&mut self) -> Result<(&'static str, Value), LineError> {
        let until = Instant::now() + limits::LOST;
        loop {
            let line = tokio::time::timeout_at(until, self.hears.next()).await;
            let line = line.map_err(|_| LineError::Away)?.map_err(|_| LineError::Away)?;
            if let Some(m) = read(&line) {
                return Ok(m);
            }
        }
    }
}

async fn write(says: &mut WriteHalf<Secured>, line: &[u8]) -> Result<(), LineError> {
    let wrote = timeout(limits::LOST, async {
        says.write_all(line).await?;
        says.flush().await
    });
    match wrote.await {
        Ok(Ok(())) => Ok(()),
        _ => Err(LineError::Away),
    }
}

/// A line of the computer's, made anew by the list. A list's words this app does not know are left out of it, and so is
/// a field that may be missing: a later computer says more, and the phone is not kept out for it. None: it is no message
/// for a phone. A question's string is taken as it came or not at all, as a yes is over its every byte.
fn read(line: &[u8]) -> Option<(&'static str, Value)> {
    let mut m: Value = serde_json::from_slice(line).ok()?;
    let what = names::find(Way::ComputerToPhone, m["type"].as_str()?)?;
    let made = match what.name {
        "phone_ask" => shape::read(Way::ComputerToPhone, &m).ok().map(|(_, m)| m),
        "phone_refused" => shape::tell(Way::ComputerToPhone, &m).or_else(|| {
            // A reason of a later version: its own words say it.
            m["why"] = json!("failed");
            shape::tell(Way::ComputerToPhone, &m)
        }),
        _ => shape::tell(Way::ComputerToPhone, &m),
    };
    Some((what.name, made?))
}

/// How a phone proves itself on a new line.
pub(crate) enum As<'a> {
    Known(&'a Keys),
    /// With the secret of a code just read.
    New(&'a Keys, &'a [u8; 16]),
}

/// Hello, the proof, and the wait for the welcome. `asks` is called when the person is asked on the computer.
pub(crate) async fn enter(
    core: &Core,
    computer: [u8; 32],
    addresses: &[IpAddr],
    port: u16,
    phone: As<'_>,
    mut asks: impl FnMut(),
) -> Result<(Wire, Value, IpAddr), LineError> {
    let (mut wire, address) = dial(computer, addresses, port).await?;
    let app = shape::cut(&core.setup.app, 32);
    wire.say(json!({"type": "phone_hello", "low": limits::LOWEST, "high": limits::PROTOCOL, "app": app})).await?;
    let (name, m) = wire.hear().await?;
    let nonce = match name {
        "phone_challenge" => <[u8; 32]>::try_from(bytes(&m["nonce"])).map_err(|_| LineError::Away)?,
        "phone_refused" => return Err(refusal(&m)),
        _ => return Err(LineError::Away),
    };
    if !m["phone"].as_u64().is_some_and(|n| (limits::LOWEST..=limits::PROTOCOL).contains(&n)) {
        return Err(LineError::Refused("app_old".into(), None));
    }
    let proof = match phone {
        As::Known(k) => {
            let sign = core.calls.sign(Key::Who, 0, texts::who(&computer, &nonce, &k.id)).await?;
            json!({"type": "phone_proof", "id": k.id, "sign": STANDARD.encode(sign)})
        }
        As::New(k, secret) => {
            let yes = k.yes.as_deref().ok_or(No::Gone)?;
            let name = shape::cut(&core.setup.name, 64);
            let text = texts::pair(&computer, &nonce, secret, &name, &k.who, yes);
            let sign = core.calls.sign(Key::Who, 0, text).await?;
            json!({
                "type": "phone_pair", "secret": STANDARD.encode(secret), "name": name, "who": STANDARD.encode(&k.who),
                "yes": STANDARD.encode(yes), "proof": STANDARD.encode(sign),
            })
        }
    };
    wire.say(proof).await?;
    let mut waits = false;
    let mut lost = Instant::now() + limits::LOST;
    let mut alive = Instant::now() + limits::ALIVE;
    loop {
        let line = tokio::select! {
            line = wire.hears.next() => line.map_err(|_| LineError::Away)?,
            // Before the computer says that it asks somebody, it expects nothing more of the phone.
            _ = sleep_until(alive), if waits => {
                wire.say(json!({"type": "alive"})).await?;
                alive = Instant::now() + limits::ALIVE;
                continue;
            }
            _ = sleep_until(lost) => return Err(LineError::Away),
        };
        lost = Instant::now() + limits::LOST;
        match read(&line) {
            Some(("phone_welcome", m)) => return Ok((wire, m, address)),
            Some(("phone_refused", m)) => return Err(refusal(&m)),
            Some(("phone_waits", _)) if !waits => {
                waits = true;
                alive = Instant::now() + limits::ALIVE;
                asks();
            }
            _ => {}
        }
    }
}

fn bytes(v: &Value) -> Vec<u8> {
    v.as_str().and_then(|s| STANDARD.decode(s).ok()).unwrap_or_default()
}

fn refusal(m: &Value) -> LineError {
    LineError::Refused(m["why"].as_str().unwrap_or("failed").into(), m["text"].as_str().map(str::to_string))
}

/// A paired computer dialled and signed in to.
async fn sign_in(core: &Arc<Core>, c: &Computer, own: &Keys) -> Result<Given, LineError> {
    let asks = || {
        {
            let mut state = core.line.held();
            if !state.is_shown(&c.id) {
                return;
            }
            state.stands = Stands::Asks;
        }
        page::state(core);
    };
    let pin = c.pin().ok_or(LineError::Away)?;
    // Where a code said that it is comes first. Nobody there, or another machine: where it answered before.
    let by_code = match &c.said {
        Some((port, addresses)) => match enter(core, pin, addresses, *port, As::Known(own), &asks).await {
            Err(LineError::Away | LineError::OtherKey) => None,
            entered => Some((*port, entered?)),
        },
        None => None,
    };
    let (port, (wire, welcome, address)) = match by_code {
        Some(entered) => entered,
        None => (c.port, enter(core, pin, &c.addresses, c.port, As::Known(own), &asks).await?),
    };
    // What it says of itself is kept for the next time, unless it was taken off this phone meanwhile. The code's
    // place is taken when the computer answered there, and let go when it answered where it was.
    let there = {
        let mut state = core.line.held();
        let found = state.paired.as_mut().and_then(|p| p.computers.iter_mut().find(|k| k.id == c.id));
        found
            .map(|k| {
                k.said = None;
                k.port = port;
                k.learns(&welcome, address, core.clock.now());
            })
            .is_some()
    };
    if there {
        pair::save(core).await;
    }
    Ok(Given { id: c.id.clone(), wire, welcome })
}

// ---- the line that is in ----

async fn serve(core: &Arc<Core>, given: Given) -> Ended {
    let Given { id, wire, welcome } = given;
    let Wire { mut hears, mut says } = wire;
    let strings = |k: &str| -> Vec<String> {
        welcome[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
    };
    let (out, mut said) = mpsc::channel(WAITING);
    {
        let mut state = core.line.held();
        if !stays(&state, &id) {
            return Ended::LetGo;
        }
        let (can, rights) = (strings("can"), strings("rights"));
        state.up = Some(Up { of: id.clone(), can, rights, out, waits: HashMap::new(), follows: false });
        state.stands = Stands::Up;
    }
    page::state(core);
    newer::said(core, welcome["version"].as_str().unwrap_or("")).await;
    // The list anew; what changes in it the computer says by itself.
    let _ = core.line.say(&json!({"type": "phone_list"}));

    let (rows, mut told) = mpsc::unbounded_channel::<Value>();
    let writes = async {
        loop {
            let line = match timeout(limits::ALIVE, said.recv()).await {
                Ok(Some(line)) => line,
                // Its way in is gone, and so is the line.
                Ok(None) => return,
                Err(_) => line_of(&json!({"type": "alive"})),
            };
            if write(&mut says, &line).await.is_err() {
                return;
            }
        }
    };
    let reads = async {
        let mut lost = Instant::now() + limits::LOST;
        loop {
            let gone = match core.line.held().front {
                Front::Behind(since) => since + BEHIND,
                _ => lost,
            };
            tokio::select! {
                line = hears.next() => {
                    let Ok(line) = line else { return Ended::Lost(LineError::Away) };
                    if !stays(&core.line.held(), &id) {
                        return Ended::LetGo;
                    }
                    lost = Instant::now() + limits::LOST;
                    if let Some((name, m)) = read(&line)
                        && let Some(ended) = heard(core, &id, name, m, &rows).await
                    {
                        return ended;
                    }
                    late(core);
                }
                _ = core.line.wake.notified() => {
                    let mut state = core.line.held();
                    if !stays(&state, &id) {
                        return Ended::LetGo;
                    }
                    if std::mem::take(&mut state.moved) {
                        lost = lost.min(Instant::now() + PROBE);
                    }
                }
                _ = sleep_until(lost.min(gone)) => {
                    if Instant::now() >= lost {
                        return Ended::Lost(LineError::Away);
                    }
                    if !stays(&core.line.held(), &id) {
                        return Ended::LetGo;
                    }
                }
            }
        }
    };
    // Beside the reading, so that the list may ask the computer for more while it takes in what came.
    let lists = async {
        while let Some(m) = told.recv().await {
            list::computer(core, &id, &m).await;
        }
        std::future::pending::<()>().await;
    };
    let ended = tokio::select! {
        ended = reads => ended,
        _ = writes => Ended::Lost(LineError::Away),
        _ = lists => Ended::Anew,
    };
    let up = {
        let mut state = core.line.held();
        state.stands = Stands::Unknown;
        state.up.take()
    };
    core.line.ended.notify_waiters();
    for waits in up.into_iter().flat_map(|u| u.waits.into_values()) {
        match waits {
            Waits::Engine(tx) => drop(tx.send(Err(LineError::Broke))),
            Waits::Page(m, _) => unanswered(core, &m, &LineError::Broke),
        }
    }
    list::computer_gone(core, &id).await;
    match &ended {
        Ended::Lost(why) => away(core, &id, why.clone()),
        _ => page::state(core),
    }
    ended
}

/// Whether the line to computer `id` is still the one that is wanted.
fn stays(state: &State, id: &str) -> bool {
    state.given.is_none() && state.is_shown(id) && wanted(state)
}

/// What the page asked and nobody answered, though the line lives. Words sent to a session are answered by what the
/// session says; for them the number is let go without a word.
fn late(core: &Core) {
    let mut over = Vec::new();
    if let Some(up) = core.line.held().up.as_mut() {
        let now = Instant::now();
        up.waits.retain(|_, w| match w {
            Waits::Page(m, until) if now >= *until => {
                over.push(std::mem::take(m));
                false
            }
            _ => true,
        });
    }
    for m in over {
        let answered = m["type"].as_str().is_some_and(|t| names::find(Way::ComputerToPhone, t).is_some());
        if answered && !m["n"].is_null() {
            unanswered(core, &m, &LineError::Late);
        }
    }
}

/// The page is told what became of something it said, if it could tell by itself what the sentence is about.
fn unanswered(core: &Core, m: &Value, why: &LineError) {
    if !m["n"].is_null() || !m["key"].is_null() || m["type"] == "phone_stop" {
        core.note(m, &words::line::not_done(why, &core.line.name()));
    }
}

/// One message on a line that is in. Some: the line is over.
async fn heard(core: &Arc<Core>, id: &str, name: &str, m: Value, rows: &mpsc::UnboundedSender<Value>) -> Option<Ended> {
    let waits = answers(core, &m);
    if let Some(key) = m["key"].as_str() {
        // Whatever the computer says of words by their key (`took`, `user`, `queued`, `deferred`, a refusal), it has
        // heard them: they are not on their way any more. Before the page is told, so that a start after it finds none.
        let _ = core.keep.drop_sending(key).await;
    }
    match (name, waits) {
        (_, Some(Waits::Engine(tx))) => {
            let _ = tx.send(if name == "phone_refused" { Err(refusal(&m)) } else { Ok(m) });
        }
        ("phone_refused", Some(Waits::Page(said, _))) => {
            core.note(&said, &words::line::not_done(&refusal(&m), &core.line.name()));
        }
        ("phone_refused", None) => {
            if let Some(of) = m["of"].as_str().filter(|of| PAGE_PASSES.contains(of)) {
                let row = m["session"].as_str().map(list::row_of_session);
                let said = json!({"type": of, "row": row, "key": m["key"]});
                core.note(&said, &words::line::not_done(&refusal(&m), &core.line.name()));
            }
        }
        ("phone_bye", _) => {
            return Some(match m["why"].as_str() {
                Some("newer") => Ended::Anew,
                Some("removed") => Ended::Lost(LineError::Refused("not_paired".into(), None)),
                Some("off") => Ended::Lost(LineError::Refused("off".into(), None)),
                _ => Ended::Lost(LineError::Away),
            });
        }
        ("phone_rights", _) => {
            let rights = m["rights"].as_array().into_iter().flatten();
            let rights = rights.filter_map(|r| r.as_str().map(str::to_string)).collect();
            if let Some(up) = core.line.held().up.as_mut() {
                up.rights = rights;
            }
            page::state(core);
        }
        ("phone_list", _) => drop(rows.send(m)),
        (name, waits) if TO_PAGE_PASSES.contains(&name) => {
            if name == "turn_end" {
                stopped(core, &m);
            }
            if name == "state"
                && let Some(session) = m["session"].as_str()
            {
                // The last turns of the session that is followed are kept, as those of one that was opened are:
                // beside the line, which does not wait for the disk.
                let (own, id, session, m) = (core.clone(), id.to_string(), session.to_string(), m.clone());
                core.run(async move { thread::told(&own, &id, &session, &m).await });
            }
            let row = |session: &str| Some(list::row_of_session(session));
            if let Some(mut told) = turned(Way::ComputerToPhone, name, m, "session", "row", &row) {
                // The number on the line is the engine's own: the page gets its own again. Null counts as none.
                told["n"] = match waits {
                    Some(Waits::Page(said, _)) => said["n"].clone(),
                    _ => Value::Null,
                };
                core.calls.page(&told);
            }
        }
        // Signing in is over, a thread nobody waits for any more, a question: its sheet is not there yet.
        _ => {}
    }
    None
}

/// Who waited for this message: by the line's number, or by the name the page gave its words.
fn answers(core: &Core, m: &Value) -> Option<Waits> {
    let mut state = core.line.held();
    let waits = &mut state.up.as_mut()?.waits;
    if let Some(n) = m["n"].as_u64() {
        return waits.remove(&n);
    }
    let key = m["key"].as_str()?;
    let of = |w: &Waits| matches!(w, Waits::Page(said, _) if said["key"] == key);
    let n = waits.iter().find(|(_, w)| of(w)).map(|(n, _)| *n)?;
    waits.remove(&n)
}

/// A turn is over, and with it every Stop that was said to it: nothing else answers one.
fn stopped(core: &Core, m: &Value) {
    let row = m["session"].as_str().map(list::row_of_session);
    if let Some(up) = core.line.held().up.as_mut() {
        let of = |said: &Value| said["type"] == "phone_stop" && said["row"].as_str() == row.as_deref();
        up.waits.retain(|_, w| !matches!(w, Waits::Page(said, _) if of(said)));
    }
}

// ---- what the page says ----

/// [`PAGE`], and all of [`PAGE_PASSES`] that does not go through Arena.
pub async fn page(core: &Arc<Core>, m: &Value) {
    debug_assert!(m["type"].as_str().is_some_and(|t| PAGE.contains(&t) || PAGE_PASSES.contains(&t)));
    if m["type"] == "page_watch" {
        return core.note(m, words::NOT_YET);
    }
    pair::known(core);
    // Words for a session are written down with their key before they go: a phone killed after this has them in the
    // box at its next start. Words that cannot be written down go all the same.
    let words = (m["type"] == "phone_send").then(|| (m["row"].as_str(), m["key"].as_str(), m["text"].as_str()));
    let key = match words {
        Some((Some(row), Some(key), Some(text))) => {
            let _ = core.keep.set_sending(row, key, text).await;
            Some(key)
        }
        _ => None,
    };
    if let Err(e) = pass(core, m) {
        // They never went.
        if let Some(key) = key {
            let _ = core.keep.drop_sending(key).await;
        }
        core.note(m, &words::line::not_sent(&e, &core.line.name()));
    }
}

fn pass(core: &Core, m: &Value) -> Result<(), LineError> {
    let name = m["type"].as_str().unwrap_or("");
    // Looked at once more at the last step before the line: these words and no others.
    if !PAGE_PASSES.contains(&name) {
        return Err(LineError::NotYet);
    }
    let session = |row: &str| match core.list.goes(row) {
        Some(list::Goes::Computer { session }) => Some(session),
        Some(list::Goes::Arena { .. }) => None,
        // A row the list does not hold, such as a hit of a search, says itself which session it is.
        Some(list::Goes::Kept) | None => row.strip_prefix("s:").map(str::to_string),
    };
    let turned =
        turned(Way::PhoneToComputer, name, m.clone(), "row", "session", &session).ok_or(LineError::NotThere)?;
    core.line.put(&turned, Some(Waits::Page(m.clone(), Instant::now() + ANSWER)))?;
    if (name == "phone_follow" || name == "phone_leave")
        && let Some(up) = core.line.held().up.as_mut()
    {
        up.follows = name == "phone_follow";
    }
    Ok(())
}

/// The page follows something that is not the computer's from now on: a session followed there is let go. With none
/// followed nothing is said, and with no line there is nothing to end.
pub(crate) fn leaves(core: &Core) {
    let follows = core.line.held().up.as_mut().is_some_and(|up| std::mem::take(&mut up.follows));
    if follows {
        let _ = core.line.say(&json!({"type": "phone_leave"}));
    }
}

/// A message `name` of the list `way` with the name `from` of its session's fields, at every depth, made `to`, and their
/// values by `name_of`. Only fields the list says are a session's: one that is called so in a call's own arguments is
/// the call's. None: a value has no other name.
fn turned(
    way: Way,
    name: &str,
    m: Value,
    from: &str,
    to: &str,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> Option<Value> {
    let what = names::find(way, name)?;
    let Value::Object(mut o) = m else { return None };
    if what.about != About::Line {
        turn(&mut o, from, to, name_of)?;
    }
    deep(&mut o, what.fields, from, to, name_of)?;
    Some(Value::Object(o))
}

fn turn(o: &mut Map<String, Value>, from: &str, to: &str, name_of: &dyn Fn(&str) -> Option<String>) -> Option<()> {
    if let Some(v) = o.remove(from).filter(|v| !v.is_null()) {
        o.insert(to.into(), json!(name_of(v.as_str()?)?));
    }
    Some(())
}

fn deep(
    o: &mut Map<String, Value>,
    fields: &'static [Field],
    from: &str,
    to: &str,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> Option<()> {
    for f in fields {
        if f.name == "session" {
            turn(o, from, to, name_of)?;
        } else if let Some(v) = o.get_mut(f.name) {
            within(v, &f.kind, from, to, name_of)?;
        }
    }
    Some(())
}

fn within(
    v: &mut Value,
    kind: &'static Kind,
    from: &str,
    to: &str,
    name_of: &dyn Fn(&str) -> Option<String>,
) -> Option<()> {
    match (kind, v) {
        (Kind::List(of, _), Value::Array(a)) => {
            a.iter_mut().map(|v| within(v, of, from, to, name_of)).collect::<Option<Vec<_>>>().map(drop)
        }
        (Kind::Object(fields), Value::Object(o)) => deep(o, fields, from, to, name_of),
        _ => Some(()),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_signs_in_or_answers_a_question_is_not_said_by_the_engines_other_parts() {
        let line = Line::default();
        let yes = json!({"type": "phone_answer", "session": "s", "id": "turn:1", "answer": "yes", "sign": "MEUCIQC7"});
        assert_eq!(line.say(&yes), Err(LineError::NotYet));
        for own in OWN {
            assert_eq!(line.say(&json!({"type": own})), Err(LineError::NotYet));
            assert!(!PAGE_PASSES.contains(own));
        }
        assert_eq!(line.say(&json!({"type": "phone_flows"})), Err(LineError::NoComputer));
    }

    #[tokio::test]
    async fn lines_are_taken_apart_wherever_they_were_cut() {
        let (mut far, from) = tokio::io::duplex(3);
        let mut hears = Hears { from, had: Vec::new(), seen: 0 };
        let writes = tokio::spawn(async move { far.write_all(b"one\n\nthree\nin part").await });
        assert_eq!(hears.next().await.unwrap(), b"one");
        assert_eq!(hears.next().await.unwrap(), b"");
        assert_eq!(hears.next().await.unwrap(), b"three");
        assert_eq!(hears.next().await.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        writes.await.unwrap().unwrap();
    }

    #[test]
    fn a_later_computers_words_are_left_out_and_a_question_is_taken_whole_or_not_at_all() {
        let refused = br#"{"type":"phone_refused","why":"tired","text":"It sleeps."}"#;
        assert_eq!(refusal(&read(refused).unwrap().1), LineError::Refused("failed".into(), Some("It sleeps.".into())));
        let long = "x".repeat(limits::BODY + 1);
        let ask = json!({"type": "phone_ask", "session": "s", "id": "turn:1", "body": long});
        assert_eq!(read(&line_of(&ask)), None);
        assert_eq!(read(b"[]"), None);
        assert_eq!(read(b"{\"type\":\"show_sheet\",\"sheet\":1}"), None);
    }
}
