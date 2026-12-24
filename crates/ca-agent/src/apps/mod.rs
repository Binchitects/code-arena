//! A provider's own installed app as the source of a chat's turns: GitHub Copilot CLI over the Agent Client
//! Protocol, Claude Code in its stream-json mode, Codex through its app-server. The person signs in inside that app,
//! with its own sign-in; Code Arena starts the app, gives it the turn, shows what it does and answers what it asks,
//! and never sees, reads or keeps its sign-in.
//!
//! What holds for every app:
//!
//! - Off until the person turns it on in their own settings (`apps.enabled`): a project's files cannot.
//! - Local and single-user: never where Arena's web drives the session ([`set_shared_use`]).
//! - The app runs with a scrubbed environment ([`scrubbed_env`]): no Arena key, no provider key, no token.
//! - Each of its asks goes through the session's mode, kept rules, Laya and the person ([`crate::Agent`]'s own
//!   `allow`); anything not recognised is denied.
//! - Its session is the app's: the chat keeps a plain-text copy of each turn, and the app's session id to go on.
//!
//! The protocols are written from their documented shapes; where a real app could not be run here they are marked
//! unverified in `docs/app-sources.md`, and what they say that is not recognised fails closed.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub mod acp;
pub mod claude;
pub mod codex;
#[cfg(test)]
mod fake;
pub mod others;
pub mod peer;
pub mod probe;
mod turn;

pub use others::{Others, Program, Who};
pub(crate) use turn::Strict;

/// An installed app that can be a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppKind {
    Copilot,
    ClaudeCode,
    Codex,
}

impl AppKind {
    pub const ALL: [AppKind; 3] = [AppKind::Copilot, AppKind::ClaudeCode, AppKind::Codex];

    /// Its name in a model (`copilot:MODEL`) and in `apps.enabled`.
    pub fn name(self) -> &'static str {
        match self {
            AppKind::Copilot => "copilot",
            AppKind::ClaudeCode => "claude-code",
            AppKind::Codex => "codex",
        }
    }

    /// The program on PATH.
    pub fn program(self) -> &'static str {
        match self {
            AppKind::Copilot => "copilot",
            AppKind::ClaudeCode => "claude",
            AppKind::Codex => "codex",
        }
    }

    /// The product, named in plain text.
    pub fn product(self) -> &'static str {
        match self {
            AppKind::Copilot => "GitHub Copilot CLI",
            AppKind::ClaudeCode => "Claude Code",
            AppKind::Codex => "Codex CLI",
        }
    }

    /// How the person signs in, inside the app itself.
    pub fn sign_in_hint(self) -> &'static str {
        match self {
            AppKind::Copilot => "sign in inside GitHub Copilot CLI: run `copilot` and use /login",
            AppKind::ClaudeCode => "sign in inside Claude Code: run `claude` and use /login",
            AppKind::Codex => "sign in inside Codex CLI: run `codex login`",
        }
    }

    /// Where it keeps its settings and its sign-in, under the home folder, as its documents say (not checked with the
    /// real app).
    pub(crate) fn folders(self) -> &'static [&'static str] {
        match self {
            AppKind::Copilot => &[".copilot"],
            AppKind::ClaudeCode => &[".claude", ".claude.json"],
            AppKind::Codex => &[".codex"],
        }
    }

    pub fn parse(name: &str) -> Option<AppKind> {
        AppKind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// The app a model names, and the app's own model when one is named: `copilot`, `copilot:gpt-5`, `claude-code:opus`.
pub fn app_model(model: &str) -> Option<(AppKind, Option<&str>)> {
    let (name, rest) = match model.split_once(':') {
        Some((n, r)) => (n, Some(r).filter(|r| !r.is_empty())),
        None => (model, None),
    };
    AppKind::parse(name).map(|k| (k, rest))
}

/// The app that is the source of `model`'s turns: the one it names, unless that app is off and `taken` (the names of
/// the person's own providers, whose models are `NAME:MODEL` too, and the models the gateway lists) holds the app's
/// name or the model itself, whose model it then is.
pub fn source_app<'a>(model: &str, enabled: &[AppKind], taken: impl IntoIterator<Item = &'a str>) -> Option<AppKind> {
    let (kind, _) = app_model(model)?;
    if enabled.contains(&kind) {
        return Some(kind);
    }
    let mut taken = taken.into_iter();
    (!taken.any(|t| t == kind.name() || t == model)).then_some(kind)
}

/// A command given as words, as one line a shell would split into the same words again (each quoted where it must
/// be), so that a rule reads `bash -lc 'rm -rf x'` as the script it runs.
pub(crate) fn argv_line(a: &[serde_json::Value]) -> Option<String> {
    if a.is_empty() || !a.iter().all(serde_json::Value::is_string) {
        return None;
    }
    let plain = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_-./=:,+@%^".contains(c));
    let words: Vec<String> = a
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(|w| if plain(w) { w.to_string() } else { format!("'{}'", w.replace('\'', r"'\''")) })
        .collect();
    Some(words.join(" "))
}

static SHARED_USE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// This process serves a session that someone else may drive (`ide --connect`: Arena's web; `ide --stdio`: a window
/// on another computer): no app source runs in it, for the apps' terms hold them to their own person, on their own
/// machine. `why` is said when one is asked for.
pub fn set_shared_use(why: &str) {
    let _ = SHARED_USE.set(why.to_string());
}

pub use peer::kill_all;

/// Why no app source runs in this process, when one may not.
pub fn shared_use() -> Option<&'static str> {
    SHARED_USE.get().map(String::as_str)
}

/// The variables an app is started with, of all this process has: what a program needs to run, find its own files
/// and its own sign-in (its home, the system's paths, the desktop's keyring bus), the locale, the company's CA, and a
/// proxy that carries no password. Nothing else: no Arena key, no provider key, no token, so the app signs in with
/// its own sign-in or not at all.
pub fn scrubbed_env(vars: impl IntoIterator<Item = (String, String)>) -> Vec<(String, String)> {
    const KEPT: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "LANG",
        "LANGUAGE",
        "TERM",
        "TZ",
        "TMPDIR",
        "TMP",
        "TEMP",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
        // Windows.
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "USERPROFILE",
        "USERNAME",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ];
    const PROXIES: &[&str] = &["HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "https_proxy", "http_proxy", "no_proxy"];
    vars.into_iter()
        .filter(|(k, v)| {
            let upper = k.to_ascii_uppercase();
            KEPT.contains(&upper.as_str())
                || upper.starts_with("LC_")
                // A proxy whose address holds a user and password is a secret of its own.
                || (PROXIES.contains(&k.as_str()) && !v.contains('@'))
        })
        .collect()
}

/// This process's variables, scrubbed.
pub fn own_env() -> Vec<(String, String)> {
    scrubbed_env(std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))))
}

/// The program `name` on `path` (a PATH value), as the system would find it: a file there (on Windows with one of
/// PATHEXT's endings, `.exe` and `.cmd` first).
pub fn find_program(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let path = path?;
    let endings: Vec<String> = if cfg!(windows) {
        let ext = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        std::iter::once(String::new()).chain(ext.split(';').filter(|e| !e.is_empty()).map(str::to_lowercase)).collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(path) {
        // An empty or relative entry (`.`, `./node_modules/.bin`) names a folder by where the app starts: the
        // project's, whose files must not start in the person's sign-in.
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        for e in &endings {
            let p = dir.join(format!("{name}{e}"));
            if runnable(&p) {
                return Some(p);
            }
        }
    }
    None
}

/// Whether `at` is not the app but VS Code's stand-in for it, which has the app's name on PATH
/// (`/usr/share/code/bin/copilot-shim/copilot`): it may offer a download, and is not taken for the app.
pub fn is_shim(at: &Path) -> bool {
    let real = std::fs::canonicalize(at).unwrap_or_else(|_| at.to_path_buf());
    [at, real.as_path()].iter().any(|p| p.components().any(|c| c.as_os_str() == "copilot-shim"))
}

/// The app `kind` on `path`, or why it is not used.
pub(crate) fn find_app(kind: AppKind, path: Option<&OsStr>) -> Result<PathBuf, String> {
    match find_program(kind.program(), path) {
        Some(at) if is_shim(&at) => Err(format!(
            "{} on PATH is VS Code's stand-in for {}, not the app: it is not used",
            at.display(),
            kind.product()
        )),
        Some(at) => Ok(at),
        None => Err(AppError::Missing(kind.into()).to_string()),
    }
}

/// What is said of an app the person did not turn on.
fn off(kind: AppKind) -> String {
    format!(
        "{} is off: turn it on in your own settings, \"apps.enabled\": [\"{}\"] (a project's settings cannot)",
        kind.product(),
        kind.name()
    )
}

pub(crate) fn runnable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    let may_run = {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let may_run = true;
    m.is_file() && may_run
}

/// Why an app's turn could not be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    /// It is not installed, or not on PATH.
    Missing(Who),
    /// The app says the person is not signed in.
    SignIn(Who),
    /// It ended, or broke the protocol: what it said last.
    Ended(String),
    /// It answered with an error, or something this client does not take.
    Refused(String),
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::Missing(k) => write!(
                f,
                "{} ({}) is not installed, or not on PATH: install it yourself, then sign in inside it",
                k.product,
                AppKind::parse(&k.name).map_or_else(|| k.name.as_str(), |a| a.program())
            ),
            AppError::SignIn(k) => write!(f, "{} is not signed in: {}", k.product, k.hint),
            AppError::Ended(s) | AppError::Refused(s) => f.write_str(s),
        }
    }
}

/// What a turn of an app gives, in order: what [`turn`]'s loop maps to the chat's events and the person's asks.
#[derive(Debug, Clone, PartialEq)]
pub enum Got {
    Text(String),
    Thinking(String),
    Notice(String),
    /// The app's session, to go on with in the next turn (kept with the chat).
    Session(String),
    /// A tool of the app's began.
    ToolStart(Tool),
    /// It ended: what it gave, whether it failed, the files it changed.
    ToolEnd {
        id: String,
        text: String,
        is_error: bool,
        wrote: Vec<PathBuf>,
    },
    /// The app asks before it runs a tool: answered with [`Source::answer`].
    Ask {
        ask: u64,
        tool: Tool,
    },
    /// What the turn used, as the app counted it (the whole turn so far, not a step's).
    Usage(ca_llm::Usage),
    /// The turn ended: why, as the app says.
    Done(String),
}

/// A tool of the app's, as the chat shows it and the session's rules judge it: by Code Arena's own name for what it
/// does (`run_shell`, `edit_file`, `read_file`), else the app's.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub kind: ca_tools::Kind,
    /// A command, a path: what it is about.
    pub subject: String,
    pub arguments: serde_json::Value,
    /// The subject was read from a field the protocol names for it: when not, the call asks whatever the mode says.
    pub structured: bool,
    /// The paths it names (to read, change, search or run in): one outside the session's folders asks.
    pub paths: Vec<String>,
}

/// How the session wants its turn: the app's model, its thinking, the mode, where it works.
#[derive(Debug, Clone)]
pub struct TurnSettings {
    pub model: Option<String>,
    pub thinking: ca_llm::Thinking,
    pub mode: crate::policy::Mode,
    pub cwd: PathBuf,
}

/// An app, started, working in one session of its own.
#[async_trait::async_trait]
pub trait Source: Send {
    /// Sends the person's words as a turn.
    async fn begin(&mut self, text: &str, settings: &TurnSettings) -> Result<(), AppError>;
    /// What the turn gives next; `Got::Done` ends it.
    async fn next(&mut self) -> Result<Got, AppError>;
    /// The person's word on an ask.
    async fn answer(&mut self, ask: u64, allowed: bool) -> Result<(), AppError>;
    /// Asks the app to stop the turn (it then ends with `Got::Done`).
    async fn cancel(&mut self);
    /// Ends it with all it started, and comes back once nothing of it runs any more.
    async fn end(&mut self) {}
    /// The app ended: it is started again for the next turn.
    fn gone(&self) -> bool {
        false
    }
}

/// How an app is started: where it is, and the variables it gets.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub env: Vec<(String, String)>,
    /// The sandbox it runs in; none: as the person.
    pub sandbox: Option<std::sync::Arc<ca_tools::sandbox::Sandbox>>,
    /// The process groups started by it, asked at the end whether anything of them runs.
    pub(crate) groups: std::sync::Arc<std::sync::Mutex<Vec<u32>>>,
    /// Held to what a sub-agent's program is: how it is known by all it starts, and how much it may say.
    pub(crate) held: Option<Held>,
    /// Something of it could not be ended (Windows, where its Job Object says it).
    pub(crate) left: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// How a sub-agent's program is held beyond what a chat's app is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    /// A variable it is started with, `NAME=VALUE`, which all it starts has too.
    pub mark: String,
    /// The most it may say, in bytes, of whatever kind.
    pub most: usize,
}

impl Launch {
    pub(crate) fn of(program: PathBuf, env: Vec<(String, String)>) -> Launch {
        Launch { program, env, sandbox: None, groups: Default::default(), held: None, left: Default::default() }
    }

    /// For one task of a sub-agent's.
    pub(crate) fn for_a_task(program: PathBuf, mut env: Vec<(String, String)>) -> Launch {
        let (name, value) = (peer::MARK, peer::new_mark());
        let held = Held { mark: format!("{name}={value}"), most: peer::MOST_IN_A_TASK };
        env.push((name.into(), value));
        Launch { held: Some(held), ..Launch::of(program, env) }
    }

    /// Ends what is left of all it started, and comes back once nothing of it runs any more, a few seconds at most:
    /// whether nothing does. Its groups were ended already.
    pub(crate) async fn ended(&self) -> bool {
        let groups = self.groups.lock().map(|g| g.clone()).unwrap_or_default();
        let marked = match &self.held {
            Some(h) => peer::marked_ended(&h.mark).await,
            None => true,
        };
        peer::groups_ended(&groups).await && marked && !self.left.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The program and arguments that start it with `args` in `cwd`.
    pub(crate) fn command(&self, args: &[String], cwd: &Path) -> (PathBuf, Vec<String>) {
        let Some(s) = &self.sandbox else { return (self.program.clone(), args.to_vec()) };
        let (program, args) =
            s.wrap_reading(&self.program.display().to_string(), args, cwd, std::slice::from_ref(&self.program));
        (program.into(), args)
    }
}

/// The app running for a session, and what it was started for: ready for the next turn, or ending a turn the person
/// stopped (told to cancel it at once, and heard to its end in the background).
pub(crate) enum Parked {
    Ready { key: String, source: Box<dyn Source> },
    Settling { key: String, task: Settling },
}

/// A stopped turn being heard to its end: the source, when it ended in time. Dropped, it is let go (and the app with
/// it, ended).
pub(crate) struct Settling(tokio::task::JoinHandle<Option<Box<dyn Source>>>);

impl Drop for Settling {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) type Slot = std::sync::Arc<std::sync::Mutex<Option<Parked>>>;

/// How long a stopped turn of an app's may take to end once it is told to cancel.
const SETTLE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// A turn the person stopped, ended in the app: told to cancel at once (so that nothing more runs that needs no ask),
/// what it still asks refused, and heard to its end within `wait`; one that does not end in time is ended.
pub(crate) fn settle(mut source: Box<dyn Source>, wait: std::time::Duration) -> Option<Settling> {
    let rt = tokio::runtime::Handle::try_current().ok()?;
    Some(Settling(rt.spawn(async move {
        source.cancel().await;
        to_its_end(&mut source, wait).await.then_some(source)
    })))
}

/// Hears a cancelled turn to its end, what it still asks refused: whether it ended within `wait`.
pub(crate) async fn to_its_end(source: &mut Box<dyn Source>, wait: std::time::Duration) -> bool {
    let ends = async {
        loop {
            match source.next().await {
                Ok(Got::Ask { ask, .. }) => {
                    if source.answer(ask, false).await.is_err() {
                        return false;
                    }
                }
                Ok(Got::Done(_)) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    };
    tokio::time::timeout(wait, ends).await == Ok(true)
}

/// What a running app is kept by: its model, and for an app whose level of thinking is set as it starts (Copilot's
/// `--effort`), that level too.
pub(crate) fn live_key(model: &str, thinking: &ca_llm::Thinking) -> String {
    match (app_model(model), thinking) {
        (Some((AppKind::Copilot, _)), ca_llm::Thinking::Level(l)) => format!("{model}|{l}"),
        _ => model.to_string(),
    }
}

#[derive(Default)]
pub struct Apps {
    pub enabled: Vec<AppKind>,
    /// Why no app source runs in this session (shared use, Arena's admins turned the person's own off).
    pub refused: Option<String>,
    /// The PATH the apps are found on; none: this process's.
    pub path: Option<std::ffi::OsString>,
    /// The variables they are started with; none: this process's, scrubbed.
    pub env: Option<Vec<(String, String)>>,
    /// How long a stopped turn may take to end once the app is told to cancel it; none: ten seconds.
    pub settle: Option<std::time::Duration>,
    /// The models the gateway lists: one named like an app is the gateway's while that app is off.
    pub listed: Vec<String>,
    /// The app running for the session, and what it was started for (ready, or ending a turn the person stopped).
    /// Shared with the turn that holds it, which puts it back however it ends.
    live: Slot,
    /// Each app's session, kept to go on with (Claude Code's is resumed by it; the others' by their process).
    pub sessions: std::collections::HashMap<AppKind, String>,
    /// The person's own programs that speak the Agent Client Protocol (`apps.acp`): for sub-agents, never a chat's
    /// model.
    pub programs: Vec<Program>,
    /// How long one may work on a sub-agent's task (`apps.taskMinutes`); none: [`others::TASK_TIME`].
    pub limit: Option<std::time::Duration>,
    /// A sub-agent's program runs outside the sandbox (`apps.sandbox` off).
    pub free: bool,
    /// Folders whose files are taken for the person's own ([`Others::persons`]).
    pub persons: Vec<PathBuf>,
    /// The definitions not of the person's own that they said "always" to in this session.
    agreed: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

impl std::fmt::Debug for Apps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Apps").field("enabled", &self.enabled).field("refused", &self.refused).finish()
    }
}

impl Apps {
    /// As the person's own settings name them (`apps.enabled`): names that are no app are passed over.
    pub fn from_names(names: &[String]) -> Apps {
        Apps { enabled: names.iter().filter_map(|n| AppKind::parse(n.trim())).collect(), ..Default::default() }
    }

    /// The app that is the source of `model`'s turns (see [`source_app`]), with the person's own `providers`.
    pub fn source<'a>(&'a self, model: &str, providers: impl IntoIterator<Item = &'a str>) -> Option<AppKind> {
        source_app(model, &self.enabled, providers.into_iter().chain(self.listed.iter().map(String::as_str)))
    }

    /// What the session's sub-agents may start, as it is now.
    pub fn for_crew(&self) -> Others {
        Others {
            enabled: self.enabled.clone(),
            programs: self.programs.clone(),
            refused: self.refused.clone(),
            path: self.path.clone(),
            env: self.env.clone(),
            limit: self.limit,
            settle: self.settle,
            free: self.free,
            persons: self.persons.clone(),
            agreed: self.agreed.clone(),
            place: None,
        }
    }

    /// How long a stopped turn may take to end in the app.
    pub(crate) fn settle_wait(&self) -> std::time::Duration {
        self.settle.unwrap_or(SETTLE_WAIT)
    }

    /// The apps' sessions are not taken up again, and the app running is ended (the chat went back to before turns
    /// they hold).
    pub fn forget(&mut self) {
        self.sessions.clear();
        let parked = self.live.lock().ok().and_then(|mut s| s.take());
        drop(parked);
    }

    /// How `kind` is started, or why it cannot be.
    pub fn launch(&self, kind: AppKind) -> Result<Launch, String> {
        if let Some(why) = shared_use() {
            return Err(format!(
                "{} is not used here: {why}, and an app's sign-in is for its own person on their own machine",
                kind.product()
            ));
        }
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        if !self.enabled.contains(&kind) {
            return Err(off(kind));
        }
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"));
        let program = find_app(kind, path.as_deref())?;
        Ok(Launch::of(program, self.env.clone().unwrap_or_else(own_env)))
    }

    /// The source running for `key`, when one is (another app's is ended, and one that ended is started again). One
    /// whose last turn was stopped is waited for until that turn has ended in it; one that did not end it in time was
    /// ended.
    pub(crate) async fn take_live(&mut self, key: &str) -> Option<Box<dyn Source>> {
        let parked = self.live.lock().ok()?.take()?;
        let source = match parked {
            Parked::Ready { key: k, source } => (k == key).then_some(source)?,
            Parked::Settling { key: k, mut task } => {
                if k != key {
                    return None;
                }
                (&mut task.0).await.ok().flatten()?
            }
        };
        (!source.gone()).then_some(source)
    }

    /// The slot a turn puts its source back in, however the turn ends.
    pub(crate) fn slot(&self) -> Slot {
        self.live.clone()
    }

    /// Starts the app `model` names in `cwd`, its own session taken up where the chat kept one.
    pub(crate) async fn start(
        &mut self,
        model: &str,
        thinking: &ca_llm::Thinking,
        cwd: &Path,
    ) -> Result<Box<dyn Source>, String> {
        let Some((kind, _)) = app_model(model) else { return Err(format!("{model} names no app")) };
        let launch = self.launch(kind)?;
        let resume = self.sessions.get(&kind).cloned();
        let source: Box<dyn Source> = match kind {
            AppKind::Copilot => {
                // Its level of thinking is set as it starts (GitHub's ACP server page: `--effort`).
                let mut args = vec!["--acp".to_string()];
                if let ca_llm::Thinking::Level(l) = thinking {
                    args.extend(["--effort".to_string(), l.clone()]);
                }
                let mut acp = acp::Acp::start(kind, &launch, &args, cwd, resume).await.map_err(|e| e.to_string())?;
                acp.level_at_start(matches!(thinking, ca_llm::Thinking::Level(_)));
                Box::new(acp)
            }
            AppKind::ClaudeCode => {
                Box::new(claude::Claude::new(&launch, cwd, resume).await.map_err(|e| e.to_string())?)
            }
            AppKind::Codex => Box::new(codex::Codex::start(&launch, cwd, resume).await.map_err(|e| e.to_string())?),
        };
        Ok(source)
    }
}

#[cfg(test)]
mod tests;
