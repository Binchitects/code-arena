//! The agent's commands in a sandbox: bubblewrap on Linux, `sandbox-exec` on macOS. They read everything but what
//! holds secrets (which they cannot see), write only in the folders the tools may use, the build tools' caches and a
//! `/tmp` of their own. In bubblewrap they also cannot reach a container engine's socket, wherever it lies ([`engine`]),
//! nor the session bus or the ssh and gpg agents (their variables are unset and the runtime folder is hidden), see no
//! other processes, and end with it. On macOS the files of the engines' sockets at their usual places are hidden, which
//! was not shown to keep a command from connecting to one, and those agents stay reachable. Windows has none Code Arena
//! can use.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(all(target_os = "linux", any(test, feature = "fake")))]
pub mod fake;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Bubblewrap(PathBuf),
    SandboxExec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    pub kind: Kind,
    pub network: bool,
    /// The only hosts its commands reach, where the network is not shut altogether; `None`: any.
    pub hosts: Option<std::sync::Arc<crate::hosts::Hosts>>,
    pub writable: Vec<PathBuf>,
    /// What its commands only read though it lies in a folder they may write, each where it really is.
    pub read_only: Vec<PathBuf>,
    pub hidden: Vec<PathBuf>,
    /// The address of a container engine the environment names (`DOCKER_HOST`, not a socket's path): said with the rest,
    /// since commands that reach the network reach it.
    pub engine: Option<String>,
}

/// What holds secrets, under the home folder: hidden from commands.
const SECRETS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".config/gh",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    "Library/Keychains",
    "Library/Application Support/Google/Chrome",
    // Registries' tokens, editors' and password stores' keys, and what was typed in shells and consoles.
    ".cargo/credentials.toml",
    ".cargo/credentials",
    ".m2/settings-security.xml",
    ".config/hub",
    ".vault-token",
    ".terraform.d/credentials.tfrc.json",
    ".config/Code",
    ".config/Code - Insiders",
    ".config/Code - OSS",
    ".config/VSCodium",
    "Library/Application Support/Code",
    ".local/share/keyrings",
    ".password-store",
    ".config/op",
    ".bash_history",
    ".zsh_history",
    ".histfile",
    ".local/share/fish/fish_history",
    ".python_history",
    ".node_repl_history",
    ".psql_history",
    ".mysql_history",
    ".sqlite_history",
];

/// Where other tools keep their state and keys, found by shape and not by name: the JSON files right in the home
/// folder whose name starts with a dot (`~/.tool.json`), and the `credentials.json` or `.credentials.json` one level
/// down in each folder there whose name does (`~/.tool/.credentials.json`).
fn home_json(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !n.starts_with('.') {
            continue;
        }
        let p = e.path();
        if n.ends_with(".json") && p.is_file() {
            out.push(p);
        } else if p.is_dir() {
            out.extend(["credentials.json", ".credentials.json"].iter().map(|c| p.join(c)).filter(|c| c.is_file()));
        }
    }
    out.sort();
    out
}

/// The build tools' caches, under the home folder: writable.
const CACHES: &[&str] = &[
    ".cache",
    ".npm",
    ".cargo/registry",
    ".cargo/git",
    ".nuget/packages",
    "go/pkg/mod",
    ".local/share/pnpm",
    ".yarn",
    "Library/Caches",
];

/// Gradle's and Maven's folders and the ones in each that are caches or scratch: only those are writable, since the
/// rest (`init.d`, `gradle.properties`, `settings.xml`) runs later in the person's own builds, outside the sandbox.
/// Gradle writes each worker's classpath in `.tmp` and runs its workers in `workers`. Each is made when its tool's
/// folder is there, so a first build in the sandbox can fill it.
const TOOL_CACHES: &[(&str, &[&str])] = &[
    (
        ".gradle",
        &["caches", "wrapper", "daemon", "native", "jdks", ".tmp", "workers", "notifications", "kotlin-profile"],
    ),
    (".m2", &["repository", "wrapper"]),
];

/// The variables that lead to the person's session bus, ssh agent and gpg agent: unset in bubblewrap, whose hidden
/// runtime folder and own `/tmp` hide those sockets too.
const SESSION_VARS: &[&str] = &["DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK", "SSH_AGENT_PID", "GPG_AGENT_INFO"];

/// Bubblewrap's namespaces of its own besides the network's: its processes see no others (nor their `/proc`), share no
/// IPC with them, and all end when it ends.
const NAMESPACES: &[&str] = &["--unshare-pid", "--unshare-ipc", "--unshare-uts"];

/// Container engines' sockets where they usually are: hidden whether they are bound or not.
const SOCKETS: &[&str] = &["/var/run/docker.sock", "/run/docker.sock", "/run/podman/podman.sock"];

/// Whether a socket is a container engine's, by its path alone: who reaches one controls the computer. Nothing here opens
/// or asks one.
fn engine(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
    let in_folder = |f: &str| path.parent().is_some_and(|p| p.components().any(|c| c.as_os_str() == f));
    ["docker", "podman", "containerd", "buildkit", "crio"].iter().any(|e| name.contains(e))
        || name == "unix.socket" && (in_folder("lxd") || in_folder("incus"))
}

impl Sandbox {
    /// The sandbox for this machine, made of the folders the tools may use, the person's home and Code Arena's own
    /// folders (hidden too).
    pub fn new(
        kind: Kind,
        network: bool,
        allowed: &[PathBuf],
        extra_writable: &[PathBuf],
        home: Option<&Path>,
        own: &[PathBuf],
        runtime_dir: Option<&Path>,
    ) -> Self {
        let mut writable: Vec<PathBuf> = allowed.to_vec();
        writable.extend(extra_writable.iter().cloned());
        let mut hidden: Vec<PathBuf> = own.to_vec();
        if let Some(h) = home {
            writable.extend(CACHES.iter().map(|c| h.join(c)));
            for (tool, caches) in TOOL_CACHES {
                if h.join(tool).is_dir() {
                    for c in *caches {
                        let _ = std::fs::create_dir(h.join(tool).join(c));
                        writable.push(h.join(tool).join(c));
                    }
                }
            }
            hidden.extend(SECRETS.iter().map(|s| h.join(s)));
            // The home's own `.NAME.json` files: other tools keep their state and keys there.
            hidden.extend(home_json(h));
        }
        hidden.extend(SOCKETS.iter().map(PathBuf::from));
        // The person's runtime folder whole: Docker's and Podman's sockets, the session bus, the ssh and gpg agents.
        if let Some(r) = runtime_folder(runtime_dir, Path::new("/run/user")) {
            hidden.push(r);
        }
        // Each where it really is (`/var/run` is a link to `/run`: bubblewrap cannot bind through a link), once.
        let real = |v: Vec<PathBuf>| {
            let mut out: Vec<PathBuf> = Vec::new();
            for p in v {
                let r = std::fs::canonicalize(&p).unwrap_or(p);
                if !out.contains(&r) {
                    out.push(r);
                }
            }
            out
        };
        let writable = real(writable);
        let mut hidden = real(hidden);
        // A device is never hidden: a history linked to `/dev/null` holds nothing, and hiding `/dev/null` itself would
        // break every command that writes there.
        hidden.retain(|h| !h.starts_with("/dev"));
        // A folder the tools may use is never hidden, even one inside a hidden one.
        hidden
            .retain(|h| !allowed.iter().any(|a| std::fs::canonicalize(a).unwrap_or_else(|_| a.clone()).starts_with(h)));
        Sandbox { kind, network, hosts: None, writable, read_only: vec![], hidden, engine: None }
    }

    /// This sandbox with one more folder its commands may write in (a step's worktree), where it really is. Unlike a
    /// folder the person opened, it does not unhide what holds it: inside a hidden folder it stays hidden.
    pub fn writing(&self, dir: &Path) -> Sandbox {
        let mut s = self.clone();
        let d = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !s.writable.contains(&d) {
            s.writable.push(d);
        }
        s
    }

    /// This sandbox for a program that signs in by itself and keeps that in `own` (its settings folder, or a file of
    /// them): it writes there, and sees there the files that are hidden by their shape alone (`~/.NAME.json`,
    /// `credentials.json`). What is hidden by name (keys, browsers, Code Arena's own folders) stays hidden.
    pub fn for_program(&self, own: &[PathBuf]) -> Sandbox {
        let mut s = self.clone();
        for o in own {
            let o = std::fs::canonicalize(o).unwrap_or_else(|_| o.clone());
            s.hidden.retain(|h| {
                let by_shape = h.extension().is_some_and(|e| e == "json");
                !(by_shape && (*h == o || h.parent() == Some(o.as_path())))
            });
            if !s.writable.contains(&o) {
                s.writable.push(o);
            }
        }
        s
    }

    /// This sandbox for a copy of the folder `root` at `tree` (a sub-agent's worktree): what its commands could write in
    /// the folder they write in the copy, and in the folder nothing but git's own part, where the copy's index is.
    pub fn moved(&self, root: &Path, tree: &Path) -> Sandbox {
        let mut s = self.clone();
        let git = root.join(".git");
        let git_too = git.is_dir() && s.writable.iter().any(|w| git.starts_with(w));
        for w in &mut s.writable {
            if let Ok(rel) = w.strip_prefix(root) {
                *w = if rel.as_os_str().is_empty() { tree.to_path_buf() } else { tree.join(rel) };
            }
        }
        if git_too {
            s.writable.push(git);
        }
        // What is hidden in the folder, or only read, came into the copy with the rest: so it is there too.
        for list in [&mut s.hidden, &mut s.read_only] {
            let too: Vec<PathBuf> =
                list.iter().filter_map(|h| h.strip_prefix(root).ok()).map(|r| tree.join(r)).collect();
            list.extend(too);
        }
        s
    }

    /// This sandbox with a network of these hosts alone.
    pub fn reaching(self, hosts: std::sync::Arc<crate::hosts::Hosts>) -> Sandbox {
        Sandbox { hosts: Some(hosts), ..self }
    }

    /// Whether its commands' network is shut and nothing goes round that: they reach no host, no socket of this
    /// computer's own services and no virtual machine's host. Bubblewrap's alone, where there is a filter for the
    /// processor ([`crate::hosts`]) and bubblewrap is no setuid program.
    pub fn closed(&self) -> bool {
        !self.network && self.filtered()
    }

    /// What the model is told of a shut network before it runs a command: a program that misses a service says only "no
    /// such file", often in the middle of a result that is no error, and the service is then looked for and started
    /// again and again.
    pub fn told(&self) -> Option<&'static str> {
        match (self.network, self.closed()) {
            (true, _) => None,
            (_, true) => Some(
                "Commands here have no network (the person turned it off) and do not reach this computer's own services either: their sockets, in /run and elsewhere, are hidden. A server that a command starts works within that same command only. What needs more cannot work here: say so in your answer, and do not try to start or replace the service.",
            ),
            _ => Some(
                "Commands here have no network (the person turned it off). What needs one cannot work here: say so in your answer, and do not look for a way round.",
            ),
        }
    }

    /// Whether its commands can run under the filter of sockets: a setuid bubblewrap cannot be started by the shell that
    /// hands it one, since a command gains no rights by any program.
    fn filtered(&self) -> bool {
        matches!(&self.kind, Kind::Bubblewrap(b) if !setuid(b)) && crate::hosts::filter::WRITTEN
    }

    /// The sockets bound at a path that a command would still see and must not reach, each where it really is: with its
    /// network `shut` every one, else the container engines'. Not what is hidden, nor what lies in the folders the sandbox
    /// has its own of (`/tmp`, `/dev`, `/proc`, and `/run` where the network is shut), but for what is put back in those:
    /// a folder it may write, or one of `read`.
    fn covered(&self, shut: bool, read: &[PathBuf]) -> Vec<PathBuf> {
        let folders: Vec<&PathBuf> = self.writable.iter().chain(read).collect();
        let bound = bound_sockets(&folders, if shut { |_| true } else { engine });
        self.seen(bound, shut, read)
    }

    fn seen(&self, bound: Vec<PathBuf>, shut: bool, read: &[PathBuf]) -> Vec<PathBuf> {
        let own =
            |p: &Path| ["/tmp", "/dev", "/proc"].iter().any(|d| p.starts_with(d)) || shut && p.starts_with("/run");
        let given = |p: &Path| {
            self.writable.iter().chain(read).any(|w| p.starts_with(w))
                || crate::hosts::RUN_READ.iter().any(|r| p.starts_with(r))
        };
        bound.into_iter().filter(|p| !self.hidden.iter().any(|h| p.starts_with(h)) && (!own(p) || given(p))).collect()
    }

    /// `program args…` as the sandbox runs it, in `cwd`.
    pub fn wrap(&self, program: &str, args: &[String], cwd: &Path) -> (String, Vec<String>) {
        self.wrap_reading(program, args, cwd, &[])
    }

    /// As [`Sandbox::wrap`], with folders under `/tmp` the command must still read (a folder opened from there, the
    /// program in it): the sandbox's own `/tmp` would hide them, as its own `/run` does where the network is shut.
    /// Reading anywhere else needs nothing.
    pub fn wrap_reading(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        readable: &[PathBuf],
    ) -> (String, Vec<String>) {
        // With the network shut there is nobody to ask for a host.
        let hosts = self.hosts.as_deref().filter(|_| self.network);
        let shut = !self.network || hosts.is_some();
        match &self.kind {
            Kind::Bubblewrap(bwrap) => {
                let mut a: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
                if shut {
                    a.extend(crate::hosts::own_run());
                }
                let mut read: Vec<PathBuf> = Vec::new();
                for r in readable {
                    let r = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
                    if (r.starts_with("/tmp") || shut && r.starts_with("/run"))
                        && r.exists()
                        && !self.writable.iter().any(|w| r.starts_with(w))
                    {
                        let p = r.display().to_string();
                        a.extend(["--ro-bind".into(), p.clone(), p]);
                        read.push(r);
                    }
                }
                for w in &self.writable {
                    if w.exists() {
                        let p = w.display().to_string();
                        a.extend(["--bind".into(), p.clone(), p]);
                    }
                }
                for g in self.git_settings().iter().chain(self.read_only.iter().filter(|p| p.exists())) {
                    let p = g.display().to_string();
                    a.extend(["--ro-bind".into(), p.clone(), p]);
                }
                for h in &self.hidden {
                    let there = h.is_dir() || h.exists() || std::fs::symlink_metadata(h).is_ok();
                    // One that was not there when this was made has its name as it was given.
                    let Some(h) = there.then(|| in_its_real_folder(h)).filter(|h| !h.starts_with("/dev")) else {
                        continue;
                    };
                    let p = h.display().to_string();
                    if h.is_dir() {
                        a.extend(["--tmpfs".into(), p]);
                    } else {
                        a.extend(["--ro-bind".into(), "/dev/null".into(), p]);
                    }
                }
                // A socket bound at a path is in no network namespace, and a read-only mount does not keep a program from
                // connecting to it.
                for s in self.covered(shut, &read) {
                    a.extend(["--ro-bind".into(), "/dev/null".into(), s.display().to_string()]);
                }
                if let Some(h) = hosts {
                    a.extend(h.after(&self.writable));
                }
                if shut {
                    // Started by root, bubblewrap leaves a command root's capabilities, with which it could take away
                    // what covers the host's sockets, or mount the disk anew.
                    a.extend(["--cap-drop".into(), "ALL".into(), "--unshare-net".into()]);
                }
                a.extend(NAMESPACES.iter().map(|n| n.to_string()));
                for v in crate::shell::HIDDEN_VARS.iter().chain(SESSION_VARS) {
                    a.extend(["--unsetenv".into(), v.to_string()]);
                }
                a.extend([
                    "--die-with-parent".into(),
                    "--new-session".into(),
                    "--chdir".into(),
                    cwd.display().to_string(),
                    "--".into(),
                ]);
                if let Some(h) = hosts {
                    a.extend(h.first());
                }
                a.push(program.into());
                a.extend(args.iter().cloned());
                match crate::hosts::filter::place().filter(|_| shut && self.filtered()) {
                    Some(filter) => crate::hosts::filter::before(filter, bwrap, a),
                    None => (bwrap.display().to_string(), a),
                }
            }
            Kind::SandboxExec => {
                let mut a = vec!["-p".to_string(), self.profile()];
                match hosts {
                    Some(h) => a.extend(h.with_variables(program, args)),
                    None => {
                        a.push(program.to_string());
                        a.extend(args.iter().cloned());
                    }
                }
                ("/usr/bin/sandbox-exec".into(), a)
            }
        }
    }

    /// macOS's sandbox profile: the last rule that matches decides.
    fn profile(&self) -> String {
        let q = |p: &Path| format!("\"{}\"", p.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
        let mut s = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
        s.push_str("(allow file-write* (subpath \"/private/tmp\") (subpath \"/private/var/folders\") (literal \"/dev/null\") (literal \"/dev/tty\") (regex #\"^/dev/fd/\"))\n");
        for w in &self.writable {
            s.push_str(&format!("(allow file-write* (subpath {}))\n", q(w)));
        }
        for g in self.git_settings().iter().chain(&self.read_only) {
            s.push_str(&format!("(deny file-write* (subpath {}))\n", q(g)));
        }
        for h in &self.hidden {
            s.push_str(&format!("(deny file-read* file-write* (subpath {}))\n", q(h)));
        }
        if !self.network {
            s.push_str(&crate::hosts::mac_rules(None));
        } else if let Some(h) = &self.hosts {
            s.push_str(&h.rules());
        }
        s
    }

    /// The settings and hooks of each repository whose `.git` folder is writable: read-only, since the person's own
    /// git runs them outside the sandbox (a hook, or a program a setting names). A repository with no hooks folder
    /// gets an empty one, so that none can be added. Each is where it really is: a hooks folder is often a link to
    /// one the person shares between repositories, and bubblewrap cannot bind through a link.
    ///
    /// This makes it harder, not impossible: the rest of `.git` stays writable, so a command can still point git at
    /// other settings (a `commondir` file, or `.git` renamed and made again). It stops a command from changing them in
    /// place, not one set on getting around it.
    fn git_settings(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for w in &self.writable {
            // git's own folder by itself, for a copy of the folder that holds it ([`Sandbox::moved`]).
            let git = if w.ends_with(".git") { w.clone() } else { w.join(".git") };
            if !git.is_dir() {
                continue;
            }
            let _ = std::fs::create_dir(git.join("hooks"));
            for p in [git.join("config"), git.join("hooks")] {
                if let Ok(r) = std::fs::canonicalize(&p)
                    && !out.contains(&r)
                {
                    out.push(r);
                }
            }
        }
        out
    }

    pub fn describe(&self) -> Vec<String> {
        let mut out = vec![match &self.kind {
            Kind::Bubblewrap(p) => format!("Commands run in bubblewrap ({}).", p.display()),
            Kind::SandboxExec => "Commands run in macOS's sandbox (sandbox-exec).".into(),
        }];
        match &self.hosts {
            _ if self.closed() => {
                out.push("They cannot reach the network, nor the services of this computer (their sockets).".into());
            }
            _ if !self.network && matches!(self.kind, Kind::SandboxExec) => {
                out.push("They cannot reach the network, nor the services of this computer (their sockets).".into());
            }
            _ if !self.network => {
                out.push("They cannot reach the network.".into());
                if let Kind::Bubblewrap(b) = &self.kind {
                    let why = if setuid(b) { "this bubblewrap is setuid" } else { "it is not made for this processor" };
                    out.push(format!(
                        "What goes round a shut network (a virtual machine's way to its host, io_uring, the kernel's key service) is not closed here: {why}."
                    ));
                }
            }
            Some(h) => out.extend(h.describe()),
            None => {
                out.push("They may reach the network.".into());
                if let Some(at) = &self.engine {
                    out.push(format!(
                        "A container engine is named at {at} (DOCKER_HOST or CONTAINER_HOST): they reach it, and through it what it can do. {} shuts it off.",
                        crate::hosts::SETTING
                    ));
                }
            }
        }
        out.push("They may write in:".into());
        out.extend(self.writable.iter().filter(|w| w.exists()).map(|w| format!("  {}", w.display())));
        out.push("  a /tmp of their own".into());
        out.push("They cannot see:".into());
        out.extend(self.hidden.iter().filter(|h| h.exists()).map(|h| format!("  {}", h.display())));
        out
    }
}

/// A path with its folder where that really is: bubblewrap covers nothing behind a link that begins at the root (as
/// `/var/run` is on many systems) and makes no sandbox then, so no command would start.
fn in_its_real_folder(path: &Path) -> PathBuf {
    match (path.parent().and_then(|f| std::fs::canonicalize(f).ok()), path.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => path.to_path_buf(),
    }
}

/// Whether a start with these arguments ([`Sandbox::wrap`]'s) ended before its command was run, for what was there when it
/// was looked for and gone when bubblewrap came to cover it (a socket whose server ended just then): `code` is how it
/// ended, `said` all it said. It may then be made once more, looked for anew. Never where the command may have run, since
/// running one twice is worse: every line must be bubblewrap's own and name what it could not cover, which must be gone.
pub fn never_ran(args: &[String], code: Option<i32>, said: &str) -> bool {
    let mut lines = said.lines().filter(|l| !l.trim().is_empty()).peekable();
    if code != Some(1) || lines.peek().is_none() {
        return false;
    }
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let covers = args[..end].windows(3).filter(|w| w[0] == "--ro-bind" && w[1] == "/dev/null").map(|w| &w[2]);
    let gone: Vec<&String> = covers.filter(|c| std::fs::symlink_metadata(c).is_err()).collect();
    lines.all(|l| l.starts_with("bwrap: ") && gone.iter().any(|c| l.contains(&format!(" {c}: "))))
}

/// How often a command is started at most where each start before [`never_ran`]: where sockets come and go (a build or
/// a test suite beside it), the next start can meet the same. Nothing of it ran before, so no start is one too many.
pub const STARTS: usize = 4;

/// What `made` starts (a program and arguments of [`Sandbox::wrap`]'s) run to its end, again where it [`never_ran`]
/// ([`STARTS`] times at most).
pub fn output_of(made: impl Fn() -> std::process::Command) -> std::io::Result<std::process::Output> {
    let mut left = STARTS;
    loop {
        let mut start = made();
        let out = start.output()?;
        left -= 1;
        let args: Vec<String> = start.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        if left == 0 || !never_ran(&args, out.status.code(), &String::from_utf8_lossy(&out.stderr)) {
            return Ok(out);
        }
    }
}

/// Whether a program runs with its owner's rights, whoever starts it.
pub(crate) fn setuid(program: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(program).is_ok_and(|m| m.permissions().mode() & 0o4000 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = program;
        false
    }
}

/// The person's runtime folder: `XDG_RUNTIME_DIR` (`given`), else, on Linux, where systemd makes it (`/run/user/UID`
/// under `base`), for when Code Arena was started without the variable (from cron or `su`): its sockets are there all
/// the same.
pub(crate) fn runtime_folder(given: Option<&Path>, base: &Path) -> Option<PathBuf> {
    if let Some(g) = given {
        return Some(g.to_path_buf());
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        // `/proc/self` belongs to whoever this process runs as.
        let uid = std::fs::metadata("/proc/self").ok()?.uid();
        Some(base.join(uid.to_string())).filter(|p| p.is_dir())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = base;
        None
    }
}

/// What a safe run cannot see under the home folder besides [`SECRETS`]: every program's settings, state and caches
/// (keys and tokens are kept there: Hugging Face's in `~/.cache`), keyrings, browsers' profiles and the Mac's own
/// stores.
const SAFE_HIDDEN: &[&str] = &[
    ".config",
    ".cache",
    ".qwen",
    ".local/share",
    ".local/state",
    ".pki",
    ".var/app",
    "snap",
    "Library/Keychains",
    "Library/Application Support",
    "Library/Caches",
    "Library/Cookies",
    "Library/Containers",
    "Library/Group Containers",
    "Library/Mail",
    "Library/Messages",
    "Library/Safari",
];

/// Where Python installers keep the Pythons they install, and Poetry its environments, under the home folder: an
/// interpreter there may be read by a safe run though its store lies in a hidden folder (`~/.local/share`,
/// `~/.cache`). Nothing else in a hidden folder ever is.
const PYTHON_STORES: &[&str] = &[
    ".local/share/uv/python",
    ".local/share/pyenv/versions",
    ".local/share/mise/installs",
    ".local/share/rtx/installs",
    ".local/share/virtualenvs",
    ".cache/pypoetry/virtualenvs",
    "Library/Caches/pypoetry/virtualenvs",
    ".pyenv/versions",
    ".asdf/installs",
];

/// The system's own folders a safe run reads in bubblewrap (each that is there; a link, as the link): the programs,
/// their libraries and settings, and what is installed beside them.
const SYSTEM: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix"];

/// What a safe run never reads: what holds secrets under `home` ([`SECRETS`] and the folders of every program's
/// settings and state), Code Arena's own folders (`own`), the person's runtime folder and the container engines'
/// sockets. Each where it really is.
pub fn safe_hidden(home: Option<&Path>, own: &[PathBuf], runtime_dir: Option<&Path>) -> Vec<PathBuf> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let mut hidden: Vec<PathBuf> = own.iter().map(|p| real(p)).collect();
    if let Some(h) = home {
        hidden.extend(SECRETS.iter().chain(SAFE_HIDDEN).map(|s| real(&h.join(s))));
        hidden.extend(home_json(h).iter().map(|p| real(p)));
    }
    hidden.extend(SOCKETS.iter().map(|s| real(Path::new(s))));
    if let Some(r) = runtime_folder(runtime_dir, Path::new("/run/user")) {
        hidden.push(real(&r));
    }
    // A device is never hidden (a history linked to /dev/null).
    hidden.retain(|h| !h.starts_with("/dev"));
    let mut once: Vec<PathBuf> = Vec::new();
    for h in hidden {
        if !once.contains(&h) {
            once.push(h);
        }
    }
    once
}

/// Whether `folder` (where it really is) may be read by a safe run as its interpreter's own: a real Python
/// installation (`bin/python…` and `lib/python…` in it), not the home folder nor one that holds it, and neither
/// holding nor equal to what is `hidden`, nor inside it but in one of the [`PYTHON_STORES`]. It is what a project's
/// file (`pyvenv.cfg`) or link (`.venv/bin/python`) names, so it is taken on no one's word.
pub fn python_folder(folder: &Path, home: Option<&Path>, hidden: &[PathBuf]) -> bool {
    let has = |sub: &str, prefix: &str| {
        std::fs::read_dir(folder.join(sub))
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
    };
    let installed = folder.is_absolute() && folder.parent().is_some() && has("bin", "python") && has("lib", "python");
    let stores: Vec<PathBuf> = home.map(|h| PYTHON_STORES.iter().map(|s| h.join(s)).collect()).unwrap_or_default();
    let in_store = |h: &Path| stores.iter().any(|s| folder.starts_with(s) && s != folder && s.starts_with(h));
    installed
        && home.is_none_or(|h| !h.starts_with(folder))
        && hidden.iter().all(|h| !h.starts_with(folder) && (!folder.starts_with(h) || in_store(h)))
}

/// The sandbox of `run_code`'s safe mode, stricter than [`Sandbox`]: its programs reach no network, write only in
/// their scratch folder, and read only the system's folders, the project and the interpreter's own: never the home
/// folder but those, and never what holds secrets, even inside them. On macOS they read all but the home folders,
/// other disks and the temporary folders, besides those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Safe {
    pub kind: Kind,
    /// The one folder its programs may write: their working folder, home and temporary folder.
    pub scratch: PathBuf,
    /// Their shared memory (`/dev/shm` in bubblewrap): a tmpfs of its own of at most this many bytes, made anew for
    /// each sandbox (the kernel holds it to its size); `None`, where bubblewrap cannot size one, an empty read-only
    /// folder.
    pub shm: Option<u64>,
    /// What they may read besides the system: the project's folders and the interpreter's.
    pub readable: Vec<PathBuf>,
    /// What they never read, even inside what is readable; a readable folder inside one of these is read all the
    /// same, and what is hidden inside that stays hidden.
    pub hidden: Vec<PathBuf>,
    /// The home folder, unread but for what is readable in it (macOS).
    pub home: Option<PathBuf>,
    /// The descriptor bubblewrap reads its programs' seccomp filter from ([`ipc_filter`]), open in it; none
    /// unfiltered.
    pub filter: Option<i32>,
}

/// One of the safe sandbox's mounts over the system's (bubblewrap) or rules (macOS), applied shallowest first, so
/// that a deeper one wins: what is hidden inside a readable folder, and a readable folder inside what is hidden.
enum Over<'a> {
    Read(&'a Path),
    Hide(&'a Path),
}

impl Safe {
    /// The safe sandbox writing in `scratch` (and its shared memory, a tmpfs of `shm` bytes), reading `readable` (each where it
    /// really is, but one that is hidden), hiding [`safe_hidden`]'s.
    pub fn new(
        kind: Kind,
        scratch: &Path,
        shm: Option<u64>,
        readable: &[PathBuf],
        home: Option<&Path>,
        own: &[PathBuf],
        runtime_dir: Option<&Path>,
    ) -> Safe {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let hidden = safe_hidden(home, own, runtime_dir);
        let mut seen: Vec<PathBuf> = Vec::new();
        for r in readable {
            let r = real(r);
            // What is hidden stays hidden: never read because something readable is it.
            if !seen.contains(&r) && !hidden.contains(&r) {
                seen.push(r);
            }
        }
        Safe { kind, scratch: real(scratch), shm, readable: seen, hidden, home: home.map(real), filter: None }
    }

    /// Its programs under the seccomp filter bubblewrap reads from the descriptor `fd` (open in bubblewrap).
    pub fn filtered(self, fd: i32) -> Safe {
        Safe { filter: Some(fd), ..self }
    }

    /// The readable folders and the hidden ones inside them (or `every_hidden`), shallowest first, a readable folder
    /// before what hides at the same depth.
    fn overs<'a>(&'a self, readable: &[&'a PathBuf], every_hidden: bool) -> Vec<Over<'a>> {
        let mut overs: Vec<(usize, u8, Over)> = Vec::new();
        for r in readable {
            overs.push((r.components().count(), 0, Over::Read(r.as_path())));
        }
        for h in self.hidden.iter().filter(|h| every_hidden || readable.iter().any(|r| h.starts_with(r))) {
            overs.push((h.components().count(), 1, Over::Hide(h)));
        }
        overs.sort_by_key(|(depth, kind, _)| (*depth, *kind));
        overs.into_iter().map(|(_, _, o)| o).collect()
    }

    /// `program args…` as the safe sandbox runs it, in its scratch folder. Bubblewrap's own folders are made
    /// read-only once they are set up (its root, `/dev`, `/tmp`, what hides): the temporary folder its programs
    /// use is the scratch's `tmp` (`TMPDIR`), on disk; their shared memory a tmpfs of its own, held to its size.
    pub fn wrap(&self, program: &str, args: &[String]) -> (String, Vec<String>) {
        let s = |p: &Path| p.display().to_string();
        let scratch = s(&self.scratch);
        match &self.kind {
            Kind::Bubblewrap(bwrap) => {
                let mut a: Vec<String> = Vec::new();
                for d in SYSTEM {
                    let p = Path::new(d);
                    match std::fs::read_link(p) {
                        Ok(to) => a.extend(["--symlink".into(), s(&to), d.to_string()]),
                        Err(_) if p.is_dir() => a.extend(["--ro-bind".into(), d.to_string(), d.to_string()]),
                        Err(_) => {}
                    }
                }
                for own in ["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"] {
                    a.push(own.into());
                }
                match self.shm {
                    Some(most) => a.extend(
                        ["--size", &most.to_string(), "--perms", "0700", "--tmpfs", "/dev/shm"].map(String::from),
                    ),
                    None => a.extend(["--perms".into(), "0700".into(), "--dir".into(), "/dev/shm".into()]),
                }
                let readable: Vec<&PathBuf> = self
                    .readable
                    .iter()
                    .filter(|r| r.exists() && !r.starts_with("/dev") && !r.starts_with("/proc"))
                    .collect();
                // Made read-only once all is mounted: a readable folder inside one is mounted in it first.
                let mut hiding: Vec<String> = Vec::new();
                for over in self.overs(&readable, false) {
                    match over {
                        Over::Read(r) => a.extend(["--ro-bind".into(), s(r), s(r)]),
                        Over::Hide(h) if h.is_dir() => {
                            a.extend(["--tmpfs".into(), s(h)]);
                            hiding.push(s(h));
                        }
                        Over::Hide(h) if h.exists() || std::fs::symlink_metadata(h).is_ok() => {
                            a.extend(["--ro-bind".into(), "/dev/null".into(), s(h)]);
                        }
                        Over::Hide(_) => {}
                    }
                }
                // A socket it would see: a read-only mount does not keep a program from connecting to it.
                for sock in self.seen_sockets(&readable, &bound_sockets(&readable, |_| true)) {
                    a.extend(["--ro-bind".into(), "/dev/null".into(), s(&sock)]);
                }
                // Last, so that nothing hides it (it may be made in Code Arena's own folder, which is hidden).
                a.extend(["--bind".into(), scratch.clone(), scratch.clone()]);
                for ro in hiding.iter().map(String::as_str).chain(["/tmp", "/dev", "/"]) {
                    a.extend(["--remount-ro".into(), ro.into()]);
                }
                // A user namespace of its own, so that its process limit counts only its own processes.
                a.extend(SAFE_NAMESPACES.iter().map(|n| n.to_string()));
                a.extend(NAMESPACES.iter().map(|n| n.to_string()));
                if let Some(fd) = self.filter {
                    a.extend(["--seccomp".into(), fd.to_string()]);
                }
                a.extend([
                    "--die-with-parent".into(),
                    "--new-session".into(),
                    "--chdir".into(),
                    scratch,
                    "--".into(),
                    program.into(),
                ]);
                a.extend(args.iter().cloned());
                (bwrap.display().to_string(), a)
            }
            Kind::SandboxExec => {
                let mut a = vec!["-p".to_string(), self.profile(), program.to_string()];
                a.extend(args.iter().cloned());
                ("/usr/bin/sandbox-exec".into(), a)
            }
        }
    }

    /// Of the sockets bound at a path (`bound`, where each really is), those a program in the sandbox would see: in
    /// the system's folders or a readable one, and not in what is hidden deeper, nor in its scratch folder (its
    /// own).
    fn seen_sockets(&self, readable: &[&PathBuf], bound: &[PathBuf]) -> Vec<PathBuf> {
        let depth = |p: &Path| p.components().count();
        let system: Vec<PathBuf> =
            SYSTEM.iter().map(Path::new).filter(|p| std::fs::read_link(p).is_err()).map(Path::to_path_buf).collect();
        bound
            .iter()
            .filter(|sock| {
                let read = readable.iter().map(|r| r.as_path()).chain(system.iter().map(PathBuf::as_path));
                let read = read.filter(|r| sock.starts_with(r)).map(depth).max();
                let hid = self.hidden.iter().filter(|h| sock.starts_with(h)).map(|h| depth(h)).max();
                !sock.starts_with(&self.scratch) && read.is_some_and(|r| hid.is_none_or(|h| r > h))
            })
            .cloned()
            .collect()
    }

    /// macOS's profile for it (the last rule that matches decides): no network, writes only in the scratch folder;
    /// no reading the home folders, other disks or the temporary folders but what is readable, nor what holds
    /// secrets (but a readable folder inside it); and not the keychain's and the clipboard's services.
    fn profile(&self) -> String {
        let q = |p: &Path| format!("\"{}\"", p.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
        let mut s = String::from("(version 1)\n(allow default)\n(deny network*)\n(deny file-write*)\n");
        s.push_str(
            "(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/tty\") (regex #\"^/dev/fd/\"))\n",
        );
        let mut unread: Vec<PathBuf> =
            ["/Users", "/Volumes", "/private/tmp", "/private/var/folders"].iter().map(PathBuf::from).collect();
        unread.extend(self.home.iter().cloned());
        for u in &unread {
            s.push_str(&format!("(deny file-read* (subpath {}))\n", q(u)));
        }
        let readable: Vec<&PathBuf> = self.readable.iter().collect();
        for over in self.overs(&readable, true) {
            match over {
                Over::Read(r) => s.push_str(&format!("(allow file-read* (subpath {}))\n", q(r))),
                Over::Hide(h) => s.push_str(&format!("(deny file-read* file-write* (subpath {}))\n", q(h))),
            }
        }
        // A readable folder's path is walked: its folders' own entries (not what else they hold) may be read.
        let mut ancestors: Vec<PathBuf> = Vec::new();
        for r in self.readable.iter().chain(std::iter::once(&self.scratch)) {
            for a in r.ancestors().skip(1) {
                if !ancestors.iter().any(|x| x == a) {
                    ancestors.push(a.to_path_buf());
                }
            }
        }
        for a in &ancestors {
            s.push_str(&format!("(allow file-read-metadata (literal {}))\n", q(a)));
        }
        // Last, so that nothing hides it (it may be made in Code Arena's own folder, which is hidden).
        s.push_str(&format!("(allow file-read* file-write* (subpath {}))\n", q(&self.scratch)));
        s.push_str(
            "(deny mach-lookup (global-name \"com.apple.SecurityServer\") (global-name \"com.apple.securityd\") \
             (global-name \"com.apple.secd\") (global-name \"com.apple.pboard\"))\n",
        );
        s
    }
}

/// The seccomp filter of the safe sandbox's programs, a classic BPF program as bubblewrap's `--seccomp` reads it:
/// System V's shared memory, message queues and semaphores are refused (`EPERM`). A new IPC namespace bounds none
/// of them, and what they hold outlives the program that made it (a segment no process holds stays in memory), so
/// no limit of a safe run's would hold it. A call of another ABI than the machine's own (x86-64's i386 and x32
/// calls, which reach the same by other numbers; AArch64's 32-bit ones) ends the program. `None` on a machine it is
/// not written for (but x86-64 and AArch64).
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub fn ipc_filter() -> Option<Vec<u8>> {
    use nix::libc::{SYS_msgget, SYS_semget, SYS_shmget};
    // BPF_LD | BPF_W | BPF_ABS, BPF_JMP | BPF_JEQ | BPF_K, BPF_JMP | BPF_JGE | BPF_K, BPF_RET | BPF_K.
    const LOAD: u16 = 0x20;
    const IS: u16 = 0x15;
    const AT_LEAST: u16 = 0x35;
    const RETURN: u16 = 0x06;
    // SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO with EPERM, SECCOMP_RET_KILL_PROCESS.
    const ALLOW: u32 = 0x7fff_0000;
    const REFUSE: u32 = 0x0005_0000 | 1;
    const END: u32 = 0x8000_0000;
    // The x32 ABI's calls are the machine's numbers with this bit set.
    const X32: u32 = 0x4000_0000;
    // AUDIT_ARCH_X86_64 and AUDIT_ARCH_AARCH64: the ELF machine, 64-bit and little-endian.
    const NATIVE: u32 = if cfg!(target_arch = "x86_64") { 0xC000_003E } else { 0xC000_00B7 };
    let [shm, msg, sem] = [SYS_shmget, SYS_msgget, SYS_semget].map(|n| n as u32);
    // (code, jump if true, jump if false, value): seccomp_data's `nr` is at 0, its `arch` at 4; a jump counts the
    // instructions it passes over.
    let program: [(u16, u8, u8, u32); 10] = [
        (LOAD, 0, 0, 4),
        (IS, 0, 7, NATIVE),
        (LOAD, 0, 0, 0),
        (AT_LEAST, 5, 0, X32),
        (IS, 3, 0, shm),
        (IS, 2, 0, msg),
        (IS, 1, 0, sem),
        (RETURN, 0, 0, ALLOW),
        (RETURN, 0, 0, REFUSE),
        (RETURN, 0, 0, END),
    ];
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for (code, yes, no, value) in program {
        bytes.extend(code.to_ne_bytes());
        bytes.extend([yes, no]);
        bytes.extend(value.to_ne_bytes());
    }
    Some(bytes)
}

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub fn ipc_filter() -> Option<Vec<u8>> {
    None
}

/// The sockets bound at a path in this machine's network namespace, as `/proc/net/unix` lists them, each where it
/// really is: a safe run must not connect to one it sees (a project's own Docker or dev server's, a tool's). One bound
/// by a name relative to its binder's working folder is listed by that name: it is looked for in each of `readable`
/// (a dev server in the project binding `tmp/app.sock`). One given another name since it was bound (ssh's shared
/// connections are) is listed by the old one: every socket in that one's folder is taken for it. One bound after its
/// sandbox is made, or in another network namespace (a container's), is not among them, nor one bound by a relative
/// name in a folder deeper than those. Only those `wanted` by their paths; that is asked first, since a desktop has
/// hundreds, and each start of a command looks.
#[cfg(target_os = "linux")]
fn bound_sockets(readable: &[&PathBuf], wanted: fn(&Path) -> bool) -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let Ok(text) = std::fs::read_to_string("/proc/net/unix") else { return Vec::new() };
    let mut found: Vec<PathBuf> = Vec::new();
    let (mut looked, mut asked) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    let socket = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.file_type().is_socket());
    for line in text.lines().skip(1) {
        // Num RefCount Protocol Flags Type St Inode, then the path where there is one (`@…` is an abstract name).
        let mut rest = line;
        for _ in 0..7 {
            rest = rest.trim_start();
            rest = &rest[rest.find(' ').unwrap_or(rest.len())..];
        }
        let path = rest.trim_start();
        // Every connection to one is listed by its path too.
        if !asked.insert(path) {
            continue;
        }
        let places: Vec<PathBuf> = if path.starts_with('/') {
            vec![PathBuf::from(path)]
        } else if path.is_empty() || path.starts_with('@') {
            continue;
        } else {
            readable.iter().map(|r| r.join(path)).collect()
        };
        for place in places {
            // One not there by that name may have been given another since, one that is wanted.
            if !wanted(&place) && std::fs::symlink_metadata(&place).is_ok() {
                continue;
            }
            if let Ok(real) = std::fs::canonicalize(&place) {
                if socket(&real) {
                    found.push(real);
                }
            } else if path.starts_with('/')
                && let Some(folder) = place.parent()
                && looked.insert(folder.to_path_buf())
            {
                let there = std::fs::read_dir(folder).into_iter().flatten().flatten();
                let named = there.filter(|e| e.file_type().is_ok_and(|t| t.is_socket()));
                found.extend(named.filter_map(|e| std::fs::canonicalize(e.path()).ok()).filter(|p| wanted(p)));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

#[cfg(not(target_os = "linux"))]
fn bound_sockets(_readable: &[&PathBuf], _wanted: fn(&Path) -> bool) -> Vec<PathBuf> {
    Vec::new()
}

/// This machine's sandbox program, if it can make `run_code`'s safe sandbox here: bubblewrap with every namespace
/// [`Safe::wrap`] gives it, its own user and network ones too (Ubuntu's AppArmor may refuse an unprivileged user
/// namespace where [`find`]'s pass), keeping its programs from making user namespaces of their own
/// (`--disable-userns`, bubblewrap 0.8 on: in one, a program could mount a tmpfs, memory no limit of a safe run's
/// holds), and whether it can size a tmpfs (`--size`, bubblewrap 0.7 on: else a safe run's shared memory is not
/// writable). Found once a run; where it cannot be made it is looked for again at the next safe run, so that
/// installing bubblewrap or allowing user namespaces needs no restart. `Err` says why not.
pub fn find_safe() -> Result<(Kind, bool), String> {
    static FOUND: OnceLock<(Kind, bool)> = OnceLock::new();
    if let Some(found) = FOUND.get() {
        return Ok(found.clone());
    }
    let kind = match find() {
        Ok(kind) => kind,
        // Found once a run where it can be made; looked for again here where it could not.
        Err(_) => find_now()?,
    };
    let Kind::Bubblewrap(bwrap) = &kind else { return Ok(FOUND.get_or_init(|| (kind, false)).clone()) };
    let probe = |sized: bool, contained: bool| {
        let mut c = std::process::Command::new(bwrap);
        c.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
        if sized {
            c.args(["--size", "65536", "--perms", "0700", "--tmpfs", "/dev/shm"]);
        }
        c.args(if contained { SAFE_NAMESPACES } else { &SAFE_NAMESPACES[..2] })
            .args(NAMESPACES)
            .args(["--", "true"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if !probe(false, true) {
        return Err(if probe(false, false) {
            "bubblewrap is too old to keep a sandbox's programs from making user namespaces of their own (--disable-userns needs bubblewrap 0.8 or newer)".into()
        } else {
            "bubblewrap cannot make a sandbox with its own user and network namespaces here (unprivileged user namespaces are not allowed: some containers, and Ubuntu's AppArmor where kernel.apparmor_restrict_unprivileged_userns is 1)".into()
        });
    }
    let sized = probe(true, true);
    Ok(FOUND.get_or_init(|| (kind, sized)).clone())
}

/// The namespaces the safe sandbox has besides [`NAMESPACES`]: no network, and a user of its own (so that its
/// process limit counts only its own processes), in which its programs make no other (bubblewrap fails to start
/// where it cannot keep them from it).
const SAFE_NAMESPACES: &[&str] = &["--unshare-net", "--unshare-user", "--disable-userns", "--assert-userns-disabled"];

/// This machine's sandbox program, if it can make a sandbox here (bubblewrap needs user namespaces, which some
/// containers do not allow): found once a run. `Err` says why not.
pub fn find() -> Result<Kind, String> {
    static FOUND: OnceLock<Result<Kind, String>> = OnceLock::new();
    FOUND.get_or_init(find_now).clone()
}

/// This machine's sandbox program, looked for now (see [`find`]).
fn find_now() -> Result<Kind, String> {
    if cfg!(target_os = "macos") {
        return if Path::new("/usr/bin/sandbox-exec").exists() {
            Ok(Kind::SandboxExec)
        } else {
            Err("sandbox-exec is not on this Mac".into())
        };
    }
    if cfg!(windows) {
        return Err("Windows has no sandbox Code Arena can use".into());
    }
    let Some(bwrap) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|d| d.is_absolute())
        .map(|d| d.join("bwrap"))
        .find(|p| p.is_file())
    else {
        return Err("bubblewrap (bwrap) is not installed: apt install bubblewrap".into());
    };
    // With the namespaces every command gets: a system that refuses one has no sandbox, rather than every
    // command failing.
    let ok = std::process::Command::new(&bwrap)
        .args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"])
        .args(NAMESPACES)
        .args(["--", "true"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok {
        Ok(Kind::Bubblewrap(bwrap))
    } else {
        Err("bubblewrap cannot make a sandbox here (user namespaces are not allowed, as in some containers)".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_under_tmp_that_must_be_read_is_bound_again_over_the_sandboxs_own_tmp() {
        let d = tempfile::tempdir_in("/tmp").expect("temp");
        let work = std::fs::canonicalize(d.path()).expect("canon");
        let s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: false,
            hosts: None,
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let (_, a) = s.wrap_reading("prettier", &[], &work, &[work.clone(), "/tmp/no-such-place".into()]);
        let w = work.display().to_string();
        let tmp = a.iter().position(|x| x == "/tmp").expect("its own /tmp");
        let bound = a.windows(3).position(|x| x[0] == "--ro-bind" && x[1] == w && x[2] == w).expect("bound again");
        assert!(bound > tmp);
        assert!(!a.iter().any(|x| x == "/tmp/no-such-place"));
        assert!(s.wrap("prettier", &[], &work).1.iter().filter(|x| **x == w).count() == 1, "only the --chdir");
    }

    #[cfg(unix)]
    #[test]
    fn bubblewraps_arguments() {
        let d = tempfile::tempdir().expect("temp");
        let work = d.path().join("work");
        let home = d.path().join("home");
        std::fs::create_dir_all(&work).expect("mkdir");
        std::fs::create_dir_all(home.join(".ssh")).expect("mkdir");
        std::fs::create_dir_all(home.join(".cache")).expect("mkdir");
        std::fs::write(home.join(".netrc"), "x").expect("write");
        // Where they really are (on macOS the temporary folder is under /private).
        let (work, home) = (std::fs::canonicalize(&work).expect("canon"), std::fs::canonicalize(&home).expect("canon"));
        let s = Sandbox::new(
            Kind::Bubblewrap("/usr/bin/bwrap".into()),
            false,
            std::slice::from_ref(&work),
            &[],
            Some(&home),
            &[],
            None,
        );
        let (prog, args) = s.wrap("bash", &["-c".into(), "make".into()], &work);
        // Its network shut, it is started under the filter, which a shell opens for bubblewrap.
        let args = if s.closed() {
            assert_eq!(
                (prog.as_str(), &args[3..6]),
                ("/bin/sh", &["/usr/bin/bwrap", "--seccomp", "9"].map(String::from)[..])
            );
            &args[6..]
        } else {
            assert_eq!(prog, "/usr/bin/bwrap");
            &args[..]
        };
        assert_eq!(s.closed(), crate::hosts::filter::WRITTEN);
        let joined = args.join(" ");
        assert!(joined.starts_with("--ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --tmpfs /run"));
        assert!(joined.contains(&format!("--bind {} {}", work.display(), work.display())));
        assert!(joined.contains(&format!("--bind {0} {0}", home.join(".cache").display())));
        assert!(joined.contains(&format!("--tmpfs {}", home.join(".ssh").display())));
        assert!(joined.contains(&format!("--ro-bind /dev/null {}", home.join(".netrc").display())));
        assert!(joined.contains("--unshare-net"));
        assert!(joined.ends_with(&format!("--chdir {} -- bash -c make", work.display())));
    }

    /// With the network left as it is, no list and nothing only read, a command is started as it always was.
    #[cfg(unix)]
    #[test]
    fn a_sandbox_with_the_network_gets_nothing_a_shut_one_does() {
        let d = tempfile::tempdir().expect("temp");
        let work = std::fs::canonicalize(d.path()).expect("canon");
        // A socket it may use as before.
        let _db = std::os::unix::net::UnixListener::bind(work.join("db.sock")).expect("bound");
        let mut s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec![work.clone()],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let w = work.display().to_string();
        let (program, mut a) = s.wrap("make", &["all".into()], &work);
        // A machine with a container engine has its sockets covered besides.
        while let Some(i) = a.windows(3).position(|w| w[1] == "/dev/null" && engine(Path::new(&w[2]))) {
            a.drain(i..i + 3);
        }
        let mut whole: Vec<&str> = "--ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --bind".split(' ').collect();
        whole.extend([&w, &w, "--unshare-pid", "--unshare-ipc", "--unshare-uts"]);
        for v in crate::shell::HIDDEN_VARS.iter().chain(SESSION_VARS) {
            whole.extend(["--unsetenv", v]);
        }
        whole.extend(["--die-with-parent", "--new-session", "--chdir", &w, "--", "make", "all"]);
        assert_eq!((program.as_str(), a), ("/usr/bin/bwrap", whole.iter().map(|x| x.to_string()).collect::<Vec<_>>()));
        assert!(!s.closed() && s.describe()[1].contains("may reach the network"));
        s.kind = Kind::SandboxExec;
        let mac = format!(
            "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write* (subpath \"/private/tmp\") \
             (subpath \"/private/var/folders\") (literal \"/dev/null\") (literal \"/dev/tty\") (regex #\"^/dev/fd/\"))\n\
             (allow file-write* (subpath \"{w}\"))\n"
        );
        assert_eq!(s.profile(), mac);
        s.network = false;
        // Shut, no way goes round it: no socket of this computer, no name looked up, no address opened elsewhere.
        let shut = s.profile();
        let after = shut.strip_prefix(&mac).expect("the rest is as before");
        assert!(after.starts_with("(deny network*)\n(deny mach-lookup)\n(allow mach-lookup "), "{after}");
        assert!(after.ends_with("(deny job-creation)\n(deny appleevent-send)\n(deny lsopen)\n"), "{after}");
        assert!(!after.contains("(allow network") && !after.contains("dnssd") && !after.contains("launchservices"));
        assert!(!s.closed() && s.describe()[1].contains("nor the services of this computer"));
    }

    /// With the network shut: a `/run` of its own under what may be written, every socket it would still see covered
    /// after all that is mounted, and no capabilities.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_shut_network_leaves_no_socket_of_the_computers() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).expect("target");
        let d = tempfile::tempdir_in(&target).expect("temp");
        let work = std::fs::canonicalize(d.path()).expect("canon");
        for f in ["mine", "beside", "keys"] {
            std::fs::create_dir(work.join(f)).expect("made");
        }
        let bind = |p: &str| std::os::unix::net::UnixListener::bind(work.join(p)).expect("bound");
        let _listen = [bind("mine/db.sock"), bind("beside/x.sock"), bind("keys/agent.sock")];
        let s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: false,
            hosts: None,
            writable: vec![work.join("mine")],
            read_only: vec![],
            hidden: vec![work.join("keys")],
            engine: None,
        };
        let (_, a) = s.wrap("true", &[], &work);
        let p = |f: &str| work.join(f).display().to_string();
        let run = at(&a, &["--tmpfs", "/run"]).expect("its own /run");
        let bound = at(&a, &["--bind", &p("mine"), &p("mine")]).expect("writable");
        let end = at(&a, &["--cap-drop", "ALL", "--unshare-net"]).expect("no capabilities, no network");
        for f in ["mine/db.sock", "beside/x.sock"] {
            let over = at(&a, &["--ro-bind", "/dev/null", &p(f)]).unwrap_or_else(|| panic!("{f}: {a:?}"));
            assert!(run < bound && bound < over && over < end, "{f}: {a:?}");
        }
        assert!(!a.contains(&p("keys/agent.sock")), "its folder is hidden whole: {a:?}");
        // The program of a server under /run is read there still.
        let read = [PathBuf::from("/run"), PathBuf::from("/tmp")];
        let (_, a) = s.wrap_reading("true", &[], &work, &read);
        assert!(at(&a, &["--ro-bind", "/run", "/run"]).is_some_and(|r| r > run), "{a:?}");
    }

    #[test]
    fn a_container_engines_socket_is_known_by_its_path() {
        for yes in [
            "/run/docker.sock",
            "/home/me/.colima/default/docker.sock",
            "/run/containerd/containerd.sock",
            "/run/k3s/containerd/containerd.sock.ttrpc",
            "/run/cri-dockerd.sock",
            "/run/buildkit/buildkitd.sock",
            "/run/crio/crio.sock",
            "/Users/me/podman/podman-machine-default-api.sock",
            "/srv/Docker.raw.sock",
            "/var/lib/incus/unix.socket",
            "/var/snap/lxd/common/lxd/unix.socket",
        ] {
            assert!(engine(Path::new(yes)), "{yes}");
        }
        for no in [
            "/",
            "/run/postgresql/.s.PGSQL.5432",
            "/home/me/docker/app.sock",
            "/run/lxd/other.sock",
            "/var/lib/unix.socket",
            "/home/me/microphone.sock",
        ] {
            assert!(!engine(Path::new(no)), "{no}");
        }
    }

    /// Which sockets are covered: under `/run` an engine's where the host's is seen, and none where the sandbox has its
    /// own; in `/tmp` only what is put back in it; and never one in what is hidden.
    #[cfg(unix)]
    #[test]
    fn the_sockets_covered_are_those_a_command_would_see() {
        let s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec!["/tmp/mine".into(), "/work".into()],
            read_only: vec![],
            hidden: vec!["/run/user/1000".into()],
            engine: None,
        };
        let all = [
            "/run/containerd/containerd.sock",
            "/run/user/1000/docker.sock",
            "/tmp/docker.sock",
            "/tmp/mine/docker.sock",
            "/tmp/read/docker.sock",
            "/work/docker.sock",
        ];
        let seen = |shut: bool| {
            let read = [PathBuf::from("/tmp/read")];
            let seen = s.seen(all.iter().map(PathBuf::from).collect(), shut, &read);
            seen.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(seen(false), [all[0], all[3], all[4], all[5]]);
        assert_eq!(seen(true), [all[3], all[4], all[5]]);
    }

    /// An engine's socket is found where its folder may be entered and not listed, whatever its rights, and by a name it
    /// was given since; another's is left alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_container_engines_socket_is_found_wherever_it_lies() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        for f in ["closed", "lxd", "moved"] {
            std::fs::create_dir(base.join(f)).expect("made");
        }
        let bind = |p: &str| std::os::unix::net::UnixListener::bind(base.join(p)).expect("bound");
        let _listen = [bind("closed/podman.sock"), bind("lxd/unix.socket"), bind("moved/new"), bind("app.sock")];
        std::fs::rename(base.join("moved/new"), base.join("moved/docker.sock")).expect("renamed");
        let may = |p: &str, mode: u32| {
            std::fs::set_permissions(base.join(p), std::fs::Permissions::from_mode(mode)).expect("its rights");
        };
        may("lxd/unix.socket", 0);
        may("closed", 0o311);
        let found = bound_sockets(&[], engine);
        may("closed", 0o700);
        for p in ["closed/podman.sock", "lxd/unix.socket", "moved/docker.sock"] {
            assert!(found.contains(&base.join(p)), "{p}: {found:?}");
        }
        assert!(!found.contains(&base.join("app.sock")), "{found:?}");
    }

    /// An engine named at an address is said, and only where commands reach it.
    #[test]
    fn an_engine_named_at_an_address_is_said_where_commands_reach_it() {
        let s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: Some("tcp://10.0.0.5:2375".into()),
        };
        let says = |s: &Sandbox| s.describe().iter().any(|l| l.contains("tcp://10.0.0.5:2375"));
        assert!(says(&s));
        assert!(!says(&Sandbox { network: false, ..s }));
    }

    /// Bubblewrap started by a shell with a filter gains no rights by being setuid: there it goes without, and says so.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_setuid_bubblewrap_has_no_filter_and_says_what_is_open() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().expect("temp");
        let bwrap = d.path().join("bwrap");
        std::fs::write(&bwrap, "").expect("written");
        std::fs::set_permissions(&bwrap, std::fs::Permissions::from_mode(0o4755)).expect("setuid");
        let s = Sandbox::new(Kind::Bubblewrap(bwrap.clone()), false, &[], &[], None, &[], None);
        let (program, a) = s.wrap("true", &[], d.path());
        assert_eq!(program, bwrap.display().to_string());
        assert!(!s.closed() && a.contains(&"--unshare-net".to_string()) && !a.contains(&"--seccomp".to_string()));
        assert!(at(&a, &["--tmpfs", "/run"]).is_some(), "what needs no filter is closed: {a:?}");
        assert!(s.describe()[2].contains("this bubblewrap is setuid"), "{:?}", s.describe());
    }

    /// What is only read is so though its folder may be written, in a copy of the folder too.
    #[cfg(unix)]
    #[test]
    fn what_is_only_read_is_so_inside_a_writable_folder() {
        let d = tempfile::tempdir().expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        let (work, tree) = (base.join("work"), base.join("copy"));
        for f in [&work, &tree] {
            std::fs::create_dir_all(f.join("kept")).expect("made");
        }
        let mut s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec![work.clone()],
            read_only: vec![work.join("kept"), work.join("not-there")],
            hidden: vec![],
            engine: None,
        };
        for (s, of) in [(s.clone(), &work), (s.moved(&work, &tree), &tree)] {
            let (_, a) = s.wrap("sh", &[], of);
            let p = |p: &Path| p.display().to_string();
            let bound = at(&a, &["--bind", &p(of), &p(of)]).expect("writable");
            let read = at(&a, &["--ro-bind", &p(&of.join("kept")), &p(&of.join("kept"))]).expect("only read");
            assert!(read > bound && !a.contains(&p(&of.join("not-there"))), "{a:?}");
        }
        s.kind = Kind::SandboxExec;
        let profile = s.profile();
        let at = |l: String| profile.find(&l).unwrap_or_else(|| panic!("{l}: {profile}"));
        let kept = at(format!("(deny file-write* (subpath \"{}\"))", work.join("kept").display()));
        assert!(kept > at(format!("(allow file-write* (subpath \"{}\"))", work.display())), "the last rule decides");
    }

    #[cfg(unix)]
    #[test]
    fn paths_through_links_are_bound_where_they_really_are() {
        let d = tempfile::tempdir().expect("temp");
        let real = d.path().join("run");
        std::fs::create_dir_all(&real).expect("mkdir");
        std::fs::write(real.join("docker.sock"), "").expect("write");
        std::os::unix::fs::symlink(&real, d.path().join("varrun")).expect("link");
        let s = Sandbox::new(
            Kind::SandboxExec,
            true,
            &[],
            &[],
            None,
            &[d.path().join("varrun/docker.sock"), real.join("docker.sock")],
            None,
        );
        let canon = std::fs::canonicalize(real.join("docker.sock")).expect("canon");
        assert_eq!(s.hidden.iter().filter(|h| **h == canon).count(), 1);
        assert!(!s.hidden.iter().any(|h| h.starts_with(d.path().join("varrun"))));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_tools_may_use_is_never_hidden() {
        let home = PathBuf::from("/home/me");
        let s = Sandbox::new(Kind::SandboxExec, true, &[home.join(".ssh/project")], &[], Some(&home), &[], None);
        assert!(!s.hidden.contains(&home.join(".ssh")));
        assert!(s.profile().contains("(allow file-write* (subpath \"/home/me/.ssh/project\"))"));
        assert!(!s.profile().contains("deny network"));
    }

    /// Where this machine can make one: a command cannot write outside, nor see a hidden folder.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_real_sandbox_keeps_writes_inside() {
        let Ok(kind) = find() else { return };
        // Not in a temporary folder: commands may write the system's (on macOS, $TMPDIR under /var/folders).
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).expect("target");
        let d = tempfile::tempdir_in(&target).expect("temp");
        let work = d.path().join("work");
        let outside = d.path().join("outside");
        let secret = d.path().join("secret");
        std::fs::create_dir_all(&work).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::create_dir_all(&secret).expect("mkdir");
        std::fs::write(secret.join("key"), "sk").expect("write");
        let work = std::fs::canonicalize(&work).expect("canon");
        let s = Sandbox {
            kind,
            network: true,
            hosts: None,
            writable: vec![work.clone()],
            read_only: vec![],
            hidden: vec![std::fs::canonicalize(&secret).expect("canon")],
            engine: None,
        };
        let script = format!(
            "touch {w}/in && (touch {o}/out 2>/dev/null; echo out=$?) && (cat {s}/key 2>/dev/null; echo key=$?)",
            w = work.display(),
            o = std::fs::canonicalize(&outside).expect("canon").display(),
            s = std::fs::canonicalize(&secret).expect("canon").display()
        );
        let (prog, args) = s.wrap("sh", &["-c".into(), script], &work);
        let out = std::process::Command::new(prog).args(args).output().expect("runs");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(work.join("in").exists(), "{text}");
        assert!(!outside.join("out").exists(), "{text}");
        assert!(!text.contains("sk"), "{text}");
    }

    /// A start is made again only where no command ran: every line is bubblewrap's, of a place it was to cover that is
    /// gone.
    #[test]
    fn a_start_that_ended_before_its_command_is_told_from_one_that_ran() {
        let d = tempfile::tempdir().expect("temp");
        let there = d.path().join("there.sock");
        std::fs::write(&there, "").expect("written");
        let (gone, there) = (d.path().join("gone.sock").display().to_string(), there.display().to_string());
        let args = |over: &[&str], command: &[&str]| -> Vec<String> {
            let covers = over.iter().flat_map(|p| ["--ro-bind", "/dev/null", p]);
            covers.chain(["--"]).chain(command.iter().copied()).map(str::to_string).collect()
        };
        let a = args(&[&there, &gone], &["true"]);
        let file = format!("bwrap: Can't create file at {gone}: Read-only file system\n");
        let folder = format!("bwrap: Can't mkdir parents for {gone}: Read-only file system\n");
        assert!(never_ran(&a, Some(1), &file) && never_ran(&a, Some(1), &folder));
        // The command's own words, or its end, or another fault of the sandbox's.
        for (code, said) in [
            (Some(1), String::new()),
            (Some(2), file.clone()),
            (None, file.clone()),
            (Some(1), format!("{file}done\n")),
            (Some(1), file.replace("gone.sock", "there.sock")),
            (Some(1), file.replace("gone.sock", "gone.sock.other")),
            (Some(1), "bwrap: execvp nosuchprog: No such file or directory\n".into()),
        ] {
            assert!(!never_ran(&a, code, &said), "{code:?} {said}");
        }
        // Nor what only the command's arguments name, nor a start with no sandbox.
        assert!(!never_ran(&args(&[], &["--ro-bind", "/dev/null", &gone]), Some(1), &file));
        assert!(!never_ran(&[], Some(1), &file));
    }

    /// In a real one: the socket goes once it was found, and the command runs all the same, with what is left covered.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_command_runs_though_a_socket_went_just_before_it_was_covered() {
        let Ok(kind) = find() else { return };
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).expect("target");
        let d = tempfile::tempdir_in(&target).expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        std::fs::create_dir(base.join("beside")).expect("made");
        let bind = |p: &str| std::os::unix::net::UnixListener::bind(base.join(p)).expect("bound");
        let _listen = [bind("beside/goes.sock"), bind("beside/stays.sock")];
        let s = Sandbox::new(kind, false, &[], &[], None, &[], None);
        let ws = ca_workspace::Workspace::open(&base, &[]).expect("workspace");
        let ctx = crate::Context::new(std::sync::Arc::new(ws), None, std::time::Duration::from_secs(60));
        let starts = std::cell::Cell::new(0);
        let made = || {
            let look = "[ -S beside/stays.sock ] && echo open; [ -c beside/stays.sock ] && echo ran".to_string();
            let made = s.wrap("sh", &["-c".into(), look], &base);
            // After it was found, and before bubblewrap comes to it.
            let _ = std::fs::remove_file(base.join("beside/goes.sock"));
            starts.set(starts.get() + 1);
            made
        };
        let o = crate::shell::as_commands_run(made, "sh", "look", ctx.shell_timeout, &ctx).await;
        // Another test's socket may go under it too: then it is started once more than twice.
        assert!(o.text == "Exit code 0\nran" && (2..=STARTS).contains(&starts.get()), "{} {}", o.text, starts.get());
    }

    /// What is hidden but was not there when the sandbox was made, behind a link that begins at the root
    /// (`/var/run/docker.sock` on a system where Docker is started later): covered where it really is, and commands start.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_is_hidden_behind_a_link_and_came_later_is_covered_where_it_really_is() {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).expect("target");
        let d = tempfile::tempdir_in(&target).expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        std::fs::create_dir(base.join("real")).expect("made");
        std::os::unix::fs::symlink(base.join("real"), base.join("link")).expect("linked");
        let late = base.join("link/late.sock");
        let kind = find().unwrap_or(Kind::Bubblewrap("/usr/bin/bwrap".into()));
        let s = Sandbox::new(kind, true, &[], &[], None, std::slice::from_ref(&late), None);
        assert!(s.hidden.contains(&late), "not there yet, so as it was named: {:?}", s.hidden);
        // A file stands for the socket: a real one would be found by the other tests' sandboxes, and go under them.
        std::fs::write(base.join("real/late.sock"), "").expect("written");
        let look = "[ -c real/late.sock ] && echo covered".to_string();
        let (_, a) = s.wrap("sh", &["-c".into(), look.clone()], &base);
        let real = base.join("real/late.sock").display().to_string();
        assert!(at(&a, &["--ro-bind", "/dev/null", &real]).is_some(), "{a:?}");
        assert!(!a.contains(&late.display().to_string()), "{a:?}");
        if find().is_ok() {
            let o = output_of(|| {
                let (program, args) = s.wrap("sh", &["-c".into(), look.clone()], &base);
                let mut c = std::process::Command::new(program);
                c.args(args);
                c
            });
            let o = o.expect("runs");
            assert_eq!(String::from_utf8_lossy(&o.stdout), "covered\n", "{}", String::from_utf8_lossy(&o.stderr));
        }
    }

    /// Where `run` stands in `args` as consecutive arguments.
    #[cfg(unix)]
    fn at(args: &[String], run: &[&str]) -> Option<usize> {
        args.windows(run.len()).position(|w| w.iter().zip(run).all(|(a, b)| a == b))
    }

    #[cfg(unix)]
    #[test]
    fn bubblewrap_keeps_the_session_the_keys_and_what_runs_later_outside_out_of_reach() {
        let d = tempfile::tempdir().expect("temp");
        let (work, home, run) = (d.path().join("work"), d.path().join("home"), d.path().join("run"));
        std::fs::create_dir_all(work.join(".git")).expect("mkdir");
        std::fs::write(work.join(".git/config"), "[core]\n").expect("write");
        std::fs::create_dir_all(home.join(".gradle/init.d")).expect("mkdir");
        std::fs::create_dir_all(home.join(".m2")).expect("mkdir");
        std::fs::create_dir_all(home.join(".cargo")).expect("mkdir");
        std::fs::write(home.join(".cargo/credentials.toml"), "token").expect("write");
        std::fs::create_dir_all(&run).expect("mkdir");
        std::fs::write(run.join("bus"), "").expect("write");
        let canon = |p: &Path| std::fs::canonicalize(p).expect("canon");
        let (work, home, run) = (canon(&work), canon(&home), canon(&run));
        let s = Sandbox::new(
            Kind::Bubblewrap("/usr/bin/bwrap".into()),
            true,
            std::slice::from_ref(&work),
            &[],
            Some(&home),
            &[],
            Some(&run),
        );
        let (_, a) = s.wrap("sh", &["-c".into(), "make".into()], &work);
        let p = |p: PathBuf| p.display().to_string();
        assert!(at(&a, &["--tmpfs", &p(run.clone())]).is_some(), "the runtime folder whole: {a:?}");
        for v in ["DBUS_SESSION_BUS_ADDRESS", "SSH_AUTH_SOCK", "GPG_AGENT_INFO", "ARENA_API_KEY", "ANTHROPIC_API_KEY"] {
            assert!(at(&a, &["--unsetenv", v]).is_some(), "{v}: {a:?}");
        }
        assert!(at(&a, &["--unshare-pid", "--unshare-ipc", "--unshare-uts"]).is_some(), "{a:?}");
        // Gradle's and Maven's caches, made where their folders are; not the folders whole, whose settings run later.
        for c in [".gradle/caches", ".gradle/wrapper", ".gradle/.tmp", ".gradle/workers", ".m2/repository"] {
            assert!(home.join(c).is_dir(), "{c}");
            assert!(at(&a, &["--bind", &p(home.join(c)), &p(home.join(c))]).is_some(), "{c}: {a:?}");
        }
        for whole in [".gradle", ".m2"] {
            assert!(at(&a, &["--bind", &p(home.join(whole)), &p(home.join(whole))]).is_none(), "{whole}: {a:?}");
        }
        assert!(at(&a, &["--ro-bind", "/dev/null", &p(home.join(".cargo/credentials.toml"))]).is_some(), "{a:?}");
        // The repository's settings and hooks, read-only over the writable folder; its missing hooks folder made.
        let bound = at(&a, &["--bind", &p(work.clone()), &p(work.clone())]).expect("the folder");
        for g in [".git/config", ".git/hooks"] {
            let ro = at(&a, &["--ro-bind", &p(work.join(g)), &p(work.join(g))]).unwrap_or_else(|| panic!("{g}: {a:?}"));
            assert!(ro > bound, "{g} after the folder");
        }
        assert!(at(&a, &["--bind", &p(work.join(".git")), &p(work.join(".git"))]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_hooks_folder_is_bound_where_it_really_is() {
        let d = tempfile::tempdir().expect("temp");
        let (work, shared) = (d.path().join("work"), d.path().join("shared"));
        std::fs::create_dir_all(work.join(".git")).expect("mkdir");
        std::fs::create_dir_all(&shared).expect("mkdir");
        std::fs::write(work.join(".git/config"), "").expect("write");
        std::os::unix::fs::symlink(&shared, work.join(".git/hooks")).expect("link");
        let (work, shared) =
            (std::fs::canonicalize(&work).expect("canon"), std::fs::canonicalize(&shared).expect("canon"));
        let s = Sandbox {
            kind: Kind::Bubblewrap("/usr/bin/bwrap".into()),
            network: true,
            hosts: None,
            writable: vec![work.clone()],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let (_, a) = s.wrap("sh", &[], &work);
        let p = shared.display().to_string();
        assert!(at(&a, &["--ro-bind", &p, &p]).is_some(), "{a:?}");
        assert!(!a.contains(&work.join(".git/hooks").display().to_string()), "{a:?}");
    }

    #[cfg(unix)]
    #[test]
    fn macos_keeps_the_repositorys_settings_and_hooks_read_only_too() {
        let d = tempfile::tempdir().expect("temp");
        let work = d.path().join("work");
        std::fs::create_dir_all(work.join(".git/hooks")).expect("mkdir");
        std::fs::write(work.join(".git/config"), "").expect("write");
        // Where it really is, as the rules name it (on macOS the temporary folder is under /private).
        let work = std::fs::canonicalize(&work).expect("canon");
        let s = Sandbox {
            kind: Kind::SandboxExec,
            network: true,
            hosts: None,
            writable: vec![work.clone()],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let profile = s.profile();
        let allowed = profile.find(&format!("(allow file-write* (subpath \"{}\"))", work.display())).expect("allowed");
        for g in [".git/config", ".git/hooks"] {
            let denied = profile
                .find(&format!("(deny file-write* (subpath \"{}\"))", work.join(g).display()))
                .unwrap_or_else(|| panic!("{g}: {profile}"));
            assert!(denied > allowed, "the last rule that matches decides");
        }
    }

    /// A history linked to `/dev/null` (a common way to keep none) leaves `/dev/null` as it is: hiding it would make
    /// every `2>/dev/null` fail.
    #[cfg(unix)]
    #[test]
    fn a_history_linked_to_dev_null_does_not_hide_dev_null() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        std::os::unix::fs::symlink("/dev/null", home.join(".bash_history")).expect("link");
        for kind in [Kind::Bubblewrap("/usr/bin/bwrap".into()), Kind::SandboxExec] {
            let s = Sandbox::new(kind, true, &[], &[], Some(&home), &[], None);
            assert!(!s.hidden.iter().any(|h| h.starts_with("/dev")), "{:?}", s.hidden);
            let (_, a) = s.wrap("sh", &[], &home);
            assert!(at(&a, &["/dev/null", "/dev/null"]).is_none(), "{a:?}");
            assert!(!s.profile().contains("(deny file-read* file-write* (subpath \"/dev"), "{}", s.profile());
        }
    }

    /// Other tools' keys one folder down are hidden by their shape, without naming any tool; the rest of the folder is
    /// not.
    #[cfg(unix)]
    #[test]
    fn credentials_one_folder_down_in_the_home_are_hidden() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        for dir in [".tool", ".other", "plain"] {
            std::fs::create_dir_all(home.join(dir)).expect("mkdir");
        }
        for f in [".tool/.credentials.json", ".tool/settings.json", ".other/credentials.json", "plain/credentials.json"]
        {
            std::fs::write(home.join(f), "{}").expect("write");
        }
        let s = Sandbox::new(Kind::SandboxExec, true, &[], &[], Some(&home), &[], None);
        assert!(s.hidden.contains(&home.join(".tool/.credentials.json")), "{:?}", s.hidden);
        assert!(s.hidden.contains(&home.join(".other/credentials.json")), "{:?}", s.hidden);
        for shown in [".tool/settings.json", ".tool", "plain/credentials.json"] {
            assert!(!s.hidden.contains(&home.join(shown)), "{shown}: {:?}", s.hidden);
        }
    }

    /// With no `XDG_RUNTIME_DIR`, the runtime folder systemd made for this person is found where it always is.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_runtime_folder_is_found_without_its_variable() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().expect("temp");
        assert_eq!(runtime_folder(None, d.path()), None, "none made");
        let uid = std::fs::metadata("/proc/self").expect("proc").uid();
        let mine = d.path().join(uid.to_string());
        std::fs::create_dir(&mine).expect("mkdir");
        std::fs::create_dir(d.path().join((uid + 1).to_string())).expect("mkdir");
        assert_eq!(runtime_folder(None, d.path()), Some(mine));
        // The variable, where it is set, says where it is.
        let set = d.path().join("set");
        assert_eq!(runtime_folder(Some(&set), d.path()), Some(set));
    }

    /// Inside a real sandbox the session bus and the keys are gone, the repository's settings cannot be written, and
    /// a crate still builds. Where this machine cannot make one (as in a container), the sandbox's own arguments are
    /// followed for what a program can follow without one: its variables and its folder. The build then proves it
    /// needs none of what was unset.
    #[cfg(target_os = "linux")]
    #[test]
    fn inside_the_sandbox_there_is_no_session_bus_nor_key_and_a_crate_builds() {
        // Not in a temporary folder: the sandbox's /tmp is its own.
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&target).expect("target");
        let d = tempfile::tempdir_in(&target).expect("temp");
        let work = d.path().join("fixture");
        let run = d.path().join("run");
        std::fs::create_dir_all(work.join("src")).expect("mkdir");
        std::fs::create_dir_all(work.join(".git")).expect("mkdir");
        std::fs::write(work.join(".git/config"), "[core]\n").expect("write");
        std::fs::write(
            work.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
        )
        .expect("write");
        std::fs::write(work.join("src/main.rs"), "fn main() {}\n").expect("write");
        std::fs::create_dir_all(&run).expect("mkdir");
        std::fs::write(run.join("bus"), "").expect("write");
        let (work, run) = (std::fs::canonicalize(&work).expect("canon"), std::fs::canonicalize(&run).expect("canon"));
        let real = find().ok();
        let kind = real.clone().unwrap_or_else(|| Kind::Bubblewrap("/usr/bin/bwrap".into()));
        let s = Sandbox::new(kind, false, std::slice::from_ref(&work), &[], None, &[], Some(&run));
        let script = format!(
            "echo bus=${{DBUS_SESSION_BUS_ADDRESS:-none}} key=${{ANTHROPIC_API_KEY:-none}} seen=$(ls -A {r}); \
             (echo x >> .git/config) 2>/dev/null; echo config=$?; \
             \"$CARGO\" build --offline --quiet --target-dir {t} && echo built",
            r = run.display(),
            t = work.join("target").display(),
        );
        let made = || {
            let (prog, args) = s.wrap("sh", &["-c".into(), script.clone()], &work);
            let dash = args.iter().position(|a| a == "--").expect("the command");
            let mut cmd = match real {
                Some(_) => std::process::Command::new(prog),
                None => std::process::Command::new(&args[dash + 1]),
            };
            // Cargo names itself to the crates it compiles, so the build is read, not the environment.
            let cargo = option_env!("CARGO").unwrap_or("cargo");
            cmd.env("CARGO", cargo)
                .env("XDG_RUNTIME_DIR", &run)
                .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", run.display()))
                .env("ANTHROPIC_API_KEY", "sk-test-only");
            if real.is_some() {
                cmd.args(&args);
            } else {
                cmd.args(&args[dash + 2..]);
                for (i, a) in args[..dash].iter().enumerate() {
                    match a.as_str() {
                        "--unsetenv" => {
                            cmd.env_remove(&args[i + 1]);
                        }
                        "--chdir" => {
                            cmd.current_dir(&args[i + 1]);
                        }
                        _ => {}
                    }
                }
            }
            cmd
        };
        // A socket of another test's may go just then.
        let out = output_of(made).expect("runs");
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(text.contains("bus=none key=none"), "{text}");
        assert!(text.contains("built"), "{text}");
        if real.is_some() {
            assert!(text.contains("seen=\n"), "the runtime folder is empty: {text}");
            assert!(!text.contains("config=0"), "{text}");
            assert_eq!(std::fs::read_to_string(work.join(".git/config")).expect("read"), "[core]\n");
        }
    }

    #[test]
    fn a_folder_added_for_writing_is_where_it_really_is_and_stays_hidden_inside_a_hidden_one() {
        let d = tempfile::tempdir().expect("temp");
        let tree = d.path().join("step-1");
        std::fs::create_dir_all(&tree).expect("mkdir");
        let real = std::fs::canonicalize(&tree).expect("canon");
        let held = real.parent().expect("parent").to_path_buf();
        let s = Sandbox {
            kind: Kind::SandboxExec,
            network: false,
            hosts: None,
            writable: vec![PathBuf::from("/work")],
            read_only: vec![],
            hidden: vec![held.clone(), PathBuf::from("/secret")],
            engine: None,
        };
        let w = s.writing(&tree);
        assert_eq!(w.writable, vec![PathBuf::from("/work"), real.clone()]);
        assert_eq!(w.hidden, vec![held, PathBuf::from("/secret")], "what holds it is still hidden");
        assert_eq!(w.writing(&tree).writable.len(), 2, "added once");
        assert_eq!((w.kind, w.network), (s.kind, s.network));
    }

    #[test]
    fn a_copy_of_the_folder_is_written_in_its_place_and_the_folders_git_settings_stay_read_only() {
        let d = tempfile::tempdir().expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        let (root, tree) = (base.join("project"), base.join("copy"));
        std::fs::create_dir_all(root.join(".git")).expect("mkdir");
        std::fs::create_dir_all(root.join("web")).expect("mkdir");
        std::fs::write(root.join(".git/config"), "").expect("write");
        let other = base.join("other");
        let of = |writable: Vec<PathBuf>| Sandbox {
            kind: Kind::SandboxExec,
            network: false,
            writable,
            read_only: vec![],
            hidden: vec![],
            engine: None,
            hosts: None,
        };
        let s = of(vec![root.clone(), other.clone()]).moved(&root, &tree);
        assert_eq!(s.writable, vec![tree.clone(), other, root.join(".git")]);
        assert_eq!(s.git_settings(), vec![root.join(".git/config"), root.join(".git/hooks")]);
        // What is hidden in the folder is hidden in the copy, which holds it too.
        let hiding = Sandbox { hidden: vec![root.join("own/config"), base.join("keys")], ..of(vec![root.clone()]) };
        assert_eq!(
            hiding.moved(&root, &tree).hidden,
            vec![root.join("own/config"), base.join("keys"), tree.join("own/config")]
        );
        // Opened on a folder of the repository, its commands cannot write in `.git`: nor can they for the copy.
        assert_eq!(of(vec![root.join("web")]).moved(&root, &tree).writable, vec![tree.join("web")]);
    }

    #[test]
    fn a_program_sees_and_writes_its_own_settings_and_nothing_else_that_is_hidden() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        let own = home.join(".helper");
        std::fs::create_dir_all(own.join("keys")).expect("mkdir");
        for f in [".helper/sign-in.json", ".helper/keys/deep.json", ".helper/id_rsa", ".other.json"] {
            std::fs::write(home.join(f), "").expect("write");
        }
        let hidden: Vec<PathBuf> =
            [".helper/sign-in.json", ".helper/keys/deep.json", ".helper/id_rsa", ".other.json", ".ssh"]
                .iter()
                .map(|f| home.join(f))
                .collect();
        let s = Sandbox {
            kind: Kind::SandboxExec,
            network: true,
            hosts: None,
            writable: vec![PathBuf::from("/work")],
            read_only: vec![],
            hidden: hidden.clone(),
            engine: None,
        };
        let p = s.for_program(std::slice::from_ref(&own));
        assert_eq!(p.hidden, hidden[1..], "its own sign-in alone is shown");
        assert_eq!(p.writable, vec![PathBuf::from("/work"), own]);
        let none = s.for_program(&[]);
        assert_eq!((none.hidden, none.writable), (s.hidden, s.writable));
    }

    /// A step's worktree under `/tmp` is bound writable over the sandbox's own `/tmp`, and nothing after hides it.
    /// Where this machine can make a sandbox, a check there writes in it and reads its git status (the worktree's git
    /// files are in the project's `.git`).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_worktree_under_tmp_is_writable_inside_the_sandbox() {
        let d = tempfile::tempdir_in("/tmp").expect("temp");
        let base = std::fs::canonicalize(d.path()).expect("canon");
        let (root, tree) = (base.join("project"), base.join("steps/step-1"));
        std::fs::create_dir_all(&root).expect("mkdir");
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git").args(args).current_dir(&root).output().expect("git");
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q"]);
        git(&["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-q", "--allow-empty", "-m", "start"]);
        git(&["worktree", "add", "-q", "--detach", &tree.display().to_string(), "HEAD"]);
        let real = find().ok();
        let kind = real.clone().unwrap_or_else(|| Kind::Bubblewrap("/usr/bin/bwrap".into()));
        let s = Sandbox::new(kind, false, std::slice::from_ref(&root), &[], None, &[], None).writing(&tree);
        let script = "echo x > made && git status --porcelain".to_string();
        let made = || s.wrap("sh", &["-c".into(), script.clone()], &tree);
        let (_, args) = made();
        let at = |w: &[&str]| args.windows(w.len()).position(|x| x.iter().zip(w).all(|(a, b)| a == b));
        let t = tree.display().to_string();
        let tmp = at(&["--tmpfs", "/tmp"]).expect("its own /tmp");
        let bound = at(&["--bind", &t, &t]).expect("the worktree bound");
        assert!(bound > tmp, "{args:?}");
        assert!(
            !args[bound..].windows(2).any(|w| w[0] == "--tmpfs" && tree.starts_with(&w[1])),
            "nothing hides it after: {args:?}"
        );
        if real.is_some() {
            let start = || {
                let (program, args) = made();
                let mut c = std::process::Command::new(program);
                c.args(args);
                c
            };
            // A socket of another test's may go just then.
            let out = output_of(start).expect("runs");
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{said}{}", String::from_utf8_lossy(&out.stderr));
            assert!(said.contains("?? made"), "{said}");
            assert_eq!(std::fs::read_to_string(tree.join("made")).expect("made"), "x\n");
        }
    }

    /// The safe sandbox in bubblewrap: no network, its scratch folder and its shared memory (kept outside it) the
    /// only ones bound writable, the project read-only, the home's secrets hidden inside it, and the scratch folder
    /// bound after what hides, which is made read-only last.
    #[cfg(unix)]
    #[test]
    fn the_safe_sandbox_has_no_network_and_writes_only_its_scratch() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        for s in [".ssh", ".config/app", "proj", ".qwen"] {
            std::fs::create_dir_all(home.join(s)).expect("mkdir");
        }
        let scratch = home.join(".config/app/safe/run/work");
        std::fs::create_dir_all(&scratch).expect("mkdir");
        let own = home.join(".config/app");
        let safe = Safe::new(
            Kind::Bubblewrap("/usr/bin/bwrap".into()),
            &scratch,
            Some(1 << 20),
            std::slice::from_ref(&home),
            Some(&home),
            std::slice::from_ref(&own),
            None,
        );
        let (program, a) = safe.wrap("python3", &["-c".into(), "pass".into()]);
        assert_eq!(program, "/usr/bin/bwrap");
        let at = |w: &[&str]| a.windows(w.len()).position(|x| x.iter().zip(w).all(|(a, b)| a == b));
        let s = |p: &Path| p.display().to_string();
        for n in ["--unshare-net", "--unshare-user", "--disable-userns", "--assert-userns-disabled"] {
            assert!(a.contains(&n.to_string()), "{n}: {a:?}");
        }
        let writable: Vec<&String> = a.windows(2).filter(|w| w[0] == "--bind").map(|w| &w[1]).collect();
        assert_eq!(writable, [&s(&scratch)], "{a:?}");
        assert!(at(&["--size", "1048576", "--perms", "0700", "--tmpfs", "/dev/shm"]).is_some(), "{a:?}");
        assert!(at(&["--ro-bind", &s(&home), &s(&home)]).is_some(), "{a:?}");
        for hidden in [".ssh", ".qwen", ".config"] {
            assert!(at(&["--tmpfs", &s(&home.join(hidden))]).is_some(), "{hidden}: {a:?}");
        }
        let hides = at(&["--tmpfs", &s(&home.join(".config"))]).expect("hidden");
        let bound = at(&["--bind", &s(&scratch), &s(&scratch)]).expect("bound");
        assert!(bound > hides, "{a:?}");
        // Made read-only after the scratch folder is mounted in it.
        assert!(at(&["--remount-ro", &s(&home.join(".config"))]).is_some_and(|r| r > bound), "{a:?}");
        assert!(at(&["--remount-ro", "/"]).is_some(), "{a:?}");
        assert_eq!(a.iter().filter(|x| *x == "--").count(), 1);
        assert!(!a.contains(&"--seccomp".to_string()), "unfiltered: {a:?}");
        // Filtered: bubblewrap reads the filter from the descriptor named, before the program.
        let (_, a) = safe.filtered(7).wrap("python3", &[]);
        let at = |w: &[&str]| a.windows(w.len()).position(|x| x.iter().zip(w).all(|(a, b)| a == b));
        assert!(at(&["--seccomp", "7"]).is_some_and(|f| at(&["--"]).is_some_and(|end| f < end)), "{a:?}");
    }

    /// The safe sandbox's filter is a program of whole instructions that checks the ABI first and refuses System
    /// V's IPC with EPERM, where it is written for this machine.
    #[test]
    fn the_safe_filter_checks_the_abi_and_refuses_system_v_ipc() {
        let written_for = cfg!(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")));
        assert_eq!(ipc_filter().is_some(), written_for);
        let Some(bytes) = ipc_filter() else { return };
        assert_eq!(bytes.len() % 8, 0);
        let program: Vec<(u16, u8, u8, u32)> = bytes
            .chunks(8)
            .map(|c| {
                let k = u32::from_ne_bytes([c[4], c[5], c[6], c[7]]);
                (u16::from_ne_bytes([c[0], c[1]]), c[2], c[3], k)
            })
            .collect();
        // Its ABI loaded and checked before anything else.
        assert_eq!(program[0], (0x20, 0, 0, 4));
        assert_eq!(program[1].0, 0x15);
        // Every jump lands inside the program, and it ends on a return.
        for (i, (code, yes, no, _)) in program.iter().enumerate() {
            if code & 0x07 == 0x05 {
                assert!(i + 1 + usize::from(*yes.max(no)) < program.len(), "{i}");
            }
        }
        assert_eq!(program.last().map(|p| p.0), Some(0x06));
        assert!(program.contains(&(0x06, 0, 0, 0x0005_0001)), "EPERM");
    }

    /// A socket bound in a readable folder is covered, as a hidden file is: a read-only mount does not keep a
    /// program from connecting to it. One in what is hidden, or in the scratch folder, is not.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_socket_the_safe_sandbox_would_see_is_covered() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        for s in ["proj/run", ".ssh", "arena/safe/work"] {
            std::fs::create_dir_all(home.join(s)).expect("mkdir");
        }
        let (seen, hidden, own) =
            (home.join("proj/run/dev.sock"), home.join(".ssh/agent.sock"), home.join("arena/safe/work/own.sock"));
        let _listening: Vec<std::os::unix::net::UnixListener> =
            [&seen, &hidden, &own].iter().map(|p| std::os::unix::net::UnixListener::bind(p).expect("bind")).collect();
        assert!(bound_sockets(&[], |_| true).contains(&seen), "/proc/net/unix lists it");
        // Given another name since, as ssh does with its shared connections: listed by the old one, open by the new.
        let (old, new) = (home.join("proj/run/shared.tmp"), home.join("proj/run/shared"));
        let _shared = std::os::unix::net::UnixListener::bind(&old).expect("bind");
        std::fs::rename(&old, &new).expect("renamed");
        assert!(bound_sockets(&[], |_| true).contains(&new), "found by its folder");
        let safe = Safe::new(
            Kind::Bubblewrap("/usr/bin/bwrap".into()),
            &home.join("arena/safe/work"),
            None,
            &[home.join("proj"), home.clone()],
            Some(&home),
            &[home.join("arena")],
            None,
        );
        let (_, a) = safe.wrap("python3", &[]);
        let covers = |p: &Path| {
            let w = ["--ro-bind".to_string(), "/dev/null".into(), p.display().to_string()];
            a.windows(3).any(|x| x == w)
        };
        assert!(covers(&seen), "{a:?}");
        assert!(!covers(&hidden) && !covers(&own), "{a:?}");
        let covered = a.windows(3).position(|x| x[2] == seen.display().to_string()).expect("covered");
        let read = a.windows(3).position(|x| x[0] == "--ro-bind" && x[2] == home.join("proj").display().to_string());
        assert!(read.is_some_and(|r| r < covered), "after the folder it is in is mounted: {a:?}");
        // One a server in the project binds by a name relative to its working folder (`run/rel.sock`), which
        // /proc/net/unix lists by that name: a program does it (Python, where there is one), as this one's working
        // folder is all its tests'.
        let rel = home.join("proj/run/rel.sock");
        let bind = "import socket, time\ns = socket.socket(socket.AF_UNIX)\ns.bind('run/rel.sock')\ns.listen()\nprint('up', flush=True)\ntime.sleep(60)";
        let server = std::process::Command::new("python3")
            .current_dir(home.join("proj"))
            .args(["-c", bind])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .ok();
        if let Some(mut server) = server {
            let mut up = String::new();
            let out = server.stdout.take().expect("its output");
            std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut up).expect("up");
            assert_eq!(up.trim(), "up");
            assert!(bound_sockets(&[&home.join("proj")], |_| true).contains(&rel), "looked for in a readable folder");
            let (_, a) = safe.wrap("python3", &[]);
            assert!(a.windows(3).any(|x| x[0] == "--ro-bind" && x[2] == rel.display().to_string()), "{a:?}");
            let _ = server.kill();
            let _ = server.wait();
        }
    }

    /// What is hidden stays hidden: a readable folder that is a hidden one is not read, and one inside a hidden
    /// folder (a Python in uv's store) is mounted after what hides it, while the rest of that folder, and what is
    /// hidden inside the readable one, stay hidden.
    #[cfg(unix)]
    #[test]
    fn a_readable_folder_never_unhides_what_holds_it() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        let uv = home.join(".local/share/uv/python/cpython-3.12");
        for s in [".ssh", ".local/share/keyrings", "proj"] {
            std::fs::create_dir_all(home.join(s)).expect("mkdir");
        }
        std::fs::create_dir_all(uv.join("lib/python3.12")).expect("mkdir");
        std::fs::create_dir_all(uv.join("bin")).expect("mkdir");
        std::fs::write(uv.join("bin/python3"), "").expect("write");
        let scratch = home.join("scratch");
        std::fs::create_dir_all(&scratch).expect("mkdir");
        let readable = [home.clone(), home.join(".ssh"), uv.clone()];
        let kind = Kind::Bubblewrap("/usr/bin/bwrap".into());
        let safe = Safe::new(kind, &scratch, None, &readable, Some(&home), &[], None);
        assert!(safe.hidden.contains(&home.join(".ssh")) && safe.hidden.contains(&home.join(".local/share")));
        assert!(!safe.readable.contains(&home.join(".ssh")), "a hidden folder is not read: {:?}", safe.readable);
        let (_, a) = safe.wrap("python3", &[]);
        let at = |w: &[&str]| a.windows(w.len()).position(|x| x.iter().zip(w).all(|(a, b)| a == b));
        let s = |p: &Path| p.display().to_string();
        let share = at(&["--tmpfs", &s(&home.join(".local/share"))]).expect("hidden");
        let read = at(&["--ro-bind", &s(&uv), &s(&uv)]).expect("read");
        assert!(read > share, "{a:?}");
        assert!(at(&["--tmpfs", &s(&home.join(".ssh"))]).is_some(), "{a:?}");
        // macOS: the same, by the rules' order.
        let mac = Safe { kind: Kind::SandboxExec, ..safe };
        let p = &mac.wrap("python3", &[]).1[1];
        let order = |l: &str| p.find(l).unwrap_or_else(|| panic!("{l}: {p}"));
        let deny = |f: &Path| format!("(deny file-read* file-write* (subpath \"{}\"))", f.display());
        let allow = |f: &Path| format!("(allow file-read* (subpath \"{}\"))", f.display());
        assert!(order(&deny(&home.join(".local/share"))) < order(&allow(&uv)), "{p}");
        assert!(order(&allow(&home)) < order(&deny(&home.join(".ssh"))), "{p}");
        assert!(!p.contains(&allow(&home.join(".ssh"))), "{p}");
    }

    /// An interpreter's folder is read only when it is a real Python installation that neither is, holds nor lies in
    /// what is hidden (but in a known store of Pythons), and neither is nor holds the home folder.
    #[cfg(unix)]
    #[test]
    fn only_a_real_python_outside_the_secrets_is_an_interpreters_folder() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        let python = |f: &Path| {
            std::fs::create_dir_all(f.join("bin")).expect("mkdir");
            std::fs::create_dir_all(f.join("lib/python3.12")).expect("mkdir");
            std::fs::write(f.join("bin/python3"), "").expect("write");
        };
        let (uv, pyenv, in_ssh, fake) = (
            home.join(".local/share/uv/python/cpython-3.12"),
            home.join(".pyenv/versions/3.12.0"),
            home.join(".ssh/py"),
            home.join("tools"),
        );
        let (poetry, in_cache) = (home.join(".cache/pypoetry/virtualenvs/proj-x1-py3.12"), home.join(".cache/py"));
        for f in [&uv, &pyenv, &in_ssh, &home, &home.join(".local/share"), &poetry, &in_cache] {
            python(f);
        }
        std::fs::create_dir_all(&fake).expect("mkdir");
        std::fs::create_dir_all(home.join(".ssh")).expect("mkdir");
        let hidden = safe_hidden(Some(&home), &[home.join(".config/arena")], None);
        let ok = |f: &Path| python_folder(f, Some(&home), &hidden);
        assert!(ok(&uv) && ok(&pyenv), "a Python in its store");
        assert!(ok(&poetry), "a Poetry environment, though ~/.cache is hidden");
        assert!(!ok(&in_cache), "anything else in ~/.cache, though it looks like a Python");
        assert!(!ok(&in_ssh), "inside a secret");
        assert!(!ok(&home.join(".ssh")), "a secret itself");
        assert!(!ok(&home), "the home folder, which holds the secrets");
        assert!(!ok(&home.join(".local/share")), "a hidden folder, though it looks like a Python");
        assert!(!ok(&home.join(".local/share/uv/python")), "a store itself, not one Python in it");
        assert!(!ok(&fake), "no Python in it");
        assert!(!ok(Path::new("relative/py")), "not where it really is");
    }
    /// macOS's safe profile: no network, writes only in the scratch folder (not the temporary folders), the home
    /// folder unread but for what is readable, the secrets denied after what allows, and the scratch folder last.
    #[test]
    fn the_safe_profile_denies_the_network_and_writes_outside_scratch() {
        let safe = Safe {
            kind: Kind::SandboxExec,
            scratch: "/private/var/folders/x/scratch".into(),
            shm: None,
            readable: vec!["/Users/me/proj".into()],
            hidden: vec!["/Users/me/.ssh".into()],
            home: Some("/Users/me".into()),
            filter: None,
        };
        let (program, a) = safe.wrap("python3", &[]);
        assert_eq!(program, "/usr/bin/sandbox-exec");
        let p = &a[1];
        assert!(p.contains("(deny network*)") && p.contains("(deny file-write*)\n"), "{p}");
        let writes: Vec<&str> = p.lines().filter(|l| l.starts_with("(allow") && l.contains("file-write*")).collect();
        assert_eq!(writes.len(), 2, "{p}");
        assert!(writes[0].contains("/dev/null") && !writes[0].contains("subpath"), "{p}");
        assert_eq!(writes[1], "(allow file-read* file-write* (subpath \"/private/var/folders/x/scratch\"))", "{p}");
        let order = |l: &str| p.find(l).unwrap_or_else(|| panic!("{l}: {p}"));
        // The scratch folder last of what allows or denies files: nothing hidden covers it.
        assert!(order(writes[1]) > order("(deny file-read* file-write* (subpath \"/Users/me/.ssh\"))"), "{p}");
        assert!(
            order("(deny file-read* (subpath \"/Users/me\"))")
                < order("(allow file-read* (subpath \"/Users/me/proj\"))")
        );
        assert!(
            order("(allow file-read* (subpath \"/Users/me/proj\"))")
                < order("(deny file-read* file-write* (subpath \"/Users/me/.ssh\"))")
        );
    }
}
