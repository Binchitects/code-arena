//! Conditions of a schedule: checked when the timer finds it due, before any model is asked, so a run that is not
//! wanted costs nothing. A condition that does not hold skips that run (the schedule goes on at its next time), and
//! says why. Three kinds: a guard command that must exit 0, a folder that must have changes, and a window of hours.
//! A schedule run by hand (`schedule run NAME`, the IDE's Run now) is not checked: the person asked for it.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a guard command may take before it counts as failed.
pub const GUARD_LIMIT: Duration = Duration::from_secs(60);

/// A window of hours in local time, `09:00-17:30`. One that ends before it starts spans midnight (`22:00-06:00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hours {
    from: u32,
    to: u32,
}

impl Hours {
    /// Reads `HH:MM-HH:MM`; why not when it is not that, or when it starts and ends together (it would hold never or
    /// always).
    pub fn parse(text: &str) -> Result<Hours, String> {
        let say = || format!("the hours are like 09:00-17:30, not {text:?}");
        let (a, b) = text.split_once('-').ok_or_else(say)?;
        let (from, to) = (minutes(a).ok_or_else(say)?, minutes(b).ok_or_else(say)?);
        if from == to {
            return Err(format!("the hours {text:?} start and end at the same time"));
        }
        Ok(Hours { from, to })
    }

    /// Whether the minute of the day (0..1440) is inside it: from its start up to, not including, its end.
    pub fn holds(&self, minute: u32) -> bool {
        if self.from < self.to {
            (self.from..self.to).contains(&minute)
        } else {
            minute >= self.from || minute < self.to
        }
    }

    /// Whether the local time of `at` (seconds since 1970) is inside it.
    pub fn holds_at(&self, at: i64) -> bool {
        use chrono::Timelike as _;
        let Some(t) = chrono::DateTime::from_timestamp(at, 0) else { return false };
        let t = t.with_timezone(&chrono::Local);
        self.holds(t.hour() * 60 + t.minute())
    }
}

fn minutes(t: &str) -> Option<u32> {
    let (h, m) = t.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60 && t.trim().len() <= 5).then_some(h * 60 + m)
}

/// Whether the folder has changes: `git status --porcelain` says something. Not a git folder, or git missing, cannot
/// be told: an error saying so (a condition that cannot be checked does not hold).
pub fn has_changes(folder: &Path) -> Result<bool, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["status", "--porcelain"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("git could not be run to look for changes ({e})"))?;
    if !out.status.success() {
        return Err("the folder is not a git folder, so its changes cannot be told".into());
    }
    Ok(!String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// Runs the guard in the folder through the system's shell: whether it exited 0. It is ended when it takes longer
/// than `limit` (and counts as failed). Its output is dropped.
pub fn guard(command: &str, folder: &Path, limit: Duration) -> Result<(), String> {
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| format!("the guard command did not start ({e})"))?;
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => {
                return Err(match st.code() {
                    Some(c) => format!("the guard command exited with code {c}"),
                    None => "the guard command was ended by a signal".into(),
                });
            }
            Ok(None) if Instant::now() >= end => {
                #[cfg(unix)]
                if let Ok(pid) = i32::try_from(child.id()) {
                    let _ =
                        nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("the guard command took longer than {} seconds", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("the guard command could not be waited for ({e})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_are_read_and_wrap_past_midnight() {
        let day = Hours::parse("09:00-17:30").expect("day");
        assert!(day.holds(9 * 60) && day.holds(17 * 60 + 29) && !day.holds(17 * 60 + 30) && !day.holds(8 * 60 + 59));
        let night = Hours::parse("22:00-06:00").expect("night");
        assert!(night.holds(23 * 60) && night.holds(0) && night.holds(5 * 60 + 59));
        assert!(!night.holds(6 * 60) && !night.holds(12 * 60) && !night.holds(21 * 60 + 59));
        for bad in ["", "9", "09:00", "09:00-", "25:00-26:00", "09:00-09:00", "09:60-10:00", "a-b", "09:00-10:00-11:00"]
        {
            assert!(Hours::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_guard_holds_on_exit_zero_only_and_is_ended_when_it_takes_too_long() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(guard("exit 0", dir.path(), GUARD_LIMIT).is_ok());
        assert!(guard("exit 3", dir.path(), GUARD_LIMIT).expect_err("fails").contains("code 3"));
        std::fs::write(dir.path().join("here"), "").expect("file");
        assert!(guard("test -f here", dir.path(), GUARD_LIMIT).is_ok(), "it runs in the folder");
        let began = Instant::now();
        let why = guard("sleep 30", dir.path(), Duration::from_millis(200)).expect_err("too long");
        assert!(why.contains("longer"), "{why}");
        assert!(began.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn changes_are_told_from_git_and_a_folder_without_git_is_not_guessed_at() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(has_changes(dir.path()).is_err(), "not a git folder");
        let git = |args: &[&str]| {
            Command::new("git").arg("-C").arg(dir.path()).args(args).output().expect("git").status.success()
        };
        if !git(&["init", "-q"]) {
            return;
        }
        assert_eq!(has_changes(dir.path()), Ok(false));
        std::fs::write(dir.path().join("a"), "x").expect("file");
        assert_eq!(has_changes(dir.path()), Ok(true));
    }
}
