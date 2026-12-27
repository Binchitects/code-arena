//! The host's side of a held session (see [`super`]): the driver's links, what holds it when none is there, and the
//! relay that joins a new link to it.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ca_settings::env::{HOLD_LIMIT, HOLD_LOOK};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::{MOST_TOOK, Queued, Work};
use crate::ide_chat::times::TurnTimes;
use crate::lost_output::Stream;
use crate::overview::face;
use crate::remote_face::{Held as Locks, PROTOCOL, TAKEN_UP_END, Wrote, drive, holder, lines_to, write_line};
use crate::remote_way::{Pieces, there};

/// The most bytes of a socket's path: past it (108 on Linux, 104 on macOS) none can be bound.
const MOST_PATH: usize = 100;
/// How long either end of the socket is waited for while a link is joined.
const ANSWER: Duration = Duration::from_secs(5);
/// The most of a line read while a link is joined: a certificate that goes along with a lent key is the longest.
const MOST_LINE: u64 = 1024 * 1024;
/// The longest key of a `send` kept for the list: the window's own are far shorter.
const MOST_KEY: usize = 128;
/// How often a held driver looks whether anything is left to do.
const LOOK: Duration = Duration::from_secs(5);
/// How long a held session whose terminals alone are open goes on after its last work.
const TERMINALS: Duration = Duration::from_secs(30 * 60);
/// How long the word of a held session that ended is kept for its window.
const KEEP_WORD: Duration = Duration::from_secs(7 * 24 * 3600);
/// A line of the holder's own among the session's, for nobody's face ([`Hold::caught_up`]).
const MARK: &str = "hold_mark";
/// How long a driver asked to end is waited for by `code-arena sessions --stop`.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// Why a session that can be held ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Nothing was left to do.
    Done,
    /// It went on without its window for as long as it may.
    Limit,
    /// The person stopped it from elsewhere, or the host did.
    Stopped,
    /// Another window took it up.
    Taken,
    /// Its window said `quit`.
    Quit,
}

impl Why {
    fn name(self) -> &'static str {
        match self {
            Why::Done => "done",
            Why::Limit => "limit",
            Why::Stopped => "stopped",
            Why::Taken => "taken",
            Why::Quit => "quit",
        }
    }
}

/// How long a session goes on without its window, and how often it is looked at.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub keep: Duration,
    pub look: Duration,
}

impl Limits {
    /// The person's `remote.keepAfterDrop`; `None`: a dropped link ends the session. The two variables are the tests',
    /// and the time they give is never longer than the setting's.
    pub fn of(settings: &ca_settings::Settings) -> Option<Limits> {
        let ms = |name: &str| settings.env().get(name).and_then(|v| v.parse().ok()).map(Duration::from_millis);
        let minutes = settings.persons(&ca_settings::schema::REMOTE_KEEP_AFTER_DROP).as_u64().unwrap_or(0);
        let set = Duration::from_secs(minutes * 60);
        let keep = ms(HOLD_LIMIT).map_or(set, |t| t.min(set));
        (!keep.is_zero()).then(|| Limits { keep, look: ms(HOLD_LOOK).unwrap_or(LOOK) })
    }

    fn minutes(self) -> u64 {
        self.keep.as_secs().div_ceil(60).max(1)
    }
}

/// Since when no link is there.
#[derive(Clone, Copy)]
struct Since {
    at: SystemTime,
    clock: Instant,
}

/// The driver's links, all under one lock: what a link says is taken, and one takes another's place, one at a time.
struct Links {
    /// The number of the present link: what an earlier one still says, or its end, counts no more.
    n: u64,
    /// No link is there.
    held: Option<Since>,
    ended: Option<Why>,
    /// The keys of the last `send`s read, of whatever link.
    took: VecDeque<String>,
    queued: Queued,
    /// The present link's socket (none for the first link, which is the process's own input and output).
    socket: Option<UnixStream>,
    /// The driver was asked what it works on, and what it said.
    asked: Option<Instant>,
    said: Option<Work>,
    idle: u32,
    worked: Instant,
}

impl Links {
    /// What the driver said it works on when it was looked at (`None`: it was too busy to say): whether nothing is left
    /// that the session goes on for. Idle twice in a row, so that the moment between two turns is not its end; and with
    /// terminals open not before their time ([`TERMINALS`]) is past since it last worked.
    fn rests(&mut self, said: Option<Work>, now: Instant) -> bool {
        match said {
            Some(w) if !w.busy => {
                self.idle += 1;
                self.idle >= 2 && (w.terminals == 0 || now.duration_since(self.worked) >= TERMINALS)
            }
            _ => {
                (self.idle, self.worked) = (0, now);
                false
            }
        }
    }
}

/// A driver whose session goes on when its link drops.
pub struct Hold {
    data: PathBuf,
    /// The driver's, for what a link brings with it.
    rt: tokio::runtime::Handle,
    limits: Limits,
    /// What the window shows to take the session up: in memory alone, here and there.
    key: String,
    locks: Locks,
    to_driver: mpsc::UnboundedSender<(u64, Value)>,
    /// Weak: the session's lines end with the session.
    to_ui: broadcast::WeakSender<String>,
    turns: Mutex<Option<Arc<TurnTimes>>>,
    links: Mutex<Links>,
    output: Mutex<[Stream; 2]>,
    /// Told as a link has written the session's last word.
    wrote: std::sync::mpsc::Sender<()>,
    /// How many marks [`Hold::listen`] was given and has come to ([`Hold::caught_up`]).
    marks: [std::sync::atomic::AtomicU64; 2],
    /// A link changed the Arena key the session is to use.
    rekeyed: std::sync::atomic::AtomicBool,
}

static CURRENT: OnceLock<Arc<Hold>> = OnceLock::new();

/// This process's, once it can be held.
pub fn current() -> Option<&'static Arc<Hold>> {
    CURRENT.get()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn drivers(data: &Path) -> PathBuf {
    data.join("drivers")
}

/// A driver's own file beside the locks: `PID.sock`, `PID.log`, `PID.held`.
fn own(data: &Path, pid: u32, what: &str) -> PathBuf {
    drivers(data).join(format!("{pid}.{what}"))
}

/// The word a held session leaves for its window as it ends.
fn word_file(data: &Path, session: &str) -> PathBuf {
    crate::remote_face::driver_file(data, session).with_extension("went")
}

/// A key's SHA-256: all that a file may hold of it.
fn mark(key: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(key.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn new_key() -> std::io::Result<String> {
    use ring::rand::SecureRandom as _;
    let mut b = [0u8; 32];
    ring::rand::SystemRandom::new().fill(&mut b).map_err(|_| std::io::Error::other("no random numbers"))?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn ms_of(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A file only its owner reads, written whole or not at all.
fn write_own(file: &Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension(format!("{}.new", std::process::id()));
    let _ = std::fs::remove_file(&new);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    f.write_all(text.as_bytes())?;
    std::fs::rename(&new, file)
}

fn say(out: &mut impl Write, v: &Value) -> std::io::Result<()> {
    write_line(out, &v.to_string()).and_then(|()| out.flush())
}

/// A line of the other end's, `None` when none came in time or it is no message.
fn hear(input: &mut impl BufRead) -> Option<Value> {
    let mut line = String::new();
    input.take(MOST_LINE).read_line(&mut line).ok()?;
    serde_json::from_str(line.trim()).ok()
}

/// What drivers that were killed left behind: a socket nobody answers on, with that process's other files; and the
/// words of sessions whose window never came back for them.
fn clear_left(dir: &Path) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.path();
        let old = || e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > KEEP_WORD));
        match file.extension().and_then(|x| x.to_str()) {
            Some("sock") => {
                let refused = UnixStream::connect(&file)
                    .is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::ConnectionRefused));
                if refused {
                    for what in ["sock", "log", "held"] {
                        let _ = std::fs::remove_file(file.with_extension(what));
                    }
                }
            }
            Some("went" | "new") if old() => {
                let _ = std::fs::remove_file(&file);
            }
            _ => {}
        }
    }
}

/// This driver's own files taken away as it ends, its socket last: while that is there the others are.
pub fn clear_own(data: &Path) {
    there::close();
    for what in ["held", "log", "sock"] {
        let _ = std::fs::remove_file(own(data, std::process::id(), what));
    }
}

/// Since when the driver `pid` of this data folder is without a link, when it is.
pub fn held_since(data: &Path, pid: u32) -> Option<SystemTime> {
    std::fs::metadata(own(data, pid, "held")).and_then(|m| m.modified()).ok()
}

/// The word that a held session of `key` left as it ended, taken: `took`, `ended`, `from`, `to`.
pub fn word(data: &Path, session: &str, key: &str) -> Option<Value> {
    let file = word_file(data, session);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
    if v["key"].as_str() != Some(mark(key).as_str()) {
        return None;
    }
    let _ = std::fs::remove_file(&file);
    Some(v)
}

/// The channels of the driver that is to be held.
pub struct Wires {
    pub to_driver: mpsc::UnboundedSender<(u64, Value)>,
    pub to_ui: broadcast::Sender<String>,
    /// Told once a link has written the session's last word.
    pub wrote: std::sync::mpsc::Sender<()>,
}

impl Hold {
    /// This process's driver made one that can be held: its socket bound, its HUP taken (before `ide::run` listens for
    /// what stops the program), its watches begun. Its first link is number 1, and there already. `follow` is shown
    /// every line of the session's, linked or not.
    pub fn begin(
        data: &Path,
        limits: Limits,
        locks: Locks,
        wires: Wires,
        follow: impl FnMut(&str) -> Option<String> + Send + 'static,
    ) -> anyhow::Result<Arc<Hold>> {
        use anyhow::Context as _;
        let dir = drivers(data);
        std::fs::create_dir_all(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        clear_left(&dir);
        let path = own(data, std::process::id(), "sock");
        anyhow::ensure!(path.as_os_str().len() <= MOST_PATH, "the path {} is too long for a socket", path.display());
        // Under its name once it answers: another driver takes away one that refuses ([`clear_left`]).
        let new = path.with_extension("new");
        let _ = std::fs::remove_file(&new);
        let listener = UnixListener::bind(&new).with_context(|| new.display().to_string())?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&new, &path)?;
        let mut hup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
        crate::lost_output::outlive();
        let key = new_key()?;
        crate::log::hide(&key);
        let heard = wires.to_ui.subscribe();
        let hold = Arc::new(Hold {
            data: data.to_path_buf(),
            rt: tokio::runtime::Handle::current(),
            limits,
            key,
            locks,
            to_driver: wires.to_driver,
            to_ui: wires.to_ui.downgrade(),
            turns: Mutex::new(None),
            links: Mutex::new(Links {
                n: 1,
                held: None,
                ended: None,
                took: VecDeque::new(),
                queued: Queued::default(),
                socket: None,
                asked: None,
                said: None,
                idle: 0,
                worked: Instant::now(),
            }),
            output: Mutex::new([Stream::out(), Stream::err()]),
            wrote: wires.wrote,
            marks: Default::default(),
            rekeyed: false.into(),
        });
        let _ = CURRENT.set(hold.clone());
        let h = hold.clone();
        tokio::spawn(async move {
            // It says that the login this process was started by has ended, and so the first link; a later one's is
            // another's.
            while hup.recv().await.is_some() {
                h.lost(1);
            }
        });
        let h = hold.clone();
        std::thread::spawn(move || {
            for link in listener.incoming().flatten() {
                let h = h.clone();
                std::thread::spawn(move || h.joined(link));
            }
        });
        let h = hold.clone();
        std::thread::spawn(move || h.listen(heard, follow));
        let h = hold.clone();
        std::thread::spawn(move || h.watch());
        Ok(hold)
    }

    /// The key the window shows next time, and how many minutes the session goes on without a link.
    pub fn words(&self) -> (&str, u64) {
        (&self.key, self.limits.minutes())
    }

    /// The turns' clock of the driver's: which one runs, as it is now.
    pub fn follow_turns(&self, turns: Arc<TurnTimes>) {
        *lock(&self.turns) = Some(turns);
    }

    fn turn_now(&self) -> Option<u64> {
        lock(&self.turns).as_ref().and_then(|t| t.began_at())
    }

    /// The driver's answer to `hold_look`.
    pub fn looked(&self, work: Work) {
        lock(&self.links).said = Some(work);
    }

    /// Whether the session is still to take up the Arena key a link brought (asked once for each).
    pub fn key_changed(&self) -> bool {
        self.rekeyed.swap(false, std::sync::atomic::Ordering::SeqCst)
    }

    /// Every line of link `n`'s input, given to the driver for as long as it is the present one; then its end. `beside`:
    /// its number among the links of the channels beside the session (`remote_way`; 0: it carries none).
    pub fn reads(&self, n: u64, beside: u64, input: impl BufRead) {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            if beside > 0 && crate::remote_face::begins_as(&line, "way") {
                match crate::remote_face::beside(beside, &line) {
                    Ok(()) => continue,
                    Err(()) => break,
                }
            }
            let Some(m) = serde_json::from_str::<Value>(&line).ok().filter(Value::is_object) else {
                crate::log::line("the window sent a line that is not a message: passed over");
                continue;
            };
            // Under the lock an attach raises the number and reads `took` under: nothing of this link is taken after
            // that list was made, and what was taken before is in it.
            let mut l = lock(&self.links);
            if l.n != n || l.held.is_some() || l.ended.is_some() {
                return;
            }
            if m["type"] == "quit" {
                l.ended = Some(Why::Quit);
            }
            if m["type"] == "send"
                && let Some(k) = m["key"].as_str().filter(|k| k.len() <= MOST_KEY)
            {
                l.took.push_back(k.to_string());
                if l.took.len() > MOST_TOOK {
                    l.took.pop_front();
                }
            }
            if self.to_driver.send((0, m)).is_err() {
                return;
            }
        }
        self.lost(n);
    }

    /// The session's lines written to link `n` for as long as it is the present one, to its last word, and `pieces`
    /// between them.
    pub fn writes(&self, n: u64, from: broadcast::Receiver<String>, out: impl Write, pieces: Option<Pieces>) {
        let mine = || {
            let l = lock(&self.links);
            l.n == n && l.held.is_none()
        };
        match lines_to(from, out, mine, |_| None, pieces) {
            Wrote::All => drop(self.wrote.send(())),
            Wrote::Failed => self.lost(n),
            Wrote::Left => {}
        }
    }

    /// Link `n` dropped. Nothing when it is not the present one: the end of a link that dropped unheard comes much
    /// later, when another has taken its place.
    fn lost(&self, n: u64) {
        let mut l = lock(&self.links);
        if l.n != n || l.held.is_some() || l.ended.is_some() {
            return;
        }
        // What the link carried beside the session ends with it: under the lock, as the next link's begins.
        if let Some(t) = there::current() {
            t.ended();
        }
        let now = Instant::now();
        l.held = Some(Since { at: SystemTime::now(), clock: now });
        (l.socket, l.asked, l.said, l.idle, l.worked) = (None, None, None, 0, now);
        // The window's face left, as a page's does: what it said of itself (that the person is at it) holds no more.
        let _ = self.to_driver.send((0, json!({"type": "bye"})));
        ca_session::live::set_face(face::HELD);
        let _ = write_own(&own(&self.data, std::process::id(), "held"), "");
        drop(l);
        crate::log::line("the link to the window dropped: the session goes on without it");
        self.output(true);
    }

    /// The process's own output goes to `drivers/PID.log` once nobody reads it; `now`: whether anybody does or not
    /// (the link it goes to is gone, another's or silent).
    fn output(&self, now: bool) {
        let log = own(&self.data, std::process::id(), "log");
        for s in lock(&self.output).iter_mut() {
            if !now && !s.lost(false) {
                continue;
            }
            let open = || Ok(std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&log)?);
            if let Err(e) = s.move_to(open) {
                crate::log::line(&format!("the driver's output is lost with its link: {e:#}"));
            }
        }
    }

    /// The session is to end: the driver is told `quit`, and the process ends by itself a while later all the same.
    fn end(&self, l: &mut Links, why: Why) {
        l.ended = Some(why);
        self.leave_word(l, why);
        crate::log::line(&format!("the session that went on without its window ends ({})", why.name()));
        let _ = self.to_driver.send((0, json!({"type": "quit"})));
        let data = self.data.clone();
        std::thread::spawn(move || {
            std::thread::sleep(TAKEN_UP_END);
            clear_own(&data);
            crate::end_started();
            std::process::exit(128 + 15);
        });
    }

    /// How the session ended is left for its window: what of the window's messages it read, why it ended, and since
    /// when it was without a link.
    fn leave_word(&self, l: &Links, why: Why) {
        // Read before the session's own lock goes with the process.
        let Some(session) = crate::remote_face::locked(&self.locks).first().map(|d| d.session.clone()) else { return };
        let took: Vec<&String> = l.took.iter().filter(|k| !l.queued.waits(k)).collect();
        let v = json!({"key": mark(&self.key), "took": took, "ended": why.name(),
                       "from": l.held.map(|h| ms_of(h.at)), "to": ms_of(SystemTime::now())});
        if let Err(e) = write_own(&word_file(&self.data, &session), &v.to_string()) {
            crate::log::line(&format!("how the session ended could not be left for its window: {e}"));
        }
    }

    /// Another window takes the session up: the driver is told so by who heard it.
    pub fn taken(&self) {
        let mut l = lock(&self.links);
        if l.ended.is_none() {
            l.ended = Some(Why::Taken);
            if l.held.is_some() {
                self.leave_word(&l, Why::Taken);
            }
        }
    }

    /// The session has ended. Whether a link is there to have its last word.
    pub fn finish(&self) -> bool {
        let mut l = lock(&self.links);
        if l.ended.is_none() {
            // The host's own doing (a TERM).
            l.ended = Some(Why::Stopped);
            if l.held.is_some() {
                self.leave_word(&l, Why::Stopped);
            }
        }
        clear_own(&self.data);
        l.held.is_none()
    }

    /// Every line the session says, linked or not: its lock follows it, and what waits behind its turn is known.
    fn listen(&self, mut heard: broadcast::Receiver<String>, mut follow: impl FnMut(&str) -> Option<String>) {
        use broadcast::error::RecvError;
        loop {
            match heard.blocking_recv() {
                Ok(line) if crate::remote_face::begins_as(&line, MARK) => {
                    self.marks[1].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                Ok(line) => {
                    if let Some(more) = follow(&line)
                        && let Some(t) = self.to_ui.upgrade()
                    {
                        let _ = t.send(more);
                    }
                    let mut l = lock(&self.links);
                    if let Some(refused) = l.queued.see(&line) {
                        l.took.retain(|k| *k != refused);
                    }
                }
                // Which session it is may be among what was missed: asked for a face that is nobody's.
                Err(RecvError::Lagged(_)) => {
                    let _ = self.to_driver.send((u64::MAX, json!({"type": "state"})));
                }
                Err(RecvError::Closed) => return,
            }
        }
    }

    /// Waits until [`Hold::listen`] has come to what the session says now: a message it refused just before is then not
    /// among those it took.
    fn caught_up(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        let Some(to_ui) = self.to_ui.upgrade() else { return };
        let mark = self.marks[0].fetch_add(1, SeqCst) + 1;
        let _ = to_ui.send(ca_server::to_face(u64::MAX, json!({"type": MARK, "n": mark})).to_string());
        let end = Instant::now() + Duration::from_secs(1);
        while self.marks[1].load(SeqCst) < mark && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// While no link is there: the session ends once nothing is left to do, or its time is up.
    fn watch(&self) {
        let step = Duration::from_secs(1).min(self.limits.look).min(self.limits.keep);
        while self.to_ui.upgrade().is_some() {
            std::thread::sleep(step);
            self.output(false);
            let mut l = lock(&self.links);
            let Some(since) = l.held.filter(|_| l.ended.is_none()) else { continue };
            // Said again: the session's own start says what it is worked with, and a link may drop before that.
            ca_session::live::set_face(face::HELD);
            if since.clock.elapsed() >= self.limits.keep {
                self.end(&mut l, Why::Limit);
                continue;
            }
            if l.asked.is_some_and(|a| a.elapsed() < self.limits.look) {
                continue;
            }
            if l.asked.is_some() {
                let said = l.said.take();
                if l.rests(said, Instant::now()) {
                    self.end(&mut l, Why::Done);
                    continue;
                }
            }
            l.asked = Some(Instant::now());
            let _ = self.to_driver.send((0, json!({"type": "hold_look"})));
        }
    }

    /// A connection on the socket: a new link of the window's, or a word from this host.
    fn joined(self: Arc<Self>, link: UnixStream) {
        let _ = link.set_read_timeout(Some(ANSWER));
        let _ = link.set_write_timeout(Some(ANSWER));
        let (Ok(mut out), Ok(input)) = (link.try_clone(), link.try_clone()) else { return };
        let mut input = BufReader::new(input);
        let Some(m) = hear(&mut input) else { return };
        let refused = |out: &mut UnixStream, why: &str| {
            crate::log::line(&format!("a link to the session was refused ({why})"));
            let _ = say(out, &json!({"type": "hold_refused", "why": why}));
        };
        let runs = |s: &Value| crate::remote_face::locked(&self.locks).iter().any(|d| s == d.session.as_str());
        if m["type"] == "hold_stop" {
            if !runs(&m["session"]) {
                return refused(&mut out, "session");
            }
            let mut l = lock(&self.links);
            if l.ended.is_none() {
                if l.held.is_none() {
                    drop(l);
                    return refused(&mut out, "linked");
                }
                self.end(&mut l, Why::Stopped);
            }
            drop(l);
            let _ = say(&mut out, &json!({"type": "hold_done"}));
            return;
        }
        if m["type"] != "hold_hello" {
            return;
        }
        if m["protocol"] != PROTOCOL || m["version"] != ca_core::VERSION {
            return refused(&mut out, "version");
        }
        // Told apart by their marks, whose comparing says nothing of the key.
        if m["key"].as_str().is_none_or(|k| mark(k) != mark(&self.key)) {
            let linked = lock(&self.links).held.is_none();
            return refused(&mut out, if linked { "other" } else { "key" });
        }
        if !runs(&m["session"]) {
            return refused(&mut out, "session");
        }
        // Heard from before the link is the present one: nothing said between the two is lost.
        let Some(from) = self.to_ui.upgrade().map(|t| t.subscribe()) else { return refused(&mut out, "ending") };
        self.caught_up();
        let mut l = lock(&self.links);
        if l.ended.is_some() {
            drop(l);
            return refused(&mut out, "ending");
        }
        // The turn it was pressed in, never a later one.
        if m["stop"].as_u64().is_some_and(|at| self.turn_now() == Some(at)) {
            let _ = self.to_driver.send((0, json!({"type": "stop"})));
        }
        if m["only"] == true {
            if m["end"] == true {
                self.end(&mut l, Why::Stopped);
            }
            drop(l);
            let _ = say(&mut out, &json!({"type": "hold_done"}));
            return;
        }
        l.n += 1;
        let n = l.n;
        l.held = None;
        let took = l.took.clone();
        if let Some(before) = std::mem::replace(&mut l.socket, link.try_clone().ok()) {
            let _ = before.shutdown(std::net::Shutdown::Both);
        }
        ca_session::live::set_face(face::REMOTE);
        let _ = std::fs::remove_file(own(&self.data, std::process::id(), "held"));
        // A window that took a session up brings the way with it, whatever the one before it did.
        let pieces = if m["way"] == true {
            Some(self.rt.block_on(async { there::begin(&self.data) }).link())
        } else {
            if let Some(t) = there::current() {
                t.ended();
            }
            None
        };
        drop(l);
        crate::log::line("the window is back: its session goes on with it");
        // What the process says goes to the link before, which may be there and silent: nothing may wait on it.
        self.output(true);
        if crate::remote_face::forwarded_again(&m) {
            self.rekeyed.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.to_driver.send((0, json!({"type": "hold_key"})));
        }
        let welcome = json!({"type": "hold_welcome", "took": took, "keeps_min": self.limits.minutes()});
        if say(&mut out, &welcome).is_err() {
            return self.lost(n);
        }
        let _ = link.set_read_timeout(None);
        let _ = link.set_write_timeout(None);
        let h = self.clone();
        let beside = pieces.as_ref().map_or(0, Pieces::link);
        std::thread::spawn(move || {
            h.writes(n, from, &out, pieces);
            // The relay ends with the last word it carried.
            let _ = out.shutdown(std::net::Shutdown::Both);
        });
        self.reads(n, beside, input);
    }
}

/// What a driver that may hold the session answered to a window's `attach`.
pub enum Answer {
    /// The session is taken up: carried by [`carry`].
    Welcome(Carried),
    /// The Stop is taken (`only`).
    Done,
    /// It takes nobody up, or not this window; or nothing that holds sessions runs it.
    No(String),
    /// Another window is at it now.
    Other,
    /// It is there and did not answer in time.
    Silent,
}

/// The socket of a held session that took this process's link.
pub struct Carried {
    link: UnixStream,
    input: BufReader<UnixStream>,
    said: Value,
}

/// Connected to the driver that has `session`'s lock, or why there is none.
fn reach(data: &Path, session: &str) -> Result<UnixStream, String> {
    // A number left in a lock nobody holds names nobody.
    if matches!(drive(data, session), Ok(Some(_))) {
        return Err("nobody".into());
    }
    let pid = holder(data, session).and_then(|p| u32::try_from(p).ok()).filter(|p| *p != std::process::id());
    let pid = pid.ok_or("nobody")?;
    let link = UnixStream::connect(own(data, pid, "sock")).map_err(|e| e.to_string())?;
    let _ = link.set_read_timeout(Some(ANSWER));
    let _ = link.set_write_timeout(Some(ANSWER));
    Ok(link)
}

/// The driver that has `session`'s lock asked, with the window's own hello (`theirs`), to take the window's new link.
pub fn ask(data: &Path, session: &str, theirs: &Value) -> Answer {
    let link = match reach(data, session) {
        Ok(l) => l,
        Err(no) => return Answer::No(no),
    };
    let attach = &theirs["attach"];
    let hello = json!({
        "type": "hold_hello", "protocol": PROTOCOL, "version": ca_core::VERSION, "session": session,
        "key": attach["key"], "stop": attach["stop"], "only": attach["only"], "end": attach["end"],
        "arena": theirs["arena"], "ca": theirs["ca"], "way": theirs["way"], "door": theirs["door"],
        "project": theirs["project"],
    });
    let (Ok(input), true) = (link.try_clone(), say(&mut &link, &hello).is_ok()) else { return Answer::Silent };
    let mut input = BufReader::new(input);
    let Some(said) = hear(&mut input) else { return Answer::Silent };
    match said["type"].as_str() {
        Some("hold_welcome") => Answer::Welcome(Carried { link, input, said }),
        Some("hold_done") => Answer::Done,
        _ if said["why"] == "other" => Answer::Other,
        _ => Answer::No(said["why"].as_str().unwrap_or("?").chars().take(20).collect()),
    }
}

/// All that comes, each part on its way as it comes. Not `std::io::copy`: on Linux that has the kernel move it from the
/// socket to the pipe (`splice`), and who reads the pipe was seen to hear of a part only with the next (Linux 7.0): what
/// the session said came every five seconds, with its `alive`.
fn passed(from: &mut impl BufRead, to: &mut impl Write) -> std::io::Result<()> {
    loop {
        let n = match from.fill_buf() {
            Ok([]) => return Ok(()),
            Ok(part) => {
                to.write_all(part)?;
                to.flush()?;
                part.len()
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => 0,
            Err(e) => return Err(e),
        };
        from.consume(n);
    }
}

/// The window's link carried to and from the held driver until either ends. What was read of the window's after its
/// hello is in `input` still, and goes first.
pub fn carry(
    c: Carried,
    key: &str,
    mut input: impl BufRead + Send + 'static,
    mut out: impl Write,
) -> std::io::Result<()> {
    let Carried { link, input: mut from, said } = c;
    link.set_read_timeout(None)?;
    link.set_write_timeout(None)?;
    say(
        &mut out,
        &json!({"type": "remote_session", "attached": true, "key": key, "keeps_min": said["keeps_min"],
                "took": said["took"]}),
    )?;
    let mut to = link.try_clone()?;
    std::thread::spawn(move || {
        let _ = passed(&mut input, &mut to);
        // The window's end is the driver's to hear, which may still say its last word.
        let _ = to.shutdown(std::net::Shutdown::Write);
    });
    let _ = passed(&mut from, &mut out);
    out.flush()
}

/// `code-arena sessions --stop ID` on the host: a session that goes on without its window ended, as its window ends it.
pub fn stop(data: &Path, session: &str) -> Result<(), String> {
    let no = || format!("{session}: {}", super::NOT_HELD);
    let mut link = match reach(data, session) {
        Ok(l) => l,
        Err(_) => return Err(no()),
    };
    let _ = say(&mut link, &json!({"type": "hold_stop", "session": session}));
    let why = hear(&mut BufReader::new(link)).ok_or("The session did not answer. Try again.")?;
    match (why["type"].as_str(), why["why"].as_str()) {
        (Some("hold_done"), _) => {}
        (_, Some("linked")) => return Err("Its window is connected to it: stop it there.".into()),
        _ => return Err(no()),
    }
    let end = Instant::now() + STOP_WAIT;
    loop {
        match drive(data, session) {
            Ok(Some(_)) => return Ok(()),
            _ if Instant::now() >= end => return Err("It was asked to end, and has not yet.".into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(worked: Instant) -> Links {
        Links {
            n: 1,
            held: None,
            ended: None,
            took: VecDeque::new(),
            queued: Queued::default(),
            socket: None,
            asked: None,
            said: None,
            idle: 0,
            worked,
        }
    }

    #[test]
    fn a_held_session_rests_after_two_idle_looks_and_its_terminals_keep_it_half_an_hour() {
        let began = Instant::now();
        let at = |minutes: u64| began + Duration::from_secs(minutes * 60);
        let idle = |terminals| Some(Work { busy: false, terminals });
        let busy = Some(Work { busy: true, terminals: 0 });
        let mut l = links(began);
        assert_eq!([idle(0), busy, idle(0), None, idle(0)].map(|w| l.rests(w, at(0))), [false; 5]);
        assert!(l.rests(idle(0), at(0)), "twice in a row");
        // With a terminal open: half an hour after its last work, however often it was idle meanwhile.
        let mut l = links(began);
        assert!(!l.rests(busy, at(10)));
        assert_eq!([11, 20, 39].map(|m| l.rests(idle(1), at(m))), [false; 3]);
        assert!(l.rests(idle(1), at(40)));
        let mut l = links(began);
        assert!(!l.rests(idle(1), at(29)) && !l.rests(idle(1), at(29)));
        assert!(l.rests(idle(0), at(29)), "the last terminal was closed");
    }

    #[test]
    fn the_time_is_the_persons_setting_and_the_tests_variables_only_shorten_it() {
        let of = |settings: &str, vars: &[(&str, &str)]| {
            let env = ca_settings::Env::from_pairs(vars.iter().copied());
            let home = tempfile::tempdir().expect("home");
            let file = home.path().join("settings.json");
            std::fs::write(&file, settings).expect("settings");
            Limits::of(&ca_settings::Settings::load(&file, None, env)).map(|l| l.keep.as_secs())
        };
        assert_eq!(of("{}", &[]), Some(3600));
        assert_eq!(of(r#"{"remote.keepAfterDrop": 5}"#, &[]), Some(300));
        assert_eq!(of(r#"{"remote.keepAfterDrop": 0}"#, &[]), None);
        for (ms, keep) in [("1000", 1), ("99999999", 300)] {
            assert_eq!(of(r#"{"remote.keepAfterDrop": 5}"#, &[(HOLD_LIMIT, ms)]), Some(keep));
        }
        assert_eq!(of(r#"{"remote.keepAfterDrop": 0}"#, &[(HOLD_LIMIT, "1000")]), None);
        // The host's managed settings are over the person's.
        let managed = tempfile::NamedTempFile::new().expect("file");
        std::fs::write(managed.path(), r#"{"remote.keepAfterDrop": 0}"#).expect("managed");
        let file = managed.path().to_str().expect("path");
        assert_eq!(of(r#"{"remote.keepAfterDrop": 60}"#, &[(ca_settings::managed::OVERRIDE, file)]), None);
    }
}
