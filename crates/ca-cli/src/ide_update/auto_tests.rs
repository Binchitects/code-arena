//! The daily run with stand-ins for GitHub, the managers and the programs: every way of installing, and what fails.
// The stand-ins for programs are shell scripts, which Windows does not run.
#![cfg_attr(windows, allow(dead_code, unused_imports))]

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::signed::{Signing, Throwaway};
use super::*;

const NEW: &str = "99.0.0";
const RID: &str = "linux-x64";
const NOW: i64 = 1_800_000_000;

fn facts(way: Way) -> Facts {
    Facts { way, container: false, shut: None, chosen: None, everyone: false, system: None }
}

fn on_disk() -> Policy {
    Policy { check: true, github: true, mirror: true, ..Policy::default() }
}

/// A program that says its version, as a shell script.
#[cfg(unix)]
fn program(at: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(at.parent().expect("dir")).expect("dir");
    // Written by another process: a file this one has open for writing cannot be run (another test's fork may hold it).
    let made = Command::new("/bin/sh")
        .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$1\" > \"$2\"", "sh", script])
        .arg(at)
        .status()
        .expect("sh");
    assert!(made.success());
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn says(version: &str) -> String {
    format!("echo 'code-arena {version}'")
}

/// This person's folders for a test: the data, and a program in place that says it is `2.0.0`.
#[cfg(unix)]
struct Here {
    dir: tempfile::TempDir,
    exe: PathBuf,
}

#[cfg(unix)]
impl Here {
    fn new() -> Here {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir_all(dir.path().join("data")).expect("data");
        let exe = dir.path().join("bin/code-arena");
        program(&exe, &says("2.0.0"));
        program(&exe.with_file_name("code-arena-ide"), "echo ide");
        Here { dir, exe }
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn one(&self) -> One {
        stands(&self.data(), &self.exe).expect("kept")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(log_file(&self.data())).unwrap_or_default()
    }

    /// A release whose program runs `script`: its archive and its list.
    fn release(&self, version: &str, script: &str) -> (Vec<u8>, String) {
        let src = tempfile::tempdir().expect("src");
        let top = format!("code-arena-{version}-{RID}");
        program(&src.path().join(&top).join("code-arena"), script);
        program(&src.path().join(&top).join("code-arena-ide"), "echo ide");
        let out = src.path().join("a.tar.gz");
        let done = Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(src.path()).arg(&top).status();
        assert!(done.expect("tar").success());
        let archive = std::fs::read(&out).expect("archive");
        use sha2::Digest;
        let sum: String = sha2::Sha256::digest(&archive).iter().map(|b| format!("{b:02x}")).collect();
        (archive, format!("{sum}  {top}.tar.gz\n"))
    }

    /// One daily run at `at`, as the running version `current`.
    async fn run(&self, facts: &Facts, releases: &Releases, current: &str, at: i64) {
        // The answer kept for the day is this computer's clock's, not `at`'s.
        let _ = std::fs::remove_file(self.data().join("update-check.json"));
        let sources = Sources { arena: None, github: releases, mirror: None, rid: RID };
        let how = How { alone: true, ..How::default() };
        let to = Target { exe: &self.exe, ca: None, current, rid: RID, how };
        work(&self.data(), facts, &sources, &on_disk(), &to, at).await;
    }

    /// What there is to tell, without the first words about updating itself.
    fn told(&self) -> Vec<News> {
        news(&self.data()).into_iter().filter(|n| !n.said.contains("once a day:")).collect()
    }
}

/// GitHub's stand-in: `version` is the latest, with its archive, its list and (when given) the list's signature.
async fn github(version: &str, archive: &[u8], sums: &str, sig: Option<Vec<u8>>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("HEAD"))
        .and(path("/releases/latest"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", format!("/releases/tag/v{version}").as_str()),
        )
        .mount(&server)
        .await;
    let files = [
        (format!("code-arena-{version}-{RID}.tar.gz"), Some(archive.to_vec())),
        ("SHA256SUMS".to_string(), Some(sums.as_bytes().to_vec())),
        ("SHA256SUMS.sig".to_string(), sig),
    ];
    for (name, body) in files {
        let Some(body) = body else { continue };
        Mock::given(method("GET"))
            .and(path(format!("/releases/download/v{version}/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
    }
    server
}

fn releases(server: &MockServer, signing: Signing) -> Releases {
    Releases::local(&server.uri()).expect("local").with_signing(signing)
}

async fn archives_fetched(server: &MockServer) -> usize {
    let all = server.received_requests().await.expect("kept");
    all.iter().filter(|r| r.url.path().ends_with(".tar.gz")).count()
}

#[cfg(unix)]
#[tokio::test]
async fn a_signed_release_is_put_in_place_with_nobody_clicking_and_the_one_before_is_kept() {
    let (h, key) = (Here::new(), Throwaway::new());
    let (archive, sums) = h.release(NEW, &says(NEW));
    let gh = github(NEW, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
    let r = releases(&gh, key.signing());
    // What an update that was cut off left.
    std::fs::create_dir(h.exe.with_file_name(".code-arena-update-12345")).expect("left");
    h.run(&facts(Way::Script), &r, "2.0.0", NOW).await;

    assert_eq!(super::super::said_version(&h.exe), Ok(NEW.to_string()));
    let old = h.exe.with_file_name("code-arena.old");
    assert_eq!(super::super::said_version(&old), Ok("2.0.0".to_string()), "the one before is kept, and runs");
    assert!(!h.exe.with_file_name(".code-arena-update-12345").exists());
    let first = news(&h.data());
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[0].said.contains("Settings, update.auto, turns this off"), "{first:?}");
    assert_eq!(first[1].installed.as_deref(), Some(NEW));
    assert!(first[1].said.starts_with("Code Arena 99.0.0 is installed: restart to use it."), "{first:?}");
    assert!(news(&h.data()).is_empty(), "told once");
    assert_eq!(installed(&h.data(), Some(&h.exe)).as_deref(), Some(NEW), "a window opened before says so too");
    assert!(h.log().contains("99.0.0 is installed"), "{}", h.log());

    // Within the day the older one that goes on running starts nothing more, and the newer one settles it.
    h.run(&facts(Way::Script), &r, "2.0.0", NOW + 60).await;
    assert_eq!(archives_fetched(&gh).await, 1);
    h.run(&facts(Way::Script), &r, NEW, NOW + 120).await;
    assert!(h.log().contains("Code Arena is 99.0.0 now (it was 2.0.0)."), "{}", h.log());
    assert_eq!((h.one().installed, h.one().stands), (None, Stands::Nothing));
    assert!(h.told().is_empty(), "the person restarted into it: no news");
}

#[cfg(unix)]
#[tokio::test]
async fn without_a_release_key_it_is_fetched_and_checked_and_waits_for_the_click() {
    let h = Here::new();
    // Were it run before the click, it would leave a mark.
    let mark = h.dir.path().join("ran");
    let (archive, sums) = h.release(NEW, &format!("echo x >> '{}'; {}", mark.display(), says(NEW)));
    let gh = github(NEW, &archive, &sums, None).await;
    let r = releases(&gh, Signing::Absent);
    h.run(&facts(Way::Archive), &r, "2.0.0", NOW).await;
    assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()), "nothing changed");
    assert!(!mark.exists(), "nothing of it was run");
    assert_eq!(h.one().stands, Stands::Ready);
    let told = h.told();
    assert!(told[0].offer && told[0].said.contains("not signed") && told[0].said.contains("one click"), "{told:?}");
    // The next day: neither fetched nor told again.
    h.run(&facts(Way::Archive), &r, "2.0.0", NOW + DAY).await;
    assert_eq!(archives_fetched(&gh).await, 1);
    assert!(h.told().is_empty());

    // The click takes the one fetched, once the release's list as it is now still names it.
    let sources = Sources { arena: None, github: &r, mirror: None, rid: RID };
    let policy = Policy { asked: true, ..on_disk() };
    let ready = ready(&h.data());
    let how = How { ready: Some(&ready), ..How::default() };
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how };
    let shown = (NEW.to_string(), Source::GitHub);
    let click = || {
        let found = Look::GitHub(Ok(NEW.into()));
        by_a_click(ready.parent().expect("data"), &sources, &policy, found, Some(&shown), &to, |_, _| {})
    };
    // While another Code Arena is at it, nothing is begun.
    let held = lock(&h.data()).expect("free");
    let o = click().await;
    assert!(matches!(o, Outcome::Failed(ref e) if e.contains("Another Code Arena")), "{o:?}");
    drop(held);
    let o = click().await;
    assert!(matches!(o, Outcome::Done(ref d) if d.version == NEW), "{o:?}");
    assert_eq!(archives_fetched(&gh).await, 1, "not fetched twice");
    assert_eq!(super::super::said_version(&h.exe), Ok(NEW.to_string()));
    assert!(!ready.exists() && mark.exists());
    // A second window's click: it is there already, and is not replaced again.
    let o = click().await;
    assert!(matches!(o, Outcome::Done(ref d) if d.said.contains("in place already")), "{o:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn an_archive_kept_for_the_click_that_was_changed_is_fetched_anew() {
    let h = Here::new();
    let (archive, sums) = h.release(NEW, &says(NEW));
    let gh = github(NEW, &archive, &sums, None).await;
    let r = releases(&gh, Signing::Absent);
    h.run(&facts(Way::Script), &r, "2.0.0", NOW).await;
    let ready = ready(&h.data());
    let kept = ready.join(format!("code-arena-{NEW}-{RID}.tar.gz"));
    std::fs::write(&kept, "another").expect("changed");
    let how = How { ready: Some(&ready), ..How::default() };
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how };
    super::super::github::install_or_say(&r, NEW, &to, |_, _| {}).await.expect("installed");
    assert_eq!(archives_fetched(&gh).await, 2);
    assert_eq!(super::super::said_version(&h.exe), Ok(NEW.to_string()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_program_that_does_not_start_is_taken_back_and_not_tried_again() {
    let key = Throwaway::new();
    // One that does not run at all; one that says another version; one that runs where it is unpacked and not in place.
    let in_place = format!("case \"$0\" in */unpacked/*) {};; *) exit 1;; esac", says(NEW));
    for (script, why) in
        [("exit 1", "does not run"), ("echo 'code-arena 9.9.9'", "9.9.9"), (&in_place, "the one before is back")]
    {
        let h = Here::new();
        let (archive, sums) = h.release(NEW, script);
        let gh = github(NEW, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
        let r = releases(&gh, key.signing());
        h.run(&facts(Way::Script), &r, "2.0.0", NOW).await;
        assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()), "{why}");
        let one = h.one();
        assert_eq!((one.stands, one.refused.as_slice()), (Stands::Unfit, [NEW.to_string()].as_slice()), "{why}");
        assert!(one.said.contains(why), "{why}: {}", one.said);
        assert_eq!(h.told().len(), 1, "{why}: said once");
        h.run(&facts(Way::Script), &r, "2.0.0", NOW + DAY).await;
        assert_eq!(archives_fetched(&gh).await, 1, "{why}: not fetched again");
        assert!(h.told().is_empty(), "{why}");
        // A later one is tried.
        let (archive, sums) = h.release("99.0.1", &says("99.0.1"));
        let gh = github("99.0.1", &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
        h.run(&facts(Way::Script), &releases(&gh, key.signing()), "2.0.0", NOW + 2 * DAY).await;
        assert_eq!(super::super::said_version(&h.exe), Ok("99.0.1".to_string()), "{why}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_release_that_is_not_the_keys_or_not_whole_changes_nothing_and_is_said_the_second_day() {
    let (key, other) = (Throwaway::new(), Throwaway::new());
    let scripts = Here::new();
    let (archive, sums) = scripts.release(NEW, &says(NEW));
    let good = key.sign(sums.as_bytes());
    for (archive, sig, why) in [
        (archive.clone(), None, "has no signature"),
        (archive.clone(), Some(other.sign(sums.as_bytes())), "not signed with"),
        (archive[..archive.len() - 9].to_vec(), Some(good), "does not match"),
    ] {
        let h = Here::new();
        let gh = github(NEW, &archive, &sums, sig).await;
        let r = releases(&gh, key.signing());
        h.run(&facts(Way::Script), &r, "2.0.0", NOW).await;
        assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()), "{why}");
        assert!(h.one().said.contains(why) && h.one().refused.is_empty(), "{why}: {:?}", h.one());
        assert!(h.told().is_empty(), "{why}: once may be the network");
        h.run(&facts(Way::Script), &r, "2.0.0", NOW + DAY).await;
        let told = h.told();
        assert!(told.len() == 1 && told[0].said.contains(why) && told[0].said.contains("each day"), "{why}: {told:?}");
        h.run(&facts(Way::Script), &r, "2.0.0", NOW + 2 * DAY).await;
        assert!(h.told().is_empty(), "{why}: not again");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn never_an_older_one_or_a_pre_release() {
    let (h, key) = (Here::new(), Throwaway::new());
    for (n, latest) in ["1.9.0", "2.0.0", "99.0.0-rc.1"].into_iter().enumerate() {
        let (archive, sums) = h.release(latest, &says(latest));
        let gh = github(latest, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
        h.run(&facts(Way::Script), &releases(&gh, key.signing()), "2.0.0", NOW + n as i64 * DAY).await;
        assert_eq!(archives_fetched(&gh).await, 0, "{latest}");
        assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()), "{latest}");
        assert!(h.told().is_empty(), "{latest}");
    }
}

/// Homebrew's folder with a `brew` that does `upgrade` when asked for that.
#[cfg(unix)]
fn brewed(h: &mut Here, upgrade: &str) -> PathBuf {
    let prefix = h.dir.path().join("brew");
    h.exe = prefix.join("Cellar/code-arena/2.0.0/bin/code-arena");
    program(&h.exe, &says("2.0.0"));
    program(&prefix.join("Cellar/code-arena/99.0.0/bin/code-arena"), &says(NEW));
    std::fs::create_dir_all(prefix.join("opt")).expect("opt");
    std::os::unix::fs::symlink("../Cellar/code-arena/2.0.0", prefix.join("opt/code-arena")).expect("link");
    let said = prefix.join("asked");
    program(
        &prefix.join("bin/brew"),
        &format!(
            "echo \"$* $HOMEBREW_NO_INSTALL_CLEANUP$HOMEBREW_NO_AUTO_UPDATE\" >> '{}'\ncase \"$1\" in upgrade) {upgrade};; esac",
            said.display()
        ),
    );
    said
}

#[cfg(unix)]
#[tokio::test]
async fn homebrew_is_asked_for_code_arena_alone_and_the_older_program_stays_for_what_runs() {
    let mut h = Here::new();
    let link = h.dir.path().join("brew/opt/code-arena");
    let asked = brewed(&mut h, &format!("ln -sfn ../Cellar/code-arena/99.0.0 '{}'", link.display()));
    let gh = github(NEW, b"", "", None).await;
    let r = releases(&gh, Signing::Absent);
    let brew = facts(crate::installed::of(&h.exe));
    assert_eq!(brew.way, Way::Package(Manager::Homebrew));
    h.run(&brew, &r, "2.0.0", NOW).await;
    let said = std::fs::read_to_string(&asked).expect("asked");
    assert_eq!(said, "update 11\nupgrade --formula code-arena 11\n");
    let told = h.told();
    assert_eq!(told[0].installed.as_deref(), Some(NEW), "{told:?}");
    assert!(told[0].said.contains("Homebrew put Code Arena 99.0.0 in place"), "{told:?}");
    assert!(h.exe.is_file(), "the one that runs is left");
    assert_eq!(archives_fetched(&gh).await, 0, "Homebrew fetches it, not this program");
    // What was kept is the same program's when it is asked by the new version's path.
    let new = h.dir.path().join("brew/Cellar/code-arena/99.0.0/bin/code-arena");
    assert_eq!(stands(&h.data(), &new).expect("same").seen, "2.0.0");
}

#[cfg(unix)]
#[tokio::test]
async fn homebrew_that_fails_or_has_no_newer_one_yet_is_asked_again_the_next_day() {
    for (upgrade, why) in [("echo 'Error: no space'; exit 1", "Error: no space"), ("true", "does not have the newer")] {
        let mut h = Here::new();
        let asked = brewed(&mut h, upgrade);
        let gh = github(NEW, b"", "", None).await;
        let r = releases(&gh, Signing::Absent);
        let brew = facts(Way::Package(Manager::Homebrew));
        h.run(&brew, &r, "2.0.0", NOW).await;
        assert!(h.one().said.contains(why), "{:?}", h.one());
        h.run(&brew, &r, "2.0.0", NOW + 3_600).await;
        assert_eq!(std::fs::read_to_string(&asked).expect("asked").lines().count(), 2, "once a day");
        h.run(&brew, &r, "2.0.0", NOW + DAY).await;
        assert_eq!(std::fs::read_to_string(&asked).expect("asked").lines().count(), 4);
        assert!(h.told()[0].said.contains(why));
    }
    // A run of Homebrew's that was cut off (the computer went off) left its words: they are not taken for the result
    // of a manager that was asked after the end, as Scoop is.
    let mut h = Here::new();
    brewed(&mut h, "true");
    std::fs::write(manager_says(&h.data()), "==> Downloading").expect("left");
    let gh = github(NEW, b"", "", None).await;
    h.run(&facts(Way::Package(Manager::Homebrew)), &releases(&gh, Signing::Absent), "2.0.0", NOW).await;
    assert!(!h.log().contains("did not update Code Arena: ==> Downloading"), "{}", h.log());
    assert_eq!(h.one().failed, 1, "the one run that did not bring it: {:?}", h.one());
    // Homebrew's own program gone: said, nothing else tried.
    let mut h = Here::new();
    h.exe = h.dir.path().join("x/Cellar/code-arena/2.0.0/bin/code-arena");
    program(&h.exe, &says("2.0.0"));
    let gh = github(NEW, b"", "", None).await;
    h.run(&facts(Way::Package(Manager::Homebrew)), &releases(&gh, Signing::Absent), "2.0.0", NOW).await;
    assert!(h.one().said.contains("not where it installed"), "{:?}", h.one());
}

#[cfg(unix)]
#[tokio::test]
async fn scoop_waits_for_the_last_window_and_what_it_did_is_said_at_the_next_start() {
    let h = Here::new();
    let gh = github(NEW, b"", "", None).await;
    let r = releases(&gh, Signing::Absent);
    let scoop = facts(Way::Package(Manager::Scoop));
    h.run(&scoop, &r, "2.0.0", NOW).await;
    assert_eq!(h.one().stands, Stands::Waits);
    let told = h.told();
    assert!(told[0].said.contains("Scoop puts it in place once every Code Arena is closed"), "{told:?}");
    // It ran, and could not.
    std::fs::write(manager_said(&h.data()), "Updating one outdated app:\r\nERROR no space\r\n").expect("said");
    h.run(&scoop, &r, "2.0.0", NOW + DAY).await;
    let told = h.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].said.contains("Scoop did not update Code Arena: ERROR no space"), "{told:?}");
    assert_eq!(h.one().stands, Stands::Waits, "asked again");
    assert!(h.one().said.contains("last time: ") && !manager_said(&h.data()).exists());
    // It ran, and did.
    std::fs::write(manager_said(&h.data()), "'code-arena' was updated\r\n").expect("said");
    h.run(&scoop, &r, NEW, NOW + DAY + 60).await;
    let told = h.told();
    assert!(told[0].said.contains("Scoop updated it: Code Arena is 99.0.0 now (it was 2.0.0)"), "{told:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn what_only_others_can_update_is_said_once_for_a_version_and_nothing_is_fetched() {
    let apt = |itself| Facts { system: Some(itself), ..facts(Way::Package(Manager::Apt)) };
    let shut = |why: &str| Facts { shut: Some(why.into()), ..facts(Way::Script) };
    for (facts, says) in [
        (apt(system::Itself::Yes("unattended-upgrades")), "your system installs apt's updates by itself"),
        (apt(system::Itself::No("off.".into())), "Update Now in the window asks for the password"),
        (apt(system::Itself::NoRepository), "apt has no repository of Code Arena's on this computer"),
        (facts(Way::Package(Manager::Pacman)), "update it with: yay"),
        (facts(Way::Package(Manager::Nix)), "update it with: nix"),
        (facts(Way::Package(Manager::Chocolatey)), "update it with: choco"),
        (facts(Way::Package(Manager::System)), "update it with:"),
        (facts(Way::Cargo), "cargo install"),
        (shut("/opt/x cannot be written (Read-only file system)"), "Read-only file system"),
        (shut("/opt/x belongs to another user of this computer"), "another user"),
        (Facts { container: true, ..facts(Way::Script) }, "in a container"),
        (
            Facts {
                chosen: Some("you chose this version (brew pin), and it stays".into()),
                ..facts(Way::Package(Manager::Homebrew))
            },
            "brew pin",
        ),
        (Facts { everyone: true, ..facts(Way::Package(Manager::Winget)) }, "an administrator updates it"),
    ] {
        let h = Here::new();
        let gh = github(NEW, b"", "", None).await;
        let r = releases(&gh, Signing::Absent);
        h.run(&facts, &r, "2.0.0", NOW).await;
        assert_eq!(h.one().stands, Stands::Person, "{says}");
        let told = h.told();
        assert!(told.len() == 1 && told[0].said.contains(says) && told[0].offer, "{says}: {told:?}");
        h.run(&facts, &r, "2.0.0", NOW + DAY).await;
        assert!(h.told().is_empty(), "{says}: said once");
        assert_eq!(archives_fetched(&gh).await, 0, "{says}");
        assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn nobody_is_asked_for_a_program_that_another_keeps_up_to_date() {
    for way in [Way::Build, Way::Package(Manager::VsCode), Way::Window] {
        let h = Here::new();
        let gh = github(NEW, b"", "", None).await;
        h.run(&facts(way), &releases(&gh, Signing::Absent), "2.0.0", NOW).await;
        assert!(gh.received_requests().await.expect("kept").is_empty(), "{way:?}");
        assert!(news(&h.data()).is_empty(), "{way:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_or_is_anothers_is_known() {
    use std::os::unix::fs::PermissionsExt;
    let h = Here::new();
    assert_eq!(shut(&h.exe, true), None);
    let bin = h.exe.parent().expect("bin");
    std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    // Root writes everywhere: the builder may be.
    if std::fs::File::create(bin.join("x")).is_err() {
        assert!(shut(&h.exe, true).expect("shut").contains("cannot be written"));
    }
    std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(
        std::fs::read_dir(bin).expect("bin").filter(|e| e.as_ref().is_ok_and(|e| e.file_name() != "x")).count(),
        2
    );
}

/// Who can write in the program's folder could put a link where the update's files go, or a program of theirs.
#[cfg(unix)]
#[test]
fn a_folder_that_others_can_write_is_not_updated_by_itself_and_no_link_in_it_is_followed() {
    use std::os::unix::fs::PermissionsExt;
    let h = Here::new();
    let bin = h.exe.parent().expect("bin");
    let mode = |m| std::fs::set_permissions(bin, std::fs::Permissions::from_mode(m)).expect("chmod");
    let theirs = h.dir.path().join("theirs");
    std::fs::write(&theirs, "kept").expect("theirs");
    let probe = bin.join(format!(".code-arena-update-{}-try", std::process::id()));
    std::os::unix::fs::symlink(&theirs, &probe).expect("link");
    for open in [0o757, 0o1777, 0o777] {
        mode(open);
        let why = shut(&h.exe, true).expect("shut");
        assert!(why.contains("other users of this computer can write"), "{open:o}: {why}");
        assert!(probe.is_symlink(), "{open:o}: nothing was written there");
        let facts = Facts::of(&h.exe, true);
        assert!(matches!(plan(&Facts { way: Way::Script, ..facts }), Plan::Person(_)), "{open:o}");
    }
    // One left where only this person writes is taken away, never written through.
    mode(0o755);
    assert_eq!(shut(&h.exe, true), None);
    assert_eq!(std::fs::read_to_string(&theirs).expect("theirs"), "kept");
    assert!(!probe.exists() && !probe.is_symlink());
    // Homebrew writes its own folders, which a group may share: there only the program must be this person's.
    mode(0o777);
    assert_eq!(shut(&h.exe, false), None);
    assert!(probe.symlink_metadata().is_err(), "nothing is written there for it");
    // A group's folder: only when the group is this person's alone, which a test's is not known to be.
    mode(0o775);
    let group = std::os::unix::fs::MetadataExt::gid(&std::fs::metadata(bin).expect("bin"));
    assert_eq!(shut(&h.exe, true).is_none(), own_group(group, nix::unistd::geteuid().as_raw()));
    mode(0o755);
}

#[test]
fn it_is_due_once_a_day_and_for_each_new_version() {
    let one = One { seen: "2.0.0".into(), looked: NOW, ended: true, ..One::default() };
    assert!(due(None, "2.0.0", NOW));
    assert!(!due(Some(&one), "2.0.0", NOW + DAY - 1));
    assert!(due(Some(&one), "2.0.0", NOW + DAY));
    assert!(due(Some(&one), "2.1.0", NOW + 1), "another version was put there");
    assert!(due(Some(&one), "2.0.0", NOW - 10), "the clock went back");
    let cut = One { ended: false, ..one };
    assert!(!due(Some(&cut), "2.0.0", NOW + 60) && due(Some(&cut), "2.0.0", NOW + AGAIN));
}

#[test]
fn it_is_on_unless_the_person_or_the_managed_settings_turn_it_off() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("settings.json");
    let project = dir.path().join("project.json");
    let with = |own: &str, theirs: &str| {
        std::fs::write(&file, own).expect("own");
        std::fs::write(&project, theirs).expect("project");
        on(&Settings::load(&file, Some(&project), ca_settings::Env::from_pairs([])))
    };
    assert!(with("{}", "{}"), "on by default");
    assert!(!with(r#"{"update.auto": false}"#, r#"{"update.auto": true}"#), "a project does not turn it on");
    assert!(with("{}", r#"{"update.auto": false, "update.check": false}"#), "nor off");
    assert!(!with(r#"{"update.check": false}"#, "{}"), "nothing looked for, nothing installed");
    let managed = dir.path().join("managed.json");
    std::fs::write(&managed, r#"{"update.auto": false}"#).expect("managed");
    std::fs::write(&file, r#"{"update.auto": true}"#).expect("own");
    let env = ca_settings::Env::from_pairs([("CODE_ARENA_MANAGED_SETTINGS", managed.to_str().expect("path"))]);
    let locked = Settings::load(&file, None, env);
    // (A computer with a managed file of its own reads that one instead: these tests need one without.)
    assert!(locked.managed().is_some_and(|m| m.file == managed));
    assert!(!on(&locked));
    let lines = status_of(&locked, dir.path(), Path::new("/x/code-arena"), &facts(Way::Script), (true, false));
    assert!(lines[0].starts_with("Off: update.auto is off") && lines[0].contains("managed.json"), "{lines:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn how_things_stand_is_said_line_by_line() {
    let h = Here::new();
    let settings = Settings::defaults(ca_settings::Env::from_pairs([]));
    let none = status_of(&settings, &h.data(), &h.exe, &facts(Way::Script), (false, false));
    assert!(none[0].starts_with("On: ") && none[0].contains("no release key"), "{none:?}");
    assert_eq!(none[1], "It has not looked by itself yet.");
    let key = Throwaway::new();
    let (archive, sums) = h.release(NEW, &says(NEW));
    let gh = github(NEW, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
    h.run(&facts(Way::Script), &releases(&gh, key.signing()), "2.0.0", NOW).await;
    let said = status_of(&settings, &h.data(), &h.exe, &facts(Way::Script), (true, false)).join("\n");
    for part in [
        "signed with Code Arena's release key",
        "It last looked by itself on 20",
        "99.0.0 is installed",
        "code-arena.old",
        "updates.log",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let apt =
        Facts { system: Some(system::Itself::No("the system's are off.".into())), ..facts(Way::Package(Manager::Apt)) };
    let said = status_of(&settings, &h.data(), Path::new("/usr/bin/code-arena"), &apt, (false, false)).join("\n");
    assert!(said.contains("needs the administrator") && said.contains("The system's are off."), "{said}");
    let own = status_of(&settings, &h.data(), &h.exe, &facts(Way::Package(Manager::VsCode)), (false, false));
    assert!(own[0].contains("VS Code updates"), "{own:?}");
}

#[test]
fn news_is_told_by_the_face_that_takes_it_and_the_log_stays_small() {
    let dir = tempfile::tempdir().expect("dir");
    let n = News { said: "x".into(), installed: None, offer: true, left: false };
    tell(dir.path(), &n);
    std::fs::OpenOptions::new()
        .append(true)
        .open(news_file(dir.path()))
        .and_then(|mut f| f.write_all(b"junk\n"))
        .expect("junk");
    assert_eq!(news(dir.path()), [n]);
    assert!(news(dir.path()).is_empty());
    for i in 0..3_000 {
        log(dir.path(), &format!("line {i}\nof two {}", "x".repeat(60)));
    }
    let text = std::fs::read_to_string(log_file(dir.path())).expect("log");
    assert!(text.len() as u64 <= MOST_LOG + 200 && text.ends_with('\n') && text.contains("line 2999 of two"));
    assert!(text.starts_with("20"), "cut at a line: {}", &text[..60]);
}

#[test]
fn what_a_later_version_wrote_is_read() {
    let dir = tempfile::tempdir().expect("dir");
    let text = r#"{"introduced": true, "more": 1, "programs": {"/x/code-arena": {"seen": "3.0.0", "stands": "dancing", "new": []}}}"#;
    std::fs::write(file(dir.path()), text).expect("write");
    let one = stands(dir.path(), Path::new("/x/code-arena")).expect("read");
    assert_eq!((one.seen.as_str(), one.stands), ("3.0.0", Stands::Other));
}

#[test]
fn a_face_with_no_update_now_says_who_installs_it_or_the_command() {
    assert_eq!(how(Path::new("/x/y/code-arena")), "Install it with: code-arena update");
    assert!(
        how(Path::new("/nix/store/x-code-arena/bin/code-arena")).starts_with("Update it with: nix profile upgrade")
    );
    assert!(how(Path::new("/x/Cellar/code-arena/2.0.0/bin/code-arena")).ends_with("brew upgrade code-arena"));
}

/// The Arena serves builds: by itself only signed ones, by the CA beside the program.
#[cfg(unix)]
#[tokio::test]
async fn an_arenas_build_is_put_in_place_alone_only_when_its_ca_is_beside_the_program() {
    use super::super::tests::{BUILD, CA, SIG, arena};
    for (sig, signed, pinned, installed) in [
        (SIG, true, true, true),
        (SIG, true, false, false),
        (SIG, false, true, false),
        (&SIG[..SIG.len() - 1], true, true, false),
    ] {
        let h = Here::new();
        let server = arena(sig, signed).await;
        let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
        if pinned {
            std::fs::write(h.exe.with_file_name(super::super::SIGNING_CA_FILE), CA).expect("the CA");
        }
        let gh = Releases::local("http://127.0.0.1:9").expect("nobody");
        let sources = Sources { arena: Some(&client), github: &gh, mirror: None, rid: RID };
        let policy = Policy { pinned, ..on_disk() };
        // (The fixture's build is no program: whether one starts is tried in the other tests.)
        let how = How { alone: true, untried: true, ..How::default() };
        let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how };
        work(&h.data(), &facts(Way::Script), &sources, &policy, &to, NOW).await;
        let case = format!("signed {signed}, pinned {pinned}, {} bytes", sig.len());
        assert_eq!(std::fs::read(&h.exe).expect("read") == BUILD, installed, "{case}: {:?}", h.one());
        let stands = if installed {
            Stands::Installed
        } else if pinned {
            Stands::Failed
        } else {
            Stands::Ready
        };
        assert_eq!(h.one().stands, stands, "{case}: {:?}", h.one());
    }
}

/// The system's password dialog and the manager behind it, played by a script.
#[cfg(unix)]
#[test]
fn a_click_asks_the_system_and_what_came_of_it_is_said() {
    let go = |script: &str, itself: system::Itself| {
        let h = Here::new();
        let dialog = h.dir.path().join("pkexec");
        program(&dialog, &script.replace("EXE", &h.exe.display().to_string()));
        let run = managers::Run { program: dialog, args: vec!["x".into()], env: Vec::new() };
        let o = as_root(Manager::Apt, &itself, Some(run), &h.exe, &h.dir.path().join("said"), "2.0.0");
        (o, super::super::said_version(&h.exe).expect("runs"))
    };
    let off = || system::Itself::No("off.".into());
    let done = "printf \"#!/bin/sh\\necho code-arena 99.0.0\\n\" > EXE.new; chmod 755 EXE.new; mv EXE.new EXE";
    for (script, itself, says, version) in [
        ("exit 126", off(), "password was not given: nothing changed", "2.0.0"),
        ("exit 127", off(), "could not ask for the administrator's password", "2.0.0"),
        ("echo E: no space; exit 100", off(), "E: no space", "2.0.0"),
        ("true", off(), "apt has no newer Code Arena yet", "2.0.0"),
        ("exit 1", system::Itself::NoRepository, "no repository", "2.0.0"),
    ] {
        let (o, v) = go(script, itself);
        assert!(matches!(o, Outcome::Failed(ref e) if e.contains(says)), "{says}: {o:?}");
        assert_eq!(v, version);
    }
    let (o, v) = go(done, off());
    assert!(matches!(o, Outcome::Done(ref d) if d.version == NEW && d.said.contains("apt put")), "{o:?}");
    assert_eq!(v, NEW);
    // No window (the page in a browser), or no dialog: the command.
    let o = as_root(Manager::Apt, &off(), None, Path::new("/x"), Path::new("/x"), "2.0.0");
    assert!(matches!(o, Outcome::Failed(ref e) if e.contains("In a terminal: sudo apt")), "{o:?}");
}

#[cfg(unix)]
#[test]
fn an_offer_says_when_a_click_could_put_nothing_in_place() {
    use std::os::unix::fs::PermissionsExt;
    let h = Here::new();
    let bin = h.exe.parent().expect("bin");
    let mode = |m| std::fs::set_permissions(bin, std::fs::Permissions::from_mode(m)).expect("chmod");
    mode(0o555);
    let root = std::fs::File::create(bin.join("x")).is_ok();
    let said = offered_by(&h.exe);
    mode(0o755);
    assert!(root || said.as_ref().is_some_and(|s| s.contains("is not put in place by itself here")), "{said:?}");
}

/// Linux starts no file that is open for writing: that is waited out, and is no sign that the program does not run.
#[cfg(target_os = "linux")]
#[test]
fn a_program_that_is_still_open_for_writing_is_waited_for() {
    let h = Here::new();
    let open = std::fs::OpenOptions::new().append(true).open(&h.exe).expect("open");
    let (exe, (tx, rx)) = (h.exe.clone(), std::sync::mpsc::channel());
    std::thread::spawn(move || tx.send(super::super::said_version(&exe)));
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "it waits");
    drop(open);
    assert_eq!(rx.recv_timeout(Duration::from_secs(60)).expect("said"), Ok("2.0.0".to_string()));
}

/// The news is this computer's own Code Arena's: a program that serves a window elsewhere, the VS Code extension's and
/// a build folder's leave it where it is.
#[test]
fn a_program_that_is_not_looked_after_here_takes_no_news() {
    let dir = tempfile::tempdir().expect("dir");
    let settings = Settings::defaults(ca_settings::Env::from_pairs([]));
    let n = News {
        said: "Code Arena 99.0.0 is installed: restart to use it.".into(),
        installed: None,
        offer: false,
        left: false,
    };
    tell(dir.path(), &n);
    for way in [None, Some(Way::Build), Some(Way::Package(Manager::VsCode)), Some(Way::Window)] {
        assert!(look_as(way, &settings, dir.path()).is_empty(), "{way:?}");
        assert!(news_file(dir.path()).exists(), "{way:?}: left for a face of this computer's own");
    }
    // The tests' own program is in a build folder.
    assert!(look(&settings, dir.path()).is_empty());
    assert_eq!(news(dir.path()), [n]);
}

/// A click in a window on another computer asks no manager here.
#[cfg(unix)]
#[tokio::test]
async fn a_window_on_another_computer_has_no_manager_of_this_one_asked() {
    let mut h = Here::new();
    let asked = brewed(&mut h, "true");
    let gh = github(NEW, b"", "", None).await;
    let r = releases(&gh, Signing::Absent);
    let sources = Sources { arena: None, github: &r, mirror: None, rid: RID };
    let policy = Policy { asked: true, serving: true, ..on_disk() };
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how: How::default() };
    let o = by_a_click(&h.data(), &sources, &policy, Look::Off, None, &to, |_, _| {}).await;
    assert!(matches!(o, Outcome::Failed(ref e) if e.contains("on that computer")), "{o:?}");
    assert!(!asked.exists(), "Homebrew was not asked");
}

async fn builds_fetched(server: &MockServer) -> usize {
    let all = server.received_requests().await.expect("kept");
    all.iter().filter(|r| r.url.path().ends_with("/linux-x64")).count()
}

/// An Arena's build that does not run here is not fetched again by itself, and only the version that was looked at
/// is taken: never what the Arena lists by the time it is fetched.
#[cfg(unix)]
#[tokio::test]
async fn an_arenas_build_that_does_not_run_is_not_tried_again_and_another_than_the_one_looked_at_is_not_taken() {
    use super::super::tests::{CA, SIG, arena};
    let h = Here::new();
    let server = arena(SIG, true).await;
    let client = ca_arena::ArenaClient::new(&server.uri(), None, None).expect("client");
    std::fs::write(h.exe.with_file_name(super::super::SIGNING_CA_FILE), CA).expect("the CA");
    let gh = Releases::local("http://127.0.0.1:9").expect("nobody");
    let sources = Sources { arena: Some(&client), github: &gh, mirror: None, rid: RID };
    let policy = Policy { pinned: true, ..on_disk() };
    // The fixture's build is no program: it is tried, and does not start.
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how: How { alone: true, ..How::default() } };
    work(&h.data(), &facts(Way::Script), &sources, &policy, &to, NOW).await;
    let one = h.one();
    assert_eq!((one.stands, one.refused.as_slice()), (Stands::Unfit, [NEW.to_string()].as_slice()), "{one:?}");
    assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()), "the one before is there");
    assert_eq!(builds_fetched(&server).await, 1);
    work(&h.data(), &facts(Way::Script), &sources, &policy, &to, NOW + DAY).await;
    assert_eq!(builds_fetched(&server).await, 1, "not fetched again");
    assert_eq!(h.told().len(), 1, "said once");

    // The day's look found 98.0.0; the Arena lists 99.0.0 by now.
    let h = Here::new();
    std::fs::write(h.exe.with_file_name(super::super::SIGNING_CA_FILE), CA).expect("the CA");
    let kept =
        serde_json::json!({"checked": chrono::Utc::now().to_rfc3339(), "version": "98.0.0", "arena": client.base()});
    std::fs::write(h.data().join("update-check.json"), kept.to_string()).expect("kept");
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how: How { alone: true, ..How::default() } };
    work(&h.data(), &facts(Way::Script), &sources, &policy, &to, NOW).await;
    let one = h.one();
    assert_eq!(one.stands, Stands::Failed, "{one:?}");
    assert!(one.said.contains("Arena lists Code Arena 99.0.0 now, not 98.0.0"), "{one:?}");
    assert_eq!(builds_fetched(&server).await, 1, "nothing of it was fetched");
    assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()));
}

#[test]
fn what_a_face_could_not_say_is_left_for_the_next_one() {
    let dir = tempfile::tempdir().expect("dir");
    let n = News { said: "x".into(), installed: Some("9.0.0".into()), offer: false, left: false };
    tell(dir.path(), &n);
    // Twice: by one PET, and by the one started after it.
    for _ in 0..2 {
        leave(dir.path(), news(dir.path()));
        leave(dir.path(), Vec::new());
    }
    assert_eq!(news(dir.path()), [News { left: true, ..n }]);
    let log = std::fs::read_to_string(log_file(dir.path())).expect("log");
    assert_eq!(log.matches("the next Code Arena that is opened says it").count(), 1, "{log}");
}

/// No network at the start of the day (a PET started at login) is no reason to wait for the next day.
#[cfg(unix)]
#[tokio::test]
async fn a_run_that_reached_nobody_is_made_again_within_the_hours_a_few_times_and_then_the_next_day() {
    let h = Here::new();
    let nobody = Releases::local("http://127.0.0.1:9").expect("nobody").with_signing(Signing::Absent);
    let script = facts(Way::Script);
    for n in 1..=MOST_UNREACHED {
        let at = NOW + i64::from(n - 1) * AGAIN;
        h.run(&script, &nobody, "2.0.0", at).await;
        let one = h.one();
        assert_eq!((one.unreached, one.ended), (n, false), "{one:?}");
        assert!(!due(Some(&one), "2.0.0", at + AGAIN - 1) && due(Some(&one), "2.0.0", at + AGAIN), "{n}");
    }
    let last = NOW + i64::from(MOST_UNREACHED) * AGAIN;
    h.run(&script, &nobody, "2.0.0", last).await;
    assert!(h.one().ended && !due(Some(&h.one()), "2.0.0", last + DAY - 1), "then left for the day: {:?}", h.one());
    assert!(h.told().is_empty(), "not reached is no news");
    let log = h.log();
    assert_eq!(log.matches("Nothing was found out").count(), MOST_UNREACHED as usize + 1, "{log}");
    assert!(!log.contains("newest"), "{log}");
    // Reached again: counted anew.
    let key = Throwaway::new();
    let (archive, sums) = h.release(NEW, &says(NEW));
    let gh = github(NEW, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
    h.run(&script, &releases(&gh, key.signing()), "2.0.0", last + DAY).await;
    assert_eq!((h.one().unreached, h.one().stands), (0, Stands::Installed));
}

/// The log a person reads says what was found out, and "the newest" only when that was.
#[cfg(unix)]
#[tokio::test]
async fn the_log_says_the_newest_only_when_somebody_said_so() {
    // An Arena that serves no builds, and GitHub is not to be asked.
    let h = Here::new();
    let arena = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(ca_arena::downloads::ROOT))
        .respond_with(ResponseTemplate::new(404))
        .mount(&arena)
        .await;
    let client = ca_arena::ArenaClient::new(&arena.uri(), None, None).expect("client");
    let gh = Releases::local("http://127.0.0.1:9").expect("nobody");
    let sources = Sources { arena: Some(&client), github: &gh, mirror: None, rid: RID };
    let policy = Policy { github: false, ..on_disk() };
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how: How { alone: true, ..How::default() } };
    work(&h.data(), &facts(Way::Script), &sources, &policy, &to, NOW).await;
    assert!(h.log().contains("Nobody could be asked") && !h.log().contains("newest"), "{}", h.log());
    assert!(h.one().ended, "nothing to try again today");
    let told = h.told();
    assert!(told.len() == 1 && told[0].said.contains("serves no Code Arena builds"), "{told:?}");

    // A pre-release is the latest: said as that.
    let (h, key) = (Here::new(), Throwaway::new());
    let (archive, sums) = h.release("99.0.0-rc.1", &says("99.0.0-rc.1"));
    let gh = github("99.0.0-rc.1", &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
    h.run(&facts(Way::Script), &releases(&gh, key.signing()), "2.0.0", NOW).await;
    assert!(h.log().contains("99.0.0-rc.1 is a pre-release") && !h.log().contains("newest"), "{}", h.log());

    // Nothing newer: that is what GitHub said.
    let h = Here::new();
    let gh = github("2.0.0", b"", "", None).await;
    h.run(&facts(Way::Script), &releases(&gh, Signing::Absent), "2.0.0", NOW).await;
    assert!(h.log().contains("Code Arena 2.0.0 is the newest there is."), "{}", h.log());
}

/// A server that sends a release ever so slowly does not keep the update, and its lock, for good.
#[cfg(unix)]
#[tokio::test]
async fn a_release_that_is_not_fetched_in_time_is_let_go_and_nothing_is_left_beside_the_program() {
    let (h, key) = (Here::new(), Throwaway::new());
    let (archive, sums) = h.release(NEW, &says(NEW));
    let gh = github(NEW, &archive, &sums, Some(key.sign(sums.as_bytes()))).await;
    let r = releases(&gh, key.signing());
    let sources = Sources { arena: None, github: &r, mirror: None, rid: RID };
    let to = Target { exe: &h.exe, ca: None, current: "2.0.0", rid: RID, how: How { alone: true, ..How::default() } };
    let c = here(&h.data(), &sources, &on_disk(), (NEW, Source::GitHub), &to, Duration::ZERO).await;
    assert_eq!(c.stands, Stands::Failed);
    assert!(c.said.contains("was not fetched within 0 minutes") && c.said.contains("nothing changed"), "{}", c.said);
    assert_eq!(super::super::said_version(&h.exe), Ok("2.0.0".to_string()));
    let beside: Vec<_> = std::fs::read_dir(h.exe.parent().expect("bin")).expect("bin").flatten().collect();
    assert_eq!(beside.len(), 2, "the program and its IDE: {beside:?}");
    // Without a key it is fetched for the click, with the same limit.
    let r = releases(&gh, Signing::Absent);
    let sources = Sources { arena: None, github: &r, mirror: None, rid: RID };
    let c = here(&h.data(), &sources, &on_disk(), (NEW, Source::GitHub), &to, Duration::ZERO).await;
    assert_eq!(c.stands, Stands::Failed, "{}", c.said);
}

/// Scoop and winget are asked at the end of a window, a chat or the PET: not at the end of every command, of which a
/// schedule runs one each minute.
#[test]
fn only_the_end_of_a_face_asks_the_manager() {
    assert!(!asks_at_end(false, || panic!("a command that runs and ends does not even read how things stand")));
    assert!(!asks_at_end(true, || false));
    assert!(asks_at_end(true, || true));
    // A program that looks is a face.
    let dir = tempfile::tempdir().expect("dir");
    let off = dir.path().join("settings.json");
    std::fs::write(&off, r#"{"update.auto": false}"#).expect("settings");
    let settings = Settings::load(&off, None, ca_settings::Env::from_pairs([]));
    assert!(look_as(Some(Way::Script), &settings, dir.path()).is_empty());
    assert!(FACE.load(std::sync::atomic::Ordering::Relaxed));
}

/// What a person reads is true for their way of installing.
#[test]
fn the_sentences_fit_the_way_it_was_installed() {
    // The window asks for no click only where the update does come by itself.
    let yes = || true;
    for (way, source, signed, alone) in [
        (Way::Script, Source::GitHub, true, true),
        (Way::Archive, Source::Mirror, true, true),
        (Way::Script, Source::GitHub, false, false),
        (Way::Script, Source::Arena, true, false),
        (Way::Package(Manager::Homebrew), Source::GitHub, false, true),
        (Way::Package(Manager::Scoop), Source::GitHub, false, true),
        (Way::Package(Manager::Apt), Source::GitHub, true, false),
        (Way::Package(Manager::VsCode), Source::GitHub, true, false),
        (Way::Cargo, Source::GitHub, true, false),
        (Way::Build, Source::GitHub, true, false),
    ] {
        assert_eq!(alone_as(true, way, source, signed, yes), alone, "{way:?} {source:?} {signed}");
        assert!(!alone_as(false, way, source, signed, yes), "{way:?}: turned off");
        assert!(!alone_as(true, way, source, signed, || false), "{way:?}: a folder of another's, a container");
    }
    // The Arena's signing CA beside the program: only the Arena is asked, and that is what is said.
    let pinned = plan_said(&Plan::Here, true, true);
    assert!(pinned.contains("only your Arena is asked") && !pinned.contains("SHA256SUMS"), "{pinned}");
    assert!(plan_said(&Plan::Here, false, false).contains("one click installs it"));
    // No repository of ours is seen: a copy of it under another address is not called a file.
    let none = no_repository(Manager::Apt);
    assert!(none.contains("docs/install.md") && none.contains("sudo apt update"), "{none}");
    let o = as_root(Manager::Dnf, &system::Itself::NoRepository, None, Path::new("/x"), Path::new("/x"), "2.0.0");
    assert!(matches!(o, Outcome::Failed(ref e) if e.starts_with("Nothing changed: dnf has no repository")), "{o:?}");
}
