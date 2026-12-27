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

use rustls::RootCertStore;
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;

use crate::NetError;
use crate::own::Exactly;

/// How a client finds and trusts its server.
#[derive(Debug, Clone, Default)]
pub struct Way {
    pub system: System,
    /// One CA more, as PEM: many Arenas have a CA of their own. A certificate in it that is not marked as a CA, or
    /// whose time is over or has not come, vouches for nothing.
    pub ca: Option<Vec<u8>>,
    /// A server's own certificate (DER) that counts as exactly that one: see [`crate::own`]. It vouches for no other.
    pub own: Option<Vec<u8>>,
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
    certs: Vec<CertificateDer<'static>>,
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
                let good = RootCertStore::empty().add(cert.clone()).is_ok();
                if good && reqwest::Certificate::from_der(&cert).is_ok() {
                    certs.push(cert);
                } else {
                    spoilt += 1;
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
    if way.own.is_some() {
        // reqwest has no word for one certificate alone: it is given the whole.
        b = b.use_preconfigured_tls(tls(way)?);
    } else {
        if let System::Read(roots) = &way.system {
            // Else reqwest adds this system's own store to them.
            b = b.tls_built_in_root_certs(false);
            for c in &roots.certs {
                b = b.add_root_certificate(reqwest::Certificate::from_der(c).map_err(other)?);
            }
        }
        if let Some(pem) = &way.ca {
            for c in vouching(pem)? {
                b = b.add_root_certificate(reqwest::Certificate::from_der(&c).map_err(other)?);
            }
        }
    }
    for (name, address) in &way.addresses {
        // Port 0: the port is the URL's.
        b = b.resolve(name, SocketAddr::new(*address, 0));
    }
    b.build().map_err(other)
}

fn other(e: impl std::fmt::Display) -> NetError {
    NetError::Other(e.to_string())
}

/// Of the certificates given as a CA, those that vouch for others now: marked as a CA, and within their two dates. The
/// usual check asks a root for neither. So a server's own certificate, given where a CA belongs, would vouch for
/// whatever its key signs, and a CA would do so long after its time. One that is left out here makes no root: what it
/// made is refused like that of a CA nobody knows.
fn vouching(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, NetError> {
    let given: Vec<_> = CertificateDer::pem_slice_iter(pem).collect::<Result<_, _>>().map_err(other)?;
    if given.is_empty() {
        return Err(NetError::Other("it holds no certificate".into()));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let now = i64::try_from(now).unwrap_or(i64::MAX);
    let vouches =
        |c: &CertificateDer<'_>| crate::own::read(c).is_some_and(|r| r.ca && (r.from..=r.until).contains(&now));
    Ok(given.into_iter().filter(vouches).collect())
}

/// Whom a client made for `way` trusts, as TLS alone: for a handshake that is only tried out, and for a client that
/// knows a server's own certificate.
pub fn tls(way: &Way) -> Result<rustls::ClientConfig, NetError> {
    let mut roots = RootCertStore::empty();
    match &way.system {
        System::Read(read) => drop(roots.add_parsable_certificates(read.certs.iter().cloned())),
        System::Own => drop(roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs)),
    }
    if let Some(pem) = &way.ca {
        for c in vouching(pem)? {
            roots.add(c).map_err(other)?;
        }
    }
    let crypto = crypto();
    let config = rustls::ClientConfig::builder_with_provider(crypto.clone())
        .with_safe_default_protocol_versions()
        .map_err(other)?;
    let mut config = match &way.own {
        None => config.with_root_certificates(roots).with_no_client_auth(),
        Some(own) => {
            // It says no when there is no root: then there is nobody else to be trusted.
            let others = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crypto.clone()).build().ok();
            config
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Exactly::new(own.clone(), others, crypto)))
                .with_no_client_auth()
        }
    };
    // As reqwest's own say them.
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

/// The cryptography of every TLS line Code Arena makes by itself (a phone's, a bare handshake): ring's, named so that no
/// line depends on what another part of the process installed.
// Marked as old by rustls since it has no post-quantum exchange. The other provider, aws-lc, is kept out of this
// program: it needs a C toolchain of its own for each system, Android among them.
#[allow(deprecated)]
pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
