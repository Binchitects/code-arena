//! What a schedule does after a run ends: run another schedule or a prompt, write the answer to a file, tell the
//! person on the desktop, or post to a webhook. Each is `WHEN:KIND:ARGUMENT`: `success:run:other`, `failure:prompt:Say
//! what broke`, `always:write:out/answer.md`, `failure:notify`, `success:webhook:https://hooks.example.com/x`.
//!
//! They follow a run that ended (`ok`, or failed after its last try); a dry run, a run that was stopped or interrupted
//! or one that waits for a decision starts none. Each says how it went in the run's record (`then`) and in its log. A
//! chain of runs is never longer than [`DEPTH`], and a schedule never runs itself: `a` that runs `b` that runs `a`
//! stops at the second `a`.
//!
//! The webhook is a POST of one small JSON object (the schedule, the outcome, the summary line, when) to the address
//! the person wrote. It is sent only when the person's permission rules let `web_fetch` reach that host without asking
//! (`web_fetch(domain:example.com)` under `permissions.allow`): nobody is there to ask, so a host that would ask is
//! not called, and the run says so. A host that is this machine or its network is not called either. The answer of
//! the model and the prompt are never sent.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// The most schedules one run may start after itself, one after another.
pub const DEPTH: usize = 3;

/// How long an action's own prompt may run (seconds).
const PROMPT_SECS: u64 = 1800;

/// How long a webhook is waited for.
const HOOK_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum On {
    #[default]
    Success,
    Failure,
    Always,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Runs the schedule named in the argument.
    #[default]
    Run,
    /// Runs the argument as a prompt, in the folder and the mode of the schedule, told how the run went.
    Prompt,
    /// Writes the run's answer to the file named, inside the schedule's folder.
    Write,
    /// A message on the desktop (`notify-send`, `osascript`): the argument is left out or is the title.
    Notify,
    /// POSTs to the address.
    Webhook,
    /// Opens a draft pull request for the folder's branch through the person's own installed hosting CLI (`gh`, `glab`):
    /// the argument is left out or is the title.
    Pr,
    /// Posts the run's summary and answer to a chat in Arena, in the project the folder's chats are in.
    Chat,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    #[serde(default)]
    pub on: On,
    #[serde(rename = "do", default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arg: String,
}

impl Action {
    /// `WHEN:KIND[:ARGUMENT]`; why not when it is not one.
    pub fn parse(text: &str) -> Result<Action, String> {
        let mut parts = text.trim().splitn(3, ':');
        let (on, kind, arg) =
            (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or("").trim());
        let on = match on {
            "success" => On::Success,
            "failure" => On::Failure,
            "always" => On::Always,
            _ => return Err(format!("an action begins with success:, failure: or always:, not {text:?}")),
        };
        let kind = match kind {
            "run" => Kind::Run,
            "prompt" => Kind::Prompt,
            "write" => Kind::Write,
            "notify" => Kind::Notify,
            "webhook" => Kind::Webhook,
            "pr" => Kind::Pr,
            "chat" => Kind::Chat,
            _ => {
                return Err(format!(
                    "the action after it is run, prompt, write, notify, webhook, pr or chat, not {text:?}"
                ));
            }
        };
        let a = Action { on, kind, arg: arg.to_string() };
        a.checked()?;
        Ok(a)
    }

    /// As `parse` reads it.
    pub fn text(&self) -> String {
        let on = match self.on {
            On::Success => "success",
            On::Failure => "failure",
            On::Always => "always",
            On::Unknown => "?",
        };
        let kind = match self.kind {
            Kind::Run => "run",
            Kind::Prompt => "prompt",
            Kind::Write => "write",
            Kind::Notify => "notify",
            Kind::Webhook => "webhook",
            Kind::Pr => "pr",
            Kind::Chat => "chat",
            Kind::Unknown => "?",
        };
        if self.arg.is_empty() { format!("{on}:{kind}") } else { format!("{on}:{kind}:{}", self.arg) }
    }

    /// Why it cannot be (an argument it needs is missing or is not allowed).
    pub fn checked(&self) -> Result<(), String> {
        if self.on == On::Unknown || self.kind == Kind::Unknown {
            return Err("an action of a newer Code Arena".into());
        }
        match self.kind {
            Kind::Run if self.arg.is_empty() => Err("run needs the name of a schedule".into()),
            Kind::Prompt if self.arg.is_empty() => Err("prompt needs its words".into()),
            Kind::Write => inside(&self.arg).map(drop),
            Kind::Webhook => webhook_host(&self.arg).map(drop),
            _ => Ok(()),
        }
    }

    /// In words, for lists.
    pub fn words(&self) -> String {
        let when = match self.on {
            On::Success => "when it succeeds",
            On::Failure => "when it fails",
            On::Always => "when it ends",
            On::Unknown => "?",
        };
        let what = match self.kind {
            Kind::Run => format!("run {}", self.arg),
            Kind::Prompt => format!("ask \"{}\"", self.arg.chars().take(40).collect::<String>()),
            Kind::Write => format!("write the answer to {}", self.arg),
            Kind::Notify => "tell me on the desktop".into(),
            Kind::Webhook => format!("post to {}", webhook_host(&self.arg).unwrap_or_default()),
            Kind::Pr => "open a draft pull request".into(),
            Kind::Chat => "post to a chat in Arena".into(),
            Kind::Unknown => "?".into(),
        };
        format!("{when}, {what}")
    }
}

/// What marks a schedule in the file as one a 2.0 program must leave alone (see `schedules::json`).
const MARK: &str = "needs code-arena 2.1";

/// The mark as it is written: an action no 2.0 program knows, so that it does not run the schedule without the 2.1
/// settings (a tool list, calendar, power and idle conditions) it cannot hold to.
pub fn mark() -> serde_json::Value {
    serde_json::json!({"on": "always", "do": "needs-newer", "arg": MARK})
}

impl Action {
    /// Whether this is [`mark`] as it was read back.
    pub fn is_mark(&self) -> bool {
        self.kind == Kind::Unknown && self.arg == MARK
    }
}

/// A file name inside the folder: relative, no `..`.
fn inside(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path.trim());
    if path.trim().is_empty() {
        return Err("write needs a file name".into());
    }
    if p.is_absolute()
        || p.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_) | Component::RootDir))
    {
        return Err(
            "the file is written inside the schedule's folder: a name like notes/answer.md, without .. or a drive"
                .into(),
        );
    }
    Ok(p.to_path_buf())
}

/// The host of a webhook's address; why not when it is not an http(s) address with one.
pub fn webhook_host(address: &str) -> Result<String, String> {
    let url = url::Url::parse(address.trim()).map_err(|_| format!("{address:?} is not an address"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("a webhook is an http or https address".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("a webhook address has no user or password in it (a secret does not belong in a schedule)".into());
    }
    url.host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| "the address has no host".to_string())
}

// The schedules a chain of actions is part of: the thread's own.
thread_local! {
    static CHAIN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What an action is told of the run it follows.
pub struct After<'a> {
    pub config: &'a Path,
    pub exe: &'a Path,
    pub schedule: &'a super::Schedule,
    pub run: &'a super::Run,
}

/// Whether the action follows a run that ended like this.
fn wanted(on: On, o: super::Outcome) -> bool {
    match o {
        super::Outcome::Ok => matches!(on, On::Success | On::Always),
        super::Outcome::Failed { .. } | super::Outcome::Denied => matches!(on, On::Failure | On::Always),
        _ => false,
    }
}

/// Does what the schedule's actions say for a run that ended; each line says what came of one. A run that does not
/// start any (a dry run, one stopped) gives none.
pub fn perform(a: &After<'_>) -> Vec<String> {
    let mut said = Vec::new();
    if a.run.dry {
        return said;
    }
    for action in a.schedule.ext.actions.iter().filter(|x| wanted(x.on, a.run.outcome)) {
        let line = match one(action, a) {
            Ok(done) => format!("{}: {done}", action.text()),
            Err(why) => format!("{}: not done: {why}", action.text()),
        };
        said.push(line);
    }
    said
}

fn one(action: &Action, a: &After<'_>) -> Result<String, String> {
    action.checked()?;
    let summary = a.run.stats.as_ref().map(|s| s.summary.clone()).unwrap_or_default();
    match action.kind {
        Kind::Run => run_other(a, &action.arg),
        Kind::Prompt => ask(a, &action.arg, &summary),
        Kind::Write => write_answer(a, &action.arg),
        Kind::Notify => notify(&a.schedule.name, a.run, &action.arg, &summary),
        Kind::Webhook => hook(a, &action.arg, &summary),
        Kind::Pr => draft_pr(a, &action.arg, &summary),
        Kind::Chat => chat(a, &summary),
        Kind::Unknown => Err("an action of a newer Code Arena".into()),
    }
}

fn run_other(a: &After<'_>, target: &str) -> Result<String, String> {
    let depth = CHAIN.with(|c| c.borrow().len());
    let chain_has = CHAIN.with(|c| c.borrow().iter().any(|n| n == target));
    if target == a.schedule.name || chain_has {
        return Err(format!("{target} is already part of this chain: a schedule is not run by its own run"));
    }
    if depth >= DEPTH {
        return Err(format!("{DEPTH} schedules have followed one another already: that is where a chain stops"));
    }
    let all = super::load(a.config).map_err(|e| format!("{e:#}"))?;
    if !all.iter().any(|s| s.name == target) {
        return Err(format!("there is no schedule {target}"));
    }
    CHAIN.with(|c| c.borrow_mut().push(a.schedule.name.clone()));
    let result = super::run(a.config, a.exe, target, super::When::Now, || {});
    CHAIN.with(|c| {
        c.borrow_mut().pop();
    });
    match result {
        Ok(Some(r)) => Ok(format!("ran {target}: {}", r.words(super::now()))),
        Ok(None) => Err(format!("{target} runs now already")),
        Err(e) => Err(format!("{e:#}")),
    }
}

fn ask(a: &After<'_>, prompt: &str, summary: &str) -> Result<String, String> {
    let told = format!(
        "{prompt}\n\n(This follows the schedule {}, whose run {}. Its summary: {summary})",
        a.schedule.name,
        a.run.words(super::now())
    );
    let folder = a.run.folder.as_ref().unwrap_or(&a.schedule.folder);
    let log = std::fs::OpenOptions::new().append(true).create(true).open(&a.run.log).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(a.exe);
    if !a.run.tools.is_empty() {
        cmd.arg("--only-tools").arg(a.run.tools.join(","));
    }
    cmd.arg("-C")
        .arg(folder)
        .arg("--mode")
        .arg(a.run.mode.as_deref().unwrap_or(&a.schedule.mode))
        .arg("-p")
        .arg(told)
        .arg("--max-seconds")
        .arg(PROMPT_SECS.to_string())
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    let st = cmd.status().map_err(|e| format!("it did not start ({e})"))?;
    if st.success() {
        Ok("asked, its words are in the run's output".into())
    } else {
        Err(format!("it ended with {st}"))
    }
}

fn write_answer(a: &After<'_>, file: &str) -> Result<String, String> {
    let Some(answer) = a.run.answer.as_deref().filter(|t| !t.trim().is_empty()) else {
        return Err("the run gave no answer to write".into());
    };
    let rel = inside(file)?;
    let folder = a.run.folder.as_ref().unwrap_or(&a.schedule.folder);
    let target = folder.join(&rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        // A link in the way must not lead out of the folder.
        let (real, root) = (
            std::fs::canonicalize(parent).map_err(|e| e.to_string())?,
            std::fs::canonicalize(folder).map_err(|e| e.to_string())?,
        );
        if !real.starts_with(&root) {
            return Err("that file would be outside the schedule's folder".into());
        }
    }
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("that name is a link: it is not written through".into());
    }
    std::fs::write(&target, answer).map_err(|e| e.to_string())?;
    Ok(format!("wrote {}", rel.display()))
}

/// The one line the desktop's message says.
fn message(name: &str, run: &super::Run, summary: &str) -> (String, String) {
    let state = run.words(super::now());
    (format!("Code Arena: {name} {state}"), summary.chars().take(200).collect())
}

fn notify(name: &str, run: &super::Run, title: &str, summary: &str) -> Result<String, String> {
    let (default_title, body) = message(name, run, summary);
    let title = if title.trim().is_empty() { default_title } else { title.trim().chars().take(100).collect() };
    let (program, args): (&str, Vec<String>) = if cfg!(target_os = "macos") {
        let q = |t: &str| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""));
        ("osascript", vec!["-e".into(), format!("display notification {} with title {}", q(&body), q(&title))])
    } else if cfg!(windows) {
        return Err("no desktop message tool is used on Windows".into());
    } else {
        ("notify-send", vec!["--".into(), title, body])
    };
    match Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status() {
        Ok(st) if st.success() => Ok("told on the desktop".into()),
        Ok(st) => Err(format!("{program} ended with {st}")),
        Err(_) => Err(format!("{program} is not here")),
    }
}

/// Whether the person's permission rules let a host be reached without asking.
pub fn host_allowed(config: &Path, host: &str) -> Result<(), String> {
    use ca_agent::policy::{Decision, Policy, Rules};
    let settings = ca_settings::Settings::load(&config.join("settings.json"), None, ca_settings::Env::from_process());
    let rules = Rules::from_setting(&settings.value(&ca_settings::schema::PERMISSIONS));
    match Policy::new(ca_agent::Mode::Ask, rules).decide(ca_tools::web::NAME, ca_tools::Kind::Shell, host) {
        Decision::Run => Ok(()),
        Decision::Refuse(why) => Err(why),
        Decision::Ask => Err(format!(
            "{host} would be asked about and nobody is here to ask: allow it with a rule web_fetch(domain:{host}) under permissions.allow"
        )),
    }
}

fn hook(a: &After<'_>, address: &str, summary: &str) -> Result<String, String> {
    let host = webhook_host(address)?;
    host_allowed(a.config, &host)?;
    let body = serde_json::json!({
        "schedule": a.schedule.name,
        "outcome": a.run.words(super::now()),
        "ok": a.run.outcome == super::Outcome::Ok,
        "summary": summary,
        "run": a.run.id,
        "started": a.run.started,
        "ended": a.run.ended,
    });
    let status = deliver(address, &body, false)?;
    Ok(format!("posted to {host} ({status})"))
}

/// One POST of `body` as JSON, 15 seconds at most, no redirect followed (a 3xx is a failed delivery); its status. An
/// address on this machine or its network is refused, and so is a name that resolves to one: the client's resolver
/// keeps only allowed addresses and the connection goes to those (`local` lets a test's server through).
pub fn deliver(address: &str, body: &serde_json::Value, local: bool) -> Result<u16, String> {
    let url = url::Url::parse(address.trim()).map_err(|_| "not an address".to_string())?;
    let host = url.host_str().unwrap_or("").trim_matches(['[', ']']).to_ascii_lowercase();
    if !local {
        if host == "localhost" || host.ends_with(".localhost") {
            return Err("localhost is this machine, which a webhook may not reach".into());
        }
        if let Ok(ip) = host.parse::<std::net::IpAddr>()
            && let Some(why) = ca_net::fetch::refused_address(ip)
        {
            return Err(format!("{host} is {why}, which a webhook may not reach"));
        }
    }
    let (address, body) = (address.trim().to_string(), body.clone());
    // On a thread of its own: it needs a runtime, and the run may be on one's blocking pool.
    std::thread::spawn(move || -> Result<u16, String> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        rt.block_on(async {
            let client = ca_net::fetch::plain_client(!local).map_err(|e| e.to_string())?;
            let r = tokio::time::timeout(HOOK_WAIT, client.post(&address).json(&body).send())
                .await
                .map_err(|_| "it did not answer within 15 seconds".to_string())?
                .map_err(|e| ca_net::explain(&e).to_string())?;
            let st = r.status();
            if st.is_success() {
                Ok(st.as_u16())
            } else if st.is_redirection() {
                Err(format!("it answered {st}, a redirect, which is not followed"))
            } else {
                Err(format!("it answered {st}"))
            }
        })
    })
    .join()
    .map_err(|_| "the post stopped unexpectedly".to_string())?
}

// ---------------------------------------------------------------------------------------------------------------
// A draft pull request, through the person's own hosting CLI.
// ---------------------------------------------------------------------------------------------------------------

/// How long the hosting CLI is waited for.
const PR_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// What the CLI said, as a person reads it: its last non-empty line.
fn last_line(text: &str) -> String {
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect()
}

/// A program on `path` (the directories of a PATH value).
fn find_program(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd"), name.to_string()]
    } else {
        vec![name.to_string()]
    };
    std::env::split_paths(path).find_map(|dir| {
        names.iter().map(|n| dir.join(n)).find(|p| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                p.is_file()
            }
        })
    })
}

/// A command run in `folder` with no input, `limit` at most: its status and the lines it wrote.
fn limited(mut cmd: Command, limit: std::time::Duration) -> Result<(bool, String, String), String> {
    use std::io::Read as _;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("it did not start ({e})"))?;
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut p) = pipe {
                let mut bytes = Vec::new();
                let _ = p.by_ref().take(1 << 20).read_to_end(&mut bytes);
                text = String::from_utf8_lossy(&bytes).into_owned();
            }
            text
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let end = std::time::Instant::now() + limit;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if std::time::Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("it took longer than {} seconds", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => return Err(format!("it could not be waited for ({e})")),
        }
    };
    Ok((ok, out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

/// The folder's branch, and the repository's default branch when it can be told (`origin/HEAD`, else main or master).
fn branches(folder: &Path) -> Result<(String, Vec<String>), String> {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|t| !t.is_empty())
    };
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).ok_or("the folder is not a git folder with a commit")?;
    if branch == "HEAD" {
        return Err("the folder's head is detached: a pull request needs a branch".into());
    }
    let mut defaults = vec!["main".to_string(), "master".to_string()];
    if let Some(d) = git(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        defaults.push(d.rsplit('/').next().unwrap_or(&d).to_string());
    }
    Ok((branch, defaults))
}

/// Opens a draft pull request (a merge request, with `glab`) for the folder's current branch through the hosting CLI the
/// person installed (`gh`, else `glab`), looked for on `path`. Code Arena holds no token for it and pushes nothing: the
/// branch must be pushed already (the CLI says so when it is not), and the default branch is refused. Only the title
/// and a line of the summary are sent, never the prompt or the answer. When no CLI is installed it says "not available".
pub fn draft_pr_with(
    folder: &Path,
    schedule: &str,
    title: &str,
    summary: &str,
    path: &std::ffi::OsStr,
) -> Result<String, String> {
    let found = find_program("gh", path)
        .map(|p| (p, true))
        .or_else(|| find_program("glab", path).map(|p| (p, false)))
        .ok_or("not available: no hosting CLI (gh or glab) is installed here, and Code Arena opens a pull request only through one of them")?;
    let (branch, defaults) = branches(folder)?;
    if defaults.contains(&branch) {
        return Err(format!(
            "the folder is on {branch}, its default branch: a pull request needs a branch of its own, and nothing is pushed"
        ));
    }
    let title: String = if title.trim().is_empty() {
        let line: String = summary.lines().next().unwrap_or("").chars().take(70).collect();
        if line.trim().is_empty() {
            format!("{schedule}: changes from a scheduled run")
        } else {
            format!("{schedule}: {}", line.trim())
        }
    } else {
        title.trim().chars().take(120).collect()
    };
    let body: String = format!(
        "Opened as a draft by the schedule {schedule} of Code Arena after one of its runs.\n\n{}",
        summary.lines().next().unwrap_or("").chars().take(300).collect::<String>()
    );
    let mut cmd = Command::new(&found.0);
    if found.1 {
        cmd.args(["pr", "create", "--draft", "--title"]).arg(&title).arg("--body").arg(&body);
    } else {
        cmd.args(["mr", "create", "--draft", "--yes", "--title"]).arg(&title).arg("--description").arg(&body);
    }
    cmd.current_dir(folder)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .env("GLAB_NO_PROMPT", "1")
        .env_remove("ARENA_API_KEY");
    let tool = if found.1 { "gh" } else { "glab" };
    let (ok, out, err) = limited(cmd, PR_WAIT).map_err(|e| format!("{tool}: {e}"))?;
    if ok {
        let said = last_line(&out);
        Ok(format!(
            "opened a draft pull request with {tool}{}",
            if said.is_empty() { String::new() } else { format!(": {said}") }
        ))
    } else {
        let said = Some(last_line(&err)).filter(|s| !s.is_empty()).unwrap_or_else(|| last_line(&out));
        Err(format!(
            "{tool} could not open it ({said}); nothing is pushed by Code Arena, so the branch {branch} must be pushed first"
        ))
    }
}

fn draft_pr(a: &After<'_>, title: &str, summary: &str) -> Result<String, String> {
    let folder = a.run.folder.as_ref().unwrap_or(&a.schedule.folder);
    let path = std::env::var_os("PATH").unwrap_or_default();
    draft_pr_with(folder, &a.schedule.name, title, summary, &path)
}

// ---------------------------------------------------------------------------------------------------------------
// A message in an Arena chat.
// ---------------------------------------------------------------------------------------------------------------

/// The longest answer sent to a chat.
const CHAT_ANSWER: usize = 8000;

fn chat(a: &After<'_>, summary: &str) -> Result<String, String> {
    let app = crate::app::App::load(None).map_err(|e| format!("{e:#}"))?;
    post_to_chat(&app, a.schedule, a.run, summary)
}

/// Posts what a run came to as a chat of its own in Arena (its reference is the run's, so a run is posted once): a
/// line saying which schedule ended and how, then the answer. It follows the rule chats follow: signed in to Arena, and
/// on an Arena that has projects, in the project the folder's chats are in (picked with /project there, or
/// `arena.project`); with none, no request is made at all.
pub fn post_to_chat(
    app: &crate::app::App,
    schedule: &super::Schedule,
    run: &super::Run,
    summary: &str,
) -> Result<String, String> {
    use ca_arena::chats::{Append, NewChat, SyncMessage};
    if app.edition() != ca_settings::Edition::Managed {
        return Err(
            "not available: chats are in Arena, and Code Arena is not signed in to one (code-arena login --url …)"
                .into(),
        );
    }
    let folder = run.folder.as_ref().unwrap_or(&schedule.folder).to_string_lossy().into_owned();
    let project = crate::projects::kept_or_set(app, run.session.as_deref().unwrap_or(&run.id), &folder);
    if project.is_none() && crate::projects::needed(app) {
        return Err(format!("no request is made: {} {}", crate::projects::NEEDED, crate::projects::UNATTENDED));
    }
    let arena = app.arena().map_err(|e| format!("{e:#}"))?;
    let outcome = run.words(super::now());
    let reference = format!("schedule:{}:{}", schedule.name, run.id);
    let said = |role: &str, text: String, n: u32| SyncMessage {
        role: role.into(),
        content: serde_json::Value::String(text),
        reference: Some(format!("{reference}:{n}")),
        ..SyncMessage::default()
    };
    let mut messages = vec![said(
        "user",
        format!("The schedule {} ended a run: {outcome}.\n{summary}", schedule.name).trim().to_string(),
        1,
    )];
    if let Some(answer) = run.answer.as_deref().filter(|t| !t.trim().is_empty()) {
        messages.push(said("assistant", answer.chars().take(CHAT_ANSWER).collect(), 2));
    }
    let new = NewChat {
        reference: reference.clone(),
        place: folder,
        model: None,
        title: Some(format!("Schedule {}: {outcome}", schedule.name).chars().take(120).collect()),
        project: None,
    };
    let target = project.map(|p| p.id);
    // On a thread of its own: it needs a runtime, and the run may be on one's blocking pool.
    std::thread::spawn(move || -> Result<String, String> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        rt.block_on(async {
            let wait = std::time::Duration::from_secs(20);
            let made = arena
                .within(wait, arena.make_chat(&new))
                .await
                .ok_or("Arena did not answer within 20 seconds")?
                .map_err(|e| format!("Arena refused the chat: {e}"))?;
            // In its project before anything is sent to it, as the chat sync does.
            if let Some(p) = &target {
                arena
                    .within(wait, arena.move_chat(&made.id, Some(p)))
                    .await
                    .ok_or("Arena did not answer within 20 seconds")?
                    .map_err(|e| format!("the chat could not be put in the project: {e}"))?;
            }
            match arena
                .within(wait, arena.append(&made.id, None, false, &messages, None))
                .await
                .ok_or("Arena did not answer within 20 seconds")?
                .map_err(|e| format!("Arena refused the message: {e}"))?
            {
                Append::Done(_) => Ok(format!("posted to the chat {}", made.id)),
                Append::Behind(_) => Err("the chat already has messages: it was posted before".into()),
                Append::Answering => Err("Arena's chat is answering: try again".into()),
            }
        })
    })
    .join()
    .map_err(|_| "the post stopped unexpectedly".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_is_read_and_said_back_and_a_bad_one_is_refused() {
        for t in [
            "success:run:other",
            "failure:prompt:Say what broke",
            "always:write:out/answer.md",
            "failure:notify",
            "success:webhook:https://hooks.example.com/x?y=1",
        ] {
            let a = Action::parse(t).expect(t);
            assert_eq!(a.text(), t);
            assert!(!a.words().is_empty());
        }
        for bad in [
            "",
            "run:other",
            "sometimes:run:x",
            "success:fly:x",
            "success:run",
            "success:prompt",
            "success:write",
            "success:write:../x",
            "success:write:/etc/x",
            "success:webhook:ftp://x",
            "success:webhook:https://user:pw@x.example/",
            "success:webhook:nothing",
        ] {
            assert!(Action::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_policy_a_newer_program_wrote_is_kept_and_refused() {
        let a: Action = serde_json::from_str(r#"{"on":"sometimes","do":"fly","arg":"x"}"#).expect("read");
        assert_eq!((a.on, a.kind), (On::Unknown, Kind::Unknown));
        assert!(a.checked().is_err());
    }

    #[test]
    fn an_action_follows_the_runs_that_it_names_only() {
        use super::super::Outcome::*;
        assert!(wanted(On::Success, Ok) && !wanted(On::Failure, Ok) && wanted(On::Always, Ok));
        assert!(wanted(On::Failure, Failed { code: Some(1) }) && !wanted(On::Success, Failed { code: None }));
        for o in [Stopped, Interrupted, Waiting, Running] {
            assert!(!wanted(On::Always, o), "{o:?}");
        }
    }

    #[test]
    fn a_webhook_reaches_no_host_the_rules_would_ask_about_and_none_on_this_machine() {
        let dir = tempfile::tempdir().expect("dir");
        let why = host_allowed(dir.path(), "hooks.example.com").expect_err("asks");
        assert!(why.contains("web_fetch(domain:hooks.example.com)"), "{why}");
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"permissions": {"allow": ["web_fetch(domain:example.com)"], "deny": ["web_fetch(domain:evil.example.com)"]}}"#,
        )
        .expect("settings");
        assert!(host_allowed(dir.path(), "hooks.example.com").is_ok());
        assert!(host_allowed(dir.path(), "evil.example.com").is_err());
        assert!(host_allowed(dir.path(), "other.org").is_err());
        let body = serde_json::json!({});
        for a in [
            "http://localhost/x",
            "http://127.0.0.1:9/x",
            "http://10.0.0.5/x",
            "http://169.254.169.254/x",
            "http://[::1]/x",
        ] {
            assert!(deliver(a, &body, false).is_err(), "{a}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_webhook_posts_json_and_says_what_the_other_side_answered() {
        use wiremock::matchers::{body_partial_json, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(serde_json::json!({"schedule": "n", "ok": true})))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        let url = server.uri();
        let body = serde_json::json!({"schedule": "n", "ok": true, "summary": "s"});
        let (u, b) = (url.clone(), body.clone());
        assert_eq!(tokio::task::spawn_blocking(move || deliver(&u, &b, true)).await.expect("join"), Ok(204));
        let bad = serde_json::json!({"schedule": "other"});
        let r = tokio::task::spawn_blocking(move || deliver(&url, &bad, true)).await.expect("join");
        assert!(r.is_err(), "an answer that is no success is an error: {r:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_redirect_is_not_followed_and_the_body_goes_nowhere_else() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let target = MockServer::start().await;
        Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).mount(&target).await;
        let first = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(307).insert_header("location", format!("{}/in", target.uri())))
            .mount(&first)
            .await;
        let url = first.uri();
        let r =
            tokio::task::spawn_blocking(move || deliver(&url, &serde_json::json!({"a": 1}), true)).await.expect("join");
        let why = r.expect_err("a redirect is a failed delivery");
        assert!(why.contains("307"), "{why}");
        assert!(target.received_requests().await.expect("recorded").is_empty(), "the second server got a request");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_name_that_resolves_to_this_machine_is_refused() {
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::method("POST")).respond_with(ResponseTemplate::new(204)).mount(&server).await;
        // "localhost." (with the dot) passes the name check and is left to the resolver, which finds 127.0.0.1.
        let url = format!("http://localhost.:{}/x", server.address().port());
        let r = tokio::task::spawn_blocking(move || deliver(&url, &serde_json::json!({}), false)).await.expect("join");
        assert!(r.is_err(), "{r:?}");
        assert!(server.received_requests().await.expect("recorded").is_empty());
    }

    fn schedule(folder: &Path) -> super::super::Schedule {
        super::super::Schedule {
            name: "nightly".into(),
            prompt: "p".into(),
            folder: folder.into(),
            every: 3600,
            at: None,
            cron: None,
            mode: "plan".into(),
            model: None,
            added: 1,
            off: false,
            ext: Default::default(),
            last: None,
        }
    }

    fn ran(folder: &Path, answer: Option<&str>) -> super::super::Run {
        super::super::Run {
            id: "r1".into(),
            runner: super::super::Proc { pid: 1, start: None },
            pid: None,
            started: 100,
            ended: Some(130),
            outcome: super::super::Outcome::Ok,
            session: Some("sess-1".into()),
            log: folder.join("r1.log"),
            question: None,
            mode: None,
            folder: Some(folder.into()),
            calls: vec![],
            taken_up: None,
            attempt: None,
            dry: false,
            stats: None,
            acted: vec![],
            tools: vec![],
            answer: answer.map(str::to_string),
        }
    }

    #[test]
    fn the_new_actions_are_read_said_back_and_never_part_of_a_2_0_file_without_the_mark() {
        for t in ["success:pr", "success:pr:Fix the docs", "always:chat", "failure:chat"] {
            let a = Action::parse(t).expect(t);
            assert_eq!(a.text(), t);
            assert!(!a.words().is_empty());
        }
        assert!(Action::parse("success:pr").expect("pr").words().contains("draft pull request"));
        assert!(Action::parse("success:fly").expect_err("bad").contains("pr or chat"));
        let m: Action = serde_json::from_value(mark()).expect("mark");
        assert!(m.is_mark() && m.checked().is_err());
        assert!(!Action::parse("success:notify").expect("n").is_mark());
    }

    #[cfg(unix)]
    fn git(folder: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    /// A git folder with one commit, on `branch` (made again on the second call).
    #[cfg(unix)]
    fn git_branch(folder: &Path, branch: &str) -> bool {
        if folder.join(".git").exists() {
            return git(folder, &["checkout", "-q", "-B", branch]);
        }
        git(folder, &["init", "-q"])
            && std::fs::write(folder.join("f"), "x").is_ok()
            && git(folder, &["add", "f"])
            && git(folder, &["commit", "-q", "-m", "one"])
            && git(folder, &["checkout", "-q", "-B", branch])
    }

    #[cfg(unix)]
    fn fake_cli(dir: &Path, name: &str, exit: i32, said: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let record = dir.join(format!("{name}.args"));
        let script = dir.join(name);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho '{said}'\nexit {exit}\n",
                record.display()
            ),
        )
        .expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
        record
    }

    #[test]
    #[cfg(unix)]
    fn a_draft_pull_request_is_opened_only_through_an_installed_cli_for_a_branch_of_its_own() {
        let (repo, bin, empty) =
            (tempfile::tempdir().expect("r"), tempfile::tempdir().expect("b"), tempfile::tempdir().expect("e"));
        if !git_branch(repo.path(), "main") {
            return;
        }
        let path = |d: &Path| std::env::join_paths([d]).expect("path");
        // No CLI: said plainly, nothing run.
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(empty.path())).expect_err("none");
        assert!(why.starts_with("not available") && why.contains("gh or glab"), "{why}");
        // A CLI, on the default branch: refused before it is asked.
        let record = fake_cli(bin.path(), "gh", 0, "https://example.test/pr/7");
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(bin.path())).expect_err("default");
        assert!(why.contains("default branch") && !record.exists(), "{why}");
        // Not a git folder, then a branch of its own.
        let plain = tempfile::tempdir().expect("p");
        assert!(draft_pr_with(plain.path(), "n", "", "s", &path(bin.path())).expect_err("git").contains("git folder"));
        assert!(git_branch(repo.path(), "feature"));
        let said = draft_pr_with(
            repo.path(),
            "nightly",
            "",
            "Two files need a fix\nand the secret details",
            &path(bin.path()),
        )
        .expect("opened");
        assert!(said.contains("gh") && said.contains("https://example.test/pr/7"), "{said}");
        let args = std::fs::read_to_string(&record).expect("args");
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(&args[..3], ["pr", "create", "--draft"], "{args:?}");
        assert!(args.contains(&"nightly: Two files need a fix"), "the title is the summary line: {args:?}");
        let body = args[args.iter().position(|a| a.starts_with("Opened as a draft")).expect("body")..].join("\n");
        assert!(body.contains("Two files need a fix") && !body.contains("secret details"), "one line only: {body}");
        // A title the person gave is the title. A CLI that fails says what it said and that nothing was pushed.
        draft_pr_with(repo.path(), "nightly", "Fix the docs", "s", &path(bin.path())).expect("titled");
        assert!(std::fs::read_to_string(&record).expect("args").contains("Fix the docs"));
        let bad = tempfile::tempdir().expect("bad");
        fake_cli(bad.path(), "gh", 1, "must first push the current branch");
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(bad.path())).expect_err("failed");
        assert!(why.contains("must first push") && why.contains("nothing is pushed"), "{why}");
        // Without gh, glab opens a merge request.
        let lab = tempfile::tempdir().expect("lab");
        let rec = fake_cli(lab.path(), "glab", 0, "https://example.test/mr/2");
        assert!(draft_pr_with(repo.path(), "nightly", "", "s", &path(lab.path())).expect("mr").contains("glab"));
        assert!(std::fs::read_to_string(rec).expect("args").starts_with("mr\ncreate\n--draft\n--yes"));
    }

    fn arena_app(url: &str, home: &Path) -> crate::app::App {
        let connection = ca_settings::Connection {
            url: Some(url.into()),
            api_key: Some(ca_core::Secret::new("sk-fake-test-key-0123")),
            ..Default::default()
        };
        crate::app::App {
            paths: ca_core::Paths::under(home),
            settings: ca_settings::Settings::load(&home.join("settings.json"), None, ca_settings::Env::default()),
            connection,
            ui: crate::ui::Ui::new(false, true),
            home: None,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_is_posted_to_an_arena_chat_only_signed_in_and_in_a_project() {
        use wiremock::matchers::{method, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_regex(r"^/api/code-arena/chats$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"id": "c-1", "created": true})))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path_regex(r"^/api/code-arena/chats/c-1/project$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path_regex(r"^/api/code-arena/chats/c-1/messages$"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"ids": ["m1", "m2"], "count": 2, "stamp": "st"})),
            )
            .mount(&server)
            .await;
        let (home, folder) = (tempfile::tempdir().expect("h"), tempfile::tempdir().expect("f"));
        let (sched, run) = (schedule(folder.path()), ran(folder.path(), Some("Two files need a fix.")));
        let app = arena_app(&server.uri(), home.path());
        let post = |app: crate::app::App, sched: super::super::Schedule, run: super::super::Run| async move {
            tokio::task::spawn_blocking(move || post_to_chat(&app, &sched, &run, "Two files need a fix"))
                .await
                .expect("join")
        };
        // No project for the folder or the session: no request at all.
        let why = post(app.clone(), sched.clone(), run.clone()).await.expect_err("no project");
        assert!(why.contains("no request is made") && why.contains("project"), "{why}");
        assert!(server.received_requests().await.expect("recorded").is_empty(), "nothing was asked of Arena");
        // The project the folder's chats were last put in.
        crate::projects::remember(
            &app.paths.data,
            "sess-1",
            &folder.path().to_string_lossy(),
            Some(&crate::projects::Chosen { id: "p-1".into(), name: "P".into() }),
        );
        let said = post(app, sched.clone(), run.clone()).await.expect("posted");
        assert!(said.contains("c-1"), "{said}");
        let seen = server.received_requests().await.expect("recorded");
        let order: Vec<String> = seen.iter().map(|r| format!("{} {}", r.method, r.url.path())).collect();
        assert_eq!(
            order,
            [
                "POST /api/code-arena/chats",
                "PUT /api/code-arena/chats/c-1/project",
                "POST /api/code-arena/chats/c-1/messages"
            ],
            "put in its project before anything is sent to it"
        );
        let sent: serde_json::Value = serde_json::from_slice(&seen[2].body).expect("json");
        let texts: Vec<&str> =
            sent["messages"].as_array().expect("messages").iter().filter_map(|m| m["content"].as_str()).collect();
        assert!(texts[0].contains("nightly") && texts[0].contains("Two files need a fix"), "{texts:?}");
        assert_eq!(texts[1], "Two files need a fix.");
        let made: serde_json::Value = serde_json::from_slice(&seen[0].body).expect("json");
        assert_eq!(made["ref"], "schedule:nightly:r1");
        assert!(made["project"].is_null(), "the chat's project is set by moving it, not as a repository key");
        // Signed in to nothing: not available, and nothing asked.
        let mut off = arena_app(&server.uri(), home.path());
        off.connection = ca_settings::Connection::default();
        let count = server.received_requests().await.expect("recorded").len();
        let why = tokio::task::spawn_blocking(move || post_to_chat(&off, &sched, &run, "s"))
            .await
            .expect("join")
            .expect_err("off");
        assert!(why.starts_with("not available"), "{why}");
        assert_eq!(server.received_requests().await.expect("recorded").len(), count);
    }
}
