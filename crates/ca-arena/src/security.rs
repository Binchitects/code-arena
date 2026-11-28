//! Arena's security review of a repository's project: the latest one at a branch, with its findings still open
//! (`GET /api/code-arena/security?project=group/project&ref=branch`). Arena gives the person's own reviews (every
//! one, to a reviews admin), the newest done at that branch, else the newest of the default branch; each finding
//! with what asks the agent to fix it (the weakness, its path, its data flow and the references).

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Deserialize;

use crate::client::{ArenaClient, ArenaError, Raw, refusal};

/// How long the review is waited for: the Problems view says why when Arena is slower.
pub const LIMIT: Duration = Duration::from_secs(20);

/// The review itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Scan {
    pub id: String,
    /// The repository's path in Arena's GitLab: `group/project`.
    pub project: String,
    /// The branch it read (none: the default branch).
    #[serde(rename = "ref")]
    pub branch: Option<String>,
    pub commit: Option<String>,
    /// When it ended, as Arena says it (ISO 8601).
    pub finished_at: Option<String>,
    /// Its page in Arena, from Arena's root (`/code/security/{id}`).
    pub link: String,
}

/// A finding of the review still open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Finding {
    pub id: String,
    /// `code`, `dependency`, `secret`, `config` or `model`.
    pub kind: String,
    /// Its file, from the repository's root.
    pub path: String,
    /// From 1 (0: the whole file).
    pub line: u64,
    /// `critical`, `high`, `medium` or `low`.
    pub severity: String,
    /// On CISA's list of known exploited vulnerabilities.
    pub exploited: bool,
    /// `CWE-89`, or empty.
    pub cwe: String,
    pub rule: Option<String>,
    pub title: String,
    /// What asks the agent to fix it, in Arena's words.
    pub ask: String,
}

/// The latest review and its open findings; `scan` none: there is no review of the project yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Latest {
    pub scan: Option<Scan>,
    pub findings: Vec<Finding>,
}

/// Why the review could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    /// The Arena has no such route (one older than security reviews for Code Arena).
    #[error("This Arena does not say its security reviews (an older one).")]
    Older,
    /// It did not answer within [`LIMIT`], or could not be reached.
    #[error("Arena could not be reached for its security reviews.")]
    Unreached,
    #[error("Arena did not give its security reviews (HTTP {0}).")]
    Status(u16),
    #[error(transparent)]
    Arena(#[from] ArenaError),
}

/// The query of the call: the project, and the branch when there is one.
fn query(project: &str, branch: Option<&str>) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut q = format!("/api/code-arena/security?project={}", enc(project));
    if let Some(b) = branch.filter(|b| !b.is_empty()) {
        q.push_str(&format!("&ref={}", enc(b)));
    }
    q
}

impl ArenaClient {
    /// The latest security review of `project` (`group/project`) at `branch`, waited for [`LIMIT`] at most.
    pub async fn latest_security_review(&self, project: &str, branch: Option<&str>) -> Result<Latest, ReviewError> {
        let path = query(project, branch);
        let r = self.untimed(Method::GET, &path).header("Accept", "application/json").timeout(LIMIT);
        let res = r.send().await.map_err(|_| ReviewError::Unreached)?;
        let status = res.status();
        let content_type =
            res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let body = res.text().await.map_err(|_| ReviewError::Unreached)?;
        let raw = Raw { status, content_type, body };
        match raw.status {
            s if s.is_success() => {
                let text = if raw.body.trim().is_empty() { "{}" } else { raw.body.as_str() };
                serde_json::from_str(text).map_err(|e| ArenaError::Parse { path, message: e.to_string() }.into())
            }
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Err(ReviewError::Older),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::BAD_REQUEST => Err(refusal(&raw).into()),
            s => Err(ReviewError::Status(s.as_u16())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_core::Secret;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn the_latest_review_is_asked_at_the_branch_and_an_older_arena_is_said_so() {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/code-arena/security"))
            .and(query_param("project", "g/p"))
            .and(query_param("ref", "main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "scan": {"id": "s1", "project": "g/p", "ref": "main", "link": "/code/security/s1"},
                "findings": [{"id": "f1", "path": "a.rs", "line": 2, "severity": "low", "title": "t", "ask": "a"}]
            })))
            .mount(&s)
            .await;
        let c = ArenaClient::new(&s.uri(), Some(Secret::new("fake")), None).expect("in the test");
        let l = c.latest_security_review("g/p", Some("main")).await.expect("in the test");
        assert_eq!(l.findings.len(), 1);
        assert!(matches!(c.latest_security_review("g/q", None).await, Err(ReviewError::Older)));
    }

    #[test]
    fn the_query_names_the_project_and_the_branch_encoded() {
        assert_eq!(query("g/sub/p", Some("feat/x y")), "/api/code-arena/security?project=g%2Fsub%2Fp&ref=feat%2Fx+y");
        assert_eq!(query("g/p", None), "/api/code-arena/security?project=g%2Fp");
        assert_eq!(query("g/p", Some("")), "/api/code-arena/security?project=g%2Fp");
    }

    #[test]
    fn arenas_answer_is_read_with_what_it_leaves_out() {
        let l: Latest = serde_json::from_str(
            r#"{"scan":{"id":"s1","project":"g/p","ref":"main","commit":null,"finishedAt":"2026-11-02T10:00:00Z",
            "link":"/code/security/s1"},"findings":[{"id":"f1","kind":"code","path":"src/a.rs","line":4,
            "severity":"high","exploited":true,"cwe":"CWE-89","rule":null,"title":"SQL injection","ask":"Fix it"},
            {"id":"f2","path":"b.rs"}]}"#,
        )
        .expect("in the test");
        let s = l.scan.expect("in the test");
        assert_eq!((s.branch.as_deref(), s.link.as_str()), (Some("main"), "/code/security/s1"));
        assert_eq!(l.findings[0].cwe, "CWE-89");
        assert!(l.findings[0].exploited);
        assert_eq!((l.findings[1].line, l.findings[1].severity.as_str()), (0, ""));
        let none: Latest = serde_json::from_str(r#"{"scan":null,"findings":[]}"#).expect("in the test");
        assert!(none.scan.is_none());
    }
}
