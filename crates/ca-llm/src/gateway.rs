//! Arena's gateway: its models, and answers streamed with their tool calls.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ca_core::Secret;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::Value;

use crate::pictures::{Learned, Sight};
use crate::providers::{self, AnthropicStream, Kind, Provider};
use crate::sse::SseReader;
use crate::types::{Completion, Finish, Message, Request, Role, Sink, Thinking, ToolCall, Usage};

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error(transparent)]
    Net(#[from] ca_net::NetError),
    #[error(
        "the gateway refused your API key (401): make a new one under Your account → API key and run code-arena login"
    )]
    Key,
    /// A refusal to say as it is: Arena's safeguards, a key's limit, an admin's stop.
    #[error("{0}")]
    Refused(String),
    #[error("{url} has no OpenAI API (404): give the gateway with code-arena login --gateway URL")]
    NoApi { url: String },
    #[error("the gateway answered {status}: {message}")]
    Status { status: u16, message: String },
    #[error("the window refused the request: {message}")]
    ContextOverflow { message: String, overflow: crate::overflow::Overflow },
    #[error("the answer stalled: nothing came for {0} s")]
    Stalled(u64),
    #[error("{0}")]
    Parse(String),
    /// A key past its limit (429), and how long to wait before asking again.
    #[error("{message}")]
    TooMany { message: String, again: Duration },
    /// The gateway stayed away, limited or overloaded past its tries and waits, or its line stayed full: a failure
    /// that time may cure, said as it is.
    #[error("{0}")]
    Away(String),
    /// A limit in money is reached: nothing more is asked under it.
    #[error("{0}")]
    Cost(String),
    /// The model has no price, and there is a limit in money it could not be held to.
    #[error(
        "{0} has no price in models.prices, so it is not asked while there is a cost limit: give its input and output price there"
    )]
    Unpriced(String),
}

impl LlmError {
    /// Whether it is the pictures of the request that were refused, for a request that held some: the model or its
    /// server takes none, or these are too many or too large. Asked again as it is, it would be refused again.
    pub fn refuses_pictures(&self) -> bool {
        match self {
            LlmError::Refused(m) => crate::pictures::refused(m),
            LlmError::Status { status: 413, .. } => true,
            // A server away or overloaded passes with time, whatever its page of HTML holds (`<img`, `image/…`): there
            // only the plain words count, which a gateway may hand on under a status of its own.
            LlmError::Status { status: 408 | 502..=504 | 529, .. } => self.takes_no_pictures(),
            LlmError::Status { message, .. } => crate::pictures::refused(message),
            _ => false,
        }
    }

    /// Whether the refusal says that the model or its server takes no picture at all, for a request that held some: not
    /// one picture too large or broken, nor too many, and in doubt no.
    pub fn takes_no_pictures(&self) -> bool {
        match self {
            LlmError::Status { status: 413, .. } => false,
            LlmError::Refused(m) | LlmError::Status { message: m, .. } => crate::pictures::takes_none(m),
            _ => false,
        }
    }

    /// Whether the refusal is of the pictures of tools' results alone, as the gateway says it that knows what the
    /// request held: a chat template that takes no message between a tool's result and the model's answer.
    pub fn refuses_tool_pictures(&self) -> bool {
        match self {
            LlmError::Refused(m) | LlmError::Status { message: m, .. } => {
                m.starts_with(crate::pictures::RESULTS_REFUSED)
            }
            _ => false,
        }
    }

    /// Whether waiting longer may cure it: the gateway away, limited or overloaded past its tries and waits, its
    /// line full, an answer that stalled, a connection that failed or timed out, a server's error (an `error` the
    /// stream sent among them). Not a key or a request refused (401, 400, 403, 404), a certificate or a name at a
    /// server that never answered (a refusal after the tries), the window, the safeguards: those come again.
    pub fn passes_with_time(&self) -> bool {
        match self {
            // A spent quota or plan (OpenAI's 429 "insufficient_quota") is the person's to change.
            LlmError::Away(m) => {
                let m = m.to_ascii_lowercase();
                !(m.contains("insufficient_quota") || m.contains("billing"))
            }
            LlmError::Stalled(_) | LlmError::TooMany { .. } => true,
            LlmError::Net(e) => matches!(e, ca_net::NetError::Timeout { .. } | ca_net::NetError::Connect { .. }),
            LlmError::Status { status, .. } => matches!(status, 408 | 429 | 500..=599),
            _ => false,
        }
    }
}

/// A model as the gateway describes it (`/v1/model/info`, when it shares it).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ModelInfo {
    pub id: String,
    /// Its window, in tokens.
    pub context: Option<u64>,
    /// Its longest answer, in tokens.
    pub max_output: Option<u64>,
    pub tools: bool,
    pub thinking: bool,
    pub vision: bool,
    /// Nothing says whether it sees pictures (`vision` is false then).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub vision_unsaid: bool,
    /// The levels of thinking it offers beside "default" (see [`crate::thinking`]); none: not said (a list kept by an
    /// older version), and an empty list: no level reaches it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_levels: Option<Vec<crate::thinking::Level>>,
    /// The level "default" sends, when it sends one (Arena's default level); none: the model's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_thinking: Option<String>,
}

/// What is sent in place of a thinking level a model refused, by the model and that level ("" for none sent).
type Efforts = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(String, String), Value>>>;

/// The thinking level a request's body names for the model's template.
fn effort_of(body: &Value) -> Option<&str> {
    body.pointer("/chat_template_kwargs/reasoning_effort").and_then(Value::as_str)
}

/// The thinking switches of a body made these: its other template switches stay.
fn put_switches(body: &mut Value, switches: &Value) {
    let mut all = body.get("chat_template_kwargs").and_then(Value::as_object).cloned().unwrap_or_default();
    all.remove("reasoning_effort");
    all.remove("enable_thinking");
    all.extend(switches.as_object().cloned().unwrap_or_default());
    if let Some(o) = body.as_object_mut() {
        if all.is_empty() {
            o.remove("chat_template_kwargs");
        } else {
            o.insert("chat_template_kwargs".into(), Value::Object(all));
        }
    }
}

#[derive(Clone)]
pub struct Gateway {
    base: String,
    key: Secret,
    /// Arena's gateway is there (none in the standalone edition: only providers).
    primary: bool,
    /// Providers beside it, each with its key: their models are `name:model`.
    providers: Vec<(Provider, Secret)>,
    http: reqwest::Client,
    /// Tries for a gateway that is briefly away or overloaded, before anything was shown.
    pub retries: u32,
    /// The first wait before a try again; each next one is twice the one before (at most `RETRY_CAP`).
    pub retry_delay: Duration,
    /// How long a gateway that is away, limited or overloaded (a connection refused, 408, 429, 500, 502-504, 529) is
    /// waited for, past the tries; zero:
    /// the tries alone, about a minute.
    pub outage_wait: Duration,
    /// The steps asked by this gateway go to a model that is only a preference, with someone to go on without it (a
    /// helper's route): each is [`Request::brief`], and the last model it may be asked of is not waited for either.
    pub brief: bool,
    /// What `outage_wait` is for a run nobody watches (see [`Gateway::unattended`]).
    pub unattended_wait: Duration,
    /// [`Gateway::unattended`] was called.
    nobody_watches: bool,
    /// The thinking switches sent to a model whose template refused a level (a 500 "Unexpected reasoning effort"), by
    /// that level: the refused one is not sent again, by this gateway or its copies (a sub-agent's).
    efforts: Efforts,
    /// A test's waits, noted in place of waited.
    #[cfg(test)]
    slept: Option<std::sync::Arc<std::sync::Mutex<Vec<Duration>>>>,
    /// How long an answer may stay quiet (no first byte, or none between bytes) before it counts as stalled.
    pub stall: Duration,
    /// Where each completed request's counts are appended, a JSON line each (`CODE_ARENA_USAGE_LOG`): never its
    /// words, never a key.
    pub usage_log: Option<PathBuf>,
    /// The session its requests are for: what a provider's prompt cache is keyed by (OpenAI's `prompt_cache_key`,
    /// hashed). Never sent to Arena.
    pub session: Option<String>,
    /// The agent its requests are for when it is not the session's own: its sort, its process's mark and a number
    /// (`sub-3fa9c1-2`, `explore-3fa9c1-3`). Only the usage log reads it. Never a name the person gave.
    pub agent: Option<String>,
    /// The job the requests are for (a headless run's `id`): sent to Arena's gateway as `X-Arena-Job`, with the source,
    /// the session and the agent's sort, so that its request log says whose a request was. Never sent to a provider.
    pub job: Option<String>,
    /// The ids of the company's memory this session's prompt carries, sent to Arena's gateway only as
    /// `X-Arena-Memory: id,id` so its request log shows the sources (see [`memory_header`]). Never to a provider.
    pub memory_ids: Vec<String>,
    /// Which model answers a kind of request, how much it thinks, and what is asked when it fails (see [`crate::route`]).
    pub router: crate::route::Router,
    /// Whether each model sees pictures, as the list last taken said it; one it says nothing of is not in it. None: no
    /// list was taken yet. Shared by every clone.
    sight: std::sync::Arc<std::sync::RwLock<Option<std::collections::HashMap<String, bool>>>>,
    /// Which models' servers took pictures or refused them in this process.
    learned: Learned,
    /// What Arena's chat config says of thinking (its presets and default level), when it said it.
    arena_thinking: Option<std::sync::Arc<crate::thinking::Arena>>,
    /// What is known of each model's window and of those that lately did not answer, shared by every clone.
    known: crate::known::Known,
    /// What this gateway's requests used, added up as each is answered: set for work whose tokens someone counts (a
    /// review), shared by every clone made after.
    pub tally: Option<std::sync::Arc<std::sync::Mutex<crate::types::Tally>>>,
    /// What its requests cost and may cost, shared by every clone: a session's sub-agents and side requests count too.
    pub meter: crate::money::Meter,
    /// Arena's models held, and why (a Farzan project still to be chosen): shared by every clone, a sub-agent's too.
    held: std::sync::Arc<std::sync::RwLock<Option<String>>>,
    /// A temperature and a seed asked of every model (benchmark mode); none by default, and then no request changes.
    pub sampling: Option<crate::sampling::Sampling>,
    /// The servers (scheme, host and port) that answered a request of this process, shared by every clone: a name
    /// that does not resolve or a certificate not trusted there is an outage, waited for; elsewhere a wrong address
    /// or a missing --ca, which waiting does not cure.
    reached: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    /// When each server was last asked to be ready ([`Gateway::warm`]), shared by every clone.
    warmed: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>>,
    /// Where `reached` is kept between processes (see [`Gateway::remember_reached`]).
    reached_file: Option<std::sync::Arc<std::path::PathBuf>>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gateway").field("base", &self.base).finish_non_exhaustive()
    }
}

impl Gateway {
    /// `base` without `/v1`.
    pub fn new(base: &str, key: Secret, ca: Option<&Path>) -> Result<Self, LlmError> {
        Ok(Self::with_client(base, key, ca_net::client(ca)?))
    }

    /// One that asks through a client made by who calls (`ca_net::way`). `base` without `/v1`.
    pub fn with_client(base: &str, key: Secret, http: reqwest::Client) -> Self {
        Self {
            base: base.trim_end_matches('/').trim_end_matches("/v1").to_string(),
            key,
            primary: true,
            providers: vec![],
            http,
            retries: RETRIES,
            retry_delay: Duration::from_secs(2),
            outage_wait: Duration::ZERO,
            brief: false,
            unattended_wait: Duration::ZERO,
            nobody_watches: false,
            efforts: Efforts::default(),
            #[cfg(test)]
            slept: None,
            stall: Duration::from_secs(15 * 60),
            usage_log: None,
            session: None,
            agent: None,
            job: None,
            memory_ids: Vec::new(),
            router: Default::default(),
            sight: Default::default(),
            learned: Default::default(),
            arena_thinking: None,
            known: Default::default(),
            tally: None,
            meter: Default::default(),
            held: Default::default(),
            sampling: None,
            reached: Default::default(),
            warmed: Default::default(),
            reached_file: None,
        }
    }

    /// The servers that answered are kept in `file` and known from it at the next start, so that after a reboot a
    /// name that does not resolve yet, or a captive portal's certificate, at a server that answered before is waited
    /// for as an outage. Only scheme, host and port are written. What is learned of the models' sight is shared with
    /// this process's other gateways of the same file, and never written.
    pub fn remember_reached(&mut self, file: std::path::PathBuf) {
        self.learned = Learned::kept_beside(&file);
        if let (Ok(text), Ok(mut r)) = (std::fs::read_to_string(&file), self.reached.lock()) {
            r.extend(text.lines().filter(|l| !l.is_empty()).map(str::to_string));
        }
        self.reached_file = Some(std::sync::Arc::new(file));
    }

    /// `url`'s server answered; written down the first time.
    fn note_reached(&self, url: &str) {
        let Ok(mut r) = self.reached.lock() else { return };
        if !r.insert(origin(url)) {
            return;
        }
        let Some(file) = &self.reached_file else { return };
        // With what another process wrote meanwhile. One that writes at the same moment may lose a line, which the
        // next answer of that server after a start writes again.
        if let Ok(text) = std::fs::read_to_string(file.as_path()) {
            r.extend(text.lines().filter(|l| !l.is_empty()).map(str::to_string));
        }
        let text: String = r.iter().map(|o| format!("{o}\n")).collect();
        let _ = ca_core::durable::write_private(file, text.as_bytes());
    }

    /// How long the server may send nothing before a request is given up.
    pub fn set_stall(&mut self, stall: Duration) {
        self.stall = stall;
    }

    /// What Arena's chat config says of thinking: its presets are the levels its models that think offer, and its
    /// default level is what "default" sends them (as Arena's web chat does).
    pub fn set_arena_thinking(&mut self, said: Option<crate::thinking::Arena>) {
        self.arena_thinking = said.map(std::sync::Arc::new);
    }

    /// The models with the levels each offers: Arena's that think take Arena's presets (else the levels Code Arena
    /// has always offered), a provider's keep those its listing found. The list is the session's from here on: what
    /// it says of which models see pictures is kept (see [`Gateway::sees_pictures`]).
    pub fn with_levels(&self, mut models: Vec<ModelInfo>) -> Vec<ModelInfo> {
        if let Ok(mut sight) = self.sight.write() {
            *sight = Some(models.iter().filter(|m| !m.vision_unsaid).map(|m| (m.id.clone(), m.vision)).collect());
        }
        let mut servers: std::collections::HashMap<String, Vec<ModelInfo>> = Default::default();
        for m in &models {
            servers.entry(self.server_of(&m.id).0).or_default().push(m.clone());
        }
        for (server, theirs) in servers {
            self.learned.list(server, theirs);
        }
        self.known.list(&models);
        for m in &mut models {
            if self.route(&m.id).is_none() {
                self.arena_levels(m);
            }
        }
        models
    }

    /// Whether a model is sent pictures. This is the one place that decides it, for the turn and for every face: yes,
    /// unless its server refused them for it in this process. Its list's "no" is a hint ([`Sight::ListedNot`]).
    pub fn sees_pictures(&self, model: &str) -> Sight {
        match self.took_pictures(model) {
            Some(true) => return Sight::Sees,
            Some(false) => return Sight::Refused,
            None => {}
        }
        match self.sight.read().ok().and_then(|s| s.as_ref()?.get(model).copied()) {
            Some(true) => Sight::Sees,
            Some(false) => Sight::ListedNot,
            None => Sight::Unsaid,
        }
    }

    /// What came of the pictures a model was last sent in this process: taken, or refused; none: it was sent none yet.
    pub fn took_pictures(&self, model: &str) -> Option<bool> {
        self.learned.took(&self.server_of(model))
    }

    /// Whether the pictures of tools' results are sent to a model: yes, unless its server refused them there in this
    /// process while it takes a person's (a chat template that wants the roles to alternate).
    pub fn takes_tool_pictures(&self, model: &str) -> bool {
        !self.learned.results_refused(&self.server_of(model))
    }

    /// What was learned of a model's sight is let go, and found out with the next picture: the person chose the model
    /// again, which is their way to say that its server is another now (a projector added).
    pub fn ask_pictures_anew(&self, model: &str) {
        self.learned.unlearn(&self.server_of(model));
    }

    /// The server a model is asked of, and its name there.
    fn server_of(&self, model: &str) -> crate::pictures::Of {
        match self.route(model) {
            Some((p, _, name)) => (p.url.clone(), name.to_string()),
            None => (self.base.clone(), model.to_string()),
        }
    }

    /// A model's window and its longest answer, in tokens, as the list last taken says them, the window less where an
    /// engine said since that it holds less; none: nothing says the window.
    pub fn window_of(&self, model: &str) -> Option<(u64, Option<u64>)> {
        self.known.window_of(model)
    }

    /// The window an engine said it holds as it refused a request, kept for who sizes what `model` reads next.
    fn learn_window(&self, model: &str, e: &LlmError) {
        if let LlmError::ContextOverflow { overflow, .. } = e
            && !overflow.shared_cache
            && let Some(n) = overflow.context
        {
            self.known.holds(model, n);
        }
    }

    /// Whether a model that is only a preference did not answer lately, so that the next one is asked at once.
    pub fn resting(&self, model: &str) -> bool {
        self.known.resting(model)
    }

    /// A model that is only a preference did not answer: it is left out for a while.
    pub fn rest(&self, model: &str) {
        self.known.rest(model)
    }

    /// Whether a model is one of the person's own providers', not Arena's.
    pub fn is_providers(&self, model: &str) -> bool {
        self.route(model).is_some()
    }

    fn arena_levels(&self, m: &mut ModelInfo) {
        if !m.thinking {
            m.thinking_levels = Some(Vec::new());
            m.default_thinking = None;
            return;
        }
        match &self.arena_thinking {
            Some(a) => {
                m.thinking_levels = Some(a.presets.clone());
                m.default_thinking = a.default_level().map(str::to_string);
            }
            None => {
                let fallback = crate::thinking::ARENA_FALLBACK.iter().map(|l| crate::thinking::Level::new(l));
                m.thinking_levels = Some(fallback.collect());
                m.default_thinking = None;
            }
        }
    }

    /// The template's switches "default" sends to a model on Arena's gateway: Arena's default level, when it says one.
    fn arena_default(&self) -> Option<Value> {
        let level = self.arena_thinking.as_ref()?.default_level()?;
        Some(match level {
            "off" | "none" => serde_json::json!({"enable_thinking": false}),
            l => serde_json::json!({"reasoning_effort": l}),
        })
    }

    /// This gateway serves a run that goes on until the work is done, a chat's too: an outage, a limit (429) or an
    /// overload is waited through for `unattended_wait`. It says nothing of who can answer ([`Gateway::unattended`]).
    pub fn goes_on(&mut self) {
        self.outage_wait = self.unattended_wait;
    }

    /// This gateway serves a run nobody can answer a question in: what would ask is refused.
    pub fn no_one_answers(&mut self) {
        self.nobody_watches = true;
    }

    /// This gateway serves a run nobody watches from here on: it goes on ([`Gateway::goes_on`]) and nobody answers
    /// ([`Gateway::no_one_answers`]).
    pub fn unattended(&mut self) {
        self.goes_on();
        self.no_one_answers();
    }

    /// Whether [`Gateway::unattended`] or [`Gateway::no_one_answers`] was called: the run has nobody to answer a
    /// question.
    pub fn is_unattended(&self) -> bool {
        self.nobody_watches
    }

    /// The wait before a try again; the future dropped (Stop, Ctrl+C) ends it where it is.
    async fn pause(&self, wait: Duration) {
        #[cfg(test)]
        if let Some(slept) = &self.slept {
            if let Ok(mut s) = slept.lock() {
                s.push(wait);
            }
            return;
        }
        tokio::time::sleep(wait).await;
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// The standalone edition's: no Arena, only the person's providers.
    pub fn standalone(providers: Vec<(Provider, Secret)>, ca: Option<&Path>) -> Result<Self, LlmError> {
        let mut g = Self::new("", Secret::default(), ca)?;
        g.primary = false;
        g.providers = providers;
        Ok(g)
    }

    /// Providers beside Arena's gateway (none: Arena's admins turned them off, or there are none).
    pub fn set_providers(&mut self, providers: Vec<(Provider, Secret)>) {
        self.providers = providers;
    }

    pub fn providers(&self) -> impl Iterator<Item = &Provider> {
        self.providers.iter().map(|(p, _)| p)
    }

    /// Arena's models held, with why (none: asked as ever): every clone of this gateway, a sub-agent's too, is.
    pub fn hold(&self, why: Option<String>) {
        if let Ok(mut h) = self.held.write() {
            *h = why;
        }
    }

    /// Why a request for this model is not sent: Arena's models are held and it is one of them.
    pub fn held_for(&self, model: &str) -> Option<String> {
        if !self.primary || self.route(model).is_some() {
            return None;
        }
        self.held.read().ok().and_then(|h| h.clone())
    }

    /// Whether Arena's gateway is there.
    pub fn has_arena(&self) -> bool {
        self.primary
    }

    /// The provider a model named `name:model` is asked of, and its own name for the model.
    fn route<'a>(&'a self, model: &'a str) -> Option<(&'a Provider, &'a Secret, &'a str)> {
        let (name, rest) = model.split_once(':')?;
        self.providers.iter().find(|(p, _)| p.name == name).map(|(p, k)| (p, k, rest))
    }

    /// Whether `Thinking::Off` is sent as a switch Arena's gateway takes: the model is not a provider's. A provider of
    /// OpenAI's kind is not sent the switch (`openai_body`) and its model may think all the same, so a caller makes a
    /// cap smaller only where this holds.
    pub fn thinking_off_works(&self, model: &str) -> bool {
        self.primary && self.route(model).is_none()
    }

    /// A provider's models, as its API lists them (or as its settings name them).
    async fn provider_models(&self, p: &Provider, key: &Secret) -> Result<Vec<ModelInfo>, LlmError> {
        // The levels its list reports for a model (Anthropic's), by its id.
        let mut reported: std::collections::HashMap<String, Vec<crate::thinking::Level>> = Default::default();
        // The window its list says a model is served with (vLLM's `max_model_len`, `context_length` elsewhere).
        let mut windows: std::collections::HashMap<String, u64> = Default::default();
        // The longest answer Anthropic's list says (`max_tokens`).
        let mut answers: std::collections::HashMap<String, u64> = Default::default();
        // Whether its list says a model sees pictures.
        let mut sight: std::collections::HashMap<String, bool> = Default::default();
        let ids: Vec<String> = if !p.models.is_empty() {
            p.models.clone()
        } else {
            let mut r = self.http.get(format!("{}/v1/models", p.url)).timeout(Duration::from_secs(20));
            r = match p.kind {
                Kind::Anthropic => r.header("x-api-key", key.expose()).header("anthropic-version", ANTHROPIC_VERSION),
                Kind::OpenAi => r.bearer_auth(key.expose()),
            };
            let res = r.send().await.map_err(|e| LlmError::Net(ca_net::explain(&e)))?;
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            if !status.is_success() {
                return Err(provider_failure(p, failure(status, &text, &format!("{}/v1/models", p.url))));
            }
            let v: Value = serde_json::from_str(&text).map_err(|e| LlmError::Parse(format!("{}: {e}", p.name)))?;
            let data = v["data"].as_array().into_iter().flatten();
            data.filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                if let Some(w) = listed_window(m) {
                    windows.insert(id.clone(), w);
                }
                if let Some(s) = crate::pictures::listed_sight(m) {
                    sight.insert(id.clone(), s);
                }
                if p.kind == Kind::Anthropic
                    && let Some(o) = m.get("max_tokens").and_then(Value::as_u64).filter(|o| *o > 0)
                {
                    answers.insert(id.clone(), o);
                }
                if p.kind == Kind::Anthropic
                    && let Some(l) = crate::thinking::anthropic_reported(&id, m)
                {
                    reported.insert(id.clone(), l);
                }
                Some(id)
            })
            .collect()
        };
        Ok(ids
            .into_iter()
            .map(|id| {
                // The window the person gave for the provider, else the one the model is known to have (not for
                // a local engine, whose window is whatever it was started with).
                let known = if p.context.is_some() || local_engine(p) { None } else { crate::limits::known(&id) };
                let levels = match p.kind {
                    Kind::Anthropic => {
                        reported.get(&id).cloned().unwrap_or_else(|| crate::thinking::anthropic_levels(&id))
                    }
                    Kind::OpenAi => p.thinking.levels(),
                };
                let sees = sight.get(&id).copied();
                ModelInfo {
                    vision: sees == Some(true),
                    vision_unsaid: sees.is_none(),
                    context: p.context.or(windows.get(&id).copied()).or(known.map(|l| l.context)),
                    id: format!("{}:{id}", p.name),
                    max_output: answers.get(&id).copied().or(known.and_then(|l| l.max_output)),
                    tools: true,
                    thinking: true,
                    thinking_levels: Some(levels),
                    ..Default::default()
                }
            })
            .collect())
    }

    async fn get(&self, path: &str, timeout: Duration) -> Result<Value, LlmError> {
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(self.key.expose())
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| LlmError::Net(ca_net::explain(&e)))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| LlmError::Net(ca_net::explain(&e)))?;
        if !status.is_success() {
            return Err(failure(status, &text, &format!("{}{path}", self.base)));
        }
        serde_json::from_str(&text).map_err(|e| LlmError::Parse(format!("{}{path}: {e}", self.base)))
    }

    /// Has a connection to the server of `model` open, for a person who is about to ask: a small request whose answer
    /// nobody reads, so that the question itself does not wait for the server's name, its certificate and its keys. The
    /// server is asked once in [`WARM_FOR`] at most, whoever asks; nothing is said when it does not answer, as the
    /// question will say it. No model is asked, and held models' server neither.
    pub async fn warm(&self, model: &str) {
        let model = self.router.get("quick").and_then(|r| r.model.as_deref()).unwrap_or(model);
        if self.held_for(model).is_some() {
            return;
        }
        let r = match self.route(model) {
            Some((p, key, _)) => {
                let r = self.http.get(format!("{}/v1/models", p.url));
                match p.kind {
                    Kind::Anthropic => {
                        r.header("x-api-key", key.expose()).header("anthropic-version", ANTHROPIC_VERSION)
                    }
                    Kind::OpenAi => r.bearer_auth(key.expose()),
                }
            }
            None if self.primary => self.http.get(format!("{}/v1/models", self.base)).bearer_auth(self.key.expose()),
            None => return,
        };
        let Ok(r) = r.timeout(Duration::from_secs(3)).build() else { return };
        {
            let Ok(mut warmed) = self.warmed.lock() else { return };
            let server = origin(r.url().as_str());
            if warmed.get(&server).is_some_and(|at| at.elapsed() < WARM_FOR) {
                return;
            }
            warmed.insert(server, std::time::Instant::now());
        }
        // Read to its end: only then is the connection free for the next request.
        if let Ok(res) = self.http.execute(r).await {
            let _ = res.bytes().await;
        }
    }

    /// The models the key may use (`/v1/models`), with their windows where `/v1/model/info` says them. Models that
    /// are not for chat (embeddings, speech) are left out.
    /// Arena and each provider are asked at once, so a slow one costs its own wait only; the list keeps Arena's
    /// first, then the providers' in their order.
    ///
    /// Asked of a gateway whose list was taken already ([`Gateway::with_levels`]), the person wants it read anew (a
    /// server started again, a provider added): what was learned of the models' sight is forgotten, and found out anew.
    pub async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        if self.sight.read().is_ok_and(|s| s.is_some()) {
            self.learned.forget(&self.base);
            self.providers.iter().for_each(|(p, _)| self.learned.forget(&p.url));
        }
        let providers = futures_util::future::join_all(self.providers.iter().map(|(p, k)| self.provider_models(p, k)));
        let arena = async { if self.primary { Some(self.arena_models().await) } else { None } };
        let (answers, mine) = futures_util::future::join(providers, arena).await;
        let mut theirs = Vec::new();
        let mut first_err = None;
        for a in answers {
            match a {
                Ok(m) => theirs.extend(m),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        let Some(mine) = mine else {
            return match (theirs.is_empty(), first_err) {
                (true, Some(e)) => Err(e),
                _ => Ok(theirs),
            };
        };
        let mut mine = mine?;
        mine.extend(theirs);
        Ok(mine)
    }

    async fn arena_models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        // Both asked at once: the windows cost no round trip of their own before the first request.
        let (list, info) = futures_util::future::join(
            self.get("/v1/models", Duration::from_secs(30)),
            self.get("/v1/model/info", Duration::from_secs(15)),
        )
        .await;
        let list = list?;
        let Some(data) = list.get("data").and_then(Value::as_array) else {
            return Err(LlmError::Parse(format!(
                "{}/v1/models did not answer with a model list: is this the gateway?",
                self.base
            )));
        };
        let mut ids: Vec<String> = data.iter().filter_map(|m| m.get("id")?.as_str().map(str::to_string)).collect();
        ids.dedup();
        // Not every gateway shares it: the window then comes from the settings, or a default.
        let info = info.ok();
        let rows: Vec<&Value> =
            info.as_ref().and_then(|i| i.get("data")?.as_array()).map(|a| a.iter().collect()).unwrap_or_default();
        Ok(ids
            .into_iter()
            .filter_map(|id| {
                let mi = rows
                    .iter()
                    .find(|r| r.get("model_name").and_then(Value::as_str) == Some(id.as_str()))
                    .and_then(|r| r.get("model_info"));
                let Some(mi) = mi else {
                    return Some(ModelInfo {
                        id,
                        tools: true,
                        thinking: true,
                        vision_unsaid: true,
                        ..Default::default()
                    });
                };
                if mi.get("mode").and_then(Value::as_str).is_some_and(|m| m != "chat") {
                    return None;
                }
                let flag = |k: &str, d: bool| mi.get(k).and_then(Value::as_bool).unwrap_or(d);
                Some(ModelInfo {
                    context: mi.get("max_input_tokens").and_then(Value::as_u64),
                    max_output: mi.get("max_output_tokens").and_then(Value::as_u64),
                    tools: flag("supports_function_calling", true),
                    thinking: flag("supports_reasoning", true),
                    vision: flag("supports_vision", false),
                    vision_unsaid: !mi.get("supports_vision").is_some_and(Value::is_boolean),
                    id,
                    ..Default::default()
                })
            })
            .map(|mut m| {
                self.arena_levels(&mut m);
                m
            })
            .collect())
    }

    /// One answer, streamed into `sink`; tool calls put together from their pieces. A gateway briefly away or
    /// overloaded (408, 429, 5xx, a refused connection) is tried again while nothing has been shown, after what
    /// `Retry-After` says or a wait that doubles (`RETRIES` tries, at most a minute each); a refusal that will not
    /// pass (400, 401, 403, 404, the window's) is not. A gateway that is away (a refused connection, 502, 503, 504)
    /// is tried past the tries until `outage_wait` is up.
    ///
    /// Where such a failure is one another model may not share (the model is not there, its server is away past the
    /// tries, it stalled) and nothing of an answer was shown or kept ([`Sink::keeps`]), the request's fallback models
    /// are asked in turn. A refusal that is the person's or the request's (a bad key, a
    /// limit, a safeguard) would come again, and is not.
    /// A window too small for it is passed on only from a model that is not the request's own, which is then asked.
    /// Where the request's own model had failed already, its failure is the answer, not the other's window: the
    /// caller is not to cut a conversation down for a model it was not built for.
    ///
    /// A preference ([`Request::brief`]) is passed over whatever its failure, after one more try at most.
    ///
    /// The router (`self.router`) is not applied here: whoever builds a request resolves it (`Router::resolve`).
    pub async fn complete(&self, request: &Request, sink: &mut dyn Sink) -> Result<Completion, LlmError> {
        if request.fallback.is_empty() && request.routed_from.is_none() {
            return self.complete_one(request, sink).await.map_err(|f| {
                self.learn_window(&request.model, &f.error);
                f.error
            });
        }
        let own = request.routed_from.as_ref().unwrap_or(&request.model);
        let brief = self.asks_briefly(request);
        let mut chain = vec![request.model.clone()];
        chain.extend(request.fallback.iter().cloned());
        self.keep_priced(&mut chain, own, sink)?;
        let mut asked = request.clone();
        let mut at = 0;
        // A preference that lately did not answer is not asked again yet.
        while brief && at + 1 < chain.len() && self.resting(&chain[at]) {
            at += 1;
        }
        let mut own_failed = None;
        // The fallback model asked again without the pictures it refused.
        let mut named_only = None;
        loop {
            let model = chain[at].clone();
            asked.model.clone_from(&model);
            asked.brief = brief && at + 1 < chain.len();
            // No budget field goes to a provider: its model's thinking is switched off instead.
            if request.zero_thinking_budget {
                asked.zero_thinking_budget = self.thinking_off_works(&model);
                asked.thinking = if asked.zero_thinking_budget { request.thinking.clone() } else { Thinking::Off };
            }
            let mut watched = Shown { sink: &mut *sink, any: false };
            let mut failed = match self.complete_one(&asked, &mut watched).await {
                Ok(c) => return Ok(c),
                // No other model may be asked past a limit in money.
                Err(f) if matches!(f.error, LlmError::Cost(_)) => return Err(f.error),
                Err(f) => f,
            };
            self.learn_window(&model, &failed.error);
            let shown = watched.any && sink.keeps();
            let other = model != *own;
            let refuses = failed.error.takes_no_pictures();
            // The request's own model failed before this one, and there is no other to look at the pictures: it is asked
            // again with their names. A route's model leaves them to the session's own, which its caller asks.
            if refuses && other && at > 0 && request.routed_from.is_none() && !asked.brief && named_only != Some(at) {
                named_only = Some(at);
                sink.notice(&format!("{model} refused the pictures ({}): asking again without them.", failed.error));
                continue;
            }
            let next = if let LlmError::ContextOverflow { overflow, .. } = &mut failed.error {
                overflow.other_model = other;
                // The shared cache full is a wait, not a window: the caller asks again.
                let on = other && (!overflow.shared_cache || asked.brief);
                if on && at + 1 == chain.len() && !chain.contains(own) {
                    chain.push(own.clone());
                }
                on && at + 1 < chain.len()
            } else {
                // One that takes no pictures did answer.
                if asked.brief && !refuses {
                    self.rest(&model);
                }
                at + 1 < chain.len()
                    && match failed.another {
                        _ if asked.brief => true,
                        Another::Yes => true,
                        Another::No => false,
                        Another::IfNotListed => self.lists(&model).await == Some(false),
                    }
            };
            if shown || !next {
                if let LlmError::ContextOverflow { overflow, .. } = &failed.error
                    && overflow.other_model
                    && !overflow.shared_cache
                    && let Some(first) = own_failed
                {
                    sink.notice(&format!("{model} cannot take the request either ({}).", failed.error));
                    return Err(first);
                }
                return Err(failed.error);
            }
            at += 1;
            sink.notice(&format!("{model} failed ({}): asking {} instead.", failed.error, chain[at]));
            if !other {
                own_failed = Some(failed.error);
            }
        }
    }

    /// Under a limit in money, the models with no price are taken out of those a request may be asked of (said once
    /// each): the request's own is asked where none is left, and with no price for it either, none is.
    fn keep_priced(&self, chain: &mut Vec<String>, own: &str, sink: &mut dyn Sink) -> Result<(), LlmError> {
        if !self.meter.limited() {
            return Ok(());
        }
        let first = chain[0].clone();
        chain.retain(|m| {
            let priced = self.meter.has_price(m);
            if !priced && let Some(said) = self.meter.passed_over(m) {
                // A request on the side shows nothing: it is said once its turn is kept.
                if sink.keeps() { sink.notice(&said) } else { self.meter.say_later(said) }
            }
            priced
        });
        if chain.is_empty() {
            if !self.meter.has_price(own) {
                return Err(LlmError::Unpriced(first));
            }
            chain.push(own.to_string());
        }
        Ok(())
    }

    /// Whether a request's model is only a preference: one that does not answer is not waited for. What is asked on the
    /// side (a summary) has its own way on.
    fn asks_briefly(&self, request: &Request) -> bool {
        request.brief || self.brief && matches!(request.what, Some("turn" | "wrapup"))
    }

    /// Whether the model is among those its server lists; `None` when the list cannot be had.
    async fn lists(&self, model: &str) -> Option<bool> {
        let list = match self.route(model) {
            Some((p, key, _)) => self.provider_models(p, key).await,
            None if self.primary => self.arena_models().await,
            None => return Some(false),
        };
        Some(list.ok()?.iter().any(|m| m.id == model))
    }

    /// One request to one model, with its tries (see [`Gateway::complete`]).
    async fn complete_one(&self, request: &Request, sink: &mut dyn Sink) -> Result<Completion, Failed> {
        if let Some(why) = self.held_for(&request.model) {
            return Err(Failed { error: LlmError::Refused(why), another: Another::No });
        }
        let named;
        let mut request = request;
        // What was learned of it before this request: refused all the same without them, the pictures were not why.
        let sees = self.sees_pictures(&request.model);
        let (none_taken, no_results) = (sees == Sight::Refused, !self.takes_tool_pictures(&request.model));
        if request.messages.iter().any(|m| !m.images.is_empty()) {
            if none_taken || no_results {
                // Its server takes none, or none of a tool's: what is still in the conversation is not sent to be
                // refused again (the turn names them itself; this is for every other request).
                let mut r = request.clone();
                match none_taken {
                    true => crate::pictures::leave_out(&mut r.messages),
                    false => crate::pictures::leave_out_results(&mut r.messages),
                };
                named = r;
                request = &named;
            }
            // Kept for a request that shows what it is told.
            if sees == Sight::ListedNot
                && request.messages.iter().any(|m| !m.images.is_empty())
                && sink.keeps()
                && self.learned.tell(self.server_of(&request.model))
            {
                sink.notice(&crate::pictures::doubted(&request.model));
            }
        }
        let (url, auth, mut body) = match self.route(&request.model) {
            Some((p, key, model)) => match p.kind {
                Kind::OpenAi => (
                    format!("{}/v1/chat/completions", p.url),
                    Auth::Bearer(key.clone(), p.headers()),
                    providers::openai_body(request.to_wire(), model, &request.thinking, p, self.session.as_deref()),
                ),
                Kind::Anthropic => (
                    format!("{}/v1/messages", p.url),
                    Auth::Anthropic(key.clone()),
                    providers::anthropic_body(&request.to_wire_in_results(), model, &request.thinking),
                ),
            },
            None if !self.primary => {
                let names: Vec<String> = self.providers.iter().map(|(p, _)| format!("{}:MODEL", p.name)).collect();
                let error = LlmError::Refused(format!(
                    "no provider has the model {}: a model is named after its provider ({})",
                    request.model,
                    if names.is_empty() {
                        "none is set: code-arena login --provider NAME".into()
                    } else {
                        names.join(", ")
                    }
                ));
                return Err(Failed { error, another: Another::Yes });
            }
            None => {
                let mut body = request.to_wire();
                // "default" is Arena's default level, as its web chat sends it.
                if request.thinking == Thinking::Default
                    && let Some(k) = self.arena_default()
                {
                    body["chat_template_kwargs"] = k;
                }
                (
                    format!("{}/v1/chat/completions", self.base),
                    Auth::Arena(self.key.clone(), memory_header(&self.memory_ids)),
                    body,
                )
            }
        };
        let provider = self.route(&request.model).map(|(p, _, _)| p);
        if let Some(s) = self.sampling.filter(|s| !s.is_empty()) {
            if provider.is_some_and(|p| p.kind == Kind::Anthropic) {
                s.apply_anthropic(&mut body);
            } else {
                s.apply_openai(&mut body);
            }
        }
        // The tools a call written as text may name: none when the tools are offered but not to be called.
        let names: Vec<String> = if request.tool_choice.as_deref() == Some("none") {
            vec![]
        } else {
            request.tools.iter().map(|t| t.name.clone()).collect()
        };
        // A level this model refused before is not sent again.
        if body.pointer("/chat_template_kwargs/enable_thinking").is_none() {
            let sent = (request.model.clone(), effort_of(&body).unwrap_or_default().to_string());
            let instead = self.efforts.lock().expect("efforts").get(&sent).cloned();
            if let Some(switches) = instead {
                put_switches(&mut body, &switches);
            }
        }
        // The level first sent, and how often the model's template refused what was.
        let first_effort = effort_of(&body).unwrap_or_default().to_string();
        let mut efforts_refused = 0;
        // One more try, for a passing slip: the next model is there to ask.
        let brief = self.asks_briefly(request);
        let retries = if brief { self.retries.min(1) } else { self.retries };
        let mut tries = 0;
        // The tries that count against `retries`: all of them, but those of an outage being waited through.
        let mut counted = 0;
        // Since when the gateway is away, and the waits for it so far.
        let mut away: Option<(tokio::time::Instant, Duration)> = None;
        let mut waiting_since: Option<tokio::time::Instant> = None;
        let mut last_said: Option<tokio::time::Instant> = None;
        let began = std::time::Instant::now();
        loop {
            // Looked at before each try: what others of the session spent meanwhile counts too.
            if let Some(why) = self.meter.is_spent() {
                return Err(Failed { error: LlmError::Cost(why), another: Another::No });
            }
            if !self.meter.may_use(&request.model) {
                return Err(Failed { error: LlmError::Unpriced(request.model.clone()), another: Another::Yes });
            }
            let tried = std::time::Instant::now();
            let mut open = self.meter.open(request);
            let marks = if self.route(&request.model).is_none() { self.source_marks(request.what) } else { Vec::new() };
            let answered = self.stream_once(&url, &auth, (&body, &marks), &names, sink, &mut open).await;
            match &answered {
                Ok((c, ..)) => open.answered(&c.usage, &c.message, c.finish),
                // Refused, or failed before any of the answer came: nothing to pay for.
                Err(Attempt::Retry { .. } | Attempt::Busy { .. } | Attempt::Http { .. }) => open.not_taken(),
                Err(Attempt::Fail(LlmError::Refused(_))) if open.written == 0 => open.not_taken(),
                Err(Attempt::Fail(_)) => {}
            }
            drop(open);
            let failed = match &answered {
                Err(Attempt::Http { error, .. } | Attempt::Fail(error)) => Some(error),
                _ => None,
            };
            // One that is of a result's pictures alone, or may be, says nothing of a person's.
            let of_results = failed.is_some_and(|e| {
                e.refuses_tool_pictures()
                    || e.refuses_pictures() && crate::pictures::of_a_result(&e.to_string(), pictures_in_results(&body))
            });
            // Nor, where its words are of one picture (too large, broken), of the next result's.
            let no_results_now = of_results && !failed.is_some_and(|e| crate::pictures::of_one(&e.to_string()));
            // The same words for a request that held none of what was taken for their cause.
            let not_why = failed.is_some_and(|e| {
                let pictures = !has_pictures(&body) && e.refuses_pictures();
                none_taken && pictures
                    || no_results
                        && !(step_pictures(&body) || pictures_in_results(&body))
                        && (pictures || crate::pictures::after_results(&e.to_string(), true))
            });
            let took = match failed {
                None if answered.is_ok() => Some(true),
                Some(e) if e.takes_no_pictures() && !of_results => Some(false),
                _ => None,
            };
            let of = || self.server_of(&request.model);
            if no_results_now {
                self.learned.learn_results_refused(of());
            } else if let Some(took) = took.filter(|_| has_pictures(&body)) {
                self.learned.learn(of(), took);
            } else if not_why {
                // Refused in such words without them too (a template's, with no message of a step's pictures): the
                // pictures were not why, and nothing is known of them.
                self.learned.unlearn(&of());
            }
            match answered {
                Err(Attempt::Busy { message, .. }) if brief => {
                    return Err(Failed { error: LlmError::Away(message), another: Another::No });
                }
                Err(Attempt::Busy { message, again }) => {
                    // It answered: an outage after this one is waited for anew.
                    away = None;
                    let since = *waiting_since.get_or_insert_with(tokio::time::Instant::now);
                    if since.elapsed() >= LINE_WAIT {
                        // A limit: not asked of another model.
                        return Err(Failed { error: LlmError::Away(message), another: Another::No });
                    }
                    if last_said.is_none_or(|t| t.elapsed() >= Duration::from_secs(120)) {
                        sink.notice(&format!(
                            "{message} Waiting in its line: asking again every {} s (Ctrl+C or Stop ends the wait).",
                            again.as_secs()
                        ));
                        last_said = Some(tokio::time::Instant::now());
                    }
                    tokio::time::sleep(again).await;
                }
                Err(Attempt::Retry { takes: Some(takes), .. }) if efforts_refused < 2 => {
                    // The template takes other levels than the one sent (Arena's default for the model, or a level
                    // chosen): a refusal that waiting never cures. The nearest it takes is sent. One that names none
                    // is asked to think as it does by itself: without a word of it, Arena would add its default again.
                    efforts_refused += 1;
                    let was = effort_of(&body).unwrap_or_default().to_string();
                    let takes: Vec<&str> = takes.iter().map(String::as_str).filter(|l| *l != was).collect();
                    let nearest = if efforts_refused > 1 {
                        None
                    } else {
                        crate::thinking::nearest(if was.is_empty() { "medium" } else { &was }, &takes)
                    };
                    let (switches, now) = match &nearest {
                        Some(l) => (serde_json::json!({"reasoning_effort": l}), format!("{l} is sent instead")),
                        None if self.primary && self.route(&request.model).is_none() => {
                            (serde_json::json!({"enable_thinking": true}), "it thinks as it does by itself".into())
                        }
                        None => (serde_json::json!({}), "it thinks as it does by itself".into()),
                    };
                    put_switches(&mut body, &switches);
                    let key = (request.model.clone(), first_effort.clone());
                    self.efforts.lock().expect("efforts").insert(key, switches);
                    let level = if was.is_empty() { "sent".into() } else { format!("\u{201c}{was}\u{201d}") };
                    sink.notice(&format!("This model does not take the thinking level {level}: {now}."));
                }
                Err(Attempt::Retry { why, after, outage, status, lasting, .. }) => {
                    // Tries used up on a limit (429) are not another model's to answer.
                    let another = if status == Some(429) { Another::No } else { Another::Yes };
                    let mut wait = backoff(self.retry_delay, tries, after, clock_nanos());
                    // A request on the side (a summary, a second reading, a question) has its own way on when it fails: it
                    // is not waited for through a limit or a server error as the turn's own request is.
                    let side = matches!(
                        request.what,
                        Some("summary" | "second-reading" | "side" | "commits" | "memory" | "inline" | "quick")
                    );
                    // Where a person is there (a chat), a side request shows nothing while it waits: it keeps its short tries
                    // for every kind of outage and fails soon, as the run goes on without it.
                    let outage =
                        outage && !(side && (!self.nobody_watches || matches!(status, Some(408 | 429 | 500 | 529))));
                    if outage && !brief && !self.outage_wait.is_zero() {
                        let (since, planned) = away.get_or_insert((tokio::time::Instant::now(), Duration::ZERO));
                        // The waits, or the clock where the tries themselves took long.
                        let waited = since.elapsed().max(*planned);
                        if tries >= self.retries {
                            if waited >= self.outage_wait {
                                let error =
                                    LlmError::Away(format!("{why}, and still after waiting {} s", waited.as_secs()));
                                return Err(Failed { error, another });
                            }
                            // Not past the end of the wait, and never at once again and again (`Retry-After: 0`).
                            wait = wait.max(self.retry_delay).min(self.outage_wait - waited);
                        }
                        *planned += wait;
                        sink.notice(&format!(
                            "{why}: waiting for the gateway, trying again in {} s ({} s of at most {} s waited; Ctrl+C or Stop ends the wait)",
                            wait.as_secs_f64().ceil() as u64,
                            waited.as_secs(),
                            self.outage_wait.as_secs()
                        ));
                    } else {
                        if counted >= retries {
                            let said = format!("{why}, and still after {retries} tries");
                            // A wrong address or a missing --ca ends the run: waiting longer does not cure it.
                            let error = if lasting { LlmError::Refused(said) } else { LlmError::Away(said) };
                            return Err(Failed { error, another });
                        }
                        counted += 1;
                        sink.notice(&format!(
                            "{why}: trying again in {} s ({counted} of {retries})",
                            wait.as_secs_f64().ceil() as u64
                        ));
                    }
                    tries += 1;
                    self.pause(wait).await;
                }
                Err(Attempt::Fail(e)) => {
                    // Read before the provider's words take the place of what failed.
                    let another = another_after(&e);
                    let error = match provider {
                        Some(p) => provider_failure(p, e),
                        None => e,
                    };
                    return Err(Failed { error, another });
                }
                Err(Attempt::Http { error, another }) => {
                    let error = match provider {
                        Some(p) => provider_failure(p, error),
                        None => error,
                    };
                    return Err(Failed { error, another });
                }
                Ok((c, said, first, think)) => {
                    if let Some(mut t) = self.tally.as_ref().and_then(|t| t.lock().ok()) {
                        t.usage.add(c.usage);
                        t.requests += 1;
                    }
                    // Its speed, for the turn's stored usage (the session it is for; a call of a sub-agent is its own).
                    if let (Some(session), None) = (self.session.as_deref(), self.agent.as_deref()) {
                        let thought = if said.reasoning { c.usage.reasoning } else { 0 };
                        crate::metrics::record(
                            session,
                            crate::metrics::Timing::of_call(
                                tried.elapsed(),
                                first,
                                think,
                                c.usage.completion,
                                thought,
                                tries,
                            ),
                        );
                    }
                    if let Some(log) = &self.usage_log {
                        let taken = Taken {
                            session: self.session.as_deref(),
                            agent: self.agent.as_deref(),
                            ms: millis(tried.elapsed()),
                            first_ms: first.map(millis),
                            waited_ms: millis(tried.duration_since(began)),
                            tries,
                        };
                        append_line(log, &usage_line(request, &body, &c, said, &taken, now_ms()));
                    }
                    return Ok(c);
                }
            }
        }
    }

    /// The editor's code completion: the text between `prefix` and `suffix` of a file, from the model's own
    /// fill-in-the-middle tokens (`/v1/completions`, not streamed), tidied. Asked once: no tries again, no waiting
    /// in a line, at most `FILL_LIMIT`; a key past its limit (429) says how long to wait.
    pub async fn fill(
        &self,
        model: &str,
        path: &str,
        prefix: &str,
        suffix: &str,
        tags: &[String],
    ) -> Result<(String, Usage), LlmError> {
        if let Some(why) = self.held_for(model) {
            return Err(LlmError::Refused(why));
        }
        let (url, key, name) = match self.route(model) {
            Some((p, _, _)) if p.kind == Kind::Anthropic => {
                return Err(LlmError::Refused(format!("{} has no code completion (/v1/completions)", p.name)));
            }
            Some((p, key, name)) => (format!("{}/v1/completions", p.url), key.clone(), name),
            None if !self.primary => return Err(LlmError::Refused(format!("no provider has the model {model}"))),
            None => (format!("{}/v1/completions", self.base), self.key.clone(), model),
        };
        let mut body = crate::fim::body(name, path, prefix, suffix);
        if !tags.is_empty() && self.route(model).is_none() {
            body["metadata"] = serde_json::json!({"tags": tags});
        }
        let started = std::time::Instant::now();
        let marks = if self.route(model).is_none() { self.source_marks(Some("completion")) } else { Vec::new() };
        let res = marks
            .iter()
            .fold(self.http.post(&url).json(&body), |r, (n, v)| r.header(*n, v.as_str()))
            .bearer_auth(key.expose())
            .timeout(FILL_LIMIT)
            .send()
            .await
            .map_err(|e| LlmError::Net(ca_net::explain(&e)))?;
        let status = res.status();
        let again = res
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let text = res.text().await.map_err(|e| LlmError::Net(ca_net::explain(&e)))?;
        if status == StatusCode::TOO_MANY_REQUESTS {
            let message = match failure(status, &text, &url) {
                LlmError::Refused(m) => m,
                e => e.to_string(),
            };
            return Err(LlmError::TooMany { message, again: Duration::from_secs(again.unwrap_or(30)) });
        }
        if !status.is_success() {
            return Err(failure(status, &text, &url));
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| LlmError::Parse(format!("{url}: {e}")))?;
        let said = v.pointer("/choices/0/text").and_then(Value::as_str).unwrap_or("");
        let usage = read_usage(&v["usage"]);
        if let Some(log) = &self.usage_log {
            let cached = Said::of(&v["usage"]).cached;
            let line = serde_json::json!({
                "time": now_ms(),
                "model": model,
                "purpose": "side",
                "what": "completion",
                "session": self.session,
                "ms": millis(started.elapsed()),
                "bytes": serde_json::to_vec(&body).map(|b| b.len()).unwrap_or(0),
                "prompt": usage.prompt,
                "cached": cached.then_some(usage.cached),
                "reread": cached.then(|| usage.prompt.saturating_sub(usage.cached)),
                "completion": usage.completion,
                "thought_chars": 0,
                "finish": v.pointer("/choices/0/finish_reason").and_then(Value::as_str),
            });
            append_line(log, &format!("{line}\n"));
        }
        Ok((crate::fim::tidy(name, said, suffix), usage))
    }

    async fn stream_once(
        &self,
        url: &str,
        auth: &Auth,
        (body, marks): (&Value, &[(&'static str, String)]),
        names: &[String],
        sink: &mut dyn Sink,
        open: &mut crate::money::Open<'_>,
    ) -> Result<(Completion, Said, Option<Duration>, Option<Duration>), Attempt> {
        let url = url.to_string();
        let r = marks.iter().fold(self.http.post(&url).json(body), |r, (n, v)| r.header(*n, v.as_str()));
        let r = match auth {
            Auth::Bearer(k, headers) => headers.iter().fold(r.bearer_auth(k.expose()), |r, (n, v)| r.header(*n, *v)),
            Auth::Arena(k, memory) => {
                let r = r.bearer_auth(k.expose());
                match memory {
                    Some(m) => r.header(MEMORY_HEADER, m.as_str()),
                    None => r,
                }
            }
            Auth::Anthropic(k) => r.header("x-api-key", k.expose()).header("anthropic-version", ANTHROPIC_VERSION),
        };
        let anthropic = matches!(auth, Auth::Anthropic(_));
        let started = std::time::Instant::now();
        // When the first of the answer came.
        let mut first: Option<Duration> = None;
        let send = r.send();
        let res = match tokio::time::timeout(self.stall, send).await {
            Err(_) => return Err(Attempt::Fail(LlmError::Stalled(self.stall.as_secs()))),
            Ok(Err(e)) if e.is_connect() => {
                let net = ca_net::explain(&e);
                let lasting = !away_for_now(&net) && !self.reached.lock().is_ok_and(|r| r.contains(&origin(&url)));
                let why = format!("the gateway could not be reached ({net})");
                return Err(Attempt::Retry { why, after: None, outage: !lasting, status: None, lasting, takes: None });
            }
            Ok(Err(e)) => return Err(Attempt::Fail(LlmError::Net(ca_net::explain(&e)))),
            Ok(Ok(r)) => r,
        };
        self.note_reached(&url);
        let status = res.status();
        if !status.is_success() {
            let after = retry_after(res.headers());
            let opens = res.headers().get("x-arena-opens-at").and_then(|v| v.to_str().ok()).map(str::to_string);
            let no_retry = res
                .headers()
                .get("x-should-retry")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"));
            let text = res.text().await.unwrap_or_default();
            // Arena's model is out of hours: asking again before it opens is refused again, so it is not asked again:
            // the message says when it opens.
            if let Some(why) = out_of_hours(status, no_retry, opens.as_deref(), after, &text) {
                return Err(Attempt::Fail(LlmError::Refused(why)));
            }
            if let LlmError::Refused(m) = failure(status, &text, &url)
                && let Some(again) = busy(&m)
            {
                return Err(Attempt::Busy { message: m, again });
            }
            let refusal = failure(status, &text, &url);
            // A template that takes no message after a tool's result, where the step's pictures go: said before its
            // words, which name no picture.
            let results = crate::pictures::after_results(&refusal.to_string(), step_pictures(body));
            let refusal = match refusal {
                LlmError::Status { status, message } if results => {
                    LlmError::Status { status, message: format!("{}: {message}", crate::pictures::RESULTS_REFUSED) }
                }
                LlmError::Refused(m) if results => {
                    LlmError::Refused(format!("{}: {m}", crate::pictures::RESULTS_REFUSED))
                }
                other => other,
            };
            // A server that takes no pictures says so with a 500 (llama.cpp): asked again as it is, it says it again.
            let pictures = refusal.refuses_pictures() && status != StatusCode::TOO_MANY_REQUESTS && has_pictures(body);
            if !matches!(refusal, LlmError::ContextOverflow { .. }) && !pictures && transient(status, &text) {
                let said = match &refusal {
                    LlmError::Refused(m) | LlmError::Status { message: m, .. } => {
                        m.chars().take(160).collect::<String>()
                    }
                    _ => String::new(),
                };
                let why = format!("the gateway answered {}", status.as_u16());
                let why = if said.trim().is_empty() { why } else { format!("{why} ({})", said.trim()) };
                let outage = matches!(status.as_u16(), 408 | 429 | 500 | 502..=504 | 529);
                // Read from the whole refusal: its sentence stands at the end of the template's own lines.
                let takes = match &refusal {
                    LlmError::Refused(m) | LlmError::Status { message: m, .. } => crate::thinking::refused_effort(m),
                    _ => None,
                };
                let status = Some(status.as_u16());
                return Err(Attempt::Retry { why, after, outage, status, lasting: false, takes });
            }
            // Nor is it an outage, which a fallback model is asked for: the caller asks again without them.
            let none = pictures && (refusal.takes_no_pictures() || refusal.refuses_tool_pictures());
            let another = if none { Another::No } else { another_for_status(status.as_u16(), &text) };
            return Err(Attempt::Http { error: refusal, another });
        }
        let mut answer = Assembly { tool_names: names.to_vec(), ..Default::default() };
        let mut anth = anthropic.then(AnthropicStream::default);
        let mut reader = SseReader::default();
        let mut stream = res.bytes_stream();
        let mut shown = false;
        // When its thinking began to stream and when it last did.
        let mut think: Option<(std::time::Instant, std::time::Instant)> = None;
        loop {
            let next = match tokio::time::timeout(self.stall, stream.next()).await {
                // Silent after part of the answer was shown: as a stream that dropped, the part is kept.
                Err(_) if shown && sink.keeps() => {
                    answer.finish.get_or_insert(Finish::Dropped);
                    break;
                }
                Err(_) => return Err(Attempt::Fail(LlmError::Stalled(self.stall.as_secs()))),
                Ok(n) => n,
            };
            let chunk = match next {
                None => break,
                Some(Ok(b)) => b,
                // Dropped mid-answer: what came is kept, and the agent asks the model to carry on.
                Some(Err(_)) if shown => {
                    answer.finish.get_or_insert(Finish::Dropped);
                    break;
                }
                Some(Err(e)) => {
                    open.broke_off();
                    return Err(Attempt::retry(format!("the stream broke before it began ({})", ca_net::explain(&e))));
                }
            };
            for data in reader.feed(&String::from_utf8_lossy(&chunk)) {
                let thought_before = answer.reasoning.len();
                let took = match anth.as_mut() {
                    Some(a) => answer.take_anthropic(a, &data, sink),
                    None => answer.take(&data, sink),
                };
                // A stream of the other kind keeps its calls apart until it ends.
                let calls = anth.as_ref().map_or(0, AnthropicStream::written)
                    + answer.calls.iter().map(|c| c.arguments.len()).sum::<usize>();
                open.wrote(&answer.text, &answer.reasoning, calls);
                if answer.reasoning.len() > thought_before {
                    let now = std::time::Instant::now();
                    think = Some((think.map_or(now, |(s, _)| s), now));
                }
                match took {
                    Ok(true) => {
                        shown = true;
                        first.get_or_insert_with(|| started.elapsed());
                    }
                    Ok(false) => {}
                    // The pictures refused, however the server names the failure.
                    Err(LlmError::Away(m)) if !shown && no_pictures_taken(&m, body) => {
                        return Err(Attempt::Fail(LlmError::Refused(m)));
                    }
                    // An overload or a server's failure said in the stream, or an event garbled, before any of the
                    // answer: tried again as a failed request is. After some of it, it ends the request as a failure
                    // that time may cure ([`LlmError::Away`]): a run that goes on asks again.
                    Err(LlmError::Away(m)) if !shown => {
                        if open.written > 0 {
                            open.broke_off();
                        }
                        return Err(Attempt::retry(m));
                    }
                    Err(e) => return Err(Attempt::Fail(e)),
                }
                // Anthropic's tool call counts for the time alone: a stream broken inside one is still tried again.
                if anth.as_ref().is_some_and(AnthropicStream::calling) {
                    first.get_or_insert_with(|| started.elapsed());
                }
            }
        }
        if let Some(data) = reader.finish() {
            let took = match anth.as_mut() {
                Some(a) => answer.take_anthropic(a, &data, sink),
                None => answer.take(&data, sink),
            }
            .map_err(|e| match e {
                LlmError::Away(m) if !shown && no_pictures_taken(&m, body) => Attempt::Fail(LlmError::Refused(m)),
                LlmError::Away(m) if !shown => Attempt::retry(m),
                e => Attempt::Fail(e),
            })?;
            if took || anth.as_ref().is_some_and(AnthropicStream::calling) {
                first.get_or_insert_with(|| started.elapsed());
            }
        }
        if let Some(a) = anth {
            answer.calls = a.calls();
            answer.finish = a.finish;
            answer.done = a.ended;
            answer.usage = Usage { prompt: a.input, cached: a.cached, completion: a.output, reasoning: 0 };
            answer.said = Said { cached: true, reasoning: false };
        }
        let said = answer.said;
        let think = think.map(|(s, e)| e.duration_since(s));
        Ok((answer.done(), said, first, think))
    }
}

/// Ollama (by name or its port): it truncates a prompt past its own `num_ctx` without a word, whatever the model
/// could hold, so a table's window would be wrong there and nothing would say so.
/// The window a provider's model list gives a model, where it gives one: what the server was started with (vLLM's
/// `max_model_len`) or the model's (`context_length`, as OpenRouter and others list it, `max_input_tokens` as Anthropic's
/// list has it: a 1,000,000-token model is not taken for a 200,000 one). Not llama.cpp's
/// `n_ctx_train`, which is the model's training length, not the server's window.
fn listed_window(m: &Value) -> Option<u64> {
    ["max_model_len", "context_length", "context_window", "max_input_tokens"]
        .iter()
        .find_map(|k| m.get(*k)?.as_u64())
        .filter(|w| *w > 0)
}

/// Whether a request's body holds a picture, as either kind of provider is sent one: a part of a message, or (Anthropic's)
/// of a tool's result in one.
fn has_pictures(body: &Value) -> bool {
    parts(body).any(is_picture) || pictures_in_results(body)
}

/// Whether one of them is inside a tool's result, as Anthropic's API takes them.
fn pictures_in_results(body: &Value) -> bool {
    parts(body).any(|p| p["content"].as_array().is_some_and(|c| c.iter().any(is_picture)))
}

/// Whether it holds the message that carries the pictures of a step's results, as OpenAI's shape has them.
fn step_pictures(body: &Value) -> bool {
    let messages = body["messages"].as_array().into_iter().flatten();
    messages.filter(|m| m["role"] == "user").filter_map(|m| m["content"].as_array()).any(|parts| {
        parts.iter().any(is_picture)
            && parts.iter().any(|p| p["text"].as_str().is_some_and(|t| t.starts_with(crate::pictures::STEP_PICTURES)))
    })
}

fn parts(body: &Value) -> impl Iterator<Item = &Value> {
    body["messages"].as_array().into_iter().flatten().filter_map(|m| m["content"].as_array()).flatten()
}

fn is_picture(part: &Value) -> bool {
    part["type"] == "image_url" || part["type"] == "image"
}

/// Whether a failure the stream sent says that the model takes none of the request's pictures, whatever kind of failure
/// it is called. An outage whose words only name an image is one all the same.
fn no_pictures_taken(words: &str, body: &Value) -> bool {
    crate::pictures::takes_none(words) && has_pictures(body)
}

fn local_engine(p: &Provider) -> bool {
    p.name == "ollama" || p.url.contains(":11434")
}

/// The Anthropic API version Code Arena speaks.
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// The header that names the company memory a request used.
pub const MEMORY_HEADER: &str = "X-Arena-Memory";
/// The longest value of [`MEMORY_HEADER`].
const MEMORY_HEADER_MAX: usize = 128;

/// The value of [`MEMORY_HEADER`] for these ids: `id,id`, printable ASCII only, at most 128 characters, cut by whole ids
/// (an id that is empty, has a space, comma or other character than printable ASCII is left out, as is a repeat).
pub fn memory_header(ids: &[String]) -> Option<String> {
    let mut out = String::new();
    for id in ids {
        let ok = !id.is_empty() && id.bytes().all(|b| b.is_ascii_graphic() && b != b',');
        let seen = out.split(',').any(|o| o == id);
        if !ok || seen {
            continue;
        }
        let more = if out.is_empty() { id.len() } else { id.len() + 1 };
        if out.len() + more > MEMORY_HEADER_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(id);
    }
    (!out.is_empty()).then_some(out)
}

enum Auth {
    /// Arena's gateway: the key, and the company memory's ids the prompt carries.
    Arena(Secret, Option<String>),
    /// The key, and the provider's own headers beside it.
    Bearer(Secret, &'static [(&'static str, &'static str)]),
    Anthropic(Secret),
}

/// A header's value: printable ASCII, cut short; none where nothing is left.
fn mark_value(text: &str) -> Option<String> {
    let v: String = text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(128).collect();
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// The agent's sort as Arena's request log names it: a sub-agent's (without its process mark and number), or what the
/// request is for (`compaction` for a summary, `review` for a second reading), else the session's own `main`.
fn agent_sort(agent: Option<&str>, what: Option<&str>) -> String {
    if let Some(a) = agent {
        // `explore-3fa9c1-2`: the sort, this process's mark, a number.
        let parts: Vec<&str> = a.rsplitn(3, '-').collect();
        let sort = match parts.as_slice() {
            [n, mark, sort] if n.chars().all(|c| c.is_ascii_digit()) && mark.len() == 6 => sort,
            _ => a,
        };
        return sort.to_string();
    }
    match what {
        Some("summary") => "compaction".into(),
        Some("second-reading") => "review".into(),
        Some("turn" | "wrapup") | None => "main".into(),
        Some(other) => other.into(),
    }
}

impl Gateway {
    /// What Arena's request log is told of a request, as headers: `X-Arena-Source` (`code-arena`), `X-Arena-Session`,
    /// `X-Arena-Agent` (`main`, a sub-agent's sort, `compaction`, `review`, …) and, where there is one, `X-Arena-Job`.
    /// Never words of the conversation, never a key. Sent to Arena's gateway only: a provider is told none of it.
    fn source_marks(&self, what: Option<&str>) -> Vec<(&'static str, String)> {
        let mut marks = vec![("x-arena-source", "code-arena".to_string())];
        if let Some(v) = self.session.as_deref().and_then(mark_value) {
            marks.push(("x-arena-session", v));
        }
        marks.push(("x-arena-agent", agent_sort(self.agent.as_deref(), what)));
        if let Some(v) = self.job.as_deref().and_then(mark_value) {
            marks.push(("x-arena-job", v));
        }
        marks
    }
}

/// A provider's refusal, in its own name: its key is not Arena's.
fn provider_failure(p: &Provider, e: LlmError) -> LlmError {
    match e {
        LlmError::Key => {
            let env = providers::known(&p.name).map(|k| k.key_env).unwrap_or("its key");
            LlmError::Refused(format!(
                "{} refused the API key (401): check {env}, or give it again with code-arena login --provider {}",
                p.name, p.name
            ))
        }
        LlmError::NoApi { url } => {
            LlmError::Refused(format!("{} has no such API at {url} (404): check its url", p.name))
        }
        other => other,
    }
}

enum Attempt {
    /// A failure that may pass: nothing of the answer was shown. `after` is the wait the server asked for.
    Retry {
        why: String,
        after: Option<Duration>,
        /// The gateway is away: a refused connection, 502, 503 or 504.
        outage: bool,
        /// The HTTP status it answered with, where it answered.
        status: Option<u16>,
        /// A failure that waiting does not cure, though a try again may (a name that did not resolve, a certificate
        /// not trusted, at a server that never answered): past the tries it is a refusal, not [`LlmError::Away`].
        lasting: bool,
        /// The model's template refused the thinking level sent: the levels it says it takes (none, where it names
        /// none).
        takes: Option<Vec<String>>,
    },
    /// The model's line is full: Arena holds the request back, and says when to ask again.
    Busy {
        message: String,
        again: Duration,
    },
    /// An answer that was a refusal, with what its status says of other models.
    Http {
        error: LlmError,
        another: Another,
    },
    Fail(LlmError),
}

impl Attempt {
    fn retry(why: String) -> Self {
        Attempt::Retry { why, after: None, outage: false, status: None, lasting: false, takes: None }
    }
}

/// Whether another model may be asked after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Another {
    Yes,
    No,
    /// The status says the request was refused, which is the case too for a model the server does not have: only
    /// where its list lacks the model.
    IfNotListed,
}

struct Failed {
    error: LlmError,
    another: Another,
}

/// A sink that notes whether any of an answer went through it (a notice is not one).
struct Shown<'a> {
    sink: &'a mut dyn Sink,
    any: bool,
}

impl Sink for Shown<'_> {
    fn keeps(&self) -> bool {
        self.sink.keeps()
    }
    fn text(&mut self, delta: &str) {
        self.any |= !delta.is_empty();
        self.sink.text(delta);
    }
    fn reasoning(&mut self, delta: &str) {
        self.any |= !delta.is_empty();
        self.sink.reasoning(delta);
    }
    fn notice(&mut self, text: &str) {
        self.sink.notice(text);
    }
}

/// What an HTTP status says: the model is not there or its server failed, another may answer; a bad key, a limit or
/// a request that does not hold would be refused again.
fn another_for_status(status: u16, body: &str) -> Another {
    match status {
        404 | 408 | 410 | 500..=599 => Another::Yes,
        400 | 403 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            match v.pointer("/error/code").and_then(Value::as_str) {
                Some("model_not_found") => Another::Yes,
                _ => Another::IfNotListed,
            }
        }
        _ => Another::No,
    }
}

/// The same for a failure with no status of its own: the line, or a silence.
fn another_after(e: &LlmError) -> Another {
    match e {
        LlmError::Net(_) | LlmError::Stalled(_) => Another::Yes,
        _ => Another::No,
    }
}

/// A URL's server as [`Gateway`] notes those that answered: its scheme, host and port.
fn origin(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(u) => format!("{}://{}:{}", u.scheme(), u.host_str().unwrap_or(""), u.port_or_known_default().unwrap_or(0)),
        Err(_) => url.to_string(),
    }
}

/// Whether a connection not made is an outage that may pass. A certificate not trusted or a name that does not
/// resolve is not one: the tries alone, so that a wrong address or a missing --ca is not waited on for minutes.
fn away_for_now(e: &ca_net::NetError) -> bool {
    !matches!(e, ca_net::NetError::Certificate { .. } | ca_net::NetError::Resolve { .. })
}

/// Tries for a gateway or provider that is briefly away or overloaded.
const RETRIES: u32 = 5;
/// The longest wait before a try again, a server's `Retry-After` included.
const RETRY_CAP: Duration = Duration::from_secs(60);
/// How long a server asked to be ready ([`Gateway::warm`]) counts as ready: less than a connection is kept unused (90 s).
const WARM_FOR: Duration = Duration::from_secs(60);

/// Whether a refusal may pass by itself: a request timeout, a full line of requests (429, which is not Arena's own
/// "busy" wait, told apart before), a server error, an overload (529, or the word in the body).
fn transient(status: StatusCode, body: &str) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504 | 529)
        || (status.is_server_error() && body.to_ascii_lowercase().contains("overloaded"))
}

/// An `error` the stream itself sent, in an answer that began well (OpenAI's `{"error": {...}}` event, Anthropic's
/// `error` event): an overload, a server's or its upstream's failure, a timeout or a full line is one that time may
/// cure ([`LlmError::Away`]); anything else (a key, a quota, the safeguards, a request that does not hold) is a refusal
/// said as it is.
fn stream_failure(err: &Value) -> LlmError {
    let message = err
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| err.as_str().map_or_else(|| err.to_string(), str::to_string));
    let word = |k: &str| err.get(k).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    let (kind, code) = (word("type"), word("code"));
    let number = err.get("code").and_then(Value::as_u64).or_else(|| err.get("status").and_then(Value::as_u64));
    let said = format!("{kind} {code} {}", message.to_ascii_lowercase());
    // Spent quota or billing is the person's to change, whatever else the words say.
    let theirs = ["insufficient_quota", "billing", "safeguard", "invalid_api_key", "authentication", "permission"]
        .iter()
        .any(|w| said.contains(w));
    let passing = [
        "overloaded",
        "server_error",
        "api_error",
        "internal_error",
        "internal server error",
        "service_unavailable",
        "service unavailable",
        "bad_gateway",
        "bad gateway",
        "gateway_timeout",
        "timeout",
        "timed out",
        "rate_limit",
        "upstream",
    ]
    .iter()
    // The type and code alone: a refusal's free words may name a timeout or an upstream as well.
    .any(|w| kind.contains(w) || code.contains(w))
        || message.to_ascii_lowercase().contains("overloaded")
        || number.is_some_and(|n| matches!(n, 408 | 429 | 500..=599))
        || code.parse::<u16>().is_ok_and(|n| matches!(n, 408 | 429 | 500..=599));
    if passing && !theirs && said.contains("overloaded") {
        LlmError::Away(format!("the model is overloaded ({message})"))
    } else if passing && !theirs {
        LlmError::Away(format!("the stream ended with an error that may pass ({message})"))
    } else {
        LlmError::Refused(message)
    }
}

/// What to say of a refusal because the model is out of hours (Arena's 503 `model_out_of_hours`, or any answer that says
/// `x-should-retry: false` with the time it opens again): its own message, and when it opens. None when it is not one.
fn out_of_hours(
    status: StatusCode,
    no_retry: bool,
    opens: Option<&str>,
    after: Option<Duration>,
    body: &str,
) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = parsed.pointer("/error/code").or_else(|| parsed.get("code")).and_then(Value::as_str).unwrap_or("");
    if status != StatusCode::SERVICE_UNAVAILABLE || !(code == "model_out_of_hours" || (no_retry && opens.is_some())) {
        return None;
    }
    let said = parsed
        .pointer("/error/message")
        .or_else(|| parsed.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("this model is out of hours");
    let when = match (opens, after) {
        (Some(t), _) => format!(" It opens at {}.", t.trim()),
        (None, Some(a)) => format!(" It opens in about {} minutes.", a.as_secs().div_ceil(60)),
        _ => String::new(),
    };
    Some(format!("{}{when} Nothing is asked again before then.", said.trim().trim_end_matches('.').to_string() + "."))
}

/// A server's `Retry-After`, in seconds (the date form is not read).
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let secs = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(secs))
}

/// The wait before try `n` (from 0): what the server asked, else `base` doubled each time and up to a quarter more
/// (`nanos` is the clock's, so that requests that failed together do not ask again together); never over `RETRY_CAP`.
fn backoff(base: Duration, n: u32, after: Option<Duration>, nanos: u32) -> Duration {
    if let Some(a) = after {
        return a.min(RETRY_CAP);
    }
    let d = base.saturating_mul(2u32.saturating_pow(n)).min(RETRY_CAP);
    (d + d.mul_f64(0.25 * f64::from(nanos % 1_000_000_000) / 1e9)).min(RETRY_CAP)
}

fn clock_nanos() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0)
}

/// How long Code Arena waits in a model's line before it gives up, as a person in the web chat would.
/// How long a code completion may take: past it, the person has typed on.
pub const FILL_LIMIT: Duration = Duration::from_secs(15);

const LINE_WAIT: Duration = Duration::from_secs(15 * 60);

/// Arena's words when a model's line is full: "… is busy: 2 answers of the chat wait for it. Try again in 30 seconds."
fn busy(message: &str) -> Option<Duration> {
    if !message.contains(" is busy") {
        return None;
    }
    let secs = message
        .split("Try again in ")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .and_then(|n| n.parse::<u64>().ok())
        .unwrap_or(30);
    Some(Duration::from_secs(secs.clamp(1, 300)))
}

/// An id for a call the provider named none: a call's own in its session, across completions and runs. Numbered by
/// the completion alone (`call_0`, `call_1`), each completion's calls would take the ids of the one before, and a call
/// refused before it runs is told to the faces by its id alone, which would then name an earlier call.
pub(crate) fn fresh_call_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("call_{run:x}_{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// The pieces of one streamed answer.
#[derive(Default)]
struct Assembly {
    text: String,
    reasoning: String,
    calls: Vec<ToolCall>,
    finish: Option<Finish>,
    usage: Usage,
    said: Said,
    done: bool,
    /// The tools the request carried, whose calls written as text are taken for calls.
    tool_names: Vec<String>,
}

impl Assembly {
    /// One of Anthropic's events; true when something was shown.
    fn take_anthropic(&mut self, a: &mut AnthropicStream, data: &str, sink: &mut dyn Sink) -> Result<bool, LlmError> {
        let piece = a.read(data).map_err(|e| stream_failure(&e))?;
        let mut shown = false;
        if let Some(t) = piece.text.filter(|t| !t.is_empty()) {
            self.text.push_str(&t);
            sink.text(&t);
            shown = true;
        }
        if let Some(r) = piece.thinking.filter(|r| !r.is_empty()) {
            self.reasoning.push_str(&r);
            sink.reasoning(&r);
            shown = true;
        }
        Ok(shown)
    }

    /// Takes one event's data; true when something was shown.
    fn take(&mut self, data: &str, sink: &mut dyn Sink) -> Result<bool, LlmError> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(false);
        }
        // A garbled event is the line's, not the request's: asked again, it comes whole.
        let v: Value =
            serde_json::from_str(data).map_err(|e| LlmError::Away(format!("a streamed event came garbled ({e})")))?;
        if let Some(err) = v.get("error") {
            return Err(stream_failure(err));
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = read_usage(u);
            self.said = Said::of(u);
        }
        let mut shown = false;
        for choice in v.get("choices").and_then(Value::as_array).into_iter().flatten() {
            if let Some(d) = choice.get("delta") {
                if let Some(t) = d.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                    self.text.push_str(t);
                    sink.text(t);
                    shown = true;
                }
                let r = d.get("reasoning_content").or_else(|| d.get("reasoning")).and_then(Value::as_str);
                if let Some(r) = r.filter(|r| !r.is_empty()) {
                    self.reasoning.push_str(r);
                    sink.reasoning(r);
                    shown = true;
                }
                for tc in d.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    self.call_piece(tc);
                    shown = true;
                }
            }
            if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
                self.finish = Some(match f {
                    "stop" => Finish::Stop,
                    "tool_calls" | "function_call" => Finish::ToolCalls,
                    "length" => Finish::Length,
                    _ => Finish::Other,
                });
            }
        }
        Ok(shown)
    }

    fn call_piece(&mut self, tc: &Value) {
        let index =
            tc.get("index").and_then(Value::as_u64).map(|i| i as usize).unwrap_or(self.calls.len().saturating_sub(1));
        while self.calls.len() <= index {
            self.calls.push(ToolCall { id: String::new(), name: String::new(), arguments: String::new() });
        }
        let call = &mut self.calls[index];
        if let Some(id) = tc.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            call.id = id.to_string();
        }
        if let Some(f) = tc.get("function") {
            if let Some(n) = f.get("name").and_then(Value::as_str) {
                call.name.push_str(n);
            }
            if let Some(a) = f.get("arguments").and_then(Value::as_str) {
                call.arguments.push_str(a);
            }
        }
    }

    fn done(mut self) -> Completion {
        for c in &mut self.calls {
            if c.id.is_empty() {
                c.id = fresh_call_id();
            }
        }
        self.calls.retain(|c| !c.name.is_empty());
        let finish = match self.finish {
            Some(f) => f,
            None if self.done => Finish::Stop,
            None => Finish::Dropped,
        };
        // A call the model wrote as text, which its engine's parser missed: only from an answer that ended cleanly
        // with no structured call (those win), and only where its markup ends the answer.
        if finish == Finish::Stop
            && self.calls.is_empty()
            && let Some((visible, mut calls)) = crate::textcalls::recover(&self.text, &self.tool_names)
        {
            for c in &mut calls {
                c.id = fresh_call_id();
            }
            self.text = visible;
            self.calls = calls;
        }
        let finish = if finish == Finish::Stop && !self.calls.is_empty() { Finish::ToolCalls } else { finish };
        Completion {
            message: Message {
                role: Role::Assistant,
                content: self.text,
                tool_calls: self.calls,
                tool_call_id: None,
                reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
                images: vec![],
            },
            finish,
            usage: self.usage,
        }
    }
}

/// A usage's counts: the cached part of the prompt as OpenAI says it (`prompt_tokens_details.cached_tokens`), else
/// as DeepSeek does (`prompt_cache_hit_tokens`); the thinking part of the completion where it is said.
fn read_usage(u: &Value) -> Usage {
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    Usage {
        prompt: n("prompt_tokens"),
        completion: n("completion_tokens"),
        cached: cached_tokens(u).unwrap_or(0),
        reasoning: reasoning_tokens(u).unwrap_or(0),
    }
}

fn cached_tokens(u: &Value) -> Option<u64> {
    u.pointer("/prompt_tokens_details/cached_tokens")
        .and_then(Value::as_u64)
        .or_else(|| u.get("prompt_cache_hit_tokens").and_then(Value::as_u64))
}

fn reasoning_tokens(u: &Value) -> Option<u64> {
    u.pointer("/completion_tokens_details/reasoning_tokens")
        .and_then(Value::as_u64)
        .or_else(|| u.get("reasoning_tokens").and_then(Value::as_u64))
}

/// Which counts a usage said at all: a cached count of 0 is not one never said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Said {
    cached: bool,
    reasoning: bool,
}

impl Said {
    fn of(u: &Value) -> Said {
        Said { cached: cached_tokens(u).is_some(), reasoning: reasoning_tokens(u).is_some() }
    }
}

/// What a request was for: a summary (the tools offered, none to be called), a step of the agent's (its tools), or
/// something on the side (a title, a second reading).
fn purpose(request: &Request) -> &'static str {
    if request.tool_choice.as_deref() == Some("none") {
        "summary"
    } else if !request.tools.is_empty() {
        "main"
    } else {
        "side"
    }
}

/// What the usage log says of a request beside its counts: whose it was, and how long it took.
struct Taken<'a> {
    session: Option<&'a str>,
    agent: Option<&'a str>,
    /// The attempt that answered.
    ms: u64,
    /// From that attempt's start to the first of the answer (the queue and the prompt's reading); none when nothing
    /// streamed.
    first_ms: Option<u64>,
    /// Before that attempt: tries that failed, their waits, the model's line.
    waited_ms: u64,
    tries: u32,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(millis).unwrap_or(0)
}

/// The thinking level as the usage log says it. A level can be typed by hand (`/thinking <words>`): only the known
/// ones are written down.
fn think_word(thinking: &Thinking) -> Option<&str> {
    match thinking {
        Thinking::Default => None,
        Thinking::Off => Some("off"),
        Thinking::Level(l) => Some(match l.as_str() {
            "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => l,
            _ => "other",
        }),
    }
}

/// One line of the usage log: the request's counts, as one write (requests that run at once each append whole).
fn usage_line(request: &Request, body: &Value, c: &Completion, said: Said, taken: &Taken, time_ms: u64) -> String {
    let u = c.usage;
    let system: usize = request.messages.iter().filter(|m| m.role == Role::System).map(|m| m.content.len()).sum();
    let tools: Vec<Value> = request.tools.iter().map(crate::ToolDef::to_wire).collect();
    // A request with no thinking budget says so, whatever level its template is sent with.
    let think = if request.zero_thinking_budget { Some("budget0") } else { think_word(&request.thinking) };
    let line = serde_json::json!({
        "time": time_ms,
        "model": request.model,
        "purpose": purpose(request),
        "what": request.what,
        "agent": taken.agent,
        "session": taken.session,
        "bytes": serde_json::to_vec(body).map(|b| b.len()).unwrap_or(0),
        // What of it is the start every request shares: the system prompt's words, and the tools as sent.
        "system_bytes": system,
        "tools": tools.len(),
        "tools_bytes": serde_json::to_vec(&tools).map(|b| b.len()).unwrap_or(0),
        "messages": request.messages.len(),
        "think": think,
        "choice": request.tool_choice,
        "prompt": u.prompt,
        "cached": said.cached.then_some(u.cached),
        "reread": said.cached.then(|| u.prompt.saturating_sub(u.cached)),
        "completion": u.completion,
        "reasoning": said.reasoning.then_some(u.reasoning),
        // How much thinking came with the answer: a count of its characters, never the words.
        "thought_chars": c.message.reasoning.as_deref().map_or(0, |r| r.chars().count()),
        "finish": c.finish.word(),
        "ms": taken.ms,
        "first_ms": taken.first_ms,
        "waited_ms": taken.waited_ms,
        "tries": taken.tries,
    });
    format!("{line}\n")
}

fn append_line(log: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Whether a 404's body, a JSON object, says that the model is not there, as OpenAI, vLLM and Ollama word it.
fn no_such_model(body: &Value, message: &str) -> bool {
    let code = body.pointer("/error/code").or_else(|| body.pointer("/error/type")).and_then(Value::as_str);
    let m = message.to_ascii_lowercase();
    body.is_object()
        && (code == Some("model_not_found")
            || (m.contains("model")
                && ["not found", "does not exist", "no such model", "unknown model"].iter().any(|w| m.contains(w))))
}

/// A refusal in the words that help: Arena's safeguards and limits as Arena says them, the window's own refusal
/// as an overflow the agent compacts for.
fn failure(status: StatusCode, body: &str, url: &str) -> LlmError {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let message = parsed
        .pointer("/error/message")
        .or_else(|| parsed.get("error").filter(|e| e.is_string()))
        .or_else(|| parsed.get("detail"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| body.chars().take(400).collect());
    let message = if message.trim().is_empty() {
        format!("{} (it gave no reason)", status.canonical_reason().unwrap_or("no answer"))
    } else {
        message
    };
    if let Some(overflow) = crate::overflow::parse(&message).or_else(|| crate::overflow::parse(body)) {
        // The whole body may say more (llama.cpp's n_ctx beside its message).
        let mut overflow = overflow;
        if let Some(whole) = crate::overflow::parse(body) {
            overflow.prompt = overflow.prompt.or(whole.prompt);
            overflow.context = overflow.context.or(whole.context);
        }
        return LlmError::ContextOverflow { message, overflow };
    }
    match status {
        StatusCode::UNAUTHORIZED => LlmError::Key,
        // Some answer so where no server of theirs takes a picture for the model.
        StatusCode::NOT_FOUND if message.to_ascii_lowercase().contains("image input") => LlmError::Refused(message),
        // The address is right and the model's name is not: said in its own words, which name it.
        StatusCode::NOT_FOUND if no_such_model(&parsed, &message) => LlmError::Status {
            status: 404,
            message: format!("{} (`code-arena models` lists those there are)", message.trim().trim_end_matches('.')),
        },
        StatusCode::NOT_FOUND => LlmError::NoApi { url: url.to_string() },
        s if s == StatusCode::TOO_MANY_REQUESTS || s == StatusCode::BAD_REQUEST || s == StatusCode::FORBIDDEN => {
            LlmError::Refused(message)
        }
        s => LlmError::Status { status: s.as_u16(), message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Quiet;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sse(events: &[&str]) -> String {
        events.iter().map(|e| format!("data: {e}\n\n")).collect()
    }

    fn gateway(server: &MockServer) -> Gateway {
        let mut g = Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gateway");
        g.retry_delay = Duration::from_millis(1);
        g
    }

    #[derive(Default)]
    struct Collect {
        text: String,
        reasoning: String,
        notices: Vec<String>,
    }
    impl Sink for Collect {
        fn text(&mut self, d: &str) {
            self.text.push_str(d);
        }
        fn reasoning(&mut self, d: &str) {
            self.reasoning.push_str(d);
        }
        fn notice(&mut self, t: &str) {
            self.notices.push(t.to_string());
        }
    }

    #[tokio::test]
    async fn models_with_their_windows() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": [{"id": "qwen"}, {"id": "embed"}, {"id": "bare"}]})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/v1/model/info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"model_name": "qwen", "model_info": {"max_input_tokens": 131072, "max_output_tokens": 16384, "supports_vision": true}},
                {"model_name": "embed", "model_info": {"mode": "embedding"}}
            ]})))
            .mount(&server)
            .await;
        let models = gateway(&server).models().await.expect("models");
        assert_eq!(models.len(), 2);
        assert_eq!(
            models[0],
            ModelInfo {
                id: "qwen".into(),
                context: Some(131072),
                max_output: Some(16384),
                tools: true,
                thinking: true,
                vision: true,
                vision_unsaid: false,
                thinking_levels: Some(
                    crate::thinking::ARENA_FALLBACK.iter().map(|l| crate::thinking::Level::new(l)).collect()
                ),
                default_thinking: None,
            }
        );
        assert_eq!(models[1].id, "bare");
        assert!(models[1].vision_unsaid, "nothing is said of it");
    }

    #[tokio::test]
    async fn a_servers_500_that_takes_no_picture_is_not_waited_out() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(500).set_body_json(
                    serde_json::json!({"error": {"code": 500, "message": "image input is not supported"}}),
                ),
            )
            .mount(&server)
            .await;
        let mut m = Message::user("this?");
        m.images = vec!["data:image/png;base64,AAAA".into()];
        let request = Request { model: "m".into(), messages: vec![m], ..Default::default() };
        let e = gateway(&server).complete(&request, &mut Quiet).await.expect_err("refused");
        assert!(e.refuses_pictures(), "{e}");
        assert_eq!(server.received_requests().await.expect("requests").len(), 1);
    }

    #[test]
    fn a_picture_in_a_tools_result_is_seen_in_the_body_of_either_kind() {
        let mut shown = Message::tool("a", "x.png");
        let holds = |m: &Message| {
            let r = Request { messages: vec![Message::user("look"), m.clone()], ..Default::default() };
            let inside = providers::anthropic_body(&r.to_wire_in_results(), "m", &Thinking::Default);
            [has_pictures(&r.to_wire()), has_pictures(&inside)]
        };
        assert_eq!(holds(&shown), [false, false]);
        shown.images = vec!["data:image/png;base64,AAAA".into()];
        assert_eq!(holds(&shown), [true, true]);
    }

    #[test]
    fn a_server_that_is_away_refuses_no_picture_whatever_its_page_says() {
        let page = "<html><style>.a{background-image:url(x)}</style>Bad gateway</html>";
        let said = |n: u16| failure(StatusCode::from_u16(n).expect("status"), page, "u").refuses_pictures();
        for away in [408, 502, 503, 504, 529] {
            assert!(!said(away), "{away}");
        }
        assert!(said(500) && said(422) && said(413));
    }

    /// A server of `/v1/chat/completions` that answers each request by `says` (its body, and whether it holds a picture),
    /// and the models asked, each with whether it was sent a picture.
    async fn sighted(
        says: impl Fn(&str, bool) -> ResponseTemplate + Send + Sync + 'static,
    ) -> (MockServer, std::sync::Arc<std::sync::Mutex<Vec<(String, bool)>>>) {
        let server = MockServer::start().await;
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let to = seen.clone();
        Mock::given(path("/v1/chat/completions"))
            .respond_with(move |r: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&r.body).expect("json");
                let model = body["model"].as_str().unwrap_or_default().to_string();
                let holds = has_pictures(&body);
                to.lock().expect("lock").push((model.clone(), holds));
                says(&model, holds)
            })
            .mount(&server)
            .await;
        (server, seen)
    }

    fn fine() -> ResponseTemplate {
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#, "[DONE]"]))
    }

    fn refusal(status: u16, words: &str) -> ResponseTemplate {
        ResponseTemplate::new(status).set_body_json(serde_json::json!({"error": {"message": words}}))
    }

    const NO_PROJECTOR: &str = "litellm.InternalServerError: InternalServerError: OpenAIException - image input is not supported - hint: if this is unexpected, you may need to provide the mmproj. Received Model Group=m";

    fn with_picture(model: &str) -> Request {
        let mut m = Message::user("this?");
        m.images = vec!["data:image/png;base64,AAAA".into()];
        Request { model: model.into(), messages: vec![m], ..Default::default() }
    }

    fn listed(id: &str, vision: bool) -> ModelInfo {
        ModelInfo { id: id.into(), vision, ..Default::default() }
    }

    #[tokio::test]
    async fn a_model_its_list_says_does_not_see_is_sent_the_picture_and_the_person_is_told_once() {
        let (server, seen) = sighted(|_, _| fine()).await;
        let g = gateway(&server);
        g.with_levels(vec![listed("m", false)]);
        assert_eq!(g.sees_pictures("m"), Sight::ListedNot);
        // One that shows nothing is not what tells it.
        g.complete(&Request { messages: vec![Message::user("hi")], ..with_picture("m") }, &mut Quiet)
            .await
            .expect("answers");
        assert_eq!(g.took_pictures("m"), None, "nothing is learned without a picture");
        let mut sink = Collect::default();
        g.complete(&with_picture("m"), &mut sink).await.expect("answers");
        assert_eq!(sink.notices, ["m's list says it does not see images. They are sent to find out."]);
        assert_eq!(g.clone().sees_pictures("m"), Sight::Sees, "it took them");
        g.complete(&with_picture("m"), &mut sink).await.expect("answers");
        assert_eq!(sink.notices.len(), 1, "no more is said of it");
        assert_eq!(seen.lock().expect("lock").iter().filter(|(_, holds)| *holds).count(), 2);
        // The same list taken again changes nothing; read anew by the person, it is found out anew.
        g.with_levels(vec![listed("m", false)]);
        assert_eq!(g.sees_pictures("m"), Sight::Sees);
        let _ = g.models().await;
        assert_eq!(g.sees_pictures("m"), Sight::ListedNot);
    }

    /// A template that refuses the thinking level quotes its own lines, which may speak of pictures and of the roles: the
    /// level is what is changed, and the pictures go on being sent.
    #[tokio::test]
    async fn a_thinking_level_refused_in_a_request_with_pictures_costs_none_of_them() {
        let source = "While executing CallExpression at line 100, column 24 in source:\n{%- if item.type == 'image' %}{{ \
                      raise_exception('System message cannot contain images: image input is not supported') }}\n\
                      {{ raise_exception('Conversation roles must alternate user/assistant') }}\n{{- \
                      raise_exception('Unexpected reasoning effort ' ~ reason...\nError: Jinja Exception: Unexpected \
                      reasoning effort medium. Supported efforts are xhigh, high, low and off.";
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(move |r: &wiremock::Request| {
                let body: Value = r.body_json().expect("json");
                if effort_of(&body) == Some("low") { fine() } else { refusal(500, source) }
            })
            .mount(&server)
            .await;
        // The person's own picture, and those a step's tools made.
        let mut shown = Message::tool("c1", "x.png");
        shown.images = with_picture("m").messages[0].images.clone();
        for more in [vec![], vec![Message::assistant(""), shown]] {
            let (mut g, slept) = unwaiting(&server.uri());
            g.goes_on();
            let mut request = with_picture("m");
            request.thinking = Thinking::Level("medium".into());
            request.messages.extend(more);
            let mut sink = Collect::default();
            assert_eq!(g.complete(&request, &mut sink).await.expect("answered").message.content, "ok");
            assert!(slept.lock().expect("slept").is_empty());
            assert_eq!(sink.notices.len(), 1, "{:?}", sink.notices);
            assert!(sink.notices[0].contains("low is sent instead"), "{:?}", sink.notices);
            assert_eq!((g.sees_pictures("m"), g.takes_tool_pictures("m")), (Sight::Sees, true));
        }
        let all = server.received_requests().await.expect("kept");
        let held = |r: &wiremock::Request| r.body_json::<Value>().is_ok_and(|b| has_pictures(&b));
        assert!(all.len() == 4 && all.iter().all(held), "{}", all.len());
    }

    #[tokio::test]
    async fn a_model_that_takes_no_pictures_is_asked_once_and_from_then_on_given_their_names() {
        // A server's own 500, and the statuses a gateway may hand it on under.
        for status in [400, 500, 503] {
            let (server, seen) =
                sighted(move |_, holds| if holds { refusal(status, NO_PROJECTOR) } else { fine() }).await;
            let g = gateway(&server);
            // Nor is it an outage: no fallback is asked, and the list is not looked at.
            let request = Request { fallback: vec!["other".into()], ..with_picture("m") };
            let mut sink = Collect::default();
            let e = g.complete(&request, &mut sink).await.expect_err("refused");
            assert!(e.refuses_pictures() && e.takes_no_pictures(), "{status}: {e}");
            assert!(sink.notices.is_empty(), "{:?}", sink.notices);
            assert_eq!(g.sees_pictures("m"), Sight::Refused);
            g.complete(&request, &mut sink).await.expect("answers without them");
            assert_eq!(*seen.lock().expect("lock"), [("m".to_string(), true), ("m".to_string(), false)], "{status}");
            let all = server.received_requests().await.expect("kept");
            assert!(all[1].body_json::<Value>().expect("json").to_string().contains(crate::pictures::REFUSED));
            // Another list is another engine.
            g.with_levels(vec![listed("m", false)]);
            assert_eq!(g.sees_pictures("m"), Sight::Refused, "the first list taken");
            g.with_levels(vec![listed("m", true)]);
            assert_eq!(g.sees_pictures("m"), Sight::Sees);
        }
    }

    #[tokio::test]
    async fn one_picture_refused_is_not_the_models_blindness() {
        for (status, words) in [
            (413, "Request Entity Too Large"),
            (400, "messages.0.content.1.image.source.base64: image exceeds 5 MB maximum"),
            (500, "Failed to load image or audio file"),
            (400, "At most 1 image(s) may be provided in one prompt."),
        ] {
            let (server, seen) = sighted(move |_, _| refusal(status, words)).await;
            let g = gateway(&server);
            let e = g.complete(&with_picture("m"), &mut Quiet).await.expect_err("refused");
            assert!(e.refuses_pictures() && !e.takes_no_pictures(), "{e}");
            assert_eq!(seen.lock().expect("lock").len(), 1, "asked once: {words}");
            assert_eq!(g.sees_pictures("m"), Sight::Unsaid, "{words}");
        }
    }

    #[tokio::test]
    async fn a_refusal_said_in_the_stream_is_not_waited_out() {
        for error in [
            serde_json::json!({"error": {"code": 500, "type": "server_error", "message": NO_PROJECTOR}}),
            serde_json::json!({"error": {"code": "500", "type": "internal_error", "message": NO_PROJECTOR}}),
        ] {
            let (server, seen) = sighted(move |_, _| {
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse(&[&error.to_string()]))
            })
            .await;
            let g = gateway(&server);
            let e = g.complete(&with_picture("m"), &mut Quiet).await.expect_err("refused");
            assert!(e.takes_no_pictures(), "{e}");
            assert_eq!(seen.lock().expect("lock").len(), 1);
            assert_eq!(g.sees_pictures("m"), Sight::Refused);
        }
    }

    #[tokio::test]
    async fn an_outage_said_in_the_stream_that_names_an_image_is_waited_out_with_the_pictures() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let (server, seen) = sighted(move |_, _| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0 {
                return fine();
            }
            let error = serde_json::json!({"error": {"code": 503, "type": "server_error",
                "message": "The server is overloaded. Received Model Group=qwen-image"}});
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse(&[&error.to_string()]))
        })
        .await;
        let g = gateway(&server);
        g.complete(&with_picture("m"), &mut Quiet).await.expect("answers after it");
        assert_eq!(*seen.lock().expect("lock"), [("m".to_string(), true), ("m".to_string(), true)]);
        assert_eq!(g.sees_pictures("m"), Sight::Sees);
    }

    #[tokio::test]
    async fn anthropics_shape_of_a_refusal_is_known() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"type": "error",
                "error": {"type": "invalid_request_error", "message": "'old' does not support image input."}})))
            .mount(&server)
            .await;
        let (p, _) = provider("theirs", &server, None);
        let p = Provider { kind: Kind::Anthropic, ..p };
        let g = Gateway::standalone(vec![(p, Secret::new("k"))], None).expect("gateway");
        let e = g.complete(&with_picture("theirs:old"), &mut Quiet).await.expect_err("refused");
        assert!(e.takes_no_pictures(), "{e}");
        assert_eq!(g.sees_pictures("theirs:old"), Sight::Refused);
        assert_eq!(g.sees_pictures("old"), Sight::Unsaid, "that server's model of the name, no other");
    }

    #[tokio::test]
    async fn a_refusal_that_may_be_of_a_results_picture_alone_teaches_nothing_of_the_model() {
        let shown = |inside: bool| {
            let (mut asked, mut result) = (Message::assistant(""), Message::tool("c1", "x.png"));
            asked.tool_calls = vec![ToolCall { id: "c1".into(), name: "read_file".into(), arguments: "{}".into() }];
            let mut person = Message::user("this?");
            let holds = if inside { &mut result } else { &mut person };
            holds.images = vec!["data:image/png;base64,AAAA".into()];
            vec![person, asked, result]
        };
        let large = "messages.2.content.0.tool_result.content.1.image.source.base64: image exceeds 5 MB maximum";
        for (words, inside, learned, results) in [
            ("messages.2.content.0.tool_result.content must be a string", true, Sight::Unsaid, false),
            ("tool_result does not support image content", true, Sight::Unsaid, false),
            // One picture's fault says nothing of the next result's.
            (large, true, Sight::Unsaid, true),
            ("'old' does not support image input.", true, Sight::Refused, true),
            ("messages.0.content must be a string", false, Sight::Refused, true),
        ] {
            let server = MockServer::start().await;
            Mock::given(path("/v1/messages"))
                .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"type": "error",
                    "error": {"type": "invalid_request_error", "message": words}})))
                .mount(&server)
                .await;
            let (p, _) = provider("theirs", &server, None);
            let p = Provider { kind: Kind::Anthropic, ..p };
            let g = Gateway::standalone(vec![(p, Secret::new("k"))], None).expect("gateway");
            let request = Request { model: "theirs:old".into(), messages: shown(inside), ..Default::default() };
            let e = g.complete(&request, &mut Quiet).await.expect_err("refused");
            assert!(e.refuses_pictures(), "asked again without them either way: {e}");
            assert_eq!(g.sees_pictures("theirs:old"), learned, "{words}");
            // What is of a result's alone is known of the results from then on, and the person's are sent.
            assert_eq!(g.takes_tool_pictures("theirs:old"), results, "{words}");
        }
        // As OpenAI's shape has it, a step's pictures are a message as a person's are: the words are about them.
        let (server, _) =
            sighted(|_, holds| if holds { refusal(400, "messages[3].content must be a string") } else { fine() }).await;
        let g = gateway(&server);
        let request = Request { model: "m".into(), messages: shown(true), ..Default::default() };
        g.complete(&request, &mut Quiet).await.expect_err("refused");
        assert_eq!(g.sees_pictures("m"), Sight::Refused);
    }

    /// A person's picture, then a step whose result shows one.
    fn with_a_tools_picture(model: &str) -> Request {
        let mut r = with_picture(model);
        let (mut asked, mut result) = (Message::assistant(""), Message::tool("c1", "x.png"));
        asked.tool_calls = vec![ToolCall { id: "c1".into(), name: "read_file".into(), arguments: "{}".into() }];
        result.images = vec!["data:image/png;base64,BBBB".into()];
        r.messages.extend([asked, result]);
        r
    }

    const STRICT: &str =
        "After the optional system message, conversation roles must alternate user/assistant/user/assistant/...";

    #[tokio::test]
    async fn a_template_that_takes_no_message_after_a_result_is_asked_once_and_keeps_the_persons_pictures() {
        // llama.cpp says a template's refusal with a 500, vLLM with a 400.
        for status in [500, 400] {
            let server = MockServer::start().await;
            Mock::given(path("/v1/chat/completions"))
                .respond_with(move |r: &wiremock::Request| {
                    let body: Value = serde_json::from_slice(&r.body).expect("json");
                    if step_pictures(&body) { refusal(status, STRICT) } else { fine() }
                })
                .mount(&server)
                .await;
            let g = gateway(&server);
            let request = Request { fallback: vec!["other".into()], ..with_a_tools_picture("m") };
            let e = g.complete(&request, &mut Quiet).await.expect_err("refused");
            assert!(e.refuses_tool_pictures() && e.refuses_pictures() && !e.takes_no_pictures(), "{status}: {e}");
            assert_eq!(server.received_requests().await.expect("kept").len(), 1, "no outage, no other model");
            assert!(g.sees_pictures("m").sent() && !g.takes_tool_pictures("m"));
            g.complete(&request, &mut Quiet).await.expect("answers");
            let all = server.received_requests().await.expect("kept");
            let sent = all[1].body_json::<Value>().expect("json").to_string();
            assert!(sent.contains("base64,AAAA") && !sent.contains("base64,BBBB"), "the person's goes: {sent}");
            assert!(sent.contains(crate::pictures::RESULT_UNTAKEN), "{sent}");
            assert_eq!(g.sees_pictures("m"), Sight::Sees);
            // Chosen again by the person, it is found out anew.
            g.ask_pictures_anew("m");
            assert!(g.takes_tool_pictures("m") && g.sees_pictures("m") == Sight::Unsaid);
        }
        // The same words where the request held no such message are no word on pictures.
        let (server, _) = sighted(|_, _| refusal(400, STRICT)).await;
        let g = gateway(&server);
        let e = g.complete(&with_picture("m"), &mut Quiet).await.expect_err("refused");
        assert!(!e.refuses_pictures() && g.takes_tool_pictures("m"), "{e}");
    }

    #[tokio::test]
    async fn what_is_refused_without_the_pictures_too_was_not_refused_for_them() {
        // A server that says of every request what others say of a picture.
        // Asked again as it was, or as the turn asks again: with the pictures named already.
        for (words, named) in [("messages[1].content must be a string", false), (STRICT, false), (STRICT, true)]
            .into_iter()
            .chain([("messages[1].content must be a string", true)])
        {
            let (server, _) = sighted(move |_, _| refusal(400, words)).await;
            let g = gateway(&server);
            let mut request = with_a_tools_picture("m");
            g.complete(&request, &mut Quiet).await.expect_err("refused");
            assert!(!g.sees_pictures("m").sent() || !g.takes_tool_pictures("m"), "taken for the pictures: {words}");
            if named && g.sees_pictures("m").sent() {
                crate::pictures::leave_out_results(&mut request.messages);
            } else if named {
                crate::pictures::leave_out(&mut request.messages);
            }
            g.complete(&request, &mut Quiet).await.expect_err("refused again");
            let sent = server.received_requests().await.expect("kept");
            let last = sent[1].body_json::<Value>().expect("json");
            assert!(sent.len() == 2 && !step_pictures(&last), "asked without what was taken for the cause: {words}");
            assert!(g.sees_pictures("m").sent() && g.takes_tool_pictures("m"), "nothing is known of them: {words}");
        }
    }

    #[tokio::test]
    async fn a_fallback_that_takes_no_pictures_answers_without_them_where_the_requests_own_model_is_gone() {
        let (server, seen) = sighted(|model, holds| match (model, holds) {
            ("m", _) => refusal(404, "The model `m` does not exist"),
            (_, true) => refusal(400, "small is not a multimodal model"),
            _ => fine(),
        })
        .await;
        let g = gateway(&server);
        let mut sink = Collect::default();
        let request = Request { fallback: vec!["small".into()], ..with_picture("m") };
        g.complete(&request, &mut sink).await.expect("answers");
        let small = |holds| ("small".to_string(), holds);
        assert_eq!(*seen.lock().expect("lock"), [("m".to_string(), true), small(true), small(false)]);
        assert!(sink.notices.last().is_some_and(|n| n.starts_with("small refused the pictures")), "{:?}", sink.notices);
        assert_eq!(g.sees_pictures("m"), Sight::Unsaid);
        // A preference is passed over for the next, and does not rest: it answered.
        let brief = Request { brief: true, fallback: vec!["m".into()], ..with_picture("small2") };
        let _ = g.complete(&brief, &mut sink).await;
        assert!(!g.resting("small2"));
        assert_eq!(seen.lock().expect("lock").last(), Some(&("m".to_string(), true)));
    }

    #[test]
    fn a_model_is_known_to_see_or_not_from_the_list_and_nothing_is_said_of_the_rest() {
        let g = Gateway::new("http://127.0.0.1:9", Secret::new("k"), None).expect("gateway");
        let model = |id: &str, vision: bool, vision_unsaid: bool| ModelInfo {
            id: id.into(),
            vision,
            vision_unsaid,
            ..Default::default()
        };
        g.with_levels(vec![model("sees", true, false), model("blind", false, false), model("new", false, true)]);
        let copy = g.clone();
        assert_eq!(
            ["sees", "blind", "new", "other"].map(|m| copy.sees_pictures(m)),
            [Sight::Sees, Sight::ListedNot, Sight::Unsaid, Sight::Unsaid]
        );
    }

    #[tokio::test]
    async fn arenas_presets_are_its_models_levels_and_default_sends_its_default_level() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"data": [{"id": "qwen"}, {"id": "plain"}]})),
            )
            .mount(&server)
            .await;
        Mock::given(path("/v1/model/info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"model_name": "plain", "model_info": {"supports_reasoning": false}}
            ]})))
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(sse(&[
                    r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                    "[DONE]",
                ])),
            )
            .mount(&server)
            .await;
        let mut g = gateway(&server);
        let config = serde_json::json!({"presets": [{"level": "xhigh", "label": "Deep think"},
            {"level": "medium", "label": "Balanced"}, {"level": "off", "label": "No thinking"}],
            "defaultThinking": "medium"});
        g.set_arena_thinking(crate::thinking::Arena::from_config(&config));
        let models = g.models().await.expect("models");
        let levels = models[0].thinking_levels.as_ref().expect("said");
        assert_eq!(crate::thinking::words(levels), ["xhigh", "medium", "off"]);
        assert_eq!(levels[1].label, "Balanced");
        assert_eq!(models[0].default_thinking.as_deref(), Some("medium"));
        assert_eq!(models[1].thinking_levels, Some(vec![]), "a model that does not think has none");
        let mut req = Request { model: "qwen".into(), messages: vec![Message::user("hi")], ..Default::default() };
        g.complete(&req, &mut Quiet).await.expect("completes");
        req.thinking = Thinking::Level("xhigh".into());
        g.complete(&req, &mut Quiet).await.expect("completes");
        g.set_arena_thinking(None);
        req.thinking = Thinking::Default;
        g.complete(&req, &mut Quiet).await.expect("completes");
        let sent: Vec<Value> = server
            .received_requests()
            .await
            .expect("kept")
            .into_iter()
            .filter(|r| r.url.path() == "/v1/chat/completions")
            .map(|r| serde_json::from_slice(&r.body).expect("json"))
            .collect();
        assert_eq!(sent[0]["chat_template_kwargs"], serde_json::json!({"reasoning_effort": "medium"}));
        assert_eq!(sent[1]["chat_template_kwargs"], serde_json::json!({"reasoning_effort": "xhigh"}));
        assert!(sent[2].get("chat_template_kwargs").is_none(), "no default said: the model's own");
    }

    /// A gateway that answers its first request only once the other has one too; each later one at once.
    async fn waits_for_the_other(body: &'static str, both: std::sync::Arc<tokio::sync::Barrier>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = format!("http://{}", listener.local_addr().expect("address"));
        let first = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        tokio::spawn(async move {
            while let Ok((mut c, _)) = listener.accept().await {
                let (both, first) = (both.clone(), first.clone());
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match c.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        both.wait().await;
                    }
                    let listing = got.starts_with(b"GET /v1/models ");
                    let (status, body) = if listing { ("200 OK", body) } else { ("404 Not Found", "{}") };
                    let reply = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = c.write_all(reply.as_bytes()).await;
                });
            }
        });
        at
    }

    #[tokio::test]
    async fn models_asks_arena_and_each_provider_at_once() {
        let both = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let arena = waits_for_the_other(r#"{"data": [{"id": "qwen"}]}"#, both.clone()).await;
        let theirs = waits_for_the_other(r#"{"data": [{"id": "m1"}]}"#, both).await;
        let mut g = Gateway::new(&arena, Secret::new("sk-test"), None).expect("gateway");
        let local = Provider::parse("local", &serde_json::json!({"kind": "openai", "url": theirs})).expect("provider");
        g.set_providers(vec![(local, Secret::new("sk-local"))]);
        // Asked one after the other, the provider would wait for Arena's request for good (its own 20 s).
        let models = tokio::time::timeout(Duration::from_secs(10), g.models())
            .await
            .expect("both asked at once")
            .expect("models");
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["qwen", "local:m1"]);
        // A server of one's own that does not say how it takes a level is offered none (it would drop it).
        assert_eq!(models[1].thinking_levels, Some(vec![]));
    }

    #[tokio::test]
    async fn streams_text_thinking_and_tool_calls() {
        let server = MockServer::start().await;
        let body = sse(&[
            r#"{"choices":[{"delta":{"reasoning_content":"Look "}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_content":"first."}}]}"#,
            r#"{"choices":[{"delta":{"content":"Reading."}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_","arguments":"{\"pa"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"file","arguments":"th\":\"a.rs\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":20,"prompt_tokens_details":{"cached_tokens":80}}}"#,
            "[DONE]",
        ]);
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer sk-test"))
            .and(body_partial_json(serde_json::json!({"stream": true, "stream_options": {"include_usage": true}})))
            .respond_with(
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(body),
            )
            .mount(&server)
            .await;
        let mut sink = Collect::default();
        let req = Request { model: "qwen".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let c = gateway(&server).complete(&req, &mut sink).await.expect("completes");
        assert_eq!(sink.text, "Reading.");
        assert_eq!(sink.reasoning, "Look first.");
        assert_eq!(c.finish, Finish::ToolCalls);
        assert_eq!(
            c.message.tool_calls,
            vec![ToolCall { id: "c1".into(), name: "read_file".into(), arguments: r#"{"path":"a.rs"}"#.into() }]
        );
        assert_eq!(c.usage, Usage { prompt: 100, cached: 80, completion: 20, reasoning: 0 });
    }

    #[tokio::test]
    async fn a_held_gateway_asks_none_of_arenas_models_and_its_clones_are_held_too() {
        let server = MockServer::start().await;
        let mine = MockServer::start().await;
        let g = {
            let mut g = gateway(&server);
            let local =
                Provider::parse("local", &serde_json::json!({"kind": "openai", "url": mine.uri()})).expect("provider");
            g.set_providers(vec![(local, Secret::new("sk-local"))]);
            g
        };
        let clone = g.clone();
        g.hold(Some("Pick a project first.".into()));
        assert_eq!(clone.held_for("qwen").as_deref(), Some("Pick a project first."));
        assert_eq!(clone.held_for("local:m1"), None, "the person's own providers are not held");
        let req = Request { model: "qwen".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let err = clone.complete(&req, &mut Collect::default()).await.expect_err("held");
        assert_eq!(err.to_string(), "Pick a project first.");
        let err = clone.fill("qwen", "a.rs", "fn ", "", &[]).await.expect_err("held");
        assert_eq!(err.to_string(), "Pick a project first.");
        assert!(server.received_requests().await.unwrap_or_default().is_empty(), "nothing went to Arena");
        g.hold(None);
        assert_eq!(clone.held_for("qwen"), None);
    }

    #[tokio::test]
    async fn calls_named_no_id_take_ids_of_their_own_in_every_completion() {
        let server = MockServer::start().await;
        let body = sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"grep","arguments":"{}"}},{"index":1,"function":{"name":"edit_file","arguments":"{}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            "[DONE]",
        ]);
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(body),
            )
            .mount(&server)
            .await;
        let req = Request { model: "qwen".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let mut ids = Vec::new();
        for _ in 0..2 {
            let c = gateway(&server).complete(&req, &mut Collect::default()).await.expect("completes");
            ids.extend(c.message.tool_calls.into_iter().map(|t| t.id));
        }
        // Two completions' first and second calls: four ids, none the same as another.
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|id| !id.is_empty()));
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 4, "{ids:?}");
    }

    #[test]
    fn usage_read_in_openais_shape() {
        let u = serde_json::json!({"prompt_tokens": 1200, "completion_tokens": 300,
            "prompt_tokens_details": {"cached_tokens": 1024}, "completion_tokens_details": {"reasoning_tokens": 120}});
        assert_eq!(read_usage(&u), Usage { prompt: 1200, cached: 1024, completion: 300, reasoning: 120 });
        assert_eq!(Said::of(&u), Said { cached: true, reasoning: true });
    }

    #[test]
    fn usage_read_in_deepseeks_shape() {
        let u = serde_json::json!({"prompt_tokens": 1200, "completion_tokens": 300, "prompt_cache_hit_tokens": 1024,
            "prompt_cache_miss_tokens": 176, "completion_tokens_details": {"reasoning_tokens": 120}});
        assert_eq!(read_usage(&u), Usage { prompt: 1200, cached: 1024, completion: 300, reasoning: 120 });
        // OpenAI's field, when both are there, is the one read.
        let both = serde_json::json!({"prompt_tokens": 10, "prompt_cache_hit_tokens": 4, "prompt_tokens_details": {"cached_tokens": 6}});
        assert_eq!(read_usage(&both).cached, 6);
    }

    #[test]
    fn usage_that_says_no_cache_is_not_a_cache_of_none() {
        let u = serde_json::json!({"prompt_tokens": 50, "completion_tokens": 5});
        assert_eq!(read_usage(&u), Usage { prompt: 50, cached: 0, completion: 5, reasoning: 0 });
        assert_eq!(Said::of(&u), Said::default());
        let zero = serde_json::json!({"prompt_tokens": 50, "prompt_cache_hit_tokens": 0});
        assert_eq!(Said::of(&zero), Said { cached: true, reasoning: false });
    }

    #[tokio::test]
    async fn the_usage_log_has_a_line_per_request_and_no_words() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"content":"the secret answer"},"finish_reason":"stop"}]}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":900,"completion_tokens":7,"prompt_cache_hit_tokens":768}}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("usage.jsonl");
        let mut g = gateway(&server);
        g.usage_log = Some(log.clone());
        g.session = Some("s-1".into());
        let tool = crate::ToolDef {
            name: "read_file".into(),
            description: "Reads".into(),
            parameters: serde_json::json!({"type": "object"}),
        };
        let main = Request {
            model: "m".into(),
            messages: vec![Message::user("the person's words")],
            tools: vec![tool],
            ..Default::default()
        };
        let main = Request { what: Some("turn"), ..main };
        let summary = Request { tool_choice: Some("none".into()), thinking: Thinking::Off, ..main.clone() };
        let side = Request { model: "m".into(), messages: vec![Message::user("a title")], ..Default::default() };
        for r in [&main, &summary] {
            g.complete(r, &mut Quiet).await.expect("completes");
        }
        g.agent = Some("sub-7".into());
        g.complete(&side, &mut Quiet).await.expect("completes");
        let text = std::fs::read_to_string(&log).expect("log");
        assert!(!text.contains("words") && !text.contains("secret") && !text.contains("sk-test"), "{text}");
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("a JSON line")).collect();
        let purposes: Vec<&str> = lines.iter().map(|l| l["purpose"].as_str().unwrap_or("")).collect();
        assert_eq!(purposes, ["main", "summary", "side"]);
        let l = &lines[0];
        assert_eq!(
            (l["model"].as_str(), l["prompt"].as_u64(), l["cached"].as_u64()),
            (Some("m"), Some(900), Some(768))
        );
        assert_eq!((l["completion"].as_u64(), l["finish"].as_str()), (Some(7), Some("stop")));
        assert!(l["reasoning"].is_null(), "not said, so not 0: {l}");
        assert_eq!(l["bytes"].as_u64(), Some(serde_json::to_vec(&main.to_wire()).expect("bytes").len() as u64));
        assert!(l["time"].as_u64().is_some_and(|t| t > 1_700_000_000_000));
        assert_eq!(
            (l["system_bytes"].as_u64(), l["tools"].as_u64(), l["messages"].as_u64()),
            (Some(0), Some(1), Some(1))
        );
        let tools = serde_json::to_vec(&main.to_wire()["tools"]).expect("bytes").len() as u64;
        assert_eq!(l["tools_bytes"].as_u64(), Some(tools));
        assert_eq!((l["what"].as_str(), l["session"].as_str()), (Some("turn"), Some("s-1")));
        assert!(l["agent"].is_null() && l["think"].is_null() && l["choice"].is_null(), "{l}");
        assert_eq!((lines[1]["think"].as_str(), lines[1]["choice"].as_str()), (Some("off"), Some("none")));
        let skipped = Request { thinking: Thinking::parse("high"), zero_thinking_budget: true, ..main.clone() };
        g.complete(&skipped, &mut Quiet).await.expect("completes");
        let last: Value =
            serde_json::from_str(std::fs::read_to_string(&log).expect("log").lines().last().expect("a line"))
                .expect("json");
        assert_eq!(last["think"], "budget0");
        assert_eq!(think_word(&Thinking::parse("my own words")), Some("other"));
        assert_eq!(think_word(&Thinking::parse("high")), Some("high"));
        assert!(lines[2]["what"].is_null(), "{}", lines[2]);
        assert_eq!(lines[2]["agent"].as_str(), Some("sub-7"));
        assert_eq!((l["reread"].as_u64(), l["thought_chars"].as_u64()), (Some(132), Some(0)));
        let (ms, first) = (l["ms"].as_u64().expect("ms"), l["first_ms"].as_u64().expect("first_ms"));
        assert!(ms >= first, "{l}");
        assert_eq!((l["tries"].as_u64(), l["waited_ms"].is_u64()), (Some(0), true));
    }

    #[tokio::test]
    async fn a_call_leaves_its_speed_for_its_session_and_a_subagents_call_leaves_none() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(sse(&[
                        r#"{"choices":[{"delta":{"reasoning_content":"hm"}}]}"#,
                        r#"{"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}"#,
                        r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":40,"completion_tokens_details":{"reasoning_tokens":5}}}"#,
                        "[DONE]",
                    ]))
                    .set_delay(Duration::from_millis(60)),
            )
            .mount(&server)
            .await;
        let mut g = gateway(&server);
        g.session = Some("timing-s-1".into());
        let r = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        g.complete(&r, &mut Quiet).await.expect("completes");
        g.agent = Some("sub-1".into());
        g.complete(&r, &mut Quiet).await.expect("completes");
        let t = crate::metrics::take("timing-s-1");
        assert_eq!((t.calls, t.gen_tokens, t.think_tokens, t.retries), (1, 40, 5, 0));
        assert!(t.first_ms >= 60, "{t:?}");
    }

    #[tokio::test]
    async fn the_usage_log_counts_the_thinking_and_keeps_none_of_it() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"reasoning_content":"héllo "}}]}"#,
                r#"{"choices":[{"delta":{"reasoning_content":"pondering"}}]}"#,
                r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":50,"completion_tokens":5}}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("usage.jsonl");
        let mut g = gateway(&server);
        g.usage_log = Some(log.clone());
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        g.complete(&req, &mut Quiet).await.expect("completes");
        let text = std::fs::read_to_string(&log).expect("log");
        assert!(!text.contains("pondering") && !text.contains("llo"), "{text}");
        let l: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        assert_eq!(l["thought_chars"].as_u64(), Some(15), "characters, not bytes: {l}");
        assert!(l["cached"].is_null() && l["reread"].is_null(), "not said, so not 0: {l}");
        assert_eq!((l["tries"].as_u64(), l["waited_ms"].is_u64()), (Some(1), true));
    }

    #[tokio::test]
    async fn what_the_usage_log_is_told_is_never_sent() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let plain = Request {
            model: "m".into(),
            messages: vec![Message::system("s"), Message::user("hi")],
            thinking: Thinking::Off,
            max_tokens: Some(10),
            tags: vec!["chat:1".into()],
            ..Default::default()
        };
        let labelled = Request { what: Some("turn"), ..plain.clone() };
        assert_eq!(plain.to_wire(), labelled.to_wire());
        let dir = tempfile::tempdir().expect("temp");
        let mut g = gateway(&server);
        g.complete(&plain, &mut Quiet).await.expect("completes");
        g.usage_log = Some(dir.path().join("usage.jsonl"));
        g.session = Some("s-1".into());
        g.agent = Some("sub-7".into());
        g.complete(&labelled, &mut Quiet).await.expect("completes");
        let sent = server.received_requests().await.expect("recorded");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].body, sent[1].body);
    }

    #[tokio::test]
    async fn a_gateway_briefly_away_is_tried_again() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(2)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let mut sink = Collect::default();
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let c = gateway(&server).complete(&req, &mut sink).await.expect("completes");
        assert_eq!(c.message.content, "ok");
        assert_eq!(sink.notices.len(), 2);
    }

    /// One request's answer, as the engine streams it, for a request that carries `tools` (each a name).
    async fn answered(content: &str, finish: &str, tools: &[&str], choice: Option<&str>) -> Completion {
        let server = MockServer::start().await;
        let event = serde_json::json!({"choices": [{"delta": {"content": content}, "finish_reason": finish}]});
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[&event.to_string(), "[DONE]"])))
            .mount(&server)
            .await;
        let tools = tools
            .iter()
            .map(|n| crate::ToolDef {
                name: n.to_string(),
                description: String::new(),
                parameters: serde_json::json!({}),
            })
            .collect();
        let req = Request {
            model: "m".into(),
            messages: vec![Message::user("hi")],
            tools,
            tool_choice: choice.map(str::to_string),
            ..Default::default()
        };
        gateway(&server).complete(&req, &mut Quiet).await.expect("completes")
    }

    const HERMES: &str =
        "Reading.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>";

    #[tokio::test]
    async fn a_call_written_as_text_at_the_end_of_a_stopped_answer_is_a_call() {
        let c = answered(HERMES, "stop", &["read_file"], None).await;
        assert_eq!(c.finish, Finish::ToolCalls);
        assert_eq!(c.message.content, "Reading.");
        assert_eq!(c.message.tool_calls.len(), 1);
        assert_eq!(c.message.tool_calls[0].name, "read_file");
        assert!(c.message.tool_calls[0].id.starts_with("call_"));
        assert_eq!(c.message.tool_calls[0].arguments, r#"{"path":"a.rs"}"#);
    }

    #[tokio::test]
    async fn a_call_written_as_text_is_left_alone_where_it_must_not_run() {
        // Cut at the output limit: the markup may be half of what the model meant.
        let c = answered(HERMES, "length", &["read_file"], None).await;
        assert_eq!((c.finish, c.message.tool_calls.len(), c.message.content.as_str()), (Finish::Length, 0, HERMES));
        // No tools in the request, or the tools offered but not to be called (a summary).
        for (tools, choice) in [(&[][..], None), (&["read_file"][..], Some("none"))] {
            let c = answered(HERMES, "stop", tools, choice).await;
            assert_eq!((c.finish, c.message.tool_calls.len(), c.message.content.as_str()), (Finish::Stop, 0, HERMES));
        }
        // A name the request did not carry.
        let c = answered(HERMES, "stop", &["write_file"], None).await;
        assert!(c.message.tool_calls.is_empty());
        // The answer quotes the markup in the middle of prose, and shows it in a listing: both stay words.
        for quoted in [
            "The engine reads <tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}</tool_call> and runs it, so mind the format.",
            "tools.md:\n<tool_call>\n<function=read_file>\n<parameter=path>\nx\n</parameter>\n</function>\n</tool_call>\nEnd of the file.",
            "```\n<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>\n```",
        ] {
            let c = answered(quoted, "stop", &["read_file"], None).await;
            assert_eq!((c.finish, c.message.tool_calls.len(), c.message.content.as_str()), (Finish::Stop, 0, quoted));
        }
    }

    #[tokio::test]
    async fn structured_calls_win_over_markup_in_the_text() {
        let server = MockServer::start().await;
        let e = serde_json::json!({"choices": [{"delta": {"content": HERMES, "tool_calls": [{"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"path\":\"b\"}"}}]}, "finish_reason": "stop"}]});
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[&e.to_string(), "[DONE]"])))
            .mount(&server)
            .await;
        let tools = vec![crate::ToolDef {
            name: "read_file".into(),
            description: String::new(),
            parameters: serde_json::json!({}),
        }];
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], tools, ..Default::default() };
        let c = gateway(&server).complete(&req, &mut Quiet).await.expect("completes");
        assert_eq!(c.message.tool_calls.len(), 1);
        assert_eq!(c.message.tool_calls[0].id, "c1");
        assert_eq!(c.message.content, HERMES);
    }

    fn ok_answer() -> ResponseTemplate {
        ResponseTemplate::new(200)
            .set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#, "[DONE]"]))
    }

    fn hi() -> Request {
        Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() }
    }

    /// A gateway whose waits are noted, not waited.
    fn unwaiting(server: &str) -> (Gateway, std::sync::Arc<std::sync::Mutex<Vec<Duration>>>) {
        let mut g = Gateway::new(server, Secret::new("sk-test"), None).expect("gateway");
        let slept = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        g.slept = Some(slept.clone());
        (g, slept)
    }

    /// Away `times` times with `status`, then it answers.
    async fn away(status: u16, times: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status))
            .up_to_n_times(times)
            .mount(&server)
            .await;
        let body = sse(&[r#"{"choices":[{"delta":{"content":"back"},"finish_reason":"stop"}]}"#, "[DONE]"]);
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        server
    }

    fn ask() -> Request {
        Request { model: "m".into(), messages: vec![crate::types::Message::user("hi")], ..Default::default() }
    }

    #[tokio::test]
    async fn an_unattended_run_waits_through_an_outage_of_several_minutes() {
        for status in [502u16, 503, 504] {
            let server = away(status, 12).await;
            let (mut g, slept) = unwaiting(&server.uri());
            g.unattended_wait = Duration::from_secs(600);
            g.unattended();
            let mut sink = Collect::default();
            let c = g.complete(&ask(), &mut sink).await.expect("back");
            assert_eq!(c.message.content, "back");
            let slept = slept.lock().expect("slept").clone();
            assert_eq!(slept.len(), 12);
            assert!(slept.iter().all(|w| *w <= RETRY_CAP), "{slept:?}");
            assert!(slept.iter().sum::<Duration>() > Duration::from_secs(6 * 60), "{slept:?}");
            let said = &sink.notices[0];
            assert!(
                said.starts_with(&format!("the gateway answered {status} ("))
                    && said.contains("): waiting for the gateway, trying again in ")
                    && said.ends_with(" (0 s of at most 600 s waited; Ctrl+C or Stop ends the wait)"),
                "{said}"
            );
        }
    }

    #[tokio::test]
    async fn a_server_made_ready_answers_the_question_over_the_same_connection_and_is_asked_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // A server that keeps its connections: each request by the number of its connection and its first line.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        let seen: std::sync::Arc<std::sync::Mutex<Vec<(usize, String)>>> = Default::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            for n in 0.. {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let kept = kept.clone();
                tokio::spawn(async move {
                    let mut had = String::new();
                    let mut buf = [0_u8; 4096];
                    while let Ok(got @ 1..) = s.read(&mut buf).await {
                        had.push_str(&String::from_utf8_lossy(&buf[..got]));
                        let Some(end) = had.find("\r\n\r\n") else { continue };
                        let length = had.to_ascii_lowercase().lines().find_map(|l| {
                            l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
                        });
                        if had.len() < end + 4 + length.unwrap_or(0) {
                            continue;
                        }
                        let first = had.lines().next().unwrap_or("").to_string();
                        had.clear();
                        let (kind, body) = if first.starts_with("GET") {
                            ("application/json", "{\"data\":[]}".to_string())
                        } else {
                            let one = serde_json::json!({"choices": [{"delta": {"content": "Yes."}, "finish_reason": "stop"}]});
                            ("text/event-stream", format!("data: {one}\n\ndata: [DONE]\n\n"))
                        };
                        kept.lock().expect("kept").push((n, first));
                        let head = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\r\n",
                            body.len()
                        );
                        let _ = s.write_all(format!("{head}{body}").as_bytes()).await;
                    }
                });
            }
        });
        let g = Gateway::new(&base, Secret::new("sk-test"), None).expect("gateway");
        g.warm("m").await;
        // A copy of it knows that the server was asked.
        g.clone().warm("m").await;
        let ask = Request {
            model: "m".into(),
            messages: vec![Message::user("Hello")],
            what: Some("quick"),
            ..Default::default()
        };
        g.complete(&ask, &mut Quiet).await.expect("answered");
        let seen = seen.lock().expect("seen").clone();
        assert_eq!(
            seen,
            [(0, "GET /v1/models HTTP/1.1".to_string()), (0, "POST /v1/chat/completions HTTP/1.1".to_string())]
        );
    }

    #[tokio::test]
    async fn a_refused_connection_is_waited_for_until_the_time_is_up_and_says_so() {
        // A port nothing listens on. Not one bound and let go: a test's server running beside this one may take it.
        let (mut g, slept) = unwaiting("http://127.0.0.1:9");
        g.outage_wait = Duration::from_secs(600);
        let mut sink = Collect::default();
        let e = g.complete(&ask(), &mut sink).await.expect_err("never back");
        assert!(e.passes_with_time(), "a run that persists waits longer still: {e:?}");
        let e = e.to_string();
        assert!(
            e.starts_with("the gateway could not be reached (") && e.ends_with(", and still after waiting 600 s"),
            "{e}"
        );
        let total: Duration = slept.lock().expect("slept").iter().sum();
        assert_eq!(total.as_secs(), 600);
        assert!(sink.notices.iter().all(|n| n.contains("waiting for the gateway")), "{:?}", sink.notices);
    }

    #[test]
    fn only_a_failure_that_time_may_cure_passes_with_time() {
        let status = |status| LlmError::Status { status, message: "m".into() };
        for e in [LlmError::Away("away".into()), LlmError::Stalled(900), status(503), status(429), status(408)] {
            assert!(e.passes_with_time(), "{e:?}");
        }
        let refused = LlmError::Refused("Arena's safeguards refused the request".into());
        let quota = LlmError::Away(
            "the gateway answered 429 (You exceeded your current quota, please check your plan and billing details.), and still after 5 tries".into(),
        );
        assert!(!quota.passes_with_time());
        for e in [LlmError::Key, refused, status(400), status(403), LlmError::Parse("bad".into())] {
            assert!(!e.passes_with_time(), "{e:?}");
        }
    }

    #[tokio::test]
    async fn without_a_wait_the_tries_are_as_before_and_other_failures_never_wait_longer() {
        // A chat: five tries, and the notices as they were.
        let server = away(503, 6).await;
        let (g, slept) = unwaiting(&server.uri());
        let mut sink = Collect::default();
        let e = g.complete(&ask(), &mut sink).await.expect_err("gave up").to_string();
        assert!(e.ends_with("and still after 5 tries"), "{e}");
        assert_eq!(slept.lock().expect("slept").len(), 5);
        assert!(sink.notices[4].ends_with(" s (5 of 5)"), "{:?}", sink.notices);
        // Unattended, a limit, an overload or a server error is waited through as an outage is.
        for status in [500u16, 529, 429] {
            let server = away(status, 6).await;
            let (mut g, slept) = unwaiting(&server.uri());
            g.outage_wait = Duration::from_secs(600);
            let r = g.complete(&ask(), &mut Quiet).await;
            assert!(r.is_ok(), "{status}: {r:?}");
            assert!(slept.lock().expect("slept").len() >= 6);
        }
    }

    #[tokio::test]
    async fn a_request_on_the_side_is_not_waited_for_through_a_server_error_or_a_limit() {
        for what in ["summary", "second-reading", "side"] {
            let server = away(500, 6).await;
            let (mut g, slept) = unwaiting(&server.uri());
            g.outage_wait = Duration::from_secs(600);
            let mut r = ask();
            r.what = Some(what);
            let e = g.complete(&r, &mut Quiet).await.expect_err("gave up").to_string();
            assert!(e.ends_with("and still after 5 tries"), "{what}: {e}");
            assert_eq!(slept.lock().expect("slept").len(), 5);
        }
        // The turn's own request, with the same failure, is waited for.
        let server = away(500, 6).await;
        let (mut g, _) = unwaiting(&server.uri());
        g.outage_wait = Duration::from_secs(600);
        let mut r = ask();
        r.what = Some("turn");
        assert!(g.complete(&r, &mut Quiet).await.is_ok());
    }

    #[tokio::test]
    async fn a_side_request_in_a_chat_fails_soon_on_any_outage_but_waits_where_nobody_watches() {
        for status in [502u16, 503, 504] {
            for what in ["summary", "second-reading", "commits", "memory", "side", "inline"] {
                // A chat: the gateway goes on, a person is there, and a quiet side request is not hung for an hour.
                let server = away(status, 12).await;
                let (mut g, slept) = unwaiting(&server.uri());
                g.unattended_wait = Duration::from_secs(600);
                g.goes_on();
                let mut r = ask();
                r.what = Some(what);
                let e = g.complete(&r, &mut Quiet).await.expect_err("gave up").to_string();
                assert!(e.ends_with("and still after 5 tries"), "{status} {what}: {e}");
                assert_eq!(slept.lock().expect("slept").len(), 5);
                // The turn's own request in the same chat waits.
                let server = away(status, 12).await;
                let (mut g, _) = unwaiting(&server.uri());
                g.unattended_wait = Duration::from_secs(600);
                g.goes_on();
                let mut r = ask();
                r.what = Some("turn");
                assert!(g.complete(&r, &mut Quiet).await.is_ok(), "{status}");
                // Where nobody watches, the side request waits as before.
                let server = away(status, 12).await;
                let (mut g, _) = unwaiting(&server.uri());
                g.unattended_wait = Duration::from_secs(600);
                g.unattended();
                let mut r = ask();
                r.what = Some(what);
                assert!(g.complete(&r, &mut Quiet).await.is_ok(), "{status} {what}");
            }
        }
    }

    #[tokio::test]
    async fn a_thinking_level_a_template_refuses_without_naming_others_is_dropped_and_not_waited_for() {
        let server = MockServer::start().await;
        // The template raises (a 500) for a level it does not take, as a Qwen template behind Arena's gateway does.
        Mock::given(method("POST"))
            .and(body_partial_json(serde_json::json!({"chat_template_kwargs": {"reasoning_effort": "xhigh"}})))
            .respond_with(ResponseTemplate::new(500).set_body_string(
                "While executing CallExpression: raise_exception('Unexpected reasoning effort ' ~ reas)",
            ))
            .mount(&server)
            .await;
        let body = sse(&[r#"{"choices":[{"delta":{"content":"fine"},"finish_reason":"stop"}]}"#, "[DONE]"]);
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        for goes_on in [true, false] {
            let (mut g, slept) = unwaiting(&server.uri());
            if goes_on {
                g.goes_on();
            }
            let mut r = ask();
            r.thinking = Thinking::Level("xhigh".into());
            let mut sink = Collect::default();
            let c = g.complete(&r, &mut sink).await.expect("answered without the level");
            assert_eq!(c.message.content, "fine");
            assert!(slept.lock().expect("slept").is_empty(), "no wait: the refusal is not an outage");
            assert!(sink.notices.iter().any(|n| n.contains("does not take the thinking level")), "{:?}", sink.notices);
            // The level is not sent again by this gateway, and Arena is told to add none of its own.
            let mut sink = Collect::default();
            g.complete(&r, &mut sink).await.expect("answered");
            assert!(sink.notices.is_empty(), "{:?}", sink.notices);
        }
        let sent: Vec<Value> =
            server.received_requests().await.expect("sent").iter().map(|r| r.body_json().expect("json")).collect();
        assert_eq!(sent.len(), 6);
        assert_eq!(sent[2]["chat_template_kwargs"], serde_json::json!({"enable_thinking": true}));
    }

    #[tokio::test]
    async fn a_refused_thinking_level_is_the_nearest_the_template_takes_though_arena_adds_its_default() {
        let server = MockServer::start().await;
        let body = sse(&[r#"{"choices":[{"delta":{"content":"fine"},"finish_reason":"stop"}]}"#, "[DONE]"]);
        Mock::given(method("POST"))
            .and(body_partial_json(serde_json::json!({"chat_template_kwargs": {"reasoning_effort": "low"}})))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        // Anything else is refused: Arena adds "medium" to a request that says nothing of thinking.
        let said = format!(
            "While executing CallExpression at line 100, column 24 in source:\n{}\n{{{{- raise_exception('Unexpected \
             reasoning effort ' ~ reason...\nError: Jinja Exception: Unexpected reasoning effort medium. Supported \
             efforts are xhigh, high, low and off.",
            "x".repeat(200)
        );
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(500).set_body_json(serde_json::json!({"error": {"code": 500, "message": said}})),
            )
            .mount(&server)
            .await;
        for (thinking, notice) in
            [(Thinking::Level("medium".into()), "\u{201c}medium\u{201d}"), (Thinking::Default, "sent")]
        {
            let (mut g, slept) = unwaiting(&server.uri());
            g.goes_on();
            let mut r = ask();
            r.thinking = thinking;
            let mut sink = Collect::default();
            assert_eq!(g.complete(&r, &mut sink).await.expect("answered").message.content, "fine");
            assert!(slept.lock().expect("slept").is_empty(), "no wait: the refusal is not an outage");
            let one = format!("This model does not take the thinking level {notice}: low is sent instead.");
            assert_eq!(sink.notices, [one]);
            // The next request, a copy's too, is right at once.
            let mut sink = Collect::default();
            g.clone().complete(&r, &mut sink).await.expect("answered");
            assert!(sink.notices.is_empty(), "{:?}", sink.notices);
        }
        assert_eq!(server.received_requests().await.expect("sent").len(), 6, "one refusal for each gateway");
    }

    #[test]
    fn going_on_and_nobody_answering_are_told_apart() {
        let mut g = Gateway::standalone(vec![], None).expect("gateway");
        g.unattended_wait = Duration::from_secs(600);
        g.goes_on();
        assert_eq!(g.outage_wait, Duration::from_secs(600));
        assert!(!g.is_unattended(), "a gateway that goes on may serve a chat");
        let mut g = Gateway::standalone(vec![], None).expect("gateway");
        g.no_one_answers();
        assert!(g.is_unattended() && g.outage_wait.is_zero());
    }

    #[test]
    fn a_gateway_is_unattended_once_it_is_told_so() {
        let mut g = Gateway::new("http://localhost:1", Secret::new("k"), None).expect("gateway");
        assert!(!g.is_unattended());
        g.unattended();
        assert!(g.is_unattended());
    }

    #[test]
    fn a_certificate_or_a_name_is_not_an_outage() {
        use ca_net::NetError;
        let url = || "https://gateway".to_string();
        assert!(!away_for_now(&NetError::Certificate { host: url() }));
        assert!(!away_for_now(&NetError::Resolve { url: url() }));
        assert!(away_for_now(&NetError::Connect { url: url(), message: "refused".into() }));
        assert!(away_for_now(&NetError::Timeout { url: url() }));
    }

    #[tokio::test]
    async fn an_outage_after_a_wait_in_the_line_is_waited_for_anew() {
        let server = MockServer::start().await;
        let busy = ResponseTemplate::new(429)
            .set_body_json(serde_json::json!({"error": {"message": "m is busy. Try again in 1 seconds."}}));
        for (answer, times) in [(ResponseTemplate::new(503), 5), (busy, 1), (ResponseTemplate::new(503), 2)] {
            Mock::given(method("POST")).respond_with(answer).up_to_n_times(times).mount(&server).await;
        }
        let body = sse(&[r#"{"choices":[{"delta":{"content":"back"},"finish_reason":"stop"}]}"#, "[DONE]"]);
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        let (mut g, _slept) = unwaiting(&server.uri());
        // The five waits before the line take 62 s of it or more: the two after it would not both fit in the rest.
        g.outage_wait = Duration::from_secs(100);
        let c = g.complete(&ask(), &mut Quiet).await.expect("back");
        assert_eq!(c.message.content, "back");
    }

    /// Ends the wait the moment it is said.
    struct Stop(std::sync::Arc<tokio::sync::Notify>);
    impl Sink for Stop {
        fn text(&mut self, _: &str) {}
        fn reasoning(&mut self, _: &str) {}
        fn notice(&mut self, _: &str) {
            self.0.notify_one();
        }
    }

    #[tokio::test]
    async fn a_wait_dropped_by_stop_asks_no_more() {
        let server = away(503, 100).await;
        let mut g = Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gateway");
        g.retry_delay = Duration::from_secs(60);
        g.outage_wait = Duration::from_secs(600);
        let said = std::sync::Arc::new(tokio::sync::Notify::new());
        let mut sink = Stop(said.clone());
        let request = ask();
        tokio::select! {
            r = g.complete(&request, &mut sink) => panic!("went on waiting: {r:?}"),
            () = said.notified() => {}
        }
        assert_eq!(server.received_requests().await.expect("requests").len(), 1);
    }

    #[tokio::test]
    async fn a_429_with_retry_after_is_waited_for_and_then_succeeds() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "2")
                    .set_body_json(serde_json::json!({"error": {"message": "slow down"}})),
            )
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions")).respond_with(ok_answer()).mount(&server).await;
        let mut sink = Collect::default();
        let began = std::time::Instant::now();
        let c = gateway(&server).complete(&hi(), &mut sink).await.expect("completes");
        assert_eq!(c.message.content, "ok");
        let took = began.elapsed();
        assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(4), "{took:?}");
        assert_eq!(sink.notices.len(), 1);
        assert!(sink.notices[0].contains("answered 429") && sink.notices[0].contains("trying again in 2 s (1 of 5)"));
    }

    #[tokio::test]
    async fn overloads_and_server_errors_are_tried_again_with_growing_waits() {
        for status in [500u16, 529, 408, 504] {
            let server = MockServer::start().await;
            Mock::given(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(status))
                .up_to_n_times(3)
                .with_priority(1)
                .mount(&server)
                .await;
            Mock::given(path("/v1/chat/completions")).respond_with(ok_answer()).mount(&server).await;
            let mut sink = Collect::default();
            let mut g = gateway(&server);
            g.retry_delay = Duration::from_millis(40);
            let began = std::time::Instant::now();
            let c = g.complete(&hi(), &mut sink).await.expect("completes");
            assert_eq!(c.message.content, "ok", "{status}");
            // 40 + 80 + 160 ms at least.
            assert!(began.elapsed() >= Duration::from_millis(280), "{status}: {:?}", began.elapsed());
            assert_eq!(sink.notices.len(), 3);
        }
        // An overload said in the body of another server error.
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(520).set_body_string("{\"type\":\"overloaded_error\"}"))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions")).respond_with(ok_answer()).mount(&server).await;
        assert_eq!(gateway(&server).complete(&hi(), &mut Quiet).await.expect("completes").message.content, "ok");
    }

    #[tokio::test]
    async fn an_overload_said_in_the_stream_before_any_answer_is_tried_again() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[r#"{"error":{"message":"Overloaded"}}"#])))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions")).respond_with(ok_answer()).mount(&server).await;
        assert_eq!(gateway(&server).complete(&hi(), &mut Quiet).await.expect("completes").message.content, "ok");
    }

    #[tokio::test]
    async fn a_servers_error_in_the_stream_after_some_text_is_a_failure_that_time_may_cure() {
        for event in [
            r#"{"error":{"message":"upstream connect error","type":"server_error"}}"#,
            r#"{"error":{"message":"Internal error","code":502}}"#,
            r#"{"error":{"message":"Overloaded"}}"#,
            "{\"choices\":[{\"delta\":{\"content\":\"",
        ] {
            let server = MockServer::start().await;
            let body = sse(&[r#"{"choices":[{"delta":{"content":"Half of it"}}]}"#, event]);
            Mock::given(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
            let mut sink = Collect::default();
            let e = gateway(&server).complete(&hi(), &mut sink).await.expect_err("ends");
            assert_eq!(sink.text, "Half of it");
            assert!(matches!(e, LlmError::Away(_)) && e.passes_with_time(), "{event}: {e:?}");
            // Not tried again within the request: what was shown stays as it was.
            assert_eq!(server.received_requests().await.expect("requests").len(), 1);
        }
    }

    #[tokio::test]
    async fn a_garbled_event_or_a_servers_error_before_any_answer_is_tried_again() {
        for event in [r#"{"error":{"message":"boom","type":"server_error"}}"#, "{\"choices\":[{"] {
            let server = MockServer::start().await;
            Mock::given(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[event])))
                .up_to_n_times(1)
                .with_priority(1)
                .mount(&server)
                .await;
            Mock::given(path("/v1/chat/completions")).respond_with(ok_answer()).mount(&server).await;
            assert_eq!(gateway(&server).complete(&hi(), &mut Quiet).await.expect("completes").message.content, "ok");
        }
    }

    #[test]
    fn a_refusal_in_the_stream_still_ends_the_run() {
        for err in [
            serde_json::json!({"message": "Arena's safeguards refused the request"}),
            serde_json::json!({"message": "You exceeded your current quota", "type": "insufficient_quota", "code": 429}),
            serde_json::json!({"message": "invalid x-api-key", "type": "authentication_error"}),
            serde_json::json!({"message": "prompt is too long", "type": "invalid_request_error"}),
            serde_json::json!({"message": "timeout must be a number; the upstream said so", "type": "invalid_request_error"}),
        ] {
            let e = stream_failure(&err);
            assert!(matches!(e, LlmError::Refused(_)) && !e.passes_with_time(), "{err}: {e:?}");
        }
        for err in [
            serde_json::json!({"message": "Overloaded", "type": "overloaded_error"}),
            serde_json::json!({"message": "Internal server error", "type": "api_error"}),
            serde_json::json!({"message": "x", "code": "503"}),
        ] {
            assert!(stream_failure(&err).passes_with_time(), "{err}");
        }
    }

    #[tokio::test]
    async fn a_name_that_never_resolved_ends_after_the_tries_and_is_not_waited_on() {
        let (mut g, _slept) = unwaiting("http://nothing-here.invalid");
        g.outage_wait = Duration::from_secs(600);
        let e = g.complete(&ask(), &mut Collect::default()).await.expect_err("never there");
        assert!(matches!(e, LlmError::Refused(_)) && !e.passes_with_time(), "{e:?}");
        assert!(e.to_string().contains("does not resolve") && e.to_string().ends_with("still after 5 tries"), "{e}");
        // A server that answered before: the same failure there is an outage, waited for.
        let (mut g, slept) = unwaiting("http://nothing-here.invalid");
        g.outage_wait = Duration::from_secs(600);
        g.reached.lock().expect("reached").insert(origin("http://nothing-here.invalid/v1/chat/completions"));
        let e = g.complete(&ask(), &mut Collect::default()).await.expect_err("never back");
        assert!(e.passes_with_time() && e.to_string().ends_with("still after waiting 600 s"), "{e}");
        assert_eq!(slept.lock().expect("slept").iter().sum::<Duration>().as_secs(), 600);
    }

    #[tokio::test]
    async fn refusals_that_will_not_pass_are_not_tried_again() {
        for (status, body) in [
            (400u16, r#"{"error":{"message":"bad request"}}"#),
            (401, r#"{"error":{"message":"no key"}}"#),
            (403, "{}"),
            (404, "{}"),
            (400, r#"{"error":{"message":"overloaded"}}"#),
            (500, r#"{"error":{"message":"This model's maximum context length is 32768 tokens"}}"#),
        ] {
            let server = MockServer::start().await;
            Mock::given(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(status).set_body_string(body))
                .mount(&server)
                .await;
            let mut sink = Collect::default();
            assert!(gateway(&server).complete(&hi(), &mut sink).await.is_err(), "{status}");
            assert!(sink.notices.is_empty(), "{status} {body}");
            assert_eq!(server.received_requests().await.expect("kept").len(), 1, "{status} {body}");
        }
    }

    #[tokio::test]
    async fn a_stream_cut_after_output_began_is_not_tried_again() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"half"}}]}"#])),
            )
            .mount(&server)
            .await;
        let c = gateway(&server).complete(&hi(), &mut Quiet).await.expect("completes");
        assert_eq!((c.finish, c.message.content.as_str()), (Finish::Dropped, "half"));
        assert_eq!(server.received_requests().await.expect("kept").len(), 1);
    }

    #[tokio::test]
    async fn tries_that_run_out_say_the_last_status() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(529).set_body_json(serde_json::json!({"error": {"message": "Overloaded"}})),
            )
            .mount(&server)
            .await;
        let mut g = gateway(&server);
        g.retry_delay = Duration::from_millis(1);
        let err = g.complete(&hi(), &mut Quiet).await.expect_err("out of tries");
        let said = err.to_string();
        assert!(
            said.contains("answered 529") && said.contains("Overloaded") && said.ends_with("and still after 5 tries"),
            "{said}"
        );
        assert_eq!(server.received_requests().await.expect("kept").len(), 6);
    }

    #[test]
    fn the_wait_grows_by_twice_has_a_little_jitter_and_never_passes_a_minute() {
        let base = Duration::from_secs(2);
        let w = |n, after, nanos| backoff(base, n, after, nanos);
        assert_eq!([0, 1, 2, 3, 4].map(|n| w(n, None, 0)), [2, 4, 8, 16, 32].map(Duration::from_secs));
        assert!((2_499..=2_500).contains(&w(0, None, 999_999_999).as_millis()));
        assert_eq!(w(10, None, 999_999_999), Duration::from_secs(60));
        assert_eq!(w(40, None, 0), Duration::from_secs(60));
        assert_eq!(w(0, Some(Duration::from_secs(7)), 999_999_999), Duration::from_secs(7));
        assert_eq!(w(0, Some(Duration::from_secs(3600)), 0), Duration::from_secs(60));
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(reqwest::header::RETRY_AFTER, "5".parse().expect("value"));
        assert_eq!(retry_after(&h), Some(Duration::from_secs(5)));
        h.insert(reqwest::header::RETRY_AFTER, "Wed, 21 Oct 2026 07:28:00 GMT".parse().expect("value"));
        assert_eq!(retry_after(&h), None);
    }

    #[test]
    fn the_agent_is_named_by_its_sort_or_by_what_the_request_is_for() {
        assert_eq!(agent_sort(Some("explore-3fa9c1-2"), Some("turn")), "explore");
        assert_eq!(agent_sort(Some("quick"), None), "quick");
        assert_eq!(agent_sort(Some("my-agent-3fa9c1-12"), None), "my-agent");
        assert_eq!(agent_sort(None, Some("summary")), "compaction");
        assert_eq!(agent_sort(None, Some("second-reading")), "review");
        assert_eq!(agent_sort(None, Some("turn")), "main");
        assert_eq!(agent_sort(None, None), "main");
        assert_eq!(agent_sort(None, Some("commits")), "commits");
        assert_eq!(mark_value("a\r\nb\u{e9}c"), Some("abc".into()));
        assert_eq!(mark_value("  \n"), None);
        assert_eq!(mark_value(&"x".repeat(300)).map(|v| v.len()), Some(128));
    }

    /// Arena's request log is told whose a request is (headers only), its gateway alone: a provider is told none of it.
    #[tokio::test]
    async fn arenas_gateway_gets_the_source_headers_and_a_provider_gets_none() {
        let arena = MockServer::start().await;
        let other = MockServer::start().await;
        for s in [&arena, &other] {
            let ev = serde_json::json!({"choices": [{"delta": {"content": "hi"}, "finish_reason": "stop"}]});
            Mock::given(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[&ev.to_string(), "[DONE]"])))
                .mount(s)
                .await;
        }
        let (p, k) = provider("acme", &other, None);
        let mut g = Gateway::new(&arena.uri(), Secret::new("sk-test"), None).expect("gateway");
        g.providers.push((p, k));
        g.session = Some("s-123".into());
        g.job = Some("job 7".into());
        let mut req =
            Request { model: "m".into(), messages: vec![Message::user("secret words")], ..Default::default() };
        g.complete(&req, &mut Quiet).await.expect("arena");
        g.agent = Some("explore-3fa9c1-4".into());
        req.what = Some("summary");
        g.complete(&req, &mut Quiet).await.expect("arena again");
        req.model = "acme:m".into();
        g.complete(&req, &mut Quiet).await.expect("provider");
        let head = |r: &wiremock::Request, n: &str| r.headers.get(n).and_then(|v| v.to_str().ok()).map(String::from);
        let sent = arena.received_requests().await.expect("kept");
        let chat: Vec<_> = sent.iter().filter(|r| r.url.path() == "/v1/chat/completions").collect();
        assert_eq!(chat.len(), 2);
        assert_eq!(
            [
                head(chat[0], "x-arena-source"),
                head(chat[0], "x-arena-session"),
                head(chat[0], "x-arena-agent"),
                head(chat[0], "x-arena-job")
            ],
            [Some("code-arena".into()), Some("s-123".into()), Some("main".into()), Some("job 7".into())]
        );
        assert_eq!(head(chat[1], "x-arena-agent").as_deref(), Some("explore"));
        let theirs = other.received_requests().await.expect("kept");
        assert_eq!(theirs.len(), 1);
        assert!(theirs[0].headers.keys().all(|k| !k.as_str().starts_with("x-arena")), "{:?}", theirs[0].headers);
        // Only headers: nothing of the words.
        for r in &chat {
            assert!(r.headers.iter().all(|(_, v)| !v.to_str().unwrap_or("").contains("secret words")));
        }
    }

    fn provider(name: &str, server: &MockServer, context: Option<u64>) -> (Provider, Secret) {
        let p = Provider {
            name: name.into(),
            kind: Kind::OpenAi,
            url: server.uri(),
            models: vec![],
            context,
            usage_option: true,
            thinking: crate::thinking::Wire::None,
            cache: providers::Cache::None,
        };
        (p, Secret::new("sk-p"))
    }

    async fn lists(ids: &[&str]) -> MockServer {
        let server = MockServer::start().await;
        let data: Vec<Value> = ids.iter().map(|i| serde_json::json!({"id": i})).collect();
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": data})))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_provider_with_no_window_of_its_own_gets_the_one_its_models_are_known_to_have() {
        let server = lists(&["qwen3-max", "sonnet-4-5-20250929", "my-own-finetune"]).await;
        let (p, k) = provider("dash", &server, None);
        let g = Gateway::standalone(vec![(p, k)], None).expect("gateway");
        let m = g.models().await.expect("models");
        let w = |i: usize| (m[i].id.as_str(), m[i].context, m[i].max_output);
        assert_eq!(w(0), ("dash:qwen3-max", Some(262_144), Some(32_768)));
        assert_eq!(w(1), ("dash:sonnet-4-5-20250929", Some(200_000), Some(64_000)));
        // Not known: nothing said, and the session's own fallback applies.
        assert_eq!(w(2), ("dash:my-own-finetune", None, None));
    }

    #[tokio::test]
    async fn a_window_the_provider_sets_is_kept_and_a_local_engine_is_not_guessed() {
        let server = lists(&["qwen3-max"]).await;
        let (p, k) = provider("dash", &server, Some(32_768));
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        assert_eq!((m[0].context, m[0].max_output), (Some(32_768), None));
        let (p, k) = provider("ollama", &server, None);
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        assert_eq!((m[0].context, m[0].max_output), (None, None));
    }

    #[tokio::test]
    async fn the_window_a_providers_list_says_is_taken_where_none_was_given() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"id": "vllm-served", "max_model_len": 16_384},
                {"id": "routed", "context_length": 24_576},
                {"id": "qwen3-max", "context_length": 32_768},
                {"id": "unsaid", "meta": {"n_ctx_train": 131_072}}
            ]})))
            .mount(&server)
            .await;
        // A local engine (whose known windows are not guessed) still says what it was started with.
        let (p, k) = provider("ollama", &server, None);
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        let w: Vec<Option<u64>> = m.iter().map(|m| m.context).collect();
        assert_eq!(w, [Some(16_384), Some(24_576), Some(32_768), None]);
        // What the server says beats what the model is known to have; what the person set beats both.
        let (p, k) = provider("dash", &server, None);
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        assert_eq!(m[2].context, Some(32_768));
        let (p, k) = provider("dash", &server, Some(8_192));
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        assert!(m.iter().all(|m| m.context == Some(8_192)));
    }

    /// Anthropic's list says each model's own window (`max_input_tokens`) and longest answer (`max_tokens`): a 1,000,000
    /// token model is not taken for the 200,000 the table has for its name, and a model the table does not know has one.
    #[tokio::test]
    async fn anthropics_list_gives_the_models_own_window_over_the_table_and_a_model_the_table_lacks_one() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"id": "claude-sonnet-5-6", "max_input_tokens": 1_000_000, "max_tokens": 128_000},
                {"id": "claude-fable-5-2", "max_input_tokens": 1_000_000},
                {"id": "claude-haiku-5-5"}
            ]})))
            .mount(&server)
            .await;
        let (p, k) = provider("anthropic", &server, None);
        let p = Provider { kind: Kind::Anthropic, ..p };
        let m = Gateway::standalone(vec![(p, k)], None).expect("gateway").models().await.expect("models");
        let by = |id: &str| m.iter().find(|m| m.id == format!("anthropic:{id}")).map(|m| (m.context, m.max_output));
        assert_eq!(by("claude-sonnet-5-6"), Some((Some(1_000_000), Some(128_000))));
        assert_eq!(by("claude-fable-5-2"), Some((Some(1_000_000), None)));
        // Not said by the list: the table's, as before.
        assert_eq!(by("claude-haiku-5-5"), Some((Some(200_000), Some(64_000))));
    }

    /// A 503 `model_out_of_hours` is shown with the time it opens and is not asked again.
    #[tokio::test]
    async fn an_out_of_hours_model_is_refused_once_with_the_time_it_opens() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(503)
                    .insert_header("retry-after", "3600")
                    .insert_header("x-should-retry", "false")
                    .insert_header("x-arena-opens-at", "2027-01-02T09:00:00Z")
                    .set_body_json(serde_json::json!({"error": {"code": "model_out_of_hours", "message": "Working hours are over for this model"}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let mut sink = Collect::default();
        let err = gateway(&server).complete(&hi(), &mut sink).await.expect_err("refused").to_string();
        assert!(err.contains("2027-01-02T09:00:00Z") && err.contains("Working hours are over"), "{err}");
        assert!(err.contains("Nothing is asked again"), "{err}");
        assert!(sink.notices.is_empty(), "{:?}", sink.notices);
    }

    /// Arena's model list and its windows are asked for together: each is answered only once the other was asked.
    #[tokio::test]
    async fn arenas_models_and_their_windows_are_asked_at_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let at = format!("http://{}", listener.local_addr().expect("address"));
        let both = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        tokio::spawn(async move {
            while let Ok((mut c, _)) = listener.accept().await {
                let both = both.clone();
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match c.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    both.wait().await;
                    let body = if got.starts_with(b"GET /v1/models ") {
                        r#"{"data": [{"id": "qwen"}]}"#
                    } else {
                        r#"{"data": [{"model_name": "qwen", "model_info": {"max_input_tokens": 65536}}]}"#
                    };
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = c.write_all(reply.as_bytes()).await;
                });
            }
        });
        let g = Gateway::new(&at, Secret::new("sk-test"), None).expect("gateway");
        // One after the other, the list would wait for the windows' request for good (its own 30 s).
        let m = tokio::time::timeout(Duration::from_secs(10), g.models()).await.expect("both asked at once");
        assert_eq!(m.expect("models")[0].context, Some(65_536));
    }

    #[tokio::test]
    async fn the_windows_arena_lists_are_not_replaced() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [{"id": "qwen3-max"}]})))
            .mount(&server)
            .await;
        Mock::given(path("/v1/model/info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [
                {"model_name": "qwen3-max", "model_info": {"max_input_tokens": 131000}}
            ]})))
            .mount(&server)
            .await;
        let m = gateway(&server).models().await.expect("models");
        assert_eq!(m[0].context, Some(131_000));
    }

    #[tokio::test]
    async fn refusals_are_said_as_arena_words_them() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"error": {"message": "Arena's safeguards refused the request: it holds a password."}})))
            .mount(&server)
            .await;
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let err = gateway(&server).complete(&req, &mut Quiet).await.expect_err("refused");
        assert_eq!(err.to_string(), "Arena's safeguards refused the request: it holds a password.");
    }

    #[tokio::test]
    async fn a_full_line_is_waited_in() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"error": {"message": "Qwen3-4B is busy: 2 answers of the chat wait for it. Try again in 1 seconds."}})))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let mut sink = Collect::default();
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let c = gateway(&server).complete(&req, &mut sink).await.expect("completes");
        assert_eq!(c.message.content, "ok");
        assert_eq!(sink.notices.len(), 1);
        assert!(sink.notices[0].contains("Waiting in its line"));
    }

    #[test]
    fn the_line_is_full_by_arenas_words() {
        assert_eq!(busy("Qwen3-4B is busy: 2 answers wait. Try again in 30 seconds."), Some(Duration::from_secs(30)));
        assert_eq!(busy("Arena's safeguards refused the request"), None);
    }

    #[test]
    fn a_404_that_names_a_model_is_not_told_as_a_wrong_address() {
        let said = |body: &str| failure(StatusCode::NOT_FOUND, body, "https://gw/v1/chat/completions").to_string();
        for body in [
            r#"{"error":{"message":"The model `qwen-x` does not exist.","type":"NotFoundError","code":404}}"#,
            r#"{"error":{"message":"No access to qwen-x","code":"model_not_found"}}"#,
            r#"{"error":"model \"qwen-x\" not found, try pulling it first"}"#,
        ] {
            let e = said(body);
            assert!(e.contains("qwen-x") && e.contains("code-arena models") && !e.contains("OpenAI API"), "{e}");
        }
        for body in ["", "{}", "<html>model not found</html>", r#"{"detail":"Not Found"}"#] {
            assert!(said(body).contains("has no OpenAI API (404)"), "{body}");
        }
    }

    #[test]
    fn the_windows_refusal_is_an_overflow() {
        let e = failure(
            StatusCode::BAD_REQUEST,
            r#"{"error":{"message":"This model's maximum context length is 32768 tokens"}}"#,
            "u",
        );
        assert!(matches!(e, LlmError::ContextOverflow { overflow, .. } if overflow.context == Some(32_768)));
        assert!(matches!(failure(StatusCode::UNAUTHORIZED, "", "u"), LlmError::Key));
    }

    #[tokio::test]
    async fn a_stream_with_no_end_is_dropped_not_lost() {
        let server = MockServer::start().await;
        Mock::given(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"half an ans"}}]}"#])),
            )
            .mount(&server)
            .await;
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let c = gateway(&server).complete(&req, &mut Quiet).await.expect("completes");
        assert_eq!(c.finish, Finish::Dropped);
        assert_eq!(c.message.content, "half an ans");
    }

    #[tokio::test]
    async fn a_temperature_and_a_seed_are_sent_only_when_asked_and_a_request_without_them_is_unchanged() {
        let server = MockServer::start().await;
        let ev = serde_json::json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]});
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse(&[&ev.to_string(), "[DONE]"])),
            )
            .mount(&server)
            .await;
        let req = Request { model: "m".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let plain = gateway(&server);
        plain.complete(&req, &mut Quiet).await.expect("plain");
        let mut asked = gateway(&server);
        asked.sampling = Some(crate::sampling::Sampling { temperature: Some(0.0), seed: Some(42) });
        asked.complete(&req, &mut Quiet).await.expect("asked");
        let sent: Vec<Value> = server
            .received_requests()
            .await
            .expect("recorded")
            .iter()
            .map(|r| serde_json::from_slice(&r.body).expect("json"))
            .collect();
        assert_eq!(sent[0], req.to_wire(), "no sampling: the request is the one it always was");
        assert!(sent[0].get("temperature").is_none() && sent[0].get("seed").is_none());
        let mut want = req.to_wire();
        want["temperature"] = serde_json::json!(0.0);
        want["seed"] = serde_json::json!(42);
        assert_eq!(sent[1], want);
    }

    /// A provider of OpenAI's kind that refuses what it does not know, as Mistral and others do.
    struct Strict;
    impl wiremock::Respond for Strict {
        fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
            let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
            let known = ["model", "messages", "stream", "tools", "max_tokens", "tool_choice"];
            if let Some(extra) = body.as_object().and_then(|o| o.keys().find(|k| !known.contains(&k.as_str()))) {
                return ResponseTemplate::new(422)
                    .set_body_json(serde_json::json!({"error": {"message": format!("extra field {extra}")}}));
            }
            if r.headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer sk-mistral") {
                return ResponseTemplate::new(401);
            }
            let ev = serde_json::json!({"choices": [{"delta": {"content": format!("{} here", body["model"].as_str().unwrap_or(""))}, "finish_reason": "stop"}]});
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse(&[&ev.to_string(), "[DONE]"]))
        }
    }

    #[tokio::test]
    async fn code_is_filled_in_with_the_models_tokens_and_a_limit_says_how_long_to_wait() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .and(body_partial_json(serde_json::json!({"model": "qwen", "max_tokens": 96, "stream": false})))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{"text": "a + b)\n\n"}],
                "usage": {"prompt_tokens": 40, "completion_tokens": 4}
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("retry-after", "12")
                    .set_body_json(serde_json::json!({"error": {"message": "Too many requests"}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("usage.jsonl");
        let mut g = gateway(&server);
        g.usage_log = Some(log.clone());
        let (text, usage) = g.fill("qwen", "a.rs", "fn f() { g(", ");\n}", &["chat:1".into()]).await.expect("filled");
        assert_eq!(text, "a + b");
        assert_eq!((usage.prompt, usage.completion), (40, 4));
        match g.fill("qwen", "a.rs", "x", "", &[]).await {
            Err(LlmError::TooMany { again, .. }) => assert_eq!(again, Duration::from_secs(12)),
            other => panic!("not a limit: {other:?}"),
        }
        // The answered one has its line, with none of the file's text; the refused one has none.
        let text = std::fs::read_to_string(&log).expect("log");
        assert!(!text.contains("fn f") && !text.contains("a + b") && !text.contains("a.rs"), "{text}");
        let l: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        assert_eq!((l["what"].as_str(), l["purpose"].as_str()), (Some("completion"), Some("side")));
        assert_eq!((l["prompt"].as_u64(), l["completion"].as_u64()), (Some(40), Some(4)));
        assert!(l["ms"].is_u64() && l["reread"].is_null() && l["thought_chars"] == 0, "{l}");
    }

    #[test]
    fn thinking_off_is_arenas_gateways_alone() {
        let mut g = Gateway::new("http://127.0.0.1:9", Secret::new("sk-test"), None).expect("gw");
        let local = Provider::parse("local", &serde_json::json!({"url": "http://127.0.0.1:9"})).expect("p");
        let anthropic = Provider::parse("anthropic", &serde_json::json!({})).expect("p");
        g.set_providers(vec![(local, Secret::default()), (anthropic, Secret::default())]);
        // A colon in a name that no provider has is the gateway's model.
        for (model, works) in [("m", true), ("qwen:27b", true), ("local:m", false), ("anthropic:other", false)] {
            assert_eq!(g.thinking_off_works(model), works, "{model}");
        }
        let alone = Gateway::standalone(vec![], None).expect("gw");
        assert!(!alone.thinking_off_works("m"), "there is no gateway of Arena's");
    }

    #[tokio::test]
    async fn a_providers_model_goes_to_it_with_only_what_it_takes() {
        let server = MockServer::start().await;
        Mock::given(method("POST")).and(path("/mistral/v1/chat/completions")).respond_with(Strict).mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/mistral/v1/models"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [{"id": "mistral-large"}]})),
            )
            .mount(&server)
            .await;
        let p = Provider::parse(
            "mistral",
            &serde_json::json!({"url": format!("{}/mistral", server.uri()), "usageOption": false}),
        )
        .expect("p");
        let mut g = Gateway::standalone(vec![(p, Secret::new("sk-mistral"))], None).expect("g");
        g.retry_delay = Duration::from_millis(1);
        assert!(!g.has_arena());
        let models = g.models().await.expect("models");
        assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["mistral:mistral-large"]);
        let req = Request {
            model: "mistral:mistral-large".into(),
            messages: vec![Message::user("hi")],
            thinking: crate::Thinking::Off,
            tags: vec!["chat:1".into()],
            ..Default::default()
        };
        let c = g.complete(&req, &mut Quiet).await.expect("answered");
        assert_eq!(c.message.content, "mistral-large here");
        // A model of no provider's, with no Arena: said so.
        let e =
            g.complete(&Request { model: "qwen".into(), ..Default::default() }, &mut Quiet).await.expect_err("none");
        assert!(e.to_string().contains("mistral:MODEL"), "{e}");
    }

    #[tokio::test]
    async fn dashscope_is_asked_with_its_cache_header_and_marks() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("x-dashscope-cachecontrol", "enable"))
            .and(body_partial_json(serde_json::json!({"model": "qwen-max", "messages": [
                {"role": "system", "content": [{"type": "text", "text": "sys", "cache_control": {"type": "ephemeral"}}]}
            ]})))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&[
                r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#,
                "[DONE]",
            ])))
            .mount(&server)
            .await;
        let p = Provider::parse("qwen", &serde_json::json!({"url": server.uri(), "cache": "dashscope"})).expect("p");
        let g = Gateway::standalone(vec![(p, Secret::new("sk-qwen"))], None).expect("g");
        let req = Request {
            model: "qwen:qwen-max".into(),
            messages: vec![Message::system("sys"), Message::user("hi")],
            ..Default::default()
        };
        let c = g.complete(&req, &mut Quiet).await.expect("answered with the header and the marks");
        assert_eq!(c.message.content, "ok");
    }

    #[tokio::test]
    async fn a_session_with_no_chat_is_keyed_for_openais_cache_and_arena_is_sent_none() {
        let ok = || {
            ResponseTemplate::new(200)
                .set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#, "[DONE]"]))
        };
        let arena = MockServer::start().await;
        let theirs = MockServer::start().await;
        for s in [&arena, &theirs] {
            Mock::given(method("POST")).and(path("/v1/chat/completions")).respond_with(ok()).mount(s).await;
        }
        let mut g = gateway(&arena);
        let p = Provider::parse("oa", &serde_json::json!({"url": theirs.uri(), "cache": "openai-key"})).expect("p");
        g.set_providers(vec![(p, Secret::new("sk-oa"))]);
        g.session = Some("20261201-1".into());
        // No tags: a session kept in no chat, as in the standalone edition, and a sub-agent's.
        let ask = |model: &str| Request {
            model: model.into(),
            messages: vec![Message::system("sys"), Message::user("hi")],
            ..Default::default()
        };
        g.complete(&ask("oa:gpt-x"), &mut Quiet).await.expect("theirs");
        g.complete(&ask("qwen"), &mut Quiet).await.expect("Arena's");
        let first = |r: Vec<wiremock::Request>| serde_json::from_slice::<Value>(&r[0].body).expect("json");
        let sent = first(theirs.received_requests().await.expect("kept"));
        assert_eq!(sent["prompt_cache_key"], providers::cache_key("session:20261201-1"));
        let sent = first(arena.received_requests().await.expect("kept"));
        assert_eq!(sent, ask("qwen").to_wire(), "Arena's request is as it was: no key, no session");
    }

    #[test]
    fn the_memory_header_is_whole_ids_of_printable_ascii_within_128() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(memory_header(&[]), None);
        assert_eq!(memory_header(&ids(&["c1", "c2"])).as_deref(), Some("c1,c2"));
        // Left out: empty, a space, a comma, not ASCII, a repeat.
        assert_eq!(memory_header(&ids(&["", "a b", "a,b", "caf\u{e9}", "c1", "c1"])).as_deref(), Some("c1"));
        let long: Vec<String> = (0..40).map(|n| format!("mem-{n:05}")).collect();
        let h = memory_header(&long).expect("some");
        assert!(h.len() <= 128, "{}", h.len());
        assert!(h.split(',').all(|id| long.iter().any(|l| l == id)), "cut by whole ids: {h}");
        assert_eq!(h.split(',').count(), 12);
    }

    #[tokio::test]
    async fn the_memory_header_goes_to_arenas_gateway_and_never_to_a_provider() {
        let ok = || {
            ResponseTemplate::new(200)
                .set_body_string(sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#, "[DONE]"]))
        };
        let arena = MockServer::start().await;
        let theirs = MockServer::start().await;
        for s in [&arena, &theirs] {
            Mock::given(method("POST")).and(path("/v1/chat/completions")).respond_with(ok()).mount(s).await;
        }
        let mut g = gateway(&arena);
        let p = Provider::parse("oa", &serde_json::json!({"url": theirs.uri(), "cache": "openai-key"})).expect("p");
        g.set_providers(vec![(p, Secret::new("sk-oa"))]);
        g.memory_ids = vec!["c1".into(), "c2".into()];
        let ask = |model: &str| Request {
            model: model.into(),
            messages: vec![Message::system("sys"), Message::user("hi")],
            ..Default::default()
        };
        g.complete(&ask("oa:gpt-x"), &mut Quiet).await.expect("theirs");
        g.complete(&ask("qwen"), &mut Quiet).await.expect("Arena's");
        let sent = arena.received_requests().await.expect("kept");
        assert_eq!(sent[0].headers.get("x-arena-memory").map(|v| v.to_str().unwrap_or("")), Some("c1,c2"));
        let sent = theirs.received_requests().await.expect("kept");
        assert!(sent[0].headers.get("x-arena-memory").is_none(), "a provider is never told of it");
        // None used: no header at all.
        g.memory_ids.clear();
        g.complete(&ask("qwen"), &mut Quiet).await.expect("Arena's");
        let sent = arena.received_requests().await.expect("kept");
        assert!(sent[1].headers.get("x-arena-memory").is_none());
    }

    #[tokio::test]
    async fn anthropics_messages_api_and_its_key_refused_in_its_name() {
        let server = MockServer::start().await;
        let events = [
            r#"{"type":"message_start","message":{"usage":{"input_tokens":5}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
            r#"{"type":"message_stop"}"#,
        ];
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("x-api-key", "sk-ant-test"))
            .and(header("anthropic-version", ANTHROPIC_VERSION))
            .and(body_partial_json(serde_json::json!({"model": "model-x", "system": [{"text": "sys"}]})))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse(&events)),
            )
            .mount(&server)
            .await;
        let p = Provider::parse("anthropic", &serde_json::json!({"url": server.uri()})).expect("p");
        let g = Gateway::standalone(vec![(p.clone(), Secret::new("sk-ant-test"))], None).expect("g");
        let req = Request {
            model: "anthropic:model-x".into(),
            messages: vec![Message::system("sys"), Message::user("hi")],
            ..Default::default()
        };
        let mut c = Collect::default();
        let done = g.complete(&req, &mut c).await.expect("answered");
        assert_eq!(c.text, "Hello");
        assert_eq!((done.usage.prompt, done.usage.completion), (5, 2));
        assert_eq!(done.finish, Finish::Stop);
        let wrong = Gateway::standalone(vec![(p, Secret::new("sk-wrong"))], None).expect("g");
        let e = wrong.complete(&req, &mut Quiet).await.expect_err("refused");
        assert!(e.to_string().contains("ANTHROPIC_API_KEY") || e.to_string().contains("anthropic"), "{e}");
    }

    #[tokio::test]
    async fn an_anthropic_answer_of_a_tool_call_alone_has_a_first_time_in_the_usage_log() {
        let server = MockServer::start().await;
        let events = [
            r#"{"type":"message_start","message":{"usage":{"input_tokens":5}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"read_file"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":9}}"#,
            r#"{"type":"message_stop"}"#,
        ];
        Mock::given(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_string(sse(&events)))
            .mount(&server)
            .await;
        let p = Provider::parse("anthropic", &serde_json::json!({"url": server.uri()})).expect("p");
        let mut g = Gateway::standalone(vec![(p, Secret::new("sk-ant-test"))], None).expect("g");
        let dir = tempfile::tempdir().expect("temp");
        let log = dir.path().join("usage.jsonl");
        g.usage_log = Some(log.clone());
        let req =
            Request { model: "anthropic:model-x".into(), messages: vec![Message::user("hi")], ..Default::default() };
        let done = g.complete(&req, &mut Quiet).await.expect("answered");
        assert_eq!(done.message.tool_calls.len(), 1);
        let text = std::fs::read_to_string(&log).expect("log");
        let l: Value = serde_json::from_str(text.trim()).expect("one JSON line");
        let (ms, first) = (l["ms"].as_u64().expect("ms"), l["first_ms"].as_u64().expect("first_ms"));
        assert!(ms >= first, "{l}");
    }

    #[tokio::test]
    async fn arenas_models_and_a_providers_together() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": [{"id": "qwen"}]})))
            .mount(&server)
            .await;
        let mut g = gateway(&server);
        let p = Provider::parse("local", &serde_json::json!({"url": "http://127.0.0.1:9", "models": ["llama"]}))
            .expect("p");
        g.set_providers(vec![(p, Secret::default())]);
        let ids: Vec<String> = g.models().await.expect("models").into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec!["qwen", "local:llama"]);
    }

    fn one_word(word: &str) -> String {
        sse(&[
            &format!(r#"{{"choices":[{{"delta":{{"content":"{word}"}},"finish_reason":null}}]}}"#),
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ])
    }

    /// A turn's request for `model`, with `fallback` after it, as a route resolved leaves it.
    fn falling(model: &str, fallback: &str) -> Request {
        Request { model: model.into(), what: Some("turn"), fallback: vec![fallback.into()], ..Default::default() }
    }

    fn impatient(server: &MockServer) -> Gateway {
        let mut g = gateway(server);
        g.retries = 0;
        g
    }

    async fn answers(server: &MockServer, model: &str, answer: ResponseTemplate, times: u64) {
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(body_partial_json(serde_json::json!({"model": model})))
            .respond_with(answer)
            .expect(times)
            .mount(server)
            .await;
    }

    fn said(word: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_string(one_word(word))
    }

    fn refused(status: u16, message: &str) -> ResponseTemplate {
        ResponseTemplate::new(status).set_body_json(serde_json::json!({"error": {"message": message}}))
    }

    async fn serves_list(server: &MockServer, ids: &[&str]) {
        let data: Vec<Value> = ids.iter().map(|id| serde_json::json!({"id": id})).collect();
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": data})))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn the_gateway_leaves_a_request_as_it_was_built_whatever_the_routes_say() {
        let server = MockServer::start().await;
        answers(&server, "m", said("plain"), 1).await;
        let mut g = gateway(&server);
        g.router = crate::route::Router::parse(&serde_json::json!({"turn": {"model": "other"}})).expect("routes");
        let req = Request { model: "m".into(), what: Some("turn"), ..Default::default() };
        assert_eq!(g.complete(&req, &mut Quiet).await.expect("plain").message.content, "plain");
    }

    fn limited(server: &MockServer, priced: &[&str]) -> Gateway {
        let models: serde_json::Map<String, Value> =
            priced.iter().map(|m| (m.to_string(), serde_json::json!({"input": 1, "output": 1}))).collect();
        let g = impatient(server);
        g.meter.set_prices(crate::money::Prices::parse(&serde_json::json!({"models": models})).0);
        g.meter.limit_run(crate::money::Money::parse("1").expect("an amount"));
        g
    }

    #[tokio::test]
    async fn under_a_cost_limit_a_fallback_with_no_price_is_not_asked_and_is_named_once() {
        let server = MockServer::start().await;
        answers(&server, "down", ResponseTemplate::new(503).set_body_string("model server away"), 2).await;
        answers(&server, "free", said("never"), 0).await;
        let g = limited(&server, &["down"]);
        let mut sink = Collect::default();
        for _ in 0..2 {
            let e = g.complete(&falling("down", "free"), &mut sink).await.expect_err("nobody left to ask");
            assert!(matches!(e, LlmError::Away(_)), "{e}");
        }
        let named = sink.notices.iter().filter(|n| n.contains("free has no price in models.prices")).count();
        assert_eq!(named, 1, "{:?}", sink.notices);
    }

    #[tokio::test]
    async fn under_a_cost_limit_a_routes_model_with_no_price_gives_way_to_the_requests_own() {
        let server = MockServer::start().await;
        answers(&server, "own", said("mine"), 1).await;
        answers(&server, "routed", said("never"), 0).await;
        let g = limited(&server, &["own"]);
        let mut routed = Request { model: "routed".into(), routed_from: Some("own".into()), ..Default::default() };
        assert_eq!(g.complete(&routed, &mut Quiet).await.expect("its own").message.content, "mine");
        // With no price for that either, nobody is asked, and the model is named.
        routed.routed_from = Some("other".into());
        let e = g.complete(&routed, &mut Quiet).await.expect_err("no price");
        assert!(matches!(&e, LlmError::Unpriced(m) if m == "routed"), "{e}");
        let alone = Request { model: "alone".into(), ..Default::default() };
        assert!(matches!(g.complete(&alone, &mut Quiet).await, Err(LlmError::Unpriced(m)) if m == "alone"));
    }

    #[tokio::test]
    async fn a_model_a_request_on_the_side_passes_over_for_its_price_is_kept_to_be_said() {
        let server = MockServer::start().await;
        answers(&server, "own", said("mine"), 2).await;
        let g = limited(&server, &["own"]);
        let ask = Request { model: "routed".into(), routed_from: Some("own".into()), ..Default::default() };
        for _ in 0..2 {
            g.complete(&ask, &mut Quiet).await.expect("its own");
        }
        let unsaid = g.meter.take_unsaid();
        assert!(unsaid.len() == 1 && unsaid[0].starts_with("routed has no price"), "{unsaid:?}");
        assert!(g.meter.take_unsaid().is_empty());
    }

    /// A server that takes each request, begins an event stream, sends `piece` and hangs up in the middle of it.
    async fn breaks_after(piece: &'static str, times: usize) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let at = format!("http://{}", listener.local_addr().expect("address"));
        tokio::spawn(async move {
            for _ in 0..times {
                let (mut s, _) = listener.accept().await.expect("asked");
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                // The whole request is read first: a socket closed with bytes unread would reset the answer too.
                loop {
                    let n = s.read(&mut buf).await.expect("read");
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_ascii_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let len = head.split("content-length: ").nth(1).and_then(|l| l.split("\r\n").next()?.parse().ok());
                    if n == 0 || body.len() >= len.unwrap_or(0) {
                        break;
                    }
                }
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: 100000\r\n\r\n";
                s.write_all(format!("{head}{piece}").as_bytes()).await.expect("sent");
                s.shutdown().await.ok();
            }
        });
        at
    }

    #[tokio::test]
    async fn a_request_whose_stream_broke_before_it_was_shown_is_paid_for_at_each_try() {
        let server = MockServer::start().await;
        let mut g = limited(&server, &["m"]);
        g.base = breaks_after(": ping\n\n", 20).await;
        g.retries = 2;
        let ask = Request { model: "m".into(), messages: vec![Message::user("x".repeat(3500))], ..Default::default() };
        g.complete(&ask, &mut Quiet).await.expect_err("it never answers");
        let total = g.meter.total();
        assert_eq!((total.priced, total.approx, total.money.to_string().as_str()), (3, true, "0.003"));
    }

    #[tokio::test]
    async fn past_a_cost_limit_nobody_is_asked_by_any_copy_of_the_gateway() {
        let server = MockServer::start().await;
        answers(&server, "m", said("once"), 1).await;
        let g = limited(&server, &["m"]);
        g.meter.limit_run(crate::money::Money::parse("0.000001").expect("an amount"));
        let copy = g.clone();
        let ask = Request { model: "m".into(), messages: vec![Message::user("hello there")], ..Default::default() };
        copy.complete(&ask, &mut Quiet).await.expect("the first, which passes the limit");
        let mut falling = falling("m", "m");
        falling.brief = true;
        for r in [&ask, &falling] {
            let e = g.complete(r, &mut Quiet).await.expect_err("past the limit");
            assert!(matches!(e, LlmError::Cost(_)) && !e.passes_with_time(), "{e}");
        }
        assert!(!g.resting("m"), "the limit says nothing of the model");
        assert!(g.meter.total().approx, "nobody counted its tokens");
    }

    #[tokio::test]
    async fn a_model_that_fails_is_followed_by_the_next_of_the_fallback() {
        let server = MockServer::start().await;
        answers(&server, "down", ResponseTemplate::new(503).set_body_string("model server away"), 1).await;
        answers(&server, "up", said("from the second"), 1).await;
        let mut sink = Collect::default();
        let done = impatient(&server).complete(&falling("down", "up"), &mut sink).await.expect("the second answers");
        assert_eq!(done.message.content, "from the second");
        assert!(
            sink.notices.iter().any(|n| n.contains("down failed") && n.contains("asking up")),
            "{:?}",
            sink.notices
        );
    }

    #[tokio::test]
    async fn a_refused_key_or_a_limit_is_not_asked_of_another_model() {
        for status in [401, 429, 402] {
            let server = MockServer::start().await;
            answers(&server, "a", refused(status, "no"), 1).await;
            answers(&server, "b", said("not asked"), 0).await;
            impatient(&server).complete(&falling("a", "b"), &mut Quiet).await.expect_err("it stands");
        }
    }

    #[tokio::test]
    async fn a_refusal_goes_on_only_for_a_model_the_server_does_not_list() {
        // A safeguard's refusal of a model that is there stands, though its words name a model.
        let server = MockServer::start().await;
        serves_list(&server, &["a", "b"]).await;
        answers(&server, "a", refused(400, "this model may not answer that"), 1).await;
        answers(&server, "b", said("not asked"), 0).await;
        impatient(&server).complete(&falling("a", "b"), &mut Quiet).await.expect_err("it stands");
        let server = MockServer::start().await;
        serves_list(&server, &["b"]).await;
        answers(&server, "gone", refused(400, "Invalid model name"), 1).await;
        answers(&server, "b", said("from b"), 1).await;
        let done = impatient(&server).complete(&falling("gone", "b"), &mut Quiet).await.expect("b answers");
        assert_eq!(done.message.content, "from b");
    }

    #[tokio::test]
    async fn a_preferred_model_that_fails_is_passed_over_at_once_and_then_left_out_for_a_while() {
        // Whatever it says, a bad key too: the last one asked is the request's own way on.
        let server = MockServer::start().await;
        answers(&server, "wise", refused(401, "no"), 1).await;
        answers(&server, "away", ResponseTemplate::new(503).set_body_string("away"), 1).await;
        answers(&server, "mine", said("mine"), 3).await;
        let mut g = impatient(&server);
        g.outage_wait = Duration::from_secs(3600);
        g.tally = Some(Default::default());
        for model in ["wise", "away", "wise"] {
            let mut ask = falling(model, "mine");
            (ask.routed_from, ask.brief) = (Some("mine".into()), true);
            let done = g.complete(&ask, &mut Quiet).await.expect("the session's model answers");
            assert_eq!(done.message.content, "mine");
            assert!(g.resting(model));
        }
        let asked = g.tally.as_ref().and_then(|t| t.lock().ok().map(|t| t.requests));
        assert_eq!(asked, Some(3), "the answers are counted, not the refusals");
        assert!(!g.resting("mine"));
    }

    #[tokio::test]
    async fn a_preferred_model_is_tried_once_more_at_most_and_its_line_is_not_waited_in() {
        let server = MockServer::start().await;
        answers(&server, "away", ResponseTemplate::new(503), 2).await;
        answers(&server, "full", refused(400, "full is busy: 2 answers wait for it. Try again in 300 seconds."), 1)
            .await;
        answers(&server, "mine", said("mine"), 2).await;
        let g = gateway(&server);
        for model in ["away", "full"] {
            let mut ask = falling(model, "mine");
            (ask.routed_from, ask.brief) = (Some("mine".into()), true);
            let done = tokio::time::timeout(Duration::from_secs(60), g.complete(&ask, &mut Quiet)).await;
            assert_eq!(done.expect("not waited for").expect("mine answers").message.content, "mine");
        }
    }

    #[tokio::test]
    async fn a_providers_unknown_model_is_followed_by_the_fallback() {
        let server = MockServer::start().await;
        answers(&server, "retired", refused(404, "no such model"), 1).await;
        answers(&server, "good", said("from the good one"), 1).await;
        let p = Provider::parse("openai", &serde_json::json!({"url": server.uri()})).expect("p");
        let g = Gateway::standalone(vec![(p, Secret::new("sk-p"))], None).expect("g");
        let done = g.complete(&falling("openai:retired", "openai:good"), &mut Quiet).await.expect("good answers");
        assert_eq!(done.message.content, "from the good one");
    }

    #[tokio::test]
    async fn a_window_too_small_for_a_routes_model_is_asked_of_the_requests_own() {
        let server = MockServer::start().await;
        let full = refused(400, "the prompt is too long: maximum context length is 16384 tokens");
        answers(&server, "small", full.clone(), 2).await;
        answers(&server, "mine", said("it fits here"), 1).await;
        let g = impatient(&server);
        let mut req = Request { model: "small".into(), routed_from: Some("mine".into()), ..Default::default() };
        assert_eq!(g.complete(&req, &mut Quiet).await.expect("mine").message.content, "it fits here");
        // The shared cache full is a wait: nobody else is asked, and the overflow says whose it is.
        answers(&server, "other", refused(500, "the shared KV cache is full: exceeds the available context"), 0).await;
        req.routed_from = Some("small".into());
        req.model = "small".into();
        let e = g.complete(&req, &mut Quiet).await.expect_err("its own refuses");
        assert!(matches!(e, LlmError::ContextOverflow { ref overflow, .. } if !overflow.other_model), "{e:?}");
    }

    #[tokio::test]
    async fn a_fallbacks_small_window_leaves_the_failure_of_the_requests_own_model() {
        let server = MockServer::start().await;
        let full = refused(400, "the prompt is too long: maximum context length is 16384 tokens");
        answers(&server, "mine", ResponseTemplate::new(503).set_body_string("model server away"), 1).await;
        answers(&server, "small", full, 1).await;
        let mut sink = Collect::default();
        let e = impatient(&server).complete(&falling("mine", "small"), &mut sink).await.expect_err("neither");
        assert!(e.to_string().contains("model server away"), "{e:?}");
        assert!(!matches!(e, LlmError::ContextOverflow { .. }), "{e:?}");
        assert!(sink.notices.iter().any(|n| n.contains("small cannot take")), "{:?}", sink.notices);
    }

    /// A server whose first answer is half of one and then silence, and whose later ones are whole.
    async fn stalls_once() -> (Gateway, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bound");
        let addr = listener.local_addr().expect("addr");
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut c, _)) = listener.accept().await {
                let before = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = c.read(&mut buf).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                let body = if before == 0 {
                    sse(&[r#"{"choices":[{"delta":{"content":"half"},"finish_reason":null}]}"#])
                } else {
                    one_word("whole")
                };
                let _ = c.write_all(format!("{head}{body}").as_bytes()).await;
                // The first kept open and silent: a stall.
                if before == 0 {
                    held.push(c);
                }
            }
        });
        let mut g = Gateway::new(&format!("http://{addr}"), Secret::new("sk-test"), None).expect("gw");
        g.stall = Duration::from_millis(300);
        (g, asked)
    }

    #[tokio::test]
    async fn nothing_goes_to_another_model_once_some_of_an_answer_was_shown() {
        let (g, asked) = stalls_once().await;
        let mut sink = Collect::default();
        // What was shown is kept, as for a stream that dropped: the agent asks the model to carry on.
        let c = g.complete(&falling("a", "b"), &mut sink).await.expect("kept");
        assert_eq!((c.message.content.as_str(), c.finish), ("half", Finish::Dropped));
        assert_eq!(sink.text, "half");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_answer_nobody_is_shown_is_asked_of_the_fallback_when_it_stalls() {
        let (g, asked) = stalls_once().await;
        let done = g.complete(&falling("a", "b"), &mut Quiet).await.expect("b answers");
        assert_eq!(done.message.content, "whole");
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn no_route_is_the_request_as_it_was() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(body_partial_json(serde_json::json!({"model": "m"})))
            .respond_with(ResponseTemplate::new(200).set_body_string(one_word("plain")))
            .mount(&server)
            .await;
        let g = gateway(&server);
        let req = Request { model: "m".into(), what: Some("turn"), ..Default::default() };
        assert_eq!(g.complete(&req, &mut Quiet).await.expect("plain").message.content, "plain");
    }

    #[tokio::test]
    async fn a_server_that_answered_before_a_restart_is_waited_for_when_its_name_does_not_resolve() {
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join("reached-servers");
        // A request answered writes the server down.
        let server = away(503, 1).await;
        let (mut g, _) = unwaiting(&server.uri());
        g.remember_reached(file.clone());
        g.complete(&ask(), &mut Collect::default()).await.expect("answered");
        let kept = std::fs::read_to_string(&file).expect("kept");
        assert_eq!(kept.trim(), origin(&server.uri()));
        // A new process that cannot resolve that name yet waits; without what was written it gives up.
        let base = "http://gateway.invalid";
        std::fs::write(&file, format!("{}\n", origin(base))).expect("written");
        for known in [true, false] {
            let (mut g, slept) = unwaiting(base);
            g.outage_wait = Duration::from_secs(600);
            if known {
                g.remember_reached(file.clone());
            }
            let e = g.complete(&ask(), &mut Collect::default()).await.expect_err("never back");
            assert_eq!(e.passes_with_time(), known, "{e:?}");
            let total: Duration = slept.lock().expect("slept").iter().sum();
            assert_eq!(total >= Duration::from_secs(600), known, "{total:?}");
        }
    }
}
