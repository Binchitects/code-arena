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
tell('bluetooth', lambda: socket.socket(31, socket.SOCK_RAW, 1))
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
        // Started by a shell that left a connection open in it.
        let left = format!("exec 7<>/dev/tcp/127.0.0.1/{}; exec \"$0\" \"$@\"", told["port"]);
        let made = || {
            let (program, args) = s.wrap("python3", &["tries.py".to_string()], &work);
            let mut c = Command::new("bash");
            c.args(["-c", &left, &program]).args(args);
            c
        };
        // A socket of this computer's may go just then.
        said(&output_of(made).expect("runs"))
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
    let ways = [
        "loopback",
        "outside",
        "mine",
        "beside",
        "abstract",
        "vsock",
        "packet",
        "bluetooth",
        "io_uring",
        "key",
        "descriptor",
    ];
    for n in ways {
        assert!(line(&text, n).starts_with(&format!("{n} no ")), "{n}: {text}");
    }
    // By the filter, and not for a kernel that has none of it.
    let (no_call, no_kind) = (nix::libc::ENOSYS, nix::libc::EAFNOSUPPORT);
    for (n, why) in
        [("vsock", no_kind), ("packet", no_kind), ("bluetooth", no_kind), ("io_uring", no_call), ("key", no_call)]
    {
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

fn sse(delta: serde_json::Value, finish: &str) -> wiremock::ResponseTemplate {
    let event = serde_json::json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    wiremock::ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// One `-p` run of this program in `work`, whose stand-in model runs `command` `times` times, with the person's
/// settings and more variables: the run, and what each command gave the model.
async fn asks(
    command: &str,
    times: u64,
    settings: serde_json::Value,
    variables: &[(&str, String)],
    work: &Path,
) -> (Output, Vec<String>) {
    use wiremock::matchers::path;
    let gateway = wiremock::MockServer::start().await;
    let arguments = serde_json::json!({"command": command}).to_string();
    let call = serde_json::json!({"index": 0, "id": "c1", "function": {"name": "run_shell", "arguments": arguments}});
    wiremock::Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(serde_json::json!({"tool_calls": [call]}), "tool_calls"))
        .up_to_n_times(times)
        .mount(&gateway)
        .await;
    wiremock::Mock::given(path("/v1/chat/completions"))
        .respond_with(sse(serde_json::json!({"content": "done"}), "stop"))
        .mount(&gateway)
        .await;
    let (_h, home) = folder();
    std::fs::create_dir_all(home.join("config")).expect("config");
    std::fs::write(home.join("config/settings.json"), settings.to_string()).expect("settings");
    // A repository of its own: the project's settings are read at the top of one.
    std::fs::create_dir_all(work.join(".git")).expect("made");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", &home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "CODE_ARENA_SANDBOX_HIDE", "DOCKER_HOST", "CONTAINER_HOST"] {
        c.env_remove(v);
    }
    c.envs(variables.iter().map(|(n, v)| (n, v)));
    let out = c
        .args(["-p", "look", "--mode", "yolo", "-C"])
        .arg(work)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "m")
        .output()
        .expect("runs");
    let seen = gateway.received_requests().await.expect("requests");
    let results = seen.last().and_then(|r| {
        let body: serde_json::Value = serde_json::from_slice(&r.body).ok()?;
        let all = body["messages"].as_array()?;
        let results = all.iter().filter(|m| m["role"] == "tool");
        Some(results.filter_map(|m| m["content"].as_str().map(str::to_string)).collect())
    });
    (out, results.unwrap_or_default())
}

/// Each socket named tried from its own folder, a word each: `got` or `no`.
const CONNECTS: &str = r#"python3 -c "
import os, socket, sys
for p in sys.argv[1:]:
    os.chdir(os.path.dirname(p))
    try:
        socket.socket(socket.AF_UNIX).connect(os.path.basename(p))
        print('got')
    except OSError:
        print('no')
" "#;

/// The program itself, with a stand-in for the model: the socket that `DOCKER_HOST` or `CONTAINER_HOST` names is out
/// of its commands' reach whatever its name, with the network left on; with the network shut so is every other.
#[test]
fn a_run_keeps_its_commands_from_the_engine_its_variables_name_and_with_the_network_shut_from_every_socket() {
    let _one = alone();
    tokio::runtime::Runtime::new().expect("a runtime").block_on(the_runs());
}

async fn the_runs() {
    let (_d, base) = folder();
    let work = base.join("work");
    if sandbox(true, &work).is_none() {
        return;
    }
    for f in ["work", "beside"] {
        std::fs::create_dir_all(base.join(f)).expect("made");
    }
    let names = ["beside/api", "beside/other", "beside/db.sock", "work/app.sock"];
    let _listen: Vec<UnixListener> = names.iter().map(|p| UnixListener::bind(base.join(p)).expect("bound")).collect();
    let paths: Vec<String> = names.iter().map(|p| base.join(p).display().to_string()).collect();
    let command = format!("{CONNECTS} {}", paths.join(" "));
    let on = serde_json::json!({"mcp.context7": false, "tools.sandbox": "on"});
    let named = [("DOCKER_HOST", format!("unix://{}", paths[0])), ("CONTAINER_HOST", format!("unix://{}", paths[1]))];
    let words = |r: &[String]| r.first().map(|r| r.split_whitespace().skip(3).map(str::to_string).collect::<Vec<_>>());
    let (o, got) = asks(&command, 1, on.clone(), &[], &work).await;
    assert_eq!(words(&got).unwrap_or_default(), ["got"; 4], "none is named: {} {got:?}", said(&o));
    let (o, got) = asks(&command, 1, on, &named, &work).await;
    assert_eq!(words(&got).unwrap_or_default(), ["no", "no", "got", "got"], "{} {got:?}", said(&o));
    let shut = serde_json::json!({"mcp.context7": false, "tools.sandbox": "on", "tools.sandboxNetwork": false});
    let (o, got) = asks(&command, 1, shut, &[], &work).await;
    assert_eq!(words(&got).unwrap_or_default(), ["no"; 4], "{} {got:?}", said(&o));
}
