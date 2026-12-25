//! A client for a service of an Arena that has a name of its own under Arena's host (Core Intel's, say
//! `tools.arena.example.com`). A computer may know Arena's name (a line in its hosts file) and not that one, though it
//! is served at the same address: then the connection goes to Arena's address, and nothing else of it changes. The name
//! stays the one asked for, in TLS (SNI), in the check of the certificate and in the Host header, so a key goes out
//! only to who proves to be that name.
//!
//! A name that can be looked up is used as it is, and it is looked up for each new connection. Only https is spoken: at
//! an address the name did not lead to, the certificate alone says who answers. Through a proxy of the environment the
//! proxy looks the name up, and nothing here is asked. A client made here is held by who asked for it: it is not among
//! those [`crate::client`] shares.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::NetError;

/// The addresses of a name (their port is not used), or why there is none.
pub type Found = std::io::Result<Vec<SocketAddr>>;

/// How names are looked up: as the system does, but for a test.
pub type LookUp = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Found> + Send>> + Send + Sync>;

/// A name under Arena's host, looked for at Arena's own address when this computer does not know it.
#[derive(Clone)]
pub struct AtArena {
    name: Arc<str>,
    arena: Arc<str>,
    look_up: LookUp,
    /// The last look-up of the name ended at Arena's address.
    used: Arc<AtomicBool>,
}

impl AtArena {
    /// For `name`, when it is a true subdomain of `arena`, itself a name; `None` for any other.
    pub fn new(name: &str, arena: &str) -> Option<Self> {
        let (name, arena) = (name.to_ascii_lowercase(), arena.to_ascii_lowercase());
        let under = name.strip_suffix(&arena).is_some_and(|s| s.len() > 1 && s.ends_with('.'));
        if !under || arena.is_empty() || arena.starts_with('[') || arena.parse::<IpAddr>().is_ok() {
            return None;
        }
        let look_up: LookUp = Arc::new(|host| Box::pin(system(host)));
        Some(AtArena { name: name.into(), arena: arena.into(), look_up, used: Arc::default() })
    }

    /// The same, its names looked up by `look_up`: a test's stand-in for the system's.
    pub fn looked_up_by(mut self, look_up: LookUp) -> Self {
        self.look_up = look_up;
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the last connection was sent to Arena's address, this computer not knowing the name.
    pub fn used(&self) -> bool {
        self.used.load(Ordering::SeqCst)
    }

    /// Whether a connection made now would go to Arena's address: the name cannot be looked up, and Arena's can.
    pub async fn needed(&self) -> bool {
        self.found().await.is_ok_and(|(_, at_arena)| at_arena)
    }

    /// The name's own addresses, else Arena's (`true`); when neither is known, why the name is not.
    async fn found(&self) -> std::io::Result<(Vec<SocketAddr>, bool)> {
        let why = match some((self.look_up)(self.name.to_string()).await, &self.name) {
            Ok(own) => return Ok((own, false)),
            Err(why) => why,
        };
        match some((self.look_up)(self.arena.to_string()).await, &self.arena) {
            Ok(arenas) => Ok((arenas, true)),
            Err(_) => Err(why),
        }
    }

    /// A client that finds the name so, trusting what [`crate::client`] trusts.
    pub fn client(&self, ca: Option<&Path>) -> Result<reqwest::Client, NetError> {
        // What the one before it did says nothing of this one.
        self.used.store(false, Ordering::SeqCst);
        crate::builder(ca)?
            .cookie_store(false)
            .https_only(true)
            .dns_resolver(Arc::new(self.clone()))
            .build()
            .map_err(|e| NetError::Other(e.to_string()))
    }
}

impl std::fmt::Debug for AtArena {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtArena").field("name", &self.name).field("arena", &self.arena).finish_non_exhaustive()
    }
}

/// No address is no answer either.
fn some(found: Found, host: &str) -> Found {
    let why = match found {
        Ok(a) if !a.is_empty() => return Ok(a),
        Ok(_) => format!("{host} resolves to no address"),
        Err(e) => e.to_string(),
    };
    // In the words `explain` knows a name's failure by.
    Err(std::io::Error::other(format!("dns error: failed to lookup address information: {why}")))
}

async fn system(host: String) -> Found {
    tokio::task::spawn_blocking(move || (host.as_str(), 0u16).to_socket_addrs().map(Iterator::collect))
        .await
        .map_err(std::io::Error::other)?
}

impl Resolve for AtArena {
    fn resolve(&self, name: Name) -> Resolving {
        let me = self.clone();
        let host = name.as_str().to_ascii_lowercase();
        Box::pin(async move {
            // Any other (the proxy's own, one a redirect names) is looked up as ever.
            if host != *me.name {
                let found = some((me.look_up)(host.clone()).await, &host)?;
                return Ok(Box::new(found.into_iter()) as Addrs);
            }
            let found = me.found().await;
            me.used.store(matches!(found, Ok((_, true))), Ordering::SeqCst);
            Ok(Box::new(found?.0.into_iter()) as Addrs)
        })
    }
}
