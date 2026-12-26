//! The line to the computer: its addresses dialled in turn, TLS 1.3 with the pinned key, hello and proof, `alive`,
//! coming back; and what the page says that goes on to a session, with a session's name in the row's place.
//!
//! One task (`keep`) has the line, from the first `shell_keys` on. It is up while the app is in front and for
//! [`BEHIND`] after; then it is let go, and nothing is dialled and no timer runs until the app is in front again.
//!
//! **Nothing waits to be sent.** What is said with no line up is refused at once, and what was said and not answered
//! when a line broke is told to who said it: neither goes off by itself later. A yes does not go through [`Line::say`]
//! at all, but through [`State::answer`], on the line it was signed for.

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
use crate::sheet::Question;
use crate::wire::names::{self, About, Field, Kind, PAGE_PASSES, TO_PAGE_PASSES, Way};
use crate::wire::{keys, limits, shape, texts};
use crate::{Core, Key, No, arena, held, list, newer, page, pair, sheet, thread, words};

/// What of the page's this part answers beside [`PAGE_PASSES`].
pub const PAGE: &[&str] = &["page_watch"];

/// How long the line stays up behind another app.
pub const BEHIND: Duration = Duration::from_secs(30);
/// How long one address is waited for before the next is tried.
const CONNECT: Duration = Duration::from_secs(3);
/// How long an answer is waited for on a line that lives.
pub(crate) const ANSWER: Duration = Duration::from_secs(30);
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
    /// What the shell's lasting notice says now, and none while it is not there.
    notice: Mutex<Option<&'static str>>,
    /// Held by whoever writes down what a session told: a computer is forgotten once none does any more.
    pub(crate) telling: Arc<tokio::sync::RwLock<()>>,
}

#[derive(Default)]
pub(crate) struct State {
    /// None: the file was not read yet.
    pub paired: Option<Paired>,
    pub keys: Option<Keys>,
    front: Front,
    /// The task runs.
    kept: bool,
    pub stands: Stands,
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
    /// The questions that came last, for their sheets.
    pub asked: Vec<Arc<Question>>,
    /// How often a sheet was asked for: of two that are fetched the later one opens.
    pub opens: u64,
    /// The app locked itself.
    pub locked: bool,
    /// The session the page shows: followed again on every new line.
    follows: Option<Follows>,
    watch: Option<Watch>,
    /// The newer version of the app that is out.
    pub newer: Option<String>,
    /// The rows whose draft the page was told since it is there.
    pub told: HashSet<String>,
    /// What the page was told of all this last.
    pub said: Option<Value>,
    /// The page said that it is there.
    pub page: bool,
    /// That this phone was removed on a computer, for the page once it is there.
    pub removed: Option<String>,
    next: u64,
    /// How many lines were in: the number of the last.
    lines: u64,
}

/// A session of a computer's that the page follows.
#[derive(Debug, Clone, PartialEq)]
struct Follows {
    of: String,
    session: String,
    /// The number of its `phone_follow` that was said last, 0 for none: an answer to an older one is about nothing that
    /// is followed now, though it may name the same session.
    n: u64,
}

/// A run that is watched ("Keep watching"): the line stays up behind until it ends.
#[derive(Debug)]
struct Watch {
    of: String,
    row: String,
    /// The page's message, until the computer named the run as one that works: if it does not, that is said.
    asked: Option<Value>,
    /// By both clocks: the one of the system may stand still while the phone sleeps, the phone's own may be set anew.
    since: i64,
    until: Instant,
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
pub(crate) struct Up {
    /// Its computer's id.
    pub of: String,
    /// Its own number: what was asked on another one is not answered on it.
    pub line: u64,
    /// The computer's random bytes of its beginning: a yes is signed for them.
    pub nonce: [u8; 32],
    pub can: Vec<String>,
    pub rights: Vec<String>,
    out: mpsc::Sender<Vec<u8>>,
    waits: HashMap<u64, Waits>,
    /// `state` was asked for after `behind`, and did not come yet.
    behind: bool,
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
    pub nonce: [u8; 32],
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
    /// The paired computer itself, by its certificate, answered this phone's proof with `not_paired`: it was removed
    /// there. Nothing else a line may end with is this one, as it takes away what is kept.
    #[error("removed on the computer")]
    Removed,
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
        self.held().put(m, waits)
    }
}

impl State {
    fn put(&mut self, m: &Value, waits: Option<Waits>) -> Result<u64, LineError> {
        let name = m["type"].as_str().filter(|t| !OWN.contains(t)).ok_or(LineError::NotYet)?;
        let mut m = m.clone();
        self.next += 1;
        let n = self.next;
        // A follow and a leave have theirs whoever says them: an answer that comes late is told apart by it.
        if waits.is_some() || matches!(name, "phone_follow" | "phone_leave") {
            m["n"] = json!(n);
        }
        let shown = self.paired.as_ref().and_then(Paired::shown).map(|c| c.id.clone()).ok_or(LineError::NoComputer)?;
        // The line to a computer that was shown before stands for a moment more: nothing is said on it.
        let up = self.up.as_mut().filter(|u| u.of == shown).ok_or(LineError::Away)?;
        let not = |why: &str| LineError::Refused(why.into(), None);
        let (what, m) = shape::read(Way::PhoneToComputer, &m).map_err(|_| not("wrong"))?;
        let said = line_of(&m);
        if said.len() > limits::LINE_TO_COMPUTER {
            // The computer would end the line for it.
            return Err(not("too_long"));
        }
        up.out.try_send(said).map_err(|_| LineError::Away)?;
        if let Some(w) = waits {
            up.waits.insert(n, w);
        }
        if what.name == "phone_follow"
            && let Some(f) = self.follows.as_mut().filter(|f| m["session"] == f.session.as_str())
        {
            f.n = n;
        }
        Ok(n)
    }

    /// The line that is up, if it is the shown computer's.
    pub fn way(&self) -> Option<&Up> {
        self.up.as_ref().filter(|u| self.is_shown(&u.of))
    }

    pub fn is_shown(&self, id: &str) -> bool {
        self.paired.as_ref().is_some_and(|p| p.shown.as_deref() == Some(id))
    }

    pub fn shown_id(&self) -> Option<String> {
        self.paired.as_ref().and_then(|p| p.shown.clone())
    }

    /// The name of a paired computer, for a sentence.
    pub fn name_of(&self, id: &str) -> String {
        let found = self.paired.as_ref().and_then(|p| p.computers.iter().find(|c| c.id == id));
        words::line::named(found.map_or("", |c| &c.name))
    }

    /// The answer to a question (`phone_answer`), said on the line it was asked on and no other: with a signature a yes,
    /// without one a no. The number it has there.
    pub fn answer(&mut self, q: &Question, sign: Option<&[u8]>) -> Result<u64, LineError> {
        self.next += 1;
        let n = self.next;
        let up = self.way().filter(|u| u.of == q.of && u.line == q.line).ok_or(LineError::Away)?;
        let mut m = json!({"type": "phone_answer", "n": n, "session": q.session, "id": q.id, "answer": "no"});
        if let Some(sign) = sign {
            (m["answer"], m["sign"]) = (json!("yes"), json!(STANDARD.encode(sign)));
        }
        let (_, m) = shape::read(Way::PhoneToComputer, &m).map_err(|_| LineError::Refused("wrong".into(), None))?;
        up.out.try_send(line_of(&m)).map_err(|_| LineError::Away)?;
        Ok(n)
    }

    /// Whether a run of this computer's is watched still.
    fn watches(&self, id: &str) -> bool {
        self.watch.as_ref().is_some_and(|w| w.of == id && Instant::now() < w.until)
    }

    /// How the computer stands, as `app_state` has it, and the whole line at the top: the computer's trouble first,
    /// then Arena's.
    pub fn tells(&self, m: &mut Value, arena: arena::Stands, now: i64) {
        self.computers(m, arena, now);
        if m["top"].is_null() {
            match arena {
                arena::Stands::Away(since) => m["top"] = json!(words::arena::away(since, now)),
                arena::Stands::Refuses => m["top"] = json!(words::arena::KEY_REFUSED),
                arena::Stands::Unknown | arena::Stands::Answers => {}
            }
        }
    }

    fn computers(&self, m: &mut Value, arena: arena::Stands, now: i64) {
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
                let away = words::line::away(&name, *since, now, why);
                // And what is left without it.
                m["top"] = json!(match arena {
                    arena::Stands::Unknown => away,
                    arena::Stands::Answers => format!("{away} {}", words::arena::THROUGH_ARENA),
                    arena::Stands::Away(_) => format!("{away} {}", words::arena::NEITHER),
                    arena::Stands::Refuses => format!("{away} {}", words::arena::KEY_REFUSED),
                });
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
            Some("shell_watch_ended") => {
                drop(state);
                unwatched(core);
            }
            _ => return,
        }
    }
    if m["type"] == "shell_front" {
        in_front(core);
    }
    line.wake.notify_one();
}

/// The computer is told whether the person looks at the session that is followed: one who does is not told by a notice
/// too.
fn in_front(core: &Core) {
    let said = {
        let state = core.line.held();
        let follows = state.follows.as_ref().filter(|f| state.way().is_some_and(|u| u.of == f.of));
        follows.map(|f| json!({"type": "in_front", "session": f.session, "front": state.front == Front::Yes}))
    };
    if let Some(m) = said {
        let _ = core.line.say(&m);
    }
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

/// What the line's part holds in memory of a computer that is taken off, or of all: the session that is followed and
/// the run that is watched.
pub(crate) fn let_go(core: &Core, id: Option<&str>) {
    let watched = {
        let mut state = core.line.held();
        state.follows.take_if(|f| id.is_none_or(|id| id == f.of));
        state.watch.take_if(|w| id.is_none_or(|id| id == w.of))
    };
    if watched.is_some() {
        notice(core);
    }
}

/// Comes back once no line to one of these computers stands: from then on nothing it said is still taken in, and what a
/// session told until then is written down.
pub(crate) async fn over(core: &Core, ids: &[&str]) {
    loop {
        let mut ended = std::pin::pin!(core.line.ended.notified());
        ended.as_mut().enable();
        if core.line.held().up.as_ref().is_none_or(|u| !ids.contains(&u.of.as_str())) {
            drop(core.line.telling.write().await);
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
    /// The computer said that this phone is not one of its any more.
    Removed,
}

async fn keep(core: Arc<Core>) {
    pair::known(&core);
    pair::finish(&core).await;
    let mut tries = 0;
    loop {
        let began = Instant::now();
        // Each time the line is looked at, with one up or none: a run that was watched for its longest, or whose
        // computer is not the shown one any more or refuses this phone for good, is not watched.
        watched_long(&core);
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
                    Err(LineError::Removed) => {
                        // Not what a pairing meanwhile made of it.
                        pair::removed(&core, &computer.id, Some(computer.added)).await;
                        tries = 0;
                        continue;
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
            Ended::LetGo | Ended::Removed => {}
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

/// Whether somebody looks, or did a moment ago, or has a run watched.
fn wanted(state: &State) -> bool {
    match state.front {
        Front::Never => false,
        Front::Yes => true,
        Front::Behind(since) => since.elapsed() < BEHIND || state.shown_id().is_some_and(|id| state.watches(&id)),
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
) -> Result<(Given, IpAddr), LineError> {
    let id = pair::id_of(&computer);
    let known = matches!(phone, As::Known(_));
    // Its certificate is the paired computer's from here on, or there is no line.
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
            Some(("phone_welcome", welcome)) => return Ok((Given { id, wire, nonce, welcome }, address)),
            Some(("phone_refused", m)) if known && m["why"] == "not_paired" => return Err(LineError::Removed),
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
    let (port, (given, address)) = match by_code {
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
                k.learns(&given.welcome, address, core.clock.now());
            })
            .is_some()
    };
    if there {
        pair::save(core).await;
    }
    Ok(given)
}

// ---- the line that is in ----

async fn serve(core: &Arc<Core>, given: Given) -> Ended {
    let Given { id, wire, nonce, welcome } = given;
    let Wire { mut hears, mut says } = wire;
    let strings = |k: &str| -> Vec<String> {
        welcome[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
    };
    let (out, mut said) = mpsc::channel(WAITING);
    let number = {
        let mut state = core.line.held();
        if !stays(&state, &id) {
            return Ended::LetGo;
        }
        let (can, rights) = (strings("can"), strings("rights"));
        state.lines += 1;
        let line = state.lines;
        state.up = Some(Up { of: id.clone(), line, nonce, can, rights, out, waits: HashMap::new(), behind: false });
        state.stands = Stands::Up;
        line
    };
    page::state(core);
    newer::said(core, welcome["version"].as_str().unwrap_or("")).await;
    // The list anew; what changes in it the computer says by itself.
    let _ = core.line.say(&json!({"type": "phone_list"}));
    follow_again(core);
    sheet::line_is_up(core, &id);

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
            let gone = {
                let state = core.line.held();
                match (state.front, &state.watch) {
                    (Front::Behind(_), Some(w)) if state.watches(&id) => w.until,
                    (Front::Behind(since), _) => since + BEHIND,
                    _ => lost,
                }
            };
            tokio::select! {
                line = hears.next() => {
                    let Ok(line) = line else { return Ended::Lost(LineError::Away) };
                    if !stays(&core.line.held(), &id) {
                        return Ended::LetGo;
                    }
                    lost = Instant::now() + limits::LOST;
                    if let Some((name, m)) = read(&line)
                        && let Some(ended) = heard(core, &id, number, name, m, &rows).await
                    {
                        return ended;
                    }
                    late(core);
                    watched_long(core);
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
        let up = state.up.take();
        sheet::line_is_gone(core, &mut state);
        up
    };
    core.line.ended.notify_waiters();
    for waits in up.into_iter().flat_map(|u| u.waits.into_values()) {
        match waits {
            Waits::Engine(tx) => drop(tx.send(Err(LineError::Broke))),
            Waits::Page(m, _) => unanswered(core, &m, &LineError::Broke),
        }
    }
    list::computer_gone(core, &id).await;
    if let Ended::Removed = ended {
        // Said on a line that was signed in to by the computer's own key: only this takes away what is kept of it.
        pair::removed(core, &id, None).await;
        return Ended::LetGo;
    }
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

/// What was said and not answered, though the line lives. A line that lives is read every few seconds, so this is looked
/// at then. Whoever said something with a number, a key or a Stop hears of it: what became of it is not known. Words for
/// a session stay written down with their key (`keep`), as the computer may have them.
fn late(core: &Arc<Core>) {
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
        if m["type"] == "phone_send" {
            core.note(&m, &words::line::no_word(&core.line.name()));
        } else {
            unanswered(core, &m, &LineError::Late);
        }
    }
    sheet::late(core);
}

/// The page is told what became of something it said, if it could tell by itself what the sentence is about.
fn unanswered(core: &Core, m: &Value, why: &LineError) {
    if !m["n"].is_null() || !m["key"].is_null() || m["type"] == "phone_stop" {
        core.note(m, &words::line::not_done(why, &core.line.name()));
    }
}

/// One message on a line that is in. Some: the line is over.
async fn heard(
    core: &Arc<Core>,
    id: &str,
    line: u64,
    name: &str,
    m: Value,
    rows: &mpsc::UnboundedSender<Value>,
) -> Option<Ended> {
    let waits = answers(core, &m);
    // Before who asked for it goes on: the question is there then.
    let asked = if name == "phone_ask" { sheet::came(core, id, line, &m) } else { None };
    if let Some(key) = m["key"].as_str() {
        // Whatever the computer says of words by their key (`took`, `user`, `queued`, `deferred`, a refusal), it has
        // heard them: they are not on their way any more. Before the page is told, so that a start after it finds none.
        let _ = core.keep.drop_sending(key).await;
    }
    let follow = name == "phone_follow" || name == "phone_refused" && m["of"] == "phone_follow";
    if follow {
        // The answer to a follow that was overtaken: what is followed now is as it was, and only a page that counts its
        // own can tell what this is about.
        let older = m["n"].as_u64().is_some_and(|n| core.line.held().follows.as_ref().is_none_or(|f| f.n != n));
        if older && !matches!(&waits, Some(Waits::Page(said, _)) if !said["n"].is_null()) {
            return None;
        }
        if !older && (name == "phone_refused" || !m["error"].is_null()) {
            forget_follow(core, m["session"].as_str());
        }
    }
    let of_leave = name == "phone_leave" || name == "phone_refused" && m["of"] == "phone_leave";
    if of_leave && !m["n"].is_null() && waits.is_none() {
        // The engine's own leave.
        return None;
    }
    match (name, waits) {
        (_, Some(Waits::Engine(tx))) => {
            let _ = tx.send(if name == "phone_refused" { Err(refusal(&m)) } else { Ok(m) });
        }
        ("phone_refused", Some(Waits::Page(said, _))) => {
            core.note(&said, &words::line::not_done(&refusal(&m), &core.line.name()));
        }
        ("phone_refused", None) if m["of"] == "phone_answer" => {
            let why = refusal(&m);
            // With its sheet closed the page says it, at the row.
            if !sheet::refused(core, &m, &why)
                && let Some(session) = m["session"].as_str()
            {
                let said = json!({"type": "page_open", "row": list::row_of_session(session)});
                core.note(&said, &words::line::refused_answer(&why, &core.line.name()));
            }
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
                Some("removed") => Ended::Removed,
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
        ("phone_ask", None) => {
            if let Some(q) = asked {
                core.calls.page(&sheet::to_page(&q, &sheet::row(&q)));
            }
        }
        ("phone_list", _) => {
            watched(core, id, &m);
            drop(rows.send(m));
        }
        (name, waits) if TO_PAGE_PASSES.contains(&name) => {
            answered_by(core, name, &m);
            match name {
                "answered" => sheet::answered(core, id, &m),
                // Closed there: not asked for again on the next line. With a number it answers the phone's own leave,
                // and the same session may be followed anew by then.
                "phone_leave" if m["n"].is_null() => forget_follow(core, m["session"].as_str()),
                "behind" => behind(core, &m),
                _ => {}
            }
            if name == "state"
                && let Some(session) = m["session"].as_str()
                // Being forgotten just now: nothing of it is written down any more.
                && let Ok(telling) = core.line.telling.clone().try_read_owned()
            {
                if let Some(up) = core.line.held().up.as_mut() {
                    up.behind = false;
                }
                // The last turns of the session that is followed are kept, as those of one that was opened are:
                // beside the line, which does not wait for the disk.
                let (own, id, session, m) = (core.clone(), id.to_string(), session.to_string(), m.clone());
                core.run(async move {
                    thread::told(&own, &id, &session, &m).await;
                    drop(telling);
                });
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
        // Signing in is over, a thread nobody waits for any more.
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

/// What a session tells answers some words of the page's though it has not their number: the end of a turn every Stop
/// said to it, the queue as it stands every word about it, a question closed what was picked for it.
fn answered_by(core: &Core, name: &str, m: &Value) {
    let is = |said: &str| match name {
        "turn_end" => said == "phone_stop",
        "queue" | "queue_error" => said.starts_with("queue_"),
        "question_closed" => said == "question_answer",
        "state" => said == "state",
        _ => false,
    };
    let row = m["session"].as_str().map(list::row_of_session);
    if let Some(up) = core.line.held().up.as_mut() {
        let of = |said: &Value| said["type"].as_str().is_some_and(is) && said["row"].as_str() == row.as_deref();
        up.waits.retain(|_, w| !matches!(w, Waits::Page(said, _) if of(said)));
    }
}

// ---- a session followed ----

/// The session the page shows is followed on the line that is new: its `state` comes, and the turn so far as if it
/// were new. The page did not ask, so nothing it is told of it has a number.
fn follow_again(core: &Core) {
    let follows = {
        let state = core.line.held();
        state.follows.as_ref().filter(|f| state.way().is_some_and(|u| u.of == f.of)).map(|f| f.session.clone())
    };
    if let Some(session) = follows {
        let _ = core.line.say(&json!({"type": "phone_follow", "session": session}));
        in_front(core);
    }
}

/// Messages of the followed session were left out: its state is asked for, once until it comes.
fn behind(core: &Core, m: &Value) {
    let first = core.line.held().up.as_mut().is_some_and(|up| !std::mem::replace(&mut up.behind, true));
    if first {
        let _ = core.line.say(&json!({"type": "state", "session": m["session"]}));
    }
}

fn forget_follow(core: &Core, session: Option<&str>) {
    core.line.held().follows.take_if(|f| session == Some(&f.session));
}

// ---- "Keep watching" ----

/// How long a run is watched at most: Android lets such a notice stand no longer.
const WATCH: Duration = Duration::from_secs(6 * 3600);

/// Whether a row's state is one of work that goes on: a run that waits for a yes is not over.
fn works(state: &Value) -> bool {
    matches!(state.as_str(), Some("working" | "waiting"))
}

/// `page_watch`. The computer's list says whether the run works: it is asked for anew.
fn watch(core: &Arc<Core>, m: &Value) {
    let row = m["row"].as_str().unwrap_or("").to_string();
    if m["on"] == true {
        let mut state = core.line.held();
        let Some(of) = state.way().map(|u| u.of.clone()) else {
            drop(state);
            return core.note(m, &words::line::not_sent(&LineError::Away, &core.line.name()));
        };
        let (since, until) = (core.clock.now(), Instant::now() + WATCH);
        state.watch = Some(Watch { of, row, asked: Some(m.clone()), since, until });
        drop(state);
        let _ = core.line.say(&json!({"type": "phone_list"}));
    } else if core.line.held().watch.take_if(|w| w.row == row).is_none() {
        return;
    }
    notice(core);
    core.line.wake.notify_one();
}

/// The list says how the watched run stands: once it does not work any more it is not watched. The list's first part
/// begins with all that works, so one that is not in it does not.
fn watched(core: &Core, id: &str, m: &Value) {
    let over = {
        let mut state = core.line.held();
        let Some(w) = state.watch.as_mut().filter(|w| w.of == id) else { return };
        let mut rows = m["rows"].as_array().into_iter().flatten();
        let works = rows.find(|r| list::name_of(id, r) == w.row).map(|r| works(&r["state"]));
        let mut gone = m["gone"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let gone = gone.any(|g| w.row.split_once(':').is_some_and(|(_, own)| own == g));
        if works == Some(true) {
            w.asked = None;
            return;
        }
        if works.is_none() && !gone && m["part"] != "first" {
            return;
        }
        state.watch.take()
    };
    if let Some(m) = over.and_then(|w| w.asked) {
        core.note(&m, words::line::NOTHING_TO_WATCH);
    }
    notice(core);
    core.line.wake.notify_one();
}

/// Six hours by either clock, and only while its computer is the shown one and is dialled: no line goes to another, or
/// to one that refused this phone for good, so nothing would say when its run is over.
fn watched_long(core: &Core) {
    let now = core.clock.now();
    let over = |w: &mut Watch| Instant::now() >= w.until || now.saturating_sub(w.since) >= WATCH.as_millis() as i64;
    let ended = {
        let mut state = core.line.held();
        let (shown, refused) = (state.shown_id(), state.refused.clone());
        let no_line = |w: &Watch| shown.as_deref() != Some(w.of.as_str()) || refused.as_deref() == Some(w.of.as_str());
        state.watch.take_if(|w| over(w) || no_line(w)).is_some()
    };
    if ended {
        notice(core);
        core.line.wake.notify_one();
    }
}

/// The shell, or the person, ended the notice (`shell_watch_ended`): nothing is watched any more, and the notice is
/// known to be gone. Both under the notice's own lock: one who says how it stands in the same moment says it before
/// this or after it, and never puts back a notice that nobody would end. An answer that still comes from Arena comes on
/// without one.
fn unwatched(core: &Core) {
    let mut there = held(&core.line.notice);
    core.line.held().watch = None;
    *there = None;
}

/// The shell's one lasting notice: there while a run is watched or an answer comes from Arena, and ended when neither is
/// so any more. Called after each change of the two, with neither's lock held. What is so is looked at and said under a
/// lock of its own, so that of two who say it at once none says the older last.
pub(crate) fn notice(core: &Core) {
    let mut there = held(&core.line.notice);
    let answers = arena::answers(core);
    let watched = core.line.held().watch.is_some();
    let text = match (watched, answers) {
        (true, _) => Some(words::line::WATCHING),
        (_, true) => Some(words::arena::NOTICE),
        _ => None,
    };
    if *there != text {
        core.calls.shell(&json!({"type": "show_notice", "text": text}));
        *there = text;
    }
}

// ---- what the page says ----

/// [`PAGE`], and all of [`PAGE_PASSES`] that does not go through Arena.
pub async fn page(core: &Arc<Core>, m: &Value) {
    debug_assert!(m["type"].as_str().is_some_and(|t| PAGE.contains(&t) || PAGE_PASSES.contains(&t)));
    pair::known(core);
    if m["type"] == "page_watch" {
        return watch(core, m);
    }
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

/// How long the computer's answer to one of the page's is waited for: longer where a driver may have to begin first.
fn answered_within(name: &str) -> Duration {
    match name {
        "phone_follow" | "phone_new" => limits::BEGINS_HEARD,
        _ => ANSWER,
    }
}

fn pass(core: &Core, m: &Value) -> Result<(), LineError> {
    let name = m["type"].as_str().unwrap_or("");
    // Looked at once more at the last step before the line: these words and no others.
    if !PAGE_PASSES.contains(&name) {
        return Err(LineError::NotYet);
    }
    let session = |row: &str| session_of(core, row);
    let turned =
        turned(Way::PhoneToComputer, name, m.clone(), "row", "session", &session).ok_or(LineError::NotThere)?;
    {
        let mut state = core.line.held();
        if name == "phone_follow" || name == "phone_leave" {
            // Though there is no line now: what the page shows is followed once there is one.
            let session = turned["session"].as_str().map(str::to_string);
            state.follows = state.shown_id().zip(session).map(|(of, session)| Follows { of, session, n: 0 });
        }
        state.put(&turned, Some(Waits::Page(m.clone(), Instant::now() + answered_within(name))))?;
    }
    if name == "phone_follow" {
        in_front(core);
    }
    Ok(())
}

/// The session of the shown computer that a row is, or runs in. None: it is no session's, or a chat goes through Arena
/// now.
pub(crate) fn session_of(core: &Core, row: &str) -> Option<String> {
    match core.list.goes(row) {
        Some(list::Goes::Computer { session }) => Some(session),
        Some(list::Goes::Arena { .. }) => None,
        // A row the list does not hold, such as a hit of a search, says itself which session it is.
        Some(list::Goes::Kept) | None => row.strip_prefix("s:").map(str::to_string),
    }
}

/// The page follows something that is not the computer's from now on: a session followed there is let go. With none
/// followed nothing is said, and with no line there is nothing to end.
pub(crate) fn leaves(core: &Core) {
    let follows = core.line.held().follows.take();
    if follows.is_some() {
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
    fn what_a_driver_begins_for_is_waited_for_longer_than_the_computer_takes() {
        for name in ["phone_follow", "phone_new"] {
            assert!(answered_within(name) > limits::BEGINS && answered_within(name) > ANSWER, "{name}");
        }
        for name in PAGE_PASSES.iter().filter(|n| !["phone_follow", "phone_new"].contains(n)) {
            assert_eq!(answered_within(name), ANSWER, "{name}");
        }
    }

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
