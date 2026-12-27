//! The program as the VS Code extension's package holds it: with a file beside it that says so. It replaces nothing of
//! its own, says that VS Code updates it, and leaves nothing behind that points into its folder.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Inside {
    home: tempfile::TempDir,
    bin: PathBuf,
}

impl Inside {
    fn new() -> Inside {
        let home = tempfile::tempdir().expect("home");
        let bin = home.path().join("extensions/binchitects.binchitects-code-arena-9.9.9-linux-x64/bin");
        std::fs::create_dir_all(&bin).expect("folder");
        let inside = Inside { home, bin };
        copied(&inside.program());
        std::fs::write(inside.bin.join("installed-by"), "vscode\n").expect("written");
        inside
    }

    fn program(&self) -> PathBuf {
        self.bin.join(if cfg!(windows) { "code-arena.exe" } else { "code-arena" })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.program());
        c.args(args).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost").stdin(Stdio::null());
        c.env("HOME", self.home.path()).env("USERPROFILE", self.home.path());
        // Its own files in the test's folder on every system: Windows does not ask HOME where they are.
        c.env("CODE_ARENA_HOME", self.home.path().join("ca"));
        for v in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "ARENA_URL", "ARENA_API_KEY"] {
            c.env_remove(v);
        }
        c
    }

    /// What it says, on both its outputs, and its exit code.
    fn says(&self, args: &[&str]) -> (String, i32) {
        let o = self.command(args).output().expect("it runs");
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        (said, o.status.code().unwrap_or(-1))
    }

    fn beside(&self) -> Vec<String> {
        names(&self.bin)
    }
}

/// The program copied by a process of its own: a file this one wrote may still be held open by a child another test is
/// starting, and running it then fails with "Text file busy".
fn copied(to: &Path) {
    let built = env!("CARGO_BIN_EXE_code-arena");
    if cfg!(windows) {
        std::fs::copy(built, to).expect("copied");
    } else {
        assert!(Command::new("cp").arg(built).arg(to).status().expect("cp runs").success());
    }
}

fn names(folder: &Path) -> Vec<String> {
    let read = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<String> = read.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    all.sort();
    all
}

#[test]
fn it_says_that_vs_code_updates_it_and_replaces_nothing() {
    let inside = Inside::new();
    let was = inside.beside();
    // One line, as every program that reads it expects.
    assert_eq!(inside.says(&["--version"]).0.trim_end(), format!("code-arena {}", env!("CARGO_PKG_VERSION")));
    let (said, code) = inside.says(&["version"]);
    assert!(code == 0 && said.contains("VS Code updates it"), "{said}");
    for args in [&["update"][..], &["update", "--check"]] {
        let (said, code) = inside.says(args);
        assert!(code == 1 && said.contains("VS Code updates it") && said.contains("nothing changed"), "{said}");
    }
    assert_eq!(inside.beside(), was);
}

#[test]
fn nothing_that_lasts_is_made_to_point_into_its_folder() {
    let inside = Inside::new();
    for args in [
        &["install"][..],
        &["uninstall"],
        &["pet", "stay"],
        &["pet", "login", "on"],
        &["schedule", "install"],
        &["schedule", "install", "--files-only"],
        &["acp", "--print-config"],
    ] {
        let (said, code) = inside.says(args);
        assert!(code == 1 && said.contains("the VS Code extension's own"), "{args:?}: {code} {said}");
    }
    #[cfg(unix)]
    for made in
        [".config/autostart", ".config/systemd", ".local/share/applications", "Library/LaunchAgents", "Applications"]
    {
        assert!(!inside.home.path().join(made).exists(), "{made}");
    }
}

#[test]
fn the_driver_ends_with_its_editor_and_leaves_no_file_beside_the_program() {
    let inside = Inside::new();
    let was = inside.beside();
    // The editor is gone at once: the driver's input is at its end.
    let mut driver = inside.command(&["ide", "--stdio", "--client", "vscode"]);
    let done = driver.current_dir(inside.home.path()).output().expect("it runs and ends");
    assert!(String::from_utf8_lossy(&done.stdout).contains("remote_hello"), "{done:?}");
    assert_eq!(inside.beside(), was, "its log is in the data folder");
}
