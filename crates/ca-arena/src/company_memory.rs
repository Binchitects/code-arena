//! The company's memory, with the person's key (`/api/code-arena/company-memory`): what people and agents choose to
//! share, once an admin (or the policy) lets it be read by the others. The routes are an agreement with the server;
//! an Arena that answers 404, 405 or 501 to them has no company memory, and each call says so with `None` rather than
//! an error, so a feature can tell "not there" from "refused".

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::client::{ArenaClient, ArenaError, refusal};

const ROUTE: &str = "/api/code-arena/company-memory";

/// How far the company shares memory, as its admins set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Nothing is shared or read.
    #[default]
    Off,
    /// Shared within the policy's scopes and tags, no one approves each item.
    Limited,
    /// Each item waits for an admin's approval before anyone reads it.
    Approval,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Limited => "limited",
            Mode::Approval => "approval",
        }
    }
}

impl<'de> Deserialize<'de> for Mode {
    /// A word this version does not know is `off`: the safe way to read a policy.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = Option::<String>::deserialize(d)?.unwrap_or_default();
        Ok(match s.trim().to_ascii_lowercase().as_str() {
            "limited" => Mode::Limited,
            "approval" => Mode::Approval,
            _ => Mode::Off,
        })
    }
}

/// What the person's own account may do under the policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct You {
    /// The person may share what they remember.
    #[serde(default)]
    pub share: bool,
    /// Their agents may share too.
    #[serde(default)]
    pub agent_share: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    #[serde(default)]
    pub mode: Mode,
    /// The scopes that may be shared ("project", "person", ...). Empty: none.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// The tags that may be put on an item. Empty: any.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub you: You,
    /// The longest item, in characters.
    #[serde(default)]
    pub max_chars: usize,
}

/// One memory to share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub text: String,
    pub tags: Vec<String>,
    pub scope: String,
    pub project: String,
    /// The id the memory has here, so a second share of it is known as the same.
    pub source_id: String,
    /// The agent that shares it, when it is not the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// Where a shared item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Private,
    Proposed,
    Approved,
    Rejected,
    /// A word this version does not know.
    Other,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Private => "private",
            State::Proposed => "proposed",
            State::Approved => "approved",
            State::Rejected => "rejected",
            State::Other => "unknown",
        }
    }
}

impl<'de> Deserialize<'de> for State {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = Option::<String>::deserialize(d)?.unwrap_or_default();
        Ok(match s.trim().to_ascii_lowercase().as_str() {
            "private" => State::Private,
            "proposed" => State::Proposed,
            "approved" => State::Approved,
            "rejected" => State::Rejected,
            _ => State::Other,
        })
    }
}

/// What the server did with a proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    Taken {
        id: String,
        state: State,
    },
    /// 422: `blocked` is "secret" or "policy", `why` the server's words.
    Blocked {
        blocked: String,
        why: String,
    },
}

#[derive(Debug, Deserialize)]
struct Taken {
    #[serde(default)]
    id: String,
    #[serde(default = "other")]
    state: State,
}

fn other() -> State {
    State::Other
}

#[derive(Debug, Deserialize)]
struct Blocked {
    #[serde(default)]
    blocked: String,
    #[serde(default)]
    why: String,
}

/// An approved item of the company's memory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub approved_by: String,
    #[serde(default)]
    pub approved_at: String,
    #[serde(default)]
    pub source_id: String,
    /// Where it has been used (Arena's request log).
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Page {
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    next: Option<String>,
}

/// One of the person's own shared items, with where it stands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mine {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "other")]
    pub state: State,
    #[serde(default)]
    pub source_id: String,
}

/// The most pages one read follows: a server that keeps answering a `next` is not followed forever.
pub const MOST_PAGES: usize = 20;

fn unsupported(status: StatusCode) -> bool {
    matches!(status, StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED)
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn parse<T: serde::de::DeserializeOwned>(path: &str, body: &str) -> Result<T, ArenaError> {
    serde_json::from_str(body).map_err(|e| ArenaError::Parse { path: path.to_string(), message: e.to_string() })
}

impl ArenaClient {
    /// The company's policy for memory; `None`: this Arena has no company memory.
    pub async fn company_policy(&self) -> Result<Option<Policy>, ArenaError> {
        let path = format!("{ROUTE}/policy");
        let raw = self.raw(Method::GET, &path, None).await?;
        if unsupported(raw.status) {
            return Ok(None);
        }
        if !raw.status.is_success() {
            return Err(refusal(&raw));
        }
        parse(&path, &raw.body).map(Some)
    }

    /// Shares one memory. `None`: no company memory here.
    pub async fn company_share(&self, p: &Proposal) -> Result<Option<Shared>, ArenaError> {
        let body = json!(p);
        let raw = self.raw(Method::POST, ROUTE, Some(&body)).await?;
        if unsupported(raw.status) {
            return Ok(None);
        }
        if raw.status == StatusCode::UNPROCESSABLE_ENTITY {
            let b: Blocked = parse(ROUTE, &raw.body)?;
            return Ok(Some(Shared::Blocked { blocked: b.blocked, why: b.why }));
        }
        if !raw.status.is_success() {
            return Err(refusal(&raw));
        }
        let t: Taken = parse(ROUTE, &raw.body)?;
        Ok(Some(Shared::Taken { id: t.id, state: t.state }))
    }

    /// One page of the approved items of a project: `next` is the cursor of the following page.
    pub async fn company_page(
        &self,
        project: &str,
        since: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<Option<(Vec<Item>, Option<String>)>, ArenaError> {
        let mut path = format!("{ROUTE}?project={}", enc(project));
        if let Some(s) = since {
            path.push_str(&format!("&since={}", enc(s)));
        }
        if let Some(c) = cursor {
            path.push_str(&format!("&cursor={}", enc(c)));
        }
        let raw = self.raw(Method::GET, &path, None).await?;
        if unsupported(raw.status) {
            return Ok(None);
        }
        if !raw.status.is_success() {
            return Err(refusal(&raw));
        }
        let p: Page = parse(&path, &raw.body)?;
        Ok(Some((p.items, p.next.filter(|n| !n.is_empty()))))
    }

    /// Every approved item of a project, following the cursor ([`MOST_PAGES`] pages at most).
    pub async fn company_items(&self, project: &str, since: Option<&str>) -> Result<Option<Vec<Item>>, ArenaError> {
        let (mut all, mut cursor) = (Vec::new(), None::<String>);
        for _ in 0..MOST_PAGES {
            let Some((items, next)) = self.company_page(project, since, cursor.as_deref()).await? else {
                return Ok(None);
            };
            all.extend(items);
            match next {
                // A cursor that comes back is a loop.
                Some(n) if cursor.as_deref() != Some(n.as_str()) => cursor = Some(n),
                _ => break,
            }
        }
        Ok(Some(all))
    }

    /// The person's own shared items, with their state.
    pub async fn company_mine(&self) -> Result<Option<Vec<Mine>>, ArenaError> {
        let path = format!("{ROUTE}?mine=1");
        let raw = self.raw(Method::GET, &path, None).await?;
        if unsupported(raw.status) {
            return Ok(None);
        }
        if !raw.status.is_success() {
            return Err(refusal(&raw));
        }
        let p: MineList = parse(&path, &raw.body)?;
        Ok(Some(p.items))
    }

    /// Takes back one of the person's own items: whether there was one.
    pub async fn company_unshare(&self, id: &str) -> Result<Option<bool>, ArenaError> {
        let raw = self.raw(Method::DELETE, &format!("{ROUTE}/{}", enc(id)), None).await?;
        if raw.status == StatusCode::NOT_FOUND && raw.problem().is_none() {
            // A 404 with no word of Arena's own is a route that is not there; one with Arena's word is an id that is not.
            return Ok(None);
        }
        match raw.status {
            s if s.is_success() => Ok(Some(true)),
            StatusCode::NOT_FOUND => Ok(Some(false)),
            s if unsupported(s) => Ok(None),
            _ => Err(refusal(&raw)),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct MineList {
    #[serde(default)]
    items: Vec<Mine>,
}
