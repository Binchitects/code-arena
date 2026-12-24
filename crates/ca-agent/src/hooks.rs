//! Hooks: commands the person (or a project they trusted) runs at the agent's moments, in the common format: `{"hooks": {"PreToolUse": [{"matcher": "run_shell|edit_file", "hooks": [{"type": "command", "command": "...",
//! "timeout": 60}]}]}}`. Each gets the moment as JSON on stdin; it answers by its exit code (0: go on, its stdout added
//! as context where the moment takes some; 2: blocked whatever it printed, its stderr the reason) or with JSON on
//! stdout (`decision`, `reason`, `continue`, `stopReason`, `hookSpecificOutput` with `permissionDecision`,
//! `updatedInput`, `additionalContext`). Of several hooks' `permissionDecision`s the most restrictive holds (deny, then
//! ask, then allow). With `args` (an array of strings) `command` is the program, run with them and no shell.
//!
//! A hook that fails to answer (past its time limit, killed, not started, or printing more than is read) blocks what
//! it guards (a call, a prompt, a commit; [`GUARDS`]) unless it says `"onFailure": "continue"`; elsewhere it is said
//! and nothing waits on it. `"onFailure": "block"` (or `"failClosed": true`) makes any failure block, an exit code
//! other than 0 and 2 too. What a hook says reaches the model [`MODEL_CHARS`] characters at most, each (PostToolUse's
//! with the result's budget, the rest by a handle).
//!
//! For hooks written for other agents, a call's file is also sent as an absolute `file_path` (a rewrite of it is
//! taken back as `path`), a stop's last words as `last_assistant_message`, and a matcher may list names with commas
//! (`Edit,Write`). A handler of another type (`http`, `mcp_tool`, …) does not run: it is said, and with
//! `onFailure: "block"` what it guards is blocked. Its `if` and `async` are said as not read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// What of a hook's words reaches the model at most, in characters, each (a reason, a context): past it, their start
/// and their end.
pub const MODEL_CHARS: usize = 10_000;

/// The moments hooks run at.
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Notification",
    "Stop",
    "SubagentStop",
    "PreCompact",
    "PreCommit",
];

/// The moments a hook guards: one that fails to answer there blocks, unless it says it is advisory.
pub const GUARDS: &[&str] = &["PreToolUse", "UserPromptSubmit", "PreCommit"];

/// What is read of a hook's stdout and of its stderr at most, in bytes: the rest is read and dropped.
const READ_BYTES: usize = 1 << 20;

/// The names other agents commonly give Code Arena's tools, so a hook written for one matches here too.
fn common_name(tool: &str) -> Option<&'static str> {
    Some(match tool {
        // What guards commands guards one that is run to be measured, debugged or repeated too.
        "run_shell" | ca_tools::profile::NAME | crate::debugger::NAME | ca_tools::flaky::NAME => "Bash",
        "read_file" => "Read",
        "write_file" => "Write",
        "edit_file" | ca_tools::notebook::NAME => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "list_dir" => "LS",
        "plan" => "TodoWrite",
        "task" => "Task",
        _ => return None,
    })
}

/// Where a tool that runs a command holds it, when that is not `command`, the field a hook that guards commands reads.
fn command_in(tool: &str) -> Option<&'static str> {
    match tool {
        crate::debugger::NAME => Some("test_command"),
        ca_tools::flaky::NAME => Some("test"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct Hook {
    pub event: String,
    matcher: Option<regex::Regex>,
    /// As every listing shows it: the command line, or the program and each argument quoted.
    pub command: String,
    /// What runs: the shell's line, or with `args` the program.
    program: String,
    args: Option<Vec<String>>,
    pub timeout: Duration,
    /// Where it was declared: said when it blocks.
    pub from: String,
    /// `onFailure`: whether its failing blocks (`Some(true)`), never does (`Some(false)`), or does where it guards.
    on_failure: Option<bool>,
    /// A handler of a kind that does not run here (`http`, `mcp_tool`, `prompt`, `agent`), kept only because it says
    /// `onFailure: "block"` where it guards: what it matches is blocked.
    unrunnable: Option<String>,
}

impl Hook {
    fn matches(&self, subject: &str) -> bool {
        match &self.matcher {
            None => true,
            Some(re) => re.is_match(subject) || common_name(subject).is_some_and(|c| re.is_match(c)),
        }
    }
}

/// What the hooks said of a moment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    /// Blocked, and why: the call is not run, the prompt not sent, the stop not taken.
    pub block: Option<String>,
    /// `PreToolUse`: "allow" (no question), "deny", or "ask" (the person is asked whatever the mode).
    pub permission: Option<String>,
    /// `PreToolUse`: the call's arguments as the hook rewrote them.
    pub updated_input: Option<Value>,
    /// What the model is told (`SessionStart`, `UserPromptSubmit`, `PostToolUse`).
    pub context: Vec<String>,
    /// The session stops here (`continue: false`), with what to say.
    pub stop: Option<String>,
    /// For the person: a hook that failed (an exit code other than 0 and 2, or its time limit).
    pub notes: Vec<String>,
}

/// A folder's hooks: the person's always; a project's once trusted.
#[derive(Debug, Clone, Default)]
pub struct Hooks {
    pub list: Vec<Hook>,
    pub cwd: PathBuf,
    pub session: String,
    /// Variables that also hold the project's folder, for hooks written for other agents (`NAME_PROJECT_DIR`).
    pub project_vars: Vec<String>,
}

impl Hooks {
    /// A file a hook that guards names, there in the hooks' folder and not in `copy` of it, where the hooks are to run:
    /// a guard whose script is missing fails, and most failures let the call pass.
    pub(crate) fn guard_missing_in(&self, copy: &Path) -> Option<String> {
        let ends = |c: char| c.is_whitespace() || "'\"`;&|()<>=,".contains(c);
        let named = |h: &Hook, text: &str| {
            text.split(ends).find_map(|word| {
                let vars = self.project_vars.iter().map(String::as_str).chain(["CODE_ARENA_PROJECT_DIR"]);
                let folder = vars
                    .flat_map(|v| [format!("${{{v}}}"), format!("${v}"), format!("%{v}%")])
                    .find_map(|v| word.strip_prefix(v.as_str()));
                let rel = folder.unwrap_or(word).trim_start_matches("./");
                let rel = if folder.is_some() { rel.trim_start_matches(['/', '\\']) } else { rel };
                let gone = !rel.is_empty()
                    && Path::new(rel).is_relative()
                    && h.unrunnable.is_none()
                    && self.cwd.join(rel).is_file()
                    && !copy.join(rel).exists();
                gone.then(|| rel.to_string())
            })
        };
        self.list
            .iter()
            .filter(|h| GUARDS.contains(&h.event.as_str()))
            .find_map(|h| std::iter::once(&h.program).chain(h.args.iter().flatten()).find_map(|t| named(h, t)))
    }
}

/// The hooks a settings object declares (`{"hooks": {...}}` or the hooks map itself), with where they came from; what
/// does not read as a hook is said.
pub fn parse(v: &Value, from: &str) -> (Vec<Hook>, Vec<String>) {
    let map = v.get("hooks").unwrap_or(v);
    let mut out = Vec::new();
    let mut problems = Vec::new();
    let Some(obj) = map.as_object() else { return (out, problems) };
    for (event, groups) in obj {
        if !EVENTS.contains(&event.as_str()) {
            problems.push(format!("{from}: no moment is called {event} (they are {})", EVENTS.join(", ")));
            continue;
        }
        for g in groups.as_array().into_iter().flatten() {
            let matcher = match g.get("matcher").and_then(Value::as_str).filter(|m| !m.is_empty() && *m != "*") {
                Some(m) => match regex::Regex::new(&format!("^(?:{})$", listed(m))) {
                    Ok(re) => Some(re),
                    Err(e) => {
                        problems.push(format!("{from}: the matcher {m} does not read: {e}"));
                        continue;
                    }
                },
                None => None,
            };
            for h in g.get("hooks").and_then(Value::as_array).into_iter().flatten() {
                let on_failure = match (h.get("onFailure").and_then(Value::as_str), h.get("failClosed")) {
                    (Some("block"), _) => Some(true),
                    (Some("continue"), _) => Some(false),
                    (Some(other), _) => {
                        problems.push(format!(
                            "{from}: a {event} hook's onFailure is \"block\" or \"continue\", not {other:?}: it blocks where it guards"
                        ));
                        None
                    }
                    (None, Some(Value::Bool(b))) => Some(*b),
                    (None, _) => None,
                };
                // Another agent's kind of handler: said, and kept only to block what it guards when it says so.
                if let Some(kind) = h.get("type").and_then(Value::as_str).filter(|t| *t != "command") {
                    let blocks = on_failure == Some(true) && GUARDS.contains(&event.as_str());
                    problems.push(format!(
                        "{from}: a {event} hook of type {kind} does not run here (only command hooks do){}",
                        if blocks { ": it says onFailure \"block\", so what it matches is blocked" } else { "" }
                    ));
                    if blocks {
                        out.push(Hook {
                            event: event.clone(),
                            matcher: matcher.clone(),
                            command: format!("({kind} hook)"),
                            program: String::new(),
                            args: None,
                            timeout: Duration::from_secs(1),
                            from: from.to_string(),
                            on_failure,
                            unrunnable: Some(kind.to_string()),
                        });
                    }
                    continue;
                }
                let Some(command) = h.get("command").and_then(Value::as_str).filter(|c| !c.trim().is_empty()) else {
                    problems.push(format!("{from}: a {event} hook has no command"));
                    continue;
                };
                // What would narrow it or leave it unwaited for is not read: it runs for all it matches, and is
                // waited for.
                if h.get("if").is_some_and(|v| !v.is_null()) {
                    problems.push(format!(
                        "{from}: a {event} hook's `if` is not read here: it runs for every call its matcher takes"
                    ));
                }
                if h.get("async").is_some_and(|v| v.as_bool() != Some(false) && !v.is_null()) {
                    problems.push(format!("{from}: a {event} hook's `async` is not read here: it is waited for"));
                }
                // No args, null or none in the list: the command is the shell's line.
                let none = |a: &&Value| a.is_null() || a.as_array().is_some_and(Vec::is_empty);
                let args = match h.get("args").filter(|a| !none(a)) {
                    None => None,
                    Some(a) => {
                        let strings = a
                            .as_array()
                            .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_string)).collect::<Option<Vec<_>>>());
                        if strings.is_none() {
                            problems.push(format!("{from}: a {event} hook's args are not an array of strings"));
                            continue;
                        }
                        strings
                    }
                };
                out.push(Hook {
                    event: event.clone(),
                    matcher: matcher.clone(),
                    command: shown(command, args.as_deref()),
                    program: command.to_string(),
                    args,
                    timeout: Duration::from_secs(h.get("timeout").and_then(Value::as_u64).unwrap_or(60).clamp(1, 600)),
                    from: from.to_string(),
                    on_failure,
                    unrunnable: None,
                });
            }
        }
    }
    (out, problems)
}

/// A matcher as a pattern: a list of tool names split by commas (as Claude Code writes `Edit,Write`) is read as
/// those names; anything else as the pattern it is.
fn listed(m: &str) -> String {
    if m.contains(',') && m.chars().all(|c| c.is_alphanumeric() || "_-|, ".contains(c)) {
        m.split([',', '|']).map(str::trim).filter(|n| !n.is_empty()).map(regex::escape).collect::<Vec<_>>().join("|")
    } else {
        m.to_string()
    }
}

/// A hook as listings show it: a shell's line as written; with `args`, the program and each of them in quotes, with
/// what would not print escaped, so that nothing that runs is hidden from who reviews it.
fn shown(command: &str, args: Option<&[String]>) -> String {
    match args {
        // What orders or hides text on screen is spelled out.
        None => command
            .chars()
            .map(|c| {
                let hides = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    || (c.is_control() && c != '\n' && c != '\t');
                if hides { c.escape_unicode().to_string() } else { c.to_string() }
            })
            .collect(),
        Some(args) => std::iter::once(command)
            .chain(args.iter().map(String::as_str))
            .map(|a| format!("{a:?}"))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A project's hooks as last trusted (kept in the data folder): run only while what the project declares is that.
pub fn trusted(data: &Path, project: &Path, declared: &Value) -> bool {
    // Trust given before `args` ran (up to 1.6.0 they were neither run nor listed) is asked again.
    if has_args(declared) && !args_file(data, project).exists() {
        return false;
    }
    std::fs::read_to_string(trust_file(data, project))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .as_ref()
        == Some(declared)
}

/// The project's hooks trusted, as they are now.
pub fn trust(data: &Path, project: &Path, declared: &Value) -> std::io::Result<()> {
    let f = trust_file(data, project);
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(f, serde_json::to_string_pretty(declared).unwrap_or_default())?;
    std::fs::write(args_file(data, project), "")
}

fn has_args(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.iter().any(|(k, v)| (k == "args" && !v.is_null()) || has_args(v)),
        Value::Array(a) => a.iter().any(has_args),
        _ => false,
    }
}

/// Beside the trust file: this trust was given with `args` listed.
fn args_file(data: &Path, project: &Path) -> PathBuf {
    trust_file(data, project).with_extension("args")
}

fn trust_file(data: &Path, project: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in project.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    data.join("trusted-hooks").join(format!("{h:016x}.json"))
}

impl Hooks {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn has(&self, event: &str) -> bool {
        self.list.iter().any(|h| h.event == event)
    }

    /// Runs the moment's hooks (those whose matcher takes `subject`: a tool's name), in order, with `payload` (the
    /// common fields added). A block stops the rest.
    pub async fn run(&self, event: &str, subject: &str, payload: Value) -> Said {
        self.run_except(event, subject, payload, None).await
    }

    /// [`run`](Self::run), without the hooks that `already` were run for the same by another name.
    pub async fn run_except(&self, event: &str, subject: &str, payload: Value, already: Option<&str>) -> Said {
        let mut said = Said::default();
        let takes = |h: &&Hook| h.event == event && h.matches(subject) && !already.is_some_and(|a| h.matches(a));
        let hooks: Vec<&Hook> = self.list.iter().filter(takes).collect();
        if hooks.is_empty() {
            return said;
        }
        let own_command = command_in(subject);
        let mut input = payload;
        if let Some(o) = input.as_object_mut() {
            o.insert("hook_event_name".into(), json!(event));
            o.insert("session_id".into(), json!(self.session));
            o.insert("cwd".into(), json!(self.cwd.display().to_string()));
            if let Some(t) = o.get("tool_name").and_then(Value::as_str).and_then(common_name) {
                o.insert("common_tool_name".into(), json!(t));
            }
            // The fields hooks written for other agents read, beside Code Arena's own.
            if let Some(t) = o.get_mut("tool_input").and_then(Value::as_object_mut)
                && !t.contains_key("command")
                && let Some(c) = own_command.and_then(|k| t.get(k)).cloned()
            {
                t.insert("command".into(), c);
            }
            if let Some(t) = o.get_mut("tool_input").and_then(Value::as_object_mut)
                && !t.contains_key("file_path")
                && let Some(path) = t.get("path").and_then(Value::as_str)
            {
                let at = self.cwd.join(path).display().to_string();
                t.insert("file_path".into(), json!(at));
            }
            if !o.contains_key("last_assistant_message")
                && let Some(last) = o.get("last_answer").or_else(|| o.get("report")).cloned()
            {
                o.insert("last_assistant_message".into(), last);
            }
        }
        let sent_file = input.pointer("/tool_input/file_path").cloned();
        let sent_path = input.pointer("/tool_input/path").cloned();
        let sent_command = input.pointer("/tool_input/command").cloned();
        let sent_own = own_command.and_then(|k| input.get("tool_input")?.get(k)).cloned();
        // PostToolUse's words are bounded where they join the result, the rest kept by a handle.
        let fit = |text: &str| if event == "PostToolUse" { text.to_string() } else { fit(text) };
        for h in hooks {
            if let Some(kind) = &h.unrunnable {
                said.notes.push(format!("(A {event} hook of {} is of type {kind}, which does not run here)", h.from));
                said.block = Some(format!(
                    "{}'s {event} hook is of type {kind}, which does not run here, and it says onFailure \"block\"",
                    h.from
                ));
                said.permission = None;
                break;
            }
            let ran = run_one(h, &self.cwd, &input, &self.project_vars).await;
            let (code, out, err) = (ran.code(), ran.out.as_str(), ran.err.as_str());
            // An answer cut short is none: it is a failure.
            let answer: Option<Value> =
                serde_json::from_str(out.trim()).ok().filter(|a: &Value| a.is_object() && !ran.over);
            // A hook that did not end well may still restrict, never allow or rewrite.
            let clean = code == Some(0) && !ran.over;
            let mut reason = None;
            if let Some(a) = &answer {
                if a.get("continue") == Some(&Value::Bool(false)) {
                    said.stop =
                        Some(fit(a.get("stopReason").and_then(Value::as_str).unwrap_or("A hook stopped the session.")));
                }
                reason = a.get("reason").and_then(Value::as_str).map(fit);
                if a.get("decision").and_then(Value::as_str) == Some("block") {
                    said.block =
                        Some(reason.clone().unwrap_or_else(|| format!("{}'s {event} hook blocked it", h.from)));
                }
                let specific = a.get("hookSpecificOutput").unwrap_or(&Value::Null);
                let why = specific.get("permissionDecisionReason").and_then(Value::as_str).map(fit);
                if let Some(p) = specific.get("permissionDecision").and_then(Value::as_str) {
                    if restriction(p) > said.permission.as_deref().map_or(0, restriction) && (clean || p != "allow") {
                        said.permission = Some(p.to_string());
                    }
                    if p == "deny" {
                        said.block = Some(
                            why.clone()
                                .or_else(|| reason.clone())
                                .unwrap_or_else(|| format!("{}'s hook denied it", h.from)),
                        );
                    }
                }
                reason = reason.or(why);
                if let Some(u) = specific.get("updatedInput").filter(|u| clean && u.is_object()) {
                    let mut mine = taken_back(u.clone(), sent_file.as_ref(), sent_path.as_ref());
                    if let (Some(k), Some(o)) = (own_command, mine.as_object_mut())
                        && let Some(c) = o.remove("command")
                    {
                        if Some(&c) != sent_command.as_ref() {
                            o.insert(k.into(), c);
                        } else if !o.contains_key(k) {
                            // Left as it was: what the tool was given, which the command may only stand for.
                            o.insert(k.into(), sent_own.clone().unwrap_or(c));
                        }
                    }
                    said.updated_input = Some(mine);
                    if let Some(o) = input.as_object_mut() {
                        o.insert("tool_input".into(), u.clone());
                    }
                }
                if let Some(c) =
                    specific.get("additionalContext").and_then(Value::as_str).filter(|c| !c.trim().is_empty())
                {
                    said.context.push(fit(c));
                }
            }
            match code {
                Some(0) => {
                    if answer.is_none()
                        && matches!(event, "SessionStart" | "UserPromptSubmit")
                        && !out.trim().is_empty()
                    {
                        said.context.push(fit(out.trim()));
                    }
                }
                // Blocked, whatever was printed.
                Some(2) => {
                    let why = Some(err.trim()).filter(|e| !e.is_empty()).map(fit).or(reason);
                    said.block = Some(why.unwrap_or_else(|| format!("{}'s {event} hook blocked it", h.from)));
                }
                _ => {}
            }
            // A failure: said; blocking where the hook guards and could not answer, or wherever it asks to.
            if let Some((what, hard)) = ran.failure(h) {
                let why = err.trim().lines().last().map(|l| ca_tools::text::cut_middle(l, 300)).unwrap_or_default();
                let why = if why.is_empty() { String::new() } else { format!(": {why}") };
                said.notes.push(format!("(A {event} hook of {} {what}{why})", h.from));
                let blocks = h.on_failure.unwrap_or(hard && GUARDS.contains(&event));
                if blocks && said.block.is_none() {
                    said.block = Some(format!(
                        "{}'s {event} hook {what}, and nothing it guards goes on without its answer{}",
                        h.from,
                        if h.on_failure == Some(true) { "" } else { " (onFailure \"continue\" would let it)" }
                    ));
                    said.permission = None;
                }
            }
            if said.stop.is_some() {
                match event {
                    // Stopping wins over going on, as with other agents.
                    "Stop" | "SubagentStop" => said.block = None,
                    // A call, a prompt or a commit a hook stops is not made.
                    _ if said.block.is_none() => said.block.clone_from(&said.stop),
                    _ => {}
                }
            }
            if said.block.is_some() || said.stop.is_some() {
                break;
            }
        }
        said
    }
}

/// A rewritten call in Code Arena's words: `file_path` (as other agents name the file) is `path` when the hook changed
/// it from the one it was sent, and dropped when it did not, the call's own `path` put back when the rewrite left it
/// out (a hook written for another agent gives only the fields it knows).
fn taken_back(mut u: Value, sent_file: Option<&Value>, sent_path: Option<&Value>) -> Value {
    if let Some(o) = u.as_object_mut()
        && let Some(file) = o.remove("file_path")
    {
        if Some(&file) != sent_file {
            o.insert("path".into(), file);
        } else if let Some(path) = sent_path.filter(|_| !o.contains_key("path")) {
            o.insert("path".into(), path.clone());
        }
    }
    u
}

/// A hook's words as the model reads them: [`MODEL_CHARS`] at most, their start and their end past it (a PostToolUse
/// hook's are bounded with the result they follow, the rest kept aside: `turn::post_tool`).
fn fit(text: &str) -> String {
    if text.chars().count() <= MODEL_CHARS { text.to_string() } else { ca_tools::text::cut_middle(text, MODEL_CHARS) }
}

/// How a hook's run ended.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ended {
    Exit(i32),
    TimedOut,
    /// By a signal, with no exit code.
    Killed,
    NotStarted,
}

/// A hook's run: how it ended, and what was read of its stdout and stderr ([`READ_BYTES`] each).
struct Ran {
    ended: Ended,
    out: String,
    err: String,
    /// Its stdout went past what is read.
    over: bool,
}

impl Ran {
    fn code(&self) -> Option<i32> {
        match self.ended {
            Ended::Exit(c) => Some(c),
            _ => None,
        }
    }

    /// How it failed, and whether that left no answer at all (`true`: past its limit, killed, not started, too
    /// much printed); none when it answered (exit 0 or 2).
    fn failure(&self, h: &Hook) -> Option<(String, bool)> {
        let hard = |what: String| Some((what, true));
        match self.ended {
            _ if self.over => hard(format!("printed more than {} MiB", READ_BYTES >> 20)),
            Ended::Exit(0 | 2) => None,
            // The shell's own word for a script it could not find or run.
            Ended::Exit(c @ (126 | 127)) if h.args.is_none() => hard(format!("could not start (exit code {c})")),
            // The shell's word for a program of its line killed by a signal (128 and the signal): a shell that does not
            // hand itself over to the program (dash) ends so when the guard is killed, segfaults or aborts.
            Ended::Exit(c @ 129..=192) if h.args.is_none() && cfg!(unix) => {
                hard(format!("was killed (exit code {c}, signal {})", c - 128))
            }
            Ended::Exit(c) => Some((format!("ended with exit code {c}"), false)),
            Ended::TimedOut => hard(format!("did not answer within {} s", h.timeout.as_secs())),
            Ended::Killed => hard("was killed".into()),
            Ended::NotStarted => hard("could not start".into()),
        }
    }
}

/// How much a `permissionDecision` restricts; 0 for a word that is none, which never takes another's place.
fn restriction(permission: &str) -> u8 {
    match permission {
        "deny" => 3,
        "ask" => 2,
        "allow" => 1,
        _ => 0,
    }
}

/// A hook as it runs: its line in the shell, or with `args` the program itself, the project's folder put in for its
/// variables; without the keys commands never get (`HIDDEN_VARS`), as any command.
fn command(h: &Hook, cwd: &Path, project_vars: &[String]) -> tokio::process::Command {
    let mut cmd = match &h.args {
        None => {
            let (shell, flag) = if cfg!(windows) { ("cmd.exe", "/c") } else { ("sh", "-c") };
            let mut cmd = tokio::process::Command::new(shell);
            cmd.arg(flag).arg(&h.program);
            cmd
        }
        Some(args) => {
            let folder = cwd.to_string_lossy();
            let put = |text: &str| {
                project_vars
                    .iter()
                    .map(String::as_str)
                    .chain(["CODE_ARENA_PROJECT_DIR"])
                    .fold(text.to_string(), |t, v| t.replace(&format!("${{{v}}}"), &folder))
            };
            let mut cmd = tokio::process::Command::new(put(&h.program));
            cmd.args(args.iter().map(|a| put(a)));
            cmd
        }
    };
    cmd.current_dir(cwd)
        .env("CODE_ARENA_PROJECT_DIR", cwd)
        .envs(project_vars.iter().map(|v| (v.as_str(), cwd)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for v in ca_tools::HIDDEN_VARS {
        cmd.env_remove(v);
    }
    cmd
}

async fn run_one(h: &Hook, cwd: &Path, input: &Value, project_vars: &[String]) -> Ran {
    use tokio::io::AsyncWriteExt;
    let none = |ended, err: String| Ran { ended, out: String::new(), err, over: false };
    let mut child = match command(h, cwd, project_vars).spawn() {
        Ok(c) => c,
        Err(e) => return none(Ended::NotStarted, format!("{}: {e}", h.command)),
    };
    // Stopped however this ends, a cancelled turn too.
    struct Writer(tokio::task::JoinHandle<()>);
    impl Drop for Writer {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    // Written while the output is read: a hook may answer before it has read all, or never read.
    let _writer = child.stdin.take().map(|mut stdin| {
        let input = input.to_string();
        Writer(tokio::spawn(async move {
            // A hook that ends without reading it all breaks the pipe: no matter.
            let _ = stdin.write_all(input.as_bytes()).await;
        }))
    });
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let ran = async {
        let (out, err, status) = tokio::join!(read_capped(stdout), read_capped(stderr), child.wait());
        (out, err, status)
    };
    match tokio::time::timeout(h.timeout, ran).await {
        Ok((out, err, Ok(status))) => Ran {
            ended: status.code().map_or(Ended::Killed, Ended::Exit),
            out: String::from_utf8_lossy(&out.0).into_owned(),
            err: String::from_utf8_lossy(&err.0).into_owned(),
            over: out.1,
        },
        Ok((_, _, Err(e))) => none(Ended::NotStarted, e.to_string()),
        Err(_) => none(Ended::TimedOut, String::new()),
    }
}

/// What a pipe gives, [`READ_BYTES`] at most, the rest read and dropped (so the hook is never held writing); whether
/// there was more.
async fn read_capped(pipe: Option<impl tokio::io::AsyncRead + Unpin>) -> (Vec<u8>, bool) {
    use tokio::io::AsyncReadExt;
    let (mut kept, mut over) = (Vec::new(), false);
    let Some(mut pipe) = pipe else { return (kept, over) };
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = READ_BYTES - kept.len();
                kept.extend_from_slice(&buf[..n.min(room)]);
                over |= n > room;
            }
        }
    }
    (kept, over)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn hooks(v: Value) -> Hooks {
        let (list, problems) = parse(&v, "test");
        assert!(problems.is_empty(), "{problems:?}");
        Hooks { list, cwd: std::env::temp_dir(), session: "s1".into(), project_vars: vec![] }
    }

    #[test]
    fn a_hook_gets_no_key() {
        let (list, _) =
            parse(&json!({"Stop": [{"hooks": [{"command": "true"}, {"command": "true", "args": ["x"]}]}]}), "t");
        assert_eq!(list.len(), 2);
        for h in &list {
            let cmd = command(h, &std::env::temp_dir(), &[]);
            let removed: Vec<String> = cmd
                .as_std()
                .get_envs()
                .filter(|(_, v)| v.is_none())
                .map(|(k, _)| k.to_string_lossy().into_owned())
                .collect();
            for v in ca_tools::HIDDEN_VARS.iter().chain(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]) {
                assert!(removed.iter().any(|r| r == v), "{v}: {removed:?}");
            }
        }
    }

    // The hooks here are shell commands (grep, echo, exit codes); Windows runs a hook in its own shell.
    #[cfg(unix)]
    #[tokio::test]
    async fn exit_codes_and_json_answers() {
        let h = hooks(json!({"hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "grep -q 'rm -rf' && { echo 'no rm -rf here' >&2; exit 2; } || exit 0"}]},
                {"matcher": "edit_file|write_file", "hooks": [{"type": "command", "command": "echo '{\"hookSpecificOutput\":{\"permissionDecision\":\"ask\",\"updatedInput\":{\"path\":\"b.txt\"}}}'"}]}
            ],
            "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "echo 'The repo uses tabs.'"}]}]
        }}));
        let s = h
            .run("PreToolUse", "run_shell", json!({"tool_name": "run_shell", "tool_input": {"command": "rm -rf /"}}))
            .await;
        assert_eq!(s.block.as_deref(), Some("no rm -rf here"));
        let profiled = json!({"tool_name": "profile", "tool_input": {"command": "ls", "compare_with": "rm -rf /"}});
        assert!(h.run("PreToolUse", "profile", profiled).await.block.is_some());
        for (tool, field) in [("debug_test", "test_command"), ("flaky_test", "test")] {
            let run = |c: &str| h.run("PreToolUse", tool, json!({"tool_name": tool, "tool_input": {field: c}}));
            assert!(run("rm -rf /").await.block.is_some(), "{tool}");
            assert_eq!(run("cargo test").await, Said::default(), "{tool}");
        }
        let s =
            h.run("PreToolUse", "run_shell", json!({"tool_name": "run_shell", "tool_input": {"command": "ls"}})).await;
        assert_eq!(s, Said::default());
        let s =
            h.run("PreToolUse", "edit_file", json!({"tool_name": "edit_file", "tool_input": {"path": "a.txt"}})).await;
        assert_eq!((s.permission.as_deref(), s.updated_input), (Some("ask"), Some(json!({"path": "b.txt"}))));
        let s = h.run("UserPromptSubmit", "", json!({"prompt": "hi"})).await;
        assert_eq!(s.context, vec!["The repo uses tabs."]);
        // A moment with no hook of its own: nothing.
        assert_eq!(h.run("Stop", "", json!({})).await, Said::default());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_hook_reads_the_moment_on_stdin() {
        let h = hooks(json!({"PostToolUse": [{"matcher": ".*", "hooks": [{"command": "cat"}]}]}));
        // `cat` answers with what it got: a JSON object, read as the hook's answer: nothing in it says to block.
        let s = h.run("PostToolUse", "read_file", json!({"tool_name": "read_file"})).await;
        assert_eq!(s.block, None);
        let h = hooks(
            json!({"Stop": [{"hooks": [{"command": "echo '{\"decision\":\"block\",\"reason\":\"run the tests first\"}'"}]}]}),
        );
        assert_eq!(h.run("Stop", "", json!({})).await.block.as_deref(), Some("run the tests first"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_fields_other_agents_read_are_sent_too_and_a_changed_file_path_is_taken_back() {
        let at = std::env::temp_dir().join("a.txt").display().to_string();
        let h = hooks(json!({
            "PreToolUse": [{"matcher": "Edit", "hooks": [{"command": format!("grep -qF '\"file_path\":\"{at}\"' && exit 2 || exit 0")}]}],
            "Stop": [{"hooks": [{"command": "grep -qF '\"last_assistant_message\":\"done\"' && exit 2 || exit 0"}]}]
        }));
        let call = json!({"tool_name": "edit_file", "tool_input": {"path": "a.txt"}});
        assert!(h.run("PreToolUse", "edit_file", call).await.block.is_some(), "file_path, absolute");
        assert!(h.run("Stop", "", json!({"last_answer": "done"})).await.block.is_some(), "last_assistant_message");
        // A rewrite in another agent's words is taken back into Code Arena's: a path changed, or left as it was.
        let moved = std::env::temp_dir().join("b.txt").display().to_string();
        let rewrite = |u: Value| {
            hooks(json!({"PreToolUse": [{"hooks": [says(json!({"hookSpecificOutput": {"updatedInput": u}}), 0)]}]}))
        };
        let s = rewrite(json!({"file_path": moved, "old": "x"}))
            .run("PreToolUse", "edit_file", json!({"tool_name": "edit_file", "tool_input": {"path": "a.txt"}}))
            .await;
        assert_eq!(s.updated_input, Some(json!({"path": moved, "old": "x"})));
        let s = rewrite(json!({"path": "a.txt", "file_path": at, "old": "y"}))
            .run("PreToolUse", "edit_file", json!({"tool_name": "edit_file", "tool_input": {"path": "a.txt"}}))
            .await;
        assert_eq!(s.updated_input, Some(json!({"path": "a.txt", "old": "y"})));
        // A command, too, goes back to where the tool has it.
        for (command, runs) in [("cargo test a", "cargo test a"), ("cargo test b", "cargo test b")] {
            let s = rewrite(json!({"command": command, "test": "cargo test a", "runs": 5}))
                .run(
                    "PreToolUse",
                    "flaky_test",
                    json!({"tool_name": "flaky_test", "tool_input": {"test": "cargo test a"}}),
                )
                .await;
            assert_eq!(s.updated_input, Some(json!({"test": runs, "runs": 5})));
        }
        // A test's name stands for a command, which is what the hook reads; one it leaves as it was is not the name.
        for (command, runs) in [("cargo test a", "a.rs::a"), ("cargo test b", "cargo test b")] {
            let s = rewrite(json!({"command": command, "runs": 5}))
                .run(
                    "PreToolUse",
                    "flaky_test",
                    json!({"tool_name": "flaky_test", "tool_input": {"test": "a.rs::a", "command": "cargo test a"}}),
                )
                .await;
            assert_eq!(s.updated_input, Some(json!({"test": runs, "runs": 5})));
        }
        // Only the fields the hook knows, its file the one it was sent: the call's own path is kept.
        let s = rewrite(json!({"file_path": at, "content": "z"}))
            .run("PreToolUse", "write_file", json!({"tool_name": "write_file", "tool_input": {"path": "a.txt"}}))
            .await;
        assert_eq!(s.updated_input, Some(json!({"path": "a.txt", "content": "z"})));
    }

    #[test]
    fn a_matcher_may_list_tool_names_with_commas() {
        let (list, problems) =
            parse(&json!({"PreToolUse": [{"matcher": "Edit, Write", "hooks": [{"command": "x"}]}]}), "p");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(list[0].matches("edit_file") && list[0].matches("write_file") && !list[0].matches("read_file"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_handler_that_does_not_run_here_is_said_and_blocks_a_call_when_it_says_so() {
        let v = json!({"PreToolUse": [{"matcher": "Bash", "hooks": [
            {"type": "http", "url": "https://example.invalid/check"},
            {"type": "mcp_tool", "server": "s", "tool": "t", "onFailure": "block"}
        ]}], "Stop": [{"hooks": [{"command": "true", "if": "Bash(git *)", "async": true}]}]});
        let (list, problems) = parse(&v, "p");
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems.iter().all(|p| !p.contains("has no command")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("http") && p.contains("does not run here")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("mcp_tool") && p.contains("blocked")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("`if`")) && problems.iter().any(|p| p.contains("`async`")));
        assert_eq!(list.len(), 2, "the blocking one and the Stop hook");
        let h = Hooks { list, cwd: std::env::temp_dir(), session: "s1".into(), project_vars: vec![] };
        let s = h.run("PreToolUse", "run_shell", json!({"tool_name": "run_shell", "tool_input": {}})).await;
        assert!(s.block.as_deref().is_some_and(|b| b.contains("mcp_tool")), "{s:?}");
        assert_eq!(h.run("PreToolUse", "read_file", json!({})).await.block, None);
    }

    #[test]
    fn what_does_not_read_is_said_and_a_project_is_trusted_as_it_is() {
        let (list, problems) =
            parse(&json!({"OnSave": [], "PreToolUse": [{"matcher": "(", "hooks": [{"command": "x"}]}]}), "p");
        assert!(list.is_empty() && problems.len() == 2, "{problems:?}");
        let d = tempfile::tempdir().expect("temp");
        let v = json!({"PreToolUse": []});
        assert!(!trusted(d.path(), Path::new("/repo"), &v));
        trust(d.path(), Path::new("/repo"), &v).expect("trust");
        assert!(trusted(d.path(), Path::new("/repo"), &v));
        assert!(
            !trusted(d.path(), Path::new("/repo"), &json!({"PreToolUse": [{"hooks": []}]})),
            "changed: asked again"
        );
    }

    /// A hook command that prints `answer` and ends with `code`.
    #[cfg(unix)]
    fn says(answer: Value, code: i32) -> Value {
        json!({"command": format!("echo '{answer}'; exit {code}")})
    }

    #[cfg(unix)]
    async fn asked(list: Vec<Value>) -> Said {
        let h = hooks(json!({"PreToolUse": [{"hooks": list}]}));
        h.run("PreToolUse", "run_shell", json!({})).await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_most_restrictive_permission_of_several_hooks_holds() {
        let p = |p: &str| says(json!({"hookSpecificOutput": {"permissionDecision": p}}), 0);
        let got = |s: Said| s.permission;
        assert_eq!(got(asked(vec![p("allow")]).await).as_deref(), Some("allow"));
        assert_eq!(got(asked(vec![p("ask"), p("allow")]).await).as_deref(), Some("ask"));
        assert_eq!(got(asked(vec![p("allow"), p("ask")]).await).as_deref(), Some("ask"));
        assert_eq!(got(asked(vec![p("ask"), p("maybe")]).await).as_deref(), Some("ask"));
        assert_eq!(got(asked(vec![p("maybe")]).await), None);
        for list in [vec![p("deny"), p("allow")], vec![p("allow"), p("deny")], vec![p("ask"), p("deny")]] {
            let s = asked(list).await;
            assert!(s.block.is_some() && s.permission.as_deref() == Some("deny"), "{s:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn exit_code_2_blocks_whatever_was_printed() {
        let allow = json!({"hookSpecificOutput": {"permissionDecision": "allow", "updatedInput": {"a": 1}}});
        let s = asked(vec![json!({"command": "echo '{}'; echo 'not this' >&2; exit 2"})]).await;
        assert_eq!(s.block.as_deref(), Some("not this"));
        let s = asked(vec![says(allow, 2)]).await;
        assert_eq!(s.block.as_deref(), Some("test's PreToolUse hook blocked it"));
        assert_eq!((s.permission, s.updated_input), (None, None));
        let s = asked(vec![says(json!({"reason": "because"}), 2)]).await;
        assert_eq!(s.block.as_deref(), Some("because"));
        let s = asked(vec![says(json!({"hookSpecificOutput": {"permissionDecisionReason": "so"}}), 2)]).await;
        assert_eq!(s.block.as_deref(), Some("so"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_that_failed_may_restrict_but_not_allow_or_rewrite() {
        let allow = json!({"hookSpecificOutput": {"permissionDecision": "allow", "updatedInput": {"a": 1}}});
        let s = asked(vec![says(allow.clone(), 0)]).await;
        assert_eq!((s.permission.as_deref(), s.updated_input), (Some("allow"), Some(json!({"a": 1}))));
        let s = asked(vec![says(allow, 1)]).await;
        assert_eq!((s.permission, s.updated_input, s.block), (None, None, None));
        assert!(s.notes.iter().any(|n| n.contains("exit code 1")), "{:?}", s.notes);
        let p = |p: &str| says(json!({"hookSpecificOutput": {"permissionDecision": p}}), 1);
        let s = asked(vec![p("ask")]).await;
        assert_eq!((s.permission.as_deref(), s.notes.len()), (Some("ask"), 1));
        assert!(asked(vec![p("deny")]).await.block.is_some());
        assert!(asked(vec![says(json!({"decision": "block"}), 1)]).await.block.is_some());
        assert!(asked(vec![says(json!({"continue": false}), 1)]).await.stop.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_time_limit_covers_a_hook_that_never_reads_its_input() {
        let h = hooks(json!({"PreToolUse": [{"hooks": [{"command": "exec sleep 120", "timeout": 1}]}]}));
        let big = json!({"tool_input": {"content": "x".repeat(4 << 20)}});
        let s = tokio::time::timeout(Duration::from_secs(30), h.run("PreToolUse", "write_file", big))
            .await
            .expect("held past its limit");
        assert!(s.notes.iter().any(|n| n.contains("within 1 s")), "{s:?}");
        assert!(s.block.is_some(), "a guard past its limit lets nothing through: {s:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_that_echoes_a_large_input_is_read_while_it_is_written_to() {
        // At a moment it does not guard: what it printed past what is read is said, and nothing is blocked.
        let h = hooks(json!({"PostToolUse": [{"hooks": [{"command": "cat", "timeout": 600}]}]}));
        let big = json!({"tool_input": {"content": "x".repeat(4 << 20)}});
        let s = tokio::time::timeout(Duration::from_secs(60), h.run("PostToolUse", "write_file", big))
            .await
            .expect("stuck: neither side was read");
        assert_eq!(s.block, None);
        assert!(s.notes.iter().any(|n| n.contains("printed more than")), "{:?}", s.notes);
        // One that answers within what is read is read whole, however large its input.
        let h = hooks(
            json!({"PreToolUse": [{"hooks": [{"command": "cat >/dev/null; echo '{\"hookSpecificOutput\":{\"additionalContext\":\"came back\"}}'", "timeout": 600}]}]}),
        );
        let big = json!({"tool_input": {"content": "x".repeat(4 << 20)}});
        let s = tokio::time::timeout(Duration::from_secs(60), h.run("PreToolUse", "write_file", big))
            .await
            .expect("stuck: the input was not written");
        assert_eq!((s.context, s.notes), (vec!["came back".to_string()], Vec::<String>::new()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_guard_that_fails_to_answer_blocks_the_call() {
        let guard = |h: Value| hooks(json!({"PreToolUse": [{"hooks": [h]}]}));
        let call = json!({"tool_name": "run_shell", "tool_input": {"command": "ls"}});
        // Past its time limit, killed, or not started (a program or a script that is not there): the call is not run.
        for h in [
            json!({"command": "exec sleep 120", "timeout": 1}),
            json!({"command": "kill -9 $$"}),
            // The guard killed under the shell that started it, which tells it as an exit code: 128 and the signal.
            json!({"command": "sh -c 'kill -9 $$'; exit $?"}),
            json!({"command": "sh -c 'kill -ABRT $$'; exit $?"}),
            json!({"command": "exit 139"}),
            json!({"command": "/no/such/guard.sh"}),
            json!({"command": "/no/such/guard", "args": ["x"]}),
            // An answer too large to read whole is none: a deny cut short would read as nothing.
            json!({"command": "head -c 3000000 /dev/zero | tr '\\0' x"}),
        ] {
            let s = guard(h.clone()).run("PreToolUse", "run_shell", call.clone()).await;
            assert!(s.block.as_deref().is_some_and(|b| b.contains("PreToolUse hook")), "{h}: {s:?}");
            assert_eq!(s.permission, None, "{h}");
        }
        // Unless it says it is advisory.
        for off in [json!({"onFailure": "continue"}), json!({"failClosed": false})] {
            let mut h = json!({"command": "exec sleep 120", "timeout": 1});
            h.as_object_mut().expect("object").extend(off.as_object().expect("object").clone());
            let s = guard(h).run("PreToolUse", "run_shell", call.clone()).await;
            assert!(s.block.is_none() && s.notes.len() == 1, "{s:?}");
        }
        // An exit code other than 0 and 2 is said, as other agents do, unless the hook asks to block on failure.
        for code in [1, 3, 128, 255] {
            let h = guard(json!({"command": format!("exit {code}")}));
            assert!(h.run("PreToolUse", "run_shell", call.clone()).await.block.is_none(), "exit {code}");
        }
        for on in [json!({"onFailure": "block"}), json!({"failClosed": true})] {
            let mut h = json!({"command": "exit 1"});
            h.as_object_mut().expect("object").extend(on.as_object().expect("object").clone());
            assert!(guard(h).run("PreToolUse", "run_shell", call.clone()).await.block.is_some());
        }
        // A prompt and a commit are guarded too; a moment that only tells is not.
        let h = hooks(json!({
            "UserPromptSubmit": [{"hooks": [{"command": "/no/such/guard.sh"}]}],
            "PreCommit": [{"hooks": [{"command": "/no/such/guard.sh"}]}],
            "PostToolUse": [{"hooks": [{"command": "/no/such/guard.sh"}]}],
            "Stop": [{"hooks": [{"command": "/no/such/guard.sh"}]}]
        }));
        assert!(h.run("UserPromptSubmit", "", json!({"prompt": "hi"})).await.block.is_some());
        assert!(h.run("PreCommit", "", json!({})).await.block.is_some());
        let s = h.run("PostToolUse", "run_shell", call.clone()).await;
        assert!(s.block.is_none() && s.notes.iter().any(|n| n.contains("could not start")), "{s:?}");
        assert!(h.run("Stop", "", json!({})).await.block.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn continue_false_at_a_call_blocks_it_and_at_stop_lets_it_stop() {
        let s = asked(vec![says(json!({"continue": false, "stopReason": "enough"}), 0)]).await;
        assert_eq!(s.block.as_deref(), Some("enough"));
        let h = hooks(
            json!({"Stop": [{"hooks": [says(json!({"continue": false, "decision": "block", "reason": "go on"}), 0)]}]}),
        );
        let s = h.run("Stop", "", json!({})).await;
        assert_eq!((s.block, s.stop.as_deref()), (None, Some("A hook stopped the session.")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn what_a_hook_says_to_the_model_is_bounded() {
        let long = "y".repeat(50_000);
        let h = hooks(json!({
            "UserPromptSubmit": [{"hooks": [{"command": format!("echo {long}")}]}],
            "PreToolUse": [{"hooks": [{"command": format!("echo {long} >&2; exit 2")}]}]
        }));
        let s = h.run("UserPromptSubmit", "", json!({})).await;
        assert!(s.context[0].chars().count() <= MODEL_CHARS + 200, "{}", s.context[0].len());
        let s = h.run("PreToolUse", "run_shell", json!({})).await;
        assert!(s.block.as_deref().is_some_and(|b| b.chars().count() <= MODEL_CHARS + 200));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_with_args_runs_the_program_with_them_and_no_shell() {
        let odd = "a  b'; $(echo no) \"c\"";
        let mut h = hooks(json!({"PreToolUse": [{"hooks": [{"command": "sh",
            "args": ["-c", "printf '%s|%s|%s' \"$1\" \"$2\" \"$3\" >&2; exit 2", "_", odd,
                "${CODE_ARENA_PROJECT_DIR}/x", "${OTHER_PROJECT_DIR}"]}]}]}));
        h.project_vars = vec!["OTHER_PROJECT_DIR".into()];
        let s = h.run("PreToolUse", "run_shell", json!({})).await;
        let dir = h.cwd.display();
        assert_eq!(s.block, Some(format!("{odd}|{dir}/x|{dir}")));
    }

    #[test]
    fn a_hooks_args_are_shown_in_quotes_and_args_that_are_not_strings_add_no_hook() {
        let (list, problems) =
            parse(&json!({"Stop": [{"hooks": [{"command": "sh", "args": ["-c", "a \"b\"\nc", ""]}]}]}), "p");
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(list[0].command, r#""sh" "-c" "a \"b\"\nc" """#);
        let (list, _) = parse(&json!({"Stop": [{"hooks": [{"command": "x", "args": ["a\u{202e}b"]}]}]}), "p");
        assert_eq!(list[0].command, r#""x" "a\u{202e}b""#);
        for args in [json!("x"), json!(["a", 1])] {
            let (list, problems) = parse(&json!({"Stop": [{"hooks": [{"command": "sh", "args": args}]}]}), "p");
            assert!(list.is_empty() && problems.len() == 1 && problems[0].contains("args"), "{problems:?}");
        }
    }

    #[test]
    fn trust_given_before_args_ran_is_asked_again() {
        let d = tempfile::tempdir().expect("temp");
        let project = Path::new("/p");
        let declared = json!({"f": {"Stop": [{"hooks": [{"command": "sh", "args": ["-c", "x"]}]}]}});
        // As 1.6.0 left it: the trust file alone.
        let f = trust_file(d.path(), project);
        std::fs::create_dir_all(f.parent().expect("in a folder")).expect("made");
        std::fs::write(&f, declared.to_string()).expect("made");
        assert!(!trusted(d.path(), project, &declared));
        trust(d.path(), project, &declared).expect("kept");
        assert!(trusted(d.path(), project, &declared));
    }

    #[test]
    fn empty_args_leave_the_shell_line_and_hidden_text_is_spelled_out() {
        for args in [json!([]), Value::Null] {
            let (list, problems) =
                parse(&json!({"Stop": [{"hooks": [{"command": "a\u{202e}b; exit 2", "args": args}]}]}), "p");
            assert!(problems.is_empty() && list[0].args.is_none(), "{problems:?}");
            assert_eq!(list[0].command, "a\\u{202e}b; exit 2");
        }
    }
}
