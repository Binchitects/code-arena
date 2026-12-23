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
if [ -f "$D/routes" ]; then
  while read -r N P; do
    case "$*" in *"$P"*)
      if [ -f "$D/$N.err" ]; then cat "$D/$N.err" >&2; exit 1; fi
      cat "$D/$N"; exit 0 ;;
    esac
  done < "$D/routes"
fi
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
if not exist \"%D%routes\" goto known\r\n\
set N=\r\n\
for /f \"usebackq tokens=1,2\" %%a in (\"%D%routes\") do if not defined N (echo %*| findstr /C:\"%%b\" >nul && set N=%%a)\r\n\
if not defined N goto known\r\n\
if exist \"%D%%N%.err\" goto away\r\n\
type \"%D%%N%\"\r\n\
exit /b 0\r\n\
:away\r\n\
type \"%D%%N%.err\" 1>&2\r\n\
exit /b 1\r\n\
:known\r\n\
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
        #[cfg(windows)]
        std::fs::write(&file, SCRIPT).expect("script");
        // Written by a process of its own: a file this one writes may still be open in a child that another test's
        // thread is starting, and running it then fails with "Text file busy".
        #[cfg(unix)]
        {
            let draft = dir.path().join("draft");
            std::fs::write(&draft, SCRIPT).expect("script");
            let copied = std::process::Command::new("sh")
                .args(["-c", r#"cat "$0" > "$1" && chmod 755 "$1""#])
                .args([&draft, &file])
                .status();
            assert!(copied.expect("sh").success(), "the stand-in was not written");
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

    /// What it answers to an address with `part` in it (no spaces), before all that is known by its words: the first
    /// part named that is in the address counts. Named again, it answers this from now on.
    #[allow(dead_code)] // The tests of other areas ask only what is known.
    pub fn answers(&self, part: &str, text: &str) -> &Fake {
        let _ = std::fs::remove_file(self.at(&format!("{}.err", self.route(part))));
        std::fs::write(self.at(&self.route(part)), text).expect("answer");
        self
    }

    /// The same, for one it does not answer: it says this and fails.
    #[allow(dead_code)]
    pub fn fails(&self, part: &str, said: &str) -> &Fake {
        std::fs::write(self.at(&format!("{}.err", self.route(part))), format!("{said}\n")).expect("said");
        self
    }

    /// The file an address's answer is in, named in the list the program reads.
    fn route(&self, part: &str) -> String {
        let had = std::fs::read_to_string(self.at("routes")).unwrap_or_default();
        if let Some(name) = had.lines().find_map(|l| l.strip_suffix(part)?.strip_suffix(' ')) {
            return name.to_string();
        }
        let name = format!("route{}", had.lines().count());
        std::fs::write(self.at("routes"), format!("{had}{name} {part}\n")).expect("routes");
        name
    }

    pub fn hangs(&self) -> &Fake {
        std::fs::write(self.at("hang"), "").expect("hang");
        self
    }

    /// How it was called, a line for each time.
    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.at("calls")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// How it was called and what it answers now, for a test that failed.
    #[allow(dead_code)]
    pub fn told(&self) -> String {
        let mut out = format!("The forge was asked:\n  {}\nand answers:", self.calls().join("\n  "));
        let mut files: Vec<_> = std::fs::read_dir(self.0.path()).into_iter().flatten().flatten().collect();
        files.sort_by_key(|f| f.file_name());
        for f in files {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.starts_with("route") || name.ends_with(".json") || name.ends_with(".err") {
                let text = std::fs::read(f.path()).unwrap_or_default();
                out.push_str(&format!("\n  {name}: {}", String::from_utf8_lossy(&text).trim_end()));
            }
        }
        out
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
