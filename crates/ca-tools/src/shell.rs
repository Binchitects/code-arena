//! run_shell: a command in the person's shell, in the working directory, with a time limit, without the API keys.

use std::process::Stdio;
use std::time::Duration;

use ca_llm::ToolDef;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::text::{cut_command, cut_middle};
use crate::{Context, Kind, Output, Tool, arg_bool, arg_str, arg_u64};

/// What the model reads of an output; the middle of a longer one is cut (the whole goes aside with the result).
const SHOWN: usize = 30_000;
/// What is kept of an output's start, and of its end, while it runs: the bytes between them are only counted. All
/// that is kept goes aside whole with the result (the session's store): 512 KiB of a command's output at most (some
/// thousands of lines at each end, for `read_result`), as text up to three times that when it is not UTF-8 (each
/// byte that does not read is kept as U+FFFD). The store keeps every one for the session's life, and a fork copies
/// them all.
const HEAD_BYTES: usize = 256 * 1024;
const TAIL_BYTES: usize = 256 * 1024;
const MOST_SECONDS: u64 = 600;

/// How a command's result begins, before its exit code (`Exit code 3`): the faces read it, so it stays as it is.
pub const EXIT_CODE: &str = "Exit code ";
/// How what is said of a command run as a job begins, before its number (`Job 2 runs …`): the faces read it too.
pub const JOB: &str = "Job ";

/// A command's output as it comes: its start, its end so far, and how many bytes went between them.
#[derive(Default)]
struct Captured {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    skipped: u64,
}

impl Captured {
    fn push(&mut self, mut bytes: &[u8]) {
        let room = HEAD_BYTES.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        bytes = &bytes[room..];
        self.tail.extend(bytes);
        if self.tail.len() > TAIL_BYTES {
            let over = self.tail.len() - TAIL_BYTES;
            self.tail.drain(..over);
            self.skipped += over as u64;
        }
    }

    /// What was kept, as text: its start and its end, and how much went between them (all of it as one text when
    /// nothing went, so a character across the start's end stays whole).
    fn text(&self) -> String {
        let (a, b) = self.tail.as_slices();
        if self.skipped == 0 {
            return String::from_utf8_lossy(&[&self.head[..], a, b].concat()).into_owned();
        }
        let mut s = String::from_utf8_lossy(&self.head).into_owned();
        s.push_str(&format!("\n… {} bytes of output not kept here …\n", self.skipped));
        s.push_str(&String::from_utf8_lossy(&[a, b].concat()));
        s
    }
}

/// The line a command's result begins with: how it ended.
fn exit_head(code: Option<i32>) -> String {
    match code {
        Some(c) => match signal_words(c) {
            Some(w) => format!("{EXIT_CODE}{c}: {w}"),
            None => format!("{EXIT_CODE}{c}"),
        },
        None => "Ended by a signal".to_string(),
    }
}

/// The variables a command never gets: the person's keys, Arena's and every provider's it knows by name
/// (`ca_llm::providers::KNOWN`), stay Code Arena's.
pub const HIDDEN_VARS: &[&str] = &[
    "ARENA_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "OPENROUTER_API_KEY",
    "MISTRAL_API_KEY",
    "OLLAMA_API_KEY",
    "CONTEXT7_API_KEY",
    // A desktop's password helper would pop up for a command's `sudo -A`: sudo's password is asked by Code Arena.
    "SUDO_ASKPASS",
];

/// The shell and the flag that hands it a command line.
pub fn shell_for(setting: Option<&str>) -> (String, Vec<String>) {
    if let Some(s) = setting.filter(|s| !s.is_empty()) {
        let flag = if s.to_ascii_lowercase().contains("cmd") {
            "/c"
        } else if s.to_ascii_lowercase().contains("pwsh") || s.to_ascii_lowercase().contains("powershell") {
            "-Command"
        } else {
            "-c"
        };
        return (s.to_string(), vec![flag.to_string()]);
    }
    if cfg!(windows) {
        for bash in [r"C:\Program Files\Git\bin\bash.exe", r"C:\Program Files (x86)\Git\bin\bash.exe"] {
            if std::path::Path::new(bash).exists() {
                return (bash.to_string(), vec!["-c".into()]);
            }
        }
        if which("pwsh.exe") {
            return ("pwsh.exe".into(), vec!["-NoProfile".into(), "-Command".into()]);
        }
        return ("cmd.exe".into(), vec!["/c".into()]);
    }
    if which("bash") { ("bash".into(), vec!["-c".into()]) } else { ("sh".into(), vec!["-c".into()]) }
}

/// Whether a program is on PATH (on Windows with its usual endings too).
pub(crate) fn which(name: &str) -> bool {
    let ends: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd", ".bat", ".com"] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|d| d.is_absolute() && ends.iter().any(|e| d.join(format!("{name}{e}")).is_file()))
}

/// What an exit code past 128 says: the signal that ended the command.
pub fn signal_words(code: i32) -> Option<&'static str> {
    match code {
        130 => Some("interrupted (SIGINT)"),
        134 => Some("aborted (SIGABRT)"),
        137 => Some("killed (SIGKILL), often for running out of memory"),
        139 => Some("a segmentation fault (SIGSEGV)"),
        143 => Some("terminated (SIGTERM)"),
        _ => None,
    }
}

pub struct RunShell;

impl RunShell {
    /// A command line the person runs themselves (`!command`), as run_shell runs it.
    pub async fn run_line(command: &str, ctx: &Context) -> Output {
        RunShell.run(json!({"command": command}), ctx).await
    }
}

#[async_trait::async_trait]
impl Tool for RunShell {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "run_shell".into(),
            description: "Runs a command line in the shell (bash; on Windows Git's bash, else PowerShell), in the working directory. Its output and exit code come back; a long output is cut in the middle, its error lines listed. 120 s unless timeout says otherwise (at most 600).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command line."},
                    "timeout": {"type": "integer", "description": "Seconds before it is stopped (1 to 600)."},
                    "no_time_limit": {"type": "boolean", "description": "For what takes longer than 600 s (a full build, a long test suite): it runs as a job of its own, and you are told when it ends, to carry on then. The turn does not wait for it."},
                    "background": {"type": "boolean", "description": "For what never ends by itself (a dev server, a watcher): it runs until stopped; you get its first output after a few seconds."}
                },
                "required": ["command"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    fn subject(&self, args: &Value) -> String {
        let c = args.get("command").and_then(Value::as_str).unwrap_or_default();
        // The question says how it waits, and "always" for one kind does not cover another.
        if arg_bool(args, "background") {
            format!("[in the background] {c}")
        } else if arg_bool(args, "no_time_limit") {
            format!("[no time limit] {c}")
        } else {
            c.to_string()
        }
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let watch = crate::hosts::Watch::of(ctx);
        watch.said(self.start(&args, ctx).await)
    }
}

impl RunShell {
    /// The command run, to its end or as a job.
    async fn start(&self, args: &Value, ctx: &Context) -> Output {
        let command = match arg_str(args, "command") {
            Ok(c) => c.to_string(),
            Err(o) => return o,
        };
        let background = arg_bool(args, "background");
        if (background || arg_bool(args, "no_time_limit")) && ctx.as_root {
            return Output::error(
                "A command that runs as root runs here only with a time limit (at most 600 s), not in the background or with no time limit: run it so, or ask the person to run it themselves.",
            );
        }
        if background || arg_bool(args, "no_time_limit") {
            return start_job(&command, background, ctx).await;
        }
        let limit = arg_u64(args, "timeout")
            .map(|s| Duration::from_secs(s.clamp(1, MOST_SECONDS)))
            .unwrap_or(ctx.shell_timeout);
        if ctx.as_root {
            return crate::root::run(&command, ctx, limit, crate::root::sudo().as_deref()).await;
        }
        let (shell, mut flags) = shell_for(ctx.shell.as_deref());
        flags.push(command.clone());
        as_commands_run(|| ctx.command(&shell, &flags), &shell, &command, limit, ctx).await
    }
}

/// What `made` gives (a program and its arguments, as [`Context::command`] makes them) run to its end as [`finish`] does.
/// Where its sandbox could not be made for a socket that went just then, the command never ran: it is made ready and
/// started again ([`STARTS`](crate::sandbox::STARTS) times at most).
pub(crate) async fn as_commands_run(
    made: impl Fn() -> (String, Vec<String>),
    shell: &str,
    command: &str,
    limit: Duration,
    ctx: &Context,
) -> Output {
    let start = || {
        let (program, args) = made();
        let mut cmd = tokio::process::Command::new(&program);
        cmd.args(&args);
        (cmd, args)
    };
    for _ in 1..crate::sandbox::STARTS {
        let (cmd, args) = start();
        if let Some(o) = to_its_end(cmd, &args, shell, command, limit, ctx, None).await {
            return o;
        }
    }
    // The last start: what it says is what is told.
    finish(start().0, shell, command, limit, ctx, None).await
}

/// A command made ready to run (its program and arguments), run to its end or its time limit in the working
/// directory, as run_shell runs it: in its own process group, without the hidden variables, its output read and cut
/// as the model reads it. `feed`, when given, is written to its stdin, which is then closed (else it reads nothing),
/// and taken out of its output wherever it appears.
pub(crate) async fn finish(
    cmd: tokio::process::Command,
    shell: &str,
    command: &str,
    limit: Duration,
    ctx: &Context,
    feed: Option<&[u8]>,
) -> Output {
    let ended = to_its_end(cmd, &[], shell, command, limit, ctx, feed).await;
    ended.unwrap_or_else(|| Output::error(format!("{shell} could not start.")))
}

/// [`finish`]; `None` where the command never ran, by its sandbox's arguments (`sandboxed`; none are asked about).
async fn to_its_end(
    mut cmd: tokio::process::Command,
    sandboxed: &[String],
    shell: &str,
    command: &str,
    limit: Duration,
    ctx: &Context,
    feed: Option<&[u8]>,
) -> Option<Output> {
    {
        cmd.current_dir(ctx.workspace.cwd())
            .stdin(if feed.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for v in HIDDEN_VARS {
            cmd.env_remove(v);
        }
        if ctx.as_root {
            // Allowed by the person as root: in a session of its own, with no terminal, so that sudo's record of the
            // password is this run's alone and never the person's terminal's (and its group is its own, as below).
            ca_pty::new_session(cmd.as_std_mut());
        } else {
            #[cfg(unix)]
            cmd.process_group(0);
            ordinary(cmd.as_std_mut());
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Some(Output::error(format!("{shell} could not start: {e}"))),
        };
        let group = Group(child.id());
        if let (Some(bytes), Some(mut stdin)) = (feed, child.stdin.take()) {
            use tokio::io::AsyncWriteExt;
            // A program that never reads it does not hold the run: what does not go in at once is let go.
            let _ = tokio::time::timeout(Duration::from_secs(5), stdin.write_all(bytes)).await;
            drop(stdin);
        }
        let mut out = child.stdout.take();
        let mut err = child.stderr.take();
        // stdout and stderr together, in the order they come (as a terminal shows them, near enough). Kept outside
        // the time limit's future, so a command stopped at its limit still gives what it wrote.
        let mut captured = Captured::default();
        // Its secrets are hidden before any of it is kept or cut, each pipe's by itself: one that comes in two pieces
        // is one, whatever the other pipe says between them.
        let (mut hide_a, mut hide_b) = (ctx.secrets.stream(), ctx.secrets.stream());
        let read_all = async {
            let (mut a, mut b) = (vec![0u8; 8192], vec![0u8; 8192]);
            let (mut a_open, mut b_open) = (out.is_some(), err.is_some());
            while a_open || b_open {
                tokio::select! {
                    n = async { match out.as_mut() { Some(o) => o.read(&mut a).await, None => Ok(0) } }, if a_open => {
                        match n { Ok(0) | Err(_) => a_open = false, Ok(n) => captured.push(&hide_a.push(&a[..n])) }
                    }
                    n = async { match err.as_mut() { Some(e) => e.read(&mut b).await, None => Ok(0) } }, if b_open => {
                        match n { Ok(0) | Err(_) => b_open = false, Ok(n) => captured.push(&hide_b.push(&b[..n])) }
                    }
                }
            }
        };
        let (status, timed_out) = match tokio::time::timeout(limit, async {
            read_all.await;
            child.wait().await
        })
        .await
        {
            Ok(status) => {
                group.ended();
                (status.ok(), false)
            }
            Err(_) => {
                drop(group);
                (None, true)
            }
        };
        captured.push(&hide_a.finish(timed_out));
        captured.push(&hide_b.finish(timed_out));
        let mut text = captured.text();
        // What was fed in never reaches the model, whatever the command made of it (a line break past it aside).
        if let Some(fed) = feed.map(String::from_utf8_lossy) {
            let fed = fed.trim_end_matches(['\r', '\n']);
            if fed.chars().count() >= 4 && text.contains(fed) {
                text = text.replace(fed, "********");
            }
        }
        let text = text.trim_end();
        let shown = cut_command(text, SHOWN);
        // Cut here (by its count, as `cut_command` decides, never by a length the cut text may have by chance), or
        // past what the model reads of one result with its head: the whole goes aside with the result, and the
        // model's view of it, of the whole, lists the lines it leaves out that look like errors.
        let n = text.chars().count();
        let whole = |head: &str| {
            (n > SHOWN || head.chars().count() + 1 + n > ctx.result_chars).then(|| format!("{head}\n{text}"))
        };
        if timed_out {
            let head = format!(
                "Stopped after {} s (its limit). Give a longer timeout (at most 600), or run it in parts.",
                limit.as_secs()
            );
            let mut o = Output::error(format!("{head}\n{shown}"));
            o.whole = whole(&head);
            return Some(o);
        }
        let code = status.and_then(|s| s.code());
        if crate::sandbox::never_ran(sandboxed, code, text) {
            return None;
        }
        let head = exit_head(code);
        let mut body = if shown.is_empty() { "(no output)".to_string() } else { shown };
        // sudo hidden in an ordinary command (a script, a variable) refused for no_new_privs: what to do instead.
        if !ctx.as_root && code != Some(0) && text.to_ascii_lowercase().contains("no new privileges") {
            body.push('\n');
            body.push_str(NOT_ROOT_HERE);
        }
        // A step's check, when it is one: the plan records how it went.
        ctx.plan.ran(command, code == Some(0), &body);
        let o = format!("{head}\n{body}");
        let mut o = if code == Some(0) { Output::ok(o) } else { Output::error(o) };
        o.whole = whole(&head);
        Some(o)
    }
}

/// What the model is told when something an ordinary command ran tried to gain root.
pub const NOT_ROOT_HERE: &str = "(Nothing an ordinary command runs can gain root here. To run something as root, give the sudo command line itself to run_shell, which asks the person; or ask them to run it in a terminal.)";

/// A command the person did not allow to run as root, made so that nothing it runs can gain root, whatever its text
/// hides from the question's reading of it (`$'\x73udo'`, a glob, a variable, a script): it runs with Linux's
/// no_new_privs, so a setuid sudo, su, doas or pkexec (or a program with file capabilities) has the person's rights
/// alone. A sandbox that is a setuid program itself (an old bubblewrap) is left to set it on what it runs, as
/// bubblewrap always does: it would not start with it set. Elsewhere than Linux it does nothing.
pub fn ordinary(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let program = std::path::Path::new(cmd.get_program());
        if program.is_absolute() && std::fs::metadata(program).is_ok_and(|m| m.permissions().mode() & 0o4000 != 0) {
            return;
        }
    }
    ca_pty::no_new_privs(cmd);
}

/// A command as a job of its own.
async fn start_job(command: &str, background: bool, ctx: &Context) -> Output {
    let Some(jobs) = &ctx.jobs else {
        return Output::error(
            "This run ends with its answer, so it cannot keep a command running: run it with a time limit (timeout, at most 600 s), or in parts.",
        );
    };
    let (shell, mut flags) = shell_for(ctx.shell.as_deref());
    flags.push(command.to_string());
    let named = shell.clone();
    jobs.hide_with(&ctx.secrets);
    let made = {
        let ctx = ctx.clone();
        move || ctx.command(&shell, &flags)
    };
    let id = match jobs.start_made(command, made, ctx.workspace.cwd(), HIDDEN_VARS, background, &ctx.owner) {
        Ok(id) => id,
        Err(e) => return Output::error(format!("{named} could not start: {e}")),
    };
    if background {
        // Its first output: where it listens, or why it failed.
        let ended = jobs.wait(id, Duration::from_secs(3)).await;
        let out = jobs.output(id, 4_000).unwrap_or_default();
        let state = match jobs.info(id) {
            Some(i) if ended => format!(
                "{JOB}{id} ended already, with exit code {}.",
                i.exit.map(|c| c.to_string()).unwrap_or_else(|| "none".into())
            ),
            _ => format!("{JOB}{id} runs in the background until stopped (stop_command with job {id})."),
        };
        return Output::ok(format!(
            "{state} Its first output:\n{}",
            if out.trim().is_empty() { "(none yet)" } else { out.trim_end() }
        ));
    }
    Output::ok(format!(
        "{JOB}{id} runs with no time limit. You are told when it ends, with its exit code and the end of its output, and carry on then; meanwhile go on with other work, or end your answer. command_output with job {id} reads its latest output."
    ))
}

pub struct CommandOutput;

#[async_trait::async_trait]
impl Tool for CommandOutput {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "command_output".into(),
            description: "The state and the latest output of a command run with no time limit or in the background; with wait, waits for it to end (10 minutes at most).".into(),
            parameters: json!({"type": "object", "properties": {"job": {"type": "integer"}, "wait": {"type": "boolean"}}, "required": ["job"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        format!("job {}", arg_u64(args, "job").unwrap_or(0))
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let Some(jobs) = &ctx.jobs else { return Output::error("No command runs with no time limit in this run.") };
        let id = arg_u64(&args, "job").unwrap_or(0) as u32;
        if crate::arg_bool(&args, "wait") {
            jobs.wait(id, Duration::from_secs(600)).await;
        }
        let Some(i) = jobs.info(id) else { return Output::error(format!("There is no job {id}.")) };
        let state = if i.running {
            "running".to_string()
        } else {
            format!("ended, exit code {}", i.exit.map(|c| c.to_string()).unwrap_or_else(|| "none (stopped)".into()))
        };
        let mut text = format!(
            "{JOB}{id} ({}): {state}.\n{}",
            i.command,
            cut_middle(jobs.output(id, 30_000).unwrap_or_default().trim_end(), SHOWN)
        );
        // The hosts refused since it began: of other commands' too, where some ran beside it.
        let hosts = ctx.sandbox.as_deref().and_then(|s| s.hosts.as_deref());
        if let Some(note) = hosts.and_then(|h| h.note(&h.since_ms(i.started_ms))) {
            text.push('\n');
            text.push_str(&note);
        }
        Output::ok(text)
    }
}

pub struct StopCommand;

#[async_trait::async_trait]
impl Tool for StopCommand {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "stop_command".into(),
            description: "Stops a command run with no time limit or in the background, with what it started. It always asks the person first.".into(),
            parameters: json!({"type": "object", "properties": {"job": {"type": "integer"}}, "required": ["job"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    fn subject(&self, args: &Value) -> String {
        format!("job {}", arg_u64(args, "job").unwrap_or(0))
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let Some(jobs) = &ctx.jobs else { return Output::error("No command runs with no time limit in this run.") };
        let id = arg_u64(&args, "job").unwrap_or(0) as u32;
        if jobs.stop(id) {
            Output::ok(format!("{JOB}{id} was stopped."))
        } else {
            Output::error(format!("{JOB}{id} is not running."))
        }
    }
}

/// A running command's process group, stopped whole when this is dropped: on its time limit, or when the turn is
/// stopped and its future dropped, where tokio's `kill_on_drop` reaches only the shell and not what the shell started.
/// In bubblewrap the command is a session of its own, so this stops bubblewrap, and its process namespace the rest. On
/// Windows, where there is no group, the shell's tree is ended while the shell still runs, so the tree can be found.
struct Group(Option<u32>);

impl Group {
    /// The command ended by itself: its process id may now be another's, so nothing is stopped.
    fn ended(mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        crate::jobs::kill_group(self.0.take());
    }
}

#[cfg(test)]
#[test]
fn every_providers_key_is_hidden_from_commands() {
    for k in ca_llm::providers::KNOWN {
        assert!(HIDDEN_VARS.contains(&k.key_env), "{}", k.key_env);
    }
    assert!(HIDDEN_VARS.contains(&"ARENA_API_KEY"));
}

/// The faces read how a command ended and what a job is from these words: they stay exactly so.
#[cfg(test)]
#[test]
fn the_words_the_faces_read_stay_as_they_are() {
    assert_eq!(EXIT_CODE, "Exit code ");
    assert_eq!(JOB, "Job ");
    assert_eq!(exit_head(Some(0)), "Exit code 0");
    assert_eq!(exit_head(Some(3)), "Exit code 3");
    assert_eq!(exit_head(Some(137)), "Exit code 137: killed (SIGKILL), often for running out of memory");
    assert_eq!(exit_head(None), "Ended by a signal");
}

#[cfg(test)]
#[test]
fn an_output_is_kept_by_its_start_and_its_end_within_bounds() {
    let mut c = Captured::default();
    c.push(b"first\n");
    assert_eq!(c.text(), "first\n");
    let mut line = vec![b'x'; 1023];
    line.push(b'\n');
    for _ in 0..6 * 1024 {
        c.push(&line);
    }
    c.push(b"last\n");
    assert_eq!(c.head.len(), HEAD_BYTES);
    assert_eq!(c.tail.len(), TAIL_BYTES);
    let skipped = 6 + 6 * 1024 * 1024 + 5 - HEAD_BYTES - TAIL_BYTES;
    assert_eq!(c.skipped, skipped as u64);
    let t = c.text();
    assert!(t.starts_with("first\nxxx") && t.ends_with("x\nlast\n"));
    assert!(t.contains(&format!("\n… {skipped} bytes of output not kept here …\n")));
    // Nothing left out: a character across the start's end is read whole.
    let mut c = Captured::default();
    c.push(&vec![b'a'; HEAD_BYTES - 1]);
    c.push("é!".as_bytes());
    assert!(c.text().ends_with("aé!") && !c.text().contains('\u{FFFD}'));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testing::context;

    /// For a socket that went just then no command fails, nor a job; and the next start is the last.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_command_whose_sandbox_could_not_be_made_is_started_once_more() {
        use crate::sandbox::fake::{sandbox_that_fails_once, starts};
        use std::sync::Arc;
        let (_d, mut ctx) = context();
        ctx.jobs = Some(Arc::default());
        for args in [json!({"command": "echo ran"}), json!({"command": "echo ran", "no_time_limit": true})] {
            let d = tempfile::tempdir().expect("temp");
            ctx.sandbox = Some(Arc::new(sandbox_that_fails_once(d.path())));
            let mut ended = ctx.jobs.as_ref().expect("jobs").listen();
            let o = RunShell.run(args.clone(), &ctx).await;
            if args["no_time_limit"] == true {
                let e = tokio::time::timeout(Duration::from_secs(60), ended.recv()).await.expect("in time");
                let e = e.expect("told");
                assert_eq!((e.exit, e.tail.as_str()), (Some(0), "ran\n"));
                let book = ctx.jobs.as_ref().expect("jobs");
                assert_eq!(book.list().len(), 1, "one job, whatever its starts");
            } else {
                assert_eq!(o.text, "Exit code 0\nran");
            }
            assert_eq!(starts(d.path()), 2, "{args}");
        }
        // Where sockets go at one start after the other it is started again, and not without end: what the last
        // start says is told then, and the command never ran.
        use crate::sandbox::{STARTS, fake::sandbox_that_fails};
        for (times, right) in [(STARTS - 1, "Exit code 0\nran"), (STARTS, "Exit code 1\nbwrap: Can't create file at ")]
        {
            for args in [json!({"command": "echo ran"}), json!({"command": "echo ran", "no_time_limit": true})] {
                let d = tempfile::tempdir().expect("temp");
                ctx.sandbox = Some(Arc::new(sandbox_that_fails(d.path(), times)));
                let mut ended = ctx.jobs.as_ref().expect("jobs").listen();
                let o = RunShell.run(args.clone(), &ctx).await;
                let said = if args["no_time_limit"] == true {
                    let e = tokio::time::timeout(Duration::from_secs(60), ended.recv()).await.expect("in time");
                    let e = e.expect("told");
                    format!("Exit code {}\n{}", e.exit.unwrap_or(-1), e.tail.trim_end())
                } else {
                    o.text
                };
                assert!(said.starts_with(right), "{times} {args}: {said}");
                assert_eq!(starts(d.path()), STARTS, "{times} {args}");
            }
        }
        // One that ran and failed is not run again.
        let d = tempfile::tempdir().expect("temp");
        ctx.sandbox = Some(Arc::new(sandbox_that_fails_once(d.path())));
        std::fs::remove_file(d.path().join("gone0.sock")).expect("gone before");
        let o = RunShell.run(json!({"command": "echo 'bwrap: no' >&2; exit 1"}), &ctx).await;
        assert!(o.text.starts_with("Exit code 1"), "{}", o.text);
        assert_eq!(starts(d.path()), 1);
    }

    #[tokio::test]
    async fn a_long_output_keeps_its_end_and_goes_aside_whole_while_the_model_reads_part() {
        let (_d, ctx) = context();
        let o = RunShell.run(json!({"command": "seq -f %.0f 1 3000000"}), &ctx).await;
        assert!(o.text.starts_with("Exit code 0\n1\n2\n") && o.text.ends_with("\n3000000"), "the last line kept");
        assert!(o.text.chars().count() <= SHOWN + 200, "{}", o.text.chars().count());
        let whole = o.whole.expect("kept whole apart");
        assert!(whole.starts_with("Exit code 0\n1\n2\n") && whole.ends_with("\n2999999\n3000000"));
        assert!(whole.len() <= HEAD_BYTES + TAIL_BYTES + 200, "bounded: {}", whole.len());
        assert!(whole.contains(" bytes of output not kept here …\n"));
        // Under the bound, all of it: the middle the model's part leaves out.
        let o = RunShell.run(json!({"command": "seq 1 20000"}), &ctx).await;
        let whole = o.whole.expect("kept whole apart");
        assert!(whole.contains("\n10000\n") && !o.text.contains("\n10000\n"));
        assert_eq!(
            whole,
            format!("Exit code 0\n{}", (1..=20000).map(|i| i.to_string()).collect::<Vec<_>>().join("\n"))
        );
        // A short one is only its text.
        assert_eq!(RunShell.run(json!({"command": "echo hi"}), &ctx).await.whole, None);
    }

    #[tokio::test]
    async fn an_output_past_the_result_budget_goes_aside_whole_whatever_its_cut_texts_length() {
        let (d, ctx) = context();
        // Between the result budget and what a command shows: shown whole, and kept whole for its view's error list.
        let o = RunShell.run(json!({"command": "seq 1 4000"}), &ctx).await;
        assert!(o.text.chars().count() > ctx.result_chars && o.text.chars().count() < SHOWN);
        assert_eq!(o.whole.as_deref(), Some(o.text.as_str()));
        // Within the budget by its own text, past it with its head: kept whole too, as the turn counts it.
        let mut small = ctx.clone();
        small.result_chars = 100;
        let o = RunShell.run(json!({"command": "printf '%095d' 0"}), &small).await;
        assert_eq!(o.text.chars().count(), "Exit code 0\n".len() + 95);
        assert_eq!(o.whole.as_deref(), Some(o.text.as_str()));
        let o = RunShell.run(json!({"command": "printf '%088d' 0"}), &small).await;
        assert_eq!((o.text.chars().count(), o.whole), (100, None), "within it, with its head");
        // Past what a command shows, an output whose cut text has its own length by chance (its middle all lines
        // that look like errors) is still cut, and kept whole.
        let errors = vec![format!("error: {}", "x".repeat(283)); 20].join("\n");
        let text = (0..1_500)
            .find_map(|filler| {
                let t = format!("{}\n{}\n{errors}\n{}", "a".repeat(12_000), "y".repeat(filler), "b".repeat(12_000));
                (t.len() > SHOWN && cut_command(&t, SHOWN).len() == t.len()).then_some(t)
            })
            .expect("an output whose cut text is as long as it");
        std::fs::write(d.path().join("out.txt"), &text).expect("write");
        let o = RunShell.run(json!({"command": "cat out.txt"}), &ctx).await;
        assert_ne!(o.text, format!("Exit code 0\n{text}"), "cut");
        assert_eq!(o.whole, Some(format!("Exit code 0\n{text}")));
    }

    /// What a command shows of a long output lists a failed test, not the passes with error words in their names.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_long_outputs_cut_lists_a_failed_test_before_passes() {
        let d = tempfile::tempdir().expect("temp");
        let ws = crate::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = Context::new(std::sync::Arc::new(ws), None, Duration::from_secs(30));
        let passes = "test parse_error ... ok\n".repeat(1_000);
        std::fs::write(d.path().join("out.txt"), format!("{passes}test t ... FAILED\n{passes}")).expect("write");
        let o = RunShell.run(json!({"command": "cat out.txt"}), &ctx).await;
        assert!(o.text.contains(": test t ... FAILED"), "{}", o.text);
        assert!(!o.text.contains(": test parse_error ... ok"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_command_stopped_at_its_limit_gives_what_it_wrote() {
        let (_d, ctx) = context();
        let o = RunShell.run(json!({"command": "seq 1 50000; sleep 30", "timeout": 3}), &ctx).await;
        assert!(o.is_error);
        assert!(o.text.starts_with("Stopped after 3 s (its limit)"), "{}", &o.text[..100]);
        assert!(
            o.text.contains("\n1\n2\n") && o.text.ends_with("\n50000"),
            "its last lines: {}",
            &o.text[o.text.len() - 50..]
        );
        let whole = o.whole.expect("kept whole apart");
        assert!(whole.starts_with("Stopped after 3 s") && whole.contains("\n25000\n") && whole.ends_with("\n50000"));
    }

    #[tokio::test]
    async fn the_jobs_words_stay_as_they_are() {
        let (_d, mut ctx) = context();
        ctx.jobs = Some(std::sync::Arc::default());
        let o = RunShell.run(json!({"command": "echo hi", "no_time_limit": true}), &ctx).await;
        assert_eq!(
            o.text,
            "Job 1 runs with no time limit. You are told when it ends, with its exit code and the end of its output, and carry on then; meanwhile go on with other work, or end your answer. command_output with job 1 reads its latest output."
        );
        let o = CommandOutput.run(json!({"job": 1, "wait": true}), &ctx).await;
        assert_eq!(o.text, "Job 1 (echo hi): ended, exit code 0.\nhi");
        assert_eq!(StopCommand.run(json!({"job": 1}), &ctx).await.text, "Job 1 is not running.");
        let o = RunShell.run(json!({"command": "echo up", "background": true}), &ctx).await;
        assert_eq!(o.text, "Job 2 ended already, with exit code 0. Its first output:\nup");
        let o = RunShell.run(json!({"command": "sleep 30", "background": true}), &ctx).await;
        assert_eq!(
            o.text,
            "Job 3 runs in the background until stopped (stop_command with job 3). Its first output:\n(none yet)"
        );
        assert_eq!(StopCommand.run(json!({"job": 3}), &ctx).await.text, "Job 3 was stopped.");
    }

    /// Whether a process's status (`/proc/…/status`) says it runs with no_new_privs.
    #[cfg(target_os = "linux")]
    fn no_new_privs(status: &str) -> bool {
        status.lines().any(|l| l.starts_with("NoNewPrivs:") && l.trim_end().ends_with('1'))
    }

    /// The canary: whatever its text hides (`$'\x73udo'`, a glob, a variable, a script), an ordinary command and all
    /// it starts run with no_new_privs, so no setuid sudo, su, doas or pkexec can make it root; a job too. Only a
    /// command the person allowed as root runs without it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_ordinary_command_cannot_gain_root_whatever_its_text_and_one_allowed_as_root_can() {
        let (_d, mut ctx) = context();
        let hidden = r#"s=$'\x73udo'; p=/usr/bin/su?o; sh -c 'grep NoNewPrivs /proc/$$/status'"#;
        let o = RunShell.run(json!({"command": hidden}), &ctx).await;
        assert!(no_new_privs(&o.text), "{}", o.text);
        ctx.jobs = Some(std::sync::Arc::default());
        RunShell.run(json!({"command": "grep NoNewPrivs /proc/self/status", "no_time_limit": true}), &ctx).await;
        let o = CommandOutput.run(json!({"job": 1, "wait": true}), &ctx).await;
        assert!(no_new_privs(&o.text), "{}", o.text);
        // Allowed as root (no sudo named: run as it is), it is as this process is.
        let here = std::fs::read_to_string("/proc/self/status").expect("status");
        ctx.as_root = true;
        let o = RunShell.run(json!({"command": "grep NoNewPrivs /proc/self/status"}), &ctx).await;
        assert_eq!(no_new_privs(&o.text), no_new_privs(&here), "{}", o.text);
    }

    #[tokio::test]
    async fn a_sudo_refused_for_no_new_privileges_says_how_to_ask_for_root() {
        let (_d, ctx) = context();
        let said = r#"echo 'sudo: The "no new privileges" flag is set, which prevents sudo from running as root.' >&2; exit 1"#;
        let o = RunShell.run(json!({"command": said}), &ctx).await;
        assert!(o.is_error && o.text.ends_with(NOT_ROOT_HERE), "{}", o.text);
        let o = RunShell.run(json!({"command": "exit 1"}), &ctx).await;
        assert!(!o.text.contains(NOT_ROOT_HERE), "{}", o.text);
    }

    #[tokio::test]
    async fn output_and_exit_code() {
        let (_d, ctx) = context();
        let o = RunShell.run(json!({"command": "echo hi; echo oops >&2; exit 3"}), &ctx).await;
        assert!(o.is_error);
        assert!(o.text.starts_with("Exit code 3\n"), "{}", o.text);
        assert!(o.text.contains("hi") && o.text.contains("oops"));
    }

    #[tokio::test]
    async fn runs_in_the_working_directory() {
        let (d, ctx) = context();
        let o = RunShell.run(json!({"command": "pwd"}), &ctx).await;
        let real = std::fs::canonicalize(d.path()).expect("canon");
        assert!(o.text.contains(&real.display().to_string()), "{}", o.text);
    }

    #[tokio::test]
    async fn a_command_past_its_limit_is_stopped_with_what_it_started() {
        let (_d, ctx) = context();
        let started = std::time::Instant::now();
        let o = RunShell.run(json!({"command": "sleep 30 & sleep 30", "timeout": 1}), &ctx).await;
        assert!(o.is_error);
        assert!(o.text.starts_with("Stopped after 1 s"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// The command as Stop leaves it: its future dropped while it runs. Each process it started holds the writing end
    /// of a named pipe, so the pipe reads to its end only once all of them are gone.
    #[cfg(target_os = "linux")]
    async fn stopped_whole(dir: &std::path::Path, ctx: &Context) {
        use std::io::{BufRead, Read};
        let fifo = dir.join(format!("held-{}", ctx.sandbox.is_some()));
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        let command = format!("exec 9>'{}'; sleep 100 & sleep 100 & echo up >&9; wait", fifo.display());
        let (up_tx, up_rx) = tokio::sync::oneshot::channel();
        let (end_tx, end_rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let mut r = std::io::BufReader::new(std::fs::File::open(&fifo).expect("fifo"));
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let _ = up_tx.send(line);
            let _ = r.read_to_end(&mut Vec::new());
            let _ = end_tx.send(());
        });
        tokio::select! {
            o = RunShell.run(json!({"command": command, "timeout": 600}), ctx) => panic!("it ended: {}", o.text),
            line = up_rx => assert_eq!(line.expect("up"), "up\n"),
        }
        let ended = tokio::time::timeout(Duration::from_secs(20), end_rx).await;
        assert!(ended.is_ok(), "what it started still runs (sandboxed: {})", ctx.sandbox.is_some());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stopped_command_stops_with_what_it_started() {
        let (d, mut ctx) = context();
        stopped_whole(d.path(), &ctx).await;
        // In bubblewrap too, where this machine can make one: there the command is a session of its own.
        if let Ok(kind) = crate::sandbox::find() {
            let work = std::fs::canonicalize(d.path()).expect("canon");
            ctx.sandbox = Some(std::sync::Arc::new(crate::sandbox::Sandbox {
                kind,
                network: false,
                hosts: None,
                writable: vec![work.clone()],
                read_only: vec![],
                hidden: vec![],
                engine: None,
            }));
            // By its real path: its private /tmp has no link that leads there, as macOS' /var would be one.
            stopped_whole(&work, &ctx).await;
        }
    }

    #[test]
    fn signals_are_named() {
        assert_eq!(signal_words(137), Some("killed (SIGKILL), often for running out of memory"));
        assert_eq!(signal_words(1), None);
    }
}

#[cfg(all(test, unix))]
mod secret_tests {
    use super::*;

    const TOKEN: [&str; 2] = ["ghp_R7tQ2mZx", "9KpL4vNc8WsB1dYf6HgJ3uTa5EoI"];

    #[tokio::test]
    async fn a_secret_in_a_commands_output_is_hidden_in_what_is_shown_and_in_what_is_kept_whole() {
        let (_d, ctx) = crate::testing::context();
        let [a, b] = TOKEN;
        // Past what is shown and past what is kept: the token lies where the start ends, in both.
        for fill in [SHOWN / 2 - 40, HEAD_BYTES - 14] {
            let script = format!(
                "head -c {fill} /dev/zero | tr '\\0' '.'; echo ' {a}''{b}'; head -c 600000 /dev/zero | tr '\\0' '.'"
            );
            let o = RunShell.run(json!({"command": script}), &ctx).await;
            let whole = o.whole.expect("kept whole");
            assert!(!o.text.contains(&a[4..]) && !o.text.contains(b));
            assert!(whole.contains("[secret ") && !whole.contains(&a[4..]) && !whole.contains(b));
        }
    }

    #[tokio::test]
    async fn a_command_stopped_within_a_secret_shows_nothing_of_it() {
        let (_d, ctx) = crate::testing::context();
        let [a, _] = TOKEN;
        let o = RunShell.run(json!({"command": format!("printf 'x {a}'; sleep 30"), "timeout": 1}), &ctx).await;
        assert!(o.text.contains("x [secret hidden: GitHub token]") && !o.text.contains(a), "{}", o.text);
        ctx.secrets.set(false);
        let o = RunShell.run(json!({"command": format!("printf 'x {a}'")}), &ctx).await;
        assert!(o.text.contains(a), "{}", o.text);
    }
}
