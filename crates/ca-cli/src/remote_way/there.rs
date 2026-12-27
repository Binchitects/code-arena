//! The host's side of [`super`]: a driver whose window's hello said `way`. What the hello said of Arena is kept by
//! `remote_face` (`forwarded_key`); this is the channels, the door to them, and how the process' own clients ask.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ca_settings::Connection;
use ca_settings::connection::ProviderEntry;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::channels::{Channels, End, Heard, Pieces};
use super::door::Door;
use super::{To, Way, file, ports};

/// This driver's end.
pub struct There {
    channels: Arc<Channels>,
    /// Channels are opened by the threads that read the line: they are served here.
    rt: tokio::runtime::Handle,
    /// None: there is no place to listen at, and what the window's computer would answer is not asked.
    door: Option<Door>,
    /// The session's messages, held weakly: they end with it.
    driver: Mutex<Option<mpsc::WeakUnboundedSender<(u64, Value)>>>,
    /// The way the session is to ask was changed, and it has not been taken up so yet.
    changed: std::sync::atomic::AtomicBool,
    odd: std::sync::atomic::AtomicBool,
}

static THERE: OnceLock<There> = OnceLock::new();

/// This process's, once its window said that the line carries more than the session.
pub fn current() -> Option<&'static There> {
    THERE.get()
}

/// Made once, before the session's connection is.
pub fn begin(data: &Path) -> &'static There {
    THERE.get_or_init(|| {
        let channels = Channels::new(End::Host);
        let door = Door::open(channels.clone(), data)
            .inspect_err(|e| crate::log::line(&format!("nothing can be asked through the window's computer: {e}")))
            .ok();
        There {
            channels,
            rt: tokio::runtime::Handle::current(),
            door,
            driver: Mutex::default(),
            changed: false.into(),
            odd: false.into(),
        }
    })
}

/// The door's place is taken away as the driver ends.
pub fn close() {
    if let Some(d) = current().and_then(|t| t.door.as_ref()) {
        d.close();
    }
}

/// How this process asks `to`: through the door while the window's last word gave it one.
pub fn way_to(to: &To) -> Way {
    let Some(given) = crate::remote_face::given_door() else { return Way::Straight };
    let Some(door) = current().and_then(|t| t.door.as_ref()) else { return Way::Shut };
    let named = |name: &str| given["providers"].as_array().is_some_and(|a| a.iter().any(|p| p["name"] == name));
    let there = match to {
        To::Gateway | To::Arena => given["arena"].is_object(),
        To::ArenaTools | To::CoreIntelTools => given["arena"].is_object() && given["tools"] == true,
        To::Provider(name) => named(name),
    };
    if there { Way::Door(door.to(&to.name())) } else { Way::Shut }
}

/// The models of the providers alone, for a gateway that has no Arena's: the door itself answers that there are none.
pub fn no_arena() -> Option<super::Through> {
    crate::remote_face::given_door()?;
    Some(current()?.door.as_ref()?.to(super::door::NOBODY))
}

/// Whether Arena's models are none of this run's: the gateway it has is [`no_arena`]'s.
pub fn providers_alone() -> bool {
    crate::remote_face::given_door().is_some_and(|d| !d["arena"].is_object())
}

/// What the window's hello gave of a door (`given`), made this run's connection: the true addresses, which things are
/// kept by, and the door's own key.
pub fn applied(connection: &mut Connection, given: &Value) {
    let Some(door) = current().and_then(|t| t.door.as_ref()) else { return };
    let word = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let a = &given["arena"];
    connection.url = word(&a["url"]).map(|u| u.trim_end_matches('/').to_string());
    connection.api_key = connection.url.is_some().then(|| door.key().clone());
    connection.gateway = word(&a["gateway"]);
    connection.mcp_url = word(&a["mcp"]);
    connection.core_intel_url = word(&a["core_intel"]);
    connection.account = None;
    connection.providers = given["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let name = p["name"].as_str().filter(|n| ca_llm::providers::valid_name(n))?;
            let entry = ProviderEntry {
                kind: word(&p["kind"]),
                url: Some(door.to(&To::Provider(name.into()).name()).url),
                api_key: Some(door.key().clone()),
                models: p["models"].as_array().into_iter().flatten().filter_map(&word).collect(),
                context: p["context"].as_u64(),
                cache: word(&p["cache"]),
                // Never written down.
                key_from_env: true,
                from_env: true,
            };
            Some((name.to_string(), entry))
        })
        .collect();
}

/// The settings of the window's provider `name` that a connection has no place for, put to those it has.
pub fn whole(name: &str, settings: Value) -> Value {
    let Some(given) = crate::remote_face::given_door() else { return settings };
    let p = given["providers"].as_array().and_then(|a| a.iter().find(|p| p["name"] == name).cloned());
    let mut settings = settings;
    for k in ["thinking", "usageOption"] {
        if let Some(v) = p.as_ref().and_then(|p| p.get(k)).filter(|v| !v.is_null()) {
            settings[k] = v.clone();
        }
    }
    settings
}

impl There {
    /// A new link carries the channels: what is to be written to it beside the session's lines.
    pub fn link(&self) -> Pieces {
        self.channels.begin()
    }

    /// The present link is no more.
    pub fn ended(&self) {
        self.channels.ended(None);
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.rt
    }

    /// The session's messages, once there is one.
    pub fn drives(&self, to: &mpsc::UnboundedSender<(u64, Value)>) {
        *self.driver.lock().unwrap_or_else(PoisonError::into_inner) = Some(to.downgrade());
    }

    /// A `way` line of the window's, on that link. `Err`: it breaks the rules, and the link is to end.
    pub fn heard(&self, link: u64, line: &str) -> Result<(), String> {
        match self.channels.heard(link, line)? {
            Heard::Nothing => {}
            Heard::Opened(what, ch) if !what["port"].is_null() => {
                self.rt.spawn(async move { ports::serve(&what["port"], ch).await });
            }
            Heard::Opened(what, ch) if what["file"].is_string() => {
                self.rt.spawn(async move { file::serve(&what, ch).await });
            }
            Heard::Opened(_, ch) => {
                ch.tx.error("a window may open no such thing here");
                if !self.odd.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    crate::log::line("the window opened what this version does not know: refused, and said once");
                }
            }
            Heard::Word(w) if w["hello"].is_object() => {
                let mut said = w["hello"].clone();
                said["way"] = json!(true);
                if crate::remote_face::forwarded_again(&said) {
                    self.changed.store(true, std::sync::atomic::Ordering::SeqCst);
                    if let Some(d) = self.driver.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
                        && let Some(d) = d.upgrade()
                    {
                        let _ = d.send((0, json!({"type": "hold_key"})));
                    }
                }
            }
            Heard::Word(_) => {}
        }
        Ok(())
    }

    /// Whether the session is still to be taken up the way the window said last (asked once for each).
    pub fn way_changed(&self) -> bool {
        self.changed.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// The person signed in or out on this host: the window goes by that from now on.
    pub fn login(&self, own: bool) {
        self.channels.say(json!({"login": own}));
    }
}

/// The certificate lent with a key, in a file of the data folder: what trusts it reads one.
pub fn certificate(data: &Path, pem: &str) -> std::io::Result<std::path::PathBuf> {
    use sha2::Digest as _;
    let sum: String = sha2::Sha256::digest(pem.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let file = data.join(format!("lent-ca-{sum}.pem"));
    if std::fs::read(&file).is_ok_and(|b| b == pem.as_bytes()) {
        return Ok(file);
    }
    ca_core::durable::write_private(&file, pem.as_bytes())?;
    Ok(file)
}
