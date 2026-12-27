//! The door for phones, against the program as people run it: `code-arena phone on, off, add, list, remove, status`, the
//! process that answers phones, and a bare phone made here of `ca_phone::wire` alone, with keys of its own.
//!
//! Phones are answered on 127.0.0.1 here (`phone.listen` names it), so that no test needs a network of the machine's or
//! is seen on one.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::code::Code;
use ca_phone::wire::names::Way;
use ca_phone::wire::{keys, limits, shape, texts};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use serde_json::{Value, json};

/// What a wait for something that must come gives up after: never what a test measures.
const LONG: Duration = Duration::from_secs(60);

struct Home {
    dir: tempfile::TempDir,
    program: PathBuf,
}

impl Drop for Home {
    fn drop(&mut self) {
        // The process ends by its own word; one that hangs is not left behind either.
        let pid = self.instance().and_then(|i| i["pid"].as_u64());
        let _ = self.phone(&["off"]);
        if let Some(pid) = pid.filter(|_| self.instance().is_some()) {
            let kill = if cfg!(windows) { format!("taskkill /F /PID {pid}") } else { format!("kill -9 {pid}") };
            let (shell, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
            let _ = Command::new(shell).args([flag, &kill]).output();
        }
    }
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().expect("home");
        let home = Home { dir, program: PathBuf::from(env!("CARGO_BIN_EXE_code-arena")) };
        std::fs::create_dir_all(home.config()).expect("config");
        home.set(json!({"phone.listen": ["127.0.0.1"]}));
        home
    }

    /// With phones switched on, and the process there.
    fn on() -> Home {
        let home = Home::new();
        home.says(&["on"]);
        home
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn set(&self, settings: Value) {
        std::fs::write(self.config().join("settings.json"), settings.to_string()).expect("settings");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.program);
        c.arg("phone").args(args).current_dir(self.dir.path());
        c.env("CODE_ARENA_HOME", self.dir.path()).env("NO_COLOR", "1").stdin(Stdio::null());
        c
    }

    fn phone(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("runs")
    }

    /// A command that has to work: what it says.
    fn says(&self, args: &[&str]) -> String {
        let out = self.phone(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("words")
    }

    fn refused(&self, args: &[&str]) -> String {
        let out = self.phone(args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stderr).expect("words")
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.says(&["status", "--json"])).expect("json")
    }

    fn instance(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.data().join("phone.instance")).ok()?).ok()
    }

    fn port(&self) -> u16 {
        let status = self.status();
        assert_eq!(status["process"]["addresses"], json!(["127.0.0.1"]), "{status}");
        u16::try_from(status["process"]["port"].as_u64().expect("a port")).expect("a port")
    }

    /// The paired phones as they are written down.
    fn kept(&self) -> Vec<Value> {
        let Ok(text) = std::fs::read(self.data().join("phone/phones.json")) else { return Vec::new() };
        let all: Value = serde_json::from_slice(&text).expect("json");
        all["phones"].as_array().cloned().unwrap_or_default()
    }

    /// A phone paired with `rights`, whose line has ended again.
    fn paired(&self, name: &str, rights: &[&str]) -> Phone {
        let phone = Phone::new(name);
        self.pair(&phone, rights);
        phone
    }

    /// The same, and its line stays.
    fn pair(&self, phone: &Phone, rights: &[&str]) -> Line {
        let mut local = Local::new(self);
        let code = local.code();
        let mut line = Line::dial(&code);
        phone.pairs(&mut line, &code);
        assert_eq!(line.next("phone_waits")["why"], "pair");
        let wants = local.next("phone_wants");
        local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": rights}));
        assert_eq!(local.next("phone_code_end")["why"], "used");
        line.next("phone_welcome");
        line
    }
}

fn wait<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LONG;
    loop {
        if let Some(found) = is() {
            return found;
        }
        assert!(Instant::now() < end, "{what}: it did not come");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// One of the person's own programs on the computer: the window's dialog.
struct Local(BufReader<TcpStream>);

impl Local {
    fn with_key(home: &Home, key: &str) -> Local {
        let port = home.instance().expect("it is there")["port"].as_u64().expect("port");
        let s = TcpStream::connect(("127.0.0.1", port as u16)).expect("connects");
        s.set_read_timeout(Some(LONG)).expect("a limit");
        let mut local = Local(BufReader::new(s));
        local.say(json!({"key": key, "verb": "words"}));
        local
    }

    /// Joined, and told how things stand.
    fn new(home: &Home) -> Local {
        let key = home.instance().expect("it is there")["key"].as_str().expect("key").to_string();
        let mut local = Local::with_key(home, &key);
        assert_eq!(local.read().expect("answered")["ok"], true);
        local.say(json!({"type": "phones"}));
        local.next("phones");
        local
    }

    fn say(&mut self, m: Value) {
        self.0.get_mut().write_all(format!("{m}\n").as_bytes()).expect("said");
    }

    fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = self.0.read_line(&mut line).unwrap_or(0);
        (n > 0).then(|| serde_json::from_str(&line).expect("json"))
    }

    /// The next message of that name; what is said meanwhile is passed over, but every message is one of the list.
    fn next(&mut self, name: &str) -> Value {
        self.until(name, |_| true)
    }

    fn until(&mut self, name: &str, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let m = self.read().unwrap_or_else(|| panic!("{name}: the line ended"));
            let (_, read) = shape::read(Way::ComputerToLocal, &m).expect("a message of the list");
            assert_eq!(read, m, "nothing in it that is not written down");
            if m["type"] == name && is(&m) {
                return m;
            }
        }
    }

    fn code(&mut self) -> Code {
        self.say(json!({"type": "phone_code"}));
        let code = self.next("phone_code");
        assert_eq!(code["ends"], 120_000);
        Code::read(code["text"].as_str().expect("text")).expect("a code")
    }
}

/// Takes whatever certificate comes, as the app does before it looks at its key, and keeps it.
#[derive(Debug, Default)]
struct Any(Mutex<Vec<u8>>);

impl ServerCertVerifier for Any {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.0.lock().expect("lock") = cert.to_vec();
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        text: &[u8],
        cert: &CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let known = ca_net::way::crypto().signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(text, cert, signed, &known)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        ca_net::way::crypto().signature_verification_algorithms.supported_schemes()
    }
}

/// The phone's end of a line.
struct Line {
    stream: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    held: Vec<u8>,
    /// The certificate's bytes.
    cert: Vec<u8>,
    computer: [u8; 32],
    nonce: [u8; 32],
}

fn tls(versions: &[&'static rustls::SupportedProtocolVersion], any: Arc<Any>) -> rustls::ClientConfig {
    rustls::ClientConfig::builder_with_provider(ca_net::way::crypto())
        .with_protocol_versions(versions)
        .expect("versions")
        .dangerous()
        .with_custom_certificate_verifier(any)
        .with_no_client_auth()
}

impl Line {
    /// TLS stands; nothing was said. None: the computer closed it before that.
    fn open(tcp: TcpStream) -> Option<Line> {
        tcp.set_read_timeout(Some(LONG)).expect("a limit");
        let any = Arc::new(Any::default());
        let config = tls(&[&rustls::version::TLS13], any.clone());
        let name = ServerName::try_from("any.invalid").expect("a name");
        let connection = rustls::ClientConnection::new(Arc::new(config), name).expect("a client");
        let mut stream = rustls::StreamOwned::new(connection, tcp);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock).ok()?;
        }
        let cert = any.0.lock().expect("lock").clone();
        let der = CertificateDer::from(cert.clone());
        let read = webpki::EndEntityCert::try_from(&der).expect("a certificate");
        let computer = keys::hash(read.subject_public_key_info().as_ref());
        Some(Line { stream, held: Vec::new(), cert, computer, nonce: [0; 32] })
    }

    fn at(port: u16) -> Line {
        Line::open(TcpStream::connect(("127.0.0.1", port)).expect("connects")).expect("TLS")
    }

    /// Up to the random bytes. Told that too many sign in at once it dials again, as the app does: a line that was
    /// refused a moment ago holds its place there until the computer has seen its end.
    fn greeted(port: u16) -> Line {
        let end = Instant::now() + LONG;
        let (mut line, challenge) = loop {
            let mut line = Line::at(port);
            line.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "2.13.0"}));
            let first = loop {
                let m = line.read().expect("the line ended before a word");
                if m["type"] != "alive" {
                    break m;
                }
            };
            if first["type"] != "phone_refused" || first["why"] != "full" {
                assert_eq!(first["type"], "phone_challenge", "{first}");
                break (line, first);
            }
            assert!(Instant::now() < end, "there is never room: {first}");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(challenge["phone"], 1);
        let nonce = STANDARD.decode(challenge["nonce"].as_str().expect("nonce")).expect("base64");
        line.nonce = nonce.try_into().expect("32 bytes");
        line
    }

    /// As the app dials with a code: it goes on with that computer alone.
    fn dial(code: &Code) -> Line {
        let line = Line::greeted(code.port);
        assert_eq!(line.computer, code.computer, "the key of the code");
        line
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.stream.write_all(bytes)?;
        self.stream.flush()
    }

    fn say(&mut self, m: &Value) {
        self.write(format!("{m}\n").as_bytes()).expect("said");
    }

    /// The next line; none: the computer ended it.
    fn read(&mut self) -> Option<Value> {
        loop {
            if let Some(at) = self.held.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.held.drain(..=at).collect();
                let m: Value = serde_json::from_slice(&line).expect("json");
                let (_, read) = shape::read(Way::ComputerToPhone, &m).expect("a message of the list");
                assert_eq!(read, m, "nothing in it that is not written down");
                return Some(m);
            }
            let mut piece = [0; 4096];
            match self.stream.read(&mut piece) {
                Ok(0) => return None,
                Ok(n) => self.held.extend_from_slice(&piece[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    panic!("neither a word nor an end came")
                }
                // Closed without TLS' own last word.
                Err(_) => return None,
            }
        }
    }

    /// The next message that is no `alive`, which has to be of that name.
    fn next(&mut self, name: &str) -> Value {
        loop {
            let m = self.read().unwrap_or_else(|| panic!("{name}: the line ended"));
            if m["type"] != "alive" {
                assert_eq!(m["type"], name, "{m}");
                return m;
            }
        }
    }

    /// It is refused for `why`, and ended.
    fn refused(mut self, why: &str) -> Value {
        let m = self.next("phone_refused");
        assert_eq!(m["why"], why, "{m}");
        assert_eq!(self.read(), None, "and that is its end");
        m
    }

    /// It is ended without a word but `alive`.
    fn ended(mut self) {
        while let Some(m) = self.read() {
            assert_eq!(m["type"], "alive", "{m}");
        }
    }
}

/// A phone: two keys, and what it signs with them.
struct Phone {
    name: String,
    who: (Vec<u8>, EcdsaKeyPair),
    yes: (Vec<u8>, EcdsaKeyPair),
}

fn key() -> (Vec<u8>, EcdsaKeyPair) {
    let random = SystemRandom::new();
    let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).expect("made");
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random).expect("read");
    (keys::spki_of(pair.public_key().as_ref()).expect("a point"), pair)
}

impl Phone {
    fn new(name: &str) -> Phone {
        Phone { name: name.into(), who: key(), yes: key() }
    }

    fn id(&self) -> String {
        keys::phone_id(&self.who.0)
    }

    fn sign(&self, text: &[u8]) -> String {
        STANDARD.encode(self.who.1.sign(&SystemRandom::new(), text).expect("signed").as_ref())
    }

    fn pair_message(&self, line: &Line, code: &Code) -> Value {
        let secret = code.secret.expect("a code to pair with");
        let text = texts::pair(&line.computer, &line.nonce, &secret, &self.name, &self.who.0, &self.yes.0);
        json!({"type": "phone_pair", "secret": STANDARD.encode(secret), "name": self.name,
            "who": STANDARD.encode(&self.who.0), "yes": STANDARD.encode(&self.yes.0), "proof": self.sign(&text)})
    }

    fn pairs(&self, line: &mut Line, code: &Code) {
        let m = self.pair_message(line, code);
        line.say(&m);
    }

    fn proves(&self, line: &mut Line) {
        let sign = self.sign(&texts::who(&line.computer, &line.nonce, &self.id()));
        line.say(&json!({"type": "phone_proof", "id": self.id(), "sign": sign}));
    }

    /// Signed in, with its welcome.
    fn comes(&self, port: u16) -> (Line, Value) {
        let mut line = Line::greeted(port);
        self.proves(&mut line);
        let welcome = line.next("phone_welcome");
        (line, welcome)
    }
}

const ALL: [&str; 3] = ["look", "answer", "work"];
/// What the desk behind the door serves.
const CAN: [&str; 10] = ["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"];

fn listens(port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), LONG).is_ok()
}

#[test]
fn a_port_is_open_while_phones_are_on_and_at_no_other_time() {
    let home = Home::new();
    let off = home.status();
    assert_eq!((&off["on"], &off["process"]), (&json!(false), &Value::Null));
    assert!(!home.data().join("phone").exists() && home.instance().is_none());

    let said = home.says(&["on"]);
    let port = home.port();
    assert!(said.contains(&format!("127.0.0.1, port {port}")) && said.contains("firewall"), "{said}");
    assert!(listens(port) && home.status()["on"] == true);
    // Each address by itself, never all of them at once.
    #[cfg(target_os = "linux")]
    assert_eq!(listening(home.instance().expect("there")["pid"].as_u64().expect("pid"), port), ["0100007F"]);
    // Said again it is the same process.
    let pid = home.status()["process"]["pid"].clone();
    home.says(&["on"]);
    assert_eq!(home.status()["process"]["pid"], pid);

    home.says(&["off"]);
    assert!(!listens(port));
    let off = home.status();
    assert_eq!((&off["on"], &off["process"]), (&json!(false), &Value::Null));
    assert!(home.instance().is_none(), "the file that says where it is spoken to is gone");
    assert!(home.refused(&["serve"]).contains("switched off"), "nothing starts it while off");
    assert!(home.instance().is_none() && !listens(port));

    // On again it has the same port, so that a firewall's rule stays right.
    home.says(&["on"]);
    assert_eq!(home.port(), port);
}

/// The addresses (as the system writes them) the process `pid` listens on at `port`, IPv4 and IPv6.
#[cfg(target_os = "linux")]
fn listening(pid: u64, port: u16) -> Vec<String> {
    let mut all = Vec::new();
    for table in ["tcp", "tcp6"] {
        let text = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")).unwrap_or_default();
        for row in text.lines().skip(1) {
            let fields: Vec<&str> = row.split_whitespace().collect();
            let (address, at) = fields[1].split_once(':').expect("an address");
            if fields[3] == "0A" && u16::from_str_radix(at, 16) == Ok(port) {
                all.push(address.to_string());
            }
        }
    }
    all
}

#[test]
fn switched_off_in_the_settings_file_the_process_ends_and_tells_its_phones() {
    let home = Home::on();
    let phone = home.paired("Pixel 8", &ALL);
    let (mut line, _) = phone.comes(home.port());
    let mut local = Local::new(&home);
    home.set(json!({"phone.listen": ["127.0.0.1"], "phone.enabled": false}));
    // The word a face says when the settings changed; without it it looks by itself, once a minute.
    let key = home.instance().expect("there")["key"].as_str().expect("key").to_string();
    let port = home.instance().expect("there")["port"].as_u64().expect("port");
    let mut s = TcpStream::connect(("127.0.0.1", port as u16)).expect("connects");
    writeln!(s, "{}", json!({"key": key, "verb": "ping"})).expect("said");
    assert_eq!(line.next("phone_bye")["why"], "off");
    assert_eq!(line.read(), None);
    while local.read().is_some() {}
    wait("it ends", || home.instance().is_none().then_some(()));
    // The phone is still paired when they are on again.
    home.says(&["on"]);
    phone.comes(home.port());
}

#[test]
fn a_managed_computer_that_forbids_phones_has_none() {
    let home = Home::new();
    let managed = home.dir.path().join("managed.json");
    std::fs::write(&managed, "{\"phone.enabled\": false}").expect("written");
    let out = home.command(&["on"]).env("CODE_ARENA_MANAGED_SETTINGS", &managed).output().expect("runs");
    assert!(!out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("locked by the managed settings"), "{out:?}");
    // Written in the person's own file by hand: no process for it either.
    home.set(json!({"phone.listen": ["127.0.0.1"], "phone.enabled": true}));
    let out = home.command(&["serve"]).env("CODE_ARENA_MANAGED_SETTINGS", &managed).output().expect("runs");
    assert!(!out.status.success(), "{out:?}");
    assert!(home.instance().is_none() && !home.data().join("phone").exists());
}

#[test]
fn a_phone_is_let_in_by_the_persons_allow_and_nothing_is_kept_before() {
    let home = Home::on();
    let phone = Phone::new("Pixel 8");
    let mut local = Local::new(&home);
    let code = local.code();
    assert_eq!((code.port, code.addresses[0].to_string().as_str()), (home.port(), "127.0.0.1"));
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    let waits = line.next("phone_waits");
    assert_eq!((&waits["why"], &waits["ends"]), (&json!("pair"), &json!(120_000)));
    // Both show the same six digits.
    let wants = local.next("phone_wants");
    let digits = texts::digits(&code.computer, &code.secret.expect("secret"), &phone.who.0, &phone.yes.0);
    assert_eq!(wants["digits"], digits);
    assert_eq!((&wants["name"], &wants["address"]), (&json!("Pixel 8"), &json!("127.0.0.1")));
    assert!(home.kept().is_empty(), "nothing is kept before the Allow");
    // Both sides say that they are there while the person thinks.
    assert_eq!(line.read().expect("a word")["type"], "alive");
    line.say(&json!({"type": "alive"}));

    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ["answer"]}));
    let phones = local.until("phones", |m| m["phones"][0]["here"] == true);
    assert_eq!(phones["phones"][0]["rights"], json!(["look", "answer"]));
    let welcome = line.next("phone_welcome");
    assert_eq!((&welcome["id"], &welcome["rights"]), (&json!(phone.id()), &json!(["look", "answer"])));
    assert_eq!((&welcome["can"], &welcome["port"]), (&json!(CAN), &json!(code.port)));
    assert_eq!(welcome["addresses"], json!(["127.0.0.1"]));
    assert!(!welcome["name"].as_str().expect("the computer's name").is_empty());
    assert_eq!(home.kept().len(), 1);
    #[cfg(unix)]
    for file in ["phone", "phone/key.der", "phone/phones.json", "phone.instance"] {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.data().join(file)).expect("there").permissions().mode();
        assert_eq!(mode & 0o077, 0, "{file} is the person's alone");
    }

    // The desk behind the door answers what it serves; what is refused is answered so, and the line stays.
    line.say(&json!({"type": "phone_list", "n": 6}));
    let list = line.next("phone_list");
    assert_eq!((&list["n"], &list["rows"]), (&json!(6), &json!([])));
    line.say(&json!({"type": "phone_flows", "n": 7}));
    let flows = line.next("phone_flows");
    assert_eq!((&flows["n"], &flows["flows"]), (&json!(7), &json!([])));
    for (said, why) in [
        (json!({"type": "terminal_open", "n": 8}), "unknown"),
        (json!({"type": "phone_allow", "number": 1, "rights": ["work"]}), "unknown"),
        (json!({"type": "phone_thread"}), "wrong"),
        (json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}), "wrong"),
        (json!({"type": "phone_folders"}), "rights"),
        (json!([1]), "wrong"),
    ] {
        line.say(&said);
        assert_eq!(line.next("phone_refused")["why"], why, "{said}");
    }

    // Once more with its key alone.
    drop(line);
    let (_line, welcome) = phone.comes(code.port);
    assert_eq!(welcome["rights"], json!(["look", "answer"]));
    let list = home.says(&["list"]);
    assert!(list.contains("Pixel 8  look, answer") && list.contains(&phone.id()), "{list}");
}

#[test]
fn a_no_and_no_answer_let_nobody_in_and_use_the_code_up() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let code = local.code();
    let phone = Phone::new("Pixel 8");
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.next("phone_waits");
    let wants = local.next("phone_wants");
    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": []}));
    line.refused("denied");
    assert_eq!(local.next("phone_code_end")["why"], "used");
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.refused("code_old");
    // Answered too late: said so, and nobody is let in by it.
    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ALL}));
    assert_eq!(local.next("phone_error")["of"], "phone_allow");
    assert!(home.kept().is_empty());
}

#[test]
fn a_used_an_old_and_a_made_up_secret_pair_nobody() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let used = local.code();
    home.pair(&Phone::new("First"), &["look"]);
    // A new code takes the place of the one before, and one ends with the dialog it was made for.
    let before = local.code();
    let now = local.code();
    let closed = {
        let mut other = Local::new(&home);
        other.code()
    };
    let made_up = Code { secret: Some([9; 16]), ..now.clone() };
    let again = Code { secret: Some([0; 16]), ..now };
    wait("the code of the closed dialog is over", || {
        let mut line = Line::dial(&closed);
        Phone::new("Other").pairs(&mut line, &closed);
        (line.next("phone_refused")["why"] == "code_old").then_some(())
    });
    for code in [&used, &before, &made_up, &again] {
        let mut line = Line::dial(code);
        Phone::new("Other").pairs(&mut line, code);
        line.refused("code_old");
    }
    assert_eq!(home.kept().len(), 1);
}

#[test]
fn a_second_phone_with_the_same_code_sends_both_away() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let code = local.code();
    let mut first = Line::dial(&code);
    Phone::new("Pixel 8").pairs(&mut first, &code);
    first.next("phone_waits");
    let wants = local.next("phone_wants");
    let mut second = Line::dial(&code);
    Phone::new("Pixel 8").pairs(&mut second, &code);
    second.refused("two_phones");
    first.refused("two_phones");
    assert_eq!(local.next("phone_wants_end")["number"], wants["number"]);
    assert_eq!(local.next("phone_code_end")["why"], "two_phones");
    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ALL}));
    local.next("phone_error");
    assert!(home.kept().is_empty());
}

#[test]
fn a_bad_proof_asks_nobody_and_leaves_the_code_good() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let code = local.code();
    let phone = Phone::new("Pixel 8");
    let spoilt: [fn(&mut Value, &Phone); 4] = [
        // Another name than the one that was signed.
        |m, _| m["name"] = json!("Your own phone"),
        // Another's key for the yes, under the first phone's proof.
        |m, _| m["yes"] = json!(STANDARD.encode(key().0)),
        // A key "yes" that is no point of the curve, honestly signed or not.
        |m, _| {
            m["yes"] =
                json!(STANDARD.encode([&keys::spki_of(&[&[4][..], &[1; 64]].concat()).expect("form")[..]].concat()))
        },
        |m, phone| m["proof"] = json!(phone.sign(b"something else")),
    ];
    for spoil in spoilt {
        let mut line = Line::dial(&code);
        let mut m = phone.pair_message(&line, &code);
        spoil(&mut m, &phone);
        line.say(&m);
        line.refused("bad_proof");
    }
    // One that signed for another line, or for another computer.
    let other = Line::dial(&code);
    let m = phone.pair_message(&other, &code);
    let mut line = Line::dial(&code);
    line.say(&m);
    line.refused("bad_proof");
    let mut line = Line::dial(&code);
    line.computer = [1; 32];
    let m = phone.pair_message(&line, &code);
    line.say(&m);
    line.refused("bad_proof");
    drop(other);

    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.next("phone_waits");
    // The first the person is asked about at all.
    assert_eq!(local.next("phone_wants")["number"], local_number(&mut local));
}

/// The number of the one question that is open.
fn local_number(local: &mut Local) -> Value {
    local.say(json!({"type": "phones"}));
    local.next("phone_wants")["number"].clone()
}

#[test]
fn who_is_not_paired_learns_nothing_whatever_is_wrong() {
    let home = Home::on();
    let port = home.port();
    let phone = home.paired("Pixel 8", &ALL);
    let removed = home.paired("Old", &ALL);
    home.says(&["remove", "Old"]);
    let mut all = Vec::new();
    // Nobody knows it; it was removed; the right id with another's key.
    let stranger = Phone::new("Stranger");
    let thief = Phone { name: String::new(), who: (phone.who.0.clone(), key().1), yes: key() };
    for who in [&stranger, &removed, &thief] {
        let mut line = Line::greeted(port);
        who.proves(&mut line);
        all.push(line.refused("not_paired"));
    }
    // Its own signature, for another line's number: a replay.
    let mut old = Line::greeted(port);
    let sign = phone.sign(&texts::who(&old.computer, &old.nonce, &phone.id()));
    let mut line = Line::greeted(port);
    let proof = json!({"type": "phone_proof", "id": phone.id(), "sign": sign});
    line.say(&proof);
    all.push(line.refused("not_paired"));
    // The same bytes are good where they belong.
    old.say(&proof);
    old.next("phone_welcome");
    // Signed for another computer: what one in the middle would get.
    let mut line = Line::greeted(port);
    line.computer = [7; 32];
    phone.proves(&mut line);
    all.push(line.refused("not_paired"));
    // Each has the id it said itself, and nothing else tells one from the other.
    all.iter_mut().for_each(|m| drop(m.as_object_mut().expect("a message").remove("id")));
    assert!(all.windows(2).all(|w| w[0] == w[1]), "the same words each time: {all:?}");
}

#[test]
fn before_a_phone_is_known_anything_unexpected_ends_the_line() {
    let home = Home::on();
    let port = home.port();
    let phone = home.paired("Pixel 8", &ALL);
    let hello = json!({"type": "phone_hello", "low": 1, "high": 1, "app": "2.13.0"});
    let long =
        format!("{{\"type\":\"phone_hello\",\"low\":1,\"high\":1,\"app\":\"x\",\"more\":\"{}\"}}\n", "x".repeat(4096));
    for first in [
        &b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"[..],
        b"\n",
        b"[1]\n",
        b"{\"type\":\"phone_list\"}\n",
        b"{\"type\":\"phone_hello\",\"low\":3,\"high\":2,\"app\":\"x\"}\n",
        b"{\"type\":\"phones\"}\n",
        long.as_bytes(),
        // Without an end, longer than a line may be.
        &[b'x'; 5000],
    ] {
        let mut line = Line::at(port);
        let _ = line.write(first);
        line.ended();
    }
    for second in
        [hello.clone(), json!({"type": "alive"}), json!({"type": "phone_list"}), json!({"type": "phone_proof"})]
    {
        let mut line = Line::greeted(port);
        line.say(&second);
        line.ended();
    }
    // Numbers of the protocol that do not meet: whose fault it is.
    for (low, high, why) in [(2, 9, "program_old"), (0, 0, "app_old")] {
        let mut line = Line::at(port);
        line.say(&json!({"type": "phone_hello", "low": low, "high": high, "app": "x", "n": 3}));
        let no = line.refused(why);
        assert_eq!((&no["of"], &no["n"]), (&json!("phone_hello"), &json!(3)));
    }
    // A newer app that still knows this number.
    let mut line = Line::at(port);
    line.say(&json!({"type": "phone_hello", "low": 1, "high": 9, "app": "x", "new": true}));
    assert_eq!(line.next("phone_challenge")["phone"], 1);
    // After all of it the paired phone still comes in. Those ended just before may count for a moment more.
    drop(line);
    wait("it is let in", || {
        let mut line = Line::at(port);
        line.say(&hello);
        (line.read()?["type"] == "phone_challenge").then_some(())
    });
    phone.comes(port);
}

#[test]
fn only_tls_1_3_is_spoken_and_a_known_line_is_no_longer_than_it_may_be() {
    let home = Home::on();
    let port = home.port();
    let config = tls(&[&rustls::version::TLS12], Arc::new(Any::default()));
    let name = ServerName::try_from("any.invalid").expect("a name");
    let mut old = rustls::ClientConnection::new(Arc::new(config), name).expect("a client");
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    tcp.set_read_timeout(Some(LONG)).expect("a limit");
    let mut refused = false;
    while old.is_handshaking() {
        if old.complete_io(&mut tcp).is_err() {
            refused = true;
            break;
        }
    }
    assert!(refused, "TLS 1.2 is not spoken");

    let phone = home.paired("Pixel 8", &ALL);
    let (mut line, _) = phone.comes(port);
    // Kept for a look at it by hand: openssl x509 -inform der -text -in FILE.
    let _ = std::fs::write(Path::new(env!("CARGO_TARGET_TMPDIR")).join("phone-cert.der"), &line.cert);
    let of = |length: usize| {
        let empty = "{\"type\":\"phone_find\",\"words\":\"\"}\n".len();
        format!("{{\"type\":\"phone_find\",\"words\":\"{}\"}}\n", "x".repeat(length - empty))
    };
    line.write(of(limits::LINE_TO_COMPUTER).as_bytes()).expect("said");
    assert_eq!(line.next("phone_refused")["why"], "wrong", "it was read, and its words are too long");
    let _ = line.write(of(limits::LINE_TO_COMPUTER + 1).as_bytes());
    line.ended();
}

#[test]
fn two_lines_of_one_address_may_wait_and_those_that_say_nothing_are_ended() {
    let home = Home::on();
    let port = home.port();
    // One that does not even begin TLS, and one that stops after it.
    let mut bare = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    let silent = Line::at(port);
    let mut third = Line::at(port);
    third.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
    third.refused("full");
    silent.ended();
    bare.set_read_timeout(Some(LONG)).expect("a limit");
    assert!(matches!(bare.read(&mut [0; 16]), Ok(0) | Err(_)));
    // One that greets and proves nothing.
    let greeted = wait("there is room again", || {
        let mut line = Line::at(port);
        line.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
        (line.read()?["type"] == "phone_challenge").then_some(line)
    });
    greeted.ended();
}

/// From addresses of its own for each: the whole net 127 is the computer itself on Linux.
#[cfg(target_os = "linux")]
#[test]
fn eight_lines_may_wait_at_once_and_a_paired_phone_comes_in_after_them() {
    let home = Home::on();
    let port = home.port();
    let phone = home.paired("Pixel 8", &ALL);
    let from = |last: u8| {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let tcp = runtime.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().expect("a socket");
            socket.bind(SocketAddr::from(([127, 0, 1, last], 0))).expect("bound");
            socket.connect(SocketAddr::from(([127, 0, 0, 1], port))).await.expect("connects")
        });
        let tcp = tcp.into_std().expect("a stream");
        tcp.set_nonblocking(false).expect("blocks");
        tcp
    };
    let waits: Vec<TcpStream> = (0..8).map(|n| from(1 + n / 2)).collect();
    let full = wait("eight wait, and the ninth is told so", || {
        let mut line = Line::open(from(9))?;
        line.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
        let m = line.read()?;
        (m["type"] == "phone_refused").then_some(m)
    });
    assert_eq!(full["why"], "full");
    // They are ended by the computer, whatever they do, and then there is room.
    let come = wait("it comes in", || {
        let mut line = Line::at(port);
        line.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
        let m = line.read()?;
        let nonce = STANDARD.decode(m["nonce"].as_str()?).expect("base64");
        line.nonce = nonce.try_into().expect("32 bytes");
        phone.proves(&mut line);
        Some(line.next("phone_welcome"))
    });
    assert_eq!(come["id"], phone.id());
    drop(waits);
}

#[test]
fn a_right_that_is_taken_back_holds_for_the_next_word() {
    let home = Home::on();
    let port = home.port();
    let phone = home.paired("Pixel 8", &ALL);
    let (mut line, _) = phone.comes(port);
    line.say(&json!({"type": "phone_folders"}));
    assert_eq!(line.next("phone_folders")["folders"], json!([]), "it may ask");
    let mut local = Local::new(&home);
    local.say(json!({"type": "phone_rights", "id": phone.id(), "rights": ["look"]}));
    assert_eq!(local.next("phones")["phones"][0]["rights"], json!(["look"]));
    assert_eq!(line.next("phone_rights")["rights"], json!(["look"]));
    line.say(&json!({"type": "phone_folders"}));
    assert_eq!(line.next("phone_refused")["why"], "rights");
    assert_eq!(home.kept()[0]["rights"], json!(["look"]), "and after a restart");
    // No right at all is not a right that can be given; and no phone but a paired one has any.
    for (id, rights) in [(phone.id(), json!([])), (phone.id(), json!(["root"])), ("0".repeat(32), json!(["look"]))] {
        local.say(json!({"type": "phone_rights", "id": id, "rights": rights}));
        local.next("phone_error");
    }
    assert_eq!(home.kept()[0]["rights"], json!(["look"]));
}

#[test]
fn a_phone_taken_away_is_out_at_once_and_all_of_them_with_the_computers_key() {
    let home = Home::on();
    let port = home.port();
    let (one, two) = (home.paired("Pixel 8", &ALL), home.paired("Tablet", &ALL));
    let (mut line, _) = one.comes(port);
    let (mut other, _) = two.comes(port);
    let said = home.says(&["remove", "Pixel 8"]);
    assert!(said.contains("Pixel 8") && said.contains("Arena"), "{said}");
    assert_eq!(line.next("phone_bye")["why"], "removed");
    assert_eq!(line.read(), None);
    let mut again = Line::greeted(port);
    one.proves(&mut again);
    again.refused("not_paired");
    other.say(&json!({"type": "phone_list"}));
    other.next("phone_list");
    assert!(home.refused(&["remove", "Pixel 8"]).contains("no phone"));

    let before = other.computer;
    // A code of before, and a line that has not signed in yet, hold no more either.
    let mut local = Local::new(&home);
    let code = local.code();
    let mut late = Line::greeted(port);
    home.says(&["remove", "--all"]);
    assert_eq!(other.next("phone_bye")["why"], "removed");
    two.proves(&mut late);
    late.refused("not_paired");
    let mut line = Line::greeted(port);
    assert_ne!(line.computer, before, "the computer has a new key");
    two.proves(&mut line);
    line.refused("not_paired");
    let mut line = Line::greeted(port);
    Phone::new("Late").pairs(&mut line, &code);
    line.refused("code_old");
    assert!(home.kept().is_empty() && home.port() == port);
}

#[test]
fn phones_are_listed_and_taken_away_with_no_process_too() {
    let home = Home::on();
    let (one, two) = (home.paired("Pixel 8", &["look"]), home.paired("Pixel 8", &ALL));
    let key = std::fs::read(home.data().join("phone/key.der")).expect("the key");
    home.says(&["off"]);
    let list: Value = serde_json::from_str(&home.says(&["list", "--json"])).expect("json");
    assert_eq!((list[0]["id"].as_str(), list[1]["id"].as_str()), (Some(&*one.id()), Some(&*two.id())));
    // Two of one name: which one is asked, and nothing is done.
    let said = home.refused(&["remove", "Pixel 8"]);
    assert!(said.contains(&one.id()) && said.contains(&two.id()), "{said}");
    assert_eq!(home.kept().len(), 2);
    home.says(&["remove", &one.id()]);
    assert_eq!(home.kept().len(), 1);
    assert_eq!(std::fs::read(home.data().join("phone/key.der")).expect("the key"), key);
    home.says(&["remove", "--all"]);
    assert!(home.kept().is_empty());
    assert_ne!(std::fs::read(home.data().join("phone/key.der")).expect("the key"), key);
    assert!(home.instance().is_none(), "none was started for it");
}

/// The phones written down, `seen` and `added` so many days ago.
fn long_ago(home: &Home, days: u64) {
    let file = home.data().join("phone/phones.json");
    let mut all: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).expect("a time").as_millis() as u64;
    let then = now - days * 24 * 3600 * 1000;
    for p in all["phones"].as_array_mut().expect("phones") {
        (p["seen"], p["added"]) = (json!(then), json!(then));
    }
    std::fs::write(&file, all.to_string()).expect("written");
}

#[test]
fn a_phone_not_seen_for_thirty_days_is_asked_about_again() {
    let home = Home::on();
    let phone = home.paired("Pixel 8", &ALL);
    home.says(&["off"]);
    long_ago(&home, 29);
    home.says(&["on"]);
    drop(phone.comes(home.port()));
    home.says(&["off"]);
    long_ago(&home, 31);
    home.says(&["on"]);

    // Asked before anybody listened: who comes is told what is open.
    let mut line = Line::greeted(home.port());
    phone.proves(&mut line);
    assert_eq!(line.next("phone_waits")["why"], "long_away");
    let mut local = Local::new(&home);
    let wants = local.next("phone_wants");
    assert!(wants["digits"].is_null() && wants["seen"].is_u64(), "{wants}");
    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": []}));
    line.refused("denied");

    // Its own yes for another phone is not one for it: the number is its own each time.
    let mut line = Line::greeted(home.port());
    phone.proves(&mut line);
    line.next("phone_waits");
    let second = local.next("phone_wants");
    assert_ne!(second["number"], wants["number"]);
    local.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ALL}));
    local.next("phone_error");
    local.say(json!({"type": "phone_allow", "number": second["number"], "rights": ["look"]}));
    assert_eq!(line.next("phone_welcome")["rights"], json!(["look"]));
    drop(line);
    let (_line, _) = phone.comes(home.port());

    // Taken away while it is asked about: it is not let in by a yes after that.
    home.says(&["off"]);
    long_ago(&home, 31);
    home.says(&["on"]);
    let mut local = Local::new(&home);
    let mut line = Line::greeted(home.port());
    phone.proves(&mut line);
    line.next("phone_waits");
    let wants = local.next("phone_wants");
    home.says(&["remove", "Pixel 8"]);
    line.refused("not_paired");
    assert_eq!(local.next("phone_wants_end")["number"], wants["number"]);
}

/// A window that lends its session is told who asks though it never opened its dialog: what waits already, then each as
/// it comes and as it is over, by the numbers the dialog has. What it says there is no answer, and no other lender hears.
#[test]
fn a_window_that_lends_its_session_is_told_who_asks_and_answers_on_the_dialogs_way_alone() {
    let lender = |home: &Home, face: &str| {
        let key = home.instance().expect("it is there")["key"].as_str().expect("key").to_string();
        let port = home.instance().expect("it is there")["port"].as_u64().expect("port");
        let s = TcpStream::connect(("127.0.0.1", port as u16)).expect("connects");
        s.set_read_timeout(Some(LONG)).expect("a limit");
        let mut l = Local(BufReader::new(s));
        l.say(json!({"type": "lend_hello", "lend": 1, "key": key, "version": "x", "pid": 1, "face": face}));
        assert_eq!(l.read().expect("answered")["ok"], true);
        l
    };
    let home = Home::on();
    let phone = home.paired("Pixel 8", &["look"]);
    home.says(&["off"]);
    long_ago(&home, 31);
    home.says(&["on"]);
    let mut line = Line::greeted(home.port());
    phone.proves(&mut line);
    line.next("phone_waits");
    let (mut window, mut editor, mut page) = (lender(&home, "window"), lender(&home, "editor"), lender(&home, "page"));
    let wants = window.read().expect("told at once");
    assert_eq!((&wants["type"], &wants["name"]), (&json!("phone_wants"), &json!("Pixel 8")));
    // Which of the phones it is, and what it may be offered.
    assert_eq!((&wants["id"], &wants["rights"]), (&json!(phone.id()), &json!(["look"])), "{wants}");
    let mut dialog = Local::new(&home);
    assert_eq!(dialog.next("phone_wants"), wants, "the same on both ways");

    // Said on the lender's line it lets nobody in.
    window.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ["look"]}));
    window.say(json!({"type": "lend_want", "session": "s"}));
    assert_eq!(window.read().expect("answered")["type"], "lend_have", "nothing was settled");
    // By the dialog it is let in, with what it had and no more.
    dialog.say(json!({"type": "phone_allow", "number": wants["number"], "rights": ALL}));
    assert_eq!(line.next("phone_welcome")["rights"], json!(["look"]));
    let over = window.read().expect("told");
    assert_eq!(over, json!({"type": "phone_wants_end", "number": wants["number"]}));

    // A new phone, as it comes.
    let (new, code) = (Phone::new("Tablet"), dialog.code());
    let mut line = Line::greeted(home.port());
    new.pairs(&mut line, &code);
    line.next("phone_waits");
    let wants = window.read().expect("told");
    assert_eq!((&wants["name"], &wants["id"]), (&json!("Tablet"), &Value::Null));
    assert_eq!(wants["digits"], dialog.next("phone_wants")["digits"]);
    drop(line);
    assert_eq!(window.read().expect("told")["type"], "phone_wants_end");
    // An editor and a page heard nothing of either.
    for l in [&mut editor, &mut page] {
        l.say(json!({"type": "lend_want", "session": "s"}));
        assert_eq!(l.read().expect("answered")["type"], "lend_have");
    }
}

#[test]
fn while_the_person_is_asked_the_phone_may_say_that_it_is_there_and_nothing_else() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let phone = Phone::new("Pixel 8");
    for which in 0..3 {
        let code = local.code();
        let said = match which {
            0 => json!({"type": "phone_list"}),
            1 => phone.pair_message(&Line::dial(&code), &code),
            _ => json!(["x"]),
        };
        let mut line = Line::dial(&code);
        phone.pairs(&mut line, &code);
        line.next("phone_waits");
        let wants = local.next("phone_wants");
        line.say(&said);
        line.ended();
        // The question goes with it, and the code it came with.
        assert_eq!(local.next("phone_wants_end")["number"], wants["number"]);
        assert_eq!(local.next("phone_code_end")["why"], "used");
    }
    let code = local.code();
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.next("phone_waits");
    let wants = local.next("phone_wants");
    drop(line);
    assert_eq!(local.next("phone_wants_end")["number"], wants["number"], "it went by itself");
    assert_eq!(local.next("phone_code_end")["why"], "used");
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.refused("code_old");
    assert!(home.kept().is_empty());
}

#[test]
fn a_phone_that_falls_silent_while_the_person_is_asked_is_lost_and_the_question_with_it() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let code = local.code();
    let mut line = Line::dial(&code);
    Phone::new("Pixel 8").pairs(&mut line, &code);
    line.next("phone_waits");
    let wants = local.next("phone_wants");
    // The computer goes on saying that it is there: that does not count for the phone. The code alone would
    // live for two minutes, longer than this waits.
    line.ended();
    assert_eq!(local.next("phone_wants_end")["number"], wants["number"]);
}

#[test]
fn phones_switched_off_while_one_asks_are_told_so() {
    let home = Home::on();
    let mut local = Local::new(&home);
    let code = local.code();
    let mut line = Line::dial(&code);
    Phone::new("Pixel 8").pairs(&mut line, &code);
    line.next("phone_waits");
    local.next("phone_wants");
    // No line is up that the end would wait for but this one.
    let off = std::thread::scope(|s| {
        let off = s.spawn(|| home.says(&["off"]));
        line.refused("off");
        off.join().expect("switched off")
    });
    assert!(off.contains("switched off") && home.kept().is_empty());
}

#[test]
fn a_silent_line_is_lost_and_one_that_says_it_is_there_is_not() {
    let home = Home::on();
    let port = home.port();
    let (silent, here) = (home.paired("Silent", &ALL), home.paired("Here", &ALL));
    let mut local = Local::new(&home);
    let (quiet, _) = silent.comes(port);
    let (mut line, _) = here.comes(port);
    let lost = std::thread::spawn(move || {
        let is = |m: &Value, name: &str| {
            m["phones"].as_array().expect("phones").iter().any(|p| p["name"] == name && p["here"] == true)
        };
        local.until("phones", |m| is(m, "Here") && is(m, "Silent"));
        local.until("phones", |m| {
            assert!(is(m, "Here"), "the one that speaks is not lost: {m}");
            !is(m, "Silent")
        });
    });
    // Each `alive` of the computer's is answered with one, for as long as the other takes to be lost.
    while !lost.is_finished() {
        assert_eq!(line.next_any()["type"], "alive");
        line.say(&json!({"type": "alive"}));
    }
    lost.join().expect("seen");
    quiet.ended();
    line.say(&json!({"type": "phone_list"}));
    line.next("phone_list");
}

impl Line {
    fn next_any(&mut self) -> Value {
        self.read().expect("the line stands")
    }
}

#[test]
fn a_phone_has_two_lines_at_most_and_a_new_pairing_ends_the_old_ones() {
    let home = Home::on();
    let port = home.port();
    let phone = home.paired("Pixel 8", &ALL);
    let (first, _) = phone.comes(port);
    let (mut second, _) = phone.comes(port);
    let (mut third, _) = phone.comes(port);
    first.ended();
    for line in [&mut second, &mut third] {
        line.say(&json!({"type": "phone_list"}));
        line.next("phone_list");
    }
    // Its keys are the same, but the person gave other rights this time.
    let _line = home.pair(&phone, &["look"]);
    second.ended();
    third.ended();
    assert_eq!(home.kept().len(), 1);
    assert_eq!(home.kept()[0]["rights"], json!(["look"]));
}

#[test]
fn the_persons_own_programs_need_the_key_and_say_their_own_words_alone() {
    let home = Home::on();
    let mut other = Local::with_key(&home, &"0".repeat(64));
    assert_eq!(other.read(), None, "another key is not answered");
    let mut local = Local::new(&home);
    for (word, of) in [
        (json!({"type": "phone_list"}), "phone_list"),
        (json!({"type": "phone_remove"}), "phone_remove"),
        (json!({"type": "phone_remove", "id": "x"}), "phone_remove"),
        (json!({"type": "phone_allow", "number": 1, "rights": ALL}), "phone_allow"),
        (json!([]), "nothing"),
    ] {
        local.say(word);
        assert_eq!(local.next("phone_error")["of"], of);
    }
    // The present addresses, for a phone that is paired: a code with no secret in it and no end, beside the other one.
    let code = local.code();
    local.say(json!({"type": "phone_code", "again": true, "n": 5}));
    let again = local.next("phone_code");
    assert_eq!((&again["ends"], &again["n"]), (&Value::Null, &json!(5)));
    let text = again["text"].as_str().expect("text");
    let read = Code::read(text).expect("a code");
    assert_eq!((read.secret, read.port, read.computer), (None, code.port, code.computer));
    assert_eq!(home.says(&["add", "--again"]).trim(), text);
    let phone = Phone::new("Pixel 8");
    let mut line = Line::dial(&code);
    phone.pairs(&mut line, &code);
    line.next("phone_waits");
    // With nobody to ask, no code to pair with is made at all.
    assert!(home.refused(&["add"]).contains("terminal"));
}

#[test]
fn a_spoilt_file_is_said_and_neither_written_over_nor_taken_for_an_empty_one() {
    let home = Home::on();
    home.paired("Pixel 8", &ALL);
    home.says(&["off"]);
    let file = home.data().join("phone/phones.json");
    std::fs::write(&file, "{\"phones\": [").expect("written");
    for args in [&["on"][..], &["list"], &["remove", "Pixel 8"]] {
        assert!(home.refused(args).contains("phones.json"), "{args:?}");
    }
    assert_eq!(std::fs::read_to_string(&file).expect("there"), "{\"phones\": [");
    home.says(&["remove", "--all"]);
    assert_eq!(home.kept(), Vec::<Value>::new());
    home.says(&["on"]);
}

/// The program `built` under another name. A process of its own writes it: open for writing in this one, it would be so in
/// whatever another test starts at that moment too, and on Linux a file somebody writes to cannot be run.
fn copied(built: &str, to: &Path) {
    if cfg!(windows) {
        std::fs::copy(built, to).expect("copied");
    } else {
        assert!(Command::new("cp").arg(built).arg(to).status().expect("cp runs").success());
    }
}

#[test]
fn a_newer_program_in_its_place_takes_over_and_the_phones_dial_again() {
    let mut home = Home::new();
    let program = home.dir.path().join(if cfg!(windows) { "own.exe" } else { "own" });
    let built = env!("CARGO_BIN_EXE_code-arena");
    copied(built, &program);
    home.program = program.clone();
    home.says(&["on"]);
    let phone = home.paired("Pixel 8", &ALL);
    let (port, pid) = (home.port(), home.instance().expect("there")["pid"].clone());
    // Put in place as an update does: beside it, then over it. On Windows the one that runs is moved out of the way.
    let newer = home.dir.path().join("newer");
    copied(built, &newer);
    // Windows alone wants it open for writing to give it another time.
    let file = std::fs::File::options().read(true).append(cfg!(windows)).open(&newer).expect("opened");
    file.set_modified(SystemTime::now() + Duration::from_secs(3600)).expect("another time");
    drop(file);
    // Only now: a phone that says nothing for fifteen seconds is let go, and a slow machine copies for longer than that.
    let (mut line, _) = phone.comes(port);
    if cfg!(windows) {
        std::fs::rename(&program, home.dir.path().join("old.exe")).expect("moved away");
    }
    std::fs::rename(&newer, &program).expect("in its place");
    // It looks when it is spoken to, else once a minute. By the program that has run already: a system may look at a new
    // one for a while before its first start.
    home.program = PathBuf::from(built);
    let _ = home.phone(&["status"]);
    assert_eq!(line.next("phone_bye")["why"], "newer");
    assert_eq!(line.read(), None);
    wait("the newer one is there", || home.instance().filter(|i| i["pid"] != pid));
    wait("it listens where it did", || listens(port).then_some(()));
    phone.comes(port);
}

/// The desktop's part of a login is the desktop's: what it runs is run here as it stands in the entry.
#[cfg(target_os = "linux")]
#[test]
fn the_login_starts_it_when_the_setting_wants_that_and_off_takes_the_entry_away() {
    let dir = tempfile::tempdir().expect("home");
    let own = |name: &str| dir.path().join(name);
    let bins = own("bin");
    std::fs::create_dir_all(own("config/code-arena")).expect("config");
    std::fs::create_dir_all(&bins).expect("bin");
    // The two programs side by side, as every package has them.
    for (built, name) in
        [(env!("CARGO_BIN_EXE_code-arena"), "code-arena"), (env!("CARGO_BIN_EXE_code-arena-ide"), "code-arena-ide")]
    {
        copied(built, &bins.join(name));
    }
    let run = |program: &str, args: &[&str]| {
        let mut c = Command::new(program);
        c.args(args).env_remove("CODE_ARENA_HOME").env("HOME", dir.path()).env("XDG_CONFIG_HOME", own("config"));
        c.env("XDG_DATA_HOME", own("data")).env("NO_COLOR", "1").stdin(Stdio::null());
        c.current_dir(dir.path()).output().expect("runs")
    };
    let program = bins.join("code-arena").to_string_lossy().into_owned();
    let phone = |args: &[&str]| run(&program, &[&["phone"], args].concat());
    let settings = own("config/code-arena/settings.json");
    let entry = own("config/autostart/code-arena-phone.desktop");
    let status = || serde_json::from_slice::<Value>(&phone(&["status", "--json"]).stdout).expect("json");

    std::fs::write(&settings, "{\"phone.listen\": [\"127.0.0.1\"], \"phone.atLogin\": false}").expect("settings");
    let on = phone(&["on"]);
    assert!(on.status.success(), "{on:?}");
    assert!(!entry.exists(), "the setting says no");
    phone(&["off"]);
    std::fs::write(&settings, "{\"phone.listen\": [\"127.0.0.1\"]}").expect("settings");
    let on = phone(&["on"]);
    assert!(on.status.success() && String::from_utf8_lossy(&on.stdout).contains("at login  yes"), "{on:?}");
    let text = std::fs::read_to_string(&entry).expect("the entry");
    let line = text.lines().find_map(|l| l.strip_prefix("Exec=")).expect("what it runs").to_string();

    // The computer goes down: nobody says goodbye.
    let pid = status()["process"]["pid"].as_u64().expect("there");
    assert!(Command::new("sh").args(["-c", &format!("kill -9 {pid}")]).status().expect("runs").success());
    wait("it is gone", || status()["process"].is_null().then_some(()));
    let login = std::thread::scope(|s| {
        let run = &run;
        let line = &line;
        s.spawn(move || run("sh", &["-c", &format!("{line} >/dev/null 2>&1 &")])).join().expect("run")
    });
    assert!(login.status.success());
    let there = wait("the login's entry starts it", || Some(status()["process"].clone()).filter(|p| !p.is_null()));
    assert_ne!(there["pid"], json!(pid));
    assert_eq!(status()["atLogin"], true);

    // The program is taken away: nothing listens and nothing is started any more. Put there again, as an update by a
    // package manager does, it is as it was.
    let ours = |args: &[&str]| run(&program, args);
    let gone = ours(&["uninstall"]);
    assert!(gone.status.success() && !entry.exists(), "{gone:?}");
    assert!(String::from_utf8_lossy(&gone.stdout).contains("What answers phones no longer comes"), "{gone:?}");
    assert!(status()["process"].is_null());
    let back = ours(&["install"]);
    assert!(back.status.success() && entry.exists(), "{back:?}");
    assert!(!status()["process"].is_null());
    // Switched off meanwhile, nothing of it is put back.
    ours(&["uninstall"]);
    phone(&["off"]);
    let back = ours(&["install"]);
    assert!(back.status.success() && !entry.exists() && status()["process"].is_null(), "{back:?}");
    phone(&["on"]);
    assert!(entry.exists());

    let off = phone(&["off"]);
    assert!(off.status.success() && !entry.exists(), "{off:?}");
    // An entry that is left over, with phones off by the settings: started once, it goes.
    std::fs::write(&entry, text).expect("written");
    run("sh", &["-c", &line]);
    assert!(!entry.exists() && status()["process"].is_null());
}

/// What a person sees and types.
#[cfg(unix)]
mod terminal {
    use super::*;

    struct Terminal {
        pty: ca_pty::Pty,
        seen: Arc<Mutex<String>>,
    }

    impl Terminal {
        fn new(home: &Home, args: &[&str], columns: u16) -> Terminal {
            let args: Vec<String> = [&["phone"], args].concat().iter().map(|a| a.to_string()).collect();
            let env = [("CODE_ARENA_HOME".to_string(), home.dir.path().to_string_lossy().into_owned())];
            let pty = ca_pty::Pty::spawn(&home.program, &args, home.dir.path(), &env, columns, 60).expect("pty");
            let seen = Arc::new(Mutex::new(String::new()));
            let (mut reader, all) = (pty.reader().expect("reader"), seen.clone());
            std::thread::spawn(move || {
                let (mut piece, mut carry) = ([0; 4096], Vec::new());
                while let Ok(n @ 1..) = reader.read(&mut piece) {
                    let text = ca_pty::utf8_text(&mut carry, &piece[..n]);
                    all.lock().expect("lock").push_str(&text);
                }
            });
            Terminal { pty, seen }
        }

        fn text(&self) -> String {
            self.seen.lock().expect("lock").clone()
        }

        fn shows(&self, what: &str) -> String {
            wait(what, || Some(self.text()).filter(|t| t.contains(what)))
        }

        fn code(&self) -> Code {
            let text = self.shows("two minutes");
            let line = text.lines().find(|l| l.starts_with("CODEARENA1:")).expect("the code's text");
            Code::read(line).expect("a code")
        }

        fn types(&self, text: &str) {
            self.pty.writer().expect("writer").write_all(text.as_bytes()).expect("typed");
        }

        fn ends(&mut self) -> Option<i32> {
            wait("it ends", || self.pty.ended())
        }
    }

    #[test]
    fn the_person_is_asked_with_the_digits_and_lets_the_phone_in_by_a_word() {
        let home = Home::on();
        let mut terminal = Terminal::new(&home, &["add"], 100);
        let code = terminal.code();
        assert!(terminal.text().contains('▀'), "the squares are drawn");
        let phone = Phone::new("Pixel 8");
        let mut line = Line::dial(&code);
        phone.pairs(&mut line, &code);
        let digits = texts::digits(&code.computer, &code.secret.expect("secret"), &phone.who.0, &phone.yes.0);
        terminal.shows(&format!("Does your phone show  {}  ?", texts::spaced(&digits)));
        terminal.types("answer\r");
        line.next("phone_waits");
        assert_eq!(line.next("phone_welcome")["rights"], json!(["look", "answer"]));
        assert_eq!(terminal.ends(), Some(0));
        terminal.shows("Pixel 8 is let in: answer.");
    }

    #[test]
    fn a_phone_that_cannot_be_written_down_is_not_let_in_and_the_person_hears_so() {
        let home = Home::on();
        let mut terminal = Terminal::new(&home, &["add"], 100);
        let code = terminal.code();
        // A folder where the file belongs: nothing can be put there.
        let file = home.data().join("phone/phones.json");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(file.join("in the way")).expect("in the way");
        let mut line = Line::dial(&code);
        Phone::new("Pixel 8").pairs(&mut line, &code);
        terminal.shows("Anything else is no:");
        terminal.types("work\r");
        line.next("phone_waits");
        line.refused("failed");
        assert_eq!(terminal.ends(), Some(1));
        let text = terminal.shows("Pixel 8 was not let in.");
        assert!(!text.contains("is let in"), "{text}");
        std::fs::remove_dir_all(&file).expect("out of the way");
    }

    #[test]
    fn enter_alone_is_a_no_and_a_narrow_terminal_shows_the_text() {
        let home = Home::on();
        let mut terminal = Terminal::new(&home, &["add"], 40);
        let code = terminal_code_folded(&terminal);
        assert!(!terminal.text().contains('▀'));
        let mut line = Line::dial(&code);
        Phone::new("Pixel 8").pairs(&mut line, &code);
        terminal.shows("Anything else is no:");
        terminal.types("\r");
        line.next("phone_waits");
        line.refused("denied");
        assert_eq!(terminal.ends(), Some(1));
        assert!(home.kept().is_empty());
    }

    /// The terminal wraps nothing by itself: the text is one line whatever its width.
    fn terminal_code_folded(terminal: &Terminal) -> Code {
        terminal.shows("terminal of");
        terminal.code()
    }

    #[test]
    fn what_was_typed_for_a_phone_that_went_answers_no_other() {
        let home = Home::on();
        let mut terminal = Terminal::new(&home, &["add"], 100);
        let code = terminal.code();
        let mut line = Line::dial(&code);
        Phone::new("Pixel 8").pairs(&mut line, &code);
        terminal.shows("Anything else is no:");
        drop(line);
        terminal.shows("does not ask any more");
        assert_eq!(terminal.ends(), Some(1));
        // The code went with it.
        let mut line = Line::dial(&code);
        Phone::new("Pixel 8").pairs(&mut line, &code);
        line.refused("code_old");
    }

    #[test]
    fn a_phone_that_was_away_for_long_is_asked_about_where_the_addresses_are_shown() {
        let home = Home::on();
        let phone = home.paired("Pixel 8", &ALL);
        home.says(&["off"]);
        long_ago(&home, 40);
        home.says(&["on"]);
        let mut line = Line::greeted(home.port());
        phone.proves(&mut line);
        line.next("phone_waits");
        let mut terminal = Terminal::new(&home, &["add", "--again"], 100);
        terminal.shows("Pixel 8 asks to be let in again");
        terminal.shows("Anything else is no:");
        terminal.types("work\r");
        assert_eq!(line.next("phone_welcome")["rights"], json!(ALL));
        assert_eq!(terminal.ends(), Some(0));
        let mut terminal = Terminal::new(&home, &["add", "--again"], 100);
        terminal.shows("Enter ends this");
        terminal.types("\r");
        assert_eq!(terminal.ends(), Some(0));
    }
}

// The door with the desk behind it: what a phone reads of the sessions, by who it is.

/// A session of one turn that ended well, written as another program of the person's writes it.
fn session(home: &Home, words: &str, answer: &str) -> String {
    let store = ca_session::Store::open(&home.data().join("sessions.db")).expect("store");
    let id = store.create("/w", "m", "ask").expect("create");
    let asked = store.append(&id, &ca_llm::Message::user(words), true).expect("user");
    let mut says = ca_llm::Message::assistant(answer);
    says.reasoning = Some("HIDDEN-THOUGHT about it".into());
    store.append(&id, &says, false).expect("assistant");
    let mut ended = serde_json::Map::new();
    ended.insert("ended".into(), json!("ok"));
    store.merge_details(&id, asked, &ended).expect("ended");
    id
}

impl Line {
    /// The answer that holds this number; what the computer says by itself meanwhile is passed over.
    fn answer(&mut self, n: u64) -> Value {
        loop {
            let m = self.read().unwrap_or_else(|| panic!("{n}: the line ended"));
            if m["n"] == json!(n) {
                return m;
            }
        }
    }

    /// Everything that still comes until the computer ends the line, but `alive`.
    fn rest(mut self) -> Vec<Value> {
        let mut all = Vec::new();
        while let Some(m) = self.read() {
            if m["type"] != "alive" {
                all.push(m);
            }
        }
        all
    }
}

/// The protocol's examples of what a phone says.
fn said_by_phones() -> Vec<Value> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phone");
    let mut all = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(dir).expect("the examples").map(|f| f.expect("a file").path()).collect();
    // In the same order on every disk: a session is followed before it is left.
    files.sort();
    for path in files {
        if path.extension().is_some_and(|e| e == "jsonl") {
            let text = std::fs::read_to_string(&path).expect("read");
            let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).expect("json"));
            all.extend(lines.filter(|v| v["way"] == "phone>computer").map(|v| v["m"].clone()));
        }
    }
    assert!(all.len() > 40, "{}", all.len());
    all
}

#[test]
fn a_phone_that_may_only_look_reads_and_changes_nothing_whatever_it_says() {
    use ca_phone::wire::names::{self, Right};
    let home = Home::on();
    let port = home.port();
    let id = session(&home, "Look at the basket", "It is fine.");
    let phone = home.paired("Pixel 8", &["look"]);
    let (mut line, welcome) = phone.comes(port);
    assert_eq!((&welcome["rights"], &welcome["can"]), (&json!(["look"]), &json!(CAN)));

    // Every message the protocol has, as its examples say it: each is answered once, and by the right alone.
    let mut wanted = std::collections::HashMap::new();
    for (n, mut m) in said_by_phones().into_iter().enumerate() {
        let what = names::find(Way::PhoneToComputer, m["type"].as_str().expect("type")).expect("known");
        m["n"] = json!(n);
        if m.get("session").is_some() {
            m["session"] = json!(id);
        }
        line.say(&m);
        let want = match what.name {
            _ if what.right == Right::Nobody => "wrong",
            _ if what.right > Right::Look => "rights",
            "alive" => continue,
            // The session's folder is not one the person trusts: it is read, and followed by nobody.
            _ if what.about == names::About::Driver => "nobody's",
            "phone_question" => "gone",
            "phone_leave" => what.name,
            _ => what.name,
        };
        wanted.insert(n as u64, (want, what.name));
    }
    let mut read = String::new();
    while !wanted.is_empty() {
        let a = line.read().expect("the line stays");
        read.push_str(&a.to_string());
        let Some(n) = a["n"].as_u64() else { continue };
        let (want, of) = wanted.remove(&n).unwrap_or_else(|| panic!("answered twice: {a}"));
        if a["type"] == "phone_refused" {
            let read = want == "nobody's" && (a["why"] == "not_followed" || a["why"] == "read_only");
            assert!(read || a["why"] == want, "{want}: {a}");
            assert_eq!(a["of"], json!(of), "{a}");
        } else {
            assert_eq!(a["type"], want, "{a}");
        }
    }
    // It did read; and what is the model's own, or waits to be sent, is not among it.
    assert!(read.contains("Look at the basket") && read.contains("It is fine."), "{read}");
    for hidden in ["HIDDEN-THOUGHT", "reasoning", "\"queue\"", "\"queued\""] {
        assert!(!read.contains(hidden), "{hidden}: {read}");
    }
    // Nothing of the session, of the phones or of the settings is another than before.
    let store = ca_session::Store::open(&home.data().join("sessions.db")).expect("store");
    let summary = store.summary(&id).expect("it is there");
    assert_eq!((summary.messages, summary.turns), (2, 1));
    assert_eq!(home.kept().len(), 1);
    assert_eq!(home.kept()[0]["rights"], json!(["look"]));
    assert_eq!(home.status()["on"], true);
}

#[test]
fn a_phone_taken_away_reads_nothing_more_and_what_it_asked_before_is_not_answered_after() {
    let home = Home::on();
    let port = home.port();
    let id = session(&home, "the parser", "It parses.");
    let (gone, stays) = (home.paired("Pixel 8", &ALL), home.paired("Tablet", &["look"]));
    let (mut line, _) = gone.comes(port);
    let (mut other, _) = stays.comes(port);
    // Both have the list, and are told of its changes from now on.
    for (line, n) in [(&mut line, 1), (&mut other, 2)] {
        line.say(&json!({"type": "phone_list", "n": n}));
        assert_eq!(line.answer(n)["rows"][0]["session"], json!(id));
    }
    // Much is asked at once, and before it can all be answered the phone is taken away.
    let mut much = String::new();
    for n in 100..400 {
        let m = match n % 3 {
            0 => json!({"type": "phone_list", "n": n}),
            1 => json!({"type": "phone_thread", "session": id, "n": n}),
            _ => json!({"type": "phone_find", "words": "parser", "n": n}),
        };
        much.push_str(&format!("{m}\n"));
    }
    line.write(much.as_bytes()).expect("said");
    home.says(&["remove", "Pixel 8"]);
    let rest = line.rest();
    let last = rest.last().expect("it is told why");
    assert_eq!((&last["type"], &last["why"]), (&json!("phone_bye"), &json!("removed")), "{last}");
    assert_eq!(rest.iter().filter(|m| m["type"] == "phone_bye").count(), 1);

    // Something of the list changes: who is still paired is told, and nobody else is there to be.
    let later = session(&home, "the lexer", "It reads.");
    loop {
        let m = other.read().expect("the line stays");
        let told = m["rows"].as_array().is_some_and(|rows| rows.iter().any(|r| r["session"] == json!(later)));
        if m["type"] == "phone_list" && m["part"] == "change" && told {
            break;
        }
    }
    let status = home.status();
    assert_eq!((&status["process"]["phones"], &status["process"]["here"]), (&json!(1), &json!(1)), "{status}");
    // With its key it is nobody now, whatever it says first.
    let mut again = Line::greeted(port);
    gone.proves(&mut again);
    again.say(&json!({"type": "phone_list", "n": 5}));
    again.refused("not_paired");
}

#[test]
fn a_phone_that_asks_without_end_and_reads_nothing_holds_no_other_up_and_is_let_go() {
    let home = Home::on();
    let port = home.port();
    let id = session(&home, &"long words ".repeat(2_000), "It is fine.");
    let (flood, reads) = (home.paired("Pixel 8", &["look"]), home.paired("Tablet", &["look"]));
    let (mut line, _) = flood.comes(port);
    let (mut other, _) = reads.comes(port);
    // It asks, and reads no answer: far more than may wait for one phone.
    let ask = format!("{}\n", json!({"type": "phone_thread", "session": id})).repeat(50);
    for _ in 0..40 {
        // The computer may have ended the line by now.
        if line.write(ask.as_bytes()).is_err() {
            break;
        }
    }
    // Meanwhile the other is answered, each time.
    for n in 0..20 {
        other.say(&json!({"type": "phone_list", "n": n}));
        assert_eq!(other.answer(n)["type"], "phone_list");
    }
    // The one that does not read is let go by the computer itself, with nothing read on its side.
    wait("its line is ended", || (home.status()["process"]["here"] == 1).then_some(()));
    other.say(&json!({"type": "phone_list", "n": 99}));
    assert_eq!(other.answer(99)["type"], "phone_list");
    // What still lies on its way ends; where the reason got through, it is that one.
    let rest = line.rest();
    assert!(rest.iter().all(|m| m["type"] == "phone_thread" || m["type"] == "phone_bye"), "{:?}", rest.last());
    if let Some(bye) = rest.iter().find(|m| m["type"] == "phone_bye") {
        assert_eq!(bye["why"], "full", "{bye}");
    }
}

#[test]
#[ignore = "a measurement, which says numbers and proves nothing"]
fn how_long_a_phone_waits_at_the_door_with_thousands_of_sessions() {
    const SESSIONS: usize = 10_000;
    let home = Home::on();
    let port = home.port();
    let store = ca_session::Store::open(&home.data().join("sessions.db")).expect("store");
    let some = "The lexer gives tokens and the tree is made of them; nothing is read twice. ".repeat(12);
    let mut one = String::new();
    for n in 0..SESSIONS {
        one = store.create(&format!("/w/{}", n % 50), "m", "ask").expect("create");
        store.append(&one, &ca_llm::Message::user(format!("session {n}: look at part{n}")), true).expect("user");
        for _ in 0..3 {
            store.append(&one, &ca_llm::Message::assistant(some.clone()), false).expect("assistant");
        }
    }
    let phone = home.paired("Pixel 8", &["look"]);
    let began = Instant::now();
    let (mut line, _) = phone.comes(port);
    println!("{SESSIONS} sessions, through the door; the median of 15");
    println!("{:<44} {:8.1} ms", "signing in, to the welcome", began.elapsed().as_secs_f64() * 1000.0);
    let mut number = 0;
    let mut took = |line: &mut Line, what: &str, m: Value| {
        let mut times = Vec::new();
        let mut a = Value::Null;
        for _ in 0..15 {
            number += 1;
            let mut m = m.clone();
            m["n"] = json!(number);
            let began = Instant::now();
            line.say(&m);
            a = line.answer(number);
            times.push(began.elapsed().as_secs_f64() * 1000.0);
        }
        let first = times[0];
        times.sort_by(f64::total_cmp);
        println!("{what:<44} {:8.1} ms (the first {first:.1}, the slowest {:.1})", times[7], times[14]);
        a
    };
    let a = took(&mut line, "the list, its first page", json!({"type": "phone_list"}));
    took(&mut line, "the page after it", json!({"type": "phone_list", "after": a["after"]}));
    took(&mut line, "a session's thread", json!({"type": "phone_thread", "session": one}));
    took(&mut line, "search: a word in one session", json!({"type": "phone_find", "words": "part7777"}));
    took(&mut line, "search: a word in 30,000 messages", json!({"type": "phone_find", "words": "tokens"}));
    // The phone has the list and says nothing but that it is there: what the process spends on looking by itself.
    #[cfg(target_os = "linux")]
    {
        let pid = home.status()["process"]["pid"].as_u64().expect("pid");
        let ticks = || {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
            let after = stat.rsplit_once(')').expect("its name").1;
            let fields: Vec<u64> =
                after.split_whitespace().skip(11).take(2).map(|f| f.parse().expect("ticks")).collect();
            fields[0] + fields[1]
        };
        let before = ticks();
        for _ in 0..6 {
            std::thread::sleep(Duration::from_secs(5));
            line.say(&json!({"type": "alive"}));
        }
        println!("{:<44} {:8} ticks of 10 ms in 30 s", "at rest, a phone holding the list", ticks() - before);
        for _ in 0..3 {
            store.append(&one, &ca_llm::Message::user("more"), true).expect("user");
            std::thread::sleep(Duration::from_secs(5));
            line.say(&json!({"type": "alive"}));
        }
        println!("{:<44} {:8} ticks of 10 ms in 45 s", "the same, with 3 changes of the list", ticks() - before);
    }
}
