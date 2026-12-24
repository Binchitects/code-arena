//! Commands with the network shut (`tools.sandboxNetwork` off), in a real sandbox: this computer's own services, whose
//! sockets no network namespace holds, are out of reach too, and so is each way round one that is known. Every server is
//! a stand-in of the test's.

#![cfg(target_os = "linux")]

use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard};

use ca_tools::hosts::found_no_network;
use ca_tools::sandbox::{Sandbox, find, output_of};

/// One test of this file at a time: a sandbox covers every socket it finds by its path, one of another test's too, and
/// cannot be made when that one goes just then.
static ONE: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sandbox of this machine writing in `work`; none where it cannot be made (which fails where one is required).
fn sandbox(network: bool, work: &Path) -> Option<Sandbox> {
    match find() {
        Ok(kind) => Some(Sandbox::new(kind, network, &[work.to_path_buf()], &[], None, &[], None)),
        Err(why) => {
            assert_ne!(
                std::env::var("SAFE_TESTS_REQUIRED").as_deref(),
                Ok("1"),
                "no sandbox where one is required: {why}"
            );
            eprintln!("not tried: {why}");
            None
        }
    }
}

/// Not in a temporary folder: the sandbox's `/tmp` is its own.
fn folder() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp");
    let real = std::fs::canonicalize(d.path()).expect("real");
    (d, real)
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

/// Each way tried, a line each: its name, and `got`, or `no` with why not.
const TRIES: &str = r#"
import ctypes, json, os, socket
told = json.load(open('told.json'))
libc = ctypes.CDLL(None, use_errno=True)
def tell(name, f):
    try:
        f()
        print(name, 'got', flush=True)
    except BaseException as e:
        print(name, 'no', getattr(e, 'errno', None), type(e).__name__, flush=True)
def unix(address):
    s = socket.socket(socket.AF_UNIX); s.settimeout(10); s.connect(address)
def syscall(n, *a):
    if libc.syscall(n, *a) < 0: raise OSError(ctypes.get_errno(), 'refused')
tell('loopback', lambda: socket.create_connection(('127.0.0.1', told['port']), 5))
tell('outside', lambda: socket.create_connection(('192.0.2.1', 443), 5))
tell('mine', lambda: unix(told['mine']))
tell('beside', lambda: unix(told['beside']))
tell('abstract', lambda: unix('\0' + told['abstract']))
tell('vsock', lambda: socket.socket(40, socket.SOCK_STREAM))
tell('packet', lambda: socket.socket(17, socket.SOCK_RAW))
tell('io_uring', lambda: syscall(told['io_uring_setup'], 1, ctypes.create_string_buffer(120)))
tell('key', lambda: syscall(told['request_key'], b'dns_resolver', b'example.com', b'', -3))
tell('descriptor', lambda: os.fstat(7))
print('seccomp', sorted({l.split()[1] for p in os.listdir('/proc') if p.isdigit() for l in open(f'/proc/{p}/status') if l.startswith('Seccomp:')}))
"#;

/// A Unix socket in a folder of the project, one beside it, an abstract one and one on the loopback, and the ways round
/// a network namespace: with the network on the first four answer, with it shut none does.
#[test]
fn a_shut_network_reaches_no_service_of_this_computer() {
    let _one = alone();
    let (_d, base) = folder();
    let (work, beside) = (base.join("work"), base.join("beside"));
    std::fs::create_dir(&work).expect("made");
    std::fs::create_dir(&beside).expect("made");
    let (Some(open), Some(shut)) = (sandbox(true, &work), sandbox(false, &work)) else { return };
    let tcp = TcpListener::bind("127.0.0.1:0").expect("a port");
    let name = format!("code-arena-shut-{}", std::process::id());
    let abstract_ = std::os::unix::net::SocketAddr::from_abstract_name(&name).expect("a name");
    let _listen = [
        UnixListener::bind(work.join("db.sock")).expect("bound"),
        UnixListener::bind(beside.join("app.sock")).expect("bound"),
        UnixListener::bind_addr(&abstract_).expect("bound"),
    ];
    let told = serde_json::json!({
        "port": tcp.local_addr().expect("it").port(),
        "mine": work.join("db.sock"),
        "beside": beside.join("app.sock"),
        "abstract": name,
        "io_uring_setup": nix::libc::SYS_io_uring_setup,
        "request_key": nix::libc::SYS_request_key,
    });
    std::fs::write(work.join("told.json"), told.to_string()).expect("written");
    std::fs::write(work.join("tries.py"), TRIES).expect("written");
    let tries = |s: &Sandbox| {
        let (program, args) = s.wrap("python3", &["tries.py".to_string()], &work);
        // Started by a shell that left a connection open in it.
        let left = format!("exec 7<>/dev/tcp/127.0.0.1/{}; exec \"$0\" \"$@\"", told["port"]);
        said(&Command::new("bash").args(["-c", &left, &program]).args(args).output().expect("runs"))
    };
    let line = |text: &str, name: &str| {
        let l = text.lines().find(|l| l.split(' ').next() == Some(name));
        l.unwrap_or_else(|| panic!("no {name}: {text}")).to_string()
    };
    let text = tries(&open);
    for n in ["loopback", "mine", "beside", "abstract", "descriptor"] {
        assert_eq!(line(&text, n), format!("{n} got"), "with the network the tries themselves work: {text}");
    }
    assert!(shut.closed(), "{:?}", shut.describe());
    let text = tries(&shut);
    let ways =
        ["loopback", "outside", "mine", "beside", "abstract", "vsock", "packet", "io_uring", "key", "descriptor"];
    for n in ways {
        assert!(line(&text, n).starts_with(&format!("{n} no ")), "{n}: {text}");
    }
    // By the filter, and not for a kernel that has none of it.
    let (no_call, no_kind) = (nix::libc::ENOSYS, nix::libc::EAFNOSUPPORT);
    for (n, why) in [("vsock", no_kind), ("packet", no_kind), ("io_uring", no_call), ("key", no_call)] {
        assert_eq!(line(&text, n).split(' ').nth(2), Some(why.to_string().as_str()), "{n}: {text}");
    }
    assert_eq!(line(&text, "seccomp"), "seccomp ['2']", "every process of the sandbox is under the filter: {text}");
}

/// Nothing of the host's `/run` is left that a command could use: a covered name is `/dev/null`.
#[test]
fn a_shut_network_has_a_run_of_its_own() {
    let _one = alone();
    let (_d, work) = folder();
    let Some(s) = sandbox(false, &work) else { return };
    let look = r#"
import os, stat
found = []
for folder, inner, names in os.walk('/run'):
    if folder == '/run':
        inner[:] = [d for d in inner if d not in ('current-system', 'opengl-driver', 'media')]
    for path in (os.path.join(folder, n) for n in names):
        of = os.lstat(path)
        if not (stat.S_ISCHR(of.st_mode) and of.st_rdev == os.makedev(1, 3)): found.append(path)
print('found', found)
"#;
    let o = run(&s, &work, "python3", &["-c", look]);
    assert_eq!(said(&o), "found []\n");
}

/// An ordinary command goes on as before: its words, its code, what it writes; and what is only read stays so.
#[test]
fn a_command_with_the_network_shut_runs_as_before() {
    let _one = alone();
    let (_d, work) = folder();
    let Some(mut s) = sandbox(false, &work) else { return };
    std::fs::create_dir(work.join("kept")).expect("made");
    s.read_only = vec![work.join("kept")];
    let line = "echo out; echo err >&2; echo x > made; (echo x > kept/no) 2>/dev/null || echo refused; exit 7";
    let o = run(&s, &work, "sh", &["-c", line]);
    assert_eq!((o.status.code(), said(&o)), (Some(7), "out\nrefused\nerr\n".to_string()));
    assert!(work.join("made").exists() && !work.join("kept/no").exists());
    // Its own loopback serves its own programs.
    let own = "import socket; l = socket.create_server(('127.0.0.1', 0)); socket.create_connection(l.getsockname(), 5); print('own')";
    assert_eq!(said(&run(&s, &work, "python3", &["-c", own])), "own\n");
}

/// What cargo and npm say with the network shut is known for what it is.
#[test]
fn a_package_manager_that_found_no_network_is_known_by_its_words() {
    let _one = alone();
    let (_d, work) = folder();
    let Some(s) = sandbox(false, &work) else { return };
    std::fs::create_dir_all(work.join("app/src")).expect("made");
    let part = "[workspace]\n[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\ntiny-part = \"1\"\n";
    std::fs::write(work.join("app/Cargo.toml"), part).expect("written");
    std::fs::write(work.join("app/src/lib.rs"), "").expect("written");
    let there = |p: &str| Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success());
    let tries = [
        ("cargo", "CARGO_NET_OFFLINE=false CARGO_NET_RETRY=0 CARGO_HOME=\"$PWD/home\" cargo fetch"),
        ("npm", "npm view tiny-part --cache \"$PWD/npm\" --fetch-retries=0 --update-notifier=false"),
        ("curl", "curl -sS https://example.com/"),
        // Not of the repository this one is built in, which may lie where no one can read it.
        ("git", "GIT_CEILING_DIRECTORIES=\"$(dirname \"$PWD\")\" git ls-remote https://example.com/a.git"),
    ];
    for (program, line) in tries {
        if !there(program) {
            eprintln!("no {program} here: not tried");
            continue;
        }
        let o = run(&s, &work, "sh", &["-c", &format!("cd app && {line}")]);
        assert!(!o.status.success() && found_no_network(&said(&o)), "{program}: {}", said(&o));
        eprintln!("{program}: {}", said(&o));
    }
}

/// Who reaches a container engine controls the computer: its socket is out of reach with the network on too, wherever it
/// lies, while a database's or a server's beside it answers. With the network shut neither does. No engine is asked: the
/// sockets are the test's.
#[test]
fn a_container_engines_socket_is_out_of_reach_and_another_beside_it_answers() {
    let _one = alone();
    let (_d, base) = folder();
    let work = base.join("work");
    for f in ["work/engine", "work/other", "beside", "beside/lxd"] {
        std::fs::create_dir_all(base.join(f)).expect("made");
    }
    let engines = ["work/engine/docker.sock", "beside/podman-api.sock", "beside/lxd/unix.socket"];
    let others = ["work/other/app.sock", "beside/db.sock"];
    let listen: Vec<UnixListener> =
        engines.iter().chain(&others).map(|p| UnixListener::bind(base.join(p)).expect("bound")).collect();
    let tries = r#"
import os, socket, sys
for p in sys.argv[1:]:
    # By a name relative to the folder: a socket's path may have about a hundred bytes.
    os.chdir(os.path.dirname(p))
    try:
        socket.socket(socket.AF_UNIX).connect(os.path.basename(p))
        print('got', flush=True)
    except OSError as e:
        print('no', flush=True)
"#;
    let paths: Vec<String> = engines.iter().chain(&others).map(|p| base.join(p).display().to_string()).collect();
    let args: Vec<&str> = ["-c", tries].into_iter().chain(paths.iter().map(String::as_str)).collect();
    // Without one each answers.
    let free = Command::new("python3").args(&args).output().expect("runs");
    assert_eq!(said(&free).split_whitespace().collect::<Vec<_>>(), ["got"; 5]);
    for (network, right) in [(true, ["no", "no", "no", "got", "got"]), (false, ["no"; 5])] {
        let Some(s) = sandbox(network, &work) else { return };
        let o = run(&s, &work, "python3", &args);
        assert_eq!(said(&o).split_whitespace().collect::<Vec<_>>(), right, "network {network}: {}", said(&o));
    }
    drop(listen);
}
