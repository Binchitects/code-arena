//! Code Arena kept up to date by itself (`update.auto`, on by default, the person's own).
//!
//! One process does the work: `code-arena update --background`, which a face (the window, the terminal chat, the PET's
//! process, a window on a host) starts on its own, at most once a day, and waits for beside its work. A chat that is
//! closed meanwhile does not stop it. It holds one lock over all of this person's Code Arenas, looks as Check for
//! Updates does (the answer kept for the day counts), decides what this program's way of installing lets it do
//! ([`plan`]), does it, and ends. Nothing is restarted: what runs goes on, and says that a newer one is there.
//!
//! - The script's or an archive's: the release fetched, checked and put in place, the one before kept beside it
//!   (`code-arena.old`). Without a click only when the release's signature is checked with a key this program has
//!   ([`super::signed`]), or an Arena's build with the CA put beside the program; else it is fetched and checked, and
//!   one click puts it in place. One that does not start is taken back and not tried again.
//! - Homebrew's: its own command, for Code Arena alone. Scoop's and winget's: the same, once no Code Arena runs
//!   ([`at_end`]), since they cannot replace a program that does.
//! - apt's and dnf's: the system's own automatic updates, or a click ([`super::system`]).
//! - Any other's, and one that cannot be written: said once for a version, with what to do.
//!
//! It keeps how things stand in the data folder's `updates.json`, what is still to be told in `updates-news.jsonl`
//! (whichever face reads it first tells it), and what was done, for a person to read, in `updates.log`.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ca_settings::{Settings, schema};
use serde::{Deserialize, Serialize};

use super::{Asked, How, Installed, Look, Outcome, Policy, Releases, Source, Sources, Target, managers, system};
use crate::installed::{Manager, Way};
use crate::schedules::{Claim, claim_file, now};

const DAY: i64 = 86_400;
/// A run that did not come to its end (the computer went off), or reached nobody (there was no network yet), is made
/// again after this long.
const AGAIN: i64 = 3_600;
/// How often in a row a run that reached nobody is made again before the day's is left at that.
const MOST_UNREACHED: u32 = 3;
/// How long a face that stays open waits before it asks again whether a run is due: of a small file and the clock on
/// the wall, which a computer that slept has moved on. Nobody is asked over the network for it.
pub const EVERY: Duration = Duration::from_secs(AGAIN as u64);
/// The most a release may take to be fetched and put in place with nobody waiting for it.
const MOST_ALONE: Duration = Duration::from_secs(2 * 3_600);
/// The log is cut to its newer half beyond this.
const MOST_LOG: u64 = 128 * 1024;
/// The words of the command that does the work.
pub const WORDS: [&str; 2] = ["update", "--background"];

/// How things stand for the programs of this person's (`updates.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// The person was told that Code Arena updates itself, and where to turn that off.
    introduced: bool,
    /// By the program's path.
    programs: BTreeMap<String, One>,
}

/// How things stand for one program.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct One {
    /// The program's version when it last looked.
    seen: String,
    /// When it last began to look, and whether it came to the end. Seconds since 1970.
    looked: i64,
    ended: bool,
    /// The newest version known, and how that stands.
    version: Option<String>,
    stands: Stands,
    /// What was last done or could not be, in a sentence.
    said: String,
    /// The version put in place, to restart into.
    installed: Option<String>,
    /// The versions that did not run on this computer.
    refused: Vec<String>,
    /// What the person was told last (`2.14.0 ready`): once for each.
    told: String,
    /// How often in a row it did not work, for the version it is.
    failed: u32,
    /// How often in a row a look reached nobody.
    unreached: u32,
}

/// How a newer version stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stands {
    /// None is known, or it was looked for only.
    #[default]
    Nothing,
    /// In place: used at the next start.
    Installed,
    /// Fetched and checked: one click puts it in place.
    Ready,
    /// Scoop or winget puts it in place once no Code Arena runs.
    Waits,
    /// The system installs it, or a person does.
    Person,
    /// It did not work, and is tried again.
    Failed,
    /// It does not run on this computer.
    Unfit,
    /// What a later version writes.
    #[serde(other)]
    Other,
}

/// Something to tell the person, once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct News {
    pub said: String,
    /// The version in place now, to restart into.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    /// A face that offers the version itself (with its button) says that instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offer: bool,
    /// A face took it, could not say it, and left it for the next.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
}

fn file(data: &Path) -> PathBuf {
    data.join("updates.json")
}

/// The log a person can read.
pub fn log_file(data: &Path) -> PathBuf {
    data.join("updates.log")
}

fn news_file(data: &Path) -> PathBuf {
    data.join("updates-news.jsonl")
}

/// Where an archive fetched ahead of a click lies.
pub fn ready(data: &Path) -> PathBuf {
    data.join("update")
}

/// What Scoop or winget said, kept by the script that ran it.
fn manager_said(data: &Path) -> PathBuf {
    data.join("updates-manager.txt")
}

/// A manager's words while it runs under this program (Homebrew, the system's): not the file above, which says how a
/// run after the end went. One cut off is not taken for that.
fn manager_says(data: &Path) -> PathBuf {
    data.join("updates-manager.part")
}

fn read(data: &Path) -> Kept {
    std::fs::read(file(data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The program's name in `updates.json`: the same for every version of Homebrew's.
fn name(exe: &Path) -> String {
    crate::own::lasting(exe).display().to_string()
}

/// How things stand for the program at `exe`.
pub fn stands(data: &Path, exe: &Path) -> Option<One> {
    read(data).programs.remove(&name(exe))
}

/// The version put in place of this one, to restart into, whoever put it there.
pub fn installed(data: &Path, exe: Option<&Path>) -> Option<String> {
    if crate::remote_face::serving() {
        return None;
    }
    stands(data, exe?)?.installed.filter(|v| super::newer(v, ca_core::VERSION))
}

impl Kept {
    fn one(&mut self, exe: &Path) -> &mut One {
        self.programs.entry(name(exe)).or_default()
    }

    /// Kept, without the programs that are no more.
    fn write(&mut self, data: &Path, exe: &Path) {
        let own = name(exe);
        self.programs.retain(|p, _| *p == own || Path::new(p).is_file());
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        if let Err(e) = crate::ide_view_state::replace(&file(data), &text) {
            crate::log::line(&format!("{} could not be written: {e}", file(data).display()));
        }
    }
}

/// The lock over all of this person's updates; None: another Code Arena is at one.
fn lock(data: &Path) -> Option<Claim> {
    let _ = std::fs::create_dir_all(data);
    claim_file(&data.join("updates.lock")).ok().flatten()
}

/// A line in the log a person can read.
fn log(data: &Path, said: &str) {
    let path = log_file(data);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MOST_LOG)
        && let Ok(all) = std::fs::read_to_string(&path)
    {
        let from = all.len() / 2;
        let from = all.as_bytes()[from..].iter().position(|b| *b == b'\n').map_or(all.len(), |i| from + i + 1);
        let _ = std::fs::write(&path, &all[from..]);
    }
    let line = format!("{} {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M"), said.replace(['\n', '\r'], " "));
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

fn tell(data: &Path, news: &News) {
    let line = serde_json::to_string(news).unwrap_or_default() + "\n";
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(news_file(data))
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

/// What a face took and could not say (the PET's process, with no desktop to say it on) is left for the next face,
/// and that is written down the first time.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn leave(data: &Path, unsaid: Vec<News>) {
    let first = unsaid.iter().any(|n| !n.left);
    for n in unsaid {
        tell(data, &News { left: true, ..n });
    }
    if first {
        log(data, "That could not be said on the desktop: the next Code Arena that is opened says it.");
    }
}

/// What nobody was told yet: whoever takes it tells it.
pub fn news(data: &Path) -> Vec<News> {
    let mine = data.join(format!("updates-news.{}", std::process::id()));
    // Renamed first: of two faces, one has it.
    if std::fs::rename(news_file(data), &mine).is_err() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(&mine).unwrap_or_default();
    let _ = std::fs::remove_file(&mine);
    text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Whether this program is one that is looked after here at all: not a build folder's, not one that VS Code or a
/// window elsewhere brings up to date, and not this run's to do.
fn ours(way: Way) -> bool {
    !matches!(way, Way::Build | Way::Package(Manager::VsCode) | Way::Window)
        && !crate::remote_face::serving()
        && !crate::bench::on()
}

fn on(settings: &Settings) -> bool {
    settings.bool(&schema::UPDATE_CHECK) && settings.persons(&schema::UPDATE_AUTO) == true
}

/// Whether a version found at `source` is put in place without a click, so that none is asked for.
pub fn alone(settings: &Settings, exe: Option<&Path>, source: Option<Source>) -> bool {
    let (Some(exe), Some(source)) = (exe, source) else { return false };
    // What stands in the way of any update of this program (its folder is another's, it is in a container, the
    // person chose this version) is asked of the disk, and once: the window asks this with every state it is given.
    static FITS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let fits = || {
        *FITS.get_or_init(|| {
            let facts = Facts::of(exe, Releases::from_env(settings.env()).stands_in());
            matches!(plan(&facts), Plan::Here | Plan::Now(_) | Plan::AtEnd(_))
        })
    };
    let signed = super::signed::Signing::compiled().has_keys();
    alone_as(on(settings), crate::installed::of(exe), source, signed, fits)
}

/// As [`alone`], for a program installed in `way`: `signed`, it has a release key; `fits`, nothing stands in the
/// way of an update by itself where it is.
fn alone_as(on: bool, way: Way, source: Source, signed: bool, fits: impl FnOnce() -> bool) -> bool {
    let by_itself = match way {
        Way::Script | Way::Archive => source.releases() && signed,
        Way::Package(Manager::Homebrew | Manager::Scoop | Manager::Winget) => true,
        _ => false,
    };
    on && ours(way) && by_itself && fits()
}

/// Whether the daily run is to be made for this program (`version`) at `now`.
fn due(one: Option<&One>, version: &str, now: i64) -> bool {
    let Some(one) = one else { return true };
    let since = now - one.looked;
    one.seen != version || !(0..DAY).contains(&since) || !one.ended && since >= AGAIN
}

/// Starts the process that does the work, when it is due and wanted. It outlives this one.
pub fn begin(settings: &Settings, data: &Path) -> Option<Child> {
    let exe = super::own_exe()?;
    if !on(settings) || !ours(crate::installed::of(&exe)) {
        return None;
    }
    if !due(stands(data, &exe).as_ref(), ca_core::VERSION, now()) {
        return None;
    }
    let _ = std::fs::create_dir_all(data);
    let mut c = Command::new(crate::own::path()?);
    c.args(WORDS).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).current_dir(data);
    crate::resident::quiet(&mut c);
    match c.spawn() {
        Ok(child) => Some(child),
        Err(e) => {
            crate::log::line(&format!("the update in the background was not started: {e}"));
            None
        }
    }
}

/// Whether this process is a face (it looked): a window, a chat, the PET's process; or the day's run itself, whose
/// face may be gone by its end. Not a command that runs and ends, a schedule's or a job's among them.
static FACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One look by a face: the work begun when it is due and waited for, and what there is to tell then. A program that
/// is not looked after here (one that serves a window on another computer, the VS Code extension's, a build folder's)
/// begins nothing and takes nothing: what this computer's own Code Arena has to tell is not for another's window.
pub fn look(settings: &Settings, data: &Path) -> Vec<News> {
    look_as(super::own_exe().map(|exe| crate::installed::of(&exe)), settings, data)
}

fn look_as(way: Option<Way>, settings: &Settings, data: &Path) -> Vec<News> {
    if !way.is_some_and(ours) {
        return Vec::new();
    }
    FACE.store(true, std::sync::atomic::Ordering::Relaxed);
    if let Some(mut child) = begin(settings, data) {
        let _ = child.wait();
    }
    news(data)
}

/// For a face that is open: begins the work when it is due, waits for it, and gives `tell` what the person is to be
/// told; again whenever it is due. On a thread of its own; `settings` reads the person's anew.
pub fn watch(
    data: PathBuf,
    settings: impl Fn() -> Settings + Send + 'static,
    tell: impl Fn(News) -> bool + Send + 'static,
) {
    std::thread::spawn(move || {
        loop {
            for n in look(&settings(), &data) {
                if !tell(n) {
                    return;
                }
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// The person's settings as their file has them now.
pub fn persons(paths: &ca_core::Paths) -> impl Fn() -> Settings + Send + 'static + use<> {
    let file = paths.settings_file();
    move || Settings::load(&file, None, ca_settings::Env::from_process())
}

/// What decides what can be done for a program, as this computer has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Facts {
    way: Way,
    /// The program is in a container, which a new image replaces.
    container: bool,
    /// Why this person cannot put another program there.
    shut: Option<String>,
    /// Why this version stays: the person chose it.
    chosen: Option<String>,
    /// The manager installed it for everyone on this computer.
    everyone: bool,
    /// Whether the system updates it (apt, dnf).
    system: Option<system::Itself>,
}

impl Facts {
    /// `stand_in`: a test's server stands in for GitHub, and the test's container is no reason.
    fn of(exe: &Path, stand_in: bool) -> Facts {
        let way = crate::installed::of(exe);
        let manager = way.manager();
        let is = |p: &str| Path::new(p).exists();
        Facts {
            way,
            container: !stand_in && (is("/.dockerenv") || is("/run/.containerenv")),
            shut: match way {
                Way::Script | Way::Archive => shut(exe, true),
                Way::Package(Manager::Homebrew) => shut(exe, false),
                _ => None,
            },
            chosen: manager.and_then(|m| managers::chosen(m, exe)),
            everyone: manager.is_some_and(|m| managers::for_everyone(m, exe)),
            system: manager
                .filter(|m| matches!(m, Manager::Apt | Manager::Dnf))
                .map(|m| system::itself(m, &system::files())),
        }
    }
}

/// Why another program is not put in `exe`'s place by itself; `written`: its folder is written into here. The
/// program must be this person's own. So must its folder be, and no one else may write there: whoever can could put a
/// link or a program of theirs where the update's files go.
fn shut(exe: &Path, written: bool) -> Option<String> {
    let dir = exe.parent()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let me = nix::unistd::geteuid().as_raw();
        let anothers = |p: &Path| Some(format!("{} belongs to another user of this computer", p.display()));
        if std::fs::metadata(exe).map(|m| m.uid()).ok() != Some(me) {
            return anothers(exe);
        }
        if written {
            let Ok(folder) = std::fs::metadata(dir) else { return anothers(dir) };
            if folder.uid() != me {
                return anothers(dir);
            }
            let mode = folder.mode();
            if mode & 0o002 != 0 || mode & 0o020 != 0 && !own_group(folder.gid(), me) {
                return Some(format!(
                    "other users of this computer can write in {} (chmod go-w on it ends that)",
                    dir.display()
                ));
            }
        }
    }
    if written {
        // Never through a link, and never over a file that is there.
        let probe = dir.join(format!(".code-arena-update-{}-try", std::process::id()));
        let _ = std::fs::remove_file(&probe);
        let made = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe);
        if let Err(e) = made {
            return Some(format!("{} cannot be written ({e})", dir.display()));
        }
        let _ = std::fs::remove_file(&probe);
    }
    None
}

/// Whether the group `gid` is this person's alone: named as they are, with nobody else in it (as Fedora and Debian
/// make one for each person, and folders that it may write).
#[cfg(unix)]
fn own_group(gid: u32, uid: u32) -> bool {
    use nix::unistd::{Gid, Group, Uid, User};
    let (Ok(Some(group)), Ok(Some(user))) = (Group::from_gid(Gid::from_raw(gid)), User::from_uid(Uid::from_raw(uid)))
    else {
        return false;
    };
    group.name == user.name && user.gid.as_raw() == gid && group.mem.iter().all(|m| *m == user.name)
}

/// What is done about a newer version.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    /// Code Arena puts it in place.
    Here,
    /// The manager is asked now.
    Now(Manager),
    /// The manager is asked once no Code Arena runs.
    AtEnd(Manager),
    /// The system does it by itself (`true`), or is asked by a click.
    System(Manager, bool),
    /// A person has to: why, or how.
    Person(String),
    /// Another keeps it up to date, and nobody looks here.
    Never(&'static str),
}

fn plan(facts: &Facts) -> Plan {
    match facts.way {
        Way::Build => return Plan::Never("it runs from a build folder: build it again"),
        Way::Package(Manager::VsCode) => {
            return Plan::Never("it is the VS Code extension's own, and VS Code updates it with the extension");
        }
        Way::Window => return Plan::Never("a window on another computer put it here, and brings its own version"),
        _ => {}
    }
    if facts.container {
        return Plan::Person("this Code Arena is in a container, which a newer image replaces".into());
    }
    if let Some(why) = &facts.chosen {
        return Plan::Person(why.clone());
    }
    if let Some(why) = &facts.shut {
        return Plan::Person(why.clone());
    }
    match facts.way {
        Way::Script | Way::Archive => Plan::Here,
        Way::Package(m) if facts.everyone => Plan::Person(format!(
            "{} installed it for everyone here: an administrator updates it with: {}",
            m.name(),
            m.update_command()
        )),
        Way::Package(Manager::Homebrew) => Plan::Now(Manager::Homebrew),
        Way::Package(m @ (Manager::Scoop | Manager::Winget)) => Plan::AtEnd(m),
        Way::Package(m @ (Manager::Apt | Manager::Dnf)) => match facts.system {
            Some(system::Itself::Yes(_)) => Plan::System(m, true),
            Some(system::Itself::NoRepository) => Plan::Person(no_repository(m)),
            _ => Plan::System(m, false),
        },
        Way::Package(m) => Plan::Person(format!("update it with: {}", m.update_command())),
        Way::Cargo => Plan::Person(Way::Cargo.describe()),
        Way::Build | Way::Window => Plan::Never(""),
    }
}

/// What is said where the system's manager has no repository of ours to update from. That is so after an install
/// from a .deb or .rpm file, and looks so where the packages come from another address than Code Arena's own.
fn no_repository(m: Manager) -> String {
    format!(
        "{} has no repository of Code Arena's on this computer to update it from (docs/install.md says how to add \
         it); from a copy of that repository under another address, update it with: {}",
        m.name(),
        m.update_command()
    )
}

/// What happens to a newer version here, in a sentence. `signed`: this program has a release key. `pinned`: the
/// Arena's signing CA is beside it, and then only the Arena is asked.
fn plan_said(plan: &Plan, signed: bool, pinned: bool) -> String {
    match plan {
        Plan::Here if pinned => format!(
            "only your Arena is asked ({} is beside this program): a newer build that the Arena's CA signed is fetched, \
             checked and put in place while you work, and used at the next start; one that is not signed waits for a \
             click.",
            super::SIGNING_CA_FILE
        ),
        Plan::Here if signed => "a newer release signed with Code Arena's release key is fetched, checked and put in \
                                 place while you work, and used at the next start."
            .into(),
        Plan::Here => {
            "a newer release is fetched and checked against its SHA256SUMS, and one click installs it. (It is \
                       put in place without a click once releases are signed: this build has no release key.)"
                .into()
        }
        Plan::Now(m) => format!("{} is asked to update Code Arena, and nothing else, while you work.", m.name()),
        Plan::AtEnd(m) => format!(
            "{} is asked to update Code Arena, and nothing else, once every Code Arena is closed (it cannot replace a \
             program that runs).",
            m.name()
        ),
        Plan::System(m, true) => format!(
            "your system installs {}'s updates by itself, Code Arena's with them; update.auto changes nothing there.",
            m.name()
        ),
        Plan::System(m, false) => format!(
            "{} needs the administrator: Update Now in the window asks for the password in the system's own dialog, or \
             in a terminal: {}",
            m.name(),
            m.update_command()
        ),
        Plan::Person(why) => format!("nothing is installed by itself: {why}."),
        Plan::Never(why) => format!("nothing is looked for here: {why}."),
    }
}

/// How a newer Code Arena comes to this program, said after that there is one (none where the updater's own words are
/// right: the script's and an archive's).
pub fn offered_by(exe: &Path) -> Option<String> {
    match crate::installed::of(exe) {
        Way::Package(m @ (Manager::Apt | Manager::Dnf)) => Some(match system::itself(m, &system::files()) {
            system::Itself::Yes(by) => format!(
                "Your system installs it by itself ({by}); Update Now asks for the administrator's password and does \
                     it at once."
            ),
            system::Itself::No(_) => {
                "Update Now asks for the administrator's password in your system's own dialog.".into()
            }
            system::Itself::NoRepository => capital(&format!("{}.", no_repository(m))),
        }),
        Way::Package(Manager::Homebrew) => Some("Homebrew updates it.".into()),
        Way::Package(m @ (Manager::Scoop | Manager::Winget)) => {
            Some(format!("{} updates it once every Code Arena is closed.", m.name()))
        }
        Way::Package(m) => Some(format!("Update it with: {}", m.update_command())),
        Way::Cargo => Some("It was installed by cargo install, which updates it.".into()),
        // Where a click could put nothing in place, that is said with the offer.
        Way::Script | Way::Archive => {
            let releases = Releases::from_env(&ca_settings::Env::from_process());
            match plan(&Facts::of(exe, releases.stands_in())) {
                Plan::Person(why) => Some(format!("It is not put in place by itself here: {why}.")),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The same for a face with no Update Now (the page in a browser): who installs it, or with which command.
pub fn how(exe: &Path) -> String {
    let way = crate::installed::of(exe);
    match way {
        Way::Package(m @ (Manager::Apt | Manager::Dnf)) => match system::itself(m, &system::files()) {
            system::Itself::Yes(by) => format!("Your system installs it by itself ({by})."),
            _ => format!("Update it with: {}", m.update_command()),
        },
        Way::Package(m) => format!("Update it with: {}", m.update_command()),
        Way::Cargo => offered_by(exe).unwrap_or_default(),
        _ => "Install it with: code-arena update".into(),
    }
}

/// The work itself (`code-arena update --background`). Always 0: nobody reads it.
pub async fn background(app: &crate::app::App) -> i32 {
    // The terminal of the chat that began it does not end it.
    #[cfg(unix)]
    let _ = nix::unistd::setsid();
    let Some(exe) = super::own_exe() else { return 0 };
    let data = app.paths.data.as_path();
    if !on(&app.settings) || !ours(crate::installed::of(&exe)) {
        return 0;
    }
    FACE.store(true, std::sync::atomic::Ordering::Relaxed);
    let Some(_one) = lock(data) else { return 0 };
    // Another update took this program's place since it was started: the newer one looks for itself.
    if super::said_version(&exe).is_ok_and(|v| v != ca_core::VERSION) {
        return 0;
    }
    let releases = Releases::from_env(app.settings.env());
    let facts = Facts::of(&exe, releases.stands_in());
    let arena = app.arena().ok();
    let mirror = arena.as_ref().map(|a| Releases::mirror(a.base(), app.ca()));
    let rid = super::rid();
    let sources = Sources { arena: arena.as_ref(), github: &releases, mirror: mirror.as_ref(), rid: &rid };
    let policy = Policy::of(&app.settings, Some(&exe), false);
    let how = How { alone: true, ..How::default() };
    let to = Target { exe: &exe, ca: app.ca(), current: ca_core::VERSION, rid: &rid, how };
    work(data, &facts, &sources, &policy, &to, now()).await;
    0
}

/// One run for the program `to`, at `at`: what the last one left is settled, a look is made, and what it found is acted on.
async fn work(data: &Path, facts: &Facts, sources: &Sources<'_>, policy: &Policy, to: &Target<'_>, at: i64) {
    let exe = to.exe;
    let mut kept = read(data);
    if !due(kept.programs.get(&name(exe)), to.current, at) {
        return;
    }
    let plan = plan(facts);
    if matches!(plan, Plan::Never(_)) {
        return;
    }
    settle(data, kept.one(exe), &plan, to.current);
    if !std::mem::replace(&mut kept.introduced, true) {
        let said = format!(
            "Code Arena looks for a newer version of itself once a day: {} Settings, update.auto, turns this off.",
            plan_said(&plan, sources.github.has_keys(), policy.pinned)
        );
        tell(data, &News { said, installed: None, offer: false, left: false });
    }
    {
        let one = kept.one(exe);
        (one.seen, one.looked, one.ended) = (to.current.into(), at, false);
    }
    kept.write(data, exe);
    if let Some(dir) = exe.parent().filter(|_| plan == Plan::Here) {
        clean(dir);
        // An Arena's build whose fetching was cut off.
        let _ = std::fs::remove_file(super::with_suffix(exe, ".new"));
    }
    let notices: crate::session::Notices = Default::default();
    let wait = Duration::from_secs(30);
    let asked = super::ask(&data.join("update-check.json"), chrono::Utc::now(), sources, *policy, wait, &notices).await;
    for (_, said) in notices.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default() {
        tell(data, &News { said, installed: None, offer: false, left: false });
    }
    let one = kept.one(exe);
    let was = std::mem::take(&mut one.unreached);
    one.ended = true;
    match asked {
        Some(Asked { version: Some(v), source, .. }) if super::newer(&v, to.current) && !v.contains('-') => {
            if one.version.as_ref() != Some(&v) {
                (one.version, one.failed) = (Some(v.clone()), 0);
            }
            let done = act(data, &plan, sources, policy, (&v, source), one, to).await;
            took(data, one, &v, done);
        }
        Some(Asked { error: Some(e), unreached, .. }) => {
            // Not reached is no news. It is asked again within the hours, a few times: then tomorrow.
            log(data, &format!("Nothing was found out: {e}"));
            one.said = e;
            if unreached {
                one.unreached = was + 1;
                one.ended = one.unreached > MOST_UNREACHED;
            }
        }
        // An Arena that serves no builds while GitHub is not asked: its person was told.
        None => log(data, "Nobody could be asked for a newer Code Arena."),
        Some(Asked { version: Some(v), .. }) if v.contains('-') && super::newer(&v, to.current) => {
            log(data, &format!("Code Arena {v} is a pre-release: it is not installed by itself."));
        }
        Some(_) => {
            log(data, &format!("Code Arena {} is the newest there is.", to.current));
            (one.version, one.stands, one.said) = (None, Stands::Nothing, String::new());
        }
    }
    kept.write(data, exe);
}

/// What the last run left waiting, now that this program is another version (or is not).
fn settle(data: &Path, one: &mut One, plan: &Plan, current: &str) {
    let said = std::fs::read(manager_said(data)).map(|b| String::from_utf8_lossy(&b).into_owned()).ok();
    let _ = std::fs::remove_file(manager_said(data));
    let by = match plan {
        Plan::AtEnd(m) => m.name(),
        _ => "The manager",
    };
    if super::newer(current, &one.seen) {
        let text = format!("Code Arena is {current} now (it was {}).", one.seen);
        log(data, &text);
        if one.stands == Stands::Waits {
            tell(data, &News { said: format!("{by} updated it: {text}"), installed: None, offer: false, left: false });
        }
        let _ = std::fs::remove_dir_all(ready(data));
        *one = One { refused: std::mem::take(&mut one.refused), ..One::default() };
    } else if let Some(said) = said {
        let text = format!("{by} did not update Code Arena: {}", managers::last_words(&said));
        log(data, &text);
        one.failed += 1;
        if one.failed == 1 {
            tell(
                data,
                &News {
                    said: format!("{text}. It is asked again tomorrow."),
                    installed: None,
                    offer: false,
                    left: false,
                },
            );
        }
        one.said = text;
    }
}

/// What earlier updates left beside the program when they were cut off.
fn clean(dir: &Path) {
    let Ok(all) = std::fs::read_dir(dir) else { return };
    for e in all.flatten() {
        let name = e.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(".code-arena-update-")) else { continue };
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) && e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// What came of a newer version: how it stands, in a sentence.
struct Came {
    stands: Stands,
    said: String,
}

fn came(stands: Stands, said: impl Into<String>) -> Came {
    Came { stands, said: said.into() }
}

/// Does what the plan says about version `version`, from `source`.
async fn act(
    data: &Path,
    plan: &Plan,
    sources: &Sources<'_>,
    policy: &Policy,
    (version, source): (&str, Source),
    one: &One,
    to: &Target<'_>,
) -> Came {
    match plan {
        Plan::Here if one.refused.iter().any(|r| r == version) => {
            came(Stands::Unfit, format!("Code Arena {version} does not run on this computer: it is not tried again."))
        }
        Plan::Here => here(data, sources, policy, (version, source), to, MOST_ALONE).await,
        Plan::Now(_) => match managers::homebrew(to.exe) {
            Some(runs) => {
                let (exe, into, current) = (to.exe.to_path_buf(), manager_says(data), to.current.to_string());
                tokio::task::spawn_blocking(move || homebrew(&exe, &runs, &into, &current))
                    .await
                    .unwrap_or_else(|e| came(Stands::Failed, format!("Homebrew was not asked: {e}")))
            }
            None => came(Stands::Failed, "Homebrew's own program is not where it installed this one."),
        },
        Plan::AtEnd(m) => came(
            Stands::Waits,
            format!(
                "Code Arena {version} is out: {} puts it in place once every Code Arena is closed{}.",
                m.name(),
                if one.failed > 0 { format!(" (last time: {})", one.said) } else { String::new() }
            ),
        ),
        Plan::System(..) | Plan::Person(_) => came(
            Stands::Person,
            format!("Code Arena {version} is out (this is {}): {}", to.current, plan_said(plan, false, false)),
        ),
        Plan::Never(_) => came(Stands::Nothing, String::new()),
    }
}

fn too_long(version: &str, most: Duration) -> String {
    format!(
        "Code Arena {version} was not fetched within {} minutes, and that was ended: nothing changed. code-arena \
         update takes as long as it needs.",
        most.as_secs() / 60
    )
}

/// A newer release put in place of the program with nobody clicking, or fetched for a click when it may not be;
/// within `most`.
async fn here(
    data: &Path,
    sources: &Sources<'_>,
    policy: &Policy,
    (version, source): (&str, Source),
    to: &Target<'_>,
    most: Duration,
) -> Came {
    let found = match source {
        Source::GitHub => Look::GitHub(Ok(version.to_string())),
        Source::Mirror => Look::Mirror { version: Ok(version.to_string()), github: String::new() },
        // The Arena's list of its builds is read anew: it holds their sums.
        Source::Arena if !policy.pinned => {
            return came(
                Stands::Ready,
                format!(
                    "Code Arena {version} is available from Arena (this is {}): one click installs it.",
                    to.current
                ),
            );
        }
        // Only the version that was looked at: what the Arena lists by now may be another, or a pre-release.
        Source::Arena => match super::look(sources, *policy, Duration::from_secs(30)).await {
            Look::Arena(b) if b.version != version => {
                return came(
                    Stands::Failed,
                    format!("Arena lists Code Arena {} now, not {version}: nothing changed.", b.version),
                );
            }
            found => found,
        },
    };
    let releases = match source {
        Source::Mirror => sources.mirror(policy),
        _ => Some(sources.github),
    };
    if source.releases()
        && let Some(r) = releases.filter(|r| !r.has_keys())
    {
        let Ok(fetched) =
            tokio::time::timeout(most, super::github::fetch_ahead(r, version, to.rid, &ready(data))).await
        else {
            return came(Stands::Failed, too_long(version, most));
        };
        return match fetched {
            Ok(()) => came(
                Stands::Ready,
                format!(
                    "Code Arena {version} is fetched and matches the release's SHA256SUMS (this is {}). It is not signed, \
                     so it is not installed by itself: one click, or code-arena update, does.",
                    to.current
                ),
            ),
            Err(e) => came(Stands::Failed, e),
        };
    }
    let shown = (version.to_string(), source);
    let placed = super::put_in_place(sources, policy, found, Some(&shown), to, |_, _| {});
    // Only the fetching waits, and may be cut off: what is unpacked and put in place after it is done in one go.
    let Ok(outcome) = tokio::time::timeout(most, placed).await else {
        return came(Stands::Failed, too_long(version, most));
    };
    match outcome {
        Outcome::Done(Installed { version, said }) => {
            came(Stands::Installed, format!("Code Arena {version} is installed: restart to use it. ({said})"))
        }
        Outcome::Unfit { said, .. } => came(Stands::Unfit, said),
        Outcome::Failed(e) => came(Stands::Failed, e),
        Outcome::Offer { version, .. } => {
            came(Stands::Failed, format!("Code Arena {version} is out now instead: it is looked at tomorrow."))
        }
    }
}

/// Homebrew's two commands, one after the other, and what is there then.
fn homebrew(exe: &Path, runs: &[managers::Run], into: &Path, current: &str) -> Came {
    for run in runs {
        if let Err(e) = managers::run(run, into, managers::MOST) {
            return came(Stands::Failed, format!("Homebrew did not update Code Arena: {e}"));
        }
    }
    match super::said_version(&crate::own::lasting(exe)) {
        Ok(v) if super::newer(&v, current) => {
            came(Stands::Installed, format!("Homebrew put Code Arena {v} in place: restart to use it."))
        }
        Ok(_) => came(Stands::Failed, "Homebrew does not have the newer Code Arena yet."),
        Err(e) => came(Stands::Failed, format!("Homebrew updated Code Arena, which does not start: {e}")),
    }
}

/// Keeps what came of it, writes it in the log, and has the person told what they were not told yet.
fn took(data: &Path, one: &mut One, version: &str, came: Came) {
    log(data, &came.said);
    crate::log::line(&came.said);
    (one.stands, one.said) = (came.stands, came.said.clone());
    let mut key = format!("{version} {:?}", came.stands);
    match came.stands {
        Stands::Installed => (one.installed, one.failed) = (installed_version(&came.said).or(Some(version.into())), 0),
        Stands::Unfit if !one.refused.iter().any(|r| r == version) => one.refused.push(version.into()),
        Stands::Failed => {
            one.failed += 1;
            // Once may be the network: said when it did not work twice.
            if one.failed != 2 {
                key.clone_from(&one.told);
            }
        }
        Stands::Nothing => key.clone_from(&one.told),
        _ => {}
    }
    if key == one.told {
        return;
    }
    one.told = key;
    let said = match came.stands {
        Stands::Failed => {
            format!("Code Arena {version} could not be put in place: {} It is tried again each day.", came.said)
        }
        _ => came.said,
    };
    let installed = one.installed.clone().filter(|_| came.stands == Stands::Installed);
    let offer = matches!(came.stands, Stands::Ready | Stands::Person);
    tell(data, &News { said, installed, offer, left: false });
}

/// The version Homebrew put in place, which may be newer than the one looked for.
fn installed_version(said: &str) -> Option<String> {
    let v = said.split("Code Arena ").nth(1)?.split(' ').next()?;
    super::version_ok(v).then(|| v.to_string())
}

/// A manager's work, off the async threads: given the program, the file for its words, and the version it was.
type Manage = Box<dyn FnOnce(&Path, &Path, &str) -> Outcome + Send>;

/// Update Now's work, once at a time over all of this person's Code Arenas, by the way this program was installed: in
/// place ([`super::put_in_place`]), by Homebrew, or by the system's manager through its own password dialog.
pub async fn by_a_click(
    data: &Path,
    sources: &Sources<'_>,
    policy: &Policy,
    found: Look,
    shown: Option<&(String, Source)>,
    to: &Target<'_>,
    progress: impl FnMut(&str, u8),
) -> Outcome {
    let Some(_one) = lock(data) else {
        return Outcome::Failed("Another Code Arena is putting an update in place now: try again in a moment.".into());
    };
    // Another did since this one was started: never replaced by what this one found.
    if let Ok(version) = super::said_version(to.exe)
        && super::newer(&version, to.current)
    {
        let said = format!("Code Arena {version} is in place already: restart to run it.");
        return Outcome::Done(Installed { version, said });
    }
    let (exe, current, into) = (to.exe.to_path_buf(), to.current.to_string(), manager_says(data));
    let job = move |f: Manage| tokio::task::spawn_blocking(move || f(&exe, &into, &current));
    // A window on another computer asks no manager of this one: it is told whose business the update is.
    let manager = crate::installed::of(to.exe).manager().filter(|_| !policy.serving);
    let outcome = match manager {
        Some(m @ (Manager::Apt | Manager::Dnf)) => {
            job(Box::new(move |exe, into, current| through_the_system(m, exe, into, current))).await
        }
        Some(Manager::Homebrew) => {
            job(Box::new(|exe, into, current| match managers::homebrew(exe) {
                Some(runs) => {
                    let c = homebrew(exe, &runs, into, current);
                    match installed_version(&c.said).filter(|_| c.stands == Stands::Installed) {
                        Some(version) => Outcome::Done(Installed { version, said: c.said }),
                        None => Outcome::Failed(c.said),
                    }
                }
                None => Outcome::Failed("Homebrew's own program is not where it installed this one.".into()),
            }))
            .await
        }
        Some(m @ (Manager::Scoop | Manager::Winget)) => Ok(Outcome::Failed(format!(
            "{} cannot replace a program that runs: close every Code Arena (the PET too), and with update.auto on it is \
             asked then. Or in a terminal: {}",
            m.name(),
            m.update_command()
        ))),
        _ => Ok(super::put_in_place(sources, policy, found, shown, to, progress).await),
    };
    let outcome = outcome.unwrap_or_else(|e| Outcome::Failed(format!("The update ended by itself: {e}")));
    let mut kept = read(data);
    let one = kept.one(to.exe);
    match &outcome {
        Outcome::Done(done) => {
            log(data, &done.said);
            (one.installed, one.stands, one.said) = (Some(done.version.clone()), Stands::Installed, done.said.clone());
            let _ = std::fs::remove_dir_all(ready(data));
        }
        Outcome::Unfit { version, said } => {
            log(data, said);
            if !one.refused.contains(version) {
                one.refused.push(version.clone());
            }
            (one.stands, one.said) = (Stands::Unfit, said.clone());
        }
        Outcome::Failed(said) => {
            log(data, said);
            one.said.clone_from(said);
        }
        Outcome::Offer { .. } => return outcome,
    }
    kept.write(data, to.exe);
    outcome
}

/// apt's or dnf's own command, as root, through the system's password dialog.
fn through_the_system(m: Manager, exe: &Path, into: &Path, current: &str) -> Outcome {
    // Only the window asks for it, where there is a desktop to show the dialog on: the page may be open on another
    // computer, and nobody here would know what the password is asked for.
    let window = ca_session::live::face() == crate::overview::face::WINDOW;
    let run = if window && crate::resident::guard::desk().is_some() { system::click(m) } else { None };
    as_root(m, &system::itself(m, &system::files()), run, exe, into, current)
}

fn as_root(
    m: Manager,
    itself: &system::Itself,
    run: Option<managers::Run>,
    exe: &Path,
    into: &Path,
    current: &str,
) -> Outcome {
    if *itself == system::Itself::NoRepository {
        return Outcome::Failed(format!("Nothing changed: {}.", no_repository(m)));
    }
    let Some(run) = run else {
        return Outcome::Failed(format!(
            "{} needs the administrator, and there is no dialog here to ask for the password: nothing changed. In a \
             terminal: {}",
            m.name(),
            m.update_command()
        ));
    };
    if let Err(e) = managers::run(&run, into, managers::MOST) {
        return Outcome::Failed(system::refused(&e, m.update_command()));
    }
    match super::said_version(exe) {
        Ok(version) if super::newer(&version, current) => Outcome::Done(Installed {
            said: format!("{} put Code Arena {version} in place: restart to run it.", m.name()),
            version,
        }),
        Ok(_) => Outcome::Failed(format!("{} has no newer Code Arena yet: nothing changed.", m.name())),
        Err(e) => Outcome::Failed(format!("{} updated Code Arena, which does not start: {e}", m.name())),
    }
}

/// Whether Scoop or winget waits for this program to end, and with which version.
pub fn waiting(data: &Path) -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    let one = stands(data, &super::own_exe()?)?;
    let waits = one.stands == Stands::Waits && one.seen == ca_core::VERSION && !manager_said(data).exists();
    one.version.filter(|_| waits)
}

/// The end of a Code Arena on Windows, whichever is the last: Scoop or winget is asked, by a hidden PowerShell that
/// goes away when another Code Arena is still there. Nothing on another system, or when none waits. Only at the end of
/// a face or of the day's run: a command that runs and ends (a schedule's every minute) starts no PowerShell each
/// time, and no update under the next one.
pub fn at_end(paths: &ca_core::Paths) {
    if !asks_at_end(FACE.load(std::sync::atomic::Ordering::Relaxed), || waiting(&paths.data).is_some()) {
        return;
    }
    if !on(&persons(paths)()) {
        return;
    }
    let Some(exe) = super::own_exe() else { return };
    let Some(run) = crate::installed::of(&exe).manager().and_then(|m| managers::at_end(m, &exe)) else { return };
    let script = managers::script(&run, &manager_said(&paths.data));
    let root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut c = Command::new(managers::powershell(root.as_deref()));
    c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script]);
    // Not in the program's own folder, which Scoop moves.
    c.current_dir(&paths.data).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::resident::quiet(&mut c);
    if let Err(e) = c.spawn() {
        crate::log::line(&format!("the update after the end was not started: {e}"));
    }
}

/// Whether the end of this process is one at which the manager is asked: a face's, with a version that waits.
fn asks_at_end(face: bool, waits: impl FnOnce() -> bool) -> bool {
    face && waits()
}

/// How this program is kept up to date, line by line (`code-arena update --check`, `doctor`): on or off, which way,
/// when it last looked, what came of it, and where that is written down.
pub fn status(settings: &Settings, data: &Path) -> Vec<String> {
    let Some(exe) = super::own_exe() else { return vec!["This program's own path is not known.".into()] };
    let facts = Facts::of(&exe, Releases::from_env(settings.env()).stands_in());
    let pinned = Policy::of(settings, Some(&exe), false).pinned;
    status_of(settings, data, &exe, &facts, (super::signed::Signing::compiled().has_keys(), pinned))
}

fn status_of(settings: &Settings, data: &Path, exe: &Path, facts: &Facts, signed: (bool, bool)) -> Vec<String> {
    let (signed, pinned) = signed;
    let plan = plan(facts);
    let mut lines = Vec::new();
    let locked = settings.managed_lock(schema::UPDATE_AUTO.key).map(|w| format!(" {w}")).unwrap_or_default();
    lines.push(if matches!(plan, Plan::Never(_)) {
        capital(&plan_said(&plan, signed, pinned))
    } else if crate::remote_face::serving() {
        "Nothing is looked for by a session of a window elsewhere: its computer brings the version.".into()
    } else if !settings.bool(&schema::UPDATE_CHECK) {
        format!("Off: update.check is off, so nothing is looked for or installed by itself.{locked}")
    } else if !on(settings) {
        format!("Off: update.auto is off, so nothing is installed without a click.{locked}")
    } else {
        format!("On: {}{locked}", plan_said(&plan, signed, pinned))
    });
    if let Some(system::Itself::No(why)) = &facts.system {
        lines.push(capital(why));
    }
    let Some(one) = stands(data, exe) else {
        lines.push("It has not looked by itself yet.".into());
        return lines;
    };
    if one.looked > 0 {
        let at = chrono::DateTime::from_timestamp(one.looked, 0).map(|t| t.with_timezone(&chrono::Local));
        let at = at.map(|t| t.format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
        lines.push(format!("It last looked by itself on {at}."));
    }
    if !one.said.is_empty() {
        lines.push(one.said.clone());
    }
    let old = super::with_suffix(exe, ".old");
    if old.is_file() {
        lines.push(format!("The one before is kept as {}.", old.display()));
    }
    lines.push(format!("What was done is written down in {}.", log_file(data).display()));
    lines
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
#[path = "auto_tests.rs"]
mod tests;
