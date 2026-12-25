//! What the engine calls in the shell, all of it on the thread `phone-calls`: lines for the page, put together while an
//! answer streams; lines for the shell; and what is asked of the keystore, whose answer comes later by its number.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::wire::names::Way;
use crate::wire::shape;
use crate::{Shell, held};

/// The page is told at most this often.
const TOGETHER: Duration = Duration::from_millis(30);
/// How long the keystore is waited for where no person is asked, and where one is.
const KEYSTORE: Duration = Duration::from_secs(10);
const PERSON: Duration = Duration::from_secs(120);

/// The two keys of the phone's keystore that sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Says who the phone is; works by itself.
    Who,
    /// Allows one call; works once after each fingerprint or screen lock, for the shell's open sheet.
    Yes,
}

impl Key {
    pub fn name(self) -> &'static str {
        match self {
            Key::Who => "who",
            Key::Yes => "yes",
        }
    }
}

/// Why the keystore gave nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum No {
    /// The person did not want to, or nobody pressed Allow on that sheet.
    #[error("the person said no")]
    Person,
    /// The key is not there any more: the screen lock was taken off, or the app's data.
    #[error("the key is gone")]
    Gone,
    #[error("the keystore had a fault")]
    Fault,
    #[error("no answer in time")]
    Late,
}

impl No {
    fn of(why: &str) -> No {
        match why {
            "person" => No::Person,
            "gone" => No::Gone,
            _ => No::Fault,
        }
    }
}

type Given = Result<Zeroizing<Vec<u8>>, No>;

enum Job {
    /// Lines for the page wait in [`Calls::lines`].
    Page,
    Shell(String),
    Sign {
        ask: u64,
        key: Key,
        sheet: u64,
        text: Vec<u8>,
    },
    Wrap {
        ask: u64,
        open: bool,
        bytes: Zeroizing<Vec<u8>>,
    },
    Stop,
}

/// The way out to the shell.
pub struct Calls {
    jobs: Mutex<Sender<Job>>,
    lines: Mutex<String>,
    asks: Mutex<HashMap<u64, oneshot::Sender<Given>>>,
    next: AtomicU64,
    /// Why the thread could not be made.
    failed: Mutex<Option<std::io::Error>>,
}

impl Calls {
    /// The thread, and what is called when a callback panicked.
    pub(crate) fn start(shell: Arc<dyn Shell>, fault: impl Fn() + Send + 'static) -> Arc<Calls> {
        let (jobs, todo) = channel();
        let calls = Arc::new(Calls {
            jobs: Mutex::new(jobs),
            lines: Mutex::default(),
            asks: Mutex::default(),
            next: AtomicU64::new(1),
            failed: Mutex::default(),
        });
        let own = calls.clone();
        let made =
            std::thread::Builder::new().name("phone-calls".into()).spawn(move || own.work(&todo, &*shell, fault));
        *held(&calls.failed) = made.err();
        calls
    }

    pub(crate) fn begun(&self) -> std::io::Result<()> {
        held(&self.failed).take().map_or(Ok(()), Err)
    }

    fn put(&self, job: Job) {
        let _ = held(&self.jobs).send(job);
    }

    /// Tells the page. What is not on the page's list, or has not what it must have, is a fault of this program: it is not
    /// told.
    pub fn page(&self, m: &Value) {
        let Some(told) = shape::tell(Way::EngineToPage, m) else {
            debug_assert!(false, "not a line for the page: {}", m["type"]);
            return;
        };
        let mut lines = held(&self.lines);
        let first = lines.is_empty();
        lines.push_str(&told.to_string());
        lines.push('\n');
        drop(lines);
        if first {
            self.put(Job::Page);
        }
    }

    /// Tells the shell.
    pub fn shell(&self, m: &Value) {
        match shape::tell(Way::EngineToShell, m) {
            Some(told) => self.put(Job::Shell(told.to_string())),
            None => debug_assert!(false, "not a line for the shell: {}", m["type"]),
        }
    }

    /// `text` signed by one of the phone's keys: the signature, in DER. With [`Key::Yes`] the person is asked for the
    /// fingerprint, and `sheet` is the open sheet they pressed Allow on.
    pub async fn sign(&self, key: Key, sheet: u64, text: Vec<u8>) -> Result<Vec<u8>, No> {
        let wait = if key == Key::Yes { PERSON } else { KEYSTORE };
        self.asked(wait, |ask| Job::Sign { ask, key, sheet, text }).await.map(|b| b.to_vec())
    }

    /// `bytes` closed by the keystore's own key.
    pub async fn close(&self, bytes: Zeroizing<Vec<u8>>) -> Result<Vec<u8>, No> {
        self.asked(KEYSTORE, |ask| Job::Wrap { ask, open: false, bytes }).await.map(|b| b.to_vec())
    }

    /// What [`Calls::close`] gave, opened.
    pub async fn open(&self, bytes: Vec<u8>) -> Result<Zeroizing<Vec<u8>>, No> {
        self.asked(KEYSTORE, |ask| Job::Wrap { ask, open: true, bytes: Zeroizing::new(bytes) }).await
    }

    async fn asked(&self, wait: Duration, job: impl FnOnce(u64) -> Job) -> Given {
        let (tx, rx) = oneshot::channel();
        let ask = self.next.fetch_add(1, Ordering::Relaxed);
        held(&self.asks).insert(ask, tx);
        self.put(job(ask));
        let given = tokio::time::timeout(wait, rx).await;
        held(&self.asks).remove(&ask);
        match given {
            Ok(Ok(given)) => given,
            // The engine is ending.
            Ok(Err(_)) => Err(No::Fault),
            Err(_) => Err(No::Late),
        }
    }

    pub(crate) fn given(&self, ask: u64, bytes: Option<Zeroizing<Vec<u8>>>, why: &str) {
        if let Some(waits) = held(&self.asks).remove(&ask) {
            let _ = waits.send(bytes.ok_or_else(|| No::of(why)));
        }
    }

    pub(crate) fn stop(&self) {
        held(&self.asks).clear();
        self.put(Job::Stop);
    }

    fn work(&self, todo: &Receiver<Job>, shell: &dyn Shell, fault: impl Fn()) {
        let mut last: Option<Instant> = None;
        let mut due: Option<Instant> = None;
        loop {
            let job = match due {
                Some(at) => match todo.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(job) => job,
                    Err(RecvTimeoutError::Timeout) => {
                        due = None;
                        last = Some(Instant::now());
                        let lines = std::mem::take(&mut *held(&self.lines));
                        caught(&fault, || shell.to_page(&lines));
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match todo.recv() {
                    Ok(job) => job,
                    Err(_) => return,
                },
            };
            match job {
                Job::Page => due = Some(last.map_or_else(Instant::now, |t| t + TOGETHER)),
                Job::Shell(line) => {
                    caught(&fault, || shell.to_shell(&line));
                }
                Job::Sign { ask, key, sheet, text } => {
                    if !caught(&fault, || shell.sign(ask, key, sheet, &text)) {
                        self.given(ask, None, "fault");
                    }
                }
                Job::Wrap { ask, open, bytes } => {
                    if !caught(&fault, || shell.wrap(ask, open, &bytes)) {
                        self.given(ask, None, "fault");
                    }
                }
                Job::Stop => return,
            }
        }
    }
}

/// Runs a callback; whether it came back.
fn caught(fault: &impl Fn(), call: impl FnOnce()) -> bool {
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)).is_ok();
    if !ok {
        fault();
    }
    ok
}
