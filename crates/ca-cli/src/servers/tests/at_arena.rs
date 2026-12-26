//! Core Intel under a name this computer does not know, served at Arena's own address (`core_intel::Elsewhere`): the
//! fake server behind real TLS on a local port, with the certificates of `crates/ca-net/tests/certs`. The Arena is
//! `arena.invalid`, Core Intel `gateway.arena.invalid`; both are looked up by a stand-in alone.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::AtomicUsize;

use ca_settings::connection::Published;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use super::*;

const NAME: &str = "gateway.arena.invalid";
const KEY: &str = "sk-fake-test-key-0456";
const UNKNOWN: &str = "this computer does not know the name gateway.arena.invalid";

fn certs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs")
}

/// TLS with the certificate `cert` in front of the server at `to`: its port, and how many bytes came to it once the
/// connection was made.
async fn tls(cert: &str, to: SocketAddr) -> (u16, Arc<AtomicUsize>) {
    let read = |end: &str| std::fs::read(certs().join(format!("{cert}.{end}"))).expect("certificate");
    let chain = CertificateDer::pem_slice_iter(&read("pem")).collect::<Result<Vec<_>, _>>().expect("chain");
    let config = rustls::ServerConfig::builder_with_provider(ca_net::way::crypto())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(chain, PrivateKeyDer::from_pem_slice(&read("key")).expect("key"))
        .expect("config");
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let heard = Arc::new(AtomicUsize::new(0));
    let count = heard.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (acceptor, count) = (acceptor.clone(), count.clone());
            tokio::spawn(async move {
                let Ok(mut line) = acceptor.accept(sock).await else { return };
                let mut first = [0u8; 1024];
                let Ok(n) = tokio::io::AsyncReadExt::read(&mut line, &mut first).await else { return };
                count.fetch_add(n, Ordering::SeqCst);
                let Ok(mut plain) = tokio::net::TcpStream::connect(to).await else { return };
                if tokio::io::AsyncWriteExt::write_all(&mut plain, &first[..n]).await.is_ok() {
                    let _ = tokio::io::copy_bidirectional(&mut line, &mut plain).await;
                }
            });
        }
    });
    (port, heard)
}

/// Looks names up as a computer that knows `known` alone, at this machine.
fn knows(known: &'static [&'static str]) -> ca_net::at_arena::LookUp {
    Arc::new(move |host| {
        Box::pin(async move {
            if known.contains(&host.as_str()) {
                Ok(vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))])
            } else {
                Err(std::io::Error::other("nobody knows it"))
            }
        })
    })
}

fn app(dir: &Path, arena: &str, published: Option<&str>, set: Option<&str>) -> App {
    let user = dir.join("settings.json");
    let own = json!({"mcp.arenaTools": false, "mcpServers": {"mine": {"url": "https://mine.arena.invalid/mcp"}}});
    std::fs::write(&user, own.to_string()).expect("settings");
    let app = App {
        paths: ca_core::Paths::under(dir),
        settings: ca_settings::Settings::load(&user, None, ca_settings::Env::default()),
        connection: ca_settings::Connection {
            url: Some(arena.into()),
            api_key: Some(Secret::new(KEY)),
            core_intel_url: set.map(str::to_string),
            ca: Some(certs().join("ca.pem")),
            ..Default::default()
        },
        ui: crate::ui::Ui::new(false, true),
        home: None,
    };
    std::fs::create_dir_all(&app.paths.data).expect("data");
    crate::core_intel::keep(&app, &published.map_or(Published::Unknown, |u| Published::Address(u.into())));
    app
}

/// Core Intel's server as the session has it, on a computer that knows `known`.
fn core_intel(app: &App, known: &'static [&'static str]) -> Server {
    let (servers, notes) = configured(app, &[], Default::default());
    assert_eq!(notes, Vec::<String>::new());
    let mut s = servers.into_iter().find(|s| s.name == "core-intel").expect("core-intel");
    s.elsewhere = s.elsewhere.map(|e| e.looked_up_by(knows(known)));
    s
}

fn line(s: &Server) -> String {
    describe(&Arc::new(vec![s.clone()])).remove(0)
}

/// Whether the environment's proxy would take the requests: no local port is reached then.
fn proxied() -> bool {
    let yes = ca_net::fetch::proxied();
    if yes {
        eprintln!("skipped: the environment names a proxy");
    }
    yes
}

/// The one log of the process, opened for these tests: a second opening keeps the first.
fn logged() -> String {
    std::fs::read_to_string(crate::log::path().expect("a log")).expect("read")
}

fn open_log() {
    let d = tempfile::tempdir().expect("dir");
    crate::log::open(d.path());
    std::mem::forget(d);
}

#[tokio::test]
async fn core_intel_under_an_unknown_name_joins_from_arenas_address_and_it_is_said() {
    if proxied() {
        return;
    }
    open_log();
    let list = |_| json!([{"name": "find_symbol", "description": "Finds", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}}]);
    let (server, mut seen) = fake(list, text_answer, false).await;
    let (port, _) = tls("arena", *server.address()).await;
    let d = tempfile::tempdir().expect("dir");
    let url = format!("https://{NAME}:{port}/mcp");
    let app = app(d.path(), "https://arena.invalid", Some(&url), None);
    let s = core_intel(&app, &["arena.invalid"]);
    let (first, _later, _dir) = joined(vec![s.clone()]).await;
    assert_eq!(first.iter().map(|j| j.tools.len()).sum::<usize>(), 1);
    assert_eq!(seen.recv().await.expect("asked")["auth"], format!("Bearer {KEY}"));
    let told = format!("{UNKNOWN}: Core Intel is reached at Arena's own address");
    assert_eq!(line(&s), format!("{:<14} connected, 1 tools, MCP 2025-06-18 ({told})", "Core Intel's tools"));
    assert!(logged().contains(&format!("Core Intel: {told}")), "{}", logged());
    // The doctor connects as a session does, and says the same.
    let e = s.elsewhere.clone().expect("elsewhere");
    let doctor = crate::core_intel::connected(&e, &app.connection, &url).await;
    assert_eq!(doctor, Some(Ok(format!("{told} (1 tools)"))));
}

#[tokio::test]
async fn a_failure_at_arenas_address_names_the_unknown_name_too_and_is_tried_again() {
    if proxied() {
        return;
    }
    open_log();
    let not_there = MockServer::start().await;
    let refuses = MockServer::start().await;
    let said = json!({"error": format!("no such key {KEY}")});
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(401).set_body_json(said))
        .mount(&refuses)
        .await;
    for (cert, to, why) in [
        ("arena", &not_there, "what answers there has no such MCP endpoint (404)"),
        ("arena", &refuses, "refused the credentials (401): no such key …"),
        ("other-name", &not_there, "the certificate there is not for that name, or not trusted"),
        ("other-ca-arena", &not_there, "the certificate there is not for that name, or not trusted"),
    ] {
        let (port, heard) = tls(cert, *to.address()).await;
        let d = tempfile::tempdir().expect("dir");
        let url = format!("https://{NAME}:{port}/mcp");
        let app = app(d.path(), "https://arena.invalid", Some(&url), None);
        let s = core_intel(&app, &["arena.invalid"]);
        // One of its own: the session's goes on being tried.
        let other = core_intel(&app, &["arena.invalid"]);
        let doctors = other.elsewhere.clone().expect("elsewhere");
        let _joined = joined(vec![s.clone()]).await;
        let both = format!("{UNKNOWN}, and the try at Arena's own address failed: ");
        let State::Failed(failed) = s.state() else { panic!("{cert}: {:?}", s.state()) };
        assert!(failed.starts_with(&both) && failed.contains(why), "{failed}");
        assert!(s.next_try().is_some(), "{cert}: tried again by itself");
        assert!(logged().contains(&format!("Core Intel: {failed}")) && !logged().contains(KEY), "{}", logged());
        other.set(State::Failed(failed.clone()));
        assert_eq!(line(&other), format!("{:<14} not connected: {failed}", "Core Intel's tools"));
        if cert != "arena" {
            assert_eq!(heard.load(Ordering::SeqCst), 0, "{cert}: not a byte was sent");
        }
        let doctor = crate::core_intel::connected(&doctors, &app.connection, &url).await;
        assert_eq!(doctor, Some(Err(failed)));
    }
}

#[tokio::test]
async fn with_the_name_known_or_neither_known_all_is_as_it_was() {
    if proxied() {
        return;
    }
    let (server, _seen) = fake(|_| json!([]), text_answer, false).await;
    let (port, _) = tls("arena", *server.address()).await;
    let d = tempfile::tempdir().expect("dir");
    let url = format!("https://{NAME}:{port}/mcp");
    let known = app(d.path(), "https://arena.invalid", Some(&url), None);
    let s = core_intel(&known, &[NAME, "arena.invalid"]);
    let _joined = joined(vec![s.clone()]).await;
    assert_eq!(line(&s), format!("{:<14} connected, 0 tools, MCP 2025-06-18", "Core Intel's tools"));
    let e = s.elsewhere.clone().expect("elsewhere");
    assert_eq!(crate::core_intel::connected(&e, &known.connection, &url).await, None);

    // Another folder: the first server's tools are kept in its own.
    let d = tempfile::tempdir().expect("dir");
    let app = app(d.path(), "https://arena.invalid", Some(&url), None);
    let s = core_intel(&app, &[]);
    let _joined = joined(vec![s.clone()]).await;
    let today = format!("the name in {url} does not resolve: check the address, the VPN and DNS");
    assert_eq!(s.state(), State::Failed(today));
    assert!(s.next_try().is_some());
    let e = s.elsewhere.clone().expect("elsewhere");
    assert_eq!(crate::core_intel::connected(&e, &app.connection, &url).await, None);
}

#[test]
fn only_an_https_address_of_arenas_word_or_the_guess_is_looked_for_there() {
    let has = |arena: &str, published: Option<&str>, set: Option<&str>| {
        let d = tempfile::tempdir().expect("dir");
        let (servers, _) = configured(&app(d.path(), arena, published, set), &[], Default::default());
        let mine = servers.iter().find(|s| s.name == "mine").expect("mine");
        assert!(mine.elsewhere.is_none(), "a server of the person's own");
        servers.iter().any(|s| s.name == "core-intel" && s.elsewhere.is_some())
    };
    let named = "https://gateway.arena.invalid/mcp";
    assert!(has("https://arena.invalid", Some(named), None));
    assert!(has("https://arena.invalid", None, None), "the guess");
    assert!(!has("http://arena.invalid", None, None), "http");
    assert!(!has("https://arena.invalid", Some("https://arena.invalid/core/mcp"), None), "Arena's own name");
    assert!(!has("https://arena.invalid", None, Some("https://elsewhere.invalid/mcp")), "the person's");
    assert!(!has("https://arena.invalid", None, Some(named)), "the person's");
}
