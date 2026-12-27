//! The package managers that work as the person: Homebrew at once, in the background; Scoop and winget after the last
//! Code Arena has ended, since they cannot replace a program that runs. Each is given the one package, by its own
//! command: nothing else is updated and nothing is cleaned away. The manager is found from where this program is, never
//! by `PATH`, so it is the one that installed it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::installed::Manager;

/// A command of a manager's: the program, its words, and what is set for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(&'static str, &'static str)>,
}

/// The most one command of a manager's may take.
pub const MOST: Duration = Duration::from_secs(20 * 60);

/// Homebrew's folder (`/opt/homebrew`), of the program at `…/Cellar/code-arena/2.13.0/bin/code-arena`.
fn prefix(exe: &Path) -> Option<PathBuf> {
    let text = exe.to_string_lossy();
    text.split_once("/Cellar/").map(|(p, _)| PathBuf::from(p))
}

/// Homebrew's commands: its list of versions read anew, and Code Arena alone brought up to date.
pub fn homebrew(exe: &Path) -> Option<[Run; 2]> {
    let program = prefix(exe)?.join("bin/brew");
    if !program.is_file() {
        return None;
    }
    let env = vec![
        ("HOMEBREW_NO_AUTO_UPDATE", "1"),
        ("HOMEBREW_NO_INSTALL_CLEANUP", "1"),
        ("HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK", "1"),
        ("HOMEBREW_NO_ASK", "1"),
        ("HOMEBREW_NO_ENV_HINTS", "1"),
        ("HOMEBREW_NO_COLOR", "1"),
    ];
    let of = |args: &[&str]| Run {
        program: program.clone(),
        args: args.iter().map(ToString::to_string).collect(),
        env: env.clone(),
    };
    Some([of(&["update"]), of(&["upgrade", "--formula", "code-arena"])])
}

/// Why the manager is to leave this program at its version: the person chose it.
pub fn chosen(manager: Manager, exe: &Path) -> Option<String> {
    let said = |how: &str| Some(format!("you chose this version ({how}), and it stays"));
    match manager {
        Manager::Homebrew => {
            let text = exe.to_string_lossy();
            let keg = text.split_once("/Cellar/")?.1.split('/').next()?.to_string();
            if keg != "code-arena" {
                return said(&keg);
            }
            let pinned = prefix(exe)?.join("var/homebrew/pinned").join(&keg);
            std::fs::symlink_metadata(pinned).is_ok().then(|| said("brew pin"))?
        }
        Manager::Scoop => {
            let text = std::fs::read_to_string(exe.with_file_name("install.json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
            if v["hold"] == true {
                return said("scoop hold");
            }
            // Installed as `code-arena@2.12.0`: from a file of its own, of no bucket.
            v["bucket"].is_null().then(|| said("scoop install code-arena@VERSION"))?
        }
        _ => None,
    }
}

/// Whether the manager installed it for everyone on this computer, which only an administrator updates.
pub fn for_everyone(manager: Manager, exe: &Path) -> bool {
    let lower = exe.to_string_lossy().replace('\\', "/").to_lowercase();
    match manager {
        Manager::Winget => !lower.contains("/appdata/local/microsoft/winget/"),
        Manager::Scoop => lower.contains("/programdata/"),
        _ => false,
    }
}

/// The manager's command for Code Arena alone, run once no Code Arena runs.
pub fn at_end(manager: Manager, exe: &Path) -> Option<Run> {
    let text = exe.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    match manager {
        Manager::Scoop => {
            let at = lower.find(r"\scoop\apps\").or_else(|| lower.find(r"\scoop\shims\"))?;
            Some(Run {
                program: PathBuf::from(format!(r"{}\scoop\shims\scoop.cmd", &text[..at])),
                args: vec!["update".into(), "code-arena".into()],
                env: Vec::new(),
            })
        }
        Manager::Winget => {
            let at = lower.find(r"\microsoft\winget\")?;
            Some(Run {
                program: PathBuf::from(format!(r"{}\Microsoft\WindowsApps\winget.exe", &text[..at])),
                // No agreement is accepted for the person: where one is asked for, winget says so and does nothing.
                args: "upgrade --id Binchitects.CodeArena --exact --silent --disable-interactivity"
                    .split(' ')
                    .map(str::to_string)
                    .collect(),
                env: Vec::new(),
            })
        }
        _ => None,
    }
}

/// Windows' own PowerShell, from Windows' own folder (`root`, %SystemRoot%): never one that merely comes first on the
/// search path. By name only where it is not there.
pub fn powershell(root: Option<&Path>) -> PathBuf {
    let own = root.map(|r| r.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"));
    own.filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("powershell.exe"))
}

/// What PowerShell does once the last Code Arena is about to end: waits a moment for it, goes away when another is
/// there still, and else runs the manager, keeping what it said in `said`.
pub fn script(run: &Run, said: &Path) -> String {
    let q = ca_core::desktop::powershell;
    let words: Vec<String> = run.args.iter().map(|a| q(a)).collect();
    let here = "Get-Process -Name code-arena,code-arena-ide -ErrorAction SilentlyContinue";
    format!(
        "$one = New-Object Threading.Mutex($false, 'Local\\CodeArenaUpdate'); \
         if (-not $one.WaitOne(0)) {{ exit }}; \
         {here} | Wait-Process -Timeout 60 -ErrorAction SilentlyContinue; \
         if ({here}) {{ exit }}; \
         $said = (& {} {} 2>&1 | Out-String); \
         [IO.File]::WriteAllText({}, $said)",
        q(&run.program.to_string_lossy()),
        words.join(" "),
        q(&said.to_string_lossy()),
    )
}

/// Runs it, its words kept in the file `into` meanwhile (a manager may leave a helper behind that keeps a pipe open),
/// and gives what it said (both its outputs); why not when it did not start, did not end within `most`, or
/// ended with a failure.
pub fn run(run: &Run, into: &Path, most: Duration) -> Result<String, String> {
    let name = run.program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let out = std::fs::File::create(into).map_err(|e| format!("{name} was not started: {e}"))?;
    let (one, two) = (out.try_clone(), out.try_clone());
    let (Ok(one), Ok(two)) = (one, two) else { return Err(format!("{name} was not started: no file for its words")) };
    let mut c = Command::new(&run.program);
    c.args(&run.args).envs(run.env.iter().copied()).stdin(Stdio::null()).stdout(one).stderr(two);
    crate::resident::quiet(&mut c);
    let mut child = c.spawn().map_err(|e| format!("{name} was not started: {e}"))?;
    let until = Instant::now() + most;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let said = std::fs::read(into).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let _ = std::fs::remove_file(into);
    match status {
        Some(s) if s.success() => Ok(said),
        Some(s) => Err(match s.code() {
            Some(code) => format!("{name} ended with {code}: {}", last_words(&said)),
            None => format!("{name} was ended: {}", last_words(&said)),
        }),
        None => Err(format!("{name} did not end within {} minutes, and was ended.", most.as_secs() / 60)),
    }
}

/// The last thing a program said, in one line of at most 300 characters.
pub fn last_words(said: &str) -> String {
    let line = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("it said nothing");
    line.chars().filter(|c| !c.is_control()).take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Homebrew's paths are those of macOS and Linux: it is on no other system.
    #[cfg(unix)]
    #[test]
    fn homebrew_is_the_one_that_installed_it_and_is_given_one_formula() {
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("Cellar/code-arena/2.13.0/bin/code-arena");
        assert_eq!(homebrew(&exe), None, "no brew there");
        std::fs::create_dir_all(dir.path().join("bin")).expect("bin");
        std::fs::write(dir.path().join("bin/brew"), "").expect("brew");
        let [update, upgrade] = homebrew(&exe).expect("found");
        assert_eq!(update.program, dir.path().join("bin/brew"));
        assert_eq!(update.args, ["update"]);
        assert_eq!(upgrade.args, ["upgrade", "--formula", "code-arena"]);
        for set in ["HOMEBREW_NO_AUTO_UPDATE", "HOMEBREW_NO_INSTALL_CLEANUP", "HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK"]
        {
            assert!(upgrade.env.contains(&(set, "1")), "{set}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_version_the_person_chose_of_homebrews_stays() {
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("Cellar/code-arena/2.13.0/bin/code-arena");
        assert_eq!(chosen(Manager::Homebrew, &exe), None);
        let old = dir.path().join("Cellar/code-arena@2.4.1/2.4.1/bin/code-arena");
        assert!(chosen(Manager::Homebrew, &old).expect("chosen").contains("code-arena@2.4.1"));
        std::fs::create_dir_all(dir.path().join("var/homebrew/pinned/code-arena")).expect("pinned");
        assert!(chosen(Manager::Homebrew, &exe).expect("pinned").contains("brew pin"));
    }

    #[test]
    fn a_version_the_person_chose_of_scoops_stays() {
        let dir = tempfile::tempdir().expect("dir");
        let app = dir.path().join("current");
        std::fs::create_dir_all(&app).expect("app");
        let exe = app.join("code-arena.exe");
        for (json, stays) in [
            (r#"{"bucket": "code-arena", "architecture": "64bit"}"#, false),
            (r#"{"bucket": "code-arena", "hold": true}"#, true),
            (r#"{"url": "C:\\x\\code-arena.json", "architecture": "64bit"}"#, true),
        ] {
            std::fs::write(app.join("install.json"), json).expect("json");
            assert_eq!(chosen(Manager::Scoop, &exe).is_some(), stays, "{json}");
        }
    }

    #[test]
    fn scoop_and_winget_are_found_from_the_programs_path() {
        let scoop = r"D:\Apps\Scoop\apps\code-arena\current\code-arena.exe";
        let run = at_end(Manager::Scoop, Path::new(scoop)).expect("scoop");
        assert_eq!(run.program, Path::new(r"D:\Apps\scoop\shims\scoop.cmd"));
        assert_eq!(run.args, ["update", "code-arena"]);
        let packages = r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\Binchitects.CodeArena_x\code-arena.exe";
        let run = at_end(Manager::Winget, Path::new(packages)).expect("winget");
        assert_eq!(run.program, Path::new(r"C:\Users\a\AppData\Local\Microsoft\WindowsApps\winget.exe"));
        assert!(run.args.contains(&"Binchitects.CodeArena".to_string()));
        assert!(!run.args.iter().any(|a| a.contains("accept") || a == "--all"), "{:?}", run.args);
        assert!(!for_everyone(Manager::Winget, Path::new(packages)));
        assert!(for_everyone(Manager::Winget, Path::new(r"C:\Program Files\WinGet\Packages\x\code-arena.exe")));
        assert!(for_everyone(
            Manager::Scoop,
            Path::new(r"C:\ProgramData\scoop\apps\code-arena\current\code-arena.exe")
        ));
        assert!(!for_everyone(Manager::Scoop, Path::new(scoop)));
    }

    #[test]
    fn the_script_waits_for_the_last_code_arena_and_a_name_ends_no_string() {
        let run = Run { program: r"C:\Users\O'Neil\scoop.cmd".into(), args: vec!["update".into()], env: Vec::new() };
        let s = script(&run, Path::new(r"C:\d\said.txt"));
        assert!(s.contains(r"& 'C:\Users\O''Neil\scoop.cmd' 'update'"), "{s}");
        let (wait, go) = (s.find("Wait-Process").expect("waits"), s.find("& 'C:").expect("runs"));
        assert!(wait < go && s[wait..go].contains("exit"), "{s}");
    }

    #[test]
    fn powershell_is_windows_own_and_not_one_on_the_search_path() {
        let dir = tempfile::tempdir().expect("dir");
        assert_eq!(powershell(Some(dir.path())), Path::new("powershell.exe"), "none there");
        assert_eq!(powershell(None), Path::new("powershell.exe"));
        let home = dir.path().join("System32").join("WindowsPowerShell").join("v1.0");
        std::fs::create_dir_all(&home).expect("folder");
        std::fs::write(home.join("powershell.exe"), "").expect("program");
        assert_eq!(powershell(Some(dir.path())), home.join("powershell.exe"));
    }

    #[cfg(unix)]
    #[test]
    fn what_a_manager_says_and_how_it_ends_is_known() {
        let sh = |script: &str| Run {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![("A", "b")],
        };
        let dir = tempfile::tempdir().expect("dir");
        let into = dir.path().join("said");
        assert_eq!(run(&sh("echo one; echo $A >&2"), &into, MOST).expect("ok"), "one\nb\n");
        let e = run(&sh("echo 'Error: no such formula'; echo; exit 3"), &into, MOST).expect_err("fails");
        assert_eq!(e, "sh ended with 3: Error: no such formula");
        let e = run(&sh("exec sleep 600"), &into, Duration::ZERO).expect_err("too long");
        assert!(e.contains("did not end"), "{e}");
        let gone = Run { program: "/nowhere/brew".into(), args: vec![], env: vec![] };
        assert!(run(&gone, &into, MOST).expect_err("gone").contains("brew was not started"));
    }
}
