//! Which of the apps that can be sources are installed: found on PATH, asked their version, and asked whether the
//! person is signed in where the app has a command that says so. The app's own files are never read; what it
//! answers is never shown, only what it means (signed in, not signed in, not known).

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::Duration;

use super::{AppKind, Program, find_program, is_shim, peer::run_briefly};

/// Whether the person is signed in inside the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    Yes,
    No,
    /// The app has no command that says, or it did not answer: it says so when it is used.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: AppKind,
    pub path: Option<PathBuf>,
    /// The first line of its `--version`, of plain characters, 80 at most.
    pub version: Option<String>,
    pub signed_in: SignIn,
    /// What has its name on PATH is VS Code's stand-in for it, which is not asked anything: `path` is none then.
    pub shim: Option<PathBuf>,
}

/// How long each question to an app may take.
pub const WAIT: Duration = Duration::from_secs(5);

/// A line an app said, as it may be shown: its first line with words, of printable characters only (no escapes), 80
/// at most.
pub fn plain_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let kept: String = line.chars().filter(|c| !c.is_control()).take(80).collect();
    (!kept.trim().is_empty()).then(|| kept.trim().to_string())
}

/// The status command that tells whether the person is signed in, by its exit code, where the app has one that is
/// documented: Codex CLI's `codex login status`. The others say it when they are used.
fn status_args(kind: AppKind) -> Option<&'static [&'static str]> {
    match kind {
        AppKind::Codex => Some(&["login", "status"]),
        AppKind::Copilot | AppKind::ClaudeCode => None,
    }
}

/// Each app: where it is on `path`, its version, and whether the person is signed in. `env` is what the apps are
/// run with (scrubbed), `wait` how long each question may take.
pub async fn probe(path: Option<&OsStr>, env: &[(String, String)], wait: Duration) -> Vec<Found> {
    let mut found = Vec::new();
    for kind in AppKind::ALL {
        let Some(program) = find_program(kind.program(), path) else {
            found.push(Found { kind, path: None, version: None, signed_in: SignIn::Unknown, shim: None });
            continue;
        };
        if is_shim(&program) {
            found.push(Found { kind, path: None, version: None, signed_in: SignIn::Unknown, shim: Some(program) });
            continue;
        }
        let version = match run_briefly(&program, &["--version"], env, wait, 4096).await {
            Some((Some(0), out)) => plain_line(&out),
            _ => None,
        };
        let signed_in = match status_args(kind) {
            None => SignIn::Unknown,
            Some(args) => match run_briefly(&program, args, env, wait, 4096).await {
                Some((Some(0), _)) => SignIn::Yes,
                Some((Some(_), _)) => SignIn::No,
                _ => SignIn::Unknown,
            },
        };
        found.push(Found { kind, path: Some(program), version, signed_in, shim: None });
    }
    found
}

/// A line for `doctor`: `copilot      GitHub Copilot CLI 1.0.3 · sign-in: checked when used · off`.
pub fn line(f: &Found, on: bool) -> String {
    if let Some(shim) = &f.shim {
        return format!(
            "{:<12} {}: not found; {} is VS Code's stand-in for it, not the app",
            f.kind.name(),
            f.kind.product(),
            shim.display()
        );
    }
    let Some(path) = &f.path else {
        return format!("{:<12} {}: not found on PATH", f.kind.name(), f.kind.product());
    };
    let version = f.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
    let signed = match f.signed_in {
        SignIn::Yes => "signed in".to_string(),
        SignIn::No => format!("not signed in: {}", f.kind.sign_in_hint()),
        SignIn::Unknown => "sign-in: said by the app when it is used".to_string(),
    };
    let state = if on { "on" } else { "off (turn on with \"apps.enabled\" in your settings)" };
    format!("{:<12} {}{version} at {} · {signed} · {state}", f.kind.name(), f.kind.product(), path.display())
}

/// A line for `doctor` about a program of the person's own: whether it is there. It is not started for this.
pub fn program_line(p: &Program, path: Option<&OsStr>) -> String {
    match p.found(path) {
        Some(at) => format!("{:<12} at {}", p.name, at.display()),
        None => format!("{:<12} {} is not there, or cannot be run", p.name, p.command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_of_the_persons_own_is_looked_for_and_not_started() {
        let p = Program { name: "helper".into(), command: "no-such-helper".into(), args: vec![], folders: vec![] };
        let l = program_line(&p, Some(OsStr::new("")));
        assert!(l.starts_with("helper") && l.contains("no-such-helper is not there"), "{l}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn vs_codes_stand_in_is_not_taken_for_the_app_nor_started() {
        let dir = tempfile::tempdir().expect("temp");
        let shim = dir.path().join("copilot-shim");
        std::fs::create_dir(&shim).expect("mkdir");
        fake(&shim, "copilot", &format!("touch {}/ran; echo 1.0", dir.path().display()));
        // As a package puts it on PATH: a link to it.
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).expect("mkdir");
        std::os::unix::fs::symlink(shim.join("copilot"), bin.join("copilot")).expect("link");
        let found = probe(Some(bin.as_os_str()), &[], WAIT).await;
        let f = found.iter().find(|f| f.kind == AppKind::Copilot).expect("listed");
        assert!(f.path.is_none() && line(f, true).contains("VS Code's stand-in"), "{}", line(f, true));
        assert!(!dir.path().join("ran").exists(), "it was not started");
        assert!(crate::apps::find_app(AppKind::Copilot, Some(bin.as_os_str())).is_err());
    }

    #[test]
    fn what_an_app_says_is_shown_plain_and_short() {
        assert_eq!(plain_line("\n  codex-cli 0.99.0\nmore\n"), Some("codex-cli 0.99.0".into()));
        assert_eq!(plain_line("\u{1b}[31mred\u{1b}[0m"), Some("[31mred[0m".into()));
        assert_eq!(plain_line(&"x".repeat(200)).map(|l| l.len()), Some(80));
        assert_eq!(plain_line("  \n\n"), None);
    }

    #[cfg(unix)]
    fn fake(dir: &std::path::Path, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn installed_apps_are_found_on_path_and_asked_their_version_and_sign_in() {
        let dir = tempfile::tempdir().expect("temp");
        // Codex says it is signed in only when asked `login status`, and it gets no key of ours.
        fake(
            dir.path(),
            "codex",
            r#"case "$1 $2" in
  "--version ") echo "codex-cli 0.99.0";;
  "login status") [ -z "$OPENAI_API_KEY" ] && [ -z "$ARENA_API_KEY" ] && exit 0; exit 9;;
  *) exit 2;;
esac"#,
        );
        fake(dir.path(), "copilot", r#"[ "$1" = "--version" ] && echo "GitHub Copilot CLI 1.0.3" && exit 0; exit 1"#);
        let path = dir.path().as_os_str().to_owned();
        let env = crate::apps::scrubbed_env([
            ("PATH".to_string(), dir.path().display().to_string()),
            ("OPENAI_API_KEY".to_string(), "sk-x".to_string()),
            ("ARENA_API_KEY".to_string(), "ak-x".to_string()),
        ]);
        let found = probe(Some(&path), &env, WAIT).await;
        let by = |k: AppKind| found.iter().find(|f| f.kind == k).expect("listed").clone();
        let codex = by(AppKind::Codex);
        assert_eq!(codex.version.as_deref(), Some("codex-cli 0.99.0"));
        assert_eq!(codex.signed_in, SignIn::Yes, "{codex:?}");
        let copilot = by(AppKind::Copilot);
        assert_eq!(
            (copilot.version.as_deref(), copilot.signed_in),
            (Some("GitHub Copilot CLI 1.0.3"), SignIn::Unknown)
        );
        let claude = by(AppKind::ClaudeCode);
        assert_eq!(claude.path, None);
        assert!(line(&claude, false).contains("not found on PATH"));
        let l = line(&codex, true);
        assert!(l.contains("signed in") && l.contains("· on") && l.contains("codex-cli 0.99.0"), "{l}");
        assert!(line(&copilot, false).contains("off (turn on"), "{}", line(&copilot, false));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_app_that_says_it_is_signed_out_or_never_answers_is_said_so() {
        let dir = tempfile::tempdir().expect("temp");
        fake(dir.path(), "codex", r#"[ "$1" = "--version" ] && exec sleep 30; exit 1"#);
        let path = dir.path().as_os_str().to_owned();
        let began = std::time::Instant::now();
        let env = [("PATH".to_string(), "/usr/bin:/bin".to_string())];
        let found = probe(Some(&path), &env, Duration::from_millis(300)).await;
        let codex = found.iter().find(|f| f.kind == AppKind::Codex).expect("listed");
        assert_eq!((codex.version.as_deref(), codex.signed_in), (None, SignIn::No));
        assert!(began.elapsed() < Duration::from_secs(10), "it was not waited for");
        assert!(line(codex, true).contains("codex login"), "{}", line(codex, true));
    }
}
