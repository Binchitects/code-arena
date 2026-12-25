//! The one folder everything the app keeps goes under, the clock, and what is kept of a fault. Nothing of this crate
//! asks the system for a folder: `clippy.toml` forbids the calls by name.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, PoisonError};

/// What time it is. The engine's own waits go by tokio's timers; what a person reads, and "once a day", by this.
pub trait Clock: Send + Sync + 'static {
    /// Milliseconds since 1970.
    fn now(&self) -> i64;
}

/// The system's own clock.
pub struct Wall;

impl Clock for Wall {
    fn now(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }
}

/// The folder `start` gave.
#[derive(Debug, Clone)]
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(folder: PathBuf) -> Folder {
        Folder(folder)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The kept copy (`keep`).
    pub fn kept(&self) -> PathBuf {
        self.0.join("kept.db")
    }

    /// The paired computers: their keys' hashes, names, addresses. No secret (`line`, `pair`).
    pub fn paired(&self) -> PathBuf {
        self.0.join("paired.json")
    }

    /// The Arena key, closed by the keystore's own key, and what Arena it is for (`arena::signin`).
    pub fn arena(&self) -> PathBuf {
        self.0.join("arena.wrapped")
    }

    /// The one CA Arena's certificate is trusted by beside the system's.
    pub fn arena_ca(&self) -> PathBuf {
        self.0.join("arena-ca.pem")
    }

    pub fn last_fault(&self) -> PathBuf {
        self.0.join("last-fault.txt")
    }

    /// The last panic of the engine's threads written down: file, line, thread, version, time. Never its message, which
    /// could hold somebody's words.
    pub(crate) fn fault(&self, app: &str, now: i64) {
        let at =
            LAST.lock().unwrap_or_else(PoisonError::into_inner).take().unwrap_or_else(|| "nobody knows where".into());
        let time = chrono::DateTime::from_timestamp_millis(now).map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string());
        let text = format!("{at}, {app}, {}\n", time.unwrap_or_default());
        let _ = ca_core::durable::write_private(&self.last_fault(), text.as_bytes());
    }
}

/// Where a thread of the engine's panicked last.
static LAST: Mutex<Option<String>> = Mutex::new(None);

/// From now on a panic of a thread whose name begins with `phone-` is noted by its place alone. Those of others are said
/// as before.
pub(crate) fn note_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("");
            if !name.starts_with("phone-") {
                return before(info);
            }
            let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
            *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(format!("{at}, {name}"));
            // While it is built and tested the message is wanted; what is given out says none.
            if cfg!(debug_assertions) {
                before(info);
            }
        }));
    });
}
