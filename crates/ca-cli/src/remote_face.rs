//! `code-arena ide --stdio`: the IDE's driver for a window on another computer, which speaks to it over the standard
//! input and output that `ssh` joins to it (`remote.rs` is the window's side). The window's messages come in as
//! JSON, one a line, and the session's go out the same way: the very messages the in-process window speaks.
//!
//! The standard output is the protocol's alone. Before anything runs, the process's own output (fd 1) is moved to a
//! descriptor of its own that no program it starts inherits, and fd 1 is pointed at the standard error: a line a
//! tool, a server, a hook or a library prints goes to stderr, never into the window's messages. The standard input
//! is taken the same way, and fd 0 is the null device, so a program the session starts reads nothing of them.
//!
//! The first line each way is the hello, `{"type": "remote_hello", "protocol": N, "version": V}`: the window and
//! the driver each refuse the other when their protocol or version differ (`remote_refused{error}` and an exit),
//! with words that say which is which. The window's hello may carry `arena{url, key, gateway}`, the Arena key it
//! forwards to this host (an opt-in of the person's, per host): it is used for this run only, in memory, never
//! written down, and kept out of the log. The driver's hello says its home folder (`home`). The driver says it is
//! there (`alive`) every 5 s after it: the window takes a link that says nothing for 15 s as dropped.
//!
//! `--folders` (the window's remote folder picker): no session; `folders{path, files, key}` and
//! `recent_folders{key}` are answered as the session answers them, until the window goes.
//!
//! One driver runs a session at a time. A driver holds a lock of the data folder's `drivers/` for the session it
//! runs (`SESSION.lock`, its process in it), moved whenever its `state` names another. A link may drop with its
//! driver left running on the host (a network gone, a computer asleep: the host's sshd hears no end); a driver that
//! is to run a session another holds (`--resume`, `--continue`, a session opened in the window) asks that one to
//! stop (a USR1, which none but a take-over sends) and waits for its lock, or refuses with words (`remote_refused`)
//! when it does not end in time. The driver asked to stop tells its window it was taken over (`remote_refused`,
//! [`TAKEN_UP`]), so the window waits for the person rather than taking the session back by itself. A TERM is
//! another matter (the host going, sshd stopping): the driver quits, and its window connects again by itself.
//! What a driver ends with (`quit`, its input's end, a TERM) is never a stop of another's.
//!
//! The end of its input ends a driver only when it cannot be held: with a window that can take its session up again it
//! goes on without a link, and a driver that is shown that window's key joins the new link to it (`remote_hold`).

use std::io::{BufRead, Write};

use serde_json::{Value, json};

/// The messages' protocol: one more whenever a window and a driver of different numbers could not work together.
/// 2: the driver says `alive` every [`ALIVE_EVERY`], and the window takes a link it hears nothing on for a while as
/// dropped (a build of 1 would be cut off at every quiet while).
pub const PROTOCOL: u64 = 2;
/// What a `--stdio` driver is spoken to by, when it is not a window on another computer (`--client`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    /// A window of this program on another computer (no `--client`): provider apps are never run.
    Window,
    /// The VS Code extension, on this computer: provider apps stay as usable as in any session of the person's own.
    Vscode,
    /// The PET's own process, on this computer: its session answers its questions and does its tasks. What it may say
    /// is [`for_pet`]'s to pass, and it keeps no watch on anything ([`quiet`]).
    Pet,
    /// The process phones are answered by, on this computer (`phone.rs`): a session a phone opened. What goes through is
    /// `ide_phone::for_driver`'s to pass, and nothing is yet.
    Phone,
}

impl Client {
    /// The name `--client` and the hello's `client` give it (None: the window on another computer).
    pub fn name(self) -> Option<&'static str> {
        match self {
            Client::Window => None,
            Client::Vscode => Some("vscode"),
            Client::Pet => Some("pet"),
            Client::Phone => Some("phone"),
        }
    }

    /// The client `--client` names, or why there is none.
    pub fn of(flag: Option<&str>) -> Result<Client, String> {
        match flag {
            None => Ok(Client::Window),
            Some("vscode") => Ok(Client::Vscode),
            Some("pet") => Ok(Client::Pet),
            Some("phone") => Ok(Client::Phone),
            Some(other) => Err(format!(
                "This Code Arena does not know a client named \"{}\" (--client): the one it knows is \"vscode\".",
                plain(other)
            )),
        }
    }

    /// Why the other end's hello does not fit this client, if it does not: its `client` must be the one this driver
    /// was started for, and its `can` (what it performs itself) a list of words.
    pub fn check(self, theirs: &Value) -> Result<(), String> {
        let said = match &theirs["client"] {
            Value::Null => None,
            Value::String(s) => Some(s.as_str()),
            _ => return Err("The window's hello names its client in a way this Code Arena cannot read.".into()),
        };
        if said != self.name() {
            let side =
                |c: Option<&str>| c.map_or("a window on another computer".to_string(), |c| format!("\"{}\"", plain(c)));
            return Err(format!(
                "The other end says it is {} and this driver was started for {}: they do not work together.",
                side(said),
                side(self.name())
            ));
        }
        match &theirs["can"] {
            Value::Null => Ok(()),
            Value::Array(a) if a.iter().all(Value::is_string) => Ok(()),
            _ => Err("The window's hello says what it can do (can) in a way this Code Arena cannot read.".into()),
        }
    }

    /// Why no provider app runs in this process, when the client is one of another computer.
    fn shared_use(self) -> Option<&'static str> {
        (self == Client::Window).then_some("this session is driven by a window on another computer")
    }
}

/// A string the other end supplied, fit to be echoed in a refusal or on stderr: control characters (escapes, line
/// breaks) dropped and the length bounded.
pub fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// The hello's name.
pub const HELLO: &str = "remote_hello";
/// How many lines a side reads before it gives up on the other's hello (a host's login may print some first).
pub const MOST_BEFORE_HELLO: usize = 200;
/// How often the driver says it is there (`alive`), whatever the session says or does.
pub const ALIVE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// A side's hello: its protocol and version, and what else it says (`home`, `arena`).
pub fn hello(protocol: u64, version: &str, mut extra: Value) -> Value {
    let mut v = json!({"type": HELLO, "protocol": protocol, "version": version});
    if let (Some(o), Some(more)) = (v.as_object_mut(), extra.as_object_mut()) {
        o.append(more);
    }
    v
}

/// Whether `line` is a hello.
pub fn is_hello(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    (v["type"] == HELLO).then_some(v)
}

/// The other side's hello checked against ours: why they cannot work together, said for `who` reads it ("window"
/// or "driver") and naming each side.
pub fn check(theirs: &Value, protocol: u64, version: &str, we_are: &str, they_are: &str) -> Result<(), String> {
    let their_protocol = theirs["protocol"].as_u64().unwrap_or(0);
    let their_version = theirs["version"].as_str().unwrap_or("?");
    if their_protocol == protocol && their_version == version {
        return Ok(());
    }
    let same = if their_version == version { "build" } else { "version" };
    let their_version = plain(their_version);
    // Builds of one version made at different times may speak different protocols.
    Err(format!(
        "The {they_are} runs Code Arena {their_version} (protocol {their_protocol}) and the {we_are} Code Arena \
         {version} (protocol {protocol}): they do not work together. Both must be the same {same}."
    ))
}

/// Reads lines until the other side's hello (lines before it, a host's banner say, are passed over): the hello, or
/// why there is none.
pub fn read_hello(input: &mut impl BufRead) -> Result<Value, String> {
    let mut line = String::new();
    for _ in 0..MOST_BEFORE_HELLO {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => return Err("it ended before it said hello".into()),
            Ok(_) => {
                if let Some(v) = is_hello(&line) {
                    return Ok(v);
                }
            }
            Err(e) => return Err(format!("it could not be read: {e}")),
        }
    }
    Err(format!("it said {MOST_BEFORE_HELLO} lines and no hello"))
}

/// One message as a line of the protocol.
pub fn write_line(out: &mut impl Write, text: &str) -> std::io::Result<()> {
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")
}

/// What the window's hello gave this run of Arena: the key lent whole (`arena`, with `ca`), or what may be asked through
/// the window's computer (`door`), and the project for a folder that has none. The connection read again (a project's
/// settings, a session taken up, the providers changed) is given it again, for this run alone, until the person signs
/// in or out here.
static FORWARDED: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn forwarded() -> std::sync::MutexGuard<'static, Option<Value>> {
    FORWARDED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What of a window's hello is kept for the run, or none when it gives nothing.
fn given(theirs: &Value) -> Option<Value> {
    let mut kept = json!({});
    if theirs["arena"]["key"].as_str().is_some_and(|k| !k.is_empty()) {
        (kept["arena"], kept["ca"]) = (theirs["arena"].clone(), theirs["ca"].clone());
    } else if theirs["way"] == true && theirs["door"].is_object() {
        kept["door"] = theirs["door"].clone();
    } else {
        return None;
    }
    kept["project"] = theirs["project"].clone();
    kept["chats"] = theirs["chats"].clone();
    Some(kept)
}

/// The forwarded key, if any, applied to a connection just read that becomes the run's own (`App::load`, the
/// providers read again), or the door in its place. Never to one read to be changed and written back: the key is not
/// kept on the host.
pub fn forwarded_key(connection: &mut ca_settings::Connection) {
    let given = forwarded().clone();
    if let Some(theirs) = given {
        take_key(connection, &theirs);
    }
}

/// What may be asked through the window's computer, when that is how the run asks.
pub fn given_door() -> Option<Value> {
    forwarded().as_ref().map(|g| &g["door"]).filter(|d| d.is_object()).cloned()
}

/// The person's project, for a folder of the host's that has none.
pub fn given_project() -> Option<String> {
    forwarded().as_ref()?["project"].as_str().filter(|p| !p.is_empty()).map(str::to_string)
}

/// Whether the run asks Arena with the sign-in of a person who keeps no chats there: none is begun for them.
pub fn given_no_chats() -> bool {
    forwarded().as_ref().is_some_and(|g| g["chats"] == false)
}

/// Whether the run's Arena key is the one the window forwarded (a sign-out here forgets it, and does not revoke
/// the key of the window's computer), or the way through its computer.
pub fn key_is_forwarded() -> bool {
    forwarded().is_some()
}

/// The person signed in or out on the host: the forwarded key is not put back over their choice. The window hears it.
pub fn forget_forwarded() {
    forwarded().take();
    if let Some(t) = crate::remote_way::there::current() {
        let file = crate::app::paths().credentials_file();
        let own = ca_settings::Connection::load(&file, &ca_settings::Env::from_process());
        t.login(own.is_ok_and(|c| c.edition() != ca_settings::Edition::None));
    }
}

/// What a window gives of Arena from now on (`theirs`: its hello when it took its session up again, or what it said
/// anew; none: it forwards nothing any more), kept as its first hello's was. Whether it is another than before: the
/// session is then to be taken up with it.
pub fn forwarded_again(theirs: &Value) -> bool {
    let given = given(theirs);
    let mut now = forwarded();
    let changed = *now != given;
    if changed {
        if let Some(k) = given.as_ref().and_then(|g| g["arena"]["key"].as_str()) {
            crate::log::hide(k);
        }
        *now = given;
    }
    changed
}

/// Whether this process is the driver of a window on another computer (`--stdio`).
static SERVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process is the driver of a window on another computer: a TERM quits it at once (its window,
/// across a link, would not hear `stop_asked` before it goes), and a session it takes up is taken over ([`take_up`]).
pub fn serving() -> bool {
    SERVING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the other end is an editor's client (`--client vscode`), which sends the editor's state and is shown the
/// agent's changes in the editor: set once its hello was accepted.
static EDITOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process is driven by an editor's client (`--client`), not a window on another computer or a page.
pub fn editor() -> bool {
    EDITOR.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the editor's client said in its hello that it can take Arena's tool servers (`can` holds "mcp"): it
/// asks for them (`editor_mcp`) only then, and the driver answers only then.
static CAN_MCP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the editor's client can take Arena's tool servers.
pub fn can_mcp() -> bool {
    CAN_MCP.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether this process answers the PET alone (`--client pet`), and whether for a task (`can` holds "work").
static PET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WORKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether nothing is watched in this process, and nothing looked at again and again: the PET's own session, which is
/// there for one question or one task.
pub fn quiet() -> bool {
    PET.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether this process runs a session a phone opened (`--client phone`).
static PHONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn phone() -> bool {
    PHONE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the settings' tool servers are left out: in the PET's session begun for a talk alone.
pub fn talks_only() -> bool {
    quiet() && !WORKS.load(std::sync::atomic::Ordering::Relaxed)
}

/// What the PET may say to its session, made anew from the fields each kind has here; none for all else. So nothing
/// that reaches the PET's window can say "always", change the mode, trust a folder, or write a setting.
pub fn for_pet(m: &Value) -> Option<Value> {
    let kind = m["type"].as_str()?;
    let words = |k: &str| m[k].as_str().map(str::to_string);
    let mut out = json!({"type": kind});
    match kind {
        "hello" | "state" | "pets" | "pet_seen" | "pet_new" | "pet_history" | "jobs" | "quit" => {}
        "attach_pick" => {}
        "pet_ask" => {
            out["text"] = json!(words("text")?);
            let files: Vec<&str> = m["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !files.is_empty() {
                out["files"] = json!(files);
            }
        }
        // A reminder kept, or taken away.
        "pet_remind" => match words("remove") {
            Some(id) => out["remove"] = json!(id),
            None => (out["text"], out["at"]) = (json!(words("text")?), json!(m["at"].as_i64()?)),
        },
        "pet_stop" => {}
        "agent_task_new" => {
            (out["prompt"], out["edits"]) = (json!(words("prompt")?), json!(m["edits"] == true));
        }
        "job_stop" => out["id"] = json!(words("id")?),
        // Yes to that one call, or no.
        "job_answer" => {
            let answer = words("answer").filter(|a| matches!(a.as_str(), "yes" | "no"))?;
            (out["id"], out["ask"]) = (json!(words("id")?), json!(m["ask"].as_u64()?));
            out["answer"] = json!(answer);
        }
        _ => return None,
    }
    if let Some(key) = words("key") {
        out["key"] = json!(key);
    }
    Some(out)
}

/// Whether a hello's `can` names `word`.
pub fn can_of(hello: &Value, word: &str) -> bool {
    hello["can"].as_array().is_some_and(|a| a.iter().any(|w| w.as_str() == Some(word)))
}

/// Whether a message's line says it is of `kind` near its start (its `type` is its first field, or second after
/// `to_face`), read as bytes: the rest of a long line is not looked at. For lines this program wrote; a line of
/// another's may say its type anywhere.
pub fn begins_as(line: &str, kind: &str) -> bool {
    let head = &line.as_bytes()[..line.len().min(64)];
    const TYPE: &[u8] = b"\"type\":\"";
    head.windows(TYPE.len()).position(|w| w == TYPE).is_some_and(|at| {
        let rest = &head[at + TYPE.len()..];
        rest.strip_prefix(kind.as_bytes()).is_some_and(|r| r.first() == Some(&b'"'))
    })
}

/// The lock of the driver that runs a session (see the module's words).
pub struct Driving {
    pub session: String,
    /// The request file of another driver that wants this session ([`ask_to_stop`]).
    take: std::path::PathBuf,
    /// When the lock was taken: a request older than that was for the driver before.
    since: std::time::SystemTime,
    #[cfg(unix)]
    _held: nix::fcntl::Flock<std::fs::File>,
    #[cfg(not(unix))]
    _held: std::fs::File,
}

/// How long a driver that was asked to stop is waited for: it quits at once, and ends by itself [`TAKEN_UP_END`]
/// after it was asked at the latest.
pub const TAKE_OVER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a driver a phone opens waits for the lock of one that is ending.
const LET_GO: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a driver asked to stop by a take-over is given to end as `quit` ends it, before its process ends.
pub(crate) const TAKEN_UP_END: std::time::Duration = std::time::Duration::from_secs(25);

/// What a driver whose session an editor's client had took up says to it as it ends (`remote_refused`).
pub const TAKEN_UP_EDITOR: &str =
    "Another window took this session up on this computer: Restart Code Arena takes it back here.";

/// What the driver of a phone's session says as it ends for a program on the computer that opens it.
pub const TAKEN_UP_PHONE: &str = "The session was opened on the computer.";

/// What a driver whose session another window took up says to its window as it ends (`remote_refused`).
pub const TAKEN_UP: &str = "Another window took this session up on the host: Reconnect takes it back here.";

/// The lock's file of `session`: its id as it is when it is a plain word, else its SHA-256.
pub(crate) fn driver_file(data: &std::path::Path, session: &str) -> std::path::PathBuf {
    let plain = !session.is_empty()
        && session.len() <= 128
        && session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let name = if plain {
        session.to_string()
    } else {
        use sha2::Digest;
        sha2::Sha256::digest(session.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
    };
    data.join("drivers").join(format!("{name}.lock"))
}

/// How often a driver looks for a request to stop (see [`ask_to_stop`]).
const TAKE_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// The file in which a driver that wants `session` asks the one that runs it to stop: beside the lock, named as it
/// is with `.take`, and holding the asking process's number. A signal cannot be sent on every system (Windows has
/// none), a file can: the driver that holds the lock looks for it every [`TAKE_POLL`] ([`watch_requests`]) and
/// deletes it when it sees it.
fn take_file(lock: &std::path::Path) -> std::path::PathBuf {
    lock.with_extension("take")
}

/// A request to stop written for whoever holds `session`'s lock; the file's path.
fn ask_to_stop(data: &std::path::Path, session: &str) -> std::io::Result<std::path::PathBuf> {
    let file = take_file(&driver_file(data, session));
    std::fs::write(&file, std::process::id().to_string())?;
    Ok(file)
}

/// The request at `file` taken back, when it is this process's own (it was heard, or the asker gave up).
fn withdraw(file: &std::path::Path) {
    if std::fs::read_to_string(file).is_ok_and(|n| n.trim() == std::process::id().to_string()) {
        let _ = std::fs::remove_file(file);
    }
}

/// How far behind a file's time may be the clock that wrote it and still be a request made after `since`: the
/// system's timestamps are coarse (an NTFS file's is up to some milliseconds behind, a FAT or a network share's up to
/// two seconds), and a request heard late is better than one lost; the taker writes it again every 50 ms besides.
const MTIME_SLACK: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a request file last written at `modified` is from before the lock was taken at `since`.
fn stale(modified: std::time::SystemTime, since: std::time::SystemTime) -> bool {
    modified + MTIME_SLACK < since
}

impl Driving {
    /// Whether another driver asked this one to stop since it took the lock. The request is deleted once seen. A
    /// file from before the lock was taken was for the driver before: it is deleted and not heard. One this
    /// process wrote itself is not a request to it.
    fn asked(&self) -> bool {
        let Ok(modified) = std::fs::metadata(&self.take).and_then(|m| m.modified()) else { return false };
        if stale(modified, self.since) {
            let _ = std::fs::remove_file(&self.take);
            return false;
        }
        // A file that vanished between the two reads (its taker withdrew it) was not heard.
        let Ok(note) = std::fs::read_to_string(&self.take) else { return false };
        if note.trim() == std::process::id().to_string() {
            return false;
        }
        let _ = std::fs::remove_file(&self.take);
        true
    }
}

/// Starts a thread that tells `taken` when another driver has asked any lock `held` holds to stop: once, or (`again`)
/// each time, for one that does not stop while a turn runs.
fn watch_requests(held: Held, taken: tokio::sync::mpsc::UnboundedSender<()>, again: bool) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(TAKE_POLL);
            if taken.is_closed() {
                return;
            }
            if locked(&held).iter().any(Driving::asked) {
                let _ = taken.send(());
                if !again {
                    return;
                }
            }
        }
    });
}

/// The process ends by itself a while from now, whatever its session does: the program that takes it up waits for its
/// lock.
pub(crate) fn ends_soon() {
    std::thread::spawn(|| {
        std::thread::sleep(TAKEN_UP_END);
        #[cfg(unix)]
        if let Some(h) = crate::remote_hold::host::current() {
            h.finish();
        }
        crate::end_started();
        std::process::exit(128 + 10);
    });
}

/// The lock of `session`, when no other driver holds it; this process's number written in it.
pub fn drive(data: &std::path::Path, session: &str) -> std::io::Result<Option<Driving>> {
    use std::io::{Seek, Write as _};
    let file = driver_file(data, session);
    std::fs::create_dir_all(file.parent().unwrap_or(data))?;
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    let mut held = {
        use nix::fcntl::{Flock, FlockArg};
        match Flock::lock(open.open(&file)?, FlockArg::LockExclusiveNonblock) {
            Ok(held) => held,
            Err((_, nix::errno::Errno::EWOULDBLOCK)) => return Ok(None),
            Err((_, e)) => return Err(std::io::Error::from(e)),
        }
    };
    #[cfg(not(unix))]
    let mut held = {
        // Opened shared with nobody: while it is open, another process's open of it fails (a sharing violation).
        use std::os::windows::fs::OpenOptionsExt;
        const SHARING_VIOLATION: i32 = 32;
        match open.share_mode(0).open(&file) {
            Ok(f) => f,
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => return Ok(None),
            Err(e) => return Err(e),
        }
    };
    held.set_len(0)?;
    held.rewind()?;
    held.write_all(std::process::id().to_string().as_bytes())?;
    // A request left behind (by a driver that ended before it heard, or one that gave up) was for the driver before.
    let take = take_file(&file);
    let since = std::time::SystemTime::now();
    if std::fs::metadata(&take).and_then(|m| m.modified()).is_ok_and(|m| stale(m, since)) {
        let _ = std::fs::remove_file(&take);
    }
    Ok(Some(Driving { session: session.to_string(), take, since, _held: held }))
}

/// The process that holds `session`'s lock, as its file says. Read only while the lock is held by another: a number
/// left in a free one names nobody.
#[cfg(unix)]
pub(crate) fn holder(data: &std::path::Path, session: &str) -> Option<i32> {
    std::fs::read_to_string(driver_file(data, session)).ok()?.trim().parse().ok().filter(|p| *p > 0)
}

/// `session` taken over for this driver: the driver that runs it now (whose link dropped unheard, or whose window
/// is another's) asked to stop and waited for, `within` at most. Why not, in the window's words, when it did not
/// end.
pub fn take_over(data: &std::path::Path, session: &str, within: std::time::Duration) -> Result<Driving, String> {
    let end = std::time::Instant::now() + within;
    #[cfg(unix)]
    let mut asked = None;
    let mut request = None::<std::path::PathBuf>;
    loop {
        match drive(data, session) {
            Ok(Some(d)) => {
                if let Some(r) = &request {
                    withdraw(r);
                }
                return Ok(d);
            }
            Ok(None) => {}
            Err(e) => return Err(format!("The session's lock could not be taken on this host: {e}")),
        }
        // Asked in a file as well as by signal (Windows has none): written again when the driver that heard it
        // deleted it, since the lock may have gone on to another driver that is to hear it too.
        if request.as_ref().is_none_or(|r| !r.exists())
            && let Ok(r) = ask_to_stop(data, session)
        {
            request = Some(r);
        }
        // Never this process: a lock of its own is not another driver's.
        #[cfg(unix)]
        if asked.is_none()
            && let Some(pid) = holder(data, session).filter(|p| u32::try_from(*p).ok() != Some(std::process::id()))
        {
            use nix::sys::signal::{Signal, kill};
            let _ = kill(nix::unistd::Pid::from_raw(pid), Signal::SIGUSR1);
            asked = Some(pid);
        }
        if std::time::Instant::now() >= end {
            if let Some(r) = &request {
                withdraw(r);
            }
            #[cfg(unix)]
            let who = asked.map(|p| format!(" (process {p})")).unwrap_or_default();
            #[cfg(not(unix))]
            let who = String::new();
            return Err(format!(
                "The session is still run on this host by another driver{who}, which did not end when asked: \
                 Reconnect asks it again."
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The session a `state` line names, read without the rest of it.
fn session_of(line: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Head {
        session: Option<String>,
    }
    serde_json::from_str::<Head>(line).ok()?.session.filter(|s| !s.is_empty())
}

/// The locks a driver holds: the session it runs, and the one it is taking up while a switch is prepared. Kept by
/// the driver until it has ended (not by the writer of its lines, which ends first when the link's output fails),
/// and moved by that writer as the session changes.
pub type Held = std::sync::Arc<std::sync::Mutex<Vec<Driving>>>;

pub(crate) fn locked(held: &Held) -> std::sync::MutexGuard<'_, Vec<Driving>> {
    held.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// This process's data folder and locks, while it serves a window ([`take_up`]).
static DRIVER: std::sync::OnceLock<(std::path::PathBuf, Held)> = std::sync::OnceLock::new();

/// `session`, about to be taken up in place of the one run now (a session opened in the window), made this
/// driver's: the driver that runs it asked to stop first. Whether its lock was taken now (false: this process
/// serves no window, or holds it already); why not, in the window's words.
pub fn take_up(session: &str) -> Result<bool, String> {
    let Some((data, held)) = DRIVER.get() else { return Ok(false) };
    if locked(held).iter().any(|d| d.session == session) {
        return Ok(false);
    }
    let d = take_over(data, session, TAKE_OVER_WAIT)?;
    locked(held).push(d);
    Ok(true)
}

/// A session [`take_up`] took that was not taken up after all: its lock let go.
pub fn let_go(session: &str) {
    if let Some((_, held)) = DRIVER.get() {
        locked(held).retain(|d| d.session != session);
    }
}

/// What a driver says to its window when the session its `state` names is run by another driver all the same.
pub const RUN_TWICE: &str =
    "Another window on this host runs this session as well, and both write it: close one of them.";

/// The lock a driver holds follows the session its `state` lines name: the others let go, that one taken when no
/// other driver holds it. One that does is said to the window ([`RUN_TWICE`], a `notice`: the line returned), once
/// for that session.
pub fn follow_session(data: std::path::PathBuf, held: Held) -> impl FnMut(&str) -> Option<String> + Send {
    let mut told = None::<String>;
    move |line: &str| {
        if !begins_as(line, "state") {
            return None;
        }
        let s = session_of(line)?;
        let mut held = locked(&held);
        if held.iter().any(|d| d.session == s) {
            held.retain(|d| d.session == s);
            return None;
        }
        held.clear();
        match drive(&data, &s) {
            Ok(Some(d)) => held.push(d),
            Ok(None) if told.as_deref() != Some(s.as_str()) => {
                crate::log::line(&format!("the session {s} is run by another driver of this host as well"));
                told = Some(s);
                return Some(json!({"type": "notice", "text": RUN_TWICE}).to_string());
            }
            Ok(None) => {}
            Err(e) => crate::log::line(&format!("the session {s}'s lock: {e}")),
        }
        None
    }
}

/// The Arena key a window forwarded: applied to this run's connection, in memory, and kept out of the log. Or the door
/// it gave in place of one.
pub fn take_key(connection: &mut ca_settings::Connection, theirs: &Value) {
    if theirs["door"].is_object() {
        return crate::remote_way::there::applied(connection, &theirs["door"]);
    }
    let a = &theirs["arena"];
    let Some(key) = a["key"].as_str().filter(|k| !k.is_empty()) else { return };
    crate::log::hide(key);
    connection.api_key = Some(ca_core::Secret::new(key));
    if let Some(url) = a["url"].as_str().filter(|u| !u.is_empty()) {
        connection.url = Some(url.trim_end_matches('/').to_string());
    }
    if let Some(g) = a["gateway"].as_str().filter(|g| !g.is_empty()) {
        connection.gateway = Some(g.to_string());
    }
    // An Arena with a certificate of its own is not known to this host.
    if let Some(pem) = theirs["ca"].as_str().filter(|p| !p.is_empty()) {
        match crate::remote_way::there::certificate(&crate::app::paths().data, pem) {
            Ok(file) => (connection.ca, connection.ca_source) = (Some(file), None),
            Err(e) => crate::log::line(&format!("Arena's certificate could not be kept: {e}")),
        }
    }
}

/// The protocol's input and output, taken from the process (see the module's words): what is read and written
/// from now on, while fd 0 is the null device and fd 1 the standard error.
#[cfg(unix)]
pub(crate) fn take_stdio() -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::os::fd::AsFd;
    // `try_clone_to_owned` duplicates with close-on-exec: no program started from here has them.
    let input = std::io::stdin().as_fd().try_clone_to_owned()?;
    let output = std::io::stdout().as_fd().try_clone_to_owned()?;
    let null = std::fs::File::open("/dev/null")?;
    nix::unistd::dup2_stdin(null.as_fd()).map_err(std::io::Error::from)?;
    nix::unistd::dup2_stdout(std::io::stderr().as_fd()).map_err(std::io::Error::from)?;
    Ok((std::fs::File::from(input), std::fs::File::from(output)))
}

/// Elsewhere (a Windows host): private, not inheritable duplicates of the process's input and output, which are
/// the null device and the standard error from now on (see `ca_pty::take_stdio`).
#[cfg(not(unix))]
pub(crate) fn take_stdio() -> std::io::Result<(std::fs::File, std::fs::File)> {
    ca_pty::take_stdio()
}

/// The window's lines become its messages to the driver (as the in-process window's face, 0); its end, or one
/// that cannot be read, is `quit`. `passes` gives each message as it goes on, or none for one that does not.
pub fn lines_in(
    input: impl BufRead,
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    passes: impl Fn(Value) -> Option<Value>,
) {
    lines_beside(input, to_driver, passes, 0);
}

/// The same for link `link` of the channels beside the session (`remote_way`; 0: it carries none).
fn lines_beside(
    input: impl BufRead,
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    passes: impl Fn(Value) -> Option<Value>,
    link: u64,
) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if link > 0 && begins_as(&line, "way") {
            match beside(link, &line) {
                Ok(()) => continue,
                Err(()) => break,
            }
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.is_object() => {
                let kind = v["type"].as_str().map(plain).unwrap_or_default();
                match passes(v) {
                    Some(v) => {
                        if to_driver.send((0, v)).is_err() {
                            return;
                        }
                    }
                    None => crate::log::line(&format!("a message this client may not send was dropped: {kind}")),
                }
            }
            _ => crate::log::line("the window sent a line that is not a message: passed over"),
        }
    }
    let _ = to_driver.send((0, json!({"type": "quit"})));
}

/// A `way` line of the window's. `Err`: it broke the rules of the channels, and its link is to end.
pub(crate) fn beside(link: u64, line: &str) -> Result<(), ()> {
    let Some(t) = crate::remote_way::there::current() else { return Ok(()) };
    t.heard(link, line).map_err(|e| crate::log::line(&format!("the link to the window ends: {e}")))
}

/// The session's messages written to a window ([`lines_to`]); a write that fails (the link went) is `quit`.
/// `seen` is shown each message first, and may give a line to say after it.
pub fn lines_out(
    from_driver: tokio::sync::broadcast::Receiver<String>,
    out: impl Write,
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    seen: impl FnMut(&str) -> Option<String>,
    pieces: Option<crate::remote_way::Pieces>,
) {
    if lines_to(from_driver, out, || true, seen, pieces) == Wrote::Failed {
        let _ = to_driver.send((0, json!({"type": "quit"})));
    }
}

/// How the lines to a window ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    /// With the session's last word (or with the session).
    All,
    /// A line could not be written: the link went.
    Failed,
    /// The link is not the session's any more (`present`): what is said now is another's.
    Left,
}

/// The session's messages (those for this face) become lines, flushed whenever none waits, to its `bye`, for as long
/// as `present`; a message the line fell behind on is `behind` (the window asks for the state again). `pieces`: what the
/// line carries beside the session, a piece only while no message waits.
pub fn lines_to(
    mut from_driver: tokio::sync::broadcast::Receiver<String>,
    out: impl Write,
    present: impl Fn() -> bool,
    mut seen: impl FnMut(&str) -> Option<String>,
    pieces: Option<crate::remote_way::Pieces>,
) -> Wrote {
    use tokio::sync::broadcast::error::RecvError;
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, out);
    let mut pieces = pieces.and_then(|p| Some((p, crate::remote_way::there::current()?.runtime().clone())));
    loop {
        // What is written goes before anything is waited for, whatever the line last looked at was (another face's).
        let waits = from_driver.is_empty() && !pieces.as_ref().is_some_and(|(p, _)| p.ready());
        if waits && !out.buffer().is_empty() && out.flush().is_err() {
            return Wrote::Failed;
        }
        let said = match &mut pieces {
            None => from_driver.blocking_recv(),
            Some((pieces, rt)) => {
                let next = rt.block_on(async {
                    tokio::select! {
                        biased;
                        said = from_driver.recv() => Ok(said),
                        piece = pieces.next() => Err(piece),
                    }
                });
                match next {
                    Ok(said) => said,
                    Err(piece) => {
                        if !present() {
                            return Wrote::Left;
                        }
                        if write_line(&mut out, &piece).is_err() {
                            return Wrote::Failed;
                        }
                        continue;
                    }
                }
            }
        };
        let text = match said {
            Ok(text) if !ca_server::is_for(&text, 0) => continue,
            Ok(text) => text,
            Err(RecvError::Lagged(_)) => json!({"type": "behind"}).to_string(),
            Err(RecvError::Closed) => break,
        };
        if !present() {
            return Wrote::Left;
        }
        let after = seen(&text);
        let wrote = write_line(&mut out, &text).and_then(|()| after.map_or(Ok(()), |a| write_line(&mut out, &a)));
        if wrote.is_err() {
            return Wrote::Failed;
        }
        // The session's last word: nothing said after it (the driver's `alive`) is the window's.
        if begins_as(&text, "bye") {
            break;
        }
    }
    let _ = out.flush();
    Wrote::All
}

/// The window is told the driver is there (`alive`, to it alone) every `every`, whatever the session does: by a
/// thread of its own, not the session's loop (busy with a command, it reads nothing meanwhile). Held weakly: it
/// ends with the session's messages.
pub fn alive(to_ui: tokio::sync::broadcast::WeakSender<String>, every: std::time::Duration) {
    let line = ca_server::to_face(0, json!({"type": "alive"})).to_string();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(every);
            let Some(to_ui) = to_ui.upgrade() else { break };
            if to_ui.send(line.clone()).is_err() {
                break;
            }
        }
    });
}

/// `work` done, the window told the driver is there (`alive`) on `out` every `every` meanwhile: before the session's
/// messages are said, a wait (for the driver before to end) is not taken for a link that dropped.
pub fn saying_alive<T: Send>(out: &mut impl Write, every: std::time::Duration, work: impl FnOnce() -> T + Send) -> T {
    let line = ca_server::to_face(0, json!({"type": "alive"})).to_string();
    std::thread::scope(|s| {
        let working = s.spawn(work);
        let mut said = std::time::Instant::now();
        while !working.is_finished() {
            if said.elapsed() >= every {
                let _ = write_line(out, &line).and_then(|()| out.flush());
                said = std::time::Instant::now();
            }
            std::thread::sleep(std::time::Duration::from_millis(20).min(every));
        }
        working.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

/// `--folders`: the window's folder picker answered, with no session, until the window goes.
pub fn folders(input: impl BufRead, mut out: impl Write, data: &std::path::Path, home: Option<&std::path::Path>) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        let mut reply = match m["type"].as_str().unwrap_or("") {
            "folders" => crate::ide_chat::mentions::list(m["path"].as_str().unwrap_or(""), m["files"] != false, home),
            "recent_folders" => {
                let items: Vec<Value> = crate::ide_folders::read(data)
                    .into_iter()
                    .filter(|f| std::path::Path::new(f).is_dir())
                    .map(|f| json!({"path": f, "workspace": false}))
                    .collect();
                json!({"type": "recent_folders", "items": items, "home": home.map(|h| h.display().to_string())})
            }
            "quit" => break,
            _ => continue,
        };
        if m["key"].is_string() || m["key"].is_number() {
            reply["key"] = m["key"].clone();
        }
        if write_line(&mut out, &reply.to_string()).and_then(|()| out.flush()).is_err() {
            break;
        }
    }
}

/// `code-arena ide --stdio`: this process's standard input and output taken for the protocol (see the module's
/// words), then [`serve`]d.
pub async fn run(
    app: &mut crate::app::App,
    opts: crate::session::Opts,
    resume: crate::session::Resume,
    folders_only: bool,
    client: Option<&str>,
) -> anyhow::Result<i32> {
    let (input, output) = take_stdio()?;
    serve(app, opts, resume, folders_only, client, input, output).await
}

/// `e` said to the other end (`remote_refused`) and to the standard error; the exit code of a refusal.
fn refuse_with(mut output: Box<dyn Write>, e: String) -> anyhow::Result<i32> {
    let _ = write_line(&mut output, &json!({"type": "remote_refused", "error": e}).to_string());
    let _ = output.flush();
    eprintln!("{e}");
    Ok(2)
}

/// The words for a CA file that cannot be trusted: which file, why, what named it, and the two ways to mend it.
fn ca_words(app: &crate::app::App, path: &std::path::Path, why: &ca_net::NetError) -> String {
    let why = match why {
        ca_net::NetError::CaFile { message, .. } => message.clone(),
        other => other.to_string(),
    };
    let source = app.connection.ca_source.map_or("the settings", |s| s.name());
    let fix = match app.connection.ca_source {
        Some(ca_settings::CaSource::SavedLogin) => "that setting is in the saved login: give the file again",
        Some(ca_settings::CaSource::SslCertFile) => "unset SSL_CERT_FILE, or point it at a file that exists",
        _ => "unset ARENA_CA_CERT (or its setting in the editor), or point it at a file that exists",
    };
    format!(
        "Code Arena cannot start: the CA file {} could not be read: {why}. The path came from {source}. Two ways to \
         mend it: run code-arena login --ca PATH (PATH is the company's CA file; Code Arena keeps its own copy from \
         then on), or {fix}. Then restart Code Arena.",
        path.display()
    )
}

/// The refusal of an unknown client, said after the peer's hello is read when it can be (so what the peer writes
/// meanwhile does not meet a closed pipe): a peer that ends or says no hello is refused all the same.
fn refuse_after_hello(input: &mut impl BufRead, output: Box<dyn Write>, e: String) -> anyhow::Result<i32> {
    let _ = tokio::task::block_in_place(|| read_hello(input));
    refuse_with(output, e)
}

/// The hello said and heard on `input` and `output`, then the folder picker (`folders_only`) or the IDE's session
/// with them as its one face. A session to resume that this host never kept (the link dropped before anything was
/// said in it) is begun anew.
pub async fn serve(
    app: &mut crate::app::App,
    opts: crate::session::Opts,
    resume: crate::session::Resume,
    folders_only: bool,
    client: Option<&str>,
    input: impl std::io::Read + Send + 'static,
    mut output: impl Write + Send + 'static,
) -> anyhow::Result<i32> {
    let mut input = std::io::BufReader::new(input);
    let home = app.home.clone().or_else(dirs::home_dir);
    let mut ours = hello(PROTOCOL, ca_core::VERSION, json!({"home": home.as_ref().map(|h| h.display().to_string())}));
    if let (Some(name), Some(o)) = (client.filter(|c| Client::of(Some(c)).is_ok()), ours.as_object_mut()) {
        o.insert("client".into(), json!(name));
    }
    // A session that goes on when its link drops, for a window that can take it up again (`remote_hold`).
    #[cfg(unix)]
    let limits =
        if client.is_none() && !folders_only { crate::remote_hold::host::Limits::of(&app.settings) } else { None };
    #[cfg(unix)]
    if limits.is_some() {
        ours["holds"] = json!(true);
    }
    // To a window on another computer alone: the line carries more than the session (`remote_way`).
    if client.is_none() && !folders_only {
        ours["way"] = json!(true);
        ours["own_login"] = json!(app.connection.edition() != ca_settings::Edition::None);
    }
    write_line(&mut output, &ours.to_string()).and_then(|()| output.flush())?;
    // An unknown client is refused right after the hello, with words the other end shows as they are.
    let client = match Client::of(client) {
        Ok(c) => c,
        Err(e) => return refuse_after_hello(&mut input, Box::new(output), e),
    };
    let theirs = tokio::task::block_in_place(|| read_hello(&mut input))
        .map_err(|e| anyhow::anyhow!("the window's hello: {}", plain(&e)))?;
    let refuse = refuse_with;
    if let Err(e) = check(&theirs, PROTOCOL, ca_core::VERSION, "host", "window").and_then(|()| client.check(&theirs)) {
        return refuse(Box::new(output), e);
    }
    // A CA file that cannot be read is said to the other end, which shows it and stops: a host that ended without a
    // word would be started again, and again. The folder picker needs no CA.
    if !folders_only
        && let Some(path) = app.connection.ca.clone()
        && let Err(e) = ca_net::check_ca(&path)
    {
        let words = ca_words(app, &path, &e);
        crate::log::line(&words);
        return refuse(Box::new(output), words);
    }
    // Shared with a window on another computer: no provider app runs. The editor's client is the person's own.
    if let Some(why) = client.shared_use() {
        ca_agent::apps::set_shared_use(why);
    }
    SERVING.store(true, std::sync::atomic::Ordering::Relaxed);
    EDITOR.store(client == Client::Vscode, std::sync::atomic::Ordering::Relaxed);
    PET.store(client == Client::Pet, std::sync::atomic::Ordering::Relaxed);
    PHONE.store(client == Client::Phone, std::sync::atomic::Ordering::Relaxed);
    WORKS.store(can_of(&theirs, "work"), std::sync::atomic::Ordering::Relaxed);
    CAN_MCP.store(client == Client::Vscode && can_of(&theirs, "mcp"), std::sync::atomic::Ordering::Relaxed);
    // Heard before any lock is taken: a driver that holds one is always one a take-over can stop with words.
    let (taken_tx, mut taken) = tokio::sync::mpsc::unbounded_channel::<()>();
    #[cfg(unix)]
    if let Ok(mut signal) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()) {
        let tx = taken_tx.clone();
        tokio::spawn(async move { while signal.recv().await.is_some() && tx.send(()).is_ok() {} });
    }
    // A session taken up (a link that dropped, the folder's latest) is this driver's alone: the one that runs it is
    // stopped first.
    let data = app.paths.data.clone();
    #[cfg(unix)]
    let limits = limits.filter(|_| theirs["holds"] == true);
    let resume = match resume {
        crate::session::Resume::Latest if !folders_only => {
            latest(app, &opts).map_or(crate::session::Resume::Latest, crate::session::Resume::Id)
        }
        r => r,
    };
    // A Stop brought by a connection of its own takes nothing up, and begins no session.
    if client == Client::Window && !folders_only && theirs["attach"]["only"] == true {
        let stopped = match &resume {
            crate::session::Resume::Id(id) => tokio::task::block_in_place(|| stopped_by(&data, id, &theirs)),
            _ => json!(false),
        };
        let said = json!({"type": "remote_session", "attached": false, "stopped": stopped});
        write_line(&mut output, &said.to_string()).and_then(|()| output.flush())?;
        return Ok(0);
    }
    // The window that has the key of a session held here takes it up where it is: this process carries its bytes.
    #[cfg(unix)]
    let mut word = None;
    #[cfg(unix)]
    if let (Some(_), crate::session::Resume::Id(id)) = (&limits, &resume)
        && let Some(key) = theirs["attach"]["key"].as_str()
    {
        use crate::remote_hold::host::{Answer, ask, carry};
        match tokio::task::block_in_place(|| ask(&data, id, &theirs)) {
            Answer::Welcome(c) => {
                tokio::task::block_in_place(|| carry(c, key, input, output))?;
                return Ok(0);
            }
            Answer::Silent => crate::log::line("the session held here did not answer its window: it is taken over"),
            Answer::Other if theirs["by_itself"] == true => return refuse_with(Box::new(output), TAKEN_UP.into()),
            Answer::Other => crate::log::line("another window's session is taken over, as the person asked"),
            Answer::No(why) => crate::log::line(&format!("the session is not held here for this window ({why})")),
            Answer::Done => {}
        }
        word = Some((id.clone(), key.to_string()));
    }
    // One that a phone works in is not taken from it; and a phone's own driver takes none from any other program.
    if let crate::session::Resume::Id(id) = &resume
        && !folders_only
        && let Err(e) = crate::phone::lend::line::yields_here(&data, id).await
    {
        return refuse(Box::new(output), e);
    }
    let held = match &resume {
        crate::session::Resume::Id(id) if client == Client::Phone => {
            // The one before it, of the phone process' too, may be ending just now.
            let end = std::time::Instant::now() + LET_GO;
            loop {
                match drive(&data, id) {
                    Ok(Some(d)) => break vec![d],
                    Ok(None) if std::time::Instant::now() < end => tokio::time::sleep(LET_GO / 100).await,
                    Ok(None) => return refuse(Box::new(output), "Another Code Arena runs it.".into()),
                    Err(e) => return refuse(Box::new(output), format!("The session's lock could not be taken: {e}")),
                }
            }
        }
        crate::session::Resume::Id(id) if !folders_only => {
            // The driver before may take a while to end: the window hears this one is there meanwhile.
            let taking = || saying_alive(&mut output, ALIVE_EVERY, || take_over(&data, id, TAKE_OVER_WAIT));
            match tokio::task::block_in_place(taking) {
                Ok(d) => vec![d],
                Err(e) => return refuse(Box::new(output), e),
            }
        }
        _ => Vec::new(),
    };
    let way = client == Client::Window && !folders_only && theirs["way"] == true;
    let there = way.then(|| crate::remote_way::there::begin(&app.paths.data));
    forwarded_again(&theirs);
    forwarded_key(&mut app.connection);
    if folders_only {
        let data = app.paths.data.clone();
        tokio::task::block_in_place(|| folders(input, output, &data, home.as_deref()));
        return Ok(0);
    }
    let resume = match resume {
        crate::session::Resume::Id(id) if !kept(app, &id) => crate::session::Resume::New,
        r => r,
    };
    let (to_driver, from_ui) = tokio::sync::mpsc::unbounded_channel();
    if let Some(t) = there {
        t.drives(&to_driver);
    }
    let pieces = there.map(crate::remote_way::there::There::link);
    let link = pieces.as_ref().map_or(0, crate::remote_way::Pieces::link);
    let (to_ui, _) = tokio::sync::broadcast::channel::<String>(4096);
    let recv = to_ui.subscribe();
    let (wrote, written) = std::sync::mpsc::channel::<()>();
    // The lock is let go once the session has ended here, not when the link's output fails (its writer ends then,
    // while the session is still being stopped): a driver of the next link waits for this one's end.
    let held: Held = std::sync::Arc::new(std::sync::Mutex::new(held));
    let _ = DRIVER.set((data.clone(), held.clone()));
    if !quiet() {
        watch_requests(held.clone(), taken_tx.clone(), phone());
    }
    drop(taken_tx);
    // With a window that can take its session up again the links are the holder's to read and write; where the session
    // cannot be held all the same (no socket can be made there), the window is told so and all is as without.
    #[cfg(unix)]
    let hold = limits.and_then(|limits| {
        use crate::remote_hold::host::{Hold, Wires};
        let wires = Wires { to_driver: to_driver.clone(), to_ui: to_ui.clone(), wrote: wrote.clone() };
        Hold::begin(&data, limits, held.clone(), wires, follow_session(data.clone(), held.clone()))
            .inspect_err(|e| crate::log::line(&format!("a session here ends when its link drops: {e:#}")))
            .ok()
    });
    #[cfg(unix)]
    if limits.is_some() {
        let mut said = json!({"type": "remote_session", "attached": false, "key": null, "keeps_min": 0, "took": []});
        if let Some(h) = &hold {
            let (key, minutes) = h.words();
            (said["key"], said["keeps_min"]) = (json!(key), json!(minutes));
        }
        if let Some(w) = word.and_then(|(id, key)| crate::remote_hold::host::word(&data, &id, &key)) {
            for k in ["took", "ended", "from", "to"] {
                said[k] = w[k].clone();
            }
        }
        // A link that dropped already is found so by its reader.
        let _ = write_line(&mut output, &said.to_string()).and_then(|()| output.flush());
    }
    #[cfg(unix)]
    let holder = hold.clone();
    #[cfg(not(unix))]
    let holder = None::<std::convert::Infallible>;
    match holder {
        #[cfg(unix)]
        Some(h) => {
            let reader = h.clone();
            std::thread::spawn(move || reader.reads(1, link, input));
            std::thread::spawn(move || h.writes(1, recv, output, pieces));
        }
        #[cfg(not(unix))]
        Some(never) => match never {},
        // The phone process hears a session in a phone's words (`phone/lend.rs`), from when it stands.
        None if client == Client::Phone => {
            let to = to_driver.clone();
            std::thread::spawn(move || lines_in(input, to, |v| crate::ide_phone::for_driver(&v)));
            let quit = to_driver.clone();
            crate::phone::lend::pipe(recv, output, follow_session(data, held.clone()), move |broke| {
                if broke {
                    let _ = quit.send((0, json!({"type": "quit"})));
                }
                let _ = wrote.send(());
            });
        }
        None => {
            let quit = to_driver.clone();
            let passes = move |v: Value| match client {
                Client::Pet => for_pet(&v),
                Client::Phone => crate::ide_phone::for_driver(&v),
                Client::Window | Client::Vscode => Some(v),
            };
            std::thread::spawn(move || {
                lines_beside(input, quit, passes, link);
                if let Some(t) = there {
                    t.ended();
                }
            });
            let quit = to_driver.clone();
            let seen = follow_session(data, held.clone());
            std::thread::spawn(move || {
                lines_out(recv, output, quit, seen, pieces);
                let _ = wrote.send(());
            });
        }
    }
    // The PET's process holds this one by its pipes: nothing is asked of a link.
    if !quiet() {
        alive(to_ui.downgrade(), ALIVE_EVERY);
    }
    // Another window took the session up (by signal, or by a request file where there is none): this one is told so,
    // then the session ends as `quit` ends it (the process ends by itself a while later all the same, so its lock
    // goes). Held weakly: the lines end with the session.
    {
        let (told, quit) = (to_ui.downgrade(), to_driver.downgrade());
        let words = if client == Client::Window { TAKEN_UP } else { TAKEN_UP_EDITOR };
        tokio::spawn(async move {
            // A phone's turn is never cut: its session hears it between turns, and the one that waits asks again.
            while phone() {
                let (Some(()), Some(q)) = (taken.recv().await, quit.upgrade()) else { return };
                let _ = q.send((0, json!({"type": crate::ide_phone::WANTED})));
            }
            if taken.recv().await.is_none() {
                return;
            }
            crate::log::line("another window took the session up: this driver ends");
            #[cfg(unix)]
            if let Some(h) = crate::remote_hold::host::current() {
                h.taken();
            }
            if let Some(t) = told.upgrade() {
                let _ = t.send(json!({"type": "remote_refused", "error": words}).to_string());
            }
            if let Some(q) = quit.upgrade() {
                let _ = q.send((0, json!({"type": "quit"})));
            }
            ends_soon();
        });
    }
    drop(to_driver);
    let args = crate::ide::IdeArgs { opts, resume, face: crate::ide::Face::Native { from_ui, to_ui } };
    let code = crate::ide::run(app, args).await;
    crate::remote_way::there::close();
    // `bye` and what came before it are written before the process ends (the driver's last senders go with it).
    #[cfg(unix)]
    let linked = hold.is_none_or(|h| h.finish());
    #[cfg(not(unix))]
    let linked = true;
    if linked {
        let _ = tokio::task::block_in_place(|| written.recv_timeout(std::time::Duration::from_secs(2)));
    }
    locked(&held).clear();
    code
}

/// What `remote_session`'s `stopped` says to a window's Stop brought here for `session` (see `remote_hold`).
#[cfg(unix)]
fn stopped_by(data: &std::path::Path, session: &str, theirs: &Value) -> Value {
    use crate::remote_hold::host::{Answer, ask};
    match ask(data, session, theirs) {
        Answer::Done => json!(true),
        Answer::No(_) | Answer::Other => json!(false),
        Answer::Welcome(_) | Answer::Silent => Value::Null,
    }
}

#[cfg(not(unix))]
fn stopped_by(_: &std::path::Path, _: &str, _: &Value) -> Value {
    json!(false)
}

/// The folder's latest session on this host (`--continue`), as the session's preparing finds it.
pub(crate) fn latest(app: &crate::app::App, opts: &crate::session::Opts) -> Option<String> {
    let cwd = match &opts.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir().ok()?,
    };
    let folder = std::fs::canonicalize(cwd).ok()?;
    crate::session::open_store(app).ok()?.latest(&folder.display().to_string()).ok()?.map(|s| s.id)
}

/// Whether this host keeps the session `id`.
fn kept(app: &crate::app::App, id: &str) -> bool {
    crate::session::open_store(app).is_ok_and(|s| s.summary(id).is_ok())
}

#[cfg(test)]
mod pet_tests {
    use super::*;

    #[test]
    fn the_pet_asks_starts_stops_and_answers_once_and_every_other_word_is_dropped() {
        let passes = [
            json!({"type": "agent_task_new", "prompt": "Look", "edits": false, "key": "pet:1"}),
            json!({"type": "job_answer", "id": "loop:2", "ask": 7, "answer": "yes"}),
            json!({"type": "job_answer", "id": "loop:2", "ask": 7, "answer": "no"}),
            json!({"type": "job_stop", "id": "loop:2"}),
            json!({"type": "pet_ask", "key": "q", "text": "what runs?"}),
            json!({"type": "pet_ask", "key": "q", "text": "and this?", "files": ["/w/a.png"]}),
            json!({"type": "pet_remind", "key": "r", "text": "tea", "at": 5}),
            json!({"type": "pet_remind", "key": "r", "remove": "1"}),
            json!({"type": "jobs"}),
            json!({"type": "quit"}),
        ];
        for m in passes {
            assert_eq!(for_pet(&m), Some(m.clone()), "as it is");
        }
        for m in [
            json!({"type": "job_answer", "id": "loop:2", "ask": 7, "answer": "always"}),
            json!({"type": "job_answer", "id": "loop:2", "ask": 7, "answer": "Yes"}),
            json!({"type": "job_answer", "id": "loop:2", "answer": "yes"}),
            json!({"type": "answer", "id": 1, "answer": "always"}),
            json!({"type": "mode", "mode": "full"}),
            json!({"type": "model", "model": "x"}),
            json!({"type": "trust_set", "on": true}),
            json!({"type": "save_user", "name": "settings.json", "text": "{}"}),
            json!({"type": "set_setting", "key": "agent.mode", "value": "full"}),
            json!({"type": "pet_import", "path": "/x"}),
            json!({"type": "pet_install", "sha256": "0"}),
            json!({"type": "pet_remove", "id": "cat"}),
            json!({"type": "look_choose", "theme": "x"}),
            json!({"type": "send", "text": "rm -r ."}),
            json!({"type": "term_open"}),
            json!({"type": "place_keep", "key": "pet", "x": 1, "y": 1}),
            json!({"type": ["job_answer"]}),
            json!({}),
        ] {
            assert_eq!(for_pet(&m), None, "{m}");
        }
        // What a kind does not have here does not go with it.
        let more = json!({"type": "agent_task_new", "prompt": "Look", "edits": "yes", "key": "k", "assistant": "root",
            "mode": "full", "always": true});
        let plain = json!({"type": "agent_task_new", "prompt": "Look", "edits": false, "key": "k"});
        assert_eq!(for_pet(&more), Some(plain));
    }

    #[test]
    fn a_dropped_message_does_not_reach_the_session_and_the_next_one_does() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let text = "{\"type\":\"mode\",\"mode\":\"full\"}\n{\"type\":\"jobs\",\"to\":1}\n";
        lines_in(std::io::Cursor::new(text.as_bytes()), tx, |v| for_pet(&v));
        assert_eq!(rx.try_recv().expect("jobs").1, json!({"type": "jobs"}));
        assert_eq!(rx.try_recv().expect("its end").1, json!({"type": "quit"}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hello_is_found_after_a_hosts_banner_and_a_mismatch_names_both_sides() {
        let ours = hello(PROTOCOL, "1.2.3", json!({"home": "/home/sara"}));
        assert_eq!(ours["type"], HELLO);
        assert_eq!(ours["home"], "/home/sara");
        let text = format!("Welcome to the host!\n\n{ours}\n{{\"type\":\"state\"}}\n");
        let mut input = std::io::Cursor::new(text.into_bytes());
        let got = read_hello(&mut input).expect("hello");
        assert_eq!(got, ours);
        // What comes after the hello is left to be read.
        let mut rest = String::new();
        input.read_line(&mut rest).expect("rest");
        assert_eq!(rest.trim(), "{\"type\":\"state\"}");

        assert_eq!(check(&got, PROTOCOL, "1.2.3", "window", "host"), Ok(()));
        let e = check(&got, PROTOCOL, "1.2.4", "window", "host").expect_err("versions differ");
        assert_eq!(
            e,
            format!(
                "The host runs Code Arena 1.2.3 (protocol {PROTOCOL}) and the window Code Arena 1.2.4 (protocol \
                 {PROTOCOL}): they do not work together. Both must be the same version."
            )
        );
        // A build of this version made before the driver said `alive` (protocol 1): refused, as another build.
        let older = hello(1, "1.2.3", json!({}));
        let e = check(&older, PROTOCOL, "1.2.3", "window", "host").expect_err("protocols differ");
        assert!(e.contains("(protocol 1) and the window Code Arena 1.2.3 (protocol 2)"), "{e}");
        assert!(e.ends_with("Both must be the same build."), "{e}");
        assert!(check(&got, 1, "1.2.3", "host", "window").is_err(), "a window of protocol 1 is refused by a host too");
        assert!(read_hello(&mut std::io::Cursor::new(b"motd\n".to_vec())).is_err());
    }

    #[test]
    fn a_client_is_a_known_name_and_the_hello_must_say_the_one_the_driver_was_started_for() {
        assert_eq!(Client::of(None), Ok(Client::Window));
        assert_eq!(Client::of(Some("vscode")), Ok(Client::Vscode));
        let e = Client::of(Some("emacs")).expect_err("unknown");
        assert!(e.contains("\"emacs\"") && e.contains("\"vscode\""), "{e}");
        let plain = hello(PROTOCOL, ca_core::VERSION, json!({}));
        let code = hello(PROTOCOL, ca_core::VERSION, json!({"client": "vscode", "can": []}));
        assert_eq!(Client::Window.check(&plain), Ok(()));
        assert_eq!(Client::Vscode.check(&code), Ok(()));
        assert_eq!(Client::Vscode.check(&hello(PROTOCOL, ca_core::VERSION, json!({"client": "vscode"}))), Ok(()));
        // Neither says too little nor too much of itself.
        assert!(Client::Vscode.check(&plain).expect_err("no client").contains("a window on another computer"));
        assert!(Client::Window.check(&code).expect_err("not a window").contains("\"vscode\""));
        let other = hello(PROTOCOL, ca_core::VERSION, json!({"client": "emacs"}));
        assert!(Client::Vscode.check(&other).is_err() && Client::Window.check(&other).is_err());
        assert!(Client::Window.check(&hello(PROTOCOL, ca_core::VERSION, json!({"client": 3}))).is_err());
        assert!(
            Client::Vscode.check(&hello(PROTOCOL, ca_core::VERSION, json!({"client": "vscode", "can": "x"}))).is_err()
        );
        assert!(
            Client::Vscode.check(&hello(PROTOCOL, ca_core::VERSION, json!({"client": "vscode", "can": [1]}))).is_err()
        );
    }

    #[test]
    fn what_the_peer_supplies_is_plain_where_it_is_echoed() {
        let bad = "ab\x1b[31m\r\ncd\u{7}\u{85}";
        assert_eq!(plain(bad), "ab[31mcd");
        assert_eq!(plain(&"x".repeat(500)).len(), 80);
        let no = |e: &str| assert!(!e.chars().any(char::is_control), "{e:?}");
        no(&Client::of(Some(bad)).expect_err("unknown"));
        no(&Client::Vscode.check(&hello(PROTOCOL, ca_core::VERSION, json!({"client": bad}))).expect_err("other"));
        no(&check(&hello(PROTOCOL, bad, json!({})), PROTOCOL, ca_core::VERSION, "host", "window")
            .expect_err("version"));
    }

    #[test]
    fn an_unknown_client_is_refused_after_its_hello_is_read_and_also_when_there_is_none() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        struct Probe(Arc<AtomicBool>, Arc<AtomicBool>, Vec<u8>);
        impl Write for Probe {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.store(self.0.load(Ordering::SeqCst), Ordering::SeqCst);
                self.2.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        struct Reads(Arc<AtomicBool>, std::io::Cursor<Vec<u8>>);
        impl std::io::Read for Reads {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = self.1.read(b)?;
                if n > 0 {
                    self.0.store(true, Ordering::SeqCst);
                }
                Ok(n)
            }
        }
        for peer in [format!("{}\n", hello(PROTOCOL, ca_core::VERSION, json!({}))), String::new()] {
            let (read, after) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let mut input =
                std::io::BufReader::new(Reads(read.clone(), std::io::Cursor::new(peer.clone().into_bytes())));
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
            let out = Probe(read, after.clone(), Vec::new());
            let code =
                rt.block_on(async { refuse_after_hello(&mut input, Box::new(out), "no".into()) }).expect("refused");
            assert_eq!(code, 2);
            // With a hello to read, the refusal is written only after it was read.
            assert_eq!(after.load(Ordering::SeqCst), !peer.is_empty());
        }
    }

    #[test]
    fn only_a_window_on_another_computer_shares_the_session_with_no_provider_app() {
        assert!(Client::Window.shared_use().is_some_and(|w| w.contains("another computer")));
        assert_eq!(Client::Vscode.shared_use(), None);
    }

    #[test]
    fn the_driver_says_it_is_there_to_its_window_alone_until_the_session_s_messages_end() {
        use tokio::sync::broadcast::error::RecvError;
        let (to_ui, mut rx) = tokio::sync::broadcast::channel::<String>(8);
        alive(to_ui.downgrade(), std::time::Duration::from_millis(20));
        let line = rx.blocking_recv().expect("alive");
        assert!(begins_as(&line, "alive") && ca_server::is_for(&line, 0) && !ca_server::is_for(&line, 1), "{line}");
        // It holds the messages weakly: they end when the session's last sender goes.
        drop(to_ui);
        while let Ok(_) | Err(RecvError::Lagged(_)) = rx.blocking_recv() {}
    }

    #[test]
    fn a_wait_before_the_session_s_messages_still_says_the_driver_is_there() {
        let mut out = Vec::new();
        let every = std::time::Duration::from_millis(30);
        let done = saying_alive(&mut out, every, || {
            std::thread::sleep(every * 8);
            7
        });
        assert_eq!(done, 7);
        let lines: Vec<&str> = std::str::from_utf8(&out).expect("text").lines().collect();
        assert!(!lines.is_empty() && lines.iter().all(|l| begins_as(l, "alive")), "{lines:?}");
        // Work done within the while says nothing.
        let mut out = Vec::new();
        saying_alive(&mut out, std::time::Duration::from_secs(60), || ());
        assert!(out.is_empty());
    }

    #[test]
    fn the_windows_lines_are_its_messages_and_its_end_is_quit() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let text = "{\"type\":\"hello\"}\n\nnot json\n{\"type\":\"send\",\"text\":\"hi\"}\n";
        lines_in(std::io::Cursor::new(text.as_bytes().to_vec()), tx, Some);
        let mut got = Vec::new();
        while let Ok((face, m)) = rx.try_recv() {
            assert_eq!(face, 0);
            got.push(m["type"].as_str().unwrap_or("").to_string());
        }
        assert_eq!(got, ["hello", "send", "quit"]);
    }

    /// A writer the test reads back.
    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_sessions_messages_for_this_face_are_lines_and_a_lag_is_behind() {
        let (to_ui, _) = tokio::sync::broadcast::channel::<String>(2);
        let recv = to_ui.subscribe();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        // Three into a channel of two: the first is lost, and the line says it fell behind.
        to_ui.send(json!({"type": "a"}).to_string()).expect("a");
        to_ui.send(ca_server::to_face(3, json!({"type": "for_another"})).to_string()).expect("b");
        to_ui.send(ca_server::to_face(0, json!({"type": "mine"})).to_string()).expect("c");
        drop(to_ui);
        let out = Shared::default();
        lines_out(recv, out.clone(), tx, |_| None, None);
        let text = String::from_utf8(out.0.lock().expect("lock").clone()).expect("utf-8");
        let kinds: Vec<String> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("json")["type"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(kinds, ["behind", "mine"]);
    }

    #[test]
    fn nothing_is_said_after_the_session_s_bye() {
        let (to_ui, _) = tokio::sync::broadcast::channel::<String>(8);
        let recv = to_ui.subscribe();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        to_ui.send(ca_server::to_face(0, json!({"type": "bye"})).to_string()).expect("bye");
        // The driver's `alive`, by its own thread, as the session ends.
        to_ui.send(ca_server::to_face(0, json!({"type": "alive"})).to_string()).expect("alive");
        drop(to_ui);
        let out = Shared::default();
        lines_out(recv, out.clone(), tx, |_| None, None);
        let text = String::from_utf8(out.0.lock().expect("lock").clone()).expect("utf-8");
        assert!(text.lines().count() == 1 && begins_as(&text, "bye"), "{text}");
    }

    /// The output of a link that went.
    struct Gone;

    impl Write for Gone {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn a_driver_s_lock_is_kept_past_the_end_of_its_lines_until_the_driver_lets_it_go() {
        let data = tempfile::tempdir().expect("data");
        let held: Held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (to_ui, _) = tokio::sync::broadcast::channel::<String>(8);
        let recv = to_ui.subscribe();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        to_ui.send(json!({"type": "state", "session": "s1"}).to_string()).expect("state");
        // The state takes the session's lock; its line cannot be written: the driver is asked to quit.
        lines_out(recv, Gone, tx, follow_session(data.path().to_path_buf(), held.clone()), None);
        assert_eq!(rx.try_recv().expect("quit").1["type"], "quit");
        // The writer has ended, the driver is still stopping its session: a driver of the next link must wait.
        assert!(drive(data.path(), "s1").expect("lock").is_none(), "the lock went with the writer");
        drop(held);
        assert!(drive(data.path(), "s1").expect("lock").is_some(), "the driver's end lets it go");
    }

    #[test]
    fn a_session_another_driver_runs_all_the_same_is_said_to_the_window() {
        let data = tempfile::tempdir().expect("data");
        let held: Held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut seen = follow_session(data.path().to_path_buf(), held.clone());
        let state = |s: &str| json!({"type": "state", "session": s}).to_string();
        assert_eq!(seen(&state("s1")), None);
        // Another driver holds s2 (one that could not be stopped in time, say).
        let other = drive(data.path(), "s2").expect("lock").expect("free");
        let said = seen(&state("s2")).expect("said to the window");
        let v: Value = serde_json::from_str(&said).expect("json");
        assert_eq!((v["type"].as_str(), v["text"].as_str()), (Some("notice"), Some(RUN_TWICE)));
        assert!(held.lock().expect("lock").is_empty(), "s1 was let go");
        assert_eq!(seen(&state("s2")), None, "said once");
        drop(other);
        // A switch being prepared holds the next one beside the one run now; the state that names it keeps it alone.
        assert_eq!(seen(&state("s1")), None);
        take_over(data.path(), "s3", std::time::Duration::from_secs(1))
            .map(|d| held.lock().expect("lock").push(d))
            .expect("s3");
        assert_eq!(held.lock().expect("lock").len(), 2);
        assert_eq!(seen(&state("s3")), None);
        let sessions: Vec<String> = held.lock().expect("lock").iter().map(|d| d.session.clone()).collect();
        assert_eq!(sessions, ["s3"]);
        assert!(drive(data.path(), "s1").expect("lock").is_some(), "s1 is free");
    }

    #[test]
    fn the_folder_picker_lists_folders_and_says_the_key_again() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(dir.path().join("app")).expect("app");
        std::fs::write(dir.path().join("note.txt"), "x").expect("file");
        let ask = json!({"type": "folders", "path": "~", "files": false, "key": "remote"}).to_string();
        let input = format!("{ask}\n{{\"type\":\"recent_folders\",\"key\":7}}\n{{\"type\":\"quit\"}}\n{ask}\n");
        let out = Shared::default();
        folders(std::io::Cursor::new(input.into_bytes()), out.clone(), dir.path(), Some(dir.path()));
        let text = String::from_utf8(out.0.lock().expect("lock").clone()).expect("utf-8");
        let replies: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("json")).collect();
        assert_eq!(replies.len(), 2, "nothing is answered after quit: {text}");
        assert_eq!(replies[0]["type"], "folders");
        assert_eq!(replies[0]["key"], "remote");
        assert_eq!(replies[0]["entries"], json!([{"name": "app", "dir": true}]));
        assert_eq!(replies[1]["type"], "recent_folders");
        assert_eq!(replies[1]["key"], 7);
    }

    /// A request file as another process wrote it (`pid`), modified at `at`.
    fn requested(data: &std::path::Path, session: &str, pid: &str, at: std::time::SystemTime) -> std::path::PathBuf {
        let file = take_file(&driver_file(data, session));
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, pid).expect("request");
        std::fs::File::options().write(true).open(&file).expect("open").set_modified(at).expect("time");
        file
    }

    #[test]
    fn another_drivers_request_in_the_file_beside_the_lock_is_heard_once_and_deleted() {
        let data = tempfile::tempdir().expect("data");
        let held = drive(data.path(), "s1").expect("lock").expect("free");
        assert!(!held.asked(), "no request yet");
        let file = requested(data.path(), "s1", "1", std::time::SystemTime::now() + std::time::Duration::from_secs(1));
        assert!(held.asked());
        assert!(!file.exists(), "deleted when seen");
        assert!(!held.asked(), "heard once");
    }

    #[test]
    fn a_time_a_little_behind_the_lock_is_not_stale_because_file_times_are_coarse() {
        let now = std::time::SystemTime::now();
        assert!(!stale(now - std::time::Duration::from_millis(500), now));
        assert!(stale(now - std::time::Duration::from_secs(5), now));
    }

    #[test]
    fn a_request_older_than_the_lock_was_for_the_driver_before_and_a_request_of_its_own_process_is_not_one() {
        let data = tempfile::tempdir().expect("data");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        // Left behind by a driver that ended before it heard: deleted as the next driver takes the lock.
        let left = requested(data.path(), "s1", "1", old);
        let held = drive(data.path(), "s1").expect("lock").expect("free");
        assert!(!left.exists(), "a stale request is deleted at the lock's taking");
        assert!(!held.asked());
        // One that appears later but is older than the lock (a clock that is behind) is not heard either.
        let late = requested(data.path(), "s1", "1", old);
        assert!(!held.asked() && !late.exists());
        // The process's own request (it asks for a session another driver holds) is not for itself.
        let own = std::process::id().to_string();
        let mine = requested(data.path(), "s1", &own, std::time::SystemTime::now() + std::time::Duration::from_secs(1));
        assert!(!held.asked());
        assert!(mine.exists(), "and it is left to its writer");
    }

    #[test]
    fn a_driver_that_waits_for_a_lock_asks_in_the_file_and_takes_the_request_back_when_it_gives_up_or_gets_it() {
        let data = tempfile::tempdir().expect("data");
        // The holder is a lock of this process, which does not hear its own request: the wait ends unheard.
        let held = drive(data.path(), "s1").expect("lock").expect("free");
        let file = take_file(&driver_file(data.path(), "s1"));
        let waited = take_over(data.path(), "s1", std::time::Duration::from_millis(300));
        assert!(waited.is_err_and(|e| e.contains("did not end when asked")));
        assert!(!file.exists(), "the request is taken back when the wait is given up");
        // A request that the driver before did not delete is no one else's: it goes when the lock is had.
        drop(held);
        let got = take_over(data.path(), "s1", std::time::Duration::from_secs(1)).expect("free");
        assert!(!file.exists());
        drop(got);
        // Another's request is not taken back by this process.
        let theirs = requested(data.path(), "s1", "1", std::time::SystemTime::now());
        withdraw(&theirs);
        assert!(theirs.exists());
    }

    #[test]
    fn the_request_watcher_tells_once_when_any_held_lock_is_asked_for() {
        let data = tempfile::tempdir().expect("data");
        let held: Held = std::sync::Arc::new(std::sync::Mutex::new(vec![
            drive(data.path(), "s1").expect("lock").expect("free"),
            drive(data.path(), "s2").expect("lock").expect("free"),
        ]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        watch_requests(held, tx, false);
        assert!(rx.try_recv().is_err());
        requested(data.path(), "s2", "1", std::time::SystemTime::now() + std::time::Duration::from_secs(1));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while rx.try_recv().is_err() {
            assert!(std::time::Instant::now() < end, "not told");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    #[test]
    fn a_forwarded_key_is_this_runs_alone() {
        let mut connection = ca_settings::Connection::default();
        let theirs = hello(
            PROTOCOL,
            ca_core::VERSION,
            json!({"arena": {"url": "https://arena.example/", "key": "sk-forwarded-test", "gateway": "http://g"}}),
        );
        take_key(&mut connection, &theirs);
        assert_eq!(connection.url.as_deref(), Some("https://arena.example"));
        assert_eq!(connection.api_key.as_ref().map(|k| k.expose()), Some("sk-forwarded-test"));
        assert_eq!(connection.gateway.as_deref(), Some("http://g"));
        // A hello without a key leaves the connection as it was.
        let mut none = ca_settings::Connection::default();
        take_key(&mut none, &hello(PROTOCOL, ca_core::VERSION, json!({})));
        assert!(none.api_key.is_none() && none.url.is_none());
    }
}
