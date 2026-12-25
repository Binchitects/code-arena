//! Arena's own way, with no computer: signing in, its chats, an answer from its gateway. Lane H's. Nobody can sign in
//! yet, so nothing is asked of any Arena.

pub mod answer;
pub mod chats;
pub mod signin;

use std::net::IpAddr;
use std::sync::Arc;

use ca_arena::ArenaClient;
use ca_core::Secret;
use ca_llm::Gateway;
use ca_net::NetError;
use ca_net::way::{self, System, Way};
use serde_json::{Value, json};

use crate::Core;
use crate::words;

pub const PAGE: &[&str] = &["arena_models", "arena_new", "arena_model", "arena_again", "arena_keep"];

/// What is held in memory: the clients while they are used, the answers that come, who holds which chat.
#[derive(Default)]
pub struct Arena {}

/// How an Arena is reached.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// `https://DOMAIN`.
    pub url: String,
    /// `https://gateway.DOMAIN`.
    pub gateway: String,
    /// The network address its two names are at; none: the phone looks the names up.
    pub address: Option<IpAddr>,
    /// The one CA trusted beside the system's, in PEM.
    pub ca: Option<Vec<u8>>,
}

/// Why a typed address is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoPlace {
    #[error("not an address")]
    NoAddress,
    /// A key would go over the network for everybody to read.
    #[error("not https")]
    Plain,
    /// A number and no name: it has no gateway, and no certificate is made out to it.
    #[error("no name")]
    NoName,
}

impl Place {
    /// An Arena by its name as it was typed (`llm.example`), or as the computer told it with its gateway.
    pub fn of(url: &str, gateway: Option<&str>) -> Result<Place, NoPlace> {
        let url = ca_settings::connection::normalize_url(url).map_err(|_| NoPlace::NoAddress)?;
        let gateway = gateway.map(str::to_string);
        let known = ca_settings::Connection { url: Some(url.clone()), gateway, ..Default::default() };
        let gateway = known.gateway_url().ok_or(NoPlace::NoName)?;
        if !url.starts_with("https://") || !gateway.starts_with("https://") {
            return Err(NoPlace::Plain);
        }
        Ok(Place { url, gateway, address: None, ca: None })
    }

    /// The way there: https alone, no redirect, no proxy, this phone's own certificates and the one CA. Reads the phone's
    /// certificates the first time: not on a thread of the runtime.
    pub fn way(&self, core: &Core) -> Way {
        let names = [&self.url, &self.gateway].map(|u| {
            let host = u.split_once("://").map_or(u.as_str(), |(_, h)| h);
            host.split(['/', ':']).next().unwrap_or("").to_string()
        });
        Way {
            system: System::Read(core.roots()),
            ca: self.ca.clone(),
            addresses: self.address.map(|a| names.map(|n| (n, a)).into()).unwrap_or_default(),
        }
    }

    /// Who asks this Arena and its gateway with the phone's key, both by the one way. Held only while they are used.
    pub fn clients(&self, core: &Core, key: &Secret) -> Result<(ArenaClient, Gateway), NetError> {
        let http = way::client_for(&self.way(core))?;
        let arena = ArenaClient::with_client(&self.url, Some(key.clone()), http.clone());
        Ok((arena, Gateway::with_client(&self.gateway, key.clone(), http)))
    }
}

/// Once at the engine's start: reads this phone's certificates and makes a client with them, so that a phone whose
/// certificates cannot be read is told so before a password is typed.
pub(crate) async fn begin(core: &Arc<Core>) {
    if core.setup.certs.is_empty() {
        return;
    }
    let own = core.clone();
    let made = tokio::task::spawn_blocking(move || {
        !own.roots().is_empty() && way::client_for(&Place::default().way(&own)).is_ok()
    });
    if !made.await.unwrap_or(false) {
        core.calls.shell(&json!({"type": "show_signin", "state": "ready", "text": words::arena::NO_CERTIFICATES}));
    }
}

/// The app came to the front or went behind, locked itself, or the network changed: the clients are let go, or what was
/// interrupted is looked at again.
pub async fn shell(_core: &Arc<Core>, _m: &Value) {}

/// [`PAGE`], and `page::ARENA_TOO` for a row that goes through Arena.
pub async fn page(core: &Arc<Core>, m: &Value) {
    match m["type"].as_str() {
        Some("arena_models") => {
            core.calls.page(&json!({"type": "arena_models", "n": m["n"], "models": [], "error": words::NOT_YET}));
        }
        Some("arena_new") => {
            core.calls.page(&json!({"type": "arena_new", "n": m["n"], "key": m["key"], "error": words::NOT_YET}));
        }
        _ => core.note(m, words::NOT_YET),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_arena_is_a_name_and_https() {
        let p = Place::of("llm.example", None).unwrap();
        assert_eq!((p.url.as_str(), p.gateway.as_str()), ("https://llm.example", "https://gateway.llm.example"));
        let p = Place::of("https://llm.example/", Some("https://g.example/v1")).unwrap();
        assert_eq!(p.gateway, "https://g.example");
        assert_eq!(Place::of("http://llm.example", None), Err(NoPlace::Plain));
        assert_eq!(Place::of("192.168.1.20", None), Err(NoPlace::NoName));
        assert_eq!(Place::of("https://", None), Err(NoPlace::NoAddress));
    }
}
