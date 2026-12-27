//! The way in: the listeners on the computer's private addresses, TLS 1.3 with the computer's own key, and signing in,
//! with the limits of `wire::limits` before a phone is known. What gets through is a [`Line`], and what it says goes to
//! the [`Desk`]. Everything there is to know at one moment (the key, the phones, the code, the lines) is in
//! `door/house.rs`; the process round it, and what the person's own programs say to it, in `door/stay.rs`.
//!
//! What a phone says before it is known is read with care for its size, its time and its number, and is answered with as
//! little as the protocol lets it be: an unknown phone, a wrong signature and a removed phone get the same words.

mod house;
mod stay;

use std::collections::HashMap;
use std::io::BufReader;
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_phone::wire::limits;
use ca_phone::wire::names::{Message, Right, Way};
use ca_phone::wire::shape;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use super::pair::Answer;
use super::passes::{self, Refused};
pub use house::House;
pub use stay::{at_login_as_set, run, settings, sound, start};

/// A phone that signed in, for as long as its line is up.
// What a yes is checked by is read by the desk, once it takes answers.
#[allow(dead_code)]
#[derive(Clone)]
pub struct Line {
    /// Its number, used once in the process' life.
    pub number: u64,
    /// The phone's id (`wire::keys::phone_id`) and the name it was paired under.
    pub id: String,
    pub name: String,
    /// Its key "yes", which every yes is checked by (SPKI in DER).
    pub yes: Vec<u8>,
    /// The random number of this line, and the SHA-256 of the computer's public key: both are in the bytes of a yes.
    pub nonce: [u8; 32],
    pub computer: [u8; 32],
    /// The lines to the phone, in their order. A phone too slow for them is told `behind` (`serve`).
    out: mpsc::Sender<Arc<str>>,
    now: Arc<Now>,
}

/// What of a line may change while it is up.
struct Now {
    right: watch::Sender<Right>,
    /// The bytes that wait to be written.
    waits: AtomicUsize,
    /// Set once: the line ends, with `phone_bye` and this word; an empty word: without one.
    over: watch::Sender<Option<&'static str>>,
}

/// What became of a message for a phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    /// It is on its way.
    Yes,
    /// Its right is less than the message needs, or the message is none a phone is told.
    NotForIt,
    /// Too much waits for this phone already: `behind`, or [`Line::end`] with `full`.
    Full,
    /// The line has ended.
    Gone,
}

/// How many lines, and how many bytes, may wait for a phone. One line can be a megabyte.
const WAITING: usize = 512;
const WAITING_BYTES: usize = 4 * 1024 * 1024;
/// What of it is kept for answers: what a session says while a turn runs, and the changes of the list, are never put
/// where the answer to something the phone asked for would have no room. One of the longest lines fits.
const KEPT: usize = 64;
const KEPT_BYTES: usize = limits::LINE_TO_PHONE;

impl Line {
    /// What the phone may do at this moment, nothing once its line has ended: looked at again when a message is taken
    /// up, as it may have waited since it came.
    pub fn right(&self) -> Right {
        if self.over().is_some() { Right::Nobody } else { *self.now.right.borrow() }
    }

    fn set_right(&self, right: Right) {
        self.now.right.send_if_modified(|now| std::mem::replace(now, right) != right);
    }

    /// Says a message to the phone, made anew and by its right (`passes::to_phone`).
    pub fn tell(&self, m: &Value) -> Sent {
        if self.over().is_some() {
            return Sent::Gone;
        }
        match passes::to_phone(self.right(), m) {
            Some(told) => self.put(&told.to_string()),
            None => Sent::NotForIt,
        }
    }

    /// Puts a line (without its end) on its way that `passes::to_phone` made already.
    pub fn put(&self, line: &str) -> Sent {
        self.put_within(line, WAITING_BYTES)
    }

    /// The same for what nobody waits for: with room for answers left beside it.
    pub fn put_beside(&self, line: &str) -> Sent {
        if self.out.capacity() <= KEPT && !self.out.is_closed() {
            return Sent::Full;
        }
        self.put_within(line, WAITING_BYTES - KEPT_BYTES)
    }

    /// Whether [`Line::put_beside`] would take one of the longest lines now.
    pub fn room(&self) -> bool {
        let waits = self.now.waits.load(Ordering::SeqCst);
        self.out.capacity() > 2 * KEPT && waits + limits::LINE_TO_PHONE <= WAITING_BYTES - KEPT_BYTES
    }

    fn put_within(&self, line: &str, most: usize) -> Sent {
        let line = format!("{line}\n");
        if line.len() > limits::LINE_TO_PHONE {
            return Sent::NotForIt;
        }
        if self.over().is_some() {
            return Sent::Gone;
        }
        let length = line.len();
        if self.now.waits.fetch_add(length, Ordering::SeqCst) + length > most {
            self.now.waits.fetch_sub(length, Ordering::SeqCst);
            return Sent::Full;
        }
        let sent = self.out.try_send(line.into());
        if sent.is_err() {
            self.now.waits.fetch_sub(length, Ordering::SeqCst);
        }
        match sent {
            Ok(()) => Sent::Yes,
            Err(mpsc::error::TrySendError::Full(_)) => Sent::Full,
            Err(mpsc::error::TrySendError::Closed(_)) => Sent::Gone,
        }
    }

    /// Ends the line, at once: nothing of the phone's is heard any more. `why` is a word of `phone_bye`.
    pub fn end(&self, why: &'static str) {
        self.now.over.send_if_modified(|over| over.is_none() && over.replace(why).is_none());
    }

    fn over(&self) -> Option<&'static str> {
        *self.now.over.borrow()
    }
}

/// What the door tells the process.
pub enum Came {
    /// A phone is in; what it may do.
    In(Line, Right),
    /// The person changed what it may do.
    May(u64, Right),
    /// What it said, read and let through (`passes::for_phone`).
    Said(u64, &'static Message, Value),
    Gone(u64),
}

/// Who is behind the door: the sessions, the list, what a phone asks for. It is made inside the runtime all lines run
/// on, which has one thread: what takes long is done elsewhere.
pub trait Desk: Send + Sync + 'static {
    /// The words of `phone_welcome.can`.
    fn can(&self) -> Vec<&'static str>;
    /// Where it hears what phones do: for one line `In`, then what it says in its order and what it may do from then
    /// on, then `Gone`. A phone that asks faster than it is answered waits while this is full.
    fn hears(&self) -> mpsc::Sender<Came>;
    /// A program that lends its session: its first line (`lend_hello`), and the connection. Called on a thread of the
    /// connection's own, which may be kept; its time limits for reading and writing are still there. A window is told
    /// by `house` who asks to be let in ([`House::window_in`]).
    fn lends(&self, house: &House, hello: Value, line: BufReader<std::net::TcpStream>);
    /// Whether something runs here that must not be cut off by handing over to a newer program.
    fn works(&self) -> bool;
    /// Whether what a phone asked is being looked at just now: work may come of it that [`Desk::works`] does not know
    /// of yet.
    fn asked(&self) -> bool {
        false
    }
}

/// Nobody behind the door, for the door's own tests: every message of a phone is answered so.
#[cfg(test)]
pub struct Empty(mpsc::Sender<Came>);

#[cfg(test)]
impl Empty {
    /// To be made inside a runtime.
    pub fn here() -> Empty {
        let (came, mut hears) = mpsc::channel(16);
        tokio::spawn(async move {
            let mut lines: HashMap<u64, Line> = HashMap::new();
            while let Some(came) = hears.recv().await {
                match came {
                    Came::In(line, _) => drop(lines.insert(line.number, line)),
                    Came::May(..) => {}
                    Came::Gone(number) => drop(lines.remove(&number)),
                    Came::Said(number, _, m) => {
                        let text = "This Code Arena does not do that yet.".to_string();
                        if let Some(line) = lines.get(&number)
                            && line.tell(&Refused { why: "not_there_yet", text }.told(&m)) == Sent::Full
                        {
                            line.end("full");
                        }
                    }
                }
            }
        });
        Empty(came)
    }
}

#[cfg(test)]
impl Desk for Empty {
    fn can(&self) -> Vec<&'static str> {
        Vec::new()
    }

    fn hears(&self) -> mpsc::Sender<Came> {
        self.0.clone()
    }

    fn lends(&self, _: &House, _: Value, line: BufReader<std::net::TcpStream>) {
        let no = json!({"type": "lend_hello", "ok": false, "lend": super::lend::LINE,
            "text": "This Code Arena takes no session for phones yet."});
        let _ = std::io::Write::write_all(&mut line.get_ref(), format!("{no}\n").as_bytes());
    }

    fn works(&self) -> bool {
        false
    }
}

/// TLS as every phone meets it: 1.3 alone, `ring`, no certificate asked for. Each line shakes hands anew: no ticket is
/// given out that would let a phone back in without the computer proving its key again.
pub fn tls(
    certificate: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
) -> Result<rustls::ServerConfig, rustls::Error> {
    let mut config = rustls::ServerConfig::builder_with_provider(ca_net::way::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key.into())?;
    config.send_tls13_tickets = 0;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    Ok(config)
}

/// The connection as it is read and written once TLS stands.
pub type Secured = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;

/// The lines that are not signed in yet, counted from the connection's first moment to the welcome.
#[derive(Default)]
pub struct Unknown(Arc<Mutex<Seats>>);

#[derive(Default)]
struct Seats {
    from: HashMap<IpAddr, usize>,
    /// Those that are one too many and are told so.
    told: usize,
}

/// A place among them, given back when it is dropped.
pub struct Seat {
    seats: Arc<Mutex<Seats>>,
    /// None: one too many, there to be told so.
    from: Option<IpAddr>,
}

impl Unknown {
    /// A place for a connection from `from`; none when even those that would only be told `full` are too many: it is
    /// closed without a word.
    fn seat(&self, from: IpAddr) -> Option<Seat> {
        let from = from.to_canonical();
        let mut seats = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let all: usize = seats.from.values().sum();
        let here = seats.from.get(&from).copied().unwrap_or(0);
        let from = if all < limits::UNKNOWN && here < limits::UNKNOWN_FROM_ONE {
            seats.from.insert(from, here + 1);
            Some(from)
        } else if seats.told < limits::UNKNOWN {
            seats.told += 1;
            None
        } else {
            return None;
        };
        Some(Seat { seats: self.0.clone(), from })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut seats = self.seats.lock().unwrap_or_else(|e| e.into_inner());
        match self.from {
            Some(from) => {
                let left = seats.from.get(&from).map_or(0, |n| n.saturating_sub(1));
                if left == 0 {
                    seats.from.remove(&from);
                } else {
                    seats.from.insert(from, left);
                }
            }
            None => seats.told = seats.told.saturating_sub(1),
        }
    }
}

/// Lines that come, one after the other, each of at most `most` bytes with its end.
struct Reader<R> {
    from: R,
    most: usize,
    held: Vec<u8>,
    /// How much of `held` has no line end in it.
    seen: usize,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    fn new(from: R, most: usize) -> Reader<R> {
        Reader { from, most, held: Vec::new(), seen: 0 }
    }

    /// The next line without its end; none when the connection ended, a line is too long, or nothing came for
    /// `silence`. It may be dropped and asked again: what has come is kept.
    async fn next(&mut self, silence: Duration) -> Option<Vec<u8>> {
        loop {
            if let Some(at) = self.held[self.seen..].iter().position(|b| *b == b'\n') {
                let end = self.seen + at;
                if end + 1 > self.most {
                    return None;
                }
                let rest = self.held.split_off(end + 1);
                let mut line = std::mem::replace(&mut self.held, rest);
                line.pop();
                self.seen = 0;
                return Some(line);
            }
            self.seen = self.held.len();
            if self.held.len() >= self.most {
                return None;
            }
            let mut piece = [0u8; 4096];
            let n = timeout(silence, self.from.read(&mut piece)).await.ok()?.ok()?;
            if n == 0 {
                return None;
            }
            self.held.extend_from_slice(&piece[..n]);
        }
    }
}

/// How long a line that ends has for its last word.
const LAST_WORD: Duration = Duration::from_secs(2);

type In = Reader<ReadHalf<Secured>>;
type Out = WriteHalf<Secured>;

/// One connection, from its first moment to its end.
async fn connection(house: Arc<House>, tcp: tokio::net::TcpStream, from: IpAddr, seat: Seat) {
    let begun = Instant::now();
    let _ = tcp.set_nodelay(true);
    let own = house.own();
    let shake = tokio_rustls::TlsAcceptor::from(own.tls.clone()).accept(tcp);
    let Ok(Ok(stream)) = timeout_at(begun + limits::SIGN_IN, shake).await else { return };
    let (read, mut out) = tokio::io::split(stream);
    let mut lines = Reader::new(read, limits::LINE_BEFORE);
    let hello = timeout_at(begun + limits::SIGN_IN, lines.next(limits::SIGN_IN)).await;
    let Ok(Some(hello)) = hello else { return };
    let Some(("phone_hello", hello)) = said(&hello) else { return };
    let mut answer = None;
    let signed = if seat.from.is_none() {
        Err(no("full", "Too many phones are signing in at once. Try again."))
    } else {
        sign_in(&house, &own, &hello, from, &mut lines, &mut out, &mut answer).await
    };
    match signed {
        Ok(signed) => {
            // It is known from here on, and makes room for the next one.
            drop((seat, answer));
            lines.most = limits::LINE_TO_COMPUTER;
            serve(&house, signed, lines, out).await;
        }
        Err(Some((why, of))) => refuse(why.told(&of), lines, out).await,
        Err(None) => {}
    }
}

/// A line's end before the welcome: with a refusal about a message, or without a word.
type Stop = Option<(Refused, Value)>;

fn no(why: &'static str, text: &str) -> Stop {
    Some((Refused { why, text: text.into() }, json!({})))
}

/// A line of a phone's, read by the list; its name and itself.
fn said(line: &[u8]) -> Option<(&'static str, Value)> {
    shape::line(Way::PhoneToComputer, line).ok().map(|(what, m)| (what.name, m))
}

async fn write(out: &mut Out, m: &Value) -> Option<()> {
    let line = format!("{}\n", shape::tell(Way::ComputerToPhone, m)?);
    let written = async {
        out.write_all(line.as_bytes()).await?;
        out.flush().await
    };
    timeout(limits::LOST, written).await.ok()?.ok()
}

/// The last word of a line that is not let in, and then its end: what the phone still said is read away, else the end
/// would overtake the word.
async fn refuse(m: Value, mut lines: In, mut out: Out) {
    let last = async {
        write(&mut out, &m).await?;
        out.shutdown().await.ok()?;
        while lines.next(LAST_WORD).await.is_some() {}
        Some(())
    };
    let _ = timeout(LAST_WORD, last).await;
}

/// The highest number of the protocol both sides know.
fn number(low: u64, high: u64) -> Result<u64, &'static str> {
    if high < limits::LOWEST {
        Err("app_old")
    } else if low > limits::PROTOCOL {
        Err("program_old")
    } else {
        Ok(high.min(limits::PROTOCOL))
    }
}

/// From the phone's first line to the moment it is in. `answer` is held from its proof on: it is owed a word then, also
/// by a process that ends.
#[allow(clippy::too_many_arguments)]
async fn sign_in(
    house: &Arc<House>,
    own: &house::Own,
    hello: &Value,
    from: IpAddr,
    lines: &mut In,
    out: &mut Out,
    answer: &mut Option<house::Owed>,
) -> Result<house::Signed, Stop> {
    let of = |k: &str| hello[k].as_u64().unwrap_or(0);
    if of("low") > of("high") {
        return Err(None);
    }
    let phone = number(of("low"), of("high")).map_err(|why| {
        let whose = if why == "app_old" { "The app" } else { "Code Arena on the computer" };
        let text = format!("{whose} is too old for the other: update it.");
        Some((Refused { why, text }, hello.clone()))
    })?;
    let nonce: [u8; 32] = house::random().ok_or(None)?;
    let challenge = json!({"type": "phone_challenge", "phone": phone, "nonce": house::base64(&nonce), "n": hello["n"]});
    write(out, &challenge).await.ok_or(None)?;
    let first = timeout(limits::SIGN_IN, lines.next(limits::SIGN_IN)).await.ok().flatten().ok_or(None)?;
    let (name, m) = said(&first).ok_or(None)?;
    *answer = Some(house.owes());
    let stop = |(why, text): (&'static str, String)| Some((Refused { why, text }, m.clone()));
    let id = match name {
        "phone_proof" => {
            let known = house.proved(&m, &nonce, own).map_err(stop)?;
            if known.away {
                let (number, heard) = house.ask_away(&known.id, from).map_err(stop)?;
                asked(house, number, heard, "long_away", lines, out).await.map_err(|e| e.and_then(stop))?;
            }
            known.id
        }
        "phone_pair" => {
            let (id, number, heard) = house.pair(&m, &nonce, own, from).map_err(stop)?;
            asked(house, number, heard, "pair", lines, out).await.map_err(|e| e.and_then(stop))?;
            id
        }
        _ => return Err(None),
    };
    house.enter(&id, nonce, own, &m).map_err(stop)
}

/// The question to the person taken back however this ends, but by their answer.
struct Asking<'a> {
    house: &'a House,
    number: u64,
    late: bool,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        // Nothing is left of one that was answered.
        self.house.not_asked(self.number, self.late);
    }
}

/// Waits for the person's answer about this phone. Both sides say `alive` meanwhile, and nothing else.
async fn asked(
    house: &House,
    number: u64,
    mut heard: oneshot::Receiver<Answer>,
    why: &'static str,
    lines: &mut In,
    out: &mut Out,
) -> Result<(), Option<(&'static str, String)>> {
    let mut asking = Asking { house, number, late: false };
    let ends = Instant::now() + limits::CODE_LIVES;
    let waits = json!({"type": "phone_waits", "why": why, "ends": limits::CODE_LIVES.as_millis() as u64});
    write(out, &waits).await.ok_or(None)?;
    let mut alive = Instant::now() + limits::ALIVE;
    // Moved by what the phone says alone, never by what is said to it.
    let mut lost = Instant::now() + limits::LOST;
    loop {
        tokio::select! {
            biased;
            answer = &mut heard => return match answer {
                Ok(Answer::In) => Ok(()),
                Ok(Answer::No(why, text)) => Err(Some((why, text))),
                Err(_) => Err(None),
            },
            line = lines.next(limits::LOST) => {
                let line = line.ok_or(None)?;
                if said(&line).is_none_or(|(name, _)| name != "alive") {
                    return Err(None);
                }
                lost = Instant::now() + limits::LOST;
            }
            () = sleep_until(lost) => return Err(None),
            () = sleep_until(alive) => {
                write(out, &json!({"type": "alive"})).await.ok_or(None)?;
                alive = Instant::now() + limits::ALIVE;
            }
            () = sleep_until(ends) => {
                asking.late = true;
                let why = if why == "pair" { "code_old" } else { "denied" };
                return Err(Some((why, "Nobody answered on the computer.".into())));
            }
        }
    }
}

/// A phone that is in, until its line ends.
async fn serve(house: &Arc<House>, signed: house::Signed, mut lines: In, mut out: Out) {
    let house::Signed { line, mut told } = signed;
    let desk = house.desk().hears();
    let mut right = line.now.right.subscribe();
    let may = *right.borrow_and_update();
    let _ = desk.send(Came::In(line.clone(), may)).await;
    let mut over = line.now.over.subscribe();
    let hears = async {
        loop {
            let text = tokio::select! {
                biased;
                Ok(()) = right.changed() => {
                    let may = *right.borrow_and_update();
                    let _ = desk.send(Came::May(line.number, may)).await;
                    continue;
                }
                text = lines.next(limits::LOST) => text,
            };
            let Some(text) = text.filter(|_| line.over().is_none()) else { break };
            let m: Value = serde_json::from_slice(&text).unwrap_or(Value::Null);
            match passes::for_phone(line.right(), &m) {
                Ok((what, _)) if what.name == "alive" => {}
                Ok((what, m)) => {
                    let _ = desk.send(Came::Said(line.number, what, m)).await;
                }
                Err(e) => {
                    if line.tell(&e.told(&m)) == Sent::Full {
                        line.end("full");
                    }
                }
            }
        }
    };
    let mut ended = over.clone();
    let says = async {
        let mut alive = Instant::now() + limits::ALIVE;
        loop {
            let last = *ended.borrow_and_update();
            if let Some(why) = last {
                if !why.is_empty() {
                    write(&mut out, &json!({"type": "phone_bye", "why": why})).await;
                }
                let _ = out.shutdown().await;
                return;
            }
            tokio::select! {
                biased;
                _ = ended.changed() => continue,
                m = told.recv() => {
                    let Some(m) = m else { return };
                    let written = async {
                        out.write_all(m.as_bytes()).await?;
                        out.flush().await
                    };
                    let written = timeout(limits::LOST, written).await;
                    line.now.waits.fetch_sub(m.len(), Ordering::SeqCst);
                    if !matches!(written, Ok(Ok(()))) {
                        return;
                    }
                }
                () = sleep_until(alive) => {
                    if write(&mut out, &json!({"type": "alive"})).await.is_none() {
                        return;
                    }
                }
            }
            alive = Instant::now() + limits::ALIVE;
        }
    };
    tokio::pin!(says);
    let said = tokio::select! {
        biased;
        _ = over.wait_for(Option::is_some) => false,
        () = &mut says => true,
        () = hears => {
            line.end("");
            false
        }
    };
    // It has a moment to finish the line it is in and to say why it ends. Ended from another thread just between the two
    // looks above, it has said that already: asked for once more the task would fail, and the line be counted for ever.
    if !said {
        let _ = timeout(LAST_WORD, says).await;
    }
    line.end("");
    house.left(&line);
    let _ = desk.send(Came::Gone(line.number)).await;
}

#[cfg(test)]
mod tests {
    use ca_phone::wire::{keys, texts};
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

    use super::*;
    use crate::phone::phones::{self, Kept, Phone};

    /// A desk that keeps what it hears for the test.
    struct Listens(mpsc::Sender<Came>);

    impl Desk for Listens {
        fn can(&self) -> Vec<&'static str> {
            vec!["find"]
        }
        fn hears(&self) -> mpsc::Sender<Came> {
            self.0.clone()
        }
        fn lends(&self, _: &House, _: Value, _: BufReader<std::net::TcpStream>) {}
        fn works(&self) -> bool {
            false
        }
    }

    /// The phone's own end, which looks at no certificate: that is the app's to do and `tests/phone_door.rs`'s to show.
    #[derive(Debug)]
    struct Anybody;

    impl rustls::client::danger::ServerCertVerifier for Anybody {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            ca_net::way::crypto().signature_verification_algorithms.supported_schemes()
        }
    }

    #[test]
    fn a_line_full_of_what_a_session_says_has_room_for_answers() {
        let line = || {
            let (out, told) = mpsc::channel(WAITING);
            let now =
                Now { right: watch::channel(Right::Work).0, waits: AtomicUsize::new(0), over: watch::channel(None).0 };
            let (id, name, yes) = (String::new(), String::new(), Vec::new());
            let now = Arc::new(now);
            (Line { number: 1, id, name, yes, nonce: [0; 32], computer: [0; 32], out, now }, told)
        };
        // By their number, and by how long they are.
        let long = "x".repeat(limits::LINE_TO_PHONE / 2);
        for (words, room) in [("x", KEPT), (&*long, 2)] {
            let (line, told) = line();
            assert!(line.room());
            let mut said = 0;
            while line.put_beside(words) == Sent::Yes {
                said += 1;
            }
            assert!(said > 0 && line.put_beside(words) == Sent::Full && !line.room());
            for _ in 1..room {
                assert_eq!(line.put(words), Sent::Yes);
            }
            drop(told);
            assert_eq!(line.put("x"), Sent::Gone);
        }
    }

    #[tokio::test]
    async fn the_desk_hears_of_a_phone_in_its_order_and_of_each_change_of_what_it_may_do() {
        let data = tempfile::tempdir().expect("data");
        let random = SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).expect("made");
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random).expect("read");
        let who = keys::spki_of(key.public_key().as_ref()).expect("a point");
        let id = keys::phone_id(&who);
        let now = i64::MAX / 2;
        let (key64, rights) = (house::base64(&who), phones::named(Right::Work));
        let phone = Phone { id: id.clone(), name: "a".into(), who: key64, rights, added: now, ..Phone::default() };
        std::fs::create_dir(phones::folder(data.path())).expect("folder");
        Kept { phones: vec![phone], ..Kept::default() }.keep(&phones::folder(data.path())).expect("kept");

        let (came, mut hears) = mpsc::channel(1);
        let house = Arc::new(House::open(data.path(), "desk", Arc::new(Listens(came)), |_| {}).expect("open"));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("listens");
        let at = listener.local_addr().expect("address");
        let inside = house.clone();
        tokio::spawn(async move {
            let (tcp, from) = listener.accept().await.expect("one comes");
            let seat = Unknown::default().seat(from.ip()).expect("room");
            connection(inside, tcp, from.ip(), seat).await;
        });

        let config = rustls::ClientConfig::builder_with_provider(ca_net::way::crypto())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Anybody))
            .with_no_client_auth();
        let tcp = tokio::net::TcpStream::connect(at).await.expect("connects");
        let name = rustls::pki_types::ServerName::try_from("any.invalid").expect("a name");
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp).await.expect("TLS");
        let (read, mut out) = tokio::io::split(tls);
        let mut read = Reader::new(read, limits::LINE_TO_PHONE);
        let wait = Duration::from_secs(60);
        out.write_all(b"{\"type\":\"phone_hello\",\"low\":1,\"high\":1,\"app\":\"x\"}\n").await.expect("said");
        let m: Value = serde_json::from_slice(&read.next(wait).await.expect("answered")).expect("json");
        let nonce =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, m["nonce"].as_str().expect("it"));
        let nonce: [u8; 32] = nonce.expect("base64").try_into().expect("32 bytes");
        let text = texts::who(&house.own().hash, &nonce, &id);
        let sign = house::base64(key.sign(&random, &text).expect("signed").as_ref());
        let two =
            format!("{}\n{}\n", json!({"type": "phone_proof", "id": id, "sign": sign}), json!({"type": "phone_list"}));
        out.write_all(two.as_bytes()).await.expect("said");

        let Some(Came::In(line, Right::Work)) = hears.recv().await else { panic!("it is in") };
        assert!(
            matches!(hears.recv().await, Some(Came::Said(n, what, _)) if n == line.number && what.name == "phone_list")
        );
        let (to, _says) = std::sync::mpsc::channel();
        let me = house.local_in(to);
        house.local(me, &json!({"type": "phone_rights", "id": id, "rights": ["look"]}).to_string());
        assert_eq!(line.right(), Right::Look, "it holds at once");
        assert!(matches!(hears.recv().await, Some(Came::May(n, Right::Look)) if n == line.number));
        house.local(me, &json!({"type": "phone_remove", "id": id}).to_string());
        assert_eq!(line.right(), Right::Nobody, "nothing that still waits is done for it");
        assert_eq!(line.tell(&json!({"type": "alive"})), Sent::Gone);
        assert!(matches!(hears.recv().await, Some(Came::Gone(n)) if n == line.number));
    }

    #[test]
    fn eight_lines_wait_at_once_two_from_one_address_and_eight_more_are_told_so() {
        let unknown = Unknown::default();
        let ip = |n: u8| IpAddr::from([192, 168, 1, n]);
        let first = unknown.seat(ip(1)).expect("a seat");
        let second = unknown.seat(ip(1)).expect("a seat");
        assert!(first.from.is_some() && second.from.is_some());
        // The same address, as the other protocol writes it.
        let mapped = IpAddr::V6(std::net::Ipv4Addr::new(192, 168, 1, 1).to_ipv6_mapped());
        assert!(unknown.seat(mapped).expect("to be told").from.is_none(), "a third from one address");
        let others: Vec<Seat> = (2..=7).map(|n| unknown.seat(ip(n)).expect("a seat")).collect();
        assert!(others.iter().all(|s| s.from.is_some()));
        let told: Vec<Seat> = (10..18).map(|n| unknown.seat(ip(n)).expect("to be told")).collect();
        assert!(told.iter().all(|s| s.from.is_none()));
        assert!(unknown.seat(ip(30)).is_none(), "closed without a word");
        drop(first);
        assert!(unknown.seat(ip(1)).expect("a seat").from.is_some());
        drop((second, others, told));
        let seats = unknown.0.lock().expect("lock");
        assert!(seats.from.is_empty() && seats.told == 0);
    }

    #[test]
    fn the_highest_number_both_know_is_spoken_and_the_older_one_is_named() {
        assert_eq!(number(1, 1), Ok(1));
        assert_eq!(number(0, 9), Ok(limits::PROTOCOL));
        assert_eq!(number(0, limits::LOWEST - 1), Err("app_old"));
        assert_eq!(number(limits::PROTOCOL + 1, 9), Err("program_old"));
    }

    #[tokio::test]
    async fn a_line_longer_than_its_limit_ends_the_reading_and_what_came_in_pieces_is_whole() {
        let read = |text: &'static [u8], most| Reader::new(text, most);
        let wait = Duration::from_secs(60);
        let mut r = read(b"ab\ncd\nef", 3);
        assert_eq!((r.next(wait).await, r.next(wait).await), (Some(b"ab".to_vec()), Some(b"cd".to_vec())));
        assert_eq!(r.next(wait).await, None, "it ended in the middle of a line");
        assert_eq!(read(b"abc\n", 3).next(wait).await, None);
        // One without an end is not read on for ever.
        let long = vec![b'x'; 100_000].leak();
        let mut r = Reader::new(&long[..], limits::LINE_BEFORE);
        assert_eq!(r.next(wait).await, None);
        assert!(r.held.len() <= limits::LINE_BEFORE + 4096);
        let (mut to, from) = tokio::io::duplex(1);
        let writes = async {
            to.write_all(b"slowly\n").await.expect("written");
            to
        };
        let mut r = Reader::new(from, 100);
        let (line, _to) = tokio::join!(r.next(wait), writes);
        assert_eq!(line, Some(b"slowly".to_vec()));
    }
}
