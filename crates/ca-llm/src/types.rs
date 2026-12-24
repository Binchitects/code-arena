//! A conversation as the model reads it.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// As the model wrote them: JSON, or nearly (mended before the call runs).
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// The model's thinking: kept and shown, never sent back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Pictures that go with a person's words (data URLs), each a part of its own for a model that sees.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl Message {
    pub fn system(text: impl Into<String>) -> Self {
        Self::of(Role::System, text)
    }
    pub fn user(text: impl Into<String>) -> Self {
        Self::of(Role::User, text)
    }
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::of(Role::Assistant, text)
    }
    pub fn tool(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        Message { tool_call_id: Some(call_id.into()), ..Self::of(Role::Tool, text) }
    }
    fn of(role: Role, text: impl Into<String>) -> Self {
        Message { role, content: text.into(), tool_calls: vec![], tool_call_id: None, reasoning: None, images: vec![] }
    }

    /// A message as a session kept it, as far as it can be read: its own shape first, then what an older or
    /// another writer could have kept (a null where text is, content as parts, a call's arguments as an object, a
    /// role in capitals, OpenAI's wire form of a call). `None` only when no role can be found.
    pub fn from_stored(body: &str) -> Option<Message> {
        if let Ok(m) = serde_json::from_str::<Message>(body) {
            return Some(m);
        }
        let v: Value = serde_json::from_str(body).ok()?;
        let role = match v.get("role")?.as_str()?.trim().to_ascii_lowercase().as_str() {
            "system" | "developer" => Role::System,
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" | "function" => Role::Tool,
            _ => return None,
        };
        let text = |x: &Value| -> Option<String> {
            match x {
                Value::String(s) => Some(s.clone()),
                Value::Array(parts) => Some(
                    parts
                        .iter()
                        .filter_map(|p| p.as_str().or_else(|| p.get("text").and_then(Value::as_str)))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ),
                _ => None,
            }
        };
        let tool_calls = v
            .get("tool_calls")
            .and_then(Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| {
                        let f = c.get("function").filter(|f| f.is_object()).unwrap_or(c);
                        Some(ToolCall {
                            id: match c.get("id") {
                                Some(Value::String(s)) => s.clone(),
                                Some(Value::Number(n)) => n.to_string(),
                                _ => format!("call_{i}"),
                            },
                            name: f.get("name")?.as_str()?.to_string(),
                            arguments: match f.get("arguments") {
                                Some(Value::String(s)) => s.clone(),
                                Some(Value::Null) | None => "{}".into(),
                                Some(a) => a.to_string(),
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Message {
            role,
            content: v.get("content").and_then(text).unwrap_or_default(),
            tool_calls,
            tool_call_id: v.get("tool_call_id").and_then(Value::as_str).map(str::to_string),
            reasoning: v.get("reasoning").and_then(Value::as_str).map(str::to_string),
            images: v
                .get("images")
                .and_then(Value::as_array)
                .map(|l| l.iter().filter_map(|i| i.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
        })
    }

    /// As OpenAI's chat completions take it.
    pub fn to_wire(&self) -> Value {
        let mut m = json!({"role": self.role, "content": self.content});
        if !self.tool_calls.is_empty() {
            m["tool_calls"] = self
                .tool_calls
                .iter()
                .map(
                    |c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": crate::arguments::as_sent(&c.arguments)}}),
                )
                .collect();
            if self.content.is_empty() {
                m["content"] = Value::Null;
            }
        }
        if let Some(id) = &self.tool_call_id {
            m["tool_call_id"] = json!(id);
        }
        // Pictures: the words first, then each picture, as OpenAI's content parts.
        if !self.images.is_empty() {
            let mut parts = vec![json!({"type": "text", "text": self.content})];
            parts.extend(self.images.iter().map(|url| json!({"type": "image_url", "image_url": {"url": url}})));
            m["content"] = Value::Array(parts);
        }
        m
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// A JSON schema of its arguments.
    pub parameters: Value,
}

impl ToolDef {
    pub fn to_wire(&self) -> Value {
        json!({"type": "function", "function": {"name": self.name, "description": self.description, "parameters": self.parameters}})
    }
}

/// How much the model thinks, sent as Arena's web chat sends it (through `chat_template_kwargs`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Thinking {
    /// The model's own (or the Arena's default level, when it says one).
    #[default]
    Default,
    Off,
    Level(String),
}

impl Thinking {
    pub fn parse(word: &str) -> Self {
        match word {
            "" | "default" => Thinking::Default,
            "off" | "none" => Thinking::Off,
            w => Thinking::Level(w.to_string()),
        }
    }

    fn kwargs(&self) -> Option<Value> {
        match self {
            Thinking::Default => None,
            Thinking::Off => Some(json!({"enable_thinking": false})),
            Thinking::Level(l) => Some(json!({"reasoning_effort": l})),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDef>,
    pub thinking: Thinking,
    pub max_tokens: Option<u32>,
    /// `chat:<id>`, `project:<id>`: how Arena's usage log knows where a request counts.
    pub tags: Vec<String>,
    /// `none`: the tools are offered but not to be called (a summary).
    pub tool_choice: Option<String>,
    /// What the request is for, as the usage log says it (`turn`, `summary`, …). Never sent.
    pub what: Option<&'static str>,
    /// No thinking for this request, with `thinking` sent as the session has it: the top-level
    /// `thinking_budget_tokens: 0`. `chat_template_kwargs` shape the head of the prompt, so changing them loses the
    /// server's cache of the session's requests. Not a level a person can type; for Arena's gateway only (providers
    /// are not sent it).
    pub zero_thinking_budget: bool,
    /// The request comes after tool results (a step that goes on, not the first after the person's words): the router's
    /// `followup` kind. Never sent.
    pub after_tools: bool,
    /// Models asked in this order when `model` fails before anything was shown (the router's `fallback`). Never sent.
    pub fallback: Vec<String>,
    /// The model the request had before a route gave it another: the one asked when the route's model has too small
    /// a window. Never sent.
    pub routed_from: Option<String>,
    /// The session's step is made while its mode is plan: the router's `plan` kind. Never sent.
    pub plan: bool,
    /// A model before the last of those it may be asked of (`model`, then `fallback`) is a preference: any failure of
    /// its passes to the next, it is tried once more at most and not waited for (an outage, a full line), and it is left out for a while. Never sent.
    pub brief: bool,
}

impl Request {
    pub fn to_wire(&self) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": self.messages.iter().map(Message::to_wire).collect::<Vec<_>>(),
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        if !self.tools.is_empty() {
            body["tools"] = self.tools.iter().map(ToolDef::to_wire).collect();
        }
        if let Some(k) = self.thinking.kwargs() {
            body["chat_template_kwargs"] = k;
        }
        if self.zero_thinking_budget {
            body["thinking_budget_tokens"] = json!(0);
        }
        if let Some(m) = self.max_tokens {
            body["max_tokens"] = json!(m);
        }
        if let Some(tc) = &self.tool_choice {
            body["tool_choice"] = json!(tc);
        }
        if !self.tags.is_empty() {
            body["metadata"] = json!({"tags": self.tags});
        }
        body
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub prompt: u64,
    pub cached: u64,
    pub completion: u64,
    /// Of the completion, the tokens the model thought in (where the usage says them).
    #[serde(default)]
    pub reasoning: u64,
}

impl Usage {
    pub fn add(&mut self, other: Usage) {
        self.prompt += other.prompt;
        self.cached += other.cached;
        self.completion += other.completion;
        self.reasoning += other.reasoning;
    }
}

/// What some work's requests used, added up as each is answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub usage: Usage,
    pub requests: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    Stop,
    ToolCalls,
    /// Cut at the output limit: the agent asks the model to carry on.
    Length,
    /// The stream ended without saying why (a dropped connection): what came is kept.
    Dropped,
    Other,
}

impl Finish {
    /// The finish as the usage log writes it.
    pub fn word(self) -> &'static str {
        match self {
            Finish::Stop => "stop",
            Finish::ToolCalls => "tool_calls",
            Finish::Length => "length",
            Finish::Dropped => "dropped",
            Finish::Other => "other",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub message: Message,
    pub finish: Finish,
    pub usage: Usage,
}

/// Where a streamed answer goes as it comes.
pub trait Sink: Send {
    fn text(&mut self, _delta: &str) {}
    fn reasoning(&mut self, _delta: &str) {}
    /// A notice for the person: a retry, a wait.
    fn notice(&mut self, _text: &str) {}
    /// Whether the text and reasoning it is given are shown or kept. Where they are dropped, an answer that fails
    /// part way left nothing behind, and another model may still be asked.
    fn keeps(&self) -> bool {
        true
    }
}

/// A sink that shows nothing.
pub struct Quiet;
impl Sink for Quiet {
    fn keeps(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_go_as_parts_after_the_words_and_a_message_without_any_is_as_it_was() {
        let mut m = Message::user("what is this?");
        assert_eq!(m.to_wire(), json!({"role": "user", "content": "what is this?"}));
        m.images = vec!["data:image/png;base64,AAAA".into()];
        assert_eq!(
            m.to_wire()["content"],
            json!([
                {"type": "text", "text": "what is this?"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
            ])
        );
        let kept: Message = serde_json::from_str(&serde_json::to_string(&m).expect("as the test makes it"))
            .expect("as the test makes it");
        assert_eq!(kept.images, m.images);
        assert!(!serde_json::to_string(&Message::user("x")).expect("as the test makes it").contains("images"));
    }

    #[test]
    fn thinking_goes_as_the_chat_sends_it() {
        let mut r = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        assert!(r.to_wire().get("chat_template_kwargs").is_none());
        r.thinking = Thinking::Off;
        assert_eq!(r.to_wire()["chat_template_kwargs"], json!({"enable_thinking": false}));
        r.thinking = Thinking::parse("high");
        assert_eq!(r.to_wire()["chat_template_kwargs"], json!({"reasoning_effort": "high"}));
        assert!(r.to_wire().get("thinking_budget_tokens").is_none());
        // No budget to think in: the template's switches stay as they are.
        r.zero_thinking_budget = true;
        assert_eq!(r.to_wire()["chat_template_kwargs"], json!({"reasoning_effort": "high"}));
        assert_eq!(r.to_wire()["thinking_budget_tokens"], 0);
    }

    #[test]
    fn tool_calls_and_results_on_the_wire() {
        let mut a = Message::assistant("");
        a.tool_calls.push(ToolCall { id: "c1".into(), name: "read_file".into(), arguments: r#"{"path":"a"}"#.into() });
        a.reasoning = Some("never sent".into());
        let w = a.to_wire();
        assert_eq!(w["content"], Value::Null);
        assert_eq!(w["tool_calls"][0]["function"]["name"], "read_file");
        assert!(w.get("reasoning").is_none());
        assert_eq!(Message::tool("c1", "ok").to_wire()["tool_call_id"], "c1");
    }
}
