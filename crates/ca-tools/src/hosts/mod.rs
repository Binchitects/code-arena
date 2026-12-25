//! The hosts the agent's commands may reach (`tools.sandboxHosts`): the sandbox leaves them no network but a small proxy
//! of ours, which lets through the hosts listed and no other.
//!
//! - **The proxy** ([`proxy`]) runs in this process, on a thread of its own, one for each session that has a list. It
//!   takes HTTP and `CONNECT`, decides by the name asked for, resolves it itself and refuses an address that is not the
//!   public internet's unless that is listed too. It never reads what is encrypted.
//! - **On Linux** a command has a network namespace of its own, with nothing in it but its own loopback. The proxy
//!   listens on a Unix socket, bound into the sandbox; this program, started inside before the command ([`relay`]),
//!   passes what comes to a port of that loopback on to it. The host's `/run` is hidden (its services' sockets), and so
//!   is every other socket bound at a path when the command starts; a seccomp filter ([`filter`]) takes away the kinds of
//!   socket no network namespace holds.
//! - **On macOS** the profile denies every network operation but to the proxy's port on the loopback, and all but a few
//!   of the system's services, which would do the asking for a command.
//! - **On Windows** there is no sandbox, and so none of this.
//!
//! What was refused is kept for a while ([`Hosts::since`]), so that a command's result can name the host: most programs
//! show no more of a proxy's refusal than its number.

pub(crate) mod filter;
mod proxy;
mod relay;

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use ca_core::hosts::{Host, Hosts as List};

pub use relay::{RELAY, relay};

use crate::sandbox::{Kind, Sandbox};

/// The setting, as it is named to the person.
pub const SETTING: &str = "tools.sandboxHosts";

/// The port the relay listens on in the sandbox's own loopback, where nothing else is.
const PORT: u16 = 3128;
/// Refusals kept, the newest.
const KEPT: usize = 256;

/// The list as the settings give it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// The hosts in force, the project's narrowing done.
    pub hosts: List,
    /// The person's own list, as they wrote it: while it stays as it is, a list that changes only narrows the running
    /// session's (a project's file, which the agent may write, widens nothing before the next session).
    pub persons: Vec<String>,
    /// The person may let one more host through for the session: not where an administrator locked the list.
    pub asks: bool,
}

#[derive(Debug, Default)]
struct Set {
    rules: Rules,
    /// Let through by the person for this session.
    said_yes: List,
    /// Asked about and answered, either way: never asked again.
    answered: HashSet<String>,
    /// The turn in which nobody answered: it asks no more.
    silent: Option<Option<i64>>,
}

/// Why a host was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// It is not in the list.
    NotListed,
    /// It is, but leads to an address that is not the public internet's (this words says of what kind).
    Private(String),
}

/// A host that was refused: as an entry of the list would name it (with its port, where that is not 80 or 443).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub host: String,
    pub why: Why,
}

#[derive(Debug)]
struct Kept {
    refused: Refused,
    at: u64,
    ms: u64,
}

/// What the proxy decides by, shared with its thread.
#[derive(Debug, Default)]
pub(crate) struct State {
    set: RwLock<Set>,
    refused: Mutex<VecDeque<Kept>>,
    count: AtomicU64,
}

impl State {
    fn names(&self, host: &str, port: u16) -> bool {
        self.set.read().is_ok_and(|s| s.rules.hosts.names(host, port) || s.said_yes.names(host, port))
    }

    fn has(&self, ip: std::net::IpAddr, port: u16) -> bool {
        // Only the settings let a private address through: a yes said to a name is not one to where it leads.
        self.set.read().is_ok_and(|s| s.rules.hosts.has(ip, port))
    }

    /// Whether an address asked for as such is let through: one the settings list, or one of the public internet's the
    /// person said yes to.
    fn lets(&self, ip: std::net::IpAddr, port: u16) -> bool {
        self.has(ip, port)
            || ca_net::fetch::refused_address(ip).is_none() && self.set.read().is_ok_and(|s| s.said_yes.has(ip, port))
    }

    fn refuse(&self, host: &str, port: u16, why: Why) -> Refused {
        let host = if matches!(port, 80 | 443) {
            host.to_string()
        } else if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let refused = Refused { host, why };
        if let Ok(mut all) = self.refused.lock() {
            let at = self.count.fetch_add(1, Ordering::SeqCst);
            all.push_back(Kept { refused: refused.clone(), at, ms: now_ms() });
            while all.len() > KEPT {
                all.pop_front();
            }
        }
        refused
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// How a command reaches the proxy.
#[derive(Debug)]
enum Way {
    /// A Unix socket in a folder only the person may enter; and this program, which relays.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Socket { folder: PathBuf, relay: PathBuf },
    /// A port of the loopback.
    Port(u16),
}

/// The list in force for a session, and its proxy, which ends with it.
#[derive(Debug)]
pub struct Hosts {
    state: Arc<State>,
    way: Way,
    /// Dropped with the session: the proxy's thread ends then.
    _stop: tokio::sync::oneshot::Sender<()>,
}

/// One session's proxy is no other's, whatever their lists.
impl PartialEq for Hosts {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl Eq for Hosts {}

impl Drop for Hosts {
    fn drop(&mut self) {
        if let Way::Socket { folder, .. } = &self.way {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

impl Hosts {
    /// The proxy for the commands of a sandbox of this kind, started; `relay` is this program, which a command's
    /// sandbox runs again as its [`RELAY`]. `Err` says why the list cannot be held to here: nothing may then run as if
    /// it were.
    pub fn start(kind: &Kind, rules: Rules, relay: &Path) -> Result<Arc<Hosts>, String> {
        let state = Arc::new(State::default());
        let hosts = Self::listen(kind, state, relay, proxy::system())?;
        hosts.set(rules);
        Ok(Arc::new(hosts))
    }

    fn listen(kind: &Kind, state: Arc<State>, relay: &Path, look: Arc<proxy::Look>) -> Result<Hosts, String> {
        let failed = |e: std::io::Error| format!("the proxy of {SETTING} could not start: {e}");
        let (way, door) = match kind {
            #[cfg(target_os = "linux")]
            Kind::Bubblewrap(bwrap) => {
                if crate::sandbox::setuid(bwrap) {
                    return Err(format!("{SETTING} needs a bubblewrap that is not setuid"));
                }
                if !filter::WRITTEN {
                    return Err(format!("{SETTING} is not made for this processor"));
                }
                let relay = there(relay).ok_or_else(|| {
                    format!("this program is no longer at {} (start Code Arena again)", relay.display())
                })?;
                let folder = folder().map_err(failed)?;
                let door = std::os::unix::net::UnixListener::bind(folder.join(SOCKET)).inspect_err(|_| {
                    let _ = std::fs::remove_dir_all(&folder);
                });
                (Way::Socket { folder, relay }, proxy::Door::Socket(door.map_err(failed)?))
            }
            #[cfg(not(target_os = "linux"))]
            Kind::Bubblewrap(_) => {
                let _ = relay;
                return Err(format!("{SETTING} needs Linux's own bubblewrap"));
            }
            Kind::SandboxExec => {
                let door = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
                let port = door.local_addr().map_err(failed)?.port();
                (Way::Port(port), proxy::Door::Port(door))
            }
        };
        let (stop, stopped) = tokio::sync::oneshot::channel();
        // Made first, so that what was made for it goes again should its thread not start.
        let hosts = Hosts { state: state.clone(), way, _stop: stop };
        proxy::start(door, state, look, stopped).map_err(failed)?;
        Ok(hosts)
    }

    /// Whether a sandbox with this list can be made here: a program that does nothing is run in it. `Err` says why not.
    pub fn try_out(sandbox: &Sandbox) -> Result<(), String> {
        let out = crate::sandbox::output_of(|| {
            let (program, args) = sandbox.wrap("true", &[], Path::new("/"));
            let mut c = std::process::Command::new(program);
            c.args(args).stdin(std::process::Stdio::null());
            c
        })
        .map_err(|e| format!("the sandbox {SETTING} needs could not start: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        let said = said.trim().lines().last().unwrap_or("it did not say why").to_string();
        Err(format!("the sandbox {SETTING} needs cannot be made here ({said})"))
    }

    /// The list from now on, for commands that run already too (a connection that is open stays so).
    pub fn set(&self, rules: Rules) {
        if let Ok(mut s) = self.state.set.write() {
            s.rules = rules;
        }
    }

    /// The list as it stands now; `None` only where a thread broke off while it was written.
    pub fn current(&self) -> Option<Rules> {
        self.state.set.read().ok().map(|s| s.rules.clone())
    }

    /// The list a running session goes on with when its settings now give `next` (`None`: no list), and whether more
    /// was held back: while the person's own list is as it was, what changed is a project's file, which only narrows.
    pub fn next(&self, next: Option<Rules>, persons: &[String]) -> (Option<Rules>, bool) {
        let Ok(s) = self.state.set.read() else { return (next, false) };
        if s.rules.persons != persons {
            return (next, false);
        }
        match next {
            None => (Some(s.rules.clone()), true),
            Some(n) => {
                let hosts = n.hosts.narrowed(&s.rules.hosts);
                let held = n.hosts.wider_than(&hosts);
                (Some(Rules { hosts, ..n }), held)
            }
        }
    }

    /// Where the refusals stand now, for [`Hosts::since`].
    pub fn mark(&self) -> u64 {
        self.state.count.load(Ordering::SeqCst)
    }

    /// What was refused since a mark, each host once. Of commands that run at the same time, all of them's.
    pub fn since(&self, mark: u64) -> Vec<Refused> {
        self.kept(|k| k.at >= mark)
    }

    /// What was refused since a time (milliseconds since the Unix epoch).
    pub fn since_ms(&self, ms: u64) -> Vec<Refused> {
        self.kept(|k| k.ms >= ms)
    }

    fn kept(&self, which: impl Fn(&Kept) -> bool) -> Vec<Refused> {
        let mut out: Vec<Refused> = Vec::new();
        if let Ok(all) = self.state.refused.lock() {
            for k in all.iter().filter(|k| which(k)) {
                if !out.contains(&k.refused) {
                    out.push(k.refused.clone());
                }
            }
        }
        out
    }

    /// The hosts of `refused` the person may be asked about in this turn: not listed, not asked about before, and not
    /// where the list is an administrator's.
    pub fn askable(&self, refused: &[Refused], turn: Option<i64>) -> Vec<String> {
        let Ok(s) = self.state.set.read() else { return vec![] };
        if !s.rules.asks || s.silent == Some(turn) {
            return vec![];
        }
        let new = refused.iter().filter(|r| r.why == Why::NotListed && !s.answered.contains(&r.host));
        new.map(|r| r.host.clone()).collect()
    }

    /// The person's answer about a host, for this session.
    pub fn answer(&self, host: &str, yes: bool) {
        if let Ok(mut s) = self.state.set.write() {
            s.answered.insert(host.to_string());
            if yes && let Ok(h) = Host::parse(host) {
                s.said_yes.add(h);
            }
        }
    }

    /// Nobody answered in this turn: nothing more is asked in it.
    pub fn nobody(&self, turn: Option<i64>) {
        if let Ok(mut s) = self.state.set.write() {
            s.silent = Some(turn);
        }
    }

    /// What a command's result says of the hosts refused meanwhile, those let through since left out; `None` for none.
    pub fn note(&self, refused: &[Refused]) -> Option<String> {
        let s = self.state.set.read().ok()?;
        let open = |host: &str| Host::parse(host).is_ok_and(|h| s.said_yes.written().contains(&h.to_string()));
        let (mut unlisted, mut lines) = (Vec::new(), Vec::new());
        for r in refused.iter().filter(|r| !open(&r.host)).take(8) {
            match &r.why {
                Why::NotListed => unlisted.push(r.host.as_str()),
                Why::Private(what) => lines.push(format!(
                    "{} was refused: it leads to {what}. The person can list that address in {SETTING}.",
                    r.host
                )),
            }
        }
        if !unlisted.is_empty() {
            let whose = if s.rules.asks { "The person can add it" } else { "Only an administrator can add it" };
            lines.insert(0, format!("Refused: {}, not in {SETTING}. {whose}.", unlisted.join(", ")));
        }
        (!lines.is_empty()).then(|| format!("(Network: {} Do not look for a way round.)", lines.join(" ")))
    }

    /// The lines `/sandbox` says of it.
    pub fn describe(&self) -> Vec<String> {
        let Ok(s) = self.state.set.read() else { return vec![] };
        let list = |l: &List| l.written().join(", ");
        let mut out = vec![if s.rules.hosts.is_empty() {
            format!("They reach no host ({SETTING}).")
        } else {
            format!("They reach only these hosts, over HTTP and HTTPS ({SETTING}): {}", list(&s.rules.hosts))
        }];
        if !s.said_yes.is_empty() {
            out.push(format!("You let through for this session: {}", list(&s.said_yes)));
        }
        if ca_net::fetch::proxied() {
            out.push("Their connections go out directly, not through this computer's own proxy (HTTPS_PROXY).".into());
        }
        out
    }

    fn local(&self) -> bool {
        self.state.set.read().is_ok_and(|s| s.rules.hosts.local())
    }

    /// The variables that send a command's programs to the proxy.
    fn variables(&self) -> Vec<(&'static str, String)> {
        let port = match self.way {
            Way::Socket { .. } => PORT,
            Way::Port(p) => p,
        };
        let url = format!("http://127.0.0.1:{port}");
        let mut out: Vec<(&'static str, String)> = PROXIES.iter().map(|v| (*v, url.clone())).collect();
        // A server the command itself starts is on its own loopback; where one of this machine's is listed, that name
        // is the proxy's to reach.
        let own = if self.local() { "" } else { "localhost,127.0.0.1,::1" };
        out.extend(["NO_PROXY", "no_proxy"].map(|v| (v, own.to_string())));
        out.push(("NODE_USE_ENV_PROXY", "1".into()));
        out
    }
}

/// The variables programs read a proxy's address from; Yarn's newer versions have names of their own.
const PROXIES: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "YARN_HTTP_PROXY",
    "YARN_HTTPS_PROXY",
];

/// The socket's name in the proxy's folder.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const SOCKET: &str = "s";

/// Where the relay and the socket stand in the sandbox.
const INSIDE: &str = "/run/code-arena";

/// What of `/run` a command still reads: where NixOS has its programs, a graphics driver, and disks put in.
pub(crate) const RUN_READ: &[&str] = &["/run/current-system", "/run/opengl-driver", "/run/media"];

/// Bubblewrap's arguments for a command whose network is shut or held to a list, before the folders that may be written:
/// a `/run` of the sandbox's own over the host's, whose services listen there (the system's bus, its resolver,
/// containers' engines). A socket bound at a path is in no network namespace.
pub(crate) fn own_run() -> Vec<String> {
    let mut a = vec!["--tmpfs".to_string(), "/run".into()];
    for p in RUN_READ.iter().filter(|p| Path::new(p).exists()) {
        a.extend(["--ro-bind".into(), p.to_string(), p.to_string()]);
    }
    a
}

/// Bubblewrap's arguments, by where they stand among the sandbox's own.
impl Hosts {
    /// After all that hides and what covers the host's sockets: the way to the proxy is put in, and the variables are
    /// set. Where commands may write in the folder the proxies' own folders are in (`/tmp` opened as the project, on a
    /// machine with no runtime folder), those are covered whole: a command would take another's way away.
    pub(crate) fn after(&self, writable: &[PathBuf]) -> Vec<String> {
        let mut a = Vec::new();
        if let Way::Socket { folder, .. } = &self.way
            && let Some(base) = folder.parent()
            && writable.iter().any(|w| base.starts_with(w))
        {
            for f in proxies(base) {
                a.extend(["--tmpfs".into(), f.display().to_string()]);
            }
        }
        if let Way::Socket { folder, relay } = &self.way {
            a.extend(["--ro-bind".into(), relay.display().to_string(), format!("{INSIDE}/relay")]);
            a.extend(["--ro-bind".into(), folder.join(SOCKET).display().to_string(), format!("{INSIDE}/{SOCKET}")]);
        }
        for (name, value) in self.variables() {
            a.extend(["--setenv".into(), name.into(), value]);
        }
        a
    }

    /// What stands before the command: the relay, which starts it.
    pub(crate) fn first(&self) -> Vec<String> {
        vec![format!("{INSIDE}/relay"), RELAY.into(), format!("{INSIDE}/{SOCKET}"), PORT.to_string()]
    }

    /// macOS's rules for it, last in the profile (the last that matches decides): no network but the proxy's port, and
    /// of the system's services only those a program needs to start and to know its user. What is left out would ask
    /// for a command: the resolver, the certificates' checker, which fetches what a certificate names, the one that
    /// opens addresses in the browser, the one that starts programs.
    pub(crate) fn rules(&self) -> String {
        let port = match self.way {
            Way::Port(p) => p,
            Way::Socket { .. } => PORT,
        };
        mac_rules(Some(port))
    }

    /// The command as macOS's sandbox runs it: with the variables, and no way named to the ssh agent.
    pub(crate) fn with_variables(&self, program: &str, args: &[String]) -> Vec<String> {
        let mut a = vec!["/usr/bin/env".to_string(), "-u".into(), "SSH_AUTH_SOCK".into()];
        a.extend(self.variables().into_iter().map(|(n, v)| format!("{n}={v}")));
        a.push(program.into());
        a.extend(args.iter().cloned());
        a
    }
}

/// The services of macOS a command may look up while it is held to a list.
const SERVICES: &[&str] = &[
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.system.notification_center",
    "com.apple.system.logger",
    "com.apple.logd",
    "com.apple.bsd.dirhelper",
];

/// macOS's rules for a network that is shut but for one port of this computer (the proxy's), or wholly. With it wholly
/// shut the services are left out all the same: a command that may ask for an address to be opened in the browser, a
/// name to be looked up or a program to be started has a network by that. The one that tells of changed files is left,
/// since the language servers run with a shut network too and watch the folder by it.
pub(crate) fn mac_rules(port: Option<u16>) -> String {
    let open = port.map(|p| format!("(allow network-outbound (remote ip \"localhost:{p}\"))\n")).unwrap_or_default();
    let files = port.is_none().then_some("com.apple.FSEvents");
    let services: String = SERVICES.iter().copied().chain(files).map(|s| format!(" (global-name \"{s}\")")).collect();
    format!(
        "(deny network*)\n{open}(deny mach-lookup)\n(allow mach-lookup{services})\n(deny job-creation)\n\
         (deny appleevent-send)\n(deny lsopen)\n"
    )
}

/// This program where it can still be run: updated while it runs, the kernel says its path with a word after it, and
/// the new one stands at the path.
#[cfg(target_os = "linux")]
fn there(program: &Path) -> Option<PathBuf> {
    let text = program.to_str()?;
    let bare = Path::new(text.strip_suffix(" (deleted)").unwrap_or(text));
    [program, bare].into_iter().find(|p| p.is_file()).map(Path::to_path_buf)
}

/// The start of the proxies' folders' names.
const PREFIX: &str = "code-arena-net-";

/// The proxies' folders in `base`: this program's and others'.
fn proxies(base: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(base).into_iter().flatten().flatten();
    let named = all.filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX));
    named.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

/// A folder for the socket that only the person may enter, in their runtime folder where there is one (its path is
/// short, as a socket's must be, and commands do not see it). Those of a program that ended without taking its own away
/// go first: nothing listens at their sockets.
#[cfg(target_os = "linux")]
fn folder() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    static MADE: AtomicU64 = AtomicU64::new(0);
    let base = crate::sandbox::runtime_folder(None, Path::new("/run/user")).unwrap_or_else(|| "/tmp".into());
    for f in proxies(&base) {
        if let Err(gone) = std::os::unix::net::UnixStream::connect(f.join(SOCKET))
            && gone.kind() == std::io::ErrorKind::ConnectionRefused
        {
            let _ = std::fs::remove_dir_all(f);
        }
    }
    loop {
        let n = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("{PREFIX}{}-{n}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => {}
            Err(e) => return Err(e),
        }
    }
}

/// What a failed command is told where its words say it looked for a network past the proxy.
const NO_OTHER_WAY: &str = "(Commands reach the network only through a proxy for the hosts in tools.sandboxHosts, which the HTTP_PROXY variables name: ssh, DNS, and programs that do not read those have none.)";

/// The same where the network is shut.
const NONE_AT_ALL: &str = "(Commands here have no network: the person turned it off, in tools.sandboxNetwork.)";

/// How programs say that they found no network, in lower case.
const NO_NETWORK: &[&str] = &[
    "could not resolve host",
    "couldn't resolve host",
    "name resolution",
    "name or service not known",
    "nodename nor servname",
    "no address associated with hostname",
    "no such host",
    "dial tcp: lookup ",
    "network is unreachable",
    "enetunreach",
    "enotfound",
    "eai_again",
];

/// Whether what a failed command said shows that it looked for a network and found none.
pub fn found_no_network(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    NO_NETWORK.iter().any(|n| text.contains(n))
}

/// Where the refusals of a sandbox stood when a command began.
pub struct Watch<'a> {
    hosts: Option<(&'a Hosts, u64)>,
    /// Its commands have no network at all.
    shut: bool,
}

impl<'a> Watch<'a> {
    pub fn of(ctx: &'a crate::Context) -> Self {
        let sandbox = ctx.sandbox.as_deref().filter(|_| !ctx.as_root);
        let hosts = sandbox.filter(|s| s.network).and_then(|s| s.hosts.as_deref());
        Watch { hosts: hosts.map(|h| (h, h.mark())), shut: sandbox.is_some_and(|s| !s.network) }
    }

    /// The command's result, with what the proxy refused meanwhile.
    pub fn said(&self, mut o: crate::Output) -> crate::Output {
        let none = o.is_error && found_no_network(&o.text);
        let note = match self.hosts {
            Some((hosts, mark)) => hosts.note(&hosts.since(mark)).or_else(|| none.then(|| NO_OTHER_WAY.to_string())),
            None => (self.shut && none).then(|| NONE_AT_ALL.to_string()),
        };
        if let Some(note) = note {
            for text in std::iter::once(&mut o.text).chain(o.whole.as_mut()) {
                text.push('\n');
                text.push_str(&note);
            }
        }
        o
    }
}

#[cfg(test)]
mod tests;
