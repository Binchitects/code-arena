//! The browser the agent opens, drives and reads: a Chrome (or Chromium, Edge, Brave) of Code Arena's own, started
//! when a tool first needs it, with a profile of its own per workspace under the data folder (signed out, never the
//! person's own Chrome or profile), headless unless `browser.headless` is off, and spoken to over the DevTools
//! protocol (`cdp.rs`). Its pages (`page.rs`) are what the tools (`tools.rs`) act on and read, and what the IDE's
//! Browser view shows as it changes (`ide_browser.rs` in the CLI: a screencast of the page shown).
//!
//! The session holds one [`Browsers`] in its [`crate::Context`]; its sub-agents share it through the context's clone,
//! and the tools are made with the same one (their subject, the page's address, is read while the question is
//! asked). Each page has a lock that its calls take one at a time, since reads run side by side. Chrome runs as the
//! person, outside the commands' sandbox, as the MCP servers do; dropped, it is killed with its helpers.

pub mod cdp;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod launch;
#[cfg(test)]
mod live;
pub mod page;
pub mod screen;
mod secrets;
mod snapshot;
mod tools;
mod trace;

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

pub use cdp::{Cdp, Event};
pub use launch::kill_all;
pub use page::Page;
pub use tools::{listed_note, tools};

/// How long one call to the browser may take, unless it says otherwise.
pub const LIMIT: Duration = Duration::from_secs(15);
/// How long what the browser said is waited for to be taken into the pages.
const CATCH_UP: Duration = Duration::from_secs(5);

/// What a tool that only reads says when no page is open.
pub const NOT_OPEN: &str = "No page is open: open one with browser_open first.";

/// What every call says while `browser.enabled` is off.
pub const OFF: &str = "The browser is turned off (browser.enabled): it is used again once the setting is on.";

/// The names Chrome and its kin are found by on `PATH`, in the order they are taken.
const NAMES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "chrome",
    "microsoft-edge",
    "microsoft-edge-stable",
    "msedge",
    "brave-browser",
    "brave",
];

/// Where Chrome and its kin are installed when not on `PATH`, by system.
fn installed() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        let apps = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Chromium.app/Contents/MacOS/Chromium",
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        let mut all: Vec<PathBuf> = apps.iter().map(|a| Path::new("/Applications").join(a)).collect();
        if let Some(home) = std::env::var_os("HOME") {
            all.extend(apps.iter().map(|a| Path::new(&home).join("Applications").join(a)));
        }
        all
    } else if cfg!(windows) {
        let bases: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect();
        let apps = [
            "Google\\Chrome\\Application\\chrome.exe",
            "Chromium\\Application\\chrome.exe",
            "Microsoft\\Edge\\Application\\msedge.exe",
            "BraveSoftware\\Brave-Browser\\Application\\brave.exe",
        ];
        apps.iter().flat_map(|a| bases.iter().map(move |b| b.join(a))).collect()
    } else {
        vec![]
    }
}

/// A program by its name in one of `PATH`'s folders (with Windows' endings there).
fn on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ""] } else { &[""] };
    std::env::split_paths(path?)
        .filter(|d| !d.as_os_str().is_empty())
        .flat_map(|d| endings.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|c| c.is_file())
}

/// Every Chrome (or Chromium, Edge, Brave) here, in the order one is taken: those on `PATH` (this `PATH`), then
/// those installed where the system puts them. The IDE's own window and the diagrams use this list too.
pub fn candidates(path: Option<&OsStr>) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = NAMES.iter().filter_map(|n| on_path(n, path)).collect();
    for p in installed() {
        if p.is_file() && !all.contains(&p) {
            all.push(p);
        }
    }
    all
}

/// The browser to start: `browser.executable` when set (a path, or a name on `PATH`), else the first of
/// [`candidates`]. A setting that names nothing here finds nothing: no other is taken in its place.
pub fn find(executable: Option<&str>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    match executable.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) if e.contains(['/', '\\']) => Some(PathBuf::from(e)).filter(|p| p.is_file()),
        Some(e) => on_path(e, path.as_deref()),
        None => candidates(path.as_deref()).into_iter().next(),
    }
}

/// How the browser is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `browser.executable`.
    pub executable: Option<PathBuf>,
    /// `browser.headless`: no window (the IDE's Browser view shows the page).
    pub headless: bool,
    /// `browser.args`: more flags, after Code Arena's own.
    pub args: Vec<String>,
    /// The profile it is started with.
    pub profile: PathBuf,
    /// `browser.enabled`.
    pub enabled: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            executable: None,
            headless: true,
            args: vec![],
            profile: std::env::temp_dir().join(format!("code-arena-browser-{}", std::process::id())),
            enabled: true,
        }
    }
}

/// A short name of a folder that stays the same from run to run (FNV-1a of its path).
fn folder_key(root: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let name: String = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(40)
        .collect();
    format!("{}-{:08x}", if name.is_empty() { "folder" } else { &name }, h as u32)
}

impl Config {
    /// The browser of a workspace: its profile is the workspace's own, in the data folder's `browser` folder.
    pub fn of(data: &Path, root: &Path) -> Config {
        Config { profile: data.join("browser").join(folder_key(root)), ..Config::default() }
    }
}

/// A page as the faces and the tools list it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    /// Its number: `browser_select_page` takes it.
    pub n: u64,
    pub url: String,
    pub title: String,
}

/// The browser as it stands, read at once (by a tool's subject, by the IDE).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Now {
    pub running: bool,
    pub pages: Vec<Shown>,
    /// The current page's number.
    pub current: Option<u64>,
}

impl Now {
    /// The current page's address.
    pub fn url(&self) -> Option<&str> {
        let c = self.current?;
        self.pages.iter().find(|p| p.n == c).map(|p| p.url.as_str())
    }
}

/// What a running browser's pages are, shared by its calls and the task that reads its events.
#[derive(Default)]
struct Held {
    pages: Vec<(u64, Arc<Page>)>,
    current: Option<u64>,
    next: u64,
    /// The browser these are of (its [`Live`]'s number): a look begun in an earlier browser changes nothing here.
    of: u64,
    /// The files of this machine its pages loaded, whatever page or document loaded them (a page closed since
    /// included), each by the number of its last load, kept until the browser is closed: the sessions that share the
    /// browser allow folders of their own, and each judges every file by its own ([`Live::marked`]). A file loaded
    /// again is judged again (what its path leads to may have changed: a link taken elsewhere).
    files: BTreeMap<u64, String>,
    /// Each file's number in `files`.
    known: HashMap<String, u64>,
    /// The number of the last load.
    loads: u64,
    /// What each set of folders (as [`Live::marked`] is given them) found of `files`.
    judged: HashMap<String, Judged>,
    /// Its pages loaded more files than are kept to be looked at: none of its pages is read, whatever the folders.
    too_many: bool,
    /// A page not on the web opened another before Code Arena saw what that one loaded: no page that is not on the
    /// web is read (they share their storage) until the browser is closed.
    unseen: bool,
    /// The storage file pages share, kept in the profile, could not be cleared when the browser started: no page
    /// that is not on the web is read.
    storage_kept: bool,
}

/// How far a set of folders looked at a browser's files.
#[derive(Default)]
struct Judged {
    /// The files loaded up to this load are inside them.
    inside: u64,
    /// One is not: what it held may have gone anywhere in the browser (the page's next address or title, its
    /// console, its `window.name`, a page it opened, the storage file pages share), so nothing of the browser is read
    /// with these folders until it is closed. A workspace that allows the file reads it still: it was its to read.
    outside: bool,
}

/// The most files a browser's pages may load in its life that are kept to be looked at.
const MOST_FILES: usize = 10_000;

/// What is said once the browser's pages loaded more files than are kept to be looked at.
pub const TOO_MANY_FILES: &str = "The browser's pages loaded more files than can be looked at: a page is read only \
     when each file its browser loaded is known to be inside the folders this workspace allows. Nothing of the \
     browser is read until it is closed (browser_close each page: the last one closes the browser).";

/// What is said once a page of the browser loaded a file outside the workspace's folders.
pub const OUTSIDE: &str = "A page of the browser loaded a file outside the folders this workspace allows. What it \
     held may have gone to any page of it (an address, a title, the console, the storage file pages share): nothing \
     of the browser is read until it is closed (browser_close each page: the last one closes the browser).";

/// What is said of a page a page not on the web opened before what it loaded could be seen.
pub const LOADS_UNSEEN: &str = "This page was opened by a page that is not on the web before Code Arena saw what it \
     loaded: it is not read while it is open, whatever it goes to (browser_close closes it).";

/// What is said of a page not on the web once such a page opened another unseen.
pub const OTHERS_UNSEEN: &str = "A page that is not on the web opened another before Code Arena saw what that one \
     loaded, and pages that are not on the web share their storage: none is read until the browser is closed \
     (browser_close each page: the last one closes the browser).";

/// What is said of a page not on the web when the storage file pages share could not be cleared.
pub const STORAGE_KEPT: &str = "The storage that pages not on the web share could not be cleared when the browser \
     started: none of them is read in this browser.";

impl Held {
    /// Files its pages loaded, kept to be looked at.
    fn loaded(&mut self, files: Vec<String>) {
        if self.too_many {
            return;
        }
        for f in files {
            self.loads += 1;
            if let Some(was) = self.known.insert(f.clone(), self.loads) {
                self.files.remove(&was);
            }
            self.files.insert(self.loads, f);
            if self.files.len() > MOST_FILES {
                self.too_many = true;
                self.files = BTreeMap::new();
                self.known = HashMap::new();
                return;
            }
        }
    }

    /// Why nothing of the browser is read with these folders, when it is not.
    fn refused(&self, folders: &str) -> Option<String> {
        if self.too_many {
            return Some(TOO_MANY_FILES.into());
        }
        // The file is not named: a page may name one after what it read (`file:///…/<a secret>.png`).
        self.judged.get(folders).is_some_and(|j| j.outside).then(|| OUTSIDE.into())
    }
}

/// Whether a page Code Arena did not see load (the browser's first, one made at an address) may hold what it loaded
/// unseen: one not on the web and not blank.
fn loads_unseen(url: &str) -> bool {
    !on_the_web(url) && !matches!(url, "" | "about:blank")
}

/// Whether an address is a web page's: one that loads no file of this machine into its frames, which the browser
/// refuses it.
pub(crate) fn on_the_web(url: &str) -> bool {
    url::Url::parse(url.trim()).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// What [`Browsers`] keeps that its event reader changes too.
struct Common {
    held: Mutex<Held>,
    now: Mutex<Now>,
    changed: watch::Sender<u64>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Common {
    /// `now` made again from the pages, and whoever watches told.
    fn refresh(&self, running: bool) {
        let shown = {
            let h = lock(&self.held);
            let pages = h
                .pages
                .iter()
                .map(|(n, p)| {
                    let s = p.state();
                    Shown { n: *n, url: s.url.clone(), title: s.title.clone() }
                })
                .collect();
            Now { running, pages, current: h.current }
        };
        let changed = {
            let mut now = lock(&self.now);
            let changed = *now != shown;
            *now = shown;
            changed
        };
        if changed {
            self.changed.send_modify(|g| *g += 1);
        }
    }

    fn page_of_target(&self, target: &str) -> Option<Arc<Page>> {
        lock(&self.held).pages.iter().find(|(_, p)| p.target == target).map(|(_, p)| p.clone())
    }
}

/// A running browser: the connection to it, and Chrome itself when this program started it.
pub struct Live {
    pub cdp: Arc<Cdp>,
    /// Its number, of its own in this program ([`Held::of`]).
    id: u64,
    chrome: Option<launch::Chrome>,
    common: Arc<Common>,
    reader: tokio::task::JoinHandle<()>,
    /// The number of the last event taken into the pages.
    read: watch::Receiver<u64>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Live {
    /// A page's call, with the usual deadline.
    pub async fn call(&self, page: &Page, method: &str, params: Value) -> Result<Value, String> {
        self.cdp.call(Some(&page.session), method, params, LIMIT).await
    }

    pub async fn call_for(&self, page: &Page, method: &str, params: Value, limit: Duration) -> Result<Value, String> {
        self.cdp.call(Some(&page.session), method, params, limit).await
    }

    /// The browser's events from now on.
    pub fn events(&self) -> broadcast::Receiver<Arc<Event>> {
        self.cdp.events()
    }

    /// Whether every event the browser sent before now (before each answer already come) is taken into its pages:
    /// waited for at most a few seconds.
    pub async fn caught_up(&self) -> bool {
        let sent = self.cdp.sent();
        let mut read = self.read.clone();
        matches!(tokio::time::timeout(CATCH_UP, read.wait_for(|n| *n >= sent)).await, Ok(Ok(_)))
    }

    /// Refused when nothing of the browser is read with these folders: one of its pages loaded a file outside them
    /// (`inside`, which judges by them, refuses it), and what that file held may have gone to any page of it, until it
    /// is closed. `folders` names the folders `inside` allows (the sessions sharing the browser may allow others, or
    /// the same ones again once one is added or taken out): the files they have not looked at yet are, outside the
    /// pages' lock, and only then are they marked as looked at, so that a call running at the same time looks at them
    /// too or sees the mark. Called once the events before it are taken in ([`Live::caught_up`]).
    pub fn marked(&self, folders: &str, inside: impl Fn(&str) -> Result<(), String>) -> Result<(), String> {
        let (new, upto) = {
            let h = lock(&self.common.held);
            if h.of != self.id {
                return Err(NOT_OPEN.into());
            }
            if let Some(why) = h.refused(folders) {
                return Err(why);
            }
            let from = h.judged.get(folders).map_or(0, |j| j.inside);
            (h.files.range(from + 1..).map(|(_, f)| f.clone()).collect::<Vec<_>>(), h.loads)
        };
        // Each is a walk of the file system: not done under the lock the event reader takes for each event.
        let outside = new.iter().any(|f| inside(f).is_err());
        let mut h = lock(&self.common.held);
        if h.of != self.id {
            return Err(NOT_OPEN.into());
        }
        let j = h.judged.entry(folders.to_string()).or_default();
        if outside {
            j.outside = true;
        } else {
            j.inside = j.inside.max(upto);
        }
        h.refused(folders).map_or(Ok(()), Err)
    }

    /// Refused when nothing of this page is read: nothing of the browser is with these folders ([`Live::marked`]);
    /// the page was opened unseen; or it is not on the web and pages that are not may hold what an unseen page read,
    /// or what an earlier browser's left in the storage they share.
    pub fn readable(
        &self,
        folders: &str,
        page: &Page,
        inside: impl Fn(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        self.marked(folders, inside)?;
        let h = lock(&self.common.held);
        let s = page.state();
        if s.unseen {
            return Err(LOADS_UNSEEN.into());
        }
        if on_the_web(&s.url) {
            return Ok(());
        }
        if h.unseen {
            return Err(OTHERS_UNSEEN.into());
        }
        if h.storage_kept {
            return Err(STORAGE_KEPT.into());
        }
        Ok(())
    }

    /// The page of this number.
    pub fn page(&self, n: u64) -> Option<Arc<Page>> {
        lock(&self.common.held).pages.iter().find(|(k, _)| *k == n).map(|(_, p)| p.clone())
    }

    /// The program it runs (none: one this program did not start).
    pub fn program(&self) -> Option<&Path> {
        self.chrome.as_ref().map(|c| c.program.as_path())
    }
}

/// The browsers made, by their profiles ([`Browsers::shared`]).
static MADE: Mutex<Vec<(PathBuf, std::sync::Weak<Browsers>)>> = Mutex::new(Vec::new());

/// The session's browser: none running until a tool (or the person, in the IDE) opens a page.
pub struct Browsers {
    config: Mutex<Config>,
    /// A DevTools address connected to instead of starting a browser (the tests' fake one).
    endpoint: Option<String>,
    live: tokio::sync::Mutex<Option<Arc<Live>>>,
    common: Arc<Common>,
}

impl Default for Browsers {
    fn default() -> Browsers {
        Browsers::new(Config::default())
    }
}

impl std::fmt::Debug for Browsers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browsers").field("now", &self.now()).finish()
    }
}

impl Browsers {
    pub fn new(config: Config) -> Browsers {
        Browsers {
            config: Mutex::new(config),
            endpoint: None,
            live: tokio::sync::Mutex::new(None),
            common: Arc::new(Common { held: Mutex::default(), now: Mutex::default(), changed: watch::channel(0).0 }),
        }
    }

    /// The browser of this profile, the one already made when there is one (another session in the same folder, a
    /// session taken up in its place), told how it is started from now on. Two would fight over the profile: the
    /// second Chrome could not start while the first runs.
    pub fn shared(config: Config) -> Arc<Browsers> {
        let mut made = lock(&MADE);
        made.retain(|(_, b)| b.strong_count() > 0);
        if let Some(b) = made.iter().find(|(p, _)| *p == config.profile).and_then(|(_, b)| b.upgrade()) {
            b.configure(config);
            return b;
        }
        let profile = config.profile.clone();
        let b = Arc::new(Browsers::new(config));
        made.push((profile, Arc::downgrade(&b)));
        b
    }

    /// The one made for this profile, while a session has it.
    pub fn of_profile(profile: &Path) -> Option<Arc<Browsers>> {
        let made = lock(&MADE);
        made.iter().find(|(p, _)| p == profile).and_then(|(_, b)| b.upgrade())
    }

    /// One that connects to this DevTools address instead of starting a browser: for tests, with a fake browser.
    pub fn at(ws: &str) -> Browsers {
        Browsers { endpoint: Some(ws.to_string()), ..Browsers::default() }
    }

    /// How it is started from now on (a running browser goes on as it was started).
    pub fn configure(&self, config: Config) {
        *lock(&self.config) = config;
    }

    pub fn config(&self) -> Config {
        lock(&self.config).clone()
    }

    /// The browser it would start, when there is one to start (and it is not turned off).
    pub fn found(&self) -> Option<PathBuf> {
        if self.endpoint.is_some() {
            return Some(PathBuf::from("chrome"));
        }
        let c = self.config();
        if !c.enabled {
            return None;
        }
        find(c.executable.as_deref().and_then(Path::to_str))
    }

    /// Its pages as they stand.
    pub fn now(&self) -> Now {
        lock(&self.common.now).clone()
    }

    /// Changes each time [`Browsers::now`] does.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.common.changed.subscribe()
    }

    /// The running browser; one is started when `start` and none runs. Without `start` and none running: `NOT_OPEN`.
    pub async fn live(&self, start: bool) -> Result<Arc<Live>, String> {
        let mut live = self.live.lock().await;
        // Turned off: a running browser is ended (not left to the agent until its last page closes), and none starts.
        if !self.config().enabled {
            let was = live.take();
            *lock(&self.common.held) = Held::default();
            self.common.refresh(false);
            if let Some(mut l) = was.and_then(Arc::into_inner)
                && let Some(chrome) = l.chrome.take()
            {
                chrome.end().await;
            }
            return Err(OFF.into());
        }
        if let Some(l) = live.as_ref() {
            if !l.cdp.is_closed() {
                return Ok(l.clone());
            }
            *live = None;
            *lock(&self.common.held) = Held::default();
            self.common.refresh(false);
        }
        if !start {
            return Err(NOT_OPEN.into());
        }
        let (cdp, chrome) = match &self.endpoint {
            Some(ws) => (Cdp::connect(ws, LIMIT).await?, None),
            None => {
                let config = self.config();
                let program = find(config.executable.as_deref().and_then(Path::to_str)).ok_or_else(|| {
                    "No Chrome, Chromium, Edge or Brave is installed here (set browser.executable to one).".to_string()
                })?;
                let mut c = launch::Chrome::start(&program, &config).await?;
                (c.connection(LIMIT).await?, Some(c))
            }
        };
        let cdp = Arc::new(cdp);
        let (events, before) = cdp.feed();
        let (read, read_rx) = watch::channel(before);
        let reader = tokio::spawn(read_events(events, read, cdp.clone(), self.common.clone()));
        static BROWSERS: AtomicU64 = AtomicU64::new(1);
        let id = BROWSERS.fetch_add(1, Ordering::Relaxed);
        lock(&self.common.held).of = id;
        let made = Arc::new(Live { cdp: cdp.clone(), id, chrome, common: self.common.clone(), reader, read: read_rx });
        cdp.call(None, "Target.setDiscoverTargets", json!({"discover": true}), LIMIT).await?;
        // A page writes no file: a download would go outside the workspace (the person's own downloads folder).
        cdp.call(None, "Browser.setDownloadBehavior", json!({"behavior": "deny"}), LIMIT).await?;
        // The page it began with (Chrome is started at about:blank), else a new one: a page already elsewhere (a
        // browser connected to) may have loaded what was not seen.
        let targets = cdp.call(None, "Target.getTargets", json!({}), LIMIT).await?;
        let first =
            targets["targetInfos"].as_array().into_iter().flatten().find(|t| t["type"] == "page").map(|t| {
                (t["targetId"].as_str().unwrap_or("").to_string(), t["url"].as_str().unwrap_or("").to_string())
            });
        let (target, url) = match first {
            Some(t) if matches!(t.1.as_str(), "" | "about:blank") => t,
            _ => (create(&cdp, "about:blank").await?, "about:blank".to_string()),
        };
        let n = attach(&cdp, &self.common, &target, &url, loads_unseen(&url)).await?;
        // File pages share one storage, kept in the profile: what a page that loaded a file outside the workspace's
        // folders wrote there in an earlier browser is gone before a page is read. (Asked of a page: the browser's
        // own target has no storage of a profile.) Each way of asking it is tried until one is taken.
        let first = made.page(n).ok_or("the browser's first page closed at once")?;
        let mut cleared = false;
        for (method, key, value) in CLEARS {
            let mut params = json!({"storageTypes": "all"});
            params[*key] = json!(value);
            if cdp.call(Some(&first.session), method, params, LIMIT).await.is_ok() {
                cleared = true;
                break;
            }
        }
        {
            let mut h = lock(&self.common.held);
            h.storage_kept = !cleared;
            h.current = Some(n);
        }
        self.common.refresh(true);
        *live = Some(made.clone());
        Ok(made)
    }

    /// The current page, with its browser. `start`: a browser started (and a page opened) when none is.
    pub async fn page(&self, start: bool) -> Result<(Arc<Live>, Arc<Page>), String> {
        let live = self.live(start).await?;
        let current = {
            let h = lock(&self.common.held);
            h.current.and_then(|c| h.pages.iter().find(|(n, _)| *n == c)).map(|(_, p)| p.clone())
        };
        match current {
            Some(p) => Ok((live, p)),
            None if start => {
                let (_, p) = self.new_page("about:blank").await?;
                Ok((live, p))
            }
            None => Err(NOT_OPEN.into()),
        }
    }

    /// A new page at this address, made the current one.
    pub async fn new_page(&self, url: &str) -> Result<(Arc<Live>, Arc<Page>), String> {
        let live = self.live(true).await?;
        let target = create(&live.cdp, url).await?;
        let n = attach(&live.cdp, &self.common, &target, url, loads_unseen(url)).await?;
        lock(&self.common.held).current = Some(n);
        self.common.refresh(true);
        let p = live.page(n).ok_or("the new page closed at once")?;
        Ok((live, p))
    }

    /// The page of this number made the current one.
    pub fn select(&self, n: u64) -> Result<Arc<Page>, String> {
        let p = {
            let mut h = lock(&self.common.held);
            let p = h.pages.iter().find(|(k, _)| *k == n).map(|(_, p)| p.clone());
            if p.is_some() {
                h.current = Some(n);
            }
            p
        };
        self.common.refresh(true);
        p.ok_or_else(|| format!("There is no page {n}: browser_pages lists them."))
    }

    /// The page of this number (none: the current one) as it is held now, with its number: read at once, without
    /// the browser (what a call is asked about is bound to it).
    pub fn held(&self, n: Option<u64>) -> Option<(u64, Arc<Page>)> {
        let h = lock(&self.common.held);
        let n = n.or(h.current)?;
        h.pages.iter().find(|(k, _)| *k == n).map(|(k, p)| (*k, p.clone()))
    }

    /// The page of this target, while it is open.
    pub fn of_target(&self, target: &str) -> Option<Arc<Page>> {
        self.common.page_of_target(target)
    }

    /// A page's number, by its target (two pages at one address have numbers of their own).
    pub fn number_of(&self, page: &Page) -> Option<u64> {
        lock(&self.common.held).pages.iter().find(|(_, p)| p.target == page.target).map(|(n, _)| *n)
    }

    /// Closes the page of this number (none: the current one). The last one closed, the browser goes too.
    pub async fn close(&self, n: Option<u64>) -> Result<String, String> {
        let (live, page) = match n {
            Some(n) => {
                let live = self.live(false).await?;
                let p = live.page(n).ok_or_else(|| format!("There is no page {n}: browser_pages lists them."))?;
                (live, p)
            }
            None => self.page(false).await?,
        };
        self.close_page(live, page, true).await
    }

    /// Closes this page. The last one closed, the browser goes too. `named`: its address is said.
    pub async fn close_page(&self, live: Arc<Live>, page: Arc<Page>, named: bool) -> Result<String, String> {
        let url = if named { secrets::address(&page.url()) } else { "the page".into() };
        let only = lock(&self.common.held).pages.len() <= 1;
        if only {
            // Let go of first, so the browser is ended (and waited for) by the shut.
            drop((live, page));
            self.shut().await;
            return Ok(format!("Closed {url}, the last page: the browser is closed too."));
        }
        live.cdp.call(None, "Target.closeTarget", json!({"targetId": page.target}), LIMIT).await?;
        forget(&self.common, &page.target);
        Ok(format!("Closed {url}."))
    }

    /// The browser closed, if one runs: ended, when nothing else holds it, before this returns (so its profile is
    /// free for the next one, and its port shut).
    pub async fn shut(&self) {
        let was = self.live.lock().await.take();
        *lock(&self.common.held) = Held::default();
        self.common.refresh(false);
        if let Some(mut live) = was.and_then(Arc::into_inner)
            && let Some(chrome) = live.chrome.take()
        {
            chrome.end().await;
        }
    }

    /// The running browser, if one runs (it is not started).
    pub async fn running(&self) -> Option<Arc<Live>> {
        self.live(false).await.ok()
    }
}

/// A new page target.
async fn create(cdp: &Cdp, url: &str) -> Result<String, String> {
    let r = cdp.call(None, "Target.createTarget", json!({"url": url}), LIMIT).await?;
    r["targetId"].as_str().map(str::to_string).ok_or_else(|| "the browser made no page".to_string())
}

/// How the storage that pages not on the web share is asked to be cleared: the method, its key and the value, in
/// the order tried.
const CLEARS: &[(&str, &str, &str)] = &[
    ("Storage.clearDataForOrigin", "origin", "file://"),
    ("Storage.clearDataForStorageKey", "storageKey", "file:///"),
];

/// A page attached to, its events asked for, and kept by its number. `unseen`: it may have loaded before it was
/// attached to what Code Arena did not see, so it is not read while it is open (nor, as they share their storage,
/// any page not on the web).
async fn attach(cdp: &Cdp, common: &Common, target: &str, url: &str, unseen: bool) -> Result<u64, String> {
    if let Some(n) = lock(&common.held).pages.iter().find(|(_, p)| p.target == target).map(|(n, _)| *n) {
        return Ok(n);
    }
    let r = cdp.call(None, "Target.attachToTarget", json!({"targetId": target, "flatten": true}), LIMIT).await?;
    let session = r["sessionId"].as_str().ok_or("the browser gave no session for the page")?.to_string();
    let page = Arc::new(Page::new(target, &session, url));
    page.state().unseen = unseen;
    let n = {
        let mut h = lock(&common.held);
        h.unseen |= unseen;
        h.next += 1;
        let n = h.next;
        h.pages.push((n, page.clone()));
        n
    };
    // Its requests first: from its next document on (which Page tells of), every one it makes is seen.
    for m in ["Network.enable", "Page.enable", "Runtime.enable", "Log.enable"] {
        cdp.call(Some(&session), m, json!({}), LIMIT).await?;
    }
    Ok(n)
}

/// A page gone: the current one is the last left.
fn forget(common: &Common, target: &str) {
    {
        let mut h = lock(&common.held);
        let was = h.pages.iter().find(|(_, p)| p.target == target).map(|(n, _)| *n);
        h.pages.retain(|(_, p)| p.target != target);
        if was.is_some() && h.current == was {
            h.current = h.pages.last().map(|(n, _)| *n);
        }
    }
    common.refresh(true);
}

/// What the browser says, taken into its pages as it comes (every event: none is missed), and `read` told the
/// number of each once it is. A page opened by another (`window.open`, a link's new tab) is attached to and listed.
async fn read_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<Arc<Event>>,
    read: watch::Sender<u64>,
    cdp: Arc<Cdp>,
    common: Arc<Common>,
) {
    while let Some(e) = events.recv().await {
        take_event(&e, &cdp, &common);
        read.send_replace(e.seq);
    }
}

fn take_event(e: &Event, cdp: &Arc<Cdp>, common: &Arc<Common>) {
    let p = &e.params;
    match (e.method.as_str(), &e.session) {
        ("Target.targetInfoChanged", None) => {
            let info = &p["targetInfo"];
            if let Some(page) = common.page_of_target(info["targetId"].as_str().unwrap_or("")) {
                let mut s = page.state();
                s.title = info["title"].as_str().unwrap_or("").to_string();
                if let Some(u) = info["url"].as_str().filter(|u| !u.is_empty()) {
                    s.url = u.to_string();
                }
            }
            common.refresh(true);
        }
        ("Target.targetDestroyed", None) | ("Target.detachedFromTarget", None) => {
            if let Some(t) = p["targetId"].as_str() {
                forget(common, t);
            }
        }
        ("Target.targetCreated", None)
            if p["targetInfo"]["type"] == "page" && p["targetInfo"]["openerId"].is_string() =>
        {
            let (target, url) = (
                p["targetInfo"]["targetId"].as_str().unwrap_or("").to_string(),
                p["targetInfo"]["url"].as_str().unwrap_or("").to_string(),
            );
            let opener = p["targetInfo"]["openerId"].as_str().unwrap_or("");
            // Decided as the event is taken, under the pages' lock, not once the page is attached to: the opener's
            // address is the one it had when it opened the page (an address it goes to after is taken in after), and
            // a call on a page not on the web that runs before the attach is answered sees the mark. One not on the
            // web, opened by a page not on the web (or by one not known), may have loaded what was not seen; a web
            // page's popup (`window.open('')`, written into by its opener) can load no file.
            let unseen = {
                let mut h = lock(&common.held);
                let by_web =
                    h.pages.iter().find(|(_, p)| p.target == opener).is_some_and(|(_, p)| on_the_web(&p.url()));
                let unseen = !on_the_web(&url) && !by_web;
                h.unseen |= unseen;
                unseen
            };
            let (cdp, common) = (cdp.clone(), common.clone());
            tokio::spawn(async move {
                if attach(&cdp, &common, &target, &url, unseen).await.is_ok() {
                    common.refresh(true);
                }
            });
        }
        (method, Some(session)) => {
            // Under the pages' lock: a file the page loaded is in the browser's list as soon as the event is taken.
            let shown = {
                let mut h = lock(&common.held);
                let Some(page) = h.pages.iter().find(|(_, p)| &p.session == session).map(|(_, p)| p.clone()) else {
                    return;
                };
                let mut s = page.state();
                let shown = s.take(method, p);
                h.loaded(s.files());
                shown
            };
            if shown {
                common.refresh(true);
            }
        }
        _ => {}
    }
}

/// An address as a kept rule reads it: whole, but without a user or password (so `http://localhost:1@evil.example`
/// is `http://evil.example/`, not an address at localhost).
pub fn subject_url(url: &str) -> String {
    let url = url.trim();
    match url::Url::parse(url) {
        Ok(mut u) if u.has_host() => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.to_string()
        }
        Ok(u) => u.to_string().chars().take(200).collect(),
        // Matched by no rule written on an address (`http://localhost:evil.example/` is not at localhost).
        Err(_) => format!("{UNREADABLE}{}", url.chars().take(200).collect::<String>()),
    }
}

/// What the subject of an address that does not parse begins with.
pub const UNREADABLE: &str = "not an address: ";

/// An address's origin (scheme, host, port), to tell that a page went elsewhere.
pub fn origin(url: &str) -> String {
    match url::Url::parse(url.trim()) {
        Ok(u) if u.has_host() => u.origin().ascii_serialization(),
        Ok(u) => u.scheme().to_string(),
        Err(_) => url.trim().to_string(),
    }
}

/// The site (scheme, host and port) "Always" keeps a browser call by: an http or https address's only; none for any
/// other subject (no page, an address that does not parse, a file, about: or data:).
pub fn site(subject: &str) -> Option<String> {
    let u = url::Url::parse(subject.trim()).ok()?;
    (matches!(u.scheme(), "http" | "https") && u.has_host()).then(|| u.origin().ascii_serialization())
}

/// Whether an address is on this machine (localhost, a `.localhost` name, a loopback address).
pub fn is_local(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url.trim()) else { return false };
    match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback() || a.is_unspecified(),
        Some(url::Host::Ipv6(a)) => a.is_loopback() || a.is_unspecified(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_is_found_on_path_first_by_its_names_order_and_a_setting_finds_only_what_it_names() {
        let d = tempfile::tempdir().expect("temp");
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(&a).expect("dir");
        std::fs::create_dir_all(&b).expect("dir");
        let path = std::env::join_paths([&a, &b]).expect("path");
        assert!(candidates(Some(&path)).iter().all(|p| !p.starts_with(d.path())));
        std::fs::write(b.join("google-chrome"), "").expect("w");
        std::fs::write(a.join("chromium"), "").expect("w");
        let found = candidates(Some(&path));
        // google-chrome is named before chromium, whichever folder comes first.
        assert_eq!(found[..2], [b.join("google-chrome"), a.join("chromium")]);
        let file = a.join("chromium");
        assert_eq!(find(file.to_str()), Some(file.clone()));
        assert_eq!(find(Some("/nowhere/chrome")), None);
    }

    #[test]
    fn a_profile_has_one_browser_told_the_newest_settings() {
        let d = tempfile::tempdir().expect("temp");
        let config = Config::of(d.path(), Path::new("/home/me/app"));
        let a = Browsers::shared(config.clone());
        let b = Browsers::shared(Config { headless: false, ..config.clone() });
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!a.config().headless);
        let other = Browsers::shared(Config::of(d.path(), Path::new("/home/me/other")));
        assert!(!Arc::ptr_eq(&a, &other));
        drop((a, b));
        // Gone with its last holder: a new one is made.
        let again = Browsers::shared(config);
        assert!(again.config().headless);
    }

    #[test]
    fn a_workspace_has_a_profile_of_its_own_under_the_data_folder() {
        let c = Config::of(Path::new("/data"), Path::new("/home/me/my app"));
        let again = Config::of(Path::new("/data"), Path::new("/home/me/my app"));
        let other = Config::of(Path::new("/data"), Path::new("/home/me/other/my app"));
        assert!(c.profile.starts_with("/data/browser"));
        assert!(c.profile.to_string_lossy().contains("my-app-"));
        assert_eq!(c.profile, again.profile);
        assert_ne!(c.profile, other.profile);
        assert!(c.headless && c.enabled && c.args.is_empty());
    }

    #[test]
    fn an_address_as_a_rule_reads_it_has_no_user_and_local_ones_are_told_apart() {
        assert_eq!(subject_url("http://localhost:1@evil.example/x"), "http://evil.example/x");
        assert_eq!(subject_url("http://user:pw@localhost:3000/a?b=1"), "http://localhost:3000/a?b=1");
        assert_eq!(subject_url(" http://localhost:5173 "), "http://localhost:5173/");
        // An address that does not parse is matched by no rule on an address.
        assert_eq!(subject_url("http://localhost:evil.example/"), "not an address: http://localhost:evil.example/");
        assert_eq!(origin("http://localhost:3000/a"), "http://localhost:3000");
        assert_ne!(origin("http://localhost:3000/a"), origin("http://localhost:3001/a"));
        for local in ["http://localhost:3000", "http://127.0.0.1:8080/x", "http://[::1]:4000", "http://app.localhost"] {
            assert!(is_local(local), "{local}");
        }
        for far in ["https://example.com", "http://localhost.example.com", "http://localhost:1@evil.example"] {
            assert!(!is_local(far), "{far}");
        }
    }
}
