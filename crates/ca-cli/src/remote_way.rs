//! What a window's one line to its host carries beside the session: `way` lines, each a piece of a channel. The host
//! asks this computer's Arena and its gateway through them, and the window opens the host's ports and reads its files.
//!
//! - `way{ch, open: {…}}`, `way{ch, head: {…}}`, `way{ch, data: base64}`, `way{ch, took: N}`, `way{ch, end}`,
//!   `way{ch, error}` ([`channels`] has the rules). A host may open `arena` and nothing else, a window `port` and
//!   `file`.
//! - They go only where both hellos said `way: true`. The window's hello also says `door{…}` (what the host may ask
//!   through it), or lends the key (`arena`, with `ca` and `project`). The host's says `own_login`: it is signed in by
//!   itself. The hello's number (`remote_face::PROTOCOL`) is the same with and without them.
//! - `way` lines never come to the window's face or to the session's messages: they are taken out on each side before
//!   those, and written after the session's own lines, never before one that waits.
//! - On channel 0, beside its count: `hello{…}` of the window's, the same fields said anew when the person chose
//!   another way; `login: BOOL` of the host's, when the person signed in or out there.
//!
//! The window side is [`Here`] (this computer: [`exit`], [`ports`]), the host's [`there`] ([`door`], [`file`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use ca_core::Secret;
use ca_llm::providers::{Cache, Kind, Provider};
use ca_net::NetError;
use ca_settings::{Connection, Env};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::remote::{Target, known};

pub mod channels;
pub mod door;
pub mod exit;
pub mod file;
pub mod ports;
pub mod there;

pub use channels::Pieces;
use channels::{Channels, End, Heard};
use exit::{Exit, May};

/// This computer's sign-in, for the hosts its windows are on.
#[derive(Clone, Default)]
pub struct Own {
    /// Arena's address, the key and the gateway's address, as they were when the window's process began (and as they
    /// are, where [`Own::from`] names no file).
    pub arena: Option<(String, String, Option<String>)>,
    /// The hosts the person lets the key go to (`remote.sendKey`), as typed.
    pub send_key: Vec<String>,
    /// The person's `arena.project`, for a host's folder that has none.
    project: Option<String>,
    /// The person keeps no chats in Arena (`arena.syncChats` off): a host's are not sent there with their sign-in.
    chats_off: bool,
    from: Option<Source>,
    /// The sign-in read last, and the file it was read from as it then was.
    read: Read,
}

type Read = Arc<Mutex<Option<(Mark, Arc<Signed>)>>>;

/// Where the sign-in is read again: a person who signs in anew is so for the hosts' next request.
#[derive(Clone)]
struct Source {
    file: PathBuf,
    env: Env,
    data: PathBuf,
}

/// A file as it was: when it was written, and how long it is.
type Mark = Option<(SystemTime, u64)>;

impl Own {
    pub fn of(app: &crate::app::App) -> Own {
        let c = &app.connection;
        let arena = match (&c.url, &c.api_key) {
            (Some(u), Some(k)) => Some((u.clone(), k.expose().to_string(), c.gateway.clone())),
            _ => None,
        };
        let project = app.settings.string(&ca_settings::schema::ARENA_PROJECT).map(|p| p.trim().to_string());
        Own {
            arena,
            send_key: app.settings.strings(&ca_settings::schema::REMOTE_SEND_KEY),
            project: project.filter(|p| !p.is_empty()),
            chats_off: !app.settings.bool(&ca_settings::schema::SYNC_CHATS),
            from: Some(Source {
                file: app.paths.credentials_file(),
                env: app.settings.env().clone(),
                data: app.paths.data.clone(),
            }),
            read: Arc::default(),
        }
    }

    /// The sign-in as it is now. It reads a file: not for a thread that is waited for.
    pub fn now(&self) -> Arc<Signed> {
        let mark = || std::fs::metadata(&self.from.as_ref()?.file).and_then(|m| Ok((m.modified()?, m.len()))).ok();
        let mark = mark();
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, s)) = read.as_ref().filter(|(m, _)| *m == mark) {
            return s.clone();
        }
        let signed = Arc::new(match &self.from {
            Some(f) => {
                // One that cannot be read is no sign-in: the key before is not used in its place.
                let connection = Connection::load(&f.file, &f.env).unwrap_or_else(|e| {
                    crate::log::line(&format!("this computer's sign-in could not be read for a host: {e}"));
                    Connection::default()
                });
                Signed { connection, data: Some(f.data.clone()), client: OnceLock::new() }
            }
            None => {
                let mut connection = Connection::default();
                if let Some((url, key, gateway)) = &self.arena {
                    (connection.url, connection.gateway) = (Some(url.clone()), gateway.clone());
                    connection.api_key = Some(Secret::new(key.as_str()));
                }
                Signed { connection, data: None, client: OnceLock::new() }
            }
        });
        *read = Some((mark, signed.clone()));
        signed
    }

    /// The host is one the person named for the key, whole: `sara@box` is not `box`, which another user's link may
    /// name.
    fn names(&self, host: &Target) -> bool {
        self.send_key.iter().any(|h| Target::parse(h).is_ok_and(|h| h == *host))
    }
}

/// This computer's sign-in at one time, and the client that asks with it.
pub struct Signed {
    pub connection: Connection,
    data: Option<PathBuf>,
    client: OnceLock<reqwest::Client>,
}

impl Signed {
    /// The client a host's requests are made with: this computer's certificates and proxy, and no redirect followed (a
    /// host is to reach what is in the lists, not what that sends it to).
    pub fn client(&self) -> Result<reqwest::Client, NetError> {
        if let Some(c) = self.client.get() {
            return Ok(c.clone());
        }
        let mut b = reqwest::Client::builder()
            .user_agent(ca_core::user_agent())
            .connect_timeout(Duration::from_secs(15))
            .tcp_keepalive(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(ca) = &self.connection.ca {
            let no = |message: String| NetError::CaFile { path: ca.display().to_string(), message };
            let pem = std::fs::read(ca).map_err(|e| no(e.to_string()))?;
            for c in reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| no(e.to_string()))? {
                b = b.add_root_certificate(c);
            }
        }
        let c = b.build().map_err(|e| NetError::Other(e.to_string()))?;
        Ok(self.client.get_or_init(|| c).clone())
    }

    /// The person's provider of that name, and its key.
    pub fn provider(&self, name: &str) -> Option<(Provider, Secret)> {
        let (_, entry) = self.connection.usable_providers().find(|(n, _)| *n == name)?;
        Some((Provider::parse(name, &entry.settings()).ok()?, entry.api_key.clone().unwrap_or_default()))
    }

    /// Core Intel's address, and the client that finds it where this computer does not know its name.
    pub fn core_intel(&self) -> Result<(Option<String>, Option<reqwest::Client>), NetError> {
        let c = &self.connection;
        let found = crate::core_intel::address_of(c, self.data.as_deref());
        let by = crate::core_intel::Elsewhere::of(c, &found);
        Ok((found.url, by.map(|e| e.client(c.ca.as_deref())).transpose()?))
    }

    /// What a host may ask through this computer: addresses and names, never a key or a provider's address. None: there
    /// is nothing to ask.
    fn door(&self, tools: bool) -> Option<Value> {
        let c = &self.connection;
        let mut door = json!({"tools": tools});
        if c.signed_in() {
            door["arena"] = json!({"url": c.url, "gateway": c.gateway_url(), "mcp": c.mcp_url(),
                                   "core_intel": c.core_intel_url});
        }
        let providers: Vec<Value> = c
            .usable_providers()
            .filter_map(|(name, _)| self.provider(name))
            .map(|(p, _)| {
                json!({
                    "name": p.name, "models": p.models, "context": p.context, "usageOption": p.usage_option,
                    "kind": match p.kind { Kind::Anthropic => "anthropic", Kind::OpenAi => "openai" },
                    // Known by its address, which the host is not told.
                    "cache": match p.cache {
                        Cache::DashScope => "dashscope",
                        Cache::OpenAiKey => "openai-key",
                        Cache::None => "none",
                    },
                    "thinking": match p.thinking {
                        ca_llm::thinking::Wire::Effort => "effort",
                        ca_llm::thinking::Wire::Kwargs => "kwargs",
                        ca_llm::thinking::Wire::None => "none",
                    },
                })
            })
            .collect();
        if providers.is_empty() && !c.signed_in() {
            return None;
        }
        door["providers"] = json!(providers);
        Some(door)
    }

    /// The key lent whole: Arena's address, the gateway's, and the certificate it is known by.
    fn lent(&self) -> Option<Value> {
        let c = &self.connection;
        let key = c.api_key.as_ref().filter(|_| c.signed_in())?;
        let mut say = json!({"arena": {"url": c.url, "key": key.expose(), "gateway": c.gateway}});
        if let Some(ca) = &c.ca {
            match std::fs::read_to_string(ca) {
                Ok(pem) if pem.len() <= MOST_CA && !pem.contains("PRIVATE KEY") => say["ca"] = json!(pem),
                Ok(_) => crate::log::line("Arena's certificate file is no small list of certificates: it is not lent"),
                Err(e) => crate::log::line(&format!("Arena's certificate could not be read to be lent: {e}")),
            }
        }
        Some(say)
    }
}

/// The largest certificate file that goes along with a lent key.
const MOST_CA: usize = 256 * 1024;

/// Where a host's models are asked, as the window's face and `remote::known` have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Through this computer: models, and what a chat of the host's needs of Arena.
    Here,
    /// Arena's and Core Intel's tools and the memories too.
    HereTools,
    /// With this computer's key, lent to the host.
    Lend,
    /// With the host's own login.
    Own,
    /// Not at all.
    None,
}

impl Choice {
    pub fn parse(word: &str) -> Option<Choice> {
        Some(match word {
            "here" => Choice::Here,
            "here_tools" => Choice::HereTools,
            "lend" => Choice::Lend,
            "own" => Choice::Own,
            "none" => Choice::None,
            _ => return None,
        })
    }

    pub fn word(self) -> &'static str {
        match self {
            Choice::Here => "here",
            Choice::HereTools => "here_tools",
            Choice::Lend => "lend",
            Choice::Own => "own",
            Choice::None => "none",
        }
    }

    /// Which is used: the person's choice for the host; else the key is lent to one named in `remote.sendKey`; else the
    /// host's own login; else this computer.
    fn used(chosen: Option<Choice>, named: bool, own_login: bool) -> Choice {
        chosen.unwrap_or(match (named, own_login) {
            (true, _) => Choice::Lend,
            (_, true) => Choice::Own,
            _ => Choice::Here,
        })
    }

    fn may(self) -> May {
        match self {
            Choice::Here => May::Models,
            Choice::HereTools => May::Tools,
            Choice::Lend | Choice::Own | Choice::None => May::Nothing,
        }
    }
}

/// This computer's end, one for each window on a host. It is there from the window's start to its end, over all the
/// links between them; what a link carried ends with it.
pub struct Here(Arc<Inner>);

struct Inner {
    own: Own,
    host: Target,
    /// Where what is remembered of the host is (`remote::known`).
    data: PathBuf,
    /// The window's face.
    to_ui: broadcast::Sender<String>,
    channels: Arc<Channels>,
    forwards: ports::Forwards,
    exit: Exit,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What the host's last hello said.
    way: bool,
    own_login: bool,
    chosen: Option<Choice>,
    uses: Option<Choice>,
    /// The person signed out on the host: nothing is asked through this computer until they choose or connect again.
    shut: bool,
    /// How much was asked is about to be said.
    telling: bool,
    /// The host opened what it may not: said once.
    odd: bool,
}

/// How long after a request the window is told how many there were.
const TELL: Duration = Duration::from_secs(2);

impl Here {
    pub fn new(own: Own, host: Target, data: PathBuf, to_ui: broadcast::Sender<String>) -> Here {
        let channels = Channels::new(End::Window);
        Here(Arc::new(Inner {
            exit: Exit::new(own.clone(), host.label(), data.clone()),
            forwards: ports::Forwards::new(channels.clone()),
            own,
            host,
            data,
            to_ui,
            channels,
            state: Mutex::default(),
        }))
    }

    /// What this window's hello says of all this, once the host's hello (`theirs`) is known to be of this version: the
    /// fields to put into it. The key is in it only when the person lets it go to that host.
    pub fn hello(&self, theirs: &Value) -> Value {
        let mut s = self.0.lock();
        (s.way, s.own_login, s.shut) = (theirs["way"] == true, theirs["own_login"] == true, false);
        s.chosen = known::of(&self.0.data, &self.0.host.label()).model.as_deref().and_then(Choice::parse);
        let mut say = self.0.says(&mut s);
        if s.way {
            say["way"] = json!(true);
        }
        say
    }

    /// A link is up, its hellos said: what is to be written to it beside the session's lines.
    pub fn begin(&self, _theirs: &Value) -> Pieces {
        let i = &self.0;
        let s = i.lock();
        i.exit.lets(if s.way { s.uses.map_or(May::Nothing, Choice::may) } else { May::Nothing });
        let pieces = if s.way {
            i.channels.begin()
        } else {
            i.channels.ended(None);
            Pieces::none(&i.channels)
        };
        drop(s);
        i.tell();
        pieces
    }

    /// A `way` line of the host's. `Err`: the host broke the rules, and the link ends for that reason.
    pub fn heard(&self, line: &str) -> Result<(), String> {
        let i = &self.0;
        match i.channels.heard(i.channels.link(), line)? {
            Heard::Nothing => {}
            Heard::Opened(what, ch) if what["arena"].is_object() => {
                let i = i.clone();
                tokio::spawn(async move {
                    i.tell_soon();
                    i.exit.serve(&what["arena"], ch).await;
                });
            }
            Heard::Opened(_, ch) => {
                ch.tx.error("a host may open no such thing here");
                if !std::mem::replace(&mut i.lock().odd, true) {
                    crate::log::line(&format!("{} opened what no host may: refused, and said once", i.host.label()));
                }
            }
            Heard::Word(w) => {
                if let Some(own) = w["login"].as_bool() {
                    i.signed_there(own);
                }
            }
        }
        Ok(())
    }

    /// The link is no more: every channel ends.
    pub fn ended(&self) {
        self.0.channels.ended(None);
    }

    /// The window is no more.
    pub fn gone(&self) {
        self.0.exit.lets(May::Nothing);
        self.0.forwards.stop_all();
        self.0.channels.ended(None);
    }

    /// Whether the line carries this now (between two links it does not, and a host may not do so at all).
    pub fn carries(&self) -> bool {
        self.0.channels.up()
    }

    /// The person chose where this host's models are asked (`remote_model`; none: only to be told how it is). It is kept
    /// for the host, and a session that is on goes on so.
    pub fn choose(&self, word: Option<&str>) {
        let i = self.0.clone();
        let Some(choice) = word.and_then(Choice::parse) else { return i.tell() };
        tokio::task::spawn_blocking(move || {
            i.keep(choice);
            let mut s = i.lock();
            (s.chosen, s.shut) = (Some(choice), false);
            i.say_anew(&mut s);
            drop(s);
            i.tell();
        });
    }

    /// A chat of Arena's that the person opened in this window is the host's to read and to go on with.
    pub fn has_chat(&self, id: &str) {
        self.0.exit.has_chat(id);
    }

    /// The host's port open here, by this computer's number for it.
    pub fn forward(&self, port: u16) -> Result<u16, String> {
        let open = self.0.forwards.open(port)?;
        self.0.tell_ports();
        Ok(open)
    }

    pub fn forward_stop(&self, port: u16) {
        self.0.forwards.stop(port);
        self.0.tell_ports();
    }

    /// The host's file copied to `to` here, `most` bytes at most.
    pub async fn fetch(&self, path: &str, to: &Path, most: u64) -> Result<(), String> {
        file::fetch(&self.0.channels, &self.0.host.label(), path, to, most).await
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hello's fields for what is used now, which is worked out here.
    fn says(&self, s: &mut State) -> Value {
        let signed = self.own.now();
        let mut uses = Choice::used(s.chosen, self.own.names(&self.host), s.own_login);
        let mut lent = (uses == Choice::Lend).then(|| signed.lent()).flatten();
        if uses == Choice::Lend && lent.is_none() {
            // There is no key to lend: what else this computer has goes the other way.
            uses = Choice::Here;
        }
        let mut say = json!({});
        match uses {
            Choice::Lend => say = lent.take().unwrap_or_default(),
            Choice::Here | Choice::HereTools if s.way => match signed.door(uses == Choice::HereTools) {
                Some(door) => say["door"] = door,
                // This computer has nothing to ask either.
                None => uses = if s.own_login { Choice::Own } else { Choice::None },
            },
            // One that asks nobody is said so: it may be signed in by itself.
            Choice::None if s.way => say["door"] = json!({}),
            _ => {}
        }
        if say.as_object().is_some_and(|o| !o.is_empty()) {
            if let Some(p) = &self.own.project {
                say["project"] = json!(p);
            }
            if self.own.chats_off {
                say["chats"] = json!(false);
            }
        }
        s.uses = Some(uses);
        say
    }

    /// The session that is on hears what is used from now on.
    fn say_anew(&self, s: &mut State) {
        let hello = self.says(s);
        self.exit.lets(s.uses.filter(|_| s.way && !s.shut).map_or(May::Nothing, Choice::may));
        self.channels.say(json!({"hello": hello}));
    }

    fn keep(&self, choice: Choice) {
        let word = || Some(choice.word().to_string());
        if let Err(e) = known::change(&self.data, &self.host.label(), |k| k.model = word()) {
            crate::log::line(&format!("where {}'s models are asked could not be kept: {e}", self.host.label()));
        }
    }

    /// The person signed in on the host (`own`): it is asked with that from now on. Or signed out there, with no login
    /// of its own left: nothing is asked for it until they connect or choose again.
    fn signed_there(self: &Arc<Self>, own: bool) {
        let mut s = self.lock();
        if s.own_login == own && s.uses == Some(if own { Choice::Own } else { Choice::None }) {
            return;
        }
        s.own_login = own;
        (s.uses, s.shut) = (Some(if own { Choice::Own } else { Choice::None }), !own);
        if own {
            s.chosen = Some(Choice::Own);
            let i = self.clone();
            tokio::task::spawn_blocking(move || i.keep(Choice::Own));
        }
        self.exit.lets(May::Nothing);
        drop(s);
        self.tell();
    }

    fn tell(&self) {
        let s = self.lock();
        let said = json!({"type": "remote_model", "host": self.host.label(), "choice": s.chosen.map(Choice::word),
                          "uses": s.uses.map(Choice::word), "own_login": s.own_login, "asked": self.exit.asked()});
        drop(s);
        let _ = self.to_ui.send(said.to_string());
    }

    /// The window is told how much was asked, every now and then while something is.
    fn tell_soon(self: &Arc<Self>) {
        if std::mem::replace(&mut self.lock().telling, true) {
            return;
        }
        let i = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(TELL).await;
            i.lock().telling = false;
            i.tell();
        });
    }

    fn tell_ports(&self) {
        let said = json!({"type": "remote_forwards", "host": self.host.label(), "items": self.forwards.items()});
        let _ = self.to_ui.send(said.to_string());
    }
}

/// What a session asks that a window may answer from its own computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum To {
    Gateway,
    Arena,
    ArenaTools,
    CoreIntelTools,
    /// A provider of the person's own, by its name.
    Provider(String),
}

impl To {
    /// Its name on the line and in the door's addresses.
    pub fn name(&self) -> String {
        match self {
            To::Gateway => "gateway".into(),
            To::Arena => "arena".into(),
            To::ArenaTools => "arena-tools".into(),
            To::CoreIntelTools => "core-intel-tools".into(),
            To::Provider(n) => format!("provider/{n}"),
        }
    }

    pub fn named(name: &str) -> Option<To> {
        Some(match name {
            "gateway" => To::Gateway,
            "arena" => To::Arena,
            "arena-tools" => To::ArenaTools,
            "core-intel-tools" => To::CoreIntelTools,
            _ => To::Provider(name.strip_prefix("provider/").filter(|n| ca_llm::providers::valid_name(n))?.into()),
        })
    }
}

/// How it is asked.
pub enum Way {
    /// At its own address, with this computer's key: everywhere but in a driver whose window asks for it.
    Straight,
    /// Through the window's computer.
    Door(Through),
    /// The window's computer does not let this host ask it.
    Shut,
}

/// The driver's door to the window's computer, as an HTTP client asks through it.
#[derive(Clone)]
pub struct Through {
    /// It speaks to the door whatever an address says.
    pub client: reqwest::Client,
    /// The address asked in place of the true one, which stays the name things are kept by.
    pub url: String,
    /// The door's own key, made for this run: no key of Arena's.
    pub key: Secret,
}

/// How this process asks `to`: looked at each time a client is made.
pub fn way_to(to: To) -> Way {
    there::way_to(&to)
}

#[cfg(test)]
#[path = "remote_way/tests.rs"]
pub(crate) mod tests;
