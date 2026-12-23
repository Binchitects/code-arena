//! A program run to its end, for a while at most: what the forge's program and git's push are run with.
//!
//! What it writes is read beside it, to its end but kept only up to [`MOST`], so that a program that says much does
//! not stand still. One that takes too long, or that the person stops, is ended with what it started. A helper it
//! leaves running (one that keeps a password for a while) may hold its output open: that is not waited for.

use std::io::{Read, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most kept of what a program writes, on each of its two outputs.
const MOST: usize = 1 << 20;

/// What is kept of a program's output that is longer than what is read of it.
#[derive(Debug, Clone, Copy)]
pub enum Keep {
    /// So many bytes from its start.
    First(usize),
    /// So many from its end: a log says at its end what went wrong.
    Last(usize),
}

/// How long the rest of a finished program's output is waited for.
const REST: Duration = Duration::from_secs(2);

/// The person's word to stop, seen by whatever runs under it.
#[derive(Clone, Default, Debug)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn asked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Comes back once it is asked for.
    pub async fn wait(&self) {
        while !self.asked() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// A program that ended by itself.
#[derive(Debug)]
pub struct Ran {
    pub ok: bool,
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Why there is no [`Ran`].
#[derive(Debug, PartialEq, Eq)]
pub enum Halt {
    Late(Duration),
    Stopped,
    /// It did not start, or could not be waited for.
    Failed(String),
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Halt::Late(limit) => write!(f, "it took longer than {} seconds", limit.as_secs()),
            Halt::Stopped => write!(f, "it was stopped"),
            Halt::Failed(why) => write!(f, "{why}"),
        }
    }
}

/// Makes the program lead a group of its own, so that ending it reaches what it started, and so that nothing of it
/// reads the keys of the terminal the chat is in.
pub fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        std::os::windows::process::CommandExt::creation_flags(cmd, CREATE_NEW_PROCESS_GROUP);
    }
}

/// Ends the program, and what it started when it leads a group.
fn end(child: &mut Child, group: bool) {
    if group {
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(child.id()) {
            let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
        }
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// One of a program's outputs, read on a thread of its own.
struct Reading {
    text: Arc<Mutex<Vec<u8>>>,
    thread: std::thread::JoinHandle<()>,
}

impl Reading {
    fn of(pipe: Option<impl Read + Send + 'static>, keep: Keep) -> Reading {
        let text: Arc<Mutex<Vec<u8>>> = Arc::default();
        let kept = text.clone();
        let thread = std::thread::spawn(move || {
            let Some(mut pipe) = pipe else { return };
            let mut part = [0u8; 8192];
            while let Ok(n) = pipe.read(&mut part) {
                if n == 0 {
                    break;
                }
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                match keep {
                    Keep::First(most) => {
                        let room = most.saturating_sub(kept.len()).min(n);
                        kept.extend_from_slice(&part[..room]);
                    }
                    Keep::Last(most) => {
                        kept.extend_from_slice(&part[..n]);
                        // Let go in large pieces, so that a long log is not moved at every read.
                        if kept.len() > most * 2 {
                            let past = kept.len() - most;
                            kept.drain(..past);
                        }
                    }
                }
            }
            if let Keep::Last(most) = keep {
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                let past = kept.len().saturating_sub(most);
                kept.drain(..past);
            }
        });
        Reading { text, thread }
    }

    fn done(self, until: Instant) -> String {
        while !self.thread.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = self.text.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&text).into_owned()
    }
}

/// Runs a command with `input` on its standard input (nothing: it reads the end at once), for `limit` at most.
/// `group`: it was given a group of its own ([`own_group`]).
pub fn limited(cmd: Command, input: Option<Vec<u8>>, limit: Duration, stop: &Stop, group: bool) -> Result<Ran, Halt> {
    limited_kept(cmd, input, limit, stop, group, Keep::First(MOST))
}

/// The same, with what is kept of each of its two outputs.
pub fn limited_kept(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    limit: Duration,
    stop: &Stop,
    group: bool,
    keep: Keep,
) -> Result<Ran, Halt> {
    if stop.asked() {
        return Err(Halt::Stopped);
    }
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Halt::Failed(format!("it did not start ({e})")))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // On a thread: a program that never reads it must not keep the limit from being looked at.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let (out, err) = (Reading::of(child.stdout.take(), keep), Reading::of(child.stderr.take(), keep));
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let rest = Instant::now() + REST;
                return Ok(Ran { ok: st.success(), code: st.code(), out: out.done(rest), err: err.done(rest) });
            }
            Ok(None) if stop.asked() => {
                end(&mut child, group);
                return Err(Halt::Stopped);
            }
            Ok(None) if Instant::now() >= until => {
                end(&mut child, group);
                return Err(Halt::Late(limit));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(Halt::Failed(format!("it could not be waited for ({e})"))),
        }
    }
}

/// A program on `path` (the folders of a PATH value). A folder that is not named whole is passed over: it would be
/// looked for from wherever the program runs, which may be the project.
pub fn find(name: &str, path: &std::ffi::OsStr) -> Option<std::path::PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd"), name.to_string()]
    } else {
        vec![name.to_string()]
    };
    std::env::split_paths(path).filter(|dir| dir.is_absolute()).find_map(|dir| {
        names.iter().map(|n| dir.join(n)).find(|p| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            }
            #[cfg(not(unix))]
            {
                p.is_file()
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program every system has here: git, waiting for its input's end.
    fn waits() -> Command {
        let mut c = Command::new("git");
        c.args(["hash-object", "--stdin"]).current_dir(std::env::temp_dir());
        c
    }

    #[test]
    fn a_program_gets_its_input_and_says_how_it_ended() {
        let r = limited(waits(), Some(b"x".to_vec()), Duration::from_secs(60), &Stop::default(), false).expect("ran");
        assert!(r.ok && r.out.trim().len() >= 40, "{r:?}");
        let mut bad = Command::new("git");
        bad.arg("no-such-command-of-git");
        let r = limited(bad, None, Duration::from_secs(60), &Stop::default(), false).expect("ran");
        assert!(!r.ok && !r.err.is_empty(), "{r:?}");
        let none = limited(Command::new("no-such-program-ca"), None, Duration::from_secs(1), &Stop::default(), false);
        assert!(matches!(none, Err(Halt::Failed(_))));
    }

    #[test]
    fn of_a_long_output_the_start_or_the_end_is_kept() {
        let text: Vec<u8> = (0..40_000u32).flat_map(|n| format!("{n:05}\n").into_bytes()).collect();
        for (keep, is) in [(Keep::First(12), "00000\n00001\n"), (Keep::Last(12), "39998\n39999\n")] {
            let r = Reading::of(Some(std::io::Cursor::new(text.clone())), keep);
            assert_eq!(r.done(Instant::now() + Duration::from_secs(60)), is, "{keep:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_hangs_is_ended_at_its_limit_or_when_the_person_stops_it() {
        let sleeps = || {
            let mut c = Command::new("sh");
            c.args(["-c", "sleep 600 & wait"]);
            own_group(&mut c);
            c
        };
        let short = Duration::from_millis(50);
        let r = limited(sleeps(), None, short, &Stop::default(), true);
        assert_eq!(r.expect_err("late"), Halt::Late(short));
        let stop = Stop::default();
        let asks = stop.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            asks.ask();
        });
        assert_eq!(limited(sleeps(), None, Duration::from_secs(600), &stop, true).expect_err("stop"), Halt::Stopped);
        t.join().expect("joined");
        assert_eq!(limited(sleeps(), None, short, &stop, true).expect_err("stop"), Halt::Stopped, "not even begun");
    }
}
