//! A run that is kept going outlives the terminal it was started in: a HUP (a window closed, a connection dropped) ends
//! neither it nor its parent. What each said to that terminal goes on into the run's log (`kept-runs/ID.log`), as the
//! output of a run taken up by the system's timer does; output that went to a file stays there, and one into a pipe
//! goes to the log once nobody reads the pipe, with a HUP or without (a connection that gave the run no terminal drops
//! without one). The person's stop is Ctrl+C, Ctrl+\ or `code-arena schedule stop ID`.
//!
//! On Windows the console ends its programs with it: there the record stays, and the system's timer takes the run up.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(unix)]
pub use crate::lost_output::outlived;

/// When the terminal was last said to be gone.
static GONE: Mutex<Option<Instant>> = Mutex::new(None);

/// A TERM this close to a HUP comes from the same end of a session, and is not the person's.
const TOGETHER: Duration = Duration::from_secs(20);

pub fn gone_lately() -> bool {
    GONE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < TOGETHER)
}

/// From now on this process outlives its terminal, its output then added to `log`. On the runtime it is called on.
#[cfg(unix)]
pub fn outlive(log: &Path) {
    use crate::lost_output::Stream;
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut heard) = signal(SignalKind::hangup()) else { return };
    if crate::lost_output::outlive() {
        return;
    }
    let mut out = Stream::out();
    let mut err = Stream::err();
    let log = log.to_path_buf();
    tokio::spawn(async move {
        let mut gone = false;
        loop {
            // The reader of a pipe may end a moment after the terminal both were in, or much later.
            let look = Duration::from_millis(if gone { 200 } else { 1000 });
            let looks = !(out.settled(gone) && err.settled(gone));
            tokio::select! {
                more = heard.recv() => {
                    if more.is_none() {
                        return;
                    }
                    *GONE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                    if !std::mem::replace(&mut gone, true) {
                        crate::log::line("The terminal is gone. The run goes on.");
                    }
                }
                () = tokio::time::sleep(look), if looks => {}
            }
            for s in [&mut out, &mut err] {
                if s.lost(gone)
                    && let Err(e) = s.move_to(|| super::open_log(&log))
                {
                    crate::log::line(&format!("The run's output is lost with its terminal: {e:#}"));
                }
            }
        }
    });
}

#[cfg(not(unix))]
pub fn outlive(_log: &Path) {}

/// What the person is told as a run starts in a terminal.
pub fn words(id: &str, log: &Path) -> String {
    if cfg!(unix) {
        format!(
            "Closing this terminal does not stop the run. Stop it: code-arena schedule stop {id}. Its output then: {}",
            log.display()
        )
    } else {
        format!(
            "Closing this window ends the run's program; it goes on when the system's timer takes it up. Stop it for good: code-arena schedule stop {id}"
        )
    }
}
