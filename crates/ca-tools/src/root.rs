//! A command that runs as root, once the person allowed it (`Context::as_root`): outside the sandbox, which lets
//! nothing gain root, and with sudo's password asked of the person when sudo needs one.
//!
//! The password goes to one sudo only: Code Arena's run starts with `sudo -S -v` reading it from its stdin, which
//! is then closed before the command itself runs, so the command finds sudo's record of it and never reads the
//! password. The run has a session of its own with no terminal, so sudo keys the record to the run's shell (its
//! parent), never to the person's terminal: it is the run's alone, and a sudo the command starts through another
//! program (`timeout 5 sudo …`, `sh -c 'sudo …'`, `make install`) does not find it. `sudo -k` ends it as the run's
//! shell exits, and Code Arena runs `sudo -k` again once the run is over, for a sudo that keeps one record for
//! every session (its `global` kind; checked against a stand-in only, never a real sudo). The
//! password is never in an argument, a variable, a file, the output (taken out should it be there), a log or what
//! the model or a hook is given, and its bytes are wiped once given. No command gets a terminal: where nobody can be asked for it (`-p`, a schedule, the web page alone) the command fails with words
//! that tell the model to ask the person to run it themselves. `su`, `doas`, `pkexec` and `run0` ask through a
//! terminal or the desktop's own dialog: they run as they are, and fail with the same words when they need a
//! terminal.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The password as it is held: wiped when dropped.
pub use zeroize::Zeroizing;

use crate::{Context, Output};

/// Who asks the person for sudo's password.
#[async_trait::async_trait]
pub trait Password: Send + Sync {
    /// The password for running `command`, typed where nobody else sees it; `None` when the person did not give it
    /// (or went away).
    async fn ask(&self, command: &str) -> Option<Zeroizing<String>>;
}

/// Who asks, as the tools' context holds it.
#[derive(Clone)]
pub struct Asker(pub Arc<dyn Password>);

impl std::fmt::Debug for Asker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Asker")
    }
}

/// Where sudo is looked for: system folders only, so that a `sudo` put in the project, or first on PATH, is not
/// the one given the password.
const SUDO_AT: &[&str] =
    &["/usr/bin/sudo", "/bin/sudo", "/usr/sbin/sudo", "/usr/local/bin/sudo", "/run/wrappers/bin/sudo"];

/// The system's sudo, when it has one.
pub fn sudo() -> Option<PathBuf> {
    SUDO_AT.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// What the model is told when sudo needs a password and nobody can be asked for it.
pub const NOBODY_TO_ASK: &str = "This command runs sudo, which needs the person's password, and nobody can be asked for it here: it was not run. Ask the person to run it themselves in a terminal; never ask them for the password.";

/// What the model is told when a program that runs as root needed a terminal to ask in.
const NEEDS_A_TERMINAL: &str = "(It needed a terminal to ask for a password, which commands here never have: ask the person to run it themselves in a terminal; never ask them for the password.)";

/// Whether a command line names sudo as a word (`sudo`, `/usr/bin/sudo`, `sudoedit`).
fn names_sudo(command: &str) -> bool {
    command
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .any(|t| matches!(t, "sudo" | "sudo-rs" | "sudoedit"))
}

/// The shell a root run is read by: the person's when it reads `-c` as sh does, else bash (or sh).
fn posix_shell(ctx: &Context) -> String {
    let (shell, _) = crate::shell::shell_for(ctx.shell.as_deref());
    let name = Path::new(&shell).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if matches!(name.as_str(), "bash" | "sh" | "zsh" | "dash" | "ksh") {
        shell
    } else if crate::shell::which("bash") {
        "bash".into()
    } else {
        "sh".into()
    }
}

/// The run's own script: sudo's password read by sudo alone, stdin closed, the command, and sudo's record ended as
/// the shell exits (by the command's `exit` or `set -e` too), with the command's exit code. `$1` sudo, `$2` the
/// command, `$3` what is said should sudo refuse the password. It runs in a session of its own with no terminal, so
/// sudo keeps its record for this shell alone, which ends with it; Code Arena ends the record again once the run
/// is over, however it ended ([`Forget`]).
const SCRIPT: &str = r#"s=$1; m=$3; readonly s
"$s" -S -v -p '' || { printf '%s\n' "$m" >&2; exit 1; }
unset m
trap '"$s" -k' EXIT
exec 0</dev/null
eval "$2""#;

/// sudo's record of a password ended (`sudo -k`) once a run that gave one is over, however it ended (an `exec`, a
/// kill at its limit, the turn stopped), from a session of its own (never the person's terminal's record). It
/// reaches only a record kept for every session (sudo's `global` kind): the usual one, keyed to the run's shell,
/// ended with that shell.
struct Forget(Option<PathBuf>);

impl Forget {
    fn command(sudo: &Path) -> std::process::Command {
        let mut k = std::process::Command::new(sudo);
        k.arg("-k")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for v in crate::shell::HIDDEN_VARS {
            k.env_remove(v);
        }
        ca_pty::new_session(&mut k);
        k
    }

    /// The run is over: the record is ended now, waited for (10 s at most).
    async fn now(mut self) {
        let Some(sudo) = self.0.take() else { return };
        let mut k = tokio::process::Command::from(Self::command(&sudo));
        k.kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(10), k.status()).await;
    }
}

impl Drop for Forget {
    /// The run was dropped while it ran (the turn stopped): the record is ended apart, without waiting for it.
    fn drop(&mut self) {
        if let Some(sudo) = self.0.take() {
            std::thread::spawn(move || {
                let _ = Self::command(&sudo).status();
            });
        }
    }
}

/// A command the person allowed to run as root, with a time limit (`limit`, from after the password is given):
/// `sudo` is the system's, when there is one.
pub async fn run(command: &str, ctx: &Context, limit: Duration, sudo: Option<&Path>) -> Output {
    if !cfg!(unix) {
        // Windows' sudo and runas ask in Windows' own dialog.
        return plain(command, ctx, limit).await;
    }
    let Some(sudo) = sudo.filter(|_| names_sudo(command)) else { return plain(command, ctx, limit).await };
    if !needs_password(sudo).await {
        return plain(command, ctx, limit).await;
    }
    let Some(asker) = &ctx.root_password else { return Output::error(NOBODY_TO_ASK) };
    let Some(password) = asker.0.ask(command).await else {
        return Output::error(
            "The person did not give sudo's password: the command was not run. Do not ask for it in the chat; ask what they would like instead.",
        );
    };
    let mut fed = Zeroizing::new(Vec::with_capacity(password.len() + 1));
    fed.extend_from_slice(password.as_bytes());
    fed.push(b'\n');
    drop(password);
    let refused = format!(
        "code-arena-sudo-refused-{:x}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
            ^ u128::from(std::process::id())
    );
    let shell = posix_shell(ctx);
    let mut cmd = tokio::process::Command::new(&shell);
    cmd.arg("-c").arg(SCRIPT).arg("code-arena").arg(sudo).arg(command).arg(&refused);
    let forget = Forget(Some(sudo.to_path_buf()));
    let mut o = crate::shell::finish(cmd, &shell, command, limit, ctx, Some(&fed)).await;
    drop(fed);
    forget.now().await;
    if o.text.contains(&refused) {
        return Output::error(
            "sudo did not take the password: the command was not run. Tell the person; they may try again, or run it themselves in a terminal.",
        );
    }
    hint(&mut o);
    o
}

/// Whether sudo needs a password now: it does unless it runs a command without one (NOPASSWD).
async fn needs_password(sudo: &Path) -> bool {
    let mut probe = tokio::process::Command::new(sudo);
    probe
        .args(["-n", "true"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    for v in crate::shell::HIDDEN_VARS {
        probe.env_remove(v);
    }
    !matches!(tokio::time::timeout(Duration::from_secs(10), probe.status()).await, Ok(Ok(s)) if s.success())
}

/// The command as the person's shell runs it, outside the sandbox (which lets nothing gain root).
async fn plain(command: &str, ctx: &Context, limit: Duration) -> Output {
    let (shell, mut flags) = crate::shell::shell_for(ctx.shell.as_deref());
    flags.push(command.to_string());
    let mut cmd = tokio::process::Command::new(&shell);
    cmd.args(&flags);
    let mut o = crate::shell::finish(cmd, &shell, command, limit, ctx, None).await;
    hint(&mut o);
    o
}

/// A run that failed for want of a terminal to ask in says what to do instead.
fn hint(o: &mut Output) {
    let t = o.text.to_ascii_lowercase();
    let wanted = ["terminal is required", "must be run from a terminal", "no tty present", "askpass", "not a tty"];
    if o.is_error && wanted.iter().any(|w| t.contains(w)) {
        o.text.push('\n');
        o.text.push_str(NEEDS_A_TERMINAL);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Gives `password` (none: cancels), keeping each command it was asked about.
    struct Gives(Option<&'static str>, Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl Password for Gives {
        async fn ask(&self, command: &str) -> Option<Zeroizing<String>> {
            self.1.lock().expect("held").push(command.to_string());
            self.0.map(|p| Zeroizing::new(p.to_string()))
        }
    }

    /// A stand-in for sudo (never the real one): `-n` fails unless `nopasswd`, `-S` takes `right-pass` from stdin
    /// and keeps a record, `-k` ends it, and a command runs only with the record. Each call's words are logged.
    fn stub(dir: &Path, nopasswd: bool) -> PathBuf {
        let d = dir.display();
        let n = if nopasswd { 0 } else { 1 };
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> {d}/log
case "$1" in
  -n) exit {n} ;;
  -S) IFS= read -r pw; [ "$pw" = right-pass ] && {{ touch {d}/ticket; exit 0; }}; echo "Sorry, try again." >&2; exit 1 ;;
  -k) rm -f {d}/ticket; exit 0 ;;
  *) [ -f {d}/ticket ] || [ {n} = 0 ] || {{ echo "sudo: a terminal is required to read the password" >&2; exit 1; }}; exec "$@" ;;
esac
"#
        );
        let path = dir.join("sudo");
        // Written by a process of its own: a file this one writes may still be open in a child that another test's
        // thread is starting, and running it then fails with "Text file busy", as if sudo had refused.
        let draft = dir.join("sudo.draft");
        std::fs::write(&draft, script).expect("stub");
        let copied = std::process::Command::new("sh")
            .args(["-c", r#"cat "$0" > "$1" && chmod 755 "$1""#])
            .args([&draft, &path])
            .status();
        assert!(copied.expect("sh").success(), "the stand-in was not written");
        path
    }

    fn ctx(dir: &Path, asker: Option<Arc<Gives>>) -> Context {
        let ws = ca_workspace::Workspace::open(dir, &[]).expect("ws");
        let mut c = Context::new(Arc::new(ws), None, Duration::from_secs(20));
        c.root_password = asker.map(|a| Asker(a as Arc<dyn Password>));
        c.as_root = true;
        c
    }

    fn log(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("log")).unwrap_or_default()
    }

    #[tokio::test]
    async fn the_password_goes_to_sudo_alone_and_never_to_the_command_or_its_output() {
        let d = tempfile::tempdir().expect("temp");
        let sudo = stub(d.path(), false);
        let asker = Arc::new(Gives(Some("right-pass"), Mutex::default()));
        let c = ctx(d.path(), Some(asker.clone()));
        // The command reads its stdin before sudo, and prints its variables: the password is in neither.
        let command = format!("cat; env; {} echo ran-as-root", sudo.display());
        let o = run(&command, &c, Duration::from_secs(20), Some(&sudo)).await;
        assert!(!o.is_error, "{}", o.text);
        assert!(o.text.contains("ran-as-root"), "{}", o.text);
        assert!(!o.text.contains("right-pass"), "{}", o.text);
        assert_eq!(asker.1.lock().expect("held").as_slice(), std::slice::from_ref(&command));
        let l = log(d.path());
        assert!(!l.contains("right-pass"), "{l}");
        let calls: Vec<&str> = l.lines().collect();
        assert_eq!(calls, ["-n true", "-S -v -p ", "echo ran-as-root", "-k", "-k"], "{l}");
        assert!(!d.path().join("ticket").exists(), "sudo's record is ended after");
    }

    /// sudo's record of the password ends with the run, however the command ends: by `exit`, `exec`, `set -e`, or
    /// stopped at its limit. (The stand-in keeps one record for every session, as sudo's `global` kind does.)
    #[tokio::test]
    async fn sudos_record_ends_with_the_run_however_the_command_ends() {
        let d = tempfile::tempdir().expect("temp");
        let sudo = stub(d.path(), false);
        let c = ctx(d.path(), Some(Arc::new(Gives(Some("right-pass"), Mutex::default()))));
        let s = sudo.display();
        for (command, limit) in [
            (format!("{s} true; exit 3"), 20),
            (format!("{s} true; exec true"), 20),
            (format!("set -e; {s} true; false; echo not-here"), 20),
            (format!("{s} true; sleep 30"), 2),
        ] {
            let o = run(&command, &c, Duration::from_secs(limit), Some(&sudo)).await;
            assert!(o.is_error != command.contains("exec"), "{command}: {}", o.text);
            assert!(!d.path().join("ticket").exists(), "{command}: sudo's record outlived it\n{}", log(d.path()));
        }
    }

    /// A command run as root has a session of its own, with no terminal: sudo's record is never the person's
    /// terminal's.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_command_run_as_root_has_a_session_of_its_own() {
        let d = tempfile::tempdir().expect("temp");
        let c = ctx(d.path(), None);
        let o = run(
            r#"[ "$(awk '{print $6}' /proc/$$/stat)" = "$$" ] && echo own-session"#,
            &c,
            Duration::from_secs(20),
            None,
        )
        .await;
        assert!(o.text.contains("own-session"), "{}", o.text);
    }

    #[tokio::test]
    async fn a_password_sudo_refuses_runs_nothing() {
        let d = tempfile::tempdir().expect("temp");
        let sudo = stub(d.path(), false);
        let c = ctx(d.path(), Some(Arc::new(Gives(Some("wrong"), Mutex::default()))));
        let o = run(&format!("{} touch made", sudo.display()), &c, Duration::from_secs(20), Some(&sudo)).await;
        assert!(o.is_error && o.text.starts_with("sudo did not take the password"), "{}", o.text);
        assert!(!d.path().join("made").exists());
        assert!(!o.text.contains("wrong"));
    }

    #[tokio::test]
    async fn with_nobody_to_ask_or_no_answer_the_command_does_not_run() {
        let d = tempfile::tempdir().expect("temp");
        let sudo = stub(d.path(), false);
        let command = format!("{} touch made", sudo.display());
        let o = run(&command, &ctx(d.path(), None), Duration::from_secs(20), Some(&sudo)).await;
        assert!(o.is_error && o.text.contains("the person to run it themselves"), "{}", o.text);
        let cancels = ctx(d.path(), Some(Arc::new(Gives(None, Mutex::default()))));
        let o = run(&command, &cancels, Duration::from_secs(20), Some(&sudo)).await;
        assert!(o.is_error && o.text.contains("did not give sudo's password"), "{}", o.text);
        assert!(!d.path().join("made").exists());
        assert_eq!(log(d.path()).lines().collect::<Vec<_>>(), ["-n true", "-n true"]);
    }

    #[tokio::test]
    async fn sudo_that_needs_no_password_asks_for_none_and_one_that_wants_a_terminal_says_what_to_do() {
        let d = tempfile::tempdir().expect("temp");
        let sudo = stub(d.path(), true);
        let asker = Arc::new(Gives(Some("right-pass"), Mutex::default()));
        let c = ctx(d.path(), Some(asker.clone()));
        let o = run(&format!("{} echo fine", sudo.display()), &c, Duration::from_secs(20), Some(&sudo)).await;
        assert!(!o.is_error && o.text.contains("fine"), "{}", o.text);
        assert!(asker.1.lock().expect("held").is_empty(), "no password asked for");
        // `su` with no terminal: what it says, and what to do.
        let o = run("echo 'su: must be run from a terminal' >&2; exit 1", &c, Duration::from_secs(20), None).await;
        assert!(o.text.contains("ask the person to run it themselves in a terminal"), "{}", o.text);
    }
}
