use std::time::Duration;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

fn ip(s: &str) -> IpAddr {
    s.parse().expect("address")
}

/// A fetcher that, like a program's, refuses loopback.
fn strict() -> Fetcher {
    Fetcher::new(None).expect("client")
}

/// A fetcher that lets a test's own servers through, by their ports only.
fn letting(servers: &[&MockServer]) -> Fetcher {
    let mut f = strict();
    f.allow = servers.iter().map(|s| s.address().port()).collect();
    f
}

#[test]
fn the_production_check_refuses_every_address_that_is_not_the_publics() {
    for a in [
        "0.0.0.0",
        "0.1.2.3",
        "127.0.0.1",
        "127.9.9.9",
        "10.0.0.1",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.1",
        "169.254.169.254",
        "169.254.0.1",
        "100.64.0.1",
        "100.127.255.255",
        "224.0.0.1",
        "239.255.255.255",
        "255.255.255.255",
        "240.0.0.1",
        "192.0.2.1",
        "198.18.0.1",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:8.8.8.8",
        "::127.0.0.1",
        "fc00::1",
        "fd00:ec2::254",
        "fe80::1",
        "fec0::1",
        "ff02::1",
        "64:ff9b::7f00:1",
        "64:ff9b::a9fe:a9fe",
        "64:ff9b:1::1",
        "2002:7f00:1::",
        "2002:a9fe:a9fe::",
        "2001::1",
        "2001:db8::1",
        "100::1",
    ] {
        assert!(refused_address(ip(a)).is_some(), "{a} is refused");
    }
    for a in [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "172.15.0.1",
        "172.32.0.1",
        "100.63.0.1",
        "100.128.0.1",
        "198.17.0.1",
        "2606:4700:4700::1111",
        "2001:4860:4860::8888",
        "64:ff9b::808:808",
        "2002:808:808::",
    ] {
        assert_eq!(refused_address(ip(a)), None, "{a} is the public's");
    }
}

#[test]
fn a_host_that_is_loopback_in_any_form_is_refused_by_the_guard_with_no_test_switch() {
    let f = strict();
    for u in [
        "http://127.0.0.1/",
        "http://127.0.0.1:8080/x",
        "http://2130706433/",
        "http://0x7f.1/",
        "http://017700000001/",
        "http://0177.0.0.1/",
        "http://0x7f000001/",
        "http://127.1/",
        "http://0/",
        "http://[::1]/",
        "http://[::ffff:127.0.0.1]/",
        "http://[::ffff:7f00:1]/",
        "http://169.254.169.254/latest/meta-data/",
        "http://2852039166/",
        "http://100.64.0.9/",
        "http://10.1.2.3:9000/",
        "http://[fd00:ec2::254]/",
        "http://localhost/",
        "http://LOCALHOST./",
        "http://app.localhost:3000/",
    ] {
        let url = Url::parse(u).expect(u);
        let said = f.guard(&url).expect_err(u).0;
        assert!(said.contains("refused"), "{u}: {said}");
    }
    for u in ["ftp://example.com/", "file:///etc/passwd", "http://user:pw@example.com/", "http://user@example.com/"] {
        assert!(f.guard(&Url::parse(u).expect(u)).is_err(), "{u}");
    }
    assert!(f.guard(&Url::parse("https://example.com/a?b=1").expect("url")).is_ok());
    assert!(f.guard(&Url::parse("http://8.8.8.8/").expect("url")).is_ok());
}

#[test]
fn the_resolver_keeps_the_public_addresses_and_refuses_a_name_with_none() {
    let sock = |a: &str| SocketAddr::new(ip(a), 0);
    let mixed =
        keep_allowed("x.example", vec![sock("10.0.0.1"), sock("93.184.216.34"), sock("::1")]).expect("one left");
    assert_eq!(mixed, vec![sock("93.184.216.34")]);
    let said = keep_allowed("rebind.example", vec![sock("127.0.0.1")]).expect_err("refused");
    assert!(said.starts_with("web_fetch refused: rebind.example resolves to a loopback"), "{said}");
    assert!(keep_allowed("none.example", vec![]).is_err());
}

#[test]
fn only_text_json_and_xml_are_read() {
    for t in [
        "text/html; charset=utf-8",
        "TEXT/plain",
        "application/json",
        "application/ld+json",
        "application/xml",
        "application/atom+xml; charset=utf-8",
        "application/vnd.api+json",
    ] {
        assert!(textual(t), "{t}");
    }
    for t in ["image/png", "application/pdf", "application/octet-stream", "video/mp4", "application/zip", ""] {
        assert!(!textual(t), "{t}");
    }
}

#[tokio::test]
async fn a_page_is_read_with_its_type_and_no_cookie_or_credential_goes_with_it() {
    let s = MockServer::start().await;
    Mock::given(path("/a"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "sid=1; Path=/")
                .set_body_raw("<p>hello</p>", "text/html; charset=utf-8"),
        )
        .mount(&s)
        .await;
    let f = letting(&[&s]);
    let url = format!("{}/a", s.uri());
    let page = f.get(&url, DEFAULT_BYTES).await.expect("page");
    assert_eq!((page.status, page.body.as_slice(), page.cut), (200, b"<p>hello</p>".as_slice(), false));
    assert_eq!(page.content_type.as_deref(), Some("text/html; charset=utf-8"));
    f.get(&url, DEFAULT_BYTES).await.expect("again");
    for r in s.received_requests().await.expect("log") {
        assert_eq!(r.method.as_str(), "GET");
        assert!(r.headers.get("cookie").is_none(), "no cookie comes back");
        assert!(r.headers.get("authorization").is_none());
        assert_eq!(r.headers.get("user-agent").and_then(|v| v.to_str().ok()), Some(ca_core::user_agent().as_str()));
    }
}

#[tokio::test]
async fn a_program_refuses_a_server_on_this_machine() {
    let s = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("secret")).mount(&s).await;
    let said = strict().get(&s.uri(), DEFAULT_BYTES).await.expect_err("loopback").0;
    assert!(said.contains("loopback") && said.contains("refused"), "{said}");
    assert!(s.received_requests().await.expect("log").is_empty(), "nothing was asked of it");
}

#[tokio::test]
async fn a_redirect_to_another_port_of_the_host_is_told_and_not_followed() {
    let ok = MockServer::start().await;
    let inner = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("inner")).mount(&inner).await;
    // `ok` is let through; `inner` (another port on this machine) is not.
    Mock::given(path("/go"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("{}/x", inner.uri())))
        .mount(&ok)
        .await;
    let page = letting(&[&ok]).get(&format!("{}/go", ok.uri()), DEFAULT_BYTES).await.expect("told");
    assert_eq!(page.moved_to, Some(format!("{}/x", inner.uri())));
    assert!(inner.received_requests().await.expect("log").is_empty());
}

#[tokio::test]
async fn a_redirect_to_another_host_is_told_and_not_followed_and_the_same_host_is() {
    let s = MockServer::start().await;
    let port = s.address().port();
    Mock::given(path("/same"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/there"))
        .mount(&s)
        .await;
    Mock::given(path("/there")).respond_with(ResponseTemplate::new(200).set_body_string("there")).mount(&s).await;
    Mock::given(path("/away"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", format!("http://localhost:{port}/there")))
        .mount(&s)
        .await;
    let f = letting(&[&s]);
    let page = f.get(&format!("{}/same", s.uri()), DEFAULT_BYTES).await.expect("followed");
    assert_eq!((page.body.as_slice(), page.hops), (b"there".as_slice(), 1));
    assert!(page.url.ends_with("/there"));
    let page = f.get(&format!("{}/away", s.uri()), DEFAULT_BYTES).await.expect("told");
    assert_eq!(page.moved_to.as_deref(), Some(format!("http://localhost:{port}/there").as_str()));
    assert!(page.body.is_empty());
}

#[tokio::test]
async fn redirects_stop_after_five() {
    let s = MockServer::start().await;
    for n in 0..8 {
        Mock::given(path(format!("/r{n}")))
            .respond_with(ResponseTemplate::new(302).insert_header("location", format!("/r{}", n + 1)))
            .mount(&s)
            .await;
    }
    let said = letting(&[&s]).get(&format!("{}/r0", s.uri()), DEFAULT_BYTES).await.expect_err("too many").0;
    assert!(said.contains("more than 5 redirects"), "{said}");
    // Five are followed.
    Mock::given(path("/r5"))
        .respond_with(ResponseTemplate::new(200).set_body_string("end"))
        .with_priority(1)
        .mount(&s)
        .await;
    let page = letting(&[&s]).get(&format!("{}/r0", s.uri()), DEFAULT_BYTES).await.expect("five hops");
    assert_eq!((page.hops, page.body.as_slice()), (5, b"end".as_slice()));
}

#[tokio::test]
async fn a_big_body_is_cut_at_the_cap_and_said() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("a".repeat(5000), "text/plain"))
        .mount(&s)
        .await;
    let page = letting(&[&s]).get(&s.uri(), 1000).await.expect("page");
    assert_eq!((page.body.len(), page.cut, page.length), (1000, true, Some(5000)));
    let page = letting(&[&s]).get(&s.uri(), 5000).await.expect("exactly");
    assert_eq!((page.body.len(), page.cut), (5000, false));
}

#[tokio::test]
async fn a_binary_type_is_refused_before_its_body_is_read() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(vec![0u8, 1, 2], "image/png"))
        .mount(&s)
        .await;
    let said = letting(&[&s]).get(&s.uri(), DEFAULT_BYTES).await.expect_err("binary").0;
    assert!(said.contains("image/png") && said.contains("not text"), "{said}");
}

#[tokio::test]
async fn an_answer_with_no_type_and_a_binary_body_is_refused() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\n\x00\x01\x02\x03")
                .await;
        }
    });
    let mut f = strict();
    f.allow = vec![port];
    let said = f.get(&format!("http://127.0.0.1:{port}/"), DEFAULT_BYTES).await.expect_err("binary").0;
    assert!(said.contains("binary"), "{said}");
}

#[tokio::test]
async fn a_slow_server_is_stopped_at_the_time_cap() {
    let s = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(5)))
        .mount(&s)
        .await;
    let mut f = letting(&[&s]);
    f.time = Duration::from_millis(300);
    let began = std::time::Instant::now();
    let said = f.get(&s.uri(), DEFAULT_BYTES).await.expect_err("timeout").0;
    assert!(said.contains("did not finish within"), "{said}");
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn the_proxy_hosts_are_read_from_the_values() {
    let v = ["http://Proxy.Corp:3128", "10.0.0.5:8080", "socks5://s.corp", "not a url ::"].map(String::from);
    assert_eq!(hosts_of(v.into_iter()), ["proxy.corp", "10.0.0.5", "s.corp"]);
}

#[tokio::test]
async fn the_clients_resolver_refuses_a_name_that_is_this_machine() {
    let r = Filtered { proxies: vec![] };
    let name: Name = "localhost".parse().expect("name");
    let said = r.resolve(name).await.err().expect("refused").to_string();
    assert!(said.contains("refused"), "{said}");
    // The proxy's own name is let through.
    let r = Filtered { proxies: vec!["localhost".into()] };
    let name: Name = "localhost".parse().expect("name");
    assert!(r.resolve(name).await.is_ok());
}
