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

// ---------------------------------------------------------------------------------------------------------------
// Calendar: weekday and time-of-day windows, and holidays, all written in the schedule file (no calendar is fetched).
// ---------------------------------------------------------------------------------------------------------------

const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// A calendar window: days of the week and, optionally, hours of the day: `mon-fri 09:00-17:30`, `sat,sun`,
/// `22:00-06:00` (every day), `fri 22:00-06:00`. A window that spans midnight belongs to the day it starts: Friday's
/// `22:00-06:00` holds until Saturday 06:00.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// Bit 0 is Monday, bit 6 Sunday.
    days: u8,
    hours: Option<Hours>,
}

fn day_named(word: &str) -> Option<u32> {
    let w = word.trim().to_ascii_lowercase();
    (w.len() >= 3).then(|| DAYS.iter().position(|d| d.starts_with(&w)).map(|i| i as u32)).flatten()
}

impl Window {
    /// Reads a window; why not when it is not one.
    pub fn parse(text: &str) -> Result<Window, String> {
        let say = || {
            format!(
                "a window is days and hours like \"mon-fri 09:00-17:30\", \"sat,sun\" or \"22:00-06:00\", not {text:?}"
            )
        };
        let (mut days, mut hours) = (None::<u8>, None::<Hours>);
        for token in text.split_whitespace() {
            if token.contains(':') {
                if hours.replace(Hours::parse(token)?).is_some() {
                    return Err(say());
                }
            } else if days.replace(Self::days_of(token).ok_or_else(say)?).is_some() {
                return Err(say());
            }
        }
        match (days, hours) {
            (None, None) => Err(say()),
            (d, h) => Ok(Window { days: d.unwrap_or(0b111_1111), hours: h }),
        }
    }

    fn days_of(token: &str) -> Option<u8> {
        let mut set = 0u8;
        for part in token.split(',') {
            match part.trim().to_ascii_lowercase().as_str() {
                "daily" | "everyday" => set |= 0b111_1111,
                "weekdays" => set |= 0b001_1111,
                "weekends" | "weekend" => set |= 0b110_0000,
                p => match p.split_once('-') {
                    Some((a, b)) => {
                        let (a, b) = (day_named(a)?, day_named(b)?);
                        let mut d = a;
                        loop {
                            set |= 1 << d;
                            if d == b {
                                break;
                            }
                            d = (d + 1) % 7;
                        }
                    }
                    None => set |= 1 << day_named(p)?,
                },
            }
        }
        (set != 0).then_some(set)
    }

    /// Whether the minute of the day (0..1440) of that weekday is inside it.
    pub fn holds(&self, day: chrono::Weekday, minute: u32) -> bool {
        let on = |d: u32| self.days & (1 << (d % 7)) != 0;
        let d = day.num_days_from_monday();
        match self.hours {
            None => on(d),
            Some(h) if h.from < h.to => on(d) && h.holds(minute),
            // Spans midnight: the evening belongs to its own day, the morning to the day before.
            Some(h) => (on(d) && minute >= h.from) || (on(d + 6) && minute < h.to),
        }
    }
}

/// A day off: one date, a date every year, or a span of dates: `2026-12-25`, `03-21`, `2027-03-20..2027-03-24`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holiday {
    On(chrono::NaiveDate),
    EveryYear(u32, u32),
    Span(chrono::NaiveDate, chrono::NaiveDate),
}

impl Holiday {
    pub fn parse(text: &str) -> Result<Holiday, String> {
        use chrono::NaiveDate;
        let t = text.trim();
        let say =
            || format!("a holiday is a date like 2026-12-25, 12-25 (every year) or 2027-03-20..2027-03-24, not {t:?}");
        let date = |d: &str| NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d").ok();
        if let Some((a, b)) = t.split_once("..") {
            let (a, b) = (date(a).ok_or_else(say)?, date(b).ok_or_else(say)?);
            return if a <= b {
                Ok(Holiday::Span(a, b))
            } else {
                Err(format!("the holiday {t:?} ends before it starts"))
            };
        }
        if let Some(d) = date(t) {
            return Ok(Holiday::On(d));
        }
        // A leap year stands in for the check of the day (02-29 is a date).
        match NaiveDate::parse_from_str(&format!("2024-{t}"), "%Y-%m-%d") {
            Ok(d) if t.len() == 5 => {
                use chrono::Datelike as _;
                Ok(Holiday::EveryYear(d.month(), d.day()))
            }
            _ => Err(say()),
        }
    }

    pub fn holds(&self, day: chrono::NaiveDate) -> bool {
        use chrono::Datelike as _;
        match *self {
            Holiday::On(d) => d == day,
            Holiday::EveryYear(m, d) => day.month() == m && day.day() == d,
            Holiday::Span(a, b) => (a..=b).contains(&day),
        }
    }
}

/// Why a run is not made at this local time by the schedule's calendar: it is a holiday, or it is outside every
/// window. None when the calendar allows it (no windows: any time). A window or a holiday that cannot be read is
/// said (a condition that cannot be checked does not hold).
pub fn calendar_unmet(windows: &[String], holidays: &[String], local: chrono::NaiveDateTime) -> Option<String> {
    use chrono::{Datelike as _, Timelike as _};
    for h in holidays {
        match Holiday::parse(h) {
            Ok(p) if p.holds(local.date()) => return Some(format!("today is a holiday it skips ({h})")),
            Ok(_) => {}
            Err(e) => return Some(e),
        }
    }
    if windows.is_empty() {
        return None;
    }
    let minute = local.hour() * 60 + local.minute();
    for w in windows {
        match Window::parse(w) {
            Ok(p) if p.holds(local.weekday(), minute) => return None,
            Ok(_) => {}
            Err(e) => return Some(e),
        }
    }
    Some(format!("outside its windows ({})", windows.join("; ")))
}

/// The local time of `at` (seconds since 1970).
pub fn local_of(at: i64) -> Option<chrono::NaiveDateTime> {
    Some(chrono::DateTime::from_timestamp(at, 0)?.with_timezone(&chrono::Local).naive_local())
}

// ---------------------------------------------------------------------------------------------------------------
// The machine: on battery or on AC, and idle. Each reading says what it found or why it could not tell; a condition
// that cannot be told does not hold (the run is not made, or waits: the schedule's `ifUnmet`), never runs silently.
// ---------------------------------------------------------------------------------------------------------------

/// Which condition of power a schedule asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Power {
    /// Plugged in (mains power).
    #[default]
    Ac,
    /// Running on a battery.
    Battery,
    /// A value a newer program wrote: this one does not run the schedule.
    #[serde(other)]
    Unknown,
}

impl Power {
    pub fn parse(word: &str) -> Option<Power> {
        match word.trim().to_ascii_lowercase().as_str() {
            "ac" | "mains" | "plugged" | "plugged-in" => Some(Power::Ac),
            "battery" | "bat" => Some(Power::Battery),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Power::Ac => "ac",
            Power::Battery => "battery",
            Power::Unknown => "?",
        }
    }
}

/// How the machine is powered now, or why that is not known.
pub type PowerReading = Result<Power, String>;

/// What the machine's input has been doing, or the load when input idle cannot be read, or why neither is known.
#[derive(Debug, Clone, PartialEq)]
pub enum IdleReading {
    /// Seconds since the last keyboard or mouse input.
    Input(u64),
    /// Input idle cannot be read here: the load average per core over five minutes stands in.
    Load(f64),
    Unknown(String),
}

/// How long the load per core must stay below for "machine load low" (used when input idle cannot be read).
pub const LOW_LOAD: f64 = 0.25;

/// Where the readings come from: the system, or a test's.
pub trait Machine {
    fn power(&self) -> PowerReading;
    fn idle(&self) -> IdleReading;
}

/// Whether the machine's power is what the schedule asks: why not when it is not, or cannot be told.
pub fn power_unmet(want: Power, m: &dyn Machine) -> Option<String> {
    match m.power() {
        Ok(now) if now == want => None,
        Ok(Power::Ac) => Some("the computer is on AC power, and the schedule runs only on battery".into()),
        Ok(_) => Some("the computer is on battery, and the schedule runs only on AC power".into()),
        Err(why) => Some(format!("the power source is not known ({why}), so the run is not made")),
    }
}

/// Whether the machine has been idle `secs` seconds (input), or, when input idle cannot be read, its load is low.
pub fn idle_unmet(secs: u64, m: &dyn Machine) -> Option<String> {
    match m.idle() {
        IdleReading::Input(s) if s >= secs => None,
        IdleReading::Input(s) => {
            Some(format!("the keyboard or mouse was used {} ago, it must be idle for {}", span(s), span(secs)))
        }
        IdleReading::Load(l) if l <= LOW_LOAD => None,
        IdleReading::Load(l) => Some(format!(
            "machine load is not low ({l:.2} per core over 5 minutes, it must be {LOW_LOAD} or less): the keyboard and mouse idle time cannot be read here"
        )),
        IdleReading::Unknown(why) => {
            Some(format!("whether the machine is idle is not known ({why}), so the run is not made"))
        }
    }
}

fn span(secs: u64) -> String {
    if secs >= 3600 && secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Linux: `/sys/class/power_supply` (or a test's copy of it). A mains supply online means AC. Else a battery of the
/// system (not a device's, such as a wireless mouse: `scope` is `Device`) that is discharging means battery. A
/// machine with a battery that is charging, full or not charging is on AC. A battery whose status is `Unknown` (or
/// missing) says nothing: with no mains supply online, that is not known, nor is no battery and no mains supply that
/// says so, nor a folder that cannot be read.
pub fn power_from_sysfs(root: &Path) -> PowerReading {
    let entries = std::fs::read_dir(root).map_err(|e| format!("{} cannot be read: {e}", root.display()))?;
    let read = |dir: &Path, name: &str| std::fs::read_to_string(dir.join(name)).ok().map(|t| t.trim().to_string());
    let (mut mains_online, mut mains_seen, mut system_batteries, mut discharging, mut on_charger) =
        (false, false, 0, false, false);
    for e in entries.flatten() {
        let dir = e.path();
        match read(&dir, "type").as_deref() {
            Some("Mains") => {
                mains_seen = true;
                mains_online |= read(&dir, "online").as_deref() == Some("1");
            }
            Some("Battery") if read(&dir, "scope").as_deref() != Some("Device") => {
                system_batteries += 1;
                let status = read(&dir, "status").unwrap_or_default().to_ascii_lowercase();
                discharging |= status == "discharging";
                on_charger |= matches!(status.as_str(), "charging" | "full" | "not charging");
            }
            _ => {}
        }
    }
    if mains_online {
        Ok(Power::Ac)
    } else if discharging {
        Ok(Power::Battery)
    } else if on_charger {
        // A battery that is charging, full or holding is on a charger.
        Ok(Power::Ac)
    } else if system_batteries > 0 {
        Err("the battery's status is not known and no mains supply is online".into())
    } else if mains_seen {
        Err("no mains supply is online and no battery was found".into())
    } else {
        Err("this system lists no power supply".into())
    }
}

/// macOS: the first line of `pmset -g batt`, `Now drawing from 'AC Power'` or `'Battery Power'`.
pub fn power_from_pmset(text: &str) -> PowerReading {
    let first = text.lines().next().unwrap_or("");
    if first.contains("'AC Power'") {
        Ok(Power::Ac)
    } else if first.contains("'Battery Power'") {
        Ok(Power::Battery)
    } else {
        Err(format!("pmset said {:?}", first.chars().take(60).collect::<String>()))
    }
}

/// Windows (PowerShell, `(Get-CimInstance Win32_Battery).BatteryStatus`): 1 (discharging), 4 (low) and 5 (critical)
/// are on the battery; 2 (on AC), 3 (fully charged), 6 to 9 (charging) and 11 (partially charged) are on AC; 10
/// (undefined) and any other number is not known. Nothing (no battery) is a machine on mains.
pub fn power_from_battery_status(text: &str) -> PowerReading {
    match text.split_whitespace().next() {
        None => Ok(Power::Ac),
        Some("1" | "4" | "5") => Ok(Power::Battery),
        Some("2" | "3" | "6" | "7" | "8" | "9" | "11") => Ok(Power::Ac),
        Some(other) => Err(format!("the battery status {other:?} is not one known")),
    }
}

/// `loginctl show-session -p IdleHint -p IdleSinceHint` (Linux): the desktop says whether the session is idle and since
/// when (microseconds since 1970); `now` is the time now, in the same unit.
pub fn idle_from_logind(text: &str, now: u64) -> Option<u64> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(str::trim);
    match get("IdleHint")? {
        "no" => Some(0),
        "yes" => {
            let since: u64 = get("IdleSinceHint")?.parse().ok().filter(|s| *s > 0)?;
            Some(now.saturating_sub(since) / 1_000_000)
        }
        _ => None,
    }
}

/// `xprintidle` (X11): milliseconds since the last input.
pub fn idle_from_xprintidle(text: &str) -> Option<u64> {
    text.trim().parse::<u64>().ok().map(|ms| ms / 1000)
}

/// macOS `ioreg -c IOHIDSystem`: `"HIDIdleTime" = 4231000000` (nanoseconds).
pub fn idle_from_ioreg(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.contains("HIDIdleTime"))?;
    line.split('=').nth(1)?.trim().parse::<u64>().ok().map(|ns| ns / 1_000_000_000)
}

/// `/proc/loadavg`: the five-minute average, per core.
pub fn load_from_loadavg(text: &str, cores: usize) -> Option<f64> {
    let five: f64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some(five / cores.max(1) as f64)
}

/// The system's own readings.
pub struct System;

/// Runs a program with no input, 5 seconds at most: its output when it exited 0.
fn output_of(program: &str, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{program} did not start: {e}"))?;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => {
                let mut text = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = std::io::Read::read_to_string(&mut out, &mut text);
                }
                return Ok(text);
            }
            Ok(Some(st)) => return Err(format!("{program} ended with {st}")),
            Ok(None) if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program} took longer than 5 seconds"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("{program} could not be waited for: {e}")),
        }
    }
}

impl Machine for System {
    fn power(&self) -> PowerReading {
        if cfg!(target_os = "linux") {
            power_from_sysfs(Path::new("/sys/class/power_supply"))
        } else if cfg!(target_os = "macos") {
            power_from_pmset(&output_of("pmset", &["-g", "batt"])?)
        } else if cfg!(windows) {
            let text = output_of(
                "powershell",
                &[
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "(Get-CimInstance -ClassName Win32_Battery | Select-Object -First 1).BatteryStatus",
                ],
            )?;
            power_from_battery_status(&text)
        } else {
            Err("this system's power source is not read".into())
        }
    }

    fn idle(&self) -> IdleReading {
        if cfg!(target_os = "macos") {
            return match output_of("ioreg", &["-c", "IOHIDSystem"]).map(|t| idle_from_ioreg(&t)) {
                Ok(Some(s)) => IdleReading::Input(s),
                Ok(None) => IdleReading::Unknown("ioreg gave no HIDIdleTime".into()),
                Err(e) => IdleReading::Unknown(e),
            };
        }
        if cfg!(target_os = "linux") {
            if let Ok(t) = output_of("xprintidle", &[])
                && let Some(s) = idle_from_xprintidle(&t)
            {
                return IdleReading::Input(s);
            }
            if let Some(session) = std::env::var_os("XDG_SESSION_ID").and_then(|s| s.into_string().ok())
                && let Ok(t) =
                    output_of("loginctl", &["show-session", &session, "-p", "IdleHint", "-p", "IdleSinceHint"])
                && let Some(now) = now_micros()
                && let Some(s) = idle_from_logind(&t, now)
            {
                return IdleReading::Input(s);
            }
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            return match std::fs::read_to_string("/proc/loadavg").ok().and_then(|t| load_from_loadavg(&t, cores)) {
                Some(l) => IdleReading::Load(l),
                None => IdleReading::Unknown("neither input idle time nor the load can be read".into()),
            };
        }
        IdleReading::Unknown("input idle time is not read on this system".into())
    }
}

/// The wall clock now, in microseconds since 1970 (what logind's `IdleSinceHint` is on).
fn now_micros() -> Option<u64> {
    Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_micros() as u64)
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

    fn at(y: i32, m: u32, d: u32, h: u32, mi: u32) -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(y, m, d).expect("date").and_hms_opt(h, mi, 0).expect("time")
    }

    #[test]
    fn windows_hold_on_their_days_and_hours_and_a_night_window_belongs_to_the_day_it_starts() {
        // 2026-12-18 is a Friday, 2026-12-19 a Saturday, 2026-12-21 a Monday.
        let ok = |w: &[&str], t| calendar_unmet(&w.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &[], t).is_none();
        assert!(ok(&["mon-fri 09:00-17:30"], at(2026, 12, 18, 9, 0)));
        assert!(!ok(&["mon-fri 09:00-17:30"], at(2026, 12, 18, 17, 30)), "its end is not inside");
        assert!(!ok(&["mon-fri 09:00-17:30"], at(2026, 12, 19, 10, 0)), "a Saturday");
        assert!(ok(&["sat,sun"], at(2026, 12, 19, 3, 0)) && !ok(&["sat,sun"], at(2026, 12, 21, 3, 0)));
        assert!(ok(&["weekends"], at(2026, 12, 20, 12, 0)) && ok(&["weekdays 08:00-09:00"], at(2026, 12, 21, 8, 30)));
        // Friday night into Saturday morning.
        assert!(ok(&["fri 22:00-06:00"], at(2026, 12, 18, 23, 0)));
        assert!(ok(&["fri 22:00-06:00"], at(2026, 12, 19, 5, 59)), "Saturday 05:59 is Friday's window");
        assert!(!ok(&["fri 22:00-06:00"], at(2026, 12, 19, 6, 0)));
        assert!(!ok(&["fri 22:00-06:00"], at(2026, 12, 18, 5, 0)), "Friday morning is Thursday's window");
        assert!(ok(&["22:00-06:00"], at(2026, 12, 21, 1, 0)), "no days: every day");
        // Any one window will do, and a wrapped range of days works.
        assert!(ok(&["sat", "mon 10:00-11:00"], at(2026, 12, 21, 10, 30)));
        assert!(ok(&["fri-mon"], at(2026, 12, 21, 12, 0)) && !ok(&["fri-mon"], at(2026, 12, 22, 12, 0)));
        // No windows: no limit; one that cannot be read is said, never skipped over.
        assert!(calendar_unmet(&[], &[], at(2026, 12, 21, 3, 0)).is_none());
        for bad in ["", "noday", "mon tue", "09:00", "mon 25:00-26:00", "mo", "mon-", "10:00-11:00 12:00-13:00"] {
            assert!(Window::parse(bad).is_err(), "{bad:?}");
            assert!(calendar_unmet(&[bad.to_string()], &[], at(2026, 12, 21, 3, 0)).is_some());
        }
    }

    #[test]
    fn holidays_are_dates_yearly_dates_and_spans_listed_in_the_file() {
        let list = |h: &[&str], t| calendar_unmet(&[], &h.iter().map(|s| s.to_string()).collect::<Vec<_>>(), t);
        assert!(list(&["2026-12-25"], at(2026, 12, 25, 12, 0)).expect("holiday").contains("2026-12-25"));
        assert!(list(&["2026-12-25"], at(2026, 12, 24, 12, 0)).is_none());
        assert!(list(&["2026-12-25"], at(2027, 12, 25, 12, 0)).is_none(), "a dated holiday is that year's");
        assert!(list(&["03-21"], at(2031, 3, 21, 0, 0)).is_some(), "every year");
        assert!(list(&["02-29"], at(2028, 2, 29, 0, 0)).is_some());
        let span = ["2027-03-20..2027-03-24"];
        assert!(list(&span, at(2027, 3, 20, 0, 0)).is_some() && list(&span, at(2027, 3, 24, 23, 59)).is_some());
        assert!(list(&span, at(2027, 3, 25, 0, 0)).is_none() && list(&span, at(2027, 3, 19, 23, 59)).is_none());
        for bad in ["", "tomorrow", "2026-13-01", "13-01", "2027-03-24..2027-03-20", "2026-12-25.."] {
            assert!(Holiday::parse(bad).is_err(), "{bad:?}");
        }
        // A holiday beats a window that would hold.
        let both = calendar_unmet(&["mon-fri".to_string()], &["2026-12-21".to_string()], at(2026, 12, 21, 10, 0));
        assert!(both.expect("holiday").contains("holiday"));
    }

    fn supply(root: &Path, name: &str, files: &[(&str, &str)]) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).expect("dir");
        for (k, v) in files {
            std::fs::write(d.join(k), format!("{v}\n")).expect("file");
        }
    }

    #[test]
    fn power_is_read_from_sysfs_ignoring_a_devices_battery_and_says_when_it_cannot_tell() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(power_from_sysfs(&dir.path().join("none")).expect_err("no folder").contains("cannot be read"));
        assert!(power_from_sysfs(dir.path()).expect_err("empty").contains("no power supply"));
        supply(dir.path(), "AC", &[("type", "Mains"), ("online", "0")]);
        assert!(power_from_sysfs(dir.path()).is_err(), "a mains supply that is off and no battery: not known");
        supply(dir.path(), "BAT0", &[("type", "Battery"), ("status", "Discharging"), ("scope", "System")]);
        assert_eq!(power_from_sysfs(dir.path()), Ok(Power::Battery));
        supply(dir.path(), "AC", &[("type", "Mains"), ("online", "1")]);
        assert_eq!(power_from_sysfs(dir.path()), Ok(Power::Ac), "a mains supply online is AC");
        // A wireless mouse's battery discharging does not make the laptop run on battery.
        let other = tempfile::tempdir().expect("dir");
        supply(other.path(), "AC", &[("type", "Mains"), ("online", "0")]);
        supply(other.path(), "hidpp_battery_0", &[("type", "Battery"), ("status", "Discharging"), ("scope", "Device")]);
        supply(other.path(), "BAT1", &[("type", "Battery"), ("status", "Full")]);
        assert_eq!(power_from_sysfs(other.path()), Ok(Power::Ac), "the system battery is full, on a charger");
        // A battery that says `Unknown` and no mains online: not known, and not AC. Another that is full is evidence.
        let unknown = tempfile::tempdir().expect("dir");
        supply(unknown.path(), "AC", &[("type", "Mains"), ("online", "0")]);
        supply(unknown.path(), "BAT0", &[("type", "Battery"), ("status", "Unknown")]);
        assert!(power_from_sysfs(unknown.path()).is_err(), "an Unknown battery with no mains online");
        supply(unknown.path(), "BAT1", &[("type", "Battery"), ("status", "Not charging")]);
        assert_eq!(power_from_sysfs(unknown.path()), Ok(Power::Ac), "another battery holds on a charger");
        let unknown_but_mains = tempfile::tempdir().expect("dir");
        supply(unknown_but_mains.path(), "AC", &[("type", "Mains"), ("online", "1")]);
        supply(unknown_but_mains.path(), "BAT0", &[("type", "Battery"), ("status", "Unknown")]);
        assert_eq!(power_from_sysfs(unknown_but_mains.path()), Ok(Power::Ac), "mains online decides");
        let mouse_only = tempfile::tempdir().expect("dir");
        supply(mouse_only.path(), "mouse", &[("type", "Battery"), ("status", "Discharging"), ("scope", "Device")]);
        assert!(power_from_sysfs(mouse_only.path()).is_err(), "a device's battery alone tells nothing");
    }

    #[test]
    fn the_other_systems_readings_are_read_from_their_commands_output() {
        assert_eq!(power_from_pmset("Now drawing from 'AC Power'\n -InternalBattery-0 100%"), Ok(Power::Ac));
        assert_eq!(power_from_pmset("Now drawing from 'Battery Power'\n"), Ok(Power::Battery));
        assert!(power_from_pmset("nonsense").is_err() && power_from_pmset("").is_err());
        assert_eq!(power_from_battery_status("1\r\n"), Ok(Power::Battery));
        assert_eq!(power_from_battery_status(""), Ok(Power::Ac));
        for (code, want) in [
            ("1", Ok(Power::Battery)),
            ("2", Ok(Power::Ac)),
            ("3", Ok(Power::Ac)),
            ("4", Ok(Power::Battery)),
            ("5", Ok(Power::Battery)),
            ("6", Ok(Power::Ac)),
            ("7", Ok(Power::Ac)),
            ("8", Ok(Power::Ac)),
            ("9", Ok(Power::Ac)),
            ("11", Ok(Power::Ac)),
        ] {
            assert_eq!(power_from_battery_status(code), want, "BatteryStatus {code}");
        }
        for code in ["0", "10", "12", "x"] {
            assert!(power_from_battery_status(code).is_err(), "BatteryStatus {code} is not known");
        }
        assert_eq!(idle_from_ioreg("    | |   \"HIDIdleTime\" = 4231000000\n"), Some(4));
        assert_eq!(idle_from_ioreg("nothing"), None);
        assert_eq!(idle_from_xprintidle("125000\n"), Some(125));
        assert_eq!(idle_from_xprintidle("Can't open display"), None);
        let now = 1_000_000_000_000u64;
        assert_eq!(idle_from_logind("IdleHint=yes\nIdleSinceHint=999000000000\n", now), Some(1_000));
        assert_eq!(idle_from_logind("IdleHint=no\nIdleSinceHint=0\n", now), Some(0));
        assert_eq!(idle_from_logind("IdleHint=yes\nIdleSinceHint=0\n", now), None);
        assert_eq!(idle_from_logind("", now), None);
        assert_eq!(load_from_loadavg("0.50 0.40 0.30 1/200 999", 4), Some(0.1));
        assert_eq!(load_from_loadavg("", 4), None);
    }

    struct Fake(PowerReading, IdleReading);
    impl Machine for Fake {
        fn power(&self) -> PowerReading {
            self.0.clone()
        }
        fn idle(&self) -> IdleReading {
            self.1.clone()
        }
    }

    #[test]
    fn power_and_idle_conditions_hold_only_when_known_and_met() {
        let m = |p, i| Fake(p, i);
        let ac = m(Ok(Power::Ac), IdleReading::Input(900));
        assert_eq!(power_unmet(Power::Ac, &ac), None);
        assert!(power_unmet(Power::Battery, &ac).expect("unmet").contains("on AC power"));
        let bat = m(Ok(Power::Battery), IdleReading::Input(30));
        assert_eq!(power_unmet(Power::Battery, &bat), None);
        assert!(power_unmet(Power::Ac, &bat).expect("unmet").contains("on battery"));
        let unknown = m(Err("pmset did not start".into()), IdleReading::Unknown("no tool".into()));
        for want in [Power::Ac, Power::Battery] {
            let why = power_unmet(want, &unknown).expect("not known is unmet");
            assert!(why.contains("not known") && why.contains("pmset did not start"), "{why}");
        }
        assert_eq!(idle_unmet(600, &ac), None);
        assert!(idle_unmet(1800, &ac).expect("unmet").contains("must be idle for 30m"));
        assert!(idle_unmet(60, &bat).expect("unmet").contains("30s ago"));
        assert!(idle_unmet(60, &unknown).expect("unmet").contains("not known"));
        let calm = m(Ok(Power::Ac), IdleReading::Load(0.05));
        assert_eq!(idle_unmet(3600, &calm), None, "load low stands in for idle where input idle cannot be read");
        let busy = m(Ok(Power::Ac), IdleReading::Load(0.9));
        let why = idle_unmet(3600, &busy).expect("unmet");
        assert!(why.contains("load is not low") && why.contains("cannot be read here"), "{why}");
    }
}
