//! An Arena reached another way (`ca_net::way`): a name that resolves nowhere is reached by the address given for it
//! and the certificate still checked for the name. The certificates are `certs/`, made once by `certs/make.sh`.
#![allow(clippy::unwrap_used)]

mod tls;

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use ca_net::NetError;
use ca_net::way::{Roots, System, Way, client_for, client_for_with_cookies};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;
use tls::{OK, pem, serve};

/// The way to the made-up Arena at this computer, trusting `ca` alone.
fn way(ca: Option<&str>) -> Way {
    let here = IpAddr::V4(Ipv4Addr::LOCALHOST);
    Way {
        system: System::Read(Arc::default()),
        ca: ca.map(pem),
        own: None,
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
        assert_eq!(s.named.lock().unwrap().last().unwrap(), name);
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

/// Arena's own certificate given where a CA belongs: what its key made is not taken, as it is marked as no CA. Else
/// whoever took that key off the server would make certificates for it for ever, with names and dates of their choice.
#[tokio::test]
async fn a_certificate_that_is_no_ca_vouches_for_nothing() {
    for tls12 in [false, true] {
        let s = tls::serve_as("by-arena", "by-arena", tls12, OK).await;
        let err = client_for(&way(Some("arena.pem")))
            .unwrap()
            .get(format!("https://arena.invalid:{}/", s.at.port()))
            .send()
            .await
            .expect_err("a certificate made by one that is no CA was taken");
        assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{err:?}");
        assert_eq!(s.heard.load(Ordering::SeqCst), 0);
    }
    // The handshake that is only tried out says the same.
    assert!(shakes(&way(Some("arena.pem")), "by-arena").await.is_err());
    assert!(shakes(&way(Some("ca.pem")), "arena").await.is_ok());
}

/// A CA whose time is over vouches for nothing any more, though what it made is good by its own dates.
#[tokio::test]
async fn a_ca_whose_time_is_over_vouches_for_nothing() {
    let s = serve("old-ca-arena", OK).await;
    let err = client_for(&way(Some("old-ca.pem")))
        .unwrap()
        .get(format!("https://arena.invalid:{}/", s.at.port()))
        .send()
        .await
        .expect_err("a certificate of a CA whose time is over was taken");
    assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{err:?}");
    assert_eq!(s.heard.load(Ordering::SeqCst), 0);
    assert!(shakes(&way(Some("old-ca.pem")), "old-ca-arena").await.is_err());
}

/// One handshake with a server that shows `cert`, made as `ca_net::way::tls` trusts.
async fn shakes(way: &Way, cert: &str) -> std::io::Result<()> {
    let s = serve(cert, OK).await;
    let config = ca_net::way::tls(way).unwrap();
    let name = rustls::pki_types::ServerName::try_from("arena.invalid").unwrap();
    let sock = tokio::net::TcpStream::connect(s.at).await?;
    tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, sock).await.map(drop)
}

/// The way there with a server's own certificate given for it, and no CA.
fn way_own(own: &str) -> Way {
    Way { own: Some(CertificateDer::from_pem_slice(&pem(own)).unwrap().to_vec()), ..way(None) }
}

/// Why the usual check is not enough: a self-signed certificate as openssl makes it is marked as a CA, and is refused
/// as a server's own though it is among the roots.
#[tokio::test]
async fn a_certificate_marked_as_a_ca_is_refused_as_a_servers_own_by_the_usual_check() {
    let s = serve("own-default", OK).await;
    let url = format!("https://arena.invalid:{}/", s.at.port());
    let err = client_for(&way(Some("own-default.pem"))).unwrap().get(&url).send().await.unwrap_err();
    assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{err:?}");
    assert!(format!("{err:?}").contains("CaUsedAsEndEntity"), "{err:?}");
    assert_eq!(s.heard.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_servers_own_certificate_counts_as_exactly_that_one() {
    for own in ["own", "own-default"] {
        let s = serve(own, OK).await;
        let file = format!("{own}.pem");
        for client in [client_for(&way_own(&file)).unwrap(), client_for_with_cookies(&way_own(&file)).unwrap()] {
            for name in ["arena.invalid", "gateway.arena.invalid"] {
                let res = client.get(format!("https://{name}:{}/", s.at.port())).send().await.unwrap();
                assert_eq!(res.text().await.unwrap(), "ok");
            }
        }
        // Its names are asked: a third one is not served by it.
        let mut to = way_own(&file);
        to.addresses.push(("elsewhere.invalid".into(), IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let url = format!("https://elsewhere.invalid:{}/", s.at.port());
        let err = client_for(&to).unwrap().get(url).send().await.unwrap_err();
        assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{err:?}");
    }
}

/// Another one with the same names, one that is over, one that is not good yet, and one of the two names alone: each is
/// refused before a byte of the request, though it is the very one that was given in the last three.
#[tokio::test]
async fn another_certificate_or_one_that_is_not_right_itself_is_refused() {
    for (serves, given, name) in [
        ("own-other", "own.pem", "arena.invalid"),
        ("own-expired", "own-expired.pem", "arena.invalid"),
        ("own-early", "own-early.pem", "arena.invalid"),
        ("own-one-name", "own-one-name.pem", "gateway.arena.invalid"),
        // It is a CA by its mark, and is no root for that.
        ("arena", "own-default.pem", "arena.invalid"),
    ] {
        let s = serve(serves, OK).await;
        let url = format!("https://{name}:{}/", s.at.port());
        let err = client_for(&way_own(given)).unwrap().get(url).send().await.unwrap_err();
        assert!(matches!(ca_net::explain(&err), NetError::Certificate { .. }), "{serves}: {err:?}");
        assert_eq!(s.heard.load(Ordering::SeqCst), 0, "{serves}");
    }
}

/// A server that shows the certificate and does not hold its key: the handshake's signature is another key's.
#[tokio::test]
async fn who_shows_the_certificate_without_its_key_is_refused() {
    for tls12 in [false, true] {
        let s = tls::serve_as("own", "own-other", tls12, OK).await;
        let url = format!("https://arena.invalid:{}/", s.at.port());
        let err = client_for(&way_own("own.pem")).unwrap().get(url).send().await.unwrap_err();
        assert!(format!("{err:?}").contains("BadSignature"), "{err:?}");
        assert_eq!(s.heard.load(Ordering::SeqCst), 0);
    }
    // With its key it is let in by the older TLS too.
    let s = tls::serve_as("own", "own", true, OK).await;
    let url = format!("https://arena.invalid:{}/", s.at.port());
    assert!(client_for(&way_own("own.pem")).unwrap().get(url).send().await.is_ok());
}

/// Beside one server's own certificate the system's still count: an Arena may get a certificate everybody knows.
#[tokio::test]
async fn beside_it_the_systems_certificates_still_count() {
    let s = serve("arena", OK).await;
    let dir = folder(&["ca.pem"], false);
    let system = System::Read(Arc::new(Roots::read(&[dir.path().into()])));
    let c = client_for(&Way { system, ..way_own("own.pem") }).unwrap();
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
