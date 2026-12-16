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
//! unverified in `docs/APP_SOURCES.md`, and what they say that is not recognised fails closed.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub mod acp;
pub mod claude;
#[cfg(test)]
mod fake;
pub mod peer;
pub mod probe;
mod turn;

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

static SHARED_USE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// This process serves a session that someone else may drive (`ide --connect`: Arena's web; `ide --stdio`: a window
/// on another computer): no app source runs in it, for the apps' terms hold them to their own person, on their own
/// machine. `why` is said when one is asked for.
pub fn set_shared_use(why: &str) {
    let _ = SHARED_USE.set(why.to_string());
}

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
        if dir.as_os_str().is_empty() {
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

fn runnable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    if !m.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

/// Why an app's turn could not be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    /// It is not installed, or not on PATH.
    Missing(AppKind),
    /// The app says the person is not signed in.
    SignIn(AppKind),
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
                k.product(),
                k.program()
            ),
            AppError::SignIn(k) => write!(f, "{} is not signed in: {}", k.product(), k.sign_in_hint()),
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
}

/// How an app is started: where it is, and the variables it gets.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub env: Vec<(String, String)>,
}

/// The session's app sources: which the person turned on, why none may run here, and the one running.
/// The app running for a session, and what it was started for.
pub(crate) struct Live {
    pub key: String,
    pub source: Box<dyn Source>,
    pub unfinished: bool,
}

pub(crate) type Slot = std::sync::Arc<std::sync::Mutex<Option<Live>>>;

/// How long a stopped turn of an app's may take to end once it is told to cancel.
const SETTLE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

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
    /// The app running for the session: what it was started for, and whether a turn of its was stopped before it
    /// ended (dropped where it was: the person stopped it). Shared with the turn that holds it, which puts it back
    /// however it ends.
    live: Slot,
    /// Each app's session, kept to go on with (Claude Code's is resumed by it; the others' by their process).
    pub sessions: std::collections::HashMap<AppKind, String>,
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

    /// How `kind` is started, or why it cannot be.
    pub fn launch(&self, kind: AppKind) -> Result<Launch, String> {
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        if let Some(why) = shared_use() {
            return Err(format!(
                "{} is not used here: {why}, and an app's sign-in is for its own person on their own machine",
                kind.product()
            ));
        }
        if !self.enabled.contains(&kind) {
            return Err(format!(
                "{} is off: turn it on in your own settings, \"apps.enabled\": [\"{}\"] (a project's settings cannot)",
                kind.product(),
                kind.name()
            ));
        }
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"));
        let program =
            find_program(kind.program(), path.as_deref()).ok_or_else(|| AppError::Missing(kind).to_string())?;
        Ok(Launch { program, env: self.env.clone().unwrap_or_else(own_env) })
    }

    /// The source running for `key`, when one is (another app's is ended). One whose last turn was stopped is told
    /// to cancel it and is heard to its end first; one that does not end it in time is ended, and started again.
    pub(crate) async fn take_live(&mut self, key: &str) -> Option<Box<dyn Source>> {
        let live = self.live.lock().ok()?.take()?;
        if live.key != key {
            return None;
        }
        let mut source = live.source;
        if live.unfinished {
            source.cancel().await;
            let settled = tokio::time::timeout(SETTLE_WAIT, async {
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
            })
            .await;
            if settled != Ok(true) {
                return None;
            }
        }
        Some(source)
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
            AppKind::Codex => {
                return Err(format!("{} is not yet a source this version can use", kind.product()));
            }
        };
        Ok(source)
    }
}

#[cfg(test)]
mod tests;
