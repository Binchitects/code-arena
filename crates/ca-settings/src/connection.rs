//! The Arena Code Arena works with: its address, the person's API key and where its gateway and tools are.
//! Kept in `credentials.json` in the config folder, readable by its owner only; `ARENA_*` override it for a run.

use std::io::Write;
use std::path::{Path, PathBuf};

use ca_core::Secret;
use serde::{Deserialize, Serialize};

use crate::Env;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    /// `https://DOMAIN`, no trailing slash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Secret>,
    /// When the gateway is not at `https://gateway.DOMAIN`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
    /// When Arena's tools are not at `https://DOMAIN/mcp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_intel_url: Option<String>,
    /// A CA file to trust besides the system's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca: Option<PathBuf>,
    /// Whose key it is, as Arena said at sign-in (shown, never used to sign in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Providers of models with the person's own keys, by name: `{"anthropic": {"apiKey": …}, "gpu": {"kind":
    /// "openai", "url": "http://gpu:8000", "models": ["qwen3"]}}`. A known one's key may come from its variable.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub providers: std::collections::BTreeMap<String, ProviderEntry>,
    /// Where `ca` came from this run (never written).
    #[serde(skip)]
    pub ca_source: Option<CaSource>,
    /// What loading did about the CA file, to be said once in the log: the kept copy used in place of a file that
    /// could not be read, or a generic variable ignored (never written).
    #[serde(skip)]
    pub ca_note: Option<String>,
}

/// What named the CA file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaSource {
    /// The `ARENA_CA_CERT` variable.
    ArenaCaCert,
    /// The system's `SSL_CERT_FILE` variable.
    SslCertFile,
    /// The saved login (`credentials.json`).
    SavedLogin,
}

impl CaSource {
    /// Said to a person: what named the file.
    pub fn name(self) -> &'static str {
        match self {
            CaSource::ArenaCaCert => "the ARENA_CA_CERT environment variable",
            CaSource::SslCertFile => "the SSL_CERT_FILE environment variable",
            CaSource::SavedLogin => "the saved login (credentials.json)",
        }
    }
}

/// The copy of the company's CA that `code-arena login --ca` keeps beside `credentials.json`.
pub const KEPT_CA: &str = "arena-ca.pem";

/// One provider, as `credentials.json` keeps it (only its owner may read the file).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEntry {
    /// `openai` or `anthropic`; a known provider's own when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Secret>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    /// The cache hint its requests carry (`dashscope`, `openai-key` or `none`), when not the one its host implies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<String>,
    /// Its key came from the environment for this run: never written to the file.
    #[serde(skip)]
    pub key_from_env: bool,
    /// It is there only for the environment's key: not written either.
    #[serde(skip)]
    pub from_env: bool,
}

impl ProviderEntry {
    /// Its settings as `ca_llm::providers::Provider::parse` reads them (the key apart).
    pub fn settings(&self) -> serde_json::Value {
        let mut o = serde_json::Map::new();
        if let Some(k) = &self.kind {
            o.insert("kind".into(), serde_json::json!(k));
        }
        if let Some(u) = &self.url {
            o.insert("url".into(), serde_json::json!(u));
        }
        if !self.models.is_empty() {
            o.insert("models".into(), serde_json::json!(self.models));
        }
        if let Some(c) = self.context {
            o.insert("context".into(), serde_json::json!(c));
        }
        if let Some(c) = &self.cache {
            o.insert("cache".into(), serde_json::json!(c));
        }
        serde_json::Value::Object(o)
    }
}

/// Which Code Arena this is, by what it is connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    /// Signed in to Farzan Arena: everything (Arena's gateway, its tools, chats kept on the web, memory, skills,
    /// checklists, projects), and the person's own providers where Arena's admins allow them.
    Managed,
    /// No Arena: the person's own providers' models, and everything that needs no Arena.
    Standalone,
    /// Neither yet.
    None,
}

impl Edition {
    pub fn name(self) -> &'static str {
        match self {
            Edition::Managed => "managed",
            Edition::Standalone => "standalone",
            Edition::None => "not set up",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("{path}: {message}")]
    File { path: PathBuf, message: String },
    #[error("{0}")]
    Address(String),
}

impl Connection {
    /// The file's connection, then the environment's over it.
    pub fn load(file: &Path, env: &Env) -> Result<Self, ConnectionError> {
        let mut c = match std::fs::read_to_string(file) {
            Ok(text) => serde_json::from_str::<Connection>(&text)
                .map_err(|e| ConnectionError::File { path: file.to_path_buf(), message: format!("not read: {e}") })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Connection::default(),
            Err(e) => return Err(ConnectionError::File { path: file.to_path_buf(), message: e.to_string() }),
        };
        if let Some(u) = env.get("ARENA_URL") {
            c.url = Some(u.to_string());
        }
        if let Some(k) = env.get("ARENA_API_KEY") {
            c.api_key = Some(Secret::new(k));
        }
        if let Some(g) = env.get("ARENA_GATEWAY_URL") {
            c.gateway = Some(g.to_string());
        }
        if let Some(m) = env.get("ARENA_MCP_URL") {
            c.mcp_url = Some(m.to_string());
        }
        if let Some(m) = env.get("ARENA_CORE_INTEL_URL") {
            c.core_intel_url = Some(m.to_string());
        }
        c.choose_ca(file, env);
        if let Some(u) = &c.url {
            c.url = Some(normalize_url(u)?);
        }
        // A known provider's key from its variable. Without Arena, a key in the environment is enough to use one.
        let arena = c.signed_in();
        for (name, var) in crate::env::PROVIDER_KEYS {
            let Some(key) = env.get(var) else { continue };
            match c.providers.get_mut(*name) {
                Some(p) if p.api_key.is_none() => {
                    p.api_key = Some(Secret::new(key));
                    p.key_from_env = true;
                }
                Some(_) => {}
                None if !arena && *name != "ollama" => {
                    c.providers.insert(
                        name.to_string(),
                        ProviderEntry {
                            api_key: Some(Secret::new(key)),
                            key_from_env: true,
                            from_env: true,
                            ..Default::default()
                        },
                    );
                }
                None => {}
            }
        }
        Ok(c)
    }

    /// Which CA file is trusted: `ARENA_CA_CERT`, else the saved login's, else `SSL_CERT_FILE`. A file that cannot be
    /// read gives way to the copy `login --ca` kept beside the credentials when that one reads; the system's
    /// `SSL_CERT_FILE`, which is nobody's setting of ours, is left out when it cannot be read.
    fn choose_ca(&mut self, file: &Path, env: &Env) {
        let readable = |p: &Path| std::fs::File::open(p).is_ok_and(|f| f.metadata().is_ok_and(|m| m.is_file()));
        let kept = file.parent().map(|d| d.join(KEPT_CA)).filter(|k| readable(k));
        if let Some(ca) = env.get("ARENA_CA_CERT") {
            self.ca = Some(PathBuf::from(ca));
            self.ca_source = Some(CaSource::ArenaCaCert);
        } else if self.ca.is_some() {
            self.ca_source = Some(CaSource::SavedLogin);
        } else if let Some(ca) = env.get("SSL_CERT_FILE") {
            if readable(Path::new(ca)) {
                self.ca = Some(PathBuf::from(ca));
                self.ca_source = Some(CaSource::SslCertFile);
            } else {
                self.ca_note = Some(format!("SSL_CERT_FILE names {ca}, which cannot be read: it is ignored"));
            }
        }
        let (Some(path), Some(source)) = (self.ca.clone(), self.ca_source) else { return };
        if let Some(kept) = kept
            && kept != path
            && !readable(&path)
        {
            self.ca_note = Some(format!(
                "the CA file {} (from {}) cannot be read: the copy Code Arena kept, {}, is used",
                path.display(),
                source.name(),
                kept.display()
            ));
            self.ca = Some(kept);
            self.ca_source = Some(CaSource::SavedLogin);
        }
    }

    /// Which edition this is: managed when signed in to Arena, standalone with a provider of one's own.
    pub fn edition(&self) -> Edition {
        if self.signed_in() {
            Edition::Managed
        } else if self.usable_providers().next().is_some() {
            Edition::Standalone
        } else {
            Edition::None
        }
    }

    /// The providers that can be asked: with a key, or one that needs none (a URL on this machine or the network the
    /// person named, such as Ollama).
    pub fn usable_providers(&self) -> impl Iterator<Item = (&String, &ProviderEntry)> {
        self.providers.iter().filter(|(name, p)| {
            p.api_key.as_ref().is_some_and(|k| !k.is_empty())
                || name.as_str() == "ollama"
                || p.url.as_deref().is_some_and(|u| u.starts_with("http://"))
        })
    }

    /// Writes it, readable by its owner only (0600 in a 0700 folder on Linux and macOS).
    pub fn save(&self, file: &Path) -> Result<(), ConnectionError> {
        let err = |e: std::io::Error| ConnectionError::File { path: file.to_path_buf(), message: e.to_string() };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
            restrict_dir(dir).map_err(err)?;
        }
        // What the environment gave for this run stays out of the file.
        let mut kept = self.clone();
        kept.providers.retain(|_, p| !p.from_env);
        for p in kept.providers.values_mut() {
            if p.key_from_env {
                p.api_key = None;
            }
        }
        let text = serde_json::to_string_pretty(&kept)
            .map_err(|e| ConnectionError::File { path: file.to_path_buf(), message: e.to_string() })?;
        let tmp = file.with_extension("json.tmp");
        {
            let mut f = open_private(&tmp).map_err(err)?;
            f.write_all(text.as_bytes()).map_err(err)?;
            f.write_all(b"\n").map_err(err)?;
            f.sync_all().map_err(err)?;
        }
        std::fs::rename(&tmp, file).map_err(err)
    }

    pub fn signed_in(&self) -> bool {
        self.url.is_some() && self.api_key.as_ref().is_some_and(|k| !k.is_empty())
    }

    /// The gateway: as given, else `https://gateway.DOMAIN`. Without a trailing `/v1`.
    pub fn gateway_url(&self) -> Option<String> {
        if let Some(g) = &self.gateway {
            let g = g.trim().trim_end_matches('/');
            return Some(g.strip_suffix("/v1").unwrap_or(g).to_string());
        }
        let url = url::Url::parse(self.url.as_deref()?).ok()?;
        let host = url.host_str()?;
        if is_address(host) {
            // gateway.10.0.0.5 is no name: such an Arena gives its gateway explicitly.
            return None;
        }
        let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
        Some(format!("{}://gateway.{host}{port}", url.scheme()))
    }

    /// Arena's tools: as given, else `https://DOMAIN/mcp`.
    pub fn mcp_url(&self) -> Option<String> {
        self.mcp_url.clone().or_else(|| self.url.as_ref().map(|u| format!("{u}/mcp")))
    }

    /// Where Core Intel's tools are, by what Arena published: the person's own address wins; else Arena's, when it
    /// may have the key; else `https://core-intel.DOMAIN/mcp` (none for an Arena reached by an address or as
    /// localhost). None either when Arena says Core Intel is off.
    pub fn core_intel(&self, published: &Published) -> CoreIntel {
        let found = |url, from| CoreIntel { url, from, ignored: None };
        if let Some(u) = &self.core_intel_url {
            return found(Some(u.clone()), CoreIntelFrom::Person);
        }
        let Some(arena) = self.url.as_deref().and_then(|u| url::Url::parse(u).ok()) else {
            return found(None, CoreIntelFrom::Guess);
        };
        let mut ignored = None;
        match published {
            Published::Unknown => {}
            Published::Off => return found(None, CoreIntelFrom::Arena),
            Published::Address(a) => match on_arenas_host(&arena, a) {
                Ok(u) => return found(Some(u), CoreIntelFrom::Arena),
                Err(shown) => ignored = Some(shown),
            },
        }
        let guess = arena
            .host_str()
            .filter(|h| !is_address(h) && *h != "localhost")
            .map(|h| format!("{}://core-intel.{h}/mcp", arena.scheme()));
        CoreIntel { url: guess, from: CoreIntelFrom::Guess, ignored }
    }

    /// The host of Core Intel's address and the Arena's, when the first may be looked for at the second's address
    /// where this computer does not know it: an https address that Arena published or that was guessed, on a true
    /// subdomain of Arena's host. Never one the person set: that is used as they wrote it.
    pub fn core_intel_at_arena(&self, found: &CoreIntel) -> Option<(String, String)> {
        if found.from == CoreIntelFrom::Person {
            return None;
        }
        let at = url::Url::parse(found.url.as_deref()?).ok().filter(|u| u.scheme() == "https")?;
        let arena = url::Url::parse(self.url.as_deref()?).ok()?;
        let (host, own) = (at.host_str()?, arena.host_str()?);
        subdomain(host, own).then(|| (host.to_string(), own.to_string()))
    }
}

/// Whether `host` is a true subdomain of `own`, itself a name (an address has none).
fn subdomain(host: &str, own: &str) -> bool {
    !is_address(own) && host.strip_suffix(own).is_some_and(|s| s.ends_with('.'))
}

/// The published address, when the person's key may be sent to it: https (or the Arena's own scheme), on the Arena's
/// host or a subdomain of it, with no user name in it. Else what to show of it.
fn on_arenas_host(arena: &url::Url, published: &str) -> Result<String, String> {
    let Ok(mut u) = url::Url::parse(published) else { return Err("something that is no address".into()) };
    let (Some(host), Some(own)) = (u.host_str(), arena.host_str()) else {
        return Err("an address with no host".into());
    };
    let theirs = host == own || subdomain(host, own);
    let safe = (u.scheme() == "https" || (u.scheme() == "http" && arena.scheme() == "http"))
        && u.username().is_empty()
        && u.password().is_none();
    if theirs && safe {
        return Ok(u.to_string());
    }
    // Neither fails for an address with a host.
    let _ = (u.set_username(""), u.set_password(None));
    Err(u.to_string())
}

/// What Arena says of Core Intel's address (`GET /api/info`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Published {
    /// Nothing: an Arena that does not name it, or none has answered.
    #[default]
    Unknown,
    /// Core Intel is off (null).
    Off,
    Address(String),
}

/// Where the Core Intel address in use came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreIntelFrom {
    /// `ARENA_CORE_INTEL_URL` or `credentials.json`.
    Person,
    /// What Arena published.
    Arena,
    /// `core-intel.` before the Arena's host.
    Guess,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreIntel {
    /// None: no server to connect to.
    pub url: Option<String>,
    pub from: CoreIntelFrom,
    /// The published address that was not taken, as it can be shown.
    pub ignored: Option<String>,
}

fn is_address(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[')
}

/// `llm.example.com` → `https://llm.example.com`; no trailing slash; only http and https.
pub fn normalize_url(text: &str) -> Result<String, ConnectionError> {
    let trimmed = text.trim();
    let with_scheme = if trimmed.contains("://") { trimmed.to_string() } else { format!("https://{trimmed}") };
    let url = url::Url::parse(&with_scheme)
        .map_err(|e| ConnectionError::Address(format!("{text:?} is not an address: {e}")))?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err(ConnectionError::Address(format!("{text:?}: only http and https addresses are taken")));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(ConnectionError::Address(format!("{text:?} names no host")));
    }
    Ok(with_scheme.trim_end_matches('/').to_string())
}

#[cfg(unix)]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    // %APPDATA% is the person's own: Windows gives other users no access to it.
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)
}

#[cfg(unix)]
fn restrict_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn restrict_dir(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edition_by_what_it_is_connected_to() {
        let none = Connection::load(Path::new("/nonexistent/credentials.json"), &Env::from_pairs([])).expect("load");
        assert_eq!(none.edition(), Edition::None);
        let mine = Connection::load(
            Path::new("/nonexistent/credentials.json"),
            &Env::from_pairs([("DEEPSEEK_API_KEY", "sk-d")]),
        )
        .expect("load");
        assert_eq!(mine.edition(), Edition::Standalone);
        assert_eq!(mine.providers["deepseek"].api_key.as_ref().map(|k| k.expose().to_string()), Some("sk-d".into()));
        // Signed in to Arena: managed, and a key in the environment alone adds no provider.
        let arena = Connection::load(
            Path::new("/nonexistent/credentials.json"),
            &Env::from_pairs([
                ("ARENA_URL", "https://arena.example"),
                ("ARENA_API_KEY", "sk-a"),
                ("OPENAI_API_KEY", "sk-o"),
            ]),
        )
        .expect("load");
        assert_eq!(arena.edition(), Edition::Managed);
        assert!(arena.providers.is_empty());
        // The key is never in Debug, and what the environment gave is not written.
        assert!(!format!("{mine:?}").contains("sk-d"));
        let d = tempfile::tempdir().expect("temp");
        let f = d.path().join("credentials.json");
        let mut saved = mine.clone();
        saved
            .providers
            .insert("gpu".into(), ProviderEntry { url: Some("http://gpu:8000".into()), ..Default::default() });
        saved.save(&f).expect("save");
        let text = std::fs::read_to_string(&f).expect("read");
        assert!(!text.contains("sk-d") && !text.contains("deepseek") && text.contains("gpu"), "{text}");
    }

    fn ca_home(kept: bool) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().expect("temp");
        if kept {
            std::fs::write(d.path().join(KEPT_CA), "pem").expect("kept");
        }
        let f = d.path().join("credentials.json");
        (d, f)
    }

    #[test]
    fn a_ca_file_gone_gives_way_to_the_kept_copy_and_says_so_once() {
        let (d, f) = ca_home(true);
        let gone = d.path().join("Downloads/arena-ca.crt");
        for (env, saved) in
            [(Env::from_pairs([("ARENA_CA_CERT", gone.to_str().expect("utf8"))]), false), (Env::from_pairs([]), true)]
        {
            if saved {
                std::fs::write(&f, serde_json::json!({"ca": gone}).to_string()).expect("saved");
            }
            let c = Connection::load(&f, &env).expect("load");
            assert_eq!(c.ca, Some(d.path().join(KEPT_CA)));
            let note = c.ca_note.expect("noted");
            assert!(note.contains("arena-ca.crt") && note.contains(KEPT_CA), "{note}");
        }
        // A file that reads is left as it is.
        let there = d.path().join("there.pem");
        std::fs::write(&there, "pem").expect("there");
        let env = Env::from_pairs([("ARENA_CA_CERT", there.to_str().expect("utf8"))]);
        let c = Connection::load(&f, &env).expect("load");
        assert_eq!((c.ca, c.ca_note), (Some(there), None));
    }

    #[test]
    fn a_ca_file_gone_with_no_kept_copy_stays_named_with_its_source() {
        let (d, f) = ca_home(false);
        let gone = d.path().join("arena-ca.crt");
        let c =
            Connection::load(&f, &Env::from_pairs([("ARENA_CA_CERT", gone.to_str().expect("utf8"))])).expect("load");
        assert_eq!((c.ca.as_deref(), c.ca_source), (Some(gone.as_path()), Some(CaSource::ArenaCaCert)));
        std::fs::write(&f, serde_json::json!({"ca": gone}).to_string()).expect("saved");
        let c = Connection::load(&f, &Env::from_pairs([])).expect("load");
        assert_eq!((c.ca.as_deref(), c.ca_source), (Some(gone.as_path()), Some(CaSource::SavedLogin)));
    }

    #[test]
    fn an_unreadable_ssl_cert_file_is_ignored_and_never_a_reason_to_stop() {
        for kept in [false, true] {
            let (d, f) = ca_home(kept);
            let gone = d.path().join("system-ca.pem");
            let c = Connection::load(&f, &Env::from_pairs([("SSL_CERT_FILE", gone.to_str().expect("utf8"))]))
                .expect("load");
            assert_eq!((c.ca, c.ca_source), (None, None));
            assert!(c.ca_note.expect("noted").contains("SSL_CERT_FILE"));
            // One that reads is trusted as before.
            std::fs::write(&gone, "pem").expect("pem");
            let c = Connection::load(&f, &Env::from_pairs([("SSL_CERT_FILE", gone.to_str().expect("utf8"))]))
                .expect("load");
            assert_eq!((c.ca, c.ca_source), (Some(gone.clone()), Some(CaSource::SslCertFile)));
        }
    }

    #[test]
    fn addresses_are_normalized() {
        assert_eq!(normalize_url("llm.example.com/").expect("ok"), "https://llm.example.com");
        assert_eq!(normalize_url("http://10.0.0.5:8080").expect("ok"), "http://10.0.0.5:8080");
        assert!(normalize_url("ftp://x").is_err());
        assert!(normalize_url("https://").is_err());
    }

    #[test]
    fn gateway_and_tools_are_derived() {
        let c = Connection { url: Some("https://llm.example.com".into()), ..Default::default() };
        assert_eq!(c.gateway_url().as_deref(), Some("https://gateway.llm.example.com"));
        assert_eq!(c.mcp_url().as_deref(), Some("https://llm.example.com/mcp"));
        assert_eq!(c.core_intel(&Published::Unknown).url.as_deref(), Some("https://core-intel.llm.example.com/mcp"));
        let ip = Connection { url: Some("http://10.0.0.5".into()), ..Default::default() };
        assert_eq!(ip.gateway_url(), None);
        assert_eq!(ip.core_intel(&Published::Unknown).url, None);
        let given = Connection { gateway: Some("https://gw.example.com/v1/".into()), ..c };
        assert_eq!(given.gateway_url().as_deref(), Some("https://gw.example.com"));
    }

    fn arena(url: &str) -> Connection {
        Connection { url: Some(url.into()), ..Default::default() }
    }

    #[test]
    fn core_intel_is_where_the_person_says_else_where_arena_says_else_guessed() {
        use CoreIntelFrom::{Arena, Guess, Person};
        let c = arena("https://llm.example.com");
        let given = |u: &str| Published::Address(u.into());
        let is = |c: &Connection, p: &Published| {
            let f = c.core_intel(p);
            (f.url, f.from, f.ignored)
        };
        let at = |u: &str| Some(u.to_string());
        let argus = given("https://argus.llm.example.com/mcp");
        assert_eq!(is(&c, &argus), (at("https://argus.llm.example.com/mcp"), Arena, None));
        let same = given("https://llm.example.com:8443/core/mcp");
        assert_eq!(is(&c, &same), (at("https://llm.example.com:8443/core/mcp"), Arena, None));
        assert_eq!(is(&c, &Published::Unknown), (at("https://core-intel.llm.example.com/mcp"), Guess, None));
        assert_eq!(is(&c, &Published::Off), (None, Arena, None));
        let set = Connection { core_intel_url: at("http://elsewhere.test/mcp"), ..c };
        for p in [argus, Published::Off, Published::Unknown] {
            assert_eq!(is(&set, &p), (at("http://elsewhere.test/mcp"), Person, None));
        }
    }

    #[test]
    fn the_key_goes_to_no_published_address_but_arenas_own() {
        let c = arena("https://llm.example.com");
        for bad in [
            "http://argus.llm.example.com/mcp",
            "https://example.com/mcp",
            "https://evilllm.example.com/mcp",
            "https://llm.example.com.evil.test/mcp",
            "https://llm.example.com@evil.test/mcp",
            "https://evil.test\\@llm.example.com.evil.test/mcp",
            "https://someone:secret@argus.llm.example.com/mcp",
            "ftp://argus.llm.example.com/mcp",
            "argus.llm.example.com/mcp",
        ] {
            let f = c.core_intel(&Published::Address(bad.into()));
            assert_eq!(f.from, CoreIntelFrom::Guess, "{bad}");
            assert_eq!(f.url.as_deref(), Some("https://core-intel.llm.example.com/mcp"), "{bad}");
            assert!(f.ignored.is_some_and(|s| !s.contains("secret")), "{bad}");
        }
        // An Arena over http may name an http address, or a safer one; an address has no subdomains.
        let ip = arena("http://10.0.0.5:8080");
        for good in ["http://10.0.0.5:9000/mcp", "https://10.0.0.5/mcp"] {
            assert_eq!(ip.core_intel(&Published::Address(good.into())).url.as_deref(), Some(good));
        }
        let other = ip.core_intel(&Published::Address("http://10.0.0.6/mcp".into()));
        assert_eq!((other.url, other.ignored.is_some()), (None, true));
    }

    #[test]
    fn core_intel_may_be_at_arenas_address_only_under_its_host_over_https_and_not_by_the_persons_word() {
        let c = arena("https://llm.example.com");
        let at = |c: &Connection, p: &Published| c.core_intel_at_arena(&c.core_intel(p));
        let given = |u: &str| Published::Address(u.into());
        let both = |h: &str| Some((h.to_string(), "llm.example.com".to_string()));
        assert_eq!(at(&c, &given("https://tools.llm.example.com:8443/mcp")), both("tools.llm.example.com"));
        assert_eq!(at(&c, &Published::Unknown), both("core-intel.llm.example.com"), "the guess");
        assert_eq!(at(&c, &given("https://tools.elsewhere.test/mcp")), both("core-intel.llm.example.com"));
        assert_eq!(at(&c, &given("https://llm.example.com/core/mcp")), None, "Arena's own name");
        // A name that only ends as Arena's does is not under it: Arena's word for it is not taken at all.
        assert_eq!(at(&c, &given("https://evilllm.example.com/mcp")), both("core-intel.llm.example.com"));
        assert_eq!(at(&c, &Published::Off), None);
        // Over http there is no certificate to say who answers.
        let plain = arena("http://llm.example.com");
        assert_eq!(at(&plain, &Published::Unknown), None);
        assert_eq!(at(&plain, &given("http://tools.llm.example.com/mcp")), None);
        assert_eq!(at(&plain, &given("https://tools.llm.example.com/mcp")), both("tools.llm.example.com"));
        assert_eq!(at(&arena("https://10.0.0.5"), &given("https://10.0.0.5:9000/mcp")), None);
        for own in ["https://elsewhere.test/mcp", "https://tools.llm.example.com/mcp"] {
            let set = Connection { core_intel_url: Some(own.into()), ..c.clone() };
            assert_eq!(at(&set, &Published::Unknown), None, "{own}");
        }
    }

    #[test]
    fn saved_privately_and_read_back_with_the_environment_over_it() {
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join("config").join("credentials.json");
        let c = Connection {
            url: Some("https://llm.example.com".into()),
            api_key: Some(Secret::new("sk-test-only")),
            ..Default::default()
        };
        c.save(&file).expect("saves");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let back = Connection::load(&file, &Env::default()).expect("loads");
        assert_eq!(back, c);
        let env = Env::from_pairs([("ARENA_URL", "other.example.com"), ("ARENA_API_KEY", "sk-env")]);
        let over = Connection::load(&file, &env).expect("loads");
        assert_eq!(over.url.as_deref(), Some("https://other.example.com"));
        assert_eq!(over.api_key.as_ref().map(Secret::expose), Some("sk-env"));
    }
}
