//! Who is told that a tool's call ended, in every agent of the process: its name, whether it failed and its time. Not
//! what it was called with, nor what it gave. Nobody, until [`watch`] (the export of `telemetry.otlp`).

use std::sync::OnceLock;
use std::time::Duration;

type Watch = Box<dyn Fn(&str, bool, Duration) + Send + Sync>;

static WATCH: OnceLock<Watch> = OnceLock::new();

/// `f` is told from now on; it must be quick, since the turn waits for it. The first one stays.
pub fn watch(f: impl Fn(&str, bool, Duration) + Send + Sync + 'static) {
    let _ = WATCH.set(Box::new(f));
}

pub(crate) fn ended(name: &str, failed: bool, took: Duration) {
    if let Some(w) = WATCH.get() {
        w(name, failed, took);
    }
}
