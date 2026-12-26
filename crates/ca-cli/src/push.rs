//! Telling the person who is not looking that a run waits for them, ended or failed: a push to an ntfy-style address
//! of their own (`notify.push`), and from the terminal's chat a notice on the desktop (`notify.desktop`). Both are off
//! until set. Used by the terminal's chat, `-p` runs, the IDE's driver and schedules.
//!
//! - A notice says what happened, the folder's name and how long it took ([`words`]). Never the prompt, the answer, a
//!   command or a path: it goes through somebody's server and shows on a locked screen.
//! - The address works as a password. It is a [`Secret`] here, no error has it (what the HTTP client says is put in words
//!   of our own, [`refused_by`]), and the settings reach no face or list with it (`notify.push` is an object, which
//!   those leave out).
//! - It is sent from a thread of its own and waits a few seconds at most: a server that is away costs the turn
//!   nothing. A push that did not get through for that reason is kept and sent again ([`kept`]).
//! - One event is one notice, and an hour has a most of them (`notify.perHour`), counted in one file for every Code
//!   Arena of this computer ([`limit`]).
//!
//! When to tell is [`teller`]'s: after how long, and whether the person seems away.

pub mod command;
pub mod kept;
mod limit;
pub mod teller;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use ca_core::Secret;
use ca_settings::{Env, Settings, schema};
use serde_json::Value;

/// How long the push may take in all, and how long the keyring and the desktop's program may.
const PUSH_WAIT: Duration = Duration::from_secs(5);
const PROGRAM_WAIT: Duration = Duration::from_secs(3);

/// How long a program that ends waits for its notice to be sent.
pub const LAST_WAIT: Duration = Duration::from_secs(8);

/// The keyring's service the token is kept under, by the address's host: another host never meets it.
const SERVICE: &str = "code-arena-notify";

/// The longest a folder's name is said.
const NAME_MOST: usize = 60;

/// What a notice tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The run goes on once the person has answered.
    Waits,
    Done,
    /// It ended with work left: at a limit, blocked, or not finished.
    Unfinished,
    Failed,
    /// `code-arena notify test`.
    Test,
}

impl What {
    /// How a turn that ended well is told: a goal met is done, whatever its last turn's words were.
    pub fn of_turn(o: &ca_agent::TurnOutcome, goals: &ca_agent::goal::Goals) -> What {
        let met = goals.current.as_ref().is_some_and(|g| g.status == ca_agent::goal::MET);
        if !met && (o.blocked || o.unfinished.is_some() || o.cost_limit.is_some()) {
            What::Unfinished
        } else {
            What::Done
        }
    }

    /// How a `-p` run that ended with this code is told; none for one that was asked to stop.
    pub fn of_exit(code: i32) -> Option<What> {
        match code {
            0 => Some(What::Done),
            crate::run::NEEDS_DECISION => Some(What::Waits),
            crate::run::LIMIT | crate::run::UNFINISHED => Some(What::Unfinished),
            c if c > 128 => None,
            _ => Some(What::Failed),
        }
    }
}

/// The whole of what a notice says.
pub fn words(what: What, folder: &str, took: Duration) -> String {
    let time = crate::run::took_words(took.as_millis() as u64);
    match what {
        What::Waits => format!("Waits for you: {folder} (after {time})"),
        What::Done => format!("Done: {folder} ({time})"),
        What::Unfinished => format!("Ended with work left: {folder} ({time})"),
        What::Failed => format!("Failed: {folder} ({time})"),
        What::Test => "A test: notices of Code Arena arrive here.".into(),
    }
}

/// A folder's own name as a notice says it: no path, and nothing a terminal or a header would read as its own.
pub fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(NAME_MOST).collect();
    if name.trim().is_empty() { "a folder".into() } else { name }
}

/// What a server asks for besides the address.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    None,
    /// In the keyring, under the address's host.
    Keyring,
    /// From a variable the person named.
    Given(Secret),
}

/// Where a push goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Push {
    address: Secret,
    pub host: String,
    token: Token,
    /// The person let this one host be on this machine or its network.
    private: bool,
    /// Phones are switched on: a press on the notice opens the app for them ([`WAITING`]).
    phones: bool,
}

/// The app's own address for what waits for the person. It says nothing of what that is: it goes through somebody's
/// server, as the words do.
const WAITING: &str = "codearena://waiting";

impl Push {
    /// As the person set it.
    fn set(settings: &Settings) -> Result<Option<Push>, String> {
        let push = Push::of(&settings.persons(&schema::NOTIFY_PUSH), ca_settings::env::named)?;
        Ok(push.map(|p| Push { phones: crate::phone::on(settings), ..p }))
    }

    /// `notify.push` read, a `${NAME}` as `var` gives it: none when it names no address; else why it cannot be used, in
    /// words that never have the address or the token.
    pub fn of(v: &Value, var: impl Fn(&str) -> Option<String>) -> Result<Option<Push>, String> {
        let text = |k: &str| v[k].as_str().map(str::trim).filter(|t| !t.is_empty());
        let named = |k: &str, t: &str| match ca_settings::env::expand_with(t, &var) {
            (full, missing) if missing.is_empty() => Ok(full.trim().to_string()),
            (_, missing) => Err(format!("notify.push's {k} names {}, which is not set", missing.join(", "))),
        };
        let Some(url) = text("url") else { return Ok(None) };
        let address = named("url", url)?;
        let read = url::Url::parse(&address).map_err(|_| "notify.push's url is not an address".to_string())?;
        if !matches!(read.scheme(), "http" | "https") {
            return Err("notify.push's url is not an https address".into());
        }
        if !read.username().is_empty() || read.password().is_some() {
            return Err("notify.push's url has a user or a password in it: a token goes in its token".into());
        }
        let bare = |h: &str| h.trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
        let host = read.host_str().map(bare).filter(|h| !h.is_empty()).ok_or("notify.push's url has no host")?;
        if read.path().trim_matches('/').is_empty() {
            return Err("notify.push's url names no topic: it is SERVER/TOPIC".into());
        }
        let private = text("privateHost").is_some_and(|h| bare(h) == host);
        if read.scheme() == "http" && !private {
            return Err("notify.push's url is http, which shows the topic to everyone on the way: use https".into());
        }
        let token = match text("token") {
            None => Token::None,
            Some("keyring") => Token::Keyring,
            Some(t) if t.contains("${") => Token::Given(Secret::new(named("token", t)?)),
            Some(_) => {
                return Err(
                    "notify.push's token is written in the settings file: keep it with code-arena notify token \
                            and write \"keyring\" there, or name a variable, ${NAME}"
                        .into(),
                );
            }
        };
        Ok(Some(Push { address: Secret::new(address), host, token, private, phones: false }))
    }

    /// Whether the address itself is one a push may not go to, before any name is looked up.
    fn refused(&self) -> Option<String> {
        if self.private {
            return None;
        }
        let why = if self.host == "localhost" || self.host.ends_with(".localhost") {
            "this machine"
        } else {
            self.host.parse::<std::net::IpAddr>().ok().and_then(ca_net::fetch::refused_address)?
        };
        Some(private_words(&self.host, why))
    }

    #[cfg(test)]
    async fn post(&self, text: &str, what: What, keyring: &FindToken) -> Result<u16, String> {
        self.attempt(text, what, keyring).await.map_err(|(why, _)| why)
    }

    /// One notice posted: the status the server answered with, or why it was not taken. Waits [`PUSH_WAIT`] at most and
    /// follows no redirect.
    /// With why it was not taken: whether the same may get through later (no network, a server away or busy).
    async fn attempt(&self, text: &str, what: What, keyring: &FindToken) -> Result<u16, (String, bool)> {
        if let Some(why) = self.refused() {
            return Err((why, false));
        }
        let token = match &self.token {
            Token::None => None,
            Token::Given(t) => Some(t.clone()),
            Token::Keyring => Some(keyring(self.host.clone()).await.ok_or((
                "the keyring gave no token for this server: code-arena notify token keeps one".to_string(),
                false,
            ))?),
        };
        // The resolver keeps only the addresses a push may go to, so a name that leads into the network is refused too.
        let client = ca_net::fetch::plain_client(!self.private)
            .map_err(|_| ("no connection could be set up".to_string(), false))?;
        let mut r = client
            .post(self.address.expose())
            .header("Title", ca_core::PRODUCT)
            .header("Priority", if what == What::Waits { "4" } else { "3" })
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(text.to_string());
        if self.phones {
            r = r.header("Click", WAITING);
        }
        if let Some(t) = token {
            r = r.bearer_auth(t.expose());
        }
        let answer = tokio::time::timeout(PUSH_WAIT, r.send())
            .await
            .map_err(|_| (format!("{} did not answer within {} seconds", self.host, PUSH_WAIT.as_secs()), true))?
            .map_err(|e| (refused_by(&self.host, e), true))?;
        let status = answer.status();
        let why = match status.as_u16() {
            s if status.is_success() => return Ok(s),
            s @ (401 | 403) => format!("{} answered {s}: it wants a token, or another one", self.host),
            s @ 429 => format!("{} answered {s}: too many notices for it", self.host),
            s if status.is_redirection() => format!("{} answered {s}, a redirect, which is not followed", self.host),
            s => format!("{} answered {s}", self.host),
        };
        Err((why, matches!(status.as_u16(), 408 | 429 | 500..=599)))
    }
}

fn private_words(host: &str, why: &str) -> String {
    format!("{host} is {why}, where a push does not go: \"privateHost\": \"{host}\" in notify.push allows it")
}

/// Why the HTTP client could not send, in words of our own: its own hold the address.
fn refused_by(host: &str, e: reqwest::Error) -> String {
    use ca_net::NetError;
    // Its address is taken out first: a topic with "certificate" in it is not what went wrong.
    let e = e.without_url();
    // The resolver's own refusal comes inside an error about the name, which would be said not to resolve.
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        if c.to_string().contains("which a fetch may not reach") {
            return private_words(host, "on this machine or its network");
        }
        cause = c.source();
    }
    match ca_net::explain(&e) {
        NetError::Certificate { .. } => format!("the certificate of {host} is not trusted"),
        NetError::Resolve { .. } => format!("the name {host} does not resolve"),
        NetError::Timeout { .. } => format!("{host} did not answer in time"),
        _ => format!("{host} could not be reached"),
    }
}

/// Finds the token kept for a host.
type FindToken = Arc<dyn Fn(String) -> std::pin::Pin<Box<dyn Future<Output = Option<Secret>> + Send>> + Send + Sync>;

/// The system's keyring, asked when a notice is sent, a few seconds at most.
fn keyring() -> FindToken {
    Arc::new(|host| {
        Box::pin(async move {
            let k = ca_tools::vm::login::Keyring::here()?;
            let r = ca_tools::vm::run::exec(&k.lookup_in(SERVICE, "server", &host), PROGRAM_WAIT).await;
            let token = r.out.trim();
            (r.ok() && !token.is_empty()).then(|| Secret::new(token))
        })
    })
}

/// How the desktop is told.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Desktop {
    /// The terminal says it: what it is written, with the words in the middle.
    Terminal { before: &'static str, after: &'static str },
    /// The system's own program.
    System,
}

/// The way this terminal says a notice, by its name; the system's where it has none that is known, or where another
/// program (tmux, screen) is between.
fn desktop_of(env: &Env, terminal: bool) -> Desktop {
    let term = env.get("TERM").unwrap_or_default();
    let between = env.get("TMUX").is_some() || term.starts_with("tmux") || term.starts_with("screen");
    if !terminal || between {
        return Desktop::System;
    }
    let named = env.get("TERM_PROGRAM").unwrap_or_default();
    if term == "xterm-kitty" {
        Desktop::Terminal { before: "\x1b]99;;Code Arena: ", after: "\x1b\\" }
    } else if term.starts_with("foot") || term.starts_with("rxvt-unicode") {
        Desktop::Terminal { before: "\x1b]777;notify;Code Arena;", after: "\x07" }
    } else if term == "xterm-ghostty" || matches!(named, "iTerm.app" | "WezTerm" | "ghostty") {
        Desktop::Terminal { before: "\x1b]9;Code Arena: ", after: "\x07" }
    } else {
        Desktop::System
    }
}

impl Desktop {
    async fn say(&self, text: &str) -> Result<&'static str, String> {
        match self {
            Desktop::Terminal { before, after } => {
                crate::ui::out(&format!("{before}{text}{after}"));
                Ok("said by this terminal")
            }
            Desktop::System => {
                let (program, args) = ca_core::desktop::command(std::env::consts::OS, ca_core::PRODUCT, text)
                    .ok_or("this system has no known way to say one")?;
                let r = ca_tools::vm::run::exec(&ca_tools::vm::run::Call::new(&program, &[]).args(args), PROGRAM_WAIT)
                    .await;
                if r.ok() { Ok("said on the desktop") } else { Err(format!("{program} did not say it")) }
            }
        }
    }
}

/// Who sends the notices of one run: what the person set, and the folder it works in.
#[derive(Clone)]
pub struct Sender {
    /// The settings folder, where the hour's notices are counted.
    config: PathBuf,
    folder: String,
    push: Result<Option<Push>, String>,
    desktop: Option<Desktop>,
    after: Duration,
    per_hour: usize,
    keyring: FindToken,
}

impl Sender {
    /// None when no notice is set. `desktop`: this is the terminal's chat, which may tell the desktop too.
    pub fn of(settings: &Settings, config: &Path, folder: &Path, desktop: bool) -> Option<Sender> {
        if crate::bench::on() {
            return None;
        }
        let push = Push::set(settings);
        let desktop = (desktop && settings.bool(&schema::NOTIFY_DESKTOP))
            .then(|| desktop_of(settings.env(), std::io::IsTerminal::is_terminal(&std::io::stdout())));
        if matches!(push, Ok(None)) && desktop.is_none() {
            return None;
        }
        if let Ok(Some(p)) = &push {
            crate::log::hide(p.address.expose());
        }
        // What an outage left unsent goes now, beside the run.
        if let Ok(Some(p)) = &push
            && !kept::all(config).is_empty()
        {
            kept::retry(config.to_path_buf(), p.clone(), keyring(), Duration::ZERO);
        }
        Some(Sender {
            config: config.to_path_buf(),
            folder: folder_name(folder),
            push,
            desktop,
            after: Duration::from_secs(settings.integer(&schema::NOTIFY_AFTER).max(0) as u64),
            per_hour: settings.integer(&schema::NOTIFY_PER_HOUR).max(1) as usize,
            keyring: keyring(),
        })
    }

    /// How long a run has to have taken before it is told of.
    pub fn after(&self) -> Duration {
        self.after
    }

    /// Tells it, from a thread of its own, unless the hour has had its notices. What comes back says how each way went
    /// once they are over; nobody has to wait for it.
    pub fn tell(&self, what: What, took: Duration) -> Receiver<Vec<Said>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let me = self.clone();
        std::thread::spawn(move || {
            if limit::may_send(&me.config, me.per_hour, limit::now()) {
                let _ = tx.send(me.send(what, took));
            }
        });
        rx
    }

    /// Tells it now, on this thread (which must be no runtime's), whatever the hour had.
    fn send(&self, what: What, took: Duration) -> Vec<Said> {
        let text = words(what, &self.folder, took);
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return vec![] };
        let mut said = Vec::new();
        rt.block_on(async {
            if let Some(d) = &self.desktop {
                said.push(Said { way: "Desktop", result: d.say(&text).await.map(str::to_string) });
            }
            let result = match &self.push {
                Ok(None) => return,
                Err(why) => Err(why.clone()),
                Ok(Some(p)) => match p.attempt(&text, what, &self.keyring).await {
                    Ok(status) => Ok(format!("{} took it ({status})", p.host)),
                    Err((why, later)) => {
                        if later && what != What::Test {
                            kept::keep(&self.config, &text, what, limit::now());
                            let (config, keyring) = (self.config.clone(), self.keyring.clone());
                            kept::retry(config, p.clone(), keyring, Duration::from_secs(30));
                        }
                        Err(why)
                    }
                },
            };
            said.push(Said { way: "Push", result });
        });
        // A name still being looked up does not hold it.
        rt.shutdown_background();
        said
    }
}

/// What the person's settings of the push hold that works as a password, for who looks for such in a text: the address,
/// and a token that a variable gives. Not the topic alone, which may be a word that stands in many a text.
pub fn secrets(settings: &Settings) -> Vec<String> {
    let Ok(Some(p)) = Push::set(settings) else { return vec![] };
    let token = match &p.token {
        Token::Given(t) => Some(t.expose().to_string()),
        Token::None | Token::Keyring => None,
    };
    std::iter::once(p.address.expose().to_string()).chain(token).collect()
}

/// The pushes an outage left unsent, sent now (`schedule due`); waits for it.
pub fn send_kept(settings: &Settings, config: &Path) {
    let Ok(Some(push)) = Push::set(settings) else { return };
    if !crate::bench::on() && !kept::all(config).is_empty() {
        let config = config.to_path_buf();
        // A thread of its own: the caller may be a runtime's.
        let _ = std::thread::spawn(move || kept::flush_now(&config, &push, &keyring())).join();
    }
}

/// How one way of telling went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub way: &'static str,
    pub result: Result<String, String>,
}

impl Said {
    pub fn line(&self) -> String {
        match &self.result {
            Ok(done) => format!("{}: {done}.", self.way),
            Err(why) => format!("{}: not sent: {why}.", self.way),
        }
    }
}

/// A run that ended, told of when it took long enough, and waited for a while: the program ends after it.
pub fn tell_last(sender: Option<Sender>, what: Option<What>, took: Duration) -> Vec<Said> {
    let (Some(s), Some(what)) = (sender, what) else { return vec![] };
    if took < s.after() {
        return vec![];
    }
    s.tell(what, took).recv_timeout(LAST_WAIT).unwrap_or_default()
}

/// The same for a program that may be asked to stop meanwhile (`stop`): the notice is not waited for then.
pub async fn tell_last_unless(
    sender: Option<Sender>,
    what: Option<What>,
    took: Duration,
    stop: impl Future<Output = ()>,
) -> Vec<Said> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    // No task of the runtime's: its end would wait for one.
    std::thread::spawn(move || tx.send(tell_last(sender, what, took)));
    tokio::select! {
        said = rx => said.unwrap_or_default(),
        () = stop => vec![],
    }
}
