//! The Android app's engine: the line to the computer, Arena's chats, the kept copy, the one list out of the two, and
//! every decision of the app. There is no Android in it: the bridge (`crates/ca-phone-jni`) hands it the shell as a
//! [`Shell`], and a test or `examples/phone-bridge.rs` hands it another. The protocol is docs/phone-protocol.md.
//!
//! Who does what:
//!
//! - [`Engine`]: five calls in ([`Engine::start`], [`Engine::page`], [`Engine::shell`], [`Engine::give`],
//!   [`Engine::stop`]), four callbacks out ([`Shell`]). A call only fills a queue and comes back.
//! - [`Core`]: what every part is given: the [`Folder`], the [`Clock`], the [`Calls`], the [`Keep`], the runtime.
//! - `page` takes the page's lines apart and gives each to its part; `list`, `thread`, `keep` hold what is shown;
//!   `line`, `pair`, `sheet` speak to the computer; `arena` to Arena; `newer` looks for a newer app; `words` has every
//!   sentence.
//!
//! Threads: `phone-1` and `phone-2` (one tokio runtime), `phone-keep` (the SQLite file, alone), `phone-calls` (all four
//! callbacks, in order). None runs before `start` and none after `stop`.
//!
//! **A panic never crosses the bridge and is never a yes.** The library is built with a profile that unwinds. A part that
//! panics ends the parts, is noted without anybody's words (`last-fault.txt`), and the engine starts once more; a second
//! one within a minute stays down until the person presses "Start again".

pub mod arena;
pub mod calls;
pub mod folder;
pub mod keep;
pub mod line;
pub mod list;
pub mod newer;
pub mod page;
pub mod pair;
pub mod sheet;
pub mod thread;
pub mod wire;
pub mod words;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
pub use zeroize::Zeroizing;

pub use calls::{Calls, Key, No};
pub use folder::{Clock, Folder, Wall};
pub use keep::Keep;

/// What the engine calls: the Java shell through the bridge, or a stand-in. All four are called on the thread
/// `phone-calls` alone, one after the other, and may take their time only with what they are for: `sign` and `wrap`
/// come back at once, and their answer comes by [`Engine::give`].
pub trait Shell: Send + Sync + 'static {
    /// One line or more for the page, each with its line end.
    fn to_page(&self, lines: &str);
    /// One line for the shell itself.
    fn to_shell(&self, line: &str);
    /// `text` signed by the keystore's key `key`, for the open sheet `sheet` (0 with [`Key::Who`]).
    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]);
    /// `bytes` closed by the keystore's own key, or opened.
    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]);
}

/// What `start` is given, as JSON.
#[derive(Debug, Clone, Deserialize)]
pub struct Setup {
    /// Every file of the app goes under it.
    pub folder: PathBuf,
    /// The folders of the system's certificates, in the order they are tried.
    #[serde(default)]
    pub certs: Vec<PathBuf>,
    /// The phone's name, as the person knows it.
    pub name: String,
    /// The app's version.
    pub app: String,
    /// Android's.
    #[serde(default)]
    pub android: String,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the engine was started with something it cannot read: {0}")]
    Setup(#[from] serde_json::Error),
    #[error("the engine's threads could not be started: {0}")]
    Threads(#[from] std::io::Error),
}

/// What every part of a running engine is given.
pub struct Core {
    pub setup: Setup,
    pub folder: Folder,
    pub clock: Arc<dyn Clock>,
    pub calls: Arc<Calls>,
    pub keep: Keep,
    pub line: line::Line,
    pub list: list::List,
    pub arena: arena::Arena,
    runtime: tokio::runtime::Handle,
    inner: std::sync::Weak<Inner>,
    roots: OnceLock<Arc<ca_net::way::Roots>>,
    /// Lines that were not on their list. A page that sends one is not ours, or is of another version.
    pub dropped: AtomicU64,
}

impl Core {
    /// Work of its own, beside the lines that come. A panic in it is the engine's fault, and is said.
    pub fn run(&self, work: impl Future<Output = ()> + Send + 'static) {
        let inner = self.inner.clone();
        let task = self.runtime.spawn(work);
        self.runtime.spawn(async move {
            if task.await.is_err_and(|e| e.is_panic())
                && let Some(inner) = inner.upgrade()
            {
                inner.fault();
            }
        });
    }

    /// This phone's own certificates, read the first time they are asked for.
    pub fn roots(&self) -> Arc<ca_net::way::Roots> {
        self.roots.get_or_init(|| Arc::new(ca_net::way::Roots::read(&self.setup.certs))).clone()
    }

    /// A sentence for the person, about the message `of` of the page's.
    pub fn note(&self, of: &Value, text: &str) {
        let mut m = json!({"type": "app_note", "text": text, "of": of["type"]});
        for k in ["n", "row", "key"] {
            m[k] = of[k].clone();
        }
        self.calls.page(&m);
    }
}

/// One line that came in, in its order.
enum Came {
    Page(Vec<u8>),
    /// One of the page's that is longer than a line may be, unread.
    TooLong,
    Shell(Vec<u8>, Option<Zeroizing<Vec<u8>>>),
    #[cfg(feature = "for-test")]
    ForTest(bool),
}

struct Running {
    inbox: UnboundedSender<Came>,
    runtime: tokio::runtime::Runtime,
}

struct Inner {
    setup: Setup,
    clock: Arc<dyn Clock>,
    calls: Arc<Calls>,
    running: Mutex<Option<Running>>,
    /// When the last fault was, on a clock that only goes on.
    fault: Mutex<Option<Instant>>,
}

/// A second fault sooner than this after the one before leaves the engine down.
const SOON: Duration = Duration::from_secs(60);

/// The engine. One a process; it ends when it is stopped or dropped.
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Makes the threads and comes back at once: what is slow (the file opened, the certificates read) is done on them.
    pub fn start(setup: &[u8], shell: Arc<dyn Shell>) -> Result<Engine, StartError> {
        Engine::start_with(serde_json::from_slice(setup)?, shell, Arc::new(Wall))
    }

    /// As [`Engine::start`], with a clock of the caller's.
    pub fn start_with(setup: Setup, shell: Arc<dyn Shell>, clock: Arc<dyn Clock>) -> Result<Engine, StartError> {
        folder::note_panics();
        let inner = Arc::new_cyclic(|weak: &std::sync::Weak<Inner>| {
            let weak = weak.clone();
            let calls = Calls::start(shell, move || {
                if let Some(inner) = weak.upgrade() {
                    inner.fault();
                }
            });
            Inner { setup, clock, calls, running: Mutex::new(None), fault: Mutex::new(None) }
        });
        inner.calls.begun()?;
        inner.begin(false)?;
        Ok(Engine { inner })
    }

    /// One line of the page's. What the page may not say is dropped (`page`); one that is too long is not read, and
    /// the page is told so: it may hold a person's words.
    pub fn page(&self, line: &[u8]) {
        let short = line.len() <= wire::limits::LINE_TO_ENGINE;
        self.inner.put(if short { Came::Page(line.to_vec()) } else { Came::TooLong });
    }

    /// One line of the shell's own, and with some a password, a code or a key.
    pub fn shell(&self, line: &[u8], secret: Option<Zeroizing<Vec<u8>>>) {
        if line.len() > wire::limits::LINE_TO_ENGINE {
            return;
        }
        let again =
            wire::shape::line(wire::names::Way::ShellToEngine, line).is_ok_and(|(m, _)| m.name == "shell_again");
        if again {
            self.inner.again();
        } else {
            self.inner.put(Came::Shell(line.to_vec(), secret));
        }
    }

    /// The answer to a `sign` or a `wrap`: its bytes, or none and why. One nobody waits for any more is dropped.
    pub fn give(&self, ask: u64, bytes: Option<Zeroizing<Vec<u8>>>, why: &str) {
        self.inner.calls.given(ask, bytes, why);
    }

    /// The way out to the shell, for tests of a shell: the engine's parts have it in their [`Core`].
    pub fn calls(&self) -> Arc<Calls> {
        self.inner.calls.clone()
    }

    /// A part of the engine panics, as if by a fault: `android/try/BridgeTry.java` looks that it comes back as words.
    #[cfg(feature = "for-test")]
    pub fn panic_for_test(&self) {
        self.inner.put(Came::ForTest(true));
    }

    /// The two calls whose answers come later, tried out: `text` signed by "who", and closed and opened again. What came
    /// is said to the page (`app_note`): the signature in base64, a blank, and what was opened.
    #[cfg(feature = "for-test")]
    pub fn calls_for_test(&self) {
        self.inner.put(Came::ForTest(false));
    }

    /// Ends the parts and the threads. What was written before is on the disk; nothing else is waited for.
    pub fn stop(self) {}
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.inner.end();
        self.inner.calls.stop();
    }
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    fn put(&self, came: Came) {
        if let Some(r) = held(&self.running).as_ref() {
            let _ = r.inbox.send(came);
        }
    }

    /// The parts begin: a runtime, the kept copy, and who takes the lines that come. `again`: the shell asked for it
    /// (`shell_again`), and the page hears of it.
    fn begin(self: &Arc<Self>, again: bool) -> Result<(), StartError> {
        let n = AtomicUsize::new(0);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name_fn(move || format!("phone-{}", 1 + n.fetch_add(1, Ordering::Relaxed)))
            .enable_all()
            .build()?;
        let folder = Folder::new(self.setup.folder.clone());
        let weak = Arc::downgrade(self);
        let keep = Keep::start(folder.kept(), move || {
            if let Some(inner) = weak.upgrade() {
                inner.fault();
            }
        })?;
        let core = Arc::new(Core {
            setup: self.setup.clone(),
            folder,
            clock: self.clock.clone(),
            calls: self.calls.clone(),
            keep,
            line: Default::default(),
            list: Default::default(),
            arena: Default::default(),
            runtime: runtime.handle().clone(),
            inner: Arc::downgrade(self),
            roots: OnceLock::new(),
            dropped: AtomicU64::new(0),
        });
        let (inbox, came) = unbounded_channel();
        core.run(take(core.clone(), came, again));
        *held(&self.running) = Some(Running { inbox, runtime });
        Ok(())
    }

    fn end(&self) {
        if let Some(r) = held(&self.running).take() {
            r.runtime.shutdown_background();
        }
    }

    /// A part panicked: the parts end, it is noted and said, and they begin once more unless this is the second time
    /// within a minute. On a thread of its own, as a runtime cannot be ended from within.
    fn fault(self: &Arc<Self>) {
        let inner = self.clone();
        let _ = std::thread::Builder::new().name("phone-again".into()).spawn(move || {
            // Another thread is at it, or the engine was stopped meanwhile.
            let Some(r) = held(&inner.running).take() else { return };
            r.runtime.shutdown_background();
            let now = Instant::now();
            let soon = held(&inner.fault).replace(now).is_some_and(|last| now.duration_since(last) < SOON);
            Folder::new(inner.setup.folder.clone()).fault(&inner.setup.app, inner.clock.now());
            // Nothing is watched any more and no answer comes: both were the parts'.
            inner.calls.shell(&json!({"type": "show_notice"}));
            let down = soon || inner.begin(false).is_err();
            let text = if down { words::DOWN } else { words::FAULT };
            inner.calls.shell(&json!({"type": "show_fault", "text": text, "down": down}));
            inner.calls.page(&json!({"type": "app_note", "text": text}));
        });
    }

    fn again(self: &Arc<Self>) {
        if held(&self.running).is_none() && self.begin(true).is_err() {
            self.calls.shell(&json!({"type": "show_fault", "text": words::DOWN, "down": true}));
        }
    }
}

/// The lines that come, each after the one before was taken. A part answers a line quickly and does what takes long as
/// work of its own ([`Core::run`]).
async fn take(core: Arc<Core>, mut came: UnboundedReceiver<Came>, again: bool) {
    // The kept list first: which way a row goes is asked from the first line on, and by Arena's part as it begins.
    list::begin(&core).await;
    if again {
        // To a page that was told that the engine had stopped, this says that it is there.
        page::known(&core).await;
        page::state(&core);
    }
    let own = core.clone();
    core.run(async move { arena::begin(&own).await });
    while let Some(line) = came.recv().await {
        match line {
            Came::Page(line) => page::heard(&core, &line).await,
            Came::TooLong => core.note(&Value::Null, words::TOO_LONG),
            Came::Shell(line, secret) => page::shell(&core, &line, secret).await,
            #[cfg(feature = "for-test")]
            Came::ForTest(true) => panic!("asked for by a test"),
            #[cfg(feature = "for-test")]
            Came::ForTest(false) => {
                use base64::Engine as _;
                let text = "code-arena, سلام 😀".as_bytes().to_vec();
                let signed = core.calls.sign(Key::Who, 0, text.clone()).await.unwrap_or_default();
                let closed = core.calls.close(Zeroizing::new(text)).await.unwrap_or_default();
                let opened = core.calls.open(closed).await.map(|b| b.to_vec()).unwrap_or_default();
                let signed = base64::engine::general_purpose::STANDARD.encode(signed);
                core.note(&Value::Null, &format!("{signed} {}", String::from_utf8_lossy(&opened)));
            }
        }
    }
}
