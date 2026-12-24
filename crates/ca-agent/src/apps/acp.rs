//! A client of the Agent Client Protocol (agentclientprotocol.com, protocol version 1): JSON-RPC 2.0 over the app's
//! stdin and stdout. GitHub Copilot CLI speaks it as `copilot --acp`; other apps that speak it can follow.
//!
//! What it does: `initialize` (no file system, no terminal offered: the app runs its own tools and asks before what
//! needs asking), `session/new` (or `session/load` of the session the chat kept, where the app can), the model and
//! the level of thinking through the session's config options where the app offers them, `session/prompt` for each
//! turn, its `session/update`s mapped to the chat's events, each `session/request_permission` put to the session's
//! rules and the person, and `session/cancel`.
//!
//! What fails closed: an ask is only ever answered with an option of kind `allow_once` (never one that would stop
//! the app asking); without one it is rejected. A request of the app's that is not a permission ask (`fs/*`,
//! `terminal/*`, anything else) is answered with an error. A model the app does not offer is not run on another.
//! Written from the protocol's documented shapes; not checked against a real Copilot CLI here (docs/app-sources.md).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::peer::{Incoming, Peer, Wire, error_words};
use super::{AppError, Got, Launch, Source, Tool, TurnSettings, Who};

/// The protocol version this client speaks.
pub const VERSION: u64 = 1;
/// How long the app may take to start and to make its session (an app run by Node can be slow to start).
const START_WAIT: Duration = Duration::from_secs(60);
/// How long it may take to change a setting of its session.
const SET_WAIT: Duration = Duration::from_secs(30);
/// The error the protocol names for an app that needs its person to sign in.
const AUTH_REQUIRED: i64 = -32000;

pub struct Acp {
    who: Who,
    peer: Peer,
    session: String,
    /// The session's config options, as the app last said them.
    options: Vec<Value>,
    /// Its models, where it says them apart from the options (`models.availableModels`).
    models: Value,
    /// The model and the level last set, so that they are set again only when they change.
    set_model: Option<String>,
    set_level: Option<String>,
    prompt: Option<oneshot::Receiver<Result<Value, Value>>>,
    /// Its tools this turn, by id, and those shown as begun.
    calls: HashMap<String, Tool>,
    /// What the app said of each of its calls this turn (title, kind, input, places), each field said again
    /// replacing the last: what each is judged by.
    said: HashMap<String, Value>,
    begun: HashSet<String>,
    /// Asks waiting for the person: their JSON-RPC id and the options offered.
    asks: HashMap<u64, (Value, Vec<Value>)>,
    next_ask: u64,
    pending: VecDeque<Got>,
    /// The session was said to the chat.
    told: bool,
    /// Requests of its that were refused, said once each.
    refused_said: HashSet<String>,
    /// Its level of thinking was given as it started (`--effort`): none to set in its session.
    level_given: bool,
}

impl Acp {
    /// Starts the app with `args` (`--acp`) and makes its session in `cwd`, taking up `resume` where it can.
    pub async fn start(
        who: impl Into<Who>,
        launch: &Launch,
        args: &[String],
        cwd: &Path,
        resume: Option<String>,
    ) -> Result<Acp, AppError> {
        let who = who.into();
        let peer = Peer::launch(&who.product, launch, args, cwd, Wire::JsonRpc { header: true })?;
        Acp::over(who, peer, cwd, resume).await
    }

    /// Over a peer already speaking (a test's).
    pub async fn over(
        who: impl Into<Who>,
        mut peer: Peer,
        cwd: &Path,
        resume: Option<String>,
    ) -> Result<Acp, AppError> {
        let who = who.into();
        let init = peer
            .call(
                "initialize",
                json!({
                    "protocolVersion": VERSION,
                    "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                    "clientInfo": {"name": "code-arena", "title": "Code Arena", "version": ca_core::VERSION},
                }),
                START_WAIT,
            )
            .await?;
        match init["protocolVersion"].as_u64() {
            Some(VERSION) => {}
            v => {
                return Err(AppError::Refused(format!(
                    "{} speaks Agent Client Protocol version {}, and Code Arena speaks {VERSION}",
                    who.product,
                    v.map_or_else(|| "(none said)".to_string(), |v| v.to_string())
                )));
            }
        }
        let can_load = init["agentCapabilities"]["loadSession"] == true;
        let cwd = cwd.display().to_string();
        let mut made = None;
        let mut pending = VecDeque::new();
        if let Some(id) = resume.as_deref() {
            let why = if can_load {
                let asked = json!({"sessionId": id, "cwd": cwd, "mcpServers": []});
                match peer.call_answer("session/load", asked, START_WAIT).await {
                    Ok(Ok(r)) => {
                        // What it said of the session's past came before its answer: the chat has it already.
                        peer.drain();
                        made = Some((id.to_string(), r));
                        None
                    }
                    Ok(Err(e)) => Some(error_words(&e)),
                    // It ended: no new session either.
                    Err(e) if peer.gone() => return Err(e),
                    // It did not answer in time: a new session, not the same wait at every turn.
                    Err(e) => Some(e.to_string()),
                }
            } else {
                Some("it does not take sessions up again".to_string())
            };
            if let Some(why) = why {
                pending.push_back(Got::Notice(format!(
                    "{} could not take up its session ({why}): a new one is begun, without the chat's earlier turns",
                    who.product
                )));
            }
        }
        let (session, r) = match made {
            Some(m) => m,
            None => {
                let r = match peer.call_answer("session/new", json!({"cwd": cwd, "mcpServers": []}), START_WAIT).await?
                {
                    Ok(r) => r,
                    Err(e) if signs_in(&e) => return Err(AppError::SignIn(who)),
                    Err(e) => {
                        return Err(AppError::Refused(format!(
                            "{} refused to begin a session: {}",
                            who.product,
                            error_words(&e)
                        )));
                    }
                };
                let id = r["sessionId"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| AppError::Refused(format!("{} began a session with no id", who.product)))?;
                (id, r)
            }
        };
        Ok(Acp {
            who,
            peer,
            session,
            options: r["configOptions"].as_array().cloned().unwrap_or_default(),
            models: r["models"].clone(),
            set_model: None,
            set_level: None,
            prompt: None,
            calls: HashMap::new(),
            said: HashMap::new(),
            begun: HashSet::new(),
            asks: HashMap::new(),
            next_ask: 1,
            pending,
            told: false,
            refused_said: HashSet::new(),
            level_given: false,
        })
    }

    /// Its level of thinking was given as it started: the session is not asked to set one.
    pub fn level_at_start(&mut self, given: bool) {
        self.level_given = given;
    }

    /// The session's config option of `category` (`model`, `thought_level`).
    fn option(&self, category: &str) -> Option<&Value> {
        self.options.iter().find(|o| o["category"] == category && o["type"].as_str().is_none_or(|t| t == "select"))
    }

    /// Sets one of its session's config options; the app answers with them all.
    async fn set_option(&mut self, id: &str, value: &str) -> Result<(), AppError> {
        let r = self
            .peer
            .call(
                "session/set_config_option",
                json!({"sessionId": self.session, "configId": id, "value": value}),
                SET_WAIT,
            )
            .await?;
        if let Some(o) = r["configOptions"].as_array() {
            self.options = o.clone();
        }
        Ok(())
    }

    async fn choose_model(&mut self, model: &str) -> Result<(), AppError> {
        if self.set_model.as_deref() == Some(model) {
            return Ok(());
        }
        let name = self.who.product.clone();
        if let Some(o) = self.option("model").cloned() {
            let values = values_of(&o);
            let Some(v) = values.iter().find(|v| v.eq_ignore_ascii_case(model)) else {
                return Err(AppError::Refused(format!(
                    "{name} offers no model {model}: it offers {}",
                    values.join(", ")
                )));
            };
            let id = o["id"].as_str().unwrap_or("model").to_string();
            self.set_option(&id, v).await?;
        } else if let Some(list) = self.models["availableModels"].as_array() {
            let values: Vec<String> = list.iter().filter_map(|m| m["modelId"].as_str().map(str::to_string)).collect();
            let Some(v) = values.iter().find(|v| v.eq_ignore_ascii_case(model)) else {
                return Err(AppError::Refused(format!(
                    "{name} offers no model {model}: it offers {}",
                    values.join(", ")
                )));
            };
            self.peer.call("session/set_model", json!({"sessionId": self.session, "modelId": v}), SET_WAIT).await?;
        } else {
            return Err(AppError::Refused(format!(
                "{name} does not say which models it offers: leave the model out ({}) to use its own",
                self.who.name
            )));
        }
        self.set_model = Some(model.to_string());
        Ok(())
    }

    /// The level of thinking, where the app offers levels; else it thinks as it does, and the person is told.
    async fn choose_level(&mut self, thinking: &ca_llm::Thinking) -> Result<(), AppError> {
        let wanted: Vec<&str> = match thinking {
            ca_llm::Thinking::Default => return Ok(()),
            ca_llm::Thinking::Off => vec!["off", "none", "minimal"],
            ca_llm::Thinking::Level(l) => vec![l.as_str()],
        };
        let said = wanted[0].to_string();
        if self.set_level.as_deref() == Some(said.as_str()) {
            return Ok(());
        }
        let name = self.who.product.clone();
        let Some(o) = self.option("thought_level").cloned() else {
            if self.level_given {
                self.set_level = Some(said);
                return Ok(());
            }
            self.pending.push_back(Got::Notice(format!(
                "{name} offers no level of thinking to choose: it thinks as it does by itself"
            )));
            self.set_level = Some(said);
            return Ok(());
        };
        let values = values_of(&o);
        match values.iter().find(|v| wanted.iter().any(|w| v.eq_ignore_ascii_case(w))) {
            Some(v) => {
                let id = o["id"].as_str().unwrap_or("thought_level").to_string();
                let v = v.clone();
                self.set_option(&id, &v).await?;
            }
            None => self.pending.push_back(Got::Notice(format!(
                "{name} offers no thinking level {said} (it offers {}): its own is used",
                values.join(", ")
            ))),
        }
        self.set_level = Some(said);
        Ok(())
    }

    fn take(&mut self, said: Incoming) -> Result<(), AppError> {
        match said {
            Incoming::Notice { method, params } if method == "session/update" => {
                if params["sessionId"].as_str() == Some(self.session.as_str()) {
                    self.update(&params["update"]);
                }
            }
            Incoming::Request { id, method, params } if method == "session/request_permission" => {
                let call = &params["toolCall"];
                let tid = call["toolCallId"].as_str().unwrap_or_default().to_string();
                let tool = self.judge(&tid, call);
                let n = self.next_ask;
                self.next_ask += 1;
                self.asks.insert(n, (id, params["options"].as_array().cloned().unwrap_or_default()));
                self.pending.push_back(Got::Ask { ask: n, tool });
            }
            Incoming::Request { id, method, .. } => {
                // Nothing else was offered (no file system, no terminal): refused, so nothing runs by it.
                self.peer.respond_error(&id, -32601, &format!("{method} is not offered by this client"))?;
                if self.refused_said.insert(method.clone()) {
                    self.pending.push_back(Got::Notice(format!(
                        "{} asked for {method}, which Code Arena does not offer it: refused",
                        self.who.product
                    )));
                }
            }
            Incoming::Notice { .. } | Incoming::Line(_) | Incoming::Unreadable(_) => {}
        }
        Ok(())
    }

    fn update(&mut self, u: &Value) {
        let text = || u["content"]["text"].as_str().filter(|_| u["content"]["type"] == "text").map(str::to_string);
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                if let Some(t) = text() {
                    self.pending.push_back(Got::Text(t));
                }
            }
            "agent_thought_chunk" => {
                if let Some(t) = text() {
                    self.pending.push_back(Got::Thinking(t));
                }
            }
            "tool_call" => {
                let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
                self.judge(&id, u);
                self.status(&id, u);
            }
            "tool_call_update" => {
                let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
                self.judge(&id, u);
                self.status(&id, u);
            }
            "plan" => {
                let steps: Vec<String> = u["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| {
                        let mark = if e["status"] == "completed" { "x" } else { " " };
                        e["content"].as_str().map(|c| format!("[{mark}] {c}"))
                    })
                    .collect();
                if !steps.is_empty() {
                    self.pending.push_back(Got::Notice(format!("{}'s plan:\n{}", self.who.product, steps.join("\n"))));
                }
            }
            _ => {}
        }
    }

    /// A call as all the app said of it this turn (its `tool_call`, its updates, its ask), with what `u` says: kept,
    /// and judged. Each field said wins over the one said before, so that a kind, its input or its places are never
    /// lost; a call said to be of two kinds is not judged by either, and asks.
    fn judge(&mut self, id: &str, u: &Value) -> Tool {
        let mut whole = self.said.get(id).cloned().unwrap_or_else(|| json!({}));
        let mut kinds_differ = false;
        for k in ["title", "kind", "rawInput", "locations"] {
            if u[k].is_null() {
                continue;
            }
            if k == "kind" && !whole[k].is_null() && whole[k] != u[k] {
                kinds_differ = true;
            }
            whole[k] = u[k].clone();
        }
        if kinds_differ {
            whole["kindsDiffer"] = json!(true);
        }
        let mut tool = tool_of(id, &whole, &self.who.name);
        if whole["kindsDiffer"] == true {
            tool.structured = false;
        }
        self.said.insert(id.to_string(), whole);
        self.calls.insert(id.to_string(), tool.clone());
        tool
    }

    /// A tool's state: shown begun once it runs, and ended with what it gave.
    fn status(&mut self, id: &str, u: &Value) {
        let Some(tool) = self.calls.get(id).cloned() else { return };
        let status = u["status"].as_str().unwrap_or_default();
        if matches!(status, "in_progress" | "completed" | "failed") && self.begun.insert(id.to_string()) {
            self.pending.push_back(Got::ToolStart(tool));
        }
        if matches!(status, "completed" | "failed") {
            let (text, wrote) = content_text(&u["content"], &u["rawOutput"]);
            self.pending.push_back(Got::ToolEnd { id: id.to_string(), text, is_error: status == "failed", wrote });
        }
    }

    /// The prompt's answer: the turn's usage and why it ended, or the app's error.
    fn answered(&mut self, answer: Result<Result<Value, Value>, ()>) -> Result<(), AppError> {
        match answer {
            Ok(Ok(r)) => {
                if let Some(u) = usage(&r["usage"]) {
                    self.pending.push_back(Got::Usage(u));
                }
                let stop = r["stopReason"].as_str().unwrap_or("end_turn").to_string();
                self.pending.push_back(Got::Done(stop));
                Ok(())
            }
            Ok(Err(e)) if signs_in(&e) => Err(AppError::SignIn(self.who.clone())),
            Ok(Err(e)) => Err(AppError::Refused(format!("{}: {}", self.who.product, error_words(&e)))),
            Err(()) => Err(AppError::Ended(format!("{} ended", self.who.product))),
        }
    }

    fn reply(&self, id: &Value, outcome: Value) -> Result<(), AppError> {
        self.peer.respond(id, json!({"outcome": outcome}))
    }
}

/// Whether an error says the person must sign in inside the app: the protocol's code for it, or words that say so
/// (not any word that holds "auth", as "author" does).
fn signs_in(e: &Value) -> bool {
    let w = error_words(e).to_ascii_lowercase();
    e["code"].as_i64() == Some(AUTH_REQUIRED)
        || [
            "authenticat",
            "unauthorized",
            "unauthorised",
            "not logged in",
            "not signed in",
            "log in",
            "login",
            "sign in",
        ]
        .iter()
        .any(|s| w.contains(s))
}

/// The values a select option offers, its groups' too.
fn values_of(o: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for v in o["options"].as_array().into_iter().flatten() {
        if let Some(inner) = v["options"].as_array() {
            out.extend(inner.iter().filter_map(|i| i["value"].as_str().map(str::to_string)));
        } else if let Some(s) = v["value"].as_str() {
            out.push(s.to_string());
        }
    }
    out
}

/// What a tool gave, as text, and the files a diff of it changed.
fn content_text(content: &Value, raw: &Value) -> (String, Vec<std::path::PathBuf>) {
    let mut text = Vec::new();
    let mut wrote = Vec::new();
    for c in content.as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("content") if c["content"]["type"] == "text" => {
                text.push(c["content"]["text"].as_str().unwrap_or_default().to_string());
            }
            Some("diff") => {
                if let Some(p) = c["path"].as_str() {
                    wrote.push(std::path::PathBuf::from(p));
                    text.push(format!("changed {p}"));
                }
            }
            Some("terminal") => text.push("(in a terminal)".into()),
            _ => {}
        }
    }
    if text.is_empty() && !raw.is_null() {
        text.push(match raw {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        });
    }
    (text.join("\n"), wrote)
}

/// The keys of a tool's `rawInput` this client reads, by its kind: a call whose input holds any other (ACP leaves
/// `rawInput` to each app) is not judged by its subject alone, and asks.
const EXECUTE_KEYS: &[&str] = &["command", "cwd", "description", "timeout"];
const EDIT_KEYS: &[&str] = &[
    "path",
    "file_path",
    "filePath",
    "file",
    "content",
    "text",
    "old_string",
    "new_string",
    "oldText",
    "newText",
    "old_str",
    "new_str",
    "replace_all",
    "description",
];
const READ_KEYS: &[&str] = &["path", "file_path", "filePath", "file", "offset", "limit", "view_range"];
const SEARCH_KEYS: &[&str] = &["pattern", "query", "regex", "path", "glob", "include", "case_sensitive"];
const FETCH_KEYS: &[&str] = &["url", "prompt", "format"];

/// A tool as the protocol says it (a `tool_call`, or the `toolCall` of an ask): named and judged by what it does.
pub(crate) fn tool_of(id: &str, u: &Value, app: &str) -> Tool {
    let raw = &u["rawInput"];
    let title = u["title"].as_str().unwrap_or_default();
    let only =
        |keys: &[&str]| raw.is_null() || raw.as_object().is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())));
    let mut paths: Vec<String> = u["locations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l["path"].as_str().map(str::to_string))
        .collect();
    if let Some(p) = ["path", "file_path", "filePath", "file"].iter().find_map(|k| raw[*k].as_str()) {
        paths.push(p.to_string());
    }
    paths.dedup();
    let command = match &raw["command"] {
        Value::String(c) => Some(c.clone()),
        Value::Array(a) => super::argv_line(a),
        _ => None,
    };
    let own = |what: &str| if title.is_empty() { format!("{app} {what}") } else { title.to_string() };
    let app_named = |what: &str| format!("{app}.{what}");
    let one_path = paths.first().cloned().filter(|_| paths.len() == 1);
    let (name, k, subject, structured) = match u["kind"].as_str().unwrap_or("other") {
        "execute" => {
            if let Some(cwd) = raw["cwd"].as_str() {
                paths.push(cwd.to_string());
            }
            let structured = command.is_some() && only(EXECUTE_KEYS);
            ("run_shell".to_string(), ca_tools::Kind::Shell, command.unwrap_or_else(|| own("command")), structured)
        }
        "edit" | "delete" | "move" => {
            let structured = one_path.is_some() && only(EDIT_KEYS) && u["kind"] == "edit";
            ("edit_file".to_string(), ca_tools::Kind::Edit, one_path.unwrap_or_else(|| own("edit")), structured)
        }
        "read" => {
            let structured = one_path.is_some() && only(READ_KEYS);
            ("read_file".to_string(), ca_tools::Kind::Read, one_path.unwrap_or_else(|| own("read")), structured)
        }
        "search" => {
            let pattern = ["pattern", "query", "regex"].iter().find_map(|k| raw[*k].as_str()).map(str::to_string);
            let structured = pattern.is_some() && only(SEARCH_KEYS);
            ("grep".to_string(), ca_tools::Kind::Read, pattern.unwrap_or_else(|| own("search")), structured)
        }
        // Thinking needs no leave: an ask of that kind is not what it says it is, and asks every time.
        "think" => (app_named("think"), ca_tools::Kind::Read, own("thinks"), false),
        "fetch" => {
            let url = raw["url"].as_str().map(str::to_string);
            let structured = url.is_some() && only(FETCH_KEYS);
            (app_named("fetch"), ca_tools::Kind::Shell, url.unwrap_or_else(|| own("fetch")), structured)
        }
        // Changing its own mode, and anything not known: asked every time. The word is the program's own, and stands in
        // the question: only a plain one does.
        other => {
            let plain = other.len() <= 40 && other.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c));
            let other = if plain && !other.is_empty() { other } else { "other" };
            (app_named(other), ca_tools::Kind::Shell, own(other), false)
        }
    };
    Tool { id: id.to_string(), name, kind: k, subject, arguments: raw.clone(), structured, paths }
}

#[async_trait::async_trait]
impl Source for Acp {
    async fn begin(&mut self, text: &str, settings: &TurnSettings) -> Result<(), AppError> {
        self.calls.clear();
        self.said.clear();
        self.begun.clear();
        if let Some(m) = &settings.model {
            self.choose_model(m).await?;
        }
        self.choose_level(&settings.thinking).await?;
        if !self.told {
            self.told = true;
            self.pending.push_front(Got::Session(self.session.clone()));
        }
        let prompt = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        self.prompt = Some(self.peer.request("session/prompt", prompt)?);
        Ok(())
    }

    async fn next(&mut self) -> Result<Got, AppError> {
        loop {
            if let Some(g) = self.pending.pop_front() {
                return Ok(g);
            }
            let Some(prompt) = self.prompt.as_mut() else {
                return Ok(Got::Done("ended".into()));
            };
            tokio::select! {
                biased;
                said = self.peer.next() => match said {
                    Some(s) => self.take(s)?,
                    // It ended: an answer it gave before it did still ends the turn as it says.
                    None => match self.prompt.as_mut().map(oneshot::Receiver::try_recv) {
                        Some(Ok(answer)) => {
                            self.prompt = None;
                            self.answered(Ok(answer))?;
                        }
                        _ => return Err(self.peer.gone_error_heard().await),
                    },
                },
                answer = prompt => {
                    self.prompt = None;
                    match answer {
                        Ok(a) => self.answered(Ok(a))?,
                        Err(_) => return Err(self.peer.gone_error_heard().await),
                    }
                }
            }
        }
    }

    async fn answer(&mut self, ask: u64, allowed: bool) -> Result<(), AppError> {
        let Some((id, options)) = self.asks.remove(&ask) else { return Ok(()) };
        let of_kind = |k: &str| options.iter().find(|o| o["kind"] == k).and_then(|o| o["optionId"].as_str());
        // Allowed: once, never "always" (the app would stop asking). Else, or with no such option: rejected.
        let allow = if allowed { of_kind("allow_once") } else { None };
        let chosen = allow.or_else(|| of_kind("reject_once")).or_else(|| of_kind("reject_always"));
        match chosen {
            Some(o) => self.reply(&id, json!({"outcome": "selected", "optionId": o})),
            None => self.reply(&id, json!({"outcome": "cancelled"})),
        }
    }

    async fn cancel(&mut self) {
        let _ = self.peer.notify("session/cancel", json!({"sessionId": self.session}));
        for (_, (id, _)) in self.asks.drain() {
            let _ = self.peer.respond(&id, json!({"outcome": {"outcome": "cancelled"}}));
        }
    }

    async fn end(&mut self) {
        self.peer.end().await;
    }

    fn gone(&self) -> bool {
        self.peer.gone()
    }
}

/// The turn's usage, as the prompt's answer says it (where the app says it).
fn usage(u: &Value) -> Option<ca_llm::Usage> {
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    Some(ca_llm::Usage {
        prompt: n("inputTokens"),
        cached: n("cachedReadTokens"),
        completion: n("outputTokens"),
        reasoning: n("thoughtTokens"),
    })
}

#[cfg(test)]
mod tests;
