//! This program inside a command's sandbox (Linux): it listens on the sandbox's own loopback, where programs look for a
//! proxy, and passes each connection on to the socket of ours that was bound in; then it starts the command and ends
//! as that does. It decides nothing: a command that goes to the socket itself finds the same proxy.

use std::ffi::OsString;

/// The first argument that makes this program the relay.
pub const RELAY: &str = "--sandbox-relay";

/// Runs `SOCKET PORT PROGRAM ARGS…`, and gives the code to end with.
#[cfg(target_os = "linux")]
pub fn relay(args: &[OsString]) -> i32 {
    let [socket, port, program, rest @ ..] = args else {
        eprintln!("code-arena: {RELAY} is run by Code Arena itself");
        return 2;
    };
    // What this process was started with open, and the command is not to have: all but its input and output.
    let open: Vec<i32> = std::fs::read_dir("/proc/self/fd")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|n| *n > 2)
        .collect();
    for n in open {
        // The listing's own is closed already.
        let _ = nix::unistd::close(n);
    }
    let Some(port) = port.to_str().and_then(|p| p.parse::<u16>().ok()) else { return 2 };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("code-arena: the way to the network could not be made: {e}");
            return 126;
        }
    };
    let code = rt.block_on(async {
        let door = match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await {
            Ok(d) => d,
            Err(e) => {
                eprintln!("code-arena: the way to the network could not be made: {e}");
                return 126;
            }
        };
        let mut child = match tokio::process::Command::new(program).args(rest).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{} could not start: {e}", program.display());
                return if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            }
        };
        tokio::select! {
            ended = child.wait() => {
                use std::os::unix::process::ExitStatusExt;
                ended.ok().and_then(|s| s.code().or_else(|| s.signal().map(|n| 128 + n))).unwrap_or(1)
            }
            () = pass(door, socket) => 126,
        }
    });
    rt.shutdown_background();
    code
}

/// Passes every connection on.
#[cfg(target_os = "linux")]
async fn pass(door: tokio::net::TcpListener, socket: &OsString) {
    loop {
        let Ok((mut from, _)) = door.accept().await else {
            // No descriptor is left for now.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            continue;
        };
        let _ = from.set_nodelay(true);
        let socket = socket.clone();
        tokio::spawn(async move {
            if let Ok(mut to) = tokio::net::UnixStream::connect(&socket).await {
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            }
        });
    }
}

/// There is no sandbox to be in.
#[cfg(not(target_os = "linux"))]
pub fn relay(_: &[OsString]) -> i32 {
    eprintln!("code-arena: {RELAY} is Linux's alone");
    2
}
