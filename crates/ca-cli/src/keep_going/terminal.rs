//! A run that is kept going outlives the terminal it was started in: a HUP (a window closed, a connection dropped) ends
//! neither it nor its parent. What each said to that terminal goes on into the run's log (`kept-runs/ID.log`), as the
//! output of a run taken up by the system's timer does; output that went to a file stays there, and one into a pipe
//! goes to the log once nobody reads the pipe, with a HUP or without (a connection that gave the run no terminal drops
//! without one). The person's stop is Ctrl+C, Ctrl+\ or `code-arena schedule stop ID`.
//!
//! On Windows the console ends its programs with it: there the record stays, and the system's timer takes the run up.

use std::path::Path;
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(unix)]
static OUTLIVES: AtomicBool = AtomicBool::new(false);

/// When the terminal was last said to be gone.
static GONE: Mutex<Option<Instant>> = Mutex::new(None);

/// A TERM this close to a HUP comes from the same end of a session, and is not the person's.
const TOGETHER: Duration = Duration::from_secs(20);

/// Whether a HUP stops nothing in this process.
#[cfg(unix)]
pub fn outlived() -> bool {
    OUTLIVES.load(Ordering::SeqCst)
}

pub fn gone_lately() -> bool {
    GONE.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < TOGETHER)
}

/// From now on this process outlives its terminal, its output then added to `log`. On the runtime it is called on.
#[cfg(unix)]
pub fn outlive(log: &Path) {
    use std::io::IsTerminal as _;
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut heard) = signal(SignalKind::hangup()) else { return };
    if OUTLIVES.swap(true, Ordering::SeqCst) {
        return;
    }
    // Asked now: a terminal that is gone does not say that it was one.
    let mut out = Stream { to: Std::Out, terminal: std::io::stdout().is_terminal(), moved: false };
    let mut err = Stream { to: Std::Err, terminal: std::io::stderr().is_terminal(), moved: false };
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
            out.move_if_lost(&log, gone);
            err.move_if_lost(&log, gone);
        }
    });
}

#[cfg(not(unix))]
pub fn outlive(_log: &Path) {}

#[cfg(unix)]
enum Std {
    Out,
    Err,
}

/// Where this process says something, until it is moved to the log.
#[cfg(unix)]
struct Stream {
    to: Std,
    terminal: bool,
    moved: bool,
}

#[cfg(unix)]
impl Stream {
    /// Nothing is to be looked for: it was moved, or it is a terminal that is there.
    fn settled(&self, gone: bool) -> bool {
        self.moved || self.terminal && !gone
    }

    fn move_if_lost(&mut self, log: &Path, gone: bool) {
        if self.settled(gone) {
            return;
        }
        let lost = self.terminal
            || match self.to {
                Std::Out => nobody_reads(std::io::stdout()),
                Std::Err => nobody_reads(std::io::stderr()),
            };
        if !lost {
            return;
        }
        // Once: a log that cannot be opened now would not be the next moment either.
        self.moved = true;
        let moved = super::open_log(log).and_then(|f| {
            match self.to {
                Std::Out => nix::unistd::dup2_stdout(f)?,
                Std::Err => nix::unistd::dup2_stderr(f)?,
            }
            Ok(())
        });
        if let Err(e) = moved {
            crate::log::line(&format!("The run's output is lost with its terminal: {e:#}"));
        }
    }
}

/// Whether what is written there meets nobody: a pipe whose reader is gone.
#[cfg(unix)]
fn nobody_reads(fd: impl std::os::fd::AsFd) -> bool {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let mut one = [PollFd::new(fd.as_fd(), PollFlags::POLLOUT)];
    // Not POLLNVAL: macOS says it of a device, and what goes to /dev/null is wanted nowhere.
    let gone = PollFlags::POLLERR | PollFlags::POLLHUP;
    poll(&mut one, PollTimeout::ZERO).is_ok() && one[0].revents().is_some_and(|r| r.intersects(gone))
}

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_pipe_is_lost_once_its_reader_is_gone_and_a_file_never() {
        let (reader, writer) = std::io::pipe().expect("pipe");
        assert!(!nobody_reads(&writer));
        drop(reader);
        assert!(nobody_reads(&writer));
        assert!(!nobody_reads(tempfile::tempfile().expect("file")));
        assert!(!nobody_reads(std::fs::File::create("/dev/null").expect("null")));
    }
}
