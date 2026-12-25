//! A session kept in step with a chat in Arena (`/api/code-arena/chats`), both ways. The shapes are Arena's
//! (`CodeArenaSync.cs`, the same in 8.0 and 8.1 but for `ms`, which 8.0 ignores). Every message goes with Arena's
//! id for it: Code Arena reads what follows the last message both have, and adds after a message it names.

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{ArenaClient, ArenaError, refusal};

/// A message as Code Arena and Arena exchange it: the model's own shape, with its model, tokens and time. Read
/// leniently (see [`SyncMessage::lenient`]): a field that is null, missing or of another type than today's is left
/// out, not a reason to refuse the message.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMessage {
    pub role: String,
    /// Text, as both ends keep it (a read may give `null`).
    #[serde(default)]
    pub content: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// OpenAI's form: `[{"id", "type": "function", "function": {"name", "arguments"}}]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// A tool result's tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<i64>,
    /// RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Code Arena's place for it (`session:seq`), so a message sent twice is known as one.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Arena's id for it (in what Arena gives).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// How an answer ended when not as it should: "stopped", "failed", "declined".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// "note": Code Arena's own word to its model; "meanwhile": the person's, sent while a turn worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<SyncAttachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    /// How long it took here (8.1 on; 8.0 ignores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<i64>,
}

/// Whether a role is one the model does not read, left out on purpose (not counted as a message that could not be
/// shown).
pub fn unread_role(role: &str) -> bool {
    matches!(role.trim().to_ascii_lowercase().as_str(), "system" | "developer")
}

/// A call of an assistant's message: its arguments are JSON as text, as the model wrote them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// The calls of an assistant message as the web (or an older one) wrote them: OpenAI's list, a single call, or the list
/// as text. A call with no id is given one from its message; one with no name is left out.
pub fn calls_of(raw: &Value, message_id: Option<&str>) -> Vec<Call> {
    let parsed;
    let list: Vec<&Value> = match raw {
        Value::Array(l) => l.iter().collect(),
        Value::Object(_) => vec![raw],
        Value::String(s) => {
            parsed = serde_json::from_str::<Value>(s).unwrap_or(Value::Null);
            match &parsed {
                Value::Array(l) => l.iter().collect(),
                Value::Object(_) => vec![&parsed],
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    list.into_iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let f = c.get("function").filter(|f| f.is_object()).unwrap_or(c);
            let name = f.get("name")?.as_str().filter(|n| !n.is_empty())?.to_string();
            let id = match c.get("id") {
                Some(Value::String(s)) if !s.is_empty() => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => format!("call_{}_{i}", message_id.unwrap_or("web")),
            };
            Some(Call {
                id,
                name,
                arguments: match f.get("arguments") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => "{}".into(),
                    Some(v) => v.to_string(),
                },
            })
        })
        .collect()
}

/// A field of a JSON object by its name, whatever the case it is written in (Arena writes camelCase; an older or
/// other server may write PascalCase).
fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    let o = v.as_object()?;
    o.get(name)
        .or_else(|| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
        .filter(|v| !v.is_null())
}

/// Text, from a string or from a number (an id that is an integer there, a guid here).
fn text_field(v: &Value, name: &str) -> Option<String> {
    match field(v, name)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// A count, from an integer, a float or a string.
fn number_field(v: &Value, name: &str) -> Option<i64> {
    match field(v, name)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag_field(v: &Value, name: &str) -> bool {
    match field(v, name) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
        Some(Value::Number(n)) => n.as_i64().is_some_and(|n| n != 0),
        _ => false,
    }
}

impl SyncMessage {
    /// A message from what a server wrote, as far as it can be read: `None` only for what is no message (not an
    /// object, or with no role). Every other field that is missing, null or of another type is left out.
    pub fn lenient(v: &Value) -> Option<SyncMessage> {
        let role = text_field(v, "role")?.trim().to_ascii_lowercase();
        if role.is_empty() {
            return None;
        }
        let attachments = field(v, "attachments").and_then(Value::as_array).map(|list| {
            list.iter()
                .filter_map(|a| {
                    Some(SyncAttachment {
                        id: text_field(a, "id")?,
                        name: text_field(a, "name").unwrap_or_default(),
                        kind: text_field(a, "kind").unwrap_or_else(|| "file".into()),
                        content_type: text_field(a, "contentType").unwrap_or_default(),
                    })
                })
                .collect::<Vec<_>>()
        });
        Some(SyncMessage {
            role,
            content: field(v, "content").cloned().unwrap_or(Value::Null),
            reasoning: text_field(v, "reasoning"),
            tool_calls: field(v, "toolCalls").cloned(),
            tool_call_id: text_field(v, "toolCallId"),
            name: text_field(v, "name"),
            model: text_field(v, "model"),
            prompt_tokens: number_field(v, "promptTokens"),
            cached_tokens: number_field(v, "cachedTokens"),
            completion_tokens: number_field(v, "completionTokens"),
            at: text_field(v, "at"),
            reference: text_field(v, "ref"),
            id: text_field(v, "id"),
            status: text_field(v, "status"),
            kind: text_field(v, "kind"),
            attachments: attachments.filter(|a| !a.is_empty()),
            quote: text_field(v, "quote"),
            context: field(v, "context").cloned(),
            details: field(v, "details").cloned(),
            ms: number_field(v, "ms"),
        })
    }

    /// Its text, whatever form the content came in.
    pub fn text(&self) -> String {
        match &self.content {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    Value::String(s) => Some(s.as_str()),
                    p => p.get("text").and_then(Value::as_str),
                })
                .collect::<Vec<_>>()
                .join("\n"),
            other => other.to_string(),
        }
    }
}

impl<'de> Deserialize<'de> for SyncMessage {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        SyncMessage::lenient(&v).ok_or_else(|| serde::de::Error::custom("a message with no role"))
    }
}

/// A file that went with a question on the web: "image" (fetched with [`ArenaClient::attachment`]), "text", "file",
/// "audio", "video".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncAttachment {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub content_type: String,
}

/// A summary of the branch down to the message `up_to`, read instead of those messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSummary {
    pub up_to: String,
    #[serde(default)]
    pub text: Option<String>,
}

/// The branch on screen as Code Arena reads it: the messages after `base` (the last message both have), `fork` when
/// what Code Arena last had is not on it any more, its last summary, and whether more follow. Read leniently (a
/// null, a missing field, an id that is a number: all the same as today's); a message that is no message is left out
/// and counted in `skipped`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncRead {
    pub id: String,
    pub title: String,
    pub model: Option<String>,
    pub count: i64,
    pub stamp: String,
    pub base: Option<String>,
    pub fork: bool,
    pub more: bool,
    pub summary: Option<SyncSummary>,
    pub messages: Vec<SyncMessage>,
    /// "behind", in a refused append.
    pub status: Option<String>,
    /// In a refused append: the ids of those it had already (sent before, their answer lost).
    pub ids: Option<Vec<String>>,
    /// Only "nothing moved since the stamp given".
    pub unchanged: bool,
    /// The Core Intel scope the chat is locked to now (a lock made on the web moves no message: an unchanged read says
    /// it too); none when it is not, or Arena is older than 8.4.2.
    pub scope_id: Option<String>,
    /// How many of the messages Arena gave could not be read at all.
    pub skipped: usize,
}

impl SyncRead {
    /// A read from what a server wrote; `None` when it is no object.
    pub fn lenient(v: &Value) -> Option<SyncRead> {
        v.as_object()?;
        let given = field(v, "messages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let messages: Vec<SyncMessage> = given.iter().filter_map(SyncMessage::lenient).collect();
        let summary = field(v, "summary")
            .and_then(|s| Some(SyncSummary { up_to: text_field(s, "upTo")?, text: text_field(s, "text") }));
        Some(SyncRead {
            id: text_field(v, "id").unwrap_or_default(),
            title: text_field(v, "title").unwrap_or_default(),
            model: text_field(v, "model"),
            count: number_field(v, "count").unwrap_or(0),
            stamp: text_field(v, "stamp").unwrap_or_default(),
            base: text_field(v, "base"),
            fork: flag_field(v, "fork"),
            more: flag_field(v, "more"),
            summary,
            skipped: given.len() - messages.len(),
            messages,
            status: text_field(v, "status"),
            ids: field(v, "ids").and_then(Value::as_array).map(|l| {
                l.iter()
                    .filter_map(|i| i.as_str().map(str::to_string).or_else(|| Some(i.as_i64()?.to_string())))
                    .collect()
            }),
            unchanged: flag_field(v, "unchanged"),
            scope_id: text_field(v, "scopeId"),
        })
    }
}

impl<'de> Deserialize<'de> for SyncRead {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        SyncRead::lenient(&v).ok_or_else(|| serde::de::Error::custom("a read that is no object"))
    }
}

/// A chat of the person's, as the list gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatItem {
    pub id: String,
    pub title: String,
    pub origin: Option<String>,
    pub origin_ref: Option<String>,
    pub origin_place: Option<String>,
    pub model: Option<String>,
    pub updated_at: Option<String>,
    pub messages: i64,
    /// Code Arena's turn holds it now.
    pub code_arena: bool,
}

impl ChatItem {
    /// A chat from what a server wrote; `None` when it has no id (it could not be opened).
    pub fn lenient(v: &Value) -> Option<ChatItem> {
        Some(ChatItem {
            id: text_field(v, "id")?,
            title: text_field(v, "title").unwrap_or_default(),
            origin: text_field(v, "origin"),
            origin_ref: text_field(v, "originRef"),
            origin_place: text_field(v, "originPlace"),
            model: text_field(v, "model"),
            updated_at: text_field(v, "updatedAt"),
            messages: number_field(v, "messages").unwrap_or(0),
            code_arena: flag_field(v, "codeArena"),
        })
    }
}

/// The person's chats, a page of them: `more` says Arena has older ones than these; `skipped` how many it gave that
/// could not be read (no id).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatList {
    pub chats: Vec<ChatItem>,
    pub more: bool,
    pub skipped: usize,
}

impl<'de> Deserialize<'de> for ChatList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let given = field(&v, "chats").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let chats: Vec<ChatItem> = given.iter().filter_map(ChatItem::lenient).collect();
        Ok(ChatList { skipped: given.len() - chats.len(), chats, more: flag_field(&v, "more") })
    }
}

/// The chat made (or found again by the session's ref).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    pub id: String,
    #[serde(default)]
    pub created: bool,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    /// The Core Intel scope the chat is locked to (its project's, or one its person chose): none when it is not.
    #[serde(default)]
    pub scope_id: Option<String>,
}

/// What a new chat is made with.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewChat {
    /// The session's id: the same chat is found again by it.
    #[serde(rename = "ref")]
    pub reference: String,
    /// Where it works: the folder, shown on the web.
    pub place: String,
    pub model: Option<String>,
    pub title: Option<String>,
    /// The repository's key (its memories are that project's).
    pub project: Option<String>,
}

/// An append Arena took.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Appended {
    /// Arena's ids for the messages sent, in their order.
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub stamp: String,
    #[serde(default)]
    pub summarized: bool,
}

/// What an append came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Append {
    Done(Appended),
    /// The web added after the parent, or shows another branch: what Code Arena lacks, to take in first.
    Behind(Box<SyncRead>),
    /// The web chat is answering: send again when its answer ends.
    Answering,
}

/// A message the person queued on the web while Code Arena's turn worked.
#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub id: String,
    pub content: String,
    pub quote: Option<String>,
}

impl<'de> Deserialize<'de> for Queued {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Ok(Queued {
            id: text_field(&v, "id").ok_or_else(|| serde::de::Error::custom("a queued message with no id"))?,
            content: text_field(&v, "content").unwrap_or_default(),
            quote: text_field(&v, "quote"),
        })
    }
}

/// Whether Arena's answer is its 409 "the web chat is answering".
fn answering(raw: &crate::client::Raw) -> bool {
    raw.status == StatusCode::CONFLICT && raw.problem().is_some_and(|p| p.status == "answering")
}

/// Whether an error is Arena's "that chat is not there" (deleted on the web).
pub fn gone(e: &ArenaError) -> bool {
    matches!(e, ArenaError::Status { status: 404, code: Some(c), .. } if c == "gone")
}

/// Where the next page of the list begins. Arena's `before` is strict: it gives chats updated before the date, so a
/// chat updated at the very instant the page ended with, which the page did not hold (the page was full), would never
/// be given. The next page therefore begins at the oldest date of the page that is newer than its last chat's, which
/// gives the chats of that last date again (the caller drops those it has). When the whole page has one date, there is
/// no such date, and the page's own is used: the chats of that date past the page cannot be asked for.
fn next_before(chats: &[ChatItem]) -> Option<String> {
    let oldest = chats.iter().rev().find_map(|c| c.updated_at.as_deref())?;
    chats
        .iter()
        .rev()
        .filter_map(|c| c.updated_at.as_deref())
        .find(|d| *d != oldest)
        .or(Some(oldest))
        .map(str::to_string)
}

const API: &str = "/api/code-arena";
/// The most chats Arena gives in one page of its list.
const PAGE: usize = 200;

impl ArenaClient {
    /// The person's chats, newest first: one page, at most 200 (Arena's own limit, whatever is asked), of those
    /// updated before `before` (Arena's own timestamp, as a chat gave it) when it is given.
    pub async fn chats_page(&self, limit: usize, before: Option<&str>) -> Result<ChatList, ArenaError> {
        let mut path = format!("{API}/chats?limit={limit}");
        if let Some(b) = before {
            path.push_str(&format!(
                "&before={}",
                url::form_urlencoded::byte_serialize(b.as_bytes()).collect::<String>()
            ));
        }
        self.get(&path).await
    }

    /// The person's chats, newest first (one page: see [`ArenaClient::chats_upto`] for more than Arena gives at once).
    pub async fn chats(&self, limit: usize) -> Result<ChatList, ArenaError> {
        self.chats_page(limit, None).await
    }

    /// Up to `most` of the person's chats, newest first, as many pages as that takes (Arena gives 200 at most at a
    /// time and says when it has older ones). `more` is whether Arena has chats beyond those given.
    pub async fn chats_upto(&self, most: usize) -> Result<ChatList, ArenaError> {
        let mut all = ChatList::default();
        let mut before: Option<String> = None;
        loop {
            let page = self.chats_page(PAGE.min(most.max(1)), before.as_deref()).await?;
            all.skipped += page.skipped;
            let next = next_before(&page.chats);
            let progressed = next.is_some() && next != before;
            for c in page.chats {
                if !all.chats.iter().any(|x| x.id == c.id) {
                    all.chats.push(c);
                }
            }
            all.more = page.more;
            // Stops when Arena has no more, when enough are had, or when a page says nothing of where to go on.
            if !page.more || all.chats.len() >= most || !progressed {
                break;
            }
            before = next;
        }
        if all.chats.len() > most {
            all.chats.truncate(most);
            all.more = true;
        }
        Ok(all)
    }

    /// The chat for a session: made the first time, the same one after (found by its ref).
    pub async fn make_chat(&self, new: &NewChat) -> Result<Made, ArenaError> {
        self.call(Method::POST, &format!("{API}/chats"), Some(&serde_json::to_value(new).unwrap_or_default())).await
    }

    /// The branch on screen after `since` (none: from the start); with `stamp`, only `unchanged` when nothing moved.
    /// `Ok(None)` while the web chat is answering.
    pub async fn read_chat(
        &self,
        chat: &str,
        since: Option<&str>,
        stamp: Option<&str>,
        limit: usize,
    ) -> Result<Option<SyncRead>, ArenaError> {
        let mut path = format!("{API}/chats/{chat}?limit={limit}");
        if let Some(s) = since {
            path.push_str(&format!("&since={s}"));
        }
        if let Some(s) = stamp {
            path.push_str(&format!(
                "&stamp={}",
                url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>()
            ));
        }
        let raw = self.raw(Method::GET, &path, None).await?;
        if answering(&raw) {
            return Ok(None);
        }
        if !raw.status.is_success() {
            return Err(refusal(&raw));
        }
        serde_json::from_str(&raw.body).map(Some).map_err(|e| ArenaError::Parse { path, message: e.to_string() })
    }

    /// Adds messages after `parent` (the last message Code Arena has from Arena; none: from the start). `branch`: they go
    /// on a branch of their own from `parent` (Code Arena went back to before a turn).
    pub async fn append(
        &self,
        chat: &str,
        parent: Option<&str>,
        branch: bool,
        messages: &[SyncMessage],
        summary: Option<&SyncSummary>,
    ) -> Result<Append, ArenaError> {
        let path = format!("{API}/chats/{chat}/messages");
        let body = json!({"parent": parent, "branch": branch, "messages": messages, "summary": summary});
        let raw = self.raw(Method::POST, &path, Some(&body)).await?;
        if answering(&raw) {
            return Ok(Append::Answering);
        }
        let parse = |text: &str| ArenaError::Parse { path: path.clone(), message: text.to_string() };
        match raw.status {
            s if s.is_success() => serde_json::from_str(&raw.body).map(Append::Done).map_err(|e| parse(&e.to_string())),
            StatusCode::CONFLICT => {
                serde_json::from_str(&raw.body).map(|r| Append::Behind(Box::new(r))).map_err(|e| parse(&e.to_string()))
            }
            _ => Err(refusal(&raw)),
        }
    }

    /// Code Arena's turn starts: the chat is its own until it ends the turn (or stops renewing it for 90 s). `false`
    /// while the web chat is answering.
    pub async fn hold_turn(&self, chat: &str) -> Result<bool, ArenaError> {
        let raw = self.raw(Method::POST, &format!("{API}/chats/{chat}/turn"), Some(&json!({}))).await?;
        if answering(&raw) {
            return Ok(false);
        }
        if raw.status.is_success() { Ok(true) } else { Err(refusal(&raw)) }
    }

    /// The turn ended: the chat is free, and what the person queued on the web goes now.
    pub async fn end_turn(&self, chat: &str) -> Result<(), ArenaError> {
        let raw = self.raw(Method::DELETE, &format!("{API}/chats/{chat}/turn"), None).await?;
        if raw.status.is_success() { Ok(()) } else { Err(refusal(&raw)) }
    }

    /// The answer being written, as it stands: the web shows it as it comes. `false` when no turn holds the chat.
    pub async fn draft(&self, chat: &str, text: &str, reasoning: &str) -> Result<bool, ArenaError> {
        let body = json!({"text": text, "reasoning": reasoning});
        let raw = self.raw(Method::PUT, &format!("{API}/chats/{chat}/draft"), Some(&body)).await?;
        match raw.status {
            s if s.is_success() => Ok(true),
            StatusCode::CONFLICT => Ok(false),
            _ => Err(refusal(&raw)),
        }
    }

    /// What the person queued on the web while this turn works, taken out of the line, in order.
    pub async fn take_queued(&self, chat: &str) -> Result<Vec<Queued>, ArenaError> {
        #[derive(Deserialize)]
        struct Taken {
            #[serde(default)]
            messages: Vec<Queued>,
        }
        let t: Taken = self.call(Method::POST, &format!("{API}/chats/{chat}/queue/take"), Some(&json!({}))).await?;
        Ok(t.messages)
    }

    /// The session's working plan, whole, on the chat's Plans board (`None`: cleared, taken off). `Ok(false)` when this
    /// Arena keeps no plans for Code Arena's chats.
    pub async fn put_plan(&self, chat: &str, plan: Option<&Value>) -> Result<bool, ArenaError> {
        let path = format!("{API}/chats/{chat}/plan");
        let raw = match plan {
            Some(p) => self.raw(Method::PUT, &path, Some(p)).await?,
            None => self.raw(Method::DELETE, &path, None).await?,
        };
        match raw.status {
            s if s.is_success() => Ok(true),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED if raw.problem().is_none() => Ok(false),
            _ => Err(refusal(&raw)),
        }
    }

    /// The session's goal, whole, shown above the web chat (`None`: none, taken off). `Ok(false)` when this Arena keeps
    /// no goals for Code Arena's chats.
    pub async fn put_goal(&self, chat: &str, goal: Option<&Value>) -> Result<bool, ArenaError> {
        let path = format!("{API}/chats/{chat}/goal");
        let raw = match goal {
            Some(g) => self.raw(Method::PUT, &path, Some(g)).await?,
            None => self.raw(Method::DELETE, &path, None).await?,
        };
        match raw.status {
            s if s.is_success() => Ok(true),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED if raw.problem().is_none() => Ok(false),
            _ => Err(refusal(&raw)),
        }
    }

    /// The person's rating of an answer of the chat, by its id in Arena, as the web's thumbs keep it: `{up, reason?,
    /// comment?, share?}` (`None`: taken back). Arena keeps a reason with a down vote only, and at most 1,000
    /// characters of comment.
    pub async fn rate(&self, chat: &str, message: &str, rating: Option<&Value>) -> Result<(), ArenaError> {
        let path = format!("{API}/chats/{chat}/messages/{message}/feedback");
        let raw = match rating {
            Some(r) => self.raw(Method::PUT, &path, Some(r)).await?,
            None => self.raw(Method::DELETE, &path, None).await?,
        };
        if raw.status.is_success() { Ok(()) } else { Err(refusal(&raw)) }
    }

    /// The person continues the chat here: archived on the web, it comes back to the list.
    pub async fn continued(&self, chat: &str) -> Result<(), ArenaError> {
        let raw = self.raw(Method::POST, &format!("{API}/chats/{chat}/continued"), Some(&json!({}))).await?;
        if raw.status.is_success() { Ok(()) } else { Err(refusal(&raw)) }
    }
}

/// A change in the person's chats, as the watch says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WatchEvent {
    #[serde(rename = "type")]
    pub kind: String,
    /// The chat that changed.
    #[serde(default)]
    pub id: Option<String>,
    /// "messages", "title", "project", "deleted".
    #[serde(default)]
    pub what: Option<String>,
}

/// The stream of the person's chats' changes (`GET /api/code-arena/watch`), open for as long as it is read.
pub struct Watch {
    res: reqwest::Response,
    buf: String,
}

impl Watch {
    /// The next change; `Some(None)` for a heartbeat (Arena says something every 15 s); `None` when the stream ended.
    pub async fn next(&mut self) -> Option<Option<WatchEvent>> {
        loop {
            if let Some(end) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..end + 2).collect();
                let data: String = block
                    .lines()
                    .filter_map(|l| l.strip_prefix("data:"))
                    .map(str::trim_start)
                    .collect::<Vec<_>>()
                    .join("\n");
                if data.is_empty() {
                    return Some(None);
                }
                if let Ok(e) = serde_json::from_str::<WatchEvent>(&data) {
                    return Some(Some(e));
                }
                continue;
            }
            match self.res.chunk().await {
                Ok(Some(bytes)) => self.buf.push_str(&String::from_utf8_lossy(&bytes).replace("\r\n", "\n")),
                _ => return None,
            }
        }
    }
}

impl ArenaClient {
    /// Opens the stream of the person's chats' changes. An Arena without it answers 404, a proxy that does not pass
    /// streams answers something else: the caller asks every few seconds instead.
    pub async fn watch(&self) -> Result<Watch, ArenaError> {
        let res = self
            .untimed(Method::GET, &format!("{API}/watch"))
            .header("Accept", "text/event-stream")
            .send()
            .await
            .map_err(|e| ArenaError::Net(ca_net::explain(&e)))?;
        let ct = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        if !res.status().is_success() || !ct.contains("event-stream") {
            let status = res.status();
            let body = res.text().await.unwrap_or_default();
            return Err(refusal(&crate::client::Raw { status, content_type: ct, body }));
        }
        Ok(Watch { res, buf: String::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_parses_as_arena_writes_it() {
        let body = r#"{"id":"c1","title":"Fix the parser","model":"qwen","origin":"code-arena","originPlace":"/r","count":3,
            "stamp":"m3:","base":"m1","fork":false,"more":false,"summary":null,
            "messages":[{"role":"user","content":"and the tests?","reasoning":null,"toolCalls":null,"toolCallId":null,
              "name":null,"model":null,"promptTokens":null,"cachedTokens":null,"completionTokens":null,
              "at":"2026-11-26T10:00:00+00:00","ref":null,"id":"m2","status":null,"kind":null,"attachments":null,"quote":null}],
            "status":null,"ids":null}"#;
        let r: SyncRead = serde_json::from_str(body).expect("read");
        assert_eq!(r.base.as_deref(), Some("m1"));
        assert_eq!(r.messages[0].text(), "and the tests?");
        assert_eq!(r.messages[0].id.as_deref(), Some("m2"));
    }

    #[tokio::test]
    async fn the_watch_says_each_change_and_its_heartbeats() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let body = "data: {\"type\":\"watching\"}\n\n: still here\n\ndata: {\"type\":\"chat\",\"id\":\"c1\",\"what\":\"messages\"}\n\n";
        Mock::given(method("GET"))
            .and(path("/api/code-arena/watch"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        let c = ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("client");
        let mut w = c.watch().await.expect("open");
        assert_eq!(w.next().await.and_then(|e| e).map(|e| e.kind), Some("watching".into()));
        assert_eq!(w.next().await, Some(None));
        let e = w.next().await.and_then(|e| e).expect("a change");
        assert_eq!((e.id.as_deref(), e.what.as_deref()), (Some("c1"), Some("messages")));
        assert_eq!(w.next().await, None);
    }

    #[tokio::test]
    async fn a_rating_is_put_on_the_answer_and_taken_back() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let at = "/api/code-arena/chats/c1/messages/m2/feedback";
        let down = json!({"up": false, "reason": "wrong", "comment": "it was not", "share": true});
        Mock::given(method("PUT"))
            .and(path(at))
            .and(body_json(&down))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": false})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let c = ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("client");
        c.rate("c1", "m2", Some(&down)).await.expect("rated");
        c.rate("c1", "m2", None).await.expect("taken back");
        assert!(c.rate("c1", "m9", Some(&json!({"up": true}))).await.is_err());
    }

    #[tokio::test]
    async fn an_arena_without_the_watch_is_told() {
        let server = wiremock::MockServer::start().await;
        let c = ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("client");
        assert!(c.watch().await.is_err());
    }

    #[test]
    fn a_message_goes_with_only_what_it_has() {
        let m = SyncMessage {
            role: "user".into(),
            content: json!("hi"),
            reference: Some("s:0".into()),
            ..Default::default()
        };
        assert_eq!(serde_json::to_value(&m).expect("json"), json!({"role": "user", "content": "hi", "ref": "s:0"}));
    }
}
