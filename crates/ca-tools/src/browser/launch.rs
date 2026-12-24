//! Chrome started for the tools: a profile of Code Arena's own (never the person's), signed out, without its first
//! run, sync, extensions or reports home, headless unless the person wants to see it. On Unix its DevTools are a
//! pair of pipes only this program holds (`--remote-debugging-pipe`, its descriptors 3 and 4): no port listens, so
//! neither a command in the sandbox nor another program here can drive it. On Windows its DevTools port is chosen by
//! Chrome itself (`--remote-debugging-port=0`) and read from the `DevToolsActivePort` file it writes in the profile.
//! Dropped, it is killed, with every process it started; on Linux it also ends with this program however that ends
//! (killed, a panic, a closed terminal), and a Chrome an earlier run left on the profile is ended before another
//! starts there (the profile's [`OWNER`] file says whose it is).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Config;

/// How long Chrome has to answer once started.
const START_LIMIT: Duration = Duration::from_secs(90);

/// How Code Arena speaks to the browser's DevTools, which no other program reaches (Unix).
#[cfg(unix)]
const DEVTOOLS: &str = "--remote-debugging-pipe";
/// How Code Arena speaks to the browser's DevTools: a port on this machine, Chrome's choice (Windows, where a pipe
/// is given as handles Code Arena does not pass).
#[cfg(not(unix))]
const DEVTOOLS: &str = "--remote-debugging-port=0";

/// Whether a flag of the person's would open the DevTools another way (a port, an address other programs reach):
/// left out, since the browser runs as the person outside the commands' sandbox. Chromium takes a switch after
/// `--` or `-` (and `/` on Windows), in any case.
fn opens_devtools(flag: &str) -> bool {
    let name = flag.trim();
    let name = name
        .strip_prefix("--")
        .or_else(|| name.strip_prefix('-'))
        .or_else(|| name.strip_prefix('/').filter(|_| cfg!(windows)))
        .unwrap_or("");
    name.get(.."remote-debugging-".len()).is_some_and(|n| n.eq_ignore_ascii_case("remote-debugging-"))
}

/// The flags every launch has, besides the profile, the port and headless.
pub const FLAGS: &[&str] = &[
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--disable-extensions",
    "--disable-component-extensions-with-background-pages",
    "--disable-default-apps",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-domain-reliability",
    "--disable-client-side-phishing-detection",
    "--disable-breakpad",
    "--disable-crash-reporter",
    "--metrics-recording-only",
    "--no-pings",
    "--no-service-autorun",
    "--disable-features=Translate,OptimizationHints,MediaRouter,AutofillServerCommunication,CertificateTransparencyComponentUpdater",
    "--password-store=basic",
    "--use-mock-keychain",
    "--mute-audio",
];

/// The command line Chrome is started with: the flags, the person's own after them (but those that would open its
/// DevTools another way), then the first page.
pub fn args(config: &Config) -> Vec<String> {
    let mut a = vec![format!("--user-data-dir={}", config.profile.display()), DEVTOOLS.to_string()];
    if config.headless {
        // A laptop's window: headless Chrome's own is 800 × 600.
        a.extend(["--headless=new".to_string(), "--window-size=1280,800".to_string()]);
    }
    a.extend(FLAGS.iter().map(|f| f.to_string()));
    a.extend(config.args.iter().filter(|f| !opens_devtools(f.trim())).cloned());
    a.push("about:blank".into());
    a
}

/// What `DevToolsActivePort` says: the port, and the browser's own path on it.
pub fn active_port(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let path = lines.next()?.trim();
    path.starts_with('/').then(|| (port, path.to_string()))
}

/// The Chromes this program started and that still run, by their process ids (their groups' too): what
/// [`kill_all`] ends.
static STARTED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

fn started() -> std::sync::MutexGuard<'static, Vec<u32>> {
    STARTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends every Chrome this program started, with its helpers: for a way out of the program that drops nothing
/// (`std::process::exit`), which would leave them running in their own process groups.
pub fn kill_all() {
    for pid in started().drain(..) {
        kill(pid);
    }
}

fn kill(pid: u32) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(pid) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
    // Windows has no process groups to signal: the process and the tree it started are ended by taskkill.
    #[cfg(windows)]
    let _ = quiet("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

/// A Windows program run without a console window of its own.
#[cfg(windows)]
fn quiet(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = std::process::Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW).stdin(std::process::Stdio::null());
    c
}

/// A Windows process's command line, as the system has it (none: no such process, or it could not be read).
#[cfg(windows)]
fn command_line(pid: u32) -> Option<String> {
    let query = format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine");
    let out = quiet("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &query]).output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !line.is_empty()).then_some(line)
}

/// The file in the profile that says which Code Arena (its process id) runs which Chrome there, while it does.
pub const OWNER: &str = "code-arena-owner";

/// Whether a process of this id runs.
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    !matches!(nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None), Err(nix::errno::Errno::ESRCH))
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    let filter = format!("PID eq {pid}");
    quiet("tasklist")
        .args(["/FI", &filter, "/NH", "/FO", "CSV"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
}

/// Whether the process of this id is a browser on this profile (an id may be another program's by now).
#[cfg(windows)]
fn runs_on(pid: u32, profile: &Path) -> bool {
    let flag = format!("--user-data-dir={}", profile.display());
    command_line(pid).is_some_and(|l| l.contains(&flag))
}

#[cfg(unix)]
fn runs_on(pid: u32, profile: &Path) -> bool {
    let flag = format!("--user-data-dir={}", profile.display());
    if cfg!(target_os = "linux") {
        let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) else { return false };
        return line.split(|b| *b == 0).any(|a| a == flag.as_bytes());
    }
    std::process::Command::new("ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&flag))
}

/// What an earlier run left on the profile, before a browser starts there: a Chrome whose Code Arena is gone (it
/// outlived it in its process group, or on Windows a way out that ended nothing) is ended; one another running Code
/// Arena has is said, and none is started.
#[cfg(any(unix, windows))]
async fn left_over(profile: &Path) -> Result<(), String> {
    let file = profile.join(OWNER);
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(()) };
    let ids: Vec<u32> = text.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    if let [owner, chrome] = ids[..]
        && alive(chrome)
        && runs_on(chrome, profile)
    {
        if owner != std::process::id() && alive(owner) {
            return Err(format!(
                "Another Code Arena (process {owner}) has this folder's browser open (Chrome, process {chrome}, on \
                 its profile {}): close that one, or use the browser there.",
                profile.display()
            ));
        }
        kill(chrome);
        let began = Instant::now();
        while alive(chrome) && runs_on(chrome, profile) && began.elapsed() < START_LIMIT {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let _ = std::fs::remove_file(&file);
    Ok(())
}

/// A program started, killed when its handle is dropped. On Linux it is started by one thread that lives as long as
/// this program: one asked to end with its parent (`ca_pty::end_with_parent`) ends when the thread that started it
/// ends, and a runtime's worker thread may end long before the program does (one that blocks hands its work on and
/// retires).
async fn spawn(cmd: std::process::Command) -> std::io::Result<tokio::process::Child> {
    #[cfg(target_os = "linux")]
    {
        type Started = tokio::sync::oneshot::Sender<std::io::Result<tokio::process::Child>>;
        type Job = (std::process::Command, tokio::runtime::Handle, Started);
        static STARTER: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Job>>> = std::sync::OnceLock::new();
        let starter = STARTER.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Job>();
            let thread = std::thread::Builder::new().name("browser-starter".into()).spawn(move || {
                for (cmd, runtime, started) in rx {
                    // The child is the runtime's that asked: it is reaped and waited for there.
                    let _in = runtime.enter();
                    let mut cmd = tokio::process::Command::from(cmd);
                    cmd.kill_on_drop(true);
                    let _ = started.send(cmd.spawn());
                }
            });
            thread.ok().map(|_| tx)
        });
        if let Some(starter) = starter.as_ref() {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let job = (cmd, tokio::runtime::Handle::current(), tx);
            return match starter.send(job) {
                Ok(()) => rx.await.unwrap_or_else(|_| Err(std::io::Error::other("the starter thread is gone"))),
                Err(std::sync::mpsc::SendError((cmd, _, _))) => direct(cmd),
            };
        }
    }
    direct(cmd)
}

/// A program started from this thread, killed when its handle is dropped.
fn direct(cmd: std::process::Command) -> std::io::Result<tokio::process::Child> {
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.kill_on_drop(true);
    cmd.spawn()
}

/// A Chrome this program started.
pub struct Chrome {
    child: tokio::process::Child,
    /// Its process id while it runs (its group's too).
    pid: Option<u32>,
    /// The connection to its DevTools over the pipe it was given, until it is taken (Unix).
    #[cfg(unix)]
    cdp: Option<super::Cdp>,
    /// Its DevTools' WebSocket address (Windows).
    #[cfg(not(unix))]
    ws: String,
    pub program: PathBuf,
    /// Its profile, where [`OWNER`] names it while it runs.
    profile: PathBuf,
}

impl Chrome {
    /// Starts it, and waits for its DevTools to answer.
    pub async fn start(program: &Path, config: &Config) -> Result<Chrome, String> {
        std::fs::create_dir_all(&config.profile)
            .map_err(|e| format!("the browser's profile {} could not be made: {e}", config.profile.display()))?;
        #[cfg(any(unix, windows))]
        left_over(&config.profile).await?;
        // A port file left by an earlier run would name a port nobody listens on any more.
        let file = config.profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&file);
        let mut std_cmd = std::process::Command::new(program);
        std_cmd
            .args(args(config))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        // Its own process group, so that its helpers go with it; and ended with this program, which no signal to
        // this program's group would do (Linux).
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut std_cmd, 0);
        ca_pty::end_with_parent(&mut std_cmd);
        // Its DevTools: it reads the commands from its 3 and writes its answers to its 4. Every end is closed on exec
        // in any other program this one starts, made so with the pipe on Linux (`pipe2`); on macOS, which has no
        // `pipe2`, std makes it so just after, and a program another thread starts in that instant holds the ends.
        // Its two are closed here once it has them, so its end is seen.
        #[cfg(unix)]
        let (cdp, its_ends) = {
            use std::os::fd::AsRawFd;
            let pipe = || std::io::pipe().map_err(|e| format!("the browser's pipe could not be made: {e}"));
            let ((it_reads, we_write), (we_read, it_writes)) = (pipe()?, pipe()?);
            ca_pty::fds_3_and_4(&mut std_cmd, it_reads.as_raw_fd(), it_writes.as_raw_fd());
            (super::Cdp::over_pipe(we_read, we_write), (it_reads, it_writes))
        };
        let mut child = spawn(std_cmd).await.map_err(|e| format!("{} could not be started: {e}", program.display()))?;
        #[cfg(unix)]
        drop(its_ends);
        started().extend(child.id());
        let stderr = child.stderr.take();
        // Held from here, so that a start that fails ends it too.
        let pid = child.id();
        let mut chrome = Chrome {
            child,
            pid,
            #[cfg(unix)]
            cdp: None,
            #[cfg(not(unix))]
            ws: String::new(),
            program: program.to_path_buf(),
            profile: config.profile.clone(),
        };
        // What it says on stderr, kept for when it does not start (its last lines say why).
        let said = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(mut e) = stderr {
            let said = said.clone();
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut buf = [0u8; 4096];
                while let Ok(n) = e.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut s = said.lock().unwrap_or_else(|e| e.into_inner());
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if s.len() > 16_000 {
                        let cut = s.len() - 8_000;
                        let at = (cut..s.len()).find(|i| s.is_char_boundary(*i)).unwrap_or(s.len());
                        s.replace_range(..at, "");
                    }
                }
            });
        }
        let said_so = || said.lock().unwrap_or_else(|e| e.into_inner()).clone();
        #[cfg(unix)]
        {
            let _ = &file;
            match cdp.call(None, "Browser.getVersion", serde_json::json!({}), START_LIMIT).await {
                Ok(_) => {
                    chrome.cdp = Some(cdp);
                    chrome.own();
                    Ok(chrome)
                }
                Err(e) => {
                    // Gone (its pipe closed with it), or it did not answer.
                    let ended = tokio::time::timeout(Duration::from_secs(5), chrome.child.wait()).await;
                    let what = match ended {
                        Ok(Ok(status)) => {
                            // Gone, and its id may be another's soon: not ended again.
                            if let Some(pid) = chrome.pid.take() {
                                started().retain(|p| *p != pid);
                            }
                            format!("it ended ({status})")
                        }
                        _ => format!("its DevTools did not answer within {}s ({e})", START_LIMIT.as_secs()),
                    };
                    Err(why_not(program, &config.profile, &what, &said_so()))
                }
            }
        }
        #[cfg(not(unix))]
        {
            let began = Instant::now();
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            loop {
                tick.tick().await;
                if let Some((port, path)) = std::fs::read_to_string(&file).ok().as_deref().and_then(active_port) {
                    chrome.ws = format!("ws://127.0.0.1:{port}{path}");
                    chrome.own();
                    return Ok(chrome);
                }
                if let Ok(Some(status)) = chrome.child.try_wait() {
                    // Gone, and its id may be another's soon: not ended again.
                    if let Some(pid) = chrome.pid.take() {
                        started().retain(|p| *p != pid);
                    }
                    return Err(why_not(program, &config.profile, &format!("it ended ({status})"), &said_so()));
                }
                if began.elapsed() > START_LIMIT {
                    return Err(why_not(
                        program,
                        &config.profile,
                        &format!("it did not say its DevTools port within {}s", START_LIMIT.as_secs()),
                        &said_so(),
                    ));
                }
            }
        }
    }

    /// The profile names this program and the browser as running there.
    fn own(&self) {
        if let Some(pid) = self.pid {
            let _ = std::fs::write(self.profile.join(OWNER), format!("{} {pid}\n", std::process::id()));
        }
    }

    /// The connection to its DevTools (taken once: the pipe's on Unix, made to its port elsewhere).
    pub async fn connection(&mut self, limit: Duration) -> Result<super::Cdp, String> {
        #[cfg(unix)]
        {
            let _ = limit;
            self.cdp.take().ok_or_else(|| "the browser's DevTools were taken already".to_string())
        }
        #[cfg(not(unix))]
        {
            super::Cdp::connect(&self.ws, limit).await
        }
    }
}

impl Chrome {
    /// Ended, with its helpers, and waited for.
    pub async fn end(mut self) {
        self.forget();
        let _ = self.child.kill().await;
    }

    /// Its process group killed, and it no longer named as running.
    fn forget(&mut self) {
        if let Some(pid) = self.pid.take() {
            started().retain(|p| *p != pid);
            kill(pid);
            let file = self.profile.join(OWNER);
            let ours = std::fs::read_to_string(&file)
                .is_ok_and(|t| t.split_whitespace().nth(1).and_then(|w| w.parse().ok()) == Some(pid));
            if ours {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

fn why_not(program: &Path, profile: &Path, what: &str, said: &str) -> String {
    let tail: Vec<&str> = said.lines().rev().filter(|l| !l.trim().is_empty()).take(4).collect();
    let mut s = format!("The browser {} did not start: {what}.", program.display());
    if said.contains("ProcessSingleton") || said.contains("profile appears to be in use") {
        s.push_str(&format!(" Another Chrome uses its profile {}: close that one.", profile.display()));
    }
    if said.contains("No usable sandbox") {
        s.push_str(" Chrome finds no sandbox here (in a container): add --no-sandbox to browser.args.");
    }
    if !tail.is_empty() {
        s.push_str(" It said: ");
        s.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join(" | "));
    }
    s
}

impl Drop for Chrome {
    fn drop(&mut self) {
        self.forget();
        let _ = self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(headless: bool) -> Config {
        Config {
            executable: None,
            headless,
            args: vec!["--no-sandbox".into()],
            profile: PathBuf::from("/data/browser/app-1"),
            enabled: true,
        }
    }

    #[test]
    fn the_command_line_has_its_own_profile_its_devtools_and_headless_by_default() {
        let a = args(&config(true));
        assert_eq!(a[0], "--user-data-dir=/data/browser/app-1");
        // A pipe on Unix: no port another program reaches.
        assert_eq!(a[1], if cfg!(unix) { "--remote-debugging-pipe" } else { "--remote-debugging-port=0" });
        // The person's flags that would open the DevTools another way are left out.
        let mut c = config(true);
        c.args = ["--remote-debugging-port=9222", "--remote-debugging-address=0.0.0.0", "--lang=fr"]
            .map(String::from)
            .to_vec();
        let theirs = args(&c);
        assert_eq!(theirs.iter().filter(|f| opens_devtools(f)).collect::<Vec<_>>(), [&a[1]]);
        assert!(theirs.contains(&"--lang=fr".to_string()));
        // However the switch is written: one dash, another case, and a slash on Windows.
        for f in ["-remote-debugging-port=9222", "--Remote-Debugging-Port=9222", " -remote-debugging-pipe"] {
            assert!(opens_devtools(f), "{f}");
        }
        assert_eq!(opens_devtools("/remote-debugging-port=9222"), cfg!(windows));
        for f in ["--lang=fr", "remote-debugging-port=1", "--remote-debugging", "--no-remote-debugging-port"] {
            assert!(!opens_devtools(f), "{f}");
        }
        c.args = ["-remote-debugging-port=9222", "--REMOTE-DEBUGGING-ADDRESS=0.0.0.0"].map(String::from).to_vec();
        assert_eq!(args(&c).iter().filter(|f| opens_devtools(f)).collect::<Vec<_>>(), [&a[1]]);
        assert!(a.contains(&"--headless=new".to_string()));
        for f in ["--no-first-run", "--disable-sync", "--disable-extensions", "--metrics-recording-only"] {
            assert!(a.contains(&f.to_string()), "{f}");
        }
        // The person's own flags come after the defaults, and the first page last.
        let own = a.iter().position(|x| x == "--no-sandbox").expect("own");
        assert!(own > a.iter().position(|x| x == "--mute-audio").expect("default"));
        assert_eq!(a.last().map(String::as_str), Some("about:blank"));
        assert!(!args(&config(false)).iter().any(|x| x.starts_with("--headless")));
    }

    #[test]
    fn the_port_file_is_read() {
        assert_eq!(active_port("40123\n/devtools/browser/abc\n"), Some((40123, "/devtools/browser/abc".into())));
        assert_eq!(active_port("40123\n"), None);
        assert_eq!(active_port("x\n/devtools"), None);
    }

    /// How the stand-ins for Chrome answer the first call on its DevTools pipe: once it has come (descriptor 3), on
    /// descriptor 4.
    #[cfg(unix)]
    const ANSWERS: &str = r#"head -c 1 <&3 >/dev/null; printf '{"id":1,"result":{"product":"Stand-in"}}\000' >&4"#;

    /// A stand-in for Chrome: it says its arguments, answers on its DevTools pipe, and waits.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_started_browser_answers_on_its_pipe_listens_on_no_port_and_is_killed_when_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().expect("temp");
        use std::io::Read;
        let (program, said, fifo) = (d.path().join("chrome"), d.path().join("args"), d.path().join("alive"));
        // It holds the FIFO open for writing once it has answered: the FIFO's reader sees its end only when every
        // process that held it is gone, so when the browser is killed.
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{ANSWERS}\nexec 5>'{}'\nexec sleep 600\n",
            said.display(),
            fifo.display()
        );
        // Written by a shell of its own: a file this process held open for writing is busy in a child another
        // test forks meanwhile.
        let wrote = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$2" > "$1" && mkfifo "$3""#, "sh"])
            .arg(&program)
            .arg(&script)
            .arg(&fifo)
            .status()
            .expect("sh");
        assert!(wrote.success());
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let mut c = config(true);
        c.profile = d.path().join("profile");
        // A port file from an earlier run is not read, and none is written.
        std::fs::create_dir_all(&c.profile).expect("dir");
        std::fs::write(c.profile.join("DevToolsActivePort"), "1\n/devtools/browser/old\n").expect("old");
        let mut chrome = Chrome::start(&program, &c).await.expect("start");
        assert!(chrome.connection(Duration::from_secs(1)).await.is_ok());
        assert!(!c.profile.join("DevToolsActivePort").exists());
        let args = std::fs::read_to_string(&said).expect("args");
        assert!(args.contains("--remote-debugging-pipe\n") && args.contains("--headless=new"), "{args}");
        assert!(!args.contains("--remote-debugging-port"), "{args}");
        // Opened once the stand-in holds it (an open for reading waits for a writer).
        let mut alive = std::fs::File::open(&fifo).expect("fifo");
        drop(chrome);
        let ended = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::task::spawn_blocking(move || alive.read_to_end(&mut Vec::new())),
        )
        .await;
        assert!(matches!(ended, Ok(Ok(Ok(0)))), "the browser outlived its handle: {ended:?}");
    }

    /// A stand-in for Chrome in `dir` (`chrome`), as the test above has it: it answers on its pipe, then holds the
    /// FIFO `alive` open for writing until it is killed (and writes `holding` once it does).
    #[cfg(unix)]
    fn stand_in(dir: &Path) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let (program, fifo) = (dir.join("chrome"), dir.join("alive"));
        let script = format!(
            "#!/bin/sh\n{ANSWERS}\nexec 5>'{}'\n: > '{}'\nexec sleep 600\n",
            fifo.display(),
            dir.join("holding").display()
        );
        let wrote = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$2" > "$1" && mkfifo "$3""#, "sh"])
            .arg(&program)
            .arg(&script)
            .arg(&fifo)
            .status()
            .expect("sh");
        assert!(wrote.success());
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
        (program, fifo)
    }

    /// Whether whatever holds the FIFO for writing is gone within 20 s (its reader sees the end).
    #[cfg(unix)]
    async fn gone(alive: std::fs::File) -> bool {
        use std::io::Read;
        let mut alive = alive;
        let ended = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::task::spawn_blocking(move || alive.read_to_end(&mut Vec::new())),
        )
        .await;
        matches!(ended, Ok(Ok(Ok(0))))
    }

    /// A process that ran and ended: its id names nothing.
    #[cfg(unix)]
    fn ended_id() -> u32 {
        let mut c = std::process::Command::new("true").spawn().expect("true");
        let id = c.id();
        c.wait().expect("wait");
        id
    }

    /// An earlier browser on the profile, in a process group of its own, holding the FIFO open.
    #[cfg(unix)]
    fn earlier(profile: &Path, fifo: &Path) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        std::process::Command::new("/bin/sh")
            .args(["-c", r#"exec 3>"$1"; sleep 600; true"#, "sh"])
            .arg(fifo)
            .arg(format!("--user-data-dir={}", profile.display()))
            .process_group(0)
            .spawn()
            .expect("earlier")
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_browser_left_on_the_profile_by_a_run_that_is_gone_is_ended_before_another_starts() {
        let d = tempfile::tempdir().expect("temp");
        let (program, _) = stand_in(d.path());
        let mut c = config(true);
        c.profile = d.path().join("profile");
        std::fs::create_dir_all(&c.profile).expect("dir");
        let old_fifo = d.path().join("old");
        assert!(std::process::Command::new("mkfifo").arg(&old_fifo).status().expect("mkfifo").success());
        let mut old = earlier(&c.profile, &old_fifo);
        let held = std::fs::File::open(&old_fifo).expect("fifo");
        std::fs::write(c.profile.join(OWNER), format!("{} {}\n", ended_id(), old.id())).expect("owner");
        let chrome = Chrome::start(&program, &c).await.expect("start");
        assert!(gone(held).await, "the browser left on the profile still runs");
        let _ = old.wait();
        // The profile names this run and its browser now, and no longer once it is dropped.
        let owner = std::fs::read_to_string(c.profile.join(OWNER)).expect("owner");
        assert_eq!(owner, format!("{} {}\n", std::process::id(), chrome.pid.expect("pid")));
        drop(chrome);
        assert!(!c.profile.join(OWNER).exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_browser_another_running_code_arena_has_is_left_alone_and_said() {
        let d = tempfile::tempdir().expect("temp");
        let (program, _) = stand_in(d.path());
        let mut c = config(true);
        c.profile = d.path().join("profile");
        std::fs::create_dir_all(&c.profile).expect("dir");
        let old_fifo = d.path().join("old");
        assert!(std::process::Command::new("mkfifo").arg(&old_fifo).status().expect("mkfifo").success());
        let mut old = earlier(&c.profile, &old_fifo);
        let _held = std::fs::File::open(&old_fifo).expect("fifo");
        // Its owner runs: the process that runs these tests' parent stands for it.
        let owner = std::os::unix::process::parent_id();
        std::fs::write(c.profile.join(OWNER), format!("{owner} {}\n", old.id())).expect("owner");
        let e = Chrome::start(&program, &c).await.err().expect("refused");
        assert!(e.contains(&format!("Another Code Arena (process {owner})")), "{e}");
        assert!(alive(old.id()));
        kill(old.id());
        let _ = old.wait();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_browser_outlives_the_thread_that_asked_for_it() {
        let d = tempfile::tempdir().expect("temp");
        let (program, fifo) = stand_in(d.path());
        let mut c = config(true);
        c.profile = d.path().join("profile");
        // Read until whatever holds the FIFO for writing is gone (a killed process holds nothing, reaped or not).
        let mut reading = tokio::task::spawn_blocking(move || {
            use std::io::Read;
            std::fs::File::open(fifo)?.read_to_end(&mut Vec::new())
        });
        // Started by a thread that ends once the browser holds the FIFO (as a runtime's worker that retires does),
        // its browser left running.
        let holding = d.path().join("holding");
        let pid = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
            let chrome = rt.block_on(Chrome::start(&program, &c)).expect("start");
            let pid = chrome.pid.expect("pid");
            std::mem::forget(chrome);
            let began = Instant::now();
            while !holding.exists() && began.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(10));
            }
            pid
        })
        .join()
        .expect("thread");
        let ended_early = tokio::time::timeout(Duration::from_millis(500), &mut reading).await.is_ok();
        kill(pid);
        started().retain(|p| *p != pid);
        assert!(!ended_early, "the browser ended with the thread that asked for it");
        let ended = tokio::time::timeout(Duration::from_secs(20), reading).await;
        assert!(matches!(ended, Ok(Ok(Ok(0)))), "{ended:?}");
    }

    /// Run as its own program by the test below (`CA_BROWSER_PARENT` names its folder): it starts the stand-in, says
    /// its id, and waits to be killed.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_browser_ends_with_the_program_that_started_it_however_that_ends() {
        if let Some(dir) = std::env::var_os("CA_BROWSER_PARENT") {
            let dir = PathBuf::from(dir);
            let mut c = config(true);
            c.profile = dir.join("profile");
            let chrome = Chrome::start(&dir.join("chrome"), &c).await.expect("start");
            std::fs::write(dir.join("started"), chrome.pid.expect("pid").to_string()).expect("said");
            // Held by this thread, the one that started it, until the program is killed.
            std::thread::sleep(Duration::from_secs(600));
            return;
        }
        let d = tempfile::tempdir().expect("temp");
        let (_, fifo) = stand_in(d.path());
        let me = std::env::current_exe().expect("exe");
        let mut parent = std::process::Command::new(me)
            .args([
                "--exact",
                "browser::launch::tests::a_browser_ends_with_the_program_that_started_it_however_that_ends",
            ])
            .args(["--nocapture", "--test-threads=1"])
            .env("CA_BROWSER_PARENT", d.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("parent");
        // Opened once the stand-in holds it.
        let alive_fifo =
            tokio::task::spawn_blocking(move || std::fs::File::open(fifo)).await.expect("join").expect("fifo");
        let started = d.path().join("started");
        let began = Instant::now();
        while !started.exists() && began.elapsed() < Duration::from_secs(20) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let pid: u32 = std::fs::read_to_string(&started).expect("started").trim().parse().expect("pid");
        // Killed: nothing of it runs to end the browser, which is in a process group of its own.
        parent.kill().expect("kill");
        let _ = parent.wait();
        let ended = gone(alive_fifo).await;
        kill(pid);
        assert!(ended, "the browser outlived the program that started it");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_browser_that_ends_at_once_says_why() {
        let d = tempfile::tempdir().expect("temp");
        let mut c = config(true);
        c.profile = d.path().join("profile");
        // Where the system keeps it: macOS has no /bin/false.
        let program = ["/usr/bin/false", "/bin/false"].into_iter().map(Path::new).find(|p| p.is_file()).expect("false");
        // At once: its DevTools' pipe closes with it, and the call made as it does is failed.
        let started = tokio::time::timeout(Duration::from_secs(10), Chrome::start(program, &c)).await;
        let e = started.expect("said at once").err().expect("fails");
        assert!(e.contains("did not start: it ended"), "{e}");
    }
}
