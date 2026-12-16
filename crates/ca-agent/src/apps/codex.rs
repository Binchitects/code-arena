//! Codex CLI through its app-server (`codex app-server`): JSON-RPC over stdio with the `jsonrpc` header left out,
//! the installed app signed in by the person (`codex login`, ChatGPT or their own key) and never seen here.
//!
//! A turn runs in the app's thread (kept with the chat, resumed with `thread/resume`) with `approvalPolicy:
//! "untrusted"` (only what Codex holds safe runs without asking) and a sandbox by the session's mode: `readOnly` in
//! plan and ask modes (any write must ask), `workspaceWrite` limited to the session's folder in auto-edit and yolo.
//! Never `danger-full-access` and never `never`. Its approvals are answered `accept` or `decline` only (never
//! `acceptForSession`), a request for write access to a root for the rest of the session is declined, and any other
//! request of the app's is answered with an error. Written from the app-server's documented shapes (read
//! 2026-12-16); not run against a real Codex here (docs/app-sources.md).

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::peer::{Incoming, Peer, Wire, error_words};
use super::{AppError, AppKind, Got, Launch, Source, Tool, TurnSettings};
use crate::policy::Mode;

const KIND: AppKind = AppKind::Codex;
/// How long its start and a turn's start may take.
const WAIT: Duration = Duration::from_secs(60);
const APPROVAL: &str = "untrusted";
/// The fields of an approval this client reads (`itemId` names what it is about; a command's `command`, `cwd` and
/// the actions Codex read in it are judged): an approval that says anything else (more leave, another place, the
/// network) is not judged by what is read of it, and asks.
const COMMAND_KEYS: &[&str] =
    &["threadId", "turnId", "itemId", "approvalId", "reason", "command", "cwd", "commandActions"];
const CHANGE_KEYS: &[&str] = &["threadId", "turnId", "itemId", "approvalId", "reason", "grantRoot"];

pub struct Codex {
    peer: Peer,
    cwd: String,
    /// The app's thread: kept with the chat; one to take up before the first turn.
    thread: Option<String>,
    resume: Option<String>,
    turn: Option<String>,
    pending: VecDeque<Got>,
    /// Asks waiting for the person, by the id of the app's request.
    asks: HashMap<u64, Value>,
    next_ask: u64,
    /// Tools seen begun this turn, by item id.
    calls: HashMap<String, Tool>,
    usage: ca_llm::Usage,
    cancelled: bool,
}

impl Codex {
    pub async fn start(launch: &Launch, cwd: &Path, resume: Option<String>) -> Result<Codex, AppError> {
        let peer = Peer::start(
            KIND.product(),
            &launch.program,
            &["app-server".to_string()],
            cwd,
            &launch.env,
            Wire::JsonRpc { header: false },
        )?;
        Codex::over(peer, cwd, resume).await
    }

    /// Over a peer already speaking (a test's).
    pub async fn over(mut peer: Peer, cwd: &Path, resume: Option<String>) -> Result<Codex, AppError> {
        let info =
            json!({"clientInfo": {"name": "code_arena", "title": "Code Arena", "version": env!("CARGO_PKG_VERSION")}});
        peer.call("initialize", info, WAIT).await?;
        peer.notify("initialized", json!({}))?;
        // Whether it is signed in (an account, or none needed): never what the account is.
        if let Ok(a) = peer.call_answer("account/read", json!({}), WAIT).await?
            && a["account"].is_null()
            && a["requiresOpenaiAuth"] == true
        {
            return Err(AppError::SignIn(KIND));
        }
        Ok(Codex {
            peer,
            cwd: cwd.to_string_lossy().into_owned(),
            thread: None,
            resume,
            turn: None,
            pending: VecDeque::new(),
            asks: HashMap::new(),
            next_ask: 1,
            calls: HashMap::new(),
            usage: ca_llm::Usage::default(),
            cancelled: false,
        })
    }

    /// The sandbox of a mode: where a write must ask, nothing is writable.
    fn sandbox(&self, mode: Mode) -> (&'static str, Value) {
        match mode {
            Mode::Plan | Mode::Ask => ("read-only", json!({"type": "readOnly"})),
            Mode::AutoEdit | Mode::Yolo => {
                ("workspace-write", json!({"type": "workspaceWrite", "writableRoots": [self.cwd]}))
            }
        }
    }

    async fn thread(&mut self, settings: &TurnSettings) -> Result<String, AppError> {
        if let Some(t) = &self.thread {
            return Ok(t.clone());
        }
        let (sandbox, _) = self.sandbox(settings.mode);
        let mut params = json!({"cwd": self.cwd, "approvalPolicy": APPROVAL, "sandbox": sandbox});
        if let Some(m) = &settings.model {
            params["model"] = json!(m);
        }
        let mut id = None;
        if let Some(r) = self.resume.take() {
            let mut p = params.clone();
            p["threadId"] = json!(r);
            match self.peer.call_answer("thread/resume", p, WAIT).await? {
                Ok(v) => {
                    looser(&v, settings.mode)?;
                    id = v["thread"]["id"].as_str().map(str::to_string);
                }
                Err(e) => self.pending.push_back(Got::Notice(format!(
                    "Codex CLI could not take up its thread ({}): a new one is begun",
                    error_words(&e)
                ))),
            }
        }
        let id = match id {
            Some(id) => id,
            None => {
                let v = self.peer.call("thread/start", params, WAIT).await?;
                looser(&v, settings.mode)?;
                v["thread"]["id"]
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| AppError::Refused("Codex CLI began a thread with no id".into()))?
            }
        };
        self.thread = Some(id.clone());
        self.pending.push_back(Got::Session(id.clone()));
        Ok(id)
    }

    fn notice(&mut self, method: &str, p: &Value) -> Result<(), AppError> {
        match method {
            "item/agentMessage/delta" => {
                self.pending.push_back(Got::Text(p["delta"].as_str().unwrap_or_default().to_string()));
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.pending.push_back(Got::Thinking(p["delta"].as_str().unwrap_or_default().to_string()));
            }
            // Kept until it is asked about or ends: one it asks about is shown begun only once allowed.
            "item/started" => {
                if let Some(tool) = tool_of(&p["item"]) {
                    self.calls.insert(tool.id.clone(), tool);
                }
            }
            "item/completed" => {
                let item = &p["item"];
                let id = item["id"].as_str().unwrap_or_default().to_string();
                let Some(tool) = self.calls.remove(&id).or_else(|| tool_of(item)) else { return Ok(()) };
                let status = item["status"].as_str().unwrap_or_default();
                let is_error = status != "completed" || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                let text = match item["type"].as_str() {
                    Some("commandExecution") => item["aggregatedOutput"].as_str().unwrap_or_default().to_string(),
                    Some("fileChange") => {
                        changes(item).iter().map(|(path, kind)| format!("{kind} {path}")).collect::<Vec<_>>().join("\n")
                    }
                    _ => item["result"].to_string(),
                };
                let wrote = if item["type"] == "fileChange" && !is_error {
                    tool.paths.iter().map(std::path::PathBuf::from).collect()
                } else {
                    vec![]
                };
                self.pending.push_back(Got::ToolStart(tool));
                self.pending.push_back(Got::ToolEnd { id, text, is_error, wrote });
            }
            "thread/tokenUsage/updated" => {
                // Each update's `last` is one call of the model's; a turn's usage is theirs together.
                let l = &p["tokenUsage"]["last"];
                let n = |k: &str| l[k].as_u64().unwrap_or(0);
                self.usage.prompt += n("inputTokens");
                self.usage.cached += n("cachedInputTokens");
                self.usage.completion += n("outputTokens");
                self.usage.reasoning += n("reasoningOutputTokens");
            }
            "error" if p["willRetry"] == true => {
                let why = p["error"]["message"].as_str().unwrap_or("an error");
                self.pending.push_back(Got::Notice(format!("Codex CLI is trying again ({why})")));
            }
            "turn/completed" => {
                let turn = &p["turn"];
                if self.turn.as_deref().is_some_and(|t| turn["id"].as_str().is_some_and(|i| i != t)) {
                    return Ok(());
                }
                self.turn = None;
                if self.usage != ca_llm::Usage::default() {
                    self.pending.push_back(Got::Usage(std::mem::take(&mut self.usage)));
                }
                match turn["status"].as_str().unwrap_or_default() {
                    "completed" => self.pending.push_back(Got::Done("end_turn".into())),
                    "interrupted" => self.pending.push_back(Got::Done("cancelled".into())),
                    _ if self.cancelled => self.pending.push_back(Got::Done("cancelled".into())),
                    s => {
                        let words = turn["error"]["message"].as_str().unwrap_or(s);
                        let w = words.to_ascii_lowercase();
                        if w.contains("login") || w.contains("401") || w.contains("unauthorized") {
                            return Err(AppError::SignIn(KIND));
                        }
                        return Err(AppError::Refused(format!("Codex CLI ended the turn: {words}")));
                    }
                }
            }
            // Others (a thread's name, a plan's steps, a newer app's): passed over.
            _ => {}
        }
        Ok(())
    }

    fn request(&mut self, id: Value, method: &str, p: &Value) -> Result<(), AppError> {
        match method {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                if let Some(root) = p["grantRoot"].as_str() {
                    self.pending.push_back(Got::Notice(format!(
                        "Codex CLI asked for write access to {root} for the rest of its session: declined"
                    )));
                    return self.peer.respond(&id, json!({"decision": "decline"}));
                }
                let item = p["itemId"].as_str().unwrap_or_default();
                let command = method.contains("commandExecution");
                // The command it asks to run, where it says one, is what is judged: the item seen begun only when the
                // approval says the same.
                let asked = || {
                    let mut i = json!({"type": "commandExecution", "id": item, "command": p["command"]});
                    if p["cwd"].is_string() {
                        i["cwd"] = p["cwd"].clone();
                    }
                    tool_of(&i).expect("a command")
                };
                let mut tool = match self.calls.get(item) {
                    Some(t)
                        if command
                            && ((!p["command"].is_null() && p["command"] != t.arguments["command"])
                                || (p["cwd"].is_string() && p["cwd"] != t.arguments["cwd"])) =>
                    {
                        asked()
                    }
                    Some(t) => t.clone(),
                    None if command => asked(),
                    // A change not seen begun: not judged by what it is, so it asks.
                    None => Tool {
                        id: item.to_string(),
                        name: "edit_file".into(),
                        kind: ca_tools::Kind::Edit,
                        subject: p["reason"].as_str().unwrap_or("a change Codex CLI did not show").to_string(),
                        arguments: p.clone(),
                        structured: false,
                        paths: vec![],
                    },
                };
                let keys = if command { COMMAND_KEYS } else { CHANGE_KEYS };
                if p.as_object().is_some_and(|o| o.keys().any(|k| !keys.contains(&k.as_str()))) {
                    tool.structured = false;
                }
                let ask = self.next_ask;
                self.next_ask += 1;
                self.asks.insert(ask, id);
                self.pending.push_back(Got::Ask { ask, tool });
                Ok(())
            }
            other => {
                self.pending.push_back(Got::Notice(format!(
                    "Codex CLI asked for {other}, which this client does not offer: refused"
                )));
                self.peer.respond_error(&id, -32601, "not offered by this client")
            }
        }
    }
}

/// Where the app says what its thread runs with, and it is looser than `mode` asked (another approval policy, a
/// sandbox that writes where the mode reads only, full access) or said in a way not known: refused, never run. Not
/// said at all (the documented answer need not say it), each turn's own approval policy and sandbox still bound it.
fn looser(v: &Value, mode: Mode) -> Result<(), AppError> {
    let refuse = |what: String| {
        Err(AppError::Refused(format!("Codex CLI runs its thread looser than asked ({what}): it is not used")))
    };
    match &v["approvalPolicy"] {
        Value::Null => {}
        Value::String(p) if p == APPROVAL => {}
        p => return refuse(format!("approval {p}")),
    }
    let sandbox = &v["sandbox"];
    if sandbox.is_null() {
        return Ok(());
    }
    let Some(said) = sandbox["type"].as_str().or_else(|| sandbox.as_str()) else {
        return refuse(format!("sandbox {sandbox}"));
    };
    let writes = matches!(mode, Mode::AutoEdit | Mode::Yolo);
    match said.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
        "readonly" => Ok(()),
        "workspacewrite" if writes => Ok(()),
        _ => refuse(format!("sandbox {said}")),
    }
}

/// The paths and kinds of a file change.
fn changes(item: &Value) -> Vec<(String, String)> {
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["path"].as_str()?.to_string(), c["kind"].as_str().unwrap_or("change").to_string())))
        .collect()
}

/// An item of the app's that is a tool, named and judged by what it does.
fn tool_of(item: &Value) -> Option<Tool> {
    let id = item["id"].as_str().unwrap_or_default().to_string();
    Some(match item["type"].as_str()? {
        "commandExecution" => {
            let command = match &item["command"] {
                Value::String(c) => Some(c.clone()),
                Value::Array(a) => super::argv_line(a),
                _ => None,
            };
            let mut arguments = json!({"command": item["command"]});
            let mut paths = vec![];
            if let Some(cwd) = item["cwd"].as_str() {
                arguments["cwd"] = json!(cwd);
                paths.push(cwd.to_string());
            }
            Tool {
                id,
                name: "run_shell".into(),
                kind: ca_tools::Kind::Shell,
                structured: command.is_some(),
                subject: command.unwrap_or_else(|| "a command Codex CLI did not show".into()),
                arguments,
                paths,
            }
        }
        "fileChange" => {
            let changed = changes(item);
            let paths: Vec<String> = changed.iter().map(|(p, _)| p.clone()).collect();
            Tool {
                id,
                name: "edit_file".into(),
                kind: ca_tools::Kind::Edit,
                // One updated file is judged by its path; more, a move, an add or a delete ask.
                structured: changed.len() == 1 && changed[0].1 == "update",
                subject: if paths.len() == 1 { paths[0].clone() } else { paths.join(", ") },
                arguments: json!({"changes": item["changes"]}),
                paths,
            }
        }
        "mcpToolCall" => {
            let (server, tool) = (item["server"].as_str().unwrap_or("?"), item["tool"].as_str().unwrap_or("?"));
            Tool {
                id,
                name: format!("{}.mcp.{server}.{tool}", KIND.name()),
                kind: ca_tools::Kind::Shell,
                subject: format!("{server}.{tool}"),
                arguments: item["arguments"].clone(),
                structured: false,
                paths: vec![],
            }
        }
        _ => return None,
    })
}

#[async_trait::async_trait]
impl Source for Codex {
    async fn begin(&mut self, text: &str, settings: &TurnSettings) -> Result<(), AppError> {
        self.calls.clear();
        self.asks.clear();
        self.usage = ca_llm::Usage::default();
        self.cancelled = false;
        let thread = self.thread(settings).await?;
        let (_, sandbox) = self.sandbox(settings.mode);
        let mut params = json!({
            "threadId": thread,
            "input": [{"type": "text", "text": text}],
            "cwd": self.cwd,
            "approvalPolicy": APPROVAL,
            "sandboxPolicy": sandbox,
        });
        if let Some(m) = &settings.model {
            params["model"] = json!(m);
        }
        if let ca_llm::Thinking::Level(l) = &settings.thinking {
            params["effort"] = json!(l);
        }
        let v = self.peer.call("turn/start", params, WAIT).await?;
        self.turn = v["turn"]["id"].as_str().map(str::to_string);
        Ok(())
    }

    async fn next(&mut self) -> Result<Got, AppError> {
        loop {
            if let Some(g) = self.pending.pop_front() {
                return Ok(g);
            }
            match self.peer.next().await {
                Some(Incoming::Notice { method, params }) => self.notice(&method, &params)?,
                Some(Incoming::Request { id, method, params }) => self.request(id, &method, &params)?,
                Some(_) => {}
                None => return Err(self.peer.gone_error_heard().await),
            }
        }
    }

    async fn answer(&mut self, ask: u64, allowed: bool) -> Result<(), AppError> {
        let Some(id) = self.asks.remove(&ask) else { return Ok(()) };
        self.peer.respond(&id, json!({"decision": if allowed { "accept" } else { "decline" }}))
    }

    async fn cancel(&mut self) {
        self.cancelled = true;
        let asks: Vec<u64> = self.asks.keys().copied().collect();
        for a in asks {
            let _ = self.answer(a, false).await;
        }
        if let (Some(thread), Some(turn)) = (self.thread.clone(), self.turn.clone()) {
            let _ = self.peer.request("turn/interrupt", json!({"threadId": thread, "turnId": turn}));
        }
    }

    fn gone(&self) -> bool {
        self.peer.gone()
    }
}

#[cfg(test)]
mod tests;
