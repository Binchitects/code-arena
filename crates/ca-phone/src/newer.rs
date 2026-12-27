//! Whether a newer version of the app is out: asked once a day when the app comes to the front, where GitHub's
//! `releases/latest` leads, with the app's version and nothing of the person; no redirect is followed. The computer says
//! its version at each sign-in too, which serves where GitHub is out of reach. The app only says it: the person gets it
//! from the release's page, and Android looks at its key.

use std::sync::Arc;
use std::time::Duration;

use ca_net::way::{self, System, Way};
use serde_json::json;

use crate::keep::Keep;
use crate::{Core, page};

/// The switch "Look for new versions" in the kept copy; it is on unless it says `off`.
pub const SWITCH: &str = "newer";

/// The latest release's page: what is asked, and what the shell opens. Never an address that came from anywhere.
const LATEST: &str = "https://github.com/Binchitects/code-arena/releases/latest";

/// In the kept copy: when it was asked last, and the latest version that was heard of.
const ASKED: &str = "newer_asked";
const FOUND: &str = "newer_found";
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// How long the answer may take.
const ANSWER: Duration = Duration::from_secs(20);

/// Who is asked.
struct Asks {
    way: Way,
    latest: String,
}

/// The app came to the front.
pub async fn front(core: &Arc<Core>) {
    let core = core.clone();
    // Beside the lines that come: the network may take its time.
    core.clone().run(async move {
        let _one = core.line.looking.lock().await;
        let own = core.clone();
        let github = move || {
            // With no certificates nobody could be trusted, and nobody is asked.
            let roots = own.roots();
            (!roots.is_empty())
                .then(|| Asks { way: Way { system: System::Read(roots), ..Way::default() }, latest: LATEST.into() })
        };
        if let Some(version) = look(&core.keep, core.clock.now(), &core.setup.app, github).await {
            tell(&core, Some(version));
        }
    });
}

/// The computer's version, from its welcome.
pub(crate) async fn said(core: &Arc<Core>, version: &str) {
    if is_newer(version, &core.setup.app) && is_on(&core.keep).await {
        let known = core.keep.fact(FOUND).await.ok().flatten();
        if known.is_none_or(|k| is_newer(version, &k)) {
            let _ = core.keep.set_fact(FOUND, version).await;
            tell(core, Some(version.to_string()));
        }
    }
}

/// The switch was pressed.
pub(crate) async fn switched(core: &Arc<Core>, on: bool) {
    if on {
        front(core).await;
    } else {
        tell(core, None);
    }
}

fn tell(core: &Arc<Core>, version: Option<String>) {
    {
        let mut line = core.line.held();
        if line.newer == version {
            return;
        }
        line.newer.clone_from(&version);
    }
    if let Some(version) = version {
        core.calls.shell(&json!({"type": "show_newer", "version": version, "url": LATEST}));
    }
    page::state(core);
}

async fn is_on(keep: &Keep) -> bool {
    !matches!(keep.fact(SWITCH).await, Ok(Some(v)) if v == "off")
}

/// The newer version that is known of after a look, which is made when the last one is a day old. `now`: the wall clock,
/// as another one stands still while the phone sleeps.
async fn look(
    keep: &Keep,
    now: i64,
    app: &str,
    whom: impl FnOnce() -> Option<Asks> + Send + 'static,
) -> Option<String> {
    if !is_on(keep).await {
        return None;
    }
    let asked: Option<i64> = keep.fact(ASKED).await.ok().flatten().and_then(|t| t.parse().ok());
    // A clock that was set back does not keep it from asking for ever.
    if asked.is_none_or(|at| at > now || now - at >= DAY) {
        // Written first: asked once, whatever becomes of it. If that cannot be kept, nobody is asked.
        keep.set_fact(ASKED, &now.to_string()).await.ok()?;
        match ask(whom, app).await {
            Some(Some(version)) => {
                let _ = keep.set_fact(FOUND, &version).await;
            }
            // Another answer than a version: the same tomorrow.
            Some(None) => {}
            // Nobody was reached: once more in an hour.
            None => {
                let _ = keep.set_fact(ASKED, &(now - DAY + HOUR).to_string()).await;
            }
        }
    }
    let found = keep.fact(FOUND).await.ok().flatten().filter(|v| is_newer(v, app))?;
    // Switched off while the answer was waited for: it is not said.
    is_on(keep).await.then_some(found)
}

/// One request, whose answer is where it would lead. None: no answer. Some(None): an answer that names no version.
async fn ask(whom: impl FnOnce() -> Option<Asks> + Send + 'static, app: &str) -> Option<Option<String>> {
    // The phone's certificates are read here the first time.
    let made = tokio::task::spawn_blocking(move || {
        let whom = whom()?;
        Some((way::client_for(&whom.way).ok()?, whom.latest))
    });
    let (client, latest) = made.await.ok()??;
    let request = client.head(&latest).header("user-agent", format!("code-arena-app/{app}"));
    let answer = tokio::time::timeout(ANSWER, request.send()).await.ok()?.ok()?;
    // Written whole or from the server's root: either is held against the same place.
    let to = answer.headers().get("location").and_then(|l| answer.url().join(l.to_str().ok()?).ok());
    let to = to.as_ref().map_or("", |t| t.as_str());
    let tag = format!("{}/tag/v", latest.strip_suffix("/latest").unwrap_or(&latest));
    let version = to.strip_prefix(&tag).filter(|v| answer.status().is_redirection() && parts(v).is_some());
    Some(version.map(str::to_string))
}

/// `2.14.0`, and nothing else.
fn parts(version: &str) -> Option<[u32; 3]> {
    let mut all = version.split('.').map(|p| {
        let digits = (1..=6).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| p.parse().ok()).flatten()
    });
    let three = [all.next()??, all.next()??, all.next()??];
    all.next().is_none().then_some(three)
}

fn is_newer(version: &str, than: &str) -> bool {
    matches!((parts(version), parts(than)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::net::Ipv4Addr;
    use std::path::Path;
    use std::sync::Mutex;

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    const NOW: i64 = 1_798_207_320_000;

    fn pem(name: &str) -> Vec<u8> {
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-net/tests/certs").join(name)).unwrap()
    }

    /// A stand-in for GitHub: it answers every request with `answer` and keeps what it was asked.
    struct GitHub {
        port: u16,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl GitHub {
        async fn that_says(answer: String) -> GitHub {
            let chain = CertificateDer::pem_slice_iter(&pem("arena.pem")).collect::<Result<Vec<_>, _>>().unwrap();
            let key = PrivateKeyDer::from_pem_slice(&pem("arena.key")).unwrap();
            let config = rustls::ServerConfig::builder_with_provider(way::crypto())
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(chain, key)
                .unwrap();
            let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let own = asked.clone();
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let mut line = tls.accept(socket).await.unwrap();
                    let mut had = Vec::new();
                    while !had.ends_with(b"\r\n\r\n") {
                        if line.read_buf(&mut had).await.unwrap() == 0 {
                            break;
                        }
                    }
                    own.lock().unwrap().push(String::from_utf8(had).unwrap());
                    line.write_all(answer.replace("PORT", &port.to_string()).as_bytes()).await.unwrap();
                    let _ = line.shutdown().await;
                }
            });
            GitHub { port, asked }
        }

        async fn that_leads_to(tag: &str) -> GitHub {
            let to = format!("https://arena.invalid:PORT/o/r/releases/{tag}");
            GitHub::that_says(format!("HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\n\r\n")).await
        }

        fn whom(&self) -> impl FnOnce() -> Option<Asks> + Send + 'static {
            let latest = format!("https://arena.invalid:{}/o/r/releases/latest", self.port);
            move || {
                let addresses = vec![("arena.invalid".to_string(), Ipv4Addr::LOCALHOST.into())];
                let way = Way { system: System::Read(Arc::default()), ca: Some(pem("ca.pem")), own: None, addresses };
                Some(Asks { way, latest })
            }
        }

        fn asked(&self) -> usize {
            self.asked.lock().unwrap().len()
        }
    }

    fn keep(dir: &tempfile::TempDir) -> Keep {
        Keep::start(dir.path().join("kept.db"), || {}).unwrap()
    }

    #[tokio::test]
    async fn a_newer_version_is_found_with_one_request_a_day_that_says_nothing_of_the_person() {
        let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_leads_to("tag/v2.14.0").await);
        let k = keep(&dir);
        assert_eq!(look(&k, NOW, "2.13.0", g.whom()).await.as_deref(), Some("2.14.0"));
        let request = g.asked.lock().unwrap()[0].to_lowercase();
        assert!(request.starts_with("head /o/r/releases/latest http/1.1\r\n"), "{request}");
        assert!(request.contains("user-agent: code-arena-app/2.13.0\r\n"), "{request}");
        let names: Vec<&str> = request.lines().skip(1).filter_map(|l| l.split_once(':')).map(|(n, _)| n).collect();
        assert!(names.iter().all(|n| ["host", "accept", "user-agent"].contains(n)), "{names:?}");
        // The same day it is known without a request, a day later it is asked again, and so with a clock set back.
        assert_eq!(look(&k, NOW + DAY - 1, "2.13.0", g.whom()).await.as_deref(), Some("2.14.0"));
        assert_eq!(g.asked(), 1);
        look(&k, NOW + DAY, "2.13.0", g.whom()).await;
        assert_eq!(g.asked(), 2);
        look(&k, NOW, "2.13.0", g.whom()).await;
        assert_eq!(g.asked(), 3);
        // Once the app is that version, nothing is newer.
        assert_eq!(look(&k, NOW, "2.14.0", g.whom()).await, None);
    }

    #[tokio::test]
    async fn an_answer_that_leads_on_from_the_servers_root_is_understood() {
        let answer = "HTTP/1.1 302 Found\r\nlocation: /o/r/releases/tag/v2.14.0\r\ncontent-length: 0\r\n\r\n";
        let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_says(answer.into()).await);
        assert_eq!(look(&keep(&dir), NOW, "2.13.0", g.whom()).await.as_deref(), Some("2.14.0"));
    }

    #[tokio::test]
    async fn the_same_an_older_and_what_is_no_version_are_not_newer() {
        for tag in
            ["tag/v2.13.0", "tag/v2.12.9", "tag/v2.14", "tag/v3.0.0-rc1", "tag/v3.0.0?x=1", "tag/3.0.0", "latest", ""]
        {
            let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_leads_to(tag).await);
            assert_eq!(look(&keep(&dir), NOW, "2.13.0", g.whom()).await, None, "{tag}");
            assert_eq!(g.asked(), 1, "it is not followed: {tag}");
        }
        for answer in [
            "HTTP/1.1 200 OK\r\nlocation: https://arena.invalid:PORT/o/r/releases/tag/v3.0.0\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 302 Found\r\nlocation: https://elsewhere.invalid/o/r/releases/tag/v3.0.0\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 500 Oh\r\ncontent-length: 0\r\n\r\n",
        ] {
            let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_says(answer.into()).await);
            assert_eq!(look(&keep(&dir), NOW, "2.13.0", g.whom()).await, None, "{answer}");
        }
    }

    #[tokio::test]
    async fn switched_off_nobody_is_asked_and_what_was_found_is_not_said() {
        let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_leads_to("tag/v2.14.0").await);
        let k = keep(&dir);
        k.set_fact(SWITCH, "off").await.unwrap();
        k.set_fact(FOUND, "2.14.0").await.unwrap();
        assert_eq!(look(&k, NOW, "2.13.0", || panic!("asked")).await, None);
        k.set_fact(SWITCH, "on").await.unwrap();
        assert!(look(&k, NOW, "2.13.0", g.whom()).await.is_some());
        assert_eq!(g.asked(), 1);
    }

    /// Pressed off while GitHub is being asked.
    #[tokio::test]
    async fn switched_off_meanwhile_what_was_found_is_not_said() {
        let (dir, g) = (tempfile::tempdir().unwrap(), GitHub::that_leads_to("tag/v2.14.0").await);
        let k = Arc::new(keep(&dir));
        let (own, whom) = (k.clone(), g.whom());
        let asks = move || {
            tokio::runtime::Handle::current().block_on(own.set_fact(SWITCH, "off")).unwrap();
            whom()
        };
        assert_eq!(look(&k, NOW, "2.13.0", asks).await, None);
        assert_eq!(g.asked(), 1);
    }

    #[tokio::test]
    async fn out_of_reach_it_is_tried_again_after_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(&dir);
        assert_eq!(look(&k, NOW, "2.13.0", || None).await, None);
        assert_eq!(look(&k, NOW + HOUR - 1, "2.13.0", || panic!("asked")).await, None);
        let g = GitHub::that_leads_to("tag/v2.14.0").await;
        assert_eq!(look(&k, NOW + HOUR, "2.13.0", g.whom()).await.as_deref(), Some("2.14.0"));
    }

    #[test]
    fn a_version_is_three_numbers() {
        assert_eq!(parts("2.13.0"), Some([2, 13, 0]));
        for not in ["", "2", "2.13", "2.13.0.1", "2.13.x", "2.13.-1", "+2.13.0", "2.13.0 ", "9999999.0.0", "v2.13.0"] {
            assert_eq!(parts(not), None, "{not}");
        }
        assert!(is_newer("2.13.10", "2.13.9") && !is_newer("2.9.0", "2.13.0"));
    }
}
