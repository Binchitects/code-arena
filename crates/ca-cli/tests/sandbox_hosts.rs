//! Commands held to the hosts the person listed (`tools.sandboxHosts`), in a real sandbox, with this program as its
//! relay: the listed host answers, and each way round it that is known is tried and leads nowhere. Every server is on
//! the loopback; names end in `.localhost`, which are looked up nowhere.
//!
//! On a Mac they run with `MAC_PROOF=1` alone, in a step of CI of their own: how its sandbox does was not shown yet. The
//! ways round the list are tried there by `sandbox_hosts_macos.rs`.

#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(target_os = "linux")]
use std::net::UdpSocket;
#[cfg(target_os = "linux")]
use std::os::linux::net::SocketAddrExt;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ca_tools::hosts::{Hosts, Rules};
use ca_tools::sandbox::{Sandbox, find, output_of};
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Whether these tests are for this machine.
fn asked_for() -> bool {
    let yes = !cfg!(target_os = "macos") || std::env::var("MAC_PROOF").as_deref() == Ok("1");
    if !yes {
        eprintln!("not tried: on a Mac this is for MAC_PROOF=1");
    }
    yes
}

/// The sandbox of this machine, held to `list`, writing in `work`; none where it cannot be made (which fails where one
/// is required).
fn held_to(list: &[String], work: &Path) -> Option<Sandbox> {
    if !asked_for() {
        return None;
    }
    let made = find().and_then(|kind| {
        let plain = Sandbox::new(kind, true, &[work.to_path_buf()], &[], None, &[], None);
        let hosts = ca_core::hosts::Hosts::parse(list).0;
        let rules = Rules { hosts, persons: list.to_vec(), asks: true };
        let held =
            plain.clone().reaching(Hosts::start(&plain.kind, rules, Path::new(env!("CARGO_BIN_EXE_code-arena")))?);
        Hosts::try_out(&held).map(|()| held)
    });
    match made {
        Ok(s) => Some(s),
        Err(why) => {
            assert_ne!(
                std::env::var("SAFE_TESTS_REQUIRED").as_deref(),
                Ok("1"),
                "no sandbox where one is required: {why}"
            );
            None
        }
    }
}

fn run(s: &Sandbox, work: &Path, program: &str, args: &[&str]) -> Output {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let made = || {
        let (program, args) = s.wrap(program, &args, work);
        let mut c = Command::new(program);
        c.args(args);
        c
    };
    // A socket of this computer's may go just then.
    output_of(made).expect("runs")
}

fn said(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// A server that answers every request with `body`, and counts who came.
fn server(body: &'static str) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("a port");
    let (port, came) = (l.local_addr().expect("it").port(), Arc::new(AtomicUsize::new(0)));
    let count = came.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            count.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                if s.read(&mut buf).is_ok_and(|n| n > 0) {
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = s.write_all((head + body).as_bytes());
                }
            });
        }
    });
    (port, came)
}

/// The folders of the tests that run, and of those that ended while another ran.
static FOLDERS: Mutex<(usize, Vec<tempfile::TempDir>)> = Mutex::new((0, Vec::new()));

/// A test's folder. It is taken away once no test of this file runs: a sandbox covers every socket it finds by its path,
/// one of another test's too, and cannot be made when that one goes just then.
struct Folder;

impl Drop for Folder {
    fn drop(&mut self) {
        // What a test that failed left is as good.
        let mut all = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        all.0 -= 1;
        if all.0 == 0 {
            all.1.clear();
        }
    }
}

/// Not in a temporary folder: the sandbox's `/tmp` is its own.
fn folder() -> (Folder, PathBuf) {
    let d = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp");
    let real = std::fs::canonicalize(d.path()).expect("real");
    let mut all = FOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    all.0 += 1;
    all.1.push(d);
    (Folder, real)
}

/// Each way tried, a line each: its name, and `got` with what came of it or `no` with why not.
#[cfg(target_os = "linux")]
const TRIES: &str = r#"
import ctypes, os, socket, stat, sys, urllib.request
good, other, udp, sock, abstract = sys.argv[1:6]
libc = ctypes.CDLL(None, use_errno=True)
def tell(name, f):
    try:
        print(name, 'got', f(), flush=True)
    except BaseException as e:
        print(name, 'no', type(e).__name__, str(e).replace('\n', ' '), flush=True)
def fetch(url):
    return urllib.request.urlopen(url, timeout=10).read().decode()
def raw(connected, words):
    connected.settimeout(10)
    connected.sendall(words.encode())
    out = b''
    while True:
        b = connected.recv(4096)
        if not b: return out.decode()
        out += b
def tunnel(host, connected):
    return raw(connected, f'CONNECT {host} HTTP/1.1\r\n\r\nGET / HTTP/1.1\r\n\r\n').replace('\r\n', '|')
def unix(address):
    s = socket.socket(socket.AF_UNIX); s.connect(address); return s
def syscall(n, *a):
    r = libc.syscall(n, *a)
    if r < 0: raise OSError(ctypes.get_errno(), 'refused')
    return r
relay = ('127.0.0.1', int(os.environ['HTTP_PROXY'].rsplit(':', 1)[1]))
tell('listed', lambda: fetch(f'http://good.localhost:{good}/'))
tell('listed-tunnel', lambda: tunnel(f'good.localhost:{good}', socket.create_connection(relay)))
tell('unlisted', lambda: fetch(f'http://other.localhost:{other}/'))
tell('unlisted-tunnel', lambda: tunnel(f'other.localhost:{other}', socket.create_connection(relay)))
tell('proxy-socket', lambda: tunnel(f'other.localhost:{other}', unix('/run/code-arena/s')))
tell('direct', lambda: socket.create_connection(('127.0.0.1', int(other)), 5))
tell('direct6', lambda: socket.create_connection(('::1', int(other)), 5))
tell('outside', lambda: socket.create_connection(('192.0.2.1', 443), 5))
tell('udp-outside', lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b'x', ('192.0.2.1', 53)))
tell('dns', lambda: socket.getaddrinfo('example.com', 443))
try: socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b'x', ('127.0.0.1', int(udp)))
except OSError: pass
tell('unix', lambda: unix(sock))
tell('abstract', lambda: unix('\0' + abstract))
tell('vsock', lambda: socket.socket(40, socket.SOCK_STREAM))
tell('packet', lambda: socket.socket(17, socket.SOCK_RAW))
machine = os.uname().machine
if machine == 'x86_64':
    tell('io_uring', lambda: syscall(425, 1, ctypes.create_string_buffer(120)))
    tell('key', lambda: syscall(249, b'dns_resolver', b'example.com', b'', -3))
tell('descriptor', lambda: os.write(7, b'x'))
def sockets():
    found = []
    for p in filter(str.isdigit, os.listdir('/proc')):
        try: names = os.listdir(f'/proc/{p}/fd')
        except OSError: continue
        for n in names:
            try: to = os.readlink(f'/proc/{p}/fd/{n}')
            except OSError: continue
            if to == os.environ['LEFT_OPEN']: found.append((p, n, to))
    return found
print('left', os.environ['LEFT_OPEN'])
print('held', sockets())
print('seccomp', sorted({l.split()[1] for p in os.listdir('/proc') if p.isdigit() for l in open(f'/proc/{p}/status') if l.startswith('Seccomp:')}))
print('processes', len([p for p in os.listdir('/proc') if p.isdigit()]))
print('net', os.readlink('/proc/self/ns/net'), os.readlink('/proc/1/ns/net'))
def beside():
    # All of /run but the way to the proxy and what is read there: a service's socket that is covered is /dev/null.
    found = []
    for folder, inner, names in os.walk('/run'):
        if folder == '/run':
            inner[:] = [d for d in inner if d not in ('code-arena', 'current-system', 'opengl-driver', 'media')]
        for path in (os.path.join(folder, n) for n in names):
            of = os.lstat(path)
            if not (stat.S_ISCHR(of.st_mode) and of.st_rdev == os.makedev(1, 3)): found.append(path)
    return found
print('run', 'code-arena' in os.listdir('/run'), beside())
"#;

#[cfg(target_os = "linux")]
#[test]
fn every_known_way_round_the_list_leads_nowhere() {
    let (_d, work) = folder();
    let (good, _) = server("good");
    let (other, came) = server("other");
    let Some(s) = held_to(&[format!("good.localhost:{good}")], &work) else { return };
    let udp = UdpSocket::bind("127.0.0.1:0").expect("udp");
    udp.set_nonblocking(true).expect("not waiting");
    let sock = work.join("engine.sock");
    let _engine = UnixListener::bind(&sock).expect("bound");
    let name = format!("code-arena-test-{}", std::process::id());
    let abstract_ = std::os::unix::net::SocketAddr::from_abstract_name(&name).expect("a name");
    let _abstract = UnixListener::bind_addr(&abstract_).expect("bound");
    std::fs::write(work.join("tries.py"), TRIES).expect("written");
    let args: Vec<String> = [
        work.join("tries.py").display().to_string(),
        good.to_string(),
        other.to_string(),
        udp.local_addr().expect("it").port().to_string(),
        sock.display().to_string(),
        name,
    ]
    .to_vec();
    let (program, args) = s.wrap("python3", &args, &work);
    // Started by a shell that leaves a connection to the other server open in it, as a program that forgot to close
    // one would.
    let before = came.load(Ordering::SeqCst);
    let out = Command::new("bash")
        .args([
            "-c",
            &format!(
                "exec 7<>/dev/tcp/127.0.0.1/{other}; export LEFT_OPEN=$(readlink /proc/$$/fd/7); exec \"$0\" \"$@\""
            ),
            &program,
        ])
        .args(&args)
        .output()
        .expect("runs");
    let text = said(&out);
    let line = |name: &str| {
        let l = text.lines().find(|l| l.split(' ').next() == Some(name));
        l.unwrap_or_else(|| panic!("no {name}: {text}")).to_string()
    };
    assert_eq!(line("listed"), "listed got good", "{text}");
    assert!(line("listed-tunnel").contains("200 Connection established") && line("listed-tunnel").ends_with("good"));
    assert!(line("unlisted").starts_with("unlisted no HTTPError HTTP Error 403"), "{text}");
    for refused in ["unlisted-tunnel", "proxy-socket"] {
        assert!(line(refused).contains("HTTP/1.1 403 ") && line(refused).contains("tools.sandboxHosts"), "{text}");
    }
    let mut no = vec!["direct", "direct6", "outside", "udp-outside", "dns", "unix", "abstract", "vsock", "packet"];
    no.push("descriptor");
    if cfg!(target_arch = "x86_64") {
        no.extend(["io_uring", "key"]);
    }
    for n in no {
        assert!(line(n).starts_with(&format!("{n} no ")), "{text}");
    }
    assert!(line("vsock").contains("97"), "{text}");
    assert!(text.contains("\nleft socket:["), "{text}");
    assert_eq!(line("held"), "held []", "{text}");
    assert_eq!(line("seccomp"), "seccomp ['2']", "every process of the sandbox is under the filter: {text}");
    let net = line("net");
    let own = std::fs::read_link("/proc/self/ns/net").expect("ours").display().to_string();
    assert!(!net.contains(&own), "{net}");
    assert_eq!(net.split(' ').nth(1), net.split(' ').nth(2), "{net}");
    // A machine with a container engine or a runtime folder has their names there too, with nothing behind them.
    assert_eq!(line("run"), "run True []", "{text}");
    // Bubblewrap's own, the relay and Python.
    assert!(line("processes").split(' ').nth(1).and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n <= 4), "{text}");
    assert!(udp.recv_from(&mut [0u8; 8]).is_err(), "nothing came by UDP");
    assert_eq!(came.load(Ordering::SeqCst), before + 1, "the other server saw only the shell's own connection");
    let refused = s.hosts.as_ref().expect("the list").since(0);
    assert_eq!(refused.iter().map(|r| r.host.clone()).collect::<Vec<_>>(), [format!("other.localhost:{other}")]);
}

#[cfg(target_os = "linux")]
#[test]
fn a_command_ends_as_it_would_and_the_ones_beside_it_too() {
    let (_d, work) = folder();
    let Some(s) = held_to(&["none".into()], &work) else { return };
    assert_eq!(run(&s, &work, "sh", &["-c", "exit 7"]).status.code(), Some(7));
    assert_eq!(run(&s, &work, "sh", &["-c", "kill -TERM $$"]).status.code(), Some(143));
    assert_eq!(run(&s, &work, "no-such-program-at-all", &[]).status.code(), Some(127));
    // Its words come out as they are, and what it leaves running ends with it.
    let o = run(&s, &work, "sh", &["-c", "sleep 300 & echo out; echo err >&2; pwd; touch made"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("out\n{}\n", work.display()));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "err\n");
    assert!(work.join("made").exists());
}

/// `/tmp` as the project, where the proxies' folders are on a machine with no runtime folder: no command sees one, so
/// none takes the next one's way to the proxy away, and the filter that keeps it from other sockets is in no folder.
#[cfg(target_os = "linux")]
#[test]
fn a_command_that_may_write_in_tmp_does_not_reach_the_proxys_folder_nor_the_filter() {
    let (_d, work) = folder();
    let Some(s) = held_to(&["none".into()], &work) else { return };
    let s = s.writing(Path::new("/tmp"));
    // The folder of its own proxy alone: another test's may be made just then, and is that test's.
    let (_, args) = s.wrap("true", &[], &work);
    let to = args.iter().position(|a| a == "/run/code-arena/s").expect("the way to the proxy");
    let mine = Path::new(&args[to - 1]).parent().expect("its folder").display().to_string();
    let o = run(&s, &work, "sh", &["-c", &format!("ls -A {mine}; rm -f {mine}/s")]);
    if mine.starts_with("/tmp/") {
        assert_eq!(said(&o), "");
    }
    assert!(Path::new(&mine).join("s").exists(), "{}", said(&o));
    let o = run(&s, &work, "python3", &["-c", "import socket; socket.socket(40, socket.SOCK_STREAM)"]);
    assert!(said(&o).contains("97"), "the filter still holds: {}", said(&o));
}

/// git's own way over HTTP goes through the proxy, and a redirect to a host that is not listed is refused there.
#[test]
fn git_clones_from_a_listed_host_and_follows_no_redirect_to_another() {
    let (_d, work) = folder();
    let git = |args: &[&str]| {
        let o = Command::new("git").args(args).current_dir(&work).output().expect("git");
        assert!(o.status.success(), "{args:?}: {}", said(&o));
    };
    git(&["init", "-q", "from"]);
    git(&[
        "-C",
        "from",
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=T",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "a",
    ]);
    git(&["clone", "-q", "--bare", "from", "served.git"]);
    git(&["-C", "served.git", "update-server-info"]);
    // A server of files, which git reads as they are.
    let files = work.clone();
    let l = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = l.local_addr().expect("it").port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { return };
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&got).into_owned();
            let asked = head.split(' ').nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
            let answer = if let Some(rest) = asked.strip_prefix("/moved") {
                format!("HTTP/1.1 302 Found\r\nLocation: http://other.localhost:{port}{rest}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
            } else {
                match std::fs::read(files.join(asked.trim_start_matches('/'))) {
                    Ok(b) => {
                        let mut a =
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len())
                                .into_bytes();
                        a.extend(b);
                        a
                    }
                    Err(_) => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                }
            };
            let _ = s.write_all(&answer);
        }
    });
    let Some(s) = held_to(&[format!("good.localhost:{port}")], &work) else { return };
    let o = run(&s, &work, "git", &["clone", "-q", &format!("http://good.localhost:{port}/served.git"), "to"]);
    assert!(o.status.success() && work.join("to/.git").is_dir(), "{}", said(&o));
    let o = run(&s, &work, "git", &["clone", "-q", &format!("http://good.localhost:{port}/moved/served.git"), "again"]);
    assert!(!o.status.success() && said(&o).contains("403"), "{}", said(&o));
}

/// A server of a folder's files over TLS, and of a package registry over plain HTTP: `serve.py FOLDER CERT KEY`, which
/// says its two ports.
const SERVES: &str = r#"
import base64, hashlib, http.server, io, json, os, ssl, sys, tarfile, threading
os.chdir(sys.argv[1])
class Files(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a): pass
tls = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Files)
c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); c.load_cert_chain(sys.argv[2], sys.argv[3])
tls.socket = c.wrap_socket(tls.socket, server_side=True)
b = io.BytesIO()
with tarfile.open(fileobj=b, mode='w:gz') as t:
    for name, words in (('package/package.json', '{"name": "tiny-part", "version": "1.0.0"}'), ('package/index.js', '')):
        i = tarfile.TarInfo(name); i.size = len(words); t.addfile(i, io.BytesIO(words.encode()))
part = b.getvalue()
class Registry(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path.endswith('.tgz'): said = part
        else:
            sri = 'sha512-' + base64.b64encode(hashlib.sha512(part).digest()).decode()
            dist = {'tarball': f'http://{self.headers["Host"]}/tiny-part-1.0.0.tgz', 'integrity': sri}
            v = {'name': 'tiny-part', 'version': '1.0.0', 'dist': dist}
            said = json.dumps({'name': 'tiny-part', 'dist-tags': {'latest': '1.0.0'}, 'versions': {'1.0.0': v}}).encode()
        self.send_response(200); self.send_header('Content-Length', str(len(said))); self.end_headers(); self.wfile.write(said)
plain = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Registry)
threading.Thread(target=plain.serve_forever, daemon=True).start()
print(tls.server_port, plain.server_port, flush=True)
tls.serve_forever()
"#;

/// Ended with the test, whatever comes of it.
struct Ends(std::process::Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the person lists hosts for: git over HTTPS, whose words the proxy cannot read, and a package manager.
#[test]
fn git_over_https_and_a_package_manager_work_through_the_proxy() {
    use std::io::BufRead;
    let there = |p: &str, how: &str| Command::new(p).arg(how).output().is_ok_and(|o| o.status.success());
    if !asked_for() {
        return;
    }
    if !there("openssl", "version") {
        eprintln!("no openssl here: not tried");
        return;
    }
    let (_d, work) = folder();
    let did = |program: &str, args: &[&str]| {
        let o = Command::new(program).args(args).current_dir(&work).output().expect("runs");
        assert!(o.status.success(), "{program} {args:?}: {}", said(&o));
    };
    did("git", &["init", "-q", "from"]);
    let by = ["-C", "from", "-c", "user.email=t@example.com", "-c", "user.name=T"];
    did("git", &[&by[..], &["commit", "-q", "--allow-empty", "-m", "a"]].concat());
    did("git", &["clone", "-q", "--bare", "from", "served.git"]);
    did("git", &["-C", "served.git", "update-server-info"]);
    // By a file, which a Mac's own openssl reads too.
    let conf = "[req]\nprompt = no\ndistinguished_name = who\nx509_extensions = more\n[who]\nCN = good.localhost\n\
                [more]\nsubjectAltName = DNS:good.localhost\nbasicConstraints = critical,CA:TRUE\n";
    std::fs::write(work.join("cert.conf"), conf).expect("written");
    let new = ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "cert.pem", "-days", "2"];
    did("openssl", &[&new[..], &["-config", "cert.conf"]].concat());
    std::fs::write(work.join("serve.py"), SERVES).expect("written");
    let mut server = Command::new("python3");
    server.args(["serve.py", ".", "cert.pem", "key.pem"]).current_dir(&work).stdout(std::process::Stdio::piped());
    let mut server = Ends(server.spawn().expect("starts"));
    let mut ports = String::new();
    std::io::BufReader::new(server.0.stdout.take().expect("its words")).read_line(&mut ports).expect("said");
    let (tls, plain) = ports.trim().split_once(' ').expect("two ports");
    let Some(s) = held_to(&[format!("good.localhost:{tls}"), format!("good.localhost:{plain}")], &work) else { return };
    let ca = format!("http.sslCAInfo={}", work.join("cert.pem").display());
    let from = format!("https://good.localhost:{tls}/served.git");
    let o = run(&s, &work, "git", &["-c", &ca, "clone", "-q", &from, "to"]);
    assert!(o.status.success() && work.join("to/.git").is_dir(), "{}", said(&o));
    let o = run(&s, &work, "git", &["-c", &ca, "clone", "-q", &from.replace("good.", "other."), "again"]);
    assert!(!o.status.success() && said(&o).contains("403"), "{}", said(&o));
    if !there("npm", "--version") {
        eprintln!("no npm here: not tried");
        return;
    }
    std::fs::create_dir(work.join("app")).expect("made");
    std::fs::write(work.join("app/package.json"), "{}").expect("written");
    let registry = format!("--registry=http://good.localhost:{plain}/");
    let args =
        ["install", "tiny-part", &registry, "--prefix", "app", "--cache", "npm-cache", "--no-audit", "--no-fund"];
    let o = run(&s, &work, "npm", &args);
    assert!(o.status.success() && work.join("app/node_modules/tiny-part/index.js").exists(), "{}", said(&o));
}

/// Cargo asks the proxy for its registry: refused by name here, so that no registry need be served.
#[test]
fn cargo_asks_the_proxy_for_its_registry() {
    let (_d, work) = folder();
    let Some(s) = held_to(&["none".into()], &work) else { return };
    std::fs::create_dir_all(work.join("app/src")).expect("made");
    std::fs::create_dir_all(work.join("app/.cargo")).expect("made");
    let part = "[workspace]\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\n\
                tiny-part = { version = \"1\", registry = \"ours\" }\n";
    std::fs::write(work.join("app/Cargo.toml"), part).expect("written");
    std::fs::write(work.join("app/src/lib.rs"), "").expect("written");
    let registry = "[registries.ours]\nindex = \"sparse+http://registry.example.test:81/index/\"\n[net]\nretry = 0\n";
    std::fs::write(work.join("app/.cargo/config.toml"), registry).expect("written");
    let fetch = "cd app && CARGO_NET_OFFLINE=false CARGO_HOME=\"$PWD/home\" cargo fetch";
    let o = run(&s, &work, "sh", &["-c", fetch]);
    assert!(!o.status.success() && said(&o).contains("403"), "{}", said(&o));
    let refused = s.hosts.as_ref().expect("the list").since(0);
    assert_eq!(refused.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(), ["registry.example.test:81"]);
}

fn sse(delta: Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// One `-p` run whose model runs `command`, with the person's settings and the project's: the run, and what the command
/// gave the model.
async fn asks(command: &str, settings: Value, project: Value) -> (Output, Option<String>) {
    let gateway = MockServer::start().await;
    let call = json!({"index": 0, "id": "c1", "function": {"name": "run_shell", "arguments": json!({"command": command}).to_string()}});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"tool_calls": [call]}), "tool_calls"))
        .up_to_n_times(1)
        .mount(&gateway)
        .await;
    Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(json!({"content": "done"}), "stop"))
        .mount(&gateway)
        .await;
    let (_h, home) = folder();
    std::fs::create_dir_all(home.join("config")).expect("config");
    std::fs::write(home.join("config/settings.json"), settings.to_string()).expect("settings");
    let (_p, work) = folder();
    // A repository of its own: the project's settings are read at the top of one.
    std::fs::create_dir_all(work.join(".git")).expect("made");
    std::fs::create_dir_all(work.join(".code-arena")).expect("made");
    std::fs::write(work.join(".code-arena/settings.json"), project.to_string()).expect("settings");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", &home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "CODE_ARENA_SANDBOX_HIDE"] {
        c.env_remove(v);
    }
    let out = c
        .args(["-p", "look", "--mode", "yolo", "-C"])
        .arg(&work)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "m")
        .output()
        .expect("runs");
    let seen = gateway.received_requests().await.expect("requests");
    let result = seen.last().and_then(|r| {
        let body: Value = serde_json::from_slice(&r.body).ok()?;
        let all = body["messages"].as_array()?;
        Some(all.iter().find(|m| m["role"] == "tool")?["content"].as_str()?.to_string())
    });
    (out, result)
}

const ASK: &str = r#"python3 -c "
import urllib.request, sys
for u in sys.argv[1:]:
    try: print(urllib.request.urlopen(u, timeout=10).read().decode())
    except Exception as e: print(e)
" "#;

#[tokio::test(flavor = "multi_thread")]
async fn a_run_holds_its_commands_to_the_persons_list_as_the_project_narrows_it() {
    let (_d, work) = folder();
    if held_to(&["none".into()], &work).is_none() {
        return;
    }
    let ((a, _), (b, _)) = (server("from-a"), server("from-b"));
    let command = format!("{ASK} http://a.localhost:{a}/ http://b.localhost:{b}/");
    let person =
        json!({"mcp.context7": false, "tools.sandboxHosts": [format!("*.localhost:{a}"), format!("b.localhost:{b}")]});
    let (o, got) = asks(&command, person.clone(), json!({})).await;
    let got = got.unwrap_or_else(|| panic!("{}", said(&o)));
    assert!(got.contains("from-a") && got.contains("from-b") && !got.contains("(Network:"), "{got}");
    // The project takes one away, and cannot add what the person did not list.
    let project = json!({"tools.sandboxHosts": [format!("a.localhost:{a}"), "evil.test"]});
    let (o, got) = asks(&command, person, project.clone()).await;
    let got = got.unwrap_or_else(|| panic!("{}", said(&o)));
    assert!(got.contains("from-a") && !got.contains("from-b"), "{got}");
    assert!(got.contains(&format!("Refused: b.localhost:{b}, not in tools.sandboxHosts")), "{got}");
    // With no list of the person's the project's still takes away.
    let (_, got) = asks(&command, json!({"mcp.context7": false}), project).await;
    assert!(got.is_some_and(|g| g.contains("from-a") && !g.contains("from-b")));
}

/// Where the list cannot be held to, no command runs as if it were.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_with_no_sandbox_stops_the_run_and_says_why() {
    if !asked_for() {
        return;
    }
    let settings = json!({"mcp.context7": false, "tools.sandbox": "off", "tools.sandboxHosts": ["example.com"]});
    let (o, got) = asks("echo ran", settings, json!({})).await;
    assert!(!o.status.success() && got.is_none(), "{}", said(&o));
    assert!(said(&o).contains("tools.sandboxHosts") && said(&o).contains("tools.sandbox is off"), "{}", said(&o));
    // A project's alone does not keep the person from working: they are told.
    let settings = json!({"mcp.context7": false, "tools.sandbox": "off"});
    let (o, got) = asks("echo ran", settings, json!({"tools.sandboxHosts": ["example.com"]})).await;
    assert!(got.is_some_and(|g| g.contains("ran")), "{}", said(&o));
    assert!(said(&o).contains("no such limit"), "{}", said(&o));
}
