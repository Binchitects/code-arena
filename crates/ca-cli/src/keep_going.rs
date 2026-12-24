//! `-p --keep-going`: a run whose program died (killed, crashed, the machine went down) is started again from its
//! session, at most [`AGAIN`] times, with a longer pause before each.
//!
//! The command itself is a small parent ([`supervise`]): it writes down what was asked (`keep_going/record.rs`),
//! starts the run as a process of its own ([`child`]) and waits for it. A run that ends as a run ends (it finished,
//! failed, reached a limit, needs a decision, was stopped) says so in its record, and that is the end. One that is
//! gone without a word died: it is started again as the session it left, told which of its calls gave no result
//! (`session::cut_off`), and its steps, time and money go on counting where they stood.
//!
//! A machine that goes down takes the parent too. `code-arena schedule due`, which the system's timer calls where the
//! person set one (`code-arena schedule install`), finds such a run and gives it a parent again ([`dead`]). Without a
//! timer nothing starts it, and the session waits to be gone on with by the person.
//!
//! Two copies never work at once: the run holds a lock while it lives, whatever became of its parent, and nobody
//! starts it while that lock is held. A session the person opened since, or has open, is theirs: the run is let go.
//!
//! A terminal that is closed ends neither of them (`keep_going/terminal.rs`): they work on, and what they say goes to
//! the run's log.
//!
//! Ctrl+C reaches parent and run alike, since both are of the terminal's process group (on Windows, its console); the
//! parent waits for the run to end, passes the request on where it was asked alone, and ends what does not listen.

pub mod record;
mod terminal;

#[cfg(unix)]
pub use terminal::outlived;

use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use anyhow::Context as _;

use crate::app::App;
use crate::run::{self, OutputFormat, RunArgs};
use crate::stream_json;
use record::{Kept, Record};

/// How many times a run that died is started again.
pub const AGAIN: u32 = 3;

/// The pause before each start again, in milliseconds: something that fails the same way each time is not asked
/// again and again at once.
const PAUSES: [u64; AGAIN as usize] = [2_000, 15_000, 60_000];

/// How often the parent looks at what does not tell it: a lock, the request to stop.
const LOOK: Duration = Duration::from_millis(300);

/// A run asked to stop, by Ctrl+C or otherwise, has this long to end (it may tell its MCP servers and send a notice).
const STOPS_IN: Duration = Duration::from_secs(15);

/// After Ctrl+C at the terminal, which the run hears by itself, the parent passes it on when it has not ended by then.
const HEARD_IN: Duration = Duration::from_millis(700);

/// A run holds its own time limit; one that is this much past it hangs, and is ended.
const PAST_LIMIT: Duration = Duration::from_secs(60);

const TERM: i32 = 15;
#[cfg(unix)]
const QUIT: i32 = 3;

/// Whether an exit code is that of a request to stop which a machine that goes down makes too: a TERM, or the HUP of
/// a terminal that is closed with everything else.
fn as_the_machine_asks(code: i32) -> bool {
    matches!(code - 128, TERM | HUP)
}

const HUP: i32 = 1;

/// Whether a run that ends with this code was interrupted rather than stopped by the person, so that its record stays
/// and it is taken up again. A HUP is a window closed, a connection dropped or a session ended; so is a TERM that comes
/// with one. Any other TERM is a person's stop only where it can be told from the machine's: on Linux, while the service
/// manager does not say that it stops.
/// Ctrl+C, Ctrl+\ and `schedule stop` are the person's stop everywhere.
pub async fn only_interrupted(code: i32) -> bool {
    as_the_machine_asks(code)
        && (code == 128 + HUP || terminal::gone_lately() || !cfg!(target_os = "linux") || going_down().await)
}

/// The pause before start number `n + 1`, after `n` starts. The variable is for the tests, which do not wait.
fn pause(n: u32) -> Duration {
    let set = std::env::var("CODE_ARENA_KEEP_GOING_PAUSE_MS").ok().and_then(|v| v.parse().ok());
    let nth = PAUSES[(n.max(1) as usize - 1).min(PAUSES.len() - 1)];
    Duration::from_millis(set.unwrap_or(nth))
}

/// `-p … --keep-going`: the run written down and kept going until it ends.
pub async fn start(app: &App, mut args: RunArgs) -> anyhow::Result<i32> {
    // Pinned: CODE_ARENA_MODE may ask for less than the settings do, and the system's timer does not have it.
    args.mode = args.mode.or_else(|| app.settings.string(&ca_settings::schema::MODE));
    let asked = record::Asked::of(args)?;
    let (dir, record) = Record::new(&app.paths.data, asked)?;
    let lock = record::run_lock(&dir)?.context("another process took the run's folder")?;
    // Said before the work starts: whether anything would take it up after a restart of the computer.
    if let Some(words) = crate::schedules::timer_words(app.home.as_deref()) {
        say(app, &record, &words);
    }
    if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        say(app, &record, &terminal::words(&record.id, &log_of(&dir)));
    }
    let done = match record.write(&dir) {
        Ok(()) => supervise(app, &dir, record, lock, false).await,
        Err(e) => Err(e),
    };
    // The person is told that it failed: the system's timer must not take it up behind their back.
    if done.is_err() {
        forget(&dir);
    }
    done
}

/// `--take-up DIR`, which `code-arena schedule due` starts: the parent of a run whose parent is gone. Nothing when
/// another process has it by now.
pub async fn take_up(app: &App, dir: &Path) -> anyhow::Result<i32> {
    let Some(lock) = record::run_lock(dir)? else { return Ok(0) };
    let Some(record) = Record::read(dir) else { return Ok(0) };
    crate::bench::set(record.asked.benchmark);
    supervise(app, dir, record, lock, true).await
}

/// `--kept-run DIR`: the run itself, one start of it.
pub async fn child(app: &mut App, dir: &Path) -> anyhow::Result<i32> {
    terminal::outlive(&log_of(dir));
    let (kept, args) = Kept::begin(dir)?;
    if let Ok(store) = crate::session::open_store(app) {
        // Looked at by the parent too, but this program took a moment to start: its parent looks again, and says it.
        if record::taken_by_another(&store, kept.before()).is_some() {
            return Ok(1);
        }
        kept.prepares(&store);
    }
    // A run whose parent is gone hears the person's `schedule stop` too.
    let asked = async {
        while !record::stop_file(dir).exists() {
            tokio::time::sleep(LOOK).await;
        }
    };
    let result = tokio::select! {
        r = run::run_once(app, args) => r,
        () = asked => {
            kept.ends(128 + TERM);
            return Ok(128 + TERM);
        }
    };
    // One more start may do better, so it is no failure to report as the run's: its parent does, in the end.
    if let Err(e) = &result
        && kept.may_yet()
    {
        app.ui.say(&format!("The run could not go on yet: {}", crate::format_error(e)));
        return Ok(1);
    }
    result
}

/// How the parent's wait for something ended.
enum Waited<T> {
    Came(T),
    /// Asked to stop, by this signal (on Windows, Ctrl+C taken as one) or by the person's `schedule stop`.
    Asked(i32),
}

/// What asks the parent to stop.
struct Asks {
    signals: Option<tokio::sync::mpsc::UnboundedReceiver<i32>>,
    /// Ctrl+\ at the terminal ends the run without a word: that is the person's stop too, and no crash.
    #[cfg(unix)]
    quit: Option<tokio::signal::unix::Signal>,
    dir: PathBuf,
}

impl Asks {
    fn listen(dir: &Path) -> Asks {
        Asks {
            signals: run::stop_signals().ok(),
            #[cfg(unix)]
            quit: tokio::signal::unix::signal(tokio::signal::unix::SignalKind::quit()).ok(),
            dir: dir.to_path_buf(),
        }
    }

    async fn asked(&mut self) -> i32 {
        loop {
            let signal = async {
                match self.signals.as_mut() {
                    Some(s) => s.recv().await,
                    None => None,
                }
            };
            #[cfg(unix)]
            let quit = async {
                match self.quit.as_mut() {
                    Some(q) => q.recv().await.map(|()| QUIT),
                    None => None,
                }
            };
            #[cfg(not(unix))]
            let quit = std::future::ready(None::<i32>);
            tokio::select! {
                Some(sig) = signal => return sig,
                Some(sig) = quit => return sig,
                () = tokio::time::sleep(LOOK) => {
                    if record::stop_file(&self.dir).exists() {
                        return TERM;
                    }
                }
            }
        }
    }

    async fn unless<T>(&mut self, f: impl Future<Output = T>) -> Waited<T> {
        tokio::select! {
            v = f => Waited::Came(v),
            sig = self.asked() => Waited::Asked(sig),
        }
    }
}

/// Whether the machine is going down, which ends every program with a TERM as a person who stops one does. Told on
/// Linux, by its service manager; elsewhere it cannot be told ([`only_interrupted`]).
pub async fn going_down() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    // The person's own service manager stops as they log out, while the system runs on.
    stopping(&["is-system-running"]).await || stopping(&["--user", "is-system-running"]).await
}

async fn stopping(args: &[&str]) -> bool {
    let mut asks = tokio::process::Command::new("systemctl");
    asks.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    asks.kill_on_drop(true);
    let said = tokio::time::timeout(Duration::from_secs(2), asks.output()).await;
    said.is_ok_and(|o| o.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "stopping"))
}

/// The run's record taken away: nothing starts it again. (The locks' files may be held open still, on Windows, by a
/// process that ends: what is left of the folder is removed by a later [`dead`].)
fn forget(dir: &Path) {
    let _ = std::fs::remove_file(dir.join("run.json"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The run's session as the list of all sessions shows it from its first death on: a run at work, which it is still
/// between two starts and until a start has the session open itself. Not one that was interrupted.
struct Shown(String);

impl Shown {
    fn of(app: &App, record: &Record) -> Option<Shown> {
        let session = record.carried.session.clone()?;
        let store = crate::session::open_store(app).ok()?.file()?;
        ca_session::live::set_face(crate::overview::face::RUN);
        ca_session::live::open(&ca_session::live::folder(&store), &session);
        ca_session::live::working(&session, true);
        Some(Shown(session))
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        ca_session::live::close(&self.0);
    }
}

/// What is said of the run by its parent: on stderr, and as a notice line where the output is lines of events.
fn say(app: &App, record: &Record, text: &str) {
    app.ui.say(&app.ui.yellow(text));
    if record.asked.output == OutputFormat::StreamJson {
        stream_json::say(stream_json::Kind::Notice, serde_json::json!({"text": text}));
    }
}

/// The run started until it ends, its lock held. `found`: it was found dead, by the system's timer.
async fn supervise(
    app: &App,
    dir: &Path,
    mut record: Record,
    lock: crate::schedules::Claim,
    found: bool,
) -> anyhow::Result<i32> {
    terminal::outlive(&log_of(dir));
    let mut asks = Asks::listen(dir);
    let exe = std::env::current_exe().context("this program's own path")?;
    let took = Instant::now();
    // How the last start died, in words.
    let mut how = String::from("its program is gone");
    let mut died = found.then(Instant::now);
    // How long it had worked when its last start ended, as far as this process saw it.
    let mut worked = 0;
    let mut shown: Option<Shown> = None;
    let done = loop {
        // A start whose parent died works on: it is waited for, never doubled.
        let free = asks
            .unless(async {
                while matches!(record::child_lock(dir), Ok(None)) {
                    tokio::time::sleep(LOOK).await;
                }
            })
            .await;
        if let Waited::Asked(sig) = free {
            // That start is no child of this process, and is not signalled. The person's stop it hears by itself; a
            // stop of this process alone leaves it to its work.
            if !record::stop_file(dir).exists() {
                return Ok(128 + sig);
            }
            let ends = async {
                while matches!(record::child_lock(dir), Ok(None)) {
                    tokio::time::sleep(LOOK).await;
                }
            };
            let _ = tokio::time::timeout(STOPS_IN, ends).await;
            break Done::Stopped(sig);
        }
        if let Some(code) = record.take_in(dir).ended {
            break Done::Ended(code);
        }
        // The time is known here to the moment, and to the last beat in the run's own word.
        record.carried.ran_ms = record.carried.ran_ms.max(worked);
        if record.starts > 0 {
            if let Some(why) = taken(app, &record) {
                break Done::LetGo(why);
            }
            if record.starts > AGAIN {
                break Done::GivenUp(how);
            }
            shown = shown.or_else(|| Shown::of(app, &record));
            let wait = pause(record.starts);
            let again = record.starts;
            let session = record.carried.session.clone().map(|s| format!(" (session {s})")).unwrap_or_default();
            say(
                app,
                &record,
                &format!(
                    "The run died ({how}): it is started again from where it stood in {} s, {again} of at most {AGAIN} times{session}.",
                    wait.as_secs_f64().ceil() as u64
                ),
            );
            if let Waited::Asked(sig) = asks.unless(tokio::time::sleep(wait)).await {
                break Done::Stopped(sig);
            }
            // A start whose parent died as it began it may have been too young to hold its lock before the pause.
            if matches!(record::child_lock(dir), Ok(None)) {
                continue;
            }
            // Looked at again after the pause, in which the person may have opened it.
            if let Some(why) = taken(app, &record) {
                break Done::LetGo(why);
            }
            // The pause is time the person waits: it counts toward the limit.
            if let Some(d) = died.take() {
                record.carried.ran_ms += d.elapsed().as_millis() as u64;
            }
        }
        record.starts += 1;
        // Before it starts: a parent that dies now leaves a record that counts it.
        record.write(dir)?;
        let before = record.carried.ran_ms;
        let mut child = tokio::process::Command::new(&exe)
            .args(["-p", "-", "--output", output_word(record.asked.output), "--kept-run"])
            .arg(dir)
            .stdin(std::process::Stdio::null())
            .spawn()
            .context("the run could not be started")?;
        let began = Instant::now();
        let limit = record
            .asked
            .max_seconds
            .map(|s| Duration::from_secs(s).saturating_sub(Duration::from_millis(before)).saturating_add(PAST_LIMIT));
        let late = async {
            match limit {
                Some(l) => tokio::time::sleep(l).await,
                None => std::future::pending().await,
            }
        };
        let status = tokio::select! {
            s = child.wait() => s,
            () = late => {
                end(&mut child).await;
                break Done::Late;
            }
            sig = asks.asked() => {
                let code = stopped(&mut child, sig).await;
                // It may have ended by itself as it was asked.
                break match record.take_in(dir).ended.or(code) {
                    Some(code) => Done::Ended(code),
                    None => Done::Stopped(sig),
                };
            }
        };
        let status = status.context("the run could not be waited for")?;
        if let Some(sig) = ended_by_the_person(&status) {
            break match record.take_in(dir).ended {
                Some(code) => Done::Ended(code),
                None => Done::Stopped(sig),
            };
        }
        how = words(&status);
        died = Some(Instant::now());
        worked = before + began.elapsed().as_millis() as u64;
    };
    drop(shown);
    // The machine goes down: what it takes with it is left to be found when it is up again.
    let code = match done {
        Done::Stopped(sig) => 128 + sig,
        Done::Ended(code) => code,
        _ => 0,
    };
    if !record::stop_file(dir).exists() && only_interrupted(code).await {
        return Ok(code);
    }
    let code = close(app, dir, &record, done, took.elapsed(), &mut asks).await;
    drop(lock);
    forget(dir);
    Ok(code)
}

/// How a run that was kept going came to its end.
#[derive(Debug, PartialEq)]
enum Done {
    /// As a run ends: it said its result itself.
    Ended(i32),
    Stopped(i32),
    /// It hung past its limit in time.
    Late,
    /// It died each time.
    GivenUp(String),
    LetGo(&'static str),
}

/// What is said at the end where the run could not say it, and the exit code.
async fn close(app: &App, dir: &Path, record: &Record, done: Done, took: Duration, asks: &mut Asks) -> i32 {
    let output = record.asked.output;
    let session = record.carried.session.as_deref();
    let (code, reason, said) = match done {
        Done::Ended(code) => {
            // It died after its work, before it could say what that came to.
            if let Some(result) = record.unsaid(dir) {
                run::print_body(&result);
            }
            return code;
        }
        Done::Stopped(sig) => return 128 + sig,
        Done::Late => {
            let limit = record.asked.max_seconds.unwrap_or_default();
            (run::LIMIT, "max_seconds", format!("the run was ended after {limit} seconds (--max-seconds)"))
        }
        Done::GivenUp(how) => (
            1,
            "crashed",
            format!(
                "The run died {} times ({how} the last time) and is not started again. What it did is in its session{}: --resume goes on with it.",
                record.starts,
                session.map(|s| format!(" {s}")).unwrap_or_default()
            ),
        ),
        Done::LetGo(why) => (1, "crashed", format!("The run died and is not started again: {why}.")),
    };
    if output == OutputFormat::Text {
        app.ui.say(&app.ui.red(&said));
    } else {
        let (prices, _) = crate::cost::prices(&app.settings);
        run::print_end(output, &said, session, &record.carried, reason, prices);
    }
    crate::log::line(&said);
    if record.asked.notice {
        let sender = crate::push::Sender::of(&app.settings, &app.paths.config, &record.asked.folder, false);
        let stop = async {
            asks.asked().await;
        };
        let _ = crate::push::tell_last_unless(sender, Some(crate::push::What::Failed), took, stop).await;
    }
    code
}

fn output_word(o: OutputFormat) -> &'static str {
    match o {
        OutputFormat::Text => "text",
        OutputFormat::Json => "json",
        OutputFormat::StreamJson => "stream-json",
    }
}

/// Why the run may not go on in its session (`record::taken_by_another`). A store that cannot be opened now says
/// nothing: the start will say it.
fn taken(app: &App, record: &Record) -> Option<&'static str> {
    let store = crate::session::open_store(app).ok()?;
    record::taken_by_another(&store, &record.carried)
}

/// The run asked to stop with the parent: its exit code, or none when it had to be ended.
async fn stopped(child: &mut tokio::process::Child, sig: i32) -> Option<i32> {
    // Ctrl+C reached it by itself, as did a signal sent to the whole group; a second one would only cut short what it
    // does as it ends.
    if let Ok(done) = tokio::time::timeout(HEARD_IN, child.wait()).await {
        return done.ok().and_then(|s| s.code());
    }
    #[cfg(unix)]
    if let (Some(pid), Ok(sig)) =
        (child.id().and_then(|p| i32::try_from(p).ok()), nix::sys::signal::Signal::try_from(sig))
    {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), sig);
    }
    #[cfg(not(unix))]
    let _ = sig;
    if let Ok(done) = tokio::time::timeout(STOPS_IN, child.wait()).await {
        return done.ok().and_then(|s| s.code());
    }
    end(child).await;
    None
}

/// A run that does not listen ended, on Windows with what it started (elsewhere its commands are groups of their own).
async fn end(child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let _ = tokio::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    let _ = child.kill().await;
}

/// The signal of a run that a request to stop ended before it could listen for one (it was just starting), or that
/// ended on one without a word because the machine goes down ([`child`]).
fn ended_by_the_person(s: &ExitStatus) -> Option<i32> {
    if let Some(code) = s.code().filter(|c| as_the_machine_asks(*c)) {
        return Some(code - 128);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        // A terminal closed as it was just starting, before it could outlive that, is no stop: it starts again.
        s.signal().filter(|n| matches!(*n, 2 | QUIT | TERM) || (*n == HUP && !outlived()))
    }
    #[cfg(not(unix))]
    {
        // How Windows says that Ctrl+C ended it (STATUS_CONTROL_C_EXIT).
        (s.code() == Some(0xC000_013A_u32 as i32)).then_some(2)
    }
}

/// How a start died, in words.
fn words(s: &ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(n) = s.signal() {
            let name = nix::sys::signal::Signal::try_from(n).map_or_else(|_| n.to_string(), |s| s.as_str().to_string());
            return format!("ended by the signal {name}");
        }
    }
    match s.code() {
        Some(c) => format!("exit code {c}"),
        None => "ended from outside".into(),
    }
}

/// A run that is kept going, as `code-arena schedule list` shows it.
pub struct Going {
    pub record: Record,
    pub dir: PathBuf,
    /// Its parent or the run itself is at work.
    pub alive: bool,
}

/// Both locks of a run nobody is at, held as long as they are kept. None: its parent or the run itself is at work.
fn nobody_at(dir: &Path) -> Option<[crate::schedules::Claim; 2]> {
    let parent = record::run_lock(dir).ok()??;
    Some([parent, record::child_lock(dir).ok()??])
}

/// The runs that are kept going on this machine, and those that died with their parent. What is left of ended ones
/// is removed.
pub fn all(data: &Path) -> Vec<Going> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(record::root(data)).into_iter().flatten().flatten() {
        let dir = e.path();
        if !dir.is_dir() {
            continue;
        }
        match Record::read(&dir) {
            Some(record) => {
                let nobody = nobody_at(&dir);
                // One that ended after its parent died, with nothing left to say: its record (the prompt is in it) goes.
                let alive = nobody.is_none();
                if !alive && record.clone().take_in(&dir).ended.is_some() && record.unsaid(&dir).is_none() {
                    // Let go first: Windows removes no file that is held open.
                    drop(nobody);
                    forget(&dir);
                    continue;
                }
                found.push(Going { record, dir, alive });
            }
            // One just made has no record for a moment.
            None if e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(3600))) =>
            {
                let _ = std::fs::remove_dir_all(&dir);
            }
            None => {}
        }
    }
    found.sort_by(|a, b| a.record.id.cmp(&b.record.id));
    found
}

/// The runs that died with their parent, each to be given one (`-p --take-up DIR`).
pub fn dead(data: &Path) -> Vec<Going> {
    all(data).into_iter().filter(|g| !g.alive).collect()
}

/// Where the output of a run found dead goes, or of one whose terminal was closed, since nobody holds that terminal.
pub fn log_file(g: &Going) -> PathBuf {
    log_of(&g.dir)
}

fn log_of(dir: &Path) -> PathBuf {
    dir.with_extension("log")
}

/// A run's log, to be added to. The logs of the last ones are kept, and of those that are not over.
fn open_log(log: &Path) -> anyhow::Result<std::fs::File> {
    let mut old: Vec<PathBuf> = std::fs::read_dir(log.parent().unwrap_or(log))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != log && p.extension().is_some_and(|x| x == "log") && !p.with_extension("").exists())
        .collect();
    old.sort();
    for f in &old[..old.len().saturating_sub(KEEP_LOGS)] {
        let _ = std::fs::remove_file(f);
    }
    let mut open = std::fs::OpenOptions::new();
    open.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(log).with_context(|| format!("{}", log.display()))
}

/// A parent for a run found dead, its output added to its log.
pub fn give_parent(g: &Going, exe: &Path) -> anyhow::Result<std::process::Child> {
    let out = open_log(&log_file(g))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["-p", "-", "--take-up"]).arg(&g.dir);
    cmd.stdin(std::process::Stdio::null()).stderr(out.try_clone()?).stdout(out);
    crate::schedules::own_group(&mut cmd);
    cmd.spawn().context("the run's parent could not be started")
}

const KEEP_LOGS: usize = 20;

/// Whether a word is the id of such a run.
pub fn is_id(word: &str) -> bool {
    word.starts_with("run-") && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `code-arena schedule stop ID`: the run asked to stop, or, dead, not to be started again. What to say; none when no
/// run has that id.
pub fn stop(data: &Path, id: &str) -> Option<String> {
    let g = all(data).into_iter().find(|g| g.record.id == id)?;
    // With its locks held, so that a timer does not begin it as it is taken away.
    if let Some(_held) = nobody_at(&g.dir) {
        forget(&g.dir);
        return Some(format!("{id} is not started again."));
    }
    match std::fs::write(record::stop_file(&g.dir), "") {
        Ok(()) => Some(format!("{id} was asked to stop.")),
        Err(e) => Some(format!("{id} could not be asked to stop: {e}")),
    }
}

/// Waits until a run that was asked to stop is over, `most` at most: whether it is.
pub fn over_within(data: &Path, id: &str, most: Duration) -> bool {
    // As `forget` leaves it: without its record, whatever else of its folder is held open still.
    let record = record::root(data).join(id).join("run.json");
    let by = Instant::now() + most;
    while record.exists() {
        if Instant::now() > by {
            return false;
        }
        std::thread::sleep(LOOK);
    }
    true
}

/// How it stands, in words.
pub fn state_words(g: &Going) -> String {
    if g.alive && record::stop_file(&g.dir).exists() {
        return "was asked to stop".into();
    }
    match (g.alive, g.record.starts) {
        (true, 0 | 1) => "runs".to_string(),
        (true, n) => format!("runs, started {n} times"),
        (false, _) => "died; the next `code-arena schedule due` starts it again".to_string(),
    }
}

/// The line of it in `code-arena schedule list`.
pub fn line(g: &Going) -> String {
    let what: String = g.record.asked.prompt.lines().next().unwrap_or("").chars().take(60).collect();
    let stands = state_words(g);
    let session = g.record.carried.session.as_deref().map(|s| format!(", session {s}")).unwrap_or_default();
    format!("{} (kept going: {stands}{session}, {}) {what}", g.record.id, g.record.asked.folder.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logs_of_the_last_runs_are_kept_and_that_of_one_still_at_work() {
        let d = tempfile::tempdir().expect("dir");
        for n in 10..40 {
            std::fs::write(d.path().join(format!("run-{n}.log")), "x").expect("log");
        }
        std::fs::create_dir(d.path().join("run-10")).expect("at work");
        open_log(&d.path().join("run-40.log")).expect("opened");
        let there = |n: u32| d.path().join(format!("run-{n}.log")).exists();
        assert!(there(10) && there(40) && there(39) && !there(11), "{:?}", std::fs::read_dir(d.path()));
        assert_eq!((11..40).filter(|n| there(*n)).count(), KEEP_LOGS);
    }

    #[test]
    fn each_pause_is_longer_than_the_one_before_and_there_is_one_for_every_start_again() {
        assert!(PAUSES.windows(2).all(|p| p[0] < p[1]));
        assert_eq!(PAUSES.len(), AGAIN as usize);
    }
}
