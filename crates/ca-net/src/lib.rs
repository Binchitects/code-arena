//! The HTTP client every part of Code Arena uses: the system's CAs and the company's (`--ca`), TCP keep-alive so a
//! server gone without a word is found out, Code Arena's User-Agent, and errors in words a person can act on.

pub mod at_arena;
pub mod fetch;
pub mod guarded;
pub mod own;
pub mod way;

use std::path::Path;
use std::time::Duration;

/// Why a request did not get an answer, said plainly.
#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("the certificate of {host} is not trusted: give the company's CA with --ca (or ARENA_CA_CERT)")]
    Certificate { host: String },
    #[error("the name in {url} does not resolve: check the address, the VPN and DNS")]
    Resolve { url: String },
    #[error("{url} did not answer in time")]
    Timeout { url: String },
    #[error("{url} could not be reached: {message}")]
    Connect { url: String, message: String },
    #[error(
        "the CA file {path} could not be read: {message}. Give it again with code-arena login --ca PATH (Code Arena keeps its own copy from then on), or ARENA_CA_CERT=PATH for one run"
    )]
    CaFile { path: String, message: String },
    #[error("{0}")]
    Other(String),
}

/// A client for an Arena and its gateway: the extra CA trusted besides the system's.
///
/// Within one async runtime every caller trusting the same CAs gets the same client, so its connections are shared:
/// the Arena's calls, the gateway's and Laya's reuse one another's open connection rather than each making its own
/// (a TCP and TLS handshake, and the system's CAs read again). A connection belongs to the runtime that made it, so
/// another runtime (a test's, the window's driver) gets a client of its own; outside any runtime one is made afresh.
pub fn client(ca: Option<&Path>) -> Result<reqwest::Client, NetError> {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return fresh(ca) };
    // The CA's bytes, not its path: a CA kept again under the same name is trusted as it now is.
    let pem = match ca {
        Some(path) => Some(
            std::fs::read(path)
                .map_err(|e| NetError::CaFile { path: path.display().to_string(), message: e.to_string() })?,
        ),
        None => None,
    };
    let key = (rt.id(), pem);
    let mut kept = SHARED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, c)) = kept.iter().find(|(k, _)| *k == key) {
        return Ok(c.clone());
    }
    let c = fresh(ca)?;
    // Runtimes that have ended leave their clients behind: a few are kept, the oldest let go first.
    if kept.len() >= SHARED_MAX {
        kept.remove(0);
    }
    kept.push((key, c.clone()));
    Ok(c)
}

type SharedKey = (tokio::runtime::Id, Option<Vec<u8>>);

static SHARED: std::sync::Mutex<Vec<(SharedKey, reqwest::Client)>> = std::sync::Mutex::new(Vec::new());
const SHARED_MAX: usize = 8;

fn fresh(ca: Option<&Path>) -> Result<reqwest::Client, NetError> {
    builder(ca).map(|b| b.cookie_store(false)).and_then(|b| b.build().map_err(|e| NetError::Other(e.to_string())))
}

/// One with its own cookies, for a password sign-in that lives only as long as it.
pub fn client_with_cookies(ca: Option<&Path>) -> Result<reqwest::Client, NetError> {
    builder(ca).map(|b| b.cookie_store(true)).and_then(|b| b.build().map_err(|e| NetError::Other(e.to_string())))
}

/// The CA file read as every request will read it: `Err` says which file and why when it cannot be trusted.
pub fn check_ca(path: &Path) -> Result<(), NetError> {
    builder(Some(path)).map(|_| ())
}

pub(crate) fn builder(ca: Option<&Path>) -> Result<reqwest::ClientBuilder, NetError> {
    let mut b = reqwest::Client::builder()
        .user_agent(ca_core::user_agent())
        .connect_timeout(Duration::from_secs(15))
        // A probe after 30 s of quiet: a server that went away (a laptop asleep, a VPN changed) is found out in about
        // a minute and a half rather than never.
        .tcp_keepalive(Duration::from_secs(30))
        .use_rustls_tls();
    if let Some(path) = ca {
        let pem = std::fs::read(path)
            .map_err(|e| NetError::CaFile { path: path.display().to_string(), message: e.to_string() })?;
        let certs = certs_of(&pem).map_err(|message| NetError::CaFile { path: path.display().to_string(), message })?;
        for c in certs {
            b = b.add_root_certificate(c);
        }
    }
    Ok(b)
}

/// The certificates of a CA's PEM, or why there is none.
fn certs_of(pem: &[u8]) -> Result<Vec<reqwest::Certificate>, String> {
    let certs = reqwest::Certificate::from_pem_bundle(pem).map_err(|e| e.to_string())?;
    if certs.is_empty() { Err("it holds no certificate".into()) } else { Ok(certs) }
}

/// A transport error in words: a certificate, a name, a timeout, a refused connection.
pub fn explain(e: &reqwest::Error) -> NetError {
    let url = e.url().map(|u| u.as_str().to_string()).unwrap_or_default();
    let host = e.url().and_then(|u| u.host_str()).unwrap_or_default().to_string();
    let chain = chain_text(e);
    if e.is_timeout() {
        return NetError::Timeout { url };
    }
    let lower = chain.to_ascii_lowercase();
    if lower.contains("certificate") || lower.contains("unknownissuer") || lower.contains("invalid peer") {
        return NetError::Certificate { host };
    }
    if lower.contains("dns error") || lower.contains("failed to lookup") || lower.contains("name or service not known")
    {
        return NetError::Resolve { url };
    }
    NetError::Connect { url, message: chain }
}

fn chain_text(e: &dyn std::error::Error) -> String {
    let mut parts = vec![e.to_string()];
    let mut cur = e.source();
    while let Some(s) = cur {
        let t = s.to_string();
        if !parts.iter().any(|p| p.contains(&t)) {
            parts.push(t);
        }
        cur = s.source();
    }
    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sends_its_user_agent() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::header("user-agent", ca_core::user_agent().as_str()))
            .respond_with(wiremock::ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let res = client(None).expect("client").get(server.uri()).send().await.expect("answers");
        assert_eq!(res.status(), 200);
    }

    /// Two clients asked for in one runtime send over one connection: the second request does not connect again.
    #[tokio::test]
    async fn clients_in_one_runtime_share_their_connections() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = accepted.clone();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            while let Ok((mut sock, _)) = listener.accept().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = sock.read(&mut buf).await {
                        if n == 0 || sock.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok").await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        for _ in 0..2 {
            let res = client(None).expect("client").get(&url).send().await.expect("answers");
            assert_eq!(res.text().await.expect("body"), "ok");
        }
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_ca_file_that_is_not_there_is_said() {
        let err = client(Some(Path::new("/no/such/ca.crt"))).expect_err("fails");
        assert!(matches!(err, NetError::CaFile { .. }));
    }

    // macOS does not refuse a connection to a port bound but not listened on: it lets it time out.
    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn a_refused_connection_is_said() {
        // A port that is ours but never listened on: the kernel refuses whoever knocks, and while the socket is held
        // no one else can take the port and answer (a port bound and let go could be).
        let held = tokio::net::TcpSocket::new_v4().expect("socket");
        held.bind("127.0.0.1:0".parse().expect("addr")).expect("bind");
        let port = held.local_addr().expect("addr").port();
        let err =
            client(None).expect("client").get(format!("http://127.0.0.1:{port}/")).send().await.expect_err("refused");
        drop(held);
        assert!(matches!(explain(&err), NetError::Connect { .. }), "{:?}", explain(&err));
    }
}
