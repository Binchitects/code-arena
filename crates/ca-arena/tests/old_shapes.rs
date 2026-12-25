//! What an Arena of 8.0 on writes, as its C# says it (CodeArenaSync.cs at v8.0.0: `SyncRead`, `SyncMessage`, the
//! list's anonymous object): nulls for what is not there, `summary` an object, ids as guids (an older or other one
//! may write numbers), 200 chats a page at most however many are asked for. Hand-written; no real chat in them.

use ca_arena::ArenaClient;
use ca_arena::chats::{Call, ChatList, SyncRead, calls_of, unread_role};
use ca_core::Secret;
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const READ: &str = include_str!("fixtures/read_8_0_nulls.json");
const LIST: &str = include_str!("fixtures/list_8_0.json");
const NUMBERS: &str = include_str!("fixtures/chats/numbers_and_nulls.json");
const CALLS: &str = include_str!("fixtures/chats/calls.json");

#[test]
fn a_read_full_of_nulls_and_odd_messages_gives_what_can_be_read() {
    let r: SyncRead = serde_json::from_str(READ).expect("a read is a read");
    assert_eq!((r.title.as_str(), r.stamp.as_str(), r.count, r.more, r.fork), ("", "", 0, false, false));
    // The two that are no messages (a string; no role) are left out; the five others stay, in order.
    assert_eq!(r.messages.len(), 5);
    assert_eq!(r.skipped, 2);
    let ids: Vec<_> = r.messages.iter().map(|m| m.id.as_deref().unwrap_or("")).collect();
    assert_eq!(
        ids[..4],
        [
            "11111111-0000-4000-8000-000000000001",
            "11111111-0000-4000-8000-000000000002",
            "11111111-0000-4000-8000-000000000003",
            "11111111-0000-4000-8000-000000000004"
        ]
    );
    assert_eq!(ids[4], "42", "an id that is a number is its digits");
    // A file with no name or type still comes with the message.
    let file = &r.messages[0].attachments.as_ref().expect("attached")[0];
    assert_eq!((file.name.as_str(), file.kind.as_str(), file.content_type.as_str()), ("", "text", ""));
    // Null content is no text; parts are their texts; a float count is a count; a count as text is one.
    assert_eq!(r.messages[1].text(), "");
    assert_eq!(r.messages[1].prompt_tokens, Some(120));
    assert_eq!(r.messages[3].text(), "It parses.");
    assert_eq!(r.messages[3].status.as_deref(), Some("stopped"));
    assert_eq!(r.messages[4].prompt_tokens, Some(7));
}

#[test]
fn calls_written_as_a_list_as_one_object_and_as_text_are_calls() {
    let of = |text: &str| -> Vec<Vec<Call>> {
        let r: SyncRead = serde_json::from_str(text).expect("a read");
        let calls = r.messages.iter().map(|m| calls_of(m.tool_calls.as_ref().unwrap_or(&json!(null)), m.id.as_deref()));
        calls.filter(|c| !c.is_empty()).collect()
    };
    let call = |id: &str, name: &str, arguments: &str| {
        vec![Call { id: id.into(), name: name.into(), arguments: arguments.into() }]
    };
    assert_eq!(of(NUMBERS), [call("call_42_0", "read_file", r#"{"path":"p.rs"}"#)]);
    assert_eq!(of(CALLS), [call("call_w5_0", "grep", "{}"), call("k", "ls", "{}")]);
    assert_eq!(calls_of(&json!([{"function": {"arguments": "{}"}}, 7]), None), []);
}

#[test]
fn a_system_message_is_not_the_models_to_read() {
    assert!(unread_role(" System") && unread_role("developer") && !unread_role("function") && !unread_role("user"));
}

#[test]
fn what_is_no_read_is_an_error_not_an_empty_chat() {
    assert!(serde_json::from_str::<SyncRead>("[1, 2]").is_err());
}

#[test]
fn a_list_with_a_chat_without_an_id_gives_the_others() {
    let l: ChatList = serde_json::from_str(LIST).expect("a list");
    assert_eq!(l.chats.len(), 2);
    assert_eq!(l.skipped, 1);
    assert!(l.more);
    assert_eq!(l.chats[1].title, "");
    assert_eq!(l.chats[1].messages, 0);
    assert!(!l.chats[1].code_arena);
}

fn page(first: usize, n: usize, more: bool) -> serde_json::Value {
    let chats: Vec<_> = (first..first + n)
        .map(|i| json!({"id": format!("c{i}"), "title": format!("t{i}"), "updatedAt": format!("2026-10-{:02}T08:00:00.0000000+00:00", 30 - i), "messages": 1}))
        .collect();
    json!({"chats": chats, "more": more})
}

#[tokio::test]
async fn more_chats_than_arena_gives_at_once_are_asked_for_by_date() {
    let server = MockServer::start().await;
    // The second begins at the oldest date newer than the page's last (so that chats of the last date the page did not
    // hold are not lost to Arena's strict "before"; "+" in a date is "%2B" in a query).
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .and(query_param("before", "2026-10-29T08:00:00.0000000+00:00"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(3, 2, false)))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(0, 3, true)))
        .mount(&server)
        .await;
    let c = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let all = c.chats_upto(500).await.expect("chats");
    assert_eq!(all.chats.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c0", "c1", "c2", "c3", "c4"]);
    assert!(!all.more);
}

#[tokio::test]
async fn an_arena_that_says_more_without_saying_where_is_not_asked_for_ever() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"chats": [], "more": true})))
        .expect(1)
        .mount(&server)
        .await;
    let c = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    assert!(c.chats_upto(500).await.expect("chats").chats.is_empty());
}

#[tokio::test]
async fn chats_updated_at_the_very_instant_a_page_ended_with_are_not_lost_to_the_strict_before() {
    let server = MockServer::start().await;
    let item = |id: &str, at: &str| json!({"id": id, "title": id, "updatedAt": at, "messages": 1});
    // Arena's `before` is strict (updated before): the page of 3 ends in the middle of three chats of one instant.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .and(query_param("before", "2026-10-29T08:00:00.0000000+00:00"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "chats": [item("b", "2026-10-28T08:00:00.0000000+00:00"), item("c", "2026-10-28T08:00:00.0000000+00:00"),
                      item("d", "2026-10-27T08:00:00.0000000+00:00")],
            "more": false})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "chats": [item("a", "2026-10-29T08:00:00.0000000+00:00"), item("e", "2026-10-28T08:00:00.0000000+00:00"),
                      item("f", "2026-10-28T08:00:00.0000000+00:00")],
            "more": true})))
        .mount(&server)
        .await;
    let c = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let all = c.chats_upto(500).await.expect("chats");
    let mut ids: Vec<&str> = all.chats.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    // "b" and "c" are of the instant "e" and "f" ended the first page with: asked from the date before, not lost.
    assert_eq!(ids, ["a", "b", "c", "d", "e", "f"]);
}

#[tokio::test]
async fn a_page_of_one_instant_asks_for_the_next_by_that_instant_and_stops_when_it_cannot_move() {
    let server = MockServer::start().await;
    let same = json!({"chats": [{"id": "x", "title": "x", "updatedAt": "2026-10-28T08:00:00.0000000+00:00", "messages": 1},
        {"id": "y", "title": "y", "updatedAt": "2026-10-28T08:00:00.0000000+00:00", "messages": 1}], "more": true});
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(same))
        .mount(&server)
        .await;
    let c = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let all =
        tokio::time::timeout(std::time::Duration::from_secs(5), c.chats_upto(500)).await.expect("ends").expect("chats");
    assert_eq!(all.chats.len(), 2);
}
