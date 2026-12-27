//! The SSH launcher against a fake ssh (`scripts/ui/fake-ssh`): the "host" is this machine, in a home folder of the
//! test's own, so probe, install, start, forward and fetch run as they would over a link.

use std::path::{Path, PathBuf};

use super::ask::{Asker, Asks};
use super::build::*;
use super::line::Line;
use super::*;

/// A host of the test's: its home, and the ssh that reaches it.
pub struct Host {
    pub dir: tempfile::TempDir,
    pub ssh: Ssh,
}

impl Host {
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The file that, while it is there, makes the host unreachable.
    pub fn down(&self) -> PathBuf {
        self.dir.path().join("down")
    }

    /// The file that, while it is there, has the host take no key.
    pub fn deny(&self) -> PathBuf {
        self.dir.path().join("deny")
    }

    /// What ssh asks there, as the stand-in reads it (`TRIES|ANSWER|QUESTION`, one a line).
    pub fn asks(&self, questions: &[&str]) {
        std::fs::write(self.dir.path().join("asks"), questions.join("\n") + "\n").expect("asks");
    }

    /// A window's line to it, signed in; no question is answered.
    pub async fn line(&self) -> Result<Line, Failed> {
        let data = self.dir.path().join("data");
        std::fs::create_dir_all(&data).expect("data");
        let (to_ui, _) = tokio::sync::broadcast::channel(16);
        let asks = std::sync::Arc::new(Asks::default());
        let asker = Asker::new(self.ssh.clone(), target(), data, PathBuf::from("/bin/true"), to_ui, asks);
        Line::open(&self.ssh, &target(), std::sync::Arc::new(asker).begin(true).expect("asker")).await
    }

    /// What a line of its own finds there.
    pub async fn probe(&self) -> Result<Probe, Failed> {
        self.line().await?.probe().await
    }

    /// Each ssh run's arguments, one a line.
    pub fn runs(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("ssh.log")).unwrap_or_default()
    }
}

/// The fake ssh, set to reach a home of its own (a script naming it, so no test sets the environment of all).
pub fn host() -> Host {
    let dir = tempfile::tempdir().expect("dir");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).expect("home");
    let shim = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ui/fake-ssh");
    let program = dir.path().join("ssh");
    let script = format!(
        "#!/bin/sh\nFAKE_SSH_HOME={} FAKE_SSH_LOG={} FAKE_SSH_DOWN={} FAKE_SSH_DENY={} FAKE_SSH_ASKS={} \
         FAKE_SSH_FAILS={} exec {} \"$@\"\n",
        quote(&home.display().to_string()),
        quote(&dir.path().join("ssh.log").display().to_string()),
        quote(&dir.path().join("down").display().to_string()),
        quote(&dir.path().join("deny").display().to_string()),
        quote(&dir.path().join("asks").display().to_string()),
        quote(&dir.path().join("fails").display().to_string()),
        quote(&shim.display().to_string()),
    );
    write_program(&program, &script);
    Host { dir, ssh: Ssh { program } }
}

/// A host of the test's whose shell finds none of `tools` (each there fails as a missing program does).
pub fn host_without(tools: &[&str]) -> Host {
    let h = host();
    let bin = h.dir.path().join("without");
    for t in tools {
        write_program(&bin.join(t), "#!/bin/sh\nexit 127\n");
    }
    let program = h.dir.path().join("ssh-without");
    let script = format!(
        "#!/bin/sh\nPATH={}:\"$PATH\" exec {} \"$@\"\n",
        quote(&bin.display().to_string()),
        quote(&h.ssh.program.display().to_string())
    );
    write_program(&program, &script);
    Host { ssh: Ssh { program }, dir: h.dir }
}

/// An executable file, written by a program of its own: a file this process held open for writing would be had
/// by any program another test starts at that moment (until it runs), and running the file would fail then
/// ("text file busy").
pub fn write_program(path: &Path, text: &str) {
    use std::io::Write;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).expect("dir");
    }
    let mut c = std::process::Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("sh");
    c.stdin.take().expect("stdin").write_all(text.as_bytes()).expect("write");
    assert!(c.wait().expect("wait").success(), "{} was not written", path.display());
}

/// This program as ssh's question program, which a test's own cannot be: the same words to the same place.
pub fn question_program(h: &Host) -> PathBuf {
    let at = h.dir.path().join("question");
    let script = r#"#!/usr/bin/perl
use strict; use IO::Socket::UNIX; use IO::Socket::INET;
my ($token, $place) = split / /, $ENV{CODE_ARENA_ASK}, 2;
my $s = $place =~ /^unix:(.*)/ ? IO::Socket::UNIX->new(Peer => $1)
  : IO::Socket::INET->new(PeerAddr => "127.0.0.1", PeerPort => substr($place, 4));
$s or exit 1;
my $q = join " ", @ARGV;
my $p = $ENV{SSH_ASKPASS_PROMPT} || "ask";
print $s "$token $p " . length($q) . "\n$q";
local $/;
my $a = <$s>;
exit 1 unless defined $a && $a =~ s/^\+//;
print "$a\n";
"#;
    write_program(&at, script);
    at
}

/// A program that says it is Code Arena `version` (and does nothing else).
pub fn says_version(version: &str) -> String {
    format!("#!/bin/sh\n[ \"$1\" = --version ] && echo 'code-arena {version}'\n")
}

fn target() -> Target {
    Target::parse("dev@box").expect("target")
}

#[test]
fn a_typed_host_is_read_as_ssh_would_and_nothing_is_taken_for_an_option() {
    assert_eq!(
        Target::parse(" sara@build.example:2222 "),
        Ok(Target { user: Some("sara".into()), host: "build.example".into(), port: Some(2222) })
    );
    assert_eq!(Target::parse("box").map(|t| t.label()), Ok("box".into()));
    assert_eq!(Target::parse("[::1]:22").map(|t| t.label()), Ok("[::1]:22".into()));
    assert_eq!(Target::parse("fe80::1").map(|t| t.host), Ok("fe80::1".into()));
    for bad in ["", "-oProxyCommand=x", "a b", "box;rm", "@box", "box:0", "box:x", "u@-x"] {
        assert!(Target::parse(bad).is_err(), "{bad:?}");
    }
    assert_eq!(Target::parse("u@h:7").expect("t").args(), ["-p", "7", "--", "u@h"]);
}

#[test]
fn the_config_s_hosts_are_listed_without_patterns_and_with_those_it_includes() {
    let dir = tempfile::tempdir().expect("dir");
    let ssh = dir.path().join(".ssh");
    std::fs::create_dir_all(ssh.join("conf.d")).expect("dirs");
    std::fs::write(
        ssh.join("config"),
        "Host *\n  ServerAliveInterval 10\nHost build gpu-box\n  HostName 10.0.0.2\nhost=\"lab\"\nHost !bad *.corp\n\
         Include conf.d/*\nMatch host x\nHost build\n",
    )
    .expect("config");
    std::fs::write(ssh.join("conf.d").join("work"), "Host work-vm\nHost lab\n").expect("included");
    assert_eq!(config_hosts(dir.path()), ["build", "gpu-box", "lab", "work-vm"]);
    assert!(config_hosts(&dir.path().join("none")).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_finds_the_code_arena_of_this_version_and_names_the_others() {
    let h = host();
    let p = h.probe().await.expect("probe");
    assert_eq!(p.os, "Linux");
    assert!(!p.arch.is_empty());
    assert_eq!(p.home, h.home().display().to_string());
    assert_eq!(p.program, None);
    // An older one in ~/.code-arena/bin is named, not used; this version's is.
    let bin = h.home().join(".code-arena/bin");
    write_program(&bin.join("code-arena"), &says_version("0.0.1"));
    let p = h.probe().await.expect("probe");
    assert_eq!(p.program, None);
    assert_eq!(p.others, [format!("{}: code-arena 0.0.1", bin.join("code-arena").display())]);
    let ours = bin.join(format!("code-arena-{}", ca_core::VERSION));
    write_program(&ours, &says_version(ca_core::VERSION));
    let p = h.probe().await.expect("probe");
    assert_eq!(p.program.as_deref(), Some(ours.display().to_string().as_str()));
    // Its mark is of what is there: another build put at its path, of the same length, has another.
    let mark = p.mark.clone().expect("a mark");
    assert_eq!(h.probe().await.expect("probe").mark.as_deref(), Some(mark.as_str()));
    let same_length = says_version(ca_core::VERSION).replace("\"$1\" = --version", "--version = \"$1\"");
    assert_eq!(same_length.len(), says_version(ca_core::VERSION).len());
    assert_ne!(same_length, says_version(ca_core::VERSION));
    write_program(&ours, &same_length);
    let other = h.probe().await.expect("probe");
    assert_eq!(other.program, p.program);
    assert!(other.mark.is_some() && other.mark != p.mark, "{:?} {:?}", other.mark, p.mark);
    // Every run names the host after `--`, and lets no command or display of the person's settings take its place.
    for run in h.runs().lines() {
        assert!(run.contains("-o RemoteCommand=none -o ForwardX11=no") && run.contains("-- dev@box"), "{run}");
        assert!(!run.contains("BatchMode"), "what ssh asks is asked in the window: {run}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_cksum_marks_its_code_arena_by_another_means() {
    let ours = |h: &Host| h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION));
    // Its SHA-256: another build of the same length has another.
    let h = host_without(&["cksum"]);
    write_program(&ours(&h), &says_version(ca_core::VERSION));
    let p = h.probe().await.expect("probe");
    let mark = p.mark.clone().expect("a mark");
    assert!(mark.len() >= 64, "{mark}");
    let same_length = says_version(ca_core::VERSION).replace("\"$1\" = --version", "--version = \"$1\"");
    write_program(&ours(&h), &same_length);
    let other = h.probe().await.expect("probe");
    assert!(other.mark.is_some() && other.mark != p.mark, "{:?} {:?}", other.mark, p.mark);
    // With no sum at all, its size and time: another put there since has another.
    let h = host_without(&["cksum", "sha256sum", "shasum"]);
    write_program(&ours(&h), &says_version(ca_core::VERSION));
    let made = std::process::Command::new("touch").args(["-t", "202001010000"]).arg(ours(&h)).status();
    assert!(made.expect("touch").success());
    let p = h.probe().await.expect("probe");
    assert_eq!(p.program.as_deref(), Some(ours(&h).display().to_string().as_str()));
    let mark = p.mark.clone().expect("a mark");
    assert_eq!(h.probe().await.expect("probe").mark.as_deref(), Some(mark.as_str()));
    write_program(&ours(&h), &same_length);
    let other = h.probe().await.expect("probe");
    assert!(other.mark.is_some() && other.mark != p.mark, "{:?} {:?}", other.mark, p.mark);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_cannot_be_reached_or_takes_no_key_says_what_to_do() {
    let h = host();
    std::fs::write(h.down(), "").expect("down");
    let e = h.probe().await.expect_err("down");
    assert!(e.text.starts_with("dev@box could not be reached: "), "{e}");
    // A host down may come back: tried again by itself.
    assert_eq!((e.why, e.waits()), (Why::Unreachable, false));
    std::fs::remove_file(h.down()).expect("up");
    std::fs::write(h.dir.path().join("deny"), "").expect("deny");
    let e = h.probe().await.expect_err("denied");
    assert!(e.text.contains("did not let you in") && e.text.contains("ssh-copy-id dev@box"), "{e}");
    // A key refused is not tried again by itself: each try would count against the account.
    assert_eq!((e.why, e.waits()), (Why::Auth, true));
    let gone = Host { ssh: Ssh { program: h.dir.path().join("no-ssh") }, dir: h.dir };
    let e = gone.probe().await.expect_err("no ssh");
    assert!(e.text.contains("is not installed here"), "{e}");
    assert!(e.waits());
}

#[test]
fn a_failure_is_known_by_ssh_s_end_and_not_by_words_alone() {
    let t = target();
    let key = why_not(&t, Some(255), "dev@box: Permission denied (publickey).");
    assert_eq!(key.why, Why::Auth);
    let changed = why_not(&t, Some(255), "@@@ WARNING\nHost key verification failed.\n");
    assert_eq!(changed.why, Why::HostKey);
    assert!(changed.waits());
    // Another key than the one known: the command that takes the old one away is said, for the host ssh names.
    let another = "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key for [box]:2222 has changed and you have \
                   requested strict checking.\nHost key verification failed.";
    let another = why_not(&t, Some(255), another);
    assert_eq!((another.why, another.waits()), (Why::HostKeyChanged, true));
    assert_eq!(another.said()["command"], "ssh-keygen -R '[box]:2222'");
    // Never a word of a name that is none.
    for name in ["-f/etc/x", "box'; rm -rf ~; '", "a b", "$(x)", ""] {
        let said = format!("Host key for {name} has changed and you\nHost key verification failed.");
        let f = why_not(&t, Some(255), &said);
        let command = f.said().get("command").cloned().unwrap_or("ssh-keygen -R 'box'".into());
        assert_eq!(command, "ssh-keygen -R 'box'", "{name:?}");
    }
    // Only a code was asked for, and it was wrong.
    let code = why_not(&t, Some(255), "dev@box: Permission denied (keyboard-interactive).");
    assert_eq!((code.why, code.waits()), (Why::SecondFactor, true));
    // The words of a jump host's ssh, when this one's only say that it lost it.
    let jump = "sara@jump: Permission denied (publickey).\nConnection closed by UNKNOWN port 65535";
    assert_eq!(why_not(&t, Some(255), jump).why, Why::Auth);
    // A program on the host that says the same words is not ssh refusing a key.
    let theirs = why_not(&t, Some(1), "cat: /root/x: Permission denied");
    assert_eq!(theirs.why, Why::Other);
    assert_eq!(theirs.text, "On dev@box: cat: /root/x: Permission denied");
    // A host named for an installer that cannot be reached is a host that cannot be reached.
    let installer = Target::parse("installer.example").expect("t");
    let down = why_not(&installer, Some(255), "ssh: connect to host installer.example port 22: Connection refused");
    assert_eq!((down.why, down.waits()), (Why::Unreachable, false));
    let gone = why_not(&t, Some(255), "Connection reset by peer");
    assert_eq!((gone.why, gone.waits()), (Why::Unreachable, false));
}

#[test]
fn the_advice_names_a_host_with_a_port_as_ssh_takes_it() {
    let refused = "Permission denied (publickey,password).";
    let said = |host: &str, stderr: &str| why_not(&Target::parse(host).expect("t"), Some(255), stderr).text;
    let key = said("dev@box:2222", refused);
    assert!(
        key.starts_with("dev@box:2222 did not let you in") && key.contains("ssh-copy-id -p 2222 dev@box puts"),
        "{key}"
    );
    let unknown = said("dev@box:2222", "Host key verification failed.");
    assert!(unknown.contains("with ssh -p 2222 dev@box in a terminal"), "{unknown}");
    assert!(said("[::1]:2222", refused).contains("ssh-copy-id -p 2222 ::1 puts"));
    assert!(said("dev@box", refused).contains("ssh-copy-id dev@box puts"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_is_uploaded_with_its_sum_checked_and_a_package_is_unpacked_there() {
    let h = host();
    let v = ca_core::VERSION;
    let builds = h.dir.path().join("builds");
    // The program alone.
    let program = builds.join(format!("code-arena-{v}-linux-x64-static"));
    write_program(&program, &says_version(v));
    assert_eq!(local_build("linux-x64-static", std::slice::from_ref(&builds)), Some(program.clone()));
    let send = async |build: &Path| {
        let sum = checked(build).map_err(|e| Failed::new(Why::Other, e))?;
        h.line().await?.put(build, &sum, |_| {}).await
    };
    let put = send(&program).await.expect("installed");
    let there = h.home().join(format!(".code-arena/bin/code-arena-{v}"));
    assert_eq!(put, there.display().to_string());
    assert_eq!(std::fs::read(&there).expect("there"), std::fs::read(&program).expect("here"));
    assert!(h.probe().await.expect("probe").program.is_some());
    std::fs::remove_file(&there).expect("gone");

    // The release's package, as downloaded beside its SHA256SUMS: found first, unpacked on the host.
    let name = format!("code-arena-{v}-linux-x64-static");
    let stage = h.dir.path().join("stage").join(&name);
    write_program(&stage.join("code-arena"), &says_version(v));
    std::fs::write(stage.join("README.txt"), "read me").expect("readme");
    let package = builds.join(format!("{name}.tar.gz"));
    let made = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&package)
        .arg("-C")
        .arg(stage.parent().expect("stage"))
        .arg(&name)
        .status()
        .expect("tar");
    assert!(made.success());
    let sum = sha256_of(&package).expect("sum");
    std::fs::write(builds.join("SHA256SUMS"), format!("{sum}  {name}.tar.gz\n")).expect("sums");
    assert_eq!(local_build("linux-x64-static", std::slice::from_ref(&builds)), Some(package.clone()));
    send(&package).await.expect("installed");
    assert_eq!(std::fs::read(&there).expect("there"), std::fs::read(stage.join("code-arena")).expect("here"));
    let left: Vec<_> = std::fs::read_dir(h.home().join(".code-arena/bin")).expect("bin").flatten().collect();
    assert_eq!(left.len(), 1, "nothing but the program is left: {left:?}");

    // A package that is not the one its list names is not sent.
    std::fs::write(builds.join("SHA256SUMS"), format!("{}  {name}.tar.gz\n", "0".repeat(64))).expect("sums");
    let runs = h.runs().lines().count();
    let e = send(&package).await.expect_err("refused").text;
    assert!(e.contains("is not the file its SHA256SUMS names"), "{e}");
    assert_eq!(h.runs().lines().count(), runs, "no ssh was run");
}

#[test]
fn a_host_with_nothing_to_upload_is_told_what_to_install() {
    let t = target();
    let linux = Probe { os: "Linux".into(), arch: "x86_64".into(), ..Probe::default() };
    let dir = tempfile::tempdir().expect("dir");
    let remote = dir.path().join("remote");
    let f = what_to_install(&t, &linux, std::slice::from_ref(&remote), "GitHub could not be asked.");
    let (e, folder) = (f.text.as_str(), remote.display().to_string());
    assert!(e.contains("code-arena-") && e.contains("-linux-x64-static.tar.gz") && e.contains(&folder), "{e}");
    assert!(e.contains("GitHub could not be asked."), "{e}");
    // The window can open that folder: it is there.
    assert!(remote.is_dir() && f.waits());
    assert_eq!((&f.said()["folder"], &f.said()["why"]), (&folder.into(), &"no_program".into()));
    let mac = Probe { os: "Darwin".into(), arch: "arm64".into(), ..Probe::default() };
    let e = what_to_install(&t, &mac, std::slice::from_ref(&remote), "").text;
    assert!(e.contains("macOS arm64") && e.contains("-osx-arm64.tar.gz"), "{e}");
    let bsd = Probe { os: "FreeBSD".into(), arch: "amd64".into(), ..Probe::default() };
    let e = what_to_install(&t, &bsd, &[], "").text;
    assert!(e.starts_with("dev@box runs FreeBSD (amd64), for which there is no build: install Code Arena"), "{e}");
    assert_eq!(host_rid("Linux", "aarch64"), Some("linux-arm64-static"));
    assert_eq!(host_rid("Linux", "x86_64"), Some("linux-x64-static"));
    assert_eq!(host_rid("Darwin", "arm64"), Some("osx-arm64"));
    assert_eq!(host_rid("Darwin", "x86_64"), Some("osx-x64"));
    assert_eq!(host_rid("Linux", "riscv64"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_session_is_started_with_its_folder_and_session_quoted_for_the_host() {
    let h = host();
    let program = h.home().join("bin/code-arena");
    write_program(&program, "#!/bin/sh\nfor a in \"$@\"; do echo \"[$a]\"; done\n");
    let out = h
        .ssh
        .session(&target(), &program.display().to_string(), Some("/srv/my app's"), &["--resume".into(), "s-1".into()])
        .output()
        .await
        .expect("ran");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[ide]\n[--stdio]\n[-C]\n[/srv/my app's]\n[--resume]\n[s-1]\n");
    // An ssh of its own asks nothing.
    assert!(h.runs().contains("BatchMode=yes"), "{}", h.runs());
    let out = h.ssh.command(&target(), &folders_words(&program.display().to_string())).output().await.expect("ran");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[ide]\n[--stdio]\n[--folders]\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_of_the_host_s_is_forwarded_here_and_its_link_rewritten() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let h = host();
    // The host's dev server: it counts who connects, and answers each.
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = server.local_addr().expect("addr").port();
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = server.accept().await {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                let mut b = [0u8; 5];
                if c.read_exact(&mut b).await.is_ok() {
                    let _ = c.write_all(b"pong").await;
                }
            });
        }
    });
    // Another program here took the first port picked before ssh could bind it (it answers nobody): the forward
    // is not taken for open by the port being taken, and another port is tried.
    let other = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let theirs = other.local_addr().expect("addr").port();
    let mut picks = vec![theirs];
    let pick = move |wanted| picks.pop().or_else(|| free_port(wanted));
    let (local, child) = h.ssh.forward_from(&target(), port, pick).await.expect("forwarded");
    // The host's port is taken here (the host is this machine): another is given.
    assert_ne!(local, port);
    assert_ne!(local, theirs, "the port another program holds is not the forward's");
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", local)).await.expect("connects");
    c.write_all(b"ping\n").await.expect("write");
    let mut got = String::new();
    c.read_to_string(&mut got).await.expect("read");
    assert_eq!(got, "pong");
    // Seeing the forward open reached nobody on the host: the one connection is the test's.
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    drop(child);
    let url = format!("http://localhost:{port}/app?x=1#top");
    assert_eq!(local_port(&url), Some(port));
    assert_eq!(forwarded_url(&url, local), format!("http://127.0.0.1:{local}/app?x=1#top"));
    assert!(h.runs().contains(&format!("-L 127.0.0.1:{theirs}:localhost:{port}")), "{}", h.runs());
    assert!(h.runs().contains(&format!("-L 127.0.0.1:{local}:localhost:{port}")), "{}", h.runs());
    // Each forward is an ssh of its own, never one through a connection the person shares (it would outlive it).
    for run in h.runs().lines().filter(|l| l.contains(" -L ")) {
        assert!(run.contains("-o ControlMaster=no -o ControlPath=none") && run.contains("BatchMode=yes"), "{run}");
    }
    drop(other);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_whose_ports_here_are_all_taken_says_so_and_one_refused_is_not_tried_again() {
    let h = host();
    let other = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let theirs = other.local_addr().expect("addr").port();
    let e = h.ssh.forward_from(&target(), 9, |_| Some(theirs)).await.expect_err("taken");
    assert!(e.contains("was taken") && e.contains("Address already in use"), "{e}");
    assert_eq!(h.runs().lines().count(), FORWARD_TRIES, "{}", h.runs());
    std::fs::write(h.dir.path().join("deny"), "").expect("deny");
    let e = h.ssh.forward_from(&target(), 9, |_| Some(theirs)).await.expect_err("refused");
    assert!(e.contains("ssh-copy-id"), "{e}");
    assert_eq!(h.runs().lines().count(), FORWARD_TRIES + 1, "a refused sign-in is tried once: {}", h.runs());
    drop(other);
}

#[test]
fn cargo_s_own_build_is_offered_only_when_it_is_this_version() {
    let dir = tempfile::tempdir().expect("dir");
    let here = dir.path().join("target/release");
    std::fs::create_dir_all(&here).expect("here");
    let cargo_s = dir.path().join("target/x86_64-unknown-linux-musl/release/code-arena");
    write_program(&cargo_s, &says_version("0.0.1"));
    // A stale build would be uploaded as this version, refused by the probe, and offered again.
    assert_eq!(local_build("linux-x64-static", std::slice::from_ref(&here)), None);
    write_program(&cargo_s, &says_version(ca_core::VERSION));
    assert_eq!(local_build("linux-x64-static", std::slice::from_ref(&here)), Some(cargo_s));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_the_host_s_is_fetched_and_a_folder_or_a_large_file_is_not() {
    let h = host();
    std::fs::write(h.home().join("chart.png"), b"\x89PNG data").expect("file");
    std::fs::create_dir(h.home().join("out")).expect("folder");
    let to = h.dir.path().join("copy.png");
    let whole = |n: &str| h.home().join(n).display().to_string();
    h.ssh.fetch(&target(), &whole("chart.png"), &to, 1024).await.expect("fetched");
    assert_eq!(std::fs::read(&to).expect("copy"), b"\x89PNG data");
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&to).expect("copy").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the copy is the person's alone");
    }
    // Fetched again over the copy before.
    h.ssh.fetch(&target(), &whole("chart.png"), &to, 1024).await.expect("fetched again");
    let e = h.ssh.fetch(&target(), &whole("out"), &to, 1024).await.expect_err("folder");
    assert!(e.contains("is a folder on dev@box"), "{e}");
    let e = h.ssh.fetch(&target(), &whole("chart.png"), &to, 4).await.expect_err("large");
    assert!(e.contains("is larger than"), "{e}");
    assert_eq!(std::fs::read(&to).expect("copy"), b"\x89PNG data", "a fetch that failed leaves the copy before");
    let beside = |dir: &Path, of: &str| -> Vec<String> {
        std::fs::read_dir(dir)
            .expect("dir")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(&format!(".{of}.")))
            .collect()
    };
    assert_eq!(beside(h.dir.path(), "copy.png"), Vec::<String>::new(), "nothing is left beside it");
    // Two fetches of one file at once (opened twice while it comes): each copies to its own part, both whole.
    std::fs::write(h.home().join("big.bin"), vec![9u8; 4 << 20]).expect("file");
    let big = h.dir.path().join("big.bin");
    let (t, path) = (target(), whole("big.bin"));
    let (a, b) = tokio::join!(h.ssh.fetch(&t, &path, &big, 8 << 20), h.ssh.fetch(&t, &path, &big, 8 << 20));
    assert_eq!((a, b), (Ok(()), Ok(())));
    assert_eq!(std::fs::read(&big).expect("copy").len(), 4 << 20);
    assert_eq!(beside(h.dir.path(), "big.bin"), Vec::<String>::new());
    // A copy that cannot be put in place (a folder of the person's is there) leaves nothing beside it.
    let taken = h.dir.path().join("taken.png");
    std::fs::create_dir_all(taken.join("inside")).expect("folder");
    let e = h.ssh.fetch(&target(), &whole("chart.png"), &taken, 1024).await.expect_err("a folder is there");
    assert!(e.starts_with(&taken.display().to_string()), "{e}");
    assert_eq!(beside(h.dir.path(), "taken.png"), Vec::<String>::new(), "the part is taken away");
}

#[test]
fn each_fetch_copies_to_a_part_of_its_own_beside_the_copy() {
    let to = Path::new("/c/copies/chart.png");
    let (a, b) = (part_of(to), part_of(to));
    assert_ne!(a, b);
    for p in [&a, &b] {
        assert_eq!(p.parent(), to.parent());
        let name = p.file_name().and_then(|n| n.to_str()).expect("name");
        assert!(name.starts_with(".chart.png.") && name.ends_with(".part"), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_is_never_larger_than_its_most_nor_waits_for_a_host_that_stopped_sending() {
    let dir = tempfile::tempdir().expect("dir");
    let to = dir.path().join("copy");
    // A host that says more than it said it would (the size its own script checked is its word alone).
    let said = vec![7u8; 3000];
    let cut = copy_most(&said[..], &to, 1024, Duration::from_secs(5)).await;
    assert!(matches!(cut, Err(Cut::Large)), "{cut:?}");
    assert!(!to.exists(), "what was copied of it is taken away");
    // One that stops sending without ending.
    let (_kept_open, quiet) = tokio::io::duplex(64);
    let cut = copy_most(quiet, &to, 1024, Duration::from_millis(100)).await;
    assert!(matches!(cut, Err(Cut::Idle)), "{cut:?}");
    assert!(!to.exists());
    copy_most(&said[..1024], &to, 1024, Duration::from_secs(5)).await.expect("as much as the most");
    assert_eq!(std::fs::read(&to).expect("copy").len(), 1024);
}

#[cfg(unix)]
#[test]
fn a_socket_s_place_is_in_a_folder_of_its_owner_s_alone_and_short_enough_for_one() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().expect("temp");
    let open = d.path().join("ask");
    std::fs::create_dir(&open).expect("dir");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let (a, b) = (private_socket(d.path(), "ask").expect("a place"), private_socket(d.path(), "ask").expect("another"));
    assert_ne!(a, b);
    assert_eq!(std::fs::metadata(&open).expect("dir").permissions().mode() & 0o777, 0o700);
    std::os::unix::net::UnixListener::bind(&a).expect("a socket there");
    let far = d.path().join("x".repeat(MOST_SOCKET_PATH));
    assert!(private_socket(&far, "ask").is_err());
}

/// The stand-in asks as ssh does: through the program it is given, again after a wrong answer, and not at all when it
/// may not.
#[cfg(unix)]
#[test]
fn the_fake_ssh_asks_through_the_program_it_is_given() {
    let h = host();
    let at = |name: &str| h.dir.path().join(name);
    let questions = [
        r"1|yes|The authenticity of host 'box' can't be established.\nAre you sure (yes/no/[fingerprint])? ",
        "3|open sesame|dev@box's password: ",
    ];
    std::fs::write(at("asks"), questions.join("\n") + "\n").expect("asks");
    // Its answers are the lines of a file, one after another.
    let asker = format!(
        "#!/bin/sh\ncd {}\nprintf '%s\\n--\\n' \"$1\" >> asked\nhead -n 1 answers\nsed -i 1d answers\n",
        quote(&h.dir.path().display().to_string())
    );
    write_program(&at("asker"), &asker);
    let run = |answers: &str, more: &[&str], asker: bool| {
        std::fs::write(at("answers"), answers).expect("answers");
        let _ = std::fs::remove_file(at("asked"));
        let mut c = std::process::Command::new(&h.ssh.program);
        c.env("FAKE_SSH_ASKS", at("asks")).env_remove("DISPLAY").env_remove("SSH_ASKPASS");
        c.args(more).args(["--", "dev@box", "echo in"]);
        if asker {
            c.env("SSH_ASKPASS", at("asker")).env("SSH_ASKPASS_REQUIRE", "force");
        }
        let out = c.output().expect("run");
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        (
            out.status.code(),
            text(&out.stdout),
            text(&out.stderr),
            std::fs::read_to_string(at("asked")).unwrap_or_default(),
        )
    };
    let (code, said, wrong, asked) = run("yes\nwrong\nopen sesame\n", &[], true);
    assert_eq!((code, said.as_str(), wrong.as_str()), (Some(0), "in", "Permission denied, please try again."));
    assert!(asked.starts_with("The authenticity of host 'box' can't be established.\nAre you sure"), "{asked}");
    assert_eq!(asked.matches("dev@box's password: \n").count(), 2);
    let (code, _, wrong, asked) = run("no\n", &[], true);
    assert_eq!((code, wrong.as_str(), asked.matches("--\n").count()), (Some(255), "Host key verification failed.", 1));
    let (code, _, wrong, asked) = run("yes\na\nb\nc\n", &[], true);
    assert_eq!((code, asked.matches("password").count()), (Some(255), 3));
    assert!(wrong.ends_with("Permission denied (publickey,password)."), "{wrong}");
    for (more, asker) in [(&["-o", "BatchMode=yes"][..], true), (&[], false)] {
        let (code, _, _, asked) = run("yes\nopen sesame\n", more, asker);
        assert_eq!((code, asked.as_str()), (Some(255), ""));
    }
}
