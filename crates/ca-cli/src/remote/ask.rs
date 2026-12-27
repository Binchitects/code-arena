//! ssh's own questions (a host's key it has not seen, a password, a passphrase, a second factor), asked in the window.
//!
//! ssh is given this program as its question program (`SSH_ASKPASS`) and starts it for each question, the question its
//! only argument. That program ([`child`]) is told by the variable [`ASK`] where the window's process listens and by
//! which token it is known there; it hands the question over, prints the answer and ends (another end than 0 is no
//! answer). [`Asker`] is the window's side, one for a window; [`Run`] is one ssh's leave to ask.
//!
//! **To whom an answer is given**: to the one ssh a [`Run`] was made for, by its token, and only until it is signed in
//! ([`Run::signed_in`]) or gone. The place is shut then: a second question program with the same token gets nothing,
//! and shows nothing. An answer the person let the window keep is given once for each run, to the very question it was
//! typed for, and is forgotten when that run does not sign in: no try by itself sends a wrong password twice.
//!
//! **Whose words a question is** is told in one order ([`looks`]). ssh puts `(user@host) ` before what a host asks, and
//! what follows is the host's to write: "Enter passphrase for key …" there is no question of ssh's. An ssh that does not
//! put it there yet ([`PREFIXES`]) cannot be told from its host, so what it asks is shown as the host's. A password's
//! question must also be word for word the one ssh asks for a host on this way ([`Names`]), and a passphrase's must name
//! a file of this computer. All else is the host's words: shown as such, and never kept.
//!
//! What is typed is in no log, message, argument or file: it goes from the window's message to the question program's
//! socket, and is wiped here after.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ca_settings::env::{ASK, Env};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, broadcast, oneshot};
use zeroize::Zeroizing;

use super::{Ssh, Target};

/// The most of a question that is read: ssh passes on whatever a host says.
const MOST_QUESTION: usize = 64 * 1024;
/// The most characters of a host's words, and of ssh's own about a key (its picture among them), that are shown.
const MOST_SHOWN: usize = 400;
const MOST_SHOWN_KEY: usize = 2000;
/// The longest an answer may be.
const MOST_ANSWER: u64 = 64 * 1024;
/// How long the question program has to say its question.
const TO_ASK: Duration = Duration::from_secs(5);
/// How long this computer's ssh has to say what it knows of a host.
const TO_SAY: Duration = Duration::from_secs(10);

/// Before the place in [`ASK`]: this program is to start ssh in a session of its own, away from the terminal.
#[cfg(unix)]
const ALONE: &str = "alone ";

// ---- the question program ----

/// This program run by ssh to ask something: what it ends with. None when it was started for anything else. Called
/// before the command line is read: ssh's question is the only argument.
pub fn child() -> Option<i32> {
    let env = Env::from_process();
    let at = env.get(ASK).filter(|at| !at.is_empty())?;
    #[cfg(unix)]
    if let Some(place) = at.strip_prefix(ALONE) {
        return Some(alone(place));
    }
    let text: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let prompt = std::env::var_os("SSH_ASKPASS_PROMPT").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Some(match asked(at, &prompt, &text.join(" ")) {
        Some(answer) => {
            let mut out = std::io::stdout().lock();
            i32::from(out.write_all(&answer).and_then(|()| out.write_all(b"\n")).and_then(|()| out.flush()).is_err())
        }
        None => 1,
    })
}

/// ssh (the arguments) started in this process' place, in a session of its own: with no terminal there, one too old to
/// know `SSH_ASKPASS_REQUIRE` asks through the program too.
#[cfg(unix)]
fn alone(place: &str) -> i32 {
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else { return 1 };
    let _ = nix::unistd::setsid();
    let e = std::os::unix::process::CommandExt::exec(std::process::Command::new(&program).args(args).env(ASK, place));
    eprintln!("{}: {e}", program.to_string_lossy());
    if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
}

/// The question said at `at` (the token, then the place): the answer, or none.
fn asked(at: &str, prompt: &str, text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let (token, place) = at.split_once(' ')?;
    if let Some(port) = place.strip_prefix("tcp:") {
        return hand_over(std::net::TcpStream::connect(("127.0.0.1", port.parse().ok()?)).ok()?, token, prompt, text);
    }
    #[cfg(unix)]
    if let Some(path) = place.strip_prefix("unix:") {
        return hand_over(std::os::unix::net::UnixStream::connect(path).ok()?, token, prompt, text);
    }
    None
}

/// `TOKEN PROMPT LENGTH`, a line's end and the question; then a `+` and the answer, or the end.
fn hand_over(mut to: impl Read + Write, token: &str, prompt: &str, text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let prompt = match prompt {
        "none" | "confirm" => prompt,
        _ => "ask",
    };
    let mut end = text.len().min(MOST_QUESTION);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    to.write_all(format!("{token} {prompt} {end}\n{}", &text[..end]).as_bytes()).ok()?;
    to.flush().ok()?;
    let mut yes = [0u8; 1];
    to.read_exact(&mut yes).ok()?;
    // (Room for an answer at once: a buffer that grows leaves its older places behind, not wiped.)
    let mut answer = Zeroizing::new(Vec::with_capacity(MOST_ANSWER as usize));
    to.take(MOST_ANSWER).read_to_end(&mut answer).ok()?;
    (yes[0] == b'+').then_some(answer)
}

// ---- whose words a question is ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Whether the host's key is the right one.
    Key,
    Password,
    Passphrase,
    /// The host's own words: a second factor, its own question for a password.
    Host,
    /// A yes or no of ssh's own.
    Confirm,
    /// Nothing to answer: a security key to be touched. It is gone when ssh ends the program.
    Notice,
}

impl Kind {
    /// As `remote_ask` names it.
    fn name(self) -> &'static str {
        match self {
            Kind::Key => "key",
            Kind::Password => "password",
            Kind::Passphrase => "passphrase",
            Kind::Host => "host",
            Kind::Confirm => "confirm",
            Kind::Notice => "notice",
        }
    }

    fn may_be_kept(self) -> bool {
        matches!(self, Kind::Password | Kind::Passphrase)
    }
}

/// What a question looks like. **The order is what keeps a host from asking as ssh**: `(user@host) ` first, whatever
/// follows it.
fn looks(prompt: &str, text: &str) -> Kind {
    match prompt {
        "none" => return Kind::Notice,
        "confirm" => return Kind::Confirm,
        _ => {}
    }
    if text.starts_with('(') {
        return Kind::Host;
    }
    let key = ["(yes/no/[fingerprint])? ", "(yes/no)? "].iter().any(|e| text.ends_with(e));
    if key || text == "Please type 'yes', 'no' or the fingerprint: " {
        return Kind::Key;
    }
    if text.ends_with("'s password: ") {
        return Kind::Password;
    }
    if text.starts_with("Enter passphrase for key") {
        return Kind::Passphrase;
    }
    Kind::Host
}

/// `(user@host) ` taken off a question: the name in it, and the host's words.
fn named(text: &str) -> Option<(&str, &str)> {
    let (name, words) = text.strip_prefix('(')?.split_once(") ")?;
    (name.contains('@') && !name.contains(['\n', '('])).then_some((name, words))
}

/// The file of `Enter passphrase for key 'FILE': `, when it is one of this computer's.
fn key_file(text: &str) -> Option<&str> {
    let file = text.strip_prefix("Enter passphrase for key '")?.strip_suffix("': ")?;
    Path::new(file).is_file().then_some(file)
}

/// Text of ssh's or a host's fit to be shown: no control characters, nothing that turns or hides a part of it, no
/// empty lines, `most` characters.
fn shown(text: &str, most: usize) -> String {
    let text = crate::forge::visible(&text.replace(['\u{2028}', '\u{2029}'], "\n").replace('\t', " "));
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let text = lines.join("\n");
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// The first ssh trusted to put `(user@host) ` before a host's words. (It came with 8.5, as far as is known; one
/// version more costs nobody anything.)
const PREFIXES: (u32, u32) = (8, 6);

/// What this computer's ssh says of itself and of the hosts on the way, asked only once a question needs it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Names {
    /// It marks what is the host's. Not known: it does not.
    marks: bool,
    /// The host and those before it: how ssh names each, and how the window does.
    hosts: Vec<Known>,
    /// The way goes through a program of the person's (`ProxyCommand`): another ssh, perhaps, that asks too.
    through: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Known {
    user: String,
    host: String,
    /// What its key is known by, when that is another name.
    alias: Option<String>,
    label: String,
}

impl Known {
    /// Whether `name` is this host's, as `known_hosts` has it (`[host]:port` where the port is another than 22).
    fn is(&self, name: &str) -> bool {
        let bare = name.strip_prefix('[').and_then(|n| n.split_once(']')).map_or(name, |(n, _)| n);
        let named = |of: &str| of.eq_ignore_ascii_case(bare);
        named(&self.host) || self.alias.as_deref().is_some_and(named)
    }

    /// The question ssh asks for a password there, as each version of it writes it.
    fn passwords(&self) -> [String; 2] {
        let host = self.alias.as_deref().unwrap_or(&self.host);
        [format!("{}@{host}'s password: ", self.user), format!("{:.30}@{host:.128}'s password: ", self.user)]
    }
}

impl Names {
    async fn of(ssh: &Ssh, t: &Target) -> Names {
        let version = said_by(ssh, &["-V".into()]).await;
        let (known, jumps, through) = resolved(ssh, t).await;
        let mut hosts: Vec<Known> = known.into_iter().collect();
        for jump in jumps.iter().take(8) {
            if let Ok(j) = Target::parse(jump.trim_start_matches("ssh://")) {
                hosts.extend(resolved(ssh, &j).await.0);
            }
        }
        Names { marks: version_of(&version).is_some_and(|v| v >= PREFIXES), hosts, through }
    }

    /// Whom the window names for `user@host` as ssh writes it.
    fn label(&self, name: &str) -> Option<&str> {
        let is = |k: &&Known| {
            let host = k.alias.as_deref().unwrap_or(&k.host);
            name == format!("{}@{}", k.user, k.host) || name == format!("{}@{host}", k.user)
        };
        self.hosts.iter().find(is).map(|k| k.label.as_str())
    }

    /// Those whose password ssh would ask for in just these words.
    fn asked_for(&self, text: &str) -> Vec<&str> {
        // (ssh writes a host's name in small letters.)
        let is = |k: &&Known| k.passwords().iter().any(|p| p.eq_ignore_ascii_case(text));
        self.hosts.iter().filter(is).map(|k| k.label.as_str()).collect()
    }

    /// Whose key `The authenticity of host 'NAME (ADDRESS)' can't be established.` is of.
    fn key_of(&self, text: &str) -> Option<String> {
        let name = text.strip_prefix("The authenticity of host '")?.split_once('\'')?.0;
        let name = name.split_once(" (").map_or(name, |(n, _)| n);
        let of: Vec<&Known> = self.hosts.iter().filter(|k| k.is(name)).collect();
        Some(match of.as_slice() {
            [one] => one.label.clone(),
            _ => shown(name, 100),
        })
    }
}

/// The major and minor number of `OpenSSH_10.2p1 …` (`OpenSSH_for_Windows_8.1p1 …`).
pub(super) fn version_of(said: &str) -> Option<(u32, u32)> {
    let rest = &said[said.find("OpenSSH_")? + "OpenSSH_".len()..];
    let rest = rest.strip_prefix("for_Windows_").unwrap_or(rest);
    let mut numbers = rest.split(|c: char| !c.is_ascii_digit());
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

/// What this computer's ssh says when it is asked something that needs no host (`-V` on its error output, `-G`).
pub(super) async fn said_by(ssh: &Ssh, args: &[String]) -> String {
    let mut c = tokio::process::Command::new(&ssh.program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    super::no_console(&mut c);
    match tokio::time::timeout(TO_SAY, c.output()).await {
        Ok(Ok(out)) => {
            String::from_utf8_lossy(&out.stdout).into_owned() + String::from_utf8_lossy(&out.stderr).as_ref()
        }
        _ => String::new(),
    }
}

/// How ssh names a host by the person's configuration, the hosts it goes through (`ProxyJump`), and whether it goes
/// through a program (`ProxyCommand`).
async fn resolved(ssh: &Ssh, t: &Target) -> (Option<Known>, Vec<String>, bool) {
    let mut args = vec!["-G".to_string()];
    args.extend(t.args());
    resolved_of(&said_by(ssh, &args).await, t)
}

fn resolved_of(said: &str, t: &Target) -> (Option<Known>, Vec<String>, bool) {
    let word = |k: &str| {
        said.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).map(str::trim).filter(|w| !w.is_empty())
    };
    let jumps = word("proxyjump").filter(|j| *j != "none").map(|j| j.split(',').map(str::to_string).collect());
    let known = match (word("user"), word("hostname")) {
        (Some(user), Some(host)) => Some(Known {
            user: user.to_string(),
            host: host.to_string(),
            alias: word("hostkeyalias").filter(|a| *a != "none").map(str::to_string),
            label: t.label(),
        }),
        _ => None,
    };
    (known, jumps.unwrap_or_default(), word("proxycommand").is_some_and(|p| p != "none"))
}

/// A question as the window shows it.
#[derive(Debug, Clone, PartialEq)]
struct Question {
    kind: Kind,
    title: String,
    text: String,
    /// The answer may be kept: it is ssh's own question, and one host's alone.
    keep: bool,
    /// How often one answer may be right for it: a key's passphrase is asked for each host it signs in to.
    times: usize,
}

fn question(prompt: &str, text: &str, target: &str, names: &Names) -> Question {
    let mut q =
        Question { kind: looks(prompt, text), title: String::new(), text: String::new(), keep: false, times: 1 };
    match q.kind {
        Kind::Notice => q.title = "ssh says".into(),
        Kind::Confirm => q.title = "ssh asks".into(),
        Kind::Key => {
            q.title = format!("Is this really {}?", names.key_of(text).unwrap_or_else(|| target.to_string()));
            q.text = shown(text, MOST_SHOWN_KEY);
            return q;
        }
        Kind::Password if names.marks => {
            let of = names.asked_for(text);
            if !of.is_empty() {
                q.title = format!("Password for {}", of.join(" or "));
                q.keep = of.len() == 1;
            } else {
                q.kind = Kind::Host;
            }
        }
        Kind::Passphrase if names.marks => match key_file(text) {
            Some(file) => {
                q.title = format!("Passphrase for the key {}", shown(file, 200));
                (q.keep, q.times) = (true, names.hosts.len().max(1));
            }
            None => q.kind = Kind::Host,
        },
        _ => q.kind = Kind::Host,
    }
    let mut words = text;
    if q.kind == Kind::Host {
        // The name is ssh's own only where ssh puts it there.
        let who = named(text).filter(|_| names.marks).map(|(name, rest)| {
            words = rest;
            names.label(name).map_or_else(|| shown(name, 100), str::to_string)
        });
        q.title = match who {
            Some(who) => format!("{who} asks"),
            None if names.hosts.len() == 1 && !names.through => format!("{target} asks"),
            None => format!("{target}, or a host on the way to it, asks"),
        };
    }
    q.text = shown(words, MOST_SHOWN);
    q
}

// ---- the window's side ----

/// What the person said to a question.
enum Reply {
    Answer { text: Zeroizing<String>, keep: bool },
    Cancel,
}

/// The questions open in a window, of every ssh it started, by their numbers: whom each answer goes to.
#[derive(Default)]
pub struct Asks(Mutex<(u64, HashMap<u64, oneshot::Sender<Reply>>)>);

impl Asks {
    fn open(&self, to: oneshot::Sender<Reply>) -> u64 {
        let mut all = lock(&self.0);
        all.0 += 1;
        let n = all.0;
        all.1.insert(n, to);
        n
    }

    fn close(&self, n: u64) {
        lock(&self.0).1.remove(&n);
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn none_open(&self) -> bool {
        lock(&self.0).1.is_empty()
    }

    /// `remote_answer{n, answer, keep}` or `{n, cancel}`: true when `m` is one, whichever question it is of. What was
    /// typed is taken out of `m`, so that no copy made of the message has it, and one that is too late, or of no
    /// question, is wiped: it never goes on to a host.
    pub fn answered(&self, m: &mut Value) -> bool {
        if m["type"] != "remote_answer" {
            return false;
        }
        let text = match m.get_mut("answer").map(Value::take) {
            Some(Value::String(s)) => Some(Zeroizing::new(s)),
            _ => None,
        };
        let reply = match text {
            Some(text) if m["cancel"] != true => Reply::Answer { text, keep: m["keep"] == true },
            _ => Reply::Cancel,
        };
        if let Some(to) = m["n"].as_u64().and_then(|n| lock(&self.0).1.remove(&n)) {
            let _ = to.send(reply);
        }
        true
    }
}

#[derive(Default)]
struct State {
    /// The question that is open in the window.
    open: Option<u64>,
    /// What the person let this window keep, by the very question: until the window goes, and nowhere else.
    kept: HashMap<String, Zeroizing<String>>,
}

/// A window's side of its host's questions, for as long as the window is there.
pub struct Asker {
    target: Target,
    data: PathBuf,
    ssh: Ssh,
    /// The program ssh asks through (this one).
    program: PathBuf,
    to_ui: broadcast::Sender<String>,
    asks: Arc<Asks>,
    state: Mutex<State>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Asker {
    pub fn new(
        ssh: Ssh,
        target: Target,
        data: PathBuf,
        program: PathBuf,
        to_ui: broadcast::Sender<String>,
        asks: Arc<Asks>,
    ) -> Asker {
        Asker { target, data, ssh, program, to_ui, asks, state: Mutex::default() }
    }

    fn say(&self, v: Value) {
        let _ = self.to_ui.send(v.to_string());
    }

    /// Leave to ask for one ssh, about to be started. `person`: somebody asked for this connect, so a question may be
    /// shown; else only what is kept is given.
    pub fn begin(self: &Arc<Self>, person: bool) -> std::io::Result<Run> {
        let token = ca_server::new_key()?;
        let (listener, at, file) = Listener::new(&self.data)?;
        let inner = Arc::new(Inner {
            asker: self.clone(),
            person,
            now: Mutex::default(),
            over: Notify::new(),
            names: tokio::sync::OnceCell::new(),
        });
        let (of, expected) = (inner.clone(), token.clone());
        let task = tokio::spawn(async move {
            // Dropped with this task: a question program still waiting is let go then.
            let mut all = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    came = listener.accept() => match came {
                        Ok(s) => drop(all.spawn(Inner::hear(of.clone(), s, expected.clone()))),
                        Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                    },
                    Some(_) = all.join_next() => {}
                }
            }
        });
        Ok(Run { inner, at: format!("{token} {at}"), file, task })
    }
}

/// Why an ssh was to end for its questions.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// The person cancelled.
    Cancelled,
    /// It asked while nobody was asked for this connect.
    Unasked(Kind),
}

#[derive(Default)]
struct Now {
    /// Signed in, or over: nothing is given or shown any more.
    shut: bool,
    /// The question program came with the right token.
    called: bool,
    open_since: Option<Instant>,
    /// How long questions were open, and the longest of them.
    waited: Duration,
    longest: Duration,
    /// How often each question was asked.
    asked: HashMap<String, usize>,
    /// The questions a kept answer was given to.
    given: HashSet<String>,
    /// What is to be kept once ssh is signed in with it.
    ticked: HashMap<String, Zeroizing<String>>,
    end: Option<End>,
}

struct Inner {
    asker: Arc<Asker>,
    person: bool,
    now: Mutex<Now>,
    over: Notify,
    names: tokio::sync::OnceCell<Names>,
}

/// One ssh's leave to ask: it ends when ssh is signed in, or with this.
pub struct Run {
    inner: Arc<Inner>,
    /// The token and the place, as [`ASK`] has them.
    at: String,
    file: Option<PathBuf>,
    task: tokio::task::JoinHandle<()>,
}

/// Whether ssh is to be started by this program, away from the terminal it was itself started from.
#[cfg(unix)]
fn from_a_terminal(program: &Path) -> bool {
    std::fs::File::open("/dev/tty").is_ok() && crate::own::started().is_some_and(|p| p == program)
}

impl Run {
    /// ssh as it is started for these questions: `ssh`'s program and `args`, asked through this program.
    pub fn command(&self, args: impl IntoIterator<Item = String>) -> tokio::process::Command {
        let asker = &self.inner.asker;
        let straight = || (tokio::process::Command::new(&asker.ssh.program), self.at.clone());
        // An ssh that would find a terminal is started away from it.
        #[cfg(unix)]
        let (mut c, at) = if self.alone() {
            let mut c = tokio::process::Command::new(&asker.program);
            c.arg(&asker.ssh.program);
            (c, format!("{ALONE}{}", self.at))
        } else {
            straight()
        };
        #[cfg(not(unix))]
        let (mut c, at) = straight();
        c.args(args).env("SSH_ASKPASS", &asker.program).env("SSH_ASKPASS_REQUIRE", "force").env(ASK, at);
        if !super::has_display() {
            // What an ssh before 8.4 goes by. It is used for nothing else (`ForwardX11=no`).
            c.env("DISPLAY", "ca:0");
        }
        c
    }

    /// Whether [`Run::command`] starts ssh by this program.
    pub fn alone(&self) -> bool {
        #[cfg(unix)]
        return from_a_terminal(&self.inner.asker.program);
        #[cfg(not(unix))]
        false
    }

    /// ssh is signed in: nothing more is asked for it, and what the person let the window keep is kept.
    pub fn signed_in(&self) {
        let ticked = {
            let mut now = lock(&self.inner.now);
            now.shut = true;
            now.given.clear();
            std::mem::take(&mut now.ticked)
        };
        lock(&self.inner.asker.state).kept.extend(ticked);
        self.close();
    }

    fn close(&self) {
        self.task.abort();
        if let Some(f) = &self.file {
            let _ = std::fs::remove_file(f);
        }
        self.inner.taken_away();
    }

    /// Waits until ssh is to end for its questions.
    pub async fn over(&self) -> End {
        loop {
            let told = self.inner.over.notified();
            if let Some(end) = lock(&self.inner.now).end.clone() {
                return end;
            }
            told.await;
        }
    }

    /// For how long questions were open: that is the person's time, not the host's.
    pub fn waited(&self) -> Duration {
        let now = lock(&self.inner.now);
        now.waited + now.open_since.map(|s| s.elapsed()).unwrap_or_default()
    }

    /// The longest a question was open.
    pub fn longest(&self) -> Duration {
        lock(&self.inner.now).longest
    }

    /// Whether `name` is of a host on this way, as `known_hosts` has it.
    pub async fn knows(&self, name: &str) -> bool {
        self.inner.names().await.hosts.iter().any(|k| k.is(name))
    }

    /// Whether ssh asked anything at all.
    pub fn called(&self) -> bool {
        lock(&self.inner.now).called
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let given = {
            let mut now = lock(&self.inner.now);
            now.shut = true;
            now.ticked.clear();
            std::mem::take(&mut now.given)
        };
        // Not signed in with what was given: whatever ended it, it is not given again.
        lock(&self.inner.asker.state).kept.retain(|q, _| !given.contains(q));
        self.close();
    }
}

/// What to do with a question.
enum Do {
    Give(Zeroizing<String>),
    Ask { n: u64, again: bool, answer: oneshot::Receiver<Reply> },
    Refuse,
}

impl Inner {
    async fn names(&self) -> &Names {
        self.names.get_or_init(|| Names::of(&self.asker.ssh, &self.asker.target)).await
    }

    /// One question program's connection. One with another token is not heard, and nothing is shown for it.
    async fn hear(self: Arc<Self>, mut s: Stream, token: String) {
        let Ok(Some((prompt, text))) = tokio::time::timeout(TO_ASK, read_question(&mut s, &token)).await else {
            return;
        };
        lock(&self.now).called = true;
        let names = match looks(&prompt, &text) {
            Kind::Notice | Kind::Confirm => &Names::default(),
            _ => self.names().await,
        };
        let q = question(&prompt, &text, &self.asker.target.label(), names);
        match self.decide(&text, &q) {
            Do::Give(answer) => give(&mut s, &answer).await,
            Do::Refuse => {}
            Do::Ask { n, again, answer } => {
                let host = self.asker.target.label();
                self.asker.say(json!({"type": "remote_connect", "host": host, "status": "signing_in"}));
                self.asker.say(json!({"type": "remote_ask", "host": host, "n": n, "kind": q.kind.name(),
                                      "text": q.text, "again": again, "keep": q.keep, "title": q.title}));
                let mut gone = [0u8; 1];
                // The program ends before it is answered when ssh has no use for the answer any more.
                let reply = tokio::select! {
                    reply = answer => reply.ok(),
                    _ = s.read(&mut gone) => None,
                };
                let give_it = self.settle(&text, &q, reply);
                self.taken_away();
                if let Some(answer) = give_it {
                    give(&mut s, &answer).await;
                }
            }
        }
    }

    fn decide(&self, text: &str, q: &Question) -> Do {
        let mut now = lock(&self.now);
        if now.shut || now.end.is_some() {
            return Do::Refuse;
        }
        let mut state = lock(&self.asker.state);
        // One at a time: ssh waits for each answer before it asks on.
        if state.open.is_some() {
            return Do::Refuse;
        }
        let asked = now.asked.entry(text.to_string()).or_default();
        *asked += 1;
        let asked = *asked;
        if q.kind.may_be_kept()
            && let Some(kept) = state.kept.get(text)
        {
            if asked <= q.times {
                now.given.insert(text.to_string());
                return Do::Give(kept.clone());
            }
            // Asked again: it was refused.
            state.kept.remove(text);
        }
        if !self.person {
            now.end = Some(End::Unasked(q.kind));
            self.over.notify_waiters();
            return Do::Refuse;
        }
        let (to, answer) = oneshot::channel();
        let n = self.asker.asks.open(to);
        state.open = Some(n);
        now.open_since = Some(Instant::now());
        Do::Ask { n, again: asked > q.times, answer }
    }

    /// The question is answered, or gone: what ssh is given.
    fn settle(&self, text: &str, q: &Question, reply: Option<Reply>) -> Option<Zeroizing<String>> {
        let mut now = lock(&self.now);
        if let Some(since) = now.open_since.take() {
            let open = since.elapsed();
            now.waited += open;
            now.longest = now.longest.max(open);
        }
        if now.shut {
            return None;
        }
        match reply? {
            // ssh takes a no as an answer to be asked for again: it is ended for a Cancel.
            Reply::Answer { text: said, .. } if q.kind == Kind::Confirm => (said.as_str() == "yes").then_some(said),
            Reply::Answer { text: said, .. } if q.kind == Kind::Key && said.as_str() == "no" => {
                self.cancelled(&mut now);
                None
            }
            Reply::Answer { text: said, keep } => {
                now.ticked.remove(text);
                if keep && q.keep {
                    now.ticked.insert(text.to_string(), said.clone());
                }
                Some(said)
            }
            Reply::Cancel => {
                self.cancelled(&mut now);
                None
            }
        }
    }

    fn cancelled(&self, now: &mut Now) {
        now.end = Some(End::Cancelled);
        self.over.notify_waiters();
    }

    /// The window's box goes, when one is open.
    fn taken_away(&self) {
        let n = {
            let mut now = lock(&self.now);
            let mut state = lock(&self.asker.state);
            now.open_since = None;
            state.open.take()
        };
        if let Some(n) = n {
            self.asker.asks.close(n);
            self.asker.say(json!({"type": "remote_ask_done", "n": n}));
        }
    }
}

async fn give(s: &mut Stream, answer: &str) {
    let _ = s.write_all(b"+").await;
    let _ = s.write_all(answer.as_bytes()).await;
    let _ = s.shutdown().await;
}

/// The prompt's kind and the question, when the token is this run's.
async fn read_question(s: &mut (impl AsyncRead + Unpin), token: &str) -> Option<(String, String)> {
    let mut head = Vec::new();
    loop {
        let b = s.read_u8().await.ok()?;
        if b == b'\n' {
            break;
        }
        head.push(b);
        if head.len() > 256 {
            return None;
        }
    }
    let head = String::from_utf8(head).ok()?;
    let mut words = head.split(' ');
    let said = words.next()?;
    if !crate::instance::same(said.as_bytes(), token.as_bytes()) {
        return None;
    }
    let (prompt, length) = (words.next()?.to_string(), words.next()?.parse::<usize>().ok()?);
    if length > MOST_QUESTION {
        return None;
    }
    let mut text = vec![0u8; length];
    s.read_exact(&mut text).await.ok()?;
    Some((prompt, String::from_utf8_lossy(&text).into_owned()))
}

// ---- where the question program finds the window ----

enum Listener {
    #[cfg(unix)]
    Unix(tokio::net::UnixListener),
    Tcp(tokio::net::TcpListener),
}

type Stream = Box<dyn Both>;

trait Both: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Both for T {}

impl Listener {
    /// A socket in a folder of its owner's alone; a port at 127.0.0.1 on Windows, and where a socket's path would be too
    /// long. How the program is told it, and the file to take away after.
    fn new(data: &Path) -> std::io::Result<(Listener, String, Option<PathBuf>)> {
        #[cfg(unix)]
        if let Ok(at) = super::private_socket(data, "ask")
            && let Ok(l) = tokio::net::UnixListener::bind(&at)
        {
            return Ok((Listener::Unix(l), format!("unix:{}", at.display()), Some(at)));
        }
        let _ = data;
        let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        l.set_nonblocking(true)?;
        let port = l.local_addr()?.port();
        Ok((Listener::Tcp(tokio::net::TcpListener::from_std(l)?), format!("tcp:{port}"), None))
    }

    async fn accept(&self) -> std::io::Result<Stream> {
        Ok(match self {
            #[cfg(unix)]
            Listener::Unix(l) => Box::new(l.accept().await?.0),
            Listener::Tcp(l) => Box::new(l.accept().await?.0),
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "ask_tests.rs"]
pub mod tests;
