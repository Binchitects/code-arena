//! Signing in to Arena and out again, with the engine from outside as the app has it: the shell's lines go in, the
//! stand-in Arena is what answers. Its name resolves nowhere: it is reached by its IP address.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ca_phone::words::arena as words;
use ca_phone::{Engine, Key, Shell, Zeroizing};
use serde_json::{Value, json};

#[path = "stand_in/arena.rs"]
mod stand_in;
use stand_in::{Arena, CODE, PASSWORD, USER};
#[path = "stand_in/shell.rs"]
mod shell;
use shell::StandIn;

/// The stand-in shell, and every line it was told as it came.
struct Hears {
    shell: Arc<StandIn>,
    all: Mutex<String>,
    /// What the keystore is asked for and does not do yet; none: it does all at once.
    waits: Mutex<Option<Vec<Wrap>>>,
}

type Wrap = (u64, bool, Vec<u8>);

impl Hears {
    fn note(&self, line: &str) {
        self.all.lock().unwrap_or_else(PoisonError::into_inner).push_str(line);
    }

    /// The keystore takes its time from now on.
    fn slow(&self) {
        *self.waits.lock().unwrap() = Some(Vec::new());
    }

    /// It was asked for something meanwhile, waited for; it does that, and all else at once again.
    fn quick(&self) {
        let until = Instant::now() + shell::WAIT;
        while self.waits.lock().unwrap().as_ref().is_some_and(Vec::is_empty) {
            assert!(Instant::now() < until, "the keystore was not asked");
            std::thread::sleep(Duration::from_millis(5));
        }
        for (ask, open, bytes) in self.waits.lock().unwrap().take().unwrap() {
            self.shell.wrap(ask, open, &bytes);
        }
    }
}

impl Shell for Hears {
    fn to_page(&self, lines: &str) {
        self.note(lines);
        self.shell.to_page(lines);
    }
    fn to_shell(&self, line: &str) {
        self.note(line);
        self.shell.to_shell(line);
    }
    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        self.shell.sign(ask, key, sheet, text);
    }
    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]) {
        if let Some(waits) = self.waits.lock().unwrap().as_mut() {
            return waits.push((ask, open, bytes.to_vec()));
        }
        self.shell.wrap(ask, open, bytes);
    }
}

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    hears: Arc<Hears>,
}

/// A phone that has the certificate folders `certs`; without one it trusts nobody.
fn phone(folder: &Path, certs: &[&Path]) -> Phone {
    let setup = json!({"folder": folder, "certs": certs, "name": "Pixel 8", "app": "2.13.0", "android": "16"});
    let shell = StandIn::new();
    let hears = Arc::new(Hears { shell: shell.clone(), all: Mutex::default(), waits: Mutex::default() });
    let engine = Arc::new(Engine::start(setup.to_string().as_bytes(), hears.clone()).unwrap());
    shell.give_to(&engine);
    shell.say_keys(&engine);
    Phone { engine, shell, hears }
}

impl Phone {
    /// A line of the shell's. What it was told before is forgotten: what comes next is what this brings.
    fn say(&self, m: Value, secret: Option<&str>) {
        self.shell.forget();
        self.engine.shell(m.to_string().as_bytes(), secret.map(|s| Zeroizing::new(s.as_bytes().to_vec())));
    }

    fn password(&self, arena: &Arena, password: &str) {
        let m =
            json!({"type": "shell_signin", "url": arena.url(), "address": arena.at.ip(), "user": USER, "budget": 7.5});
        self.say(m, Some(password));
    }

    fn key(&self, arena: &Arena, key: &str) {
        self.say(json!({"type": "shell_key", "url": arena.url(), "address": arena.at.ip()}), Some(key));
    }

    fn code(&self, code: &str) {
        self.say(json!({"type": "shell_signin_code"}), Some(code));
    }

    fn trust(&self, sha256: &str, trust: bool) {
        self.say(json!({"type": "shell_ca", "sha256": sha256, "trust": trust}), None);
    }

    fn sign_out(&self) {
        self.say(json!({"type": "shell_forget", "what": "arena"}), None);
    }

    /// The person left the screen of the sign-in; what it was told until then is forgotten.
    fn leaves(&self) {
        self.say(json!({"type": "shell_signin_end"}), None);
        // Said in one queue with the shell's lines: this is answered after it.
        self.engine.page(br#"{"type": "page_open", "what": "about"}"#);
        self.shell.shell(|m| m["type"] == "show_screen");
    }

    /// Nothing of a sign-in was told since the person left.
    fn is_quiet(&self) {
        let told = self.shell.shells();
        assert!(!told.iter().any(|m| m["type"] == "show_signin" || m["type"] == "show_ca"), "{told:?}");
    }

    /// Where the signing-in is, waited for until it is not at work any more: its state and its sentence.
    fn stands(&self) -> (String, Option<String>) {
        let m = self.shell.shell(|m| m["type"] == "show_signin" && m["state"] != "working");
        (m["state"].as_str().unwrap().to_string(), m["text"].as_str().map(str::to_string))
    }

    fn done(&self) {
        assert_eq!(self.stands(), ("done".into(), None));
    }

    fn says(&self, state: &str, text: &str) {
        assert_eq!(self.stands(), (state.into(), Some(text.into())));
    }

    fn ca(&self) -> Value {
        self.shell.shell(|m| m["type"] == "show_ca")
    }
}

/// An Arena whose CA the phone's own folder has, as Android's folder holds its certificates: hashed names, ending `.0`.
fn known() -> (tempfile::TempDir, tempfile::TempDir, Arena) {
    let certs = tempfile::tempdir().unwrap();
    std::fs::write(certs.path().join("5ed36f99.0"), stand_in::pem("ca.pem")).unwrap();
    std::fs::write(certs.path().join("0a1b2c3d.0"), "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n")
        .unwrap();
    (tempfile::tempdir().unwrap(), certs, Arena::new())
}

fn names(arena: &Arena) -> Vec<(String, bool)> {
    arena.world().keys.iter().map(|k| (k.name.clone(), k.revoked)).collect()
}

fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let files = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path());
    files
        .map(|f| {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = match std::fs::read(&f) {
                // The database's own numbers of pages, which hold no text: Windows lets nobody read them while it is open.
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(33) && name.ends_with("-shm") => Vec::new(),
                read => read.unwrap_or_else(|e| panic!("{name}: {e}")),
            };
            (name, bytes)
        })
        .collect()
}

fn holds(bytes: &[u8], what: &str) -> bool {
    bytes.windows(what.len()).any(|w| w == what.as_bytes())
}

// ---- with a password ----

#[test]
fn a_password_and_a_code_make_a_key_for_this_phone_with_its_limits() {
    let (dir, certs, arena) = known();
    arena.world().second_factor = true;
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, PASSWORD);
    p.says("code", words::CODE);
    p.code("000000");
    p.says("code", words::WRONG_CODE);
    p.code(CODE);
    // With no sentence: the gateway, the other name, was reached the same way with the key.
    p.done();
    let first = arena.world().keys[0].clone();
    let mark = first.name.strip_prefix("Code Arena on Pixel 8 ").unwrap().strip_suffix(" (phone)").unwrap();
    assert!(mark.len() == 4 && mark.bytes().all(|b| b.is_ascii_hexdigit()), "{}", first.name);
    assert_eq!((first.kind, first.requests_per_minute, first.monthly_budget), ("own", Some(20), Some(7.5)));
    let of_the_gateway = arena.asked("GET /v1/models");
    assert!(of_the_gateway.host.starts_with("gateway.arena.invalid"), "{}", of_the_gateway.host);
    assert_eq!(of_the_gateway.auth, Some(format!("Bearer {}", first.key)));
    assert_eq!(arena.count("POST /api/auth/logout"), 1, "the web's session is not left behind");

    // Signed in once more it is the same name, and the key of before is taken back.
    p.password(&arena, PASSWORD);
    p.says("code", words::CODE);
    p.code(CODE);
    p.done();
    assert_eq!(names(&arena), [(first.name.clone(), true), (first.name.clone(), false)]);

    // Another phone of the same name has a key of its own, and takes nobody's back.
    let other = tempfile::tempdir().unwrap();
    let q = phone(other.path(), &[certs.path()]);
    q.password(&arena, PASSWORD);
    q.says("code", words::CODE);
    q.code(CODE);
    q.done();
    let all = names(&arena);
    assert_ne!(all[2].0, first.name);
    assert_eq!(all.iter().map(|k| k.1).collect::<Vec<_>>(), [true, false, false]);

    // No password, no code and no key is in a line or a file.
    let key = arena.world().keys[1].key.clone();
    let told = p.hears.all.lock().unwrap().clone();
    for not in [PASSWORD, CODE, first.key.as_str(), key.as_str()] {
        assert!(!holds(told.as_bytes(), not), "{told}");
        for (name, bytes) in files(dir.path()) {
            assert!(!holds(&bytes, not), "{name}");
        }
    }
}

#[test]
fn a_sign_in_that_arena_refuses_leaves_no_key_and_no_file() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, "another");
    p.says("failed", words::WRONG_PASSWORD);
    let refusals = [
        (423, "locked", words::LOCKED_OUT),
        (403, "disabled", words::DISABLED),
        (429, "banned", words::BANNED),
        (503, "unavailable", words::DIRECTORY_AWAY),
    ];
    for (status, code, says) in refusals {
        arena.instead("POST /api/auth/login", 1, status, &[], &json!({"status": code, "error": "in its own words"}));
        p.password(&arena, PASSWORD);
        p.says("failed", says);
    }
    let too_many = json!({"status": "too_many_keys", "error": "in its own words"});
    arena.instead("POST /api/account/keys/own", 1, 409, &[], &too_many);
    p.password(&arena, PASSWORD);
    p.says("failed", words::TOO_MANY_KEYS);
    p.code(CODE);
    p.says("failed", words::NOBODY_SIGNS_IN);
    assert!(arena.world().keys.is_empty());
    assert!(files(dir.path()).iter().all(|(name, _)| name.starts_with("kept.db")), "{:?}", files(dir.path()));
}

#[test]
fn a_sign_in_that_waits_makes_no_key_once_another_began() {
    let (dir, certs, arena) = known();
    arena.world().second_factor = true;
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, PASSWORD);
    p.says("code", words::CODE);
    arena.world().second_factor = false;
    p.password(&arena, PASSWORD);
    p.done();
    assert_eq!(arena.count("POST /login/2fa"), 0);
    assert_eq!(arena.world().keys.len(), 1);
}

/// The screen of a sign-in is left where it waits for the person, at the code or at a certificate: nothing of it is kept
/// or sent, nothing is told of it, and what comes for it later belongs to nothing.
#[test]
fn a_sign_in_whose_screen_was_left_is_given_up() {
    let (dir, certs, arena) = known();
    arena.world().second_factor = true;
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, PASSWORD);
    p.says("code", words::CODE);
    p.leaves();
    p.is_quiet();
    p.code(CODE);
    p.says("failed", words::NOBODY_SIGNS_IN);
    assert_eq!((arena.count("POST /login/2fa"), arena.world().keys.len()), (0, 0));

    let other = tempfile::tempdir().unwrap();
    let q = phone(other.path(), &[]);
    let of_no_ca = Arena::with("other-ca-arena", &["other-ca"], 0);
    q.password(&of_no_ca, PASSWORD);
    let sha256 = q.ca()["sha256"].as_str().unwrap().to_string();
    q.leaves();
    q.trust(&sha256, true);
    q.leaves();
    q.is_quiet();
    assert_eq!(of_no_ca.world().bytes, 0);
    for dir in [&dir, &other] {
        assert!(files(dir.path()).iter().all(|(name, _)| name.starts_with("kept.db")), "{:?}", files(dir.path()));
    }
    // Begun again it goes through as ever.
    arena.world().second_factor = false;
    p.password(&arena, PASSWORD);
    p.done();
}

/// Left while Arena makes the key: nobody would know of it, so it is taken back there, and the phone keeps nothing.
#[test]
fn a_key_made_for_a_sign_in_that_was_left_is_taken_back() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.hears.slow();
    p.password(&arena, PASSWORD);
    // The key is there, and the keystore is about to close it.
    arena.wait("the key", |w| (!w.keys.is_empty()).then_some(()));
    p.leaves();
    p.hears.quick();
    arena.wait("the key taken back", |w| w.keys[0].revoked.then_some(()));
    p.leaves();
    p.is_quiet();
    assert!(!dir.path().join("arena.wrapped").exists() && !dir.path().join("arena-ca.pem").exists());
    p.engine.page(br#"{"type": "page_open", "what": "settings"}"#);
    assert_eq!(p.shell.shell(|m| m["type"] == "show_settings").get("arena"), None);
}

/// Left once the key was written down: the phone is signed in, and stays it, though the gateway has not said a word yet.
/// The screen is not brought back for it.
#[test]
fn a_sign_in_that_went_through_stays_when_its_screen_is_left() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    arena.silent("GET /v1/models", false);
    p.password(&arena, PASSWORD);
    arena.asked("GET /v1/models");
    p.leaves();
    // Told when all of it is over, the wait for the gateway too.
    let settings = p.shell.shell(|m| m["type"] == "show_settings");
    assert_eq!(settings["arena"]["user"], USER, "{settings}");
    p.is_quiet();
    p.leaves();
    assert!(dir.path().join("arena.wrapped").exists() && !arena.world().keys[0].revoked);
    p.sign_out();
    p.says("ready", words::SIGNED_OUT);
}

/// Signed out while the key of a sign-in is on its way: neither stays, whichever is written down last.
#[test]
fn a_sign_out_during_a_sign_in_leaves_no_key() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.hears.slow();
    p.password(&arena, PASSWORD);
    arena.wait("the key", |w| (!w.keys.is_empty()).then_some(()));
    p.hears.quick();
    p.sign_out();
    p.shell.shell(|m| m["type"] == "show_forgotten" && m["what"] == "arena");
    arena.wait("the key taken back", |w| w.keys[0].revoked.then_some(()));
    assert!(!dir.path().join("arena.wrapped").exists());
}

#[test]
fn a_redirect_is_not_followed_and_only_a_name_on_https_is_asked() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    let elsewhere = format!("{}/elsewhere", arena.url());
    arena.instead("POST /api/auth/login", 1, 302, &[("location", elsewhere.as_str())], &Value::Null);
    p.password(&arena, PASSWORD);
    p.says("failed", words::SENDS_ON);
    assert_eq!(arena.world().asked.len(), 1);
    let port = arena.at.port();
    for (url, says) in [
        (format!("http://arena.invalid:{port}"), words::PLAIN),
        (format!("https://127.0.0.1:{port}"), words::NO_NAME),
        ("https://".into(), words::NO_ADDRESS),
    ] {
        p.say(json!({"type": "shell_signin", "url": url, "user": USER}), Some(PASSWORD));
        p.says("failed", says);
    }
    let m = json!({"type": "shell_signin", "url": arena.url(), "address": "my computer", "user": USER});
    p.say(m, Some(PASSWORD));
    p.says("failed", words::BAD_NETWORK_ADDRESS);
    // Without its address the name leads nowhere, and nobody else is asked.
    p.say(json!({"type": "shell_signin", "url": arena.url(), "user": USER}), Some(PASSWORD));
    assert_eq!(p.stands().0, "failed");
    assert_eq!(arena.world().asked.len(), 1);
}

// ---- with a key made there ----

#[test]
fn a_pasted_key_is_tried_before_it_is_kept() {
    let (dir, certs, arena) = known();
    arena.give_key("own", "sk-of-the-person");
    let p = phone(dir.path(), &[certs.path()]);
    p.key(&arena, "two words");
    p.says("failed", words::NO_KEY);
    p.key(&arena, "sk-that-nobody-has");
    p.says("failed", words::KEY_UNKNOWN);
    assert!(!dir.path().join("arena.wrapped").exists());
    p.key(&arena, "sk-of-the-person\n");
    p.says("done", words::SET_A_LIMIT);
    // The same one pasted again is not taken back, which it would be as "the one before".
    p.key(&arena, "sk-of-the-person");
    p.says("done", words::SET_A_LIMIT);
    assert_eq!(arena.count("POST /sign-out"), 0);
    assert!(!arena.world().keys[0].revoked);
    p.sign_out();
    p.says("ready", words::SIGNED_OUT);
    assert!(arena.world().keys[0].revoked);
}

// ---- signing out ----

#[test]
fn signed_out_the_key_is_taken_back_and_off_the_phone() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, PASSWORD);
    p.done();
    assert!(dir.path().join("arena.wrapped").exists());
    let forgotten = |p: &Phone| p.shell.shell(|m| m["type"] == "show_forgotten")["what"].clone();
    p.sign_out();
    p.says("ready", words::SIGNED_OUT);
    assert_eq!(forgotten(&p), "arena");
    assert!(arena.world().keys[0].revoked);
    assert!(!dir.path().join("arena.wrapped").exists() && !dir.path().join("arena-ca.pem").exists());
    // With nobody signed in there is nothing to do, and that is done.
    p.sign_out();
    assert_eq!(forgotten(&p), "arena");

    // Arena is away: the key goes off the phone all the same, and the person is told its name there.
    p.password(&arena, PASSWORD);
    p.done();
    let name = arena.world().keys[1].name.clone();
    arena.drop_line("POST /sign-out", 100);
    p.sign_out();
    p.says("ready", &words::not_revoked(Some(&name)));
    assert!(!dir.path().join("arena.wrapped").exists());
    assert!(!arena.world().keys[1].revoked);

    // The person's main key is not a program's to take back.
    arena.give_key("main", "sk-the-main-one");
    p.key(&arena, "sk-the-main-one");
    p.says("done", words::SET_A_LIMIT);
    arena.well();
    p.sign_out();
    p.says("ready", words::NOT_OWN);
    assert!(!arena.world().keys[2].revoked && !dir.path().join("arena.wrapped").exists());
}

// ---- certificates ----

#[test]
fn an_unknown_ca_is_shown_and_nothing_is_sent_before_the_person_trusts_it() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("other-ca-arena", &["other-ca"], 0);
    let sha256 = hex(&stand_in::ca_der("other-ca"));
    let p = phone(dir.path(), &[]);
    let nothing_came = || {
        let w = arena.world();
        assert_eq!((w.asked.len(), w.bytes), (0, 0));
    };
    p.password(&arena, PASSWORD);
    let shown = p.ca();
    assert_eq!((&shown["sha256"], &shown["text"]), (&json!(sha256), &json!(words::UNKNOWN_CA)));
    assert_eq!(shown["name"], "Code Arena tests: a CA nobody trusts");
    nothing_came();
    // A yes to another number is no yes to this one.
    p.trust(&hex(&stand_in::ca_der("ca")), true);
    p.trust(&sha256, false);
    p.says("failed", words::NOT_TRUSTED);
    nothing_came();
    // A pasted key is as little sent.
    arena.give_key("own", "sk-of-the-person");
    p.key(&arena, "sk-of-the-person");
    p.ca();
    nothing_came();
    p.trust(&sha256.to_uppercase(), true);
    p.says("done", words::SET_A_LIMIT);
    let kept = std::fs::read(dir.path().join("arena-ca.pem")).unwrap();
    assert_eq!(kept.trim_ascii(), stand_in::pem("other-ca.pem").trim_ascii());
    // Kept, it is not asked about again, by the next engine neither.
    drop(p);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    p.done();

    // Somebody else answers there now: that is a CA nobody knows again, and nothing is sent to it.
    let port = arena.at.port();
    drop(arena);
    let other = Arena::with("arena", &["ca"], port);
    p.password(&other, PASSWORD);
    assert_eq!(p.ca()["sha256"], hex(&stand_in::ca_der("ca")));
    assert_eq!(other.world().bytes, 0);
}

#[test]
fn a_certificate_that_no_yes_could_make_right_is_only_said() {
    let dir = tempfile::tempdir().unwrap();
    // The right CA, and another name in the certificate; with the CA known to the phone, and with it not.
    let certs = tempfile::tempdir().unwrap();
    std::fs::write(certs.path().join("5ed36f99.0"), stand_in::pem("ca.pem")).unwrap();
    let arena = Arena::with("other-name", &["ca"], 0);
    for certs in [vec![certs.path()], Vec::new()] {
        let p = phone(dir.path(), &certs);
        p.password(&arena, PASSWORD);
        p.says("failed", words::OTHER_NAME);
        assert_eq!(arena.world().bytes, 0);
    }
    // A server that does not show its CA: nobody could hold its number against anything.
    let arena = Arena::with("other-ca-arena", &[], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    p.says("failed", words::NO_CA_SHOWN);
    assert_eq!(arena.world().bytes, 0);
}

/// What the shell does with a file or a pasted text: its bytes beside the line, and the engine's word on them.
impl Phone {
    fn gives(&self, arena: &Arena, bytes: &[u8]) -> Value {
        self.shell.forget();
        let m = json!({"type": "shell_cert", "url": arena.url()});
        self.engine.shell(m.to_string().as_bytes(), Some(Zeroizing::new(bytes.to_vec())));
        self.shell.shell(|m| m["type"] == "show_cert")
    }

    /// Given, looked at, and said yes to: its number.
    fn trusts(&self, arena: &Arena, name: &str) -> String {
        let shown = self.gives(arena, &stand_in::pem(&format!("{name}.pem")));
        assert_eq!(shown["state"], "look", "{shown}");
        let sha256 = shown["sha256"].as_str().unwrap().to_string();
        assert_eq!(sha256, hex(&stand_in::ca_der(name)));
        self.say(json!({"type": "shell_cert_use", "sha256": sha256, "use": "yes"}), None);
        sha256
    }

    fn password_with(&self, arena: &Arena, cert: &str) {
        let m =
            json!({"type": "shell_signin", "url": arena.url(), "address": arena.at.ip(), "cert": cert, "user": USER});
        self.say(m, Some(PASSWORD));
    }

    fn connection(&self, m: &Value) -> (String, String) {
        let mut m = m.clone();
        m["type"] = json!("shell_connection");
        self.say(m, None);
        let m = self.shell.shell(|m| m["type"] == "show_connection");
        (m["state"].as_str().unwrap().into(), m["text"].as_str().unwrap().into())
    }

    fn settings(&self) -> Value {
        self.shell.forget();
        self.engine.page(br#"{"type": "page_open", "what": "settings"}"#);
        self.shell.shell(|m| m["type"] == "show_settings")
    }
}

const NAMES: [&str; 2] = ["arena.invalid", "gateway.arena.invalid"];

/// An Arena at home whose name resolves nowhere: its IP address and its certificate are given, a CA of its own, a
/// self-signed one that is no CA, and one as openssl makes it. Both names are reached with it, and the next engine
/// knows it still.
#[test]
fn an_arena_with_a_certificate_of_its_own_is_signed_in_to_by_name_and_number() {
    for (serves, after, given, counts) in
        [("arena", &[][..], "ca", "ca"), ("own", &[], "own", "own"), ("own-default", &[], "own-default", "own")]
    {
        let dir = tempfile::tempdir().unwrap();
        let arena = Arena::with(serves, after, 0);
        let p = phone(dir.path(), &[]);
        let sha256 = p.trusts(&arena, given);
        p.password_with(&arena, &sha256);
        p.done();
        let gateway = arena.asked("GET /v1/models");
        assert!(gateway.host.starts_with("gateway.arena.invalid"), "{given}: {}", gateway.host);
        drop(p);
        let p = phone(dir.path(), &[]);
        let cert = p.settings()["arena"].clone();
        assert_eq!((&cert["cert"]["sha256"], &cert["cert"]["kind"]), (&json!(sha256), &json!(counts)), "{cert}");
        assert_eq!((&cert["address"], &cert["from"]), (&json!("127.0.0.1"), &Value::Null));
        // Asked for no second time, as nothing is said of it.
        p.password(&arena, PASSWORD);
        p.done();
        p.sign_out();
        p.says("ready", words::SIGNED_OUT);
        assert!(!dir.path().join("arena-ca.pem").exists());
    }
}

/// A CA that has a server's name in it too vouches for Arena's certificate as any other does: trusted once, the sign-in
/// goes through, and it is not asked about for ever.
#[test]
fn an_unknown_ca_with_a_name_of_its_own_is_trusted_as_a_ca() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("named-ca-arena", &["named-ca"], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    let shown = p.ca();
    assert_eq!((&shown["text"], &shown["kind"]), (&json!(words::UNKNOWN_CA), &Value::Null));
    assert_eq!(shown["sha256"], hex(&stand_in::ca_der("named-ca")));
    p.trust(shown["sha256"].as_str().unwrap(), true);
    p.done();
    assert_eq!(p.settings()["arena"]["cert"]["kind"], "ca");
}

/// A certificate as openssl makes it when it is told a name alone: it is marked as a CA and has no name of a server in
/// it. That is said where it is looked at, and when it answers: never that another one answers.
#[test]
fn a_certificate_with_no_name_of_a_server_in_it_is_said_to_be_that() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own-bare", &[], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    p.says("failed", words::NO_SERVER_NAME);
    let shown = p.gives(&arena, &stand_in::pem("own-bare.pem"));
    assert_eq!((&shown["state"], &shown["kind"], &shown["names"]), (&json!("look"), &json!("ca"), &json!([])));
    assert_eq!(shown["text"], words::names_no_server(NAMES[0], NAMES[1]));
    // Used all the same.
    let sha256 = p.trusts(&arena, "own-bare");
    p.password_with(&arena, &sha256);
    p.says("failed", words::NO_SERVER_NAME);
    assert_eq!(arena.world().bytes, 0);
}

/// Opened from the shell's own settings, the form begins with what is known, as it does when the page opens it.
#[test]
fn the_form_opened_from_the_settings_says_what_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own", &[], 0);
    let p = phone(dir.path(), &[]);
    let form = || {
        p.shell.forget();
        p.say(json!({"type": "shell_signin_form"}), None);
        p.shell.shell(|m| m["type"] == "show_signin")
    };
    assert_eq!(form(), json!({"type": "show_signin", "state": "ready"}));
    let own = p.trusts(&arena, "own");
    p.password_with(&arena, &own);
    p.done();
    let m = form();
    assert_eq!((&m["state"], &m["url"], &m["cert"]["sha256"]), (&json!("ready"), &json!(arena.url()), &json!(own)));
}

/// The wrong one, one that is over, one that is for one of the names alone: said in words, and not a byte of the
/// person's goes there.
#[test]
fn a_certificate_that_is_not_the_right_one_is_said_and_nothing_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let p = phone(dir.path(), &[]);
    let arena = Arena::with("own", &[], 0);
    let [name, gateway] = NAMES;
    for wrong in ["own-other", "ca"] {
        let sha256 = p.trusts(&arena, wrong);
        p.password_with(&arena, &sha256);
        p.says("failed", &words::another_answers(name));
    }
    // One a yes was not said to is not used, and one nobody gave is asked for again.
    let sha256 = p.gives(&arena, &stand_in::pem("own.pem"))["sha256"].as_str().unwrap().to_string();
    p.password_with(&arena, &sha256);
    p.says("failed", words::ADD_IT_AGAIN);
    p.say(json!({"type": "shell_cert_use", "sha256": sha256, "use": "no"}), None);
    p.password_with(&arena, &sha256);
    p.says("failed", words::ADD_IT_AGAIN);
    // Chosen, and then the screen was left.
    p.trusts(&arena, "own");
    p.leaves();
    p.password_with(&arena, &sha256);
    p.says("failed", words::ADD_IT_AGAIN);
    assert_eq!(arena.world().bytes, 0);

    // One that is over is not even taken when it is given, and nothing is shown to say yes to when it answers.
    let over = p.gives(&arena, &stand_in::pem("own-expired.pem"));
    assert_eq!((&over["state"], &over["text"]), (&json!("not_valid"), &json!(words::NOT_VALID_TODAY)));
    p.say(json!({"type": "shell_cert_use", "sha256": over["sha256"], "use": "yes"}), None);
    p.password_with(&arena, over["sha256"].as_str().unwrap());
    p.says("failed", words::ADD_IT_AGAIN);
    let arena = Arena::with("own-expired", &[], 0);
    p.password(&arena, PASSWORD);
    p.says("failed", words::EXPIRED);
    assert_eq!(arena.world().bytes, 0);

    // For one of the two names: that is said when it is read. All the same it can be used, and only the answers fail.
    let arena = Arena::with("own-one-name", &[], 0);
    let shown = p.gives(&arena, &stand_in::pem("own-one-name.pem"));
    assert_eq!((&shown["names"], &shown["text"]), (&json!([name]), &json!(words::not_for_answers(gateway))));
    let sha256 = p.trusts(&arena, "own-one-name");
    p.password_with(&arena, &sha256);
    p.says("done", words::NO_GATEWAY);
}

/// A private key in the file: refused in words, nothing of it told or written anywhere.
#[test]
fn a_private_key_in_the_file_is_refused_and_never_kept() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own", &[], 0);
    let p = phone(dir.path(), &[]);
    let mut both = stand_in::pem("own.pem");
    both.extend(stand_in::pem("own.key"));
    for bytes in [stand_in::pem("own.key"), both] {
        let m = p.gives(&arena, &bytes);
        assert_eq!(m, json!({"type": "show_cert", "state": "refused", "text": words::HOLDS_A_KEY}));
    }
    let key = String::from_utf8(stand_in::pem("own.key")).unwrap();
    let line = key.lines().nth(1).unwrap();
    assert!(!p.hears.all.lock().unwrap().contains(line));
    for (name, bytes) in files(dir.path()) {
        assert!(!holds(&bytes, line), "{name}");
    }
    let m = p.gives(&arena, b"hello");
    assert_eq!(m["text"], words::NO_CERTIFICATE);
}

/// With nothing given, a certificate that signed itself is shown with its own number, and counts as exactly that one.
#[test]
fn a_self_signed_certificate_that_answers_is_shown_and_trusted_as_itself() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own-default", &[], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    let shown = p.ca();
    let sha256 = hex(&stand_in::ca_der("own-default"));
    assert_eq!(
        (&shown["sha256"], &shown["kind"], &shown["text"]),
        (&json!(sha256), &json!("own"), &json!(words::UNKNOWN_OWN))
    );
    assert_eq!(arena.world().bytes, 0);
    p.trust(&sha256, true);
    p.done();
    assert_eq!(p.settings()["arena"]["cert"]["kind"], "own");
    // Another one with the same names and the same mark as a CA is asked about anew.
    let port = arena.at.port();
    drop(arena);
    let other = Arena::with("own-other", &[], port);
    p.password(&other, PASSWORD);
    assert_eq!(p.ca()["sha256"], hex(&stand_in::ca_der("own-other")));
    assert_eq!(other.world().bytes, 0);
}

/// In the settings, signed in: tried before it is kept; what does not work stays unkept, but for
/// the person's own word.
#[test]
fn the_connection_is_changed_while_signed_in_once_it_was_tried() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own", &[], 0);
    let p = phone(dir.path(), &[]);
    assert_eq!(p.connection(&json!({"cert": "keep"})), ("failed".into(), words::NOT_SIGNED_IN.into()));
    let own = p.trusts(&arena, "own");
    p.password_with(&arena, &own);
    p.done();
    let file = || std::fs::read(dir.path().join("arena.wrapped")).unwrap();
    let before = file();
    let [name, _] = NAMES;
    let address = Some(arena.at.ip());
    let right = ("ok".into(), words::answers_at(name, address));
    assert_eq!(p.connection(&json!({"address": arena.at.ip(), "cert": "keep"})), right);
    assert_eq!(file(), before, "nothing was changed");

    let failed = |text: String| ("failed".to_string(), text);
    assert_eq!(p.connection(&json!({"cert": "none"})), failed(words::nobody_knows_it(name)));
    let other = p.trusts(&arena, "own-other");
    assert_eq!(p.connection(&json!({"cert": other})), failed(words::another_answers(name)));
    let nobody = words::silent_at(name, "127.0.0.9".parse().ok(), arena.at.port());
    assert_eq!(p.connection(&json!({"address": "127.0.0.9", "cert": "keep"})), failed(nobody));
    assert_eq!(p.connection(&json!({"address": "", "cert": "keep"})), failed(words::name_leads_nowhere(name)));
    assert_eq!(p.connection(&json!({"address": "home", "cert": "keep"})), failed(words::BAD_NETWORK_ADDRESS.into()));
    assert_eq!(p.connection(&json!({"cert": "theirs"})), failed(words::computer_silent(None)));
    assert_eq!(file(), before);

    // Kept all the same, which was said of the one that failed; then the right one once more.
    let kept = p.connection(&json!({"cert": other, "anyway": true}));
    assert_eq!(kept, ("ok".into(), words::KEPT_UNTRIED.into()));
    assert_eq!(p.settings()["arena"]["cert"]["sha256"], other);
    let own = p.trusts(&arena, "own");
    assert_eq!(p.connection(&json!({"cert": own})), right);
    assert_eq!(p.connection(&json!({"cert": "none", "anyway": true})).0, "ok");
    assert_eq!(p.settings()["arena"].get("cert"), None);
    assert!(!dir.path().join("arena-ca.pem").exists());
}

/// Killed between the two files of a change: the certificate that is there is not the one that was meant, and counts
/// for nothing.
#[test]
fn a_certificate_that_does_not_belong_to_the_sign_in_counts_for_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own", &[], 0);
    let p = phone(dir.path(), &[]);
    let own = p.trusts(&arena, "own");
    p.password_with(&arena, &own);
    p.done();
    drop(p);
    std::fs::write(dir.path().join("arena-ca.pem"), stand_in::pem("own-default.pem")).unwrap();
    let p = phone(dir.path(), &[]);
    assert_eq!(p.settings()["arena"].get("cert"), None);
    p.password(&arena, PASSWORD);
    assert_eq!(p.ca()["sha256"], json!(own));
}

/// Killed between the two files of a sign-in that has a certificate, where one without was: the certificate that lies
/// there was given for another sign-in, maybe for another Arena, and counts for nothing. A file as the version before
/// wrote it, which had no number in it, still has its certificate.
#[test]
fn a_certificate_that_lies_beside_a_sign_in_without_one_counts_for_nothing() {
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&arena, PASSWORD);
    p.done();
    assert_eq!(p.settings()["arena"].get("cert"), None);
    assert!(!dir.path().join("arena-ca.pem").exists());
    drop(p);
    std::fs::write(dir.path().join("arena-ca.pem"), stand_in::pem("other-ca.pem")).unwrap();
    let p = phone(dir.path(), &[certs.path()]);
    assert_eq!(p.settings()["arena"].get("cert"), None, "a certificate nobody gave for this sign-in counts");
    drop(p);

    rewritten(dir.path(), |written| written["v"] = json!(1));
    let p = phone(dir.path(), &[certs.path()]);
    assert_eq!(p.settings()["arena"]["cert"]["sha256"], hex(&stand_in::ca_der("other-ca")));
}

/// The file of the sign-in, changed as another version or another program would have written it.
fn rewritten(folder: &Path, change: impl FnOnce(&mut Value)) {
    let file = folder.join("arena.wrapped");
    let mut written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    change(&mut written);
    std::fs::write(&file, written.to_string()).unwrap();
}

/// A sign-in as 2.13.0 kept it for an Arena that signed its certificate itself: that one lies where a CA belongs, and
/// is none. It counts as the server's own from now on, so that the sign-in goes on and its key vouches for nothing.
#[test]
fn a_servers_own_certificate_that_was_kept_as_a_ca_counts_as_itself() {
    let (dir, certs, good) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&good, PASSWORD);
    p.done();
    drop(p);
    let arena = Arena::with("own", &[], 0);
    std::fs::write(dir.path().join("arena-ca.pem"), stand_in::pem("own.pem")).unwrap();
    let gateway = arena.url().replace("arena", "gateway.arena");
    rewritten(dir.path(), |w| (w["v"], w["url"], w["gateway"]) = (json!(1), json!(arena.url()), json!(gateway)));
    let p = phone(dir.path(), &[]);
    let cert = p.settings()["arena"]["cert"].clone();
    assert_eq!((&cert["kind"], &cert["sha256"]), (&json!("own"), &json!(hex(&stand_in::ca_der("own")))), "{cert}");
    let right = ("ok".into(), words::answers_at(NAMES[0], Some(arena.at.ip())));
    assert_eq!(p.connection(&json!({"address": arena.at.ip(), "cert": "keep"})), right);
    drop(p);

    // An address in the file that shows one name and asks another is nobody's sign-in.
    rewritten(dir.path(), |w| w["url"] = json!(arena.url().replace("://", "://arena.invalid:x@elsewhere.")));
    let p = phone(dir.path(), &[]);
    assert!(p.settings()["arena"].is_null());
}

/// A certificate that is taken away counts for nothing from then on: the next thing that is asked is asked with
/// clients that do not know it, and Arena hears nothing.
#[test]
fn a_certificate_that_was_taken_away_lets_nothing_more_through() {
    for given in ["ca", "own"] {
        let dir = tempfile::tempdir().unwrap();
        let arena = if given == "ca" { Arena::with("arena", &[], 0) } else { Arena::with("own", &[], 0) };
        let p = phone(dir.path(), &[]);
        let sha256 = p.trusts(&arena, given);
        p.password_with(&arena, &sha256);
        p.done();
        p.engine.page(br#"{"type": "page_ready"}"#);
        p.engine.page(br#"{"type": "arena_models", "n": 1}"#);
        p.shell.page(|m| m["type"] == "arena_models" && m["n"] == 1 && m["error"].is_null());
        assert_eq!(p.connection(&json!({"cert": "none", "anyway": true})).0, "ok");
        let (asked, lines) = {
            let w = arena.world();
            (w.asked.len(), w.lines)
        };
        for n in 2..5 {
            p.engine.page(json!({"type": "arena_models", "n": n}).to_string().as_bytes());
            p.shell.page(move |m| ["arena_models", "app_note"].contains(&m["type"].as_str().unwrap()) && m["n"] == n);
        }
        let w = arena.world();
        assert_eq!((w.asked.len(), w.lines), (asked, lines), "{given}: {:?}", w.asked.last().map(|a| &a.path));
    }
}

/// Two were looked at, and the yes names the first: it is no yes to the one that is looked at now, and none to the
/// first, which is not looked at any more. Neither counts, and nothing is sent.
#[test]
fn a_yes_counts_for_the_certificate_that_is_looked_at_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("own", &[], 0);
    let p = phone(dir.path(), &[]);
    let number = |name: &str| {
        let shown = p.gives(&arena, &stand_in::pem(&format!("{name}.pem")));
        assert_eq!(shown["state"], "look", "{shown}");
        shown["sha256"].as_str().unwrap().to_string()
    };
    let (first, second) = (number("own"), number("own-other"));
    p.say(json!({"type": "shell_cert_use", "sha256": first, "use": "yes"}), None);
    for cert in [&first, &second] {
        p.password_with(&arena, cert);
        p.says("failed", words::ADD_IT_AGAIN);
    }
    // A yes to the one that is looked at is none to the other, though that one is the server's.
    p.say(json!({"type": "shell_cert_use", "sha256": second, "use": "yes"}), None);
    p.password_with(&arena, &first);
    p.says("failed", words::ADD_IT_AGAIN);
    let w = arena.world();
    assert_eq!((w.lines, w.bytes, w.asked.len()), (0, 0, 0));
    assert!(!dir.path().join("arena-ca.pem").exists() && !dir.path().join("arena.wrapped").exists());
}

/// Arena's own certificate, shown behind one that its key made: it is no CA, and is not offered as one.
#[test]
fn a_certificate_that_is_no_ca_is_not_offered_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("by-arena", &["arena"], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    p.says("failed", words::NO_CA_SHOWN);
    assert_eq!(arena.world().bytes, 0);
}

/// A CA whose time is over is not offered, and one that was given before its time was over does not count after it.
#[test]
fn a_ca_whose_time_is_over_is_not_offered_and_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let arena = Arena::with("old-ca-arena", &["old-ca"], 0);
    let p = phone(dir.path(), &[]);
    p.password(&arena, PASSWORD);
    p.says("failed", words::EXPIRED);
    assert_eq!(arena.world().bytes, 0);
    assert_eq!(p.gives(&arena, &stand_in::pem("old-ca.pem"))["state"], "not_valid");
    drop(p);

    // Signed in while it was good, as the version before wrote it down.
    let (dir, certs, good) = known();
    let p = phone(dir.path(), &[certs.path()]);
    p.password(&good, PASSWORD);
    p.done();
    drop(p);
    std::fs::write(dir.path().join("arena-ca.pem"), stand_in::pem("old-ca.pem")).unwrap();
    let gateway = arena.url().replace("arena", "gateway.arena");
    rewritten(dir.path(), |w| (w["v"], w["url"], w["gateway"]) = (json!(1), json!(arena.url()), json!(gateway)));
    let p = phone(dir.path(), &[]);
    let said = p.connection(&json!({"address": arena.at.ip(), "cert": "keep"}));
    assert_eq!(said, ("failed".into(), words::EXPIRED.into()));
    assert_eq!(arena.world().bytes, 0);
}

#[test]
fn a_phone_whose_certificates_cannot_be_read_says_so() {
    let (empty, missing) = (tempfile::tempdir().unwrap(), Path::new("/there/is/no/such/folder"));
    for certs in [vec![empty.path()], vec![missing], vec![missing, empty.path()]] {
        let dir = tempfile::tempdir().unwrap();
        let p = phone(dir.path(), &certs);
        p.says("ready", words::NO_CERTIFICATES);
    }
    // One of two is enough, and a spoilt one beside a good one harms nobody.
    let (dir, certs, arena) = known();
    let p = phone(dir.path(), &[missing, certs.path()]);
    p.password(&arena, PASSWORD);
    p.done();
}

fn hex(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}
