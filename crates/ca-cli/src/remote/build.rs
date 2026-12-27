//! A host's build: which one it takes, where it is on this computer, and the release this computer fetches it from when it
//! is nowhere here. Nothing is downloaded on the host.
//!
//! Looked for in this order: where the person puts them ([`build_dirs`]), this program itself when it is the very build,
//! those fetched before (`remote-builds/VERSION/RID/` in the data folder), and the release: GitHub's, or the Arena's
//! mirror of it. Whether those may be asked at all is the updates' to say ([`crate::ide_update::Policy`]). `remote/` in the
//! data folder is the person's: nothing is written or taken away there.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::{Probe, Target, sha256_of};
use crate::ide_update::github::{Releases, asset, fetch_saying};

/// The release's name for a host's build (`linux-x64-static`, `osx-arm64`), none for another system.
pub fn host_rid(os: &str, arch: &str) -> Option<&'static str> {
    let arm = match arch {
        "x86_64" | "amd64" => false,
        "aarch64" | "arm64" => true,
        _ => return None,
    };
    match (os, arm) {
        ("Linux", false) => Some("linux-x64-static"),
        ("Linux", true) => Some("linux-arm64-static"),
        ("Darwin", false) => Some("osx-x64"),
        ("Darwin", true) => Some("osx-arm64"),
        _ => None,
    }
}

/// The system in the person's words.
pub fn system(rid: &str) -> &'static str {
    match rid {
        "linux-x64-static" => "Linux x64",
        "linux-arm64-static" => "Linux arm64",
        "osx-x64" => "macOS x64",
        "osx-arm64" => "macOS arm64",
        _ => "that system",
    }
}

fn triple_of(rid: &str) -> &'static str {
    match rid {
        "linux-arm64-static" => "aarch64-unknown-linux-musl",
        "osx-arm64" => "aarch64-apple-darwin",
        "osx-x64" => "x86_64-apple-darwin",
        _ => "x86_64-unknown-linux-musl",
    }
}

/// Where a host's build is looked for on this machine, in order: `CODE_ARENA_REMOTE_BUILDS`, the data folder's
/// `remote/`, and this program's own folder (where the release's packages put their programs).
pub fn build_dirs(data: &Path, env: &ca_settings::Env) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = env.get("CODE_ARENA_REMOTE_BUILDS") {
        dirs.push(PathBuf::from(d));
    }
    dirs.push(data.join("remote"));
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(d);
    }
    dirs
}

/// The build of this version for a host of `rid` in one of `dirs`: the release's package as it was downloaded
/// (`code-arena-VERSION-RID.tar.gz`), unpacked (`code-arena-VERSION-RID/code-arena`), or its program alone
/// (`code-arena-VERSION-RID`); in a build tree, cargo's own musl build beside this one's
/// (`target/x86_64-unknown-linux-musl/release/code-arena`).
/// cargo's, whose name says no version, only when it says it is this one (`--version`): a stale build would be
/// uploaded, refused by the probe, and offered again.
pub fn local_build(rid: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let name = format!("code-arena-{}-{rid}", ca_core::VERSION);
    let triple = triple_of(rid);
    for d in dirs {
        let named = [d.join(format!("{name}.tar.gz")), d.join(&name).join("code-arena"), d.join(&name)];
        if let Some(found) = named.into_iter().find(|p| p.is_file()) {
            return Some(found);
        }
        if let Some(cargo_s) = d.parent().map(|target| target.join(triple).join("release").join("code-arena"))
            && cargo_s.is_file()
            && says_this_version(&cargo_s)
        {
            return Some(cargo_s);
        }
    }
    None
}

/// Whether a program says it is this version of Code Arena (`--version`).
fn says_this_version(program: &Path) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1) == Some(ca_core::VERSION))
}

/// The folder a release's package holds its program in (`code-arena-VERSION-RID` of `….tar.gz`), none for a
/// program.
pub(super) fn package_folder(build: &Path) -> Option<String> {
    let name = build.file_name()?.to_str()?;
    name.strip_suffix(".tar.gz").map(str::to_string)
}

/// The SHA-256 the release's `SHA256SUMS` beside `build` lists for it, when there is one.
pub(super) fn listed_sum(build: &Path) -> Option<String> {
    let name = build.file_name()?.to_str()?;
    let text = std::fs::read_to_string(build.parent()?.join("SHA256SUMS")).ok()?;
    text.lines().find_map(|l| {
        let (sum, file) = l.split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| sum.to_ascii_lowercase())
    })
}

/// Where a release may be fetched from.
#[derive(Debug, Clone, Default)]
pub struct Source {
    /// Those that may be asked, in order.
    pub from: Vec<Releases>,
    /// Why the others are not, in sentences.
    pub barred: String,
}

impl Source {
    pub fn of(app: &crate::app::App, exe: &Path) -> Source {
        let policy = crate::ide_update::Policy::of(&app.settings, Some(exe), true);
        let mut s = Source::default();
        match policy.fetch_barred() {
            None => s.from.push(Releases::from_env(app.settings.env())),
            Some(why) => s.barred = why,
        }
        let mirror = || app.arena().ok().map(|a| Releases::mirror(a.base(), app.ca()));
        match policy.mirror_barred() {
            None => match mirror() {
                Some(Ok(m)) => s.from.push(m),
                Some(Err(why)) => s.bar(&why),
                None => {}
            },
            // Why the mirror is not asked is worth a word only where nothing is.
            Some(why) if s.from.is_empty() => s.bar(&why),
            Some(_) => {}
        }
        s
    }

    fn bar(&mut self, why: &str) {
        self.barred = format!("{} {why}", self.barred).trim().to_string();
    }
}

/// Where a host's build is.
#[derive(Debug, Clone)]
pub enum Build {
    Here(PathBuf),
    /// In a release, to be fetched once the person says yes. Its size, when it is said.
    There {
        release: Releases,
        size: Option<u64>,
    },
}

/// All that is looked through for a build of this version.
pub struct Places<'a> {
    pub data: &'a Path,
    pub dirs: &'a [PathBuf],
    pub source: &'a Source,
    /// This program, and the build it is.
    pub own: Option<(&'a Path, &'a str)>,
}

fn fetched(data: &Path) -> PathBuf {
    data.join("remote-builds")
}

/// The build for `rid`, or why there is none to be had. It reads files and asks the release: not for the window's thread.
pub async fn find(places: &Places<'_>, rid: &'static str) -> Result<Build, String> {
    let v = ca_core::VERSION;
    let into = fetched(places.data).join(v).join(rid);
    let (dirs, before) = (places.dirs.to_vec(), into.clone());
    let own = places.own.filter(|(_, r)| *r == rid).map(|(p, _)| p.to_path_buf());
    let here = tokio::task::spawn_blocking(move || {
        local_build(rid, &dirs).or(own.filter(|p| p.is_file())).or_else(|| {
            // One that is not whole any more is fetched again.
            let file = before.join(asset(v, rid));
            let sum = listed_sum(&file)?;
            sha256_of(&file).is_ok_and(|s| s == sum).then_some(file)
        })
    });
    if let Some(p) = here.await.map_err(|e| e.to_string())? {
        return Ok(Build::Here(p));
    }
    if v.ends_with("-dev") {
        return Err(format!("{v} has no release to download."));
    }
    let mut why = places.source.barred.clone();
    for release in &places.source.from {
        match release.size(v, &asset(v, rid)).await {
            Ok(size) => return Ok(Build::There { release: release.clone(), size }),
            Err(e) => why = format!("{why} {e}").trim().to_string(),
        }
    }
    Err(why)
}

/// The release's build fetched here and checked: its file. `progress`: the percent, when its size is said.
pub async fn fetch(
    release: &Releases,
    data: &Path,
    rid: &'static str,
    progress: impl FnMut(u8),
) -> Result<PathBuf, String> {
    let v = ca_core::VERSION;
    let into = fetched(data).join(v).join(rid);
    fetch_saying(release, v, rid, &into, progress).await?;
    let name = asset(v, rid);
    // What it was checked against is written beside it, and read again before each sending.
    let done = tokio::task::spawn_blocking(move || {
        let file = into.join(&name);
        let sum = sha256_of(&file)?;
        std::fs::write(into.join("SHA256SUMS"), format!("{sum}  {name}\n"))?;
        Ok::<_, std::io::Error>(file)
    });
    done.await.map_err(|e| e.to_string())?.map_err(|e| format!("The build could not be kept: {e}."))
}

/// The builds of other versions fetched here before, taken away.
pub fn forget_older(data: &Path) {
    for e in std::fs::read_dir(fetched(data)).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n != ca_core::VERSION && crate::ide_update::version_ok(n)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The SHA-256 of a build that is to be sent, once it is the one its list names.
pub fn checked(build: &Path) -> Result<String, String> {
    let sum = sha256_of(build).map_err(|e| format!("{} could not be read: {e}", build.display()))?;
    match listed_sum(build) {
        Some(listed) if listed != sum => Err(format!(
            "{} is not the file its SHA256SUMS names (its SHA-256 is {sum}, the list's {listed}): it was not sent.",
            build.display()
        )),
        _ => Ok(sum),
    }
}

/// What the person is told to put where for a host that has no Code Arena of this version, when no build of it is to be
/// had: `why`.
pub fn what_to_install(t: &Target, p: &Probe, dirs: &[PathBuf], why: &str) -> super::Failed {
    let v = ca_core::VERSION;
    let host = t.label();
    let found = if p.others.is_empty() { String::new() } else { format!(" (it has {})", p.others.join("; ")) };
    let none = |text: String| super::Failed::new(super::Why::NoProgram, text);
    let Some(rid) = host_rid(&p.os, &p.arch) else {
        let system = match p.os.as_str() {
            "" => "a system that did not say what it is".to_string(),
            os => format!("{os} ({})", p.arch),
        };
        return none(format!(
            "{host} runs {system}{found}, for which there is no build: install Code Arena {v} there yourself, as \
             ~/.code-arena/bin/code-arena-{v} or code-arena on its PATH, then connect again."
        ));
    };
    let folder = dirs.first().cloned().unwrap_or_default();
    // Made first: the words name it, and the window can open it.
    let _ = std::fs::create_dir_all(&folder);
    let (folder, file) = (folder.display().to_string(), asset(v, rid));
    let why = if why.is_empty() { String::new() } else { format!(" {why}") };
    none(format!(
        "{host} has no Code Arena {v}{found}, and there is no build of it for {} here to send.{why} Put the release's \
         {file} (with its SHA256SUMS) in {folder}, then connect again; or install Code Arena {v} on {host} as \
         ~/.code-arena/bin/code-arena-{v}.",
        system(rid)
    ))
    .with("folder", folder)
    .with("file", file)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "build_tests.rs"]
mod tests;
