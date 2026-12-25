//! The PET at login: this user's own entry with the desktop, which runs `code-arena pet stay --login`.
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

const NAME: &str = "code-arena-pet.desktop";
const LABEL: &str = "dev.code-arena.pet";
const RUN: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "CodeArenaPet";

/// The desktop's entry for `program`, this one.
pub fn entry(program: &Path) -> String {
    let exec = desktop::exec_line(program, &["pet", "stay", "--login"]);
    format!(
        "[Desktop Entry]\n# {MADE_BY}\nType=Application\nName=Code Arena PET\nComment=The PET, with its icon in the \
         tray\nExec={exec}\nTryExec={}\nIcon=code-arena\nTerminal=false\nNoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n",
        program.display()
    )
}

/// macOS' agent for `program`.
pub fn agent(program: &Path) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<!-- {MADE_BY} -->\n<plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key>\n\t<string>{LABEL}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\
         \t\t<string>{}</string>\n\t\t<string>pet</string>\n\t\t<string>stay</string>\n\t\t<string>--login</string>\n\
         \t</array>\n\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<false/>\n\
         \t<key>LimitLoadToSessionType</key>\n\t<string>Aqua</string>\n\t<key>ProcessType</key>\n\
         \t<string>Interactive</string>\n</dict>\n</plist>\n",
        desktop::xml_escape(&program.to_string_lossy())
    )
}

/// The `reg.exe` run that sets the `Run` value for `ide`, the program without a console.
pub fn reg_add(ide: &Path) -> Vec<String> {
    ["add", RUN, "/v", VALUE, "/t", "REG_SZ", "/d", &format!("\"{}\" --pet", ide.display()), "/f"]
        .map(str::to_string)
        .to_vec()
}

fn reg(verb: &str) -> Vec<String> {
    let mut args = [verb, RUN, "/v", VALUE].map(str::to_string).to_vec();
    if verb == "delete" {
        args.push("/f".into());
    }
    args
}

/// Whether what an entry's file says still starts it: a desktop's settings write one of these when it is turned off.
fn starts(entry: &str) -> bool {
    !entry.lines().any(|l| {
        let l = l.replace(' ', "");
        l.eq_ignore_ascii_case("hidden=true") || l.eq_ignore_ascii_case("x-gnome-autostart-enabled=false")
    })
}

/// The file it is, on systems that keep it in one.
fn file() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return Some(dirs::home_dir()?.join("Library/LaunchAgents").join(format!("{LABEL}.plist")));
    }
    Some(dirs::config_dir()?.join("autostart").join(NAME))
}

fn portable() -> Result<(), String> {
    match ca_settings::Env::from_process().get("CODE_ARENA_HOME") {
        Some(_) => Err("The PET does not start at login with a CODE_ARENA_HOME: the desktop does not know it.".into()),
        None => Ok(()),
    }
}

/// Whether it starts at login; or why it cannot.
pub fn is_on() -> Result<bool, String> {
    portable()?;
    if cfg!(windows) {
        return Ok(desktop::run("reg.exe", &reg("query")).is_ok());
    }
    let file = file().ok_or("This user's folders could not be found.")?;
    Ok(std::fs::read_to_string(file).is_ok_and(|t| starts(&t)))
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

/// It starts at login from now on, or no longer.
pub fn set(on: bool) -> Result<(), String> {
    portable()?;
    if let Some(why) = crate::installed::not_inside("a start at login").filter(|_| on) {
        return Err(why);
    }
    if cfg!(windows) {
        let args = if on { reg_add(&program()?) } else { reg("delete") };
        if !on && !is_on()? {
            return Ok(());
        }
        return desktop::run("reg.exe", &args).map_err(|e| format!("{e:#}"));
    }
    let file = file().ok_or("This user's folders could not be found.")?;
    let said = |e: std::io::Error| format!("{}: {e}", file.display());
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(said(e)),
            _ => Ok(()),
        };
    }
    write(&file, &program()?).map_err(said)
}

fn write(file: &Path, program: &Path) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, if cfg!(target_os = "macos") { agent(program) } else { entry(program) })
}

/// The entry made here for a program that is there no more, made for this one: a copy of Code Arena moved, or put in
/// another way.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn repair() {
    if portable().is_err() || cfg!(windows) || ca_core::inside::vscode() {
        return;
    }
    if let (Some(file), Ok(program)) = (file(), program())
        && let Ok(text) = std::fs::read_to_string(&file)
        && moved(&text)
        && let Err(e) = write(&file, &program)
    {
        crate::log::line(&format!("{}: {e}", file.display()));
    }
}

/// Whether an entry of ours starts a program that is there no more.
fn moved(entry: &str) -> bool {
    let program = |before: &str, after: &str| Some(entry.split_once(before)?.1.split_once(after)?.0.to_string());
    let at = program("\nTryExec=", "\n").or_else(|| program("<array>\n\t\t<string>", "</string>"));
    entry.contains(MADE_BY) && starts(entry) && at.is_some_and(|p| !Path::new(&p).exists())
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
        let text = entry(Path::new("/opt/my apps/code-arena"));
        assert!(text.contains("\nExec=\"/opt/my apps/code-arena\" pet stay --login\n"), "{text}");
        assert!(text.contains("\nTryExec=/opt/my apps/code-arena\n") && text.contains(MADE_BY));
        assert!(starts(&text));
        assert!(!starts(&text.replace("enabled=true", "enabled=false")));
        assert!(!starts(&(text + "Hidden = true\n")));
    }

    #[test]
    fn macos_starts_it_once_and_windows_by_the_program_with_no_console() {
        let text = agent(Path::new("/Users/a & b/code-arena"));
        assert!(text.contains("<string>/Users/a &amp; b/code-arena</string>\n\t\t<string>pet</string>"), "{text}");
        assert!(text.contains("<key>KeepAlive</key>\n\t<false/>") && text.contains("Aqua"));
        let add = reg_add(Path::new(r"C:\Program Files\ca\code-arena-ide.exe"));
        assert_eq!(add[7], r#""C:\Program Files\ca\code-arena-ide.exe" --pet"#);
        assert_eq!(reg("delete"), ["delete", RUN, "/v", VALUE, "/f"]);
        assert_eq!(reg("query"), ["query", RUN, "/v", VALUE]);
    }

    #[test]
    fn only_an_entry_of_ours_whose_program_is_gone_is_made_again() {
        let folder = tempfile::tempdir().expect("folder");
        let program = folder.path().join("code-arena");
        for made in [entry, agent] {
            let text = made(&program);
            std::fs::write(&program, "").expect("written");
            assert!(!moved(&text), "it is there");
            std::fs::remove_file(&program).expect("removed");
            assert!(moved(&text));
            assert!(!moved(&text.replace(MADE_BY, "")), "another's");
        }
        assert!(!moved(&(entry(&program) + "Hidden=true\n")), "turned off by the person");
    }
}
