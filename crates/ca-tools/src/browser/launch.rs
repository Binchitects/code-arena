//! Chrome started for the tools: a profile of Code Arena's own (never the person's), signed out, without its first
//! run, sync, extensions or reports home, headless unless the person wants to see it, and its DevTools port chosen by
//! Chrome itself (`--remote-debugging-port=0`) and read from the `DevToolsActivePort` file it writes in the profile.
//! Dropped, it is killed, with every process it started.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::Config;

/// How long Chrome has to say its port.
const START_LIMIT: Duration = Duration::from_secs(30);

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

/// The command line Chrome is started with: the flags, the person's own after them, then the first page.
pub fn args(config: &Config) -> Vec<String> {
    let mut a = vec![format!("--user-data-dir={}", config.profile.display()), "--remote-debugging-port=0".to_string()];
    if config.headless {
        // A laptop's window: headless Chrome's own is 800 × 600.
        a.extend(["--headless=new".to_string(), "--window-size=1280,800".to_string()]);
    }
    a.extend(FLAGS.iter().map(|f| f.to_string()));
    a.extend(config.args.iter().cloned());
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
    #[cfg(not(unix))]
    let _ = pid;
}

/// A Chrome this program started.
pub struct Chrome {
    child: tokio::process::Child,
    /// Its process id while it runs (its group's too).
    pid: Option<u32>,
    pub ws: String,
    pub program: PathBuf,
}

impl Chrome {
    /// Starts it, and waits for the address of its DevTools.
    pub async fn start(program: &Path, config: &Config) -> Result<Chrome, String> {
        std::fs::create_dir_all(&config.profile)
            .map_err(|e| format!("the browser's profile {} could not be made: {e}", config.profile.display()))?;
        // A port file left by an earlier run would name a port nobody listens on any more.
        let file = config.profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&file);
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args(config))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        // Its own process group, so that its helpers go with it.
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.spawn().map_err(|e| format!("{} could not be started: {e}", program.display()))?;
        started().extend(child.id());
        let stderr = child.stderr.take();
        // Held from here, so that a start that fails ends it too.
        let pid = child.id();
        let mut chrome = Chrome { child, pid, ws: String::new(), program: program.to_path_buf() };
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
        let began = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(50));
        loop {
            tick.tick().await;
            if let Some((port, path)) = std::fs::read_to_string(&file).ok().as_deref().and_then(active_port) {
                chrome.ws = format!("ws://127.0.0.1:{port}{path}");
                return Ok(chrome);
            }
            if let Ok(Some(status)) = chrome.child.try_wait() {
                // Gone, and its id may be another's soon: not ended again.
                if let Some(pid) = chrome.pid.take() {
                    started().retain(|p| *p != pid);
                }
                let said = said.lock().unwrap_or_else(|e| e.into_inner()).clone();
                return Err(why_not(program, &config.profile, &format!("it ended ({status})"), &said));
            }
            if began.elapsed() > START_LIMIT {
                let said = said.lock().unwrap_or_else(|e| e.into_inner()).clone();
                return Err(why_not(program, &config.profile, "it did not say its DevTools port within 30s", &said));
            }
        }
    }
}

impl Chrome {
    /// Ended, with its helpers, and waited for.
    pub async fn end(mut self) {
        if let Some(pid) = self.pid.take() {
            started().retain(|p| *p != pid);
            kill(pid);
        }
        let _ = self.child.kill().await;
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
        if let Some(pid) = self.pid.take() {
            started().retain(|p| *p != pid);
            kill(pid);
        }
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
    fn the_command_line_has_its_own_profile_port_zero_and_headless_by_default() {
        let a = args(&config(true));
        assert_eq!(a[0], "--user-data-dir=/data/browser/app-1");
        assert_eq!(a[1], "--remote-debugging-port=0");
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

    /// A stand-in for Chrome: it writes the port file the fake server listens on, says its arguments, and waits.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_started_browser_says_its_address_and_is_killed_when_dropped() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().expect("temp");
        use std::io::Read;
        let (program, said, fifo) = (d.path().join("chrome"), d.path().join("args"), d.path().join("alive"));
        // It holds the FIFO open for writing once it has said its port: the FIFO's reader sees its end only when
        // every process that held it is gone, so when the browser is killed.
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nfor a in \"$@\"; do case $a in --user-data-dir=*) dir=${{a#--user-data-dir=}};; esac; done\nprintf '4567\\n/devtools/browser/fake\\n' > \"$dir/DevToolsActivePort\"\nexec 3>'{}'\nexec sleep 600\n",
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
        // A port file from an earlier run is not read.
        std::fs::create_dir_all(&c.profile).expect("dir");
        std::fs::write(c.profile.join("DevToolsActivePort"), "1\n/devtools/browser/old\n").expect("old");
        let chrome = Chrome::start(&program, &c).await.expect("start");
        assert_eq!(chrome.ws, "ws://127.0.0.1:4567/devtools/browser/fake");
        let args = std::fs::read_to_string(&said).expect("args");
        assert!(args.contains("--remote-debugging-port=0") && args.contains("--headless=new"), "{args}");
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

    #[cfg(unix)]
    #[tokio::test]
    async fn a_browser_that_ends_at_once_says_why() {
        let d = tempfile::tempdir().expect("temp");
        let mut c = config(true);
        c.profile = d.path().join("profile");
        let e = Chrome::start(Path::new("/bin/false"), &c).await.err().expect("fails");
        assert!(e.contains("did not start: it ended"), "{e}");
    }
}
