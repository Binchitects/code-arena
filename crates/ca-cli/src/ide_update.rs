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
//! Arena's signing CA is kept beside the program (its builds must be signed, and GitHub's are not), or it runs from
//! its build folder. An offer from GitHub says so (`source: "github"` in `update_checked`), and `update_install`
//! finds the source again by itself. Any other answer (401, 403, 5xx, no answer in time, no network) is never a
//! reason to ask GitHub. When GitHub is not asked, whoever asks is told so and where the releases are
//! ([`serves_none`]), and so is someone who did not, once for each Arena (`no_builds` in `update-check.json`),
//! never daily.
//!
//! The signing CA is the one the installer kept beside the program, `code-arena-signing-ca.pem` (PEM); without
//! it, the CA this machine trusts for Arena (`ARENA_CA_CERT`, the connection's); without that, the system's.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, UnixTime};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ide_ext::{Area, Rule, Shared, send};

pub mod github;

use github::Releases;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("update_check", Rule::Turn), ("update_install", Rule::Turn)];

    fn start(sh: &Shared) {
        let me = sh.kept.of::<Updates>();
        me.keep(sh);
        if me.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = me.clone();
        tokio::spawn(async move {
            loop {
                if let Some(sh) = me.latest()
                    && sh.settings.bool(&ca_settings::schema::UPDATE_CHECK)
                {
                    check(&me, &sh, false).await;
                }
                tokio::time::sleep(EVERY).await;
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
            "installed": found.1,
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
                i.exe = std::env::current_exe().ok();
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
}

impl Source {
    /// As `update_checked.source` and `update-check.json` say it.
    pub fn name(self) -> &'static str {
        match self {
            Source::Arena => "arena",
            Source::GitHub => "github",
        }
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
        }
    }

    /// Why GitHub is not asked, in a sentence, or None when it may be.
    pub fn github_barred(&self) -> Option<String> {
        if !self.check {
            Some("GitHub is not asked either: update.check is off.".into())
        } else if !self.github {
            Some("GitHub is not asked: update.github is off.".into())
        } else if self.pinned {
            Some(format!(
                "GitHub is not asked: this Code Arena takes only builds signed by your Arena's CA ({SIGNING_CA_FILE} \
                 is beside it), and the builds on GitHub are not signed. Install a newer one from {RELEASES} by hand, \
                 or ask your admin."
            ))
        } else if self.built_here {
            Some("GitHub is not asked: this Code Arena runs from its build folder.".into())
        } else {
            None
        }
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
    /// The Arena serves none, or none is signed in: GitHub's latest version, or why it is not known.
    GitHub(Result<String, String>),
    /// The Arena serves none (`none_served`), or none is signed in, and GitHub is not asked, for `why`.
    Barred { none_served: bool, why: String },
    /// The Arena could not be asked (a refused key, 403, 5xx, no answer in time, no network): GitHub is not asked.
    Failed(String),
}

/// Asks the Arena, and GitHub only when the Arena answers 404 or none is signed in and `policy` lets it.
pub async fn look(arena: Option<&ca_arena::ArenaClient>, releases: &Releases, policy: Policy, wait: Duration) -> Look {
    if policy.serving || (!policy.check && !policy.asked) {
        return Look::Off;
    }
    let none_served = match arena {
        None => false,
        Some(a) => match tokio::time::timeout(wait, a.builds()).await {
            Ok(Ok(b)) => return Look::Arena(b),
            Ok(Err(e)) if ca_arena::downloads::serves_none(&e) => true,
            Ok(Err(e)) => return Look::Failed(format!("Arena could not be asked for a newer Code Arena: {e}")),
            Err(_) => return Look::Failed("Arena did not answer in time: try again in a moment.".into()),
        },
    };
    if let Some(why) = policy.github_barred() {
        return Look::Barred { none_served, why };
    }
    Look::GitHub(releases.latest().await)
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
    policy.github_barred().unwrap_or_else(|| {
        format!(
            "Updates come from {RELEASES} instead, asked once a day: those builds are not signed by your Arena, \
             and are checked against the release's SHA256SUMS."
        )
    })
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

/// What a newer build means for the person, in one line: from where, and (from GitHub) that it is not signed.
pub fn said(version: &str, current: &str, source: Source) -> String {
    match source {
        Source::Arena => format!("Code Arena {version} is available from Arena (this is {current})."),
        Source::GitHub => format!(
            "Code Arena {version} is available from GitHub (this is {current}). It is not signed by your Arena: it \
             is checked only against the release's SHA256SUMS."
        ),
    }
}

/// Asks (or, unless `asked`, reads what was found within the day) and says what it found.
async fn check(me: &Updates, sh: &Shared, asked: bool) {
    let current = ca_core::VERSION;
    let file = sh.paths.data.join("update-check.json");
    let now = chrono::Utc::now();
    let policy = me.policy(sh, asked);
    let arena = sh.arena.as_ref();
    let base = arena.map(|a| a.base().to_string());
    let mut error = None;
    let mut source = Source::Arena;
    // What GitHub said is kept only while GitHub may still be asked.
    let version = match kept(&file, now, base.as_deref(), &policy) {
        Some((v, s)) => {
            source = s;
            v
        }
        None => {
            let wait = if asked { Duration::from_secs(30) } else { WAIT };
            match look(arena, &Releases::from_env(sh.settings.env()), policy, wait).await {
                Look::Off => return,
                Look::Arena(b) if other_client(&b.version) => {
                    keep(&file, now, None, None, Source::Arena, base.as_deref());
                    if asked {
                        error = Some(other_client_said(base.as_deref().unwrap_or_default(), &b.version, current));
                    }
                    None
                }
                Look::Arena(b) => {
                    let v = (newer(&b.version, current) && b.of(&rid()).is_some()).then_some(b.version);
                    keep(&file, now, v.as_deref(), None, Source::Arena, base.as_deref());
                    v
                }
                Look::GitHub(Ok(v)) => {
                    source = Source::GitHub;
                    let v = newer(&v, current).then_some(v);
                    keep(&file, now, v.as_deref(), None, Source::GitHub, base.as_deref());
                    v
                }
                Look::GitHub(Err(e)) => {
                    // A failure is kept for the day, and said only to whoever asked.
                    keep(&file, now, None, None, Source::GitHub, base.as_deref());
                    error = Some(e);
                    None
                }
                Look::Barred { none_served: true, why } => {
                    let base = base.as_deref().unwrap_or_default();
                    match self::none_served(&file, base, current, now, asked, &sh.notices) {
                        Some(text) => {
                            error = Some(format!("{text} {why}"));
                            None
                        }
                        None => return,
                    }
                }
                Look::Barred { none_served: false, why } => {
                    error = Some(barred_said(None, false, current, &why));
                    None
                }
                Look::Failed(e) => {
                    error = Some(e);
                    None
                }
            }
        }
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
    let mut kept = json!({"checked": now.to_rfc3339(), "version": version});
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
    let source = if v["source"].as_str() == Some(Source::GitHub.name()) { Source::GitHub } else { Source::Arena };
    (age >= chrono::TimeDelta::zero() && age < chrono::TimeDelta::days(1))
        .then(|| (v["version"].as_str().map(str::to_string), source))
}

/// The update put in place and said, or why not. Where it comes from is found again here, as a look finds it.
async fn install_now(me: &Updates, sh: &Shared) {
    let out = sh.out.clone();
    let Some(exe) = me.exe() else {
        send(&out, json!({"type": "update_done", "error": "This program's own path is not known: nothing changed."}));
        return;
    };
    let mut last = None;
    let progress = |version: &str, pct: u8| {
        if last != Some(pct) {
            last = Some(pct);
            send(&out, json!({"type": "update_progress", "version": version, "pct": pct}));
        }
    };
    let current = ca_core::VERSION;
    let releases = Releases::from_env(sh.settings.env());
    let arena = sh.arena.as_ref();
    let done = match look(arena, &releases, me.policy(sh, true), Duration::from_secs(30)).await {
        Look::Arena(builds) => match arena {
            Some(arena) => match trust(&exe, sh.ca.as_deref()) {
                Ok(trust) => {
                    crate::log::line(&format!("Updating Code Arena {current} from {}", arena.base()));
                    install(arena, &builds, &exe, current, &rid(), &trust, UnixTime::now(), progress).await
                }
                Err(e) => Err(e),
            },
            None => Err("Not signed in to an Arena yet: nothing changed.".into()),
        },
        Look::GitHub(Ok(version)) => {
            let shown = me.inner.lock().ok().and_then(|i| i.found.clone());
            if informed(shown.as_ref(), &version) {
                crate::log::line(&format!("Updating Code Arena {current} from {RELEASES}"));
                github::install(&releases, &version, &exe, current, &rid(), progress).await
            } else if newer(&version, current) {
                // What was offered is not this: it is offered now, said as what it is, and the next click takes it.
                let offer = said(&version, current, Source::GitHub);
                me.found(Some((version.clone(), Source::GitHub)));
                let error = format!("Nothing changed: the newer Code Arena is not the one offered before. {offer}");
                send(&out, json!({"type": "update_done", "error": error}));
                send(
                    &out,
                    json!({"type": "update_checked", "available": true, "version": version, "current": current,
                           "said": offer, "source": Source::GitHub.name(), "asked": true}),
                );
                return;
            } else {
                Err(format!("Code Arena {current} is the newest on GitHub."))
            }
        }
        Look::GitHub(Err(e)) | Look::Failed(e) => Err(e),
        Look::Barred { none_served, why } => Err(barred_said(arena.map(|a| a.base()), none_served, current, &why)),
        Look::Off if crate::remote_face::serving() => {
            Err("This Code Arena drives a window on another computer: update Code Arena on that computer.".into())
        }
        Look::Off => Err("Nobody was asked for a newer Code Arena.".into()),
    };
    match done {
        Ok(done) => {
            crate::log::line(&done.said);
            if let Ok(mut i) = me.inner.lock() {
                i.installed = Some(done.version.clone());
            }
            send(
                &out,
                json!({"type": "update_done", "version": done.version, "program": exe.display().to_string(),
                       "said": done.said}),
            );
        }
        Err(error) => {
            crate::log::line(&error);
            send(&out, json!({"type": "update_done", "error": error}));
        }
    }
}

/// Whether the person was offered exactly this version from GitHub (and so told that it is not signed by their
/// Arena) before asking to install it.
fn informed(shown: Option<&(String, Source)>, version: &str) -> bool {
    shown.is_some_and(|(v, s)| *s == Source::GitHub && v == version)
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

/// Why the program at `exe` is not one an update replaces, or Ok.
fn replaceable(exe: &Path) -> Result<(), String> {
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
/// runnable, renamed over it. What it did, or why it did not (nothing is changed then).
#[allow(clippy::too_many_arguments)]
pub async fn install(
    arena: &ca_arena::ArenaClient,
    builds: &ca_arena::downloads::Builds,
    exe: &Path,
    current: &str,
    rid: &str,
    trust: &Trust,
    now: UnixTime,
    mut progress: impl FnMut(&str, u8),
) -> Result<Installed, String> {
    replaceable(exe)?;
    if other_client(&builds.version) {
        return Err(other_client_said(arena.base(), &builds.version, current));
    }
    let Some(build) = builds.of(rid).filter(|_| newer(&builds.version, current)) else {
        return Err(format!("Code Arena {current} is the newest this Arena has for {rid}."));
    };
    let version = builds.version.clone();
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
            return Err(e);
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
            return Err(format!("The download is not the one Arena's CA signed ({p}): nothing changed."));
        }
    }
    if let Err(e) = swap(&temporary, exe) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("Code Arena could not be replaced ({e}): nothing changed."));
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
    let mut file =
        std::fs::File::create(to).map_err(|e| format!("The download could not be written ({e}): nothing changed."))?;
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

/// The checked download put in the program's place: made runnable and renamed over it, or (on Windows) the
/// running one moved aside first.
fn swap(temporary: &Path, exe: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temporary, std::fs::Permissions::from_mode(0o755))?;
    }
    if cfg!(windows) {
        let aside = with_suffix(exe, ".old");
        let _ = std::fs::remove_file(&aside);
        std::fs::rename(exe, &aside)?;
        if let Err(e) = std::fs::rename(temporary, exe) {
            let _ = std::fs::rename(&aside, exe);
            return Err(e);
        }
        return Ok(());
    }
    std::fs::rename(temporary, exe)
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

    const CA: &[u8] = include_bytes!("../tests/fixtures/update/ca.pem");
    const OTHER_CA: &[u8] = include_bytes!("../tests/fixtures/update/other-ca.pem");
    const CERT: &[u8] = include_bytes!("../tests/fixtures/update/code-signing.crt");
    const SUMS: &[u8] = include_bytes!("../tests/fixtures/update/SHA256SUMS");
    const SIG: &[u8] = include_bytes!("../tests/fixtures/update/SHA256SUMS.sig");
    const BUILD: &[u8] = include_bytes!("../tests/fixtures/update/build");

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
        install(client, &builds, exe, current, rid, trust, now, progress).await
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
        let s = said("1.6.0", "1.5.0", Source::GitHub);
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

    /// Every switch on, nobody asked, a program that is not in a build folder.
    fn on() -> Policy {
        Policy { check: true, github: true, pinned: false, built_here: false, asked: false, serving: false }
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
                let l = look(Some(&client), &releases, policy, wait).await;
                (l, asked(&server).await)
            }
            None => (look(None, &releases, policy, wait).await, 0),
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
        let l = look(Some(&client), &releases, on(), Duration::from_secs(5)).await;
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
        assert!(!informed(None, "1.6.0"), "nothing offered");
    }

    #[test]
    fn what_is_said_when_github_is_not_asked() {
        let why = Policy { github: false, ..on() }.github_barred().expect("barred");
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
        assert_eq!(fallback_said(&Policy { github: false, ..on() }), why);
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
    async fn arena(sig: &[u8], signed: bool) -> MockServer {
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
}
