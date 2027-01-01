//! Compacting Arena's own memories and skills: Arena plans the change (a preview that changes nothing), Code Arena
//! applies what the person chose by the preview's id, and undoes it by the backup's id.
//!
//! Routes (`/api/code-arena/{memories|skills}/compact/{preview|apply|undo}`), as agreed with Arena's side. Arena may
//! not have them yet: a 404, 405 or 501 is [`not_there`], which the caller says in words and does not treat as a fault.

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{ArenaClient, ArenaError};

/// What is compacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    Memories,
    Skills,
}

impl Store {
    fn path(self, what: &str) -> &'static str {
        match (self, what) {
            (Store::Memories, "preview") => "/api/code-arena/memories/compact/preview",
            (Store::Memories, "apply") => "/api/code-arena/memories/compact/apply",
            (Store::Memories, _) => "/api/code-arena/memories/compact/undo",
            (Store::Skills, "preview") => "/api/code-arena/skills/compact/preview",
            (Store::Skills, "apply") => "/api/code-arena/skills/compact/apply",
            (Store::Skills, _) => "/api/code-arena/skills/compact/undo",
        }
    }
}

/// Which entries a preview looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    All,
    Tag(String),
    Project(String),
    /// Exactly these.
    Ids(Vec<String>),
}

impl Scope {
    /// `all`, `tag:NAME`, `project:NAME`, or `ids:A,B`; `None` for anything else.
    pub fn parse(s: &str) -> Option<Scope> {
        let s = s.trim();
        let rest = |p: &str| s.strip_prefix(p).map(str::trim).filter(|r| !r.is_empty()).map(str::to_string);
        if s == "all" {
            Some(Scope::All)
        } else if let Some(t) = rest("tag:") {
            Some(Scope::Tag(t))
        } else if let Some(p) = rest("project:") {
            Some(Scope::Project(p))
        } else {
            rest("ids:")
                .map(|l| Scope::Ids(l.split(',').map(|i| i.trim().to_string()).filter(|i| !i.is_empty()).collect()))
        }
    }
}

impl Serialize for Scope {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Scope::All => s.serialize_str("all"),
            Scope::Tag(t) => s.serialize_str(&format!("tag:{t}")),
            Scope::Project(p) => s.serialize_str(&format!("project:{p}")),
            Scope::Ids(ids) => json!({"ids": ids}).serialize(s),
        }
    }
}

/// What a preview does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Merge,
    Shrink,
    Both,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim() {
            "merge" => Some(Mode::Merge),
            "shrink" => Some(Mode::Shrink),
            "both" => Some(Mode::Both),
            _ => None,
        }
    }
}

/// The body of a preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRequest {
    pub scope: Scope,
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u32>,
}

/// The text a change leaves: `text` for a memory, `body` for a skill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Into {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

impl Into {
    pub fn get(&self) -> Option<&str> {
        self.text.as_deref().or(self.body.as_deref())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Saves {
    #[serde(default)]
    pub tokens: i64,
}

/// One change Arena plans. `kind` is `merge`, `drop` or `summarise` (kept as said, so a kind of a later Arena shows).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Change {
    pub kind: String,
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default)]
    pub into: Option<Into>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub saves: Saves,
}

/// Tokens the store holds before the changes and would after.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Totals {
    #[serde(default)]
    pub before: i64,
    #[serde(default)]
    pub after: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub preview_id: String,
    /// RFC 3339: the preview cannot be applied after it.
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub totals: Totals,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    #[serde(default)]
    pub applied: i64,
    pub backup_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Undone {
    #[serde(default)]
    pub restored: i64,
}

/// Whether Arena answered that it has no such route (yet): 404, 405 or 501.
pub fn not_there(e: &ArenaError) -> bool {
    matches!(e, ArenaError::Status { status: 404 | 405 | 501, .. })
}

impl ArenaClient {
    /// What compacting would do. Nothing is changed.
    pub async fn compact_preview(&self, store: Store, req: &PreviewRequest) -> Result<Preview, ArenaError> {
        let body = serde_json::to_value(req).unwrap_or(Value::Null);
        self.call(Method::POST, store.path("preview"), Some(&body)).await
    }

    /// Makes the preview's changes (only those at the indexes of `only`, when given). Gives the backup's id.
    pub async fn compact_apply(
        &self,
        store: Store,
        preview_id: &str,
        only: Option<&[usize]>,
    ) -> Result<Applied, ArenaError> {
        let mut body = json!({"previewId": preview_id});
        if let Some(o) = only {
            body["only"] = json!(o);
        }
        self.call(Method::POST, store.path("apply"), Some(&body)).await
    }

    /// Puts back what the backup kept.
    pub async fn compact_undo(&self, store: Store, backup_id: &str) -> Result<Undone, ArenaError> {
        self.call(Method::POST, store.path("undo"), Some(&json!({"backupId": backup_id}))).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> ArenaClient {
        ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("client")
    }

    #[test]
    fn scopes_and_modes_are_read_from_words_and_written_as_agreed() {
        assert_eq!(Scope::parse("all"), Some(Scope::All));
        assert_eq!(Scope::parse("tag: rust"), Some(Scope::Tag("rust".into())));
        assert_eq!(Scope::parse("ids:a, b"), Some(Scope::Ids(vec!["a".into(), "b".into()])));
        assert_eq!((Scope::parse("tag:"), Scope::parse("everything")), (None, None));
        assert_eq!(serde_json::to_value(Scope::Project("p1".into())).expect("j"), json!("project:p1"));
        assert_eq!(serde_json::to_value(Scope::Ids(vec!["a".into()])).expect("j"), json!({"ids": ["a"]}));
        assert_eq!((Mode::parse("both"), Mode::parse("x")), (Some(Mode::Both), None));
    }

    #[tokio::test]
    async fn a_preview_is_asked_with_the_agreed_body_and_read_as_arena_answers() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/memories/compact/preview"))
            .and(body_json(json!({"scope": "tag:rust", "mode": "merge", "maxItems": 50})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "previewId": "pv1", "expiresAt": "2027-01-01T10:00:00Z",
                "changes": [
                    {"kind": "merge", "ids": ["m1", "m2"], "into": {"text": "Run tests with nextest."},
                     "reason": "near duplicates", "saves": {"tokens": 12}},
                    {"kind": "drop", "ids": ["m3"], "reason": "same as m1", "saves": {"tokens": 5}}
                ],
                "totals": {"before": 100, "after": 83}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let req = PreviewRequest { scope: Scope::Tag("rust".into()), mode: Mode::Merge, max_items: Some(50) };
        let p = client(&server).compact_preview(Store::Memories, &req).await.expect("preview");
        assert_eq!((p.preview_id.as_str(), p.expires_at.as_deref()), ("pv1", Some("2027-01-01T10:00:00Z")));
        assert_eq!(p.changes.len(), 2);
        assert_eq!(p.changes[0].into.as_ref().and_then(Into::get), Some("Run tests with nextest."));
        assert!(p.changes[1].into.is_none() && p.changes[1].saves.tokens == 5);
        assert_eq!((p.totals.before, p.totals.after), (100, 83));
    }

    #[tokio::test]
    async fn a_skills_preview_leaves_a_body_and_leaves_out_max_items_when_not_given() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/skills/compact/preview"))
            .and(body_json(json!({"scope": {"ids": ["s1"]}, "mode": "shrink"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "previewId": "pv2", "changes": [{"kind": "summarise", "ids": ["s1"], "into": {"body": "Short."}}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let req = PreviewRequest { scope: Scope::Ids(vec!["s1".into()]), mode: Mode::Shrink, max_items: None };
        let p = client(&server).compact_preview(Store::Skills, &req).await.expect("preview");
        assert_eq!(p.changes[0].into.as_ref().and_then(Into::get), Some("Short."));
        assert_eq!((p.expires_at, p.totals), (None, Totals::default()));
    }

    #[tokio::test]
    async fn apply_and_undo_send_their_ids_and_read_the_backup() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/skills/compact/apply"))
            .and(body_json(json!({"previewId": "pv1", "only": [0, 2]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"applied": 2, "backupId": "b9"})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/memories/compact/apply"))
            .and(body_json(json!({"previewId": "pv1"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"applied": 3, "backupId": "b10"})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/memories/compact/undo"))
            .and(body_json(json!({"backupId": "b10"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"restored": 3})))
            .expect(1)
            .mount(&server)
            .await;
        let c = client(&server);
        let a = c.compact_apply(Store::Skills, "pv1", Some(&[0, 2])).await.expect("apply");
        assert_eq!((a.applied, a.backup_id.as_str()), (2, "b9"));
        let a = c.compact_apply(Store::Memories, "pv1", None).await.expect("apply all");
        assert_eq!(a.backup_id, "b10");
        assert_eq!(c.compact_undo(Store::Memories, "b10").await.expect("undo").restored, 3);
    }

    #[tokio::test]
    async fn an_arena_without_the_routes_is_told_apart_from_a_refusal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/code-arena/skills/compact/preview"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({"status": 403, "error": "no"})))
            .mount(&server)
            .await;
        let c = client(&server);
        let req = PreviewRequest { scope: Scope::All, mode: Mode::Both, max_items: None };
        // Nothing is mounted for memories: wiremock answers 404, as an Arena without the route does.
        let e = c.compact_preview(Store::Memories, &req).await.expect_err("404");
        assert!(not_there(&e), "{e:?}");
        let e = c.compact_undo(Store::Memories, "b1").await.expect_err("404");
        assert!(not_there(&e));
        let e = c.compact_preview(Store::Skills, &req).await.expect_err("403");
        assert!(!not_there(&e), "{e:?}");
    }
}
