//! Providers of models beside Arena's gateway, with the person's own key: Anthropic (its Messages API), or any API that
//! speaks OpenAI's chat completions (OpenAI, DeepSeek, OpenRouter, Mistral, a local Ollama, a company's own vLLM). Their
//! models are offered as `name:model` (`anthropic:MODEL`) and asked of them directly. Without Arena they are
//! the only models there are (the standalone edition); signed in to Arena, its admins decide whether they are used.

use serde_json::{Map, Value, json};

/// How a provider's API is spoken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// OpenAI's chat completions.
    OpenAi,
    /// Anthropic's Messages API.
    Anthropic,
}

/// How a provider of OpenAI's kind is told which start of a request to keep cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// No hint: the provider caches as it does by itself.
    None,
    /// DashScope's: `cache_control` on the last part of the system message and, in a streamed request, of the last
    /// message (the tools go before the system message and are covered by its mark), with its cache header.
    DashScope,
    /// OpenAI's: `prompt_cache_key`, the same for every request of a session, so they go to the same cache.
    OpenAiKey,
}

impl Cache {
    /// As the settings say it (`"cache": "dashscope" | "openai-key" | "none"`).
    pub fn parse(word: &str) -> Option<Cache> {
        match word {
            "dashscope" => Some(Cache::DashScope),
            "openai-key" => Some(Cache::OpenAiKey),
            "none" => Some(Cache::None),
            _ => None,
        }
    }

    /// The hint a provider of OpenAI's kind at `url` takes, by its host: DashScope's regional hosts, Model Studio's
    /// (`*.maas.aliyuncs.com`: a workspace's, a trial's, a token plan's) and QwenCloud's MaaS hosts take DashScope's.
    pub fn of_url(url: &str) -> Cache {
        let authority = url.split_once("://").map_or(url, |(_, r)| r);
        let authority = authority.split(['/', '?', '#']).next().unwrap_or("");
        // What is before an `@` is a user and a password, not the host.
        let host = authority.rsplit('@').next().unwrap_or("");
        let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
        let under = |parent: &str| host == parent || host.ends_with(&format!(".{parent}"));
        let dashscope = host.ends_with(".aliyuncs.com") && host.split('.').any(|l| l.starts_with("dashscope"));
        if dashscope || host.ends_with(".maas.aliyuncs.com") || DASHSCOPE_MAAS.iter().any(|h| under(h)) {
            Cache::DashScope
        } else if host == "api.openai.com" {
            Cache::OpenAiKey
        } else {
            Cache::None
        }
    }
}

/// QwenCloud's MaaS hosts (and their `token-plan.` ones), which serve DashScope's API.
const DASHSCOPE_MAAS: &[&str] = &["maas.qianwenaiapi.com", "maas.qwencloudapi.com"];

/// DashScope's header that turns its explicit cache on.
pub const DASHSCOPE_CACHE_HEADER: (&str, &str) = ("X-DashScope-CacheControl", "enable");

/// A provider known by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub name: &'static str,
    pub kind: Kind,
    /// Its API's address, without `/v1`.
    pub url: &'static str,
    /// The environment variable that holds the key.
    pub key_env: &'static str,
    pub about: &'static str,
    /// Whether it takes `stream_options` (the usage at the stream's end).
    pub usage_option: bool,
    /// Whether it takes `reasoning_effort` for thinking.
    pub effort: bool,
}

pub const KNOWN: &[Known] = &[
    Known {
        name: "anthropic",
        kind: Kind::Anthropic,
        url: "https://api.anthropic.com",
        key_env: "ANTHROPIC_API_KEY",
        about: "Anthropic (console.anthropic.com, API keys)",
        usage_option: false,
        effort: true,
    },
    Known {
        name: "openai",
        kind: Kind::OpenAi,
        url: "https://api.openai.com",
        key_env: "OPENAI_API_KEY",
        about: "OpenAI (platform.openai.com, API keys)",
        usage_option: true,
        effort: true,
    },
    Known {
        name: "deepseek",
        kind: Kind::OpenAi,
        url: "https://api.deepseek.com",
        key_env: "DEEPSEEK_API_KEY",
        about: "DeepSeek (platform.deepseek.com, API keys)",
        usage_option: true,
        effort: false,
    },
    Known {
        name: "openrouter",
        kind: Kind::OpenAi,
        url: "https://openrouter.ai/api",
        key_env: "OPENROUTER_API_KEY",
        about: "OpenRouter: many providers' models (openrouter.ai, keys)",
        usage_option: true,
        effort: false,
    },
    Known {
        name: "mistral",
        kind: Kind::OpenAi,
        url: "https://api.mistral.ai",
        key_env: "MISTRAL_API_KEY",
        about: "Mistral (console.mistral.ai, API keys)",
        usage_option: false,
        effort: false,
    },
    Known {
        name: "ollama",
        kind: Kind::OpenAi,
        url: "http://localhost:11434",
        key_env: "OLLAMA_API_KEY",
        about: "Ollama on this machine (no key needed)",
        usage_option: true,
        effort: false,
    },
];

pub fn known(name: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.name == name)
}

/// A provider's name: lower-case letters, digits and `-`, not from a `-`.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// What one provider is, as the settings have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub name: String,
    pub kind: Kind,
    /// Its API's address, without `/v1`.
    pub url: String,
    /// The models offered; empty: those its API lists.
    pub models: Vec<String>,
    /// Its models' window (tokens), over what its API's model list says (`max_model_len`, `context_length`) and the
    /// window known for a model's name.
    pub context: Option<u64>,
    pub usage_option: bool,
    /// How a level of thinking is sent (a provider of OpenAI's kind): a level it would drop is not offered.
    pub thinking: crate::thinking::Wire,
    /// The cache hint its requests carry (only a provider of OpenAI's kind takes one).
    pub cache: Cache,
}

impl Provider {
    /// The headers its requests carry beside the key.
    pub fn headers(&self) -> &'static [(&'static str, &'static str)] {
        match self.cache {
            Cache::DashScope => &[DASHSCOPE_CACHE_HEADER],
            _ => &[],
        }
    }

    /// A provider by its settings (`{"kind": "openai", "url": "http://gpu:8000", "models": [...], "context": 32768}`),
    /// a known one's from its name.
    pub fn parse(name: &str, o: &Value) -> Result<Provider, String> {
        if !valid_name(name) {
            return Err(format!("{name} is not a provider's name (lower-case letters, digits and -)"));
        }
        let k = known(name);
        let kind = match o.get("kind").and_then(Value::as_str) {
            Some("anthropic") => Kind::Anthropic,
            Some("openai") => Kind::OpenAi,
            Some(other) => return Err(format!("{name}'s kind is anthropic or openai (chat completions), not {other}")),
            None => k.map(|k| k.kind).unwrap_or(Kind::OpenAi),
        };
        let url = match o.get("url").and_then(Value::as_str) {
            Some(u) => u.to_string(),
            None => k
                .map(|k| k.url.to_string())
                .ok_or(format!("{name} needs its \"url\" (its API's address, without /v1)"))?,
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("{name}'s url is not an http(s) address: {url}"));
        }
        let url = url.trim_end_matches('/');
        let url = url.strip_suffix("/v1").unwrap_or(url).to_string();
        let models = o
            .get("models")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let custom = k.is_none() || o.get("url").is_some();
        let said = match o.get("cache").and_then(Value::as_str) {
            Some(w) => Some(Cache::parse(w).ok_or(format!(
                "{name}'s \"cache\" in credentials.json is dashscope, openai-key or none, not {w} (logging in to it \
                 again drops it)"
            ))?),
            None => None,
        };
        // How it is sent a level of thinking, as its settings say, else as a known provider takes it; a server of
        // one's own is sent none unless its settings say how (one that would drop it is not offered levels).
        let thinking = match o.get("thinking").and_then(Value::as_str) {
            Some(w) => crate::thinking::Wire::parse(w)
                .ok_or(format!("{name}'s \"thinking\" is effort, kwargs or none, not {w}"))?,
            None if k.is_some_and(|k| k.effort) => crate::thinking::Wire::Effort,
            None => crate::thinking::Wire::None,
        };
        // Anthropic's own route marks its system block itself.
        let cache = match kind {
            Kind::Anthropic => Cache::None,
            Kind::OpenAi => said.unwrap_or_else(|| Cache::of_url(&url)),
        };
        Ok(Provider {
            name: name.into(),
            kind,
            url,
            models,
            context: o.get("context").and_then(Value::as_u64),
            // A provider of one's own (vLLM, llama.cpp, LiteLLM) takes the usage option; an unknown remote may not.
            usage_option: o.get("usageOption").and_then(Value::as_bool).unwrap_or(match k {
                Some(k) if !custom => k.usage_option,
                _ => true,
            }),
            thinking,
            cache,
        })
    }
}

/// The body a provider of OpenAI's kind takes: Arena's own fields left out (its template switches, its thinking budget,
/// its usage tags), the thinking level as the provider takes it (`reasoning_effort`, or the template's switches for a
/// server of one's own that says so), and its cache hint. `session` is the session the
/// request is for, which OpenAI's cache key is made from (else the chat's, from its tag).
pub fn openai_body(
    mut body: Value,
    model: &str,
    thinking: &crate::Thinking,
    p: &Provider,
    session: Option<&str>,
) -> Value {
    if let Some(o) = body.as_object_mut() {
        o.remove("chat_template_kwargs");
        o.remove("thinking_budget_tokens");
        let chat = o.remove("metadata").and_then(|m| {
            m["tags"]
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .find_map(|t| t.strip_prefix("chat:").map(str::to_string))
        });
        match p.cache {
            // A glm model on DashScope reads parts only in a request with tools: one without keeps its text whole.
            Cache::DashScope if model.to_ascii_lowercase().starts_with("glm-") && !calls_tools(o) => {}
            Cache::DashScope => mark_for_dashscope(o),
            // Keyed by the session, else the chat (hashed: neither id is the provider's to know); a request of
            // neither has no key.
            Cache::OpenAiKey => {
                if let Some(of) = session
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("session:{s}"))
                    .or(chat.map(|c| format!("chat:{c}")))
                {
                    o.insert("prompt_cache_key".into(), json!(cache_key(&of)));
                }
            }
            Cache::None => {}
        }
        if !p.usage_option {
            o.remove("stream_options");
        }
        o.insert("model".into(), json!(model));
        // A level the provider does not take (one set at start, or by an assistant, for another model) is sent as
        // the nearest lower one it does, as the model's levels say: one past them would be refused.
        let offered = crate::thinking::words(&p.thinking.levels());
        let offered: Vec<&str> = offered.iter().map(String::as_str).collect();
        let taken = |l: &str| crate::thinking::nearest(l, &offered);
        match (p.thinking, thinking) {
            (crate::thinking::Wire::Effort, crate::Thinking::Level(l)) => {
                if let Some(l) = taken(l) {
                    o.insert("reasoning_effort".into(), json!(l));
                }
            }
            (crate::thinking::Wire::Kwargs, crate::Thinking::Level(l)) => {
                if let Some(l) = taken(l) {
                    o.insert("chat_template_kwargs".into(), json!({"reasoning_effort": l}));
                }
            }
            (crate::thinking::Wire::Kwargs, crate::Thinking::Off) => {
                o.insert("chat_template_kwargs".into(), json!({"enable_thinking": false}));
            }
            _ => {}
        }
    }
    body
}

/// `prompt_cache_key` for a session or a chat (`session:<id>`, `chat:<id>`): the SHA-256 of it, in hex.
pub fn cache_key(of: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(of.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A request that offers tools, or holds a call or a result of one.
fn calls_tools(o: &Map<String, Value>) -> bool {
    o.get("tools").and_then(Value::as_array).is_some_and(|t| !t.is_empty())
        || o.get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|m| m["role"] == "tool" || m["tool_calls"].as_array().is_some_and(|c| !c.is_empty()))
}

/// DashScope's cache marks: the last part of the first system message carries `cache_control`, and in a streamed
/// request the last part of the last message too (a text content becomes one text part). As qwen-code sets them but
/// for an empty text, which qwen-code sends as a marked empty part and this leaves as it is. DashScope takes a few
/// marks only: no other is set.
fn mark_for_dashscope(o: &mut Map<String, Value>) {
    let streamed = o.get("stream").and_then(Value::as_bool) == Some(true);
    let Some(Value::Array(messages)) = o.get_mut("messages") else { return };
    let last = messages.len().checked_sub(1).filter(|_| streamed);
    let system = messages.iter().position(|m| m.get("role").and_then(Value::as_str) == Some("system"));
    for (i, m) in messages.iter_mut().enumerate() {
        if !(Some(i) == system || Some(i) == last) {
            continue;
        }
        let content = match m.get_mut("content") {
            Some(Value::String(t)) if !t.is_empty() => {
                let text = std::mem::take(t);
                m["content"] = json!([{"type": "text", "text": text}]);
                m.get_mut("content")
            }
            Some(c @ Value::Array(_)) => Some(c),
            _ => None,
        };
        if let Some(Value::Array(parts)) = content
            && let Some(part) = parts.last_mut()
        {
            part["cache_control"] = json!({"type": "ephemeral"});
        }
    }
}

/// The pictures of a content's parts (data URLs), as Anthropic's image blocks of the same bytes.
fn image_blocks(content: &Value) -> Vec<Value> {
    let urls = content.as_array().into_iter().flatten().filter_map(|p| p["image_url"]["url"].as_str());
    urls.filter_map(|u| u.strip_prefix("data:")?.split_once(";base64,"))
        .map(|(kind, data)| json!({"type": "image", "source": {"type": "base64", "media_type": kind, "data": data}}))
        .collect()
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The chat-completions body as Anthropic's Messages API takes it: the system apart (cached), turns that alternate,
/// tool calls and results as blocks, thinking as the model's family takes it: adaptive with an effort (4.6 and later),
/// else a budget below the answer's room.
pub fn anthropic_body(body: &Value, model: &str, thinking: &crate::Thinking) -> Value {
    let mut system = String::new();
    let mut messages: Vec<Map<String, Value>> = Vec::new();
    let add = |messages: &mut Vec<Map<String, Value>>, role: &str, block: Value| {
        if let Some(last) = messages.last_mut()
            && last.get("role").and_then(Value::as_str) == Some(role)
        {
            if let Some(Value::Array(c)) = last.get_mut("content") {
                c.push(block);
            }
            return;
        }
        let mut m = Map::new();
        m.insert("role".into(), json!(role));
        m.insert("content".into(), json!([block]));
        messages.push(m);
    };
    for m in body["messages"].as_array().into_iter().flatten() {
        match m.get("role").and_then(Value::as_str).unwrap_or("user") {
            "system" | "developer" => {
                let s = text_of(&m["content"]);
                if !s.is_empty() {
                    if !system.is_empty() {
                        system.push_str("\n\n");
                    }
                    system.push_str(&s);
                }
            }
            "tool" => {
                let said = text_of(&m["content"]);
                let pictures = image_blocks(&m["content"]);
                // Its words alone as a string; with pictures, as blocks: the words, then each picture.
                let content = if pictures.is_empty() {
                    json!(said)
                } else {
                    let words = (!said.is_empty()).then(|| json!({"type": "text", "text": said}));
                    json!(words.into_iter().chain(pictures).collect::<Vec<_>>())
                };
                add(
                    &mut messages,
                    "user",
                    json!({"type": "tool_result", "tool_use_id": m["tool_call_id"].as_str().unwrap_or(""), "content": content}),
                );
            }
            "assistant" => {
                let said = text_of(&m["content"]);
                if !said.is_empty() {
                    add(&mut messages, "assistant", json!({"type": "text", "text": said}));
                }
                for call in m["tool_calls"].as_array().into_iter().flatten() {
                    let f = &call["function"];
                    let args = f["arguments"].as_str().filter(|a| !a.trim().is_empty()).unwrap_or("{}");
                    let input: Value = serde_json::from_str(args).unwrap_or_else(|_| json!({}));
                    let input = if input.is_object() { input } else { json!({}) };
                    add(
                        &mut messages,
                        "assistant",
                        json!({"type": "tool_use", "id": call["id"].as_str().unwrap_or(""), "name": f["name"].as_str().unwrap_or(""), "input": input}),
                    );
                }
            }
            _ => {
                let t = text_of(&m["content"]);
                add(
                    &mut messages,
                    "user",
                    json!({"type": "text", "text": if t.is_empty() { "(nothing)".to_string() } else { t }}),
                );
                for picture in image_blocks(&m["content"]) {
                    add(&mut messages, "user", picture);
                }
            }
        }
    }
    // A turn must hold something.
    for m in &mut messages {
        if let Some(Value::Array(c)) = m.get_mut("content")
            && c.is_empty()
        {
            c.push(json!({"type": "text", "text": "(nothing)"}));
        }
    }
    // Rolling cache marks: the last message (what the next request extends) and the user message before it (what
    // this one's request extended), so a step re-reads the conversation from the cache, not at full price. With the
    // system block's, three of the four marks a request may carry.
    let last = messages.len().checked_sub(1);
    let before =
        last.and_then(|l| messages.iter().take(l).rposition(|m| m.get("role").and_then(Value::as_str) == Some("user")));
    for at in [last, before].into_iter().flatten() {
        if let Some(Value::Array(c)) = messages[at].get_mut("content")
            && let Some(Value::Object(block)) = c.last_mut()
        {
            block.insert("cache_control".into(), json!({"type": "ephemeral"}));
        }
    }
    let max = body["max_tokens"].as_u64().unwrap_or(16_000);
    let mut req = json!({"model": model, "max_tokens": max, "messages": messages, "stream": true});
    if !system.is_empty() {
        // The instructions, the same each turn: cached by Anthropic.
        req["system"] = json!([{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}]);
    }
    let tools: Vec<Value> = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("function"))
        .map(|f| {
            json!({"name": f["name"], "description": f["description"].as_str().unwrap_or(""), "input_schema": if f["parameters"].is_object() { f["parameters"].clone() } else { json!({"type": "object"}) }})
        })
        .collect();
    if !tools.is_empty() {
        req["tools"] = json!(tools);
        if body["tool_choice"].as_str() == Some("none") {
            req["tool_choice"] = json!({"type": "none"});
        }
    }
    match (thinking, crate::thinking::anthropic(model)) {
        (crate::Thinking::Level(l), crate::thinking::Anthropic::Adaptive { display, .. }) => {
            // Anthropic's 4.6 and later models: the budget form is refused (4.7 on), the effort is the level, clamped to one the
            // family takes.
            let offered = crate::thinking::words(&crate::thinking::anthropic_levels(model));
            let offered: Vec<&str> = offered.iter().map(String::as_str).collect();
            let effort = crate::thinking::nearest(l, &offered).unwrap_or_else(|| "high".into());
            req["thinking"] = if display {
                json!({"type": "adaptive", "display": "summarized"})
            } else {
                json!({"type": "adaptive"})
            };
            req["output_config"] = json!({"effort": effort});
        }
        (crate::Thinking::Level(l), crate::thinking::Anthropic::Budget) => budget(&mut req, l, max),
        // Off is left out: the models that take `disabled` think only when asked; the later ones always think.
        _ => {}
    }
    req
}

/// Thinking as a budget below the answer's room (the models before 4.6).
fn budget(req: &mut Value, l: &str, max: u64) {
    let budget = match l {
        "minimal" | "low" => 2048,
        "medium" => 8192,
        "high" => 16384,
        _ => 32768,
    };
    if max <= budget + 1024 {
        req["max_tokens"] = json!(budget + 8192);
    }
    req["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
}

/// Anthropic's stream, event by event, into what chat completions would have said.
#[derive(Debug, Default)]
pub struct AnthropicStream {
    calls: Vec<(String, String, String)>,
    call_at: std::collections::HashMap<u64, usize>,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub finish: Option<crate::Finish>,
    pub ended: bool,
}

/// What one event added.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Piece {
    pub text: Option<String>,
    pub thinking: Option<String>,
}

impl AnthropicStream {
    /// One event of the stream. `Err`: the stream's own `error` event, its `error` object as sent (its `type` tells
    /// an overload or a server's failure from a refusal).
    pub fn read(&mut self, data: &str) -> Result<Piece, Value> {
        let Ok(e) = serde_json::from_str::<Value>(data) else { return Ok(Piece::default()) };
        match e["type"].as_str() {
            Some("message_start") => {
                let u = &e["message"]["usage"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                self.input = n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
                self.cached = n("cache_read_input_tokens");
            }
            Some("content_block_start") if e["content_block"]["type"] == "tool_use" => {
                let b = &e["content_block"];
                self.call_at.insert(e["index"].as_u64().unwrap_or(0), self.calls.len());
                let id = b["id"].as_str().map(str::to_string).unwrap_or_else(crate::gateway::fresh_call_id);
                self.calls.push((id, b["name"].as_str().unwrap_or("").to_string(), String::new()));
            }
            Some("content_block_delta") => {
                let d = &e["delta"];
                match d["type"].as_str() {
                    Some("text_delta") => {
                        return Ok(Piece { text: d["text"].as_str().map(str::to_string), thinking: None });
                    }
                    Some("thinking_delta") => {
                        return Ok(Piece { text: None, thinking: d["thinking"].as_str().map(str::to_string) });
                    }
                    Some("input_json_delta") => {
                        if let Some(&at) = self.call_at.get(&e["index"].as_u64().unwrap_or(0)) {
                            self.calls[at].2.push_str(d["partial_json"].as_str().unwrap_or(""));
                        }
                    }
                    _ => {}
                }
            }
            Some("message_delta") => {
                if let Some(r) = e["delta"]["stop_reason"].as_str() {
                    self.finish = Some(match r {
                        "tool_use" => crate::Finish::ToolCalls,
                        "max_tokens" => crate::Finish::Length,
                        _ => crate::Finish::Stop,
                    });
                }
                if let Some(o) = e["usage"]["output_tokens"].as_u64() {
                    self.output = o;
                }
            }
            Some("message_stop") => self.ended = true,
            Some("error") => {
                let mut error = e["error"].clone();
                if !error.is_object() {
                    error = serde_json::json!({});
                }
                if error["message"].as_str().is_none() {
                    error["message"] = "Anthropic stopped the answer.".into();
                }
                return Err(error);
            }
            _ => {}
        }
        Ok(Piece::default())
    }

    /// Whether a tool call has begun: no `Piece` says so, as nothing of it is shown.
    pub(crate) fn calling(&self) -> bool {
        !self.calls.is_empty()
    }

    /// The size of its calls' arguments so far.
    pub(crate) fn written(&self) -> usize {
        self.calls.iter().map(|(_, _, args)| args.len()).sum()
    }

    pub fn calls(&self) -> Vec<crate::ToolCall> {
        self.calls
            .iter()
            .map(|(id, name, args)| crate::ToolCall {
                id: id.clone(),
                name: name.clone(),
                arguments: if args.is_empty() { "{}".into() } else { args.clone() },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Thinking;

    #[test]
    fn known_and_own_providers() {
        let p = Provider::parse("deepseek", &json!({})).expect("known");
        assert_eq!((p.kind, p.url.as_str()), (Kind::OpenAi, "https://api.deepseek.com"));
        let p = Provider::parse("gpu", &json!({"url": "http://gpu:8000/v1/", "models": ["qwen3"]})).expect("own");
        assert_eq!((p.url.as_str(), p.models.clone()), ("http://gpu:8000", vec!["qwen3".to_string()]));
        assert!(Provider::parse("gpu", &json!({})).is_err());
        assert!(Provider::parse("Bad", &json!({})).is_err());
        assert!(Provider::parse("x", &json!({"url": "ftp://x"})).is_err());
    }

    #[test]
    fn an_openai_body_has_only_what_openai_takes() {
        let body = json!({"model": "openai:gpt-x", "messages": [], "stream": true, "stream_options": {"include_usage": true},
            "chat_template_kwargs": {"enable_thinking": false}, "thinking_budget_tokens": 0,
            "metadata": {"tags": ["chat:1"]}});
        assert!(anthropic_body(&body, "m", &Thinking::Off).get("thinking_budget_tokens").is_none());
        let mistral = Provider::parse("mistral", &json!({})).expect("p");
        let b = openai_body(body.clone(), "mistral-large", &Thinking::Level("high".into()), &mistral, None);
        assert_eq!(b, json!({"model": "mistral-large", "messages": [], "stream": true}));
        let openai = Provider::parse("openai", &json!({})).expect("p");
        let b = openai_body(body, "gpt-x", &Thinking::Level("high".into()), &openai, None);
        assert_eq!(b["reasoning_effort"], "high");
        assert_eq!(b["stream_options"]["include_usage"], true);
    }

    #[test]
    fn anthropics_4_6_and_later_think_adaptively_with_an_effort_they_take() {
        let body = json!({"messages": [{"role": "user", "content": "hi"}], "max_tokens": 1000});
        let a = anthropic_body(&body, "claude-opus-4-8", &Thinking::Level("xhigh".into()));
        assert_eq!(a["thinking"], json!({"type": "adaptive", "display": "summarized"}));
        assert_eq!(a["output_config"], json!({"effort": "xhigh"}));
        assert_eq!(a["max_tokens"], 1000, "no budget to make room for");
        let a = anthropic_body(&body, "claude-opus-4-6", &Thinking::Level("xhigh".into()));
        assert_eq!(a["thinking"], json!({"type": "adaptive"}));
        assert_eq!(a["output_config"]["effort"], "high", "4.6 has no xhigh: the nearest lower");
        let a = anthropic_body(&body, "claude-opus-5-5", &Thinking::Off);
        assert!(a.get("thinking").is_none() && a.get("output_config").is_none());
        let a = anthropic_body(&body, "claude-opus-5-5", &Thinking::Default);
        assert!(a.get("thinking").is_none() && a.get("output_config").is_none());
        let a = anthropic_body(&body, "claude-haiku-4-5", &Thinking::Level("medium".into()));
        assert_eq!(a["thinking"], json!({"type": "enabled", "budget_tokens": 8192}));
        assert!(a.get("output_config").is_none());
    }

    #[test]
    fn a_server_of_ones_own_is_sent_a_level_only_as_its_settings_say() {
        use crate::thinking::Wire;
        let body = json!({"model": "x", "messages": [], "stream": true});
        let high = Thinking::Level("high".into());
        let gpu = Provider::parse("gpu", &json!({"url": "http://gpu:8000"})).expect("own");
        assert_eq!(gpu.thinking, Wire::None);
        let b = openai_body(body.clone(), "qwen3", &high, &gpu, None);
        assert!(b.get("chat_template_kwargs").is_none() && b.get("reasoning_effort").is_none());
        let gpu = Provider::parse("gpu", &json!({"url": "http://gpu:8000", "thinking": "kwargs"})).expect("own");
        let b = openai_body(body.clone(), "qwen3", &high, &gpu, None);
        assert_eq!(b["chat_template_kwargs"], json!({"reasoning_effort": "high"}));
        assert!(b.get("reasoning_effort").is_none());
        let b = openai_body(body.clone(), "qwen3", &Thinking::Off, &gpu, None);
        assert_eq!(b["chat_template_kwargs"], json!({"enable_thinking": false}));
        assert!(
            openai_body(body.clone(), "qwen3", &Thinking::Default, &gpu, None).get("chat_template_kwargs").is_none()
        );
        let lite = Provider::parse("lite", &json!({"url": "http://lite:4000", "thinking": "effort"})).expect("own");
        assert_eq!(openai_body(body.clone(), "m", &high, &lite, None)["reasoning_effort"], "high");
        // A level past those the provider takes (set at start, or by an assistant) is sent as the nearest lower one.
        for (level, sent) in [("max", "high"), ("xhigh", "high"), ("minimal", "low")] {
            let t = Thinking::Level(level.into());
            assert_eq!(openai_body(body.clone(), "m", &t, &lite, None)["reasoning_effort"], sent, "{level}");
        }
        let b = openai_body(body.clone(), "qwen3", &Thinking::Level("max".into()), &gpu, None);
        assert_eq!(b["chat_template_kwargs"], json!({"reasoning_effort": "xhigh"}));
        assert!(Provider::parse("gpu", &json!({"url": "http://gpu:8000", "thinking": "loud"})).is_err());
        assert_eq!(Provider::parse("openai", &json!({})).expect("known").thinking, Wire::Effort);
        assert_eq!(Provider::parse("deepseek", &json!({})).expect("known").thinking, Wire::None);
    }

    fn conversation() -> Value {
        json!({"model": "x", "stream": true, "metadata": {"tags": ["chat:42"]}, "messages": [
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "read a.rs"},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "fn a() {}"}
        ], "tools": [{"type": "function", "function": {"name": "read_file", "parameters": {"type": "object"}}}]})
    }

    #[test]
    fn the_cache_hint_is_known_by_the_host_and_may_be_said() {
        let at = |url: &str| Provider::parse("p", &json!({"url": url})).expect("p").cache;
        assert_eq!(at("https://dashscope.aliyuncs.com/compatible-mode"), Cache::DashScope);
        assert_eq!(at("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"), Cache::DashScope);
        assert_eq!(at("https://oss.aliyuncs.com"), Cache::None);
        assert_eq!(Provider::parse("openai", &json!({})).expect("p").cache, Cache::OpenAiKey);
        assert_eq!(Provider::parse("deepseek", &json!({})).expect("p").cache, Cache::None);
        assert_eq!(at("http://gpu:8000"), Cache::None);
        assert_eq!(at("https://cn-hongkong.dashscope.aliyuncs.com/compatible-mode/v1"), Cache::DashScope);
        // Model Studio's hosts (a workspace's, a trial's, a token plan's) and QwenCloud's MaaS hosts.
        assert_eq!(at("https://ws-1a2b.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"), Cache::DashScope);
        assert_eq!(at("https://token-plan.ap-southeast-1.maas.aliyuncs.com/v1"), Cache::DashScope);
        assert_eq!(at("https://maas.qwencloudapi.com/v1"), Cache::DashScope);
        assert_eq!(at("https://token-plan.maas.qianwenaiapi.com/v1"), Cache::DashScope);
        assert_eq!(at("https://notmaas.qwencloudapi.com/v1"), Cache::None);
        assert_eq!(at("https://maas.aliyuncs.com.evil.example/v1"), Cache::None);
        // The host is after any user and password, and before the path.
        assert_eq!(at("https://user:pw@dashscope.aliyuncs.com/compatible-mode"), Cache::DashScope);
        assert_eq!(at("https://dashscope.aliyuncs.com@evil.example/v1"), Cache::None);
        assert_eq!(at("https://evil.example/@dashscope.aliyuncs.com"), Cache::None);
        assert_eq!(at("https://evil.example/dashscope.aliyuncs.com"), Cache::None);
        assert_eq!(Cache::of_url("https://key@api.openai.com:443/v1"), Cache::OpenAiKey);
        let said = Provider::parse("gw", &json!({"url": "http://gpu:8000", "cache": "dashscope"})).expect("p");
        assert_eq!((said.cache, said.headers()), (Cache::DashScope, &[DASHSCOPE_CACHE_HEADER][..]));
        let off = Provider::parse("openai", &json!({"cache": "none"})).expect("p");
        assert_eq!(off.cache, Cache::None);
        let bad = Provider::parse("p", &json!({"url": "http://x", "cache": "always"})).expect_err("a bad word");
        assert!(bad.contains("credentials.json") && bad.contains("always"), "{bad}");
        // Anthropic's own route marks its system block itself; a word that is none of them is said there too.
        assert_eq!(Provider::parse("anthropic", &json!({"cache": "dashscope"})).expect("p").cache, Cache::None);
        assert!(Provider::parse("anthropic", &json!({"cache": "always"})).is_err());
    }

    #[test]
    fn dashscope_marks_the_system_message_and_the_last() {
        let p = Provider::parse("qwen", &json!({"url": "https://dashscope.aliyuncs.com/compatible-mode"})).expect("p");
        let b = openai_body(conversation(), "qwen-max", &Thinking::Default, &p, None);
        let ms = b["messages"].as_array().expect("messages");
        let mark = json!({"type": "ephemeral"});
        assert_eq!(ms[0]["content"], json!([{"type": "text", "text": "Be brief.", "cache_control": mark}]));
        assert_eq!(ms[3]["content"], json!([{"type": "text", "text": "fn a() {}", "cache_control": mark}]));
        assert_eq!(ms[1]["content"], "read a.rs", "a message between is as it was");
        assert_eq!(ms[2]["content"], "");
        assert!(b["tools"][0].get("cache_control").is_none(), "DashScope takes no mark on tools");
        assert!(b.get("metadata").is_none() && b.get("prompt_cache_key").is_none());
        // A picture's message: the mark on its last part, whatever it is (so the picture is in the cached start).
        let mut pic = conversation();
        pic["messages"][3] = json!({"role": "user", "content": [{"type": "text", "text": "this?"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA"}}]});
        let b = openai_body(pic, "qwen-vl", &Thinking::Default, &p, None);
        assert!(b["messages"][3]["content"][0].get("cache_control").is_none());
        assert_eq!(b["messages"][3]["content"][1]["cache_control"], mark);
        // An empty last message is sent as it was: no empty part is made to carry a mark.
        let mut empty = conversation();
        empty["messages"][3]["content"] = json!("");
        let b = openai_body(empty, "qwen-max", &Thinking::Default, &p, None);
        assert_eq!(b["messages"][3]["content"], "");
    }

    #[test]
    fn dashscope_marks_only_the_first_system_message() {
        let p = Provider::parse("qwen", &json!({"url": "https://dashscope.aliyuncs.com/compatible-mode"})).expect("p");
        let mut two = conversation();
        two["messages"].as_array_mut().expect("messages").insert(1, json!({"role": "system", "content": "Mode: ask."}));
        let b = openai_body(two, "qwen-max", &Thinking::Default, &p, None);
        assert_eq!(b["messages"][0]["content"][0]["cache_control"], json!({"type": "ephemeral"}));
        assert_eq!(b["messages"][1]["content"], "Mode: ask.", "a second system message carries no mark");
        assert_eq!(b["messages"][4]["content"][0]["cache_control"], json!({"type": "ephemeral"}));
        let marks = serde_json::to_string(&b).expect("json").matches("cache_control").count();
        assert_eq!(marks, 2);
    }

    #[test]
    fn a_request_not_streamed_has_its_system_message_marked_only() {
        let p = Provider::parse("qwen", &json!({"url": "https://dashscope.aliyuncs.com/compatible-mode"})).expect("p");
        let mut once = conversation();
        once["stream"] = json!(false);
        let b = openai_body(once, "qwen-max", &Thinking::Default, &p, None);
        assert_eq!(b["messages"][0]["content"][0]["cache_control"], json!({"type": "ephemeral"}));
        assert_eq!(b["messages"][3]["content"], "fn a() {}", "the last message is not marked");
        assert_eq!(serde_json::to_string(&b).expect("json").matches("cache_control").count(), 1);
    }

    /// A body with its DashScope marks taken off: no `cache_control`, and a content of one text part as its text.
    fn unmarked(mut b: Value) -> Value {
        for m in b["messages"].as_array_mut().expect("messages") {
            let Some(Value::Array(parts)) = m.get_mut("content") else { continue };
            for part in parts.iter_mut() {
                part.as_object_mut().expect("part").remove("cache_control");
            }
            let text = match &parts[..] {
                [one] if one.as_object().is_some_and(|o| o.len() == 2) && one["type"] == "text" => one["text"].clone(),
                _ => continue,
            };
            m["content"] = text;
        }
        b
    }

    #[test]
    fn two_requests_on_dashscope_differ_only_at_the_mark_that_moved_and_the_new_tail() {
        let url = "https://dashscope.aliyuncs.com/compatible-mode";
        let p = Provider::parse("qwen", &json!({"url": url})).expect("p");
        let none = Provider::parse("qwen", &json!({"url": url, "cache": "none"})).expect("p");
        let before = conversation();
        let mut after = conversation();
        let ms = after["messages"].as_array_mut().expect("messages");
        ms.push(json!({"role": "assistant", "content": "", "tool_calls": [{"id": "c2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]}));
        ms.push(json!({"role": "tool", "tool_call_id": "c2", "content": "fn b() {}"}));
        let [a, b] = [before.clone(), after.clone()].map(|r| openai_body(r, "qwen-max", &Thinking::Default, &p, None));
        let bytes = |v: &Value| serde_json::to_string(v).expect("json");
        // Every field beside the messages is the same, keys in the same order.
        let beside = |v: &Value| {
            let mut o = v.as_object().expect("o").clone();
            o.insert("messages".into(), Value::Null);
            bytes(&Value::Object(o))
        };
        assert_eq!(beside(&a), beside(&b));
        let (am, bm) = (a["messages"].as_array().expect("a"), b["messages"].as_array().expect("b"));
        // The messages before the first request's last are the same bytes, its system mark among them.
        for i in 0..3 {
            assert_eq!(bytes(&am[i]), bytes(&bm[i]), "message {i}");
        }
        // The first request's last was sent marked, as parts; the next sends it as it is, and marks its own last.
        let mark = json!({"type": "ephemeral"});
        assert_eq!(am[3]["content"], json!([{"type": "text", "text": "fn a() {}", "cache_control": mark}]));
        assert_eq!(bm[3]["content"], "fn a() {}");
        assert_eq!(bm[5]["content"], json!([{"type": "text", "text": "fn b() {}", "cache_control": mark}]));
        // Their marks taken off, each is the request sent with no hint, byte for byte.
        for (marked, plain) in [(a, before), (b, after)] {
            let plain = openai_body(plain, "qwen-max", &Thinking::Default, &none, None);
            assert_eq!(bytes(&unmarked(marked)), bytes(&plain));
        }
    }

    #[test]
    fn a_glm_request_with_no_tools_keeps_its_text_whole_on_dashscope() {
        let p = Provider::parse("qwen", &json!({"url": "https://dashscope.aliyuncs.com/compatible-mode"})).expect("p");
        let side = json!({"model": "x", "messages": [{"role": "system", "content": "Title it."}, {"role": "user", "content": "hi"}]});
        let b = openai_body(side.clone(), "glm-4.5", &Thinking::Default, &p, None);
        assert_eq!(b["messages"], side["messages"], "glm drops a prompt of parts when no tools are there");
        // With tools, or another model, the marks are there.
        assert!(
            openai_body(conversation(), "glm-4.5", &Thinking::Default, &p, None)["messages"][0]["content"].is_array()
        );
        assert!(openai_body(side, "qwen-max", &Thinking::Default, &p, None)["messages"][0]["content"].is_array());
    }

    #[test]
    fn openai_gets_a_cache_key_for_the_session_else_the_chat() {
        let p = Provider::parse("openai", &json!({})).expect("p");
        let mut no_chat = conversation();
        no_chat.as_object_mut().expect("o").remove("metadata");
        // A session of its own (no Arena, no chat): keyed by the session.
        let b = openai_body(no_chat.clone(), "gpt-x", &Thinking::Default, &p, Some("20261201-1"));
        assert_eq!(b["prompt_cache_key"], cache_key("session:20261201-1"));
        assert_eq!(b["messages"][0]["content"], "Be brief.", "no marks in the messages");
        // The session is first where both are known.
        let b = openai_body(conversation(), "gpt-x", &Thinking::Default, &p, Some("20261201-1"));
        assert_eq!(b["prompt_cache_key"], cache_key("session:20261201-1"));
        // Else the chat's tag.
        let b = openai_body(conversation(), "gpt-x", &Thinking::Default, &p, None);
        assert_eq!(b["prompt_cache_key"], cache_key("chat:42"));
        assert_eq!(cache_key("chat:42"), "55995e1856d884372e5ded3b46f2e11bb63d92426cd60d31a760c18c6c765fa0");
        // Neither: no key.
        assert!(openai_body(no_chat.clone(), "gpt-x", &Thinking::Default, &p, None).get("prompt_cache_key").is_none());
        assert!(openai_body(no_chat, "gpt-x", &Thinking::Default, &p, Some("")).get("prompt_cache_key").is_none());
    }

    #[test]
    fn no_hint_leaves_the_body_as_it_was() {
        let p = Provider::parse("deepseek", &json!({})).expect("p");
        let b = openai_body(conversation(), "deepseek-chat", &Thinking::Default, &p, None);
        let mut want = conversation();
        let o = want.as_object_mut().expect("o");
        o.remove("metadata");
        o.insert("model".into(), json!("deepseek-chat"));
        assert_eq!(b, want);
    }

    #[test]
    fn a_conversation_in_anthropics_shape() {
        let body = json!({"messages": [
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "read a.rs"},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.rs\"}"}}]},
            {"role": "tool", "tool_call_id": "c1", "content": "fn a() {}"},
            {"role": "user", "content": "and?"}
        ], "tools": [{"type": "function", "function": {"name": "read_file", "description": "Reads", "parameters": {"type": "object"}}}], "max_tokens": 1000});
        let a = anthropic_body(&body, "model-x", &Thinking::Level("low".into()));
        assert_eq!(a["system"][0]["text"], "Be brief.");
        assert_eq!(a["system"][0]["cache_control"]["type"], "ephemeral");
        let ms = a["messages"].as_array().expect("messages");
        assert_eq!(ms.len(), 3, "the result and the next words are one user turn: {ms:?}");
        assert_eq!(ms[1]["content"][0]["type"], "tool_use");
        assert_eq!(ms[1]["content"][0]["input"]["path"], "a.rs");
        assert_eq!(ms[2]["content"][0]["type"], "tool_result");
        assert_eq!(ms[2]["content"][1]["text"], "and?");
        assert_eq!(a["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(a["thinking"]["budget_tokens"], 2048);
        assert_eq!(a["max_tokens"], 10240);
    }

    /// The indexes of the messages that carry a mark on their last block, and how many marks the request has.
    fn marked(a: &Value) -> (Vec<usize>, usize) {
        let ms = a["messages"].as_array().expect("messages");
        let at = ms
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m["content"].as_array().and_then(|c| c.last()).is_some_and(|b| b.get("cache_control").is_some())
            })
            .map(|(i, _)| i)
            .collect();
        let total = serde_json::to_string(a).expect("json").matches("cache_control").count();
        (at, total)
    }

    #[test]
    fn the_last_message_and_the_user_message_before_it_carry_cache_marks_beside_the_system_block() {
        let call = |id: &str| json!({"role": "assistant", "content": "", "tool_calls": [{"id": id, "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]});
        let body = json!({"messages": [
            {"role": "system", "content": "Be brief."},
            {"role": "user", "content": "task"},
            call("c1"),
            {"role": "tool", "tool_call_id": "c1", "content": "one"},
            call("c2"),
            {"role": "tool", "tool_call_id": "c2", "content": "two"},
            call("c3"),
            {"role": "tool", "tool_call_id": "c3", "content": "three"}
        ], "tools": [{"type": "function", "function": {"name": "read_file", "description": "Reads", "parameters": {"type": "object"}}}]});
        let a = anthropic_body(&body, "m", &Thinking::Default);
        // user(task), assistant, user(one), assistant, user(two), assistant, user(three): the last, and the user before.
        assert_eq!(a["messages"].as_array().expect("messages").len(), 7);
        assert_eq!(marked(&a), (vec![4, 6], 3));
        assert_eq!(a["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(a["messages"][6]["content"][0]["cache_control"], json!({"type": "ephemeral"}));
        assert!(a["tools"][0].get("cache_control").is_none());
        // Only what carries the mark changed: without the marks the body is the one a request had before.
        let mut plain = a.clone();
        for m in plain["messages"].as_array_mut().expect("messages") {
            for b in m["content"].as_array_mut().expect("content") {
                b.as_object_mut().expect("block").remove("cache_control");
            }
        }
        assert_eq!(plain["messages"][6]["content"][0]["content"], "three");
        // A conversation ending on the assistant marks it and the user message before it.
        let mut ends = body.clone();
        ends["messages"].as_array_mut().expect("messages").push(json!({"role": "assistant", "content": "done"}));
        assert_eq!(marked(&anthropic_body(&ends, "m", &Thinking::Default)), (vec![6, 7], 3));
        // One message: marked once, with the system's mark: two.
        let one = json!({"messages": [{"role": "system", "content": "s"}, {"role": "user", "content": "hi"}]});
        assert_eq!(marked(&anthropic_body(&one, "m", &Thinking::Default)), (vec![0], 2));
        // No system: the messages' marks alone. Never more than four.
        let bare = json!({"messages": [{"role": "user", "content": "a"}, {"role": "assistant", "content": "b"}, {"role": "user", "content": "c"}]});
        assert_eq!(marked(&anthropic_body(&bare, "m", &Thinking::Default)), (vec![0, 2], 2));
        assert!(marked(&a).1 <= 4);
        // The OpenAI-kind paths are not touched by this: their own tests above hold their marks.
    }

    #[test]
    fn anthropics_usage_still_reads_cache_reads_beside_the_marks() {
        let mut s = AnthropicStream::default();
        s.read(r#"{"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":900,"cache_creation_input_tokens":40}}}"#)
            .expect("read");
        assert_eq!(s.cached, 900);
    }

    #[test]
    fn a_results_pictures_go_to_anthropic_inside_the_result() {
        let mut asked = crate::Message::assistant("");
        asked.tool_calls = ["a", "b"]
            .map(|id| crate::ToolCall { id: id.into(), name: "read_file".into(), arguments: "{}".into() })
            .to_vec();
        let mut shown = crate::Message::tool("a", "x.png");
        shown.images = vec!["data:image/png;base64,AAAA".into()];
        let messages = vec![crate::Message::user("look"), asked, shown, crate::Message::tool("b", "words")];
        let r = crate::Request { messages, ..Default::default() };
        let b = anthropic_body(&r.to_wire_in_results(), "claude-x", &crate::Thinking::Default);
        let sent = b["messages"].as_array().expect("messages");
        assert_eq!(sent.len(), 3, "no message of its own: {b}");
        assert_eq!(
            sent[2]["content"][0],
            json!({"type": "tool_result", "tool_use_id": "a", "content": [
                {"type": "text", "text": "x.png"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}}
            ]})
        );
        assert_eq!(sent[2]["content"][1]["content"], "words");
    }

    #[test]
    fn a_picture_goes_to_anthropic_as_an_image_block_after_the_words() {
        let body = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "what is this?"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
        ]}]});
        let a = anthropic_body(&body, "model-x", &Thinking::Default);
        let c = &a["messages"][0]["content"];
        assert_eq!(c[0]["text"], "what is this?");
        assert_eq!(
            c[1],
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}, "cache_control": {"type": "ephemeral"}})
        );
    }

    #[test]
    fn anthropics_stream_read() {
        let mut s = AnthropicStream::default();
        for e in [
            r#"{"type":"message_start","message":{"usage":{"input_tokens":10,"cache_read_input_tokens":90}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"grep"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"q\":"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"x\"}"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}"#,
            r#"{"type":"message_stop"}"#,
        ] {
            s.read(e).expect("read");
        }
        assert_eq!((s.input, s.cached, s.output), (100, 90, 7));
        assert_eq!(s.calls()[0].arguments, "{\"q\":\"x\"}");
        assert_eq!(s.finish, Some(crate::Finish::ToolCalls));
        assert!(s.ended);
        assert!(s.read(r#"{"type":"error","error":{"message":"Overloaded"}}"#).is_err());
    }
}
