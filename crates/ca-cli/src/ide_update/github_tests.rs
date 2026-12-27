//! GitHub's releases asked from a server on this computer: the version, the list, the archive, and what is refused.

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::ide_update::signed::Throwaway;

const V: &str = "99.0.0";
const RID: &str = "linux-x64";

fn sum_of(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// A package folder as `scripts/package.sh` makes it, under `root`: its programs say `what`.
fn package(root: &Path, rid: &str, what: &str) -> PathBuf {
    let folder = root.join(format!("code-arena-{V}-{rid}"));
    std::fs::create_dir_all(&folder).expect("folder");
    for f in [program_name(rid), ide_name(rid)] {
        std::fs::write(folder.join(f), format!("{what} {f}")).expect("write");
    }
    std::fs::write(folder.join("LICENSE"), "MIT").expect("write");
    std::fs::write(folder.join("README.txt"), "read me").expect("write");
    folder
}

/// The system's tar: `-czf out -C dir names…`, with `-P` (names kept as they are) when `as_is`.
fn tar(out: &Path, dir: &Path, names: &[&str], as_is: bool) -> Vec<u8> {
    let mut c = Command::new("tar");
    c.arg(if as_is { "-czPf" } else { "-czf" }).arg(out).arg("-C").arg(dir).args(names);
    assert!(c.status().expect("tar").success(), "tar");
    std::fs::read(out).expect("archive")
}

/// The archive a release would hold for linux-x64.
fn good_archive(scratch: &Path) -> Vec<u8> {
    let src = scratch.join("src");
    package(&src, RID, "new");
    tar(&scratch.join("good.tar.gz"), &src, &[&format!("code-arena-{V}-{RID}")], false)
}

/// A fake GitHub: SHA256SUMS and the archive each sent on once (as github.com sends them to its asset host), and
/// `releases/latest` sending to the tag.
async fn github(archive: &[u8], sums: &str) -> MockServer {
    let server = MockServer::start().await;
    let name = asset(V, RID);
    Mock::given(method("HEAD"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", format!("/releases/tag/v{V}").as_str()))
        .mount(&server)
        .await;
    for (file, at, body) in [("SHA256SUMS", "/assets/1", sums.as_bytes()), (name.as_str(), "/assets/2", archive)] {
        Mock::given(method("GET"))
            .and(path(format!("/releases/download/v{V}/{file}")))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", at))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(&server)
            .await;
    }
    server
}

/// GitHub's releases at a test's server, checked with no release key (as a program built with none).
fn unsigned(uri: &str) -> Releases {
    Releases::local(uri).expect("local").with_signing(Signing::Absent)
}

/// A folder with the programs of the Code Arena in place: `old code-arena`, `old code-arena-ide`.
fn installed(root: &Path) -> PathBuf {
    let dir = root.join("bin");
    std::fs::create_dir_all(&dir).expect("bin");
    std::fs::write(dir.join("code-arena"), "old code-arena").expect("write");
    std::fs::write(dir.join("code-arena-ide"), "old code-arena-ide").expect("write");
    dir.join("code-arena")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| format!("({e})"))
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).expect("dir").map(|e| e.expect("e").file_name().to_string_lossy().into()).collect();
    names.sort();
    names
}

/// The folder holds nothing but what it held before the update (no staging, nothing aside).
fn only_programs(dir: &Path) {
    assert_eq!(names(dir), ["code-arena", "code-arena-ide"]);
}

/// The folder holds the programs and the ones before them, as `old` says.
fn programs_and_the_ones_before(dir: &Path, old: &str) {
    assert_eq!(names(dir), ["code-arena", "code-arena-ide", "code-arena-ide.old", "code-arena.old"]);
    assert_eq!(read(&dir.join("code-arena.old")), format!("{old} code-arena"));
    assert_eq!(read(&dir.join("code-arena-ide.old")), format!("{old} code-arena-ide"));
}

#[test]
fn the_archive_is_named_as_package_sh_names_it() {
    assert_eq!(asset("1.6.0", "linux-x64-static"), "code-arena-1.6.0-linux-x64-static.tar.gz");
    assert_eq!(asset("1.6.0", "osx-arm64"), "code-arena-1.6.0-osx-arm64.tar.gz");
    assert_eq!(asset("1.6.0", "win-x64"), "code-arena-1.6.0-win-x64.zip");
}

#[test]
fn only_the_exact_line_of_sha256sums_is_taken() {
    let sum = "a".repeat(64);
    let other = "b".repeat(64);
    let name = "code-arena-1.6.0-linux-x64.tar.gz";
    let list = format!(
        "{other}  code-arena-1.6.0-linux-x64-static.tar.gz\n{other}  x{name}\n{sum}  {name}\r\n{other}  {name}.sig\n"
    );
    assert_eq!(listed(&list, name), Ok(sum.clone()));
    assert_eq!(listed(&format!("{}  {name}\n", sum.to_uppercase()), name), Ok(sum.clone()));
    assert_eq!(listed(&format!("{sum} *{name}\n"), name), Ok(sum.clone()));
    let missing = listed(&format!("{other}  code-arena-1.6.0-linux-x64-static.tar.gz\n"), name).expect_err("none");
    assert!(missing.contains("has no line for"), "{missing}");
    assert!(listed(&format!("{sum}  {name}\n{other}  {name}\n"), name).is_err(), "two sums");
    assert!(listed(&format!("{}  {name}\n", "z".repeat(64)), name).is_err(), "not a sum");
    assert!(listed(&format!("{}  {name}\n", "a".repeat(63)), name).is_err(), "short");
    assert!(listed(&format!("{sum}   {name}\n"), name).is_err(), "a name that starts with a space is another");
}

#[test]
fn only_the_packages_own_names_are_taken() {
    let top = format!("code-arena-{V}-{RID}");
    for ok in [
        format!("{top}/"),
        top.clone(),
        format!("{top}/code-arena"),
        format!("{top}/code-arena-ide"),
        format!("{top}/README.txt"),
    ] {
        assert!(packs(&ok, V, RID), "{ok}");
    }
    for bad in [
        "/etc/passwd".to_string(),
        format!("/{top}/code-arena"),
        format!("{top}/../code-arena"),
        format!("../{top}/code-arena"),
        format!("./{top}/code-arena"),
        format!("{top}//code-arena"),
        format!("{top}\\code-arena"),
        format!("{top}/code-arena.exe"),
        format!("{top}/bin/code-arena"),
        format!("{top}/code-arena/"),
        format!("code-arena-{V}-linux-x64-static/code-arena"),
        format!("{top}/Code Arena.app/Contents/Info.plist"),
        "code-arena".to_string(),
    ] {
        assert!(!packs(&bad, V, RID), "{bad}");
    }
    let mac = format!("code-arena-{V}-osx-arm64");
    assert!(packs(&format!("{mac}/Code Arena.app/Contents/MacOS/code-arena-launcher"), V, "osx-arm64"));
    assert!(packs(&format!("{mac}/Code Arena.app/"), V, "osx-arm64"));
    assert!(!packs(&format!("{mac}/Code Arena.app/Contents/MacOS/other"), V, "osx-arm64"));
    assert!(packs(&format!("code-arena-{V}-win-x64/code-arena-ide.exe"), V, "win-x64"));
}

#[test]
fn only_github_or_a_server_on_this_computer_is_asked() {
    let gh = Releases::github();
    for ok in [
        "https://github.com/Binchitects/code-arena/releases/download/v1/SHA256SUMS",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?x=y",
    ] {
        assert!(gh.allowed(&Url::parse(ok).expect("url")), "{ok}");
    }
    for bad in [
        "http://github.com/Binchitects/code-arena",
        "https://github.com:8443/x",
        "https://evil.example/x",
        "https://github.com.evil.example/x",
        "https://user:pw@github.com/x",
        "https://127.0.0.1/x",
        "https://objects.githubusercontent.com/x",
    ] {
        assert!(!gh.allowed(&Url::parse(bad).expect("url")), "{bad}");
    }
    assert!(Releases::local("https://evil.example").is_none());
    assert!(Releases::local("http://10.0.0.1:8080").is_none());
    assert!(Releases::local("file:///tmp/x").is_none());
    let local = Releases::local("http://127.0.0.1:4000/").expect("loopback");
    assert!(local.allowed(&Url::parse("http://127.0.0.1:4000/assets/1").expect("url")));
    assert!(!local.allowed(&Url::parse("http://127.0.0.1:4001/assets/1").expect("url")), "another port");
    assert!(!local.allowed(&Url::parse("https://github.com/x").expect("url")), "nor GitHub");
    let env = |v: &str| ca_settings::Env::from_pairs([(ca_settings::env::UPDATE_RELEASES, v)]);
    assert!(Releases::from_env(&env("http://localhost:4000")).local);
    let not_taken = Releases::from_env(&env("https://mirror.example/code-arena"));
    assert!(!not_taken.local && not_taken.base.as_str().starts_with(GITHUB), "{:?}", not_taken.base);
    assert!(!Releases::from_env(&ca_settings::Env::from_pairs([])).local);
}

#[tokio::test]
async fn the_latest_version_is_read_from_where_releases_latest_sends() {
    let server = github(b"", "").await;
    let r = Releases::local(&server.uri()).expect("local");
    assert_eq!(r.latest().await, Ok(V.to_string()));
    let requests = server.received_requests().await.expect("kept");
    assert_eq!(requests.len(), 1);
    let h = &requests[0].headers;
    assert!(h.get("authorization").is_none() && h.get("cookie").is_none() && h.get("x-requested-with").is_none());
    assert_eq!(h.get("user-agent").and_then(|v| v.to_str().ok()), Some(AGENT));

    for (to, why) in [
        ("https://github.com/Binchitects/code-arena/releases/tag/v99.0.0", "another host"),
        ("/releases", "no release"),
        ("/releases/tag/v99.0.0%3Brm", "not a version"),
        ("/releases/tag/vnext", "not a version"),
        ("/other/releases/tag/v99.0.0", "another repository"),
    ] {
        let s = MockServer::start().await;
        Mock::given(method("HEAD"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", to))
            .mount(&s)
            .await;
        let r = Releases::local(&s.uri()).expect("local");
        assert!(r.latest().await.is_err(), "{why}: {to}");
    }
    let s = MockServer::start().await;
    Mock::given(method("HEAD")).respond_with(ResponseTemplate::new(200)).mount(&s).await;
    assert!(Releases::local(&s.uri()).expect("local").latest().await.is_err(), "no redirect");
}

#[tokio::test]
async fn a_file_s_size_is_known_without_fetching_it() {
    let server = github(b"an archive", "").await;
    let of = unsigned(&server.uri());
    assert_eq!(of.size(V, &asset(V, RID)).await, Ok(Some(10)));
    // An answer that says none.
    assert_eq!(of.size(V, "SHA256SUMS").await, Ok(None));
    assert_eq!(of.size(V, "another").await, Err("GitHub has no another.".into()));
    let gone = unsigned("http://127.0.0.1:1");
    assert!(gone.size(V, "another").await.is_err());
}

#[tokio::test]
async fn the_latest_release_replaces_the_program_and_the_ide_together() {
    let scratch = tempfile::tempdir().expect("scratch");
    let archive = good_archive(scratch.path());
    let server = github(&archive, &format!("{}  {}\n", sum_of(&archive), asset(V, RID))).await;
    let releases = unsigned(&server.uri());
    let exe = installed(scratch.path());
    let mut seen = Vec::new();
    let done = install(&releases, V, &exe, "1.5.0", RID, |_, p| seen.push(p)).await.expect("installed");
    assert_eq!(done.version, V);
    assert!(done.said.contains("from GitHub") && done.said.contains("not signed"), "{}", done.said);
    let dir = exe.parent().expect("dir");
    assert_eq!(read(&dir.join("code-arena")), "new code-arena");
    assert_eq!(read(&dir.join("code-arena-ide")), "new code-arena-ide");
    programs_and_the_ones_before(dir, "old");
    assert_eq!((seen.first(), seen.last()), (Some(&0), Some(&100)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for f in ["code-arena", "code-arena-ide"] {
            assert_eq!(std::fs::metadata(dir.join(f)).expect("meta").permissions().mode() & 0o777, 0o755, "{f}");
        }
    }
    for r in server.received_requests().await.expect("kept") {
        let h = &r.headers;
        assert!(h.get("authorization").is_none() && h.get("cookie").is_none(), "{}", r.url);
        assert_eq!(h.get("user-agent").and_then(|v| v.to_str().ok()), Some(AGENT));
    }
    // Not newer: nothing is asked.
    let e = install(&releases, "1.5.0", &exe, "1.5.0", RID, |_, _| {}).await.expect_err("not newer");
    assert_eq!(e, "Code Arena 1.5.0 is the newest on GitHub.");
}

#[tokio::test]
async fn a_bad_sum_or_a_missing_line_changes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch");
    let archive = good_archive(scratch.path());
    let exe = installed(scratch.path());
    let dir = exe.parent().expect("dir").to_path_buf();

    let bad = github(&archive, &format!("{}  {}\n", sum_of(b"other"), asset(V, RID))).await;
    let e = install(&unsigned(&bad.uri()), V, &exe, "1.5.0", RID, |_, _| {}).await.expect_err("bad sum");
    assert!(e.contains("does not match the release's SHA256SUMS"), "{e}");
    assert_eq!(read(&exe), "old code-arena");
    only_programs(&dir);

    let missing = github(&archive, &format!("{}  {}-static.tar.gz\n", sum_of(&archive), asset(V, RID))).await;
    let e = install(&unsigned(&missing.uri()), V, &exe, "1.5.0", RID, |_, _| {}).await.expect_err("no line");
    assert!(e.contains("has no line for"), "{e}");
    let asked: Vec<String> =
        missing.received_requests().await.expect("kept").iter().map(|r| r.url.path().to_string()).collect();
    assert!(!asked.iter().any(|p| p.ends_with(".tar.gz") || p == "/assets/2"), "the archive is not fetched: {asked:?}");
    assert_eq!(read(&exe), "old code-arena");
    only_programs(&dir);
}

#[tokio::test]
async fn a_redirect_to_a_host_not_githubs_is_not_followed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let foreign = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string("x")).mount(&foreign).await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/releases/download/v{V}/SHA256SUMS")))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", format!("{}/sums", foreign.uri()).as_str()))
        .mount(&server)
        .await;
    let exe = installed(scratch.path());
    let e = install(&unsigned(&server.uri()), V, &exe, "1.5.0", RID, |_, _| {}).await.expect_err("foreign");
    assert!(e.contains("not one of its own hosts"), "{e}");
    assert!(foreign.received_requests().await.expect("kept").is_empty(), "the foreign host is never asked");
    assert_eq!(read(&exe), "old code-arena");
    only_programs(exe.parent().expect("dir"));
}

/// Unpacks `archive` into a new folder, and says whether anything came out of the folder or the archive was taken.
fn unpacked(scratch: &Path, archive: &Path, rid: &str) -> Result<PathBuf, String> {
    let into = scratch.join(format!("into-{}", archive.file_name().expect("name").to_string_lossy()));
    std::fs::create_dir(&into).expect("into");
    unpack(archive, &into, V, rid)
}

#[cfg(unix)]
#[test]
fn a_hostile_tar_is_refused_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let top = format!("code-arena-{V}-{RID}");
    // The good one is taken.
    let src = s.join("good");
    package(&src, RID, "new");
    tar(&s.join("good.tar.gz"), &src, &[&top], false);
    let folder = unpacked(s, &s.join("good.tar.gz"), RID).expect("good");
    assert_eq!(read(&folder.join("code-arena")), "new code-arena");

    // A link where a program goes.
    let linked = s.join("linked");
    let f = package(&linked, RID, "new");
    std::fs::remove_file(f.join("code-arena-ide")).expect("rm");
    std::os::unix::fs::symlink("/etc/passwd", f.join("code-arena-ide")).expect("link");
    tar(&s.join("link.tar.gz"), &linked, &[&top], false);
    assert!(unpacked(s, &s.join("link.tar.gz"), RID).expect_err("link").contains("refused"));

    // A hard link: the IDE is the program by another name.
    let hard = s.join("hard");
    let f = package(&hard, RID, "new");
    std::fs::remove_file(f.join("code-arena-ide")).expect("rm");
    std::fs::hard_link(f.join("code-arena"), f.join("code-arena-ide")).expect("hard link");
    tar(&s.join("hard.tar.gz"), &hard, &[&top], false);
    assert!(unpacked(s, &s.join("hard.tar.gz"), RID).expect_err("hard link").contains("refused"));

    // A file the package does not hold.
    let extra = s.join("extra");
    let f = package(&extra, RID, "new");
    std::fs::write(f.join("postinstall.sh"), "echo").expect("write");
    tar(&s.join("extra.tar.gz"), &extra, &[&top], false);
    assert!(unpacked(s, &s.join("extra.tar.gz"), RID).expect_err("extra").contains("postinstall.sh"));

    // An absolute path, and a name that climbs out (kept as they are with -P).
    let outside = s.join("outside.txt");
    std::fs::write(&outside, "outside").expect("write");
    let abs = s.join("abs.tar.gz");
    let mut c = Command::new("tar");
    c.arg("-czPf").arg(&abs).arg(&outside);
    assert!(c.status().expect("tar").success());
    assert!(unpacked(s, &abs, RID).is_err(), "absolute");
    let climb_from = s.join("climb").join("in");
    std::fs::create_dir_all(&climb_from).expect("dir");
    std::fs::write(s.join("climb").join("escape.txt"), "x").expect("write");
    tar(&s.join("climb.tar.gz"), &climb_from, &["../escape.txt"], true);
    assert!(unpacked(s, &s.join("climb.tar.gz"), RID).is_err(), "..");
    assert!(!s.join("escape.txt").exists());

    // Not an archive at all.
    std::fs::write(s.join("junk.tar.gz"), "not gzip").expect("write");
    assert!(unpacked(s, &s.join("junk.tar.gz"), RID).is_err());
}

#[test]
fn a_hostile_zip_is_refused_whole() {
    use zip::write::SimpleFileOptions;
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let top = format!("code-arena-{V}-win-x64");
    let make = |name: &str, entries: &[(&str, Option<&str>)]| -> PathBuf {
        let p = s.join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).expect("zip"));
        let o = SimpleFileOptions::default();
        for (entry, link) in entries {
            match link {
                Some(target) => z.add_symlink(*entry, *target, o).expect("link"),
                None if entry.ends_with('/') => z.add_directory(*entry, o).expect("dir"),
                None => {
                    z.start_file(*entry, o).expect("file");
                    std::io::Write::write_all(&mut z, format!("new {entry}").as_bytes()).expect("write");
                }
            }
        }
        z.finish().expect("finish");
        p
    };
    let exe = format!("{top}/code-arena.exe");
    let ide = format!("{top}/code-arena-ide.exe");
    let dir = format!("{top}/");
    let good = make("good.zip", &[(&dir, None), (&exe, None), (&ide, None)]);
    let folder = unpacked(s, &good, "win-x64").expect("good");
    assert_eq!(read(&folder.join("code-arena.exe")), format!("new {exe}"));

    let climb = make("climb.zip", &[(&exe, None), ("../evil.txt", None)]);
    assert!(unpacked(s, &climb, "win-x64").is_err());
    assert!(!s.join("evil.txt").exists());
    let abs = make("abs.zip", &[(&exe, None), ("/evil.txt", None)]);
    assert!(unpacked(s, &abs, "win-x64").is_err());
    let link = make("link.zip", &[(&exe, None), (&ide, Some("C:/Windows/System32/cmd.exe"))]);
    assert!(unpacked(s, &link, "win-x64").expect_err("link").contains("link"));
    let backslash = make("back.zip", &[(&exe, None), (&format!("{top}\\..\\evil.txt"), None)]);
    assert!(unpacked(s, &backslash, "win-x64").is_err());
    let none = make("none.zip", &[(&ide, None)]);
    assert!(unpacked(s, &none, "win-x64").expect_err("no program").contains("code-arena.exe"));
}

#[test]
fn a_failed_replace_puts_every_one_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let exe = installed(s);
    let dir = exe.parent().expect("dir");
    let new = package(&s.join("new"), RID, "new");
    // Something left beside the program that is not a program: moving the program aside fails, after the IDE was
    // already replaced.
    std::fs::create_dir_all(dir.join("code-arena.old").join("kept")).expect("dir");
    let e = replace(&new, dir, RID).expect_err("fails");
    assert!(e.contains("could not be replaced") && e.contains("nothing changed"), "{e}");
    assert_eq!(read(&dir.join("code-arena")), "old code-arena");
    assert_eq!(read(&dir.join("code-arena-ide")), "old code-arena-ide", "the IDE is put back");
    assert!(!dir.join("code-arena-ide.old").exists());
    assert!(dir.join("code-arena.old").join("kept").is_dir(), "what was there is left");
    // Once it is gone, the same replace goes through, and the ones before are kept.
    std::fs::remove_dir_all(dir.join("code-arena.old")).expect("rm");
    let new = package(&s.join("again"), RID, "new");
    replace(&new, dir, RID).expect("replaced");
    assert_eq!(read(&dir.join("code-arena")), "new code-arena");
    assert_eq!(read(&dir.join("code-arena-ide")), "new code-arena-ide");
    programs_and_the_ones_before(dir, "old");
}

#[cfg(unix)]
#[test]
fn the_programs_are_at_their_paths_throughout_a_replace() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let exe = installed(s);
    let dir = exe.parent().expect("dir").to_path_buf();
    let (stop, missing) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let watcher = {
        let (dir, stop, missing) = (dir.clone(), stop.clone(), missing.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                for name in ["code-arena", "code-arena-ide"] {
                    if std::fs::symlink_metadata(dir.join(name)).is_err() {
                        missing.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        })
    };
    for i in 0..300 {
        let new = package(&s.join(format!("new{i}")), RID, "new");
        replace(&new, &dir, RID).expect("replaced");
    }
    stop.store(true, Ordering::Relaxed);
    watcher.join().expect("watcher");
    assert_eq!(missing.load(Ordering::Relaxed), 0, "a moment came with no program at its path");
    assert_eq!(read(&dir.join("code-arena")), "new code-arena");
    programs_and_the_ones_before(&dir, "new");
}

#[test]
fn what_could_not_be_put_back_is_said_and_nothing_changed_is_not() {
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let target = s.join("code-arena-ide");
    std::fs::write(&target, "new").expect("write");
    let aside = s.join("code-arena-ide.old");
    std::fs::write(&aside, "old").expect("write");
    // Put back over the new one, which is never removed first.
    assert_eq!(put_back(&[(target.clone(), Some(aside.clone()))]), Ok(()));
    assert_eq!(read(&target), "old");
    assert!(!aside.exists());
    // The one aside is gone: what could not be put back is named, with where the old one was.
    let e = put_back(&[(target.clone(), Some(aside.clone()))]).expect_err("not put back");
    assert!(e.contains("code-arena-ide.old"), "{e}");
    let target = s.join("code-arena");
    let said = failed_said(&target, &std::io::Error::other("busy"), Ok(()));
    assert!(said.contains("could not be replaced (busy)") && said.ends_with("nothing changed."), "{said}");
    let said = failed_said(&target, &std::io::Error::other("busy"), Err(e.clone()));
    assert!(!said.contains("nothing changed") && said.contains(&e), "{said}");
}

#[test]
fn on_macos_the_app_is_swapped_with_the_programs() {
    let scratch = tempfile::tempdir().expect("scratch");
    let s = scratch.path();
    let dir = s.join("bin");
    let old_app = dir.join("Code Arena.app/Contents/MacOS");
    std::fs::create_dir_all(&old_app).expect("app");
    std::fs::write(old_app.join("code-arena-launcher"), "old launcher").expect("write");
    std::fs::write(dir.join("code-arena"), "old code-arena").expect("write");
    let new = package(&s.join("new"), "osx-arm64", "new");
    let app = new.join("Code Arena.app/Contents/MacOS");
    std::fs::create_dir_all(&app).expect("app");
    std::fs::write(app.join("code-arena-launcher"), "new launcher").expect("write");
    replace(&new, &dir, "osx-arm64").expect("replaced");
    assert_eq!(read(&dir.join("Code Arena.app/Contents/MacOS/code-arena-launcher")), "new launcher");
    assert_eq!(read(&dir.join("code-arena")), "new code-arena");
    assert_eq!(read(&dir.join("code-arena-ide")), "new code-arena-ide");
    assert_eq!(read(&dir.join("Code Arena.app.old/Contents/MacOS/code-arena-launcher")), "old launcher");
}

/// A release's files for linux-x64, version `version`: its archive, and its SHA256SUMS listing it (and the installers).
fn release(scratch: &Path, version: &str) -> (Vec<u8>, String) {
    let src = scratch.join(format!("src-{version}"));
    let folder = src.join(format!("code-arena-{version}-{RID}"));
    std::fs::create_dir_all(&folder).expect("folder");
    for f in ["code-arena", "code-arena-ide"] {
        std::fs::write(folder.join(f), format!("new {f}")).expect("write");
    }
    let archive =
        tar(&scratch.join(format!("{version}.tar.gz")), &src, &[&format!("code-arena-{version}-{RID}")], false);
    let sums = format!(
        "{}  {}\n{}  install.sh\n{}  code-arena-{version}-win-x64.zip\n",
        sum_of(&archive),
        asset(version, RID),
        sum_of(b"sh"),
        sum_of(b"zip")
    );
    (archive, sums)
}

/// A fake GitHub serving release V's archive, SHA256SUMS and (when given) SHA256SUMS.sig, each sent on once.
async fn github_signed(archive: &[u8], sums: &str, sig: Option<&[u8]>) -> MockServer {
    let server = github(archive, sums).await;
    if let Some(sig) = sig {
        Mock::given(method("GET"))
            .and(path(format!("/releases/download/v{V}/SHA256SUMS.sig")))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/assets/3"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/assets/3"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(sig.to_vec()))
            .mount(&server)
            .await;
    }
    server
}

/// A fake Arena whose mirror of the releases holds `files` (name, body).
async fn mirror(files: &[(&str, &[u8])]) -> MockServer {
    let server = MockServer::start().await;
    for (name, body) in files {
        Mock::given(method("GET"))
            .and(path(format!("{MIRROR}/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(&server)
            .await;
    }
    server
}

fn mirror_of(server: &MockServer, signing: Signing) -> Releases {
    Releases::mirror(&server.uri(), None).expect("mirror").with_signing(signing)
}

async fn paths_asked(server: &MockServer) -> Vec<String> {
    server.received_requests().await.expect("kept").iter().map(|r| r.url.path().to_string()).collect()
}

#[tokio::test]
async fn with_a_release_key_githubs_release_must_be_signed_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (key, other) = (Throwaway::new(), Throwaway::new());
    let (archive, sums) = release(scratch.path(), V);

    let good = github_signed(&archive, &sums, Some(&key.sign(sums.as_bytes()))).await;
    let exe = installed(scratch.path());
    let releases = Releases::local(&good.uri()).expect("local").with_signing(key.signing());
    let done = install(&releases, V, &exe, "1.5.0", RID, |_, _| {}).await.expect("installed");
    assert!(done.said.contains("from GitHub, signed with Code Arena's release key"), "{}", done.said);
    assert_eq!(read(&exe), "new code-arena");

    for (sig, why, says) in [
        (None, "no signature", "has no signature"),
        (Some(other.sign(sums.as_bytes())), "another key's", "not signed with Code Arena's release key"),
        (Some(key.sign(format!("{sums}\n").as_bytes())), "another list's", "not signed with Code Arena's release key"),
    ] {
        let s = github_signed(&archive, &sums, sig.as_deref()).await;
        let exe = installed(&scratch.path().join(why.replace(' ', "-")));
        let releases = Releases::local(&s.uri()).expect("local").with_signing(key.signing());
        let how = super::super::How { untried: true, ..Default::default() };
        let to = super::super::Target { exe: &exe, ca: None, current: "1.5.0", rid: RID, how };
        let f = install_or_say(&releases, V, &to, |_, _| {}).await.expect_err(why);
        assert!(f.said.contains(says) && f.elsewhere, "{why}: {f:?}");
        assert_eq!(read(&exe), "old code-arena", "{why}");
        only_programs(exe.parent().expect("dir"));
        assert!(!paths_asked(&s).await.contains(&"/assets/2".to_string()), "{why}: the archive is not fetched");
    }
    // A key file that cannot be read refuses, whatever GitHub serves.
    let broken = Releases::local(&good.uri()).expect("local").with_signing(Signing::parse("junk"));
    let e =
        install(&broken, V, &installed(&scratch.path().join("b")), "1.5.0", RID, |_, _| {}).await.expect_err("broken");
    assert!(e.contains("release key cannot be used"), "{e}");
}

#[tokio::test]
async fn the_mirrors_version_comes_from_its_signed_list_and_it_installs_as_githubs_does() {
    let scratch = tempfile::tempdir().expect("scratch");
    let key = Throwaway::new();
    let (archive, sums) = release(scratch.path(), V);
    let sig = key.sign(sums.as_bytes());
    let name = asset(V, RID);
    let server = mirror(&[("SHA256SUMS", sums.as_bytes()), ("SHA256SUMS.sig", &sig), (name.as_str(), &archive)]).await;
    let m = mirror_of(&server, key.signing());
    assert_eq!(m.origin(), Origin::Mirror);
    assert_eq!(m.listed_version(RID).await, Ok(V.to_string()));
    let e = m.listed_version("osx-arm64").await.expect_err("no build for it");
    assert!(e.contains("no build of it for osx-arm64"), "{e}");
    let exe = installed(scratch.path());
    let mut seen = Vec::new();
    let done = install(&m, V, &exe, "1.5.0", RID, |_, p| seen.push(p)).await.expect("installed");
    assert!(done.said.contains("from your Arena's mirror of the releases, signed"), "{}", done.said);
    assert_eq!(read(&exe), "new code-arena");
    assert_eq!(read(&exe.with_file_name("code-arena-ide")), "new code-arena-ide");
    programs_and_the_ones_before(exe.parent().expect("dir"), "old");
    assert_eq!(seen.last(), Some(&100));
    // Nothing of the person's goes with any request: no key, no cookie, the plain agent.
    for r in server.received_requests().await.expect("kept") {
        let h = &r.headers;
        assert!(h.get("authorization").is_none() && h.get("cookie").is_none(), "{}", r.url);
        assert_eq!(h.get("user-agent").and_then(|v| v.to_str().ok()), Some(AGENT));
        assert!(r.url.path().starts_with(&format!("{MIRROR}/")), "{}", r.url);
    }
    // An older release, signed, is never put in place of a newer program.
    let e =
        install(&m, V, &installed(&scratch.path().join("newer")), "100.0.0", RID, |_, _| {}).await.expect_err("old");
    assert_eq!(e, "Code Arena 100.0.0 is the newest on your Arena's mirror of the releases.");
}

#[tokio::test]
async fn the_mirror_is_refused_unsigned_badly_signed_mixed_redirected_or_without_a_key() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (key, other) = (Throwaway::new(), Throwaway::new());
    let (archive, sums) = release(scratch.path(), V);
    let name = asset(V, RID);

    // No release key here: nothing is asked at all.
    let server = mirror(&[("SHA256SUMS", sums.as_bytes()), ("SHA256SUMS.sig", &key.sign(sums.as_bytes()))]).await;
    let e = mirror_of(&server, Signing::Absent).listed_version(RID).await.expect_err("no key");
    assert_eq!(e, no_key_said());
    assert!(paths_asked(&server).await.is_empty());

    for (files, why, says) in [
        (vec![("SHA256SUMS", sums.as_bytes().to_vec())], "no signature", "has no signature"),
        (
            vec![("SHA256SUMS", sums.as_bytes().to_vec()), ("SHA256SUMS.sig", other.sign(sums.as_bytes()))],
            "another key",
            "not signed with Code Arena's release key",
        ),
        (vec![], "no mirror", "keeps no mirror"),
    ] {
        let files: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        let server = mirror(&files).await;
        let e = mirror_of(&server, key.signing()).listed_version(RID).await.expect_err(why);
        assert!(e.contains(says), "{why}: {e}");
    }

    // Archives of two versions in one list: which is the release is not known.
    let mixed = format!("{sums}{}  code-arena-98.0.0-osx-arm64.tar.gz\n", sum_of(b"x"));
    let server = mirror(&[("SHA256SUMS", mixed.as_bytes()), ("SHA256SUMS.sig", &key.sign(mixed.as_bytes()))]).await;
    let e = mirror_of(&server, key.signing()).listed_version(RID).await.expect_err("mixed");
    assert!(e.contains("more than one version"), "{e}");

    // A redirect, even to the Arena's own address, is not followed.
    let foreign = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string(&sums)).mount(&foreign).await;
    for to in [format!("{}/SHA256SUMS", foreign.uri()), format!("{MIRROR}/elsewhere")] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("{MIRROR}/SHA256SUMS")))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", to.as_str()))
            .mount(&server)
            .await;
        let e = mirror_of(&server, key.signing()).listed_version(RID).await.expect_err("redirect");
        assert!(e.contains("not followed"), "{to}: {e}");
        assert_eq!(paths_asked(&server).await.len(), 1, "{to}");
    }
    assert!(foreign.received_requests().await.expect("kept").is_empty(), "the other host is never asked");

    // The archive the list names, holding another version's folder, is refused.
    let (other_archive, _) = release(scratch.path(), "98.0.0");
    let lying = format!("{}  {name}\n", sum_of(&other_archive));
    let server = mirror(&[
        ("SHA256SUMS", lying.as_bytes()),
        ("SHA256SUMS.sig", &key.sign(lying.as_bytes())),
        (name.as_str(), &other_archive),
    ])
    .await;
    let exe = installed(scratch.path());
    let e = install(&mirror_of(&server, key.signing()), V, &exe, "1.5.0", RID, |_, _| {}).await.expect_err("folder");
    assert!(e.contains("refused"), "{e}");
    assert_eq!(read(&exe), "old code-arena");
    only_programs(exe.parent().expect("dir"));
    let _ = archive;
}

#[test]
fn the_mirror_is_the_arenas_own_folder_over_https_or_on_this_computer() {
    assert!(Releases::mirror("http://arena.example", None).expect_err("http").contains("not https"));
    let m = Releases::mirror("https://arena.example/", None).expect("https");
    assert_eq!(m.base.as_str(), format!("https://arena.example{MIRROR}"));
    assert!(m.allowed(&Url::parse(&format!("https://arena.example{MIRROR}/SHA256SUMS")).expect("url")));
    for bad in [
        format!("https://arena.example:8443{MIRROR}/SHA256SUMS"),
        format!("http://arena.example{MIRROR}/SHA256SUMS"),
        "https://arena.example/api/downloads/code-arena/SHA256SUMS".to_string(),
        format!("https://other.example{MIRROR}/SHA256SUMS"),
        format!("https://u:p@arena.example{MIRROR}/SHA256SUMS"),
    ] {
        assert!(!m.allowed(&Url::parse(&bad).expect("url")), "{bad}");
    }
    assert!(Releases::mirror("http://127.0.0.1:4000", None).is_ok());
    let missing = Releases::mirror("https://arena.example", Some(Path::new("/no/such/ca.pem"))).expect_err("ca");
    assert!(missing.contains("could not be read"), "{missing}");
}

#[test]
fn the_release_is_the_one_version_its_archives_are_of() {
    let s = "a".repeat(64);
    let list = format!(
        "{s}  code-arena-1.8.0-rc.1-linux-x64-static.tar.gz\n{s}  code-arena-1.8.0-rc.1-win-arm64.zip\r\n{s}  install.sh\n\
         {s} *code-arena-1.8.0-rc.1-osx-x64.tar.gz\n{s}  code-arena-2.0.0-plan9-x64.tar.gz\n"
    );
    assert_eq!(one_version(&list), Ok("1.8.0-rc.1".into()), "a system it does not know is left out");
    assert!(one_version(&format!("{s}  install.sh\n")).expect_err("none").contains("no Code Arena archive"));
    let two = format!("{s}  code-arena-1.8.0-linux-x64.tar.gz\n{s}  code-arena-1.7.0-linux-arm64.tar.gz\n");
    assert!(one_version(&two).expect_err("two").contains("more than one version"));
    assert!(one_version(&format!("{s}  code-arena-next-linux-x64.tar.gz\n")).is_err());
}

/// Where the one before cannot be linked aside it is copied: to a new file, never through a link left under its name.
#[cfg(unix)]
#[test]
fn the_one_before_is_never_copied_through_a_link_or_over_a_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let (program, aside, theirs) =
        (dir.path().join("code-arena"), dir.path().join("code-arena.old"), dir.path().join("theirs"));
    std::fs::write(&program, "the program").expect("program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::write(&theirs, "kept").expect("theirs");
    std::os::unix::fs::symlink(&theirs, &aside).expect("link");
    let e = copy_new(&program, &aside).expect_err("a link is there");
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(read(&theirs), "kept");
    std::fs::remove_file(&aside).expect("link gone");
    copy_new(&program, &aside).expect("copied");
    assert_eq!(read(&aside), "the program");
    assert_eq!(std::fs::metadata(&aside).expect("meta").permissions().mode() & 0o777, 0o755);
    assert!(copy_new(&program, &aside).is_err(), "nor over a file");
}

/// A `tar` that comes first on the search path is not the one an update unpacks with.
#[cfg(unix)]
#[test]
fn the_archive_is_unpacked_by_the_systems_own_tar_not_by_one_on_the_search_path() {
    let own = super::tar();
    assert!(own.is_absolute() && own.is_file(), "{}", own.display());
    assert!(["/usr/bin", "/bin"].iter().any(|d| own.parent() == Some(Path::new(d))), "{}", own.display());
}
