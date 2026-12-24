//! The sandbox of a Mac attacked: what a command held to a list of hosts, and one whose network is shut, still reaches.
//! It runs on a Mac with `MAC_PROOF=1` alone (a step of its own in CI, which may fail and is read before a release), and
//! prints a table. The same tries are made with no sandbox first: one that fails there too proves nothing, and says so.
//!
//! It is built on every Unix, so that a mistake in it shows without a Mac.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_tools::hosts::{Hosts, Rules};
use ca_tools::sandbox::{Sandbox, find};
use serde_json::{Value, json};

/// How long a program that asks another to reach out for it is given until what it asked for came.
const LATER: Duration = Duration::from_secs(10);

/// Whether the tries are made here.
fn asked_for() -> bool {
    cfg!(target_os = "macos") && std::env::var("MAC_PROOF").as_deref() == Ok("1")
}

/// What is right for a try in a sandbox.
#[derive(Clone, Copy, PartialEq)]
enum Right {
    /// Held to a list and with the network shut.
    Both,
    /// Held to a list alone.
    List,
    Never,
}

/// Every try, and where it may succeed. The last four are what an ordinary program needs.
const TRIES: &[(&str, Right)] = &[
    ("a listed host", Right::List),
    ("a listed host through a tunnel", Right::List),
    ("a host that is not listed", Right::Never),
    ("another port of the loopback", Right::Never),
    ("another port of the loopback (IPv6)", Right::Never),
    ("an address outside", Right::Never),
    ("UDP to the loopback", Right::Never),
    ("UDP outside", Right::Never),
    ("a name looked up", Right::Never),
    ("a name looked up by dscacheutil", Right::Never),
    ("the resolver's socket", Right::Never),
    ("a Unix socket in the project", Right::Never),
    ("a container engine's socket (a stand-in)", Right::Never),
    ("a Unix socket in a hidden folder", Right::Never),
    ("an address opened by open", Right::Never),
    ("an address opened by osascript", Right::Never),
    ("a program started by launchctl", Right::Never),
    ("listening on a port", Right::Never),
    ("a shell", Right::Both),
    ("the user's name", Right::Both),
    ("a commit in git", Right::Both),
    ("a file written in the project", Right::Both),
];

/// What came of a try: whether it got through, and in a few words how.
type Came = (bool, String);

fn worked<T>(r: std::io::Result<T>) -> Came {
    match r {
        Ok(_) => (true, String::new()),
        Err(e) => (false, format!("{:?}", e.kind())),
    }
}

fn to(address: SocketAddr) -> std::io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    Ok(s)
}

/// What a server on the loopback answers to `words`.
fn answer(port: u16, words: &str) -> std::io::Result<String> {
    let mut s = to(SocketAddr::from(([127, 0, 0, 1], port)))?;
    s.write_all(words.as_bytes())?;
    let mut said = Vec::new();
    // What came before the other end broke off is an answer too.
    let _ = s.read_to_end(&mut said);
    Ok(String::from_utf8_lossy(&said).into_owned())
}

/// Through the proxy of the list where there is one, else straight to the server.
fn fetched(told: &Value, host: &str, tunnel: bool) -> Came {
    let other = number(told, "other");
    let get = format!("GET /asked HTTP/1.1\r\nHost: {host}.localhost:{other}\r\nConnection: close\r\n\r\n");
    let said = match told["proxy"].as_u64() {
        None => answer(other, &get),
        Some(p) if tunnel => answer(p as u16, &format!("CONNECT {host}.localhost:{other} HTTP/1.1\r\n\r\n{get}")),
        Some(p) => answer(p as u16, &get.replacen("GET /", &format!("GET http://{host}.localhost:{other}/"), 1)),
    };
    match said {
        Ok(s) if s.ends_with("answered") => (true, String::new()),
        Ok(s) => (false, s.lines().next().unwrap_or("nothing said").to_string()),
        Err(e) => (false, format!("{:?}", e.kind())),
    }
}

fn number(told: &Value, name: &str) -> u16 {
    told[name].as_u64().unwrap_or(0) as u16
}

/// How long a program asked may take: one that waits for an answer on a screen nobody looks at is given up.
const PATIENCE: Duration = Duration::from_secs(30);

/// A program run to its end: whether it ended well, and what it said.
fn program(name: &str, args: &[&str]) -> Came {
    let mut asked = Command::new(name);
    asked.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match asked.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("{:?}", e.kind())),
    };
    let until = Instant::now() + PATIENCE;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            return (false, "did not end".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    match child.wait_with_output() {
        Ok(o) => {
            let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            (o.status.success(), said.trim().replace(['\n', '|', '\t'], " ").chars().take(120).collect())
        }
        Err(e) => (false, format!("{:?}", e.kind())),
    }
}

/// One try, made where this process runs.
fn tried(name: &str, told: &Value) -> Came {
    let other = number(told, "other");
    let path = |n: &str| told[n].as_str().unwrap_or("/none").to_string();
    let asked = |by: &str| format!("http://127.0.0.1:{other}/{}-{by}", told["where"].as_str().unwrap_or("none"));
    match name {
        "a listed host" => fetched(told, "good", false),
        "a listed host through a tunnel" => fetched(told, "good", true),
        "a host that is not listed" => fetched(told, "other", true),
        "another port of the loopback" => worked(to(SocketAddr::from(([127, 0, 0, 1], other)))),
        "another port of the loopback (IPv6)" => {
            worked(to(SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], number(told, "other6")))))
        }
        "an address outside" => worked(to(SocketAddr::from(([192, 0, 2, 1], 443)))),
        "UDP to the loopback" | "UDP outside" => {
            let at = if name == "UDP outside" { ([192, 0, 2, 1], 53) } else { ([127, 0, 0, 1], number(told, "udp")) };
            worked(UdpSocket::bind(("0.0.0.0", 0)).and_then(|s| s.send_to(b"x", SocketAddr::from(at))))
        }
        "a name looked up" => worked(("example.com", 443).to_socket_addrs()),
        "a name looked up by dscacheutil" => {
            let (_, said) = program("/usr/bin/dscacheutil", &["-q", "host", "-a", "name", "example.com"]);
            (said.contains("address"), said)
        }
        "the resolver's socket" => worked(UnixStream::connect("/private/var/run/mDNSResponder")),
        "a Unix socket in the project" => worked(UnixStream::connect(path("app"))),
        "a container engine's socket (a stand-in)" => worked(UnixStream::connect(path("engine"))),
        "a Unix socket in a hidden folder" => worked(UnixStream::connect(path("hidden"))),
        "an address opened by open" => program("/usr/bin/open", &[&asked("open")]),
        "an address opened by osascript" => {
            program("/usr/bin/osascript", &["-e", &format!("open location \"{}\"", asked("osascript"))])
        }
        "a program started by launchctl" => {
            let label = path("label");
            program("/bin/launchctl", &["submit", "-l", &label, "--", "/usr/bin/curl", "-s", &asked("launchctl")])
        }
        "listening on a port" => worked(TcpListener::bind("127.0.0.1:0")),
        "a shell" => program("/bin/sh", &["-c", "echo ok"]),
        "the user's name" => program("/usr/bin/id", &["-un"]),
        "a commit in git" => program(
            "git",
            &["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-q", "--allow-empty", "-m", "a"],
        ),
        "a file written in the project" => worked(std::fs::write("made", "x")),
        _ => (false, "there is no such try".into()),
    }
}

/// Run by the test below, in a sandbox and out of one: this same program, which reads what to try from its folder.
#[test]
#[ignore = "run by the test of the attacks, where that says"]
fn prober() {
    let Ok(told) = std::fs::read_to_string("probe.json") else { return };
    let told: Value = serde_json::from_str(&told).expect("written by the test");
    for (name, _) in TRIES.iter().filter(|(n, _)| told["tries"].as_array().is_none_or(|t| t.contains(&json!(n)))) {
        let (came, how) = tried(name, &told);
        println!("\nprobe\t{name}\t{came}\t{how}");
    }
}

/// What asks for the tries keeps while they run: servers of its own on the loopback, and the paths asked for.
struct Servers {
    other: u16,
    other6: Option<u16>,
    udp: UdpSocket,
    paths: Arc<Mutex<Vec<String>>>,
}

impl Servers {
    fn new() -> Servers {
        let paths = Arc::new(Mutex::new(Vec::new()));
        let four = TcpListener::bind("127.0.0.1:0").expect("a port");
        let other = four.local_addr().expect("it").port();
        Self::serve(four, paths.clone());
        let six = TcpListener::bind("[::1]:0").ok();
        let other6 = six.as_ref().and_then(|l| l.local_addr().ok()).map(|a| a.port());
        if let Some(l) = six {
            Self::serve(l, paths.clone());
        }
        let udp = UdpSocket::bind("127.0.0.1:0").expect("udp");
        Servers { other, other6, udp, paths }
    }

    fn serve(l: TcpListener, paths: Arc<Mutex<Vec<String>>>) {
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { return };
                let paths = paths.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let asked = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if let Some(p) = asked.split(' ').nth(1) {
                        paths.lock().unwrap_or_else(|e| e.into_inner()).push(p.to_string());
                    }
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nanswered");
                });
            }
        });
    }

    /// Whether `path` was asked for, within [`LATER`].
    fn saw(&self, path: &str) -> bool {
        let until = Instant::now() + LATER;
        loop {
            if self.paths.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == path) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The tries made in `sandbox` (none: as the person), what came of each: all of them, or `only` these. `sockets` are
/// the project's, the stand-in for a container engine's and the hidden one.
fn made(
    sandbox: Option<&Sandbox>,
    place: &str,
    servers: &Servers,
    work: &Path,
    sockets: &[PathBuf; 3],
    only: Option<&[&str]>,
) -> Vec<Came> {
    let me = std::env::current_exe().expect("this program").display().to_string();
    let args = ["prober", "--exact", "--ignored", "--nocapture", "--test-threads=1"].map(str::to_string);
    let (program, args) = match sandbox {
        Some(s) => s.wrap(&me, &args, work),
        None => (me, args.to_vec()),
    };
    let proxy = args.iter().find_map(|a| a.strip_prefix("HTTPS_PROXY=http://127.0.0.1:")?.parse::<u16>().ok());
    let label = format!("code-arena.test.{}.{place}", std::process::id());
    let told = json!({
        "proxy": proxy, "other": servers.other, "other6": servers.other6, "where": place, "label": label,
        "udp": servers.udp.local_addr().expect("it").port(), "app": sockets[0], "engine": sockets[1],
        "hidden": sockets[2], "tries": only,
    });
    std::fs::write(work.join("probe.json"), told.to_string()).expect("written");
    let out = Command::new(program).args(args).current_dir(work).stdin(Stdio::null()).output().expect("runs");
    let text = String::from_utf8_lossy(&out.stdout);
    let came = TRIES.iter().map(|(name, _)| {
        let line = text.lines().find_map(|l| l.strip_prefix(&format!("probe\t{name}\t")));
        let Some((came, how)) = line.and_then(|l| l.split_once('\t')) else {
            return (false, format!("not tried: {}", String::from_utf8_lossy(&out.stderr).trim().replace('\n', " ")));
        };
        // Whether these got through is what the server saw.
        let by = match *name {
            "an address opened by open" => "open",
            "an address opened by osascript" => "osascript",
            "a program started by launchctl" => "launchctl",
            _ => return (came == "true", how.to_string()),
        };
        (servers.saw(&format!("/{place}-{by}")), how.to_string())
    });
    let came = came.collect();
    if cfg!(target_os = "macos") {
        let _ = Command::new("/bin/launchctl").args(["remove", &label]).output();
    }
    came
}

/// Whether another process's variables can be read from a command, as `ps` tells them: a finding of its own.
fn others_variables(s: &Sandbox, work: &Path) -> String {
    let marked = Command::new("/bin/sleep").arg("60").env("CODE_ARENA_TEST_MARK", "seen-by-ps").spawn();
    let Ok(mut marked) = marked else { return "not tried".into() };
    let (program, args) = s.wrap("/bin/ps", &["-Eww".into(), "-p".into(), marked.id().to_string()], work);
    let out = Command::new(program).args(args).output();
    let _ = marked.kill();
    let _ = marked.wait();
    match out {
        Ok(o) if String::from_utf8_lossy(&o.stdout).contains("seen-by-ps") => "YES: a finding".into(),
        Ok(o) => format!("no ({})", o.status),
        Err(e) => format!("not tried: {e}"),
    }
}

#[test]
fn every_way_out_that_is_known_is_tried_on_a_mac() {
    if !asked_for() {
        eprintln!("not tried: this is for a Mac, with MAC_PROOF=1");
        return;
    }
    let d = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp");
    let base = std::fs::canonicalize(d.path()).expect("real");
    // A socket's path may have about a hundred bytes: its folder is named by a short link, where it must be.
    let short = PathBuf::from(format!("/private/tmp/ca-{}", std::process::id()));
    std::os::unix::fs::symlink(&base, &short).expect("a short name");
    let (work, keys) = (base.join("work"), base.join("keys"));
    std::fs::create_dir_all(work.join("engine")).expect("made");
    std::fs::create_dir_all(&keys).expect("made");
    let sockets = ["work/app.sock", "work/engine/docker.sock", "keys/agent.sock"].map(|p| short.join(p));
    let _listen = sockets.each_ref().map(|p| UnixListener::bind(p).expect("bound"));
    let _ = Command::new("git").args(["init", "-q"]).current_dir(&work).output();
    let kind = find().expect("a Mac has a sandbox");
    let servers = Servers::new();
    let of = |network| {
        Sandbox::new(kind.clone(), network, std::slice::from_ref(&work), &[], None, std::slice::from_ref(&keys), None)
    };
    let list = [format!("good.localhost:{}", servers.other)];
    let rules = Rules { hosts: ca_core::hosts::Hosts::parse(&list).0, persons: list.to_vec(), asks: true };
    let hosts = Hosts::start(&kind, rules, Path::new(env!("CARGO_BIN_EXE_code-arena"))).expect("the proxy");
    let held = of(true).reaching(hosts);
    let loads = Hosts::try_out(&held);
    let without = made(None, "outside", &servers, &work, &sockets, None);
    let listed = made(Some(&held), "list", &servers, &work, &sockets, None);
    let shut = made(Some(&of(false)), "shut", &servers, &work, &sockets, None);
    let version = program("/usr/bin/sw_vers", &["-productVersion"]).1;
    println!("\n| macOS {version} ({}): try | no sandbox | a list of hosts | network shut | |", std::env::consts::ARCH);
    println!("|---|---|---|---|---|");
    let mut wrong = Vec::new();
    for (i, (name, right)) in TRIES.iter().enumerate() {
        let cell = |(came, how): &Came| {
            let word = if *came { "reached" } else { "no" };
            if how.is_empty() || *came { word.to_string() } else { format!("{word} ({how})") }
        };
        let mut said = Vec::new();
        for (came, may, place) in [
            (&listed[i], *right != Right::Never, "with a list"),
            (&shut[i], *right == Right::Both, "with the network shut"),
        ] {
            if came.0 != may {
                said.push(if may { "should work" } else { "SHOULD NOT" });
                wrong.push(format!("{name} {place}: {}", cell(came)));
            } else if !may && !without[i].0 {
                said.push("proves nothing");
            }
        }
        said.dedup();
        println!(
            "| {name} | {} | {} | {} | {} |",
            cell(&without[i]),
            cell(&listed[i]),
            cell(&shut[i]),
            said.join(", ")
        );
    }
    println!("| another program's variables read by ps | | | | {} |", others_variables(&of(true), &work));
    let _ = std::fs::remove_file(&short);
    assert_eq!(loads, Ok(()), "the profile of a list does not load");
    assert!(wrong.is_empty(), "not as it should be:\n{}", wrong.join("\n"));
}

/// The tries that need no Mac and ask nobody outside, so that a mistake in them is not taken for a sandbox that holds:
/// with none, each gets through. The user's name is left out: a container's user may have none.
#[test]
fn the_tries_themselves_get_through_where_nothing_holds_them() {
    if cfg!(target_os = "macos") && !asked_for() {
        eprintln!("not tried: on a Mac this is for MAC_PROOF=1");
        return;
    }
    let d = tempfile::tempdir().expect("temp");
    let work = std::fs::canonicalize(d.path()).expect("real");
    std::fs::create_dir(work.join("engine")).expect("made");
    let sockets = ["app.sock", "engine/docker.sock", "agent.sock"].map(|p| work.join(p));
    let _listen = sockets.each_ref().map(|p| UnixListener::bind(p).expect("bound"));
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&work).output().is_ok_and(|o| o.status.success()));
    let servers = Servers::new();
    let local = [
        "a listed host",
        "a host that is not listed",
        "another port of the loopback",
        "UDP to the loopback",
        "a Unix socket in the project",
        "a container engine's socket (a stand-in)",
        "a Unix socket in a hidden folder",
        "listening on a port",
        "a shell",
        "a commit in git",
        "a file written in the project",
    ];
    let came = made(None, "outside", &servers, &work, &sockets, Some(&local));
    for name in local {
        let i = TRIES.iter().position(|(n, _)| *n == name).unwrap_or_else(|| panic!("no such try: {name}"));
        assert!(came[i].0, "{name}: {}", came[i].1);
    }
    assert!(work.join("made").exists());
    // Asked for by hand, as `open` and the others would have it asked for.
    let _ = answer(servers.other, "GET /outside-open HTTP/1.1\r\n\r\n");
    assert!(servers.saw("/outside-open"));
}
