//! What the phone process knows at one moment: its key, the paired phones, the code and who is asked about, the lines
//! that are up, the person's own programs that listen, and where phones are answered. One lock holds all of it, so that
//! a phone taken away while it signs in does not come in after all.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::code::{ADDRESSES, Code};
use ca_phone::wire::names::Way;
use ca_phone::wire::{keys, limits, shape, texts};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot, watch};

use super::super::cert::Key;
use super::super::pair::{self, Answer, Asked, Pairing, Told};
use super::super::phones::{self, Kept, Phone};
use super::{Desk, Line, Now, WAITING};

/// The computer's key as lines need it.
pub struct Own {
    /// The SHA-256 of its public half.
    pub hash: [u8; 32],
    pub tls: Arc<rustls::ServerConfig>,
}

impl Own {
    fn of(key: &Key) -> Result<Own, String> {
        let tls =
            super::tls(key.certificate()?, key.private()).map_err(|e| format!("The computer's certificate: {e}"))?;
        Ok(Own { hash: key.hash(), tls: Arc::new(tls) })
    }
}

/// Where phones are answered now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct At {
    pub addresses: Vec<IpAddr>,
    /// This computer's that count as public, where it has no other: answered on once the person names one.
    pub public: Vec<IpAddr>,
    /// What is wrong with it.
    pub text: Option<String>,
}

/// A line that is in, and what waits to be written on it.
pub struct Signed {
    pub line: Line,
    pub told: mpsc::Receiver<Arc<str>>,
}

/// A phone whose signature is good.
pub struct Known {
    pub id: String,
    /// Not seen for so long that the person is asked.
    pub away: bool,
}

/// Why a phone is not let in: a word of `phone_refused`, and more words.
pub type Out = (&'static str, String);

/// One of the person's own programs on this computer: a terminal, the window's dialog.
struct Local {
    to: std::sync::mpsc::Sender<String>,
    /// It asked how things stand, and is told each change.
    watches: bool,
}

/// Puts a line on its way to a window that lends its session.
pub type Tells = Box<dyn Fn(String) + Send>;

struct State {
    own: Arc<Own>,
    kept: Kept,
    pairing: Pairing,
    lines: BTreeMap<u64, Line>,
    locals: BTreeMap<u64, Local>,
    /// The windows that lend a session: they are told who asks to be let in, and nothing they say is an answer to it.
    windows: BTreeMap<u64, Tells>,
    at: At,
    /// Phones were switched off, or this process ends: nobody comes in any more.
    shut: Option<&'static str>,
    last: u64,
}

pub struct House {
    folder: PathBuf,
    /// The computer's name, as a phone shows it.
    name: String,
    desk: Arc<dyn Desk>,
    state: Mutex<State>,
    /// The phones that wait for a word whether they are in.
    owed: Arc<AtomicUsize>,
    /// Something happened that the process' loop has to look at: a code with an end of its own, a line that ended.
    pub changed: Arc<Notify>,
    /// Says on the desktop that a phone waits for an answer, when nobody listens here.
    notice: fn(&str),
    /// A key nobody has the other half of (SPKI): what the signature of a phone nobody knows is held against.
    nobody: Vec<u8>,
}

/// The key a proof is held against: the phone's own, and for one that nobody knows (or whose key was spoilt in the
/// file) a key of nobody's. So the same work is done for each, and how long the answer takes does not tell a paired
/// phone's id from one made up.
fn held_against<'a>(known: Option<Vec<u8>>, nobody: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
    match known.filter(|who| keys::point(who).is_ok()) {
        Some(who) => who.into(),
        None => nobody.into(),
    }
}

/// A phone that waits for a word whether it is in; until this is dropped the process does not end.
pub struct Owed(Arc<AtomicUsize>, Arc<Notify>);

impl Drop for Owed {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        self.1.notify_one();
    }
}

/// The most lines one phone may have: a new one, and the one before that is not known to be lost.
const LINES: usize = 2;

fn milliseconds() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

pub fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    SystemRandom::new().fill(&mut bytes).ok()?;
    Some(bytes)
}

pub fn base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn bytes(m: &Value, field: &str) -> Vec<u8> {
    m[field].as_str().and_then(|s| STANDARD.decode(s).ok()).unwrap_or_default()
}

fn not_paired() -> Out {
    ("not_paired", "This phone is not paired with this computer.".into())
}

impl House {
    /// The key and the phones of the data folder, made there when this is the first time.
    pub fn open(data: &Path, name: &str, desk: Arc<dyn Desk>, notice: fn(&str)) -> Result<House, String> {
        let folder = phones::folder(data);
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700));
        }
        let kept = Kept::read(&folder)?.unwrap_or_default();
        let own = Arc::new(Own::of(&Key::of(&folder)?)?);
        let state = State {
            own,
            kept,
            pairing: Pairing::default(),
            lines: BTreeMap::new(),
            locals: BTreeMap::new(),
            windows: BTreeMap::new(),
            at: At::default(),
            shut: None,
            last: 0,
        };
        let name = shape::cut(name, ca_phone::wire::code::NAME);
        let (state, owed, changed) = (Mutex::new(state), Arc::default(), Arc::default());
        let nobody = Key::made()?.public();
        Ok(House { folder, name, desk, state, owed, changed, notice, nobody })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn desk(&self) -> &Arc<dyn Desk> {
        &self.desk
    }

    pub fn own(&self) -> Arc<Own> {
        self.state().own.clone()
    }

    // Signing in.

    /// The phone whose `phone_proof` this is. One that nobody knows and a wrong signature are told the same.
    pub fn proved(&self, m: &Value, nonce: &[u8; 32], own: &Own) -> Result<Known, Out> {
        let id = m["id"].as_str().unwrap_or_default();
        let known = self.state().kept.find(id).cloned();
        let who = held_against(known.as_ref().map(Phone::who), &self.nobody);
        keys::check(&who, &texts::who(&own.hash, nonce, id), &bytes(m, "sign")).map_err(|_| not_paired())?;
        let known = known.ok_or_else(not_paired)?;
        let away = milliseconds().saturating_sub(known.last()) > limits::AWAY.as_millis() as i64;
        Ok(Known { id: known.id, away })
    }

    /// The person is asked about a paired phone that was away for long.
    pub fn ask_away(&self, id: &str, from: IpAddr) -> Result<pair::Open, Out> {
        let mut s = self.state();
        s.open()?;
        let known = s.kept.find(id).ok_or_else(not_paired)?;
        let (name, seen, right) = (known.name.clone(), known.last(), known.right());
        let asked = s.pairing.ask(Asked::Away { id: id.into(), name: name.clone(), seen, right }, from);
        s.wants(asked.0);
        // Said on the desktop too while a window lends: twice is better than a phone nobody heard of.
        if s.locals.is_empty() {
            (self.notice)(&format!(
                "{name} was not here for a long time and asks to be let in again. In a terminal: code-arena phone add --again"
            ));
        }
        Ok(asked)
    }

    /// A `phone_pair`: its id, and the question to the person about it.
    pub fn pair(
        &self,
        m: &Value,
        nonce: &[u8; 32],
        own: &Own,
        from: IpAddr,
    ) -> Result<(String, u64, oneshot::Receiver<Answer>), Out> {
        let (secret, who, yes) = (bytes(m, "secret"), bytes(m, "who"), bytes(m, "yes"));
        let name = m["name"].as_str().unwrap_or_default();
        let old = |why: &'static str| {
            let text = match why {
                "two_phones" => "Two phones came with this code: it is over. Show a new one on the computer.",
                _ => "This code is not good any more. Show a new one on the computer.",
            };
            (why, text.to_string())
        };
        let now = Instant::now();
        let mut s = self.state();
        s.open()?;
        s.pairing.holds(&secret, now).map_err(|e| old(e.0))?;
        let of_code: [u8; 16] = secret.as_slice().try_into().map_err(|_| old("code_old"))?;
        let text = texts::pair(&own.hash, nonce, &of_code, name, &who, &yes);
        if keys::check(&who, &text, &bytes(m, "proof")).is_err() || !on_the_curve(&yes) {
            return Err(("bad_proof", "The phone did not prove its key.".into()));
        }
        let digits = texts::digits(&own.hash, &of_code, &who, &yes);
        let id = keys::phone_id(&who);
        let asked = Asked::New { name: phones::shown(name), who, yes, digits };
        let (asked, told) = s.pairing.came(&secret, asked, from, now);
        s.tell(told);
        let (number, heard) = asked.map_err(|e| old(e.0))?;
        s.wants(number);
        Ok((id, number, heard))
    }

    /// The phone went, or waited too long, before the person answered.
    pub fn not_asked(&self, number: u64, late: bool) {
        let mut s = self.state();
        let told = s.pairing.left(number, late);
        s.tell(told);
        drop(s);
        self.changed.notify_one();
    }

    /// The phone is in: looked for once more, as it may have been taken away, or the key changed, since it proved who
    /// it is. `of` is the message that is answered.
    pub fn enter(&self, id: &str, nonce: [u8; 32], own: &Own, of: &Value) -> Result<Signed, Out> {
        let can = self.desk.can();
        let mut s = self.state();
        s.open()?;
        if s.own.hash != own.hash {
            return Err(not_paired());
        }
        let now = milliseconds();
        let phone = s.kept.phones.iter_mut().find(|p| p.id == id).ok_or_else(not_paired)?;
        phone.seen = now;
        let phone = phone.clone();
        s.keep(&self.folder);
        s.last += 1;
        let (out, told) = mpsc::channel(WAITING);
        let line = Line {
            number: s.last,
            id: phone.id.clone(),
            name: phone.name.clone(),
            yes: phone.yes(),
            nonce,
            computer: own.hash,
            out,
            now: Arc::new(Now {
                right: watch::channel(phone.right()).0,
                waits: AtomicUsize::new(0),
                over: watch::channel(None).0,
            }),
        };
        let addresses: Vec<String> = s.at.addresses.iter().map(IpAddr::to_string).take(ADDRESSES).collect();
        // The first line it is told, before anybody else has the line.
        line.tell(&json!({"type": "phone_welcome", "n": of["n"], "id": phone.id, "name": self.name,
            "version": ca_core::VERSION, "can": can, "rights": phone.rights, "addresses": addresses,
            "port": s.kept.port, "now": now}));
        // The one before the last is lost by now, whether that is known or not.
        let mut same: Vec<&Line> = s.lines.values().filter(|l| l.id == line.id).collect();
        while same.len() >= LINES {
            same.remove(0).end("");
        }
        s.lines.insert(line.number, line.clone());
        s.changed();
        Ok(Signed { line, told })
    }

    /// A line has ended.
    pub fn left(&self, line: &Line) {
        let mut s = self.state();
        s.lines.remove(&line.number);
        if let Some(p) = s.kept.phones.iter_mut().find(|p| p.id == line.id) {
            p.seen = milliseconds();
            s.keep(&self.folder);
        }
        s.changed();
        drop(s);
        self.changed.notify_one();
    }

    /// A phone is owed a word from now on.
    pub fn owes(&self) -> Owed {
        self.owed.fetch_add(1, Ordering::SeqCst);
        Owed(self.owed.clone(), self.changed.clone())
    }

    // The process.

    pub fn port(&self) -> u16 {
        self.state().kept.port
    }

    /// The port chosen, kept from now on.
    pub fn set_port(&self, port: u16) {
        let mut s = self.state();
        s.kept.port = port;
        s.keep(&self.folder);
    }

    pub fn set_at(&self, at: At) {
        let mut s = self.state();
        if s.at != at {
            s.at = at;
            s.changed();
        }
    }

    /// The code's end, when its time has come; when the next one does.
    pub fn tick(&self) -> Option<Instant> {
        let mut s = self.state();
        let told = s.pairing.tick(Instant::now());
        s.tell(told);
        s.pairing.next()
    }

    /// Nobody comes in any more, and every line ends with `why`.
    pub fn shut(&self, why: &'static str) {
        let mut s = self.state();
        s.shut = Some(why);
        let told = s.pairing.all_over("off");
        s.tell(told);
        s.lines.values().for_each(|l| l.end(why));
    }

    /// Whether a line is up, or a phone waits for the word that ends its own.
    pub fn busy(&self) -> bool {
        self.owed.load(Ordering::SeqCst) > 0 || !self.state().lines.is_empty()
    }

    /// How it stands, for a word that asks.
    pub fn status(&self) -> Value {
        let s = self.state();
        let addresses: Vec<String> = s.at.addresses.iter().map(IpAddr::to_string).collect();
        json!({"ok": true, "version": ca_core::VERSION, "pid": std::process::id(), "addresses": addresses,
            "port": s.kept.port, "text": s.at.text, "phones": s.kept.phones.len(), "here": s.lines.len()})
    }

    // The person's own programs.

    pub fn local_in(&self, to: std::sync::mpsc::Sender<String>) -> u64 {
        let mut s = self.state();
        s.last += 1;
        let number = s.last;
        s.locals.insert(number, Local { to, watches: false });
        number
    }

    /// It closed, and its code with it.
    pub fn local_out(&self, local: u64) {
        let mut s = self.state();
        s.locals.remove(&local);
        let told = s.pairing.closed(local);
        s.tell(told);
    }

    /// A window lends its session: it is told what waits, and from then on who asks and who asks no more.
    pub fn window_in(&self, tells: Tells) -> u64 {
        let mut s = self.state();
        s.last += 1;
        let number = s.last;
        s.windows.insert(number, tells);
        let open: Vec<Value> = s.pairing.wants().map(|(n, w)| asks(n, w)).collect();
        open.iter().for_each(|w| s.to_window(number, w));
        number
    }

    pub fn window_out(&self, window: u64) {
        self.state().windows.remove(&window);
    }

    /// One line of such a program's.
    pub fn local(&self, local: u64, line: &str) {
        let m: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let mut s = self.state();
        let done = match shape::read(Way::LocalToComputer, &m) {
            Ok((_, m)) => self.does(&mut s, local, &m),
            Err(e) => Err(format!("That is no message of the phones': {e}.")),
        };
        if let Err(text) = done {
            let of = m["type"].as_str().unwrap_or("nothing");
            s.to(local, &json!({"type": "phone_error", "n": m["n"], "of": of, "text": text}));
            if matches!(of, "phone_rights" | "phone_remove") {
                // It holds here whether it could be written down or not.
                s.changed();
            }
        }
        drop(s);
        // A code has an end of its own.
        self.changed.notify_one();
    }

    fn does(&self, s: &mut State, local: u64, m: &Value) -> Result<(), String> {
        match m["type"].as_str().unwrap_or_default() {
            "phones" => {
                if let Some(l) = s.locals.get_mut(&local) {
                    l.watches = true;
                }
                let mut all = s.phones();
                all["n"] = m["n"].clone();
                s.to(local, &all);
                let open: Vec<Value> = s.pairing.wants().map(|(n, w)| asks(n, w)).collect();
                open.iter().for_each(|w| s.to(local, w));
                Ok(())
            }
            "phone_code" => self.code(s, local, m),
            "phone_code_end" => {
                let told = s.pairing.closed(local);
                s.tell(told);
                Ok(())
            }
            "phone_allow" => self.allow(s, m),
            "phone_rights" => {
                let id = m["id"].as_str().unwrap_or_default();
                let right = pair::given(&m["rights"]).ok_or("A phone with no right at all is taken away instead.")?;
                let phone = s.kept.phones.iter_mut().find(|p| p.id == id).ok_or("There is no such phone.")?;
                let less = right < phone.right();
                let was = std::mem::replace(&mut phone.rights, phones::named(right));
                // What is taken away holds at once, written down or not; more is given only once it is written down.
                if !less && let Err(e) = s.kept.keep(&self.folder) {
                    if let Some(phone) = s.kept.phones.iter_mut().find(|p| p.id == id) {
                        phone.rights = was;
                    }
                    return Err(e);
                }
                let told = json!({"type": "phone_rights", "rights": phones::named(right)});
                for line in s.lines.values().filter(|l| l.id == id) {
                    line.set_right(right);
                    line.tell(&told);
                }
                if less {
                    // Written down before anybody is told that it is done.
                    s.kept.keep(&self.folder).map_err(unwritten)?;
                }
                s.changed();
                Ok(())
            }
            "phone_remove" if m["all"] == true => self.remove_all(s),
            "phone_remove" => {
                let id = m["id"].as_str().ok_or("Which phone? Its id is not said.")?;
                if s.kept.find(id).is_none() {
                    return Err("There is no such phone.".into());
                }
                s.kept.phones.retain(|p| p.id != id);
                s.gone(|p| p == id);
                s.kept.keep(&self.folder).map_err(unwritten)?;
                s.changed();
                Ok(())
            }
            other => Err(format!("{other} is not done here.")),
        }
    }

    fn code(&self, s: &mut State, local: u64, m: &Value) -> Result<(), String> {
        s.open().map_err(|(_, text)| text)?;
        if s.at.addresses.is_empty() {
            return Err(s.at.text.clone().unwrap_or_else(|| "Phones are answered on no address now.".into()));
        }
        let secret = if m["again"] == true {
            None
        } else {
            Some(random::<16>().ok_or("This computer gave no random numbers for a code.")?)
        };
        let code = Code {
            computer: s.own.hash,
            secret,
            port: s.kept.port,
            addresses: s.at.addresses.clone(),
            name: self.name.clone(),
        };
        let text = code.text().map_err(|e| e.to_string())?;
        let mut told = json!({"type": "phone_code", "n": m["n"], "text": text});
        if let Some(secret) = secret {
            let over = s.pairing.code(local, secret, Instant::now());
            s.tell(over);
            told["ends"] = json!(limits::CODE_LIVES.as_millis() as u64);
        }
        s.to(local, &told);
        Ok(())
    }

    /// The person's answer. A phone that is let in is written down first, so that a yes is never lost.
    fn allow(&self, s: &mut State, m: &Value) -> Result<(), String> {
        let number = m["number"].as_u64().unwrap_or(0);
        let want = s.pairing.want(number).ok_or("That phone does not ask any more.")?;
        let Some(right) = pair::given(&m["rights"]) else {
            let told = s.pairing.settle(number, Answer::No("denied", "It was not allowed on the computer.".into()));
            s.tell(told);
            return Ok(());
        };
        let before = s.kept.clone();
        let now = milliseconds();
        let done = match want.asked.clone() {
            Asked::New { name, who, yes, .. } => {
                let id = keys::phone_id(&who);
                s.kept.phones.retain(|p| p.id != id);
                if s.kept.phones.len() >= phones::MOST {
                    Err(format!("{} phones are paired already: take one away first.", phones::MOST))
                } else {
                    let (who, yes, rights) = (base64(&who), base64(&yes), phones::named(right));
                    s.kept.phones.push(Phone { id: id.clone(), name, who, yes, rights, added: now, seen: now });
                    Ok(id)
                }
            }
            Asked::Away { id, .. } => match s.kept.phones.iter_mut().find(|p| p.id == id) {
                Some(p) => {
                    // Let in again it may do what it could, or less: more is given in the list of the phones.
                    (p.rights, p.seen) = (phones::named(right.min(p.right())), now);
                    Ok(id)
                }
                None => Err("There is no such phone any more.".into()),
            },
        };
        let done = done.and_then(|id| s.kept.keep(&self.folder).map(|()| id));
        let answer = match &done {
            Ok(id) => {
                // Its lines of before have the rights of before, and with a new pairing another key "yes".
                s.lines.values().filter(|l| l.id == *id).for_each(|l| l.end(""));
                Answer::In
            }
            Err(e) => {
                s.kept = before;
                Answer::No("failed", e.clone())
            }
        };
        if done.is_ok() {
            s.changed();
        }
        let told = s.pairing.settle(number, answer);
        s.tell(told);
        done.map(drop)
    }

    /// Every phone, and a new key: no old code and no old pairing holds any more.
    fn remove_all(&self, s: &mut State) -> Result<(), String> {
        s.kept.phones.clear();
        s.gone(|_| true);
        let told = s.pairing.all_over("code_old");
        s.tell(told);
        let key = Key::made()?;
        s.own = Arc::new(Own::of(&key)?);
        // Either of the two shuts every phone out after the next start, so one that fails does not keep the other back.
        let written = [s.kept.keep(&self.folder), key.keep(&self.folder)];
        written.into_iter().collect::<Result<(), String>>().map_err(unwritten)?;
        s.changed();
        Ok(())
    }
}

/// What was taken away and could not be written down: it holds in this process alone.
fn unwritten(e: String) -> String {
    format!("It holds for now, but could not be written down, and is undone when phones are answered anew: {e}")
}

/// Whether a key's point is one of the curve: `ring` looks at that when it is used, and this one is used for the first
/// time with the first yes.
fn on_the_curve(spki: &[u8]) -> bool {
    use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
    let Ok(point) = keys::point(spki) else { return false };
    let Ok(own) = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()) else { return false };
    agree_ephemeral(own, &UnparsedPublicKey::new(&ECDH_P256, point), |_| ()).is_ok()
}

/// `phone_wants`.
fn asks(number: u64, want: &pair::Want) -> Value {
    let address = want.from.to_canonical().to_string();
    match &want.asked {
        Asked::New { name, digits, .. } => {
            json!({"type": "phone_wants", "number": number, "name": name, "address": address, "digits": digits})
        }
        Asked::Away { id, name, seen, right } => {
            json!({"type": "phone_wants", "number": number, "name": name, "address": address, "seen": seen, "id": id,
                "rights": phones::named(*right)})
        }
    }
}

impl State {
    fn open(&self) -> Result<(), Out> {
        match self.shut {
            None => Ok(()),
            Some(_) => Err(("off", "Phones are switched off on the computer.".into())),
        }
    }

    fn keep(&self, folder: &Path) {
        if let Err(e) = self.kept.keep(folder) {
            crate::log::line(&format!("the phones could not be written down: {e}"));
        }
    }

    fn phones(&self) -> Value {
        let row = |p: &Phone| {
            let here = self.lines.values().any(|l| l.id == p.id);
            json!({"id": p.id, "name": p.name, "rights": p.rights, "added": p.added, "seen": p.seen, "here": here})
        };
        let addresses: Vec<String> = self.at.addresses.iter().map(IpAddr::to_string).collect();
        json!({"type": "phones", "phones": self.kept.phones.iter().map(row).collect::<Vec<_>>(),
            "addresses": addresses, "public": self.at.public.iter().map(IpAddr::to_string).collect::<Vec<_>>(),
            "port": self.kept.port, "text": self.at.text})
    }

    fn to(&self, local: u64, m: &Value) {
        if let (Some(l), Some(m)) = (self.locals.get(&local), shape::tell(Way::ComputerToLocal, m)) {
            let _ = l.to.send(m.to_string());
        }
    }

    fn to_window(&self, window: u64, m: &Value) {
        if let (Some(tells), Some(m)) = (self.windows.get(&window), shape::tell(Way::ComputerToLender, m)) {
            tells(m.to_string());
        }
    }

    /// Who asks to be let in, and who no more: said to every dialog and terminal, and to every window.
    fn to_all(&self, m: &Value) {
        self.locals.keys().for_each(|l| self.to(*l, m));
        self.windows.keys().for_each(|w| self.to_window(*w, m));
    }

    /// The phones or where they are answered changed.
    fn changed(&self) {
        let all = self.phones();
        self.locals.iter().filter(|(_, l)| l.watches).for_each(|(n, _)| self.to(*n, &all));
    }

    fn tell(&self, told: Vec<Told>) {
        for t in told {
            match t {
                Told::CodeOver { by, why } => self.to(by, &json!({"type": "phone_code_end", "why": why})),
                Told::WantOver(number) => self.to_all(&json!({"type": "phone_wants_end", "number": number})),
            }
        }
    }

    fn wants(&self, number: u64) {
        if let Some(w) = self.pairing.want(number) {
            self.to_all(&asks(number, w));
        }
    }

    /// Phones taken away: their lines end, and nobody is asked about them any more.
    fn gone(&mut self, which: impl Fn(&str) -> bool) {
        self.lines.values().filter(|l| which(&l.id)).for_each(|l| l.end("removed"));
        let asked: Vec<u64> = self
            .pairing
            .wants()
            .filter(|(_, w)| matches!(&w.asked, Asked::Away { id, .. } if which(id)))
            .map(|(n, _)| n)
            .collect();
        for number in asked {
            let (why, text) = not_paired();
            let told = self.pairing.settle(number, Answer::No(why, text));
            self.tell(told);
        }
    }
}

#[cfg(test)]
mod tests {
    use ca_phone::wire::names::Right;

    use super::*;

    /// The person hears of a change once it is written down: a right that was taken back does not come again with the
    /// next start behind a "done".
    #[tokio::test]
    async fn a_change_that_cannot_be_written_down_is_said_so_first_and_holds_until_the_end() {
        let data = tempfile::tempdir().expect("data");
        let folder = phones::folder(data.path());
        let phone = |id: &str| Phone {
            id: id.repeat(32),
            name: "Pixel 8".into(),
            rights: phones::named(Right::Answer),
            ..Phone::default()
        };
        std::fs::create_dir(&folder).expect("folder");
        let all = Kept { phones: vec![phone("a"), phone("b")], ..Kept::default() };
        all.keep(&folder).expect("kept");
        let house = House::open(data.path(), "desk", Arc::new(super::super::Empty::here()), |_| {}).expect("open");
        let (to, says) = std::sync::mpsc::channel();
        let me = house.local_in(to);
        let hear = || serde_json::from_str::<Value>(&says.try_recv().expect("said")).expect("json");
        house.local(me, "{\"type\":\"phones\"}");
        assert_eq!(hear()["phones"].as_array().map(Vec::len), Some(2));
        // A folder where the file belongs: nothing can be put there.
        std::fs::remove_file(folder.join(phones::FILE)).expect("removed");
        std::fs::create_dir_all(folder.join(phones::FILE).join("in the way")).expect("in the way");
        house.local(me, &json!({"type": "phone_rights", "id": "a".repeat(32), "rights": ["look"]}).to_string());
        assert_eq!(
            (hear()["of"].clone(), hear()["phones"][0]["rights"].clone()),
            (json!("phone_rights"), json!(["look"]))
        );
        // More than it had is not given before it is written down.
        house.local(me, &json!({"type": "phone_rights", "id": "b".repeat(32), "rights": ["work"]}).to_string());
        assert_eq!(
            (hear()["of"].clone(), hear()["phones"][1]["rights"].clone()),
            (json!("phone_rights"), json!(["look", "answer"]))
        );
        house.local(me, &json!({"type": "phone_remove", "id": "a".repeat(32)}).to_string());
        assert_eq!(
            (hear()["of"].clone(), hear()["phones"][0]["id"].clone()),
            (json!("phone_remove"), json!("b".repeat(32)))
        );
        std::fs::remove_dir_all(folder.join(phones::FILE)).expect("out of the way");
        house.local(me, &json!({"type": "phone_remove", "id": "b".repeat(32)}).to_string());
        assert_eq!(hear()["phones"], json!([]));
        assert_eq!(Kept::read(&folder).expect("read").expect("there").phones.len(), 0);
    }

    #[test]
    fn a_phone_nobody_knows_has_its_proof_held_against_a_key_as_a_known_one_has() {
        let (nobody, phone) = (Key::made().expect("a key").public(), Key::made().expect("a key").public());
        assert_eq!(held_against(Some(phone.clone()), &nobody), phone);
        // The same check is made, against a key whose other half nobody has: never against nothing.
        for unknown in [None, Some(Vec::new()), Some(b"spoilt".to_vec())] {
            let held = held_against(unknown, &nobody);
            assert_eq!(held, nobody);
            assert!(on_the_curve(&held));
        }
    }

    #[test]
    fn a_key_that_is_no_point_of_the_curve_is_none() {
        let good = {
            let key = Key::made().expect("a key");
            let cert = key.certificate().expect("a certificate");
            webpki::EndEntityCert::try_from(&cert).expect("read").subject_public_key_info().as_ref().to_vec()
        };
        assert!(on_the_curve(&good));
        let mut bad = good.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(keys::point(&bad).is_ok(), "its form is right");
        assert!(!on_the_curve(&bad));
        assert!(!on_the_curve(&good[1..]) && !on_the_curve(&[]));
    }
}
