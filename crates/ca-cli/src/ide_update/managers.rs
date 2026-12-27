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

/// Where Scoop's own folder begins in the path of a program of its, in small letters.
fn scoops(lower: &str) -> Option<usize> {
    lower.find(r"\scoop\apps\").or_else(|| lower.find(r"\scoop\shims\"))
}

/// The manager's command for Code Arena alone, run once no Code Arena runs.
pub fn at_end(manager: Manager, exe: &Path) -> Option<Run> {
    let text = exe.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    match manager {
        Manager::Scoop => Some(Run {
            program: PathBuf::from(format!(r"{}\scoop\shims\scoop.cmd", &text[..scoops(&lower)?])),
            args: vec!["update".into(), "code-arena".into()],
            env: Vec::new(),
        }),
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

/// What [`script`] looks at beside the manager's command; a test has names of its own, which no other program has.
#[derive(Debug, Clone, Copy)]
pub struct After<'a> {
    /// This program, as it is before the update.
    pub exe: &'a Path,
    pub data: &'a Path,
    /// Where the manager's words are kept.
    pub said: &'a Path,
    /// The names of Code Arena's processes, and of the lock that lets one script work at a time.
    pub names: &'a str,
    pub lock: &'a str,
    /// How long, in seconds, those that are ending have for it.
    pub wait: u32,
}

/// The names of Code Arena's processes on Windows, for PowerShell.
pub const NAMES: &str = "code-arena,code-arena-ide";
/// The lock of [`script`], for all of this person's programs.
pub const LOCK: &str = r"Local\CodeArenaUpdate";

/// What PowerShell does once the last Code Arena is about to end: waits a moment for it, goes away when another is
/// there still some seconds later, and else runs the manager, keeping what it said in `said`.
///
/// The process that answers phones runs for as long as phones are on, so it is no other Code Arena here. Only when
/// nothing else is left it is asked to make room, by the program itself (`phone make-room`, which finds out whether the
/// number in `phone.instance` is that process' still). If it is at work it stays, and nothing is updated now. Else it is
/// waited for, and whatever comes of the update the program that is there then is told that phones are to be answered
/// again (`phone come-back`: not when they were switched off meanwhile); one that does not do it, a file half written
/// among them, is followed by the next of [`programs`]. No answer is not taken for a no: it may be going all the same, and
/// a word to come back does nothing to one that is there.
pub fn script(manager: Manager, run: &Run, after: &After) -> String {
    let q = ca_core::desktop::powershell;
    let path = |p: &Path| q(&p.to_string_lossy());
    let words: Vec<String> = run.args.iter().map(|a| q(a)).collect();
    let quiet = "-ErrorAction SilentlyContinue";
    // Windows' own PowerShell is 5.1. No double quote is in it: it is one argument of a command line.
    [
        format!("$one = New-Object Threading.Mutex($false, {})", q(after.lock)),
        "if (-not $one.WaitOne(0)) { exit }".into(),
        format!("function every {{ Get-Process -Name {} {quiet} }}", after.names),
        format!(
            "function phones {{ try {{ (Get-Content -Raw -LiteralPath {} -ErrorAction Stop | ConvertFrom-Json).pid }} \
             catch {{ }} }}",
            path(&after.data.join(crate::resident::guard::PHONE.file)),
        ),
        "function others { $it = phones; every | Where-Object { $_.Id -ne $it } }".into(),
        // Windows may name a program for a moment longer than it runs, and one asked for a word is gone in a moment.
        "function away($those) { foreach ($n in 1..50) { if (-not (& $those)) { return $true }; \
         Start-Sleep -Milliseconds 100 }; $false }"
            .into(),
        format!("others | Wait-Process -Timeout {} {quiet}", after.wait),
        "if (-not (away others)) { exit }".into(),
        "$it = phones".into(),
        "$asked = [bool](every)".into(),
        format!(
            "if ($asked) {{ & {} phone make-room $it *> $null; if ($LASTEXITCODE -eq 3) {{ exit }}; \
             Wait-Process -Id $it -Timeout {} {quiet} }}",
            path(after.exe),
            after.wait,
        ),
        format!(
            "try {{ if (away every) {{ $said = (& {} {} 2>&1 | Out-String); [IO.File]::WriteAllText({}, $said) }} }} \
             finally {{ if ($asked) {{ $back = $false; foreach ($p in ({} | Select-Object -Unique)) {{ \
             if (-not $back -and (Test-Path -LiteralPath $p)) {{ $global:LASTEXITCODE = 1; \
             try {{ & $p phone come-back *> $null }} catch {{ }}; $back = ($LASTEXITCODE -eq 0) }} }} }} }}",
            path(&run.program),
            words.join(" "),
            path(after.said),
            programs(manager, after.exe),
        ),
    ]
    .join("; ")
}

/// Where the program may be once the manager is through with it, the likeliest first, as PowerShell's list: Scoop has a
/// folder for each version, and `current` leads to the one in use; winget's has the version in a folder's name inside the
/// package's own. This program's own path is the last: with Scoop it is mostly the one in `current` itself, which is not
/// there when an update failed halfway, or was never there (Scoop's `no_junction`), so the versions' own folders are
/// looked through too.
fn programs(manager: Manager, exe: &Path) -> String {
    let q = ca_core::desktop::powershell;
    let text = exe.to_string_lossy();
    let lower = text.to_ascii_lowercase();
    let name = text.rsplit(['\\', '/']).next().unwrap_or_default();
    let own = q(&text);
    // The programs of that name in a folder, the newest first.
    let inside = |folder: &str, depth: &str| {
        format!(
            "@(Get-ChildItem -LiteralPath {} -Filter {} -Recurse{depth} -ErrorAction SilentlyContinue | \
             Sort-Object LastWriteTime -Descending | ForEach-Object {{ $_.FullName }})",
            q(folder),
            q(name),
        )
    };
    match manager {
        Manager::Scoop => match scoops(&lower) {
            Some(at) => {
                let app = format!(r"{}\scoop\apps\code-arena", &text[..at]);
                format!("(@({}) + {} + @({own}))", q(&format!(r"{app}\current\{name}")), inside(&app, " -Depth 1"))
            }
            None => format!("@({own})"),
        },
        Manager::Winget => {
            let packages = r"\microsoft\winget\packages\";
            let package = lower.find(packages).and_then(|at| {
                let from = at + packages.len();
                Some(&text[..from + text[from..].find('\\')?])
            });
            match package {
                Some(folder) => format!("({} + @({own}))", inside(folder, "")),
                None => format!("@({own})"),
            }
        }
        _ => format!("@({own})"),
    }
}

/// Windows' own PowerShell with a script, in no window, on its own: it outlives this program.
pub fn hidden(script: &str, data: &Path) -> Command {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut c = Command::new(powershell(root.as_deref()));
    c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script]);
    // Not in the program's own folder, which Scoop moves.
    c.current_dir(data).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::resident::stays(&mut c);
    c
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

    fn after<'a>(exe: &'a Path, data: &'a Path, said: &'a Path) -> After<'a> {
        After { exe, data, said, names: NAMES, lock: LOCK, wait: 60 }
    }

    /// Where each of `parts` is in `s`: every one after the one before.
    fn in_order(s: &str, parts: &[&str]) {
        let mut at = 0;
        for part in parts {
            at += s[at..].find(part).unwrap_or_else(|| panic!("{part} is not there, or too early: {s}")) + part.len();
        }
    }

    #[test]
    fn the_script_waits_for_the_last_code_arena_and_a_name_ends_no_string() {
        let exe = Path::new(r"C:\Users\O'Neil\scoop\apps\code-arena\2.13.0\code-arena.exe");
        let run = at_end(Manager::Scoop, exe).expect("scoop");
        let s = script(Manager::Scoop, &run, &after(exe, Path::new("d"), Path::new(r"C:\d\said.txt")));
        assert!(s.contains(r"& 'C:\Users\O''Neil\scoop\shims\scoop.cmd' 'update' 'code-arena' 2>&1"), "{s}");
        in_order(&s, &["others | Wait-Process", "if (-not (away others)) { exit }", "& 'C:"]);
        assert!(!s.contains('"') && !s.contains('\n'), "it is one word of a command line: {s}");
    }

    #[test]
    fn what_answers_phones_is_asked_when_nothing_else_is_left_and_is_answered_for_again_after_the_manager() {
        let exe = Path::new(r"C:\Users\a\scoop\apps\code-arena\2.13.0\code-arena.exe");
        let run = at_end(Manager::Scoop, exe).expect("scoop");
        let s = script(Manager::Scoop, &run, &after(exe, Path::new("d"), Path::new("said")));
        in_order(
            &s,
            &[
                "WaitOne(0)) { exit }",
                "if (-not (away others)) { exit }",
                r"& 'C:\Users\a\scoop\apps\code-arena\2.13.0\code-arena.exe' phone make-room $it",
                "if ($LASTEXITCODE -eq 3) { exit }",
                "Wait-Process -Id $it",
                "try { if (away every)",
                r"& 'C:\Users\a\scoop\shims\scoop.cmd' 'update' 'code-arena'",
                "finally { if ($asked)",
                r"@('C:\Users\a\scoop\apps\code-arena\current\code-arena.exe')",
                r"@('C:\Users\a\scoop\apps\code-arena\2.13.0\code-arena.exe')",
                "& $p phone come-back",
                "$back = ($LASTEXITCODE -eq 0)",
            ],
        );
        // One that is there and does not do it is not the last that is asked.
        assert!(s.contains("if (-not $back -and (Test-Path -LiteralPath $p))") && !s.contains("-First 1"), "{s}");
        // Whose number it is, is read from its file, and none is ended by it.
        assert!(s.contains("phone.instance") && s.contains("$_.Id -ne $it") && !s.contains("Stop-Process"), "{s}");
    }

    #[test]
    fn the_new_program_of_scoops_is_in_current_wherever_scoop_is_and_else_in_a_versions_folder() {
        let apps = r"D:\scoop\mine\scoop\apps\code-arena";
        let newest = format!(
            "@(Get-ChildItem -LiteralPath '{apps}' -Filter 'code-arena.exe' -Recurse -Depth 1 -ErrorAction \
             SilentlyContinue | Sort-Object LastWriteTime -Descending | ForEach-Object {{ $_.FullName }})"
        );
        // Scoop starts the one in `current`: with that gone after an update that failed, it is not the only one asked.
        for version in ["2.13.0", "current"] {
            let exe = format!(r"{apps}\{version}\code-arena.exe");
            let all = format!(r"(@('{apps}\current\code-arena.exe') + {newest} + @('{exe}'))");
            assert_eq!(programs(Manager::Scoop, Path::new(&exe)), all);
        }
    }

    #[test]
    fn folders_named_with_spaces_quotes_and_other_alphabets_end_no_string_of_the_script() {
        let home = "C:\\Users\\J\u{fc}rgen O'Neil \u{2019}\u{67e}\u{631}\u{648}\u{698}\u{647} \u{6f1}\u{2018}";
        let exe = format!(r"{home}\scoop\apps\code-arena\current\code-arena.exe");
        let (data, said) = (format!(r"{home}\AppData\Local\code arena"), format!(r"{home}\said it.txt"));
        let run = at_end(Manager::Scoop, Path::new(&exe)).expect("scoop");
        let s = script(Manager::Scoop, &run, &after(Path::new(&exe), Path::new(&data), Path::new(&said)));
        // Every path is one string: each quote of the name, PowerShell's typographic ones too, is there twice.
        let doubled =
            home.replace('\'', "''").replace('\u{2019}', "\u{2019}\u{2019}").replace('\u{2018}', "\u{2018}\u{2018}");
        assert_eq!(s.matches(home).count(), 0, "{s}");
        for inside in [
            format!(r"& '{doubled}\scoop\apps\code-arena\current\code-arena.exe' phone make-room $it"),
            format!(r"& '{doubled}\scoop\shims\scoop.cmd' 'update' 'code-arena'"),
            format!(r"Get-Content -Raw -LiteralPath '{doubled}\AppData\Local\code arena"),
            format!(r"WriteAllText('{doubled}\said it.txt', $said)"),
            format!(r"-LiteralPath '{doubled}\scoop\apps\code-arena' -Filter 'code-arena.exe'"),
        ] {
            assert!(s.contains(&inside), "{inside} is not in {s}");
        }
        assert_eq!(s.matches('\'').count() % 2, 0, "{s}");
        assert!(!s.contains('"') && !s.contains('\n'), "{s}");
        let packages = format!(r"{home}\AppData\Local\Microsoft\WinGet\Packages\Binchitects.CodeArena_x");
        let list = programs(Manager::Winget, Path::new(&format!(r"{packages}\v\code-arena.exe")));
        assert!(
            list.contains(&format!(
                r"-LiteralPath '{doubled}\AppData\Local\Microsoft\WinGet\Packages\Binchitects.CodeArena_x' -Filter"
            )),
            "{list}"
        );
    }

    #[test]
    fn the_new_program_of_wingets_is_the_newest_in_the_packages_own_folder() {
        let folder = r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\Binchitects.CodeArena_x";
        let exe = format!(r"{folder}\code-arena-2.13.0-win-x64\code-arena.exe");
        let s = programs(Manager::Winget, Path::new(&exe));
        in_order(
            &s,
            &[&format!("-LiteralPath '{folder}' -Filter 'code-arena.exe'"), "Descending", &format!("'{exe}'")],
        );
        let link = r"C:\Users\a\AppData\Local\Microsoft\WinGet\Links\code-arena.exe";
        assert_eq!(programs(Manager::Winget, Path::new(link)), format!("@('{link}')"), "the link stays");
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

#[cfg(all(test, windows))]
#[path = "managers_windows_tests.rs"]
mod on_windows;
