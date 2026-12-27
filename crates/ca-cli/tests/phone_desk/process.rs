//! The process that answers phones as it runs for a person, with its door: a program lends its session over the line on
//! 127.0.0.1, a paired phone says yes over TLS, and a fault of the desk's ends the process, which is started anew.

use std::io::ErrorKind;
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
        self.words(&[word])
    }

    fn words(&self, words: &[&str]) -> std::process::Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.arg("phone").args(words).current_dir(self.0.path()).env("CODE_ARENA_HOME", self.0.path());
        c.envs(self.1.iter().map(|(k, v)| (k, v)));
        c.stdin(Stdio::null()).output().expect("runs")
    }

    /// What an update on Windows asks of the process `pid`: the exit code.
    fn make_room(&self, pid: u64) -> i32 {
        self.words(&["make-room", &pid.to_string()]).status.code().expect("a code")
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

    fn any(&mut self) -> Value {
        let mut line = Vec::new();
        self.0.read_until(b'\n', &mut line).expect("a line");
        serde_json::from_slice(&line).expect("json")
    }

    fn next(&mut self, name: &str) -> Value {
        loop {
            let m = self.any();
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
    let line = window.next("lend_follow")["to"].clone();
    let state = json!({"type": "state", "mode": "ask", "running": true, "messages": []});
    window.say(&json!({"type": "lend", "session": "s1", "m": state, "to": line}));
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

/// A session of the process' own that two phones follow, by a real driver: the phone that says yes knows its own answer by
/// the number it gave it, on its line and on no other, and each line hears of it once. A follow that another overtook
/// is answered all the same, before that one.
#[test]
fn a_yes_is_known_by_its_number_on_the_line_that_gave_it_and_each_follow_is_answered_in_turn() {
    let model = flows::model(vec![flows::writes("c1", "x.txt"), flows::says_words("Written.")]);
    let on = On::with(flows::vars(&model));
    let folder = on.0.path().join("shop");
    std::fs::create_dir_all(&folder).expect("folder");
    let folder = std::fs::canonicalize(folder).expect("real");
    let trust = json!({"folders": {folder.display().to_string(): true}}).to_string();
    std::fs::write(on.0.path().join("data/trust.json"), trust).expect("trust");
    let Paired { mut phone, code, nonce, yes, .. } = paired(&on, &follow::ALL);
    let mut other = paired(&on, &["look"]).phone;
    phone.say(&json!({"type": "phone_new", "n": 1, "kind": "chat", "folder": folder, "text": "write it", "key": "k1"}));
    let made = phone.next("phone_new");
    let session = made["session"].as_str().unwrap_or_else(|| panic!("{made}")).to_string();
    for n in [2, 3] {
        phone.say(&json!({"type": "phone_follow", "n": n, "session": session}));
    }
    assert_eq!(phone.next("phone_follow")["n"], 2);
    let second = phone.next("phone_follow");
    assert_eq!((&second["n"], &second["write"], &second["error"]), (&json!(3), &json!(true), &Value::Null));
    other.say(&json!({"type": "phone_follow", "n": 1, "session": session}));
    other.next("phone_ask");
    let ask = phone.next("phone_ask");
    let (id, body) = (ask["id"].as_str().expect("its id"), ask["body"].as_str().expect("its string"));
    // A yes the desk does not take names the answer it was for.
    let mut m = json!({"type": "phone_answer", "n": 7, "session": session, "id": id, "answer": "yes", "sign": ""});
    phone.say(&m);
    let no = phone.next("phone_refused");
    assert_eq!((&no["n"], &no["session"], &no["why"]), (&json!(7), &json!(session), &json!("wrong")));
    m["sign"] = json!(signed(&yes.1, &texts::yes(&code.computer, &nonce, &session, id, body)));
    m["n"] = json!(8);
    phone.say(&m);
    let settled = |line: &mut Tls| {
        let mut heard = Vec::new();
        loop {
            let m = line.any();
            match m["type"].as_str() {
                Some("answered") => heard.push(m),
                Some("turn_end") => break heard,
                _ => {}
            }
        }
    };
    let (own, others) = (settled(&mut phone), settled(&mut other));
    assert_eq!((own.len(), others.len()), (1, 1), "{own:?} {others:?}");
    assert_eq!((&own[0]["n"], &own[0]["id"], &own[0]["by"]), (&json!(8), &json!(id), &json!("Pixel 8")));
    assert_eq!((&others[0]["n"], &others[0]["id"]), (&Value::Null, &json!(id)));
    assert_eq!(std::fs::read_to_string(folder.join("x.txt")).expect("written"), "hi\n");
    // Once more it is a yes to nothing, and that names it too.
    m["n"] = json!(9);
    phone.say(&m);
    let no = phone.next("phone_refused");
    assert_eq!((&no["n"], &no["why"]), (&json!(9), &json!("gone")));
}

/// What somebody who holds the phone's line, or a copy of what went over it, may try against a real driver: a yes said
/// again on another line of the same phone, a yes after the right to answer was taken from it, and the good yes twice.
/// Nothing runs but once, by the yes that was signed on its line for the question shown there.
#[test]
fn a_yes_said_again_on_another_line_or_after_the_right_was_taken_runs_nothing() {
    let model = flows::model(vec![flows::writes("c1", "x.txt"), flows::says_words("Written.")]);
    let on = On::with(flows::vars(&model));
    let folder = on.0.path().join("shop");
    std::fs::create_dir_all(&folder).expect("folder");
    let folder = std::fs::canonicalize(folder).expect("real");
    let trust = json!({"folders": {folder.display().to_string(): true}}).to_string();
    std::fs::write(on.0.path().join("data/trust.json"), trust).expect("trust");
    let Paired { mut phone, code, nonce, who, yes, .. } = paired(&on, &follow::ALL);
    phone.say(&json!({"type": "phone_new", "n": 1, "kind": "chat", "folder": folder, "text": "write it", "key": "k1"}));
    let made = phone.next("phone_new");
    let session = made["session"].as_str().unwrap_or_else(|| panic!("{made}")).to_string();
    phone.say(&json!({"type": "phone_follow", "n": 2, "session": session}));
    let ask = phone.next("phone_ask");
    let (id, body) = (ask["id"].as_str().expect("its id"), ask["body"].as_str().expect("its string"));
    let good = signed(&yes.1, &texts::yes(&code.computer, &nonce, &session, id, body));
    let answer =
        |n: u64| json!({"type": "phone_answer", "n": n, "session": session, "id": id, "answer": "yes", "sign": good});
    let written = || folder.join("x.txt").exists();

    // The same phone on a second line, which is shown the same question: the yes of the first line is none there.
    let phone_id = keys::phone_id(&who.0);
    let mut second = Tls::dial(code.port);
    second.say(&json!({"type": "phone_hello", "low": 1, "high": 1, "app": "x"}));
    let other = second.next("phone_challenge")["nonce"].as_str().map(|n| STANDARD.decode(n).expect("base64"));
    let other: [u8; 32] = other.expect("a number").try_into().expect("32 bytes");
    assert_ne!(other, nonce);
    let proof = signed(&who.1, &texts::who(&code.computer, &other, &phone_id));
    second.say(&json!({"type": "phone_proof", "id": phone_id, "sign": proof}));
    second.next("phone_welcome");
    second.say(&json!({"type": "phone_follow", "n": 1, "session": session}));
    let again = second.next("phone_ask");
    assert_eq!((&again["id"], &again["body"]), (&ask["id"], &ask["body"]));
    second.say(&answer(5));
    let no = second.next("phone_refused");
    assert_eq!((&no["n"], &no["why"]), (&json!(5), &json!("wrong")), "{no}");
    // Nor for a question of another name, or with another string under its name.
    let mut other_id = answer(6);
    other_id["id"] = json!("turn:999");
    second.say(&other_id);
    assert_ne!(second.next("phone_refused")["why"], "rights");
    assert!(!written());

    // The person takes the right to answer away: the good yes on its own line is refused, and gives nothing later.
    let mut person = on.line(json!({"verb": "words"})).expect("it is there");
    person.say(&json!({"type": "phone_rights", "id": phone_id, "rights": ["look"]}));
    assert_eq!(phone.next("phone_rights")["rights"], json!(["look"]));
    phone.say(&answer(7));
    let no = phone.next("phone_refused");
    assert_eq!((&no["n"], &no["why"]), (&json!(7), &json!("rights")), "{no}");
    assert!(!written());
    person.say(&json!({"type": "phone_rights", "id": phone_id, "rights": follow::ALL}));
    assert_eq!(phone.next("phone_rights")["rights"], json!(follow::ALL));
    assert!(!written(), "what was refused is not kept for the day the right is back");

    // The good yes, twice in one breath: the call runs once, and the second is a yes to nothing.
    phone.say(&answer(8));
    phone.say(&answer(9));
    let mut heard = Vec::new();
    loop {
        let m = phone.any();
        match m["type"].as_str() {
            Some("answered" | "phone_refused") => heard.push(m),
            Some("turn_end") => break,
            _ => {}
        }
    }
    let taken: Vec<&Value> = heard.iter().filter(|m| m["type"] == "answered").collect();
    let not: Vec<&Value> = heard.iter().filter(|m| m["type"] == "phone_refused").collect();
    assert_eq!((taken.len(), not.len()), (1, 1), "{heard:?}");
    assert_eq!((&taken[0]["n"], &not[0]["n"], &not[0]["why"]), (&json!(8), &json!(9), &json!("gone")), "{heard:?}");
    assert_eq!(std::fs::read_to_string(folder.join("x.txt")).expect("written"), "hi\n");
    assert_eq!(model.asked().len(), 2, "one call, one answer after it");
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

fn pid_of(on: &On) -> u64 {
    on.instance().and_then(|i| i["pid"].as_u64()).expect("its process")
}

/// The way of an update on Windows: the process with nothing at work goes at once and tells its phones that a newer one
/// comes, and one word brings it back; not when phones were switched off meanwhile.
#[test]
fn the_process_makes_room_for_an_update_and_comes_back_unless_phones_were_switched_off() {
    let on = On::new();
    let first = pid_of(&on);
    let mut phone = paired(&on, &["look"]).phone;
    // Said to one that is there, the word to come back changes nothing.
    assert!(on.phone("come-back").status.success());
    assert_eq!(pid_of(&on), first);

    assert_eq!(on.make_room(first), 0);
    assert_eq!(phone.next("phone_bye")["why"], "newer");
    until("its file is gone", || on.instance().is_none().then_some(()));
    #[cfg(target_os = "linux")]
    until("the process is gone", || (!Path::new(&format!("/proc/{first}/exe")).exists()).then_some(()));
    assert_eq!(on.make_room(first), 1, "there is none");

    assert!(on.phone("come-back").status.success());
    // Its number may be the first one's again: Windows gives them out anew.
    assert!(on.lends().is_some(), "it answers");
    assert_eq!(on.make_room(pid_of(&on)), 0);
    assert!(on.phone("off").status.success());
    let out = on.phone("come-back");
    assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
    assert!(on.instance().is_none(), "switched off, they stay off");
}

/// The number in the file may be another program's by now, or the caller may have an older one: nothing is said to
/// anybody then, and nobody ends.
#[test]
fn a_number_that_is_another_programs_by_now_is_asked_nothing() {
    let on = On::new();
    let mine = u64::from(std::process::id());
    let there = pid_of(&on);
    assert_eq!(on.make_room(mine), 1, "not the one the file names");
    assert_eq!(pid_of(&on), there);

    // One that was cut off left its file: its number is this test's now, and at its port is a program with another key.
    let kept = on.instance().expect("there");
    assert_eq!(on.make_room(there), 0);
    until("its file is gone", || on.instance().is_none().then_some(()));
    let other = std::net::TcpListener::bind("127.0.0.1:0").expect("listens");
    let mut stale = kept;
    stale["pid"] = json!(mine);
    stale["port"] = json!(other.local_addr().expect("an address").port());
    std::fs::write(on.0.path().join("data/phone.instance"), stale.to_string()).expect("written");
    let answers = std::thread::spawn(move || drop(other.accept()));
    assert_eq!(on.make_room(mine), 1);
    answers.join().expect("it was asked and hung up");
}

/// With a phone's work going on it stays, and is not told to go either: it is there still when the work is over.
#[test]
fn a_phones_work_is_not_cut_for_an_update_and_the_process_does_not_go_after_it() {
    let slow = flows::never_answers();
    let on = On::with(flows::vars(&slow));
    let (mut phone, process, run) = runs_through_the_door(&on);
    until("the model is asked", || (!slow.asked().is_empty()).then_some(()));
    assert_eq!(on.make_room(process), 3);
    assert_eq!(flows::records_in(on.0.path()).pop().expect("a record")["outcome"]["state"], "running");
    phone.say(&json!({"type": "phone_flow_stop", "n": 2, "id": "schedule:notes"}));
    assert!(phone.next("phone_flow_stop")["said"].is_string());
    nothing_runs_on(&on, &[run]);
    // Longer than it takes to look whether what it waited for is over.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(pid_of(&on), process);
    assert!(on.lends().is_some(), "it answers");
    assert_eq!(on.make_room(process), 0, "now it goes");
}
