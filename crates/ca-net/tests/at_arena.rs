//! A service of an Arena with a name of its own (`ca_net::at_arena`): the name is looked up by a stand-in, never by
//! the system, and served with real TLS on a local port. The Arena is `arena.invalid`, the service
//! `gateway.arena.invalid`, as the certificates of `certs/` name them.
#![allow(clippy::unwrap_used)]

mod tls;

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use ca_net::NetError;
use ca_net::at_arena::{AtArena, Found, LookUp};
use tls::{OK, certs, serve};

const ARENA: &str = "arena.invalid";
const NAME: &str = "gateway.arena.invalid";
const KEY: &str = "sk-fake-test-key";
/// As `OK`, and the connection is not kept: the next request makes another.
const ONCE: &str = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok";

/// The names a computer knows, and those it was asked for.
#[derive(Clone, Default)]
struct Names {
    known: Arc<Mutex<HashMap<String, Ipv4Addr>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Names {
    fn of(known: &[&str]) -> Names {
        let n = Names::default();
        for k in known {
            n.learn(k, Ipv4Addr::LOCALHOST);
        }
        n
    }

    fn learn(&self, name: &str, at: Ipv4Addr) {
        self.known.lock().unwrap().insert(name.into(), at);
    }

    fn look_up(&self) -> LookUp {
        let me = self.clone();
        Arc::new(move |host| {
            me.asked.lock().unwrap().push(host.clone());
            let found = me.known.lock().unwrap().get(&host).copied();
            Box::pin(async move {
                found.map(|ip| vec![SocketAddr::from((ip, 0))]).ok_or_else(|| std::io::Error::other("nobody knows it"))
            })
        })
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn at_arena(names: &Names) -> AtArena {
    AtArena::new(NAME, ARENA).unwrap().looked_up_by(names.look_up())
}

fn client(at: &AtArena, ca: &str) -> reqwest::Client {
    at.client(Some(&certs().join(ca))).unwrap()
}

async fn ask(c: &reqwest::Client, url: &str) -> Result<String, NetError> {
    let res = c.get(url).bearer_auth(KEY).send().await.map_err(|e| ca_net::explain(&e))?;
    Ok(res.text().await.unwrap())
}

/// Whether the environment's proxy would take the requests: it is asked for by name, and no local port is reached.
fn proxied() -> bool {
    let yes = ca_net::fetch::proxied();
    if yes {
        eprintln!("skipped: the environment names a proxy");
    }
    yes
}

#[tokio::test]
async fn a_name_this_computer_does_not_know_is_reached_at_arenas_address_by_its_own_name() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    let names = Names::of(&[ARENA]);
    let at = at_arena(&names);
    assert!(at.needed().await);
    assert!(!at.used(), "asking is not using");
    assert_eq!(names.asked(), [NAME, ARENA]);
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    assert!(at.used());
    assert_eq!(names.asked(), [NAME, ARENA]);
    // TLS and the request name the service, not Arena and not the address.
    assert_eq!(*s.named.lock().unwrap(), [NAME]);
    let said = s.said.lock().unwrap().pop().unwrap().to_ascii_lowercase();
    assert!(said.contains(&format!("host: {NAME}:{}", s.at.port())) && said.contains(KEY), "{said}");
}

#[tokio::test]
async fn a_certificate_for_another_name_or_of_a_ca_not_trusted_gets_no_byte_of_the_key() {
    if proxied() {
        return;
    }
    for cert in ["other-name", "other-ca-arena"] {
        let s = serve(cert, OK).await;
        let at = at_arena(&Names::of(&[ARENA]));
        let err = ask(&client(&at, "ca.pem"), &format!("https://{NAME}:{}/mcp", s.at.port())).await.unwrap_err();
        assert!(matches!(&err, NetError::Certificate { host } if host == NAME), "{cert}: {err:?}");
        assert!(at.used());
        assert_eq!(s.heard.load(Ordering::SeqCst), 0, "{cert}");
    }
}

#[tokio::test]
async fn a_name_that_is_known_is_used_and_arenas_address_not_asked() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    let names = Names::of(&[NAME, ARENA]);
    let at = at_arena(&names);
    assert!(!at.needed().await);
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    assert!(!at.used());
    assert_eq!(names.asked(), [NAME, NAME], "Arena's own name was never looked up");
}

#[tokio::test]
async fn a_name_that_becomes_known_is_used_from_the_next_connection_on() {
    if proxied() {
        return;
    }
    let s = serve("arena", ONCE).await;
    let names = Names::of(&[ARENA]);
    let at = at_arena(&names);
    let c = client(&at, "ca.pem");
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&c, &url).await.unwrap(), "ok");
    assert!(at.used());
    names.learn(NAME, Ipv4Addr::LOCALHOST);
    names.asked();
    assert_eq!(ask(&c, &url).await.unwrap(), "ok");
    assert!(!at.used());
    assert_eq!(names.asked(), [NAME]);
}

#[tokio::test]
async fn with_neither_known_the_error_is_the_names_own() {
    if proxied() {
        return;
    }
    let names = Names::default();
    let at = at_arena(&names);
    assert!(!at.needed().await);
    let url = format!("https://{NAME}/mcp");
    let err = ask(&client(&at, "ca.pem"), &url).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("the name in {url} does not resolve: check the address, the VPN and DNS"),
        "{err:?}"
    );
    assert!(!at.used());
}

#[tokio::test]
async fn http_is_not_spoken_even_when_a_redirect_asks_for_it() {
    if proxied() {
        return;
    }
    let names = Names::of(&[ARENA]);
    let at = at_arena(&names);
    let c = client(&at, "ca.pem");
    let err = c.get(format!("http://{NAME}/mcp")).bearer_auth(KEY).send().await.unwrap_err();
    assert!(err.is_builder(), "{err:?}");
    assert_eq!(names.asked(), [""; 0], "not even looked up");
    let s = serve(
        "arena",
        "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://gateway.arena.invalid/mcp\r\ncontent-length: 0\r\n\r\n",
    )
    .await;
    let err = c.get(format!("https://{NAME}:{}/mcp", s.at.port())).bearer_auth(KEY).send().await.unwrap_err();
    assert!(err.is_redirect(), "{err:?}");
    assert_eq!(names.asked(), [NAME, ARENA], "looked up for the first request alone");
}

#[tokio::test]
async fn no_other_name_is_sent_to_arenas_address() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    let names = Names::of(&[ARENA]);
    let at = at_arena(&names);
    let c = client(&at, "ca.pem");
    // A connection made at Arena's address is kept open, and is the name's alone.
    assert_eq!(ask(&c, &format!("https://{NAME}:{}/mcp", s.at.port())).await.unwrap(), "ok");
    let heard = s.heard.load(Ordering::SeqCst);
    names.asked();
    let url = format!("https://other.{ARENA}:{}/mcp", s.at.port());
    let err = ask(&c, &url).await.unwrap_err();
    assert!(matches!(err, NetError::Resolve { .. }), "{err:?}");
    assert_eq!(names.asked(), [format!("other.{ARENA}")]);
    assert_eq!(*s.named.lock().unwrap(), [NAME], "no connection under the other name");
    assert_eq!(s.heard.load(Ordering::SeqCst), heard, "and not a byte on the one kept");
}

/// A stand-in that answers `[]` for the names in `empty` and never answers for those in `silent`.
fn odd(names: &Names, empty: &'static [&'static str], silent: &'static [&'static str]) -> LookUp {
    let known = names.look_up();
    Arc::new(move |host: String| -> Pin<Box<dyn Future<Output = Found> + Send>> {
        if silent.contains(&host.as_str()) {
            return Box::pin(std::future::pending());
        }
        if empty.contains(&host.as_str()) {
            return Box::pin(async { Ok(Vec::new()) });
        }
        known(host)
    })
}

#[tokio::test]
async fn a_look_up_that_gives_no_address_is_one_that_failed() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    let names = Names::of(&[ARENA]);
    let at = AtArena::new(NAME, ARENA).unwrap().looked_up_by(odd(&names, &[NAME], &[]));
    assert!(at.needed().await);
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    assert!(at.used());
    // Arena's own with none either: the name's error, as with neither known.
    let at = AtArena::new(NAME, ARENA).unwrap().looked_up_by(odd(&names, &[NAME, ARENA], &[]));
    assert!(!at.needed().await);
    let err = ask(&client(&at, "ca.pem"), &url).await.unwrap_err();
    assert!(matches!(err, NetError::Resolve { .. }), "{err:?}");
    assert!(!at.used());
}

/// The time to connect (15 s) is the limit of a look-up too, as it is for the client all share; this test waits it out.
#[tokio::test]
async fn a_look_up_that_never_answers_ends_as_a_connection_that_took_too_long() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    for silent in [&[NAME][..], &[ARENA][..]] {
        let names = Names::of(&[ARENA]);
        let silent: &'static [&'static str] = silent;
        let at = AtArena::new(NAME, ARENA).unwrap().looked_up_by(odd(&names, &[], silent));
        let url = format!("https://{NAME}:{}/mcp", s.at.port());
        let c = client(&at, "ca.pem");
        let asked = tokio::time::timeout(std::time::Duration::from_secs(120), ask(&c, &url));
        let err = asked.await.unwrap().unwrap_err();
        assert!(matches!(err, NetError::Timeout { .. }), "{silent:?}: {err:?}");
        assert!(!at.used(), "{silent:?}");
    }
    assert_eq!(s.heard.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_client_asked_for_again_is_the_one_made_before_with_its_open_connection() {
    if proxied() {
        return;
    }
    let s = serve("arena", OK).await;
    let names = Names::of(&[ARENA]);
    let at = at_arena(&names);
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    names.asked();
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    assert_eq!(names.asked(), [""; 0], "no name was looked up again");
    assert_eq!(*s.named.lock().unwrap(), [NAME], "one connection");
    assert!(at.used(), "it is still the connection made at Arena's address");
}

/// A redirect to another host is followed as by any client, and the key does not go with it.
#[tokio::test]
async fn a_redirect_to_another_host_does_not_take_the_key_along() {
    if proxied() {
        return;
    }
    let other = serve("other-name", OK).await;
    let to = format!("https://elsewhere.invalid:{}/mcp", other.at.port());
    let answer: &'static str = Box::leak(
        format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n").into_boxed_str(),
    );
    let s = serve("arena", answer).await;
    let names = Names::of(&[ARENA, "elsewhere.invalid"]);
    let at = at_arena(&names);
    let url = format!("https://{NAME}:{}/mcp", s.at.port());
    assert_eq!(ask(&client(&at, "ca.pem"), &url).await.unwrap(), "ok");
    assert_eq!(names.asked(), [NAME, ARENA, "elsewhere.invalid"], "the other name is looked up as ever");
    assert!(s.said.lock().unwrap().pop().unwrap().contains(KEY), "the first was sent it");
    let said = other.said.lock().unwrap().pop().unwrap();
    assert!(!said.contains(KEY) && !said.to_ascii_lowercase().contains("authorization"), "{said}");
}

#[test]
fn it_is_for_a_true_subdomain_of_a_name_alone() {
    assert_eq!(AtArena::new("Tools.Arena.Invalid", "ARENA.invalid").unwrap().name(), "tools.arena.invalid");
    for (name, arena) in [
        (ARENA, ARENA),
        ("evilarena.invalid", ARENA),
        (".arena.invalid", ARENA),
        ("elsewhere.invalid", ARENA),
        ("arena.invalid.evil.invalid", ARENA),
        ("tools.10.0.0.5", "10.0.0.5"),
        ("tools.[::1]", "[::1]"),
        ("tools.", ""),
    ] {
        assert!(AtArena::new(name, arena).is_none(), "{name} under {arena}");
    }
}

/// With a proxy the name is the proxy's to look up: the request is given to it as before, and nothing is looked up
/// here but the proxy. (Run in a process of its own, as the proxy is read from the environment.)
#[test]
fn through_a_proxy_nothing_changes() {
    use std::io::{Read, Write};
    let proxy = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let to = format!("http://proxy.invalid:{}", proxy.local_addr().unwrap().port());
    let heard = std::thread::spawn(move || {
        let (mut sock, _) = proxy.accept().unwrap();
        let mut had = Vec::new();
        let mut buf = [0u8; 1024];
        while !had.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut buf).unwrap();
            assert!(n > 0, "the proxy was asked nothing");
            had.extend_from_slice(&buf[..n]);
        }
        sock.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n").unwrap();
        String::from_utf8_lossy(&had).into_owned()
    });
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    for v in ["HTTP_PROXY", "http_proxy", "https_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy"] {
        child.env_remove(v);
    }
    let out = child
        .env("HTTPS_PROXY", to)
        .args(["--exact", "the_proxied_part", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let heard = heard.join().unwrap();
    assert!(heard.starts_with(&format!("CONNECT {NAME}:443 ")) && !heard.contains(KEY), "{heard}");
}

#[tokio::test]
#[ignore = "run by through_a_proxy_nothing_changes, with a proxy in its environment"]
async fn the_proxied_part() {
    let names = Names::of(&[ARENA, "proxy.invalid"]);
    let at = at_arena(&names);
    assert!(ask(&client(&at, "ca.pem"), &format!("https://{NAME}/mcp")).await.is_err());
    assert_eq!(names.asked(), ["proxy.invalid"]);
    assert!(!at.used());
}
