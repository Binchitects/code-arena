//! A newer Code Arena offered by Arena: said, fetched, checked and put in place, as the old Code Arena's updates.
//!
//! Arena serves the builds of its own version (`ca_arena::downloads`), so a newer one there is the one to run. When
//! the driver starts, and once a day after, it asks (within a few seconds, at most once a day: when it last asked
//! is kept in the data folder's `update-check.json`) unless `update.check` is off, and says what it found:
//! `update_checked{available, version, current, said, asked, source?}`; `state.update` says it too. `update_check` asks
//! again at once (`asked: true` in the reply). What was found is kept for the Arena signed in to then (or none), and
//! asked again once that changes. The driver of a window on another computer (`ide --stdio`) asks no one and offers
//! nothing: the window's computer is the one updated, and the host is given its version.
//!
//! `update_install` downloads the build for this system beside the program (`code-arena.new`), saying
//! `update_progress{version, pct}` as it comes; checks its size and SHA-256 as Arena lists them; and, when Arena
//! signs its builds, that its code-signing certificate comes from the Arena's signing CA and signed the list of
//! builds that holds this one (see [`signature_problem`]). Then it is put in the program's place (on Windows the
//! running one moves aside first, as `code-arena.exe.old`), and `update_done{version, program, said}` says it is
//! there to restart into; `update_done{error}` says why nothing changed.
//!
//! An Arena that answers 200 is the only source, whatever GitHub has; but the builds an Arena from 4.1 to 8.1 lists
//! are of the Code Arena it shipped then, numbered as itself, and are never offered ([`other_client`]). An Arena
//! that answers 404 serves none (Arena 8.2 and later): then, and when no Arena is signed in, Code Arena's releases
//! on GitHub are asked instead ([`github`]), once a day, unless `update.github` (or `update.check`) is off, the
//! Arena's signing CA is kept beside the program (its builds must be signed by it), or it runs from its build
//! folder. GitHub's answer stands when it gives one ("nothing newer" too). When GitHub cannot be asked or reached,
//! the signed-in Arena's mirror of the releases is asked ([`github::MIRROR`]), unless `update.arena` is off, the
//! signing CA is beside the program, it runs from its build folder, or it has no release key ([`signed`]): the
//! mirror's releases must be signed with that key, and so must GitHub's once it has one. An offer says where it
//! comes from (`source: "github"` or `"mirror"` in `update_checked`), and `update_install` finds the source again by
//! itself: when GitHub's download fails, the same version from the mirror. Any other answer of the Arena's own (401,
//! 403, 5xx, no answer in time, no network) is never a reason to ask GitHub or the mirror. When nothing is asked,
//! whoever asks is told so and where the releases are ([`serves_none`]), and so is someone who did not, once for
//! each Arena (`no_builds` in `update-check.json`), never daily.
//!
//! The signing CA is the one the installer kept beside the program, `code-arena-signing-ca.pem` (PEM); without
//! it, the CA this machine trusts for Arena (`ARENA_CA_CERT`, the connection's); without that, the system's.

use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, UnixTime};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ide_ext::{Area, Rule, Shared, send};

pub mod auto;
pub mod github;
pub mod managers;
pub mod signed;
pub mod system;

use github::Releases;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("update_check", Rule::Turn), ("update_install", Rule::Turn)];

    fn start(sh: &Shared) {
        let me = sh.kept.of::<Updates>();
        me.keep(sh);
        // VS Code updates the one inside its extension: nobody is asked.
        if me.started.swap(true, Ordering::SeqCst) || ca_core::inside::vscode() {
            return;
        }
        let me = me.clone();
        tokio::spawn(async move {
            // The look is the day's. Whether the update in the background is due is asked more often, of a small
            // file and the clock on the wall: a computer that slept has moved that on, and not the time waited here.
            let mut looks = tokio::time::Instant::now();
            loop {
                if let Some(sh) = me.latest()
                    && sh.settings.bool(&ca_settings::schema::UPDATE_CHECK)
                {
                    if looks <= tokio::time::Instant::now() {
                        looks = tokio::time::Instant::now() + EVERY;
                        check(&me, &sh, false).await;
                    }
                    by_itself(&me, &sh).await;
                }
                tokio::time::sleep(auto::EVERY).await;
            }
        });
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let me = sh.kept.of::<Updates>();
        me.keep(sh);
        match crate::ide_ext::kind(m) {
            "update_check" => {
                let sh = sh.clone();
                tokio::spawn(async move { check(&me, &sh, true).await });
            }
            "update_install" => {
                if me.busy.swap(true, Ordering::SeqCst) {
                    return true;
                }
                let sh = sh.clone();
                tokio::spawn(async move {
                    install_now(&me, &sh).await;
                    me.busy.store(false, Ordering::SeqCst);
                });
            }
            _ => return false,
        }
        true
    }

    fn state(sh: &Shared, _p: Option<&crate::session::Prepared>, v: &mut Value) {
        let me = sh.kept.of::<Updates>();
        me.keep(sh);
        let found = me.inner.lock().map(|i| (i.found.clone(), i.installed.clone())).unwrap_or_default();
        let version = found.0.as_ref().map(|f| f.0.clone());
        v["update"] = json!({
            "available": found.0.is_some(),
            "version": version,
            "current": ca_core::VERSION,
            "said": found.0.as_ref().map(|(f, source)| said(f, ca_core::VERSION, *source)),
            "source": found.0.as_ref().map(|f| f.1.name()),
            "installed": found.1.or_else(|| auto::installed(&sh.paths.data, me.exe().as_deref())),
            "alone": auto::alone(&sh.settings, me.exe().as_deref(), found.0.as_ref().map(|f| f.1)),
            "how": found.0.as_ref().and_then(|_| me.exe()).map(|exe| auto::how(&exe)),
        });
    }
}

/// How often the driver asks, and how long it waits for Arena.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const WAIT: Duration = Duration::from_secs(5);

/// The Arena's signing CA as the installers keep it beside the program.
pub const SIGNING_CA_FILE: &str = "code-arena-signing-ca.pem";

/// What the area keeps for as long as the driver runs.
#[derive(Default)]
struct Updates {
    /// The daily look is begun (once, whatever sessions follow).
    started: AtomicBool,
    /// An update is being put in place.
    busy: AtomicBool,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The session as it last stood: its Arena, its settings, its data folder.
    sh: Option<Shared>,
    /// The program as it was when the driver started (on Linux the running one's path says "(deleted)" once it
    /// is replaced).
    exe: Option<PathBuf>,
    /// The newer version found, and where.
    found: Option<(String, Source)>,
    /// The version put in place, to restart into.
    installed: Option<String>,
}

impl Updates {
    fn keep(&self, sh: &Shared) {
        if let Ok(mut i) = self.inner.lock() {
            if i.exe.is_none() {
                i.exe = own_exe();
            }
            i.sh = Some(sh.clone());
        }
    }

    fn latest(&self) -> Option<Shared> {
        self.inner.lock().ok().and_then(|i| i.sh.clone())
    }

    fn exe(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|i| i.exe.clone())
    }

    fn found(&self, version: Option<(String, Source)>) {
        if let Ok(mut i) = self.inner.lock() {
            i.found = version;
        }
    }

    /// What decides, for the session as it stands, whether GitHub may be asked.
    fn policy(&self, sh: &Shared, asked: bool) -> Policy {
        Policy { serving: crate::remote_face::serving(), ..Policy::of(&sh.settings, self.exe().as_deref(), asked) }
    }
}

/// Where an update comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The Arena signed in to (`/api/downloads/code-arena`).
    Arena,
    /// Code Arena's releases on GitHub ([`github`]).
    GitHub,
    /// The signed-in Arena's mirror of those releases ([`github::MIRROR`]).
    Mirror,
}

impl Source {
    /// As `update_checked.source` and `update-check.json` say it.
    pub fn name(self) -> &'static str {
        match self {
            Source::Arena => "arena",
            Source::GitHub => "github",
            Source::Mirror => "mirror",
        }
    }

    /// Code Arena's own releases, from GitHub or the mirror.
    fn releases(self) -> bool {
        matches!(self, Source::GitHub | Source::Mirror)
    }
}

/// What decides whether GitHub may be asked, besides the Arena's answer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Policy {
    /// `update.check`: off, the daily look asks no one, and GitHub is never asked.
    pub check: bool,
    /// `update.github`: off, GitHub is never asked.
    pub github: bool,
    /// The Arena's signing CA is beside the program ([`SIGNING_CA_FILE`]): only builds it signed are taken.
    pub pinned: bool,
    /// The program runs from its build folder, where it is not replaced.
    pub built_here: bool,
    /// Someone asked (Check for Updates, Update Now), rather than the daily look.
    pub asked: bool,
    /// This process drives a window on another computer (`ide --stdio`): updates are that computer's business.
    pub serving: bool,
    /// `update.arena`: off, the Arena's mirror of the releases is never asked.
    pub mirror: bool,
    /// This program has a release key (or a key file it could not read, which then refuses every release): without
    /// one, the mirror is never asked.
    pub signed: bool,
}

impl Policy {
    /// The settings', for the program at `exe` (None: not known, so as a build folder's).
    pub fn of(settings: &ca_settings::Settings, exe: Option<&Path>, asked: bool) -> Self {
        Policy {
            check: settings.bool(&ca_settings::schema::UPDATE_CHECK),
            github: settings.bool(&ca_settings::schema::UPDATE_GITHUB),
            pinned: exe.and_then(Path::parent).is_some_and(|d| d.join(SIGNING_CA_FILE).is_file()),
            built_here: exe.is_none_or(crate::log::built_here),
            asked,
            serving: false,
            mirror: settings.bool(&ca_settings::schema::UPDATE_ARENA),
            signed: signed::Signing::compiled() != signed::Signing::Absent,
        }
    }

    /// Why GitHub is not asked, in a sentence, or None when it may be.
    pub fn github_barred(&self) -> Option<String> {
        if !self.check { Some("GitHub is not asked either: update.check is off.".into()) } else { self.fetch_barred() }
    }

    /// The same for a file the person has just asked to be fetched from there: `update.check`, which is about looking by
    /// itself, does not bar that.
    pub fn fetch_barred(&self) -> Option<String> {
        if !self.github {
            Some("GitHub is not asked: update.github is off.".into())
        } else if self.pinned {
            Some(format!(
                "GitHub is not asked: this Code Arena takes only builds signed by your Arena's CA ({SIGNING_CA_FILE} \
                 is beside it), and the builds on GitHub are not signed by it. Install a newer one from {RELEASES} by \
                 hand, or ask your admin."
            ))
        } else if self.built_here {
            Some("GitHub is not asked: this Code Arena runs from its build folder.".into())
        } else {
            None
        }
    }

    /// Why the Arena's mirror of the releases is not asked, in a sentence, or None when it may be (an Arena signed
    /// in to, and GitHub not asked or not reached). The reasons GitHub is not asked for too are not said again.
    pub fn mirror_barred(&self) -> Option<String> {
        if self.pinned || self.built_here {
            Some(String::new())
        } else if !self.mirror {
            Some("Your Arena's mirror of the releases is not asked: update.arena is off.".into())
        } else if !self.signed {
            Some(github::no_key_said())
        } else {
            None
        }
    }
}

/// Where a look asks: the Arena signed in to (None: none is), GitHub's releases, and the Arena's mirror of them (or
/// why it cannot be asked at its address).
pub struct Sources<'a> {
    pub arena: Option<&'a ca_arena::ArenaClient>,
    pub github: &'a Releases,
    pub mirror: Option<&'a Result<Releases, String>>,
    /// This program's system, whose build the mirror must hold.
    pub rid: &'a str,
}

impl Sources<'_> {
    /// The mirror, when there is one to ask and `policy` lets it be asked.
    fn mirror(&self, policy: &Policy) -> Option<&Releases> {
        policy.mirror_barred().is_none().then_some(())?;
        self.mirror.and_then(|m| m.as_ref().ok())
    }
}

/// What a look for a newer Code Arena found.
#[derive(Debug)]
pub enum Look {
    /// `update.check` is off and no one asked, or this process drives a window on another computer: no one was
    /// asked.
    Off,
    /// The Arena answered with its builds: it is the only source.
    Arena(ca_arena::downloads::Builds),
    /// The Arena serves none, or none is signed in: GitHub's latest version, or why it is not known (the mirror was
    /// not asked: with GitHub's answer it is not needed; without, it could not be).
    GitHub(Result<String, String>),
    /// GitHub could not be asked or reached (`github`: why): the version of the Arena's mirror of the releases, or
    /// why it is not known.
    Mirror { version: Result<String, String>, github: String },
    /// The Arena serves none (`none_served`), or none is signed in, and GitHub is not asked, for `why`.
    Barred { none_served: bool, why: String },
    /// The Arena could not be asked (a refused key, 403, 5xx, no answer in time, no network): GitHub is not asked.
    Failed(String),
}

/// Asks the Arena; when it answers 404 or none is signed in, GitHub when `policy` lets it; and when GitHub is not
/// asked or not reached, the Arena's mirror of the releases when `policy` lets it.
pub async fn look(sources: &Sources<'_>, policy: Policy, wait: Duration) -> Look {
    // A benchmark run asks no one, unless a person ran `code-arena update` themselves.
    if policy.serving || (!policy.check && !policy.asked) || (crate::bench::on() && !policy.asked) {
        return Look::Off;
    }
    let none_served = match sources.arena {
        None => false,
        Some(a) => match tokio::time::timeout(wait, a.builds()).await {
            Ok(Ok(b)) => return Look::Arena(b),
            Ok(Err(e)) if ca_arena::downloads::serves_none(&e) => true,
            Ok(Err(e)) => return Look::Failed(format!("Arena could not be asked for a newer Code Arena: {e}")),
            Err(_) => return Look::Failed("Arena did not answer in time: try again in a moment.".into()),
        },
    };
    let github = match policy.github_barred() {
        None => match sources.github.latest().await {
            Ok(v) => return Look::GitHub(Ok(v)),
            Err(e) => Err(e),
        },
        Some(why) => Ok(why),
    };
    let not_mirror = match (sources.arena, policy.mirror_barred()) {
        (None, _) => None,
        (Some(_), Some(why)) => Some(why).filter(|w| !w.is_empty()),
        (Some(_), None) => match sources.mirror {
            Some(Ok(m)) => {
                let version = m.listed_version(sources.rid).await;
                return Look::Mirror { version, github: github.unwrap_or_else(|e| e) };
            }
            Some(Err(why)) => Some(why.clone()),
            None => None,
        },
    };
    match github {
        Err(e) => Look::GitHub(Err(join(&e, not_mirror.as_deref()))),
        Ok(why) => Look::Barred { none_served, why: join(&why, not_mirror.as_deref()) },
    }
}

/// Two sentences said as one.
fn join(a: &str, b: Option<&str>) -> String {
    match b {
        Some(b) if !b.is_empty() => format!("{a} {b}"),
        _ => a.to_string(),
    }
}

/// What is said, when GitHub is not asked, of the Arena at `arena` (None: none signed in).
fn barred_said(arena: Option<&str>, none_served: bool, current: &str, why: &str) -> String {
    match arena.filter(|_| none_served) {
        Some(base) => format!("{} {why}", serves_none(base, current)),
        None => format!("Not signed in to an Arena yet. {why}"),
    }
}

/// Where updates come from when the Arena serves none, or none is signed in, in a sentence (`code-arena doctor`).
pub fn fallback_said(policy: &Policy) -> String {
    let github = policy.github_barred().unwrap_or_else(|| {
        if policy.signed {
            format!(
                "Updates come from {RELEASES} instead, asked once a day: a release must be signed with Code Arena's \
                 release key, which is checked before it is installed."
            )
        } else {
            format!(
                "Updates come from {RELEASES} instead, asked once a day: those builds are not signed by your Arena, \
                 and are checked against the release's SHA256SUMS."
            )
        }
    });
    match policy.mirror_barred() {
        None => format!("{github} When GitHub cannot be reached, your Arena's mirror of the releases is asked."),
        Some(why) => join(&github, Some(&why)),
    }
}

/// This program's system, as Arena names its builds (the release's names: linux-x64, linux-x64-static, osx-arm64,
/// win-x64…); a build without the native window is the static one.
pub fn rid() -> String {
    // A build without the native window, or a static (musl) one, which cannot load the GPU's libraries.
    let window = cfg!(feature = "native") && !cfg!(target_env = "musl") && !cfg!(target_feature = "crt-static");
    rid_of(std::env::consts::OS, std::env::consts::ARCH, window)
}

/// A system's name as the builds are named: Linux's without the native window is the -static one.
fn rid_of(os: &str, arch: &str, window: bool) -> String {
    let os = match os {
        "macos" => "osx",
        "windows" => "win",
        other => other,
    };
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let static_build = os == "linux" && !window;
    format!("{os}-{arch}{}", if static_build { "-static" } else { "" })
}

/// Whether version `a` is newer than `b` (x.y.z; a pre-release comes before its release).
pub fn newer(a: &str, b: &str) -> bool {
    let (Some((x, xp)), Some((y, yp))) = (parse(a), parse(b)) else { return false };
    match x.cmp(&y) {
        std::cmp::Ordering::Equal => match (xp.is_empty(), yp.is_empty()) {
            (true, false) => true,
            (false, false) => xp > yp,
            _ => false,
        },
        c => c == std::cmp::Ordering::Greater,
    }
}

/// A version's numbers (four, the missing ones 0) and its pre-release.
fn parse(v: &str) -> Option<(Vec<u64>, String)> {
    let v = v.trim().trim_start_matches('v');
    let (number, pre) = v.split_once('-').unwrap_or((v, ""));
    let n: Option<Vec<u64>> = number.split('.').map(|p| p.parse().ok()).collect();
    let mut n = n?;
    n.resize(4, 0);
    Some((n, pre.to_string()))
}

/// Whether a release's tag names a version: x.y.z, a pre-release after a `-`, nothing but letters, digits and
/// `.+-`.
pub fn version_ok(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
        && v.as_bytes()[0].is_ascii_digit()
        && parse(v).is_some()
}

/// Whether a version an Arena lists for its builds is that of the Code Arena Arena shipped before 8.2, not of this
/// one. Arena from 4.1 (where `/api/downloads/code-arena` began) to 8.1 lists its own version there, whatever the
/// build, and 8.2 and later answer 404; so a version from 4.1 to 8.1 that an Arena lists is never this Code Arena's,
/// though it compares as newer than 1.x. (This Code Arena's own versions are to skip 4.1 to 8.1.)
pub fn other_client(version: &str) -> bool {
    parse(version).is_some_and(|(n, _)| (n[0], n[1]) >= (4, 1) && (n[0], n[1]) < (8, 2))
}

/// What is said of an Arena whose builds are the other client's.
pub fn other_client_said(arena: &str, version: &str, current: &str) -> String {
    format!(
        "This Arena ({arena}) lists Code Arena {version}: that is the Code Arena Arena shipped before 8.2, not this \
         one, so it is not offered. Newer versions of this Code Arena ({current}) are on {RELEASES}."
    )
}

/// Where Code Arena's releases are: named when Arena serves none, and asked ([`github`]) when the settings let it.
pub const RELEASES: &str = "https://github.com/Binchitects/code-arena/releases";

/// What is said when the Arena at `arena` serves no Code Arena builds.
pub fn serves_none(arena: &str, current: &str) -> String {
    format!(
        "This Arena ({arena}) serves no Code Arena builds, so Code Arena {current} cannot be updated from it: newer \
         versions are on {RELEASES}, or on your admin's mirror of them."
    )
}

/// What Arena offers this system, in one line (`code-arena doctor`).
pub fn offered(b: &ca_arena::downloads::Builds, arena: &str, current: &str, rid: &str) -> String {
    if other_client(&b.version) {
        other_client_said(arena, &b.version, current)
    } else if newer(&b.version, current) && b.of(rid).is_some() {
        said(&b.version, current, Source::Arena)
    } else {
        format!("Code Arena {current} is the newest this Arena has for {rid}.")
    }
}

/// What a newer build means for the person, in one line: from where, and (from GitHub, with no release key) that
/// it is not signed.
pub fn said(version: &str, current: &str, source: Source) -> String {
    static HOW: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    if let Some(how) = HOW.get_or_init(|| own_exe().and_then(|exe| auto::offered_by(&exe))) {
        return format!("Code Arena {version} is out (this is {current}). {how}");
    }
    said_as(version, current, source, signed::Signing::compiled().has_keys())
}

/// As [`said`], for a program with (`signed`) or without a release key.
fn said_as(version: &str, current: &str, source: Source, signed: bool) -> String {
    match source {
        Source::Arena => format!("Code Arena {version} is available from Arena (this is {current})."),
        Source::GitHub if !signed => format!(
            "Code Arena {version} is available from GitHub (this is {current}). It is not signed by your Arena: it \
             is checked only against the release's SHA256SUMS."
        ),
        Source::GitHub => format!(
            "Code Arena {version} is available from GitHub (this is {current}). Its release must be signed with \
             Code Arena's release key, which is checked before it is installed."
        ),
        Source::Mirror => format!(
            "Code Arena {version} is available from your Arena's mirror of the releases (this is {current}). Its \
             release is signed with Code Arena's release key, which is checked before it is installed."
        ),
    }
}

/// What a look came to: the newer version, where from, and why nothing is known when it failed.
struct Asked {
    version: Option<String>,
    source: Source,
    error: Option<String>,
    /// Nobody was reached (no network, no answer): it is worth asking again before the day is over.
    unreached: bool,
}

/// How long a look that reached nobody stands before it is made again.
const UNREACHED: chrono::TimeDelta = chrono::TimeDelta::hours(1);

/// Asks, or (unless the policy says a person asked) reads what was found within the day from `file`, and keeps what
/// it found there. None: nobody was asked, or an Arena that serves no builds was told of among `notices`.
async fn ask(
    file: &Path,
    now: chrono::DateTime<chrono::Utc>,
    sources: &Sources<'_>,
    policy: Policy,
    wait: Duration,
    notices: &crate::session::Notices,
) -> Option<Asked> {
    let current = ca_core::VERSION;
    let base = sources.arena.map(|a| a.base().to_string());
    let base = base.as_deref();
    let failed =
        |source: Source, e: String, unreached: bool| Some(Asked { version: None, source, error: Some(e), unreached });
    // A look that reached nobody stands for an hour, not for the day: who starts Code Arena before the network is
    // there would else never be told of a newer one.
    let fresh = !policy.asked && !policy.serving;
    match unreached_at(file).filter(|_| fresh).map(|at| now.signed_duration_since(at)) {
        Some(age) if age >= chrono::TimeDelta::zero() && age < UNREACHED => {
            return failed(
                Source::GitHub,
                "Nobody was reached at the last look: it is made again within the hour.".into(),
                true,
            );
        }
        Some(_) => {}
        // What GitHub said is kept only while GitHub may still be asked.
        None => {
            if let Some((version, source)) = kept(file, now, base, &policy) {
                return Some(Asked { version, source, error: None, unreached: false });
            }
        }
    }
    let found = |v: Option<String>, source: Source| {
        let version = v.filter(|v| newer(v, current));
        keep(file, now, version.as_deref(), None, source, base);
        Some(Asked { version, source, error: None, unreached: false })
    };
    match look(sources, policy, wait).await {
        Look::Off => None,
        Look::Arena(b) if other_client(&b.version) => {
            keep(file, now, None, None, Source::Arena, base);
            let error = policy.asked.then(|| other_client_said(base.unwrap_or_default(), &b.version, current));
            Some(Asked { version: None, source: Source::Arena, error, unreached: false })
        }
        Look::Arena(b) => found(b.of(sources.rid).is_some().then(|| b.version.clone()), Source::Arena),
        Look::GitHub(Ok(v)) => found(Some(v), Source::GitHub),
        Look::GitHub(Err(e)) => {
            // A failure is kept, and said only to whoever asked.
            keep_unreached(file, now, Source::GitHub, base);
            failed(Source::GitHub, e, true)
        }
        Look::Mirror { version: Ok(v), .. } => found(Some(v), Source::Mirror),
        Look::Mirror { version: Err(e), github } => {
            // Kept only once the mirror was asked too.
            keep_unreached(file, now, Source::Mirror, base);
            failed(Source::Mirror, format!("{github} {e}"), true)
        }
        Look::Barred { none_served: true, why } => {
            let text = none_served(file, base.unwrap_or_default(), current, now, policy.asked, notices)?;
            failed(Source::Arena, format!("{text} {why}"), false)
        }
        Look::Barred { none_served: false, why } => {
            failed(Source::Arena, barred_said(None, false, current, &why), false)
        }
        Look::Failed(e) => failed(Source::Arena, e, true),
    }
}

/// Asks (or, unless `asked`, reads what was found within the day) and says what it found.
async fn check(me: &Updates, sh: &Shared, asked: bool) {
    let current = ca_core::VERSION;
    let file = sh.paths.data.join("update-check.json");
    let policy = me.policy(sh, asked);
    let arena = sh.arena.as_ref();
    let github = Releases::from_env(sh.settings.env());
    let mirror = arena.map(|a| Releases::mirror(a.base(), sh.ca.as_deref()));
    let rid = rid();
    let sources = Sources { arena, github: &github, mirror: mirror.as_ref(), rid: &rid };
    let wait = if asked { Duration::from_secs(30) } else { WAIT };
    let Some(Asked { version, source, error, .. }) =
        ask(&file, chrono::Utc::now(), &sources, policy, wait, &sh.notices).await
    else {
        return;
    };
    // A look that failed leaves what an earlier one found, and is said only to whoever asked.
    if error.is_some() && !asked {
        return;
    }
    let found = if error.is_some() {
        me.inner.lock().ok().and_then(|i| i.found.clone())
    } else {
        let v = version.filter(|v| newer(v, current)).map(|v| (v, source));
        me.found(v.clone());
        if let Some((v, s)) = &v {
            crate::log::line(&said(v, current, *s));
        }
        v
    };
    let mut reply = json!({
        "type": "update_checked",
        "available": found.is_some(),
        "version": found.as_ref().map(|f| &f.0),
        "current": current,
        "said": found.as_ref().map(|(v, s)| said(v, current, *s)),
        "asked": asked,
        "alone": auto::alone(&sh.settings, me.exe().as_deref(), found.as_ref().map(|f| f.1)),
        "how": found.as_ref().and_then(|_| me.exe()).map(|exe| auto::how(&exe)),
    });
    if let Some((_, s)) = &found {
        reply["source"] = json!(s.name());
    }
    if let Some(e) = error {
        reply["error"] = json!(e);
    }
    send(&sh.out, reply);
}

/// What a look found, kept for the day: the newer version (none: nothing newer, or the look failed), where from
/// (`source`, when GitHub), the Arena signed in to when it looked (`arena`, its address; none: none was) and, when
/// the Arena serves no builds, its address (`no_builds`: its person was told).
fn keep(
    file: &Path,
    now: chrono::DateTime<chrono::Utc>,
    version: Option<&str>,
    no_builds: Option<&str>,
    source: Source,
    arena: Option<&str>,
) {
    keep_as(file, now, version, no_builds, source, arena, false);
}

/// A look that reached nobody (GitHub, or the mirror after it), kept as [`keep`] keeps one that found nothing, and
/// marked: it stands for [`UNREACHED`] only.
fn keep_unreached(file: &Path, now: chrono::DateTime<chrono::Utc>, source: Source, arena: Option<&str>) {
    keep_as(file, now, None, None, source, arena, true);
}

/// When the look kept in `file` was made, when it reached nobody.
fn unreached_at(file: &Path) -> Option<chrono::DateTime<chrono::Utc>> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let at = chrono::DateTime::parse_from_rfc3339(v["checked"].as_str()?).ok()?;
    (v["unreached"] == true).then(|| at.with_timezone(&chrono::Utc))
}

fn keep_as(
    file: &Path,
    now: chrono::DateTime<chrono::Utc>,
    version: Option<&str>,
    no_builds: Option<&str>,
    source: Source,
    arena: Option<&str>,
    unreached: bool,
) {
    let mut kept = json!({"checked": now.to_rfc3339(), "version": version});
    if unreached {
        kept["unreached"] = json!(true);
    }
    if let Some(base) = no_builds {
        kept["no_builds"] = json!(base);
    }
    if source != Source::Arena {
        kept["source"] = json!(source.name());
    }
    if let Some(base) = arena {
        kept["arena"] = json!(base);
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, kept.to_string());
}

/// The Arena at `base` serves no builds: kept, and whether that is new (its person is still to be told). Told once
/// for each Arena: again only after it served builds in between, or for another Arena.
fn kept_none(file: &Path, base: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    let before: Option<Value> = std::fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok());
    let told = before.as_ref().and_then(|v| v["no_builds"].as_str()) == Some(base);
    keep(file, now, None, Some(base), Source::Arena, Some(base));
    !told
}

/// The Arena at `base` serves no builds: kept in `file`, and said. To whoever asked, the sentence (the reply's
/// error); to someone who did not, once for each Arena, among the background work's notices (a toast), and None.
fn none_served(
    file: &Path,
    base: &str,
    current: &str,
    now: chrono::DateTime<chrono::Utc>,
    asked: bool,
    notices: &crate::session::Notices,
) -> Option<String> {
    let first = kept_none(file, base, now);
    let text = serves_none(base, current);
    if asked {
        return Some(text);
    }
    if first {
        crate::log::line(&text);
        if let Ok(mut n) = notices.lock() {
            n.push((false, text));
        }
    }
    None
}

/// What a look within the day found, as it may stand for this one, signed in to the Arena at `arena` (None: none):
/// nothing for whoever asks, or while this process drives a window on another computer; GitHub's only while GitHub
/// may still be asked; and never a version of the other client ([`other_client`]) an Arena listed.
fn kept(
    file: &Path,
    now: chrono::DateTime<chrono::Utc>,
    arena: Option<&str>,
    policy: &Policy,
) -> Option<(Option<String>, Source)> {
    if policy.asked || policy.serving {
        return None;
    }
    let (version, source) = recent(file, now, arena)?;
    if source == Source::GitHub && policy.github_barred().is_some() {
        return None;
    }
    if source == Source::Mirror && (arena.is_none() || policy.mirror_barred().is_some()) {
        return None;
    }
    Some((version.filter(|v| source != Source::Arena || !other_client(v)), source))
}

/// What was found within the day (`None` inside: nothing newer), and where, from the file it is kept in: only when
/// it was found signed in to the same Arena as now (`arena`; None: none), so that a look made signed out, or of
/// another Arena, is made again.
fn recent(file: &Path, now: chrono::DateTime<chrono::Utc>, arena: Option<&str>) -> Option<(Option<String>, Source)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    if v["arena"].as_str() != arena {
        return None;
    }
    let at = chrono::DateTime::parse_from_rfc3339(v["checked"].as_str()?).ok()?;
    let age = now.signed_duration_since(at);
    // A source this version does not know (a later one's) is asked again.
    let source = match v["source"].as_str() {
        None => Source::Arena,
        Some(s) => [Source::Arena, Source::GitHub, Source::Mirror].into_iter().find(|k| k.name() == s)?,
    };
    (age >= chrono::TimeDelta::zero() && age < chrono::TimeDelta::days(1))
        .then(|| (v["version"].as_str().map(str::to_string), source))
}

/// The daily update in the background (`auto`), when it is due and wanted, waited for beside the driver's work; then
/// what came of it is said: a version in place as an update done, the rest among the background work's notices.
async fn by_itself(me: &Updates, sh: &Shared) {
    let (settings, data) = (sh.settings.clone(), sh.paths.data.clone());
    let news = tokio::task::spawn_blocking(move || auto::look(&settings, &data)).await.unwrap_or_default();
    // The session may be another by now.
    let sh = me.latest().unwrap_or_else(|| sh.clone());
    for n in news {
        if let Some(version) = n.installed {
            if let Ok(mut i) = me.inner.lock() {
                i.installed = Some(version.clone());
            }
            send(&sh.out, installed_said(&version, &n.said));
        } else if !n.offer
            && let Ok(mut q) = sh.notices.lock()
        {
            // An offer has its button, and was made already.
            q.push((false, n.said));
        }
    }
}

/// A version put in place with nobody clicking (`alone`): said, and nothing is asked.
pub fn installed_said(version: &str, said: &str) -> Value {
    let program = crate::own::path().map(|p| p.display().to_string());
    json!({"type": "update_done", "version": version, "program": program, "said": said, "alone": true})
}

/// The update put in place and said, or why not. Where it comes from is found again here, as a look finds it.
async fn install_now(me: &Updates, sh: &Shared) {
    let out = sh.out.clone();
    let shown = me.inner.lock().ok().and_then(|i| i.found.clone());
    // Seen at once: the system's password dialog, or a manager, says nothing of its own meanwhile.
    if let Some((version, _)) = &shown {
        send(&out, json!({"type": "update_progress", "version": version, "pct": 0}));
    }
    let Some(exe) = me.exe() else {
        send(&out, json!({"type": "update_done", "error": "This program's own path is not known: nothing changed."}));
        return;
    };
    if ca_core::inside::vscode() {
        send(&out, json!({"type": "update_done", "error": package_owned(&exe)}));
        return;
    }
    let mut last = None;
    let progress = |version: &str, pct: u8| {
        if last != Some(pct) {
            last = Some(pct);
            send(&out, json!({"type": "update_progress", "version": version, "pct": pct}));
        }
    };
    let current = ca_core::VERSION;
    let arena = sh.arena.as_ref();
    let github = Releases::from_env(sh.settings.env());
    let mirror = arena.map(|a| Releases::mirror(a.base(), sh.ca.as_deref()));
    let rid = rid();
    let sources = Sources { arena, github: &github, mirror: mirror.as_ref(), rid: &rid };
    let policy = me.policy(sh, true);
    let found = look(&sources, policy, Duration::from_secs(30)).await;
    let ready = auto::ready(&sh.paths.data);
    let to = Target {
        exe: &exe,
        ca: sh.ca.as_deref(),
        current,
        rid: &rid,
        how: How { ready: Some(&ready), ..How::default() },
    };
    match auto::by_a_click(&sh.paths.data, &sources, &policy, found, shown.as_ref(), &to, progress).await {
        Outcome::Done(done) => {
            crate::log::line(&done.said);
            if let Ok(mut i) = me.inner.lock() {
                i.installed = Some(done.version.clone());
            }
            send(
                &out,
                json!({"type": "update_done", "version": done.version,
                       "program": crate::own::path().unwrap_or(exe).display().to_string(),
                       "said": done.said}),
            );
        }
        Outcome::Offer { version, source, before } => {
            // What was offered is not this: it is offered now, said as what it is, and the next click takes it.
            let offer = said(&version, current, source);
            me.found(Some((version.clone(), source)));
            let error = offer_said(before.as_deref(), &offer);
            crate::log::line(&error);
            send(&out, json!({"type": "update_done", "error": error}));
            send(
                &out,
                json!({"type": "update_checked", "available": true, "version": version, "current": current,
                       "said": offer, "source": source.name(), "asked": true}),
            );
        }
        Outcome::Failed(error) | Outcome::Unfit { said: error, .. } => {
            crate::log::line(&error);
            send(&out, json!({"type": "update_done", "error": error}));
        }
    }
}

/// What is said when the newer Code Arena found is not the one offered (`offer`: what it is), after why the one
/// offered could not be had (`before`).
pub fn offer_said(before: Option<&str>, offer: &str) -> String {
    join(
        before.unwrap_or_default(),
        Some(&format!("Nothing changed: the newer Code Arena is not the one offered before. {offer}")),
    )
    .trim_start()
    .to_string()
}

/// The program an update replaces: its path, the CA trusted for the Arena, its version and its system.
pub struct Target<'a> {
    pub exe: &'a Path,
    pub ca: Option<&'a Path>,
    pub current: &'a str,
    pub rid: &'a str,
    pub how: How<'a>,
}

/// With what care an update is put in place.
#[derive(Debug, Clone, Copy, Default)]
pub struct How<'a> {
    /// Nobody clicked: only what is signed by a key or a CA this program was given is taken.
    pub alone: bool,
    /// The folder an archive fetched before may lie in; it is taken only when it matches the release's list as it is now.
    pub ready: Option<&'a Path>,
    /// The new program is not started before it counts: a test's is no program.
    #[cfg(test)]
    pub untried: bool,
}

impl How<'_> {
    /// Whether the program at `path` starts and says it is `version`.
    fn starts(&self, path: &Path, version: &str) -> Result<(), String> {
        #[cfg(test)]
        if self.untried {
            return Ok(());
        }
        match said_version(path) {
            Ok(v) if v == version => Ok(()),
            Ok(v) => Err(format!("it says it is {v}")),
            Err(e) => Err(e),
        }
    }
}

/// The most a program may take to say its version: it is read from the disk for the first time.
const SAYS: Duration = Duration::from_secs(30);

/// The version the program at `path` says it is (`--version`), or why it says none.
pub fn said_version(path: &Path) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(path);
    c.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    crate::resident::quiet(&mut c);
    let until = std::time::Instant::now() + SAYS;
    let mut child = loop {
        match c.spawn() {
            Ok(child) => break child,
            // Just written here: another program started meanwhile has the file open for a moment still.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("it does not start: {e}")),
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not say its version in time".into());
            }
        }
    };
    let mut said = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(1024).read_to_string(&mut said);
    }
    let version = said.lines().next().and_then(|l| l.strip_prefix("code-arena ")).map(str::trim);
    match version.filter(|v| status.success() && version_ok(v)) {
        Some(v) => Ok(v.to_string()),
        None => Err(format!("it does not say its version ({status})")),
    }
}

/// What Update Now (or `code-arena update`) came to.
#[derive(Debug)]
pub enum Outcome {
    Done(Installed),
    /// Nothing changed: the newer Code Arena found is not the one offered before, and is offered now; `before`: why
    /// the one offered could not be had.
    Offer {
        version: String,
        source: Source,
        before: Option<String>,
    },
    Failed(String),
    /// Version `version` does not run on this computer, and the one before is in place.
    Unfit {
        version: String,
        said: String,
    },
}

/// What `look` found put in place of the program, when it is what was offered (`shown`): the Arena's build, or a
/// release from GitHub or the mirror. When GitHub's download fails or is refused, the same version from the mirror
/// (when the policy lets it be asked); a newer one there that is not it is offered instead.
pub async fn put_in_place(
    sources: &Sources<'_>,
    policy: &Policy,
    found: Look,
    shown: Option<&(String, Source)>,
    to: &Target<'_>,
    mut progress: impl FnMut(&str, u8),
) -> Outcome {
    let (current, rid) = (to.current, to.rid);
    let failed = Outcome::Failed;
    match found {
        Look::Arena(builds) => match sources.arena {
            Some(arena) => match trust(to.exe, to.ca) {
                Ok(trust) => {
                    crate::log::line(&format!("Updating Code Arena {current} from {}", arena.base()));
                    let done =
                        install(arena, &builds, to.exe, current, rid, &trust, UnixTime::now(), to.how, progress).await;
                    done.map_or_else(|f| refused(builds.version.clone(), f), Outcome::Done)
                }
                Err(e) => failed(e),
            },
            None => failed("Not signed in to an Arena yet: nothing changed.".into()),
        },
        Look::GitHub(Ok(version)) => {
            let mirror = sources.mirror(policy);
            match (shown, mirror) {
                (Some(s), _) if informed(Some(s), &version) => {
                    crate::log::line(&format!("Updating Code Arena {current} from {RELEASES}"));
                    match github::install_or_say(sources.github, &version, to, &mut progress).await {
                        Ok(done) => Outcome::Done(done),
                        Err(f) => match mirror {
                            Some(m) if f.elsewhere => from_mirror(m, &version, Some(f.said), to, progress).await,
                            _ => refused(version, f),
                        },
                    }
                }
                // Offered from the mirror (GitHub was not reached, or its download failed), and GitHub now names
                // another: the one offered is put in place, as offered (offering GitHub's instead would go back and
                // forth while its download fails), and a newer one GitHub names is said.
                (Some((v, Source::Mirror)), Some(m)) if newer(v, current) => {
                    match from_mirror(m, v, None, to, progress).await {
                        Outcome::Done(mut done) if newer(&version, v) => {
                            done.said = format!(
                                "{} GitHub now lists Code Arena {version}, which is newer: it is offered when Code \
                                 Arena looks for updates again.",
                                done.said
                            );
                            Outcome::Done(done)
                        }
                        o => o,
                    }
                }
                _ if newer(&version, current) => Outcome::Offer { version, source: Source::GitHub, before: None },
                _ => failed(format!("Code Arena {current} is the newest on GitHub.")),
            }
        }
        Look::Mirror { version: Ok(version), github } => match sources.mirror(policy) {
            Some(m) if informed(shown, &version) => from_mirror(m, &version, None, to, progress).await,
            Some(_) if newer(&version, current) => Outcome::Offer { version, source: Source::Mirror, before: None },
            Some(_) => failed(format!("Code Arena {current} is the newest on your Arena's mirror of the releases.")),
            None => failed(github),
        },
        Look::Mirror { version: Err(e), github } => failed(format!("{github} {e}")),
        Look::GitHub(Err(e)) | Look::Failed(e) => failed(e),
        Look::Barred { none_served, why } => {
            failed(barred_said(sources.arena.map(|a| a.base()), none_served, current, &why))
        }
        Look::Off if policy.serving => {
            failed("This Code Arena drives a window on another computer: update Code Arena on that computer.".into())
        }
        Look::Off => failed("Nobody was asked for a newer Code Arena.".into()),
    }
}

/// A release that was not put in place, for `f`.
fn refused(version: String, f: github::Failure) -> Outcome {
    if f.unfit { Outcome::Unfit { version, said: f.said } } else { Outcome::Failed(f.said) }
}

/// Release `want` from the Arena's mirror `m` put in place, when the mirror holds it; a newer one there is offered
/// instead. `before`: why it was not had from GitHub, said first.
async fn from_mirror(
    m: &Releases,
    want: &str,
    before: Option<String>,
    to: &Target<'_>,
    progress: impl FnMut(&str, u8),
) -> Outcome {
    let (current, rid) = (to.current, to.rid);
    let said = |e: String| Outcome::Failed(join(before.as_deref().unwrap_or_default(), Some(&e)).trim().to_string());
    match m.listed_version(rid).await {
        Ok(v) if v == want => {
            crate::log::line(&format!("Updating Code Arena {current} from {}", m.who()));
            match github::install_or_say(m, &v, to, progress).await {
                Ok(done) => Outcome::Done(done),
                Err(f) if f.unfit => refused(v, f),
                Err(f) => said(f.said),
            }
        }
        Ok(v) if newer(&v, current) => Outcome::Offer { version: v, source: Source::Mirror, before },
        Ok(v) => said(format!(
            "Your Arena's mirror of the releases holds Code Arena {v}, which is not newer than this one ({current})."
        )),
        Err(e) => said(e),
    }
}

/// Whether the person was offered exactly this version of Code Arena's releases (from GitHub or the mirror, and so
/// told how it is checked) before asking to install it.
fn informed(shown: Option<&(String, Source)>, version: &str) -> bool {
    shown.is_some_and(|(v, s)| s.releases() && v == version)
}

/// `code-arena update [--check]`: asks as Check for Updates does (the Arena, GitHub, the Arena's mirror of the
/// releases, as the settings let), says what it found and, without `--check`, puts it in place as Update Now does.
/// 0 when the answer was had (and the update, when one was to be made, is in place); 1 when nothing could be asked or
/// the update failed.
pub async fn command(app: &crate::app::App, check_only: bool) -> anyhow::Result<i32> {
    let exe = own_exe();
    use crate::installed::{Manager, Way};
    let way = exe.as_deref().map(crate::installed::of);
    let others = matches!(way, Some(Way::Package(Manager::VsCode) | Way::Window));
    if let Some(said) = way.and_then(Way::refusal).filter(|_| others || !check_only) {
        eprintln!("{said}");
        if !others {
            for line in auto::status(&app.settings, &app.paths.data) {
                println!("{line}");
            }
        }
        return Ok(1);
    }
    let code = asked(app, check_only, exe).await?;
    if check_only {
        println!();
        for line in auto::status(&app.settings, &app.paths.data) {
            println!("{line}");
        }
    }
    Ok(code)
}

/// The look a person asked for, and (unless `check_only`) its update put in place.
async fn asked(app: &crate::app::App, check_only: bool, exe: Option<PathBuf>) -> anyhow::Result<i32> {
    let current = ca_core::VERSION;
    let policy = Policy::of(&app.settings, exe.as_deref(), true);
    let arena = app.arena().ok();
    let github = Releases::from_env(app.settings.env());
    let mirror = arena.as_ref().map(|a| Releases::mirror(a.base(), app.ca()));
    let rid = rid();
    let sources = Sources { arena: arena.as_ref(), github: &github, mirror: mirror.as_ref(), rid: &rid };
    let found = look(&sources, policy, Duration::from_secs(30)).await;
    let base = arena.as_ref().map(|a| a.base());
    let offer = match &found {
        Look::Arena(b) if !other_client(&b.version) && newer(&b.version, current) && b.of(&rid).is_some() => {
            (b.version.clone(), Source::Arena)
        }
        Look::Arena(b) => {
            println!("{}", offered(b, base.unwrap_or_default(), current, &rid));
            return Ok(0);
        }
        Look::GitHub(Ok(v)) if newer(v, current) => (v.clone(), Source::GitHub),
        Look::Mirror { version: Ok(v), .. } if newer(v, current) => (v.clone(), Source::Mirror),
        Look::GitHub(Ok(_)) => {
            println!("Code Arena {current} is the newest on GitHub.");
            return Ok(0);
        }
        Look::Mirror { version: Ok(_), .. } => {
            println!("Code Arena {current} is the newest on your Arena's mirror of the releases.");
            return Ok(0);
        }
        Look::GitHub(Err(e)) | Look::Failed(e) => {
            eprintln!("{e}");
            return Ok(1);
        }
        Look::Mirror { version: Err(e), github } => {
            eprintln!("{github} {e}");
            return Ok(1);
        }
        Look::Barred { none_served, why } => {
            eprintln!("{}", barred_said(base, *none_served, current, why));
            return Ok(1);
        }
        Look::Off => {
            eprintln!("Nobody was asked for a newer Code Arena.");
            return Ok(1);
        }
    };
    println!("{}", said(&offer.0, current, offer.1));
    if check_only {
        return Ok(0);
    }
    let Some(exe) = exe else {
        eprintln!("This program's own path is not known: nothing changed.");
        return Ok(1);
    };
    let ready = auto::ready(&app.paths.data);
    let to = Target { exe: &exe, ca: app.ca(), current, rid: &rid, how: How { ready: Some(&ready), ..How::default() } };
    let mut last = None;
    let progress = |version: &str, pct: u8| {
        if pct.is_multiple_of(10) && last != Some(pct) {
            last = Some(pct);
            eprintln!("Downloading Code Arena {version}: {pct}%");
        }
    };
    match auto::by_a_click(&app.paths.data, &sources, &policy, found, Some(&offer), &to, progress).await {
        Outcome::Done(done) => {
            println!("{}", done.said);
            Ok(0)
        }
        Outcome::Offer { version, source, before } => {
            eprintln!("{}", offer_said(before.as_deref(), &said(&version, current, source)));
            eprintln!("Run code-arena update again to take it.");
            Ok(1)
        }
        Outcome::Failed(e) | Outcome::Unfit { said: e, .. } => {
            eprintln!("{e}");
            Ok(1)
        }
    }
}

/// What the Arena's mirror of the releases holds, in one line (`code-arena doctor`): its signed release's version, or
/// why it is not asked or could not be read.
pub async fn mirror_said(arena: &str, ca: Option<&Path>, policy: &Policy) -> String {
    match policy.mirror_barred() {
        Some(why) if !why.is_empty() => return why,
        Some(_) if policy.pinned => return format!("Not asked: {SIGNING_CA_FILE} is beside this Code Arena."),
        Some(_) => return "Not asked: this Code Arena runs from its build folder.".into(),
        None => {}
    }
    let m = match Releases::mirror(arena, ca) {
        Ok(m) => m,
        Err(e) => return e,
    };
    let current = ca_core::VERSION;
    match tokio::time::timeout(Duration::from_secs(10), m.listed_version(&rid())).await {
        Ok(Ok(v)) if newer(&v, current) => {
            format!("Code Arena {v}, signed with the release key: newer than this one ({current}).")
        }
        Ok(Ok(v)) => format!("Code Arena {v}, signed with the release key (this is {current})."),
        Ok(Err(e)) => e,
        Err(_) => "Your Arena's mirror of the releases did not answer in time.".into(),
    }
}

/// The release keys this build has, in one line (`code-arena doctor`).
pub fn key_said() -> String {
    match signed::Signing::compiled() {
        signed::Signing::Absent => "None in this build: GitHub's releases are checked against their SHA256SUMS only, \
                                    and no Arena mirror of them is used."
            .into(),
        signed::Signing::Keys(k) => format!(
            "{} in this build: releases from GitHub and from your Arena's mirror must be signed with {}.",
            if k.len() == 1 { "One key".to_string() } else { format!("{} keys", k.len()) },
            if k.len() == 1 { "it" } else { "one of them" }
        ),
        signed::Signing::Broken(why) => {
            format!("It cannot be used ({why}): every update from the releases is refused.")
        }
    }
}

/// Whom an Arena's build is checked against: the signing CA kept beside the program, else the CA trusted for the
/// Arena (`ca`), else the system's.
fn trust(exe: &Path, ca: Option<&Path>) -> Result<Trust, String> {
    let pinned = exe.parent().map(|d| d.join(SIGNING_CA_FILE)).filter(|f| f.is_file());
    match pinned.or_else(|| ca.map(Path::to_path_buf)) {
        Some(f) => std::fs::read(&f)
            .map(Trust::Pem)
            .map_err(|e| format!("The signing CA {} could not be read ({e}): nothing changed.", f.display())),
        None => Ok(Trust::System),
    }
}

/// Why a program that another keeps up to date (a package manager, VS Code) is not replaced here.
fn package_owned(exe: &Path) -> Option<String> {
    crate::installed::of(exe).refusal()
}

/// Why the program at `exe` is not one an update replaces, or Ok.
fn replaceable(exe: &Path) -> Result<(), String> {
    if let Some(said) = package_owned(exe) {
        return Err(said);
    }
    let name = exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name != "code-arena" || crate::log::built_here(exe) {
        return Err(format!(
            "This Code Arena runs from its build folder: build it again, or download it from {RELEASES}."
        ));
    }
    Ok(())
}

/// Whom a build's signature is checked against.
pub enum Trust {
    /// The CAs in this PEM.
    Pem(Vec<u8>),
    /// The system's.
    System,
}

/// An update put in place.
#[derive(Debug)]
pub struct Installed {
    pub version: String,
    pub said: String,
}

/// The Arena's newer build (of those it lists, `builds`) put in `exe`'s place: downloaded beside it, checked, made
/// runnable, renamed over it. What it did, or why it did not (nothing is changed then), and whether that is because
/// the build does not run on this computer.
#[allow(clippy::too_many_arguments)]
pub async fn install(
    arena: &ca_arena::ArenaClient,
    builds: &ca_arena::downloads::Builds,
    exe: &Path,
    current: &str,
    rid: &str,
    trust: &Trust,
    now: UnixTime,
    how: How<'_>,
    mut progress: impl FnMut(&str, u8),
) -> Result<Installed, github::Failure> {
    replaceable(exe)?;
    if other_client(&builds.version) {
        return Err(other_client_said(arena.base(), &builds.version, current).into());
    }
    let Some(build) = builds.of(rid).filter(|_| newer(&builds.version, current)) else {
        return Err(format!("Code Arena {current} is the newest this Arena has for {rid}.").into());
    };
    let version = builds.version.clone();
    // Any CA of the system's may stand behind a certificate for code signing: without a click, only the one CA that was
    // put beside this program for it.
    let pinned = exe.parent().is_some_and(|d| d.join(SIGNING_CA_FILE).is_file());
    if how.alone && !(builds.signed() && pinned) {
        return Err(
            format!("Code Arena {version} from Arena is not put in place without a click: nothing changed.").into()
        );
    }
    let temporary = with_suffix(exe, ".new");
    let fetched = fetch(arena, rid, build.size, &temporary, |pct| progress(&version, pct)).await;
    let checked = fetched.and_then(|(length, sum)| {
        let want = build.sha256.as_deref().unwrap_or("");
        if (build.size > 0 && length != build.size) || (!want.is_empty() && !want.eq_ignore_ascii_case(&sum)) {
            return Err(format!(
                "The download did not match what Arena lists ({length} bytes, SHA-256 {}…): nothing changed. Try again.",
                &sum[..12]
            ));
        }
        Ok(sum)
    });
    let sum = match checked {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(e.into());
        }
    };
    if builds.signed() {
        let file = exe.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let problem = match signed_files(arena).await {
            Ok((sums, sig, pem)) => signature_problem(&sums, &sig, &pem, trust, &format!("{rid}/{file}"), &sum, now),
            Err(e) => Some(format!("Arena did not give the signature: {e}")),
        };
        if let Some(p) = problem {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("The download is not the one Arena's CA signed ({p}): nothing changed.").into());
        }
    }
    let tried = runnable(&temporary).map_err(|e| e.to_string()).and_then(|()| how.starts(&temporary, &version));
    if let Err(e) = tried {
        let _ = std::fs::remove_file(&temporary);
        return Err(github::Failure::unfit(format!(
            "Code Arena {version} does not run on this computer ({e}): nothing changed."
        )));
    }
    // On the disk before it takes the program's name.
    let _ = std::fs::File::open(&temporary).and_then(|f| f.sync_all());
    let aside = with_suffix(exe, ".old");
    if let Err((e, back)) = github::swap_one(&temporary, exe, &aside, true) {
        let _ = std::fs::remove_file(&temporary);
        return Err(github::failed_said(exe, &e, back).into());
    }
    if let Err(e) = how.starts(exe, &version) {
        let back = github::put_back(&[(exe.to_path_buf(), Some(aside))]);
        return Err(github::Failure::unfit(github::did_not_start(&version, &e, back)));
    }
    let by = if builds.signed() { ", signed by Arena's CA" } else { "" };
    Ok(Installed { said: format!("Code Arena {current} → {version}{by}: restart to run it."), version })
}

/// `path` with `suffix` after its name (`code-arena.new`, `code-arena.exe.old`).
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// The build downloaded to `to`: its length and SHA-256, counted as it comes.
async fn fetch(
    arena: &ca_arena::ArenaClient,
    name: &str,
    size: u64,
    to: &Path,
    mut progress: impl FnMut(u8),
) -> Result<(u64, String), String> {
    // A new file: never through a link somebody left under that name.
    let _ = std::fs::remove_file(to);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(|e| format!("The download could not be written ({e}): nothing changed."))?;
    let (mut hash, mut length, mut failed) = (Sha256::new(), 0u64, None);
    progress(0);
    let whole = arena
        .download(name, |piece, said| {
            if let Err(e) = file.write_all(piece) {
                failed = Some(e);
                return false;
            }
            hash.update(piece);
            length += piece.len() as u64;
            let of = if size > 0 { size } else { said.unwrap_or(0) };
            if let Some(pct) = length.saturating_mul(100).checked_div(of) {
                progress(pct.min(100) as u8);
            }
            true
        })
        .await;
    match (whole, failed) {
        (_, Some(e)) => Err(format!("The download could not be written ({e}): nothing changed.")),
        (Err(e), _) => Err(format!("Arena did not give the build ({e}): try again in a moment.")),
        (Ok(_), None) => {
            file.flush().map_err(|e| format!("The download could not be written ({e}): nothing changed."))?;
            Ok((length, hash.finalize().iter().map(|b| format!("{b:02x}")).collect()))
        }
    }
}

/// The builds' list, its signature and the certificate that made it.
async fn signed_files(arena: &ca_arena::ArenaClient) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), ca_arena::ArenaError> {
    Ok((
        arena.download_bytes("SHA256SUMS").await?,
        arena.download_bytes("SHA256SUMS.sig").await?,
        arena.download_bytes("code-signing.crt").await?,
    ))
}

/// This program's own path, its links resolved: started through a link (macOS may give the link's path), the
/// signing CA beside the real program is found, and the program is replaced rather than the link.
pub fn own_exe() -> Option<PathBuf> {
    crate::own::started().map(resolved)
}

/// `p` with its links resolved, or as it is when that fails. On Unix only: on Windows it would give a `\\?\` path,
/// and a program there is not started through a link.
fn resolved(p: PathBuf) -> PathBuf {
    if cfg!(unix) { std::fs::canonicalize(&p).unwrap_or(p) } else { p }
}

/// The checked download made a program (on Unix).
fn runnable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = path;
    Ok(())
}

/// id-kp-codeSigning, 1.3.6.1.5.5.7.3.3, as DER writes it.
const CODE_SIGNING: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x03];

/// Why a build is not the one Arena's CA signed, or None when it is: the certificate (the first in `pem`, the rest
/// its chain) is one for code signing from a CA `trust` holds; the builds' list (`sums`) is signed with its key
/// (RSA PKCS#1 v1.5, SHA-256: `signature`); and this build's SHA-256 is in the list as `sha256sum` writes it
/// (`{sum}  {entry}`).
pub fn signature_problem(
    sums: &[u8],
    signature: &[u8],
    pem: &[u8],
    trust: &Trust,
    entry: &str,
    sum: &str,
    now: UnixTime,
) -> Option<String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem).filter_map(Result::ok).collect();
    let Some((leaf, chain)) = certs.split_first() else { return Some("no certificate came with it".into()) };
    let roots: Vec<CertificateDer<'static>> = match trust {
        Trust::Pem(p) => CertificateDer::pem_slice_iter(p).filter_map(Result::ok).collect(),
        Trust::System => rustls_native_certs::load_native_certs().certs,
    };
    let anchors: Vec<_> = roots.iter().filter_map(|c| webpki::anchor_from_trusted_cert(c).ok()).collect();
    if anchors.is_empty() {
        return Some("there is no CA to check it with".into());
    }
    let Ok(cert) = webpki::EndEntityCert::try_from(leaf) else {
        return Some("its certificate could not be read".into());
    };
    let algs = webpki::ALL_VERIFICATION_ALGS;
    let usage = webpki::KeyUsage::required(CODE_SIGNING);
    if let Err(e) = cert.verify_for_usage(algs, &anchors, chain, now, usage, None, None) {
        return Some(format!("its certificate is not one for code signing from the Arena's signing CA: {e}"));
    }
    if cert.verify_signature(webpki::ring::RSA_PKCS1_2048_8192_SHA256, sums, signature).is_err() {
        return Some("the builds' list is not the one its certificate signed".into());
    }
    let line = format!("{sum}  {entry}");
    let listed = String::from_utf8_lossy(sums).lines().any(|l| l.trim_end_matches('\r') == line);
    (!listed).then(|| format!("{entry} is not in the list signed"))
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    pub(super) const CA: &[u8] = include_bytes!("../tests/fixtures/update/ca.pem");
    const OTHER_CA: &[u8] = include_bytes!("../tests/fixtures/update/other-ca.pem");
    const CERT: &[u8] = include_bytes!("../tests/fixtures/update/code-signing.crt");
    const SUMS: &[u8] = include_bytes!("../tests/fixtures/update/SHA256SUMS");
    pub(super) const SIG: &[u8] = include_bytes!("../tests/fixtures/update/SHA256SUMS.sig");
    pub(super) const BUILD: &[u8] = include_bytes!("../tests/fixtures/update/build");

    fn sum_of(b: &[u8]) -> String {
        Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn now() -> UnixTime {
        UnixTime::since_unix_epoch(Duration::from_secs(1_800_000_000))
    }

    #[test]
    fn versions_are_compared_as_numbers_with_a_pre_release_first() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("v1.2.3", "1.2.2"));
        assert!(newer("1.2.3", "1.2.3-beta"));
        assert!(newer("1.2.3-rc2", "1.2.3-rc1"));
        assert!(!newer("1.2.3", "1.2.3"));
        assert!(!newer("1.2.3-beta", "1.2.3"));
        assert!(!newer("garbage", "1.0.0"));
        assert_eq!(said("9.1.0", "9.0.0", Source::Arena), "Code Arena 9.1.0 is available from Arena (this is 9.0.0).");
    }

    #[test]
    fn the_system_is_named_as_the_builds_are() {
        let r = rid();
        assert!(["linux-", "osx-", "win-"].iter().any(|p| r.starts_with(p)) || r.contains('-'), "{r}");
    }

    #[test]
    fn what_arena_said_within_the_day_is_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        assert_eq!(recent(&file, now, None), None);
        std::fs::write(&file, json!({"checked": now.to_rfc3339(), "version": "9.9.9"}).to_string()).expect("write");
        assert_eq!(recent(&file, now, None), Some((Some("9.9.9".into()), Source::Arena)));
        assert_eq!(recent(&file, now + chrono::TimeDelta::days(2), None), None);
    }

    #[test]
    fn an_arena_that_serves_no_builds_is_told_once_and_not_asked_again_that_day() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("data").join("update-check.json");
        let now = chrono::Utc::now();
        assert!(kept_none(&file, "https://a.example", now), "told the first time");
        assert_eq!(
            recent(&file, now, Some("https://a.example")),
            Some((None, Source::Arena)),
            "not asked again within the day"
        );
        let tomorrow = now + chrono::TimeDelta::days(2);
        assert_eq!(recent(&file, tomorrow, Some("https://a.example")), None, "asked again the next day");
        assert!(!kept_none(&file, "https://a.example", tomorrow), "but not told again");
        assert!(kept_none(&file, "https://b.example", tomorrow), "another Arena is told");
        keep(&file, tomorrow, None, None, Source::Arena, Some("https://b.example"));
        assert!(kept_none(&file, "https://b.example", tomorrow), "and again after it served builds");
        let said = serves_none("https://a.example", "1.0.0");
        assert!(said.starts_with("This Arena (https://a.example) serves no Code Arena builds"), "{said}");
        assert!(said.contains(RELEASES), "{said}");
    }

    #[test]
    fn whoever_asks_is_told_each_time_and_someone_who_did_not_once() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let notices: crate::session::Notices = Default::default();
        let now = chrono::Utc::now();
        let said = serves_none("https://a.example", "1.0.0");
        assert_eq!(none_served(&file, "https://a.example", "1.0.0", now, false, &notices), None);
        let tomorrow = now + chrono::TimeDelta::days(2);
        assert_eq!(none_served(&file, "https://a.example", "1.0.0", tomorrow, false, &notices), None);
        assert_eq!(*notices.lock().expect("notices"), vec![(false, said.clone())], "told once");
        assert_eq!(none_served(&file, "https://a.example", "1.0.0", tomorrow, true, &notices), Some(said.clone()));
        assert_eq!(none_served(&file, "https://a.example", "1.0.0", tomorrow, true, &notices), Some(said));
        assert_eq!(notices.lock().expect("notices").len(), 1, "asking adds no toast of the background's");
        let fresh: crate::session::Notices = Default::default();
        let other = dir.path().join("other.json");
        assert!(none_served(&other, "https://b.example", "1.0.0", now, true, &fresh).is_some());
        assert_eq!(none_served(&other, "https://b.example", "1.0.0", now, false, &fresh), None);
        assert!(fresh.lock().expect("notices").is_empty(), "who asked first was told: not again unasked");
    }

    #[test]
    fn what_arena_offers_is_said_in_one_line() {
        let b: ca_arena::downloads::Builds =
            serde_json::from_value(json!({"version": "2.0.0", "builds": [{"rid": "linux-x64"}]})).expect("builds");
        let a = "https://a.example";
        assert_eq!(offered(&b, a, "1.0.0", "linux-x64"), said("2.0.0", "1.0.0", Source::Arena));
        assert_eq!(offered(&b, a, "1.0.0", "win-x64"), "Code Arena 1.0.0 is the newest this Arena has for win-x64.");
        assert_eq!(
            offered(&b, a, "2.0.0", "linux-x64"),
            "Code Arena 2.0.0 is the newest this Arena has for linux-x64."
        );
        // An Arena before 8.2 lists its own version: the other client's, never offered.
        let old: ca_arena::downloads::Builds =
            serde_json::from_value(json!({"version": "8.1.0", "builds": [{"rid": "linux-x64"}]})).expect("builds");
        assert_eq!(offered(&old, a, "1.5.0", "linux-x64"), other_client_said(a, "8.1.0", "1.5.0"));
    }

    /// Arena's builds asked as `install_now` asks them, then put in place.
    async fn install_from(
        client: &ca_arena::ArenaClient,
        exe: &Path,
        current: &str,
        rid: &str,
        trust: &Trust,
        now: UnixTime,
        progress: impl FnMut(&str, u8),
    ) -> Result<Installed, String> {
        let builds = client.builds().await.map_err(|e| e.to_string())?;
        let how = How { untried: true, ..How::default() };
        install(client, &builds, exe, current, rid, trust, now, how, progress).await.map_err(|f| f.said)
    }

    #[test]
    fn a_static_or_musl_build_is_the_static_one() {
        assert_eq!(rid_of("linux", "x86_64", true), "linux-x64");
        assert_eq!(rid_of("linux", "x86_64", false), "linux-x64-static");
        assert_eq!(rid_of("linux", "aarch64", false), "linux-arm64-static");
        assert_eq!(rid_of("macos", "aarch64", true), "osx-arm64");
        assert_eq!(rid_of("macos", "x86_64", false), "osx-x64");
        assert_eq!(rid_of("windows", "x86_64", true), "win-x64");
        if cfg!(target_env = "musl") || !cfg!(feature = "native") {
            assert!(rid().ends_with("-static") || !cfg!(target_os = "linux"), "{}", rid());
        }
    }

    #[test]
    fn the_other_clients_versions_are_never_offered() {
        // The hazard: a pre-8.2 Arena lists its own version, which compares as newer than 1.x.
        assert!(newer("8.1.0", "1.5.0"));
        for v in ["4.1.0", "4.1.0-rc1", "5.0.0", "7.9.9", "8.0.0", "8.1.0", "8.1.7", "v8.1.0"] {
            assert!(other_client(v), "{v}");
        }
        for v in ["1.5.0", "1.6.0", "2.0.0", "4.0.9", "8.2.0", "8.2.0-rc1", "9.0.0", "garbage", ""] {
            assert!(!other_client(v), "{v}");
        }
        let said = other_client_said("https://a.example", "8.1.0", "1.5.0");
        assert!(said.contains("not offered") && said.contains(RELEASES), "{said}");
        assert!(version_ok("1.6.0") && version_ok("1.6.0-rc.1") && !version_ok("next") && !version_ok("1.6;rm"));
        assert!(!version_ok("") && !version_ok("-1.0") && !version_ok("1.0/x"));
    }

    #[test]
    fn an_offer_from_github_says_so_and_that_it_is_not_signed() {
        let s = said_as("1.6.0", "1.5.0", Source::GitHub, false);
        assert!(s.starts_with("Code Arena 1.6.0 is available from GitHub (this is 1.5.0)."), "{s}");
        assert!(s.contains("not signed by your Arena") && s.contains("SHA256SUMS"), "{s}");
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        keep(&file, now, Some("1.6.0"), None, Source::GitHub, None);
        assert_eq!(recent(&file, now, None), Some((Some("1.6.0".into()), Source::GitHub)));
        keep(&file, now, None, None, Source::GitHub, None);
        assert_eq!(recent(&file, now, None), Some((None, Source::GitHub)), "a failure is kept for the day");
    }

    #[test]
    fn a_package_managers_program_is_never_replaced() {
        for (exe, says) in [
            ("/opt/homebrew/Cellar/code-arena/2.1.0/bin/code-arena", "brew upgrade code-arena"),
            ("/nix/store/x-code-arena/bin/code-arena", "nix profile upgrade"),
            (r"C:\Users\a\scoop\apps\code-arena\current\code-arena.exe", "scoop update code-arena"),
        ] {
            let e = replaceable(Path::new(exe)).expect_err(exe);
            assert!(e.contains(says) && e.contains("nothing changed"), "{e}");
        }
        assert!(
            replaceable(Path::new("/home/a/.code-arena/bin/code-arena")).is_ok(),
            "the script's install is replaced"
        );
    }

    /// Every switch on, nobody asked, a program that is not in a build folder and has no release key.
    fn on() -> Policy {
        Policy {
            check: true,
            github: true,
            pinned: false,
            built_here: false,
            asked: false,
            serving: false,
            mirror: true,
            signed: false,
        }
    }

    /// A fake Arena answering its builds with `answer`.
    async fn arena_answering(answer: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path(ca_arena::downloads::ROOT)).respond_with(answer).mount(&server).await;
        server
    }

    /// A fake GitHub whose latest release is 99.0.0.
    async fn fake_github() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/releases/tag/v99.0.0"))
            .mount(&server)
            .await;
        server
    }

    async fn asked(server: &MockServer) -> usize {
        server.received_requests().await.map(|r| r.len()).unwrap_or(0)
    }

    /// What `look` finds with the Arena answering `answer` (None: no Arena signed in), and how often each was asked.
    async fn look_with(answer: Option<ResponseTemplate>, policy: Policy) -> (Look, usize, usize) {
        let gh = fake_github().await;
        let releases = Releases::local(&gh.uri()).expect("local");
        let wait = Duration::from_millis(500);
        let (look, arena_asked) = match answer {
            Some(answer) => {
                let server = arena_answering(answer).await;
                let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
                let mirror = Releases::mirror(&server.uri(), None);
                let sources =
                    Sources { arena: Some(&client), github: &releases, mirror: Some(&mirror), rid: "linux-x64" };
                let l = look(&sources, policy, wait).await;
                (l, asked(&server).await)
            }
            None => (
                look(&Sources { arena: None, github: &releases, mirror: None, rid: "linux-x64" }, policy, wait).await,
                0,
            ),
        };
        (look, arena_asked, asked(&gh).await)
    }

    #[tokio::test]
    async fn github_is_asked_only_when_the_arena_serves_none_or_none_is_signed_in() {
        let builds = json!({"version": "2.0.0", "builds": [{"rid": "linux-x64"}]});
        let (l, a, g) = look_with(Some(ResponseTemplate::new(200).set_body_json(builds)), on()).await;
        assert!(matches!(l, Look::Arena(ref b) if b.version == "2.0.0"), "{l:?}");
        assert_eq!((a, g), (1, 0), "an Arena that serves builds is the only source");
        let (l, _, g) = look_with(Some(ResponseTemplate::new(200).set_body_string("<html>")), on()).await;
        assert!(matches!(l, Look::Failed(_)), "an answer not read is no 404: {l:?}");
        assert_eq!(g, 0);

        let (l, a, g) = look_with(Some(ResponseTemplate::new(404).set_body_string("Not Found")), on()).await;
        assert!(matches!(l, Look::GitHub(Ok(ref v)) if v == "99.0.0"), "{l:?}");
        assert_eq!((a, g), (1, 1));
        let (l, _, g) = look_with(None, on()).await;
        assert!(matches!(l, Look::GitHub(Ok(ref v)) if v == "99.0.0"), "{l:?}");
        assert_eq!(g, 1, "no Arena signed in");

        for status in [401, 403, 500, 502, 503] {
            let (l, a, g) = look_with(Some(ResponseTemplate::new(status)), on()).await;
            assert!(matches!(l, Look::Failed(_)), "{status}: {l:?}");
            assert_eq!((a, g), (1, 0), "{status} is never a reason to ask GitHub");
        }
        let slow = ResponseTemplate::new(404).set_delay(Duration::from_secs(3));
        let (l, _, g) = look_with(Some(slow), on()).await;
        assert!(matches!(l, Look::Failed(ref e) if e.contains("in time")), "{l:?}");
        assert_eq!(g, 0, "no answer in time is no 404");

        // No network: a port nobody listens on.
        let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
        let gh = fake_github().await;
        let client = ca_arena::ArenaClient::new(&format!("http://127.0.0.1:{port}"), None, None).expect("client");
        let releases = Releases::local(&gh.uri()).expect("local");
        let sources = Sources { arena: Some(&client), github: &releases, mirror: None, rid: "linux-x64" };
        let l = look(&sources, on(), Duration::from_secs(5)).await;
        assert!(matches!(l, Look::Failed(_)), "{l:?}");
        assert_eq!(asked(&gh).await, 0);
    }

    #[tokio::test]
    async fn the_arenas_signing_ca_beside_the_program_keeps_github_out() {
        let pinned = Policy { pinned: true, asked: true, ..on() };
        let (l, a, g) = look_with(Some(ResponseTemplate::new(404)), pinned).await;
        let Look::Barred { none_served: true, why } = l else { panic!("{l:?}") };
        assert!(why.contains(SIGNING_CA_FILE) && why.contains("not signed") && why.contains(RELEASES), "{why}");
        assert_eq!((a, g), (1, 0));
        let (l, _, g) = look_with(None, pinned).await;
        assert!(matches!(l, Look::Barred { none_served: false, .. }), "{l:?}");
        assert_eq!(g, 0);
        // What makes it: the file beside the program, not ARENA_CA_CERT (the connection's CA, not read here).
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("code-arena");
        std::fs::write(&exe, "program").expect("write");
        let settings = ca_settings::Settings::defaults(ca_settings::Env::from_pairs([("ARENA_CA_CERT", "/x/ca.pem")]));
        let p = Policy::of(&settings, Some(&exe), false);
        assert!(!p.pinned && !p.built_here && p.check && p.github, "{p:?}");
        assert_eq!(p.github_barred(), None);
        std::fs::write(dir.path().join(SIGNING_CA_FILE), "pem").expect("write");
        assert!(Policy::of(&settings, Some(&exe), false).pinned);
        assert!(Policy::of(&settings, Some(Path::new("/src/target/debug/code-arena")), false).built_here);
        assert!(Policy::of(&settings, None, false).github_barred().is_some(), "a program not known is not replaced");
    }

    #[tokio::test]
    async fn either_switch_off_asks_github_nothing() {
        // update.check off: the daily look asks no one at all.
        let off = Policy { check: false, ..on() };
        let (l, a, g) = look_with(Some(ResponseTemplate::new(404)), off).await;
        assert!(matches!(l, Look::Off), "{l:?}");
        assert_eq!((a, g), (0, 0));
        let (l, _, g) = look_with(None, off).await;
        assert!(matches!(l, Look::Off), "{l:?}");
        assert_eq!(g, 0);
        // Asked, with update.check off: the Arena is asked as before, GitHub never.
        let (l, a, g) = look_with(Some(ResponseTemplate::new(404)), Policy { asked: true, ..off }).await;
        assert!(matches!(l, Look::Barred { ref why, .. } if why.contains("update.check")), "{l:?}");
        assert_eq!((a, g), (1, 0));
        // update.github off: the Arena only, asked or not.
        for asked_now in [false, true] {
            let no_github = Policy { github: false, asked: asked_now, ..on() };
            let (l, a, g) = look_with(Some(ResponseTemplate::new(404)), no_github).await;
            assert!(matches!(l, Look::Barred { none_served: true, ref why } if why.contains("update.github")), "{l:?}");
            assert_eq!((a, g), (1, 0));
            let (l, _, g) = look_with(None, no_github).await;
            assert!(matches!(l, Look::Barred { none_served: false, .. }), "{l:?}");
            assert_eq!(g, 0);
        }
        // From settings files: the person's own.
        let dir = tempfile::tempdir().expect("dir");
        let user = dir.path().join("settings.json");
        std::fs::write(&user, r#"{"update.github": false}"#).expect("write");
        let s = ca_settings::Settings::load(&user, None, ca_settings::Env::from_pairs([]));
        let p = Policy::of(&s, Some(&dir.path().join("code-arena")), false);
        assert!(p.check && !p.github, "{p:?}");
        // A project's file cannot turn GitHub on, or say where updates come from.
        let project = dir.path().join("project.json");
        std::fs::write(&project, r#"{"update.github": true, "update.check": true}"#).expect("write");
        let s = ca_settings::Settings::load(&user, Some(&project), ca_settings::Env::from_pairs([]));
        assert!(!Policy::of(&s, Some(&dir.path().join("code-arena")), false).github);
    }

    #[tokio::test]
    async fn nothing_is_asked_or_offered_while_this_drives_a_window_on_another_computer() {
        for asked_now in [false, true] {
            let serving = Policy { serving: true, asked: asked_now, ..on() };
            let builds = json!({"version": "2.0.0", "builds": [{"rid": "linux-x64"}]});
            for answer in [ResponseTemplate::new(200).set_body_json(builds), ResponseTemplate::new(404)] {
                let (l, a, g) = look_with(Some(answer), serving).await;
                assert!(matches!(l, Look::Off), "{l:?}");
                assert_eq!((a, g), (0, 0), "the host asks no one: its window's computer does");
            }
            let (l, _, g) = look_with(None, serving).await;
            assert!(matches!(l, Look::Off), "{l:?}");
            assert_eq!(g, 0);
        }
        // What this computer found before, as a program of its own, is not offered in another's window.
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        for source in [Source::Arena, Source::GitHub] {
            keep(&file, now, Some("99.0.0"), None, source, None);
            assert!(kept(&file, now, None, &on()).is_some());
            assert_eq!(kept(&file, now, None, &Policy { serving: true, ..on() }), None);
        }
        assert!(!Policy::of(&ca_settings::Settings::defaults(ca_settings::Env::from_pairs([])), None, false).serving);
    }

    #[test]
    fn a_kept_version_of_the_other_client_is_never_offered() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        let a = "https://a.example";
        // As 1.5.0 kept what a pre-8.2 Arena listed.
        std::fs::write(&file, json!({"checked": now.to_rfc3339(), "version": "8.1.0", "arena": a}).to_string())
            .expect("write");
        assert_eq!(kept(&file, now, Some(a), &on()), Some((None, Source::Arena)));
        // As 1.5.0 wrote it, with no Arena named, read signed out.
        std::fs::write(&file, json!({"checked": now.to_rfc3339(), "version": "8.1.0"}).to_string()).expect("write");
        assert_eq!(kept(&file, now, None, &on()), Some((None, Source::Arena)));
        keep(&file, now, Some("2.0.0"), None, Source::Arena, Some(a));
        assert_eq!(kept(&file, now, Some(a), &on()), Some((Some("2.0.0".into()), Source::Arena)));
    }

    #[test]
    fn what_was_kept_holds_only_for_the_arena_it_was_asked_of() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        let (a, b) = (Some("https://a.example"), Some("https://b.example"));
        // GitHub's offer, and GitHub's failure, kept while signed out: asked again once an Arena is signed in to.
        for version in [Some("99.0.0"), None] {
            keep(&file, now, version, None, Source::GitHub, None);
            assert_eq!(kept(&file, now, None, &on()), Some((version.map(str::to_string), Source::GitHub)));
            assert_eq!(kept(&file, now, a, &on()), None, "signed in since");
        }
        // Kept for one Arena (its builds, or GitHub's after it said it serves none): not for another, or signed out.
        for source in [Source::Arena, Source::GitHub] {
            keep(&file, now, Some("99.0.0"), None, source, a);
            assert_eq!(kept(&file, now, a, &on()), Some((Some("99.0.0".into()), source)));
            assert_eq!(kept(&file, now, b, &on()), None);
            assert_eq!(kept(&file, now, None, &on()), None);
        }
        // As 1.5.0 kept it, with no Arena named: asked again while signed in.
        std::fs::write(&file, json!({"checked": now.to_rfc3339(), "version": "9.0.0"}).to_string()).expect("write");
        assert_eq!(kept(&file, now, a, &on()), None);
        // Whoever asks is answered afresh; what GitHub said is not kept once it may not be asked.
        keep(&file, now, Some("99.0.0"), None, Source::GitHub, a);
        assert_eq!(kept(&file, now, a, &Policy { asked: true, ..on() }), None);
        assert_eq!(kept(&file, now, a, &Policy { github: false, ..on() }), None);
    }

    #[test]
    fn a_build_from_github_installs_only_after_it_was_offered_as_one() {
        let gh = ("1.6.0".to_string(), Source::GitHub);
        assert!(informed(Some(&gh), "1.6.0"));
        assert!(!informed(Some(&gh), "1.7.0"), "another version than the one offered");
        assert!(!informed(Some(&("1.6.0".to_string(), Source::Arena)), "1.6.0"), "offered as the Arena's");
        assert!(informed(Some(&("1.6.0".to_string(), Source::Mirror)), "1.6.0"), "the same release from the mirror");
        assert!(!informed(None, "1.6.0"), "nothing offered");
    }

    #[test]
    fn what_is_said_when_github_is_not_asked() {
        let why = Policy { github: false, ..on() }.github_barred().expect("barred");
        // A file the person asks for is fetched though nothing is looked for by itself; where GitHub is barred, it is not.
        let unasked = Policy { check: false, ..on() };
        assert!(unasked.github_barred().is_some() && unasked.fetch_barred().is_none());
        assert_eq!(Policy { github: false, check: false, ..on() }.fetch_barred().as_ref(), Some(&why));
        assert!(Policy { pinned: true, ..on() }.fetch_barred().is_some());
        let s = barred_said(Some("https://a.example"), true, "1.5.0", &why);
        assert!(
            s.starts_with("This Arena (https://a.example) serves no Code Arena builds") && s.ends_with(&why),
            "{s}"
        );
        assert_eq!(
            barred_said(Some("https://a.example"), false, "1.5.0", &why),
            format!("Not signed in to an Arena yet. {why}")
        );
        assert!(fallback_said(&on()).contains(RELEASES) && fallback_said(&on()).contains("not signed by your Arena"));
        assert!(fallback_said(&on()).ends_with(&github::no_key_said()), "{}", fallback_said(&on()));
        assert_eq!(fallback_said(&Policy { github: false, ..on() }), format!("{why} {}", github::no_key_said()));
        let keyed = Policy { github: false, signed: true, ..on() };
        assert!(
            fallback_said(&keyed).ends_with("your Arena's mirror of the releases is asked."),
            "{}",
            fallback_said(&keyed)
        );
        let pinned = Policy { pinned: true, signed: true, ..on() };
        assert_eq!(fallback_said(&pinned), pinned.github_barred().expect("barred"), "said once");
    }

    #[test]
    fn a_build_signed_by_the_arena_ca_is_taken() {
        let sum = sum_of(BUILD);
        let trust = Trust::Pem(CA.to_vec());
        assert_eq!(signature_problem(SUMS, SIG, CERT, &trust, "linux-x64/code-arena", &sum, now()), None);
        // Another build's sum, a list changed after it was signed, a signature that is not its, another CA.
        let p = signature_problem(SUMS, SIG, CERT, &trust, "linux-x64/code-arena", &sum_of(b"other"), now());
        assert!(p.is_some_and(|p| p.contains("not in the list")));
        let mut changed = SUMS.to_vec();
        changed[0] ^= 1;
        let p = signature_problem(&changed, SIG, CERT, &trust, "linux-x64/code-arena", &sum, now());
        assert!(p.is_some_and(|p| p.contains("not the one its certificate signed")));
        let mut bad = SIG.to_vec();
        bad[10] ^= 1;
        assert!(signature_problem(SUMS, &bad, CERT, &trust, "linux-x64/code-arena", &sum, now()).is_some());
        let other = Trust::Pem(OTHER_CA.to_vec());
        let p = signature_problem(SUMS, SIG, CERT, &other, "linux-x64/code-arena", &sum, now());
        assert!(p.is_some_and(|p| p.contains("signing CA")));
        assert!(signature_problem(SUMS, SIG, b"", &trust, "linux-x64/code-arena", &sum, now()).is_some());
        // The CA's own certificate is not one for code signing.
        assert!(signature_problem(SUMS, SIG, CA, &trust, "linux-x64/code-arena", &sum, now()).is_some());
    }

    /// A fake Arena serving a newer build, signed or not.
    pub(super) async fn arena(sig: &[u8], signed: bool) -> MockServer {
        let server = MockServer::start().await;
        let mut builds = json!({"version": "99.0.0", "builds": [{"rid": "linux-x64", "size": BUILD.len(), "sha256": sum_of(BUILD)}]});
        if signed {
            builds["signature"] = json!({});
        }
        Mock::given(method("GET"))
            .and(path(ca_arena::downloads::ROOT))
            .respond_with(ResponseTemplate::new(200).set_body_json(builds))
            .mount(&server)
            .await;
        for (name, body) in
            [("linux-x64", BUILD), ("SHA256SUMS", SUMS), ("SHA256SUMS.sig", sig), ("code-signing.crt", CERT)]
        {
            Mock::given(method("GET"))
                .and(path(format!("{}/{name}", ca_arena::downloads::ROOT)))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
                .mount(&server)
                .await;
        }
        server
    }

    #[tokio::test]
    async fn a_signed_build_takes_the_programs_place() {
        let server = arena(SIG, true).await;
        let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("code-arena");
        std::fs::write(&exe, "old program").expect("write");
        let mut seen = Vec::new();
        let done =
            install_from(&client, &exe, "1.0.0", "linux-x64", &Trust::Pem(CA.to_vec()), now(), |_, p| seen.push(p))
                .await
                .expect("installed");
        assert_eq!(done.version, "99.0.0");
        assert_eq!(done.said, "Code Arena 1.0.0 → 99.0.0, signed by Arena's CA: restart to run it.");
        assert_eq!(std::fs::read(&exe).expect("read"), BUILD);
        assert_eq!((seen.first(), seen.last()), (Some(&0), Some(&100)));
        assert!(!dir.path().join("code-arena.new").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&exe).expect("meta").permissions().mode() & 0o777, 0o755);
        }
    }

    #[tokio::test]
    async fn a_bad_signature_changes_nothing() {
        let mut bad = SIG.to_vec();
        bad[0] ^= 1;
        let server = arena(&bad, true).await;
        let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("code-arena");
        std::fs::write(&exe, "old program").expect("write");
        let e = install_from(&client, &exe, "1.0.0", "linux-x64", &Trust::Pem(CA.to_vec()), now(), |_, _| {})
            .await
            .expect_err("refused");
        assert!(e.starts_with("The download is not the one Arena's CA signed"), "{e}");
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), "old program");
        assert!(!dir.path().join("code-arena.new").exists());
    }

    #[tokio::test]
    async fn nothing_newer_or_a_build_folder_changes_nothing() {
        let server = arena(SIG, false).await;
        let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("code-arena");
        std::fs::write(&exe, "old program").expect("write");
        let trust = Trust::Pem(CA.to_vec());
        let e = install_from(&client, &exe, "99.0.0", "linux-x64", &trust, now(), |_, _| {}).await.expect_err("newest");
        assert_eq!(e, "Code Arena 99.0.0 is the newest this Arena has for linux-x64.");
        let e = install_from(&client, &exe, "1.0.0", "osx-arm64", &trust, now(), |_, _| {}).await.expect_err("none");
        assert!(e.contains("newest this Arena has for osx-arm64"), "{e}");
        let built = dir.path().join("target").join("debug");
        std::fs::create_dir_all(&built).expect("dir");
        let e = install_from(&client, &built.join("code-arena"), "1.0.0", "linux-x64", &trust, now(), |_, _| {})
            .await
            .expect_err("build folder");
        assert!(e.contains("build folder"), "{e}");
        // Unsigned builds are taken on their size and SHA-256.
        let done =
            install_from(&client, &exe, "1.0.0", "linux-x64", &trust, now(), |_, _| {}).await.expect("installed");
        assert_eq!(done.said, "Code Arena 1.0.0 → 99.0.0: restart to run it.");
    }

    /// Release `version`'s archive for linux-x64 and its SHA256SUMS, made under `dir`.
    #[cfg(unix)]
    fn release_files(dir: &Path, version: &str) -> (Vec<u8>, String) {
        let top = format!("code-arena-{version}-linux-x64");
        let src = dir.join(format!("src-{version}"));
        std::fs::create_dir_all(src.join(&top)).expect("dir");
        for f in ["code-arena", "code-arena-ide"] {
            std::fs::write(src.join(&top).join(f), format!("{version} {f}")).expect("write");
        }
        let out = dir.join(format!("{version}.tar.gz"));
        let ok = std::process::Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(&src).arg(&top).status();
        assert!(ok.expect("tar").success());
        let archive = std::fs::read(&out).expect("archive");
        let sums = format!("{}  {}\n", sum_of(&archive), github::asset(version, "linux-x64"));
        (archive, sums)
    }

    /// A fake Arena serving no builds of its own (8.2 on), and a mirror holding release `version` signed by `key`.
    #[cfg(unix)]
    async fn arena_with_mirror(dir: &Path, key: &signed::Throwaway, version: &str) -> MockServer {
        let server = arena_answering(ResponseTemplate::new(404)).await;
        let (archive, sums) = release_files(dir, version);
        let sig = key.sign(sums.as_bytes());
        let name = github::asset(version, "linux-x64");
        for (file, body) in [("SHA256SUMS", sums.as_bytes()), ("SHA256SUMS.sig", &sig), (name.as_str(), &archive)] {
            Mock::given(method("GET"))
                .and(path(format!("{}/{file}", github::MIRROR)))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
                .mount(&server)
                .await;
        }
        server
    }

    #[cfg(unix)]
    async fn mirror_asked(server: &MockServer) -> usize {
        let all = server.received_requests().await.unwrap_or_default();
        all.iter().filter(|r| r.url.path().starts_with(github::MIRROR)).count()
    }

    /// A GitHub that answers 503 to everything.
    #[cfg(unix)]
    async fn github_down() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any()).respond_with(ResponseTemplate::new(503)).mount(&server).await;
        server
    }

    /// Signed in to `arena`, with GitHub at `gh` and the mirror's release key `key`: what `look` finds, and how often
    /// GitHub and the mirror were asked.
    #[cfg(unix)]
    async fn look_mirrored(
        arena: &MockServer,
        gh: &str,
        key: &signed::Throwaway,
        policy: Policy,
    ) -> (Look, usize, usize) {
        let client = ca_arena::ArenaClient::new(&arena.uri(), None, None).expect("client");
        let github = Releases::local(gh).expect("local");
        let before = mirror_asked(arena).await;
        let mirror = Releases::mirror(&arena.uri(), None).map(|m| m.with_signing(key.signing()));
        let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&mirror), rid: "linux-x64" };
        let l = look(&sources, policy, Duration::from_millis(500)).await;
        (l, 0, mirror_asked(arena).await - before)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn githubs_answer_stands_and_the_mirror_is_asked_only_when_github_cannot_be() {
        let dir = tempfile::tempdir().expect("dir");
        let key = signed::Throwaway::new();
        let arena = arena_with_mirror(dir.path(), &key, "98.0.0").await;
        let signed = Policy { signed: true, ..on() };

        // GitHub answers: its answer stands ("nothing newer" too), the mirror is not asked.
        let gh = fake_github().await;
        let (l, _, m) = look_mirrored(&arena, &gh.uri(), &key, signed).await;
        assert!(matches!(l, Look::GitHub(Ok(ref v)) if v == "99.0.0"), "{l:?}");
        assert_eq!(m, 0);

        // GitHub down (503, or nobody listening): the mirror's signed release.
        let down = github_down().await;
        let port = std::net::TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
        for gh in [down.uri(), format!("http://127.0.0.1:{port}")] {
            let (l, _, m) = look_mirrored(&arena, &gh, &key, signed).await;
            let Look::Mirror { version: Ok(v), github } = l else { panic!("{gh}: {l:?}") };
            assert_eq!(v, "98.0.0");
            assert!(github.contains("GitHub"), "{github}");
            assert!(m >= 2, "{gh}: the list and its signature");
        }
        // update.github off: the mirror, GitHub never; update.check off and asked: the mirror; not asked: no one.
        let (l, _, m) = look_mirrored(&arena, &gh.uri(), &key, Policy { github: false, ..signed }).await;
        assert!(matches!(l, Look::Mirror { version: Ok(_), ref github } if github.contains("update.github")), "{l:?}");
        assert!(m >= 2);
        let gh_asked = asked(&gh).await;
        let (l, _, _) = look_mirrored(&arena, &gh.uri(), &key, Policy { check: false, asked: true, ..signed }).await;
        assert!(matches!(l, Look::Mirror { version: Ok(_), .. }), "{l:?}");
        let (l, _, m) = look_mirrored(&arena, &gh.uri(), &key, Policy { check: false, ..signed }).await;
        assert!(matches!(l, Look::Off), "{l:?}");
        assert_eq!((m, asked(&gh).await), (0, gh_asked), "GitHub was not asked with update.github or update.check off");

        // Barred: the signing CA beside the program, a build folder, update.arena off, no release key.
        for (p, says) in [
            (Policy { pinned: true, ..signed }, SIGNING_CA_FILE),
            (Policy { built_here: true, ..signed }, "build folder"),
        ] {
            let (l, _, m) = look_mirrored(&arena, &down.uri(), &key, p).await;
            assert!(matches!(l, Look::Barred { none_served: true, ref why } if why.contains(says)), "{l:?}");
            assert_eq!(m, 0, "{says}");
        }
        for (p, says) in [
            (Policy { mirror: false, ..signed }, "update.arena is off".to_string()),
            (Policy { signed: false, ..signed }, github::no_key_said()),
        ] {
            let (l, _, m) = look_mirrored(&arena, &down.uri(), &key, p).await;
            assert!(matches!(l, Look::GitHub(Err(ref e)) if e.contains(&says)), "{l:?}");
            assert_eq!(m, 0, "{says}");
            let (l, _, m) = look_mirrored(&arena, &gh.uri(), &key, Policy { github: false, ..p }).await;
            assert!(matches!(l, Look::Barred { ref why, .. } if why.contains(&says)), "{l:?}");
            assert_eq!(m, 0, "{says}");
        }
        // The Arena's own answer: 200 is the only source, any other but 404 stops all (as before).
        for (answer, arena_only) in [
            (ResponseTemplate::new(200).set_body_json(json!({"version": "2.0.0", "builds": []})), true),
            (ResponseTemplate::new(503), false),
        ] {
            let own = arena_answering(answer).await;
            let client = ca_arena::ArenaClient::new(&own.uri(), None, None).expect("client");
            let github = Releases::local(&down.uri()).expect("local");
            let mirror = Releases::mirror(&own.uri(), None).map(|m| m.with_signing(key.signing()));
            let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&mirror), rid: "linux-x64" };
            let before = asked(&down).await;
            let l = look(&sources, signed, Duration::from_millis(500)).await;
            assert_eq!(matches!(l, Look::Arena(_)), arena_only, "{l:?}");
            assert!(arena_only || matches!(l, Look::Failed(_)), "{l:?}");
            assert_eq!((mirror_asked(&own).await, asked(&down).await), (0, before));
        }
        // No Arena signed in: no mirror to ask.
        let github = Releases::local(&down.uri()).expect("local");
        let l = look(
            &Sources { arena: None, github: &github, mirror: None, rid: "linux-x64" },
            signed,
            Duration::from_millis(500),
        )
        .await;
        assert!(matches!(l, Look::GitHub(Err(_))), "{l:?}");
        // An Arena at an http address that is not this computer's: its mirror is not asked, and that is said.
        let refused = Releases::mirror("http://arena.example", None);
        let client = ca_arena::ArenaClient::new(&arena.uri(), None, None).expect("client");
        let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&refused), rid: "linux-x64" };
        let l = look(&sources, signed, Duration::from_millis(500)).await;
        assert!(matches!(l, Look::GitHub(Err(ref e)) if e.contains("not https")), "{l:?}");
    }

    /// A program in place, with its IDE beside it, in a folder of its own under `dir`.
    #[cfg(unix)]
    fn program(dir: &Path, name: &str) -> PathBuf {
        let bin = dir.join(name);
        std::fs::create_dir_all(&bin).expect("bin");
        std::fs::write(bin.join("code-arena"), "old code-arena").expect("write");
        std::fs::write(bin.join("code-arena-ide"), "old code-arena-ide").expect("write");
        bin.join("code-arena")
    }

    #[cfg(unix)]
    #[test]
    fn a_program_started_through_a_link_is_the_one_in_its_install_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let exe = program(dir.path(), "install");
        std::fs::write(exe.with_file_name(SIGNING_CA_FILE), "pem").expect("write");
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let link = bin.join("code-arena");
        std::os::unix::fs::symlink(&exe, &link).expect("link");
        let settings = ca_settings::Settings::defaults(ca_settings::Env::from_pairs([]));
        assert!(!Policy::of(&settings, Some(&link), true).pinned, "the link's own folder has no CA");

        let real = resolved(link.clone());
        assert_eq!(real, std::fs::canonicalize(&exe).expect("canonical"));
        assert!(Policy::of(&settings, Some(&real), true).pinned, "the CA beside the real program is seen");
        let new = real.with_file_name("code-arena.new");
        std::fs::write(&new, "new code-arena").expect("write");
        github::swap_one(&new, &real, &with_suffix(&real, ".old"), true).expect("swap");
        assert!(std::fs::symlink_metadata(&link).expect("link").file_type().is_symlink(), "the link is left");
        assert_eq!(std::fs::read_to_string(&link).expect("read"), "new code-arena", "the program it names is new");
        // Not a link, or not there: as it is.
        assert_eq!(resolved(dir.path().join("none")), dir.path().join("none"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn when_githubs_download_fails_the_same_release_comes_from_the_mirror() {
        let dir = tempfile::tempdir().expect("dir");
        let key = signed::Throwaway::new();
        let policy = Policy { signed: true, asked: true, ..on() };
        // GitHub names 99.0.0, and its assets are blocked (503).
        let gh = fake_github().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(503)).mount(&gh).await;
        let github = Releases::local(&gh.uri()).expect("local").with_signing(signed::Signing::Absent);
        let (rid, how) = ("linux-x64", How { untried: true, ..How::default() });

        // The mirror holds the same release: it is put in place, checked with the key.
        let arena = arena_with_mirror(dir.path(), &key, "99.0.0").await;
        let client = ca_arena::ArenaClient::new(&arena.uri(), None, None).expect("client");
        let mirror = Releases::mirror(&arena.uri(), None).map(|m| m.with_signing(key.signing()));
        let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&mirror), rid: "linux-x64" };
        let exe = program(dir.path(), "a");
        let to = Target { exe: &exe, ca: None, current: "1.5.0", rid, how };
        let shown = ("99.0.0".to_string(), Source::GitHub);
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, Some(&shown), &to, |_, _| {}).await;
        let Outcome::Done(done) = o else { panic!("{o:?}") };
        assert!(done.said.contains("your Arena's mirror of the releases, signed"), "{}", done.said);
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), "99.0.0 code-arena");

        // The mirror holds another (older than GitHub's, newer than this): offered, and taken on the next click.
        let arena = arena_with_mirror(&dir.path().join("98"), &key, "98.0.0").await;
        let client = ca_arena::ArenaClient::new(&arena.uri(), None, None).expect("client");
        let mirror = Releases::mirror(&arena.uri(), None).map(|m| m.with_signing(key.signing()));
        let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&mirror), rid: "linux-x64" };
        let exe = program(dir.path(), "b");
        let to = Target { exe: &exe, ca: None, current: "1.5.0", rid, how };
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, Some(&shown), &to, |_, _| {}).await;
        let Outcome::Offer { version, source: Source::Mirror, before: Some(before) } = o else { panic!("{o:?}") };
        assert_eq!(version, "98.0.0");
        assert!(before.contains("503"), "{before}");
        let said = offer_said(Some(&before), &said_as(&version, "1.5.0", Source::Mirror, true));
        assert!(said.starts_with(&before) && said.contains("not the one offered before"), "{said}");
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), "old code-arena", "nothing changed yet");
        let offered = (version, Source::Mirror);
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, Some(&offered), &to, |_, _| {}).await;
        assert!(matches!(o, Outcome::Done(ref d) if d.version == "98.0.0"), "{o:?}");
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), "98.0.0 code-arena");
        // The one offered is what is put in place (offering GitHub's instead would go back and forth while its
        // download fails), and the newer one GitHub names is said.
        let Outcome::Done(d) = o else { unreachable!() };
        assert!(d.said.contains("GitHub now lists Code Arena 99.0.0"), "{}", d.said);

        // Without the mirror (update.arena off), GitHub's failure is said and nothing changes.
        let exe = program(dir.path(), "c");
        let to = Target { exe: &exe, ca: None, current: "1.5.0", rid, how };
        let off = Policy { mirror: false, ..policy };
        let found = look(&sources, off, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &off, found, Some(&shown), &to, |_, _| {}).await;
        assert!(matches!(o, Outcome::Failed(ref e) if e.contains("503")), "{o:?}");
        assert_eq!(std::fs::read_to_string(&exe).expect("read"), "old code-arena");

        // Offered from the mirror while GitHub was not reached: installed from there on the click.
        let down = github_down().await;
        let github = Releases::local(&down.uri()).expect("local");
        let sources = Sources { arena: Some(&client), github: &github, mirror: Some(&mirror), rid: "linux-x64" };
        let exe = program(dir.path(), "d");
        let to = Target { exe: &exe, ca: None, current: "1.5.0", rid, how };
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, None, &to, |_, _| {}).await;
        assert!(matches!(o, Outcome::Offer { source: Source::Mirror, before: None, .. }), "{o:?}");
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, Some(&offered), &to, |_, _| {}).await;
        assert!(matches!(o, Outcome::Done(ref d) if d.version == "98.0.0"), "{o:?}");
        // Not newer than this one: nothing changes.
        let to = Target { exe: &exe, ca: None, current: "98.0.0", rid, how };
        let found = look(&sources, policy, Duration::from_secs(5)).await;
        let o = put_in_place(&sources, &policy, found, Some(&offered), &to, |_, _| {}).await;
        assert!(matches!(o, Outcome::Failed(ref e) if e.contains("newest")), "{o:?}");
    }

    /// Who starts Code Arena before the network is there is asked for again within the hours, not a day later.
    #[tokio::test]
    async fn a_look_that_reached_nobody_stands_for_an_hour_and_not_for_the_day() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let down = MockServer::start().await;
        Mock::given(wiremock::matchers::any()).respond_with(ResponseTemplate::new(503)).mount(&down).await;
        let releases = Releases::local(&down.uri()).expect("local");
        let sources = Sources { arena: None, github: &releases, mirror: None, rid: "linux-x64" };
        let notices: crate::session::Notices = Default::default();
        let now = chrono::Utc::now();
        let wait = Duration::from_secs(5);
        let after = |minutes: i64| now + chrono::TimeDelta::minutes(minutes);
        let a = ask(&file, now, &sources, on(), wait, &notices).await.expect("asked");
        assert!(a.unreached && a.error.is_some() && a.version.is_none());
        assert_eq!(asked(&down).await, 1);
        let a = ask(&file, after(59), &sources, on(), wait, &notices).await.expect("kept");
        assert!(a.unreached && a.error.is_some_and(|e| e.contains("within the hour")));
        assert_eq!(asked(&down).await, 1, "not asked again within the hour");
        let a = ask(&file, after(61), &sources, on(), wait, &notices).await.expect("asked");
        assert!(a.unreached);
        assert_eq!(asked(&down).await, 2, "asked again after it");
        // Reached: what it found stands for the day, as before.
        let gh = fake_github().await;
        let releases = Releases::local(&gh.uri()).expect("local");
        let sources = Sources { arena: None, github: &releases, mirror: None, rid: "linux-x64" };
        let a = ask(&file, after(130), &sources, on(), wait, &notices).await.expect("asked");
        assert_eq!((a.version.as_deref(), a.unreached), (Some("99.0.0"), false));
        let a = ask(&file, after(600), &sources, on(), wait, &notices).await.expect("kept");
        assert_eq!(a.version.as_deref(), Some("99.0.0"));
        assert_eq!(asked(&gh).await, 1, "kept for the day");
        // What is not asked at all (update.github off, no Arena) is not something to try again.
        let barred = Policy { github: false, ..on() };
        let a = ask(&dir.path().join("other.json"), now, &sources, barred, wait, &notices).await.expect("said");
        assert!(a.error.is_some() && !a.unreached);
    }

    #[test]
    fn what_the_mirror_gave_is_kept_only_while_it_may_be_asked() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("update-check.json");
        let now = chrono::Utc::now();
        let a = Some("https://a.example");
        let signed = Policy { signed: true, ..on() };
        keep(&file, now, Some("99.0.0"), None, Source::Mirror, a);
        assert_eq!(recent(&file, now, a), Some((Some("99.0.0".into()), Source::Mirror)));
        assert_eq!(kept(&file, now, a, &signed), Some((Some("99.0.0".into()), Source::Mirror)));
        assert_eq!(kept(&file, now, a, &Policy { mirror: false, ..signed }), None);
        assert_eq!(kept(&file, now, a, &on()), None, "no release key");
        assert_eq!(kept(&file, now, a, &Policy { pinned: true, ..signed }), None);
        assert_eq!(kept(&file, now, None, &signed), None, "signed out");
        // A source this version does not know is asked again; the older files' (none, "github") are read.
        std::fs::write(
            &file,
            json!({"checked": now.to_rfc3339(), "version": "99.0.0", "source": "elsewhere"}).to_string(),
        )
        .expect("write");
        assert_eq!(recent(&file, now, None), None);
        let s = said_as("99.0.0", "1.5.0", Source::Mirror, true);
        assert!(s.starts_with("Code Arena 99.0.0 is available from your Arena's mirror of the releases"), "{s}");
        assert!(said_as("99.0.0", "1.5.0", Source::GitHub, true).contains("release key"));
        assert_eq!(Source::Mirror.name(), "mirror");
    }
}
