//! Signing in to an MCP server (OAuth 2.1 with PKCE, by the MCP authorization specification of 2026-07-28): the
//! person signs in once, when they ask to (`code-arena mcp login NAME`, `/mcp login NAME`), never by themselves
//! opening a browser. What it gives is kept in the system's keyring, under a digest of the server's whole address,
//! so that a changed address never meets the old token; with no keyring it lasts as long as the session.
//!
//! A session asks [`Auth`] for the token of each request. It is renewed a little before it ends, or once when the
//! server refuses it: one renewing at a time in this process (the calls wait for it) and across processes (a lock in
//! the data folder, the keyring read again under it), as an authorization server may take a refresh token once only.
//!
//! The data folder holds no secret of it: a mark for each server signed in to (so that the keyring is asked nothing
//! for one never signed in to, and a session running sees a sign-in made elsewhere), and the lock.

mod back;
pub mod command;
mod discover;
mod flow;
#[cfg(test)]
mod tests;
mod vault;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ca_core::Secret;
use ca_mcp::{Challenge, Refusal, SignIn};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

use flow::{Asked, Client, Given, Tokens};
use vault::Vault;

/// How long before its end a token is renewed, at most: a fifth of a short one's time.
const EARLY: u64 = 60;

/// How long another Code Arena's renewing is waited for.
const LOCK_WAIT: Duration = Duration::from_secs(40);

/// How long after the keyring gave nothing it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(60);

/// `n` random bytes in letters fit for an address.
fn random(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    // The system's generator does not fail on any system Code Arena runs on; without it nothing may go on.
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).expect("the system's random numbers");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Seconds since 1970.
fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// A server's `oauth` in `mcpServers`.
#[derive(Clone, Default)]
pub struct Options {
    pub client_id: Option<String>,
    pub client_secret: Option<Secret>,
    pub scopes: Option<String>,
    /// The one authorization server the client is of: it is made known to no other.
    pub issuer: Option<String>,
    /// One of these that names a variable that is not set: no sign-in is made without it, as the client would be
    /// another, or made known to another authorization server.
    pub unset: Option<&'static str>,
}

impl Options {
    /// Read from the server's settings, `${NAME}` taken by `expand`; none when `oauth` is false.
    pub fn of(v: &Value, expand: &mut dyn FnMut(&str) -> Option<String>) -> Option<Options> {
        let o = &v["oauth"];
        if o.as_bool() == Some(false) {
            return None;
        }
        let mut unset = None;
        let mut text = |k: &'static str| {
            let given = o[k].as_str().filter(|s| !s.trim().is_empty())?;
            let text = expand(given).filter(|s| !s.trim().is_empty());
            if text.is_none() {
                unset = Some(k);
            }
            text
        };
        let (client_id, client_secret) = (text("clientId"), text("clientSecret").map(Secret::new));
        let issuer = text("issuer");
        let scopes = match &o["scopes"] {
            Value::Array(a) => Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
            Value::String(s) => Some(s.clone()),
            _ => None,
        };
        Some(Options { client_id, client_secret, scopes, issuer, unset })
    }
}

/// A sign-in as it is kept: its tokens, and what renewing them needs. It has no `Debug`, as most of it is secret.
#[derive(Clone, Serialize, Deserialize)]
struct Record {
    /// The server's whole address: tokens kept for another are never read as this one's.
    server: String,
    /// Where the server stood when it named the addresses below, which they are held to again.
    #[serde(default)]
    near: Option<std::net::IpAddr>,
    issuer: String,
    resource: String,
    /// The token endpoint.
    token: String,
    #[serde(default)]
    revoke: Option<String>,
    client_id: String,
    #[serde(default)]
    client_secret: Option<Secret>,
    method: String,
    access: Secret,
    #[serde(default)]
    refresh: Option<Secret>,
    /// When the token ends and when it is to be renewed, in seconds since 1970; none: not said.
    #[serde(default)]
    ends: Option<u64>,
    #[serde(default)]
    renew_at: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

impl Record {
    /// Takes in what the token endpoint gave at `at`. What it leaves out stays as it was.
    fn take(&mut self, g: Given, at: u64) {
        self.access = g.access;
        if g.refresh.is_some() {
            self.refresh = g.refresh;
        }
        // Ten years stand for ever: a number past that is no time.
        let lasts = g.lasts.map(|s| s.min(315_360_000));
        self.ends = lasts.map(|s| at + s);
        self.renew_at = lasts.map(|s| at + s - EARLY.min(s / 5));
        if g.scope.is_some() {
            self.scope = g.scope;
        }
    }

    fn client(&self) -> Client {
        Client { id: self.client_id.clone(), secret: self.client_secret.clone(), method: self.method.clone() }
    }

    /// Its secrets are blanked in the log from now on.
    fn hide(&self) {
        for s in [Some(&self.access), self.refresh.as_ref(), self.client_secret.as_ref()].into_iter().flatten() {
            crate::log::hide(s.expose());
        }
    }
}

/// Where the sign-ins are kept.
#[derive(Clone)]
pub enum Kept {
    /// This system's keyring, when it has one.
    System,
    #[cfg(test)]
    Given(Option<Arc<dyn Vault>>),
}

impl Kept {
    fn vault(&self) -> Option<Arc<dyn Vault>> {
        match self {
            Kept::System => ca_tools::vm::login::Keyring::here().map(|k| Arc::new(k) as Arc<dyn Vault>),
            #[cfg(test)]
            Kept::Given(v) => v.clone(),
        }
    }
}

#[derive(Default)]
struct State {
    record: Option<Record>,
    /// The mark as it was when the record was read; none: there was none.
    mark: Option<String>,
    /// The keyring did not give what the mark says is there: when it was asked.
    unread: Option<Instant>,
    /// The sign-in is in no keyring: it lasts as long as this session.
    here_only: bool,
}

/// What came of renewing.
enum Renewed {
    Token(Secret),
    /// The person has to sign in again.
    Over,
    Later(String),
}

/// A server's sign-in.
#[derive(Clone)]
pub struct Auth(Arc<Inner>);

struct Inner {
    name: String,
    server: Url,
    /// The headers the person set for it, sent as they are.
    headers: Vec<(String, Secret)>,
    options: Options,
    ca: Option<PathBuf>,
    kept: Kept,
    /// The entry of the keyring, and the start of the names of its files in `dir`.
    key: String,
    dir: PathBuf,
    state: Arc<tokio::sync::Mutex<State>>,
    /// The token in use, for what must be told apart from a tool's words.
    now: Mutex<Option<Secret>>,
}

/// How a sign-in ended well.
#[derive(Debug, PartialEq, Eq)]
pub struct Signed {
    /// Where it is kept; none: nowhere, it lasts as long as this session.
    pub kept: Option<String>,
}

impl Auth {
    /// For a server a sign-in may be made to: over https, or on this machine, and with no key of its own (a header
    /// `Authorization`, set or left out for want of its variable, or a user in its address).
    pub fn new(
        name: &str,
        url: &str,
        headers: &[(String, Secret)],
        options: Options,
        ca: Option<PathBuf>,
        dir: &Path,
        kept: Kept,
    ) -> Option<Auth> {
        let mut server = Url::parse(url.trim()).ok()?;
        server.set_fragment(None);
        let host = server.host_str()?.trim_matches(['[', ']']).to_ascii_lowercase();
        let here = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !(server.scheme() == "https" || server.scheme() == "http" && here)
            || !server.username().is_empty()
            || server.password().is_some()
            || headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        {
            return None;
        }
        // An address may itself hold a secret: its digest names it.
        let digest = Sha256::digest(server.as_str().as_bytes());
        let key = format!("oauth-{}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>());
        Some(Auth(Arc::new(Inner {
            name: name.to_string(),
            server,
            headers: headers.to_vec(),
            options,
            ca,
            kept,
            key,
            dir: dir.to_path_buf(),
            state: Arc::default(),
            now: Mutex::default(),
        })))
    }

    /// The token in use now.
    pub fn in_use(&self) -> Option<Secret> {
        self.0.now.lock().ok().and_then(|g| g.clone())
    }

    /// Returns when the person signed in (or out) since the token was last asked for, here or in another process.
    pub async fn changed(&self) {
        loop {
            if self.0.mark() != self.0.state.lock().await.mark {
                return;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Whether what a sign-in gives would outlast this process.
    pub fn keeps(&self) -> bool {
        self.0.kept.vault().is_some()
    }

    /// Signs in, and keeps it.
    pub async fn login(&self, asked: Asked) -> Result<Signed, String> {
        let i = &self.0;
        if let Some(k) = i.options.unset {
            return Err(format!("the variable that \"oauth\".\"{k}\" names in its settings is not set"));
        }
        let had = {
            let mut st = i.state.lock().await;
            i.sync(&mut st).await;
            st.record.as_ref().and_then(|r| r.scope.clone())
        };
        let to = flow::To {
            name: &i.name,
            server: &i.server,
            headers: &i.headers,
            options: &i.options,
            ca: i.ca.clone(),
            had,
        };
        let record = flow::sign_in(&to, asked).await?;
        record.hide();
        let mut st = i.state.lock().await;
        let mut kept = None;
        if let Some(v) = i.kept.vault() {
            let _lock = i.lock().await;
            if i.write(&*v, &record).await {
                i.set_mark(true);
                // Without its mark no other session would look for it, nor would it be forgotten.
                if i.mark().is_some() {
                    kept = Some(v.name().to_string());
                } else {
                    vault::forget(&*v, &i.key).await;
                }
            }
        }
        *st = State { mark: i.mark(), here_only: kept.is_none(), unread: None, record: None };
        i.hold(&mut st, Some(record));
        Ok(Signed { kept })
    }

    /// Signs out: the tokens are revoked where the authorization server lets them be, and forgotten here. False when
    /// there was nothing to forget; an error when the keyring still has them.
    pub async fn logout(&self) -> Result<bool, String> {
        let i = &self.0;
        let mut st = i.state.lock().await;
        let _lock = i.lock().await;
        let vault = i.kept.vault();
        let stored = match &vault {
            Some(v) => i.read(&**v).await,
            None => None,
        };
        // The mark says that there is one: a keyring that is locked shows nothing, which is not the same as empty.
        let unseen = vault.is_some() && stored.is_none() && i.mark().is_some();
        // A session's own, kept in no keyring, may be another than the keyring's.
        let own = st
            .record
            .clone()
            .filter(|r| stored.is_none() || (st.here_only && stored.as_ref().is_some_and(|s| s.access != r.access)));
        let had = stored.is_some() || own.is_some();
        for r in stored.iter().chain(&own) {
            i.revoke(r).await;
        }
        let gone = match &vault {
            Some(v) => vault::forget(&**v, &i.key).await,
            None => true,
        };
        i.set_mark(false);
        i.hold(&mut st, None);
        (st.mark, st.here_only) = (i.mark(), false);
        let name = vault.map(|v| v.name().to_string()).unwrap_or_default();
        match (gone, unseen) {
            (false, _) => Err(format!("{name} did not let go of it")),
            (true, true) => Err(format!(
                "{name} did not show it (is it locked?), so it may still be there, under the service code-arena-mcp; \
                 Code Arena no longer uses it"
            )),
            (true, false) => Ok(had),
        }
    }
}

impl Inner {
    fn mark_file(&self) -> PathBuf {
        self.dir.join(format!("{}.mark", self.key))
    }

    fn mark(&self) -> Option<String> {
        std::fs::read_to_string(self.mark_file()).ok()
    }

    /// Says to every Code Arena running that the person signed in, or out.
    fn set_mark(&self, signed: bool) {
        if signed {
            let _ = crate::servers::write_private(&self.mark_file(), &random(12));
        } else {
            let _ = std::fs::remove_file(self.mark_file());
        }
    }

    /// Takes a record in use, or none.
    fn hold(&self, st: &mut State, record: Option<Record>) {
        if let Some(r) = &record {
            r.hide();
        }
        if let Ok(mut n) = self.now.lock() {
            *n = record.as_ref().map(|r| r.access.clone());
        }
        st.record = record;
    }

    async fn read(&self, v: &dyn Vault) -> Option<Record> {
        let text = vault::get(v, &self.key).await?;
        serde_json::from_str::<Record>(&text).ok().filter(|r| r.server == self.server.as_str())
    }

    async fn write(&self, v: &dyn Vault, r: &Record) -> bool {
        let Ok(text) = serde_json::to_string(r) else { return false };
        let label = format!("Code Arena: sign-in to {}", self.server.host_str().unwrap_or("an MCP server"));
        vault::set(v, &self.key, &label, &text).await
    }

    /// Reads the sign-in again when it was made, or ended, since it was last read.
    async fn sync(&self, st: &mut State) {
        let mark = self.mark();
        if mark == st.mark && st.unread.is_none_or(|t| t.elapsed() < ASK_AGAIN) {
            return;
        }
        let record = match (&mark, self.kept.vault()) {
            (Some(_), Some(v)) => self.read(&*v).await,
            _ => None,
        };
        st.unread = (mark.is_some() && record.is_none()).then(Instant::now);
        (st.mark, st.here_only) = (mark, false);
        self.hold(st, record);
    }

    /// The lock that one process at a time renews under; none where the folder's disk knows no locks (the calls of
    /// this process still wait for one another) or the one holding it does not end.
    async fn lock(&self) -> Option<std::fs::File> {
        std::fs::create_dir_all(&self.dir).ok()?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(format!("{}.lock", self.key)))
            .ok()?;
        let start = Instant::now();
        while start.elapsed() < LOCK_WAIT {
            match file.try_lock() {
                Ok(()) => return Some(file),
                Err(std::fs::TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(50)).await,
                Err(std::fs::TryLockError::Error(_)) => return None,
            }
        }
        None
    }

    /// Renews the token `stale`, unless another process did. It goes on when who waits for it is gone: a refresh
    /// token used and its answer dropped would be the sign-in lost.
    async fn renew(self: &Arc<Self>, st: OwnedMutexGuard<State>, stale: Secret) -> Renewed {
        let me = self.clone();
        let done = tokio::spawn(async move { me.renewed(st, stale).await }).await;
        done.unwrap_or_else(|_| Renewed::Later("the sign-in could not be renewed".into()))
    }

    async fn renewed(&self, mut st: OwnedMutexGuard<State>, stale: Secret) -> Renewed {
        let vault = if st.here_only { None } else { self.kept.vault() };
        let _lock = if vault.is_some() { self.lock().await } else { None };
        // The person signed out while the lock was waited for: what they ended is not made anew.
        if vault.is_some() && st.mark.is_some() && self.mark().is_none() {
            st.mark = None;
            self.hold(&mut st, None);
            return Renewed::Over;
        }
        if let Some(v) = &vault
            && let Some(r) = self.read(&**v).await
        {
            let other = r.access != stale;
            let good = r.renew_at.is_none_or(|t| t > now());
            self.hold(&mut st, Some(r));
            if other
                && good
                && let Some(r) = &st.record
            {
                return Renewed::Token(r.access.clone());
            }
        }
        let Some(mut r) = st.record.clone() else { return Renewed::Over };
        let Some(refresh) = r.refresh.clone() else {
            self.hold(&mut st, None);
            return Renewed::Over;
        };
        let net = match flow::net(self.ca.as_deref(), r.near) {
            Ok(n) => n,
            Err(e) => return Renewed::Later(e),
        };
        let form =
            [("grant_type", "refresh_token"), ("refresh_token", refresh.expose()), ("resource", r.resource.as_str())];
        match flow::tokens(&net, &r.token, &r.client(), &form).await {
            Tokens::Given(g) => {
                r.take(g, now());
                let token = r.access.clone();
                r.hide();
                if let Some(v) = &vault
                    && !self.write(&**v, &r).await
                {
                    // The keyring has the old one, whose refresh token is spent: from now on this session's is used.
                    st.here_only = true;
                    crate::log::line(&format!(
                        "The renewed sign-in to the MCP server {:?} could not be kept in {}.",
                        self.name,
                        v.name()
                    ));
                }
                self.hold(&mut st, Some(r));
                Renewed::Token(token)
            }
            Tokens::Refused(code, _) => {
                // The refresh token is spent, or the client unknown: no use to anyone from now on.
                if matches!(code.as_deref(), Some("invalid_grant" | "invalid_client" | "unauthorized_client"))
                    && let Some(v) = &vault
                {
                    vault::forget(&**v, &self.key).await;
                    self.set_mark(false);
                    st.mark = self.mark();
                }
                self.hold(&mut st, None);
                Renewed::Over
            }
            Tokens::Later(why) => Renewed::Later(format!("the sign-in to {} could not be renewed: {why}", self.name)),
        }
    }

    /// Tells the authorization server that the tokens are done with (RFC 7009), as well as it can be told.
    async fn revoke(&self, r: &Record) {
        let (Some(at), Ok(net)) = (&r.revoke, flow::net(self.ca.as_deref(), r.near)) else { return };
        let (token, hint) = match &r.refresh {
            Some(t) => (t, "refresh_token"),
            None => (&r.access, "access_token"),
        };
        let _ = flow::tokens(&net, at, &r.client(), &[("token", token.expose()), ("token_type_hint", hint)]).await;
    }
}

#[async_trait::async_trait]
impl SignIn for Auth {
    async fn token(&self) -> Option<Secret> {
        let i = &self.0;
        let mut st = i.state.clone().lock_owned().await;
        i.sync(&mut st).await;
        let r = st.record.as_ref()?;
        let token = r.access.clone();
        if r.refresh.is_none() || r.renew_at.is_none_or(|t| t > now()) {
            return Some(token);
        }
        match i.renew(st, token.clone()).await {
            Renewed::Token(t) => Some(t),
            Renewed::Over => None,
            // It may still be good: the server says, and a refusal is told as what it is.
            Renewed::Later(_) => Some(token),
        }
    }

    async fn refused(&self, used: Option<&Secret>, challenge: Option<&Challenge>) -> Refusal {
        let i = &self.0;
        let mut st = i.state.clone().lock_owned().await;
        i.sync(&mut st).await;
        let Some(r) = &st.record else {
            // A server with headers of the person's own may refuse those: only one that says so takes a sign-in.
            let takes =
                i.headers.is_empty() || used.is_some() || challenge.is_some_and(|c| c.resource_metadata.is_some());
            return if takes { Refusal::NeedsSignIn } else { Refusal::Other };
        };
        if used != Some(&r.access) {
            return Refusal::Again(r.access.clone());
        }
        let stale = r.access.clone();
        match i.renew(st, stale).await {
            Renewed::Token(t) => Refusal::Again(t),
            Renewed::Over => Refusal::NeedsSignIn,
            Renewed::Later(why) => Refusal::Later(why),
        }
    }
}
