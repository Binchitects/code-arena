//! The driver's door to its window's computer: a small HTTP server for this process alone, on a socket only its owner
//! opens (a port at 127.0.0.1 where there is none), whose requests each become a channel ([`super::channels`]). It
//! looks at the run's key and at which service is meant; what may be asked is the other end's to say
//! ([`super::exit`]). While there is no line a model's request waits for the next one; any other is answered 503.

use std::convert::Infallible;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use ca_core::Secret;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt as _, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::{Request, Response, StatusCode};
use serde_json::{Value, json};
use sha2::Digest as _;

use super::channels::{Channel, Channels, Got, Shut};
use super::{Through, To};

/// The door's address. The name is nobody's: the client below speaks to the door whatever an address says. It begins
/// with `http`: over the socket there is nothing to hide the words from.
const AT: &str = "http://window.code-arena";
/// The service that has no models, for a window's computer with providers and no Arena.
pub const NOBODY: &str = "nobody";

/// Said while there is no line.
const NO_LINE: &str = "waiting for your window: the link to its computer is down";
/// How long a model's request waits for a line, so that a turn goes on with it as soon as the next is there. Past it the
/// models' client tries again by its own rules, which take less than this for a model that is stuck.
const HELD: Duration = Duration::from_secs(10 * 60);
const FULL: &str = "too much is asked through your window's computer at once";

type Body = UnsyncBoxBody<Bytes, std::io::Error>;

pub struct Door {
    client: reqwest::Client,
    key: Secret,
    #[cfg(unix)]
    socket: Option<PathBuf>,
}

impl Door {
    /// Opened for this run, in a runtime. It serves until the process ends.
    pub fn open(channels: Arc<Channels>, data: &Path) -> std::io::Result<Door> {
        let key = ca_server::new_key()?;
        crate::log::hide(&key);
        let served = Arc::new(Served { channels, key: sum(&key) });
        #[cfg(unix)]
        match listens(data) {
            Ok((listener, socket)) => {
                tokio::spawn(async move {
                    loop {
                        match listener.accept().await {
                            Ok((s, _)) => served.clone().serve(s),
                            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                        }
                    }
                });
                let client = client().unix_socket(socket.clone()).build().map_err(std::io::Error::other)?;
                return Ok(Door { client, key: Secret::new(key), socket: Some(socket) });
            }
            Err(e) => crate::log::line(&format!("the way to the window's computer takes a port here: {e}")),
        }
        #[cfg(not(unix))]
        let _ = data;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let at = listener.local_addr()?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((s, _)) => served.clone().serve(s),
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        });
        let name = AT.trim_start_matches("http://");
        let client = client().resolve(name, at).build().map_err(std::io::Error::other)?;
        Ok(Door {
            client,
            key: Secret::new(key),
            #[cfg(unix)]
            socket: None,
        })
    }

    pub fn key(&self) -> &Secret {
        &self.key
    }

    /// How `service` is asked.
    pub fn to(&self, service: &str) -> Through {
        Through { client: self.client.clone(), url: format!("{AT}/{service}"), key: self.key.clone() }
    }

    pub fn close(&self) {
        #[cfg(unix)]
        if let Some(s) = &self.socket {
            let _ = std::fs::remove_file(s);
        }
    }
}

/// A client for the door alone: no proxy of the host's, and nothing followed.
fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(ca_core::user_agent())
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
}

#[cfg(unix)]
fn listens(data: &Path) -> std::io::Result<(tokio::net::UnixListener, PathBuf)> {
    use std::os::unix::fs::PermissionsExt as _;
    let place = crate::remote::private_socket(data, "door")?;
    // Those of drivers that were killed: nobody answers there.
    for e in place.parent().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let gone = std::os::unix::net::UnixStream::connect(e.path())
            .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused);
        if gone {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let listener = std::os::unix::net::UnixListener::bind(&place)?;
    std::fs::set_permissions(&place, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((tokio::net::UnixListener::from_std(listener)?, place))
}

/// What a key is known by: two are told apart by these, whose comparing says nothing of the key.
fn sum(key: &str) -> [u8; 32] {
    sha2::Sha256::digest(key.as_bytes()).into()
}

struct Served {
    channels: Arc<Channels>,
    key: [u8; 32],
}

impl Served {
    fn serve(self: Arc<Self>, stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static) {
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |r| {
                let me = self.clone();
                async move { Ok::<_, Infallible>(me.answered(r).await) }
            });
            let io = hyper_util::rt::TokioIo::new(stream);
            let _ = hyper::server::conn::http1::Builder::new().serve_connection(io, service).await;
        });
    }

    async fn answered(&self, r: Request<Incoming>) -> Response<Body> {
        let shown = r.headers().get("authorization").and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
        let shown = shown.or_else(|| r.headers().get("x-api-key").and_then(|v| v.to_str().ok()));
        if shown.is_none_or(|k| sum(k) != self.key) {
            return no(StatusCode::UNAUTHORIZED, "key", "This door is one Code Arena's own.");
        }
        let whole = r.uri().path_and_query().map_or("/", |p| p.as_str());
        let Some((to, path)) = service(whole) else {
            return nobody(whole);
        };
        let ask = json!({"arena": {
            "to": to.name(), "method": r.method().as_str(), "path": path,
            "headers": passed(r.headers()),
            "length": r.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok()),
        }});
        let mut opened = self.channels.open(&ask);
        if matches!(opened, Err(Shut::NoLine)) && matches!(to, To::Gateway | To::Provider(_)) {
            let _ = tokio::time::timeout(HELD, self.channels.until_up()).await;
            opened = self.channels.open(&ask);
        }
        let Channel { mut tx, mut rx } = match opened {
            Ok(ch) => ch,
            Err(Shut::NoLine) => return no(StatusCode::SERVICE_UNAVAILABLE, "no-line", NO_LINE),
            Err(Shut::Full) => return no(StatusCode::SERVICE_UNAVAILABLE, "full", FULL),
        };
        let mut body = r.into_body();
        tokio::spawn(async move {
            while let Some(frame) = body.frame().await {
                // Whoever asked has gone: the request is given up as `tx` goes.
                let Ok(frame) = frame else { return };
                if let Ok(data) = frame.into_data()
                    && tx.send(data).await.is_err()
                {
                    return;
                }
            }
            tx.end();
        });
        let head = loop {
            match rx.next().await {
                Got::Head(h) => break h,
                // Nothing of the answer was heard, whatever became of the question: asked again as one that never went.
                Got::Cut => return no(StatusCode::SERVICE_UNAVAILABLE, "no-line", NO_LINE),
                Got::Error(_) | Got::End => {
                    return no(StatusCode::BAD_GATEWAY, "given-up", "your window's computer gave the request up");
                }
                Got::Data(_) => {}
            }
        };
        let mut answer = Response::builder().status(head["status"].as_u64().map_or(502, |s| s as u16));
        for h in head["headers"].as_array().into_iter().flatten() {
            if let (Some(name), Some(value)) = (h[0].as_str(), h[1].as_str()) {
                answer = answer.header(name, value);
            }
        }
        let pieces = futures_util::stream::unfold(Some(rx), |rx| async move {
            let mut rx = rx?;
            loop {
                return match rx.next().await {
                    Got::Data(d) => Some((Ok(Frame::data(d)), Some(rx))),
                    Got::End => None,
                    Got::Head(_) => continue,
                    // The connection breaks off, as it does when the server itself is lost half way.
                    Got::Error(_) | Got::Cut => Some((Err(std::io::Error::other("cut off")), None)),
                };
            }
        });
        let made = answer.body(StreamBody::new(pieces).boxed_unsync());
        made.unwrap_or_else(|_| no(StatusCode::BAD_GATEWAY, "unread", "the answer was no answer"))
    }
}

/// Which service an address of the door's means, and what is asked of it.
fn service(path: &str) -> Option<(To, &str)> {
    let rest = path.strip_prefix('/')?;
    let word = |s: &str| s.find(['/', '?']).unwrap_or(s.len());
    let mut at = word(rest);
    if &rest[..at] == "provider" {
        at += 1 + word(rest.get(at + 1..)?);
    }
    Some((To::named(&rest[..at])?, &rest[at..]))
}

/// The service with no models says so; there is no other.
fn nobody(path: &str) -> Response<Body> {
    if path == format!("/{NOBODY}/v1/models") {
        return answer(StatusCode::OK, &json!({"data": []}));
    }
    no(StatusCode::NOT_FOUND, "none", "your window's computer has no such model")
}

/// The headers worth sending: the keys are this door's own, and the connection's are its own.
fn passed(headers: &hyper::HeaderMap) -> Vec<(&str, &str)> {
    headers
        .iter()
        .filter(|(n, _)| super::exit::may_pass(n.as_str()))
        .filter_map(|(n, v)| Some((n.as_str(), v.to_str().ok()?)))
        .collect()
}

/// An answer of the door's own, as Arena says its refusals: its clients and the models' read it.
fn no(status: StatusCode, code: &str, words: &str) -> Response<Body> {
    answer(status, &json!({"status": code, "error": words}))
}

fn answer(status: StatusCode, v: &Value) -> Response<Body> {
    let body = Full::new(Bytes::from(v.to_string())).map_err(|never: Infallible| match never {}).boxed_unsync();
    let mut r = Response::new(body);
    *r.status_mut() = status;
    r.headers_mut().insert("content-type", hyper::header::HeaderValue::from_static("application/json"));
    r
}

#[cfg(test)]
mod tests {
    use futures_util::StreamExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use wiremock::matchers::{body_string, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::remote_way::Own;
    use crate::remote_way::channels::tests::joined;
    use crate::remote_way::channels::{End, Heard};
    use crate::remote_way::exit::{Exit, May};

    const KEY: &str = "sk-this-computer-s-own";

    /// A door, and at the other end of its line the exit to `at` (its gateway is there too).
    fn played(data: &Path, at: &str) -> (Door, Arc<Channels>) {
        let h = Channels::new(End::Host);
        line(data, at, &h);
        (Door::open(h.clone(), data).expect("a door"), h)
    }

    /// A line from `h` to the exit.
    fn line(data: &Path, at: &str, h: &Arc<Channels>) {
        let own = Own { arena: Some((at.into(), KEY.into(), Some(at.into()))), ..Own::default() };
        let exit = Arc::new(Exit::new(own, "dev@box".into(), data.join("here")));
        exit.lets(May::Tools);
        let (mut at_window, _) = joined(Channels::new(End::Window), h.clone());
        tokio::spawn(async move {
            while let Some(Heard::Opened(what, ch)) = at_window.recv().await {
                let e = exit.clone();
                tokio::spawn(async move { e.serve(&what["arena"], ch).await });
            }
        });
    }

    #[test]
    fn an_address_of_the_door_names_a_service_and_what_is_asked_of_it() {
        for (path, to, rest) in [
            ("/gateway/v1/models", To::Gateway, "/v1/models"),
            ("/arena/api/info?a=b", To::Arena, "/api/info?a=b"),
            ("/arena-tools", To::ArenaTools, ""),
            ("/core-intel-tools?x", To::CoreIntelTools, "?x"),
            ("/provider/gpu/v1/messages", To::Provider("gpu".into()), "/v1/messages"),
        ] {
            assert_eq!(service(path), Some((to, rest)), "{path}");
        }
        for no in
            ["", "/", "/x/v1", "/provider", "/provider/", "/provider/../gateway/v1", "/nobody/v1/models", "gateway"]
        {
            assert_eq!(service(no), None, "{no}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn arena_and_its_models_answer_through_the_door_as_they_do_straight() {
        let arena = MockServer::start().await;
        Mock::given(path("/api/code-arena/me"))
            .and(header("authorization", format!("Bearer {KEY}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"userName": "sara"})))
            .mount(&arena)
            .await;
        Mock::given(path("/v1/models"))
            .and(header("authorization", format!("Bearer {KEY}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "m1"}]})))
            .mount(&arena)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/feedback"))
            .and(body_string("{\"kind\":\"idea\",\"page\":\"p\",\"text\":\"t\"}"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&arena)
            .await;
        let data = tempfile::tempdir().expect("data");
        let (door, _host) = played(data.path(), &arena.uri());
        let d = door.to("arena");
        let client = |key: Secret| {
            ca_arena::ArenaClient::with_client(&arena.uri(), Some(key), d.client.clone()).asked_at(&d.url)
        };
        assert_eq!(client(d.key.clone()).me().await.expect("me").user_name, "sara");
        let odd = json!({"kind": "idea", "page": "p", "text": "t"});
        let sent = client(d.key.clone()).raw(reqwest::Method::POST, "/api/feedback", Some(&odd)).await.expect("sent");
        assert_eq!(sent.status.as_u16(), 201, "{}", sent.body);
        // Any other program of the host's that finds the door is not let in.
        assert!(matches!(client(Secret::new(KEY)).me().await, Err(ca_arena::ArenaError::Key(_))));
        let g = door.to("gateway");
        let models = ca_llm::Gateway::with_client(&g.url, g.key, g.client).models().await.expect("models");
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["m1"]);
        // A gateway with providers alone lists none of Arena's, and says of a model of Arena's that there is none.
        let n = door.to(NOBODY);
        let n = ca_llm::Gateway::with_client(&n.url, n.key, n.client);
        assert!(n.models().await.expect("none").is_empty());
        // What is refused is said in Arena's own way.
        let no = client(d.key.clone()).get::<Value>("/api/auth/me").await.expect_err("refused").to_string();
        assert!(no.contains(crate::remote_way::exit::NOT_FROM_A_HOST), "{no}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let socket = door.socket.clone().expect("a socket");
            assert_eq!(std::fs::metadata(&socket).expect("there").permissions().mode() & 0o777, 0o600);
            let dir = std::fs::metadata(socket.parent().expect("dir")).expect("there");
            assert_eq!(dir.permissions().mode() & 0o777, 0o700);
            door.close();
            assert!(!socket.exists());
        }
    }

    /// A server that says a part, waits to be told, and says the rest (or breaks off).
    async fn in_parts(ends: bool) -> (String, tokio::sync::oneshot::Sender<()>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = format!("http://{}", l.local_addr().expect("addr"));
        let (go, going) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.expect("asked");
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf).await;
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            c.write_all(format!("{head}5\r\nfirst\r\n").as_bytes()).await.expect("written");
            let _ = going.await;
            if ends {
                c.write_all(b"4\r\nlast\r\n0\r\n\r\n").await.expect("written");
            }
        });
        (at, go)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_comes_piece_by_piece_and_one_broken_off_breaks_off_here() {
        for ends in [true, false] {
            let (at, go) = in_parts(ends).await;
            let data = tempfile::tempdir().expect("data");
            let (door, _host) = played(data.path(), &at);
            let g = door.to("gateway");
            let r = g.client.post(format!("{}/v1/messages", g.url)).bearer_auth(g.key.expose()).body("{}").send();
            let r = tokio::time::timeout(Duration::from_secs(20), r).await.expect("in time").expect("answered");
            assert_eq!((r.status().as_u16(), r.headers()["content-type"].as_bytes()), (200, &b"text/event-stream"[..]));
            let mut pieces = r.bytes_stream();
            assert_eq!(pieces.next().await.expect("a piece").expect("whole"), "first", "before the rest is said");
            go.send(()).expect("it waits");
            match pieces.next().await {
                Some(Ok(p)) if ends => assert_eq!(p, "last"),
                Some(Err(_)) if !ends => continue,
                other => panic!("{ends}: {other:?}"),
            }
            assert!(pieces.next().await.is_none());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_line_it_says_so_as_a_server_that_is_down_and_again_with_one_it_answers() {
        let arena = MockServer::start().await;
        Mock::given(path("/slow")).respond_with(ResponseTemplate::new(200)).mount(&arena).await;
        Mock::given(path("/api/info"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .mount(&arena)
            .await;
        let data = tempfile::tempdir().expect("data");
        let (door, host) = played(data.path(), &arena.uri());
        let d = door.to("arena");
        let ask = || d.client.get(format!("{}/api/info", d.url)).bearer_auth(d.key.expose()).send();
        // The line goes while the answer is waited for: nothing of it was heard, so it is as if never asked.
        let cut = tokio::spawn(ask());
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while arena.received_requests().await.expect("kept").is_empty() {
            assert!(std::time::Instant::now() < end, "never asked");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        host.ended(None);
        for r in [cut.await.expect("task"), ask().await] {
            let r = r.expect("answered");
            assert_eq!(r.status(), 503);
            assert!(r.text().await.expect("words").contains("waiting for your window"));
        }
        // A model's request waits for the next line, whole, and is asked once.
        Mock::given(path("/v1/messages"))
            .and(body_string("the question"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&arena)
            .await;
        let g = door.to("gateway");
        let ask = g.client.post(format!("{}/v1/messages", g.url)).bearer_auth(g.key.expose()).body("the question");
        let mut waits = tokio::spawn(ask.send());
        assert!(tokio::time::timeout(Duration::from_millis(300), &mut waits).await.is_err(), "it is not refused");
        line(data.path(), &arena.uri(), &host);
        let r = tokio::time::timeout(Duration::from_secs(20), waits).await.expect("in time").expect("task");
        assert_eq!(r.expect("answered").status(), 200);
        let all = arena.received_requests().await.expect("kept");
        assert_eq!(all.iter().filter(|r| r.url.path() == "/v1/messages").count(), 1);
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_data_folder_too_far_down_for_a_socket_has_a_door_all_the_same() {
        let arena = MockServer::start().await;
        Mock::given(path("/api/info")).respond_with(ResponseTemplate::new(200)).mount(&arena).await;
        let data = tempfile::tempdir().expect("data");
        let deep = data.path().join("a".repeat(60)).join("b".repeat(60));
        let (door, _host) = played(&deep, &arena.uri());
        assert!(door.socket.is_none());
        let d = door.to("arena");
        let r = d.client.get(format!("{}/api/info", d.url));
        assert_eq!(
            r.try_clone().expect("again").bearer_auth(d.key.expose()).send().await.expect("asked").status(),
            200
        );
        assert_eq!(r.send().await.expect("asked").status(), 401, "another user of the host has no key to it");
    }
}
