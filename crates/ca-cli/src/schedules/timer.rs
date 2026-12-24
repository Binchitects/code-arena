//! The timer of the system's that runs `code-arena schedule due` every 5 minutes: a systemd user timer, a launchd
//! agent, or a Task Scheduler task. Set up whole by `code-arena schedule install`, taken away whole by `uninstall`, and
//! never by anything else: nothing here is called unless the person typed one of the two. Whether it is there and
//! active is asked of the system, not guessed from a file.

use std::path::{Path, PathBuf};

const UNIT: &str = "code-arena-schedules.timer";
const SERVICE: &str = "code-arena-schedules.service";
const LABEL: &str = "dev.code-arena.schedules";
const TASK: &str = "Code Arena schedules";

/// How often a launchd agent just taken away is asked for again: launchd lets go of it a moment later.
const TRIES: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    Linux,
    Mac,
    Windows,
}

impl Os {
    fn here() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

/// What a program of the system's answered.
#[derive(Clone, Default, Debug)]
pub struct Answer {
    ok: bool,
    out: String,
    /// Its error's words, on one line.
    err: String,
}

/// A program of the system's, asked. (Tests give their own.)
type Ask<'a> = &'a dyn Fn(&str, &[&str]) -> Answer;

fn really(program: &str, args: &[&str]) -> Answer {
    let mut c = std::process::Command::new(program);
    // The words read here (a date, "active") are the C locale's; the tools must not wait at a question or a pager.
    c.args(args).env("LC_ALL", "C").env("SYSTEMD_PAGER", "").stdin(std::process::Stdio::null());
    match c.output() {
        Ok(o) => {
            let words = |b: &[u8]| String::from_utf8_lossy(b).split_whitespace().collect::<Vec<_>>().join(" ");
            let (out, mut err) = (String::from_utf8_lossy(&o.stdout).trim().to_string(), words(&o.stderr));
            if err.is_empty() && !o.status.success() {
                err = format!("{program} ended with {}", o.status);
            }
            Answer { ok: o.status.success(), out, err }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Answer { err: format!("{program} is not on this computer"), ..Answer::default() }
        }
        Err(e) => Answer { err: format!("{program}: {e}"), ..Answer::default() },
    }
}

/// How the timer stands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum State {
    Absent,
    /// The system says it runs, and when it looks next where it says that.
    Active(Option<String>),
    /// It is set up, and the system says it does not run (its word for that).
    Idle(String),
    /// It is set up, and the system could not be asked: why, and whether it is set to start with the session.
    Unknown {
        why: String,
        enabled: bool,
    },
}

/// What `install` was asked for.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Asked {
    /// Write the files and start nothing.
    pub files_only: bool,
    /// Let it run from the start of the computer, before a login (`loginctl enable-linger`).
    pub at_boot: bool,
}

impl Asked {
    /// From the words after `schedule install`; none where one is not known.
    pub fn of(words: &[&str]) -> Option<Asked> {
        let mut a = Asked::default();
        for w in words {
            match *w {
                "--files-only" => a.files_only = true,
                "--at-boot" => a.at_boot = true,
                _ => return None,
            }
        }
        Some(a)
    }
}

pub struct Timer<'a> {
    os: Os,
    home: Option<&'a Path>,
    ask: Ask<'a>,
    /// The person as Windows names them (`DOMAIN\NAME`); empty where that is not known.
    who: String,
    /// How long is waited before launchd is asked again.
    pause: std::time::Duration,
}

impl<'a> Timer<'a> {
    pub fn here(home: Option<&'a Path>) -> Timer<'a> {
        // From the variables, which are whole: what `whoami` prints is in the console's own code page, and a name with
        // letters it does not have would be another's.
        let var = |v: &str| std::env::var(v).ok().filter(|v| !v.is_empty());
        let who = match (var("USERDOMAIN"), var("USERNAME")) {
            (Some(domain), Some(name)) => format!("{domain}\\{name}"),
            _ => String::new(),
        };
        Timer { os: Os::here(), home, ask: &really, who, pause: std::time::Duration::from_millis(500) }
    }

    fn home(&self) -> anyhow::Result<&'a Path> {
        self.home.ok_or_else(|| anyhow::anyhow!("no home folder to write the timer into"))
    }

    /// The person's number, as `loginctl` and `launchctl` name them.
    fn user(&self) -> String {
        (self.ask)("id", &["-u"]).out
    }

    pub fn state(&self) -> State {
        match self.os {
            Os::Linux => self.linux_state(),
            Os::Mac => {
                if !self.home.is_some_and(|h| plist(h).exists()) {
                    return State::Absent;
                }
                let a = (self.ask)("launchctl", &["print", &format!("gui/{}/{LABEL}", self.user())]);
                if a.ok || (self.ask)("launchctl", &["list", LABEL]).ok {
                    State::Active(None)
                } else {
                    State::Idle("launchd has not loaded it".into())
                }
            }
            Os::Windows => {
                let a = (self.ask)("schtasks", &["/Query", "/TN", TASK, "/FO", "CSV", "/NH"]);
                if !a.ok {
                    return State::Absent;
                }
                // "\NAME","NEXT","STATUS", in the system's own language: a task that will not run has no date in NEXT.
                // A line for each of its triggers: the one for the login has none either.
                let mut next = a.out.lines().filter_map(|l| l.split("\",\"").nth(1));
                match next.find(|n| n.chars().any(|c| c.is_ascii_digit())) {
                    Some(next) => State::Active(Some(next.to_string())),
                    None => State::Idle("Task Scheduler has it switched off".into()),
                }
            }
        }
    }

    fn linux_state(&self) -> State {
        let Some(units) = self.home.map(units) else { return State::Absent };
        let enabled = std::fs::symlink_metadata(wanted(&units)).is_ok();
        if !enabled && !units.join(UNIT).exists() {
            return State::Absent;
        }
        let a = (self.ask)("systemctl", &["--user", "is-active", UNIT]);
        match a.out.as_str() {
            "active" => {
                let list = (self.ask)("systemctl", &["--user", "list-timers", UNIT, "--no-legend", "--no-pager"]);
                State::Active(next_of(&list.out))
            }
            "" => State::Unknown { why: a.err, enabled },
            other => State::Idle(format!("systemd says it is {other}")),
        }
    }

    /// Whether the person's timers run from the start of the computer, without their login. Taken to, where it cannot
    /// be told.
    fn lingers(&self) -> bool {
        let a = (self.ask)("loginctl", &["show-user", &self.user(), "--property=Linger", "--value"]);
        !a.ok || a.out != "no"
    }

    /// Sets the timer up and says how it stands: the words, and the code to end with (0 only where it is active, or
    /// where only the files were asked for).
    pub fn install(&self, exe: &Path, asked: Asked) -> anyhow::Result<(String, i32)> {
        if asked.at_boot && self.os != Os::Linux {
            return Ok((
                "--at-boot is for Linux: here the system's timer runs once you have logged in. Nothing was set up."
                    .into(),
                2,
            ));
        }
        let exe = exe.to_str().ok_or_else(|| anyhow::anyhow!("this program's path is not plain text"))?;
        match self.os {
            Os::Linux => self.install_linux(exe, asked),
            Os::Mac => self.install_mac(exe, asked),
            Os::Windows => self.install_windows(exe, asked),
        }
    }

    fn install_linux(&self, exe: &str, asked: Asked) -> anyhow::Result<(String, i32)> {
        let units = units(self.home()?);
        std::fs::create_dir_all(&units)?;
        std::fs::write(units.join(SERVICE), service(exe))?;
        std::fs::write(units.join(UNIT), TIMER)?;
        let mut said = format!("Written {0}/{UNIT} and .service.", units.display());
        let by_hand = format!("systemctl --user daemon-reload && systemctl --user enable --now {UNIT}");
        // What the person is to type where it is not done here: with the step that lets it run before a login.
        let all_by_hand = if asked.at_boot { format!("{by_hand} && loginctl enable-linger") } else { by_hand.clone() };
        if asked.files_only {
            said.push_str(&format!("\nNothing was started. Start it: {all_by_hand}"));
            if asked.at_boot {
                said.push_str(
                    "\nIt runs from the start of the computer only once you have run the last of these, `loginctl enable-linger`.",
                );
            }
            return Ok((said, 0));
        }
        for args in [&["--user", "daemon-reload"][..], &["--user", "enable", "--now", UNIT]] {
            let a = (self.ask)("systemctl", args);
            if !a.ok {
                said.push_str(&format!("\nNot active: {}\nTo start it yourself: {all_by_hand}", a.err));
                return Ok((said, 1));
            }
        }
        let mut code = self.say_state(&mut said, &by_hand);
        if asked.at_boot {
            let a = (self.ask)("loginctl", &["enable-linger"]);
            if a.ok {
                said.push_str("\nIt runs from the start of the computer, before you log in.");
            } else {
                said.push_str(&format!(
                    "\nIt runs once you have logged in, not from the start: {}\nTo set that yourself: loginctl enable-linger",
                    a.err
                ));
                code = 1;
            }
        } else if !self.lingers() {
            said.push_str(
                "\nIt runs while you are logged in. `code-arena schedule install --at-boot` lets it run from the start of the computer, and after you log out.",
            );
        }
        Ok((said, code))
    }

    fn install_mac(&self, exe: &str, asked: Asked) -> anyhow::Result<(String, i32)> {
        let file = plist(self.home()?);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&file, agent(exe))?;
        let path = file.display().to_string();
        let mut said = format!("Written {path}.");
        let domain = format!("gui/{}", self.user());
        let by_hand = format!("launchctl bootstrap {domain} \"{path}\"");
        if asked.files_only {
            said.push_str(&format!("\nNothing was started. Start it: {by_hand}"));
            return Ok((said, 0));
        }
        // One loaded before has the old file's words: it is taken out first (none there is no fault).
        let was = (self.ask)("launchctl", &["bootout", &format!("{domain}/{LABEL}")]).ok;
        let mut a = (self.ask)("launchctl", &["bootstrap", &domain, &path]);
        for _ in 1..if was { TRIES } else { 1 } {
            if a.ok {
                break;
            }
            std::thread::sleep(self.pause);
            a = (self.ask)("launchctl", &["bootstrap", &domain, &path]);
        }
        if !a.ok {
            // Before 10.11, and in a session with no window: the old word for it.
            let _ = (self.ask)("launchctl", &["load", "-w", &path]);
            if !matches!(self.state(), State::Active(_)) {
                said.push_str(&format!("\nNot active: {}\nTo start it yourself: {by_hand}", a.err));
                return Ok((said, 1));
            }
        }
        let code = self.say_state(&mut said, &by_hand);
        Ok((said, code))
    }

    fn install_windows(&self, exe: &str, asked: Asked) -> anyhow::Result<(String, i32)> {
        let bytes = |who: &str| -> Vec<u8> {
            std::iter::once(0xFEFF).chain(task(exe, who).encode_utf16()).flat_map(u16::to_le_bytes).collect()
        };
        if asked.files_only {
            let file = self.home()?.join("code-arena-schedules.xml");
            std::fs::write(&file, bytes(&self.who))?;
            let path = file.display();
            return Ok((
                format!(
                    "Written {path}.\nNothing was started. Start it: schtasks /Create /F /TN \"{TASK}\" /XML \"{path}\""
                ),
                0,
            ));
        }
        // A folder of its own, new: `create_dir` refuses one that somebody else made.
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("code-arena-timer-{}-{at}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let file = dir.join("task.xml");
        let make = |who: &str| -> std::io::Result<Answer> {
            std::fs::write(&file, bytes(who))?;
            Ok((self.ask)("schtasks", &["/Create", "/F", "/TN", TASK, "/XML", &file.display().to_string()]))
        };
        let mut made = make(&self.who);
        // Where the person may not have a task at their login, or their name is not known there: without that trigger.
        // A look missed while they were logged out is made up all the same.
        if !self.who.is_empty() && made.as_ref().is_ok_and(|a| !a.ok) {
            made = make("");
        }
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_dir(&dir);
        let a = made?;
        let by_hand = "code-arena schedule install --files-only (it writes the task's file and says the command)";
        if !a.ok {
            return Ok((format!("Not active: {}\nTo set it up yourself: {by_hand}", a.err), 1));
        }
        let mut said = format!("Task Scheduler has the task \"{TASK}\".");
        let code = self.say_state(&mut said, by_hand);
        Ok((said, code))
    }

    /// How it stands after it was set up, as the system says.
    fn say_state(&self, said: &mut String, by_hand: &str) -> i32 {
        let why = match self.state() {
            State::Active(Some(next)) => {
                said.push_str(&format!("\nActive. Next look: {next}"));
                return 0;
            }
            State::Active(None) => {
                said.push_str("\nActive. Next look: within 5 minutes");
                return 0;
            }
            State::Idle(why) | State::Unknown { why, .. } => why,
            State::Absent => "the system does not list it".into(),
        };
        said.push_str(&format!("\nNot active: {why}\nTo start it yourself: {by_hand}"));
        1
    }

    /// Stops the timer and takes away what `install` wrote.
    pub fn uninstall(&self) -> anyhow::Result<(String, i32)> {
        if self.state() == State::Absent {
            return Ok(("No system timer is installed.".into(), 0));
        }
        let mut said = Vec::new();
        let mut code = 0;
        let mut stopped = |a: Answer, by_hand: &str| {
            if a.ok {
                said.push("The timer is stopped.".to_string());
            } else {
                said.push(format!("The timer was not stopped: {}\nTo stop it yourself: {by_hand}", a.err));
                code = 1;
            }
        };
        let files = match self.os {
            Os::Windows => {
                let a = (self.ask)("schtasks", &["/Delete", "/F", "/TN", TASK]);
                stopped(a, &format!("schtasks /Delete /F /TN \"{TASK}\""));
                Vec::new()
            }
            Os::Mac => {
                let file = plist(self.home()?);
                // One that is not loaded has nothing to be stopped.
                if matches!(self.state(), State::Active(_)) {
                    let name = format!("gui/{}/{LABEL}", self.user());
                    let mut a = (self.ask)("launchctl", &["bootout", &name]);
                    if !a.ok {
                        let old = (self.ask)("launchctl", &["unload", "-w", &file.display().to_string()]);
                        a.ok = old.ok && !matches!(self.state(), State::Active(_));
                    }
                    stopped(a, &format!("launchctl bootout {name}"));
                }
                vec![file]
            }
            Os::Linux => {
                // Files nobody started, where there is no systemd to ask: nothing to stop.
                if !matches!(self.state(), State::Unknown { enabled: false, .. }) {
                    let a = (self.ask)("systemctl", &["--user", "disable", "--now", UNIT]);
                    stopped(a, &format!("systemctl --user stop {UNIT}"));
                }
                let units = units(self.home()?);
                vec![wanted(&units), units.join(UNIT), units.join(SERVICE)]
            }
        };
        for f in &files {
            match std::fs::remove_file(f) {
                Ok(()) => said.push(format!("Removed {}.", f.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        if self.os == Os::Linux {
            let _ = (self.ask)("systemctl", &["--user", "daemon-reload"]);
            // Other services of theirs may need it, and who set it cannot be told: left, and said.
            let a = (self.ask)("loginctl", &["show-user", &self.user(), "--property=Linger", "--value"]);
            if a.ok && a.out == "yes" {
                said.push(
                    "Your services still run from the start of the computer: `loginctl disable-linger` ends that, if nothing else needs it."
                        .into(),
                );
            }
        }
        Ok((said.join("\n"), code))
    }

    /// What is said where no timer of the system's would take anything up after a restart, or only once the person has
    /// logged in; none where one would from the start.
    pub fn words(&self) -> Option<String> {
        self.home?;
        let stopped = |why: &str| {
            Some(format!(
                "The system timer is installed but not active ({why}): nothing takes a run up again by itself. \
                 `code-arena schedule install` starts it."
            ))
        };
        match self.state() {
            State::Absent => {
                return Some(
                    "No system timer is installed: if this computer restarts or loses power, nothing takes a run up \
                     again until `code-arena schedule due` is run. `code-arena schedule install` sets the timer up."
                        .into(),
                );
            }
            State::Idle(why) | State::Unknown { why, enabled: false } => return stopped(&why),
            State::Active(_) | State::Unknown { enabled: true, .. } => {}
        }
        if self.os != Os::Linux {
            return Some("After a restart the system timer takes runs up once you have logged in, not before.".into());
        }
        (!self.lingers()).then(|| {
            "After a restart the system timer takes runs up once you have logged in, not before (`code-arena schedule \
             install --at-boot` lets it run from the start)."
                .into()
        })
    }

    /// The doctor's line.
    pub fn found(&self) -> String {
        let how = match self.state() {
            State::Absent => {
                "not installed; `code-arena schedule install` lets schedules run with the IDE closed".into()
            }
            State::Active(Some(next)) => format!("active, next look {next}"),
            State::Active(None) => "active, looks every 5 minutes".into(),
            State::Idle(why) => format!("installed but not active ({why}); `code-arena schedule install` starts it"),
            State::Unknown { why, .. } => format!("installed; whether it is active could not be asked ({why})"),
        };
        format!("timer     {how}")
    }
}

fn units(home: &Path) -> PathBuf {
    home.join(".config/systemd/user")
}

/// The link that starts the timer with the person's session.
fn wanted(units: &Path) -> PathBuf {
    units.join("timers.target.wants").join(UNIT)
}

fn plist(home: &Path) -> PathBuf {
    home.join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

/// The date and time a line of `list-timers` begins with ("Thu 2026-12-24 11:13:00 +0330 4min left ..."), up to the
/// time; none where it has none (a look goes on, or one that did not end yet).
fn next_of(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().take(3).collect();
    let time =
        words.iter().position(|w| w.len() >= 5 && w.contains(':') && w.starts_with(|c: char| c.is_ascii_digit()))?;
    let date = words[..time].iter().any(|w| w.contains('-') && w.starts_with(|c: char| c.is_ascii_digit()));
    date.then(|| words[..=time].join(" "))
}

const TIMER: &str = "[Unit]\nDescription=Code Arena's schedules, every 5 minutes\n\n[Timer]\nOnBootSec=2min\nOnUnitActiveSec=5min\n\n[Install]\nWantedBy=timers.target\n";

fn service(exe: &str) -> String {
    // A path is written as systemd reads it back: quoted, its own signs doubled. Not `$`: in the program's place (unlike
    // in its arguments) it stands for itself.
    let exe = exe.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    format!(
        "[Unit]\nDescription=Code Arena's schedules: those due now\n\n[Service]\nType=oneshot\nExecStart=\"{exe}\" schedule due\n"
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn agent(exe: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>Label</key><string>{LABEL}</string>\n  <key>ProgramArguments</key><array><string>{}</string><string>schedule</string><string>due</string></array>\n  <key>StartInterval</key><integer>300</integer>\n</dict></plist>\n",
        xml(exe)
    )
}

/// The task: every 5 minutes, at the person's login too, on battery too, a look that was missed made up, one at a time
/// and as long as it takes (a run taken up may go on for days). `who` is the person: a login trigger for everybody
/// would need an administrator.
fn task(exe: &str, who: &str) -> String {
    let who = xml(who);
    let user = if who.is_empty() { String::new() } else { format!("<UserId>{who}</UserId>") };
    let login = if who.is_empty() {
        String::new()
    } else {
        format!("    <LogonTrigger><Enabled>true</Enabled>{user}</LogonTrigger>\n")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n  <Triggers>\n    <TimeTrigger><Repetition><Interval>PT5M</Interval><StopAtDurationEnd>false</StopAtDurationEnd></Repetition><StartBoundary>2026-01-01T00:00:00</StartBoundary><Enabled>true</Enabled></TimeTrigger>\n{login}  </Triggers>\n  <Principals><Principal id=\"Author\">{user}<LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\n  <Settings>\n    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n    <StartWhenAvailable>true</StartWhenAvailable>\n    <Enabled>true</Enabled>\n    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n  </Settings>\n  <Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>schedule due</Arguments></Exec></Actions>\n</Task>\n",
        xml(exe)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A system that answers by `f`, and what it was asked.
    struct Fake<F> {
        asked: RefCell<Vec<String>>,
        f: F,
    }

    impl<F: Fn(&str, usize) -> Answer> Fake<F> {
        fn new(f: F) -> Self {
            Fake { asked: RefCell::default(), f }
        }

        fn ask(&self, program: &str, args: &[&str]) -> Answer {
            let line = format!("{program} {}", args.join(" "));
            let before = self.asked.borrow().iter().filter(|l| **l == line).count();
            self.asked.borrow_mut().push(line.clone());
            (self.f)(&line, before)
        }

        fn was_asked(&self, words: &str) -> bool {
            self.asked.borrow().iter().any(|l| l.contains(words))
        }
    }

    fn yes(out: &str) -> Answer {
        Answer { ok: true, out: out.into(), err: String::new() }
    }

    fn no(err: &str) -> Answer {
        Answer { ok: false, out: String::new(), err: err.into() }
    }

    fn timer<'a>(os: Os, home: &'a Path, ask: Ask<'a>) -> Timer<'a> {
        Timer { os, home: Some(home), ask, who: "pc\\sam".into(), pause: std::time::Duration::ZERO }
    }

    fn good_linux(line: &str, _: usize) -> Answer {
        match line {
            "id -u" => yes("1000"),
            l if l.contains("is-active") => yes("active"),
            l if l.contains("list-timers") => {
                yes("Thu 2026-12-24 11:13:00 +0330 4min left n/a n/a code-arena-schedules.timer")
            }
            l if l.contains("--property=Linger") => yes("no"),
            _ => yes(""),
        }
    }

    #[test]
    fn on_linux_it_is_set_up_whole_checked_and_taken_away_whole() {
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(good_linux);
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Linux, home.path(), &ask);
        assert_eq!(t.state(), State::Absent);
        assert!(t.words().is_some_and(|w| w.starts_with("No system timer is installed")));
        // To look, and to say what is missing, starts nothing.
        assert!(!sys.was_asked("enable") && !sys.was_asked("daemon-reload"));
        let (said, code) = t.install(Path::new("/opt/a %b/$c/code-arena"), Asked::default()).expect("installed");
        assert_eq!(code, 0, "{said}");
        assert!(said.contains("Active. Next look: Thu 2026-12-24 11:13:00\n") && said.contains("--at-boot"), "{said}");
        assert!(sys.was_asked("systemctl --user enable --now code-arena-schedules.timer"));
        assert!(!sys.was_asked("enable-linger"), "never unasked");
        let units = units(home.path());
        let service = std::fs::read_to_string(units.join(SERVICE)).expect("service");
        assert!(service.contains("ExecStart=\"/opt/a %%b/$c/code-arena\" schedule due"), "{service}");
        assert!(t.words().is_some_and(|w| w.contains("once you have logged in")));
        assert!(t.found().contains("active, next look Thu"));
        let (said, code) = t.uninstall().expect("taken away");
        assert_eq!((code, units.join(UNIT).exists(), units.join(SERVICE).exists()), (0, false, false), "{said}");
        assert!(sys.was_asked("systemctl --user disable --now code-arena-schedules.timer"));
        assert_eq!(t.uninstall().expect("none").0, "No system timer is installed.");
    }

    #[test]
    fn without_a_session_of_systemds_the_files_are_there_and_the_reason_and_the_command_are_said() {
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(|l: &str, _| if l.starts_with("id") { yes("0") } else { no("Failed to connect to bus") });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Linux, home.path(), &ask);
        let (said, code) = t.install(Path::new("/bin/code-arena"), Asked::default()).expect("said");
        assert_eq!(code, 1);
        assert!(said.contains("Not active: Failed to connect to bus") && said.contains("enable --now"), "{said}");
        assert!(units(home.path()).join(UNIT).exists() && !said.contains("\nActive"));
        assert!(t.words().is_some_and(|w| w.contains("not active (Failed to connect to bus)")));
        // What cannot be stopped is said; the files go all the same.
        let wants = wanted(&units(home.path()));
        std::fs::create_dir_all(wants.parent().expect("parent")).expect("dir");
        std::fs::write(&wants, "").expect("enabled before");
        let (said, code) = t.uninstall().expect("said");
        assert!(code == 1 && said.contains("not stopped") && !units(home.path()).join(UNIT).exists(), "{said}");
    }

    #[test]
    fn a_timer_systemd_does_not_run_is_not_called_active() {
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(|l: &str, n| {
            if l.contains("is-active") {
                Answer { out: "inactive".into(), ..Answer::default() }
            } else {
                good_linux(l, n)
            }
        });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Linux, home.path(), &ask);
        let (said, code) = t.install(Path::new("/bin/code-arena"), Asked::default()).expect("said");
        assert!(code == 1 && said.contains("Not active: systemd says it is inactive"), "{said}");
    }

    #[test]
    fn from_the_start_of_the_computer_only_where_asked_and_its_refusal_is_said() {
        let home = tempfile::tempdir().expect("home");
        let asked = Asked::of(&["--at-boot"]).expect("known");
        let sys = Fake::new(good_linux);
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let (said, code) = timer(Os::Linux, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
        assert!(code == 0 && said.contains("before you log in") && sys.was_asked("loginctl enable-linger"), "{said}");
        let sys =
            Fake::new(|l: &str, n| if l.contains("enable-linger") { no("Access denied") } else { good_linux(l, n) });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let (said, code) = timer(Os::Linux, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
        assert!(code == 1 && said.contains("Access denied") && said.contains("Active."), "{said}");
        let (said, code) = timer(Os::Mac, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
        assert!(code == 2 && said.contains("Nothing was set up") && !plist(home.path()).exists(), "{said}");
    }

    #[test]
    fn only_the_files_starts_nothing_on_any_system() {
        assert_eq!(Asked::of(&["--now"]), None);
        let asked = Asked::of(&["--files-only"]).expect("known");
        for os in [Os::Linux, Os::Mac, Os::Windows] {
            let home = tempfile::tempdir().expect("home");
            let sys = Fake::new(|_: &str, _| yes("501"));
            let ask = |p: &str, a: &[&str]| sys.ask(p, a);
            let (said, code) = timer(os, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
            assert!(code == 0 && said.contains("Nothing was started. Start it: "), "{said}");
            assert!(sys.asked.borrow().iter().all(|l| l.starts_with("id")), "{os:?}");
            assert!(!said.contains("enable-linger"), "{said}");
        }
        // What was asked for the start of the computer is not done, and not passed over.
        let asked = Asked::of(&["--files-only", "--at-boot"]).expect("known");
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(good_linux);
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let (said, code) = timer(Os::Linux, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
        assert!(code == 0 && said.contains("code-arena-schedules.timer && loginctl enable-linger\n"), "{said}");
        assert!(sys.asked.borrow().is_empty());
        // Nor where the timer could not be started.
        let sys = Fake::new(|_: &str, _| no("Failed to connect to bus"));
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let asked = Asked::of(&["--at-boot"]).expect("known");
        let (said, code) = timer(Os::Linux, home.path(), &ask).install(Path::new("/b"), asked).expect("said");
        assert!(code == 1 && said.ends_with("&& loginctl enable-linger"), "{said}");
    }

    #[test]
    fn on_macos_one_loaded_before_is_taken_out_and_launchd_is_asked_again_when_it_is_slow() {
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(|l: &str, n| match l {
            "id -u" => yes("501"),
            l if l.starts_with("launchctl bootstrap") && n < 2 => no("Bootstrap failed: 5: Input/output error"),
            _ => yes(""),
        });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Mac, home.path(), &ask);
        let (said, code) = t.install(Path::new("/Apps/A&B/code-arena"), Asked::default()).expect("said");
        assert!(code == 0 && said.contains("Active. Next look: within 5 minutes"), "{said}");
        assert!(sys.was_asked("launchctl bootout gui/501/dev.code-arena.schedules") && !sys.was_asked("load -w"));
        let file = std::fs::read_to_string(plist(home.path())).expect("plist");
        assert!(file.contains("/Apps/A&amp;B/code-arena</string>") && file.contains("<integer>300</integer>"));
        assert_eq!(t.uninstall().expect("gone").1, 0);
        assert!(!plist(home.path()).exists());
        // Refused, by the old word too: the exact error.
        let sys = Fake::new(|l: &str, _| if l == "id -u" { yes("501") } else { no("Could not find domain") });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let (said, code) = timer(Os::Mac, home.path(), &ask).install(Path::new("/b"), Asked::default()).expect("said");
        assert!(code == 1 && said.contains("Not active: Could not find domain") && sys.was_asked("load -w"), "{said}");
    }

    #[test]
    fn the_windows_task_looks_on_battery_after_a_missed_time_and_once_at_a_time() {
        let xml = task("C:\\A & B\\code-arena.exe", "pc\\sam");
        for must in [
            "<Interval>PT5M</Interval>",
            "<LogonTrigger><Enabled>true</Enabled><UserId>pc\\sam</UserId></LogonTrigger>",
            "<StartWhenAvailable>true</StartWhenAvailable>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<RunLevel>LeastPrivilege</RunLevel>",
            "<Command>C:\\A &amp; B\\code-arena.exe</Command><Arguments>schedule due</Arguments>",
        ] {
            assert!(xml.contains(must), "{must} in {xml}");
        }
        // Without the person's name there is no trigger for everybody's login.
        assert!(!task("c", "").contains("LogonTrigger"));
        let home = tempfile::tempdir().expect("home");
        let there = std::cell::Cell::new(false);
        let sys = Fake::new(|l: &str, _| match l {
            l if l.starts_with("schtasks /Create") => {
                let file = l.split("/XML ").nth(1).expect("a file");
                assert_eq!(std::fs::read(file).expect("written")[..2], [0xFF, 0xFE], "UTF-16, as it says it is");
                there.set(true);
                yes("")
            }
            l if l.starts_with("schtasks /Delete") => {
                there.set(false);
                yes("")
            }
            _ if there.get() => yes(
                "\"\\Code Arena schedules\",\"N/A\",\"Ready\"\n\"\\Code Arena schedules\",\"12/24/2026 11:13:00 AM\",\"Ready\"",
            ),
            _ => no("ERROR: The system cannot find the file specified."),
        });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Windows, home.path(), &ask);
        let (said, code) = t.install(Path::new("C:\\code-arena.exe"), Asked::default()).expect("said");
        assert!(code == 0 && said.contains("Active. Next look: 12/24/2026 11:13:00 AM"), "{said}");
        assert_eq!(t.uninstall().expect("gone").1, 0);
        assert_eq!(t.state(), State::Absent);
    }

    #[test]
    fn where_windows_refuses_a_task_at_the_login_it_is_set_up_without() {
        let home = tempfile::tempdir().expect("home");
        let sys = Fake::new(|l: &str, _| {
            let Some(file) = l.strip_prefix("schtasks /Create").and_then(|l| l.split("/XML ").nth(1)) else {
                return yes("\"\\Code Arena schedules\",\"24.12.2026 11:13:00\",\"Bereit\"");
            };
            let units: Vec<u16> =
                std::fs::read(file).expect("written").chunks(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            if String::from_utf16_lossy(&units).contains("LogonTrigger") {
                no("ERROR: Access is denied.")
            } else {
                yes("")
            }
        });
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Windows, home.path(), &ask);
        let (said, code) = t.install(Path::new("C:\\code-arena.exe"), Asked::default()).expect("said");
        assert!(code == 0 && said.contains("Active. Next look: 24.12.2026 11:13:00"), "{said}");
        // One refused both times is said, in the system's words.
        let sys = Fake::new(|_: &str, _| no("ERROR: Access is denied."));
        let ask = |p: &str, a: &[&str]| sys.ask(p, a);
        let t = timer(Os::Windows, home.path(), &ask);
        let (said, code) = t.install(Path::new("C:\\code-arena.exe"), Asked::default()).expect("said");
        assert!(code == 1 && said.contains("Not active: ERROR: Access is denied."), "{said}");
    }

    #[test]
    fn the_next_look_is_read_only_where_there_is_one() {
        assert_eq!(next_of("Thu 2026-12-24 11:13:00 CET 4min left").as_deref(), Some("Thu 2026-12-24 11:13:00"));
        assert_eq!(next_of("- - Thu 2026-12-24 11:08:00 +0330 1s ago"), None);
        assert_eq!(next_of("n/a n/a n/a"), None);
        assert_eq!(next_of(""), None);
    }
}
