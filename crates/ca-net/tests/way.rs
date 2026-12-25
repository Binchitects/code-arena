//! An Arena reached another way (`ca_net::way`): a name that resolves nowhere is reached by the address given for it
//! and the certificate still checked for the name. The certificates are `certs/`, made once by `certs/make.sh`.
#![allow(clippy::unwrap_used)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ca_net::NetError;
use ca_net::way::{Roots, System, Way, client_for, client_for_with_cookies};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn certs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/certs")
}

fn pem(name: &str) -> Vec<u8> {
    std::fs::read(certs().join(name)).unwrap()
}

/// A server with one of the test certificates: it answers every request by `answer`, and counts the bytes it was sent
/// after the handshake.
struct Server {
    at: SocketAddr,
    heard: Arc<AtomicUsize>,
    said: Arc<std::sync::Mutex<Vec<String>>>,
}

async fn serve(cert: &str, answer: &'static str) -> Server {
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
    let (h, s) = (heard.clone(), said.clone());
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (tls, h, s) = (tls.clone(), h.clone(), s.clone());
            tokio::spawn(async move {
                let Ok(mut line) = tls.accept(sock).await else { return };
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
    Server { at, heard, said }
}

const OK: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";

/// The way to the made-up Arena at this computer, trusting `ca` alone.
fn way(ca: Option<&str>) -> Way {
    let here = IpAddr::V4(Ipv4Addr::LOCALHOST);
    Way {
        system: System::Read(Arc::default()),
        ca: ca.map(pem),
        addresses: vec![("arena.invalid".into(), here), ("gateway.arena.invalid".into(), here)],
    }
}

#[tokio::test]
async fn a_name_that_resolves_nowhere_is_reached_by_its_address_and_checked_by_its_name() {
    let s = serve("arena", OK).await;
    let c = client_for(&way(Some("ca.pem"))).unwrap();
    for name in ["arena.invalid", "gateway.arena.invalid"] {
        let res = c.get(format!("https://{name}:{}/api/info", s.at.port())).send().await.unwrap();
        assert_eq!((res.status().as_u16(), res.text().await.unwrap().as_str()), (200, "ok"));
        // The request names the Arena, not the address.
        let asked = s.said.lock().unwrap().pop().unwrap();
        assert!(asked.to_ascii_lowercase().contains(&format!("host: {name}:{}", s.at.port())), "{asked}");
    }
    assert!(client_for_with_cookies(&way(Some("ca.pem"))).is_ok());
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused_before_a_byte_of_the_request() {
    let s = serve("other-name", OK).await;
    let err = client_for(&way(Some("ca.pem")))
        .unwrap()
        .get(format!("https://arena.invalid:{}/", s.at.port()))
        .send()
        .await
        .unwrap_err();
    assert!(matches!(ca_net::explain(&err), NetError::Certificate { host } if host == "arena.invalid"), "{err:?}");
    assert_eq!(s.heard.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_ca_nobody_trusts_is_refused_before_a_byte_of_the_request() {
    let s = serve("other-ca-arena", OK).await;
    let err = client_for(&way(Some("ca.pem")))
        .unwrap()
        .get(format!("https://arena.invalid:{}/", s.at.port()))
        .send()
        .await
        .unwrap_err();
    assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{err:?}");
    assert_eq!(s.heard.load(Ordering::SeqCst), 0);
    // With that CA it goes on: the refusal was the CA's alone.
    let c = client_for(&way(Some("other-ca.pem"))).unwrap();
    assert!(c.get(format!("https://arena.invalid:{}/", s.at.port())).send().await.is_ok());
}

#[tokio::test]
async fn a_redirect_is_not_followed_and_http_is_refused() {
    let s =
        serve("arena", "HTTP/1.1 302 Found\r\nlocation: https://gateway.arena.invalid/x\r\ncontent-length: 0\r\n\r\n")
            .await;
    let c = client_for(&way(Some("ca.pem"))).unwrap();
    let res = c.get(format!("https://arena.invalid:{}/", s.at.port())).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 302);
    assert_eq!(s.said.lock().unwrap().len(), 1);
    let err = c.get(format!("http://arena.invalid:{}/", s.at.port())).send().await.unwrap_err();
    assert!(err.is_builder(), "{err:?}");
}

/// A folder laid out as Android's: names of a hash and `.0`, each a PEM with words after it.
fn folder(good: &[&str], spoilt: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (i, name) in good.iter().enumerate() {
        let mut text = pem(name);
        text.extend_from_slice(b"Certificate:\n    Data:\n        Version: 3 (0x2)\n");
        std::fs::write(dir.path().join(format!("0{i}abcdef.0")), text).unwrap();
    }
    if spoilt {
        let half = "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgI=\n-----END CERTIFICATE-----\n";
        std::fs::write(dir.path().join("ffffffff.0"), half).unwrap();
        std::fs::write(dir.path().join("eeeeeeee.0"), "-----BEGIN CERTIFICATE-----\n!!!!\n").unwrap();
    }
    dir
}

#[tokio::test]
async fn a_folder_gives_its_good_certificates_and_a_spoilt_one_is_left_out() {
    let s = serve("arena", OK).await;
    let dir = folder(&["ca.pem", "other-ca.pem"], true);
    let roots = Roots::read(&[PathBuf::from("/no/such/folder"), dir.path().into()]);
    assert_eq!((roots.len(), roots.none.as_deref()), (2, None));
    assert!(roots.spoilt >= 1, "{roots:?}");
    let c = client_for(&Way { system: System::Read(Arc::new(roots)), ca: None, ..way(None) }).unwrap();
    assert!(c.get(format!("https://arena.invalid:{}/", s.at.port())).send().await.is_ok());
}

#[test]
fn an_empty_and_a_missing_folder_are_said() {
    let empty = tempfile::tempdir().unwrap();
    let said = Roots::read(&[empty.path().into(), PathBuf::from("/no/such/folder")]);
    assert!(said.is_empty());
    let why = said.none.unwrap();
    assert!(why.contains("no certificate in it") && why.contains("/no/such/folder"), "{why}");
    assert!(Roots::read(&[folder(&[], true).path().into()]).none.is_some());
    assert!(Roots::read(&[]).none.is_some());
}

#[test]
fn a_ca_that_holds_no_certificate_is_refused() {
    let with = |ca: &[u8]| client_for(&Way { ca: Some(ca.to_vec()), ..Way::default() });
    assert!(with(b"no certificate").is_err());
    assert!(with(&pem("ca.pem")).is_ok());
}
