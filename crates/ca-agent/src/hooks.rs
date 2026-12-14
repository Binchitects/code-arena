//! Hooks: commands the person (or a project they trusted) runs at the agent's moments, in the common format: `{"hooks": {"PreToolUse": [{"matcher": "run_shell|edit_file", "hooks": [{"type": "command", "command": "...",
//! "timeout": 60}]}]}}`. Each gets the moment as JSON on stdin; it answers by its exit code (0: go on, its stdout added
//! as context where the moment takes some; 2: blocked whatever it printed, its stderr the reason) or with JSON on
//! stdout (`decision`, `reason`, `continue`, `stopReason`, `hookSpecificOutput` with `permissionDecision`,
//! `updatedInput`, `additionalContext`). Of several hooks' `permissionDecision`s the most restrictive holds (deny, then
//! ask, then allow). With `args` (an array of strings) `command` is the program, run with them and no shell.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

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

/// The names other agents commonly give Code Arena's tools, so a hook written for one matches here too.
fn common_name(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "run_shell" => "Bash",
        "read_file" => "Read",
        "write_file" => "Write",
        "edit_file" => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "list_dir" => "LS",
        "plan" => "TodoWrite",
        "task" => "Task",
        _ => return None,
    })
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
                Some(m) => match regex::Regex::new(&format!("^(?:{m})$")) {
                    Ok(re) => Some(re),
                    Err(e) => {
                        problems.push(format!("{from}: the matcher {m} does not read: {e}"));
                        continue;
                    }
                },
                None => None,
            };
            for h in g.get("hooks").and_then(Value::as_array).into_iter().flatten() {
                let Some(command) = h.get("command").and_then(Value::as_str).filter(|c| !c.trim().is_empty()) else {
                    problems.push(format!("{from}: a {event} hook has no command"));
                    continue;
                };
                if h.get("type").and_then(Value::as_str).is_some_and(|t| t != "command") {
                    problems.push(format!("{from}: only command hooks run here ({event})"));
                    continue;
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
                });
            }
        }
    }
    (out, problems)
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
        let mut said = Said::default();
        let hooks: Vec<&Hook> = self.list.iter().filter(|h| h.event == event && h.matches(subject)).collect();
        if hooks.is_empty() {
            return said;
        }
        let mut input = payload;
        if let Some(o) = input.as_object_mut() {
            o.insert("hook_event_name".into(), json!(event));
            o.insert("session_id".into(), json!(self.session));
            o.insert("cwd".into(), json!(self.cwd.display().to_string()));
            if let Some(t) = o.get("tool_name").and_then(Value::as_str).and_then(common_name) {
                o.insert("common_tool_name".into(), json!(t));
            }
        }
        for h in hooks {
            let (code, out, err) = run_one(h, &self.cwd, &input, &self.project_vars).await;
            let answer: Option<Value> = serde_json::from_str(out.trim()).ok().filter(Value::is_object);
            // A hook that did not end well may still restrict, never allow or rewrite.
            let clean = code == Some(0);
            let mut reason = None;
            if let Some(a) = &answer {
                if a.get("continue") == Some(&Value::Bool(false)) {
                    said.stop = Some(
                        a.get("stopReason")
                            .and_then(Value::as_str)
                            .unwrap_or("A hook stopped the session.")
                            .to_string(),
                    );
                }
                reason = a.get("reason").and_then(Value::as_str).map(str::to_string);
                if a.get("decision").and_then(Value::as_str) == Some("block") {
                    said.block =
                        Some(reason.clone().unwrap_or_else(|| format!("{}'s {event} hook blocked it", h.from)));
                }
                let specific = a.get("hookSpecificOutput").unwrap_or(&Value::Null);
                let why = specific.get("permissionDecisionReason").and_then(Value::as_str).map(str::to_string);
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
                    said.updated_input = Some(u.clone());
                    if let Some(o) = input.as_object_mut() {
                        o.insert("tool_input".into(), u.clone());
                    }
                }
                if let Some(c) =
                    specific.get("additionalContext").and_then(Value::as_str).filter(|c| !c.trim().is_empty())
                {
                    said.context.push(c.to_string());
                }
            }
            match code {
                Some(0) => {
                    if answer.is_none()
                        && matches!(event, "SessionStart" | "UserPromptSubmit")
                        && !out.trim().is_empty()
                    {
                        said.context.push(out.trim().to_string());
                    }
                }
                // Blocked, whatever was printed.
                Some(2) => {
                    let why = Some(err.trim()).filter(|e| !e.is_empty()).map(str::to_string).or(reason);
                    said.block = Some(why.unwrap_or_else(|| format!("{}'s {event} hook blocked it", h.from)));
                }
                // Another exit, or none (it was stopped at its time limit): said, not blocking by itself.
                c => {
                    let why = err.trim().lines().last().unwrap_or("").to_string();
                    said.notes.push(format!(
                        "(A {event} hook of {} {}{})",
                        h.from,
                        match c {
                            Some(c) => format!("ended with exit code {c}"),
                            None => format!("did not answer within {} s", h.timeout.as_secs()),
                        },
                        if why.is_empty() { String::new() } else { format!(": {why}") }
                    ));
                }
            }
            if said.block.is_some() || said.stop.is_some() {
                break;
            }
        }
        said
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

async fn run_one(h: &Hook, cwd: &Path, input: &Value, project_vars: &[String]) -> (Option<i32>, String, String) {
    use tokio::io::AsyncWriteExt;
    let Ok(mut child) = command(h, cwd, project_vars).spawn() else {
        return (Some(127), String::new(), format!("{} could not start", h.command));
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
    match tokio::time::timeout(h.timeout, child.wait_with_output()).await {
        Ok(Ok(o)) => (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        ),
        Ok(Err(e)) => (Some(127), String::new(), e.to_string()),
        Err(_) => (None, String::new(), String::new()),
    }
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
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_that_echoes_a_large_input_is_read_while_it_is_written_to() {
        let h = hooks(json!({"PreToolUse": [{"hooks": [{"command": "cat", "timeout": 600}]}]}));
        let big = json!({
            "hookSpecificOutput": {"additionalContext": "came back"},
            "tool_input": {"content": "x".repeat(4 << 20)},
        });
        let s = tokio::time::timeout(Duration::from_secs(60), h.run("PreToolUse", "write_file", big))
            .await
            .expect("stuck: neither side was read");
        assert_eq!((s.context, s.notes), (vec!["came back".to_string()], Vec::<String>::new()));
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
