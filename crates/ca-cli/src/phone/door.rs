//! The way in: the listeners on the computer's private addresses, TLS 1.3 with the computer's own key, and signing in,
//! with the limits of `wire::limits` before a phone is known. What gets through is a [`Line`]. Nothing listens yet.

use std::sync::Arc;

use ca_phone::wire::names::{Message, Right};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use serde_json::Value;

/// A phone that signed in, for as long as its line is up.
#[derive(Clone)]
pub struct Line {
    /// Its number, used once in the process' life.
    pub number: u64,
    /// The phone's id (`wire::keys::phone_id`) and the name it was paired under.
    pub id: String,
    pub name: String,
    /// Its key "yes", which every yes is checked by (SPKI in DER).
    pub yes: Vec<u8>,
    /// The random number of this line, and the SHA-256 of the computer's public key: both are in the bytes of a yes.
    pub nonce: [u8; 32],
    pub computer: [u8; 32],
    /// The lines to the phone, in their order. A phone too slow for them is told `behind` (`serve`).
    out: tokio::sync::mpsc::Sender<Arc<str>>,
}

/// What the door tells the process.
pub enum Came {
    /// A phone is in; what it may do.
    In(Line, Right),
    /// What it said, read and let through (`passes::for_phone`).
    Said(u64, &'static Message, Value),
    Gone(u64),
}

/// TLS as every phone meets it: 1.3 alone, `ring`, no certificate asked for.
pub fn tls(
    certificate: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
) -> Result<rustls::ServerConfig, rustls::Error> {
    rustls::ServerConfig::builder_with_provider(ca_net::way::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key.into())
}

/// The connection as it is read and written once TLS stands.
pub type Secured = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
