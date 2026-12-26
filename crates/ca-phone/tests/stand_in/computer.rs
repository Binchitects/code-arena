//! A bare computer: the other end of the phone's line, made of `wire` and nothing of the engine. It signs a phone in by
//! the document's words, keeps every message it was sent, and says what a test tells it to. Its keys are the test
//! certificates of `ca-net`; what the engine must find there (the key's SHA-256) is worked out from the private key and
//! not from the certificate, so the engine's own way of reading it is held against another.
#![allow(dead_code, clippy::unwrap_used)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::code::Code;
use ca_phone::wire::names::Way;
use ca_phone::wire::{keys, limits, shape, texts};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING as P256, EcdsaKeyPair, KeyPair as _};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

/// How long a test waits for something that must come.
pub const WAIT: Duration = Duration::from_secs(60);
pub const NAME: &str = "SHOP-PC";
/// The secret of every code of this computer's: a mark that can be looked for.
pub const SECRET: [u8; 16] = *b"a-secret-as-mark";

/// How it answers a phone that proved itself, or that wants to be paired.
#[derive(Debug, Clone, PartialEq)]
pub enum Lets {
    In,
    /// The person is asked (`phone_waits`); `answer` of a test's says what they pressed.
    Asks,
    /// `phone_refused` with this `why`.
    Not(&'static str),
    /// The same, said to the hello: before the phone said who it is.
    NotAtHello(&'static str),
    /// The line is cut once the phone proved itself.
    Cuts,
    /// Nothing is said any more.
    Silent,
}

struct Seen {
    lets: Lets,
    /// Connections it takes and drops at once.
    away: bool,
    /// The phone it knows: its id and its key "who".
    phone: Option<(String, Vec<u8>)>,
    /// Its key "yes".
    yes: Vec<u8>,
    /// What it says in `phone_welcome`, put over the usual.
    welcome: Value,
    /// Connections that came, and those whose phone was let in.
    came: usize,
    signed_in: usize,
    /// The lines that ended, let in or not.
    ended: usize,
    /// Every message, with the number of its connection, `alive` and those of signing in among them.
    heard: Vec<(usize, Value)>,
    /// Bytes that came over TLS.
    bytes: usize,
    /// The line that is in: what is put here is written to it.
    out: Option<mpsc::UnboundedSender<Vec<u8>>>,
    nonce: [u8; 32],
    /// It was told something no phone may say then: the message is among what the test printed.
    fault: bool,
}

struct Shared {
    seen: Mutex<Seen>,
    changed: Condvar,
    /// Raised by one: every line that is there is dropped.
    cut: watch::Sender<usize>,
    /// What the person pressed: none until then.
    pressed: watch::Sender<Option<Result<(), &'static str>>>,
    pin: [u8; 32],
}

pub struct Computer {
    shared: Arc<Shared>,
    pub at: SocketAddr,
    _runtime: tokio::runtime::Runtime,
}

fn pem(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs").join(name)).unwrap()
}

fn chain(name: &str) -> Vec<CertificateDer<'static>> {
    CertificateDer::pem_slice_iter(&pem(&format!("{name}.pem"))).collect::<Result<_, _>>().unwrap()
}

fn key(name: &str) -> PrivateKeyDer<'static> {
    PrivateKeyDer::from_pem_slice(&pem(&format!("{name}.key"))).unwrap()
}

/// The SHA-256 of a test key's public half, from its private one.
fn pin(name: &str) -> [u8; 32] {
    let pair = EcdsaKeyPair::from_pkcs8(&P256, key(name).secret_der(), &SystemRandom::new()).unwrap();
    keys::hash(&keys::spki_of(pair.public_key().as_ref()).unwrap())
}

/// Shows one certificate and signs with another key, as somebody who only copied the certificate must.
#[derive(Debug)]
struct Copied(Arc<CertifiedKey>);

impl ResolvesServerCert for Copied {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

impl Computer {
    /// One with the test key `arena`, on this computer.
    pub fn start() -> Computer {
        Computer::with("arena", "arena", (Ipv4Addr::LOCALHOST, 0).into())
    }

    /// One with another key, at an address of the caller's.
    pub fn other(at: SocketAddr) -> Computer {
        Computer::with("other-name", "other-name", at)
    }

    /// A third one, with a key of its own again.
    pub fn third() -> Computer {
        Computer::with("other-ca-arena", "other-ca-arena", (Ipv4Addr::LOCALHOST, 0).into())
    }

    /// One that shows the certificate of [`Computer::start`]'s and does not hold its key.
    pub fn copied() -> Computer {
        Computer::with("arena", "other-name", (Ipv4Addr::LOCALHOST, 0).into())
    }

    /// This computer is gone, and at its address stands another: one of its own, or (`copied`) one that shows this
    /// one's certificate without its key.
    pub fn in_its_place(self, copied: bool) -> Computer {
        let at = self.at;
        drop(self);
        Computer::with(if copied { "arena" } else { "other-name" }, "other-name", at)
    }

    fn with(shows: &str, holds: &str, at: SocketAddr) -> Computer {
        let crypto = ca_net::way::crypto();
        let signs = crypto.key_provider.load_private_key(key(holds)).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(crypto)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Copied(Arc::new(CertifiedKey::new(chain(shows), signs)))));
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let shared = Arc::new(Shared {
            seen: Mutex::new(Seen {
                lets: Lets::In,
                away: false,
                phone: None,
                yes: Vec::new(),
                welcome: json!({}),
                came: 0,
                signed_in: 0,
                ended: 0,
                heard: Vec::new(),
                bytes: 0,
                out: None,
                nonce: [0; 32],
                fault: false,
            }),
            changed: Condvar::new(),
            cut: watch::channel(0).0,
            pressed: watch::channel(None).0,
            pin: pin(shows),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let listener = runtime.block_on(TcpListener::bind(at)).unwrap();
        let at = listener.local_addr().unwrap();
        let own = shared.clone();
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let number = own.change(|s| {
                    s.came += 1;
                    s.came
                });
                if own.seen().away {
                    continue;
                }
                let (tls, own) = (tls.clone(), own.clone());
                tokio::spawn(async move {
                    let kept = own.clone();
                    let served = tokio::spawn(async move {
                        let Ok(line) = tls.accept(socket).await else { return };
                        let mut cut = own.cut.subscribe();
                        tokio::select! {
                            _ = own.serve(number, line, at) => {}
                            _ = cut.changed() => {}
                        }
                    });
                    let fault = served.await.is_err_and(|e| e.is_panic());
                    kept.change(|s| {
                        s.ended += 1;
                        s.fault |= fault;
                    });
                });
            }
        });
        Computer { shared, at, _runtime: runtime }
    }

    /// The text of a pairing code of this computer's, with these addresses before its own.
    pub fn code_by(&self, before: &[IpAddr]) -> String {
        self.code_of(Some(SECRET), before)
    }

    pub fn code(&self) -> String {
        self.code_by(&[])
    }

    /// The code that holds the present addresses alone.
    pub fn code_again(&self) -> String {
        self.code_of(None, &[])
    }

    /// A code as `code_again`'s that somebody else made: this computer's key, and a port where nobody listens.
    pub fn code_elsewhere(&self) -> String {
        let free = std::net::TcpListener::bind((self.at.ip(), 0)).unwrap().local_addr().unwrap().port();
        let code = Code {
            computer: self.shared.pin,
            secret: None,
            port: free,
            addresses: vec![self.at.ip()],
            name: NAME.into(),
        };
        code.text().unwrap()
    }

    fn code_of(&self, secret: Option<[u8; 16]>, before: &[IpAddr]) -> String {
        let addresses = before.iter().copied().chain([self.at.ip()]).collect();
        let code = Code { computer: self.shared.pin, secret, port: self.at.port(), addresses, name: NAME.into() };
        code.text().unwrap()
    }

    pub fn pin(&self) -> [u8; 32] {
        self.shared.pin
    }

    pub fn id(&self) -> String {
        self.shared.pin.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn lets(&self, lets: Lets) {
        self.shared.change(|s| s.lets = lets);
    }

    /// The person presses Allow or another button on the computer.
    pub fn press(&self, pressed: Result<(), &'static str>) {
        self.shared.pressed.send_replace(Some(pressed));
    }

    pub fn away(&self, away: bool) {
        self.shared.change(|s| s.away = away);
    }

    pub fn welcome(&self, over: Value) {
        self.shared.change(|s| s.welcome = over);
    }

    /// It does not know the phone any more.
    pub fn forget_phone(&self) {
        self.shared.change(|s| s.phone = None);
    }

    /// Ends every line that is there, without a word.
    pub fn cut(&self) {
        self.shared.cut.send_modify(|n| *n += 1);
    }

    /// Says something to the phone that is in.
    pub fn say(&self, m: Value) {
        self.say_bytes(format!("{m}\n").into_bytes());
    }

    pub fn say_bytes(&self, bytes: Vec<u8>) {
        let _ = self.shared.seen().out.as_ref().expect("no phone is in").send(bytes);
    }

    /// The first message `is` holds for, waited for.
    pub fn heard(&self, is: impl Fn(&Value) -> bool) -> Value {
        self.wait("a message", |s| s.heard.iter().find(|(_, m)| is(m)).map(|(_, m)| m.clone()))
    }

    /// Waits until `n` phones were let in, all together.
    pub fn signed_in(&self, n: usize) {
        self.wait(&format!("sign-in number {n}"), |s| (s.signed_in >= n).then_some(()));
    }

    /// Whether `n` phones were let in until now, all together.
    pub fn is_in(&self, n: usize) -> bool {
        self.shared.seen().signed_in >= n
    }

    /// Waits until `n` connections were made, all together.
    pub fn came(&self, n: usize) {
        self.wait(&format!("connection number {n}"), |s| (s.came >= n).then_some(()));
    }

    /// Waits until `n` of its lines ended, all together.
    pub fn ended(&self, n: usize) {
        self.wait(&format!("the end of line number {n}"), |s| (s.ended >= n).then_some(()));
    }

    /// Every message until now but `alive`, with the number of its connection.
    pub fn all(&self) -> Vec<(usize, Value)> {
        self.shared.seen().heard.iter().filter(|(_, m)| m["type"] != "alive").cloned().collect()
    }

    /// The names of [`Computer::all`], in their order.
    pub fn names(&self) -> Vec<String> {
        self.all().iter().map(|(_, m)| m["type"].as_str().unwrap_or("").to_string()).collect()
    }

    pub fn connections(&self) -> usize {
        self.shared.seen().came
    }

    /// How many bytes were sent to it inside TLS.
    pub fn bytes(&self) -> usize {
        self.shared.seen().bytes
    }

    pub fn nonce(&self) -> [u8; 32] {
        self.shared.seen().nonce
    }

    /// The key "yes" the phone gave when it was paired.
    pub fn yes(&self) -> Vec<u8> {
        self.shared.seen().yes.clone()
    }

    /// Waits until at least `n` messages were heard that `is` holds for.
    pub fn heard_so_many(&self, n: usize, is: impl Fn(&Value) -> bool) {
        self.wait(&format!("{n} messages"), |s| (s.heard.iter().filter(|(_, m)| is(m)).count() >= n).then_some(()));
    }

    fn wait<T>(&self, what: &str, find: impl Fn(&Seen) -> Option<T>) -> T {
        let until = Instant::now() + WAIT;
        let mut seen = self.shared.seen();
        loop {
            if let Some(t) = find(&seen) {
                return t;
            }
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the computer waited for {what}; it heard {:?}", seen.heard);
            seen = self.shared.changed.wait_timeout(seen, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let fault = self.shared.seen().fault;
        assert!(!fault || std::thread::panicking(), "the phone said what it may not say");
    }
}

type Secured = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;

impl Shared {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, how: impl FnOnce(&mut Seen) -> T) -> T {
        let t = how(&mut self.seen());
        self.changed.notify_all();
        t
    }

    /// One line, from its first word to its end.
    async fn serve(&self, number: usize, line: Secured, at: SocketAddr) -> Option<()> {
        let (read, mut write) = tokio::io::split(line);
        let mut read = BufReader::new(read);
        let hello = self.next(number, &mut read, limits::LINE_BEFORE).await?;
        assert_eq!(hello["type"], "phone_hello");
        let lets = self.seen().lets.clone();
        if let Lets::NotAtHello(why) = lets {
            say(&mut write, json!({"type": "phone_refused", "why": why})).await;
            return None;
        }
        let nonce: [u8; 32] = ring::rand::generate(&SystemRandom::new()).unwrap().expose();
        self.change(|s| s.nonce = nonce);
        say(&mut write, json!({"type": "phone_challenge", "phone": 1, "nonce": STANDARD.encode(nonce)})).await?;
        let m = self.next(number, &mut read, limits::LINE_BEFORE).await?;
        let bytes = |k: &str| STANDARD.decode(m[k].as_str().unwrap()).unwrap();
        let mut pairs = None;
        let known = match m["type"].as_str().unwrap() {
            "phone_proof" => {
                let id = m["id"].as_str().unwrap();
                let who = self.seen().phone.clone().filter(|(known, _)| known == id).map(|(_, who)| who);
                who.is_some_and(|who| keys::check(&who, &texts::who(&self.pin, &nonce, id), &bytes("sign")).is_ok())
            }
            "phone_pair" => {
                let (who, yes) = (bytes("who"), bytes("yes"));
                assert_eq!(bytes("secret"), SECRET);
                let text = texts::pair(&self.pin, &nonce, &SECRET, m["name"].as_str().unwrap(), &who, &yes);
                let ok = keys::check(&who, &text, &bytes("proof")).is_ok();
                pairs = Some((keys::phone_id(&who), who, yes));
                ok
            }
            other => panic!("{other} is no way in"),
        };
        if !known {
            say(&mut write, json!({"type": "phone_refused", "why": "not_paired"})).await;
            return None;
        }
        let lets = self.seen().lets.clone();
        match lets {
            Lets::In => {}
            Lets::Cuts | Lets::NotAtHello(_) => return None,
            Lets::Not(why) => {
                say(&mut write, json!({"type": "phone_refused", "why": why})).await;
                return None;
            }
            Lets::Silent => std::future::pending().await,
            Lets::Asks => {
                let why = if pairs.is_some() { "pair" } else { "long_away" };
                say(&mut write, json!({"type": "phone_waits", "why": why, "ends": 120_000})).await?;
                let mut pressed = self.pressed.subscribe();
                let answer = loop {
                    if let Some(p) = *pressed.borrow_and_update() {
                        break p;
                    }
                    tokio::select! {
                        c = pressed.changed() => c.ok()?,
                        // What the phone says while it waits is kept too.
                        m = self.next(number, &mut read, limits::LINE_BEFORE) => { m?; }
                        _ = tokio::time::sleep(limits::ALIVE) => say(&mut write, json!({"type": "alive"})).await?,
                    }
                };
                if let Err(why) = answer {
                    say(&mut write, json!({"type": "phone_refused", "why": why})).await;
                    return None;
                }
            }
        }
        if let Some((id, who, yes)) = pairs {
            self.change(|s| {
                s.phone = Some((id, who));
                s.yes = yes;
            });
        }
        let id = self.seen().phone.clone().unwrap().0;
        let mut welcome = json!({
            "type": "phone_welcome", "id": id, "name": NAME, "version": "2.13.0", "can": ["find", "follow", "send"],
            "rights": ["look", "answer", "work"], "addresses": [at.ip().to_string()], "port": at.port(),
            "now": 1_798_230_600_000_u64,
        });
        for (k, v) in self.seen().welcome.as_object().unwrap() {
            welcome[k] = v.clone();
        }
        let (out, mut told) = mpsc::unbounded_channel::<Vec<u8>>();
        // The line can be written to before the phone knows that it is in.
        self.change(|s| s.out = Some(out));
        say(&mut write, welcome).await?;
        self.change(|s| s.signed_in += 1);
        let writes = async {
            loop {
                let line = tokio::time::timeout(limits::ALIVE, told.recv()).await;
                let line = match line {
                    Ok(Some(line)) => line,
                    Ok(None) => return,
                    Err(_) => b"{\"type\":\"alive\"}\n".to_vec(),
                };
                if self.seen().lets == Lets::Silent {
                    std::future::pending::<()>().await;
                }
                if write.write_all(&line).await.is_err() || write.flush().await.is_err() {
                    return;
                }
            }
        };
        let reads = async { while self.next(number, &mut read, limits::LINE_TO_COMPUTER).await.is_some() {} };
        tokio::select! { _ = writes => {}, _ = reads => {} }
        None
    }

    /// The next line, read by the document's list and kept.
    async fn next(
        &self,
        number: usize,
        read: &mut BufReader<tokio::io::ReadHalf<Secured>>,
        most: usize,
    ) -> Option<Value> {
        let mut line = Vec::new();
        let n = read.take(most as u64 + 1).read_until(b'\n', &mut line).await.ok()?;
        if n == 0 {
            return None;
        }
        self.change(|s| s.bytes += n);
        assert!(n <= most && line.ends_with(b"\n"), "a line of {n} bytes, or in part");
        let (_, m) = shape::line(Way::PhoneToComputer, &line)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&line)));
        self.change(|s| s.heard.push((number, m.clone())));
        Some(m)
    }
}

async fn say(write: &mut (impl AsyncWriteExt + Unpin), m: Value) -> Option<()> {
    write.write_all(format!("{m}\n").as_bytes()).await.ok()?;
    write.flush().await.ok()
}
