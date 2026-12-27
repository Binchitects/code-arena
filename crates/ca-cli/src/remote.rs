//! SSH hosts, from the window's side: the hosts `~/.ssh/config` names, a host as typed (`user@host[:port]`), and the
//! system's own `ssh` run for each thing done there. Code Arena has no SSH of its own: the person's OpenSSH, their
//! `~/.ssh/config`, their agent and their keys are what sign in, and every run is `BatchMode=yes`, so ssh never asks
//! for a password (Code Arena never types one); a host that needs one says so, and how to set up a key instead.
//!
//! - probe: the host's system, its home, and the Code Arena there that matches this one (`~/.code-arena/bin/
//!   code-arena-VERSION`, then `~/.code-arena/bin/code-arena`, then `code-arena` on its PATH, by `--version`).
//! - install: the matching static Linux build found on this machine (the release's `code-arena-VERSION-linux-x64-
//!   static.tar.gz` or `-arm64-static`, checked against the `SHA256SUMS` beside it; see [`build_dirs`]) uploaded
//!   over ssh to `~/.code-arena/bin/code-arena-VERSION`, its SHA-256 checked there before it is put in place.
//!   Nothing is ever downloaded on the host.
//! - start: `code-arena ide --stdio` on the host (`remote_face.rs`), its input and output the link.
//! - forward: `ssh -L` for a port of the host's localhost, at the same port here when it is free. It is open once the
//!   host's command says so: ssh binds its local forwards before it runs the command (`ExitOnForwardFailure`: or
//!   ends), so the words prove the port here is ssh's, not another program's that took it first.
//! - fetch: a file of the host's copied here (`cat`), to be opened here.
//!
//! `CODE_ARENA_SSH` names another ssh program (a test's).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

pub mod ask;
// Nothing is kept there yet.
#[allow(dead_code)]
pub mod known;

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
/// How long a probe may take in all.
const PROBE_WAIT: Duration = Duration::from_secs(60);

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

/// The keep-alives a window's session link may miss: 60 s, as long as the window waits while a turn runs.
const SESSION_MISSED: u32 = 12;

impl Ssh {
    /// The system's ssh, or the program `CODE_ARENA_SSH` names.
    pub fn system(env: &ca_settings::Env) -> Ssh {
        Ssh { program: PathBuf::from(env.get("CODE_ARENA_SSH").unwrap_or("ssh")) }
    }

    /// ssh with what every run here has: no terminal, no question asked, a time to connect, and a link that ends
    /// within 15 s when the host stops answering. Through a connection the person's own ssh shares
    /// (`ControlMaster`) the keep-alive is that connection's, not this: a window's link also notices a host that
    /// says nothing by itself (`remote_window`).
    fn base(&self) -> Command {
        self.base_missing(3)
    }

    /// As [`Ssh::base`], the link ending after `missed` keep-alives of 5 s without an answer.
    fn base_missing(&self, missed: u32) -> Command {
        let mut c = Command::new(&self.program);
        c.args(["-T", "-o", "BatchMode=yes", "-o", &format!("ConnectTimeout={CONNECT_TIMEOUT}")]);
        c.args(["-o", "ServerAliveInterval=5", "-o", &format!("ServerAliveCountMax={missed}")]);
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        c
    }

    /// A shell script run on the host (in `sh`, whatever the person's login shell is).
    pub fn command(&self, t: &Target, script: &str) -> Command {
        let mut c = self.base();
        c.args(t.args()).arg(format!("sh -c {}", quote(script)));
        c
    }

    /// What the host has (see [`Probe`]), or why it could not be asked.
    pub async fn probe(&self, t: &Target) -> Result<Probe, Failed> {
        let v = ca_core::VERSION;
        let script = format!(
            "echo \"ca_os=$(uname -s)\"; echo \"ca_arch=$(uname -m)\"; echo \"ca_home=$HOME\"; \
             for c in \"$HOME/.code-arena/bin/code-arena-{v}\" \"$HOME/.code-arena/bin/code-arena\" \
             \"$(command -v code-arena 2>/dev/null)\"; do \
             if [ -n \"$c\" ] && [ -f \"$c\" ] && [ -x \"$c\" ]; then \
             printf 'ca_found=%s\\t%s\\t%s\\n' \"$c\" \"$(\"$c\" --version 2>/dev/null | head -n 1)\" \
             \"$(cksum < \"$c\" 2>/dev/null || sha256sum < \"$c\" 2>/dev/null || shasum -a 256 < \"$c\" 2>/dev/null \
             || ls -lLn \"$c\" 2>/dev/null)\"; fi; done; \
             echo ca_done=1"
        );
        let out = tokio::time::timeout(PROBE_WAIT, self.command(t, &script).output())
            .await
            .map_err(|_| Failed::new(Why::Unreachable, format!("{} did not answer within a minute.", t.label())))?
            .map_err(|e| self.not_started(&e))?;
        let text = String::from_utf8_lossy(&out.stdout);
        if !text.lines().any(|l| l.trim() == "ca_done=1") {
            return Err(why_not(t, out.status.code(), &String::from_utf8_lossy(&out.stderr)));
        }
        Ok(probe_of(&text))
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

    /// The build at `build` put on the host as `~/.code-arena/bin/code-arena-VERSION`, its SHA-256 checked there:
    /// its path there.
    pub async fn install(&self, t: &Target, build: &Path) -> Result<String, String> {
        let file = build.to_path_buf();
        let sum = tokio::task::spawn_blocking(move || sha256_of(&file))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{} could not be read: {e}", build.display()))?;
        if let Some(listed) = listed_sum(build)
            && listed != sum
        {
            return Err(format!(
                "{} is not the file its SHA256SUMS names (its SHA-256 is {sum}, the list's {listed}): it was not sent.",
                build.display()
            ));
        }
        let v = ca_core::VERSION;
        // A release's package is unpacked there (its one program taken out of its folder); a program is put as it is.
        let put = match package_folder(build) {
            Some(folder) => format!(
                "x=\"$d/.code-arena-{v}.x\"; rm -rf \"$x\"; mkdir -p \"$x\"; tar -xzf \"$f\" -C \"$x\" {q}; \
                 mv -f \"$x\"/{q} \"$d/code-arena-{v}\"; rm -rf \"$x\" \"$f\"; chmod 755 \"$d/code-arena-{v}\"",
                q = quote(&format!("{folder}/code-arena"))
            ),
            None => format!("chmod 755 \"$f\"; mv -f \"$f\" \"$d/code-arena-{v}\""),
        };
        let script = format!(
            "set -e; d=\"$HOME/.code-arena/bin\"; mkdir -p \"$d\"; f=\"$d/.code-arena-{v}.part\"; cat > \"$f\"; \
             s=$( (sha256sum \"$f\" 2>/dev/null || shasum -a 256 \"$f\") | cut -d ' ' -f 1); \
             if [ \"$s\" = \"{sum}\" ]; then {put}; \
             echo \"ca_installed=$d/code-arena-{v}\"; else rm -f \"$f\"; echo \"ca_sum=$s\"; exit 3; fi"
        );
        let mut c = self.command(t, &script);
        c.stdin(Stdio::piped());
        let mut child = c.spawn().map_err(|e| self.not_started(&e).text)?;
        let mut stdin = child.stdin.take().ok_or("ssh took no input")?;
        let mut from = tokio::fs::File::open(build).await.map_err(|e| format!("{}: {e}", build.display()))?;
        let copied = tokio::io::copy(&mut from, &mut stdin).await;
        drop(stdin);
        let out = child.wait_with_output().await.map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(path) = text.lines().find_map(|l| l.trim().strip_prefix("ca_installed=")) {
            return Ok(path.to_string());
        }
        if let Some(there) = text.lines().find_map(|l| l.trim().strip_prefix("ca_sum=")) {
            return Err(format!(
                "The copy on {} is not the file sent (its SHA-256 is {there}, this one's {sum}): it was taken away.",
                t.label()
            ));
        }
        if let Err(e) = copied {
            return Err(format!("The upload to {} stopped: {e}", t.label()));
        }
        Err(why_not(t, out.status.code(), &String::from_utf8_lossy(&out.stderr)).text)
    }

    /// `code-arena ide --stdio` on the host, its input and output piped here (`folders_only`: the folder picker),
    /// with `more` of its options (`--resume ID`, `--mode M`, …: each word quoted for the host's shell).
    pub fn session(
        &self,
        t: &Target,
        program: &str,
        folder: Option<&str>,
        more: &[String],
        folders_only: bool,
    ) -> Command {
        let mut line = format!("{} ide --stdio", quote(program));
        if folders_only {
            line.push_str(" --folders");
        }
        if let Some(f) = folder.filter(|f| !f.is_empty()) {
            line.push_str(&format!(" -C {}", quote(f)));
        }
        for w in more {
            line.push(' ');
            line.push_str(&quote(w));
        }
        // A session's link is left to the window, which gives a running turn longer than 15 s (`remote_window`).
        let mut c = self.base_missing(if folders_only { 3 } else { SESSION_MISSED });
        c.stdin(Stdio::piped());
        c.args(t.args()).arg(line);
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
        let mut c = self.base();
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

/// What kept ssh from doing what it was asked: whether it may mend by itself (a host down, a link gone), or waits
/// for the person (a key, a host key, ssh itself), whatever words say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The host's key is not known here, or changed.
    HostKey,
    /// The host took no key (ssh never types a password).
    Auth,
    /// The host's name is not found, it does not answer, or the link to it went.
    Unreachable,
    /// This computer has no ssh to run.
    NoSsh,
    /// The host has no Code Arena of this version to run, and none was put there.
    NoProgram,
    /// The port here a forward was to listen on was taken first by another program.
    PortTaken,
    /// Anything else ssh or the host said.
    Other,
}

/// Why ssh did not do what it was asked: its kind, and the person's words with what to do about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Failed {
    pub why: Why,
    pub text: String,
}

impl Failed {
    pub fn new(why: Why, text: impl Into<String>) -> Failed {
        Failed { why, text: text.into() }
    }

    /// Whether trying again by itself would only try the same sign-in again (a host's lockout counts each one):
    /// it waits for the person.
    pub fn waits(&self) -> bool {
        matches!(self.why, Why::HostKey | Why::Auth | Why::NoSsh | Why::NoProgram)
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// Why ssh did not do what it was asked, in the person's words, with what to do about it. A key or a host key
/// refused is ssh's own end (255); the same words from a program on the host are only its words.
pub fn why_not(t: &Target, code: Option<i32>, stderr: &str) -> Failed {
    let (host, typed) = (t.label(), t.typed());
    let last = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_string();
    let lower = stderr.to_lowercase();
    let has = |s: &str| lower.contains(s);
    let ssh_s = code == Some(255);
    if ssh_s && (has("host key verification failed") || has("no ed25519 host key is known") || has("host key for")) {
        return Failed::new(
            Why::HostKey,
            format!(
                "{host}'s host key is not known here (or has changed): connect once with ssh {typed} in a terminal \
                 to check it and accept it, then Reconnect."
            ),
        );
    }
    if ssh_s && (has("permission denied") || has("too many authentication failures")) {
        return Failed::new(
            Why::Auth,
            format!(
                "{host} did not take a key without asking (Code Arena never types a password): add your key to the \
                 agent (ssh-add), or set one up with ssh-copy-id {typed}, then Reconnect."
            ),
        );
    }
    if ssh_s && (has("address already in use") || has("cannot listen to port")) {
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

/// The release's name for a host's static Linux build (`linux-x64-static`), none for another system.
pub fn static_rid(os: &str, arch: &str) -> Option<&'static str> {
    if os != "Linux" {
        return None;
    }
    match arch {
        "x86_64" | "amd64" => Some("linux-x64-static"),
        "aarch64" | "arm64" => Some("linux-arm64-static"),
        _ => None,
    }
}

fn triple_of(rid: &str) -> &'static str {
    if rid == "linux-arm64-static" { "aarch64-unknown-linux-musl" } else { "x86_64-unknown-linux-musl" }
}

/// Where a host's build is looked for on this machine, in order: `CODE_ARENA_REMOTE_BUILDS`, the data folder's
/// `remote/`, and this program's own folder (where the release's packages put their programs).
pub fn build_dirs(data: &Path, env: &ca_settings::Env) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = env.get("CODE_ARENA_REMOTE_BUILDS") {
        dirs.push(PathBuf::from(d));
    }
    dirs.push(data.join("remote"));
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(d);
    }
    dirs
}

/// The build of this version for a host of `rid` in one of `dirs`: the release's package as it was downloaded
/// (`code-arena-VERSION-RID.tar.gz`), unpacked (`code-arena-VERSION-RID/code-arena`), or its program alone
/// (`code-arena-VERSION-RID`); in a build tree, cargo's own musl build beside this one's
/// (`target/x86_64-unknown-linux-musl/release/code-arena`).
/// cargo's, whose name says no version, only when it says it is this one (`--version`): a stale build would be
/// uploaded, refused by the probe, and offered again.
pub fn local_build(rid: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = format!("code-arena-{}-{rid}", ca_core::VERSION);
    let triple = triple_of(rid);
    for d in dirs {
        let named = [d.join(format!("{name}.tar.gz")), d.join(&name).join("code-arena"), d.join(&name)];
        if let Some(found) = named.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
        if let Some(cargo_s) = d.parent().map(|target| target.join(triple).join("release").join("code-arena"))
            && cargo_s.is_file()
            && says_this_version(&cargo_s)
        {
            return Some(cargo_s);
        }
    }
    None
}

/// Whether a program says it is this version of Code Arena (`--version`).
fn says_this_version(program: &Path) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1) == Some(ca_core::VERSION))
}

/// The folder a release's package holds its program in (`code-arena-VERSION-RID` of `….tar.gz`), none for a
/// program.
fn package_folder(build: &Path) -> Option<String> {
    let name = build.file_name()?.to_str()?;
    name.strip_suffix(".tar.gz").map(str::to_string)
}

/// The SHA-256 the release's `SHA256SUMS` beside `build` lists for it, when there is one.
fn listed_sum(build: &Path) -> Option<String> {
    let name = build.file_name()?.to_str()?;
    let text = std::fs::read_to_string(build.parent()?.join("SHA256SUMS")).ok()?;
    text.lines().find_map(|l| {
        let (sum, file) = l.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| sum.to_ascii_lowercase())
    })
}

/// What the person is told to put on a host that has no Code Arena of this version and none to upload.
pub fn what_to_install(t: &Target, p: &Probe, dirs: &[PathBuf]) -> String {
    let v = ca_core::VERSION;
    let found = if p.others.is_empty() { String::new() } else { format!(" (it has {})", p.others.join("; ")) };
    match static_rid(&p.os, &p.arch) {
        Some(rid) => format!(
            "{} has no Code Arena {v}{found}, and this computer has no {rid} build of it to upload: put the release's \
             code-arena-{v}-{rid}.tar.gz (with its SHA256SUMS) in {}, then connect again; or install Code Arena {v} \
             on {} as ~/.code-arena/bin/code-arena-{v}.",
            t.label(),
            dirs.first().map(|d| d.display().to_string()).unwrap_or_default(),
            t.label()
        ),
        None => {
            let system = match p.os.as_str() {
                "Darwin" => format!("macOS ({})", p.arch),
                "" => "a system that did not say what it is".to_string(),
                os => format!("{os} ({})", p.arch),
            };
            format!(
                "{} runs {system}{found}: install Code Arena {v} there yourself (its package for that system), as \
                 ~/.code-arena/bin/code-arena-{v} or code-arena on its PATH, then connect again.",
                t.label()
            )
        }
    }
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
#[allow(dead_code)] // ssh's questions and the way to the window's computer are to have one each.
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
#[allow(dead_code)]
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
