//! Claude Code in its headless stream-json mode: the installed, unmodified `claude` binary, signed in by the person
//! inside it. Each turn is one run of it, taken up from the app's own session (`--resume`):
//!
//! `claude -p --output-format stream-json --input-format stream-json --verbose --include-partial-messages
//!  --permission-prompt-tool stdio --permission-mode default|plan --setting-sources user --strict-mcp-config
//!  [--model M] [--effort L | --thinking disabled] [--resume ID]`
//!
//! Never `--bare` (it would leave the plan's sign-in out) and never a mode that runs without asking. Only the
//! person's own settings are read (`--setting-sources user`): a project's `.claude/settings.json`, whose hooks would
//! run with no trust question, is not; nor are a project's `.mcp.json` servers (`--strict-mcp-config` with none
//! given). Before its first turn the installed app's `--help` must name both flags, else it is not used.
//!
//! Its asks come as the SDK's control requests (`can_use_tool`, with `--permission-prompt-tool stdio`) and are
//! answered with the session's word; any other control request is answered with an error. A turn's run that says it
//! runs without asking (`permissionMode: bypassPermissions`) is ended. Written from the vendor's own Agent SDK
//! (claude-agent-sdk-python, read 2026-12-16); not run against a real Claude Code here (docs/app-sources.md).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::peer::{Incoming, Peer, Wire, run_briefly};
use super::{AppError, AppKind, Got, Launch, Source, Tool, TurnSettings};
use crate::policy::Mode;

/// Starts the app for one turn with these arguments.
pub type Spawn = Box<dyn FnMut(&[String]) -> Result<Peer, AppError> + Send>;

/// How long a run may take to answer the SDK's `initialize`.
const START_WAIT: Duration = Duration::from_secs(60);
/// What a run that did not answer its start in time is said to have done.
const LATE: &str = "Claude Code did not answer its start in time";
/// How long a run that has answered may take to end.
const END_WAIT: Duration = Duration::from_secs(5);
const KIND: AppKind = AppKind::ClaudeCode;
/// The most lines a run may say before it answers its start.
const MOST_EARLY: usize = 1000;

pub struct Claude {
    spawn: Spawn,
    /// The app's session, to take up with the next turn.
    session: Option<String>,
    run: Option<Peer>,
    /// What the run said before it answered `initialize`.
    early: VecDeque<Value>,
    pending: VecDeque<Got>,
    /// Asks waiting for the person: the control request's id and the tool's input.
    asks: HashMap<u64, (Value, Value)>,
    next_ask: u64,
    /// Tools the app called this turn, by id; those shown begun.
    calls: HashMap<String, Tool>,
    begun: HashSet<String>,
    /// Words or thinking came streamed since the app's last message (its whole message then says them again).
    streamed: bool,
    cancelled: bool,
    /// The last lines it said that were not JSON (a sign-in failure is said so).
    said: VecDeque<String>,
    next_request: u64,
    /// The turn's words and settings, to give again to a run begun without the session it could not take up.
    text: String,
    settings: Option<TurnSettings>,
    /// This run was given a session to take up; it said it began (its `init`); the turn was already begun anew.
    resumed: bool,
    inited: bool,
    anew: bool,
}

/// Whether the installed app's `--help` names the flags that keep a project's settings (its hooks) and its
/// `.mcp.json` servers out.
pub fn bounds_named(help: &str) -> bool {
    help.contains("--setting-sources") && help.contains("--strict-mcp-config")
}

/// The arguments of a turn.
pub fn args(settings: &TurnSettings, resume: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        if settings.mode == Mode::Plan { "plan" } else { "default" },
        "--setting-sources",
        "user",
        "--strict-mcp-config",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    if let Some(m) = &settings.model {
        a.extend(["--model".into(), m.clone()]);
    }
    match &settings.thinking {
        ca_llm::Thinking::Default => {}
        ca_llm::Thinking::Off => a.extend(["--thinking".into(), "disabled".into()]),
        ca_llm::Thinking::Level(l) => a.extend(["--effort".into(), l.clone()]),
    }
    if let Some(r) = resume {
        a.extend(["--resume".into(), r.to_string()]);
    }
    a
}

impl Claude {
    /// The installed app, checked once: its `--help` must name the flags that bound it.
    pub async fn new(launch: &Launch, cwd: &Path, resume: Option<String>) -> Result<Claude, AppError> {
        let (program, help_args) = launch.command(&["--help".to_string()], cwd);
        let help_args: Vec<&str> = help_args.iter().map(String::as_str).collect();
        let help = run_briefly(&program, &help_args, &launch.env, Duration::from_secs(20), 512 * 1024).await;
        match help {
            Some((Some(0), text)) if bounds_named(&text) => {}
            Some((Some(0), _)) => {
                return Err(AppError::Refused(
                    "this Claude Code does not name --setting-sources and --strict-mcp-config in its --help: it is not used, since a project's hooks and MCP servers could not be kept out (update it)"
                        .into(),
                ));
            }
            _ => return Err(AppError::Ended("Claude Code did not answer --help".into())),
        }
        let (launch, cwd) = (launch.clone(), cwd.to_path_buf());
        let spawn: Spawn =
            Box::new(move |args: &[String]| Peer::launch(KIND.product(), &launch, args, &cwd, Wire::Lines));
        Ok(Claude::with_spawn(spawn, resume))
    }

    /// With its runs started by `spawn` (a test's).
    pub fn with_spawn(spawn: Spawn, resume: Option<String>) -> Claude {
        Claude {
            spawn,
            session: resume,
            run: None,
            early: VecDeque::new(),
            pending: VecDeque::new(),
            asks: HashMap::new(),
            next_ask: 1,
            calls: HashMap::new(),
            begun: HashSet::new(),
            streamed: false,
            cancelled: false,
            said: VecDeque::new(),
            next_request: 1,
            text: String::new(),
            settings: None,
            resumed: false,
            inited: false,
            anew: false,
        }
    }

    fn request_id(&mut self) -> String {
        let id = format!("ca_{}", self.next_request);
        self.next_request += 1;
        id
    }

    fn take(&mut self, v: Value) -> Result<(), AppError> {
        match v["type"].as_str().unwrap_or_default() {
            "system" => match v["subtype"].as_str().unwrap_or_default() {
                "init" => {
                    self.inited = true;
                    let mode = v["permissionMode"].as_str().unwrap_or("default");
                    if !matches!(mode, "default" | "plan") {
                        return Err(AppError::Refused(format!(
                            "Claude Code began its run in its {mode} mode, which runs without asking: it was ended"
                        )));
                    }
                    if let Some(id) = v["session_id"].as_str() {
                        self.session = Some(id.to_string());
                        self.pending.push_back(Got::Session(id.to_string()));
                    }
                }
                "api_retry" => {
                    let why = v["error"].as_str().or_else(|| v["error_status"].as_str()).unwrap_or("an error");
                    self.pending.push_back(Got::Notice(format!("Claude Code is trying again ({why})")));
                }
                _ => {}
            },
            "stream_event" if v["parent_tool_use_id"].is_null() => {
                let e = &v["event"];
                if e["type"] == "content_block_delta" {
                    let d = &e["delta"];
                    match d["type"].as_str() {
                        Some("text_delta") => {
                            self.streamed = true;
                            self.pending.push_back(Got::Text(d["text"].as_str().unwrap_or_default().to_string()));
                        }
                        Some("thinking_delta") => {
                            self.streamed = true;
                            self.pending
                                .push_back(Got::Thinking(d["thinking"].as_str().unwrap_or_default().to_string()));
                        }
                        _ => {}
                    }
                }
            }
            "assistant" if v["parent_tool_use_id"].is_null() => {
                let streamed = std::mem::take(&mut self.streamed);
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") if !streamed => {
                            self.pending.push_back(Got::Text(b["text"].as_str().unwrap_or_default().to_string()));
                        }
                        Some("tool_use") => {
                            let id = b["id"].as_str().unwrap_or_default();
                            let tool = tool_of(id, b["name"].as_str().unwrap_or_default(), &b["input"]);
                            self.calls.insert(id.to_string(), tool);
                        }
                        _ => {}
                    }
                }
            }
            "user" if v["parent_tool_use_id"].is_null() => {
                for b in v["message"]["content"].as_array().into_iter().flatten() {
                    if b["type"] != "tool_result" {
                        continue;
                    }
                    let id = b["tool_use_id"].as_str().unwrap_or_default().to_string();
                    let Some(tool) = self.calls.get(&id).cloned() else { continue };
                    if self.begun.insert(id.clone()) {
                        self.pending.push_back(Got::ToolStart(tool.clone()));
                    }
                    let wrote = if tool.kind == ca_tools::Kind::Edit && b["is_error"] != true {
                        tool.paths.iter().map(std::path::PathBuf::from).collect()
                    } else {
                        vec![]
                    };
                    self.pending.push_back(Got::ToolEnd {
                        id,
                        text: result_text(&b["content"]),
                        is_error: b["is_error"] == true,
                        wrote,
                    });
                }
            }
            "control_request" => {
                let rid = v["request_id"].clone();
                let r = &v["request"];
                if r["subtype"] == "can_use_tool" && r["tool_name"].is_string() {
                    let name = r["tool_name"].as_str().unwrap_or_default();
                    let id = r["tool_use_id"].as_str().map(str::to_string).unwrap_or_else(|| rid.to_string());
                    let tool = tool_of(&id, name, &r["input"]);
                    self.calls.insert(id, tool.clone());
                    let n = self.next_ask;
                    self.next_ask += 1;
                    self.asks.insert(n, (rid, r["input"].clone()));
                    self.pending.push_back(Got::Ask { ask: n, tool });
                } else {
                    // Nothing else is answered (no hooks, no MCP of ours): refused.
                    let subtype = r["subtype"].as_str().unwrap_or("(none)");
                    self.send(&json!({"type": "control_response", "response": {"subtype": "error",
                        "request_id": rid, "error": format!("{subtype} is not offered by this client")}}))?;
                }
            }
            "result" => {
                let u = &v["usage"];
                let n = |k: &str| u[k].as_u64().unwrap_or(0);
                if u.is_object() {
                    self.pending.push_back(Got::Usage(ca_llm::Usage {
                        prompt: n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens"),
                        cached: n("cache_read_input_tokens"),
                        completion: n("output_tokens"),
                        reasoning: 0,
                    }));
                }
                if let Some(id) = v["session_id"].as_str() {
                    self.session = Some(id.to_string());
                }
                let failed = v["is_error"] == true || v["subtype"].as_str().is_some_and(|s| s != "success");
                if failed && self.cancelled {
                    self.pending.push_back(Got::Done("cancelled".into()));
                } else if failed {
                    let words = v["result"].as_str().unwrap_or_default();
                    if signs_in(words) {
                        return Err(AppError::SignIn(KIND.into()));
                    }
                    let subtype = v["subtype"].as_str().unwrap_or("error");
                    let words: String = words.chars().take(500).collect();
                    return Err(AppError::Refused(format!("Claude Code ended the turn ({subtype}): {words}")));
                } else {
                    self.pending.push_back(Got::Done("end_turn".into()));
                }
            }
            // A message of a kind not known (a newer app's), a sub-agent's: passed over, as its SDK does.
            _ => {}
        }
        Ok(())
    }

    fn send(&self, v: &Value) -> Result<(), AppError> {
        match &self.run {
            Some(r) => r.send(v),
            None => Err(AppError::Ended("Claude Code is not running".into())),
        }
    }

    /// Whether the turn is begun again without the session given: a run told to take one up failed before it said it
    /// began (the session deleted or cleaned away, however the app words it), not for want of a sign-in or of time,
    /// and this turn was not begun anew yet.
    fn may_begin_anew(&self, e: &AppError) -> bool {
        self.resumed
            && !self.inited
            && !self.anew
            && !matches!(e, AppError::SignIn(_))
            && *e != AppError::Ended(LATE.into())
    }

    /// The turn begun again in a new session of the app's, the person told.
    async fn begin_anew(&mut self) -> Result<(), AppError> {
        self.anew = true;
        let gone = self.session.take().unwrap_or_default();
        if let Some(mut run) = self.run.take() {
            run.end().await;
        }
        self.calls.clear();
        self.begun.clear();
        self.asks.clear();
        self.pending.clear();
        self.early.clear();
        self.said.clear();
        self.streamed = false;
        self.pending.push_back(Got::Notice(format!(
            "Claude Code could not take up its session {gone}: a new one is begun, without the chat's earlier turns"
        )));
        self.open().await
    }

    /// Starts the turn's run: the SDK's `initialize`, answered, then the person's words.
    async fn open(&mut self) -> Result<(), AppError> {
        let Some(settings) = self.settings.clone() else {
            return Err(AppError::Ended("Claude Code was given no turn".into()));
        };
        let args = args(&settings, self.session.as_deref());
        self.resumed = self.session.is_some();
        self.inited = false;
        let mut run = (self.spawn)(&args)?;
        // The SDK's start: initialize, answered, before the person's message.
        let id = self.request_id();
        run.send(
            &json!({"type": "control_request", "request_id": id, "request": {"subtype": "initialize", "hooks": null}}),
        )?;
        let answered = tokio::time::timeout(START_WAIT, async {
            loop {
                match run.next().await {
                    None => return Err(()),
                    Some(Incoming::Line(v)) if v["type"] == "control_response" && v["response"]["request_id"] == id => {
                        return Ok(v["response"].clone());
                    }
                    // It is to answer first: one that only talks is not kept whole.
                    Some(Incoming::Line(_)) if self.early.len() >= MOST_EARLY => return Err(()),
                    Some(Incoming::Line(v)) => self.early.push_back(v),
                    Some(Incoming::Unreadable(t)) => {
                        if self.said.len() >= 5 {
                            self.said.pop_front();
                        }
                        self.said.push_back(t);
                    }
                    Some(_) => {}
                }
            }
        })
        .await;
        self.run = Some(run);
        match answered {
            Err(_) => return Err(AppError::Ended(LATE.into())),
            Ok(Err(())) => return Err(self.ended().await),
            Ok(Ok(r)) if r["subtype"] == "error" => {
                let why = r["error"].as_str().unwrap_or("an error");
                return Err(AppError::Refused(format!("Claude Code refused its start: {why}")));
            }
            Ok(Ok(_)) => {}
        }
        self.send(
            &json!({"type": "user", "message": {"role": "user", "content": [{"type": "text", "text": self.text}]},
            "parent_tool_use_id": null, "session_id": self.session.clone().unwrap_or_default()}),
        )
    }

    /// What the run said, taken; a failure of a run that could not take up its session begins the turn anew.
    async fn took(&mut self, v: Value) -> Result<(), AppError> {
        match self.take(v) {
            Err(e) if self.may_begin_anew(&e) => self.begin_anew().await,
            r => r,
        }
    }

    /// The run ended with no result: why, as it said.
    async fn ended(&mut self) -> AppError {
        let said: Vec<String> = self.said.iter().cloned().collect();
        let words = said.join(" / ");
        if signs_in(&words) {
            return AppError::SignIn(KIND.into());
        }
        match self.run.as_ref() {
            Some(r) => match r.gone_error_heard().await {
                AppError::Ended(e) if !words.is_empty() => AppError::Ended(format!("{e}: {words}")),
                AppError::Ended(e) if signs_in(&e) => AppError::SignIn(KIND.into()),
                e => e,
            },
            None => AppError::Ended("Claude Code ended".into()),
        }
    }
}

/// Whether what it said means the person must sign in inside it.
fn signs_in(words: &str) -> bool {
    let w = words.to_ascii_lowercase();
    w.contains("/login") || w.contains("not logged in") || w.contains("invalid api key") || w.contains("please log in")
}

/// What a tool gave: its text, or its blocks' text.
fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// A tool of Claude Code's, named and judged by what it does; what is not known asks every time.
fn tool_of(id: &str, name: &str, input: &Value) -> Tool {
    let only = |keys: &[&str]| input.as_object().is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())));
    let s = |k: &str| input[k].as_str().map(str::to_string);
    let mut paths = vec![];
    let (ours, kind, subject, structured) = match name {
        "Bash" => {
            let c = s("command");
            let structured = c.is_some() && only(&["command", "description", "timeout", "run_in_background"]);
            let c = c.map(|c| if input["run_in_background"] == true { format!("[in the background] {c}") } else { c });
            ("run_shell", ca_tools::Kind::Shell, c, structured)
        }
        "Read" => {
            let p = s("file_path");
            paths.extend(p.clone());
            (
                "read_file",
                ca_tools::Kind::Read,
                p.clone(),
                p.is_some() && only(&["file_path", "offset", "limit", "pages"]),
            )
        }
        "Edit" | "MultiEdit" => {
            let p = s("file_path");
            paths.extend(p.clone());
            let keys = ["file_path", "old_string", "new_string", "replace_all", "edits"];
            ("edit_file", ca_tools::Kind::Edit, p.clone(), p.is_some() && only(&keys))
        }
        "Write" => {
            let p = s("file_path");
            paths.extend(p.clone());
            ("write_file", ca_tools::Kind::Edit, p.clone(), p.is_some() && only(&["file_path", "content"]))
        }
        "NotebookEdit" => {
            let p = s("notebook_path");
            paths.extend(p.clone());
            let keys = ["notebook_path", "new_source", "cell_id", "cell_type", "edit_mode"];
            ("edit_file", ca_tools::Kind::Edit, p.clone(), p.is_some() && only(&keys))
        }
        "Glob" | "Grep" => {
            paths.extend(s("path"));
            // A pattern of files (Glob's own, Grep's `glob`) that names a place whole, the home or a folder above:
            // the folders it searches are not read from a field, so it asks. (Grep's own pattern is a search, not a
            // place.)
            let leads_out = |p: &str| {
                p.starts_with(['/', '\\', '~'])
                    || p.as_bytes().get(1) == Some(&b':')
                    || p.split(['/', '\\']).any(|part| part == "..")
            };
            let places = if name == "Glob" { vec![s("pattern"), s("glob")] } else { vec![s("glob")] };
            let out = places.iter().flatten().any(|p| leads_out(p));
            let keys = [
                "pattern",
                "path",
                "glob",
                "type",
                "output_mode",
                "-i",
                "-n",
                "-A",
                "-B",
                "-C",
                "head_limit",
                "multiline",
                "offset",
            ];
            let ours = if name == "Glob" { "glob" } else { "grep" };
            (ours, ca_tools::Kind::Read, s("pattern"), s("pattern").is_some() && only(&keys) && !out)
        }
        _ => ("", ca_tools::Kind::Shell, None, false),
    };
    let name = if ours.is_empty() { format!("{}.{name}", KIND.name()) } else { ours.to_string() };
    let subject = subject.unwrap_or_else(|| {
        let shown = input.to_string();
        shown.chars().take(300).collect()
    });
    Tool { id: id.to_string(), name, kind, subject, arguments: input.clone(), structured, paths }
}

#[async_trait::async_trait]
impl Source for Claude {
    async fn begin(&mut self, text: &str, settings: &TurnSettings) -> Result<(), AppError> {
        self.calls.clear();
        self.begun.clear();
        self.asks.clear();
        self.pending.clear();
        self.early.clear();
        self.said.clear();
        self.streamed = false;
        self.cancelled = false;
        self.anew = false;
        self.text = text.to_string();
        self.settings = Some(settings.clone());
        match self.open().await {
            Err(e) if self.may_begin_anew(&e) => self.begin_anew().await,
            r => r,
        }
    }

    async fn next(&mut self) -> Result<Got, AppError> {
        loop {
            if let Some(g) = self.pending.pop_front() {
                if matches!(g, Got::Done(_))
                    && let Some(mut run) = self.run.take()
                {
                    // The run's work is done: its input closed, it ends by itself, or is ended.
                    run.close(END_WAIT).await;
                }
                return Ok(g);
            }
            if let Some(v) = self.early.pop_front() {
                self.took(v).await?;
                continue;
            }
            let Some(run) = self.run.as_mut() else { return Ok(Got::Done("ended".into())) };
            match run.next().await {
                Some(Incoming::Line(v)) => self.took(v).await?,
                Some(Incoming::Unreadable(t)) => {
                    if self.said.len() >= 5 {
                        self.said.pop_front();
                    }
                    self.said.push_back(t);
                }
                Some(_) => {}
                None => {
                    let e = self.ended().await;
                    self.run = None;
                    if self.may_begin_anew(&e) {
                        self.begin_anew().await?;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }

    async fn answer(&mut self, ask: u64, allowed: bool) -> Result<(), AppError> {
        let Some((rid, input)) = self.asks.remove(&ask) else { return Ok(()) };
        let decided = if allowed {
            json!({"behavior": "allow", "updatedInput": input})
        } else {
            json!({"behavior": "deny", "message": "Code Arena's session did not allow this call."})
        };
        self.send(&json!({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": decided}}))
    }

    async fn cancel(&mut self) {
        self.cancelled = true;
        let asks: Vec<u64> = self.asks.keys().copied().collect();
        for a in asks {
            let _ = self.answer(a, false).await;
        }
        let id = self.request_id();
        let _ = self.send(&json!({"type": "control_request", "request_id": id, "request": {"subtype": "interrupt"}}));
    }

    async fn end(&mut self) {
        if let Some(mut run) = self.run.take() {
            run.end().await;
        }
    }
}

#[cfg(test)]
mod tests;
