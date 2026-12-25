//! A client that finds its server another way than the program's own ([`crate::client`]): with the certificates of a
//! folder in place of the system's store, one CA held as bytes, and an address of its own for a name. The Android app
//! needs all three: no library finds Android's store, its Arena's CA comes over a line and not in a file, and a
//! private Arena's names may be known on their own computer only.
//!
//! A client made by a [`Way`] asks for https and nothing else, follows no redirect (a key would go along) and takes no
//! proxy from the environment (through one, a name's own address would never be asked for). It is held by who asked
//! for it: it is not among the clients [`crate::client`] shares.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use crate::NetError;

/// How a client finds and trusts its server.
#[derive(Debug, Clone, Default)]
pub struct Way {
    pub system: System,
    /// One CA more, as PEM: many Arenas have a CA of their own.
    pub ca: Option<Vec<u8>>,
    /// Names reached by an address given here. The certificate is still asked for and checked by the name.
    pub addresses: Vec<(String, IpAddr)>,
}

/// The certificates every program of the system trusts.
#[derive(Debug, Clone, Default)]
pub enum System {
    /// As the libraries find them on this system (`SSL_CERT_FILE` and `SSL_CERT_DIR` among it).
    #[default]
    Own,
    /// Those read from a folder, and no others.
    Read(Arc<Roots>),
}

/// The certificates of a folder.
#[derive(Debug, Default)]
pub struct Roots {
    certs: Vec<reqwest::Certificate>,
    /// How many of the folder were no certificate that can be used: they are left out, the others are taken.
    pub spoilt: usize,
    /// Why there is none, when there is none.
    pub none: Option<String>,
}

impl Roots {
    /// The first of `folders` that gives one good certificate. Android's are `/apex/com.android.conscrypt/cacerts` and
    /// `/system/etc/security/cacerts`.
    pub fn read(folders: &[PathBuf]) -> Roots {
        let mut why: Vec<String> = Vec::new();
        for folder in folders {
            let found = rustls_native_certs::load_certs_from_paths(None, Some(folder));
            let mut spoilt = found.errors.len();
            let mut certs = Vec::new();
            for cert in found.certs {
                // The reader takes only the PEM apart, and one certificate rustls cannot use would refuse the whole
                // client: so each is tried by itself.
                let good = rustls::RootCertStore::empty().add(cert.clone()).is_ok();
                match reqwest::Certificate::from_der(&cert) {
                    Ok(c) if good => certs.push(c),
                    _ => spoilt += 1,
                }
            }
            if !certs.is_empty() {
                return Roots { certs, spoilt, none: None };
            }
            why.push(match found.errors.first() {
                Some(e) => format!("{}: {e}", folder.display()),
                None => format!("{}: no certificate in it", folder.display()),
            });
        }
        let none = if why.is_empty() { "no folder was named".to_string() } else { why.join("; ") };
        Roots { certs: Vec::new(), spoilt: 0, none: Some(none) }
    }

    /// How many good ones there are.
    pub fn len(&self) -> usize {
        self.certs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.certs.is_empty()
    }
}

/// A client for `way`, without cookies.
pub fn client_for(way: &Way) -> Result<reqwest::Client, NetError> {
    build(way, false)
}

/// A client for `way` with its own cookies, for a password sign-in that lives only as long as it.
pub fn client_for_with_cookies(way: &Way) -> Result<reqwest::Client, NetError> {
    build(way, true)
}

fn build(way: &Way, cookies: bool) -> Result<reqwest::Client, NetError> {
    let mut b = crate::builder(None)?
        .cookie_store(cookies)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if let System::Read(roots) = &way.system {
        // Else reqwest adds this system's own store to them.
        b = b.tls_built_in_root_certs(false);
        for c in &roots.certs {
            b = b.add_root_certificate(c.clone());
        }
    }
    if let Some(pem) = &way.ca {
        for c in crate::certs_of(pem).map_err(NetError::Other)? {
            b = b.add_root_certificate(c);
        }
    }
    for (name, address) in &way.addresses {
        // Port 0: the port is the URL's.
        b = b.resolve(name, SocketAddr::new(*address, 0));
    }
    b.build().map_err(|e| NetError::Other(e.to_string()))
}

/// The cryptography of every TLS line Code Arena makes by itself (a phone's, a bare handshake): ring's, named so that no
/// line depends on what another part of the process installed.
// Marked as old by rustls since it has no post-quantum exchange. The other provider, aws-lc, is kept out of this
// program: it needs a C toolchain of its own for each system, Android among them.
#[allow(deprecated)]
pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
