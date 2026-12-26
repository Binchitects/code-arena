//! The process that answers phones as it runs for a person, with its door: a program lends its session over the line on
//! 127.0.0.1, a paired phone says yes over TLS, and a fault of the desk's ends the process, which is started anew.

use std::io::{ErrorKind, Read};
use std::net::TcpStream;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::code::Code;
use ca_phone::wire::{keys, texts};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

use super::follow::until;
use super::*;

/// A folder of Code Arena's own with phones switched on, answered on 127.0.0.1 alone; and what the environment of its
/// programs holds beside their own.
struct On(tempfile::TempDir, Vec<(String, String)>);

impl Drop for On {
    fn drop(&mut self) {
        let _ = self.phone("off");
    }
}

impl On {
    fn new() -> On {
        On::with(Vec::new())
    }

    fn with(vars: Vec<(String, String)>) -> On {
        let on = On(tempfile::tempdir().expect("home"), vars);
        std::fs::create_dir_all(on.0.path().join("config")).expect("config");
        std::fs::write(on.0.path().join("config/settings.json"), r#"{"phone.listen": ["127.0.0.1"]}"#).expect("set");
        let out = on.phone("on");
        assert!(out.status.success(), "{out:?}");
        on
    }

    fn phone(&self, word: &str) -> std::process::Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.args(["phone", word]).current_dir(self.0.path()).env("CODE_ARENA_HOME", self.0.path());
        c.envs(self.1.iter().map(|(k, v)| (k, v)));
        c.stdin(Stdio::null()).output().expect("runs")
    }

    fn instance(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.0.path().join("data/phone.instance")).ok()?).ok()
    }

    /// A line on 127.0.0.1 that begins with `first` and the process' key; none while nobody answers there.
    fn line(&self, first: Value) -> Option<Local> {
        let there = self.instance()?;
        let s = TcpStream::connect(("127.0.0.1", u16::try_from(there["port"].as_u64()?).ok()?)).ok()?;
        s.set_read_timeout(Some(NEVER)).expect("a limit");
        let mut first = first;
        first["key"] = there["key"].clone();
        let mut local = Local(BufReader::new(s));
        local.say(&first);
        Some(local)
    }

    fn lends(&self) -> Option<Local> {
        let hello = json!({"type": "lend_hello", "lend": 1, "version": "x", "pid": 1, "face": "window"});
        let mut l = self.line(hello)?;
        let ok = l.read()?;
        assert_eq!(ok, json!({"type": "lend_hello", "ok": true, "lend": 1}));
        Some(l)
    }
}

struct Local(BufReader<TcpStream>);

impl Local {
    fn say(&mut self, m: &Value) {
        self.0.get_mut().write_all(format!("{m}\n").as_bytes()).expect("said");
    }

    /// The next line; none once the other side has ended it.
    fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        let n = self.0.read_line(&mut line).unwrap_or_else(|e| {
            assert!(!matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut), "neither a word nor an end came");
            0
        });
        (n > 0).then(|| serde_json::from_str(&line).expect("json"))
    }

    fn next(&mut self, name: &str) -> Value {
        loop {
            let m = self.read().unwrap_or_else(|| panic!("{name}: the line ended"));
            if m["type"] == name {
                return m;
            }
        }
    }
}

fn session(id: &str, title: &str) -> Value {
    json!({"type": "lend_session", "session": id, "folder": "/w", "title": title, "mode": "ask", "state": "waiting"})
}

#[test]
fn a_fault_of_the_desks_ends_the_process_and_it_is_started_anew() {
    let on = On::new();
    let pid = on.instance().expect("there")["pid"].clone();
    std::fs::write(on.0.path().join("data/phone/fault"), "").expect("written");
    let mut lender = on.lends().expect("it is there");
    lender.say(&session("s1", "a fault for a test"));
    assert_eq!(lender.read(), None, "its line ended with the process");
    let mut again = until("another process", || {
        let is = on.instance().filter(|i| i["pid"] != pid)?;
        on.lends().filter(|_| is["port"].is_number())
    });
    // Its desk lives: it hears a program that wants a session.
    again.say(&json!({"type": "lend_want", "session": "s2"}));
    assert_eq!(again.next("lend_have")["free"], true);
    let log = std::fs::read_dir(on.0.path().join("data/logs")).expect("a log").flatten();
    let log: String = log.map(|f| std::fs::read_to_string(f.path()).unwrap_or_default()).collect();
    assert!(log.contains("stopped by a fault"), "{log}");
}

#[test]
fn a_program_of_another_version_of_the_line_is_told_to_be_restarted() {
    let on = On::new();
    let hello = json!({"type": "lend_hello", "lend": 2, "version": "x", "pid": 1, "face": "window"});
    let mut l = on.line(hello).expect("it is there");
    let no = l.next("lend_hello");
    assert!(no["ok"] == false && no["text"].as_str().is_some_and(|t| t.contains("older version")), "{no}");
    assert_eq!(l.read(), None);
}

/// Takes whatever certificate comes: whose it is is looked at by its key after.
#[derive(Debug)]
struct Any;

impl ServerCertVerifier for Any {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 alone".into()))
    }

    fn verify_tls13_signature(
        &self,
        text: &[u8],
        cert: &CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            text,
            cert,
            signed,
            &ca_net::way::crypto().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        ca_net::way::crypto().signature_verification_algorithms.supported_schemes()
    }
}

/// The phone's end of a line through the door.
struct Tls(BufReader<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>);

impl Tls {
    fn dial(port: u16) -> Tls {
        let config = rustls::ClientConfig::builder_with_provider(ca_net::way::crypto())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Any))
            .with_no_client_auth();
        let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connects");
        tcp.set_read_timeout(Some(NEVER)).expect("a limit");
        let name = ServerName::try_from("any.invalid").expect("a name");
        let c = rustls::ClientConnection::new(Arc::new(config), name).expect("a client");
        Tls(BufReader::new(rustls::StreamOwned::new(c, tcp)))
    }

    fn say(&mut self, m: &Value) {
        let out = self.0.get_mut();
        out.write_all(format!("{m}\n").as_bytes()).and_then(|()| out.flush()).expect("said");
    }

    fn next(&mut self, name: &str) -> Value {
        loop {
            let mut line = Vec::new();
            loop {
                let mut one = [0];
                self.0.read_exact(&mut one).unwrap_or_else(|e| panic!("{name}: {e}"));
                if one[0] == b'\n' {
                    break;
                }
                line.push(one[0]);
            }
            let m: Value = serde_json::from_slice(&line).expect("json");
            if m["type"] == name {
                return m;
            }
        }
    }
}

fn key() -> (Vec<u8>, EcdsaKeyPair) {
    let random = SystemRandom::new();
    let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).expect("made");
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random).expect("read");
    (keys::spki_of(pair.public_key().as_ref()).expect("a point"), pair)
}

/// A phone that read the code and was allowed with `rights`: its line, signed in.
struct Paired {
    phone: Tls,
    code: Code,
    nonce: [u8; 32],
    who: (Vec<u8>, EcdsaKeyPair),
    yes: (Vec<u8>, EcdsaKeyPair),
    can: Value,
}

fn signed(k: &EcdsaKeyPair, t: &[u8]) -> String {
    STANDARD.encode(k.sign(&SystemRandom::new(), t).expect("signed").as_ref())
}

fn paired(on: &On, rights: &[&str]) -> Paired {
    let sign = signed;
    let mut person = on.line(json!({"verb": "words"})).expect("it is there");
    person.say(&json!({"type": "phone_code"}));
    let code = person.next("phone_code")["text"].as_str().map(Code::read).expect("text").expect("a code");
    let (who, yes) = (key(), key());
    let mut phone = Tls::dial(code.port);
    phone.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
    let nonce = phone.next("phone_challenge")["nonce"].as_str().map(|n| STANDARD.decode(n).expect("base64"));
    let nonce: [u8; 32] = nonce.expect("a number").try_into().expect("32 bytes");
    let secret = code.secret.expect("a code to pair with");
    let proof = texts::pair(&code.computer, &nonce, &secret, "Pixel 8", &who.0, &yes.0);
    phone.say(&json!({"type": "phone_pair", "secret": STANDARD.encode(secret), "name": "Pixel 8",
        "who": STANDARD.encode(&who.0), "yes": STANDARD.encode(&yes.0), "proof": sign(&who.1, &proof)}));
    let wants = person.next("phone_wants");
    person.say(&json!({"type": "phone_allow", "number": wants["number"], "rights": rights}));
    let can = phone.next("phone_welcome")["can"].clone();
    Paired { phone, code, nonce, who, yes, can }
}

/// From the code on the screen to the yes in the window that asked: every part of the way is the program's own.
#[test]
fn a_paired_phones_yes_reaches_the_window_that_asked_through_the_door() {
    let on = On::new();
    let Paired { mut phone, code, nonce, who, yes, can } = paired(&on, &["look", "answer"]);
    let sign = signed;
    for word in ["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"] {
        assert!(can.as_array().is_some_and(|c| c.contains(&json!(word))), "{word}: {can}");
    }

    let mut window = on.lends().expect("it is there");
    window.say(&session("s1", "The basket"));
    // Until the desk has heard the window, the session is one that is not there.
    until("it is followed", || {
        phone.say(&json!({"type": "phone_follow", "session": "s1"}));
        (phone.next("phone_follow")["write"] == true).then_some(())
    });
    assert_eq!(window.next("lend_follow")["session"], "s1");
    let body = json!({"v": 1, "id": "p1", "session": "s1", "tool": "write_file", "subject": "x.txt"}).to_string();
    let ask = json!({"type": "phone_ask", "id": "p1", "body": body});
    window.say(&json!({"type": "lend", "session": "s1", "m": ask}));
    let asked = phone.next("phone_ask");
    assert_eq!(asked["body"], json!(body), "the string as it was made");
    let answer = |key: &EcdsaKeyPair| {
        let t = texts::yes(&code.computer, &nonce, "s1", "p1", &body);
        json!({"type": "phone_answer", "n": 1, "session": "s1", "id": "p1", "answer": "yes", "sign": sign(key, &t)})
    };
    // The key it signs in with is not the one that says yes.
    phone.say(&answer(&who.1));
    assert_eq!(phone.next("phone_refused")["why"], "wrong");
    phone.say(&answer(&yes.1));
    let told = window.next("lend");
    let of: String = texts::of_body(&body).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!((&told["m"]["yes"], &told["m"]["of"], &told["m"]["by"]), (&json!(true), &json!(of), &json!("Pixel 8")));
    // A right it was not given is not there for anything of the session's.
    phone.say(&json!({"type": "phone_send", "session": "s1", "text": "Go on", "key": "k", "when": "now"}));
    assert_eq!(phone.next("phone_refused")["why"], "rights");
}

/// A schedule's run begun by a paired phone through the door, against a model that never answers: the phone's line, the
/// process that answers phones, and the run's own process.
fn runs_through_the_door(on: &On) -> (Tls, u64, u64) {
    let folder = on.0.path().join("shop");
    std::fs::create_dir_all(&folder).expect("folder");
    let folder = std::fs::canonicalize(folder).expect("real").display().to_string();
    flows::adds_notes_in(on.0.path(), &folder);
    let mut phone = paired(on, &follow::ALL).phone;
    phone.say(&json!({"type": "phone_flow_run", "n": 1, "id": "schedule:notes"}));
    let began = phone.next("phone_flow_run");
    assert!(began["run"].is_string(), "{began}");
    let run = until("its record", || flows::records_in(on.0.path()).pop()?["pid"]["pid"].as_u64());
    let process = on.instance().expect("there")["pid"].as_u64().expect("its process");
    (phone, process, run)
}

/// The run's record says that it does not run any more, and on Linux neither process is there.
fn nothing_runs_on(on: &On, gone: &[u64]) {
    let last = until("its end is recorded", || {
        flows::records_in(on.0.path()).pop().filter(|r| r["outcome"]["state"] != "running")
    });
    assert!(last["ended"].is_number(), "{last}");
    #[cfg(target_os = "linux")]
    for pid in gone {
        until("the process is gone", || (!Path::new(&format!("/proc/{pid}/exe")).exists()).then_some(()));
    }
    let _ = gone;
}

/// The process is asked to end while it has work: the run it began is stopped and recorded, and nothing of it stays.
#[test]
fn phones_switched_off_while_a_run_begun_from_one_works_stop_the_run_and_record_it() {
    let slow = flows::never_answers();
    let on = On::with(flows::vars(&slow));
    let (mut phone, process, run) = runs_through_the_door(&on);
    until("the model is asked", || (!slow.asked().is_empty()).then_some(()));
    let out = on.phone("off");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(phone.next("phone_bye")["why"], "off");
    nothing_runs_on(&on, &[process, run]);
}

/// A fault of the desk's ends the process, and with it the run it began: no run goes on that nobody waits for.
#[test]
fn a_fault_of_the_desks_stops_the_run_a_phone_began_before_the_process_is_started_anew() {
    let slow = flows::never_answers();
    let on = On::with(flows::vars(&slow));
    let (_phone, process, run) = runs_through_the_door(&on);
    until("the model is asked", || (!slow.asked().is_empty()).then_some(()));
    std::fs::write(on.0.path().join("data/phone/fault"), "").expect("written");
    let mut lender = on.lends().expect("it is there");
    lender.say(&session("s1", "a fault for a test"));
    assert_eq!(lender.read(), None, "its line ended with the process");
    nothing_runs_on(&on, &[process, run]);
    until("another process", || on.instance().filter(|i| i["pid"] != json!(process) && i["port"].is_number()));
}
