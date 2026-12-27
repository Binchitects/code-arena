//! What starts at login: this user's own entries with the desktop. The PET (`code-arena pet stay --login`), and the
//! process phones are answered by (`code-arena phone serve`), each a [`Starts`] with names of its own.
//!
//! - Linux: `~/.config/autostart/code-arena-pet.desktop`. A desktop's own settings may turn it off in the file.
//! - macOS: `~/Library/LaunchAgents/dev.code-arena.pet.plist`, read at the next login; it is started once then, and
//!   not again when it ends.
//! - Windows: a value of the user's `Run` key, set by `reg.exe`. It runs `code-arena-ide.exe --pet`, which has no
//!   console.
//!
//! The files are made from the pure functions below. A `CODE_ARENA_HOME` is not known to a desktop, so with one there
//! is no start at login.

use std::path::{Path, PathBuf};

use crate::desktop::{self, MADE_BY};

/// One thing that starts at login.
#[derive(Clone, Copy, Debug)]
pub struct Starts {
    /// How it is called in what is said.
    what: &'static str,
    /// Linux' entry: its file, its name and what it says of itself.
    file: &'static str,
    name: &'static str,
    comment: &'static str,
    /// macOS' label, which is its file's name too, and how much it may ask of the computer.
    label: &'static str,
    sort: &'static str,
    /// Windows' value, and what the program with no console is given.
    value: &'static str,
    flag: &'static str,
    /// What `code-arena` is given elsewhere.
    args: &'static [&'static str],
}

pub const PET: Starts = Starts {
    what: "The PET does",
    file: "code-arena-pet.desktop",
    name: "Code Arena PET",
    comment: "The PET, with its icon in the tray",
    label: "dev.code-arena.pet",
    sort: "Interactive",
    value: "CodeArenaPet",
    flag: "--pet",
    args: &["pet", "stay", "--login"],
};

pub const PHONE: Starts = Starts {
    what: "What answers phones does",
    file: "code-arena-phone.desktop",
    name: "Code Arena for phones",
    comment: "Answers the phones paired with this computer",
    label: "dev.code-arena.phone",
    sort: "Background",
    value: "CodeArenaPhone",
    flag: "--phone",
    args: &["phone", "serve"],
};

const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

impl Starts {
    /// The desktop's entry for `program`, this one.
    pub fn entry(&self, program: &Path) -> String {
        let exec = desktop::exec_line(program, self.args);
        format!(
            "[Desktop Entry]\n# {MADE_BY}\nType=Application\nName={}\nComment={}\nExec={exec}\nTryExec={}\n\
             Icon=code-arena\nTerminal=false\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n",
            self.name,
            self.comment,
            program.display()
        )
    }

    /// macOS' agent for `program`. What it starts in its place (a newer one) stays when it ends, and it finds the tools a
    /// terminal finds: what is started at login has the system's own folders alone.
    pub fn agent(&self, program: &Path) -> String {
        let home = dirs::home_dir().unwrap_or_default();
        let path = desktop::xml_escape(&format!(
            "/usr/local/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/bin:/bin:/usr/sbin:/sbin:{0}/.cargo/bin:{0}/.local/bin",
            home.display()
        ));
        let args: String = self.args.iter().map(|a| format!("\t\t<string>{a}</string>\n")).collect();
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<!-- {MADE_BY} -->\n<plist version=\"1.0\">\n<dict>\n\
             \t<key>Label</key>\n\t<string>{}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\
             \t\t<string>{}</string>\n{args}\t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\
             \t<false/>\n\t<key>AbandonProcessGroup</key>\n\t<true/>\n\t<key>EnvironmentVariables</key>\n\t<dict>\n\
             \t\t<key>PATH</key>\n\t\t<string>{path}</string>\n\t</dict>\n\t<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>\n\t<key>ProcessType</key>\n\
             \t<string>{}</string>\n</dict>\n</plist>\n",
            self.label,
            desktop::xml_escape(&program.to_string_lossy()),
            self.sort
        )
    }

    /// The `reg.exe` run that sets the `Run` value for `ide`, the program without a console.
    pub fn reg_add(&self, ide: &Path) -> Vec<String> {
        ["add", RUN, "/v", self.value, "/t", "REG_SZ", "/d", &format!("\"{}\" {}", ide.display(), self.flag), "/f"]
            .map(str::to_string)
            .to_vec()
    }

    fn reg(&self, verb: &str) -> Vec<String> {
        let mut args = [verb, RUN, "/v", self.value].map(str::to_string).to_vec();
        if verb == "delete" {
            args.push("/f".into());
        }
        args
    }

    /// The file it is, on systems that keep it in one.
    fn at(&self) -> Option<PathBuf> {
        if cfg!(target_os = "macos") {
            return Some(dirs::home_dir()?.join("Library/LaunchAgents").join(format!("{}.plist", self.label)));
        }
        Some(dirs::config_dir()?.join("autostart").join(self.file))
    }

    fn portable(&self) -> Result<(), String> {
        match ca_settings::Env::from_process().get("CODE_ARENA_HOME") {
            Some(_) => {
                Err(format!("{} not start at login with a CODE_ARENA_HOME: the desktop does not know it.", self.what))
            }
            None => Ok(()),
        }
    }

    /// Whether its entry is there, turned off by the desktop or not; or why there can be none.
    pub fn there(&self) -> Result<bool, String> {
        self.portable()?;
        if cfg!(windows) {
            return Ok(desktop::run("reg.exe", &self.reg("query")).is_ok());
        }
        Ok(self.at().ok_or(NO_FOLDERS)?.exists())
    }

    /// Whether it starts at login; or why it cannot.
    pub fn is_on(&self) -> Result<bool, String> {
        self.portable()?;
        if cfg!(windows) {
            return self.there();
        }
        Ok(std::fs::read_to_string(self.at().ok_or(NO_FOLDERS)?).is_ok_and(|t| starts(&t)))
    }

    /// It starts at login from now on, or no longer.
    pub fn set(&self, on: bool) -> Result<(), String> {
        if let Some(why) = crate::installed::not_inside("a start at login").filter(|_| on) {
            return Err(why);
        }
        self.portable()?;
        if cfg!(windows) {
            let args = if on { self.reg_add(&program()?) } else { self.reg("delete") };
            if !on && !self.is_on()? {
                return Ok(());
            }
            return desktop::run("reg.exe", &args).map_err(|e| format!("{e:#}"));
        }
        let file = self.at().ok_or(NO_FOLDERS)?;
        let said = |e: std::io::Error| format!("{}: {e}", file.display());
        if !on {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(said(e)),
                _ => Ok(()),
            };
        }
        self.write(&file, &program()?).map_err(said)
    }

    fn write(&self, file: &Path, program: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, if cfg!(target_os = "macos") { self.agent(program) } else { self.entry(program) })
    }

    /// The entry made here for a program that is there no more, made for this one: a copy of Code Arena moved, or put in
    /// another way.
    pub fn repair(&self) {
        if self.portable().is_err() || cfg!(windows) || ca_core::inside::vscode() {
            return;
        }
        if let (Some(file), Ok(program)) = (self.at(), program())
            && let Ok(text) = std::fs::read_to_string(&file)
            && moved(&text)
            && let Err(e) = self.write(&file, &program)
        {
            crate::log::line(&format!("{}: {e}", file.display()));
        }
    }
}

const NO_FOLDERS: &str = "This user's folders could not be found.";

/// Whether what an entry's file says still starts it: a desktop's settings write one of these when it is turned off.
fn starts(entry: &str) -> bool {
    !entry.lines().any(|l| {
        let l = l.replace(' ', "");
        l.eq_ignore_ascii_case("hidden=true") || l.eq_ignore_ascii_case("x-gnome-autostart-enabled=false")
    })
}

/// The program that is started: on Windows the one without a console.
fn program() -> Result<PathBuf, String> {
    let ide = desktop::ide_program().map_err(|e| format!("{e:#}"))?;
    let program = if cfg!(windows) { ide } else { ide.with_file_name("code-arena") };
    if !program.is_file() {
        return Err(format!("{} is not there: it comes with Code Arena.", program.display()));
    }
    Ok(program)
}

/// Whether an entry of ours starts a program that is there no more.
fn moved(entry: &str) -> bool {
    let program = |before: &str, after: &str| Some(entry.split_once(before)?.1.split_once(after)?.0.to_string());
    let at = program("\nTryExec=", "\n").or_else(|| program("<array>\n\t\t<string>", "</string>"));
    entry.contains(MADE_BY) && starts(entry) && at.is_some_and(|p| !Path::new(&p).exists())
}

/// Whether the PET starts at login; or why it cannot.
pub fn is_on() -> Result<bool, String> {
    PET.is_on()
}

/// The PET starts at login from now on, or no longer.
pub fn set(on: bool) -> Result<(), String> {
    PET.set(on)
}

/// [`Starts::repair`] for the PET's.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn repair() {
    PET.repair();
}

/// `code-arena pet login on|off|status`: its exit code.
pub fn command(how: crate::pet_cli::Login) -> i32 {
    use crate::pet_cli::Login;
    let done = match how {
        Login::On => set(true).map(|()| "The PET comes when you log in."),
        Login::Off => set(false).map(|()| "The PET does not come when you log in."),
        Login::Status => is_on().map(|on| if on { "on" } else { "off" }),
    };
    match done {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktops_entry_starts_the_one_that_stays_until_the_desktop_turns_it_off() {
        let text = PET.entry(Path::new("/opt/my apps/code-arena"));
        assert!(text.contains("\nExec=\"/opt/my apps/code-arena\" pet stay --login\n"), "{text}");
        assert!(text.contains("\nTryExec=/opt/my apps/code-arena\n") && text.contains(MADE_BY));
        assert!(starts(&text));
        assert!(!starts(&text.replace("enabled=true", "enabled=false")));
        assert!(!starts(&(text + "Hidden = true\n")));
    }

    #[test]
    fn macos_starts_it_once_and_windows_by_the_program_with_no_console() {
        let text = PET.agent(Path::new("/Users/a & b/code-arena"));
        assert!(text.contains("<string>/Users/a &amp; b/code-arena</string>\n\t\t<string>pet</string>"), "{text}");
        assert!(text.contains("<key>KeepAlive</key>\n\t<false/>") && text.contains("Aqua"));
        // The one it makes room for lives on, and what it runs finds the tools of a terminal.
        assert!(text.contains("<key>AbandonProcessGroup</key>\n\t<true/>"), "{text}");
        assert!(text.contains("<string>/usr/local/bin:/opt/homebrew/bin:") && text.contains("/.cargo/bin:"), "{text}");
        let add = PET.reg_add(Path::new(r"C:\Program Files\ca\code-arena-ide.exe"));
        assert_eq!(add[7], r#""C:\Program Files\ca\code-arena-ide.exe" --pet"#);
        assert_eq!(PET.reg("delete"), ["delete", RUN, "/v", "CodeArenaPet", "/f"]);
        assert_eq!(PET.reg("query"), ["query", RUN, "/v", "CodeArenaPet"]);
    }

    #[test]
    fn what_answers_phones_has_an_entry_of_its_own_that_starts_its_process() {
        let program = Path::new("/opt/my apps/code-arena");
        let text = PHONE.entry(program);
        assert!(text.contains("\nExec=\"/opt/my apps/code-arena\" phone serve\n") && starts(&text), "{text}");
        let text = PHONE.agent(program);
        let args = "<string>/opt/my apps/code-arena</string>\n\t\t<string>phone</string>\n\t\t<string>serve</string>\n\t</array>";
        assert!(text.contains(args) && text.contains("<string>dev.code-arena.phone</string>"), "{text}");
        assert_eq!(PHONE.reg_add(Path::new(r"C:\ca\code-arena-ide.exe"))[7], r#""C:\ca\code-arena-ide.exe" --phone"#);
        assert_ne!(PHONE.reg("delete"), PET.reg("delete"));
        let names = |s: &Starts| [s.file, s.label, s.value];
        assert!(names(&PET).iter().all(|n| !names(&PHONE).contains(n)));
    }

    #[test]
    fn only_an_entry_of_ours_whose_program_is_gone_is_made_again() {
        let folder = tempfile::tempdir().expect("folder");
        let program = folder.path().join("code-arena");
        for text in [PET.entry(&program), PET.agent(&program), PHONE.entry(&program), PHONE.agent(&program)] {
            std::fs::write(&program, "").expect("written");
            assert!(!moved(&text), "it is there");
            std::fs::remove_file(&program).expect("removed");
            assert!(moved(&text));
            assert!(!moved(&text.replace(MADE_BY, "")), "another's");
        }
        assert!(!moved(&(PET.entry(&program) + "Hidden=true\n")), "turned off by the person");
    }
}
