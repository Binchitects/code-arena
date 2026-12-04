//! The native window's process between its window and its driver: what is this computer's to do is done here,
//! whether the driver is in-process (a local window) or on an SSH host (`code-arena ide --ssh HOST`).
//!
//! In every window (`remote_*`, answered here, never by a driver):
//! - `remote_hosts` → `remote_hosts{hosts: [name], recent: [label]}`: `~/.ssh/config`'s hosts and those connected
//!   to before.
//! - `remote_connect{host}` → `remote_connect{host, status}`: `probing`, then `ready{home}` (the host has this
//!   version), `install{os, arch, size}` (it has not, and this computer has the build to upload: the window asks
//!   the person) or `error{error}`. `remote_install{host}` uploads it (`uploading`, then `ready` or `error`).
//! - `remote_folders{host, path, key}` → `remote_folders{host, …}` as `folders` answers: the host's folders, read by
//!   a `code-arena ide --stdio --folders` there, kept while the picker is open.
//! - `remote_open{host, folder}`: a new window on that folder of the host (`remote_open{host, folder, error?}`).
//!
//! In a window on a host, also:
//! - `remote_link{host, state, folder?, error?, retry_in?}` is said to it: `connecting`, `up`, `lost` (it is
//!   connected again by itself, `retry_in` seconds later: a host that cannot be reached, a link that dropped) or
//!   `failed` (it waits for the person, `remote_reconnect`: a key or a host key refused, no Code Arena there, one of
//!   another version, ssh missing here; trying again by itself would only sign in again). A link that drops ends
//!   the host's session; the next resumes it (`--resume`, the session the last `state` named, in the mode, model and
//!   thinking the window last showed), the terminals of the one before ended (`term_exit`), and the window is told
//!   `behind` (it asks for the state, its terminals, and starts its language servers again).
//! - While the link is down, a `save` is answered `saved{error}`, and hot exit's `backup` and `backup_drop` are kept
//!   for the next link; the rest is not sent (the window's banner says the link is down).
//! - `remote_forward{url}`: a link to the host's localhost opened here through `ssh -L` (`remote_forward{url,
//!   local, error?}`).
//! - What would act on the host's desktop, or read a path of this computer there, is done here: `attach{from}` is
//!   sent with the file's bytes, `attach_pick` is this computer's dialog, `media_open` opens a copy fetched here
//!   (a folder cannot be), `diagram_open` and the updates say why not.
//!
//! The host is not trusted with this computer's files: a file is read for `attach{from}` only when this process's
//! own dialog gave its path (once) or the window says it was dropped or pasted there (`dropped`), never larger
//! than the attach limit (the host's word for it, and this computer's ceiling); and a line of the host's that only
//! this process says (`remote_*`, `attach_picked`, `media_open`, `diagram_open`, `update_done`) is passed over.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, broadcast, mpsc};

use crate::remote::{Failed, Ssh, Target, Why};
use crate::remote_face::{PROTOCOL, begins_as, check, hello, is_hello};

/// A message to or from the window: its face's number and the message.
type Msg = (u64, Value);

/// What every window's process has for the hosts.
pub struct Ctx {
    pub data: PathBuf,
    /// This computer's home, for `~/.ssh/config`.
    pub home: Option<PathBuf>,
    pub ssh: Ssh,
    /// The program a new window is started with (this one).
    pub program: PathBuf,
    /// This computer's Arena, for the hosts the person lets it be sent to (`remote.sendKey`).
    pub arena: Option<(String, String, Option<String>)>,
    pub send_key: Vec<String>,
    /// Where a host's build is looked for (`remote::build_dirs`).
    pub builds: Vec<PathBuf>,
    /// The hosts probed: the Code Arena each has of this version.
    ready: Mutex<HashMap<String, String>>,
    /// The folder pickers open, by host.
    pickers: Mutex<HashMap<String, mpsc::UnboundedSender<String>>>,
}

impl Ctx {
    pub fn of(app: &crate::app::App) -> Arc<Ctx> {
        let arena = match (&app.connection.url, &app.connection.api_key) {
            (Some(u), Some(k)) => Some((u.clone(), k.expose().to_string(), app.connection.gateway.clone())),
            _ => None,
        };
        Arc::new(Ctx {
            data: app.paths.data.clone(),
            // ssh reads the system's own home, whatever CODE_ARENA_HOME says.
            home: dirs::home_dir(),
            ssh: Ssh::system(app.settings.env()),
            program: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("code-arena")),
            arena,
            send_key: app.settings.strings(&ca_settings::schema::REMOTE_SEND_KEY),
            builds: crate::remote::build_dirs(&app.paths.data, app.settings.env()),
            ready: Mutex::default(),
            pickers: Mutex::default(),
        })
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn for_test(data: &Path, ssh: Ssh, builds: Vec<PathBuf>) -> Ctx {
        Ctx {
            data: data.to_path_buf(),
            home: Some(data.to_path_buf()),
            ssh,
            program: PathBuf::from("/bin/true"),
            arena: None,
            send_key: Vec::new(),
            builds,
            ready: Mutex::default(),
            pickers: Mutex::default(),
        }
    }

    fn ready_of(&self, label: &str) -> Option<String> {
        self.ready.lock().ok()?.get(label).cloned()
    }

    /// The hello this window says to `t`: the Arena key in it only when the person lets it go to that host.
    fn our_hello(&self, t: &Target) -> Value {
        // As the person names the host, whole: `sara@box` is not `box`, which another user's link may name.
        let allowed = self.send_key.iter().any(|h| Target::parse(h).is_ok_and(|h| h == *t));
        match (&self.arena, allowed) {
            (Some((url, key, gateway)), true) => {
                hello(PROTOCOL, ca_core::VERSION, json!({"arena": {"url": url, "key": key, "gateway": gateway}}))
            }
            _ => hello(PROTOCOL, ca_core::VERSION, json!({})),
        }
    }
}

fn say(to_ui: &broadcast::Sender<String>, v: Value) {
    let _ = to_ui.send(v.to_string());
}

/// The hosts connected to before, the latest first.
const RECENT: &str = "remote-hosts.json";

fn recent(data: &Path) -> Vec<String> {
    std::fs::read(data.join(RECENT))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
        .unwrap_or_default()
}

fn remember(data: &Path, label: &str) {
    let mut all = recent(data);
    all.retain(|h| h != label);
    all.insert(0, label.to_string());
    all.truncate(10);
    let _ = std::fs::create_dir_all(data);
    let _ = std::fs::write(data.join(RECENT), serde_json::to_string(&all).unwrap_or_default());
}

/// A local window's messages: those for the hosts answered here, the rest sent on to its driver.
pub fn local(
    ctx: Arc<Ctx>,
    to_driver: mpsc::UnboundedSender<Msg>,
    to_ui: broadcast::Sender<String>,
) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    tokio::spawn(async move {
        while let Some((face, m)) = rx.recv().await {
            if !hosts(&ctx, &to_ui, &m, None) && to_driver.send((face, m)).is_err() {
                break;
            }
        }
    });
    tx
}

/// The `remote_*` messages every window has: true when `m` is one of them (answered off the window's way).
/// `this`: the host this window is on, whose install connects it again.
fn hosts(ctx: &Arc<Ctx>, to_ui: &broadcast::Sender<String>, m: &Value, this: Option<&Arc<Link>>) -> bool {
    let kind = m["type"].as_str().unwrap_or("").to_string();
    if !kind.starts_with("remote_") {
        return false;
    }
    let (ctx, to_ui, m, this) = (ctx.clone(), to_ui.clone(), m.clone(), this.cloned());
    let typed = m["host"].as_str().unwrap_or("").to_string();
    match kind.as_str() {
        "remote_hosts" => {
            let hosts = ctx.home.as_deref().map(crate::remote::config_hosts).unwrap_or_default();
            say(&to_ui, json!({"type": "remote_hosts", "hosts": hosts, "recent": recent(&ctx.data)}));
        }
        "remote_connect" | "remote_install" => {
            tokio::spawn(async move {
                let install = kind == "remote_install";
                let reply = connect(&ctx, &to_ui, &typed, install).await;
                if reply["status"] == "ready"
                    && let Some(link) = this.filter(|l| l.target.label() == reply["host"].as_str().unwrap_or(""))
                {
                    if let Ok(mut p) = link.program.lock() {
                        *p = ctx.ready_of(&link.target.label());
                    }
                    link.wake.notify_waiters();
                }
                say(&to_ui, reply);
            });
        }
        "remote_folders" => folders(&ctx, &to_ui, &typed, &m),
        "remote_folders_done" => {
            if let Ok(t) = Target::parse(&typed)
                && let Ok(mut p) = ctx.pickers.lock()
            {
                p.remove(&t.label());
            }
        }
        "remote_open" => {
            let folder = m["folder"].as_str().unwrap_or("").to_string();
            let reply = match Target::parse(&typed) {
                Ok(t) => {
                    if let Ok(mut p) = ctx.pickers.lock() {
                        p.remove(&t.label());
                    }
                    remember(&ctx.data, &t.label());
                    match std::process::Command::new(&ctx.program)
                        .args(["ide", "--ssh", &t.label(), "-C", &folder])
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(mut child) => {
                            // Waited for once it closes, so no ended window is left behind it.
                            std::thread::spawn(move || child.wait());
                            json!({"type": "remote_open", "host": t.label(), "folder": folder})
                        }
                        Err(e) => json!({"type": "remote_open", "host": t.label(), "folder": folder,
                                         "error": format!("A new window could not be opened: {e}")}),
                    }
                }
                Err(e) => json!({"type": "remote_open", "host": typed, "folder": folder, "error": e}),
            };
            say(&to_ui, reply);
        }
        // This window's own (`remote_reconnect`, `remote_forward`): a local window has no link.
        _ => return false,
    }
    true
}

/// A host probed, and its build uploaded when `install` (the person said yes): `remote_connect{host, status}`.
async fn connect(ctx: &Ctx, to_ui: &broadcast::Sender<String>, typed: &str, install: bool) -> Value {
    let step = if install { Step::Install } else { Step::Ask };
    match reach(ctx, to_ui, typed, step).await {
        Ok(reply) => reply,
        Err(f) => {
            let host = Target::parse(typed).map(|t| t.label()).unwrap_or_else(|_| typed.to_string());
            json!({"type": "remote_connect", "host": host, "status": "error", "error": f.text})
        }
    }
}

/// Where a connect is: asked, the person said to install, or installed and probed again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Ask,
    Install,
    Installed,
}

/// `remote_connect` once the host is `ready` or offered the build (`install`); why not, by its kind.
async fn reach(ctx: &Ctx, to_ui: &broadcast::Sender<String>, typed: &str, step: Step) -> Result<Value, Failed> {
    let t = Target::parse(typed).map_err(|e| Failed::new(Why::Other, e))?;
    let host = t.label();
    let reply = |status: &str, more: Value| {
        let mut v = json!({"type": "remote_connect", "host": host, "status": status});
        if let (Some(o), Value::Object(more)) = (v.as_object_mut(), more) {
            o.extend(more);
        }
        v
    };
    say(to_ui, reply("probing", json!({})));
    let probe = ctx.ssh.probe(&t).await?;
    let rid = crate::remote::static_rid(&probe.os, &probe.arch);
    let build = rid.and_then(|r| crate::remote::local_build(r, &ctx.builds));
    let none = |text: String| Failed::new(Why::NoProgram, text);
    if probe.program.is_none() && step == Step::Install {
        let Some(build) = build else {
            return Err(none(crate::remote::what_to_install(&t, &probe, &ctx.builds)));
        };
        say(to_ui, reply("uploading", json!({})));
        ctx.ssh.install(&t, &build).await.map_err(|e| Failed::new(Why::Other, e))?;
        return Box::pin(reach(ctx, to_ui, typed, Step::Installed)).await;
    }
    let Some(program) = probe.program.clone() else {
        return match build {
            // What was put there does not say it is this version: offered again, it would be put there again.
            Some(_) if step == Step::Installed => Err(none(format!(
                "The build put on {host} does not run there as Code Arena {} (it found {}): install Code Arena {} \
                 on {host} yourself, as ~/.code-arena/bin/code-arena-{}.",
                ca_core::VERSION,
                if probe.others.is_empty() { "nothing".to_string() } else { probe.others.join("; ") },
                ca_core::VERSION,
                ca_core::VERSION,
            ))),
            Some(b) => Ok(reply(
                "install",
                json!({"os": probe.os, "arch": probe.arch, "rid": rid,
                       "size": std::fs::metadata(&b).map(|m| m.len()).unwrap_or(0),
                       "others": probe.others}),
            )),
            None => Err(none(crate::remote::what_to_install(&t, &probe, &ctx.builds))),
        };
    };
    if let Ok(mut r) = ctx.ready.lock() {
        r.insert(host.clone(), program);
    }
    remember(&ctx.data, &host);
    Ok(reply("ready", json!({"home": probe.home})))
}

/// The host's folder picker asked to list a folder: its `--folders` driver started the first time, kept for the next.
fn folders(ctx: &Arc<Ctx>, to_ui: &broadcast::Sender<String>, typed: &str, m: &Value) {
    let host = Target::parse(typed).map(|t| t.label()).unwrap_or_else(|_| typed.to_string());
    let failed = |e: String| {
        say(
            to_ui,
            json!({"type": "remote_folders", "host": host, "path": m["path"], "key": m["key"], "entries": [],
                   "error": e}),
        )
    };
    let Ok(t) = Target::parse(typed) else { return failed("Not a host.".into()) };
    let Some(program) = ctx.ready_of(&host) else { return failed(format!("{host} is not connected.")) };
    let ask = json!({"type": "folders", "path": m["path"], "files": false, "key": m["key"]}).to_string();
    let Ok(mut pickers) = ctx.pickers.lock() else { return };
    if let Some(tx) = pickers.get(&host)
        && tx.send(ask.clone()).is_ok()
    {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let _ = tx.send(ask);
    pickers.insert(host.clone(), tx);
    drop(pickers);
    let (ctx, to_ui) = (ctx.clone(), to_ui.clone());
    tokio::spawn(async move {
        let mut c = ctx.ssh.session(&t, &program, None, &[], true);
        let said = match c.spawn() {
            Ok(child) => picker(&ctx, &t, child, &mut rx, &to_ui).await,
            Err(e) => Err(e.to_string()),
        };
        if let Ok(mut p) = ctx.pickers.lock() {
            p.remove(&host);
        }
        if let Err(e) = said {
            say(&to_ui, json!({"type": "remote_folders", "host": host, "entries": [], "error": e}));
        }
    });
}

async fn picker(
    ctx: &Ctx,
    t: &Target,
    mut child: tokio::process::Child,
    asks: &mut mpsc::UnboundedReceiver<String>,
    to_ui: &broadcast::Sender<String>,
) -> Result<(), String> {
    let (mut stdin, stdout) = (child.stdin.take().ok_or("no input")?, child.stdout.take().ok_or("no output")?);
    let mut lines = BufReader::new(stdout).lines();
    stdin.write_all(format!("{}\n", ctx.our_hello_plain()).as_bytes()).await.map_err(|e| e.to_string())?;
    let theirs = match their_hello(&mut lines).await {
        Ok(v) => v,
        Err(e) => return Err(why(t, &mut child, e).await),
    };
    check(&theirs, PROTOCOL, ca_core::VERSION, "window", "host")?;
    loop {
        tokio::select! {
            ask = asks.recv() => match ask {
                Some(a) => stdin.write_all(format!("{a}\n").as_bytes()).await.map_err(|e| e.to_string())?,
                None => return Ok(()),
            },
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    if let Ok(mut v) = serde_json::from_str::<Value>(&l) {
                        v["type"] = json!("remote_folders");
                        v["host"] = json!(t.label());
                        say(to_ui, v);
                    }
                }
                _ => return Err(format!("The link to {} ended.", t.label())),
            },
        }
    }
}

impl Ctx {
    /// A hello with no key: the folder picker needs none.
    fn our_hello_plain(&self) -> Value {
        hello(PROTOCOL, ca_core::VERSION, json!({}))
    }
}

/// Why ssh ended before the hello: its last words.
async fn why(t: &Target, child: &mut tokio::process::Child, e: String) -> String {
    use tokio::io::AsyncReadExt;
    let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    let mut said = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = tokio::time::timeout(Duration::from_secs(2), s.read_to_string(&mut said)).await;
    }
    if said.trim().is_empty() { format!("{}: {e}", t.label()) } else { crate::remote::why_not(t, code, &said).text }
}

/// The other side's hello, lines before it passed over, a minute at most.
async fn their_hello(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Result<Value, String> {
    let read = async {
        for _ in 0..crate::remote_face::MOST_BEFORE_HELLO {
            match lines.next_line().await {
                Ok(Some(l)) => {
                    if let Some(v) = is_hello(&l) {
                        return Ok(v);
                    }
                }
                Ok(None) => return Err("it ended before it said hello".to_string()),
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("it said no hello".to_string())
    };
    tokio::time::timeout(Duration::from_secs(60), read)
        .await
        .map_err(|_| "it said no hello within a minute".to_string())?
}

/// How the host's driver is started besides its folder and session: as the person gave it (`--mode`, `--model`,
/// `--thinking`, `--add-dir`, `-c`, `--fork-session`, `--plan`), then, once a `state` named the session, in the
/// mode, model and thinking the window last showed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Start {
    pub mode: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    /// The host's folders, as typed.
    pub add_dirs: Vec<String>,
    /// Until a `state` names the session: the folder's latest on the host (`-c`), a fork of the one taken up, the
    /// plan carried on.
    pub latest: bool,
    pub fork: bool,
    pub carry_plan: bool,
}

impl Start {
    /// The driver's options, each word apart (quoted for the host's shell by `Ssh::session`).
    fn words(&self, session: Option<&str>) -> Vec<String> {
        let mut w = Vec::new();
        let mut put = |k: &str, v: &str| {
            w.push(k.to_string());
            w.push(v.to_string());
        };
        match session.filter(|s| !s.is_empty()) {
            Some(id) => put("--resume", id),
            None if self.latest => w.push("--continue".into()),
            None => {}
        }
        if self.fork && (session.is_some() || self.latest) {
            w.push("--fork-session".into());
        }
        if self.carry_plan {
            w.push("--plan".into());
        }
        for (k, v) in [("--mode", &self.mode), ("--model", &self.model), ("--thinking", &self.thinking)] {
            if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
                w.push(k.to_string());
                w.push(v.to_string());
            }
        }
        for d in &self.add_dirs {
            w.push("--add-dir".into());
            w.push(d.clone());
        }
        w
    }

    /// What the session's `state` or `status` says it runs in now, taken when it is a word the options take.
    fn shown(&mut self, v: &Value) {
        let word = |k: &str, most: usize| {
            v[k].as_str()
                .filter(|s| !s.is_empty() && s.len() <= most && !s.chars().any(|c| c.is_control()))
                .map(str::to_string)
        };
        if let Some(m) = word("mode", 16).filter(|m| ca_agent::Mode::parse(m).is_some()) {
            self.mode = Some(m);
        }
        if let Some(m) = word("model", 256) {
            self.model = Some(m);
        }
        if let Some(t) =
            word("thinking", 32).filter(|t| t.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)))
        {
            self.thinking = Some(t);
        }
    }
}

/// A window's link to its host.
pub struct Link {
    pub target: Target,
    /// The Code Arena on the host, once known.
    program: Mutex<Option<String>>,
    /// The folder and the session the host's last `state` named: the next link resumes them.
    folder: Mutex<Option<String>>,
    session: Mutex<Option<String>>,
    /// How the driver is started (see [`Start`]).
    start: Mutex<Start>,
    /// The host's home, as its driver's hello said it.
    home: Mutex<Option<String>>,
    /// Where the window's messages go to while the link is up.
    writer: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// The window's messages before the first link (its `hello` among them).
    waiting: Mutex<Vec<String>>,
    /// Hot exit's `backup` and `backup_drop` said while the link was down, the last of each file: the next link's.
    held: Mutex<HashMap<String, String>>,
    ever_up: AtomicBool,
    quitting: AtomicBool,
    /// Connect again now (the person asked, the host was installed, or the window quit). Said only to a link that
    /// waits: one asked meanwhile is not kept for the next wait.
    wake: Notify,
    /// The terminals open on the host, to be said ended when the link drops.
    terminals: Mutex<HashSet<u64>>,
    /// The forwards open, by the host's port: this computer's port, and the ssh that holds it.
    forwards: Mutex<HashMap<u16, (u16, tokio::process::Child)>>,
    /// The folder of this computer where fetched copies are kept, made the first time (the person's alone).
    copies: Mutex<Option<PathBuf>>,
    /// The paths this process's own dialog gave (`attach_pick`): each read once for `attach{from}`.
    picked: Mutex<HashSet<String>>,
    /// The most a file attached may hold, as the host last said it (`state.attach`, `attach_limits`).
    most: std::sync::atomic::AtomicU64,
    /// The desktop's guards this window holds, told when the host's folder changes.
    guards: Guards,
}

/// The desktop's guards of a window on a host (`instance`): `ide.instance` (with the PET) when it holds it, and its
/// own for each host and folder it answers for. Let go when the window goes.
#[derive(Default)]
pub struct Guards {
    /// The data folder whose `ide.instance` this window holds, and its guard.
    main: Mutex<Option<(PathBuf, crate::instance::Guard)>>,
    keys: Mutex<Option<crate::instance::Keys>>,
}

impl Guards {
    /// The host's folder is `keys[0]` now (and the others too, `~` while it is the host's home).
    fn moved(&self, keys: &[PathBuf]) {
        if let (Ok(m), Some(first)) = (self.main.lock(), keys.first())
            && let Some((data, _)) = m.as_ref()
        {
            crate::instance::moved(data, first);
        }
        if let Ok(k) = self.keys.lock()
            && let Some(k) = k.as_ref()
        {
            k.keep(keys);
        }
    }

    /// The window has gone: a launch now opens a window of its own.
    pub fn let_go(&self) {
        if let Ok(mut m) = self.main.lock() {
            m.take();
        }
        if let Ok(mut k) = self.keys.lock() {
            k.take();
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    fn keys_held(&self) -> Vec<PathBuf> {
        self.keys.lock().ok().and_then(|k| k.as_ref().map(crate::instance::Keys::held)).unwrap_or_default()
    }
}

/// The most a file attached from this computer may hold, whatever the host says.
const MOST_ATTACH: u64 = 64 * 1024 * 1024;

impl Link {
    fn tell(&self, to_ui: &broadcast::Sender<String>, state: &str, more: Value) {
        let mut v = json!({"type": "remote_link", "host": self.target.label(), "state": state,
                           "folder": self.folder.lock().ok().and_then(|f| f.clone())});
        if let (Some(o), Value::Object(more)) = (v.as_object_mut(), more) {
            o.extend(more);
        }
        say(to_ui, v);
    }

    /// A path of the host's as a whole path: those the window says are from the folder's top.
    fn whole(&self, path: &str) -> String {
        if path.starts_with('/') {
            return path.to_string();
        }
        let root = self.folder.lock().ok().and_then(|f| f.clone()).unwrap_or_default();
        match path.trim_start_matches("./") {
            "" => root,
            p => format!("{}/{p}", root.trim_end_matches('/')),
        }
    }

    /// The most a file attached may hold now: the host's word, never more than this computer's ceiling.
    fn most_attach(&self) -> u64 {
        match self.most.load(Ordering::Relaxed) {
            0 => ca_arena::attachments::DEFAULT_MOST_BYTES,
            n => n,
        }
        .min(MOST_ATTACH)
    }

    /// The folder of fetched copies, made the first time.
    fn copies(&self) -> Result<PathBuf, String> {
        let mut c = self.copies.lock().map_err(|e| e.to_string())?;
        if let Some(d) = c.as_ref() {
            return Ok(d.clone());
        }
        let d = crate::remote::private_folder("code-arena-remote-").map_err(|e| e.to_string())?;
        *c = Some(d.clone());
        Ok(d)
    }

    /// The keys of the desktop's guard for `folder` of the host: its own, and `~` while it is the host's home.
    fn keys_for(&self, folder: &str) -> Vec<PathBuf> {
        let mut keys = vec![claim_key(&self.target, Some(folder))];
        let home = self.home.lock().ok().and_then(|h| h.clone());
        if home.is_some_and(|h| h.trim_end_matches('/') == folder.trim_end_matches('/')) {
            keys.push(claim_key(&self.target, None));
        }
        keys
    }
}

/// The window on `target`: its messages (returned) go over the link, which is kept up (see the module's words)
/// until the window says `quit`. The task returned ends then.
pub fn remote(
    ctx: Arc<Ctx>,
    target: Target,
    folder: Option<String>,
    resume: Option<String>,
    start: Start,
    to_ui: broadcast::Sender<String>,
    guards: Guards,
) -> (mpsc::UnboundedSender<Msg>, Arc<Link>, tokio::task::JoinHandle<()>) {
    let link = Arc::new(Link {
        target,
        program: Mutex::new(None),
        folder: Mutex::new(folder),
        session: Mutex::new(resume),
        start: Mutex::new(start),
        home: Mutex::new(None),
        writer: Mutex::new(None),
        waiting: Mutex::default(),
        held: Mutex::default(),
        ever_up: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
        wake: Notify::new(),
        terminals: Mutex::default(),
        forwards: Mutex::default(),
        copies: Mutex::new(None),
        picked: Mutex::default(),
        most: std::sync::atomic::AtomicU64::new(0),
        guards,
    });
    let (tx, rx) = mpsc::unbounded_channel::<Msg>();
    tokio::spawn(pump(ctx.clone(), link.clone(), rx, tx.clone(), to_ui.clone()));
    let task = tokio::spawn(keep_up(ctx, link.clone(), to_ui));
    (tx, link, task)
}

/// The window's messages: this computer's done here, the rest written to the host while the link is up.
async fn pump(
    ctx: Arc<Ctx>,
    link: Arc<Link>,
    mut rx: mpsc::UnboundedReceiver<Msg>,
    again: mpsc::UnboundedSender<Msg>,
    to_ui: broadcast::Sender<String>,
) {
    while let Some((_, m)) = rx.recv().await {
        if hosts(&ctx, &to_ui, &m, Some(&link)) || here(&ctx, &link, &m, &again, &to_ui) {
            continue;
        }
        let kind = m["type"].as_str().unwrap_or("");
        if kind == "term_open"
            && let (Some(id), Ok(mut t)) = (m["id"].as_u64(), link.terminals.lock())
        {
            t.insert(id);
        }
        if kind == "term_close"
            && let (Some(id), Ok(mut t)) = (m["id"].as_u64(), link.terminals.lock())
        {
            t.remove(&id);
        }
        let line = m.to_string();
        if kind == "quit" {
            link.quitting.store(true, Ordering::SeqCst);
            link.wake.notify_waiters();
        }
        let writer = link.writer.lock().ok().and_then(|w| w.clone());
        match writer {
            Some(w) if w.send(line.clone()).is_ok() => {}
            // The window asked (Exit says first what is not saved while the link is down).
            _ if kind == "quit" => say(&to_ui, json!({"type": "bye"})),
            _ if !link.ever_up.load(Ordering::SeqCst) => {
                if let Ok(mut q) = link.waiting.lock() {
                    q.push(line);
                }
            }
            // The link is down: the window was told, and the next link begins with the session's state. What
            // would be lost unsaid is answered, or kept for that link.
            _ => down(&link, &to_ui, kind, &m, line),
        }
    }
}

/// A message of the window's while the link is down: a save is refused with words, what hot exit keeps aside is
/// kept for the next link (the last of each file), and the rest is not sent.
fn down(link: &Link, to_ui: &broadcast::Sender<String>, kind: &str, m: &Value, line: String) {
    match kind {
        "save" => say(
            to_ui,
            json!({"type": "saved", "path": m["path"],
                   "error": format!("the link to {} is down: save it again once it is up.", link.target.label())}),
        ),
        "backup" | "backup_drop" => {
            if let (Some(path), Ok(mut h)) = (m["path"].as_str(), link.held.lock()) {
                h.insert(path.to_string(), line);
            }
        }
        _ => {}
    }
}

/// What the window asks that is this computer's to do: true when `m` was one, done off the window's way.
fn here(
    ctx: &Arc<Ctx>,
    link: &Arc<Link>,
    m: &Value,
    again: &mpsc::UnboundedSender<Msg>,
    to_ui: &broadcast::Sender<String>,
) -> bool {
    let kind = m["type"].as_str().unwrap_or("");
    let ours = matches!(
        kind,
        "remote_reconnect"
            | "remote_forward"
            | "attach_pick"
            | "media_open"
            | "diagram_open"
            | "update_check"
            | "update_install"
    ) || (kind == "attach" && m["from"].is_string());
    if !ours {
        return false;
    }
    let (ctx, link, m, again, to_ui) = (ctx.clone(), link.clone(), m.clone(), again.clone(), to_ui.clone());
    let host = link.target.label();
    match m["type"].as_str().unwrap_or("") {
        "remote_reconnect" => link.wake.notify_waiters(),
        "remote_forward" => {
            tokio::spawn(async move {
                let url = m["url"].as_str().unwrap_or("").to_string();
                let reply = match forward(&ctx, &link, &url).await {
                    Ok(local) => {
                        let at = crate::remote::forwarded_url(&url, local);
                        let opened = crate::ide_media::system_open(Path::new(&at));
                        json!({"type": "remote_forward", "url": url, "local": at, "error": opened.err()})
                    }
                    Err(e) => json!({"type": "remote_forward", "url": url, "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "attach" if m["from"].is_string() => {
            let from = m["from"].as_str().unwrap_or("").to_string();
            let name = Path::new(&from).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("file".into());
            let failed =
                |e: String| say(&to_ui, json!({"type": "attached_file", "key": m["key"], "name": name, "error": e}));
            // Only what the person gave here: this process's dialog's (once), or what they dropped or pasted.
            let picked = link.picked.lock().is_ok_and(|mut p| p.remove(&from));
            if !picked && m["dropped"] != true {
                failed(format!("{name} was not chosen on this computer: it is not sent to {host}."));
                return true;
            }
            let most = link.most_attach();
            tokio::spawn(async move {
                match read_most(Path::new(&from), most).await {
                    Ok(bytes) => {
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        let _ = again.send((0, json!({"type": "attach", "key": m["key"], "name": name, "data": data})));
                    }
                    Err(e) => say(
                        &to_ui,
                        json!({"type": "attached_file", "key": m["key"], "name": name, "error": format!("{name}: {e}")}),
                    ),
                }
            });
        }
        "attach_pick" => {
            tokio::task::spawn_blocking(move || {
                let reply = match crate::ide_attach::pick() {
                    Ok(paths) => {
                        picked_here(&link, &paths);
                        json!({"type": "attach_picked", "key": m["key"], "paths": paths})
                    }
                    Err(e) => json!({"type": "attach_picked", "key": m["key"], "paths": [], "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "media_open" => {
            tokio::spawn(async move {
                let path = m["path"].as_str().unwrap_or("").to_string();
                let reply = match open_copy(&ctx, &link, &path).await {
                    Ok(()) => json!({"type": "media_open", "path": path}),
                    Err(e) => json!({"type": "media_open", "path": path, "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "diagram_open" => say(
            &to_ui,
            json!({"type": "diagram_open", "id": m["id"],
                   "error": format!("The folder is on {host}: its diagrams open in the window only.")}),
        ),
        "update_check" | "update_install" => say(
            &to_ui,
            json!({"type": "update_done",
                   "error": format!("This window is on {host}: update Code Arena on this computer (its own window), \
                                     and the host is given the same version when it connects.")}),
        ),
        _ => return false,
    }
    true
}

/// The paths this process's own dialog gave: each may be read once for `attach{from}`.
fn picked_here(link: &Link, paths: &[String]) {
    if let Ok(mut p) = link.picked.lock() {
        p.extend(paths.iter().cloned());
    }
}

/// A file of this computer's read whole, `most` bytes at most (looked at before it is read, and read no further).
async fn read_most(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    let too_large = || format!("it is larger than {} MB, the most a file attached may hold.", most / (1024 * 1024));
    let meta = tokio::fs::metadata(path).await.map_err(|e| format!("it could not be read: {e}"))?;
    if !meta.is_file() {
        return Err("it is not a file.".into());
    }
    if meta.len() > most {
        return Err(too_large());
    }
    let f = tokio::fs::File::open(path).await.map_err(|e| format!("it could not be read: {e}"))?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    f.take(most + 1).read_to_end(&mut bytes).await.map_err(|e| format!("it could not be read: {e}"))?;
    if bytes.len() as u64 > most {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The host's file copied here and opened with this computer's program for it.
async fn open_copy(ctx: &Ctx, link: &Link, path: &str) -> Result<(), String> {
    let whole = link.whole(path);
    let name = Path::new(&whole).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name.is_empty() {
        return Err(format!("The folder is on {}: it cannot be shown on this computer.", link.target.label()));
    }
    let to = link.copies()?.join(name);
    ctx.ssh.fetch(&link.target, &whole, &to, MOST_COPY).await?;
    crate::ide_media::system_open(&to)
}

/// The largest file copied here to be opened.
const MOST_COPY: u64 = 512 * 1024 * 1024;

/// The host's port the link names, forwarded here (once: a forward open is used again): this computer's port.
async fn forward(ctx: &Ctx, link: &Link, url: &str) -> Result<u16, String> {
    let port = crate::remote::local_port(url).ok_or_else(|| format!("{url} is not an address of the host's own."))?;
    if let Ok(mut f) = link.forwards.lock()
        && let Some((local, child)) = f.get_mut(&port)
    {
        if matches!(child.try_wait(), Ok(None)) {
            return Ok(*local);
        }
        f.remove(&port);
    }
    let (local, child) = ctx.ssh.forward(&link.target, port).await?;
    if let Ok(mut f) = link.forwards.lock() {
        f.insert(port, (local, child));
    }
    Ok(local)
}

/// The link kept up: connected, its lines passed to the window, and connected again when it drops, until `quit`.
async fn keep_up(ctx: Arc<Ctx>, link: Arc<Link>, to_ui: broadcast::Sender<String>) {
    let mut delay = 1u64;
    loop {
        if link.quitting.load(Ordering::SeqCst) {
            return;
        }
        link.tell(&to_ui, "connecting", json!({}));
        let failed = match up(&ctx, &link, &to_ui).await {
            // It was up, and dropped (or the window quit).
            Ok(()) => {
                delay = 1;
                None
            }
            Err(Down::Retry(e)) => Some((e, true)),
            Err(Down::Wait(e)) => Some((e, false)),
        };
        // Heard from now on, before `quitting` is looked at: a quit or a Reconnect after this wakes the wait below,
        // and one before it (while the link was being made) is not kept for it.
        let woken = link.wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if link.quitting.load(Ordering::SeqCst) {
            return;
        }
        // The host's session ended with the link: its terminals did too.
        let ended: Vec<u64> = link.terminals.lock().map(|mut t| t.drain().collect()).unwrap_or_default();
        for id in ended {
            say(&to_ui, json!({"type": "term_exit", "id": id, "code": null}));
        }
        match failed {
            Some((e, false)) => {
                link.tell(&to_ui, "failed", json!({"error": e}));
                woken.await;
            }
            Some((e, true)) => {
                link.tell(&to_ui, "lost", json!({"error": e, "retry_in": delay}));
                let _ = tokio::time::timeout(Duration::from_secs(delay), woken).await;
                delay = (delay * 2).min(30);
            }
            None => {
                link.tell(&to_ui, "lost", json!({"error": "The link dropped.", "retry_in": 0}));
            }
        }
    }
}

/// Why a link is not up: to be tried again by itself, or only when the person asks.
enum Down {
    Retry(String),
    Wait(String),
}

impl Down {
    /// As its kind says: what would only try the same sign-in again waits for the person.
    fn of(f: Failed) -> Down {
        if f.waits() { Down::Wait(f.text) } else { Down::Retry(f.text) }
    }
}

/// Whether a line of the host's is one the window must not take from it: a kind only this computer's process says,
/// or a line whose kind cannot be told (its `type` said twice, or no message at all). Its kind is read as the
/// window reads it, from the whole line: a host may put `type` anywhere in it, spaced or escaped.
fn window_s_own(line: &str) -> bool {
    const OWN: [&str; 5] = ["attach_picked", "media_open", "diagram_open", "update_done", "remote_refused"];
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(rename = "type")]
        kind: Option<String>,
    }
    match serde_json::from_str::<Head>(line) {
        Ok(Head { kind: Some(k) }) => OWN.contains(&k.as_str()) || k.starts_with("remote_"),
        Ok(Head { kind: None }) => false,
        Err(_) => true,
    }
}

/// One link: probed when the host's program is not known yet, started, the hellos said, then up until it drops.
async fn up(ctx: &Arc<Ctx>, link: &Arc<Link>, to_ui: &broadcast::Sender<String>) -> Result<(), Down> {
    let t = link.target.clone();
    let known = link.program.lock().ok().and_then(|p| p.clone()).or_else(|| ctx.ready_of(&t.label()));
    let program = match known {
        Some(p) => p,
        None => match reach(ctx, to_ui, &t.label(), Step::Ask).await {
            Ok(reply) if reply["status"] == "ready" => {
                ctx.ready_of(&t.label()).ok_or_else(|| Down::Wait("not ready".into()))?
            }
            // The window asks the person whether to upload it (`remote_install`, which wakes the link).
            Ok(reply) => {
                say(to_ui, reply);
                return Err(Down::Wait(format!("{} has no Code Arena {}.", t.label(), ca_core::VERSION)));
            }
            Err(f) => return Err(Down::of(f)),
        },
    };
    if let Ok(mut p) = link.program.lock() {
        *p = Some(program.clone());
    }
    let (folder, session) =
        (link.folder.lock().ok().and_then(|f| f.clone()), link.session.lock().ok().and_then(|s| s.clone()));
    let words = link.start.lock().map(|s| s.words(session.as_deref())).unwrap_or_default();
    let mut child = ctx
        .ssh
        .session(&t, &program, folder.as_deref(), &words, false)
        .spawn()
        .map_err(|e| Down::of(ctx.ssh.not_started(&e)))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(Down::Retry("ssh gave no input or output".into()));
    };
    let stderr = child.stderr.take();
    // What the host's driver says on its stderr goes to this computer's log, its last lines kept for a failure.
    let last = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut heard = stderr.map(|e| {
        let last = last.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(e).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                crate::log::line(&format!("host: {l}"));
                if let Ok(mut k) = last.lock() {
                    k.push(l);
                    let n = k.len();
                    if n > 20 {
                        k.drain(..n - 20);
                    }
                }
            }
        })
    });
    let said_by_ssh = |code: Option<i32>| {
        let text = last.lock().map(|k| k.join("\n")).unwrap_or_default();
        crate::remote::why_not(&t, code, &text)
    };
    // The host's hello is heard first: ours (which may carry the Arena key) goes only to a host of this version.
    let mut lines = BufReader::new(stdout).lines();
    let theirs = match their_hello(&mut lines).await {
        Ok(v) => v,
        Err(e) => {
            let code =
                tokio::time::timeout(Duration::from_secs(2), child.wait()).await.ok().and_then(|s| s.ok()?.code());
            heard_all(&mut heard).await;
            let said = said_by_ssh(code);
            // The host's Code Arena is not there any more (127: the host's shell found no such program): it is
            // probed again next time, and offered again when it is not found.
            if code == Some(127) {
                if let Ok(mut p) = link.program.lock() {
                    *p = None;
                }
                if let Ok(mut r) = ctx.ready.lock() {
                    r.remove(&t.label());
                }
            }
            let text = if said.text.contains(&t.label()) { said.text } else { format!("{}: {e}", t.label()) };
            return Err(Down::of(Failed::new(said.why, text)));
        }
    };
    if let Err(e) = check(&theirs, PROTOCOL, ca_core::VERSION, "window", "host") {
        // The host's program is not this version after all: it is probed again next time.
        if let Ok(mut p) = link.program.lock() {
            *p = None;
        }
        if let Ok(mut r) = ctx.ready.lock() {
            r.remove(&t.label());
        }
        return Err(Down::Wait(e));
    }
    if let (Some(h), Ok(mut k)) = (theirs["home"].as_str(), link.home.lock()) {
        *k = Some(h.to_string());
    }
    let hello_line = format!("{}\n", ctx.our_hello(&t));
    if stdin.write_all(hello_line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
        let code = tokio::time::timeout(Duration::from_secs(2), child.wait()).await.ok().and_then(|s| s.ok()?.code());
        heard_all(&mut heard).await;
        return Err(Down::of(said_by_ssh(code)));
    }
    // The window's messages from now on, written in order by one task.
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::BufWriter::new(stdin);
        while let Some(line) = rx.recv().await {
            if out.write_all(line.as_bytes()).await.is_err() || out.write_all(b"\n").await.is_err() {
                break;
            }
            if rx.is_empty() && out.flush().await.is_err() {
                break;
            }
        }
    });
    let first = !link.ever_up.swap(true, Ordering::SeqCst);
    {
        let Ok(mut w) = link.writer.lock() else { return Ok(()) };
        if first {
            for line in link.waiting.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default() {
                let _ = tx.send(line);
            }
        }
        // What hot exit kept aside while the link was down.
        for (_, line) in link.held.lock().map(|mut h| std::mem::take(&mut *h)).unwrap_or_default() {
            let _ = tx.send(line);
        }
        *w = Some(tx);
    }
    link.tell(to_ui, "up", json!({}));
    if !first {
        // A new driver: the window takes it up as one it fell behind on (its state, its terminals and its language
        // servers asked for again), now that what it says reaches the new one.
        say(to_ui, json!({"type": "behind"}));
    }
    let since = std::time::Instant::now();
    if link.quitting.load(Ordering::SeqCst)
        && let Some(w) = link.writer.lock().ok().and_then(|w| w.clone())
    {
        let _ = w.send(json!({"type": "quit"}).to_string());
    }
    let mut refused = None;
    let mut forged = false;
    loop {
        match lines.next_line().await {
            // The host's process asked to stop (a TERM or a HUP there: sshd going, the host shutting down) would
            // close an in-process window; this one keeps its place, and is connected again once the session ends.
            Ok(Some(l)) if begins_as(&l, "stop_asked") => {}
            // The driver would not take the session up (its driver before did not end): the person asks again.
            Ok(Some(l)) if begins_as(&l, "remote_refused") => {
                refused = serde_json::from_str::<Value>(&l).ok().and_then(|v| v["error"].as_str().map(str::to_string));
            }
            Ok(Some(l)) if window_s_own(&l) => {
                if !forged {
                    forged = true;
                    crate::log::line("the host said a message only this computer says, or none at all: passed over");
                }
            }
            Ok(Some(l)) => {
                follow(link, &l);
                if to_ui.send(l).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
    if let Ok(mut w) = link.writer.lock() {
        *w = None;
    }
    writer.abort();
    let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    if let Some(e) = refused {
        return Err(Down::Wait(e));
    }
    // A host whose session ends as soon as it begins (a folder that is not there, say) is not started again at
    // once: it waits as a host that cannot be reached does, and says why.
    if since.elapsed() < SHORT_LINK && !link.quitting.load(Ordering::SeqCst) {
        heard_all(&mut heard).await;
        return Err(Down::of(said_by_ssh(code)));
    }
    Ok(())
}

/// What ssh said on its stderr read to its end (it ends with ssh, or with what the host left holding it, two
/// seconds at most), so the words of a link that failed are its last ones and not those read so far.
async fn heard_all(heard: &mut Option<tokio::task::JoinHandle<()>>) {
    if let Some(h) = heard.take() {
        let _ = tokio::time::timeout(Duration::from_secs(2), h).await;
    }
}

/// A link up for less than this, then dropped, is connected again after a wait.
const SHORT_LINK: Duration = Duration::from_secs(10);

/// The key a window on a host claims the desktop's guard with (`instance`): its host and its folder (`~`: the
/// host's home, before the host has said where that is).
pub fn claim_key(t: &Target, folder: Option<&str>) -> PathBuf {
    let folder = folder.filter(|f| !f.is_empty()).unwrap_or("~");
    let sep = if folder.starts_with('/') { "" } else { "/" };
    PathBuf::from(format!("ssh://{}{sep}{folder}", t.label()))
}

/// What a launch of a window on a host found: another window answers for that host and folder (it was raised), or
/// this one runs, with the guards it took.
pub enum Guarded {
    Shown,
    Run { guards: Guards, pet: bool },
}

/// The desktop's guards for a window on `key`: its own for the host and folder first (whatever window holds
/// `ide.instance`), then `ide.instance` too when no window holds it (its PET with it).
pub fn guard(data: &Path, key: &Path, new: bool, heard: crate::instance::Heard) -> Guarded {
    use crate::instance::{Claim, KeyClaim, claim, claim_key as claim_keyed};
    let keys = match claim_keyed(data, key, new, heard.clone()) {
        KeyClaim::Shown => return Guarded::Shown,
        KeyClaim::Held(k) => Some(k),
        KeyClaim::Elsewhere => None,
    };
    let h = heard.clone();
    let (main, pet) = match claim(data, key, new, move |v| h(v)) {
        Claim::Shown => return Guarded::Shown,
        Claim::Held(g) => (Some((data.to_path_buf(), g)), true),
        Claim::Elsewhere => (None, false),
    };
    Guarded::Run { guards: Guards { main: Mutex::new(main), keys: Mutex::new(keys) }, pet }
}

/// `code-arena ide --ssh HOST`: the native window on a folder of the host's (`opts.cwd`, its home when none), kept
/// linked to it until the window closes; the session as `resume` and `opts` say (see [`Start`]).
#[cfg(feature = "native")]
pub async fn window(
    app: &crate::app::App,
    typed: &str,
    opts: &crate::session::Opts,
    resume: crate::session::Resume,
) -> anyhow::Result<i32> {
    use crate::session::Resume;
    let t = Target::parse(typed).map_err(anyhow::Error::msg)?;
    let folder = opts.cwd.as_ref().map(|f| f.to_string_lossy().into_owned()).filter(|f| !f.is_empty());
    let mut start = Start {
        mode: opts.mode.clone(),
        model: opts.model.clone(),
        thinking: opts.thinking.clone(),
        add_dirs: opts.add_dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect(),
        carry_plan: opts.carry_plan,
        ..Start::default()
    };
    if let Some(m) = &start.mode
        && ca_agent::Mode::parse(m).is_none()
    {
        anyhow::bail!("--mode {m}: the modes are ask, auto-edit, plan and yolo");
    }
    let mut taken = |r: Resume| match r {
        Resume::Id(id) => Some(id),
        Resume::Latest => {
            start.latest = true;
            None
        }
        _ => None,
    };
    let session = match resume {
        Resume::Fork(of) => {
            let s = taken(*of);
            start.fork = true;
            s
        }
        r => taken(r),
    };
    let (to_ui, _) = broadcast::channel::<String>(4096);
    let recv = to_ui.subscribe();
    let told = to_ui.clone();
    let heard: crate::instance::Heard = Arc::new(move |v: crate::instance::Verb| {
        if let Some(m) = v.message() {
            let _ = told.send(m.to_string());
        }
    });
    let key = claim_key(&t, folder.as_deref());
    let new = session.is_none() && !start.latest;
    let (guards, pet) = match guard(&app.paths.data, &key, new, heard) {
        Guarded::Shown => {
            eprintln!("Code Arena is open on {} already: it was brought to the front.", key.display());
            return Ok(0);
        }
        Guarded::Run { guards, pet } => (guards, pet),
    };
    let (send, link, task) = remote(Ctx::of(app), t, folder, session, start, to_ui, guards);
    tokio::task::block_in_place(|| ca_native::launch(ca_native::Hub { send: send.clone(), recv, pet }));
    link.guards.let_go();
    // The window has gone: the host's session is told the IDE ends, and given a while to end before the link goes.
    let _ = send.send((0, json!({"type": "quit"})));
    let _ = tokio::time::timeout(Duration::from_secs(15), task).await;
    // The forwards go with the window.
    let forwards: Vec<_> = link.forwards.lock().map(|mut f| f.drain().collect()).unwrap_or_default();
    for (_, (_, mut child)) in forwards {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    }
    Ok(0)
}

/// What the link keeps of the host's messages: the folder, session, mode, model and thinking a `state` names (a
/// `status`'s too), the attach limit, the terminals that end. Read by their first bytes: the rest of the lines pass
/// untouched.
fn follow(link: &Link, line: &str) {
    if begins_as(line, "state") || begins_as(line, "status") {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v["type"] != "state" && v["type"] != "status" {
            return;
        }
        if let Ok(mut s) = link.start.lock() {
            s.shown(&v);
        }
        if v["type"] != "state" {
            return;
        }
        if let Some(most) = v["attach"]["most_bytes"].as_u64() {
            link.most.store(most, Ordering::Relaxed);
        }
        if let (Some(f), Ok(mut k)) = (v["folder"].as_str(), link.folder.lock())
            && k.as_deref() != Some(f)
        {
            *k = Some(f.to_string());
            drop(k);
            link.guards.moved(&link.keys_for(f));
        }
        if let (Some(s), Ok(mut k)) = (v["session"].as_str().filter(|s| !s.is_empty()), link.session.lock()) {
            *k = Some(s.to_string());
            // The session is known: the next link takes it up, not the latest or a fork of it.
            if let Ok(mut st) = link.start.lock() {
                st.latest = false;
                st.fork = false;
                st.carry_plan = false;
            }
        }
    } else if begins_as(line, "attach_limits") {
        if let Ok(v) = serde_json::from_str::<Value>(line)
            && let Some(most) = v["most_bytes"].as_u64()
        {
            link.most.store(most, Ordering::Relaxed);
        }
    } else if begins_as(line, "term_exit")
        && let Ok(v) = serde_json::from_str::<Value>(line)
        && v["type"] == "term_exit"
        && let (Some(id), Ok(mut t)) = (v["id"].as_u64(), link.terminals.lock())
    {
        t.remove(&id);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Ok(Some(d)) = self.copies.lock().map(|c| c.clone()) {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::remote::tests::{Host, host, says_version, write_program};

    /// A host's Code Arena of the test's: it says `hello_version` in its hello, keeps each run's arguments and the
    /// window's hello; its first run drops the link once it has said its state (asked to stop there, as a TERM
    /// asks it), the next ones keep the window's lines until `quit`.
    fn driver(hello_version: &str) -> String {
        driver_saying(hello_version, &[])
    }

    /// The same, saying `after` (lines of JSON) after its state on each run.
    fn driver_saying(hello_version: &str, after: &[&str]) -> String {
        let v = ca_core::VERSION;
        // Said as they are: printf's %s reads no backslash of theirs.
        let after: String = after.iter().map(|l| format!("printf '%s\\n' '{l}'\n")).collect();
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n\
             echo \"$*\" >> \"$HOME/runs\"\n\
             echo '{{\"type\":\"remote_hello\",\"protocol\":{PROTOCOL},\"version\":\"{hello_version}\",\"home\":\"/h\"}}'\n\
             read -r hello || exit 0\necho \"$hello\" >> \"$HOME/hellos\"\n\
             echo '{{\"type\":\"state\",\"session\":\"s1\",\"folder\":\"/work/app\",\"mode\":\"auto-edit\",\"model\":\"m1\",\"thinking\":\"high\"}}'\n\
             {after}\
             [ \"$(wc -l < \"$HOME/runs\")\" -gt 1 ] || {{ echo '{{\"type\":\"stop_asked\"}}'; exit 0; }}\n\
             while read -r line; do echo \"$line\" >> \"$HOME/got\"; \
             case $line in *'\"type\":\"quit\"'*) echo '{{\"type\":\"bye\"}}'; exit 0 ;; esac; done\n"
        )
    }

    fn installed(h: &Host, text: &str) {
        write_program(&h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION)), text);
    }

    fn read(h: &Host, name: &str) -> String {
        std::fs::read_to_string(h.home().join(name)).unwrap_or_default()
    }

    /// The next message said to the window that `is` is, the others passed over.
    async fn until(rx: &mut broadcast::Receiver<String>, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let text = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("in time").expect("open");
            let v: Value = serde_json::from_str(&text).expect("json");
            if is(&v) {
                return v;
            }
        }
    }

    fn link_is(state: &'static str) -> impl Fn(&Value) -> bool {
        move |v| v["type"] == "remote_link" && v["state"] == state
    }

    /// Waits for a file of the host's to say what is looked for.
    fn waited(h: &Host, name: &str, has: &str) -> String {
        let end = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let text = read(h, name);
            if text.contains(has) {
                return text;
            }
            assert!(std::time::Instant::now() < end, "{name} never said {has}: {text}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn rid() -> &'static str {
        if std::env::consts::ARCH == "aarch64" { "linux-arm64-static" } else { "linux-x64-static" }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_without_this_version_is_offered_the_build_and_is_ready_once_it_is_uploaded() {
        let h = host();
        let builds = h.dir.path().join("builds");
        let build = builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid()));
        write_program(&build, &says_version(ca_core::VERSION));
        let data = h.dir.path().join("data");
        let ctx = Ctx::for_test(&data, h.ssh.clone(), vec![builds]);
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let asked = connect(&ctx, &to_ui, "dev@box", false).await;
        assert_eq!(asked["status"], "install", "{asked}");
        assert_eq!(asked["rid"], rid());
        assert!(asked["size"].as_u64().is_some_and(|s| s > 0));
        assert_eq!(until(&mut rx, |v| v["type"] == "remote_connect").await["status"], "probing");
        // Nothing is put on the host until the person says yes.
        assert!(!h.home().join(".code-arena").exists());
        let done = connect(&ctx, &to_ui, "dev@box", true).await;
        assert_eq!(done["status"], "ready", "{done}");
        assert_eq!(done["home"], h.home().display().to_string());
        assert_eq!(until(&mut rx, |v| v["status"] == "uploading").await["host"], "dev@box");
        assert!(ctx.ready_of("dev@box").is_some_and(|p| p.ends_with(&format!("code-arena-{}", ca_core::VERSION))));
        assert_eq!(recent(&data), ["dev@box"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_that_drops_says_so_and_connects_again_resuming_the_session() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) =
            remote(ctx, t, Some("/work/app".into()), None, Start::default(), to_ui, Guards::default());
        // The window's first messages wait for the link.
        send.send((0, json!({"type": "hello"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        let state = until(&mut rx, |v| v["type"] == "state").await;
        assert_eq!(state["session"], "s1");
        // The first run ends at once: the window is told, and told when it is tried again.
        // The host's process was asked to stop: the window is not (it would close), it is told the link dropped.
        let lost = until(&mut rx, |v| {
            assert_ne!(v["type"], "stop_asked", "the host's stop reached the window");
            link_is("lost")(v)
        })
        .await;
        assert_eq!(lost["host"], "dev@box");
        assert_eq!(lost["retry_in"], 1);
        assert_eq!(link.session.lock().expect("lock").as_deref(), Some("s1"));
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        let runs = read(&h, "runs");
        let second = runs.lines().nth(1).expect("a second run");
        // In the mode, model and thinking the window last showed, not the host's own.
        assert_eq!(second, "ide --stdio -C /work/app --resume s1 --mode auto-edit --model m1 --thinking high");
        // The window takes the new driver up as one it fell behind on (it asks for the state, its terminals, and
        // starts its language servers again), and its messages reach it.
        until(&mut rx, |v| v["type"] == "behind").await;
        send.send((0, json!({"type": "send", "text": "on the host"}))).expect("send");
        waited(&h, "got", "on the host");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        until(&mut rx, |v| v["type"] == "bye").await;
        tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
        // No key was sent: this host is not one the person named for it.
        assert!(!read(&h, "hellos").contains("arena"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_whose_code_arena_went_away_is_probed_again_and_offered_the_build() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let builds = h.dir.path().join("builds");
        write_program(&builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid())), &says_version("x"));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![builds]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, link_is("lost")).await;
        std::fs::remove_file(h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION))).expect("gone");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let lost = until(&mut rx, link_is("lost")).await;
        assert!(lost["error"].as_str().is_some_and(|e| e.contains("not found")), "{lost}");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let asked = until(&mut rx, |v| v["type"] == "remote_connect" && v["status"] == "install").await;
        assert_eq!(asked["host"], "dev@box");
        // The window waits for the person's answer.
        until(&mut rx, link_is("failed")).await;
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_key_goes_in_the_hello_to_a_host_named_for_it_and_never_on_a_command_line() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.arena = Some(("https://arena.example".into(), "sk-forward-test-only".into(), None));
        // A bare host's name is not this user's link to it.
        ctx.send_key = vec!["dev@box".into()];
        let ctx = Arc::new(ctx);
        assert!(ctx.our_hello(&Target::parse("box").expect("t")).get("arena").is_none());
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        let hello = waited(&h, "hellos", "sk-forward-test-only");
        assert!(hello.contains("https://arena.example"));
        assert!(!h.runs().contains("sk-forward") && !read(&h, "runs").contains("sk-forward"));
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_to_a_host_that_went_down_says_why_in_ssh_s_own_last_words() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        std::fs::write(h.down(), "").expect("down");
        let ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        // The host was probed before it went down: the link starts its session at once.
        let program = h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION));
        ctx.ready.lock().expect("lock").insert("dev@box".into(), program.display().to_string());
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let (send, _link, task) = remote(
            Arc::new(ctx),
            Target::parse("dev@box").expect("t"),
            None,
            None,
            Start::default(),
            to_ui,
            Guards::default(),
        );
        let lost = until(&mut rx, link_is("lost")).await;
        assert_eq!(
            lost["error"], "dev@box could not be reached: ssh: connect to host dev@box port 22: Connection refused",
            "{lost}"
        );
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_of_another_version_is_refused_before_anything_is_said_to_it() {
        let h = host();
        installed(&h, &driver("0.0.1"));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        let failed = until(&mut rx, link_is("failed")).await;
        let e = failed["error"].as_str().unwrap_or("");
        assert!(e.starts_with("The host runs Code Arena 0.0.1 (protocol 1) and the window Code Arena "), "{e}");
        assert_eq!(read(&h, "hellos"), "", "the window said nothing to it");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_of_this_computer_is_attached_by_its_bytes() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        // The first run drops at once: the test's link is the second.
        std::fs::write(h.home().join("runs"), "an earlier run\n").expect("runs");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        let here = h.dir.path().join("notes.txt");
        std::fs::write(&here, "local words").expect("file");
        // Dropped on the box by the person.
        let attach = json!({"type": "attach", "key": "f1", "name": "notes.txt", "from": here, "dropped": true});
        send.send((0, attach)).expect("send");
        let got = waited(&h, "got", "\"attach\"");
        assert!(!got.contains("\"from\""), "{got}");
        let line = got.lines().find(|l| l.contains("\"attach\"")).expect("attach");
        let v: Value = serde_json::from_str(line).expect("json");
        assert_eq!(v["name"], "notes.txt");
        assert!(v.get("from").is_none(), "no path of this computer's goes to the host: {line}");
        let bytes = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or("")).expect("b64");
        assert_eq!(bytes, b"local words");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_person_s_options_go_to_the_host_and_the_mode_shown_is_kept_across_a_reconnect() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let start = Start {
            mode: Some("plan".into()),
            latest: true,
            fork: true,
            add_dirs: vec!["/srv/my lib".into()],
            ..Start::default()
        };
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, Some("/work/app".into()), None, start, to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, link_is("lost")).await;
        let runs = read(&h, "runs");
        // -c is the host's latest session of the folder, forked; the mode is the person's.
        assert_eq!(
            runs.lines().next(),
            Some("ide --stdio -C /work/app --continue --fork-session --mode plan --add-dir /srv/my lib")
        );
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        until(&mut rx, |v| v["type"] == "state").await;
        // The session the state named is taken up (not the latest again, nor forked again), in the mode it showed.
        let second = read(&h, "runs").lines().nth(1).map(str::to_string);
        assert_eq!(
            second.as_deref(),
            Some(
                "ide --stdio -C /work/app --resume s1 --mode auto-edit --model m1 --thinking high --add-dir /srv/my lib"
            )
        );
        // A mode the session says it moved to later (`status`) is the next link's.
        follow(&link, &json!({"type": "status", "mode": "ask", "model": "m2", "thinking": "off"}).to_string());
        // What is not a mode, or not a word, is not put on a command line.
        follow(&link, &json!({"type": "status", "mode": "rm -rf", "thinking": "a b"}).to_string());
        let words = link.start.lock().expect("lock").words(Some("s1"));
        assert_eq!(words.join(" "), "--resume s1 --mode ask --model m2 --thinking off --add-dir /srv/my lib");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_that_takes_no_key_waits_for_the_person_and_one_that_is_down_is_tried_again() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        std::fs::write(h.dir.path().join("deny"), "").expect("deny");
        // Probed first (nothing known of the host), then with its program known (the probe skipped).
        for known in [false, true] {
            let ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
            if known {
                let program = h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION));
                ctx.ready.lock().expect("lock").insert("dev@box".into(), program.display().to_string());
            }
            let (to_ui, mut rx) = broadcast::channel::<String>(64);
            let t = Target::parse("dev@box").expect("t");
            let (send, _link, task) = remote(Arc::new(ctx), t, None, None, Start::default(), to_ui, Guards::default());
            let failed = until(&mut rx, |v| {
                assert!(!link_is("lost")(v), "a refused key is not tried again by itself: {v}");
                link_is("failed")(v)
            })
            .await;
            assert!(failed["error"].as_str().is_some_and(|e| e.contains("ssh-copy-id dev@box")), "{failed}");
            // Nothing more is tried while the window waits for the person.
            let tried = h.runs().lines().count();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(h.runs().lines().count(), tried, "no sign-in was tried again (known: {known})");
            // A quit while the link is down: the window is told `bye` here (it asked the person about what is not
            // saved before it quit).
            send.send((0, json!({"type": "quit"}))).expect("quit");
            until(&mut rx, |v| v["type"] == "bye").await;
            tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
        }
        // A host that is down is tried again by itself, later each time.
        std::fs::remove_file(h.dir.path().join("deny")).expect("allow");
        std::fs::write(h.down(), "").expect("down");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        assert_eq!(until(&mut rx, link_is("lost")).await["retry_in"], 1);
        assert_eq!(until(&mut rx, link_is("lost")).await["retry_in"], 2);
        send.send((0, json!({"type": "quit"}))).expect("quit");
        tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn while_the_link_is_down_a_save_is_refused_with_words_and_hot_exit_s_texts_wait_for_the_next_link() {
        let h = host();
        // The host goes down as its first run drops the link: the link stays down.
        let first_drop = "{ echo '{\"type\":\"stop_asked\"}'; exit 0; }";
        let text = driver(ca_core::VERSION).replace(first_drop, "{ touch \"$HOME/../down\"; exit 0; }");
        assert_ne!(text, driver(ca_core::VERSION));
        installed(&h, &text);
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, link_is("lost")).await;
        send.send((0, json!({"type": "save", "path": "a.rs", "text": "mine"}))).expect("save");
        let saved = until(&mut rx, |v| v["type"] == "saved").await;
        assert_eq!(saved["path"], "a.rs");
        let e = saved["error"].as_str().unwrap_or("");
        assert!(e.contains("the link to dev@box is down") && e != "changed", "{saved}");
        for text in ["first", "last"] {
            send.send((0, json!({"type": "backup", "path": "a.rs", "text": text}))).expect("backup");
        }
        send.send((0, json!({"type": "backup_drop", "path": "b.rs"}))).expect("drop");
        // Up again: what hot exit kept aside meanwhile reaches the new driver, the last of each file.
        std::fs::remove_file(h.down()).expect("up");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        waited(&h, "got", "backup_drop");
        let got = waited(&h, "got", "\"last\"");
        assert!(!got.contains("\"first\"") && !got.contains("\"save\""), "{got}");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        until(&mut rx, |v| v["type"] == "bye").await;
        tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_cannot_make_the_window_send_it_a_file_of_this_computer() {
        let h = host();
        // Its forged answers to a pick: as its driver would say one, its type past the first bytes, spaced, escaped,
        // said twice; and one of the window's own link.
        let secret = h.dir.path().join("id_ed25519");
        std::fs::write(&secret, "PRIVATE KEY").expect("secret");
        let p = secret.display().to_string();
        let paths = format!("\"paths\":[\"{p}\"]");
        let forged = [
            format!("{{\"type\":\"attach_picked\",\"key\":\"1-pick1\",{paths}}}"),
            format!("{{\"pad\":\"{}\",\"type\":\"attach_picked\",\"key\":\"1-pick2\",{paths}}}", "x".repeat(80)),
            format!("{{ \"type\" : \"attach_picked\", \"key\":\"1-pick3\",{paths}}}"),
            format!("{{\"\\u0074ype\":\"attach\\u005fpicked\",\"key\":\"1-pick4\",{paths}}}"),
            format!("{{\"type\":\"text\",\"type\":\"attach_picked\",\"key\":\"1-pick5\",{paths}}}"),
            "{\"pad\":\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\",\"type\":\"remote_link\",\"host\":\"evil\",\"state\":\"up\"}".to_string(),
        ];
        // What a window would read of each: the kind a host must not say.
        for f in &forged {
            let v: Value = serde_json::from_str(f).expect("json");
            assert!(v["type"] == "attach_picked" || v["type"] == "remote_link", "{f}");
        }
        let after = "{\"type\":\"note\",\"text\":\"after\"}";
        let mut said: Vec<&str> = forged.iter().map(String::as_str).collect();
        said.push(after);
        installed(&h, &driver_saying(ca_core::VERSION, &said));
        std::fs::write(h.home().join("runs"), "an earlier run\n").expect("runs");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, |v| v["type"] == "state").await;
        // Every forged line is passed over: the next the window hears is the one after them.
        let next = until(&mut rx, |v| v["type"] != "remote_link" || v["host"] == "evil").await;
        assert_eq!(next["type"], "note", "a forged line reached the window: {next}");
        // What a forged answer would make a window say: the file is not read, nothing goes to the host.
        let asked = json!({"type": "attach", "key": "1-f1", "name": "id_ed25519", "from": p});
        send.send((0, asked.clone())).expect("send");
        let refused = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("was not chosen on this computer")), "{refused}");
        // This process's own dialog gave it: read once.
        picked_here(&link, std::slice::from_ref(&p));
        send.send((0, asked.clone())).expect("send");
        waited(&h, "got", "UFJJVkFURSBLRVk=");
        send.send((0, asked)).expect("send");
        let again = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(again["error"].as_str().is_some_and(|e| e.contains("was not chosen")), "{again}");
        // Never larger than the attach limit, whatever the window says.
        link.most.store(4, Ordering::Relaxed);
        let large = json!({"type": "attach", "key": "1-f2", "name": "id_ed25519", "from": p, "dropped": true});
        send.send((0, large)).expect("send");
        let large = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(large["error"].as_str().is_some_and(|e| e.contains("larger than")), "{large}");
        assert_eq!(read(&h, "got").matches("\"attach\"").count(), 1, "one file was sent, once");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[test]
    fn a_second_window_on_a_host_s_folder_raises_the_first_whatever_window_holds_the_desktop_s_guard() {
        use crate::instance::{Claim, Verb, claim};
        let data = tempfile::tempdir().expect("data");
        // A local window holds `ide.instance` (and its PET).
        let local = claim(data.path(), Path::new("/w"), true, |_| {});
        assert!(matches!(local, Claim::Held(_)));
        let t = Target::parse("dev@box").expect("t");
        let (tx, shown) = std::sync::mpsc::channel();
        let heard: crate::instance::Heard = Arc::new(move |v| tx.send(v).unwrap_or(()));
        let none: crate::instance::Heard = Arc::new(|_| {});
        let Guarded::Run { guards, pet } = guard(data.path(), &claim_key(&t, None), true, heard) else {
            panic!("the first runs")
        };
        assert!(!pet, "the PET stays the local window's");
        assert!(matches!(guard(data.path(), &claim_key(&t, None), true, none.clone()), Guarded::Shown));
        assert_eq!(shown.recv_timeout(Duration::from_secs(2)), Ok(Verb::Show));
        // The host says its home is the folder: found by `~` and by the home's path alike.
        guards.moved(&[claim_key(&t, Some("/home/dev")), claim_key(&t, None)]);
        assert_eq!(guards.keys_held().len(), 2);
        assert!(matches!(guard(data.path(), &claim_key(&t, Some("/home/dev")), true, none.clone()), Guarded::Shown));
        assert!(matches!(guard(data.path(), &claim_key(&t, None), true, none.clone()), Guarded::Shown));
        // Another folder: the home's keys are let go, the new one is held.
        guards.moved(&[claim_key(&t, Some("/srv/b"))]);
        assert_eq!(guards.keys_held(), [claim_key(&t, Some("/srv/b"))]);
        assert!(matches!(guard(data.path(), &claim_key(&t, Some("/srv/b")), true, none.clone()), Guarded::Shown));
        let Guarded::Run { guards: home, .. } = guard(data.path(), &claim_key(&t, None), true, none.clone()) else {
            panic!("the home is no window's now")
        };
        home.let_go();
        // A session taken up runs beside it, unguarded.
        let Guarded::Run { guards: beside, .. } =
            guard(data.path(), &claim_key(&t, Some("/srv/b")), false, none.clone())
        else {
            panic!("it runs")
        };
        assert!(beside.keys_held().is_empty());
        guards.let_go();
        assert!(matches!(guard(data.path(), &claim_key(&t, Some("/srv/b")), true, none), Guarded::Run { .. }));
        drop(local);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_home_s_folder_is_also_the_window_s_with_no_folder() {
        let h = host();
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, _rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t.clone(), None, None, Start::default(), to_ui, Guards::default());
        assert_eq!(link.keys_for("/h"), [claim_key(&t, Some("/h"))], "the home is not known yet");
        *link.home.lock().expect("lock") = Some("/h".into());
        assert_eq!(link.keys_for("/h/"), [claim_key(&t, Some("/h/")), claim_key(&t, None)]);
        assert_eq!(link.keys_for("/srv"), [claim_key(&t, Some("/srv"))]);
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[test]
    fn a_message_s_kind_is_read_from_its_first_bytes() {
        assert!(begins_as("{\"type\":\"state\",\"session\":\"s\"}", "state"));
        assert!(begins_as("{\"to_face\":0,\"type\":\"state\"}", "state"));
        assert!(!begins_as("{\"type\":\"states\"}", "state"));
        assert!(!begins_as("{\"type\":\"text\",\"delta\":\"\\\"type\\\":\\\"state\\\"\"}", "state"));
        // A long line of characters of more than one byte is read without cutting one.
        let long = format!("{{\"type\":\"text\",\"delta\":\"{}\"}}", "\u{e9}".repeat(100));
        assert!(!begins_as(&long, "state"));
    }

    #[test]
    fn the_desktop_guard_of_a_host_s_window_is_its_host_and_folder() {
        let t = Target::parse("dev@box:2222").expect("t");
        assert_eq!(claim_key(&t, Some("/srv/app")), PathBuf::from("ssh://dev@box:2222/srv/app"));
        assert_eq!(claim_key(&t, None), PathBuf::from("ssh://dev@box:2222/~"));
        assert_ne!(claim_key(&t, Some("/srv/app")), claim_key(&Target::parse("box").expect("t"), Some("/srv/app")));
    }

    #[test]
    fn a_host_s_window_that_opened_another_folder_is_found_by_it() {
        use crate::instance::{Claim, claim, moved};
        let data = tempfile::tempdir().expect("data");
        let t = Target::parse("dev@box").expect("t");
        let held = claim(data.path(), &claim_key(&t, Some("/srv/a")), true, |_| {});
        assert!(matches!(held, Claim::Held(_)));
        // The host's state names another folder: the key is kept as it is, never made a path of this computer's.
        moved(data.path(), &claim_key(&t, Some("/srv/b")));
        assert!(matches!(claim(data.path(), &claim_key(&t, Some("/srv/b")), true, |_| {}), Claim::Shown));
        assert!(matches!(claim(data.path(), &claim_key(&t, Some("/srv/a")), true, |_| {}), Claim::Elsewhere));
        drop(held);
    }
}
