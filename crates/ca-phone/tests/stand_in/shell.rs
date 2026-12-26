//! A stand-in for the Java shell: the four callbacks written down, a keystore of `ring`'s keys, and the shell's own rule
//! for a yes: signed only for the sheet the person pressed Allow on, and once. `crates/ca-cli/tests/phone_engine.rs` and
//! `examples/phone-bridge.rs` take this file in by its path.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use ca_phone::{Engine, Key, Shell, Zeroizing};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING as P256, EcdsaKeyPair, KeyPair as _};
use serde_json::Value;

/// How long a test waits for something that must come.
pub const WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Seen {
    page: Vec<Value>,
    shell: Vec<Value>,
    /// The sheet the person pressed Allow on, until a yes was signed for it.
    pressed: Option<u64>,
    /// Every signature that was asked for, given or not: the key and the sheet.
    signs: Vec<(Key, u64)>,
}

pub struct StandIn {
    seen: Mutex<Seen>,
    came: Condvar,
    engine: OnceLock<Weak<Engine>>,
    who: EcdsaKeyPair,
    yes: EcdsaKeyPair,
}

fn pkcs8() -> Vec<u8> {
    EcdsaKeyPair::generate_pkcs8(&P256, &SystemRandom::new()).unwrap().as_ref().to_vec()
}

fn read(pkcs8: &[u8]) -> EcdsaKeyPair {
    EcdsaKeyPair::from_pkcs8(&P256, pkcs8, &SystemRandom::new()).unwrap()
}

/// The key kept in `file`, made the first time.
fn kept(file: &Path) -> EcdsaKeyPair {
    if let Ok(bytes) = std::fs::read(file) {
        return read(&bytes);
    }
    let bytes = pkcs8();
    ca_core::durable::write_private(file, &bytes).unwrap();
    read(&bytes)
}

impl StandIn {
    pub fn new() -> Arc<StandIn> {
        StandIn::with(read(&pkcs8()), read(&pkcs8()))
    }

    /// One whose two keys are kept in `folder` (`who.pk8`, `yes.pk8`), so that a phone stays the same one when the
    /// program is started again. They are keys for trying out: a phone's never leave its keystore.
    pub fn kept(folder: &Path) -> Arc<StandIn> {
        StandIn::with(kept(&folder.join("who.pk8")), kept(&folder.join("yes.pk8")))
    }

    fn with(who: EcdsaKeyPair, yes: EcdsaKeyPair) -> Arc<StandIn> {
        Arc::new(StandIn { seen: Mutex::default(), came: Condvar::new(), engine: OnceLock::new(), who, yes })
    }

    /// Whom the answers to `sign` and `wrap` go to.
    pub fn give_to(&self, engine: &Arc<Engine>) {
        let _ = self.engine.set(Arc::downgrade(engine));
    }

    /// The public key, as the phone gives it to the computer.
    pub fn spki(&self, key: Key) -> Vec<u8> {
        let point = self.of(key).public_key().as_ref();
        ca_phone::wire::keys::spki_of(point).unwrap().to_vec()
    }

    /// What the shell says first after `start`: its two public keys (`shell_keys`).
    pub fn say_keys(&self, engine: &Engine) {
        use base64::Engine as _;
        let of = |key| base64::engine::general_purpose::STANDARD.encode(self.spki(key));
        let m = serde_json::json!({"type": "shell_keys", "who": of(Key::Who), "yes": of(Key::Yes)});
        engine.shell(m.to_string().as_bytes(), None);
    }

    /// The app comes to the front, or goes behind.
    pub fn front(&self, engine: &Engine, front: bool) {
        engine.shell(serde_json::json!({"type": "shell_front", "front": front}).to_string().as_bytes(), None);
    }

    fn of(&self, key: Key) -> &EcdsaKeyPair {
        if key == Key::Who { &self.who } else { &self.yes }
    }

    /// The person presses on the open sheet: the shell notes an Allow, then says it to the engine.
    pub fn press(&self, engine: &Engine, sheet: u64, press: &str) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).pressed = (press == "allow").then_some(sheet);
        engine.shell(
            serde_json::json!({"type": "shell_sheet", "sheet": sheet, "press": press}).to_string().as_bytes(),
            None,
        );
    }

    /// The first line for the page that `is` holds for, waited for.
    pub fn page(&self, is: impl Fn(&Value) -> bool) -> Value {
        self.wait(|s| s.page.iter().find(|m| is(m)).cloned())
    }

    /// The first line for the shell that `is` holds for, waited for.
    pub fn shell(&self, is: impl Fn(&Value) -> bool) -> Value {
        self.wait(|s| s.shell.iter().find(|m| is(m)).cloned())
    }

    /// Every line for the page until now.
    pub fn pages(&self) -> Vec<Value> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).page.clone()
    }

    /// Every line for the shell until now.
    pub fn shells(&self) -> Vec<Value> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).shell.clone()
    }

    /// Every signature that was asked for until now.
    pub fn signs(&self) -> Vec<(Key, u64)> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).signs.clone()
    }

    pub fn forget(&self) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.page.clear();
        seen.shell.clear();
    }

    fn wait(&self, find: impl Fn(&Seen) -> Option<Value>) -> Value {
        let until = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(m) = find(&seen) {
                return m;
            }
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "it did not come. For the page: {:?}\nfor the shell: {:?}", seen.page, seen.shell);
            seen = self.came.wait_timeout(seen, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn give(&self, ask: u64, bytes: Option<Vec<u8>>, why: &str) {
        if let Some(e) = self.engine.get().and_then(Weak::upgrade) {
            e.give(ask, bytes.map(Zeroizing::new), why);
        }
    }
}

impl Shell for StandIn {
    fn to_page(&self, lines: &str) {
        assert!(lines.ends_with('\n'));
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.page.extend(lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()));
        self.came.notify_all();
    }

    fn to_shell(&self, line: &str) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.shell.push(serde_json::from_str(line).unwrap());
        self.came.notify_all();
    }

    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).signs.push((key, sheet));
        if key == Key::Yes {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            if sheet == 0 || seen.pressed.take_if(|p| *p == sheet).is_none() {
                drop(seen);
                return self.give(ask, None, "person");
            }
        }
        let signed = self.of(key).sign(&SystemRandom::new(), text).unwrap();
        self.give(ask, Some(signed.as_ref().to_vec()), "");
    }

    /// No secret of anybody's: every byte turned round.
    fn wrap(&self, ask: u64, _open: bool, bytes: &[u8]) {
        self.give(ask, Some(bytes.iter().map(|b| !b).collect()), "");
    }
}
