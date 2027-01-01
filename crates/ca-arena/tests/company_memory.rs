//! The company-memory client against a stub of the server as it was agreed (the real server is not built yet): each
//! policy, a 422 blocked item, paging, provenance, and an Arena that has none.

use ca_arena::ArenaClient;
use ca_arena::company_memory::{Mode, Proposal, Shared, State};
use ca_core::Secret;
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(server: &MockServer) -> ArenaClient {
    ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client")
}

fn proposal() -> Proposal {
    Proposal {
        text: "Builds use make ci".into(),
        tags: vec!["build".into()],
        scope: "project".into(),
        project: "github.com/acme/app".into(),
        source_id: "m7".into(),
        agent: None,
    }
}

async fn policy(server: &MockServer, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/api/code-arena/company-memory/policy"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn the_three_policies_and_what_you_may() {
    for (word, mode) in
        [("off", Mode::Off), ("limited", Mode::Limited), ("approval", Mode::Approval), ("future", Mode::Off)]
    {
        let server = MockServer::start().await;
        policy(
            &server,
            json!({"mode": word, "scopes": ["project"], "tags": ["build"], "you": {"share": true, "agentShare": false}, "maxChars": 400}),
        )
        .await;
        let p = client(&server).company_policy().await.expect("asked").expect("there");
        assert_eq!(p.mode, mode, "{word}");
        assert_eq!(
            (p.scopes.clone(), p.tags.clone(), p.max_chars),
            (vec!["project".to_string()], vec!["build".to_string()], 400)
        );
        assert!(p.you.share && !p.you.agent_share);
    }
}

#[tokio::test]
async fn an_arena_without_company_memory_is_none_not_an_error() {
    let server = MockServer::start().await;
    let c = client(&server);
    assert_eq!(c.company_policy().await.expect("ok"), None);
    assert_eq!(c.company_share(&proposal()).await.expect("ok"), None);
    assert_eq!(c.company_items("p", None).await.expect("ok"), None);
    assert_eq!(c.company_mine().await.expect("ok"), None);
    assert_eq!(c.company_unshare("x").await.expect("ok"), None);
}

#[tokio::test]
async fn a_proposal_goes_with_its_source_and_its_state_comes_back() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/company-memory"))
        .and(body_json(json!({
            "text": "Builds use make ci", "tags": ["build"], "scope": "project",
            "project": "github.com/acme/app", "sourceId": "m7"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": "c1", "state": "proposed"})))
        .mount(&server)
        .await;
    let got = client(&server).company_share(&proposal()).await.expect("ok");
    assert_eq!(got, Some(Shared::Taken { id: "c1".into(), state: State::Proposed }));
}

#[tokio::test]
async fn a_blocked_item_is_the_servers_word_not_an_error() {
    let server = MockServer::start().await;
    for (why, blocked) in [("a token in it", "secret"), ("scope not taken", "policy")] {
        Mock::given(method("POST"))
            .and(path("/api/code-arena/company-memory"))
            .and(body_json(json!({
                "text": format!("t-{blocked}"), "tags": [], "scope": "project", "project": "p", "sourceId": "s"
            })))
            .respond_with(ResponseTemplate::new(422).set_body_json(json!({"blocked": blocked, "why": why})))
            .mount(&server)
            .await;
        let p = Proposal {
            text: format!("t-{blocked}"),
            tags: vec![],
            scope: "project".into(),
            project: "p".into(),
            source_id: "s".into(),
            agent: None,
        };
        assert_eq!(
            client(&server).company_share(&p).await.expect("ok"),
            Some(Shared::Blocked { blocked: blocked.into(), why: why.into() })
        );
    }
}

#[tokio::test]
async fn pages_are_followed_by_their_cursor_with_provenance() {
    let server = MockServer::start().await;
    let item = |id: &str, by: &str| {
        json!({"id": id, "text": format!("text {id}"), "tags": ["t"], "scope": "project", "author": "alice",
               "approvedBy": by, "approvedAt": "2027-01-01T10:00:00Z", "sourceId": "m1", "sources": ["chat:9"]})
    };
    Mock::given(method("GET"))
        .and(path("/api/code-arena/company-memory"))
        .and(query_param("project", "github.com/acme/app"))
        .and(query_param("cursor", "p2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [item("c3", "bob")], "next": null})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/company-memory"))
        .and(query_param("project", "github.com/acme/app"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"items": [item("c1", "bob"), item("c2", "carol")], "next": "p2"})),
        )
        .with_priority(5)
        .mount(&server)
        .await;
    let all = client(&server).company_items("github.com/acme/app", None).await.expect("ok").expect("there");
    assert_eq!(all.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["c1", "c2", "c3"]);
    assert_eq!((all[1].author.as_str(), all[1].approved_by.as_str()), ("alice", "carol"));
    assert_eq!(all[0].sources, ["chat:9"]);
}

#[tokio::test]
async fn a_cursor_that_comes_back_is_not_followed_forever() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/company-memory"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"items": [{"id": "c1", "text": "t"}], "next": "same"})),
        )
        .mount(&server)
        .await;
    let all = client(&server).company_items("p", None).await.expect("ok").expect("there");
    assert_eq!(all.len(), 2, "the first page, and the page its cursor named once");
}

#[tokio::test]
async fn your_own_items_with_their_state_and_taking_one_back() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/company-memory"))
        .and(query_param("mine", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": [
            {"id": "c1", "text": "a", "state": "approved", "sourceId": "m1"},
            {"id": "c2", "text": "b", "state": "private", "sourceId": "m2"},
            {"id": "c3", "text": "c", "state": "rejected", "sourceId": "m3"},
            {"id": "c4", "text": "d", "state": "proposed", "sourceId": "m4"},
            {"id": "c5", "text": "e", "state": "later", "sourceId": "m5"}]})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/company-memory/c1"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/company-memory/nope"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"status": "memory", "error": "none of yours"})))
        .mount(&server)
        .await;
    let c = client(&server);
    let mine = c.company_mine().await.expect("ok").expect("there");
    let states: Vec<&str> = mine.iter().map(|m| m.state.name()).collect();
    assert_eq!(states, ["approved", "private", "rejected", "proposed", "unknown"]);
    assert_eq!(c.company_unshare("c1").await.expect("ok"), Some(true));
    assert_eq!(c.company_unshare("nope").await.expect("ok"), Some(false));
}
