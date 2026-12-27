//! Code Arena's own releases: on GitHub, or in the signed-in Arena's mirror of them. Where an update comes from when
//! the Arena serves no builds of its own (it answers 404, as Arena 8.2 and later do) or no Arena is signed in.
//!
//! On GitHub, the latest version is read from where `releases/latest` sends a browser (`…/releases/tag/v1.6.0`), not
//! from GitHub's API. Its archive (`code-arena-{version}-{rid}.tar.gz`, `.zip` on Windows, as `scripts/package.sh`
//! names them), `SHA256SUMS` and `SHA256SUMS.sig` come from that release's `releases/download/v{version}/`.
//!
//! The mirror is one flat folder holding the latest release's files as they are on GitHub, at
//! `{arena}/api/downloads/code-arena-releases/{name}`; its version is read from the archives' names in its signed
//! `SHA256SUMS` (all must agree). It is asked only when this program has Code Arena's release key ([`super::signed`]).
//!
//! With a release key, the `SHA256SUMS` from either must be signed with it, checked over its exact bytes before
//! anything in it is read; without one, GitHub's is taken as before, and its check catches a broken download, not a
//! release replaced with its list. Either way the archive must have its line in `SHA256SUMS` and match it, and the
//! package's folder must be named for the version, which must be newer than this one.
//!
//! The requests carry nothing of the person's: a client of their own, never the Arena's (no key, no cookies, no
//! referrer), with a user agent that names no version; short time limits and capped sizes. GitHub's: https only,
//! the system's CAs, redirects followed only to GitHub's own hosts. The mirror's: the Arena's own address only, https
//! (http only on this computer), the CA trusted for the Arena too, and no redirect followed at all.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::{StatusCode, Url};
use sha2::{Digest, Sha256};

use super::signed::Signing;

/// Code Arena's repository on GitHub, whose releases are asked.
pub const GITHUB: &str = "https://github.com/Binchitects/code-arena";

/// Where under an Arena's address its mirror of the releases is.
pub const MIRROR: &str = "/api/downloads/code-arena-releases";

/// The systems a release builds for (`.github/workflows/release.yml`), the -static ones first: their names end as
/// the others' do.
const RIDS: &[&str] = &[
    "linux-x64-static",
    "linux-arm64-static",
    "linux-x64",
    "linux-arm64",
    "osx-arm64",
    "osx-x64",
    "win-x64",
    "win-arm64",
];

/// The hosts a request to GitHub's releases may be sent on to: github.com itself and where it was seen to keep the
/// assets (December 2026). Another is refused, and the update with it.
const HOSTS: &[&str] = &["github.com", "release-assets.githubusercontent.com"];

/// What the requests call themselves: no version, no system.
const AGENT: &str = "code-arena";

/// How long a connection, an answer and each piece of a download may take.
const CONNECT: Duration = Duration::from_secs(10);
const ANSWER: Duration = Duration::from_secs(20);
const PIECE: Duration = Duration::from_secs(60);

/// The most `SHA256SUMS` and an archive may be.
const MOST_SUMS: u64 = 64 * 1024;
const MOST_ARCHIVE: u64 = 512 * 1024 * 1024;
/// The most one file unpacked from a zip may be.
const MOST_FILE: u64 = 1024 * 1024 * 1024;

/// How many redirects are followed.
const HOPS: usize = 5;

/// Where the releases are asked: GitHub (or, for tests only, a server on this computer standing in for it), or an
/// Arena's mirror of them.
#[derive(Debug, Clone)]
pub struct Releases {
    base: Url,
    /// On this computer: only its own address is asked, over http too.
    local: bool,
    origin: Origin,
    /// The CAs trusted for the mirror besides the system's (the Arena's, `ARENA_CA_CERT`), as PEM.
    ca: Option<Vec<u8>>,
    /// The release keys `SHA256SUMS` is checked with.
    signing: Signing,
}

/// Which releases these are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    GitHub,
    Mirror,
}

/// Why an update from one place did not happen: what is said, and whether the other place may still serve it
/// (nothing here was changed: the release could not be had, or was refused).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub said: String,
    pub elsewhere: bool,
    /// The new program does not run here: this version is not tried again by itself.
    pub unfit: bool,
}

impl Failure {
    pub(super) fn here(said: impl Into<String>) -> Self {
        Self { said: said.into(), elsewhere: false, unfit: false }
    }

    fn fetch(said: impl Into<String>) -> Self {
        Self { said: said.into(), elsewhere: true, unfit: false }
    }

    pub(super) fn unfit(said: impl Into<String>) -> Self {
        Self { said: said.into(), elsewhere: false, unfit: true }
    }
}

impl From<String> for Failure {
    fn from(said: String) -> Self {
        Self::here(said)
    }
}

impl Releases {
    /// Code Arena's releases on GitHub.
    pub fn github() -> Self {
        Self {
            base: Url::parse(GITHUB).expect("the address is valid"),
            local: false,
            origin: Origin::GitHub,
            ca: None,
            signing: Signing::compiled(),
        }
    }

    /// The mirror of the releases of the Arena at `arena` (its address, as signed in to), trusting `ca` too: https,
    /// or http on this computer only. Why not, when the address is neither.
    pub fn mirror(arena: &str, ca: Option<&Path>) -> Result<Self, String> {
        let base = Url::parse(&format!("{}{MIRROR}", arena.trim_end_matches('/')))
            .map_err(|e| format!("Your Arena's address ({arena}) is not one its mirror can be asked at: {e}"))?;
        let local = loopback(&base);
        if base.scheme() != "https" && !(local && base.scheme() == "http") {
            return Err(format!(
                "Your Arena's mirror of the releases is not asked: the Arena's address ({arena}) is not https."
            ));
        }
        if !base.username().is_empty() || base.password().is_some() || base.query().is_some() {
            return Err(format!("Your Arena's mirror of the releases is not asked: {arena} is no plain address."));
        }
        let ca = match ca {
            Some(f) => Some(std::fs::read(f).map_err(|e| {
                format!(
                    "Your Arena's mirror of the releases is not asked: the CA {} could not be read ({e}).",
                    f.display()
                )
            })?),
            None => None,
        };
        Ok(Self { base, local, origin: Origin::Mirror, ca, signing: Signing::compiled() })
    }

    /// The same releases, checked with `signing` instead of the keys compiled in (tests, with keys of their own).
    #[cfg(test)]
    pub fn with_signing(mut self, signing: Signing) -> Self {
        self.signing = signing;
        self
    }

    /// Whether a server of this computer's stands in for GitHub (a test's).
    pub fn stands_in(&self) -> bool {
        self.local && self.origin == Origin::GitHub
    }

    /// Whether a release's signature is checked: there is a key (or a key file that cannot be read, which refuses all).
    pub fn has_keys(&self) -> bool {
        self.signing != Signing::Absent
    }

    /// Which releases these are.
    #[cfg(test)]
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// Where they are, in words: "GitHub", "your Arena's mirror of the releases".
    pub fn who(&self) -> &'static str {
        match self.origin {
            Origin::GitHub => "GitHub",
            Origin::Mirror => "your Arena's mirror of the releases",
        }
    }

    /// As [`Self::who`], at the start of a sentence.
    fn subject(&self) -> &'static str {
        match self.origin {
            Origin::GitHub => "GitHub",
            Origin::Mirror => "Your Arena's mirror of the releases",
        }
    }

    /// GitHub's, unless the environment names a server on this computer (`CODE_ARENA_UPDATE_RELEASES`, for tests):
    /// any other address there is not taken. Only the process's environment says it, never a settings file.
    pub fn from_env(env: &ca_settings::Env) -> Self {
        env.get(ca_settings::env::UPDATE_RELEASES).and_then(Self::local).unwrap_or_else(Self::github)
    }

    /// A server on this computer (`http://127.0.0.1:PORT`) standing in for GitHub, or None for any other address.
    pub fn local(base: &str) -> Option<Self> {
        let base = Url::parse(base.trim_end_matches('/')).ok()?;
        (loopback(&base) && matches!(base.scheme(), "http" | "https")).then_some(Self {
            base,
            local: true,
            origin: Origin::GitHub,
            ca: None,
            signing: Signing::compiled(),
        })
    }

    /// The address under the repository's (`releases/latest`).
    fn at(&self, rest: &str) -> Result<Url, String> {
        let base = self.base.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}/{rest}")).map_err(|e| format!("{rest} is no address: {e}"))
    }

    /// Whether a request may go to `url`: GitHub's hosts over https (a test's server: its own address only); the
    /// mirror's own folder only.
    pub fn allowed(&self, url: &Url) -> bool {
        if !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        if self.origin == Origin::Mirror {
            return url.scheme() == self.base.scheme()
                && url.host() == self.base.host()
                && url.port_or_known_default() == self.base.port_or_known_default()
                && url.path().starts_with(&format!("{}/", self.base.path().trim_end_matches('/')));
        }
        if self.local {
            return url.scheme() == self.base.scheme()
                && url.host() == self.base.host()
                && url.port_or_known_default() == self.base.port_or_known_default();
        }
        url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && url.host_str().is_some_and(|h| HOSTS.contains(&h))
    }

    /// A client of its own: no key, no cookies, no referrer, no redirect followed by itself; the system's CAs (and,
    /// for the mirror, the Arena's).
    fn client(&self) -> Result<reqwest::Client, String> {
        let mut b = reqwest::Client::builder()
            .user_agent(AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .cookie_store(false)
            .https_only(!self.local)
            .connect_timeout(CONNECT)
            .use_rustls_tls();
        if let Some(pem) = &self.ca {
            let certs = reqwest::Certificate::from_pem_bundle(pem).map_err(|e| {
                format!("{} could not be asked: the Arena's CA could not be read ({e}).", self.subject())
            })?;
            for c in certs {
                b = b.add_root_certificate(c);
            }
        }
        b.build().map_err(|e| format!("{} could not be asked: {e}", self.subject()))
    }

    /// The latest release's version, from where GitHub's `releases/latest` sends a browser (`…/releases/tag/v1.6.0`).
    pub async fn latest(&self) -> Result<String, String> {
        let client = self.client()?;
        let url = self.at("releases/latest")?;
        let res = tokio::time::timeout(ANSWER, client.head(url.clone()).send())
            .await
            .map_err(|_| "GitHub did not answer in time.".to_string())?
            .map_err(|e| format!("GitHub could not be asked: {}", ca_net::explain(&e)))?;
        let to = moved_to(&url, &res).ok_or_else(|| {
            format!("GitHub did not say which release is the latest (it answered {}).", res.status().as_u16())
        })?;
        let tag = self.at("releases/tag/")?;
        let version = (self.allowed(&to) && to.query().is_none())
            .then(|| to.path().strip_prefix(tag.path()))
            .flatten()
            .and_then(|t| t.strip_prefix('v'))
            .filter(|v| super::version_ok(v));
        version.map(str::to_string).ok_or_else(|| "GitHub's latest release is not one of Code Arena's versions.".into())
    }

    /// Where a file of release `version` is: GitHub's `releases/download/v{version}/{name}`, the mirror's `{name}`.
    fn file(&self, version: &str, name: &str) -> Result<Url, String> {
        match self.origin {
            Origin::GitHub => self.at(&format!("releases/download/v{version}/{name}")),
            Origin::Mirror => self.at(name),
        }
    }

    /// The answer to GET `url` (Ok(None): it is not there, 404), following GitHub's redirects to its own hosts only,
    /// and none of the mirror's.
    async fn get(&self, client: &reqwest::Client, mut url: Url) -> Result<Option<reqwest::Response>, String> {
        for _ in 0..=HOPS {
            if !self.allowed(&url) {
                return Err(format!(
                    "GitHub sent the download to {}, which is not one of its own hosts: nothing was taken from there, \
                     and nothing changed.",
                    url.host_str().unwrap_or("an address with no host")
                ));
            }
            let res = tokio::time::timeout(ANSWER, client.get(url.clone()).send())
                .await
                .map_err(|_| format!("{} did not answer in time.", self.subject()))?
                .map_err(|e| format!("{} could not be asked: {}", self.subject(), ca_net::explain(&e)))?;
            if res.status().is_redirection() && self.origin == Origin::Mirror {
                return Err(format!(
                    "Your Arena's mirror of the releases sent {} elsewhere ({}): that is not followed, and nothing \
                     changed.",
                    name_in(&url),
                    res.status().as_u16()
                ));
            }
            if let Some(next) = moved_to(&url, &res) {
                url = next;
                continue;
            }
            return match res.status() {
                StatusCode::OK => Ok(Some(res)),
                StatusCode::NOT_FOUND => Ok(None),
                s => Err(format!("{} answered {} for {}: nothing changed.", self.subject(), s.as_u16(), name_in(&url))),
            };
        }
        Err("GitHub sent the download on too many times: nothing changed.".into())
    }

    /// A small file of release `version` (`SHA256SUMS`, its signature), whole, at most `most` bytes; None when it is
    /// not there.
    async fn small(&self, version: &str, name: &str, most: u64) -> Result<Option<Vec<u8>>, String> {
        let client = self.client()?;
        let Some(mut res) = self.get(&client, self.file(version, name)?).await? else { return Ok(None) };
        let mut all = Vec::new();
        while let Some(piece) = next_piece(&mut res, self.subject()).await? {
            all.extend_from_slice(&piece);
            if all.len() as u64 > most {
                return Err(format!("The release's {name} is larger than such a file is: nothing changed."));
            }
        }
        Ok(Some(all))
    }

    /// The release's `SHA256SUMS`, checked against its signature (`SHA256SUMS.sig`) with the release keys before it is
    /// read: and whether it was (false: there is no key to check with, and the releases are GitHub's).
    pub async fn sums(&self, version: &str) -> Result<(String, bool), String> {
        if self.origin == Origin::Mirror && !self.signing.has_keys() {
            return Err(no_key_said());
        }
        let Some(sums) = self.small(version, "SHA256SUMS", MOST_SUMS).await? else {
            return Err(match self.origin {
                Origin::GitHub => "GitHub answered 404 for SHA256SUMS: nothing changed.".into(),
                Origin::Mirror => "Your Arena keeps no mirror of Code Arena's releases (it answered 404).".into(),
            });
        };
        let signature = match self.signing {
            Signing::Absent => None,
            _ => self.small(version, "SHA256SUMS.sig", super::signed::MOST_SIGNATURE).await?,
        };
        let signed = self.signing.check(&sums, signature.as_deref(), self.who())?;
        let text = String::from_utf8(sums)
            .map_err(|_| "The release's SHA256SUMS is not text: nothing changed.".to_string())?;
        Ok((text, signed))
    }

    /// The version of the mirror's release, read from the archives' names in its signed `SHA256SUMS` (they must all be
    /// of one version), when it has an archive for `rid`; or why it has none to offer.
    pub async fn listed_version(&self, rid: &str) -> Result<String, String> {
        let (sums, _) = self.sums("").await?;
        let version = one_version(&sums)?;
        listed(&sums, &asset(&version, rid))
            .map_err(|_| format!("{} holds Code Arena {version}, but no build of it for {rid}.", self.subject()))?;
        Ok(version)
    }

    /// How large a file of the release's is, no byte of it read (None: the answer does not say); or why it is not to be
    /// had.
    pub async fn size(&self, version: &str, name: &str) -> Result<Option<u64>, String> {
        let client = self.client()?;
        match self.get(&client, self.file(version, name)?).await? {
            Some(res) => Ok(res.content_length().filter(|n| *n > 0)),
            None => Err(format!("{} has no {name}.", self.subject())),
        }
    }

    /// A file of the release's, written to `to` as it comes: its length and SHA-256. `progress` is given the
    /// percent, when the answer says its length.
    pub async fn download(
        &self,
        version: &str,
        name: &str,
        to: &Path,
        mut progress: impl FnMut(u8),
    ) -> Result<(u64, String), String> {
        let client = self.client()?;
        let Some(mut res) = self.get(&client, self.file(version, name)?).await? else {
            return Err(format!("{} answered 404 for {name}: nothing changed.", self.subject()));
        };
        let said = res.content_length();
        let too_large = || format!("{name} is larger than a Code Arena build is: nothing changed.");
        if said.is_some_and(|n| n > MOST_ARCHIVE) {
            return Err(too_large());
        }
        let unwritten = |e: std::io::Error| format!("The download could not be written ({e}): nothing changed.");
        let mut file = std::fs::File::create(to).map_err(unwritten)?;
        let (mut hash, mut length) = (Sha256::new(), 0u64);
        progress(0);
        while let Some(piece) = next_piece(&mut res, self.subject()).await? {
            length += piece.len() as u64;
            if length > MOST_ARCHIVE {
                return Err(too_large());
            }
            file.write_all(&piece).map_err(unwritten)?;
            hash.update(&piece);
            if let Some(pct) = said.and_then(|of| length.saturating_mul(100).checked_div(of)) {
                progress(pct.min(100) as u8);
            }
        }
        file.flush().map_err(unwritten)?;
        Ok((length, hex(&hash.finalize())))
    }
}

/// Where a redirect sends to, when the answer is one.
fn moved_to(from: &Url, res: &reqwest::Response) -> Option<Url> {
    if !res.status().is_redirection() {
        return None;
    }
    let to = res.headers().get(reqwest::header::LOCATION)?.to_str().ok()?;
    from.join(to).ok()
}

/// The last part of an address's path, to name what was asked for.
fn name_in(url: &Url) -> String {
    url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default().to_string()
}

/// The answer's next piece, within [`PIECE`]; `who` sent it.
async fn next_piece(res: &mut reqwest::Response, who: &str) -> Result<Option<Vec<u8>>, String> {
    let piece = tokio::time::timeout(PIECE, res.chunk())
        .await
        .map_err(|_| format!("{who} stopped sending the download: nothing changed. Try again in a moment."))?
        .map_err(|e| {
            format!(
                "{who} stopped sending the download ({}): nothing changed. Try again in a moment.",
                ca_net::explain(&e)
            )
        })?;
    Ok(piece.map(|p| p.to_vec()))
}

/// Whether an address is this computer's.
fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// What is said when the mirror would be asked by a program with no release key.
pub fn no_key_said() -> String {
    "Your Arena's mirror of the releases is not used: this Code Arena has no release key to check that a release is \
     Code Arena's."
        .into()
}

/// The version of an archive's name (`code-arena-{version}-{rid}.tar.gz` or `.zip`, of a system a release builds
/// for), or None for any other name.
fn archive_version(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("code-arena-")?;
    let rest = rest.strip_suffix(".tar.gz").or_else(|| rest.strip_suffix(".zip"))?;
    RIDS.iter().find_map(|rid| rest.strip_suffix(rid).and_then(|v| v.strip_suffix('-')))
}

/// The one version the archives `SHA256SUMS` lists are of, or why there is none.
pub fn one_version(sums: &str) -> Result<String, String> {
    let mut versions: Vec<&str> = Vec::new();
    for line in sums.lines() {
        let line = line.trim_end_matches('\r');
        let Some((_, rest)) = line.split_once(' ') else { continue };
        let Some(file) = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*')) else { continue };
        if let Some(v) = archive_version(file)
            && !versions.contains(&v)
        {
            versions.push(v);
        }
    }
    match versions.as_slice() {
        [] => Err("The release's SHA256SUMS lists no Code Arena archive.".into()),
        [v] if super::version_ok(v) => Ok(v.to_string()),
        [v] => Err(format!("The release's SHA256SUMS lists archives of {v}, which is not a version.")),
        _ => {
            Err(format!("The release's SHA256SUMS lists archives of more than one version ({}).", versions.join(", ")))
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The release's archive for a system, as `scripts/package.sh` names it.
pub fn asset(version: &str, rid: &str) -> String {
    let kind = if rid.starts_with("win-") { "zip" } else { "tar.gz" };
    format!("code-arena-{version}-{rid}.{kind}")
}

/// The SHA-256 that `SHA256SUMS` gives for exactly `name` (`{sum}  {name}`, or `{sum} *{name}`), or why there is
/// none to check against.
pub fn listed(sums: &str, name: &str) -> Result<String, String> {
    let mut found: Vec<String> = Vec::new();
    for line in sums.lines() {
        let line = line.trim_end_matches('\r');
        let Some((sum, rest)) = line.split_once(' ') else { continue };
        let file = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'));
        if file == Some(name) {
            let sum = sum.to_ascii_lowercase();
            if !found.contains(&sum) {
                found.push(sum);
            }
        }
    }
    match found.as_slice() {
        [] => {
            Err(format!("The release's SHA256SUMS has no line for {name}, so it cannot be checked: nothing changed."))
        }
        [sum] if sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(sum.clone()),
        _ => Err(format!("The release's SHA256SUMS does not give one SHA-256 for {name}: nothing changed.")),
    }
}

/// macOS's app beside the programs.
const APP: &str = "Code Arena.app";

/// What a package holds under its folder (`code-arena-{version}-{rid}/`), as `scripts/package.sh` packs it: its
/// folders and its files. Nothing else is taken.
fn packed(rid: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut folders = vec![""];
    let mut files = vec![program_name(rid), ide_name(rid), "LICENSE", "README.txt"];
    if rid.starts_with("osx-") {
        folders.extend([
            APP,
            "Code Arena.app/Contents",
            "Code Arena.app/Contents/MacOS",
            "Code Arena.app/Contents/Resources",
        ]);
        files.extend([
            "Code Arena.app/Contents/Info.plist",
            "Code Arena.app/Contents/MacOS/code-arena-launcher",
            "Code Arena.app/Contents/Resources/code-arena.icns",
        ]);
    }
    (folders, files)
}

/// Whether an archive's entry (`code-arena-1.6.0-linux-x64/code-arena`; a folder may end in `/`) is one the package
/// holds: never an absolute path, a `..`, a `\` or a name of its own.
pub fn packs(entry: &str, version: &str, rid: &str) -> bool {
    let top = format!("code-arena-{version}-{rid}");
    let (name, folder) = match entry.strip_suffix('/') {
        Some(n) => (n, true),
        None => (entry, false),
    };
    if name.contains('\\') || name.contains('\0') || name.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return false;
    }
    let inside = if name == top {
        ""
    } else {
        match name.strip_prefix(top.as_str()).and_then(|r| r.strip_prefix('/')) {
            Some(r) => r,
            None => return false,
        }
    };
    let (folders, files) = packed(rid);
    folders.contains(&inside) || (!folder && files.contains(&inside))
}

/// The archive unpacked into `into` (a new, empty folder): its folder, `into/code-arena-{version}-{rid}`, holding
/// only what the package holds, plain files and folders. Anything else refuses the whole archive.
pub fn unpack(archive: &Path, into: &Path, version: &str, rid: &str) -> Result<PathBuf, String> {
    let refused = |what: String| format!("The release's archive {what}: it was refused, and nothing changed.");
    if rid.starts_with("win-") {
        unzip(archive, into, version, rid).map_err(refused)?;
    } else {
        untar(archive, into, version, rid).map_err(refused)?;
    }
    // Whatever the unpacking did, only plain files and folders of the package's are taken.
    let mut seen = Vec::new();
    walk(into, into, &mut seen).map_err(|e| refused(format!("could not be read back ({e})")))?;
    for (rel, kind) in &seen {
        let ok = match kind {
            Kind::Folder => packs(&format!("{rel}/"), version, rid),
            Kind::File => packs(rel, version, rid),
            Kind::Other => false,
        };
        if !ok {
            return Err(refused(format!("holds {}, which is not a plain file of Code Arena's package", one_line(rel))));
        }
    }
    let folder = into.join(format!("code-arena-{version}-{rid}"));
    if !folder.join(program_name(rid)).is_file() {
        return Err(refused(format!("does not hold {}", program_name(rid))));
    }
    Ok(folder)
}

enum Kind {
    Folder,
    File,
    Other,
}

/// Every entry under `dir`, by its path from `root` (`/` between parts): a folder, a plain file with one name
/// (no hard link), or something else (a link, a device, a hard link).
fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Kind)>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        if meta.is_dir() {
            out.push((rel, Kind::Folder));
            walk(root, &path, out)?;
        } else if meta.is_file() && single(&meta) {
            out.push((rel, Kind::File));
        } else {
            out.push((rel, Kind::Other));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn single(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() == 1
}

#[cfg(not(unix))]
fn single(_meta: &std::fs::Metadata) -> bool {
    true
}

/// The system's own tar, from where the system keeps it: an update that nobody clicked for runs no program that
/// merely comes first on the search path. By name only where it is in neither place.
fn tar() -> PathBuf {
    let own = ["/usr/bin/tar", "/bin/tar"].into_iter().map(PathBuf::from).find(|p| p.is_file());
    own.unwrap_or_else(|| PathBuf::from("tar"))
}

/// A .tar.gz, with the system's tar: its names listed and checked first, then unpacked as this person.
fn untar(archive: &Path, into: &Path, version: &str, rid: &str) -> Result<(), String> {
    let listed = std::process::Command::new(tar())
        .arg("-tzf")
        .arg(archive)
        .output()
        .map_err(|e| format!("could not be read (tar: {e})"))?;
    if !listed.status.success() {
        return Err("could not be read".into());
    }
    let names = String::from_utf8(listed.stdout).map_err(|_| "holds a name that is not text".to_string())?;
    for name in names.lines() {
        if !packs(name, version, rid) {
            return Err(format!("holds {}, which is not a file of Code Arena's package", one_line(name)));
        }
    }
    let done = std::process::Command::new(tar())
        .args(["-x", "-z", "-o", "-f"])
        .arg(archive)
        .arg("-C")
        .arg(into)
        .output()
        .map_err(|e| format!("could not be unpacked (tar: {e})"))?;
    if !done.status.success() {
        return Err(format!("could not be unpacked ({})", one_line(String::from_utf8_lossy(&done.stderr).trim())));
    }
    Ok(())
}

/// A .zip, with the zip reader Code Arena has: each name checked, no link, each file capped.
fn unzip(archive: &Path, into: &Path, version: &str, rid: &str) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("could not be read ({e})"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("is not a zip file ({e})"))?;
    for i in 0..zip.len() {
        let f = zip.by_index_raw(i).map_err(|e| format!("could not be read ({e})"))?;
        let name = f.name().map_err(|_| "holds a name that cannot be read".to_string())?.into_owned();
        if !packs(&name, version, rid) {
            return Err(format!("holds {}, which is not a file of Code Arena's package", one_line(&name)));
        }
        if f.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            return Err(format!("holds a link ({})", one_line(&name)));
        }
    }
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("could not be read ({e})"))?;
        let name = f.name().map_err(|_| "holds a name that cannot be read".to_string())?.into_owned();
        let to = into.join(name.trim_end_matches('/'));
        let unpacked = |e: std::io::Error| format!("could not be unpacked ({e})");
        if name.ends_with('/') {
            std::fs::create_dir_all(&to).map_err(unpacked)?;
            continue;
        }
        if f.size() > MOST_FILE {
            return Err(format!("holds {}, larger than a Code Arena build is", one_line(&name)));
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(unpacked)?;
        }
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&to).map_err(unpacked)?;
        let copied = std::io::copy(&mut (&mut f).take(MOST_FILE + 1), &mut out).map_err(unpacked)?;
        if copied > MOST_FILE {
            return Err(format!("holds {}, larger than a Code Arena build is", one_line(&name)));
        }
    }
    Ok(())
}

fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect()
}

/// The program's name in a system's package.
fn program_name(rid: &str) -> &'static str {
    if rid.starts_with("win-") { "code-arena.exe" } else { "code-arena" }
}

/// The IDE's launcher's name in a system's package.
fn ide_name(rid: &str) -> &'static str {
    if rid.starts_with("win-") { "code-arena-ide.exe" } else { "code-arena-ide" }
}

/// The programs put in place, each with where the one before is kept (none: there was none).
pub type Placed = Vec<(PathBuf, Option<PathBuf>)>;

/// The unpacked package's programs (and, on macOS, its app) put in place of those in `dir`, together: the app, the
/// IDE's launcher and the program, as `install.sh` swaps them. Each one there is kept aside (`code-arena.old`) and
/// the new one moved in, the program last ([`swap_one`]); when any step fails, every one already moved is put back
/// as it was. The ones kept aside stay until the next update.
pub fn replace(from: &Path, dir: &Path, rid: &str) -> Result<Placed, String> {
    let mut names: Vec<&str> = Vec::new();
    if rid.starts_with("osx-") && from.join(APP).is_dir() {
        names.push(APP);
    }
    if from.join(ide_name(rid)).is_file() {
        names.push(ide_name(rid));
    }
    names.push(program_name(rid));
    runnable(from, rid)?;
    // On the disk before they take the programs' names: a computer that goes off just after is not left with a
    // program that is there by name and empty.
    for name in &names {
        written_through(&from.join(name));
    }
    let mut done = Placed::new();
    for name in names {
        let target = dir.join(name);
        let aside = aside_of(&target);
        let had = std::fs::symlink_metadata(&target).is_ok();
        if let Err((e, this_one)) = swap_one(&from.join(name), &target, &aside, had) {
            let back = match (this_one, put_back(&done)) {
                (Ok(()), others) => others,
                (Err(a), Ok(())) => Err(a),
                (Err(a), Err(b)) => Err(format!("{a}; {b}")),
            };
            return Err(failed_said(&target, &e, back));
        }
        done.push((target, had.then_some(aside)));
    }
    Ok(done)
}

/// The file at `path`, or every file under that folder, written through to the disk. A file system that cannot do
/// that is no reason not to update.
fn written_through(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            for e in std::fs::read_dir(path).into_iter().flatten().flatten() {
                written_through(&e.path());
            }
        }
        Ok(m) if m.is_file() => {
            let _ = std::fs::File::open(path).and_then(|f| f.sync_all());
        }
        _ => {}
    }
}

/// The package's programs made runnable (on Unix).
fn runnable(from: &Path, rid: &str) -> Result<(), String> {
    for name in [program_name(rid), ide_name(rid), "Code Arena.app/Contents/MacOS/code-arena-launcher"] {
        let p = from.join(name);
        if p.is_file() {
            super::runnable(&p).map_err(|e| format!("{name} could not be made runnable ({e}): nothing changed."))?;
        }
    }
    Ok(())
}

/// Where the one at `target` is kept: `code-arena.old`. On Windows a program that still runs from there cannot be
/// taken away, and the next free name is used.
fn aside_of(target: &Path) -> PathBuf {
    let of = |n: u8| super::with_suffix(target, &if n == 1 { ".old".into() } else { format!(".old-{n}") });
    if !cfg!(windows) {
        return of(1);
    }
    let busy = |p: &PathBuf| {
        clear(p, target);
        std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
    };
    let free = (1..=9).map(of).filter(|p| !busy(p)).collect::<Vec<_>>();
    free.into_iter().next().unwrap_or_else(|| of(1))
}

/// What is said when a new program that ran before it was put in place does not run there; `back` as [`put_back`] says.
pub fn did_not_start(version: &str, why: &str, back: Result<(), String>) -> String {
    match back {
        Ok(()) => format!("Code Arena {version} did not start once in place ({why}): the one before is back."),
        Err(b) => format!("Code Arena {version} did not start once in place ({why}), and {b}."),
    }
}

/// `new` moved in at `target`, the one there (when it `had` one) kept as `aside`. On Unix a file is never missing
/// from its path: it is linked (or copied) aside, and the new one renamed over it in one step. A folder (the macOS
/// app), and any on Windows (where the running program cannot be renamed over), is moved aside first. Why not, with
/// whether the one there is as it was (Err: why it is not, and where the old one is).
pub fn swap_one(
    new: &Path,
    target: &Path,
    aside: &Path,
    had: bool,
) -> Result<(), (std::io::Error, Result<(), String>)> {
    let mut still_there = false;
    if had {
        clear(aside, target);
        still_there = set_aside(target, aside).map_err(|e| (e, Ok(())))?;
    }
    let Err(e) = std::fs::rename(new, target) else { return Ok(()) };
    if !had {
        return Err((e, Ok(())));
    }
    if still_there {
        let _ = std::fs::remove_file(aside);
        return Err((e, Ok(())));
    }
    Err((e, restore(aside, target).map_err(|b| not_back(target, aside, &b))))
}

/// The one at `target` kept as `aside`: whether it is still at its path too (a file on Unix, linked or copied), or
/// was moved.
fn set_aside(target: &Path, aside: &Path) -> std::io::Result<bool> {
    #[cfg(unix)]
    if std::fs::symlink_metadata(target).is_ok_and(|m| m.is_file()) {
        if std::fs::hard_link(target, aside).is_err() {
            copy_new(target, aside)?;
        }
        return Ok(true);
    }
    std::fs::rename(target, aside)?;
    Ok(false)
}

/// `from` copied to `to`, which must not be there: never through a link somebody left under that name, and never over
/// another file.
#[cfg(unix)]
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let mut copy = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let copied = std::io::copy(&mut source, &mut copy).and_then(|_| copy.sync_all());
    let copied = copied.and_then(|()| std::fs::set_permissions(to, source.metadata()?.permissions()));
    if copied.is_err() {
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// The one kept `aside` put back at `target`: a file renamed over what is there in one step, a folder once what
/// is there is taken away.
fn restore(aside: &Path, target: &Path) -> std::io::Result<()> {
    let kept = std::fs::symlink_metadata(aside)?;
    let there = std::fs::symlink_metadata(target);
    if kept.is_dir() || there.as_ref().is_ok_and(|m| m.is_dir()) {
        remove(target);
    }
    std::fs::rename(aside, target)
}

fn not_back(target: &Path, aside: &Path, e: &std::io::Error) -> String {
    format!("{} could not be put back ({e}): the old one is {}", target.display(), aside.display())
}

/// What an earlier update left aside, taken away when it is of the same kind as `target` (a file for a file, a
/// folder for a folder); anything else there is left, and the move aside then fails.
fn clear(aside: &Path, target: &Path) {
    let (Ok(a), Ok(t)) = (std::fs::symlink_metadata(aside), std::fs::symlink_metadata(target)) else { return };
    if a.is_dir() == t.is_dir() {
        remove(aside);
    }
}

fn remove(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// What is said when `target` could not be replaced (`e`): "nothing changed" only when every one is back as it was.
pub fn failed_said(target: &Path, e: &std::io::Error, back: Result<(), String>) -> String {
    match back {
        Ok(()) => format!("{} could not be replaced ({e}): nothing changed.", target.display()),
        Err(b) => format!("{} could not be replaced ({e}), and {b}.", target.display()),
    }
}

/// The ones already replaced, put back as they were (in the reverse order): those that could not be, and where
/// their old ones are.
pub fn put_back(done: &[(PathBuf, Option<PathBuf>)]) -> Result<(), String> {
    let mut failed = Vec::new();
    for (target, aside) in done.iter().rev() {
        match aside {
            Some(a) => {
                if let Err(e) = restore(a, target) {
                    failed.push(not_back(target, a, &e));
                }
            }
            // There was none before.
            None => remove(target),
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
}

/// A folder beside the program for one update, taken away with all in it when it ends.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The release `version` (as [`Releases::latest`] or [`Releases::listed_version`] found it) put in place of `exe`
/// and of the IDE's launcher and app beside it: downloaded beside it, checked against the release's `SHA256SUMS`
/// (itself checked against its signature first, when there is a release key), unpacked and swapped in together.
/// What it did, or why it did not (nothing is changed then).
#[cfg(test)]
pub async fn install(
    releases: &Releases,
    version: &str,
    exe: &Path,
    current: &str,
    rid: &str,
    progress: impl FnMut(&str, u8),
) -> Result<super::Installed, String> {
    let how = super::How { untried: true, ..Default::default() };
    let to = super::Target { exe, ca: None, current, rid, how };
    install_or_say(releases, version, &to, progress).await.map_err(|f| f.said)
}

/// Release `version`'s archive for `rid` fetched into `into` and checked as an update checks it, to be put in place by a
/// click: nothing in it is unpacked or run. One already there that matches is left; any other there is taken away.
pub async fn fetch_ahead(releases: &Releases, version: &str, rid: &str, into: &Path) -> Result<(), String> {
    fetch_saying(releases, version, rid, into, |_| {}).await
}

/// The same; `progress` is given the percent, when the answer says its length.
pub async fn fetch_saying(
    releases: &Releases,
    version: &str,
    rid: &str,
    into: &Path,
    progress: impl FnMut(u8),
) -> Result<(), String> {
    let name = asset(version, rid);
    let (sums, _) = releases.sums(version).await?;
    let want = listed(&sums, &name)?;
    let there = into.join(&name);
    if sum_of(&there).is_some_and(|s| s == want) {
        return Ok(());
    }
    let unwritten = |e: std::io::Error| format!("{} could not be written ({e}).", into.display());
    let _ = std::fs::remove_dir_all(into);
    std::fs::create_dir_all(into).map_err(unwritten)?;
    let part = into.join("part");
    let (_, sum) = releases.download(version, &name, &part, progress).await?;
    if sum != want {
        let _ = std::fs::remove_file(&part);
        return Err(unlike(&name, &sum, &want));
    }
    std::fs::rename(&part, &there).map_err(unwritten)
}

/// A file's SHA-256; none when it cannot be read.
fn sum_of(file: &Path) -> Option<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(file).ok()?, &mut hash).ok()?;
    Some(hex(&hash.finalize()))
}

fn unlike(name: &str, sum: &str, want: &str) -> String {
    format!(
        "{name} does not match the release's SHA256SUMS (its SHA-256 is {}…, the list's {}…): nothing changed.",
        &sum[..12],
        &want[..12]
    )
}

/// As [`install`], saying whether the other place may still serve the release.
pub async fn install_or_say(
    releases: &Releases,
    version: &str,
    to: &super::Target<'_>,
    mut progress: impl FnMut(&str, u8),
) -> Result<super::Installed, Failure> {
    let super::Target { exe, current, rid, how, .. } = *to;
    super::replaceable(exe).map_err(Failure::here)?;
    let version = version.to_string();
    if !super::version_ok(&version) || !super::newer(&version, current) {
        return Err(Failure::here(format!("Code Arena {current} is the newest on {}.", releases.who())));
    }
    let name = asset(&version, rid);
    let (sums, signed) = releases.sums(&version).await.map_err(Failure::fetch)?;
    let want = listed(&sums, &name).map_err(Failure::fetch)?;
    if how.alone && !signed {
        return Err(Failure::here(format!(
            "Code Arena {version} is not signed with a release key this program has: it is not put in place without a \
             click, and nothing changed."
        )));
    }
    let dir = exe.parent().ok_or(Failure::here("This program's folder is not known: nothing changed."))?;
    let staging = Staging(dir.join(format!(".code-arena-update-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&staging.0);
    let unwritten =
        |e: std::io::Error| Failure::here(format!("{} could not be written ({e}): nothing changed.", dir.display()));
    std::fs::create_dir(&staging.0).map_err(unwritten)?;
    let archive = staging.0.join(&name);
    let ready = how.ready.map(|d| d.join(&name)).filter(|f| sum_of(f).is_some_and(|s| s == want));
    let sum = match ready.is_some_and(|f| std::fs::copy(f, &archive).is_ok()) {
        // Read again where it is unpacked from.
        true => sum_of(&archive).unwrap_or_else(|| "0".repeat(64)),
        false => {
            let got = releases.download(&version, &name, &archive, |pct| progress(&version, pct)).await;
            got.map_err(Failure::fetch)?.1
        }
    };
    if sum != want {
        return Err(Failure::fetch(unlike(&name, &sum, &want)));
    }
    let into = staging.0.join("unpacked");
    std::fs::create_dir(&into).map_err(unwritten)?;
    let folder = unpack(&archive, &into, &version, rid).map_err(Failure::fetch)?;
    runnable(&folder, rid).map_err(Failure::here)?;
    if let Err(e) = how.starts(&folder.join(program_name(rid)), &version) {
        return Err(Failure::unfit(format!(
            "Code Arena {version} does not run on this computer ({e}): nothing changed."
        )));
    }
    let placed = replace(&folder, dir, rid).map_err(Failure::here)?;
    if let Err(e) = how.starts(exe, &version) {
        return Err(Failure::unfit(did_not_start(&version, &e, put_back(&placed))));
    }
    let said = match (releases.origin, signed) {
        (Origin::GitHub, false) => format!(
            "Code Arena {current} → {version}, from GitHub, checked against the release's SHA256SUMS (it is not \
             signed): restart to run it."
        ),
        (origin, _) => format!(
            "Code Arena {current} → {version}, from {}, signed with Code Arena's release key: restart to run it.",
            if origin == Origin::GitHub { "GitHub" } else { "your Arena's mirror of the releases" }
        ),
    };
    Ok(super::Installed { said, version })
}

#[cfg(test)]
#[path = "github_tests.rs"]
mod tests;
