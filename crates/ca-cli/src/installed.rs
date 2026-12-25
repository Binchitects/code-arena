//! How this Code Arena was installed, told from where its program is: by a package manager (apt, dnf, pacman,
//! Homebrew, winget, Scoop, Chocolatey, Nix), with the VS Code extension that holds it, by `install.sh` or
//! `install.ps1`, by `cargo install`, from an archive unpacked by hand, or run from a build folder. A package manager owns the files it installed: Code Arena must not
//! replace them behind its back, so the updater refuses and says which command updates it.

use std::path::Path;

/// The file a Linux package (.deb, .rpm, the AUR's) puts at `/usr/share/code-arena/installed-by`, holding the
/// manager's short name (`apt`, `dnf`, `pacman`), so that a program in `/usr/bin` can say which one owns it.
pub const MARKER: &str = "/usr/share/code-arena/installed-by";

/// The package manager that owns the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Apt,
    Dnf,
    Pacman,
    Homebrew,
    Winget,
    Scoop,
    Chocolatey,
    Nix,
    /// VS Code: the program inside its extension ([`ca_core::inside`]).
    VsCode,
    /// A program in `/usr/bin` that no marker names: some system package.
    System,
}

impl Manager {
    /// The name said to a person.
    pub fn name(self) -> &'static str {
        match self {
            Manager::Apt => "apt",
            Manager::Dnf => "dnf",
            Manager::Pacman => "pacman (the AUR)",
            Manager::Homebrew => "Homebrew",
            Manager::Winget => "winget",
            Manager::Scoop => "Scoop",
            Manager::Chocolatey => "Chocolatey",
            Manager::Nix => "Nix",
            Manager::VsCode => "VS Code",
            Manager::System => "your system's package manager",
        }
    }

    /// The command that brings it up to date.
    pub fn update_command(self) -> &'static str {
        match self {
            Manager::Apt => "sudo apt update && sudo apt install --only-upgrade code-arena",
            Manager::Dnf => "sudo dnf upgrade code-arena",
            Manager::Pacman => "yay -Syu code-arena-bin (or your AUR helper's equivalent)",
            Manager::Homebrew => "brew upgrade code-arena",
            Manager::Winget => "winget upgrade Binchitects.CodeArena",
            Manager::Scoop => "scoop update code-arena",
            Manager::Chocolatey => "choco upgrade code-arena",
            Manager::Nix => "nix profile upgrade code-arena (or update the package in your Nix configuration)",
            Manager::VsCode => "VS Code, which updates the Code Arena extension it comes with (Extensions view)",
            Manager::System => "the package manager that installed it",
        }
    }

    fn of_marker(text: &str) -> Manager {
        match text.trim() {
            "apt" => Manager::Apt,
            "dnf" => Manager::Dnf,
            "pacman" => Manager::Pacman,
            _ => Manager::System,
        }
    }
}

/// How this program got here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Package(Manager),
    /// `install.sh` or `install.ps1` (or `CODE_ARENA_INSTALL_DIR`).
    Script,
    Cargo,
    /// Run from a cargo build folder.
    Build,
    /// Put on this host by a window on another computer (`~/.code-arena/bin/code-arena-2.13.0`), which brings its own
    /// version.
    Window,
    /// Unpacked from a release archive by hand, or put anywhere else.
    Archive,
}

impl Way {
    /// A line for `--version`, `version` and `doctor`.
    pub fn describe(self) -> String {
        match self {
            Way::Package(Manager::VsCode) => {
                "the VS Code extension's own; VS Code updates it with the extension (Extensions view)".into()
            }
            Way::Package(m) => format!("installed by {}; update it with: {}", m.name(), m.update_command()),
            Way::Script => "installed by the install script; update it with: code-arena update".into(),
            Way::Cargo => "installed by cargo install; update it with: cargo install --git \
                 https://github.com/Binchitects/code-arena --locked --force ca-cli"
                .into(),
            Way::Build => "run from a build folder; build it again to update it".into(),
            Way::Window => "put here by a window on another computer, which brings its own version".into(),
            Way::Archive => "installed from an archive; update it with: code-arena update".into(),
        }
    }

    /// The package manager that owns the program, if one does.
    pub fn manager(self) -> Option<Manager> {
        match self {
            Way::Package(m) => Some(m),
            _ => None,
        }
    }

    /// What the updater says instead of replacing a package manager's file.
    pub fn refusal(self) -> Option<String> {
        if self == Way::Window {
            return Some(
                "A window on another computer put this Code Arena here and brings its own version: update Code Arena \
                 there. Nothing changed."
                    .into(),
            );
        }
        self.manager().map(|m| match m {
            Manager::VsCode => "This Code Arena is the VS Code extension's own: nothing changed. VS Code updates it \
                                with the extension (Extensions view, Code Arena)."
                .into(),
            m => format!(
                "Code Arena was installed by {}, which owns its files: nothing changed. Update it with: {}",
                m.name(),
                m.update_command()
            ),
        })
    }
}

/// How the program at `exe` was installed. `install_dir` is `CODE_ARENA_INSTALL_DIR`; `marker` reads a file's text.
/// Pure: the caller passes the system's answers, so every case is tested on any system.
pub fn detect(exe: &Path, install_dir: Option<&str>, marker: &dyn Fn(&str) -> Option<String>) -> Way {
    let lower = exe.to_string_lossy().replace('\\', "/").to_lowercase();
    let has = |part: &str| lower.contains(part);
    let beside = exe.with_file_name(ca_core::inside::MARKER);
    if marker(&beside.to_string_lossy()).is_some_and(|t| t.trim() == ca_core::inside::VSCODE) {
        return Way::Package(Manager::VsCode);
    }
    if crate::log::built_here(exe) {
        return Way::Build;
    }
    let versioned = lower.rsplit('/').next().and_then(|n| n.strip_prefix("code-arena-"));
    if versioned.is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())) {
        return Way::Window;
    }
    if has("/nix/store/") {
        return Way::Package(Manager::Nix);
    }
    if has("/cellar/") || lower.starts_with("/opt/homebrew/") || lower.starts_with("/home/linuxbrew/.linuxbrew/") {
        return Way::Package(Manager::Homebrew);
    }
    if has("/scoop/apps/") || has("/scoop/shims/") {
        return Way::Package(Manager::Scoop);
    }
    if has("/chocolatey/lib/") || has("/chocolatey/bin/") {
        return Way::Package(Manager::Chocolatey);
    }
    if has("/winget/packages/") || has("/winget/links/") {
        return Way::Package(Manager::Winget);
    }
    if has("/.cargo/bin/") {
        return Way::Cargo;
    }
    let own =
        install_dir.map(|d| d.trim().replace('\\', "/").trim_end_matches('/').to_lowercase()).filter(|d| !d.is_empty());
    if has("/.code-arena/bin/")
        || has("/programs/code-arena/")
        || own.is_some_and(|d| lower.starts_with(&format!("{d}/")))
    {
        return Way::Script;
    }
    if lower.starts_with("/usr/bin/") {
        return Way::Package(marker(MARKER).map_or(Manager::System, |t| Manager::of_marker(&t)));
    }
    Way::Archive
}

/// How the running program was installed.
pub fn current() -> Way {
    crate::ide_update::own_exe().map_or(Way::Archive, |exe| of(&exe))
}

/// How the program at `exe` was installed, as this computer has it.
pub fn of(exe: &Path) -> Way {
    let dir = std::env::var("CODE_ARENA_INSTALL_DIR").ok();
    detect(exe, dir.as_deref(), &|p| std::fs::read_to_string(p).ok())
}

/// Why the program inside the VS Code extension does not do `what`, which would point into a folder that VS Code
/// deletes: None for every other program.
pub fn not_inside(what: &str) -> Option<String> {
    ca_core::inside::vscode().then(|| not_inside_said(what))
}

fn not_inside_said(what: &str) -> String {
    format!(
        "This Code Arena is the VS Code extension's own, in a folder that VS Code deletes at an update: {what} is not \
         for it. Install Code Arena on this computer for that: {}#install",
        ca_core::SOURCE
    )
}

/// What `--version` prints: one line, the version, as every program that reads it (the install scripts, the editor
/// extensions, older releases among them) expects. How it was installed is said by `version` and `doctor`.
///
/// One piece of text in the program's file, its line's end with it, so that the version of a program for another
/// system can be read there (`scripts/vsix-program.js`).
pub fn version_text() -> &'static str {
    concat!("code-arena ", env!("CARGO_PKG_VERSION"), "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn way(exe: &str, dir: Option<&str>, marker: Option<&str>) -> Way {
        detect(&PathBuf::from(exe), dir, &|_| marker.map(str::to_string))
    }

    #[test]
    fn each_package_manager_is_known_by_its_path() {
        let p = Way::Package;
        assert_eq!(way("/nix/store/abc-code-arena-2.1.0/bin/code-arena", None, None), p(Manager::Nix));
        assert_eq!(way("/opt/homebrew/Cellar/code-arena/2.1.0/bin/code-arena", None, None), p(Manager::Homebrew));
        assert_eq!(way("/home/linuxbrew/.linuxbrew/bin/code-arena", None, None), p(Manager::Homebrew));
        assert_eq!(way("/usr/local/Cellar/code-arena/2.1.0/bin/code-arena", None, None), p(Manager::Homebrew));
        assert_eq!(way(r"C:\Users\a\scoop\apps\code-arena\current\code-arena.exe", None, None), p(Manager::Scoop));
        assert_eq!(
            way(r"C:\ProgramData\chocolatey\lib\code-arena\tools\code-arena.exe", None, None),
            p(Manager::Chocolatey)
        );
        assert_eq!(
            way(
                r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\Binchitects.CodeArena_x\code-arena.exe",
                None,
                None
            ),
            p(Manager::Winget)
        );
    }

    #[test]
    fn usr_bin_is_the_manager_the_marker_names() {
        assert_eq!(way("/usr/bin/code-arena", None, Some("apt\n")), Way::Package(Manager::Apt));
        assert_eq!(way("/usr/bin/code-arena", None, Some("dnf")), Way::Package(Manager::Dnf));
        assert_eq!(way("/usr/bin/code-arena", None, Some("pacman")), Way::Package(Manager::Pacman));
        assert_eq!(way("/usr/bin/code-arena", None, None), Way::Package(Manager::System));
        assert_eq!(way("/usr/bin/code-arena", None, Some("unknown")), Way::Package(Manager::System));
    }

    #[test]
    fn the_scripts_cargo_archives_and_builds_are_not_packages() {
        assert_eq!(way("/home/a/.code-arena/bin/code-arena", None, None), Way::Script);
        assert_eq!(way(r"C:\Users\a\AppData\Local\Programs\code-arena\code-arena.exe", None, None), Way::Script);
        assert_eq!(way("/srv/tools/code-arena", Some("/srv/tools"), None), Way::Script);
        assert_eq!(way("/srv/tools/code-arena", Some("/srv/tools/"), None), Way::Script);
        assert_eq!(way("/srv/tools/code-arena", Some(""), None), Way::Archive);
        assert_eq!(way("/home/a/.cargo/bin/code-arena", None, None), Way::Cargo);
        assert_eq!(way("/work/target/release/code-arena", None, None), Way::Build);
        assert_eq!(way("/usr/local/bin/code-arena", None, Some("apt")), Way::Archive, "only /usr/bin is a package's");
        assert_eq!(way("/home/a/Downloads/code-arena-2.1.0/code-arena", None, None), Way::Archive);
    }

    #[test]
    fn the_one_inside_the_vs_code_extension_is_known_by_the_file_beside_it_wherever_it_is() {
        let dir = "/home/a/.vscode-server/extensions/binchitects.binchitects-code-arena-2.13.0-linux-x64/bin";
        let exe = PathBuf::from(dir).join("code-arena");
        let beside = PathBuf::from(dir).join("installed-by").to_string_lossy().into_owned();
        let found = detect(&exe, None, &|p| (p == beside).then(|| "vscode\n".to_string()));
        assert_eq!(found, Way::Package(Manager::VsCode));
        assert_eq!(way("/w/target/debug/code-arena", None, Some("vscode")), Way::Package(Manager::VsCode));
        assert_eq!(way("/usr/bin/code-arena", None, Some("apt")), Way::Package(Manager::Apt));
        for said in [found.describe(), found.refusal().expect("refused"), Manager::VsCode.update_command().into()] {
            assert!(said.contains("VS Code") && !said.contains("code-arena update"), "{said}");
        }
        assert_eq!(not_inside("a start at login"), None, "this program is none");
        assert!(not_inside_said("a start at login").contains("a start at login is not for it"));
    }

    #[test]
    fn the_version_is_one_line_with_the_crates_number() {
        assert_eq!(version_text(), format!("code-arena {}\n", ca_core::VERSION));
    }

    #[test]
    fn a_hosts_copy_is_the_windows_to_update() {
        assert_eq!(way("/home/a/.code-arena/bin/code-arena-2.13.0", None, None), Way::Window);
        assert!(Way::Window.refusal().expect("refused").contains("brings its own version"));
        assert_eq!(way("/home/a/.code-arena/bin/code-arena-ide", None, None), Way::Script);
        assert_eq!(way("/home/a/code-arena-2.13.0-linux-x64/code-arena", None, None), Way::Archive);
    }

    #[test]
    fn a_package_refuses_the_updater_with_the_managers_command() {
        let said = way("/usr/bin/code-arena", None, Some("apt")).refusal().expect("refused");
        assert!(said.contains("sudo apt update") && said.contains("nothing changed"), "{said}");
        assert!(way("/home/a/.code-arena/bin/code-arena", None, None).refusal().is_none());
        assert!(way("/x/code-arena", None, None).refusal().is_none());
        let brew = way("/opt/homebrew/bin/code-arena", None, None).describe();
        assert!(brew.contains("Homebrew") && brew.contains("brew upgrade code-arena"), "{brew}");
        assert!(Way::Script.describe().contains("code-arena update"));
    }
}
