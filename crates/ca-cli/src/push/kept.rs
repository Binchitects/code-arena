//! Pushes that did not get through because the network or the server was away, kept in `notices-unsent/` of the
//! settings folder and sent again: with backoff while the process lives, at the next start of a run that tells, and at
//! `schedule due`. One a day old is dropped. A file holds the notice's words and time, never the address or token.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::{FindToken, Push, What};

pub const FOLDER: &str = "notices-unsent";

/// Older than this, a notice is dropped.
const DAY: i64 = 24 * 3600;
/// The most kept: the oldest go first.
const MOST: usize = 20;

fn folder(config: &Path) -> PathBuf {
    config.join(FOLDER)
}

/// The notices kept, oldest first.
pub fn all(config: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(folder(config)) else { return vec![] };
    let mut files: Vec<PathBuf> =
        dir.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    files
}

pub fn keep(config: &Path, text: &str, what: What, now: i64) {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = folder(config);
    let _ = std::fs::create_dir_all(&dir);
    let name = format!("{now:012}-{}-{:04}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
    let part = dir.join(format!("{name}.part"));
    let line = json!({"at": now, "waits": what == What::Waits, "text": text}).to_string();
    if std::fs::write(&part, line).is_ok() {
        let _ = std::fs::rename(&part, dir.join(format!("{name}.json")));
    }
    let files = all(config);
    for old in files.iter().take(files.len().saturating_sub(MOST)) {
        let _ = std::fs::remove_file(old);
    }
}

/// Sends what is kept, until one does not get through; how many are still kept. One process does it at a time.
pub async fn flush(config: &Path, push: &Push, keyring: &FindToken, now: i64) -> usize {
    let lock = std::fs::File::create(config.join(format!("{FOLDER}.lock")));
    let Ok(lock) = lock else { return all(config).len() };
    if lock.try_lock().is_err() {
        return all(config).len();
    }
    for file in all(config) {
        let v: Value =
            std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (at, text) = (v["at"].as_i64().unwrap_or(0), v["text"].as_str().unwrap_or(""));
        if !text.is_empty() && now.saturating_sub(at) < DAY {
            let what = if v["waits"] == true { What::Waits } else { What::Done };
            if let Err((_, true)) = push.attempt(&format!("{text} (sent late)"), what, keyring).await {
                break;
            }
        }
        let _ = std::fs::remove_file(&file);
    }
    // Let go by name, not by the file's close alone: a program being started meanwhile holds it open a moment.
    let _ = lock.unlock();
    all(config).len()
}

/// [`flush`] from a thread that is no runtime's.
pub fn flush_now(config: &Path, push: &Push, keyring: &FindToken) -> usize {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return 0 };
    let left = rt.block_on(flush(config, push, keyring, super::limit::now()));
    rt.shutdown_background();
    left
}

/// Tries again after `wait`, then after twice as long each time (ten minutes at most), while something is kept and the
/// process lives. One such thread a process.
pub fn retry(config: PathBuf, push: Push, keyring: FindToken, mut wait: Duration) {
    static TRYING: AtomicBool = AtomicBool::new(false);
    if TRYING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(wait);
            if flush_now(&config, &push, &keyring) == 0 {
                break;
            }
            wait = (wait * 2).clamp(Duration::from_secs(30), Duration::from_secs(600));
        }
        TRYING.store(false, Ordering::SeqCst);
    });
}
