//! SSH hosts, from the window's side: the hosts `~/.ssh/config` names, a host as typed (`user@host[:port]`), and the
//! system's own `ssh`. Code Arena has no SSH of its own: the person's OpenSSH, their `~/.ssh/config`, their agent and
//! their keys are what sign in.
//!
//! - [`line`]: the one ssh of a window. It is signed in once, and over it the host is looked at (its system, its home, the
//!   Code Arena there that matches this one: `~/.code-arena/bin/code-arena-VERSION`, then `~/.code-arena/bin/code-arena`,
//!   then `code-arena` on its PATH, by `--version`), a build is put there, folders are listed, and the session
//!   (`code-arena ide --stdio`, `remote_face.rs`) runs.
//! - [`ask`]: ssh's questions (a password, a new host's key), asked in the window.
//! - [`build`]: where a host's build comes from: this computer, or a release it fetches. Nothing is ever downloaded on
//!   the host.
//! - forward: `ssh -L` for a port of the host's localhost, at the same port here when it is free. It is open once the
//!   host's command says so: ssh binds its local forwards before it runs the command (`ExitOnForwardFailure`: or
//!   ends), so the words prove the port here is ssh's, not another program's that took it first.
//! - fetch: a file of the host's copied here (`cat`), to be opened here.
//!
//! The last two, and a Stop brought to a host once the window has gone, are an ssh of their own with `BatchMode=yes`:
//! nobody is asked anything there.
//!
//! `CODE_ARENA_SSH` names another ssh program (a test's).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::process::Command;

pub mod ask;
pub mod build;
pub mod known;
pub mod line;

/// A host as the person names it: a `~/.ssh/config` name or `[user@]host[:port]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

impl Target {
    /// `[user@]host[:port]` (`[::1]:2222` for an IPv6 address with a port); nothing ssh would read as an option.
    pub fn parse(typed: &str) -> Result<Target, String> {
        let t = typed.trim();
        if t.is_empty() {
            return Err("Name a host: user@host, host:port, or a Host of ~/.ssh/config.".into());
        }
        if t.starts_with('-') || t.chars().any(|c| c.is_whitespace() || c.is_control() || "'\"`$;&|<>\\".contains(c)) {
            return Err(format!("\"{t}\" is not a host's name."));
        }
        let (user, rest) = match t.rsplit_once('@') {
            Some((u, r)) if !u.is_empty() => (Some(u.to_string()), r),
            Some(_) => return Err(format!("\"{t}\" names no user before the @.")),
            None => (None, t),
        };
        let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
            let (h, after) = inner.split_once(']').ok_or_else(|| format!("\"{t}\" has a [ and no ]."))?;
            match after.strip_prefix(':') {
                Some(p) => (h.to_string(), Some(port_of(p, t)?)),
                None if after.is_empty() => (h.to_string(), None),
                None => return Err(format!("\"{t}\" is not a host's name.")),
            }
        } else {
            match rest.split_once(':') {
                // One colon: a port; more is an IPv6 address without one.
                Some((h, p)) if !p.contains(':') => (h.to_string(), Some(port_of(p, t)?)),
                _ => (rest.to_string(), None),
            }
        };
        if host.is_empty() || host.starts_with('-') {
            return Err(format!("\"{t}\" names no host."));
        }
        Ok(Target { user, host, port })
    }

    /// As it is shown and kept: `user@host:port`, each part there when given.
    pub fn label(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let mut s = match &self.user {
            Some(u) => format!("{u}@{host}"),
            None => host,
        };
        if let Some(p) = self.port {
            s.push_str(&format!(":{p}"));
        }
        s
    }

    /// The host as a person types it after `ssh` or `ssh-copy-id`: `-p 2222 user@host` (a label's `host:2222` is a
    /// name to both).
    pub fn typed(&self) -> String {
        let args = self.args();
        args.iter().filter(|a| *a != "--").cloned().collect::<Vec<_>>().join(" ")
    }

    /// ssh's destination and port: `-p PORT`, then `--` and `user@host` (never read as an option).
    fn args(&self) -> Vec<String> {
        let mut a = Vec::new();
        if let Some(p) = self.port {
            a.extend(["-p".to_string(), p.to_string()]);
        }
        a.push("--".into());
        a.push(match &self.user {
            Some(u) => format!("{u}@{}", self.host),
            None => self.host.clone(),
        });
        a
    }
}

fn port_of(p: &str, t: &str) -> Result<u16, String> {
    p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| format!("\"{t}\" has no port after the colon."))
}

/// The hosts a `~/.ssh/config` text names (`Host` lines), patterns (`*`, `?`, `!`) left out, each once, in order.
pub fn hosts_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((word, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        if !word.eq_ignore_ascii_case("host") {
            continue;
        }
        for name in rest.split_whitespace().map(|n| n.trim_matches('"')) {
            if name.is_empty() || name.contains(['*', '?', '!']) || out.iter().any(|o| o == name) {
                continue;
            }
            out.push(name.to_string());
        }
    }
    out
}

/// The files a `~/.ssh/config` text includes (`Include`), as ssh finds them: from `~/.ssh` when not whole, a `*`
/// at the end of the name being every file of that folder.
fn includes(text: &str, ssh_dir: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((word, rest)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        if !word.eq_ignore_ascii_case("include") {
            continue;
        }
        for name in rest.split_whitespace() {
            let path = match name.strip_prefix("~/") {
                Some(r) => home.join(r),
                None if Path::new(name).is_absolute() => PathBuf::from(name),
                None => ssh_dir.join(name),
            };
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match (file.strip_suffix('*'), path.parent()) {
                (Some(start), Some(dir)) if !start.contains(['*', '?']) => {
                    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(start)))
                        .collect();
                    found.sort();
                    out.extend(found);
                }
                _ if !file.contains(['*', '?']) => out.push(path),
                _ => {}
            }
        }
    }
    out
}

/// The hosts the person's `~/.ssh/config` names, and those of the files it includes (one level deep).
pub fn config_hosts(home: &Path) -> Vec<String> {
    let dir = home.join(".ssh");
    let Ok(text) = std::fs::read_to_string(dir.join("config")) else { return Vec::new() };
    let mut all = hosts_in(&text);
    for f in includes(&text, &dir, home) {
        if let Ok(more) = std::fs::read_to_string(&f) {
            for h in hosts_in(&more) {
                if !all.contains(&h) {
                    all.push(h);
                }
            }
        }
    }
    all
}

/// A word in single quotes for the host's shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The system's ssh, or the one `CODE_ARENA_SSH` names.
#[derive(Debug, Clone)]
pub struct Ssh {
    pub program: PathBuf,
}

/// How long ssh is given to connect and sign in.
const CONNECT_TIMEOUT: u64 = 20;

/// What a host has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    /// `uname -s`: Linux, Darwin, …
    pub os: String,
    /// `uname -m`: x86_64, aarch64, arm64, …
    pub arch: String,
    pub home: String,
    /// The Code Arena there of this version, by its path.
    pub program: Option<String>,
    /// What tells that program from another put at its path: its CRC and size, as `cksum` says them; on a host
    /// without `cksum`, its SHA-256, or last its size and time as `ls -l` says them (another file of the same size
    /// put there in the same minute is not told from it then). None when none of them answered.
    pub mark: Option<String>,
    /// The others found, each "path: what its --version said".
    pub others: Vec<String>,
}

/// Whether this computer says it has a display to draw on.
fn has_display() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty())
}

/// No console of its own flashes up where this program has none (Windows).
fn no_console(c: &mut Command) {
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let _ = c;
}

/// The keep-alives a window's line may miss: 60 s, as long as the window waits while a turn runs.
const SESSION_MISSED: u32 = 12;

impl Ssh {
    /// The system's ssh, or the program `CODE_ARENA_SSH` names.
    pub fn system(env: &ca_settings::Env) -> Ssh {
        Ssh { program: PathBuf::from(env.get("CODE_ARENA_SSH").unwrap_or("ssh")) }
    }

    /// What every ssh here is given: no terminal, a time to connect, and a link that ends after `missed` keep-alives of
    /// 5 s without an answer. Through a connection the person's own ssh shares (`ControlMaster`) the keep-alive is that
    /// connection's, not this: a window's link also notices a host that says nothing by itself (`remote_window`).
    /// A `RemoteCommand` of the person's for the host (their `tmux`) would take the place of ours. No `LC_ALL`: with the
    /// `SendEnv LANG LC_*` many have it would arrive on the host, and take its UTF-8 away.
    fn args(&self, missed: u32) -> Vec<String> {
        let mut args = vec!["-T".to_string()];
        for o in [
            format!("ConnectTimeout={CONNECT_TIMEOUT}"),
            "ServerAliveInterval=5".into(),
            format!("ServerAliveCountMax={missed}"),
            "RemoteCommand=none".into(),
            "ForwardX11=no".into(),
        ] {
            args.extend(["-o".to_string(), o]);
        }
        args
    }

    /// An ssh nobody is behind: it asks nothing.
    fn unasked(&self, missed: u32) -> Command {
        let mut c = Command::new(&self.program);
        c.args(["-o", "BatchMode=yes"]).args(self.args(missed));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        no_console(&mut c);
        c
    }

    /// A shell script run on the host (in `sh`, whatever the person's login shell is).
    pub fn command(&self, t: &Target, script: &str) -> Command {
        let mut c = self.unasked(3);
        c.args(t.args()).arg(format!("sh -c {}", quote(script)));
        c
    }

    /// Why ssh did not start here: this computer's to mend, never tried again by itself.
    pub fn not_started(&self, e: &std::io::Error) -> Failed {
        let text = if e.kind() == std::io::ErrorKind::NotFound {
            format!("{} is not installed here: install OpenSSH's client.", self.program.display())
        } else {
            format!("{} could not be started: {e}", self.program.display())
        };
        Failed::new(Why::NoSsh, text)
    }

    /// The host's session started by an ssh of its own that asks nothing (see [`session_words`]).
    pub fn session(&self, t: &Target, program: &str, folder: Option<&str>, more: &[String]) -> Command {
        let mut c = self.unasked(SESSION_MISSED);
        c.stdin(Stdio::piped());
        c.args(t.args()).arg(session_words(program, folder, more));
        c
    }

    /// The host's `remote_port` on its localhost, here at 127.0.0.1: at the same port when it is free, else any.
    /// The forward lasts as long as the process returned is kept.
    pub async fn forward(&self, t: &Target, remote_port: u16) -> Result<(u16, tokio::process::Child), String> {
        self.forward_from(t, remote_port, free_port).await
    }

    /// The same, its port here picked by `pick`: a port another program took before ssh could bind it is given up
    /// for another, a few times at most; any other end is said as it is (a sign-in refused is never tried again).
    async fn forward_from(
        &self,
        t: &Target,
        remote_port: u16,
        mut pick: impl FnMut(u16) -> Option<u16>,
    ) -> Result<(u16, tokio::process::Child), String> {
        let mut taken = String::new();
        for _ in 0..FORWARD_TRIES {
            let local = pick(remote_port).ok_or("No port is free here for the forward.")?;
            match self.forward_at(t, local, remote_port).await {
                Ok(child) => return Ok((local, child)),
                Err(f) if f.why == Why::PortTaken => taken = f.text,
                Err(f) => return Err(f.text),
            }
        }
        Err(taken)
    }

    /// `ssh -L 127.0.0.1:local:localhost:remote_port`, once the host's command says it runs (the forward is bound
    /// by then); its input is kept open, which keeps the command waiting. Never through a shared connection (a
    /// `ControlMaster` of the person's): the forward would be the master's then, and outlive this ssh.
    async fn forward_at(&self, t: &Target, local: u16, remote_port: u16) -> Result<tokio::process::Child, Failed> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt};
        let mut c = self.unasked(3);
        c.stdin(Stdio::piped());
        c.args(["-o", "ControlMaster=no", "-o", "ControlPath=none"]);
        c.args(["-o", "ExitOnForwardFailure=yes", "-L", &format!("127.0.0.1:{local}:localhost:{remote_port}")]);
        c.args(t.args()).arg(format!("echo {FORWARD_OPEN}; exec cat"));
        let mut child = c.spawn().map_err(|e| self.not_started(&e))?;
        let stdout = child.stdout.take().ok_or_else(|| Failed::new(Why::Other, "ssh gave no output"))?;
        let mut lines = tokio::io::BufReader::new(stdout).lines();
        // What a login's files print before it is passed over.
        let open = async {
            while let Ok(Some(l)) = lines.next_line().await {
                if l.trim() == FORWARD_OPEN {
                    return true;
                }
            }
            false
        };
        match tokio::time::timeout(Duration::from_secs(CONNECT_TIMEOUT + 5), open).await {
            Ok(true) => {
                // Read to its end, so nothing the host says later fills the pipe.
                tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
                Ok(child)
            }
            Ok(false) => {
                let code =
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await.ok().and_then(|s| s.ok()?.code());
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), e.read_to_string(&mut err)).await;
                }
                Err(why_not(t, code, &err))
            }
            Err(_) => Err(Failed::new(
                Why::Unreachable,
                format!("The forward to {}:{remote_port} did not open in time.", t.label()),
            )),
        }
    }

    /// A file of the host's copied to `to` here, `most` bytes at most, readable by the person only; a folder says so.
    /// The host's word for its size is not taken for it: no more than `most` is read, nor waited for longer than
    /// [`FETCH_IDLE`] between two pieces; a copy there before is replaced only by a whole one.
    pub async fn fetch(&self, t: &Target, path: &str, to: &Path, most: u64) -> Result<(), String> {
        use tokio::io::AsyncReadExt;
        let p = quote(path);
        let script = format!(
            "if [ -d {p} ]; then exit 4; fi; s=$(wc -c < {p}) || exit 5; if [ \"$s\" -gt {most} ]; then exit 6; fi; \
             exec cat -- {p}"
        );
        let mut child = self.command(t, &script).spawn().map_err(|e| self.not_started(&e).text)?;
        let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(format!("ssh gave no output for {path}."));
        };
        // Its words read meanwhile (a host that filled its stderr would stop its output), a little of them kept.
        let words = tokio::spawn(async move {
            let mut said = Vec::new();
            let _ = (&mut err).take(64 * 1024).read_to_end(&mut said).await;
            let _ = tokio::io::copy(&mut err, &mut tokio::io::sink()).await;
            said
        });
        // Copied beside it first, under a name of this fetch's own (another of the same file may be on its way): a
        // copy there before is replaced only by a whole one.
        let part = part_of(to);
        let copied = copy_most(out, &part, most, FETCH_IDLE).await;
        if copied.is_err() {
            let _ = child.start_kill();
        }
        let code = match tokio::time::timeout(FETCH_IDLE, child.wait()).await {
            Ok(Ok(s)) => s.code(),
            _ => {
                let _ = child.start_kill();
                None
            }
        };
        let large = || format!("{path} is larger than {} MB: it is not copied here.", most / (1024 * 1024));
        let failed = match (code, copied) {
            (Some(0), Ok(())) => match std::fs::rename(&part, to) {
                Ok(()) => return Ok(()),
                Err(e) => format!("{}: {e}", to.display()),
            },
            (Some(4), _) => {
                format!("{path} is a folder on {}: this computer's file manager cannot show it.", t.label())
            }
            (Some(5), _) => format!("{path} could not be read on {}.", t.label()),
            (Some(6), _) | (_, Err(Cut::Large)) => large(),
            (_, Err(Cut::Idle)) => format!("{} stopped sending {path}: it is not copied here.", t.label()),
            (_, Err(Cut::Io(e))) => format!("{}: {e}", part.display()),
            (code, Ok(())) => {
                let said = words.await.unwrap_or_default();
                why_not(t, code, &String::from_utf8_lossy(&said)).text
            }
        };
        let _ = std::fs::remove_file(&part);
        Err(failed)
    }
}

/// `code-arena ide --stdio` for the host's shell, its input and output the link, with `more` of its options (`--resume
/// ID`, `--mode M`, …), each word quoted.
pub fn session_words(program: &str, folder: Option<&str>, more: &[String]) -> String {
    let mut line = format!("{} ide --stdio", quote(program));
    if let Some(f) = folder.filter(|f| !f.is_empty()) {
        line.push_str(&format!(" -C {}", quote(f)));
    }
    for w in more {
        line.push(' ');
        line.push_str(&quote(w));
    }
    line
}

/// The program on the host that lists its folders, one asked after another.
pub fn folders_words(program: &str) -> String {
    format!("{} ide --stdio --folders", quote(program))
}

/// What kept ssh from doing what it was asked: whether it may mend by itself (a host down, a link gone), or waits
/// for the person (a key, a host key, ssh itself), whatever words say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The host's key is not known here, and was not taken.
    HostKey,
    /// It is another than the one this computer knows.
    HostKeyChanged,
    /// The host let nobody in: no key it takes, a wrong password.
    Auth,
    /// The host's own question (a code) was not answered as it wants.
    SecondFactor,
    /// ssh asks something, and nobody was there to answer; or the answer came too late.
    Asks,
    /// The person cancelled.
    Cancelled,
    /// The host's name is not found, it does not answer, or the link to it went.
    Unreachable,
    /// This computer has no ssh to run.
    NoSsh,
    /// The host has no Code Arena of this version to run, and none was put there.
    NoProgram,
    /// Signed in, and the host has no `sh`.
    NoShell,
    /// The host runs Windows.
    Windows,
    /// The host said more than it may.
    Much,
    /// The port here a forward was to listen on was taken first by another program.
    PortTaken,
    /// Anything else ssh or the host said.
    Other,
}

impl Why {
    /// As `remote_connect` and `remote_link` say it (`why`).
    pub fn name(self) -> &'static str {
        match self {
            Why::HostKey => "host_key",
            Why::HostKeyChanged => "host_key_changed",
            Why::Auth => "sign_in",
            Why::SecondFactor => "second_factor",
            Why::Asks => "asks",
            Why::Cancelled => "cancelled",
            Why::Unreachable => "unreachable",
            Why::NoSsh => "no_ssh",
            Why::NoProgram => "no_program",
            Why::Windows => "windows",
            Why::NoShell | Why::Much | Why::PortTaken | Why::Other => "other",
        }
    }
}

/// Why ssh did not do what it was asked: its kind, and the person's words with what to do about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Failed {
    pub why: Why,
    pub text: String,
    /// What the window can offer beside the words: `command` (to be copied), or `folder` and `file` (which build is to be
    /// put where).
    pub more: Map<String, Value>,
}

impl Failed {
    pub fn new(why: Why, text: impl Into<String>) -> Failed {
        Failed { why, text: text.into(), more: Map::new() }
    }

    fn with(mut self, key: &str, value: impl Into<String>) -> Failed {
        self.more.insert(key.into(), Value::String(value.into()));
        self
    }

    /// Whether trying again by itself would only try the same sign-in again (a host's lockout counts each one), or do
    /// what the person has to decide: it waits for the person.
    pub fn waits(&self) -> bool {
        !matches!(self.why, Why::Unreachable | Why::PortTaken | Why::Other | Why::NoShell | Why::Much)
    }

    /// `error`, `why` and what else there is, as the window is told.
    pub fn said(&self) -> Map<String, Value> {
        let mut m = self.more.clone();
        m.insert("error".into(), Value::String(self.text.clone()));
        m.insert("why".into(), Value::String(self.why.name().into()));
        m
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// ssh's own last word of `stderr`: that of a jump host's ssh, when only this one's words about losing it follow.
fn last_word(stderr: &str) -> &str {
    let after = ["Connection closed by UNKNOWN", "kex_exchange_identification:", "ssh_exchange_identification:"];
    let all: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let said = all.iter().rev().find(|l| !after.iter().any(|a| l.starts_with(a)));
    said.or(all.last()).copied().unwrap_or("")
}

/// The host's name as `known_hosts` has it, from ssh's "Host key for [box]:2222 has changed …": only when it is a name
/// and nothing else, as it goes into a command.
fn changed_name(stderr: &str) -> Option<&str> {
    let name = |l: &'_ str| -> Option<(usize, usize)> {
        let at = l.strip_prefix("Host key for ")?.find(" has changed")?;
        Some(("Host key for ".len(), "Host key for ".len() + at))
    };
    let line = stderr.lines().map(str::trim).rfind(|l| name(l).is_some())?;
    let (from, to) = name(line)?;
    let of = &line[from..to];
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_:[]%".contains(c);
    (!of.is_empty() && !of.starts_with('-') && of.chars().all(plain)).then_some(of)
}

/// ssh's words for a host whose key is another now, naming none.
const CHANGED: &str = "REMOTE HOST IDENTIFICATION HAS CHANGED\nHost key verification failed.";

/// Why ssh did not do what it was asked, in the person's words, with what to do about it. A key or a host key
/// refused is ssh's own end (255) with ssh's own last word; the same words from a program on the host are only its
/// words. The kinds are told by ssh's own part of a line, which is in English everywhere; the system's part ("Connection
/// refused") may be in the person's language, and is only shown.
pub fn why_not(t: &Target, code: Option<i32>, stderr: &str) -> Failed {
    let (host, typed) = (t.label(), t.typed());
    let last = last_word(stderr).to_string();
    let lower = last.to_lowercase();
    let has = |s: &str| lower.contains(s);
    let ssh_s = code == Some(255);
    if ssh_s && has("host key verification failed") {
        if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") || changed_name(stderr).is_some() {
            let name = changed_name(stderr).map(str::to_string).unwrap_or_else(|| match t.port {
                Some(p) => format!("[{}]:{p}", t.host),
                None => t.host.clone(),
            });
            let command = format!("ssh-keygen -R {}", quote(&name));
            return Failed::new(
                Why::HostKeyChanged,
                format!(
                    "The key of {name} is not the one this computer knows. Either it was installed anew, or somebody is \
                     between you and it. Ask its administrator. If it was installed anew, remove the old key with \
                     {command}, then Reconnect."
                ),
            )
            .with("command", command);
        }
        return Failed::new(
            Why::HostKey,
            format!(
                "{host}'s host key is not known here, and was not taken. Reconnect in a window to be asked, or connect \
                 once with ssh {typed} in a terminal."
            ),
        );
    }
    let taken = lower.split_once("permission denied (").and_then(|(_, m)| m.split_once(')')).map(|(m, _)| m);
    if ssh_s && taken == Some("keyboard-interactive") {
        return Failed::new(
            Why::SecondFactor,
            format!(
                "{host} has a question of its own (a code, say), and did not get the answer it wants. Reconnect in a \
                 window to be asked again."
            ),
        );
    }
    if ssh_s && (has("permission denied") || has("too many authentication failures")) {
        let plain = |c: char| c.is_ascii_lowercase() || ",- ".contains(c);
        let takes = match taken.filter(|m| !m.is_empty() && m.len() < 100 && m.chars().all(plain)) {
            Some(m) => format!(" (it takes: {})", m.replace(',', ", ")),
            None => String::new(),
        };
        return Failed::new(
            Why::Auth,
            format!(
                "{host} did not let you in{takes}. Look at the user's name, then Reconnect. With a key nothing is asked: \
                 ssh-copy-id {typed} puts yours there, ssh-add gives it to the agent."
            ),
        );
    }
    let all = stderr.to_lowercase();
    if ssh_s && (all.contains("address already in use") || all.contains("cannot listen to port")) {
        return Failed::new(Why::PortTaken, format!("A port here for {host}'s forward was taken: {last}"));
    }
    if ssh_s && (has("could not resolve hostname") || has("name or service not known")) {
        return Failed::new(Why::Unreachable, format!("{host} is not a host this computer can find: {last}"));
    }
    if ssh_s && (has("connection refused") || has("timed out") || has("no route to host")) {
        return Failed::new(Why::Unreachable, format!("{host} could not be reached: {last}"));
    }
    let text = match code {
        Some(255) if !last.is_empty() => format!("ssh could not connect to {host}: {last}"),
        _ if !last.is_empty() => format!("On {host}: {last}"),
        Some(c) => format!("ssh to {host} ended with exit code {c}."),
        None => format!("ssh to {host} was stopped."),
    };
    // ssh's own end with words it has no kind for (a link reset, a proxy gone): tried again as a link that went.
    Failed::new(if ssh_s { Why::Unreachable } else { Why::Other }, text)
}

/// Why the line ended once it was signed in. Its last words may all be the host's then, and its end too (ssh ends as the
/// command there did): whatever they look like, they say nothing of a key or a sign-in, and no command to run comes of
/// them.
pub fn why_ended(t: &Target, code: Option<i32>, stderr: &str) -> Failed {
    let (host, last) = (t.label(), last_word(stderr));
    if code == Some(255) {
        let text = if last.is_empty() { "." } else { &format!(": {last}") };
        return Failed::new(Why::Unreachable, format!("The link to {host} dropped{text}"));
    }
    let text = match code {
        _ if !last.is_empty() => format!("On {host}: {last}"),
        Some(c) => format!("ssh to {host} ended with exit code {c}."),
        None => format!("ssh to {host} was stopped."),
    };
    Failed::new(Why::Other, text)
}

/// A host that runs Windows, which has no `sh` to begin with.
pub fn windows(t: &Target) -> Failed {
    Failed::new(Why::Windows, format!("{} runs Windows, which cannot be a host yet.", t.label()))
}

fn probe_of(text: &str) -> Probe {
    let mut p = Probe::default();
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("ca_os=") {
            p.os = v.to_string();
        } else if let Some(v) = line.strip_prefix("ca_arch=") {
            p.arch = v.to_string();
        } else if let Some(v) = line.strip_prefix("ca_home=") {
            p.home = v.to_string();
        } else if let Some(v) = line.strip_prefix("ca_found=") {
            let mut parts = v.splitn(3, '\t');
            let (path, said) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let mark = parts.next().map(str::trim).filter(|m| !m.is_empty());
            let version = said.split_whitespace().nth(1).unwrap_or("");
            if version == ca_core::VERSION && p.program.is_none() {
                p.program = Some(path.to_string());
                p.mark = mark.map(str::to_string);
            } else if p.program.as_deref() != Some(path) {
                let said = if said.is_empty() { "it did not say its version" } else { said };
                p.others.push(format!("{path}: {said}"));
            }
        }
    }
    p
}

/// What the forward's command on the host says once it runs.
const FORWARD_OPEN: &str = "ca_forward_open";

/// How many ports here a forward tries when each was taken before ssh bound it.
const FORWARD_TRIES: usize = 3;

/// A port here for a forward: `wanted` when it is free on 127.0.0.1, else one the system gives.
fn free_port(wanted: u16) -> Option<u16> {
    let free = |p: u16| std::net::TcpListener::bind(("127.0.0.1", p)).ok().and_then(|l| l.local_addr().ok());
    free(wanted).or_else(|| free(0)).map(|a| a.port())
}

/// Where a fetch to `to` is copied before it is whole: beside it, a name of this process's and this fetch's own.
fn part_of(to: &Path) -> PathBuf {
    static FETCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = FETCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    to.with_file_name(format!(".{name}.{}-{n}.part", std::process::id()))
}

/// The longest a fetch waits for the host's next piece of a file.
pub const FETCH_IDLE: Duration = Duration::from_secs(60);

/// Why a copy stopped before its end.
#[derive(Debug)]
pub(crate) enum Cut {
    /// More than the most was said.
    Large,
    /// Nothing was said for the while given.
    Idle,
    Io(std::io::Error),
}

/// What `from` says written to a new file at `to` (one there before taken away), readable by the person only:
/// `most` bytes at most, each piece within `idle` of the one before. A copy cut short is taken away.
pub(crate) async fn copy_most(
    mut from: impl tokio::io::AsyncRead + Unpin,
    to: &Path,
    most: u64,
    idle: Duration,
) -> Result<(), Cut> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let copied = async {
        let _ = tokio::fs::remove_file(to).await;
        let mut open = tokio::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        open.mode(0o600);
        let mut file = open.open(to).await.map_err(Cut::Io)?;
        let mut piece = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = tokio::time::timeout(idle, from.read(&mut piece)).await.map_err(|_| Cut::Idle)?.map_err(Cut::Io)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > most {
                return Err(Cut::Large);
            }
            file.write_all(&piece[..n]).await.map_err(Cut::Io)?;
        }
        file.flush().await.map_err(Cut::Io)
    }
    .await;
    if copied.is_err() {
        let _ = tokio::fs::remove_file(to).await;
    }
    copied
}

/// `bytes` written to a new file at `to` (one there before taken away), readable by the person only.
pub fn write_private(to: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(to);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(to)?.write_all(bytes)
}

/// A new folder of the system's temporary one, readable by the person only, named so no one could have made it
/// before: its making fails if it is there.
pub fn private_folder(prefix: &str) -> std::io::Result<PathBuf> {
    let name = format!("{prefix}{}", ca_server::new_key()?.get(..16).unwrap_or("0"));
    let dir = std::env::temp_dir().join(name);
    #[cfg(unix)]
    {
        let mut b = std::fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)?;
    }
    #[cfg(not(unix))]
    std::fs::DirBuilder::new().create(&dir)?;
    Ok(dir)
}

/// A place for a socket of this run's alone, in the folder `what` of the data folder: a folder only its owner opens,
/// and one the agent's sandboxed commands do not see (`App::private_paths` has the data folder whole). An error where
/// its path is longer than a socket's may be (a data folder far down): a port at 127.0.0.1 has to do there, as on
/// Windows.
#[cfg(unix)]
pub fn private_socket(data: &Path, what: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = data.join(what);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let place = dir.join(ca_server::new_key()?.get(..12).unwrap_or("0"));
    if place.as_os_str().len() > MOST_SOCKET_PATH {
        return Err(std::io::Error::other("the data folder's path is too long for a socket"));
    }
    Ok(place)
}

/// macOS takes 104 bytes with the end's own, Linux 108.
#[cfg(unix)]
const MOST_SOCKET_PATH: usize = 100;

/// A file's SHA-256, in hex.
pub fn sha256_of(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

use build::package_folder;
pub use ca_core::net::local_port;

/// `url` with its host and port made `127.0.0.1:local`.
pub fn forwarded_url(url: &str, local: u16) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    format!("{scheme}://127.0.0.1:{local}{}", &rest[end..])
}

// Against a fake ssh that runs the host's commands here: sh, perl and tar, and a Linux "host".
#[cfg(all(test, target_os = "linux"))]
pub mod tests;
