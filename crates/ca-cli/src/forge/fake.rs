//! A `gh` or `glab` for the tests: a script that writes down how it was called and what it was sent, and answers from
//! files beside it. It reaches nothing. On Windows it is a `.cmd`, run as the real one is found there.

use std::ffi::OsString;
use std::path::Path;

use serde_json::Value;

/// What it is asked, told apart by its words.
#[derive(Clone, Copy)]
pub enum Asked {
    Repo,
    /// GitLab's project number 1, which a fork came from.
    Parent,
    Branch,
    Open,
    Create,
}

impl Asked {
    fn file(self) -> &'static str {
        match self {
            Asked::Repo => "repo",
            Asked::Parent => "parent",
            Asked::Branch => "branch",
            Asked::Open => "open",
            Asked::Create => "create",
        }
    }
}

pub struct Fake(tempfile::TempDir);

#[cfg(unix)]
const SCRIPT: &str = r#"#!/bin/sh
D="$(dirname "$0")"
printf '%s\n' "$*" >> "$D/calls"
if [ -f "$D/hang" ]; then sleep 600; fi
case "$*" in
  *"--method POST"*) K=create; cat > "$D/posted" ;;
  *"/branches/"*) K=branch ;;
  *"pulls?"*|*"merge_requests?"*) K=open ;;
  *"projects/1") K=parent ;;
  *) K=repo ;;
esac
if [ -f "$D/$K.err" ]; then
  if [ -f "$D/$K.json" ]; then cat "$D/$K.json"; fi
  cat "$D/$K.err" >&2
  exit "$(cat "$D/$K.code")"
fi
cat "$D/$K.json"
"#;

#[cfg(windows)]
const SCRIPT: &str = "@echo off\r\n\
setlocal\r\n\
set \"D=%~dp0\"\r\n\
>>\"%D%calls\" echo %*\r\n\
if exist \"%D%hang\" ping -n 600 127.0.0.1 >nul\r\n\
set K=repo\r\n\
echo %*| findstr /E /C:\"projects/1\" >nul && set K=parent\r\n\
echo %*| findstr /C:\"pulls?\" /C:\"merge_requests?\" >nul && set K=open\r\n\
echo %*| findstr /C:\"/branches/\" >nul && set K=branch\r\n\
echo %*| findstr /C:\"--method POST\" >nul && set K=create\r\n\
if %K%==create findstr \"^\" > \"%D%posted\"\r\n\
if exist \"%D%%K%.err\" goto bad\r\n\
type \"%D%%K%.json\"\r\n\
exit /b 0\r\n\
:bad\r\n\
if exist \"%D%%K%.json\" type \"%D%%K%.json\"\r\n\
type \"%D%%K%.err\" 1>&2\r\n\
set /p C=<\"%D%%K%.code\"\r\n\
exit /b %C%\r\n";

impl Fake {
    /// `gh` or `glab`, with nothing it knows yet.
    pub fn new(program: &str) -> Fake {
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join(if cfg!(windows) { format!("{program}.cmd") } else { program.to_string() });
        std::fs::write(&file, SCRIPT).expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
        Fake(dir)
    }

    fn at(&self, name: &str) -> std::path::PathBuf {
        self.0.path().join(name)
    }

    pub fn says(&self, asked: Asked, answer: Value) -> &Fake {
        let _ = std::fs::remove_file(self.at(&format!("{}.err", asked.file())));
        std::fs::write(self.at(&format!("{}.json", asked.file())), answer.to_string()).expect("answer");
        self
    }

    /// It fails: with this code, this on its standard error and the forge's own answer.
    pub fn refuses(&self, asked: Asked, code: i32, said: &str, answer: Value) -> &Fake {
        self.says(asked, answer);
        std::fs::write(self.at(&format!("{}.code", asked.file())), format!("{code}\n")).expect("code");
        std::fs::write(self.at(&format!("{}.err", asked.file())), format!("{said}\n")).expect("said");
        self
    }

    pub fn hangs(&self) -> &Fake {
        std::fs::write(self.at("hang"), "").expect("hang");
        self
    }

    /// How it was called, a line for each time.
    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.at("calls")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// What it was sent to make a request of, the last time.
    pub fn posted(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.at("posted")).ok()?).ok()
    }

    /// A PATH with it alone.
    pub fn path(&self) -> OsString {
        std::env::join_paths([self.0.path()]).expect("path")
    }
}

/// Git in a folder, as a person with a name: whether it did it.
pub fn git(folder: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// What git says there, trimmed.
pub fn git_says(folder: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(folder).args(args).output().expect("git");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
