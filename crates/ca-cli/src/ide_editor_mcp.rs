//! Arena's tools and Core Intel's for an editor's own agent (`editor_mcp`, `editor_mcp_resolve`), described for
//! clients in `docs/editor-protocol.md`. Answered for the editor client that said it can (`can` holds "mcp"), and
//! only for it: any other face gets a `notice`.
//!
//! The servers are the ones the session itself has (`servers::configured`): their address, their key and the scope
//! header are not worked out again here. The list (`editor_mcp`) names what the settings and the sign-in leave
//! on, with no key in it. The key goes only in the answer to `editor_mcp_resolve`, to the face that asked, and is
//! blanked in the log.

use serde_json::{Value, json};

use crate::servers::{Server, Spec};

/// The two servers: the name a client knows each by, and the name the session has it under.
const SERVERS: [(&str, &str); 2] = [("arena", "arena"), ("coreIntel", "core-intel")];

/// What an answer is made from.
pub struct Input<'a> {
    pub editor: bool,
    pub can: bool,
    pub servers: &'a [Server],
    pub arena_tools: bool,
    pub core_intel_tools: bool,
    /// The session is signed in to an Arena.
    pub signed_in: bool,
}

/// What is said back.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// A line in the thread, and nothing else.
    Notice(String),
    /// A reply for the face that asked.
    Reply(Value),
}

/// The scope the session names to Arena's tools and Core Intel's on every request, when there is one.
fn scope_of(s: &Server) -> Option<String> {
    let Spec::Http { live, .. } = &s.spec else { return None };
    live.as_ref()?().into_iter().find(|(n, _)| n.eq_ignore_ascii_case("Core-Intel-Scope")).map(|(_, v)| v)
}

fn server<'a>(i: &Input<'a>, id: &str) -> Option<&'a Server> {
    let (_, name) = SERVERS.iter().find(|(k, _)| *k == id)?;
    let on = if id == "arena" { i.arena_tools } else { i.core_intel_tools };
    if !on || !i.signed_in {
        return None;
    }
    i.servers.iter().find(|s| s.name == *name && matches!(s.spec, Spec::Http { .. }))
}

/// Why there is none to offer, in words for the person.
fn why_none(i: &Input) -> String {
    if !i.signed_in {
        "Not signed in to Arena: sign in to use its tools in the editor.".into()
    } else if !i.arena_tools && !i.core_intel_tools {
        "Arena's tools and Core Intel's are turned off in the settings (mcp.arenaTools, mcp.coreIntelTools).".into()
    } else {
        let missing: Vec<&str> = SERVERS
            .iter()
            .filter(|(id, _)| if *id == "arena" { i.arena_tools } else { i.core_intel_tools })
            .map(|(id, _)| if *id == "arena" { "Arena's tools" } else { "Core Intel's tools" })
            .collect();
        format!(
            "{} {} on in the settings but {} no address in this session: restart Code Arena after changing the settings.",
            missing.join(" and "),
            if missing.len() > 1 { "are" } else { "is" },
            if missing.len() > 1 { "have" } else { "has" },
        )
    }
}

/// The reply's `id` and the request's, as every reply carries the key it answers.
fn keyed(mut reply: Value, m: &Value) -> Value {
    // Whatever the request's `id` is comes back as it is, so a client can match it.
    if let Some(id) = m.get("id").filter(|v| !v.is_null()) {
        reply["id"] = id.clone();
    }
    reply
}

/// The list: what is on and reachable, with no key and no header value in it.
fn list(i: &Input, m: &Value) -> Value {
    let items: Vec<Value> = SERVERS
        .iter()
        .filter_map(|(id, _)| {
            let s = server(i, id)?;
            Some(json!({"id": id, "label": s.title, "url": s.shown_url(), "scope": scope_of(s)}))
        })
        .collect();
    let reason = items.is_empty().then(|| why_none(i));
    keyed(json!({"type": "editor_mcp", "items": items, "reason": reason}), m)
}

/// The headers the session itself sends to a server: its key, and the scope when there is one.
fn headers(s: &Server) -> Option<Value> {
    let Spec::Http { key, headers, live, .. } = &s.spec else { return None };
    let key = key.as_ref().filter(|k| !k.is_empty())?;
    let mut h = serde_json::Map::new();
    h.insert("Authorization".into(), json!(format!("Bearer {}", key.expose())));
    for (n, v) in headers {
        h.insert(n.clone(), json!(v.expose()));
    }
    for (n, v) in live.as_ref().map(|l| l()).unwrap_or_default() {
        h.insert(n, json!(v));
    }
    Some(Value::Object(h))
}

fn resolve(i: &Input, m: &Value) -> Value {
    let id = m["id"].as_str().unwrap_or("");
    let said = |text: &str| keyed(json!({"type": "error", "of": "editor_mcp_resolve", "text": text}), m);
    let Some(s) = server(i, id) else {
        return said(&why_none_for(i, id));
    };
    match headers(s) {
        Some(h) => {
            // Whatever the log or a line says of it from here on is blanked.
            if let Some(o) = h.as_object() {
                for v in o.values().filter_map(Value::as_str) {
                    crate::log::hide(v.strip_prefix("Bearer ").unwrap_or(v));
                }
            }
            keyed(json!({"type": "editor_mcp_resolve", "headers": h}), m)
        }
        None => said("Arena has no key in this session."),
    }
}

fn why_none_for(i: &Input, id: &str) -> String {
    if SERVERS.iter().any(|(k, _)| *k == id) { why_none(i) } else { "No such tool server.".into() }
}

/// The answer to `editor_mcp` or `editor_mcp_resolve`.
pub fn answer(i: &Input, m: &Value) -> Answer {
    if !i.editor {
        return Answer::Notice("Only an editor client can ask for Arena's tool servers.".into());
    }
    if !i.can {
        return Answer::Notice(
            "The editor's client did not say it can take Arena's tool servers (can: mcp): none is given.".into(),
        );
    }
    Answer::Reply(if m["type"] == "editor_mcp_resolve" { resolve(i, m) } else { list(i, m) })
}

/// Answers a message of the area at once and says it to the face (the editor client is the stdio's one face, 0).
pub fn handle(sh: &crate::ide_ext::Shared, m: &Value) {
    use crate::ide_ext::{say, send_to};
    use ca_settings::schema;
    let input = Input {
        editor: crate::remote_face::editor(),
        can: crate::remote_face::can_mcp(),
        servers: &sh.servers,
        arena_tools: sh.settings.bool(&schema::ARENA_TOOLS),
        core_intel_tools: sh.settings.bool(&schema::CORE_INTEL_TOOLS),
        signed_in: sh.arena_url.is_some(),
    };
    match answer(&input, m) {
        Answer::Notice(t) => say(&sh.out, &t),
        Answer::Reply(v) => send_to(&sh.out, Some(0), v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;

    const KEY: &str = "sk-fake-test-key-0123";

    fn app(settings: &str, signed: bool) -> (tempfile::TempDir, App) {
        let d = tempfile::tempdir().expect("dir");
        let user = d.path().join("settings.json");
        std::fs::write(&user, settings).expect("settings");
        let mut connection = ca_settings::Connection::default();
        if signed {
            connection.url = Some("https://arena.example.test".into());
            connection.api_key = Some(ca_core::Secret::new(KEY));
        }
        let app = App {
            paths: ca_core::Paths::under(d.path()),
            settings: ca_settings::Settings::load(&user, None, ca_settings::Env::default()),
            connection,
            ui: crate::ui::Ui::new(false, true),
            home: None,
        };
        (d, app)
    }

    fn input<'a>(app: &App, servers: &'a [Server], editor: bool, can: bool) -> Input<'a> {
        use ca_settings::schema;
        Input {
            editor,
            can,
            servers,
            arena_tools: app.settings.bool(&schema::ARENA_TOOLS),
            core_intel_tools: app.settings.bool(&schema::CORE_INTEL_TOOLS),
            signed_in: app.connection.signed_in(),
        }
    }

    fn reply(a: Answer) -> Value {
        match a {
            Answer::Reply(v) => v,
            Answer::Notice(t) => panic!("a notice: {t}"),
        }
    }

    #[test]
    fn the_items_follow_the_settings_and_the_sign_in() {
        let (_d, a) = app(r#"{"mcp.arenaTools": true, "mcp.coreIntelTools": true}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp", "id": "7"})));
        let ids: Vec<_> = r["items"].as_array().expect("items").iter().map(|i| i["id"].clone()).collect();
        assert_eq!(ids, [json!("arena"), json!("coreIntel")], "{r}");
        assert_eq!((&r["id"], &r["reason"]), (&json!("7"), &Value::Null));
        assert_eq!(r["items"][0]["url"], "https://arena.example.test/mcp");

        let (_d, a) = app(r#"{"mcp.arenaTools": false, "mcp.coreIntelTools": true}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp"})));
        let ids: Vec<_> = r["items"].as_array().expect("items").iter().map(|i| i["id"].clone()).collect();
        assert_eq!(ids, [json!("coreIntel")], "no arena item with arenaTools off: {r}");

        let (_d, a) = app(r#"{"mcp.arenaTools": false, "mcp.coreIntelTools": false}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp"})));
        assert_eq!(r["items"], json!([]));
        assert!(r["reason"].as_str().is_some_and(|t| t.contains("turned off")), "{r}");

        let (_d, a) = app(r#"{"mcp.arenaTools": true}"#, false);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp"})));
        assert_eq!(r["items"], json!([]));
        assert!(r["reason"].as_str().is_some_and(|t| t.starts_with("Not signed in")), "{r}");
    }

    #[test]
    fn the_list_has_no_key_and_the_scope_is_named_when_there_is_one() {
        let (_d, a) = app(r#"{"mcp.arenaTools": true, "mcp.coreIntelTools": true, "coreIntel.scope": "shop"}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp"})));
        let text = r.to_string();
        assert!(!text.contains(KEY) && !text.contains("Bearer") && !text.contains("Authorization"), "{text}");
        assert_eq!(r["items"][1]["scope"], "shop", "{r}");
        let (_d, a) = app(r#"{"mcp.arenaTools": true}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp"})));
        assert_eq!(r["items"][0]["scope"], Value::Null);
    }

    #[test]
    fn resolve_gives_the_headers_the_session_sends_with_the_scope_when_scoped() {
        let (_d, a) = app(r#"{"mcp.arenaTools": true, "mcp.coreIntelTools": true, "coreIntel.scope": "shop"}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let i = input(&a, &servers, true, true);
        let r = reply(answer(&i, &json!({"type": "editor_mcp_resolve", "id": "coreIntel"})));
        assert_eq!(r["type"], "editor_mcp_resolve");
        assert_eq!(r["id"], "coreIntel");
        assert_eq!(r["headers"], json!({"Authorization": format!("Bearer {KEY}"), "Core-Intel-Scope": "shop"}));
        let (_d, a) = app(r#"{"mcp.arenaTools": true}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let r = reply(answer(&input(&a, &servers, true, true), &json!({"type": "editor_mcp_resolve", "id": "arena"})));
        assert_eq!(r["headers"], json!({"Authorization": format!("Bearer {KEY}")}));
    }

    #[test]
    fn resolve_of_a_server_that_is_off_or_unknown_is_an_error_with_no_headers() {
        let (_d, a) = app(r#"{"mcp.arenaTools": false}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let i = input(&a, &servers, true, true);
        for id in ["arena", "other", ""] {
            let r = reply(answer(&i, &json!({"type": "editor_mcp_resolve", "id": id})));
            assert_eq!(r["type"], "error", "{r}");
            assert!(r.get("headers").is_none() && !r.to_string().contains(KEY), "{r}");
        }
    }

    #[test]
    fn a_client_that_is_no_editor_or_did_not_say_mcp_gets_a_notice_and_nothing_else() {
        let (_d, a) = app(r#"{"mcp.arenaTools": true}"#, true);
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        for (editor, can, start) in
            [(false, true, "Only an editor client"), (true, false, "The editor's client did not")]
        {
            for ty in ["editor_mcp", "editor_mcp_resolve"] {
                let n = answer(&input(&a, &servers, editor, can), &json!({"type": ty, "id": "arena"}));
                assert!(matches!(&n, Answer::Notice(t) if t.starts_with(start) && !t.contains(KEY)), "{n:?}");
            }
        }
    }

    #[test]
    fn the_key_is_blanked_in_the_log_once_it_is_hidden() {
        let d = tempfile::tempdir().expect("dir");
        let mut log = crate::log::Log::open(None, d.path(), 1 << 20).expect("log");
        log.hide(KEY);
        log.line(
            &json!({"type": "editor_mcp_resolve", "headers": {"Authorization": format!("Bearer {KEY}")}}).to_string(),
        );
        let text = std::fs::read_to_string(log.path()).expect("read");
        assert!(text.contains("editor_mcp_resolve") && !text.contains(KEY), "{text}");
    }

    #[test]
    fn resolve_blanks_the_key_in_the_log_and_says_which_server_is_missing() {
        let d = tempfile::tempdir().expect("dir");
        let (_dir, a) = app(r#"{"mcp.arenaTools": true}"#, true);
        // The one global log, opened for this test (a second open keeps the first).
        let data = d.path().to_path_buf();
        std::mem::forget(d);
        crate::log::open(&data).expect("log");
        let (servers, _) = crate::servers::configured(&a, &[], Default::default());
        let i = input(&a, &servers, true, true);
        let r = reply(answer(&i, &json!({"type": "editor_mcp_resolve", "id": "arena"})));
        assert!(r["headers"]["Authorization"].as_str().is_some_and(|h| h.contains(KEY)), "{r}");
        crate::log::line(&format!("later: {KEY}"));
        let text = std::fs::read_to_string(crate::log::path().expect("path")).expect("read");
        assert!(text.contains("later:") && !text.contains(KEY), "the key is blanked once resolved: {text}");

        // coreIntel is on but the session has no such server: the words name it.
        let (_dir, a) = app(r#"{"mcp.arenaTools": false, "mcp.coreIntelTools": true}"#, true);
        let none: Vec<Server> = Vec::new();
        let r = reply(answer(
            &input(&a, &none, true, true),
            &json!({"type": "editor_mcp_resolve", "id": "coreIntel", "n": 1}),
        ));
        let t = r["text"].as_str().expect("text");
        assert!(t.contains("Core Intel") && !t.contains("Arena's tools"), "{t}");
        // a non-string id comes back as it came
        let r = reply(answer(&input(&a, &none, true, true), &json!({"type": "editor_mcp_resolve", "id": 7})));
        assert_eq!(r["id"], json!(7), "{r}");
    }

    #[test]
    fn a_hello_can_names_mcp_only_when_it_says_so() {
        assert!(crate::remote_face::can_of(&json!({"can": ["context", "mcp"]}), "mcp"));
        assert!(!crate::remote_face::can_of(&json!({"can": ["context"]}), "mcp"));
        assert!(!crate::remote_face::can_of(&json!({}), "mcp"));
    }
}
