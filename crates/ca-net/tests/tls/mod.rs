//! A server with one of the test certificates (`../certs`), for the tests that need real TLS on a local port.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";

pub fn certs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/certs")
}

pub fn pem(name: &str) -> Vec<u8> {
    std::fs::read(certs().join(name)).unwrap()
}

/// A server with one of the test certificates: it answers every request by `answer`, and counts the bytes it was sent
/// after the handshake.
pub struct Server {
    pub at: SocketAddr,
    pub heard: Arc<AtomicUsize>,
    pub said: Arc<std::sync::Mutex<Vec<String>>>,
    /// The name each connection that was made asked for (SNI).
    pub named: Arc<std::sync::Mutex<Vec<String>>>,
}

pub async fn serve(cert: &str, answer: &'static str) -> Server {
    let chain = CertificateDer::pem_slice_iter(&pem(&format!("{cert}.pem"))).collect::<Result<Vec<_>, _>>().unwrap();
    let key = PrivateKeyDer::from_pem_slice(&pem(&format!("{cert}.key"))).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(ca_net::way::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .unwrap();
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let at = listener.local_addr().unwrap();
    let (heard, said) = (Arc::new(AtomicUsize::new(0)), Arc::new(std::sync::Mutex::new(Vec::new())));
    let named = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (h, s, sni) = (heard.clone(), said.clone(), named.clone());
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (tls, h, s, sni) = (tls.clone(), h.clone(), s.clone(), sni.clone());
            tokio::spawn(async move {
                let Ok(mut line) = tls.accept(sock).await else { return };
                sni.lock().unwrap().push(line.get_ref().1.server_name().unwrap_or_default().to_string());
                let mut had = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = line.read(&mut buf).await {
                    if n == 0 {
                        return;
                    }
                    h.fetch_add(n, Ordering::SeqCst);
                    had.extend_from_slice(&buf[..n]);
                    if had.windows(4).any(|w| w == b"\r\n\r\n") {
                        s.lock().unwrap().push(String::from_utf8_lossy(&had).into_owned());
                        had.clear();
                        if line.write_all(answer.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    Server { at, heard, said, named }
}
