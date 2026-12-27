//! The processes the one that stays starts: each is this program again, spoken to in lines of JSON over its standard
//! input and output, and each ends by itself when that input ends, so none outlives the process that stays, however
//! that one ends.

use std::io::{BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The longest line taken from one: a character's pictures go to the card, and nothing as large comes back.
const MOST: u64 = 16 * 1024 * 1024;

/// What a child is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The character's window.
    Card,
    /// The window that shows one question whole.
    Question,
    /// The driver of the PET's own session.
    Driver,
}

/// What came of a child: `n` is its number.
#[derive(Debug)]
pub enum Said {
    Line(What, u64, Value),
    /// It ended, with this code (none: a signal ended it).
    Ended(What, u64, Option<i32>),
}

/// One that runs. Dropped, its input ends, and so does it.
#[derive(Debug)]
pub struct Running {
    pub n: u64,
    lines: mpsc::Sender<String>,
    stop: mpsc::Sender<Duration>,
}

impl Running {
    pub fn say(&self, m: &Value) {
        let _ = self.lines.send(m.to_string());
    }

    /// Where its lines go in, for a thread that has one for it later.
    pub fn lines(&self) -> mpsc::Sender<String> {
        self.lines.clone()
    }

    /// It is to end within `grace`, then it is ended.
    pub fn end(self, grace: Duration) {
        let _ = self.stop.send(grace);
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // After an [`Running::end`] nobody reads this one.
        let _ = self.stop.send(GRACE);
    }
}

/// How long one whose input ended has to end by itself.
const GRACE: Duration = Duration::from_secs(20);

/// Starts `program` as `what`, with the number `n`; what it says goes to `said`, in order, its end last.
pub fn start(
    what: What,
    n: u64,
    mut program: Command,
    said: impl Fn(Said) + Send + Clone + 'static,
) -> std::io::Result<Running> {
    program.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    quiet(&mut program);
    let mut child = program.spawn()?;
    let (mut input, output) = (child.stdin.take(), child.stdout.take());
    let (lines, to_write) = mpsc::channel::<String>();
    // A thread of its own: a child that reads nothing holds up nobody.
    std::thread::spawn(move || {
        for line in to_write {
            let Some(to) = input.as_mut() else { break };
            if to.write_all(format!("{line}\n").as_bytes()).is_err() {
                break;
            }
        }
    });
    let (stop, asked) = mpsc::channel::<Duration>();
    let (hears, over) = (said.clone(), stop.clone());
    let (read, all_read) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _read = read;
        let Some(output) = output else { return };
        let mut output = BufReader::new(output);
        while let Ok(line) = super::guard::line(&mut output, MOST) {
            if line.is_empty() {
                break;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(v) if v.is_object() => hears(Said::Line(what, n, v)),
                _ => crate::log::line(&format!("{what:?}: a line that is no message: passed over")),
            }
        }
        // It says no more: it has ended, or is about to.
        let _ = over.send(Duration::from_secs(2));
    });
    std::thread::spawn(move || {
        let ends = asked.recv().unwrap_or(GRACE);
        let code = wait(&mut child, ends);
        // What it said last comes before its end; a program of its own that holds its output open is not waited for.
        let _ = all_read.recv_timeout(Duration::from_secs(2));
        said(Said::Ended(what, n, code));
    });
    Ok(Running { n, lines, stop })
}

/// Waits for its end, and ends it when that does not come.
fn wait(child: &mut Child, grace: Duration) -> Option<i32> {
    let until = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                return child.wait().ok().and_then(|s| s.code());
            }
        }
    }
}

/// For a program that lives on after this one: no console window of its own, and nothing of this one's input and output,
/// which it would hold open on Windows for as long as it lives.
pub fn stays(program: &mut Command) {
    quiet(program);
    ca_pty::keep_stdio();
}

/// No console window of its own on Windows.
pub fn quiet(program: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(program, CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = program;
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::json;

    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    fn started(script: &str) -> (Running, mpsc::Receiver<Said>) {
        let (tx, rx) = mpsc::channel();
        (start(What::Card, 7, sh(script), move |s| drop(tx.send(s))).expect("starts"), rx)
    }

    #[test]
    fn what_it_says_is_heard_in_order_and_its_end_last_with_its_code() {
        let (_running, said) = started("echo '{\"n\":1}'; echo no message; echo '{\"n\":2}'; exit 5");
        let heard: Vec<Said> = said.iter().collect();
        assert!(
            matches!(&heard[..], [Said::Line(What::Card, 7, a), Said::Line(_, 7, b), Said::Ended(_, 7, Some(5))]
            if a["n"] == 1 && b["n"] == 2),
            "{heard:?}"
        );
    }

    #[test]
    fn it_hears_what_it_is_told_and_ends_with_its_input_or_is_ended() {
        let (running, said) = started("while read -r l; do echo \"$l\"; done; exit 3");
        running.say(&json!({"a": 1}));
        assert!(matches!(said.recv(), Ok(Said::Line(_, _, v)) if v == json!({"a": 1})));
        drop(running);
        assert!(matches!(said.recv(), Ok(Said::Ended(_, _, Some(3)))));
        // One that does not end when its input does is ended.
        let (running, said) = started("exec sleep 1000");
        running.end(Duration::ZERO);
        assert!(matches!(said.recv(), Ok(Said::Ended(_, _, None))));
    }
}
