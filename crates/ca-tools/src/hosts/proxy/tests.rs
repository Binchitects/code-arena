//! The proxy over a stream in memory, with a resolver of the test's: no name is looked up and nothing but the
//! loopback is reached.

use std::sync::Mutex;

use ca_core::hosts::Hosts as List;
use tokio::net::TcpListener;

use super::super::{Rules, State};
use super::*;

fn state(list: &[&str]) -> State {
    let s = State::default();
    let (hosts, wrong) = List::parse(list);
    assert_eq!(wrong, Vec::<String>::new());
    s.set.write().expect("the list").rules = Rules { hosts, persons: vec![], asks: true };
    s
}

type Names = Arc<Mutex<Vec<String>>>;

/// A resolver that gives the test's answers, one after the other (the last again and again), and keeps what it was
/// asked.
fn finds(answers: Vec<Vec<&str>>) -> (Arc<Look>, Names) {
    let asked: Names = Arc::default();
    let parsed = |v: Vec<&str>| v.iter().map(|a| a.parse().expect("an address")).collect::<Vec<IpAddr>>();
    let (kept, left) = (asked.clone(), Mutex::new(answers.into_iter().rev().map(parsed).collect::<Vec<_>>()));
    let look: Arc<Look> = Arc::new(move |host, port| {
        kept.lock().expect("asked").push(host);
        let mut left = left.lock().expect("answers");
        let now = if left.len() > 1 { left.pop() } else { left.last().cloned() };
        Box::pin(async move { Ok(now.unwrap_or_default().into_iter().map(|ip| SocketAddr::new(ip, port)).collect()) })
    });
    (look, asked)
}

/// What the proxy answers to `request`, to its end.
async fn answer(state: &State, look: &Look, request: &str) -> String {
    let (mut ours, theirs) = tokio::io::duplex(256 * 1024);
    let asking = async {
        ours.write_all(request.as_bytes()).await.expect("sent");
        ours.shutdown().await.expect("said");
        let mut all = Vec::new();
        ours.read_to_end(&mut all).await.expect("answered");
        String::from_utf8_lossy(&all).into_owned()
    };
    tokio::join!(serve(theirs, state, look), asking).1
}

/// A server on the loopback that gives back what it was sent, after a word of its own.
async fn echo() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = l.local_addr().expect("its port").port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut got = Vec::new();
                let _ = s.read_to_end(&mut got).await;
                let _ = s.write_all(b"HERE:").await;
                let _ = s.write_all(&got).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn a_host_that_is_not_listed_is_refused_by_name_and_never_looked_up() {
    let s = state(&["good.example.com"]);
    let (look, asked) = finds(vec![vec!["93.184.215.14"]]);
    for request in [
        "CONNECT evil.test:443 HTTP/1.1\r\n\r\n",
        "GET http://evil.test/a HTTP/1.1\r\nHost: good.example.com\r\n\r\n",
        "CONNECT secret-words.evil.test:443 HTTP/1.1\r\nHost: good.example.com\r\n\r\n",
        "CONNECT good.example.com.evil.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com:22 HTTP/1.1\r\n\r\n",
        "CONNECT 93.184.215.14:443 HTTP/1.1\r\n\r\n",
    ] {
        let got = answer(&s, look.as_ref(), request).await;
        assert!(got.starts_with("HTTP/1.1 403 ") && got.contains("tools.sandboxHosts"), "{request}: {got}");
    }
    assert!(asked.lock().expect("asked").is_empty(), "no lookup carries a name out");
    let refused: Vec<String> = s.refused.lock().expect("kept").iter().map(|k| k.refused.host.clone()).collect();
    assert_eq!(refused[0], "evil.test");
    assert!(refused.contains(&"good.example.com:22".to_string()), "{refused:?}");
}

#[tokio::test]
async fn a_listed_name_that_leads_inside_is_refused() {
    let s = state(&["good.example.com"]);
    for inside in [
        "127.0.0.1",
        "10.0.0.8",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "::",
        "fe80::1",
        "fd00::1",
        "::ffff:127.0.0.1",
        "64:ff9b::7f00:1",
    ] {
        let (look, _) = finds(vec![vec![inside]]);
        let got = answer(&s, look.as_ref(), "CONNECT good.example.com:443 HTTP/1.1\r\n\r\n").await;
        assert!(got.starts_with("HTTP/1.1 403 ") && got.contains("leads to"), "{inside}: {got}");
    }
}

/// The same name first leads to a listed address, then (the answer changed) to one that is not.
#[tokio::test]
async fn a_changed_answer_of_the_resolver_is_looked_at_anew() {
    let port = echo().await;
    let s = state(&[&format!("good.example.com:{port}"), &format!("127.0.0.1:{port}")]);
    let (look, asked) = finds(vec![vec!["127.0.0.1"], vec!["127.0.0.2"]]);
    let request = format!("CONNECT good.example.com:{port} HTTP/1.1\r\n\r\nhello");
    let got = answer(&s, look.as_ref(), &request).await;
    assert_eq!(got, "HTTP/1.1 200 Connection established\r\n\r\nHERE:hello");
    let got = answer(&s, look.as_ref(), &request).await;
    assert!(got.starts_with("HTTP/1.1 403 ") && got.contains(&format!("127.0.0.2:{port}")), "{got}");
    assert_eq!(asked.lock().expect("asked").len(), 2);
}

#[tokio::test]
async fn an_address_is_reached_only_where_it_is_listed_itself() {
    let port = echo().await;
    let (look, asked) = finds(vec![vec![]]);
    let s = state(&[&format!("127.0.0.0/8:{port}")]);
    let got = answer(&s, look.as_ref(), &format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\nx")).await;
    assert!(got.ends_with("HERE:x"), "{got}");
    // `localhost` listed is this machine, and no other name that leads to it is.
    let s = state(&[&format!("localhost:{port}"), &format!("good.example.com:{port}")]);
    let got = answer(&s, system().as_ref(), &format!("CONNECT localhost:{port} HTTP/1.1\r\n\r\nx")).await;
    assert!(got.ends_with("HERE:x"), "{got}");
    let (back, _) = finds(vec![vec!["127.0.0.1"]]);
    let got = answer(&s, back.as_ref(), &format!("CONNECT good.example.com:{port} HTTP/1.1\r\n\r\nx")).await;
    assert!(got.starts_with("HTTP/1.1 403 "), "{got}");
    // Written in another way, an address is still not in the list.
    let got = answer(&s, look.as_ref(), &format!("CONNECT 2130706433:{port} HTTP/1.1\r\n\r\n")).await;
    assert!(got.starts_with("HTTP/1.1 403 "), "{got}");
    assert!(asked.lock().expect("asked").is_empty());
}

#[tokio::test]
async fn a_plain_request_goes_on_as_the_host_expects_it_and_names_no_other() {
    let port = echo().await;
    let s = state(&[&format!("localhost:{port}")]);
    let request = format!(
        "POST http://localhost:{port}?q=1 HTTP/1.1\r\nHost: other.test\r\nProxy-Authorization: Basic eA==\r\n\
         Connection: keep-alive, x-mine, content-length\r\nX-Mine: 1\r\nContent-Length: 4\r\nAccept: */*\r\n\r\nbody"
    );
    let got = answer(&s, system().as_ref(), &request).await;
    assert_eq!(
        got,
        format!(
            "HERE:POST /?q=1 HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 4\r\nAccept: */*\r\n\
             Connection: close\r\n\r\nbody"
        )
    );
}

#[tokio::test]
async fn an_old_programs_request_stays_one() {
    let port = echo().await;
    let s = state(&[&format!("localhost:{port}")]);
    let got = answer(&s, system().as_ref(), &format!("GET http://localhost:{port}/a HTTP/1.0\r\n\r\n")).await;
    assert!(got.starts_with("HERE:GET /a HTTP/1.0\r\n"), "{got}");
}

#[tokio::test]
async fn an_address_inside_is_refused_as_one_and_not_as_a_host_to_ask_about() {
    let s = state(&["good.example.com"]);
    let (look, _) = finds(vec![vec![]]);
    for (inside, public) in [("127.0.0.1:5432", false), ("[fd00::1]:443", false), ("93.184.215.14:443", true)] {
        let got = answer(&s, look.as_ref(), &format!("CONNECT {inside} HTTP/1.1\r\n\r\n")).await;
        assert!(got.starts_with("HTTP/1.1 403 "), "{got}");
        let why = s.refused.lock().expect("kept").back().map(|k| k.refused.why.clone()).expect("kept");
        assert_eq!(why == Why::NotListed, public, "{inside}: {why:?}");
    }
}

/// A command that ended leaves no connection behind it, whatever its host does: neither one that never closes nor one
/// that never reads.
#[tokio::test]
async fn a_host_that_never_ends_does_not_keep_a_place_for_ever() {
    const LEFT: Duration = Duration::from_millis(50);
    let in_time = |f| tokio::time::timeout(Duration::from_secs(60), f);
    let (ours, s) = tokio::io::duplex(64);
    let (there, _silent) = tokio::io::duplex(64);
    drop(ours);
    in_time(carry(s, there, LEFT)).await.expect("ended, its command gone");
    let (mut ours, s) = tokio::io::duplex(1024);
    let (there, _deaf) = tokio::io::duplex(64);
    ours.write_all(&[0; 512]).await.expect("sent");
    drop(ours);
    in_time(carry(s, there, LEFT)).await.expect("ended, its host reading nothing");
}

#[tokio::test]
async fn a_connection_both_sides_hold_may_be_silent_for_longer() {
    let (mut ours, s) = tokio::io::duplex(64);
    let (there, mut host) = tokio::io::duplex(64);
    let carried = tokio::spawn(carry(s, there, Duration::from_millis(20)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut got = [0u8; 5];
    host.write_all(b"event").await.expect("it stands");
    ours.read_exact(&mut got).await.expect("came");
    assert_eq!(&got, b"event");
    ours.write_all(b"hello").await.expect("it stands");
    host.read_exact(&mut got).await.expect("came");
    assert_eq!(&got, b"hello");
    drop((ours, host));
    carried.await.expect("ended");
}

#[tokio::test]
async fn a_request_that_could_be_read_in_two_ways_is_not_carried_out() {
    let s = state(&["good.example.com", "localhost"]);
    let (look, asked) = finds(vec![vec!["127.0.0.1"]]);
    for request in [
        "GET / HTTP/1.1\r\nHost: good.example.com\r\n\r\n",
        "GET https://good.example.com/ HTTP/1.1\r\n\r\n",
        "GET ftp://good.example.com/ HTTP/1.1\r\n\r\n",
        "GET http://good.example.com@evil.test/ HTTP/1.1\r\n\r\n",
        "GET http://good.example.com\\@evil.test/ HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com:443:80 HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com:99999 HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com:443 evil.test:443 HTTP/1.1\r\n\r\n",
        "CONNECT good.example.com:443\nHost: x HTTP/1.1\r\n\r\n",
        "GET http://good.example.com/ HTTP/1.1\r\nA: 1\rHost: x\r\n\r\n",
        "GET http://good.example.com/ HTTP/1.1\r\nA: 1\r\n Host: x\r\n\r\n",
        "GET http://good.example.com/ HTTP/2\r\n\r\n",
        "\r\n\r\n",
    ] {
        let got = answer(&s, look.as_ref(), request).await;
        assert!(got.starts_with("HTTP/1.1 400 "), "{request:?}: {got}");
    }
    assert!(asked.lock().expect("asked").is_empty());
    let long = format!("GET http://good.example.com/ HTTP/1.1\r\nA: {}", "x".repeat(HEAD + 8192));
    assert!(answer(&s, look.as_ref(), &long).await.starts_with("HTTP/1.1 431 "));
}

#[tokio::test]
async fn a_host_that_does_not_answer_is_said_and_is_no_refusal() {
    // A port nothing listens on: held for the test, so that no other program takes it meanwhile.
    let held = tokio::net::TcpSocket::new_v4().expect("a socket");
    held.bind("127.0.0.1:0".parse().expect("an address")).expect("a port");
    let port = held.local_addr().expect("it").port();
    let s = state(&[&format!("localhost:{port}")]);
    let got = answer(&s, system().as_ref(), &format!("CONNECT localhost:{port} HTTP/1.1\r\n\r\n")).await;
    assert!(got.starts_with("HTTP/1.1 502 ") && got.contains("could not be reached"), "{got}");
    assert!(s.refused.lock().expect("kept").is_empty());
}
