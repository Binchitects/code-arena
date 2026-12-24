//! The backup made by itself: `code-arena backup --to FOLDER [--every DAYS]` turns it on. It is looked at when a chat
//! or an IDE starts and every hour while it is open, and at each `schedule due`; whoever finds it due makes it, one
//! process at a time, and keeps in the data folder's `backups.json` how it went.
//!
//! It writes only where the file [`MARKER`] is, which turning it on puts there: the folder a drive is seen in is there
//! without the drive too, and would fill the system's own disk. A folder without it is not there now, and is looked for
//! again at the next look. Of what is in the folder only this computer's own backups are ever removed, by their exact
//! names, past the newest [`KEEP`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};
use ca_settings::{Env, Settings, schema};
use serde::{Deserialize, Serialize};

use super::{Copies, copied_whole};
use crate::app::App;
use crate::schedules::{asked, claim_file, now};
use crate::session::Notices;

/// The file that says a folder is meant for these backups.
const MARKER: &str = ".code-arena-backups";
/// How many of this computer's are kept.
const KEEP: usize = 5;
const DAY: i64 = 86_400;
/// How long an open chat or window waits between two looks.
const LOOK_EVERY: Duration = Duration::from_secs(3600);
/// One that failed is tried again at the next look; from its second failure on, not before this long after.
const AGAIN_AFTER: i64 = 3600;
/// How long `schedule due` waits for a copy: it ends then, and the copy with it.
const DUE_WAITS: Duration = Duration::from_secs(600);

/// `code-arena backup`'s own words for it.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct Args {
    /// Make a backup by itself every few days, in this folder: best on another drive. The first is made now.
    #[arg(long, value_name = "FOLDER", conflicts_with_all = ["file", "with_secrets", "off", "status"])]
    pub to: Option<PathBuf>,
    /// With --to: how many days lie between two (1 to 90; 7 when not given).
    #[arg(long, value_name = "DAYS", requires = "to", value_parser = clap::value_parser!(i64).range(1..=90))]
    pub every: Option<i64>,
    /// Make no more backups by itself. Those made stay.
    #[arg(long, conflicts_with_all = ["file", "with_secrets", "status"])]
    pub off: bool,
    /// The last backup made by itself, when the next is due, and what went wrong.
    #[arg(long, conflicts_with_all = ["file", "with_secrets"])]
    pub status: bool,
}

/// What the person's settings ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Wanted {
    folder: PathBuf,
    every_days: i64,
}

/// `backup.folder` and `backup.everyDays` as the person alone gave them; none: no backup is made by itself.
fn wanted(settings: &Settings) -> Option<Wanted> {
    let folder = settings.persons(&schema::BACKUP_FOLDER);
    let folder = folder.as_str().map(str::trim).filter(|f| !f.is_empty())?;
    let every_days = settings.persons(&schema::BACKUP_EVERY_DAYS).as_i64().unwrap_or(7).clamp(1, 90);
    Some(Wanted { folder: PathBuf::from(folder), every_days })
}

fn settings_of(config: &Path) -> Settings {
    Settings::load(&config.join("settings.json"), None, Env::from_process())
}

/// `backups.json`: how the backups made by themselves went. Times are seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// The folder all this is of: another one begins anew.
    folder: PathBuf,
    since: i64,
    last_good: Option<i64>,
    /// The last good one's file name.
    file: Option<String>,
    last_try: Option<i64>,
    /// How many tries failed since the last good one.
    failed: u32,
    error: Option<String>,
    /// That two were missed has been said.
    told: bool,
}

fn file_of(data: &Path) -> PathBuf {
    data.join("backups.json")
}

fn kept(data: &Path, w: &Wanted, now: i64) -> Kept {
    let read = std::fs::read(file_of(data)).ok().and_then(|b| serde_json::from_slice::<Kept>(&b).ok());
    match read {
        // A clock that was ahead and was set right: what it said would hold the next one back. Not by less than a day:
        // another process that began its look later may have made one just now.
        Some(k) if k.folder == w.folder && k.last_good.unwrap_or(k.since) < now + DAY => k,
        _ => Kept { folder: w.folder.clone(), since: now, ..Kept::default() },
    }
}

impl Kept {
    fn write(&self, data: &Path) {
        let text = serde_json::to_vec_pretty(self).unwrap_or_default();
        if let Err(e) = ca_core::durable::write_private(&file_of(data), &text) {
            crate::log::line(&format!("How the backup went was not kept: {e}"));
        }
    }

    /// When the next one is due: at once where none was made.
    fn next(&self, w: &Wanted) -> i64 {
        self.last_good.map_or(self.since, |t| t + w.every_days * DAY)
    }

    /// Whether it is to be made now.
    fn due(&self, w: &Wanted, now: i64) -> bool {
        let rests = self.failed > 1 && self.last_try.is_some_and(|t| (0..AGAIN_AFTER).contains(&(now - t)));
        self.next(w) <= now && !rests
    }

    /// Two were missed: said by those who look, once.
    fn missed(&self, w: &Wanted, now: i64) -> Option<String> {
        let from = self.last_good.unwrap_or(self.since);
        (now - from >= 2 * w.every_days * DAY).then(|| {
            let last = self.last_good.map_or("None was made yet".to_string(), |t| format!("The last is of {}", day(t)));
            format!(
                "The backup that is to be made every {} was missed twice. {last}. {} (code-arena backup --status)",
                days(w.every_days),
                self.error.as_deref().unwrap_or("No Code Arena was open when it was due.")
            )
        })
    }
}

fn days(n: i64) -> String {
    if n == 1 { "day".into() } else { format!("{n} days") }
}

fn day(t: i64) -> String {
    let t = chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().with_timezone(&chrono::Local);
    t.format("%Y-%m-%d %H:%M").to_string()
}

/// This computer's name as a file name has it: without what a network puts after it.
fn host() -> String {
    #[cfg(unix)]
    let name = nix::unistd::gethostname().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    plain_host(&name)
}

fn plain_host(name: &str) -> String {
    let first = name.split('.').next().unwrap_or_default().to_lowercase();
    let plain: String = first.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(40).collect();
    if plain.is_empty() { "computer".into() } else { plain }
}

fn name_at(host: &str, t: i64) -> String {
    let t = chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().with_timezone(&chrono::Local);
    format!("code-arena-auto-{host}-{}.zip", t.format("%Y%m%d-%H%M%S"))
}

/// When this computer's own backup of that exact name was made, as its name says it; none of any other file.
fn own<'a>(host: &str, name: &'a str) -> Option<&'a str> {
    let at = name.strip_prefix("code-arena-auto-")?.strip_prefix(host)?.strip_prefix('-')?.strip_suffix(".zip")?;
    let digits = |t: &str, n: usize| t.len() == n && t.bytes().all(|b| b.is_ascii_digit());
    at.split_once('-').is_some_and(|(d, t)| digits(d, 8) && digits(t, 6)).then_some(at)
}

/// What a look came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Looked {
    /// None is made by itself.
    Off,
    NotDue,
    /// Another process makes it now.
    Another,
    Made(PathBuf),
    Failed(String),
    /// It cannot be made, for the reason an earlier look found and kept: the folder is not there still. Not said again
    /// (the timer looks every few minutes, and a drive may be away for weeks).
    Still(String),
}

/// Makes the backup when it is due and no other process does.
fn look(config: &Path, data: &Path, now: i64) -> Looked {
    look_by(config, data, now, &copied_whole)
}

fn look_by(config: &Path, data: &Path, now: i64, copies: Copies<'_>) -> Looked {
    let Some(w) = wanted(&settings_of(config)) else { return Looked::Off };
    if !kept(data, &w, now).due(&w, now) {
        return Looked::NotDue;
    }
    let held = std::fs::create_dir_all(data).map_err(Into::into).and_then(|()| claim_file(&data.join("backups.lock")));
    let _held = match held {
        Ok(Some(held)) => held,
        Ok(None) => return Looked::Another,
        Err(e) => return Looked::Failed(format!("{e:#}")),
    };
    // Read again now that it is held: another may have made it since.
    let mut k = kept(data, &w, now);
    if !k.due(&w, now) {
        return Looked::NotDue;
    }
    if !w.folder.join(MARKER).is_file() {
        let why = not_there(&w.folder);
        if k.error.as_ref() == Some(&why) {
            return Looked::Still(why);
        }
        k.error = Some(why.clone());
        k.write(data);
        return Looked::Failed(why);
    }
    // Written first: it stands where the process ends before the copy does.
    (k.last_try, k.failed) = (Some(now), k.failed + 1);
    k.error = Some("The last one was cut off: the program that made it ended first.".into());
    k.write(data);
    let host = host();
    clear_parts(&w.folder, &host);
    let to = w.folder.join(name_at(&host, now));
    match super::backup_by(config, data, &to, false, copies) {
        Ok(_) => {
            prune(&w.folder, &host, &to);
            let file = to.file_name().map(|n| n.to_string_lossy().into_owned());
            Kept { folder: k.folder, since: k.since, last_good: Some(now), file, ..Kept::default() }.write(data);
            Looked::Made(to)
        }
        Err(e) => {
            let why = format!("The last one failed: {e:#}");
            k.error = Some(why.clone());
            k.write(data);
            Looked::Failed(why)
        }
    }
}

fn not_there(folder: &Path) -> String {
    format!(
        "{} is not there now, or is not a folder that code-arena backup --to was given (a drive that is not connected?).",
        folder.display()
    )
}

/// The half copies that this computer's runs left as they were cut off.
fn clear_parts(folder: &Path, host: &str) {
    for name in names(folder) {
        if name.strip_suffix(".part").is_some_and(|n| own(host, n).is_some()) {
            let _ = std::fs::remove_file(folder.join(name));
        }
    }
}

/// All but the newest [`KEEP`] of this computer's removed, by the time in their names; never the one just made.
fn prune(folder: &Path, host: &str, made: &Path) {
    let mut all = names(folder);
    all.retain(|n| own(host, n).is_some() && folder.join(n) != made);
    all.sort();
    for old in all.iter().rev().skip(KEEP - 1) {
        let _ = std::fs::remove_file(folder.join(old));
    }
}

fn names(folder: &Path) -> Vec<String> {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    all.filter_map(|e| e.file_name().into_string().ok()).collect()
}

/// For a chat or an IDE, which stays: looks now and every hour, on a thread of its own that ends with the program. What
/// was missed twice is put into `notices`, once.
pub fn watch(paths: &ca_core::Paths, notices: &Notices) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let (config, data, notices) = (paths.config.clone(), paths.data.clone(), notices.clone());
    ONCE.call_once(move || {
        std::thread::spawn(move || {
            loop {
                if let Some(said) = looked(&config, &data, now())
                    && let Ok(mut n) = notices.lock()
                {
                    n.push((true, said));
                }
                std::thread::sleep(LOOK_EVERY);
            }
        });
    });
}

/// One look of [`watch`]: what is to be said of it.
fn looked(config: &Path, data: &Path, now: i64) -> Option<String> {
    match look(config, data, now) {
        Looked::Made(to) => crate::log::line(&format!("Backed up to {}", to.display())),
        Looked::Failed(why) => crate::log::line(&format!("No backup was made. {why}")),
        Looked::Off | Looked::NotDue | Looked::Another | Looked::Still(_) => {}
    }
    let w = wanted(&settings_of(config))?;
    kept(data, &w, now).missed(&w, now)?;
    let _held = claim_file(&data.join("backups.lock")).ok().flatten()?;
    let mut k = kept(data, &w, now);
    let said = k.missed(&w, now).filter(|_| !k.told)?;
    k.told = true;
    k.write(data);
    Some(said)
}

/// For `schedule due`, which ends: looks, and waits for a copy [`DUE_WAITS`] at most, less when it is asked to stop.
pub fn at_due(config: &Path, data: &Path) {
    if asked().is_some() {
        return;
    }
    let (c, d) = (config.to_path_buf(), data.to_path_buf());
    waited(move || look(&c, &d, now()), DUE_WAITS, &|| asked().is_some());
}

/// Whether the look ended within `most`. What it came to is printed.
fn waited(look: impl FnOnce() -> Looked + Send + 'static, most: Duration, stop: &dyn Fn() -> bool) -> bool {
    use std::sync::mpsc::RecvTimeoutError::Timeout;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(look()));
    let by = std::time::Instant::now() + most;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Looked::Made(to)) => println!("Backed up to {}.", to.display()),
            Ok(Looked::Failed(why)) => eprintln!("No backup was made. {why}"),
            Err(Timeout) if !stop() && std::time::Instant::now() < by => continue,
            Err(Timeout) => {
                eprintln!("The backup has not ended in time. It is tried again when it is cut off.");
                return false;
            }
            Ok(_) | Err(_) => {}
        }
        return true;
    }
}

/// `code-arena backup --to`, `--off` and `--status`; none when none of them was given.
pub fn command(app: &App, args: &Args) -> Option<anyhow::Result<()>> {
    let (config, data) = (&app.paths.config, &app.paths.data);
    let done = if let Some(to) = &args.to {
        turn_on(config, data, to, args.every, now()).map(|said| println!("{said}"))
    } else if args.off {
        turn_off(config, data).map(|said| println!("{said}"))
    } else if args.status {
        for line in status(config, data, now()) {
            println!("{line}");
        }
        Ok(())
    } else {
        return None;
    };
    Some(done)
}

fn turn_on(config: &Path, data: &Path, to: &Path, every: Option<i64>, now: i64) -> anyhow::Result<String> {
    let folder = std::path::absolute(to)?;
    if !folder.is_dir() {
        bail!("There is no folder {}: make it first, or connect its drive.", folder.display());
    }
    // As the disk has them: a link into the data folder is in it.
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if real(&folder).starts_with(real(config)) || real(&folder).starts_with(real(data)) {
        bail!("A backup is not kept inside the folders it backs up: name another, best on another drive.");
    }
    let Some(text) = folder.to_str() else {
        bail!("The folder's name is not UTF-8, which a settings file cannot hold.")
    };
    let marker = folder.join(MARKER);
    let words =
        "Code Arena makes its backups in this folder (code-arena backup --to). Without this file it makes none here.\n";
    std::fs::write(&marker, words).with_context(|| format!("{} cannot be written to", folder.display()))?;
    let file = config.join("settings.json");
    ca_settings::settings::keep(&file, schema::BACKUP_FOLDER.key, &text.into())?;
    // Without `--every` it is every 7 days, as the command's help says: not what an earlier `--every` left.
    match every {
        Some(n) => ca_settings::settings::keep(&file, schema::BACKUP_EVERY_DAYS.key, &n.into())?,
        None => ca_settings::settings::forget(&file, schema::BACKUP_EVERY_DAYS.key)?,
    }
    let Some(w) = wanted(&settings_of(config)).filter(|w| w.folder == folder) else {
        bail!("backup.folder is set otherwise by a policy of this computer: the backup stays as it is.");
    };
    // The first now, whatever was tried before: it shows that the folder takes one.
    let _ = std::fs::remove_file(file_of(data));
    let first = match look(config, data, now) {
        Looked::Made(to) => format!("The first is made: {}", to.display()),
        Looked::Failed(why) | Looked::Still(why) => {
            bail!("It is on, but the first was not made; it is tried again. {why}")
        }
        Looked::Off | Looked::NotDue | Looked::Another => "The first is being made by another Code Arena.".to_string(),
    };
    Ok(format!(
        "A backup is made every {} in {}. {first}\nThe newest {KEEP} of this computer are kept there; no other file is \
         touched.\nYour conversations are in them and may hold secrets; keys and tokens are left out. Choose no folder \
         that others can read.\nIt is made while a chat or a window is open, or by the timer of code-arena schedule \
         install. code-arena backup --off ends it.",
        days(w.every_days),
        folder.display()
    ))
}

fn turn_off(config: &Path, data: &Path) -> anyhow::Result<String> {
    let was = wanted(&settings_of(config));
    ca_settings::settings::forget(&config.join("settings.json"), schema::BACKUP_FOLDER.key)?;
    if wanted(&settings_of(config)).is_some() {
        bail!("backup.folder is set by a policy of this computer: the backup stays on.");
    }
    let _ = std::fs::remove_file(file_of(data));
    Ok(match was {
        Some(w) => format!("No more backups are made by themselves. Those in {} stay.", w.folder.display()),
        None => "No backup was made by itself.".into(),
    })
}

/// How it stands, a line each.
fn status(config: &Path, data: &Path, now: i64) -> Vec<String> {
    let Some(w) = wanted(&settings_of(config)) else {
        return vec!["No backup is made by itself (code-arena backup --to FOLDER turns it on).".into()];
    };
    let k = kept(data, &w, now);
    let mut out = vec![format!("A backup is made every {} in {}.", days(w.every_days), w.folder.display())];
    out.push(match (k.last_good, &k.file) {
        (Some(t), Some(f)) => format!("Last: {} ({f})", day(t)),
        _ => "Last: none yet".into(),
    });
    out.push(if k.next(&w) <= now { "Next: due now".into() } else { format!("Next: {}", day(k.next(&w))) });
    out.extend(k.error);
    out
}

/// What `doctor` says of it, and whether something is wrong.
pub fn found(paths: &ca_core::Paths, now: i64) -> (bool, String) {
    let Some(w) = wanted(&settings_of(&paths.config)) else {
        return (false, "backup    none is made by itself (code-arena backup --to FOLDER)".into());
    };
    let k = kept(&paths.data, &w, now);
    if let Some(said) = k.missed(&w, now) {
        return (true, format!("backup    {said}"));
    }
    let last = k.last_good.map_or("none yet".to_string(), day);
    let error = k.error.map(|e| format!(". {e}")).unwrap_or_default();
    (false, format!("backup    every {} in {}, the last: {last}{error}", days(w.every_days), w.folder.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000;

    struct Home {
        dir: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Home {
            let h = Home { dir: tempfile::tempdir().expect("home") };
            for d in [h.config(), h.data(), h.out()] {
                std::fs::create_dir_all(d).expect("dir");
            }
            std::fs::write(h.config().join("settings.json"), "{ /* mine */ }").expect("settings");
            let store = ca_session::Store::open(&h.data().join("sessions.db")).expect("open");
            let id = store.create("/p", "m", "ask").expect("session");
            store.append(&id, &ca_llm::Message::user("Add a parser"), true).expect("message");
            h
        }
        fn config(&self) -> PathBuf {
            self.dir.path().join("config")
        }
        fn data(&self) -> PathBuf {
            self.dir.path().join("data")
        }
        fn out(&self) -> PathBuf {
            self.dir.path().join("drive")
        }
        fn on(&self, every: i64) {
            let said = turn_on(&self.config(), &self.data(), &self.out(), Some(every), T).expect("on");
            assert!(said.contains("may hold secrets") && said.contains("others can read"), "{said}");
        }
        fn look(&self, now: i64) -> Looked {
            look(&self.config(), &self.data(), now)
        }
        fn state(&self) -> Kept {
            serde_json::from_slice(&std::fs::read(file_of(&self.data())).expect("kept")).expect("json")
        }
        fn there(&self) -> Vec<String> {
            let mut all = names(&self.out());
            all.retain(|n| n != MARKER);
            all.sort();
            all
        }
    }

    #[test]
    fn it_is_made_when_it_is_turned_on_and_again_only_when_its_days_have_passed() {
        let h = Home::new();
        assert_eq!(h.look(T), Looked::Off);
        h.on(7);
        let text = std::fs::read_to_string(h.config().join("settings.json")).expect("settings");
        assert!(text.contains("/* mine */") && text.contains("backup.everyDays"), "{text}");
        assert_eq!(h.there(), [name_at(&host(), T)]);
        assert_eq!(h.look(T + 7 * DAY - 1), Looked::NotDue);
        assert!(matches!(h.look(T + 7 * DAY), Looked::Made(_)));
        assert_eq!(h.look(T + 7 * DAY + 1), Looked::NotDue);
        assert_eq!(h.look(T + 7 * DAY - 1), Looked::NotDue, "a look begun before that one, and held up");
        assert_eq!(h.there().len(), 2);
        // A clock that was years ahead holds nothing back.
        assert!(matches!(h.look(T - 400 * DAY), Looked::Made(_)));
        let said = status(&h.config(), &h.data(), T - 400 * DAY).join("\n");
        assert!(said.contains("Last: ") && said.contains("Next: ") && !said.contains("none yet"), "{said}");
        turn_off(&h.config(), &h.data()).expect("off");
        assert_eq!(h.look(T + 100 * DAY), Looked::Off);
        assert_eq!(h.there().len(), 3, "those made stay");
    }

    #[test]
    fn turned_on_again_without_its_days_it_is_every_seven() {
        let h = Home::new();
        h.on(2);
        turn_off(&h.config(), &h.data()).expect("off");
        let said = turn_on(&h.config(), &h.data(), &h.out(), None, T + DAY).expect("on");
        assert!(said.contains("every 7 days"), "{said}");
        assert_eq!(wanted(&settings_of(&h.config())).map(|w| w.every_days), Some(7));
    }

    #[test]
    fn what_it_makes_restores() {
        let h = Home::new();
        h.on(7);
        let zip = h.out().join(&h.there()[0]);
        std::fs::remove_file(h.data().join("sessions.db")).expect("lost");
        super::super::restore(&h.config(), &h.data(), &zip).expect("restored");
        let s = ca_session::Store::open(&h.data().join("sessions.db")).expect("open");
        assert_eq!(s.list("/p", 9).expect("sessions").len(), 1);
    }

    #[test]
    fn nothing_is_written_where_the_marker_is_not_and_what_was_missed_twice_is_said_once() {
        let h = Home::new();
        h.on(7);
        // The drive is not connected: the empty folder it is seen in is there.
        std::fs::remove_dir_all(h.out()).expect("gone");
        std::fs::create_dir_all(h.out()).expect("empty");
        assert!(matches!(h.look(T + 7 * DAY), Looked::Failed(why) if why.contains("is not there now")));
        assert!(names(&h.out()).is_empty(), "nothing is written there");
        assert!(h.state().error.is_some_and(|e| e.contains("not there now")));
        std::fs::remove_dir_all(h.out()).expect("gone");
        assert!(matches!(h.look(T + 7 * DAY + 1), Looked::Still(_)) && !h.out().exists(), "it is never made");
        assert!(matches!(h.look(T + 8 * DAY), Looked::Still(why) if why.contains("is not there now")), "said once");
        assert_eq!(looked(&h.config(), &h.data(), T + 13 * DAY), None, "one was missed");
        let paths = ca_core::Paths { config: h.config(), data: h.data() };
        assert!(!found(&paths, T + 13 * DAY).0);
        let said = looked(&h.config(), &h.data(), T + 14 * DAY).expect("two were missed");
        assert!(said.contains("missed twice") && said.contains("not there now"), "{said}");
        assert_eq!(looked(&h.config(), &h.data(), T + 14 * DAY + 1), None, "said once");
        assert!(found(&paths, T + 14 * DAY).0, "doctor says it each time");
        // The drive is there again: the next look makes it.
        std::fs::create_dir_all(h.out()).expect("back");
        std::fs::write(h.out().join(MARKER), "").expect("back");
        assert!(matches!(h.look(T + 14 * DAY + 2), Looked::Made(_)));
        assert!(!found(&paths, T + 14 * DAY + 3).0 && !h.state().told && h.state().error.is_none());
    }

    #[test]
    fn a_sixth_of_this_computers_goes_and_no_other_file() {
        let h = Home::new();
        let me = host();
        let theirs = [
            name_at(&format!("{me}-20260101"), T - 99 * DAY),
            name_at("another", T - 99 * DAY),
            "code-arena-backup-20200101-000000.zip".to_string(),
            format!("code-arena-auto-{me}-20200101-000000 (copy).zip"),
            "photo.jpg".to_string(),
        ];
        for n in &theirs {
            std::fs::write(h.out().join(n), "theirs").expect("w");
        }
        h.on(1);
        for n in 1..=6 {
            assert!(matches!(h.look(T + n * DAY), Looked::Made(_)));
        }
        let mine: Vec<String> = h.there().into_iter().filter(|n| own(&me, n).is_some()).collect();
        let last: Vec<String> = (2..=6).map(|n| name_at(&me, T + n * DAY)).collect();
        assert_eq!(mine, last);
        assert!(theirs.iter().all(|n| h.out().join(n).exists()), "{:?}", h.there());
    }

    #[test]
    fn a_full_drive_leaves_the_older_ones_and_no_part_and_is_not_tried_at_every_look() {
        let h = Home::new();
        h.on(1);
        let older = h.there();
        let full = |from: &Path, to: &Path| {
            std::fs::write(to, &std::fs::read(from)?[..40])?;
            Err(std::io::Error::other("no space left on the drive"))
        };
        let look = |now: i64| look_by(&h.config(), &h.data(), now, &full);
        assert!(matches!(look(T + DAY), Looked::Failed(why) if why.contains("no space left")));
        assert_eq!(h.there(), older);
        // Once more at the next look, then no sooner than an hour after.
        assert!(matches!(look(T + DAY + 300), Looked::Failed(_)));
        assert_eq!(look(T + DAY + 600), Looked::NotDue);
        assert!(matches!(look(T + DAY + 300 + AGAIN_AFTER), Looked::Failed(_)));
        let said = status(&h.config(), &h.data(), T + 2 * DAY).join("\n");
        assert!(said.contains("Next: due now") && said.contains("no space left"), "{said}");
        // A half copy that a process cut off left goes with the next try, and that one was cut off is what stands.
        std::fs::write(h.out().join(format!("{}.part", name_at(&host(), T + DAY))), "half").expect("w");
        std::fs::write(h.out().join("mine.zip.part"), "a person's").expect("w");
        let cut = |_: &Path, _: &Path| {
            assert!(h.state().error.is_some_and(|e| e.contains("cut off")));
            Err(std::io::Error::other("x"))
        };
        look_by(&h.config(), &h.data(), T + 3 * DAY, &cut);
        assert_eq!(h.there().iter().filter(|n| n.ends_with(".part")).collect::<Vec<_>>(), ["mine.zip.part"]);
    }

    #[test]
    fn two_processes_at_once_make_one() {
        let h = Home::new();
        h.on(7);
        let start = std::sync::Barrier::new(4);
        let made = std::thread::scope(|s| {
            let all: Vec<_> = (0..4)
                .map(|n| {
                    let (h, start) = (&h, &start);
                    s.spawn(move || {
                        start.wait();
                        matches!(h.look(T + 7 * DAY + n), Looked::Made(_))
                    })
                })
                .collect();
            all.into_iter().filter_map(|t| t.join().ok()).filter(|m| *m).count()
        });
        assert_eq!((made, h.there().len()), (1, 2));
    }

    #[test]
    fn a_projects_file_turns_nothing_on() {
        let h = Home::new();
        let project = h.dir.path().join("project.json");
        std::fs::write(&project, serde_json::json!({"backup.folder": h.out()}).to_string()).expect("w");
        let s = Settings::load(&h.config().join("settings.json"), Some(&project), Env::default());
        assert_eq!(wanted(&s), None);
        std::fs::write(h.config().join("settings.json"), serde_json::json!({"backup.folder": h.out()}).to_string())
            .expect("w");
        let s = Settings::load(&h.config().join("settings.json"), None, Env::default());
        assert_eq!(wanted(&s), Some(Wanted { folder: h.out(), every_days: 7 }));
        // Written by hand, the folder never marked: nothing is made, and why is kept.
        assert!(matches!(h.look(T), Looked::Failed(why) if why.contains("backup --to")));
    }

    #[test]
    fn a_folder_that_is_not_there_or_is_backed_up_itself_is_refused() {
        let h = Home::new();
        let on = |to: &Path| turn_on(&h.config(), &h.data(), to, None, T).expect_err("refused").to_string();
        assert!(on(&h.dir.path().join("none")).contains("There is no folder"));
        std::fs::create_dir_all(h.data().join("ide")).expect("dir");
        assert!(on(&h.data().join("ide")).contains("inside the folders"));
        #[cfg(unix)]
        {
            let link = h.dir.path().join("link");
            std::os::unix::fs::symlink(h.data(), &link).expect("link");
            assert!(on(&link).contains("inside the folders"));
        }
        assert_eq!(h.look(T), Looked::Off);
    }

    #[test]
    fn a_look_that_does_not_end_is_not_waited_for() {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let never = move || {
            let _ = held.recv();
            Looked::NotDue
        };
        assert!(!waited(never, Duration::from_millis(300), &|| false));
        let (hold2, held2) = std::sync::mpsc::channel::<()>();
        let never = move || {
            let _ = held2.recv();
            Looked::NotDue
        };
        assert!(!waited(never, DUE_WAITS, &|| true), "asked to stop");
        assert!(waited(|| Looked::NotDue, DUE_WAITS, &|| false));
        drop((hold, hold2));
    }

    #[test]
    fn a_host_is_a_plain_word_and_only_its_own_exact_names_are_its_backups() {
        assert_eq!(plain_host("Ali's-Mac.local"), "ali-s-mac");
        assert_eq!(plain_host(""), "computer");
        assert_eq!(own("a", "code-arena-auto-a-20261224-120000.zip"), Some("20261224-120000"));
        for not in [
            "code-arena-auto-a-b-20261224-120000.zip",
            "code-arena-auto-a-20261224-120000.zip.part",
            "code-arena-auto-a-20261224-12000.zip",
            "code-arena-auto-20261224-120000.zip",
            "x-code-arena-auto-a-20261224-120000.zip",
        ] {
            assert_eq!(own("a", not), None, "{not}");
        }
    }
}
