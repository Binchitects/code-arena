use std::path::Path;
use std::time::Duration;

use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::remote_way::channels::tests::joined;
use crate::remote_way::channels::{Channels, End, Heard};

const KEY: &str = "sk-this-computer-s-own";

/// An exit to `arena` (its gateway is `arena`/gw) and the host's end of a line to it.
struct Played {
    exit: Arc<Exit>,
    host: Arc<Channels>,
    data: tempfile::TempDir,
}

type Answer = (u16, Vec<(String, String)>, Vec<u8>);

impl Played {
    fn of(own: Own, may: May, most: u64) -> Played {
        let data = tempfile::tempdir().expect("data");
        let mut exit = Exit::new(own, "dev@box".into(), data.path().to_path_buf());
        exit.most = most;
        exit.lets(may);
        let exit = Arc::new(exit);
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (mut at_window, _) = joined(w, h.clone());
        let e = exit.clone();
        tokio::spawn(async move {
            while let Some(Heard::Opened(what, ch)) = at_window.recv().await {
                let e = e.clone();
                tokio::spawn(async move { e.serve(&what["arena"], ch).await });
            }
        });
        Played { exit, host: h, data }
    }

    fn to(arena: &MockServer, may: May) -> Played {
        Self::of(signed_in(&arena.uri()), may, MOST_BODY)
    }

    async fn ask(&self, ask: Value, body: &[u8]) -> Answer {
        let Channel { mut tx, mut rx } = self.host.open(&json!({"arena": ask})).expect("open");
        for piece in body.chunks(30_000) {
            if tx.send(Bytes::copy_from_slice(piece)).await.is_err() {
                break;
            }
        }
        tx.end();
        let mut got = Vec::new();
        let mut head = Value::Null;
        loop {
            match tokio::time::timeout(Duration::from_secs(30), rx.next()).await.expect("in time") {
                Got::Head(h) => head = h,
                Got::Data(d) => got.extend_from_slice(&d),
                Got::End => break,
                other => panic!("{other:?} after {head}"),
            }
        }
        let headers = serde_json::from_value(head["headers"].clone()).expect("headers");
        (head["status"].as_u64().expect("a status") as u16, headers, got)
    }

    async fn get(&self, to: &str, path: &str) -> Answer {
        self.ask(json!({"to": to, "method": "GET", "path": path, "headers": []}), b"").await
    }
}

fn signed_in(at: &str) -> Own {
    Own { arena: Some((at.into(), KEY.into(), Some(format!("{at}/gw")))), ..Own::default() }
}

fn its(chats: &[&str], files: &[&str]) -> Mutex<Its> {
    let set = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
    Mutex::new(Its { chats: set(chats), files: set(files) })
}

fn filled(row: &str) -> String {
    row.replace("{chat}", "chat-1").replace("{file}", "file-1").replace("{id}", "a7:2")
}

fn rows() -> impl Iterator<Item = (To, &'static Row)> {
    let of = |to: To, rows: &'static [Row]| rows.iter().map(move |r| (to.clone(), r));
    of(To::Gateway, GATEWAY).chain(of(To::Provider("gpu".into()), PROVIDER)).chain(of(To::Arena, ARENA))
}

/// The log is where a person looks for a host that asks what it may not: what a host's own program asks every time it
/// starts must not use up the one line there is.
#[tokio::test]
async fn what_a_host_may_not_ask_is_said_in_the_log_whatever_its_own_program_asked_before() {
    let data = tempfile::tempdir().expect("data");
    let exit = Exit::new(Own::default(), "dev@box".into(), data.path().to_path_buf());
    exit.lets(May::Models);
    // Asked by every session as it begins, with the tools or without: no sign of anything.
    let memories = "/api/code-arena/memories?project=p";
    assert!(exit.with_the_tools(&To::Arena, "GET", memories));
    assert_eq!(exit.odd("GET", memories, true), None);
    assert!(!exit.with_the_tools(&To::Arena, "GET", "/api/auth/me"));
    let said = exit.odd("GET", "/api/auth/me?all=1", false).expect("it is said");
    assert!(said.contains("dev@box") && said.contains("GET /api/auth/me") && !said.contains("all=1"), "{said}");
    assert_eq!(exit.odd("GET", "/api/auth/me?all=2", false), None, "the same is said once");
    assert!(exit.odd("POST", "/api/auth/logout", false).is_some(), "another is said too");
    // A host that asks a thousand things fills no log.
    let more = (0..1000).filter(|n| exit.odd("GET", &format!("/api/x/{n}"), false).is_some()).count();
    assert!((1..=MOST_SAID).contains(&more), "{more}");
}

#[test]
fn every_row_is_let_through_as_it_stands_and_no_other_method_of_it() {
    let its = its(&["chat-1"], &["file-1"]);
    for (to, row) in rows() {
        let asked = filled(row.path);
        let call = verdict(&to, row.method, &asked, &[], May::Tools, &its).unwrap_or_else(|e| panic!("{asked}: {e:?}"));
        assert_eq!((call.path.as_str(), call.method.as_str()), (asked.as_str(), row.method));
        // The tools' rows only with the tools; nothing at all where nothing is let.
        assert_eq!(verdict(&to, row.method, &asked, &[], May::Models, &its).is_ok(), !row.tools, "{asked}");
        assert!(verdict(&to, row.method, &asked, &[], May::Nothing, &its).is_err(), "{asked}");
        // Each of its keys, once, with odd words in it written out again.
        for key in row.query {
            let q = format!("{asked}?{key}=a%26b%3Dc+d");
            assert_eq!(verdict(&to, row.method, &q, &[], May::Tools, &its).expect("a key of its own").path, q);
            assert!(verdict(&to, row.method, &format!("{q}&{key}=2"), &[], May::Tools, &its).is_err(), "{q} twice");
        }
        for more in ["?admin=1", "?key=", "?limit=1&user=2", "?LIMIT=1"] {
            let q = format!("{asked}{more}");
            assert!(verdict(&to, row.method, &q, &[], May::Tools, &its).is_err(), "{q}");
        }
        for other in ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "get", "TRACE", ""] {
            if !rows().any(|(t, r)| t == to && r.method == other && r.path == row.path) {
                assert!(verdict(&to, other, &asked, &[], May::Tools, &its).is_err(), "{other} {asked}");
            }
        }
    }
    // The only one that takes something away: the mark of a turn that ended.
    let gone: Vec<&str> = rows().filter(|(_, r)| r.method == "DELETE").map(|(_, r)| r.path).collect();
    assert_eq!(gone, ["/api/code-arena/chats/{chat}/turn"]);
}

/// What is asked of Arena or its gateway elsewhere in Code Arena, or is there for a browser, and never for a host.
const REFUSED: &[(&str, &str, &str)] = &[
    ("gateway", "GET", "/v1/metrics"),
    ("gateway", "GET", "/metrics"),
    ("gateway", "GET", "/key/info"),
    ("gateway", "POST", "/key/generate"),
    ("gateway", "GET", "/user/list"),
    ("gateway", "POST", "/v1/files"),
    ("gateway", "GET", "/"),
    ("gateway", "GET", ""),
    ("gateway", "GET", "/api/info"),
    ("provider/gpu", "GET", "/v1/model/info"),
    ("provider/gpu", "POST", "/v1/files"),
    ("arena", "GET", "/v1/models"),
    ("arena", "GET", "/"),
    ("arena", "GET", "/api/auth/me"),
    ("arena", "POST", "/api/auth/login"),
    ("arena", "POST", "/api/auth/login/2fa"),
    ("arena", "POST", "/api/auth/logout"),
    ("arena", "GET", "/api/account/keys/own"),
    ("arena", "POST", "/api/account/keys/own"),
    ("arena", "DELETE", "/api/account/keys/own/a7"),
    ("arena", "POST", "/api/projects"),
    ("arena", "POST", "/api/projects/a7/repositories"),
    ("arena", "GET", "/api/downloads/code-arena/x"),
    ("arena", "GET", "/api/code-arena/chats"),
    ("arena", "GET", "/api/code-arena/chats?limit=1"),
    ("arena", "GET", "/api/code-arena/watch"),
    ("arena", "GET", "/api/code-arena/connect"),
    ("arena", "GET", "/api/code-arena/security?project=p"),
    ("arena", "POST", "/api/code-arena/sign-out"),
    ("arena", "POST", "/api/code-arena/history/search"),
    ("arena", "POST", "/api/code-arena/history/open"),
    ("arena", "GET", "/api/code-arena/agents"),
    ("arena", "POST", "/api/code-arena/agents/a7/run"),
    ("arena", "GET", "/api/code-arena/agents/runs/a7"),
    ("arena", "GET", "/api/code-arena/scheduled"),
    ("arena", "POST", "/api/code-arena/scheduled/a7/run"),
    ("arena", "GET", "/api/code-arena/scheduled/a7/runs"),
    ("arena", "POST", "/api/code-arena/broadcasts/a7/dismiss"),
    ("arena", "POST", "/api/code-arena/checklists"),
    ("arena", "PUT", "/api/code-arena/checklists/a7"),
    ("arena", "DELETE", "/api/code-arena/checklists/a7"),
    ("arena", "DELETE", "/api/code-arena/chats/chat-1"),
    ("arena", "DELETE", "/api/code-arena/chats/chat-1/plan"),
    ("arena", "DELETE", "/api/code-arena/chats/chat-1/goal"),
    ("arena", "DELETE", "/api/code-arena/chats/chat-1/checklist"),
    ("arena", "POST", "/api/code-arena/chats/chat-1/project-work/create_task"),
    ("arena", "POST", "/api/code-arena/memories"),
    ("arena", "DELETE", "/api/code-arena/memories/a7"),
    ("arena", "POST", "/api/code-arena/memories/import"),
    ("arena", "POST", "/api/code-arena/skills"),
    ("arena", "POST", "/api/code-arena/skills/learn"),
    ("arena", "POST", "/api/code-arena/skills/import"),
    ("arena", "GET", "/api/code-arena/company-memory/policy"),
    ("arena", "POST", "/api/code-arena/company-memory"),
    ("arena", "DELETE", "/api/code-arena/company-memory/a7"),
    ("arena", "POST", "/api/code-arena/memories/compact/preview"),
    ("arena", "POST", "/api/code-arena/memories/compact/apply"),
    ("arena", "POST", "/api/code-arena/memories/compact/undo"),
    ("arena", "POST", "/api/code-arena/skills/compact/preview"),
    ("arena", "POST", "/api/code-arena/skills/compact/apply"),
    ("arena", "POST", "/api/code-arena/skills/compact/undo"),
    ("arena", "GET", "/api/code-arena/chats/another"),
    ("arena", "POST", "/api/code-arena/chats/another/messages"),
    ("arena", "GET", "/api/chat/attachments/another/content"),
    ("arena", "POST", "/mcp"),
    ("arena-tools", "POST", "/code"),
    ("arena-tools", "POST", "/"),
    ("arena-tools", "POST", "?x=1"),
    ("arena-tools", "PUT", ""),
    ("core-intel-tools", "POST", "/../api/info"),
];

#[test]
fn what_is_not_listed_is_refused_however_it_is_spelled() {
    let its = its(&["chat-1"], &["file-1"]);
    let refused = |to: &str, method: &str, path: &str| {
        let e = verdict(&To::named(to).expect("a service"), method, path, &[], May::Tools, &its);
        assert!(e.is_err(), "{to} {method} {path} was let through: {e:?}");
    };
    for (to, method, path) in REFUSED {
        refused(to, method, path);
        let Some((first, rest)) = path.strip_prefix('/').and_then(|p| p.split_once('/')) else { continue };
        // The six: a letter written as its number, dots that go up from a path that is let through (plain and written as
        // numbers), a second slash, a slash written as its number, a backslash.
        let up = if *to == "arena" { "/api/code-arena/config" } else { "/v1/models" };
        let ups = |dots: &str| format!("{up}{}{path}", format!("/{dots}").repeat(up.matches('/').count()));
        for spelled in [
            format!("/%{:02x}{}/{rest}", first.as_bytes()[0], &first[1..]),
            ups(".."),
            ups("%2e%2e"),
            format!("/{first}//{rest}"),
            format!("/{first}%2f{rest}"),
            format!("/{first}\\{rest}"),
            // And others.
            ups(".%2E"),
            format!("/{path}"),
            format!("/{first}/./{rest}"),
            format!("/{first}%5c{rest}"),
            format!("/{first}%252f{rest}"),
            format!("/%25{:02x}{}/{rest}", first.as_bytes()[0], &first[1..]),
            path.to_ascii_uppercase(),
            format!("{path}/"),
            format!("{path};x=1"),
            format!("{path}%00"),
            format!("{path}#x"),
            format!("{path}?"),
            format!(" {path}"),
            format!("https://elsewhere.example{path}"),
            format!("@elsewhere.example{path}"),
            path[1..].to_string(),
        ] {
            refused(to, method, &spelled);
        }
    }
    // What is let through is not by any of those spellings that could mean another thing further on.
    for bad in [
        "/api//info",
        "/api/info/",
        "/api/./info",
        "/api/x/../info",
        "/api%2finfo",
        "/api\\info",
        "/api/info;a",
        "/api/info#a",
        "/api/%69nfo%0a",
        "/api/%zz",
        "/api/info%",
        "api/info",
        "/API/info",
        "/api/info\n",
        "/api/ïnfo",
    ] {
        refused("arena", "GET", bad);
    }
    // A letter as its number is the same path, and is written out plainly.
    let plain = verdict(&To::Arena, "GET", "/api/%69nfo", &[], May::Models, &its).expect("the same path");
    assert_eq!(plain.path, "/api/info");
    // Nobody's chat is asked about only to learn what an Arena has.
    let nobody = |m| verdict(&To::Arena, m, &format!("/api/code-arena/chats/{NOBODY}/goal"), &[], May::Models, &its);
    assert!(nobody("GET").is_ok() && nobody("PUT").is_err());
    for no in ["", "gateways", "provider/", "provider/../x", "provider/GPU", "http://x", "port", "file"] {
        assert_eq!(To::named(no), None, "{no}");
    }
}

/// Every path of Arena's that its client names is in one of the two lists: one added there later fails here until
/// somebody has said whether a host may ask it.
#[test]
fn every_path_arena_s_client_names_is_let_through_or_refused_by_name() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-arena/src");
    let named = regex::Regex::new(r#""(?:\{API\}|\{api\}|\{ROOT\}|/api)(?:/[^"]*)?""#).expect("regex");
    let hole = regex::Regex::new(r"\{[^}]*\}").expect("regex");
    let shape = |p: &str| {
        let p = p.split('?').next().unwrap_or("");
        hole.replace_all(p, "*").trim_end_matches('/').to_string()
    };
    let known: HashSet<String> = ARENA
        .iter()
        .map(|r| shape(r.path))
        .chain(REFUSED.iter().filter(|r| r.0 == "arena").map(|r| {
            let ids = ["a7", "chat-1", "another", "create_task", "x"];
            let parts = r.2.split('?').next().unwrap_or("").split('/');
            parts.map(|p| if ids.contains(&p) { "*" } else { p }).collect::<Vec<_>>().join("/")
        }))
        .collect();
    let mut seen = 0;
    for file in std::fs::read_dir(&src).expect("sources").flatten() {
        let text = std::fs::read_to_string(file.path()).expect("source");
        let text = text.split("#[cfg(test)]").next().unwrap_or("");
        for m in named.find_iter(text) {
            let p = m.as_str().trim_matches('"');
            let p = p.replace("{API}", "/api/code-arena").replace("{api}", "/api/code-arena");
            let p = shape(&p.replace("{ROOT}", "/api/downloads/code-arena"));
            // The two roots by themselves are no path that is asked.
            if ["/api/code-arena", "/api/downloads/code-arena", "/api/downloads/code-arena-releases"]
                .contains(&p.as_str())
            {
                continue;
            }
            seen += 1;
            // `project-work/{function}` is one of three, by name.
            let p = p.replace("/project-work/*", "/project-work/project_plan");
            assert!(
                known.contains(&p),
                "{p} ({}): may a host ask it? Put it in ARENA or REFUSED.",
                file.path().display()
            );
        }
    }
    assert!(seen > 40, "only {seen} were found: the sources are written another way now");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_arrives_with_this_computer_s_key_and_only_the_headers_that_are_listed() {
    let arena = MockServer::start().await;
    let answer = ResponseTemplate::new(200)
        .insert_header("set-cookie", "session=1")
        .insert_header("x-internal", "gpu-7")
        .insert_header("retry-after", "3")
        .set_body_string("{\"ok\":true}");
    Mock::given(method("POST")).and(path("/gw/v1/messages")).respond_with(answer).mount(&arena).await;
    let p = Played::to(&arena, May::Models);
    let headers = [
        ("Content-Type", "application/json"),
        ("anthropic-version", "2023-06-01"),
        ("Authorization", "Bearer sk-the-host-s"),
        ("x-api-key", "sk-the-host-s"),
        ("Cookie", "a=b"),
        ("X-Arena-Admin", "1"),
        ("X-Forwarded-For", "10.0.0.1"),
        ("Host", "elsewhere.example"),
        ("Core-Intel-Scope", "all"),
        ("X-Requested-With", "x"),
    ];
    let ask = json!({"to": "gateway", "method": "POST", "path": "/v1/messages", "headers": headers, "length": 2});
    let (status, back, body) = p.ask(ask, b"{}").await;
    assert_eq!((status, body.as_slice()), (200, b"{\"ok\":true}".as_slice()));
    let mut back: Vec<&str> = back.iter().map(|(n, _)| n.as_str()).collect();
    back.sort_unstable();
    assert_eq!(back, ["content-length", "content-type", "retry-after"]);
    let got: Vec<Request> = arena.received_requests().await.expect("kept");
    let mut names: Vec<&str> = got[0].headers.keys().map(|n| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["accept", "anthropic-version", "authorization", "content-length", "content-type", "host", "user-agent"],
        "what is not listed does not arrive"
    );
    assert_eq!(got[0].headers["authorization"], format!("Bearer {KEY}"));
    assert_eq!(p.exit.asked(), 1);
    // What a window left open asks by itself does not make the number grow.
    for (to, path) in [
        ("gateway", "/v1/models"),
        ("gateway", "/v1/model/info"),
        ("arena", "/api/code-arena/config"),
        ("arena", "/api/code-arena/preferences"),
        ("arena", "/api/code-arena/broadcasts"),
    ] {
        assert_ne!(p.get(to, path).await.0, 403, "{path}");
    }
    assert_eq!(p.exit.asked(), 1);
    p.get("arena", "/api/projects").await;
    assert_eq!(p.exit.asked(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_path_and_an_unlisted_key_never_arrive_and_say_where_to_go() {
    let arena = MockServer::start().await;
    let p = Played::to(&arena, May::Models);
    for path in
        ["/api/auth/me", "/api/projects?all=1", "/api/code-arena/config/../../auth/me", "/api/code-arena/memories"]
    {
        let (status, _, body) = p.get("arena", path).await;
        assert_eq!(status, 403, "{path}");
        assert_eq!(serde_json::from_slice::<Value>(&body).expect("json")["error"], NOT_FROM_A_HOST);
    }
    // A list of chats is refused as a request that does not hold: a session goes on without it.
    assert_eq!(p.get("arena", "/api/code-arena/chats?limit=1").await.0, 400);
    assert_eq!(p.get("somewhere", "/api/info").await.0, 403);
    assert!(arena.received_requests().await.expect("kept").is_empty());
    assert_eq!(p.exit.asked(), 0, "what is refused was not asked");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_is_not_followed_and_not_passed_back() {
    let (arena, other) = (MockServer::start().await, MockServer::start().await);
    let to = format!("{}/api/info", other.uri());
    let moved = ResponseTemplate::new(302).insert_header("location", to.as_str());
    Mock::given(path("/api/projects")).respond_with(moved).mount(&arena).await;
    let p = Played::to(&arena, May::Models);
    let (status, headers, body) = p.get("arena", "/api/projects").await;
    assert_eq!(status, 502);
    let said = format!("{headers:?}{}", String::from_utf8_lossy(&body));
    assert!(!said.contains(&other.uri()) && !said.contains(KEY), "{said}");
    assert!(other.received_requests().await.expect("kept").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_the_host_s_once_it_made_it_or_the_person_opened_it_there() {
    let arena = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "new-1"})))
        .mount(&arena)
        .await;
    for chat in ["new-1", "picked"] {
        let said = json!({"id": chat, "messages": [{"attachments": [{"id": format!("file-of-{chat}")}]}]});
        Mock::given(method("GET"))
            .and(path(format!("/api/code-arena/chats/{chat}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(said))
            .mount(&arena)
            .await;
    }
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("bytes")).mount(&arena).await;
    let p = Played::to(&arena, May::Models);
    let (of_new, file) = ("/api/code-arena/chats/new-1", "/api/chat/attachments/file-of-new-1/content");
    let (status, _, body) = p.get("arena", of_new).await;
    assert_eq!(status, 403);
    assert!(String::from_utf8_lossy(&body).contains("not begun or opened"), "{}", String::from_utf8_lossy(&body));
    let made = json!({"to": "arena", "method": "POST", "path": "/api/code-arena/chats", "headers": []});
    assert_eq!(p.ask(made, b"{}").await.0, 200);
    // Its files are its own once they were seen in it.
    assert_eq!(p.get("arena", file).await.0, 403);
    assert_eq!(p.get("arena", of_new).await.0, 200);
    assert_eq!(p.get("arena", file).await.0, 200);
    assert_eq!(p.get("arena", "/api/chat/attachments/file-of-picked/content").await.0, 403);
    assert_eq!(p.get("arena", "/api/code-arena/chats/picked").await.0, 403);
    p.exit.has_chat("picked");
    p.exit.has_chat("../../auth");
    assert_eq!(p.get("arena", "/api/code-arena/chats/picked").await.0, 200);
    // Kept for the host: a window on it tomorrow has them still, and one on another host does not.
    let end = std::time::Instant::now() + Duration::from_secs(20);
    let kept = || crate::remote::known::of(p.data.path(), "dev@box").chats;
    while kept().len() < 2 {
        assert!(std::time::Instant::now() < end, "{:?}", kept());
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let next = |host: &str| Exit::new(signed_in(&arena.uri()), host.into(), p.data.path().to_path_buf());
    let has = |e: &Exit| e.its.lock().expect("lock").chats.len();
    assert_eq!((has(&next("dev@box")), has(&next("another"))), (2, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_features_a_host_may_not_use_are_not_said_to_be_there() {
    let arena = MockServer::start().await;
    let all = ["chat", "history", "memory", "skills", "checklists", "checklists.edit", "automation.agents"];
    Mock::given(path("/api/code-arena/capabilities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"features": all, "version": 3})))
        .mount(&arena)
        .await;
    for (may, left) in [
        (May::Models, vec!["chat", "skills", "checklists"]),
        (May::Tools, vec!["chat", "memory", "skills", "checklists"]),
    ] {
        let (status, _, body) = Played::to(&arena, may).get("arena", "/api/code-arena/capabilities").await;
        assert_eq!(status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&body).expect("json"), json!({"features": left, "version": 3}));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sixteen_are_under_way_at_once_and_one_given_up_makes_room() {
    let arena = MockServer::start().await;
    Mock::given(path("/api/projects"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
        .mount(&arena)
        .await;
    Mock::given(path("/api/info")).respond_with(ResponseTemplate::new(200)).mount(&arena).await;
    let p = Played::to(&arena, May::Models);
    let slow = json!({"arena": {"to": "arena", "method": "GET", "path": "/api/projects", "headers": []}});
    let mut open: Vec<Channel> = (0..MOST_ASKED).map(|_| p.host.open(&slow).expect("open")).collect();
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while p.exit.asked() < MOST_ASKED as u64 {
        assert!(std::time::Instant::now() < end, "{}", p.exit.asked());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (status, _, body) = p.get("arena", "/api/info").await;
    assert_eq!(status, 429, "{}", String::from_utf8_lossy(&body));
    open.pop();
    while p.get("arena", "/api/info").await.0 == 429 {
        assert!(std::time::Instant::now() < end, "the one given up still counts");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_too_large_is_refused_by_its_length_and_as_it_comes_both_ways() {
    let arena = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).mount(&arena).await;
    Mock::given(path("/api/info"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 200_000]))
        .mount(&arena)
        .await;
    Mock::given(path("/gw/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 200_000]))
        .mount(&arena)
        .await;
    assert_eq!(MOST_BODY, 100 * 1024 * 1024);
    let p = Played::of(signed_in(&arena.uri()), May::Models, 100_000);
    let mut ask = json!({"to": "gateway", "method": "POST", "path": "/v1/messages", "headers": []});
    assert_eq!(p.ask(ask.clone(), &vec![b'x'; 100_000]).await.0, 200);
    assert_eq!(p.ask(ask.clone(), &vec![b'x'; 100_001]).await.0, 413, "said no length");
    ask["length"] = json!(100_001);
    assert_eq!(p.ask(ask, b"").await.0, 413);
    let whole = arena.received_requests().await.expect("kept").iter().filter(|r| r.method == "POST").count();
    assert_eq!(whole, 1, "only the first came whole");
    // One that is read here first, and one that is passed on as it comes.
    assert_eq!(p.get("arena", "/api/info").await.0, 502);
    let ch = p.host.open(&json!({"arena": {"to": "gateway", "method": "GET", "path": "/v1/models"}})).expect("open");
    let mut rx = ch.rx;
    let mut n = 0;
    let last = loop {
        match rx.next().await {
            Got::Data(d) => n += d.len(),
            Got::Head(_) => {}
            other => break other,
        }
    };
    assert!(n <= 100_000 && matches!(last, Got::Error(ref w) if w == "large"), "{n} {last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_sign_in_here_is_used_from_the_next_request_on() {
    let arena = MockServer::start().await;
    for key in ["sk-before", "sk-after"] {
        Mock::given(path("/api/code-arena/me"))
            .and(header("authorization", format!("Bearer {key}")))
            .and(header("x-requested-with", "code-arena"))
            .respond_with(ResponseTemplate::new(200).set_body_string(key))
            .mount(&arena)
            .await;
    }
    let home = tempfile::tempdir().expect("home");
    let app = crate::app::App {
        paths: ca_core::Paths::under(home.path()),
        settings: ca_settings::Settings::defaults(ca_settings::Env::default()),
        connection: ca_settings::Connection::default(),
        ui: crate::ui::Ui::new(false, true),
        home: None,
    };
    let file = app.paths.credentials_file();
    let sign_in = |key: Option<&str>| {
        let c = ca_settings::Connection {
            url: Some(arena.uri()),
            api_key: key.map(ca_core::Secret::new),
            ..Default::default()
        };
        c.save(&file).expect("saved");
    };
    sign_in(Some("sk-before"));
    let p = Played::of(Own::of(&app), May::Models, MOST_BODY);
    let me = async || p.get("arena", "/api/code-arena/me").await;
    assert_eq!(me().await.2, b"sk-before");
    sign_in(Some("sk-after"));
    assert_eq!(me().await.2, b"sk-after");
    sign_in(None);
    let (status, _, body) = me().await;
    assert_eq!(status, 401);
    assert!(String::from_utf8_lossy(&body).contains("not signed in"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_is_asked_at_its_own_address_with_its_own_key() {
    let gpu = MockServer::start().await;
    Mock::given(path("/v1/messages")).respond_with(ResponseTemplate::new(200)).mount(&gpu).await;
    let mut c = ca_settings::Connection::default();
    for (name, kind) in [("own", "anthropic"), ("gpu", "openai")] {
        c.providers.insert(
            name.into(),
            ca_settings::connection::ProviderEntry {
                kind: Some(kind.into()),
                url: Some(gpu.uri()),
                api_key: Some(ca_core::Secret::new(format!("sk-{name}"))),
                ..Default::default()
            },
        );
    }
    let signed = Signed { connection: c, data: None, client: Default::default() };
    let own = Own { read: Arc::new(Mutex::new(Some((None, Arc::new(signed))))), ..Own::default() };
    let p = Played::of(own, May::Models, MOST_BODY);
    for (name, header, value) in [("own", "x-api-key", "sk-own"), ("gpu", "authorization", "Bearer sk-gpu")] {
        let headers = [("x-api-key", "sk-the-host-s"), ("content-type", "application/json")];
        let to = format!("provider/{name}");
        let ask = json!({"to": to, "method": "POST", "path": "/v1/messages", "headers": headers});
        assert_eq!(p.ask(ask, b"{}").await.0, 200);
        let got = gpu.received_requests().await.expect("kept");
        let last = got.last().expect("one");
        assert_eq!(last.headers[header], value);
        assert_eq!(last.headers.get_all("x-api-key").iter().count(), usize::from(name == "own"));
    }
    assert_eq!(p.get("provider/none", "/v1/models").await.0, 404);
    assert_eq!(p.get("gateway", "/v1/models").await.0, 502, "it knows no gateway");
    assert_eq!(p.get("arena", "/api/info").await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_not_there_is_said_without_the_key() {
    let p = Played::of(signed_in("http://127.0.0.1:9"), May::Tools, MOST_BODY);
    for (to, path) in [("arena", "/api/info"), ("gateway", "/v1/models"), ("arena-tools", "")] {
        let (status, _, body) = p.get(to, path).await;
        let said = String::from_utf8_lossy(&body).into_owned();
        assert_eq!(status, 502, "{said}");
        assert!(said.contains("asked from the window's computer") && !said.contains(KEY), "{said}");
    }
}
