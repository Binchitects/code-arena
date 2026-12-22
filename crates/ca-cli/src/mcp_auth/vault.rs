//! Where the sign-ins are kept: the system's keyring, through the program that reaches it. Nothing of them is ever
//! written anywhere else.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ca_tools::vm::login::Keyring;
use ca_tools::vm::run::exec;

/// The service the servers' secrets are kept under, and the attribute that tells one from another.
const SERVICE: &str = "code-arena-mcp";
const ATTRIBUTE: &str = "server";

/// How long the keyring may take to answer, and to be unlocked when something is kept.
const READ_TIME: Duration = Duration::from_secs(10);
const WRITE_TIME: Duration = Duration::from_secs(60);

/// One place of short secrets, each under a key.
#[async_trait::async_trait]
pub trait Vault: Send + Sync {
    /// Its name as the person knows it ("the keyring").
    fn name(&self) -> &str;
    /// The most characters one entry takes.
    fn most(&self) -> usize;
    async fn read(&self, key: &str) -> Option<String>;
    /// Keeps an entry; whether it is kept is told by reading it back.
    async fn write(&self, key: &str, label: &str, value: &str);
    async fn remove(&self, key: &str);
}

#[async_trait::async_trait]
impl Vault for Keyring {
    fn name(&self) -> &str {
        Keyring::name(*self)
    }

    fn most(&self) -> usize {
        match self {
            Keyring::Secret => usize::MAX,
            // A command `security` reads is a line of 4096 characters at most.
            Keyring::Keychain => 3000,
            // A credential's secret is 2560 bytes at most, two for each character.
            Keyring::Vault => 1200,
        }
    }

    async fn read(&self, key: &str) -> Option<String> {
        let r = exec(&self.lookup_in(SERVICE, ATTRIBUTE, key), READ_TIME).await;
        let text = r.out.trim();
        (r.ok() && !text.is_empty()).then(|| text.to_string())
    }

    // What the programs say of a failure is not passed on: PowerShell's words repeat the line it was given.
    async fn write(&self, key: &str, label: &str, value: &str) {
        let _ = exec(&self.store_in(SERVICE, ATTRIBUTE, key, label, value), WRITE_TIME).await;
    }

    async fn remove(&self, key: &str) {
        let _ = exec(&self.remove_in(SERVICE, ATTRIBUTE, key), READ_TIME).await;
    }
}

/// The keys of the parts that an entry (`parts:COUNT:NAME`) names, when it is one of a text kept in parts.
fn parts(key: &str, head: &str) -> Vec<String> {
    let mut words = head.split(':');
    let (Some("parts"), Some(count), Some(name)) = (words.next(), words.next(), words.next()) else { return vec![] };
    let count = count.parse().unwrap_or(0_usize).min(64);
    (0..count).map(|i| format!("{key}.{name}.{i}")).collect()
}

/// The text kept under `key`: written in one entry, or in parts where an entry takes less than it.
pub async fn get(v: &dyn Vault, key: &str) -> Option<String> {
    // Another Code Arena may replace the parts between the reading of the first entry and theirs: read once more.
    for _ in 0..2 {
        let head = v.read(key).await?;
        if let Some(text) = head.strip_prefix("whole:") {
            return decoded(text);
        }
        let mut text = String::new();
        let mut all = true;
        for p in parts(key, &head) {
            match v.read(&p).await {
                Some(t) => text.push_str(&t),
                None => all = false,
            }
        }
        if all && let Some(t) = decoded(&text) {
            return Some(t);
        }
    }
    None
}

fn decoded(text: &str) -> Option<String> {
    let bytes = URL_SAFE_NO_PAD.decode(text).ok().filter(|b| !b.is_empty())?;
    String::from_utf8(bytes).ok()
}

/// Keeps a text under `key`, read back to know that it was kept. The parts are written before the entry that names
/// them, so that what was there stays whole until then.
pub async fn set(v: &dyn Vault, key: &str, label: &str, text: &str) -> bool {
    let before = v.read(key).await.map(|h| parts(key, &h)).unwrap_or_default();
    let mut head = String::new();
    // Letters every keyring's program passes through as they are, whatever its code page and quoting.
    let coded = URL_SAFE_NO_PAD.encode(text);
    if "whole:".len() + coded.len() <= v.most() {
        v.write(key, label, &format!("whole:{coded}")).await;
    } else {
        let all: Vec<&[u8]> = coded.as_bytes().chunks(v.most()).collect();
        head = format!("parts:{}:{}", all.len(), super::random(6));
        for (p, part) in parts(key, &head).iter().zip(&all) {
            v.write(p, label, &String::from_utf8_lossy(part)).await;
        }
        v.write(key, label, &head).await;
    }
    let kept = get(v, key).await.as_deref() == Some(text);
    if kept {
        for p in before {
            v.remove(&p).await;
        }
    } else if !head.is_empty() {
        // Said not to be kept, so nothing of it stays: neither its parts nor an entry that names them.
        if v.read(key).await.as_deref() == Some(head.as_str()) {
            v.remove(key).await;
        }
        for p in parts(key, &head) {
            v.remove(&p).await;
        }
    }
    kept
}

/// Takes away what is kept under `key`; true when nothing is left of it.
pub async fn forget(v: &dyn Vault, key: &str) -> bool {
    let head = v.read(key).await.unwrap_or_default();
    v.remove(key).await;
    for p in parts(key, &head) {
        v.remove(&p).await;
    }
    v.read(key).await.is_none()
}
