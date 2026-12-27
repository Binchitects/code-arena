//! The native window's process between its window and its driver: what is this computer's to do is done here,
//! whether the driver is in-process (a local window) or on an SSH host (`code-arena ide --ssh HOST`).
//!
//! In every window (`remote_*`, answered here, never by a driver):
//! - `remote_hosts` → `remote_hosts{hosts: [name], recent: [label], folders: [{host, folder}]}`: `~/.ssh/config`'s
//!   hosts, those connected to before, and the folders opened there.
//! - `remote_open{host, folder?, session?}`: a new window on that folder of the host, with that session, or on none
//!   yet, which it asks for itself (`remote_open{host, folder, error?}`).
//! - `remote_answer{n, answer, keep}` or `{n, cancel}`: what the person said to ssh's question `n` (see below).
//! - `remote_log`: this window's log is opened with this computer's program for it.
//!
//! A host is connected to by one ssh (`remote::line`), signed in once, over which all of it goes:
//! - ssh's questions are the window's to ask: `remote_ask{host, n, kind, title, text, again, keep}`, gone with
//!   `remote_ask_done{n}` (`remote::ask`: whose words they are, and whom an answer is given to).
//! - `remote_connect{host, status}` says each step: `probing`, `signing_in`, then `install{os, arch, rid, size?, from}`
//!   (the host has no Code Arena of this version, and a build of it can be sent: the window asks the person;
//!   `from`: `here`, `github`, or the mirror's name), `downloading{done, size?}`, `uploading{done, size}`, and
//!   `ready{home}`, or `error{error, why, …}`. `remote_install{host}` is the person's yes, `remote_cancel{host}` ends it.
//! - `remote_folders{host, path, key}` → `remote_folders{host, …}` as `folders` answers: the host's folders, read by
//!   a `code-arena ide --stdio --folders` on that line, or by the session once one runs. `remote_folder_new{host, path,
//!   key}` makes one and lists it.
//! - A window opened with no folder waits for `remote_start{host, folder}`, and its session begins there, on the line
//!   it has. Another window that has the folder already is brought to the front, and this one closes.
//!
//! In a window on a host, also:
//! - `remote_link{host, state, folder?, error?, why?, retry_in?}` is said to it: `connecting`, `up`, `lost` (it is
//!   connected again by itself, `retry_in` seconds later: a host that cannot be reached, a link that dropped) or
//!   `failed` (it waits for the person, `remote_reconnect`: a key or a host key refused, a question nobody was asked for,
//!   no Code Arena there, one of another version, ssh missing here, or a program there that ended the same way three
//!   times; trying again by itself would only sign in again). A link made by itself asks the person nothing: what they
//!   let the window keep is given once, and any other question ends it (`why: "asks"`). A Code Arena there of
//!   this version that speaks another protocol (another build of it) is passed over by the next look, which offers
//!   this computer's build (`install`) to take its place, until another is put at its path (by hand: the probe's
//!   mark of it, its `cksum`, is another), which is taken as it is. The link after one that dropped
//!   resumes its session (`--resume`, the session the last `state` named, in the mode, model and thinking the window
//!   last showed), and the window is told `behind` (it asks for the state, its terminals, and starts its
//!   language servers again; it tells the driver what to watch, and has its open files and folders looked at again).
//! - A host whose driver says `holds` lets the session go on without its link (`remote_hold`), and the next link takes
//!   it up as it is. At the drop nothing is said of its terminals and of the `send`s not known to be read: the next
//!   link's `remote_session` decides ([`settled`]), and `remote_link` says meanwhile for how long the work goes on
//!   there (`keeps_min`). A Stop pressed while the link is down goes with the next one, or is brought to the host once
//!   the window has gone (`stops`; `remote_stop` is Exit's, the session's end with it). With any other host the session
//!   ended with its link: its terminals are said ended (`term_exit`), and what follows of the `send`s holds at the drop.
//! - While the link is down, a `save` is answered `saved{error}`, and a `send` `refused{of: "send", key}` (its words go
//!   back into the box); the Explorer's (`create`, `rename`, `delete`, `copy`, `restore_deleted`) and Source Control's
//!   acts are answered in their own replies' shape with an `error` (`git_committed` for a commit, `git_failed` for
//!   another `git_*` that is not one of its reads, `git_done{ok: false, auto: true}` for one it asked by itself, an
//!   automatic fetch); hot exit's wait for the next link, and the rest is answered as the driver answers what it does
//!   not take, `refused{of, reason, down: true}` with the request's key (a part waiting on one lets go, and the window
//!   says the reason of one the person asked for; the banner says the link is down, and the next link's `behind` asks
//!   again for what the window shows, a search still unanswered too). A `save` written to a link that drops before the
//!   host answered it is answered `saved{error}` at the drop, unless it was written before the host said `behind`
//!   (which lets go of those: their answers may be among what it did not say).
//! - A link may drop unheard: what is written to it then is lost until that is noticed, 15 s at most, 60 s while a turn
//!   runs that ends with the link (the host's driver says `alive` every 5 s, and a link the host says nothing on for
//!   that long is taken as dropped, whether ssh noticed or not: it does not when it shares a connection the person's own ssh made, `ControlMaster`). So a
//!   `send` is kept until the host says it took it (its `user`, `queued`, `took` or `refused` with that key, or one
//!   of a later `send`'s), one it queued behind a running turn until the turn reads it (`took_in`, or the `user` of
//!   a turn of its own) or the person takes it back (`queue`), and a link that drops before is answered `refused`
//!   for it (the next driver has no queue; one read just as the link dropped unheard is given back all the same,
//!   rather than lost); and the last `backup` or `backup_drop` of each file is said again on each new link (saying
//!   it again changes nothing). A window that leaves without its host answering a `quit` written to it (no `bye`:
//!   the link dropped unheard, or was down) keeps hot exit's lines here, by host and folder, for the next link on
//!   that folder.
//! - Its session's key is kept on this computer too (`left`), for a window that is no more: a window on the same host
//!   is told of those that may go on still, `remote_left{host, items: [{folder, session}]}`, and one opened with such a
//!   session (`--resume`) takes it up as it is.
//! - `remote_forward{url}` or `{port}`: a port of the host's localhost opened here, over the line (`remote_way`): a link's
//!   opens in the browser too (`remote_forward{url, port, local, error?}`).
//! - What would act on the host's desktop, or read a path of this computer there, is done here: `attach{from}` is
//!   sent with the file's bytes, `attach_pick` is this computer's dialog, `media_open` opens a copy fetched here
//!   (a folder cannot be), `diagram_open` and the updates say why not, and so does `import` (a file of this
//!   computer's dropped on the Explorer: the host would look for its path among its own files).
//!
//! The host is not trusted with this computer's files: a file is read for `attach{from}` only when this process's
//! own dialog gave its path (once) or the window says it was dropped or pasted there (`dropped`), never larger
//! than the attach limit (the host's word for it, and this computer's ceiling); and a line of the host's that only
//! this process says is passed over (`from_host` has which, and why every other kind may pass): the host is updated
//! from this computer, say, so what it says of updates is not this window's.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, broadcast, mpsc};

use crate::remote::ask::{Asker, Asks};
use crate::remote::build::{self, Source};
use crate::remote::{Failed, Ssh, Target, Why};
use crate::remote_face::{PROTOCOL, begins_as, check, hello, is_hello};

mod connect;
mod from_host;
mod here;
mod left;
mod look;
#[cfg(all(test, target_os = "linux"))]
mod rig;
mod stops;

use connect::{Talk, Word, hosts};
use from_host::window_s_own;
use here::here;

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
    /// This computer's Arena, for the hosts.
    pub own: crate::remote_way::Own,
    /// This computer's look, for a window on a host.
    look: look::Look,
    /// Where a host's build is looked for (`build::build_dirs`).
    pub builds: Vec<PathBuf>,
    /// Which releases one may be fetched from: made when it is looked for, as few windows ever need it.
    source: Box<dyn Fn() -> Source + Send + Sync>,
    /// ssh's questions that are open in this window.
    asks: Arc<Asks>,
    /// The connects under way, by host: what the person says to each.
    talks: Mutex<HashMap<String, mpsc::UnboundedSender<Word>>>,
    /// A link whose host says nothing for this long is taken as dropped (its driver says it is there every
    /// [`crate::remote_face::ALIVE_EVERY`]).
    silent_most: Duration,
    /// A link up for less than this, then dropped, is connected again after a wait ([`SHORT_LINK`]).
    short_link: Duration,
    /// The hosts probed: the Code Arena each has of this version.
    ready: Mutex<HashMap<String, String>>,
    /// The mark of each host's Code Arena as it was probed ([`crate::remote::Probe::mark`]).
    marks: Mutex<HashMap<String, String>>,
    /// The hosts whose Code Arena of this version said another protocol at its hello (see [`Stale`]).
    stale: Mutex<HashMap<String, Stale>>,
    /// The hosts this window's process put its build on.
    uploaded: Mutex<HashSet<String>>,
}

/// A host's Code Arena that says this version and speaks another protocol (a build of it made before or after this
/// one's): the next probe passes over it, so this computer's build is offered to put there (it takes its place).
/// One put there by this process and refused all the same is not offered again: this computer's build is not
/// this window's either. Another build put at that path (by hand: its mark is another) is taken as it is.
struct Stale {
    path: String,
    mark: Option<String>,
    protocol: u64,
    after_upload: bool,
}

impl Ctx {
    pub fn of(app: &crate::app::App) -> Arc<Ctx> {
        let exe = crate::own::path().unwrap_or_else(|| PathBuf::from("code-arena"));
        stops::bring_left(&exe, &app.paths.data);
        let (of, program) = (app.clone(), exe.clone());
        Arc::new(Ctx {
            data: app.paths.data.clone(),
            // ssh reads the system's own home, whatever CODE_ARENA_HOME says.
            home: dirs::home_dir(),
            ssh: Ssh::system(app.settings.env()),
            program: exe,
            own: crate::remote_way::Own::of(app),
            look: look::Look::of(app),
            builds: build::build_dirs(&app.paths.data, app.settings.env()),
            source: Box::new(move || Source::of(&of, &program)),
            asks: Arc::default(),
            talks: Mutex::default(),
            silent_most: SILENT_MOST,
            short_link: SHORT_LINK,
            ready: Mutex::default(),
            marks: Mutex::default(),
            stale: Mutex::default(),
            uploaded: Mutex::default(),
        })
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn for_test(data: &Path, ssh: Ssh, builds: Vec<PathBuf>) -> Ctx {
        Ctx {
            data: data.to_path_buf(),
            home: Some(data.to_path_buf()),
            ssh,
            program: PathBuf::from("/bin/true"),
            own: Default::default(),
            look: Default::default(),
            builds,
            source: Box::new(Source::default),
            asks: Arc::default(),
            talks: Mutex::default(),
            // The test's hosts say nothing of their own: a test that wants one taken as dropped says when.
            silent_most: Duration::from_secs(600),
            short_link: SHORT_LINK,
            ready: Mutex::default(),
            marks: Mutex::default(),
            stale: Mutex::default(),
            uploaded: Mutex::default(),
        }
    }

    fn ready_of(&self, label: &str) -> Option<String> {
        self.ready.lock().ok()?.get(label).cloned()
    }

    /// The host's hello was refused (`e`): its program is probed again next time, and passed over then when it
    /// says this version in another protocol. What the person is told.
    fn refused(&self, host: &str, program: &str, theirs: &Value, e: String) -> String {
        lock(&self.ready).remove(host);
        let protocol = theirs["protocol"].as_u64().unwrap_or(0);
        if theirs["version"].as_str() != Some(ca_core::VERSION) || protocol == PROTOCOL {
            return e;
        }
        let after_upload = lock(&self.uploaded).contains(host);
        let mark = lock(&self.marks).get(host).cloned();
        lock(&self.stale).insert(host.to_string(), Stale { path: program.to_string(), mark, protocol, after_upload });
        if after_upload { e } else { format!("{e} Connect again to put this computer's build there.") }
    }

    /// The hello this window says, `more` in it: what it says of this computer's Arena (`remote_way::Here::hello`). It
    /// can take up a session that went on without it (`holds`, see `remote_hold`), and shows `attach` for the one it
    /// left. `by_itself`: nobody asked for this link, so it is not to take the session from another window.
    fn our_hello(&self, mut more: Value, attach: Option<Value>, by_itself: bool) -> Value {
        more["holds"] = json!(true);
        if let Some(a) = attach {
            more["attach"] = a;
        }
        if by_itself {
            more["by_itself"] = json!(true);
        }
        hello(PROTOCOL, ca_core::VERSION, more)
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
        while let Some((face, mut m)) = rx.recv().await {
            if ctx.asks.answered(&mut m) || hosts(&ctx, &to_ui, &m, None) {
                continue;
            }
            if to_driver.send((face, m)).is_err() {
                break;
            }
        }
    });
    tx
}

/// The other side's hello, lines before it passed over, a minute at most.
async fn their_hello(lines: &mut tokio::io::Lines<impl tokio::io::AsyncBufRead + Unpin>) -> Result<Value, String> {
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
    /// No folder was named: the person chooses one before the session is started.
    pub choose: bool,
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
    /// Where the window's messages go (see [`Wire`]).
    wire: Mutex<Wire>,
    /// Hot exit's `backup` and `backup_drop`, the last of each file: said again on each new link.
    hot: Mutex<HashMap<String, String>>,
    /// The keys of the `send`s written to this link that the host has not said it took, in order.
    unacked: Mutex<Vec<String>>,
    /// The paths of the `save`s written to this link that the host has not answered (`saved`), in order.
    saving: Mutex<Vec<String>>,
    /// The `send`s the host queued behind a running turn and has not read yet: their keys and numbers, in order.
    queued: Mutex<Vec<(String, u64)>>,
    /// `quit` was written to the link, and the host's `bye` heard on it.
    quit_written: AtomicBool,
    bye_heard: AtomicBool,
    /// A turn runs on the host (its `turn_start`, `turn_end` and `state` say).
    running: AtomicBool,
    quitting: AtomicBool,
    /// What this window knows of the session it may take up again (see [`Left`]).
    left: Mutex<Left>,
    /// The same, kept for a window after this one.
    kept: Mutex<left::Mine>,
    /// The window closed while the link was down, and the session goes on: no link is made to end it.
    lets_go: AtomicBool,
    /// The link made now is one nobody asked for: the one before dropped.
    by_itself: AtomicBool,
    /// This computer's data folder: hot exit's lines kept for a host that did not answer (`remote-kept/`).
    data: PathBuf,
    /// This program, for a Stop brought to the host after the window has gone.
    exe: PathBuf,
    /// The person said yes to this computer's build being put on the host, while no connect was there to hear it.
    install: AtomicBool,
    /// The folder last kept as one opened on the host (`remote::known`).
    noted: Mutex<Option<String>>,
    /// Connect again now (the person asked, the host was installed, or the window quit). Said only to a link that
    /// waits: one asked meanwhile is not kept for the next wait.
    wake: Notify,
    /// The terminals open on the host, to be said ended when the link drops.
    terminals: Mutex<HashSet<u64>>,
    /// The folder of this computer where fetched copies are kept, made the first time (the person's alone), taken
    /// away when the window goes.
    copies: Mutex<Copies>,
    /// The paths this process's own dialog gave (`attach_pick`): each read once for `attach{from}`.
    picked: Mutex<HashSet<String>>,
    /// The most a file attached may hold, as the host last said it (`state.attach`, `attach_limits`).
    most: std::sync::atomic::AtomicU64,
    /// The desktop's guards this window holds, told when the host's folder changes.
    guards: Guards,
    /// This computer's end of what the line carries beside the session.
    pub way: crate::remote_way::Here,
}

/// What the window's messages go to: the link's writer while it is up; before the first link, a queue. Decided under
/// one lock, so no message is queued after the queue was taken, nor passed over while the link comes up.
#[derive(Default)]
struct Wire {
    writer: Option<mpsc::UnboundedSender<String>>,
    ever_up: bool,
    /// The window's messages before the first link (its `hello` among them).
    waiting: Vec<String>,
}

/// The folder of fetched copies, once made; none is made once the window has gone.
#[derive(Default)]
struct Copies {
    dir: Option<PathBuf>,
    gone: bool,
}

/// The desktop's guards of a window on a host (`instance`): `ide.instance` (with the PET) when it holds it, and its
/// own for each host and folder it answers for. Let go when the window goes.
#[derive(Default)]
pub struct Guards {
    /// The data folder whose `ide.instance` this window holds, and its guard.
    main: Mutex<Option<Box<(PathBuf, crate::instance::Guard)>>>,
    keys: Mutex<Option<crate::instance::Keys>>,
    /// The window has no folder yet: the data folder and what a later launch says, for its guard once it has one.
    later: Mutex<Option<Box<(PathBuf, crate::instance::Heard)>>>,
}

impl Guards {
    /// The folder of a window that had none is chosen (`key`, with its host): false when another window answers for it,
    /// which was brought to the front.
    fn chosen(&self, key: &Path) -> bool {
        use crate::instance::{KeyClaim, claim_key};
        let Some(later) = lock(&self.later).take() else { return true };
        let (data, heard) = *later;
        match claim_key(&data, key, true, heard.clone()) {
            KeyClaim::Shown => {
                // (Asked again, should the person choose another.)
                *lock(&self.later) = Some(Box::new((data, heard)));
                return false;
            }
            KeyClaim::Held(k) => *lock(&self.keys) = Some(k),
            KeyClaim::Elsewhere => {}
        }
        self.moved(&[key.to_path_buf()]);
        true
    }

    /// The host's folder is `keys[0]` now (and the others too, `~` while it is the host's home).
    fn moved(&self, keys: &[PathBuf]) {
        if let (Ok(m), Some(first)) = (self.main.lock(), keys.first())
            && let Some((data, _)) = m.as_deref()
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
        lock(&self.later).take();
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
        // Work goes on there meanwhile, for so many minutes from the drop.
        if state != "up"
            && let Some(minutes) = lock(&self.left).goes_on()
        {
            v["keeps_min"] = json!(minutes);
        }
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
        let mut c = lock(&self.copies);
        if c.gone {
            return Err("The window has closed.".into());
        }
        if let Some(d) = c.dir.as_ref() {
            return Ok(d.clone());
        }
        let d = crate::remote::private_folder("code-arena-remote-").map_err(|e| e.to_string())?;
        c.dir = Some(d.clone());
        Ok(d)
    }

    /// The copies fetched taken away, and none made from now on (a fetch on its way finds no folder to write in).
    fn copies_gone(&self) {
        let mut c = lock(&self.copies);
        c.gone = true;
        if let Some(d) = c.dir.take() {
            let _ = std::fs::remove_dir_all(d);
        }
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
    // The session may go on since a window before this one: it is shown the key that one was given, which is this
    // window's alone from here on.
    let (kept, before) = resume
        .as_ref()
        .filter(|_| !start.fork)
        .and_then(|s| left::Mine::take(&ctx.data, &target.label(), s))
        .map_or_else(Default::default, |(mine, key)| (mine, Some(key)));
    let way = crate::remote_way::Here::new(ctx.own.clone(), target.clone(), ctx.data.clone(), to_ui.clone());
    let link = Arc::new(Link {
        target,
        program: Mutex::new(None),
        folder: Mutex::new(folder),
        session: Mutex::new(resume),
        start: Mutex::new(start),
        home: Mutex::new(None),
        wire: Mutex::default(),
        hot: Mutex::default(),
        unacked: Mutex::default(),
        saving: Mutex::default(),
        queued: Mutex::default(),
        quit_written: AtomicBool::new(false),
        bye_heard: AtomicBool::new(false),
        running: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
        left: Mutex::new(Left { key: before, ..Left::default() }),
        kept: Mutex::new(kept),
        lets_go: AtomicBool::new(false),
        by_itself: AtomicBool::new(false),
        data: ctx.data.clone(),
        exe: ctx.program.clone(),
        install: AtomicBool::new(false),
        noted: Mutex::default(),
        wake: Notify::new(),
        terminals: Mutex::default(),
        copies: Mutex::default(),
        picked: Mutex::default(),
        most: std::sync::atomic::AtomicU64::new(0),
        guards,
        way,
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
    while let Some((_, mut m)) = rx.recv().await {
        // First of all: what was typed for ssh goes to no other place, whatever became of its question.
        if ctx.asks.answered(&mut m) {
            continue;
        }
        if hosts(&ctx, &to_ui, &m, Some(&link)) || here(&link, &m, &again, &to_ui) || ctx.look.asked(&m, &to_ui) {
            continue;
        }
        let kind = m["type"].as_str().unwrap_or("");
        // What is between the window and this process is never the host's to hear.
        if kind.starts_with("remote_") {
            continue;
        }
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
        let mut line = m.to_string();
        if kind == "quit" {
            link.quitting.store(true, Ordering::SeqCst);
            link.wake.notify_waiters();
            // One that has no session yet has nothing to end there.
            ctx.tell(&link.target.label(), Word::Cancel);
        }
        // Hot exit's go to every link from `hot`, the last of each file.
        let hot = matches!(kind, "backup" | "backup_drop");
        if hot && let Some(path) = m["path"].as_str() {
            lock(&link.hot).insert(path.to_string(), line.clone());
        }
        // A command the session runs itself (`/clear`) says no `user` back: it is not kept.
        let key = m["key"]
            .as_str()
            .filter(|_| kind == "send" && !m["text"].as_str().is_some_and(|t| t.trim_start().starts_with('/')))
            .map(str::to_string);
        let saving = m["path"].as_str().filter(|_| kind == "save").map(str::to_string);
        let mut wire = lock(&link.wire);
        if let Some(w) = wire.writer.as_ref() {
            // Kept before it is written: the host's answer may come before this goes on.
            if let Some(k) = &key {
                lock(&link.unacked).push(k.clone());
            }
            if let Some(p) = &saving {
                lock(&link.saving).push(p.clone());
            }
            match kind {
                "quit" => link.quit_written.store(true, Ordering::SeqCst),
                // Until the host shows it, or says the turn ended: said again should the link drop before.
                "mode" => lock(&link.left).mode = m["mode"].as_str().map(str::to_string),
                "stop" => {
                    let mut left = lock(&link.left);
                    left.stopping = left.turn;
                }
                _ => {}
            }
            match w.send(line) {
                Ok(()) => continue,
                Err(e) => line = e.0,
            }
            if let Some(k) = &key {
                lock(&link.unacked).retain(|u| u != k);
            }
            if saving.is_some() {
                // The one kept just now: the last.
                lock(&link.saving).pop();
            }
        }
        if kind == "quit" {
            // The session that goes on is left to go on: a link made now would only end it.
            link.lets_go.store(lock(&link.left).key.is_some(), Ordering::SeqCst);
            give_back(&link, &to_ui, &unknown(&link), |_| false);
            // The window asked (Exit says first what is not saved while the link is down).
            say(&to_ui, json!({"type": "bye"}));
        } else if !wire.ever_up {
            if !hot {
                if let Some(k) = key {
                    lock(&link.unacked).push(k);
                }
                if let Some(p) = saving {
                    lock(&link.saving).push(p);
                }
                wire.waiting.push(line);
            }
        } else {
            // The link is down: the window was told, and the next link begins with the session's state. What
            // would be lost unsaid is answered.
            drop(wire);
            if kind == "stop" && stop_later(&link, false) {
                let reason = "Stop is sent once the link is back.";
                say(&to_ui, json!({"type": "refused", "of": "stop", "reason": reason, "down": true}));
            } else {
                down(&link, &to_ui, kind, &m);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The host answered a save: the first waiting, as the host answers them in the order written (its answer names
/// the file as the host shows it, `src/a.rs` for a `./src/a.rs` saved, so it is not paired by its path). A
/// `saved` the host did not say (it fell behind) is not waited for: its `behind` lets go of those written before.
fn answered(saving: &Mutex<Vec<String>>) {
    let mut saving = lock(saving);
    if !saving.is_empty() {
        saving.remove(0);
    }
}

/// A message of the window's while the link is down: a save is refused with words, a message to the session goes back
/// into the box, hot exit's wait in `hot`; what the Explorer and Source Control ask is answered in their own replies'
/// shape with an `error` (each says it where it is seen; an automatic fetch says nothing), and the rest as the driver
/// refuses what it does not take, `refused{of, reason, down: true}` with the request's key: a part of the window
/// waiting on one lets go of it, and the window says the reason of one the person asked for.
fn down(link: &Link, to_ui: &broadcast::Sender<String>, kind: &str, m: &Value) {
    let host = link.target.label();
    let reason = |what: &str| format!("The link to {host} is down: {what}");
    let error = format!("the link to {host} is down: do it again once it is up.");
    let reply = match kind {
        "save" => json!({"type": "saved", "path": m["path"],
                         "error": format!("the link to {host} is down: save it again once it is up.")}),
        "send" if m["key"].is_string() => {
            json!({"type": "refused", "of": "send", "key": m["key"], "reason": reason("it was not sent.")})
        }
        "send" | "backup" | "backup_drop" => return,
        "create" => json!({"type": "created", "path": m["path"], "dir": m["dir"], "error": error}),
        "rename" => json!({"type": "renamed", "path": m["path"], "to": m["to"], "error": error}),
        "delete" => json!({"type": "deleted", "path": m["path"], "error": error}),
        "copy" => json!({"type": "copied", "path": m["path"], "asked": m["to"], "error": error}),
        "restore_deleted" => json!({"type": "restored", "kept": m["kept"], "to": m["to"], "error": error}),
        // A commit is answered as one that failed: Source Control stops waiting, and a push or sync after it is not
        // made.
        "git_commit" => json!({"type": "git_committed", "repo": m["repo"].as_str().unwrap_or(""), "error": error}),
        // What Source Control does (the reads of the window's own are refused below, with no words). One it asks by
        // itself (an automatic fetch) is answered as the driver answers one that failed: it stops waiting, and says
        // nothing.
        k if k.starts_with("git_") && !GIT_READS.contains(&k) => {
            let repo = m["repo"].as_str().unwrap_or("");
            let reply = if m["auto"] == true {
                json!({"type": "git_done", "repo": repo, "op": k, "ok": false, "auto": true, "error": error})
            } else {
                json!({"type": "git_failed", "repo": repo, "of": k, "error": error})
            };
            crate::ide_ext::with_key(reply, m)
        }
        _ => crate::ide_ext::with_key(
            json!({"type": "refused", "of": kind, "reason": reason("ask again once it is up."), "down": true}),
            m,
        ),
    };
    say(to_ui, reply);
}

/// What Source Control asks to show, by itself as often as by the person: refused with no words while the link is
/// down (the next link's `behind` asks for them again).
const GIT_READS: &[&str] = &["git_status", "git_log", "git_show", "git_branches", "git_merge_info", "git_repositories"];

/// The link kept up: connected, its lines passed to the window, and connected again when it drops, until `quit`.
async fn keep_up(ctx: Arc<Ctx>, link: Arc<Link>, to_ui: broadcast::Sender<String>) {
    let mut delay = 1u64;
    let mut ends = Ends::default();
    // One for all the links of the window: what the person let it keep is in it.
    let asker = ctx.asker(&link.target, &to_ui);
    loop {
        if link.quitting.load(Ordering::SeqCst) {
            return;
        }
        link.tell(&to_ui, "connecting", json!({}));
        let down = up(&ctx, &link, &asker, &to_ui).await;
        // A link that was up is made again at once, and the next that fails to come up waits from the start.
        if matches!(down, Ok(()) | Err(Down::Dropped(_))) {
            delay = 1;
        }
        let down = ends.counted(down);
        // Heard from now on, before `quitting` is looked at: a quit or a Reconnect after this wakes the wait below,
        // and one before it (while the link was being made) is not kept for it.
        let woken = link.wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if link.quitting.load(Ordering::SeqCst) {
            return;
        }
        // The host's session ended with the link: its terminals did too. One that goes on keeps them: what became of
        // them, and of what was sent and not answered, the next link says.
        if lock(&link.left).key.is_none() {
            terminals_ended(&link, &to_ui);
        }
        if let Err(Down::Wait(f) | Down::Retry(f) | Down::Ended(f)) = &down {
            connect::note_failed(&ctx, &link.target.label(), f);
        }
        match down {
            Err(Down::Wait(f)) => {
                // Nobody knows when the next one comes: the words go back now.
                give_back(&link, &to_ui, &unknown(&link), |_| false);
                link.tell(&to_ui, "failed", Value::Object(f.said()));
                woken.await;
                delay = 1;
                link.by_itself.store(false, Ordering::SeqCst);
            }
            Err(Down::Retry(f) | Down::Ended(f)) => {
                let mut said = f.said();
                said.insert("retry_in".into(), json!(delay));
                link.tell(&to_ui, "lost", Value::Object(said));
                let asked = tokio::time::timeout(Duration::from_secs(delay), woken).await.is_ok();
                link.by_itself.store(!asked, Ordering::SeqCst);
                delay = (delay * 2).min(30);
            }
            // It was up, and dropped (or the window quit).
            Err(Down::Dropped(_)) | Ok(()) => {
                let e = if let Err(Down::Dropped(e)) = down { e } else { "The link dropped.".into() };
                link.by_itself.store(true, Ordering::SeqCst);
                link.tell(&to_ui, "lost", json!({"error": e, "retry_in": 0}));
            }
        }
    }
}

/// The times a host's program may end the same way before it waits for the person: started again for ever it would
/// only sign in again and again (a session store that cannot be opened, say).
const MOST_ENDS: u32 = 3;

/// How the host's program ended the last times, one after another.
#[derive(Default)]
struct Ends {
    how: String,
    times: u32,
}

impl Ends {
    /// `down` as it was, or waiting for the person when it is the last of [`MOST_ENDS`] ends that are the same but
    /// for their numbers (a process's, a time). A host that cannot be reached in between changes nothing; a link that
    /// was up a while, or a wait for the person, begins the count anew.
    fn counted(&mut self, down: Result<(), Down>) -> Result<(), Down> {
        let Err(Down::Ended(f)) = &down else {
            if !matches!(down, Err(Down::Retry(_))) {
                *self = Ends::default();
            }
            return down;
        };
        let how: String = f.text.chars().filter(|c| !c.is_ascii_digit()).collect();
        if how != self.how {
            *self = Ends { how, times: 0 };
        }
        self.times += 1;
        if self.times < MOST_ENDS {
            return down;
        }
        let e = f.text.trim_end_matches('.');
        let text = format!("{e}. It ended so {MOST_ENDS} times: it is not started again by itself.");
        *self = Ends::default();
        Err(Down::Wait(Failed::new(f.why, text)))
    }
}

/// Why a link is not up: to be tried again by itself (after a wait, or at once for one that was up a while and
/// dropped, for the reason said), or only when the person asks.
enum Down {
    Retry(Failed),
    /// The host was reached and its program ended, or said what is no answer: tried again a few times ([`Ends`]).
    Ended(Failed),
    Dropped(String),
    Wait(Failed),
}

impl Down {
    /// As its kind says: what would only try the same sign-in again waits for the person.
    fn of(f: Failed) -> Down {
        match f.why {
            _ if f.waits() => Down::Wait(f),
            Why::Other | Why::NoShell | Why::Much => Down::Ended(f),
            _ => Down::Retry(f),
        }
    }

    /// It waits for the person, for a reason that is the host's program's.
    fn wait(text: impl Into<String>) -> Down {
        Down::Wait(Failed::new(Why::NoProgram, text))
    }
}

/// One link: signed in, the host looked at when its program is not known yet, the folder chosen when none was named,
/// the session started, the hellos said, then up until it drops. All on one ssh.
async fn up(
    ctx: &Arc<Ctx>,
    link: &Arc<Link>,
    asker: &Arc<Asker>,
    to_ui: &broadcast::Sender<String>,
) -> Result<(), Down> {
    let t = link.target.clone();
    let host = t.label();
    let mut talk = Talk::on(ctx, &host);
    // One said before this connect could be told of it.
    if link.quitting.load(Ordering::SeqCst) {
        return Ok(());
    }
    let person = !link.by_itself.load(Ordering::SeqCst);
    let mut line = connect::signed_in(ctx, asker, &t, person, &mut talk).await.map_err(Down::of)?;
    let choose = lock(&link.start).choose && lock(&link.folder).is_none();
    // (One that has to choose a folder is told where the host's home is.)
    let known = lock(&link.program).clone().or_else(|| ctx.ready_of(&host)).filter(|_| !choose);
    let program = match known {
        Some(p) => p,
        None => connect::ready(ctx, to_ui, &t, &mut line, &mut talk, &link.install).await.map_err(Down::of)?,
    };
    *lock(&link.program) = Some(program.clone());
    if choose {
        let folder = connect::choose(ctx, to_ui, &t, &program, &mut line, &mut talk).await.map_err(Down::of)?;
        let (of, key) = (link.clone(), claim_key(&t, Some(&folder)));
        // (It speaks to another window, which may take a while to answer.)
        if !tokio::task::spawn_blocking(move || of.guards.chosen(&key)).await.unwrap_or(true) {
            say(to_ui, json!({"type": "stop_asked"}));
            let text = format!("{folder} is open on {host} in another window: it was brought to the front.");
            return Err(Down::Wait(Failed::new(Why::Elsewhere, text)));
        }
        *lock(&link.folder) = Some(folder);
        lock(&link.start).choose = false;
    }
    let (folder, session) = (lock(&link.folder).clone(), lock(&link.session).clone());
    let words = lock(&link.start).words(session.as_deref());
    let started = line.session(&crate::remote::session_words(&program, folder.as_deref(), &words)).await;
    let crate::remote::line::Session { mut child, to: mut stdin, from: stdout, words, mut heard } =
        started.map_err(Down::of)?;
    let said_by_ssh = |code: Option<i32>| crate::remote::why_ended(&t, code, &words.last());
    // The host's hello is heard first: ours (which may carry the Arena key) goes only to a host of this version.
    let said = Arc::new(Said::new());
    let mut lines = BufReader::new(Heard::new(stdout, said.clone())).lines();
    let theirs = match talk.unless_cancelled(async { Ok(their_hello(&mut lines).await) }).await.map_err(Down::of)? {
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
    drop(talk);
    if let Err(e) = check(&theirs, PROTOCOL, ca_core::VERSION, "window", "host") {
        // The host's program is not this build after all: it is probed again next time.
        if let Ok(mut p) = link.program.lock() {
            *p = None;
        }
        return Err(Down::wait(ctx.refused(&t.label(), &program, &theirs, e)));
    }
    if let (Some(h), Ok(mut k)) = (theirs["home"].as_str(), link.home.lock()) {
        *k = Some(h.to_string());
    }
    // The session it left is shown its key; and the Stop it was never sent, with the turn it was for.
    let (attach, stop_said) = {
        let left = lock(&link.left);
        let stop = left.stop.map(|s| s.at);
        (left.key.as_ref().filter(|_| session.is_some()).map(|k| json!({"key": k, "stop": stop})), stop)
    };
    let by_itself = attach.is_some() && link.by_itself.load(Ordering::SeqCst);
    let hello_line = format!("{}\n", ctx.our_hello(link.way.hello(&theirs), attach, by_itself));
    if stdin.write_all(hello_line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
        let code = tokio::time::timeout(Duration::from_secs(2), child.wait()).await.ok().and_then(|s| s.ok()?.code());
        heard_all(&mut heard).await;
        return Err(Down::of(said_by_ssh(code)));
    }
    // The window's messages from now on, written in order by one task; what goes beside the session only while none of
    // them waits.
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let mut pieces = link.way.begin(&theirs);
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::BufWriter::new(stdin);
        loop {
            let line = tokio::select! {
                biased;
                line = rx.recv() => match line {
                    Some(line) => line,
                    None => break,
                },
                piece = pieces.next() => piece,
            };
            if out.write_all(line.as_bytes()).await.is_err() || out.write_all(b"\n").await.is_err() {
                break;
            }
            if rx.is_empty() && out.flush().await.is_err() {
                break;
            }
        }
    });
    // What became of the session the link before left, said before anything else by a host whose sessions go on.
    let said_first = if theirs["holds"] == true {
        match session_line(&mut lines, &said, ctx.silent_most).await {
            Ok(v) => v,
            Err(Ended::Refused(e)) => {
                // It is another window's now, or nobody's to say that it goes on.
                if let Some(d) = lock(&link.left).dropped.as_mut() {
                    d.works = false;
                }
                lock(&link.kept).done(&link.data);
                return Err(Down::Wait(Failed::new(Why::Other, e)));
            }
            Err(Ended::Gone) => {
                let code =
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await.ok().and_then(|s| s.ok()?.code());
                heard_all(&mut heard).await;
                return Err(Down::of(said_by_ssh(code)));
            }
        }
    } else {
        Value::Null
    };
    if link.lets_go.load(Ordering::SeqCst) {
        return Ok(());
    }
    if let Some(mode) = settled(link, to_ui, &said_first, stop_said) {
        let _ = tx.send(json!({"type": "mode", "mode": mode}).to_string());
    }
    link.bye_heard.store(false, Ordering::SeqCst);
    let mut first = {
        let mut wire = lock(&link.wire);
        let first = !wire.ever_up;
        wire.ever_up = true;
        for line in std::mem::take(&mut wire.waiting) {
            let _ = tx.send(line);
        }
        // What hot exit kept aside, the last of each file: the link before may have dropped with it unheard.
        for line in lock(&link.hot).values() {
            let _ = tx.send(line.clone());
        }
        wire.writer = Some(tx);
        first
    };
    if link.lets_go.load(Ordering::SeqCst) {
        lock(&link.wire).writer = None;
        return Ok(());
    }
    link.tell(to_ui, "up", json!({}));
    connect::keep(&ctx.data, &host, |k| k.failed = None);
    if !first {
        // A new driver: the window takes it up as one it fell behind on (its state, its terminals and its language
        // servers asked for again), now that what it says reaches the new one.
        say(to_ui, json!({"type": "behind"}));
    }
    let since = std::time::Instant::now();
    if link.quitting.load(Ordering::SeqCst) {
        let wire = lock(&link.wire);
        if let Some(w) = wire.writer.as_ref() {
            link.quit_written.store(true, Ordering::SeqCst);
            let _ = w.send(json!({"type": "quit"}).to_string());
        }
    }
    let mut refused = None;
    let mut broken = None;
    let mut forged = false;
    let mut silent = false;
    let mut gave = ctx.silent_most;
    // What the new driver runs, its own lines say.
    link.running.store(false, Ordering::Relaxed);
    loop {
        // A host that says nothing at all (not even its `alive`) for `silent_most` is taken as gone: ssh may not
        // notice (through a connection it shares with another, whose keep-alive is not this link's). A long line
        // is heard as it comes, byte by byte (waiting for a line is cut short safely: what came of it is kept).
        let stops = link.running.load(Ordering::Relaxed) && lock(&link.left).key.is_none();
        let most = if stops { ctx.silent_most.saturating_mul(RUNNING_PATIENCE) } else { ctx.silent_most };
        let next = match tokio::time::timeout(most.saturating_sub(said.quiet()), lines.next_line()).await {
            Ok(next) => next,
            Err(_) if said.quiet() >= most => {
                gave = most;
                silent = true;
                break;
            }
            Err(_) => continue,
        };
        match next {
            // The host's process asked to stop (a TERM or a HUP there: sshd going, the host shutting down) would
            // close an in-process window; this one keeps its place, and is connected again once the session ends.
            Ok(Some(l)) if begins_as(&l, "stop_asked") => {}
            // Its driver says it is there: the window has nothing to do with it.
            Ok(Some(l)) if begins_as(&l, "alive") => keep_key(link),
            // The driver would not take the session up (its driver before did not end): the person asks again.
            Ok(Some(l)) if begins_as(&l, "remote_refused") => {
                refused = serde_json::from_str::<Value>(&l).ok().and_then(|v| v["error"].as_str().map(str::to_string));
            }
            Ok(Some(l)) if begins_as(&l, "way") => {
                if let Err(e) = link.way.heard(&l) {
                    broken = Some(format!("{}: {e}", t.label()));
                    let _ = child.start_kill();
                    break;
                }
            }
            // The session's own answer to the window's folder chooser.
            Ok(Some(l)) if connect::is_answered_there(&l) => {
                if let Some(v) = connect::answered_there(link, &l) {
                    say(to_ui, v);
                }
            }
            Ok(Some(l)) if window_s_own(&l) => {
                if !forged {
                    forged = true;
                    crate::log::line("the host said a message only this computer says, or none at all: passed over");
                }
            }
            Ok(Some(l)) => {
                follow(link, &l);
                // Which session this window has is known now (one it goes on with may be one left): not that one.
                if first && lock(&link.session).is_some() {
                    first = false;
                    say_left(link, to_ui);
                }
                let shown = begins_as(&l, "tasks");
                if to_ui.send(ctx.look.line(l)).is_err() {
                    break;
                }
                if shown {
                    caught_up(link, to_ui);
                }
            }
            _ => break,
        }
    }
    lock(&link.wire).writer = None;
    writer.abort();
    link.way.ended();
    if said.much() {
        broken =
            Some(format!("{} said too much at once: a line of more than {} MB.", t.label(), MOST_SESSION_LINE >> 20));
        let _ = child.start_kill();
    }
    if silent {
        crate::log::line(&format!("{} said nothing for {} s: the link is taken as gone", t.label(), quiet_s(gave)));
        let _ = child.start_kill();
    }
    // What the window sent that the host never said it took, or queued and never read (the next driver has no
    // queue), goes back to the window (its words into the box), in the order sent: those queued came first. A session
    // that goes on without the link may have read it all the same: the next link says.
    let over = refused.is_some() || link.bye_heard.load(Ordering::SeqCst);
    if over {
        *lock(&link.left) = Left::default();
        lock(&link.kept).done(&link.data);
    }
    if !left_going(link) {
        let of = t.label();
        give_back(link, to_ui, &format!("The link to {of} dropped before the session read it."), |_| false);
    }
    // A save the host never answered is answered here (the window waits for it): it may or may not be on disk.
    for path in std::mem::take(&mut *lock(&link.saving)) {
        say(
            to_ui,
            json!({"type": "saved", "path": path,
                   "error": format!("the link to {} dropped before it said it was saved: save it again once it is up.",
                                    t.label())}),
        );
    }
    let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    if let Some(e) = refused {
        return Err(Down::Wait(Failed::new(Why::Other, e)));
    }
    if let Some(e) = broken {
        return Err(Down::Ended(Failed::new(Why::Other, e)));
    }
    let short = since.elapsed() < ctx.short_link;
    if silent {
        let e = format!("{} said nothing for {} s: the link to it is taken as dropped.", t.label(), quiet_s(gave));
        // A link that was up a while is made again at once, however many dropped so before it.
        return Err(if short { Down::Retry(Failed::new(Why::Unreachable, e)) } else { Down::Dropped(e) });
    }
    // A host whose session ends as soon as it begins (a folder that is not there, say) is not started again at
    // once: it waits as a host that cannot be reached does, and says why.
    if short && !link.quitting.load(Ordering::SeqCst) {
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

/// A link whose host says nothing for this long is taken as dropped: three of its driver's `alive` missed.
const SILENT_MOST: Duration = Duration::from_secs(15);

/// While a turn runs on a host whose sessions end with their links a silent link is given this many times as long
/// (60 s): taking it as dropped stops the turn, so a network that comes back within that is waited for. Where the
/// session goes on without its link nothing is lost by a new one.
const RUNNING_PATIENCE: u32 = 4;

fn quiet_s(most: Duration) -> u64 {
    most.as_secs().max(1)
}

/// When the host last said anything on a link (a byte is enough).
struct Said {
    since: std::time::Instant,
    /// Milliseconds after `since`.
    at: std::sync::atomic::AtomicU64,
    /// A line of its was longer than any may be.
    much: AtomicBool,
}

impl Said {
    fn new() -> Said {
        Said {
            since: std::time::Instant::now(),
            at: std::sync::atomic::AtomicU64::new(0),
            much: AtomicBool::new(false),
        }
    }

    /// Whether the host said a line longer than any may be.
    fn much(&self) -> bool {
        self.much.load(Ordering::Relaxed)
    }

    fn now(&self) {
        let ms = u64::try_from(self.since.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.at.store(ms, Ordering::Relaxed);
    }

    /// How long the host has said nothing.
    fn quiet(&self) -> Duration {
        self.since.elapsed().saturating_sub(Duration::from_millis(self.at.load(Ordering::Relaxed)))
    }
}

/// The host's output, each byte that comes in heard (`Said`): a long line is heard as it comes, not once it ends.
/// A line has an end too: one longer than `most` is read no further, and the link ends for it (`Said::much`).
struct Heard<R> {
    inner: R,
    said: Arc<Said>,
    /// The bytes of the line that is being read.
    line: usize,
    most: usize,
}

/// The longest line a session may say: the largest message there is (a test run's output, a file attached, each
/// 64 MB before it is written as a message) is well under it.
const MOST_SESSION_LINE: usize = 256 * 1024 * 1024;

impl<R> Heard<R> {
    fn new(inner: R, said: Arc<Said>) -> Heard<R> {
        Heard { inner, said, line: 0, most: MOST_SESSION_LINE }
    }
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Heard<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        let came = &buf.filled()[before..];
        if !came.is_empty() {
            self.said.now();
            let line = match came.iter().rposition(|b| *b == b'\n') {
                Some(end) => came.len() - end - 1,
                None => self.line + came.len(),
            };
            self.line = line;
            if line > self.most {
                self.said.much.store(true, Ordering::Relaxed);
                return std::task::Poll::Ready(Err(std::io::Error::other("a line longer than any may be")));
            }
        }
        read
    }
}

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
        Claim::Held(g) => (Some(Box::new((data.to_path_buf(), g))), true),
        Claim::Elsewhere => (None, false),
    };
    Guarded::Run { guards: Guards { main: Mutex::new(main), keys: Mutex::new(keys), later: Mutex::default() }, pet }
}

/// The desktop's guards for a window on `t` that has no folder yet: `ide.instance` when no window holds it (its PET with
/// it), under a name no launch asks for, so that two may choose at the same time; its own once the folder is chosen
/// ([`Guards::chosen`]).
#[cfg_attr(not(any(feature = "native", test)), allow(dead_code))]
fn guard_later(data: &Path, t: &Target, heard: crate::instance::Heard) -> Guarded {
    use crate::instance::{Claim, claim};
    let none = PathBuf::from(format!("ssh://{}/?{}", t.label(), std::process::id()));
    let h = heard.clone();
    let (main, pet) = match claim(data, &none, false, move |v| h(v)) {
        Claim::Held(g) => (Some(Box::new((data.to_path_buf(), g))), true),
        Claim::Shown | Claim::Elsewhere => (None, false),
    };
    let later = Mutex::new(Some(Box::new((data.to_path_buf(), heard))));
    Guarded::Run { guards: Guards { main: Mutex::new(main), keys: Mutex::default(), later }, pet }
}

/// `code-arena ide --ssh HOST`: the native window on a folder of the host's (`opts.cwd`; the person chooses one when
/// none is named, unless a session of its own folder is taken up), kept linked to it until the window closes; the session as `resume` and `opts` say (see [`Start`]).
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
    // No folder named: the person chooses one of the host's.
    start.choose = new && folder.is_none();
    let guarded =
        if start.choose { guard_later(&app.paths.data, &t, heard) } else { guard(&app.paths.data, &key, new, heard) };
    let (guards, pet) = match guarded {
        Guarded::Shown => {
            eprintln!("Code Arena is open on {} already: it was brought to the front.", key.display());
            return Ok(0);
        }
        Guarded::Run { guards, pet } => (guards, pet),
    };
    {
        // This computer's own Code Arena: the host is given the version that runs here.
        use crate::ide_update::{auto, installed_said};
        let to_ui = to_ui.clone();
        auto::watch(app.paths.data.clone(), auto::persons(&app.paths), move |n| {
            let m = match n.installed {
                Some(v) => installed_said(&v, &n.said),
                None => json!({"type": "notice", "text": n.said, "toast": true}),
            };
            say(&to_ui, m);
            true
        });
    }
    let (send, link, task) = remote(Ctx::of(app), t, folder, session, start, to_ui, guards);
    tokio::task::block_in_place(|| ca_native::launch(ca_native::Hub { send: send.clone(), recv, pet }));
    gone(&link, &send, task).await;
    Ok(0)
}

/// What the link keeps of the host's messages: the folder, session, mode, model and thinking a `state` names (a
/// `status`'s too), the attach limit, the terminals that end. Read by their first bytes: the rest of the lines pass
/// untouched.
fn follow(link: &Link, line: &str) {
    if begins_as(line, "turn_start") {
        link.running.store(true, Ordering::Relaxed);
        lock(&link.left).turn = serde_json::from_str::<Value>(line).ok().and_then(|v| v["at"].as_u64());
    } else if begins_as(line, "turn_end") {
        link.running.store(false, Ordering::Relaxed);
        let mut left = lock(&link.left);
        (left.turn, left.stopping) = (None, None);
    } else if begins_as(line, "tasks") {
        let mut left = lock(&link.left);
        if left.key.is_some() {
            left.tasks = line.to_string();
        }
    } else if begins_as(line, "state") || begins_as(line, "status") {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        if v["type"] != "state" && v["type"] != "status" {
            return;
        }
        if let Ok(mut s) = link.start.lock() {
            s.shown(&v);
        }
        {
            let mut left = lock(&link.left);
            if left.mode.as_deref() == v["mode"].as_str() {
                left.mode = None;
            }
            if v["type"] == "state" {
                left.turn = v["turn_started_at"].as_u64().filter(|_| v["running"] == true);
                left.shown = true;
                if left.turn.is_none() {
                    left.stopping = None;
                }
            }
        }
        if v["type"] != "state" {
            return;
        }
        if let Some(most) = v["attach"]["most_bytes"].as_u64() {
            link.most.store(most, Ordering::Relaxed);
        }
        waits(link, &v);
        if let Some(running) = v["running"].as_bool() {
            link.running.store(running, Ordering::Relaxed);
        }
        if let (Some(f), Ok(mut k)) = (v["folder"].as_str(), link.folder.lock())
            && k.as_deref() != Some(f)
        {
            // Hot exit's paths are of the folder (its backups kept by it): those of the one before are not this one's.
            if k.is_some() {
                lock(&link.hot).clear();
            }
            *k = Some(f.to_string());
            drop(k);
            link.guards.moved(&link.keys_for(f));
        }
        if let Some(f) = v["folder"].as_str() {
            kept_back(link, f);
            // The first list offers it from now on.
            if lock(&link.noted).replace(f.to_string()).as_deref() != Some(f) {
                let f = f.to_string();
                connect::keep(&link.data, &link.target.label(), move |k| k.opened(&f));
            }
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
        keep_key(link);
    } else if begins_as(line, "user")
        || begins_as(line, "queued")
        || begins_as(line, "refused")
        || begins_as(line, "took")
    {
        took(link, line);
        // Read whole only while one is queued (a `user` is read for the numbers it was queued under).
        let tracked = begins_as(line, "queued") || !lock(&link.queued).is_empty();
        if tracked && let Ok(v) = serde_json::from_str::<Value>(line) {
            waits(link, &v);
        }
    } else if begins_as(line, "took_in") || begins_as(line, "queue") {
        let tracked = !lock(&link.queued).is_empty();
        if tracked && let Ok(v) = serde_json::from_str::<Value>(line) {
            waits(link, &v);
        }
    } else if begins_as(line, "saved") {
        answered(&link.saving);
    } else if begins_as(line, "behind") {
        // The host's driver fell behind and said `behind` for what it did not say: a `saved` among them would leave
        // one save too many waiting, and each answer after it would let go of the save before its own. What was
        // written so far is let go: answered or not, the window heard what the host said of it.
        lock(&link.saving).clear();
    } else if begins_as(line, "bye") {
        link.bye_heard.store(true, Ordering::SeqCst);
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

/// What the host says of the `send`s it queued behind a running turn: one queued (its key and number kept), one
/// the turn read (`took_in`, or the `user` of a turn of its own, whose `queued` numbers it, or whose key is its), one
/// run as a command at the turn's end (`took` with its key), and what still waits
/// (`queue`'s items, `state`'s `queued`: the others were taken back or read). Not those of the queue
/// (`queued{after}`): given back to the box besides, they would run twice.
fn waits(link: &Link, v: &Value) {
    let mut queued = lock(&link.queued);
    let number = |i: &Value| i.as_u64().or_else(|| i["id"].as_u64());
    match v["type"].as_str().unwrap_or("") {
        // One of the queue is kept with the session on the host, and is there after the link and the driver.
        "queued" if v["after"] == true => {}
        "queued" => {
            // Once, though it is said again to a window that comes back to its running turn.
            if let (Some(key), Some(id)) = (v["key"].as_str(), v["id"].as_u64())
                && !queued.iter().any(|(k, _)| k == key)
            {
                queued.push((key.to_string(), id));
                if queued.len() > MOST_QUEUED {
                    queued.remove(0);
                }
            }
        }
        "took_in" => queued.retain(|(_, id)| v["id"].as_u64() != Some(*id)),
        // A command that waited for the turn's end, now run: by its key.
        "took" => queued.retain(|(key, _)| v["key"].as_str() != Some(key.as_str())),
        "user" => {
            let read = v["queued"].as_array();
            queued.retain(|(key, id)| {
                v["key"].as_str() != Some(key.as_str())
                    && !read.is_some_and(|r| r.iter().any(|r| number(r) == Some(*id)))
            });
        }
        kind @ ("queue" | "state") => {
            if let Some(items) = v[if kind == "queue" { "items" } else { "queued" }].as_array() {
                queued.retain(|(_, id)| items.iter().any(|i| number(i) == Some(*id)));
            }
        }
        _ => {}
    }
}

/// The most `send`s kept as queued on the host (more than a host keeps for a turn's end).
const MOST_QUEUED: usize = 256;

/// The host took a `send` (it said its `user`, `queued`, `took` or `refused` with its key): that one and those
/// before it (the host reads them in order) are no longer kept.
fn took(link: &Link, line: &str) {
    #[derive(serde::Deserialize)]
    struct Head {
        key: Option<String>,
    }
    if lock(&link.unacked).is_empty() && lock(&link.left).reached.is_empty() {
        return;
    }
    let Some(key) = serde_json::from_str::<Head>(line).ok().and_then(|h| h.key) else { return };
    lock(&link.left).reached.retain(|k| *k != key);
    let mut unacked = lock(&link.unacked);
    if let Some(at) = unacked.iter().position(|k| *k == key) {
        unacked.drain(..=at);
    }
}

/// What a window knows of its session on the host that the next link may take up again: one the host said goes on when
/// its link drops (`remote_hold`).
#[derive(Default)]
struct Left {
    /// What the host is shown to take it up, and for how many minutes it goes on. None: it ends with its link.
    key: Option<String>,
    keeps_min: u64,
    /// The turn that runs, by its `turn_start`'s `at`; and the last `tasks`, which says what else does.
    turn: Option<u64>,
    tasks: String,
    /// Stop was written for this turn, whose end the host has not said yet.
    stopping: Option<u64>,
    /// A Stop to be brought there: kept in a file too (`stops`).
    stop: Option<Stop>,
    /// The mode last written, until the host shows it.
    mode: Option<String>,
    /// The link dropped, and none came since.
    dropped: Option<Dropped>,
    /// The `send`s the session took that the window was not told of, and what it is to be told once it shows the
    /// session as it is now (`shown`: its `state` came).
    reached: Vec<String>,
    turn_then: Option<(u64, String)>,
    notes: Vec<String>,
    shown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stop {
    /// The turn it was pressed in; none: with no turn running, the session is to end (`end`).
    at: Option<u64>,
    end: bool,
}

#[derive(Clone)]
struct Dropped {
    since: chrono::DateTime<chrono::Local>,
    turn: Option<u64>,
    works: bool,
}

impl Left {
    /// While the link is down and work goes on there: for how many minutes, from the drop.
    fn goes_on(&self) -> Option<u64> {
        self.key.as_ref()?;
        self.dropped.as_ref().filter(|d| d.works).map(|_| self.keeps_min)
    }
}

/// The link dropped: whether the session goes on there without it.
fn left_going(link: &Link) -> bool {
    let mut left = lock(&link.left);
    if left.key.is_none() {
        return false;
    }
    if left.dropped.is_none() {
        let jobs = serde_json::from_str::<Value>(&left.tasks)
            .ok()
            .is_some_and(|v| v["jobs"].as_array().into_iter().flatten().any(|j| j["running"] == true));
        let works = left.turn.is_some() || jobs;
        left.dropped = Some(Dropped { since: chrono::Local::now(), turn: left.turn, works });
    }
    let stopping = left.stopping.take();
    if left.stop.is_none() && stopping.is_some() {
        left.stop = Some(Stop { at: stopping, end: false });
        keep_stop(link, &left);
    }
    true
}

/// Stop (`end`: of the session, as the window closes) while the link is down or did not answer: kept for the host, when
/// a session goes on there. False: there is none, or no turn to stop.
fn stop_later(link: &Link, end: bool) -> bool {
    let mut left = lock(&link.left);
    let at = left.dropped.as_ref().map_or(left.turn, |d| d.turn);
    if left.key.is_none() || (at.is_none() && !end) {
        return false;
    }
    left.stop = Some(Stop { at, end: end || left.stop.is_some_and(|s| s.end) });
    keep_stop(link, &left);
    if end {
        lock(&link.kept).done(&link.data);
    }
    true
}

/// What a window before this one left on the host, but for the session this one has.
fn say_left(link: &Link, to_ui: &broadcast::Sender<String>) {
    let (host, session) = (link.target.label(), lock(&link.session).clone());
    let items: Vec<Value> = left::on(&link.data, &host)
        .into_iter()
        .filter(|k| Some(&k.session) != session.as_ref())
        .map(|k| json!({"folder": k.folder, "session": k.session}))
        .collect();
    if !items.is_empty() {
        say(to_ui, json!({"type": "remote_left", "host": host, "items": items}));
    }
}

/// The key of the session this window has kept on this computer ([`left`]), once both are known; or not any more.
fn keep_key(link: &Link) {
    let (key, minutes) = {
        let left = lock(&link.left);
        (left.key.clone(), i64::try_from(left.keeps_min).unwrap_or(0))
    };
    let (Some(key), Some(session)) = (key, lock(&link.session).clone()) else {
        lock(&link.kept).done(&link.data);
        return;
    };
    let (host, folder) = (link.target.label(), lock(&link.folder).clone());
    let until = stops::now() + (minutes + 1) * 60_000;
    lock(&link.kept).keep(&link.data, left::Kept { host, folder, session, key, until });
}

fn keep_stop(link: &Link, left: &Left) {
    let (Some(stop), Some(key), Some(session)) = (left.stop, &left.key, lock(&link.session).clone()) else { return };
    let since = left.dropped.as_ref().map_or_else(chrono::Local::now, |d| d.since);
    // Past the session's own limit nothing is left there to stop.
    let until = since + chrono::Duration::minutes(i64::try_from(left.keeps_min).unwrap_or(0) + 1);
    stops::keep(
        &link.data,
        &stops::Kept {
            host: link.target.label(),
            folder: lock(&link.folder).clone(),
            session,
            key: key.clone(),
            program: lock(&link.program).clone().unwrap_or_default(),
            version: ca_core::VERSION.into(),
            stop: stop.at,
            end: stop.end,
            until: until.timestamp_millis(),
        },
    );
}

/// The `send`s not known to have been read are given back to the window with `why`, but for those `read` says were.
fn give_back(link: &Link, to_ui: &broadcast::Sender<String>, why: &str, read: impl Fn(&str) -> bool) {
    let queued = std::mem::take(&mut *lock(&link.queued)).into_iter().map(|(key, _)| key);
    let all: Vec<String> = queued.chain(std::mem::take(&mut *lock(&link.unacked))).collect();
    for key in all {
        if read(&key) {
            lock(&link.left).reached.push(key);
        } else {
            say(to_ui, json!({"type": "refused", "of": "send", "key": key, "reason": why}));
        }
    }
}

/// What is said with words given back while nobody can say what became of them.
fn unknown(link: &Link) -> String {
    format!("The link to {} is down. It may have reached the session.", link.target.label())
}

fn terminals_ended(link: &Link, to_ui: &broadcast::Sender<String>) {
    let ended: Vec<u64> = lock(&link.terminals).drain().collect();
    for id in ended {
        say(to_ui, json!({"type": "term_exit", "id": id, "code": null}));
    }
}

/// Why no `remote_session` came.
enum Ended {
    Refused(String),
    Gone,
}

/// The host's `remote_session`: before it only its `alive` comes (while the driver before is waited for), or a refusal.
async fn session_line(
    lines: &mut tokio::io::Lines<impl tokio::io::AsyncBufRead + Unpin>,
    said: &Said,
    most: Duration,
) -> Result<Value, Ended> {
    loop {
        let next = match tokio::time::timeout(most.saturating_sub(said.quiet()), lines.next_line()).await {
            Ok(next) => next,
            Err(_) if said.quiet() >= most => return Err(Ended::Gone),
            Err(_) => continue,
        };
        let Ok(Some(l)) = next else { return Err(Ended::Gone) };
        let v = || serde_json::from_str::<Value>(&l).unwrap_or_default();
        if begins_as(&l, "remote_session") {
            return Ok(v());
        }
        if begins_as(&l, "remote_refused") {
            return Err(Ended::Refused(v()["error"].as_str().unwrap_or("The host refused the link.").to_string()));
        }
    }
}

/// A link is up: what the one before left is settled by what the host says of the session (`said`; null: it is one that
/// ends with its link). Its terminals are there still or have ended; each `send` not known to have been read was read
/// if the host names it, whether the session was taken up or begun again, and goes back into the box if not. The mode
/// to be said again, if any.
fn settled(
    link: &Link,
    to_ui: &broadcast::Sender<String>,
    said: &Value,
    stop_said: Option<Option<u64>>,
) -> Option<String> {
    let attached = said["attached"] == true;
    let (dropped, had, mode) = {
        let mut left = lock(&link.left);
        let had = left.key.is_some();
        left.keeps_min = said["keeps_min"].as_u64().unwrap_or(0);
        left.key = said["key"].as_str().filter(|k| !k.is_empty() && left.keeps_min > 0).map(str::to_string);
        if let Some(k) = &left.key {
            crate::log::hide(k);
        }
        left.shown = false;
        left.stopping = None;
        // The host had it with the hello, and the file is done with; one pressed since is said once the session is seen.
        if left.stop.map(|s| s.at) == stop_said || !attached {
            left.stop = None;
        }
        (left.dropped.take(), had, left.mode.take())
    };
    if let Some(s) = lock(&link.session).as_deref() {
        stops::done(&link.data, &link.target.label(), s);
    }
    let dropped = dropped.filter(|_| had)?;
    let took: HashSet<&str> = said["took"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let host = link.target.label();
    // A session that ended with no word left of it (its process was killed, the host restarted): nobody knows what it
    // had read, and the words given back say so.
    let why = if attached || said["ended"].is_string() {
        format!("The link to {host} dropped before the session read it.")
    } else {
        format!("The link to {host} dropped, and its session ended there. It may have read this.")
    };
    if attached {
        // What waits behind the running turn waits still.
        let queued = std::mem::take(&mut *lock(&link.queued));
        give_back(link, to_ui, &why, |k| took.contains(k));
        *lock(&link.queued) = queued;
    } else {
        give_back(link, to_ui, &why, |k| took.contains(k));
        terminals_ended(link, to_ui);
    }
    let time = |ms: &Value| {
        let ms = ms.as_i64().and_then(chrono::DateTime::<chrono::Utc>::from_timestamp_millis);
        ms.map(|t| t.with_timezone(&chrono::Local))
    };
    let from = time(&said["from"]).unwrap_or(dropped.since);
    let to = time(&said["to"]).unwrap_or_else(chrono::Local::now);
    let turn = format!(
        "While the link was down ({} to {}) the turn went on and ended.",
        from.format("%H:%M"),
        to.format("%H:%M")
    );
    let mut left = lock(&link.left);
    if attached {
        left.turn_then = dropped.turn.filter(|_| stop_said.is_none()).map(|at| (at, turn));
        return mode;
    }
    let note = match said["ended"].as_str() {
        Some("done") => dropped.turn.map(|_| turn),
        Some("limit") => Some(format!(
            "The host ended the session after {} without a link.",
            crate::remote_hold::minutes_words(u64::try_from((to - from).num_minutes()).unwrap_or(0).max(1))
        )),
        Some("stopped") => Some("The session was stopped on the host while the link was down.".into()),
        Some("taken") => Some("Another window took the session up on the host while the link was down.".into()),
        _ => None,
    };
    left.notes.extend(note);
    mode
}

/// The window was shown the session as it is now (its `state`, the turn so far, its `tasks`): the messages the host read
/// while the link was down, which nothing shown named, are said to be taken; then what became of the turn; and a Stop
/// pressed while the link came up is sent, if its turn runs still.
fn caught_up(link: &Link, to_ui: &broadcast::Sender<String>) {
    let (reached, notes, stop) = {
        let mut left = lock(&link.left);
        if !std::mem::take(&mut left.shown) {
            return;
        }
        let mut notes = std::mem::take(&mut left.notes);
        if let Some((_, words)) = left.turn_then.take().filter(|(at, _)| left.turn != Some(*at)) {
            notes.push(words);
        }
        let stop = left.stop.take().filter(|s| s.at.is_some() && s.at == left.turn);
        (std::mem::take(&mut left.reached), notes, stop)
    };
    for key in reached {
        say(to_ui, json!({"type": "took", "key": key}));
    }
    for text in notes {
        say(to_ui, json!({"type": "notice", "text": text}));
    }
    if let Some(stop) = stop
        && let Some(w) = lock(&link.wire).writer.as_ref()
    {
        lock(&link.left).stopping = stop.at;
        let _ = w.send(json!({"type": "stop"}).to_string());
    }
}

/// `code-arena sessions --stop ID` on the window's computer: see [`stops::deliver`]. None: no Stop is kept for it.
pub fn deliver_stop(app: &crate::app::App, session: &str) -> Option<Result<String, String>> {
    let kept = stops::find(&app.paths.data, session)?;
    let ssh = Ssh::system(app.settings.env());
    Some(tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(stops::deliver(&ssh, kept))))
}

/// Where hot exit's lines are kept for the host and folder of a window whose host did not answer its `quit`.
fn kept_file(data: &Path, t: &Target, folder: &str) -> PathBuf {
    use sha2::Digest;
    let key = claim_key(t, Some(folder));
    let name: String =
        sha2::Sha256::digest(key.to_string_lossy().as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    data.join("remote-kept").join(format!("{name}.json"))
}

/// The window went and its host did not answer its `quit` (no `bye`): hot exit's lines, the last of each file, are
/// kept here for the next link on its folder (they may not have reached the host). Those an earlier window kept
/// there, of other files, stay with them (a window whose link never came up never said them to the host).
#[cfg_attr(not(any(feature = "native", test)), allow(dead_code))]
fn keep_aside(link: &Link) {
    let Some(folder) = lock(&link.folder).clone() else { return };
    let hot = lock(&link.hot).clone();
    if hot.is_empty() {
        return;
    }
    let file = kept_file(&link.data, &link.target, &folder);
    let before: Vec<String> =
        std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let path_of =
        |line: &str| serde_json::from_str::<Value>(line).ok().and_then(|v| v["path"].as_str().map(String::from));
    let mut lines: Vec<String> =
        before.into_iter().filter(|l| path_of(l).is_some_and(|p| !hot.contains_key(&p))).collect();
    lines.extend(hot.into_values());
    let wrote = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        crate::remote::write_private(&file, serde_json::to_string(&lines).unwrap_or_default().as_bytes())
    });
    if let Err(e) = wrote {
        crate::log::line(&format!("hot exit's texts for {} could not be kept: {e}", link.target.label()));
    }
}

/// The host's session is on `folder`: hot exit's lines kept for it at a window's leaving are said to it now (before
/// the window asks for them), and let go here.
fn kept_back(link: &Link, folder: &str) {
    let file = kept_file(&link.data, &link.target, folder);
    let Ok(bytes) = std::fs::read(&file) else { return };
    let _ = std::fs::remove_file(&file);
    let lines: Vec<String> = serde_json::from_slice(&bytes).unwrap_or_default();
    let wire = lock(&link.wire);
    let mut hot = lock(&link.hot);
    for line in lines {
        let Some(path) = serde_json::from_str::<Value>(&line).ok().and_then(|v| v["path"].as_str().map(str::to_string))
        else {
            continue;
        };
        // What this window said of that file since is newer.
        if hot.contains_key(&path) {
            continue;
        }
        if let Some(w) = wire.writer.as_ref() {
            let _ = w.send(line.clone());
        }
        hot.insert(path, line);
    }
}

/// The window has gone: its guards let go, the host's session told the IDE ends (and given a while to end before
/// the link goes), hot exit's lines kept here when the host never answered, the forwards closed and the copies
/// fetched for it taken away.
#[cfg_attr(not(any(feature = "native", test)), allow(dead_code))]
async fn gone(link: &Arc<Link>, send: &mpsc::UnboundedSender<Msg>, task: tokio::task::JoinHandle<()>) {
    link.guards.let_go();
    let _ = send.send((0, json!({"type": "quit"})));
    let _ = tokio::time::timeout(Duration::from_secs(15), task).await;
    // Unless the host answered the `quit` written to it (its `bye` on that link), hot exit's last lines may not
    // have reached it: the link dropped unheard, or the window left while the link was down (said `bye` here,
    // before the window was told the link went, its hot exit's lines were never written).
    let quit = link.quit_written.load(Ordering::SeqCst);
    if !(quit && link.bye_heard.load(Ordering::SeqCst)) {
        keep_aside(link);
        // A `quit` written to a link that dropped unheard is brought there, as is a Stop not delivered yet.
        if quit {
            stop_later(link, true);
        }
        if lock(&link.left).stop.is_some() {
            stops::bring(&link.exe, &link.data, lock(&link.session).as_deref().unwrap_or(""));
        }
    }
    // A session left to go on is for another window to take up from now on.
    *lock(&link.kept) = left::Mine::default();
    link.way.gone();
    link.copies_gone();
}

impl Drop for Link {
    fn drop(&mut self) {
        self.copies_gone();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::rig::*;
    use super::*;
    use crate::remote::tests::{Host, host, write_program};

    /// A host is not trusted: what it says in a session has an end, as what it says before one has.
    #[tokio::test]
    async fn a_line_of_the_host_s_that_never_ends_is_read_no_further() {
        use tokio::io::AsyncBufReadExt;
        let heard = |text: &'static [u8], said: &Arc<Said>| {
            let mut h = Heard::new(text, said.clone());
            h.most = 1024;
            BufReader::new(h).lines()
        };
        let said = Arc::new(Said::new());
        let short: &'static [u8] =
            Box::leak(format!("{}\n{}\n", "a".repeat(900), "b".repeat(1024)).into_bytes().into());
        let mut lines = heard(short, &said);
        assert_eq!(lines.next_line().await.expect("read").map(|l| l.len()), Some(900));
        assert_eq!(lines.next_line().await.expect("read").map(|l| l.len()), Some(1024));
        assert_eq!(lines.next_line().await.expect("its end"), None);
        assert!(!said.much());
        let long: &'static [u8] = Box::leak(format!("{}\n{}", "a".repeat(10), "b".repeat(200_000)).into_bytes().into());
        let mut lines = heard(long, &said);
        let mut got = 0;
        let ended = loop {
            match lines.next_line().await {
                Ok(Some(l)) => got = got.max(l.len()),
                Ok(None) => break false,
                Err(_) => break true,
            }
        };
        assert!(ended && said.much(), "a line of 200,000 bytes was read whole");
        assert!(got <= 1024, "{got}");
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
        // The host's process was asked to stop (its `bye`, which the window did not ask for, does not close it): the
        // window is told the link dropped.
        let lost = until(&mut rx, link_is("lost")).await;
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
    async fn a_silence_while_a_turn_runs_is_waited_through_and_one_at_rest_is_not() {
        let v = ca_core::VERSION;
        for running in [true, false] {
            let h = host();
            let turn = if running { r#"echo '{"type":"turn_start","at":1}'"# } else { ":" };
            installed(
                &h,
                &format!(
                    "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n\
                     echo '{{\"type\":\"remote_hello\",\"protocol\":{PROTOCOL},\"version\":\"{v}\",\"home\":\"/h\"}}'\n\
                     read -r hello || exit 0\n{turn}\nsleep 2\necho '{{\"type\":\"after_the_silence\"}}'\n\
                     while read -r line; do case $line in *'\"type\":\"quit\"'*) exit 0 ;; esac; done\n"
                ),
            );
            let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
            ctx.silent_most = Duration::from_secs(1);
            let (to_ui, mut rx) = broadcast::channel::<String>(256);
            let t = Target::parse("dev@box").expect("t");
            let (send, _, task) =
                remote(Arc::new(ctx), t, Some("/work".into()), None, Start::default(), to_ui, Guards::default());
            let lost = link_is("lost");
            let first = until(&mut rx, |m| lost(m) || m["type"] == "after_the_silence").await;
            assert_eq!(first["type"] == "after_the_silence", running, "{first}");
            send.send((0, json!({"type": "quit"}))).expect("quit");
            tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_key_goes_in_the_hello_to_a_host_named_for_it_and_never_on_a_command_line() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.own.arena = Some(("https://arena.example".into(), "sk-forward-test-only".into(), None));
        // A bare host's name is not this user's link to it.
        ctx.own.send_key = vec!["dev@box".into()];
        let ctx = Arc::new(ctx);
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let another = Target::parse("box").expect("t");
        let to_another = crate::remote_way::Here::new(ctx.own.clone(), another, ctx.data.clone(), to_ui.clone());
        assert!(ctx.our_hello(to_another.hello(&Value::Null), None, false).get("arena").is_none());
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
        assert!(
            e.starts_with(&format!("The host runs Code Arena 0.0.1 (protocol {PROTOCOL}) and the window Code Arena ")),
            "{e}"
        );
        assert!(e.ends_with("Both must be the same version."), "{e}");
        assert_eq!(read(&h, "hellos"), "", "the window said nothing to it");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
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

    /// A host's Code Arena that ends before (`hello`: after) its hello, with the words of `$HOME/words` and a number
    /// that is another each time.
    fn ending(hello: bool) -> String {
        let v = ca_core::VERSION;
        let said = format!(r#"echo '{{"type":"remote_hello","protocol":{PROTOCOL},"version":"{v}","home":"/h"}}'"#);
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n\
             echo run >> \"$HOME/runs\"\n{}\necho \"$(cat \"$HOME/words\") ($$)\" >&2\nexit 1\n",
            if hello { format!("{said}\nread -r hello") } else { String::new() }
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_that_ends_the_same_way_three_times_waits_for_the_person() {
        for hello in [false, true] {
            let h = host();
            installed(&h, &ending(hello));
            let words = |w: &str| std::fs::write(h.home().join("words"), w).expect("words");
            words("the session store: unable to open database file");
            let runs = || read(&h, "runs").lines().count();
            let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
            let (to_ui, mut rx) = broadcast::channel::<String>(256);
            let t = Target::parse("dev@box").expect("t");
            let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
            // Why, from the first time on.
            let lost = until(&mut rx, |v| link_is("lost")(v) || link_is("failed")(v)).await;
            assert_eq!(lost["state"], "lost", "{lost}");
            let has = |v: &Value, w: &str| v["error"].as_str().is_some_and(|e| e.contains(w));
            assert!(has(&lost, "unable to open database file"), "{lost}");
            let failed = until(&mut rx, link_is("failed")).await;
            assert!(has(&failed, "unable to open database file"), "{failed}");
            assert!(has(&failed, "3 times: it is not started again by itself."), "{failed}");
            assert_eq!(runs(), 3);
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(runs(), 3, "it signed in again by itself");
            // Asked by the person: counted anew, and one that ends another way is another end.
            words("no space left");
            send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
            until(&mut rx, |v| link_is("lost")(v) && has(v, "no space left")).await;
            words("the session store: unable to open database file");
            loop {
                // (Its Reconnect: the waits between are not waited out.)
                send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
                if until(&mut rx, |v| link_is("lost")(v) || link_is("failed")(v)).await["state"] == "failed" {
                    break;
                }
            }
            assert_eq!(runs(), 7);
            send.send((0, json!({"type": "quit"}))).expect("quit");
            let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
        }
    }

    #[test]
    fn a_host_that_cannot_be_reached_is_tried_for_ever_and_starts_no_count_anew() {
        let mut ends = Ends::default();
        let failed = |e: &str| Failed::new(Why::Other, e);
        let ended = |e: &str| Err(Down::Ended(failed(e)));
        for _ in 0..50 {
            assert!(matches!(ends.counted(Err(Down::Retry(failed("refused")))), Err(Down::Retry(_))));
        }
        assert!(matches!(ends.counted(ended("killed 12")), Err(Down::Ended(_))));
        assert!(matches!(ends.counted(ended("killed 13")), Err(Down::Ended(_))));
        assert!(matches!(ends.counted(Err(Down::Retry(failed("refused")))), Err(Down::Retry(_))));
        assert!(
            matches!(ends.counted(ended("killed 14")), Err(Down::Wait(f)) if f.text.starts_with("killed 14. It ended"))
        );
        // A link that was up a while: what happened before it is over.
        assert!(matches!(ends.counted(ended("killed 1")), Err(Down::Ended(_))));
        assert!(matches!(ends.counted(ended("killed 2")), Err(Down::Ended(_))));
        assert!(ends.counted(Ok(())).is_ok());
        assert!(matches!(ends.counted(ended("killed 3")), Err(Down::Ended(_))));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn while_the_link_is_down_a_save_is_refused_with_words_and_hot_exit_s_texts_wait_for_the_next_link() {
        let h = host();
        // The host goes down as its first run drops the link: the link stays down.
        let first_drop = "{ echo '{\"type\":\"bye\"}'; exit 0; }";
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
        // Another request is refused as the driver refuses one it does not take: what waits on it lets go.
        send.send((0, json!({"type": "compact", "key": "c1"}))).expect("compact");
        let refused = until(&mut rx, |v| v["type"] == "refused").await;
        assert_eq!((refused["of"].as_str(), refused["key"].as_str()), (Some("compact"), Some("c1")), "{refused}");
        assert!(refused["reason"].as_str().is_some_and(|r| r.contains("The link to dev@box is down")), "{refused}");
        assert_eq!(refused["down"], true, "{refused}");
        // The Explorer's and Source Control's are answered in their own replies' shape, which say it where it is
        // seen; what Source Control shows is refused with no words.
        let asked = [
            (
                json!({"type": "rename", "path": "a.rs", "to": "b.rs"}),
                json!({"type": "renamed", "path": "a.rs", "to": "b.rs"}),
            ),
            (
                json!({"type": "create", "path": "n.rs", "dir": false}),
                json!({"type": "created", "path": "n.rs", "dir": false}),
            ),
            (json!({"type": "delete", "path": "z.rs"}), json!({"type": "deleted", "path": "z.rs"})),
            (
                json!({"type": "copy", "path": "a.rs", "to": "d/a.rs"}),
                json!({"type": "copied", "path": "a.rs", "asked": "d/a.rs"}),
            ),
            (
                json!({"type": "restore_deleted", "kept": "/k/1", "to": "z.rs"}),
                json!({"type": "restored", "kept": "/k/1", "to": "z.rs"}),
            ),
            (
                json!({"type": "git_push", "repo": "", "key": "p1"}),
                json!({"type": "git_failed", "repo": "", "of": "git_push", "key": "p1"}),
            ),
            (json!({"type": "git_commit", "repo": "", "message": "Fix"}), json!({"type": "git_committed", "repo": ""})),
            (json!({"type": "git_status", "repo": ""}), json!({"type": "refused", "of": "git_status", "down": true})),
            (
                json!({"type": "inline_edit", "id": "w-1", "path": "a.rs", "text": "a\n", "instruction": "shout"}),
                json!({"type": "refused", "of": "inline_edit", "id": "w-1", "path": "a.rs", "down": true}),
            ),
            (
                json!({"type": "git_fetch", "repo": "", "auto": true}),
                json!({"type": "git_done", "repo": "", "op": "git_fetch", "ok": false, "auto": true}),
            ),
        ];
        for (ask, reply) in asked {
            send.send((0, ask.clone())).expect("ask");
            let mut got = until(&mut rx, |v| v["type"] == reply["type"]).await;
            let words = got.as_object_mut().and_then(|o| o.remove("error").or_else(|| o.remove("reason")));
            assert!(words.is_some_and(|w| w.as_str().is_some_and(|w| w.contains("link to dev@box is down"))), "{ask}");
            assert_eq!(got, reply, "{ask}");
        }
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
    async fn a_window_whose_session_another_window_took_up_waits_for_the_person() {
        let h = host();
        // The driver is stopped by a take-over: it says so, then ends as `quit` ends it.
        let refused = format!("{{\"type\":\"remote_refused\",\"error\":\"{}\"}}", crate::remote_face::TAKEN_UP);
        let text = driver_saying(ca_core::VERSION, &[&refused]).replace("\"$(wc -l < \"$HOME/runs\")\" -gt 1", "1 = 2");
        assert_ne!(text, driver_saying(ca_core::VERSION, &[&refused]));
        installed(&h, &text);
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        // It is not connected again by itself: that would take the session back from the other window, which would
        // take it back in turn.
        let failed = until(&mut rx, |v| {
            assert!(!link_is("lost")(v) && !link_is("connecting")(v), "it connects again by itself: {v}");
            link_is("failed")(v)
        })
        .await;
        assert_eq!(failed["error"], crate::remote_face::TAKEN_UP);
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(read(&h, "runs").lines().count(), 1, "no run since");
        // The person's Reconnect takes it back.
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("connecting")).await;
        waited(&h, "runs", "--resume s1");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_the_host_never_said_it_took_goes_back_to_the_box_when_the_link_drops() {
        let h = host();
        // It says it took each message (its `user`, by its key), and drops the link at the one that says "drop",
        // before it says it took it; the host is down from then on. A command (`/clear`) it runs says nothing back.
        let body = "case $line in *'\"text\":\"drop\"'*) touch \"$HOME/../down\"; exit 0 ;; \
                    *'\"text\":\"/'*) continue ;; esac\n\
                    k=$(printf '%s' \"$line\" | sed -n 's/.*\"key\":\"\\([^\"]*\\)\".*/\\1/p')\n\
                    [ -n \"$k\" ] && printf '{\"type\":\"user\",\"key\":\"%s\"}\\n' \"$k\"";
        installed(&h, &driver_doing(body));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "send", "text": "taken", "key": "w-1"}))).expect("send");
        assert_eq!(until(&mut rx, |v| v["type"] == "user").await["key"], "w-1");
        send.send((0, json!({"type": "send", "text": "/clear", "key": "w-c"}))).expect("send");
        waited(&h, "got", "/clear");
        // Only the message: the command was run, though nothing said so.
        send.send((0, json!({"type": "send", "text": "drop", "key": "w-2"}))).expect("send");
        let back = until(&mut rx, |v| v["type"] == "refused" || link_is("lost")(v)).await;
        assert_eq!(
            (back["type"].as_str(), back["of"].as_str(), back["key"].as_str()),
            (Some("refused"), Some("send"), Some("w-2"))
        );
        until(&mut rx, link_is("lost")).await;
        // While the link is down, one goes back at once.
        send.send((0, json!({"type": "send", "text": "while down", "key": "w-3"}))).expect("send");
        let back = until(&mut rx, |v| v["type"] == "refused").await;
        assert_eq!(back["key"], "w-3");
        assert!(back["reason"].as_str().is_some_and(|r| r.contains("is down")), "{back}");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_queued_behind_a_turn_and_not_read_yet_goes_back_to_the_box_when_the_link_drops() {
        let h = host();
        // It queues each message (`queued`, numbered) as a running turn would; at the second, the turn reads the
        // first (`took_in`). It drops the link at "drop", the host down from then on.
        let body = "k=$(printf '%s' \"$line\" | sed -n 's/.*\"key\":\"\\([^\"]*\\)\".*/\\1/p')\n\
                    case $line in *'\"text\":\"drop\"'*) touch \"$HOME/../down\"; exit 0 ;; \
                    *'\"text\":\"q'* | *'\"text\":\"/'*) n=$((${n:-0} + 1)); \
                    printf '{\"type\":\"queued\",\"key\":\"%s\",\"id\":%s,\"text\":\"q\"}\\n' \"$k\" \"$n\"; \
                    [ \"$n\" = 2 ] && printf '{\"type\":\"took_in\",\"id\":1,\"q\":1,\"text\":\"q\"}\\n'; \
                    [ \"$n\" = 3 ] && printf '{\"type\":\"took\",\"key\":\"%s\"}\\n' \"$k\" ;; esac";
        installed(&h, &driver_doing(body));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "send", "text": "q-read", "key": "w-1"}))).expect("send");
        assert_eq!(until(&mut rx, |v| v["type"] == "queued").await["key"], "w-1");
        // A command waits for the turn's end the same way.
        send.send((0, json!({"type": "send", "text": "/explain", "key": "w-2"}))).expect("send");
        assert_eq!(until(&mut rx, |v| v["type"] == "queued").await["key"], "w-2");
        until(&mut rx, |v| v["type"] == "took_in").await;
        // One that waited, run as a command once the turn ended (`took` by its key).
        send.send((0, json!({"type": "send", "text": "/ran", "key": "w-r"}))).expect("send");
        assert_eq!(until(&mut rx, |v| v["type"] == "took").await["key"], "w-r");
        send.send((0, json!({"type": "send", "text": "drop", "key": "w-3"}))).expect("send");
        let mut back = Vec::new();
        loop {
            let v = until(&mut rx, |v| v["type"] == "refused" || link_is("lost")(v)).await;
            if v["type"] != "refused" {
                break;
            }
            back.push(v["key"].as_str().unwrap_or("").to_string());
        }
        // The ones the turn read or ran are the session's; the one still waiting goes back, before the one never
        // taken.
        assert_eq!(back, ["w-2", "w-3"]);
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    /// A host's Code Arena whose sessions go on without their link: its run N says what `say.N` has (after the two
    /// hellos), keeps the window's lines in `got.N`, and drops the link at one that has "drop".
    const HOLDS: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 'code-arena VERSION'; exit 0; }
echo "$*" >> "$HOME/runs"
n=$(wc -l < "$HOME/runs" | tr -d ' ')
echo '{"type":"remote_hello","protocol":PROTOCOL,"version":"VERSION","home":"/h","holds":true}'
read -r hello || exit 0
echo "$hello" >> "$HOME/hellos"
cat "$HOME/say.$n"
while read -r line; do
  echo "$line" >> "$HOME/got.$n"
  case $line in *drop*) exit 0 ;; *'"type":"quit"'*) echo '{"type":"bye"}'; exit 0 ;; esac
done
"#;

    /// The lines of a host's run: how the session stands, and the session as it is.
    fn says(h: &Host, run: usize, session: Value, state: Value) {
        let mut said = json!({"type": "remote_session", "attached": false, "key": "k-1", "keeps_min": 60, "took": []});
        let mut now = json!({"type": "state", "session": "s1", "folder": "/work/app", "mode": "ask", "running": false});
        for (into, from) in [(&mut said, session), (&mut now, state)] {
            for (k, v) in from.as_object().into_iter().flatten() {
                into[k] = v.clone();
            }
        }
        let text = format!("{}\n{said}\n{now}\n{}\n", json!({"type": "alive"}), json!({"type": "tasks", "jobs": []}));
        std::fs::write(h.home().join(format!("say.{run}")), text).expect("say");
    }

    /// A window on a host whose sessions go on, a turn of its session running (since 7) and a terminal open.
    struct Window {
        h: Host,
        data: PathBuf,
        send: mpsc::UnboundedSender<(u64, Value)>,
        rx: broadcast::Receiver<String>,
        link: Arc<Link>,
        task: tokio::task::JoinHandle<()>,
        /// What it was told until its session was shown.
        told: Vec<Value>,
    }

    impl Window {
        async fn new() -> Window {
            Window::with(|_| {}).await
        }

        async fn with(set: impl FnOnce(&mut Ctx)) -> Window {
            Window::on(host(), None, set).await
        }

        /// A window on `h`, with the session `resume`; a host that is new to the test's windows says its first lines.
        async fn on(h: Host, resume: Option<String>, set: impl FnOnce(&mut Ctx)) -> Window {
            if read(&h, "runs").is_empty() {
                let text = HOLDS.replace("VERSION", ca_core::VERSION).replace("PROTOCOL", &PROTOCOL.to_string());
                installed(&h, &text);
                says(&h, 1, json!({}), json!({"running": true, "turn_started_at": 7}));
            }
            let data = h.dir.path().join("data");
            let mut ctx = Ctx::for_test(&data, h.ssh.clone(), vec![]);
            set(&mut ctx);
            // What it starts as it goes says so.
            ctx.program = h.dir.path().join("this-program");
            write_program(&ctx.program, &format!("#!/bin/sh\necho \"$*\" >> '{}/started'\n", h.home().display()));
            let (to_ui, mut rx) = broadcast::channel::<String>(256);
            let t = Target::parse("dev@box").expect("t");
            let (send, link, task) = remote(Arc::new(ctx), t, None, resume, Start::default(), to_ui, Guards::default());
            let mut told = Vec::new();
            while told.last().is_none_or(|v: &Value| v["type"] != "tasks") {
                told.push(until(&mut rx, |_| true).await);
            }
            assert!(told.iter().any(link_is("up")), "{told:?}");
            let w = Window { h, data, send, rx, link, task, told };
            w.say(json!({"type": "term_open", "id": 3, "cols": 80, "rows": 24}));
            w
        }

        fn say(&self, v: Value) {
            self.send.send((0, v)).expect("send");
        }

        /// The link drops as the host reads this message (`key`), and the host is not reached until it is [`up`]; all
        /// that was said until the window was told so.
        ///
        /// [`up`]: Window::up
        async fn drop_at(&mut self, key: &str) -> Vec<Value> {
            std::fs::write(self.h.down(), "").expect("down");
            self.say(json!({"type": "send", "text": "drop", "key": key}));
            self.all_until(link_is("lost")).await
        }

        async fn all_until(&mut self, is: impl Fn(&Value) -> bool) -> Vec<Value> {
            let mut all = Vec::new();
            loop {
                all.push(until(&mut self.rx, |_| true).await);
                if all.last().is_some_and(&is) {
                    return all;
                }
            }
        }

        /// The host is reached again, by the window's next try.
        fn up(&self) {
            std::fs::remove_file(self.h.down()).expect("up");
            self.say(json!({"type": "remote_reconnect"}));
        }

        /// Connected again: all said until the session is shown, and a notice or a message's `took` or `refused` that
        /// follows it.
        async fn back(&mut self) -> Vec<Value> {
            self.up();
            self.all_until(|v| v["type"] == "notice").await
        }

        fn stop_file(&self) -> Option<PathBuf> {
            let all = std::fs::read_dir(self.data.join("remote-kept")).into_iter().flatten().flatten();
            all.map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "stop"))
        }

        async fn leave(self) -> Host {
            tokio::time::timeout(Duration::from_secs(60), gone(&self.link, &self.send, self.task))
                .await
                .expect("it goes");
            self.h
        }
    }

    fn kinds<'a>(all: &'a [Value], kind: &'a str) -> Vec<&'a Value> {
        all.iter().filter(|v| v["type"] == kind).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_goes_on_is_taken_up_with_its_key_its_terminals_and_what_it_read_meanwhile() {
        let mut w = Window::new().await;
        assert!(read(&w.h, "hellos").contains("\"holds\":true") && !read(&w.h, "hellos").contains("attach"));
        w.say(json!({"type": "mode", "mode": "plan"}));
        w.say(json!({"type": "send", "text": "hello", "key": "w-1"}));
        let dropped = w.drop_at("w-2").await;
        // Nothing is said of the terminal and the messages: the next link knows.
        assert!(kinds(&dropped, "term_exit").is_empty() && kinds(&dropped, "refused").is_empty(), "{dropped:?}");
        let lost = dropped.last().expect("lost");
        assert_eq!(lost["keeps_min"], 60, "the turn goes on there: {lost}");
        // The turn ended meanwhile; the host read the first message and not the second.
        says(&w.h, 2, json!({"attached": true, "took": ["w-1"]}), json!({}));
        let back = w.back().await;
        assert_eq!(kinds(&back, "refused").len(), 1, "{back:?}");
        let refused = kinds(&back, "refused")[0];
        assert_eq!((&refused["of"], &refused["key"]), (&json!("send"), &json!("w-2")));
        assert_eq!(kinds(&back, "took").iter().map(|v| &v["key"]).collect::<Vec<_>>(), ["w-1"]);
        assert!(kinds(&back, "term_exit").is_empty(), "{back:?}");
        let notice = kinds(&back, "notice")[0]["text"].as_str().expect("text");
        assert!(notice.starts_with("While the link was down (") && notice.ends_with(") the turn went on and ended."));
        let hellos = waited(&w.h, "hellos", "attach");
        let second: Value = serde_json::from_str(hellos.lines().nth(1).expect("a second")).expect("json");
        assert_eq!(second["attach"], json!({"key": "k-1", "stop": null}));
        // The mode chosen as the link dropped, which the host never showed, is said again before anything else.
        let got = waited(&w.h, "got.2", "mode");
        assert_eq!(got.lines().next(), Some(r#"{"type":"mode","mode":"plan"}"#), "{got}");
        w.leave().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_ended_without_its_link_says_how_and_gives_back_what_it_never_read() {
        let mut w = Window::new().await;
        w.say(json!({"type": "send", "text": "hello", "key": "w-1"}));
        w.drop_at("w-2").await;
        let hour = 3_600_000;
        let ended = json!({"key": "k-2", "took": ["w-1"], "ended": "limit", "from": hour, "to": 2 * hour});
        says(&w.h, 2, ended, json!({}));
        let back = w.back().await;
        assert_eq!(kinds(&back, "term_exit").iter().map(|v| &v["id"]).collect::<Vec<_>>(), [3]);
        assert_eq!(kinds(&back, "refused").iter().map(|v| &v["key"]).collect::<Vec<_>>(), ["w-2"]);
        assert_eq!(kinds(&back, "took").iter().map(|v| &v["key"]).collect::<Vec<_>>(), ["w-1"]);
        let words = "The host ended the session after 60 minutes without a link.";
        assert_eq!(kinds(&back, "notice")[0]["text"], words);
        // Its new driver has a key of its own; no turn runs, so nothing is said to go on at the next drop.
        let lost = w.drop_at("w-3").await;
        assert!(lost.last().expect("lost")["keeps_min"].is_null(), "{lost:?}");
        says(&w.h, 3, json!({"attached": true, "key": "k-2"}), json!({}));
        w.up();
        waited(&w.h, "hellos", "k-2");
        w.leave().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_left_no_word_of_its_end_gives_the_messages_back_as_ones_it_may_have_read() {
        let mut w = Window::new().await;
        w.say(json!({"type": "send", "text": "hello", "key": "w-1"}));
        w.drop_at("w-2").await;
        // Its process was killed: the one that takes its place knows nothing of what it read.
        says(&w.h, 2, json!({"key": "k-2"}), json!({}));
        w.up();
        let back = w.all_until(|v| v["type"] == "tasks").await;
        let refused = kinds(&back, "refused");
        assert_eq!(refused.iter().map(|v| &v["key"]).collect::<Vec<_>>(), ["w-1", "w-2"], "{back:?}");
        let words = "The link to dev@box dropped, and its session ended there. It may have read this.";
        assert!(refused.iter().all(|v| v["reason"] == words), "{refused:?}");
        assert_eq!(kinds(&back, "term_exit").len(), 1, "{back:?}");
        w.leave().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_whose_window_crashed_is_offered_to_the_next_on_its_host_and_taken_up_with_its_key() {
        let w = Window::new().await;
        // It crashed: nothing more is done, and the system lets go what it held.
        w.task.abort();
        *lock(&w.link.kept) = left::Mine::default();
        let (h, data) = (w.h, w.data);
        assert_eq!(left::on(&data, "dev@box").len(), 1);
        // Another window on the host is told of it, and takes nothing up.
        says(&h, 2, json!({"key": "k-2"}), json!({"session": "s2"}));
        let other = Window::on(h, None, |_| {}).await;
        let offered = kinds(&other.told, "remote_left");
        assert_eq!(offered.len(), 1, "{:?}", other.told);
        let items = json!([{"folder": "/work/app", "session": "s1"}]);
        assert_eq!((&offered[0]["host"], &offered[0]["items"]), (&json!("dev@box"), &items));
        assert_eq!(read(&other.h, "hellos").matches("attach").count(), 0);
        // Its Open starts a window with that folder and session, which the command line takes as said.
        let open = json!({"type": "remote_open", "host": "dev@box", "folder": "/work/app", "session": "s1"});
        other.say(open);
        let started = waited(&other.h, "started", "\n");
        assert_eq!(started, "ide --ssh dev@box -C /work/app --resume=s1\n");
        let words = std::iter::once("code-arena").chain(started.split_whitespace());
        let cli = <crate::Cli as clap::Parser>::try_parse_from(words).expect("a command line");
        assert_eq!((cli.resume.as_deref(), cli.cwd), (Some("s1"), Some(PathBuf::from("/work/app"))));
        assert!(matches!(cli.command, Some(crate::Command::Ide { ssh: Some(h), .. }) if h == "dev@box"));
        let h = other.leave().await;
        assert_eq!(left::on(&data, "dev@box").len(), 1, "its own ended with it, and the other is still there");
        // One opened with that session shows the key, and is not told of it.
        says(&h, 3, json!({"attached": true}), json!({"running": true, "turn_started_at": 7}));
        let w = Window::on(h, Some("s1".into()), |_| {}).await;
        assert!(w.told.iter().all(|v| v["type"] != "remote_left"), "{:?}", w.told);
        let hellos = read(&w.h, "hellos");
        assert!(hellos.lines().last().is_some_and(|l| l.contains(r#""attach":{"key":"k-1","stop":null}"#)), "{hellos}");
        assert_eq!(left::on(&data, "dev@box"), [], "it is this window's");
        // It crashed too. One that goes on with the latest session of the folder has that one, so it is not offered.
        w.task.abort();
        *lock(&w.link.kept) = left::Mine::default();
        let h = w.h;
        assert_eq!(left::on(&data, "dev@box").len(), 1);
        says(&h, 4, json!({"key": "k-4"}), json!({}));
        let w = Window::on(h, None, |_| {}).await;
        assert!(w.told.iter().all(|v| v["type"] != "remote_left"), "{:?}", w.told);
        let _h = w.leave().await;
        assert_eq!(std::fs::read_dir(data.join("remote-kept")).expect("dir").count(), 0, "it ended with its window");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn of_two_windows_opened_with_a_session_that_was_left_one_shows_its_key() {
        let h = host();
        // No link is made: what each would show is asked.
        std::fs::write(h.down(), "").expect("down");
        let data = h.dir.path().join("data");
        let mut gone = left::Mine::default();
        let until = stops::now() + 3_600_000;
        let kept = left::Kept { host: "dev@box".into(), folder: None, session: "s1".into(), key: "k-1".into(), until };
        gone.keep(&data, kept);
        drop(gone);
        let open = || {
            let ctx = Arc::new(Ctx::for_test(&data, h.ssh.clone(), vec![]));
            let (to_ui, rx) = broadcast::channel::<String>(256);
            let t = Target::parse("dev@box").expect("t");
            let (send, link, task) =
                remote(ctx, t, None, Some("s1".into()), Start::default(), to_ui, Guards::default());
            (send, link, task, rx)
        };
        let (first, second) = (open(), open());
        let keys = [&first, &second].map(|w| lock(&w.1.left).key.clone());
        // Both with it would take the session from each other, link after link.
        assert_eq!(keys, [Some("k-1".to_string()), None]);
        first.2.abort();
        second.2.abort();
        // The first is no more (the system lets go what it held): its key is the next window's.
        *lock(&first.1.kept) = left::Mine::default();
        let third = open();
        assert_eq!(lock(&third.1.left).key.as_deref(), Some("k-1"));
        third.2.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_left_to_go_on_by_exit_is_kept_for_a_later_window_and_one_told_to_stop_is_not() {
        for (stops, kept) in [(false, 1), (true, 0)] {
            let mut w = Window::new().await;
            w.drop_at("w-1").await;
            if stops {
                w.say(json!({"type": "remote_stop"}));
            }
            let data = w.data.clone();
            let _h = w.leave().await;
            assert_eq!(left::on(&data, "dev@box").len(), kept);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_silence_in_a_turn_that_goes_on_there_is_a_drop_as_soon_as_one_at_rest_is() {
        // The host of these tests says nothing by itself.
        let mut w = Window::with(|c| c.silent_most = Duration::from_secs(1)).await;
        let lost = until(&mut w.rx, link_is("lost")).await;
        assert!(lost["error"].as_str().is_some_and(|e| e.contains("said nothing for 1 s")), "{lost}");
        assert_eq!(lost["keeps_min"], 60, "{lost}");
        w.leave().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_made_by_itself_says_so_and_waits_for_the_person_when_another_window_has_the_session() {
        let mut w = Window::new().await;
        let taken = json!({"type": "remote_refused", "error": crate::remote_face::TAKEN_UP});
        std::fs::write(w.h.home().join("say.2"), format!("{taken}\n")).expect("say");
        says(&w.h, 3, json!({}), json!({}));
        w.drop_at("w-1").await;
        // Reached by the window's own next try.
        std::fs::remove_file(w.h.down()).expect("up");
        let failed = until(&mut w.rx, link_is("failed")).await;
        assert_eq!(failed["error"], crate::remote_face::TAKEN_UP);
        assert!(failed["keeps_min"].is_null(), "what goes on there is the other window's: {failed}");
        w.say(json!({"type": "remote_reconnect"}));
        until(&mut w.rx, link_is("up")).await;
        let hellos = read(&w.h, "hellos");
        let by_itself = |l: &str| serde_json::from_str::<Value>(l).expect("json")["by_itself"].clone();
        assert_eq!(hellos.lines().map(by_itself).collect::<Vec<_>>(), [Value::Null, json!(true), Value::Null]);
        w.leave().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_pressed_while_the_link_is_down_is_sent_with_the_next_one_for_that_turn() {
        use std::os::unix::fs::PermissionsExt;
        let mut w = Window::new().await;
        w.drop_at("w-1").await;
        w.say(json!({"type": "stop"}));
        let said = until(&mut w.rx, |v| v["type"] == "refused").await;
        assert_eq!((&said["of"], &said["reason"]), (&json!("stop"), &json!("Stop is sent once the link is back.")));
        let kept = w.stop_file().expect("kept");
        assert_eq!(std::fs::metadata(&kept).expect("file").permissions().mode() & 0o777, 0o600);
        says(&w.h, 2, json!({"attached": true, "took": ["w-1"]}), json!({}));
        w.up();
        let hellos = waited(&w.h, "hellos", "attach");
        assert!(hellos.contains(r#""attach":{"key":"k-1","stop":7}"#), "{hellos}");
        until(&mut w.rx, |v| v["type"] == "tasks").await;
        assert_eq!(w.stop_file(), None, "the host has it");
        let h = w.leave().await;
        assert_eq!(read(&h, "started"), "");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_window_that_closes_while_the_link_is_down_leaves_the_session_or_has_it_stopped() {
        for stops in [false, true] {
            let mut w = Window::new().await;
            w.drop_at("w-1").await;
            // No try is made by itself from here on, and the host would answer one.
            std::fs::write(w.h.deny(), "").expect("deny");
            std::fs::remove_file(w.h.down()).expect("up");
            until(&mut w.rx, link_is("failed")).await;
            std::fs::remove_file(w.h.deny()).expect("up");
            if stops {
                w.say(json!({"type": "remote_stop"}));
            }
            let h = w.leave().await;
            // No link was made to end it.
            assert_eq!(read(&h, "runs").lines().count(), 1);
            if stops {
                assert_eq!(waited(&h, "started", "\n"), "sessions --stop s1\n");
            } else {
                assert_eq!(read(&h, "started"), "");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stop_kept_for_a_host_that_is_down_is_brought_there_once_it_answers() {
        let mut w = Window::new().await;
        w.drop_at("w-1").await;
        w.say(json!({"type": "remote_stop"}));
        w.say(json!({"type": "stop"}));
        until(&mut w.rx, |v| v["type"] == "refused").await;
        let data = w.data.clone();
        let h = w.leave().await;
        let kept = stops::find(&data, "s1").expect("kept");
        assert_eq!((kept.1.stop, kept.1.end), (Some(7), true));
        let ssh = h.ssh.clone();
        let tries = || h.runs().lines().filter(|l| l.contains("s1")).count();
        let before = tries();
        let brought = tokio::spawn(async move { stops::deliver(&ssh, kept).await });
        // It was tried, in vain.
        let end = std::time::Instant::now() + Duration::from_secs(30);
        while tries() == before {
            assert!(std::time::Instant::now() < end, "never tried");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(stops::find(&data, "s1").is_some());
        let said = json!({"type": "remote_session", "attached": false, "stopped": true});
        std::fs::write(h.home().join("say.2"), format!("{said}\n")).expect("say");
        std::fs::remove_file(h.down()).expect("up");
        let came = tokio::time::timeout(Duration::from_secs(60), brought).await.expect("in time").expect("task");
        assert_eq!(came.as_deref(), Ok("The Stop has reached dev@box."));
        let hellos = read(&h, "hellos");
        assert!(hellos.contains(r#""attach":{"key":"k-1","stop":7,"end":true,"only":true}"#), "{hellos}");
        assert!(stops::find(&data, "s1").is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_that_says_nothing_for_too_long_is_taken_as_dropped_whatever_ssh_says() {
        let h = host();
        // It hears the window and never says a word (a link that died unheard, through a connection ssh shares
        // with another, whose keep-alive is not this link's).
        installed(&h, &driver_doing(":"));
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.silent_most = Duration::from_secs(2);
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(Arc::new(ctx), t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "send", "text": "unheard", "key": "w-1"}))).expect("send");
        waited(&h, "got", "unheard");
        let back = until(&mut rx, |v| v["type"] == "refused" || link_is("lost")(v)).await;
        assert_eq!((back["type"].as_str(), back["key"].as_str()), (Some("refused"), Some("w-1")), "{back}");
        let lost = until(&mut rx, link_is("lost")).await;
        assert!(lost["error"].as_str().is_some_and(|e| e.contains("said nothing")), "{lost}");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_up_a_while_that_falls_silent_is_made_again_at_once_each_time_it_does() {
        let h = host();
        installed(&h, &driver_doing(":"));
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.silent_most = Duration::from_secs(2);
        // Each link was up longer than a short one.
        ctx.short_link = Duration::ZERO;
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(Arc::new(ctx), t, None, None, Start::default(), to_ui, Guards::default());
        for _ in 0..3 {
            until(&mut rx, link_is("up")).await;
            let lost = until(&mut rx, link_is("lost")).await;
            assert!(lost["error"].as_str().is_some_and(|e| e.contains("said nothing")), "{lost}");
            // Not a link that failed to come up: no wait, and none longer the next time.
            assert_eq!(lost["retry_in"], 0, "{lost}");
        }
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_save_the_host_never_answered_is_answered_at_the_drop_and_one_it_answered_is_not() {
        let h = host();
        // It answers the save of a.rs (naming it as it shows it), and drops the link at the save of b.rs before it
        // says anything of it.
        let body = r#"case $line in *'a.rs"'*) echo '{"type":"saved","path":"a.rs","modified":1}' ;;
                      *'"type":"save"'*) exit 0 ;; esac"#;
        installed(&h, &driver_doing(body));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "save", "path": "./a.rs", "text": "a"}))).expect("save");
        let saved = until(&mut rx, |v| v["type"] == "saved").await;
        assert_eq!((saved["path"].as_str(), saved["error"].is_null()), (Some("a.rs"), true), "{saved}");
        send.send((0, json!({"type": "save", "path": "b.rs", "text": "b"}))).expect("save");
        let saved = until(&mut rx, |v| v["type"] == "saved").await;
        assert_eq!(saved["path"], "b.rs", "{saved}");
        let e = saved["error"].as_str().unwrap_or("");
        assert!(e.contains("the link to dev@box dropped before it said it was saved"), "{saved}");
        until(&mut rx, link_is("lost")).await;
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_save_whose_answer_the_host_fell_behind_on_does_not_make_a_later_answered_one_said_failed() {
        let h = host();
        // Its `saved` of a.rs is lost (it says `behind` in its place), it answers b.rs, and drops at c.rs.
        let body = r#"case $line in *'a.rs"'*) echo '{"type":"behind"}' ;;
                      *'b.rs"'*) echo '{"type":"saved","path":"b.rs","modified":1}' ;;
                      *'"type":"save"'*) exit 0 ;; esac"#;
        installed(&h, &driver_doing(body));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "save", "path": "a.rs", "text": "a"}))).expect("save");
        until(&mut rx, |v| v["type"] == "behind").await;
        send.send((0, json!({"type": "save", "path": "b.rs", "text": "b"}))).expect("save");
        let saved = until(&mut rx, |v| v["type"] == "saved").await;
        assert_eq!((saved["path"].as_str(), saved["error"].is_null()), (Some("b.rs"), true), "{saved}");
        send.send((0, json!({"type": "save", "path": "c.rs", "text": "c"}))).expect("save");
        let mut failed = Vec::new();
        loop {
            let v = until(&mut rx, |v| v["type"] == "saved" || link_is("lost")(v)).await;
            if v["type"] != "saved" {
                break;
            }
            failed.push(v["path"].clone());
        }
        assert_eq!(failed, [json!("c.rs")], "only the save the host never answered is said failed");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hot_exit_s_texts_are_kept_here_when_the_window_leaves_before_its_quit_reached_the_host() {
        let h = host();
        // The host goes down as its first run drops the link: the link stays down.
        let first_drop = "{ echo '{\"type\":\"bye\"}'; exit 0; }";
        installed(&h, &driver(ca_core::VERSION).replace(first_drop, "{ touch \"$HOME/../down\"; exit 0; }"));
        let data = h.dir.path().join("data");
        let ctx = Arc::new(Ctx::for_test(&data, h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t.clone(), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, link_is("lost")).await;
        // Another window on the folder kept its own here meanwhile: one of a file this one says nothing of, and one
        // of a file this one has newer.
        let file = kept_file(&data, &t, "/work/app");
        let earlier = [
            json!({"type": "backup", "path": "b.rs", "text": "the other's"}).to_string(),
            json!({"type": "backup", "path": "a.rs", "text": "older"}).to_string(),
        ];
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, serde_json::to_string(&earlier).expect("json")).expect("kept");
        // Hot exit's text said as the window left, while the window did not know yet the link was down.
        send.send((0, json!({"type": "backup", "path": "a.rs", "text": "unsaved"}))).expect("backup");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        until(&mut rx, |v| v["type"] == "bye").await;
        gone(&link, &send, task).await;
        let kept = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(kept.contains("unsaved"), "hot exit's text is lost: {kept:?}");
        assert!(kept.contains("the other's"), "the other window's text is lost: {kept:?}");
        assert!(!kept.contains("older"), "{kept:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hot_exit_s_texts_reach_the_next_link_and_a_window_its_host_never_answered_keeps_them_for_the_next() {
        let h = host();
        // It drops the link at a backup while `drop` is there (before or after it took it: the window cannot tell),
        // and ends at `quit` without a `bye` (the link died unheard).
        let body = "case $line in *'\"type\":\"quit\"'*) exit 0 ;; \
                    *'\"type\":\"backup\"'*) [ -e \"$HOME/drop\" ] && { rm -f \"$HOME/drop\"; exit 0; } ;; esac";
        installed(&h, &driver_doing(body));
        std::fs::write(h.home().join("drop"), "").expect("drop");
        let data = h.dir.path().join("data");
        let ctx = Arc::new(Ctx::for_test(&data, h.ssh.clone(), vec![]));
        let backups = || read(&h, "got").lines().filter(|l| l.contains("\"backup\"")).count();
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx.clone(), t.clone(), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        send.send((0, json!({"type": "backup", "path": "a.rs", "text": "mine"}))).expect("backup");
        until(&mut rx, link_is("lost")).await;
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        // Said again on the next link: the one before may have dropped with it unheard.
        waited_for(|| backups() == 2, "the backup said again");
        // Exit: the host never answers its `quit`.
        send.send((0, json!({"type": "quit"}))).expect("quit");
        gone(&link, &send, task).await;
        let kept = kept_file(&data, &t, "/work/app");
        assert!(kept.exists(), "hot exit's texts are kept here");
        // The next window on that folder says them to its host before the window asks for them, and lets them go.
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        waited_for(|| backups() == 3, "the kept backup said to the next window's host");
        assert!(read(&h, "got").lines().filter(|l| l.contains("\"backup\"")).all(|l| l.contains("\"mine\"")));
        assert!(!kept.exists(), "let go once said");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hot_exit_s_texts_of_one_folder_are_not_said_to_another() {
        let h = host();
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, _rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        follow(&link, &json!({"type": "state", "folder": "/work/a"}).to_string());
        lock(&link.hot).insert("src/main.rs".into(), "{}".into());
        follow(&link, &json!({"type": "state", "folder": "/work/a"}).to_string());
        assert_eq!(lock(&link.hot).len(), 1, "the same folder keeps them");
        // Open Folder in the window: the session is on another folder now.
        follow(&link, &json!({"type": "state", "folder": "/work/b"}).to_string());
        assert!(lock(&link.hot).is_empty());
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[test]
    fn a_host_s_update_offer_is_not_this_window_s() {
        // The host is updated from this computer: what it says of updates would offer what this window refuses.
        for kind in ["update_checked", "update_progress", "update_done"] {
            assert!(window_s_own(&json!({"type": kind, "available": true}).to_string()), "{kind}");
        }
        assert!(!window_s_own(&json!({"type": "state", "update": {"available": false}}).to_string()));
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

    #[test]
    fn two_windows_may_choose_a_folder_at_once_and_the_second_on_the_same_one_raises_the_first() {
        use crate::instance::{Heard, Verb};
        let data = tempfile::tempdir().expect("data");
        let t = Target::parse("dev@box").expect("t");
        let (tx, shown) = std::sync::mpsc::channel();
        let heard: Heard = Arc::new(move |v| tx.send(v).unwrap_or(()));
        let none: Heard = Arc::new(|_| {});
        let run = |heard: Heard| match guard_later(data.path(), &t, heard) {
            Guarded::Run { guards, .. } => guards,
            Guarded::Shown => panic!("one that has no folder yet is nobody's"),
        };
        let (first, second) = (run(heard), run(none));
        assert!(first.keys_held().is_empty() && second.keys_held().is_empty());
        let app = claim_key(&t, Some("/srv/app"));
        assert!(first.chosen(&app));
        assert_eq!(first.keys_held(), std::slice::from_ref(&app));
        assert!(!second.chosen(&app), "the first has it");
        assert_eq!(shown.recv_timeout(Duration::from_secs(2)), Ok(Verb::Show));
        // The person chooses another then.
        assert!(second.chosen(&claim_key(&t, Some("/srv/b"))));
        assert_eq!(second.keys_held(), [claim_key(&t, Some("/srv/b"))]);
        assert_eq!(first.keys_held(), [app]);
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
