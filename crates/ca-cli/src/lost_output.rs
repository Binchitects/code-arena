//! A process that goes on where the one it spoke to is gone: a terminal that was closed, a connection that dropped. A
//! HUP then ends nothing ([`outlive`]), and what it says on its output, which nobody reads any more, goes on into a log
//! ([`Stream`]). Used by a run that is kept going (`keep_going`) and by the driver of a window whose link dropped
//! (`remote_hold`): each gives the log it adds to, opened its own way.

use std::fs::File;
use std::io::IsTerminal as _;
use std::sync::atomic::{AtomicBool, Ordering};

static OUTLIVES: AtomicBool = AtomicBool::new(false);

/// Whether a HUP stops nothing in this process.
pub fn outlived() -> bool {
    OUTLIVES.load(Ordering::SeqCst)
}

/// From now on a HUP stops nothing in this process: said once something else listens for it, and before the signals
/// that stop the program are listened for (`run::stop_signals` asks once). Whether it was so already.
pub fn outlive() -> bool {
    OUTLIVES.swap(true, Ordering::SeqCst)
}

enum Std {
    Out,
    Err,
}

/// Where this process says something, until it is moved to a log.
pub struct Stream {
    to: Std,
    /// Asked at the start: a terminal that is gone does not say that it was one.
    terminal: bool,
    moved: bool,
}

impl Stream {
    pub fn out() -> Stream {
        Stream { to: Std::Out, terminal: std::io::stdout().is_terminal(), moved: false }
    }

    pub fn err() -> Stream {
        Stream { to: Std::Err, terminal: std::io::stderr().is_terminal(), moved: false }
    }

    /// Nothing is to be looked for: it was moved, or it is a terminal that is there. `gone`: a HUP said it is not.
    pub fn settled(&self, gone: bool) -> bool {
        self.moved || self.terminal && !gone
    }

    /// Whether what is said there now meets nobody.
    pub fn lost(&self, gone: bool) -> bool {
        !self.settled(gone)
            && (self.terminal
                || match self.to {
                    Std::Out => nobody_reads(std::io::stdout()),
                    Std::Err => nobody_reads(std::io::stderr()),
                })
    }

    /// From now on it goes to the log that `open` gives. Once: a log that cannot be opened now would not be the next
    /// moment either.
    pub fn move_to(&mut self, open: impl FnOnce() -> anyhow::Result<File>) -> anyhow::Result<()> {
        if std::mem::replace(&mut self.moved, true) {
            return Ok(());
        }
        let log = open()?;
        match self.to {
            Std::Out => nix::unistd::dup2_stdout(log)?,
            Std::Err => nix::unistd::dup2_stderr(log)?,
        }
        Ok(())
    }
}

/// Whether what is written there meets nobody: a pipe whose reader is gone.
fn nobody_reads(fd: impl std::os::fd::AsFd) -> bool {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let mut one = [PollFd::new(fd.as_fd(), PollFlags::POLLOUT)];
    // Not POLLNVAL: macOS says it of a device, and what goes to /dev/null is wanted nowhere.
    let gone = PollFlags::POLLERR | PollFlags::POLLHUP;
    poll(&mut one, PollTimeout::ZERO).is_ok() && one[0].revents().is_some_and(|r| r.intersects(gone))
}

#[cfg(test)]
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
