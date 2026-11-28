//! Code Arena in the desktop: its shortcuts (the desktop, the Start menu or the applications menu) and "Open in
//! Code Arena" on a folder in the system's file manager, made by `code-arena install` and taken away again by
//! `code-arena uninstall`. Each runs `code-arena-ide` (the program beside this one, which has no console) with
//! `-C FOLDER`.
//!
//! On Windows: two shortcuts (`.lnk`, made by PowerShell's WScript.Shell) and the folder's and the folder
//! background's menu item in Explorer (under `HKCU\Software\Classes`, made by `reg.exe`), all for this user only.
//! On Linux: the applications menu's entry and the desktop's, and one item each for GNOME Files (a script), Dolphin
//! (a service menu), Nemo (an action), Caja (a script) and Thunar (a custom action in `uca.xml`, which holds the
//! person's own too: only ours is added or taken out). The files are made from the pure functions below.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context;

/// What the menus say.
const OPEN: &str = "Open in Code Arena";
/// What the applications menu says of it.
const COMMENT: &str = "Farzan Arena's coding agent, in an IDE";
/// Thunar's name for our action in `uca.xml`.
const THUNAR_ID: &str = "code-arena-open-folder";
/// Explorer's key for our menu item, under the folder's and the folder background's `shell`.
const WINDOWS_KEY: &str = "CodeArena";

/// Where the desktop's files go: this user's folders.
#[derive(Debug, Clone)]
pub struct Places {
    /// `~/.local/share` (`$XDG_DATA_HOME`); `%APPDATA%` on Windows.
    pub data: PathBuf,
    /// `~/.config` (`$XDG_CONFIG_HOME`).
    pub config: PathBuf,
    /// The desktop folder, when there is one.
    pub desktop: Option<PathBuf>,
}

impl Places {
    /// This user's folders.
    pub fn here() -> Option<Places> {
        Some(Places {
            data: dirs::data_dir()?,
            config: dirs::config_dir()?,
            desktop: dirs::desktop_dir().filter(|d| d.is_dir()),
        })
    }
}

/// A file of the desktop's: where, what it holds, and whether it is to be run (a script, a launcher).
#[derive(Debug, PartialEq)]
pub struct DesktopFile {
    pub path: PathBuf,
    pub text: String,
    pub exec: bool,
}

/// `code-arena install` and `code-arena uninstall`.
pub fn command(install: bool) -> anyhow::Result<i32> {
    let places = Places::here().context("this user's folders could not be found")?;
    let ide = ide_program()?;
    let done = if cfg!(windows) {
        if install { windows_install(&ide, &places)? } else { windows_uninstall(&places) }
    } else if install {
        linux_install(&ide, &places)?
    } else {
        linux_uninstall(&ide, &places)?
    };
    for line in &done {
        println!("{line}");
    }
    if done.is_empty() {
        println!("{}", if install { "Nothing to add." } else { "Nothing of Code Arena's was in the desktop." });
    }
    Ok(0)
}

/// `code-arena-ide`, beside this program.
fn ide_program() -> anyhow::Result<PathBuf> {
    let me = std::env::current_exe().context("this program's own path")?;
    // A link to code-arena is followed on Unix; Windows' canonical form (`\\?\C:\…`) is not one Explorer and
    // shortcuts take, so the path is kept as it is there.
    let me = if cfg!(windows) { me } else { me.canonicalize().unwrap_or(me) };
    let ide = me.with_file_name(if cfg!(windows) { "code-arena-ide.exe" } else { "code-arena-ide" });
    Ok(ide)
}

/// A program and its arguments as a desktop entry's `Exec` reads them: quoted where the specification says, with
/// `"`, `` ` ``, `$` and `\` escaped inside the quotes, and `%` doubled where it is not a field code.
pub fn exec_line(program: &Path, args: &[&str]) -> String {
    let quote = |a: &str| -> String {
        let a = a.replace('%', "%%");
        if !a.is_empty() && !a.contains(|c: char| " \t\n\"'\\><~|&;$*?#()`".contains(c)) {
            return a;
        }
        let mut out = String::from("\"");
        for c in a.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    };
    let mut parts = vec![quote(&program.to_string_lossy())];
    // Field codes (%f, %F, %U) go in as they are.
    parts.extend(args.iter().map(|a| if a.starts_with('%') { a.to_string() } else { quote(a) }));
    parts.join(" ")
}

/// A word as the shell reads it back: in single quotes, its own quotes closed and reopened around `\'`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The first line of every file made here, so that `uninstall` takes away only its own.
const MADE_BY: &str = "Made by code-arena install; code-arena uninstall takes it away.";

/// The applications menu's entry (the desktop's is the same file): Code Arena, which opens a folder given to it
/// ("Open With" on a folder) or its last one.
pub fn app_entry(ide: &Path) -> String {
    format!(
        "[Desktop Entry]\n# {MADE_BY}\nType=Application\nName=Code Arena\nComment={COMMENT}\nExec={}\n\
         Icon=utilities-terminal\nTerminal=false\nCategories=Development;IDE;\nMimeType=inode/directory;\n\
         StartupWMClass=code-arena\nKeywords=code;agent;ide;arena;\n",
        exec_line(ide, &["%F"]),
    )
}

/// The script GNOME Files and Caja run from their Scripts menu: the folder chosen, else the one shown.
pub fn folder_script(ide: &Path) -> String {
    format!(
        "#!/bin/sh\n# {MADE_BY}\n# The folder chosen (else the file's), or the one shown when nothing is.\n\
         dir=${{1:-.}}\n[ -d \"$dir\" ] || dir=$(dirname -- \"$dir\")\nexec {} -C \"$dir\"\n",
        sh_quote(&ide.to_string_lossy())
    )
}

/// Dolphin's service menu item on folders.
pub fn dolphin_menu(ide: &Path) -> String {
    format!(
        "[Desktop Entry]\n# {MADE_BY}\nType=Service\nMimeType=inode/directory;\nActions=openInCodeArena;\n\
         X-KDE-Priority=TopLevel\n\n[Desktop Action openInCodeArena]\nName={OPEN}\nIcon=utilities-terminal\n\
         Exec={}\n",
        exec_line(ide, &["-C", "%f"])
    )
}

/// Nemo's action on a folder.
pub fn nemo_action(ide: &Path) -> String {
    format!(
        "[Nemo Action]\n# {MADE_BY}\nName={OPEN}\nComment=Open this folder in Code Arena\nExec={}\n\
         Icon-Name=utilities-terminal\nSelection=s\nExtensions=dir;\nQuote=double\n",
        exec_line(ide, &["-C", "%F"])
    )
}

/// Thunar's custom action, as one `<action>` of `uca.xml`.
pub fn thunar_action(ide: &Path) -> String {
    let command = format!("{} -C %f", sh_quote(&ide.to_string_lossy()));
    format!(
        "<action>\n\t<icon>utilities-terminal</icon>\n\t<name>{OPEN}</name>\n\t<unique-id>{THUNAR_ID}</unique-id>\n\
         \t<command>{}</command>\n\t<description>Open this folder in Code Arena</description>\n\
         \t<patterns>*</patterns>\n\t<directories/>\n</action>\n",
        xml_escape(&command)
    )
}

/// `uca.xml` with ours in it (once, the newest): added before its end, or a new file holding only it.
pub fn thunar_with(xml: Option<&str>, action: &str) -> String {
    let xml = xml.map(|x| thunar_without(x).unwrap_or_else(|| x.to_string()));
    match xml.as_deref().and_then(|x| x.rfind("</actions>").map(|at| (x, at))) {
        Some((x, at)) => format!("{}{action}{}", &x[..at], &x[at..]),
        None => format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<actions>\n{action}</actions>\n"),
    }
}

/// `uca.xml` without ours; None when ours is not in it.
pub fn thunar_without(xml: &str) -> Option<String> {
    let id = xml.find(&format!("<unique-id>{THUNAR_ID}</unique-id>"))?;
    let start = xml[..id].rfind("<action>")?;
    let end = id + xml[id..].find("</action>")? + "</action>".len();
    // The line it was on goes with it (its indent before, its line end after).
    let start = xml[..start].rfind('\n').map(|n| n + 1).filter(|&s| xml[s..start].trim().is_empty()).unwrap_or(start);
    let end = if xml[end..].starts_with('\n') { end + 1 } else { end };
    Some(format!("{}{}", &xml[..start], &xml[end..]))
}

/// Every file of the desktop's on Linux (Thunar's apart, which is shared).
pub fn linux_files(ide: &Path, p: &Places) -> Vec<DesktopFile> {
    let file = |path: PathBuf, text: String, exec: bool| DesktopFile { path, text, exec };
    let script = OPEN.to_string();
    let mut files = vec![
        file(p.data.join("applications/code-arena.desktop"), app_entry(ide), false),
        file(p.data.join("nautilus/scripts").join(&script), folder_script(ide), true),
        file(p.config.join("caja/scripts").join(&script), folder_script(ide), true),
        file(p.data.join("kio/servicemenus/code-arena.desktop"), dolphin_menu(ide), true),
        file(p.data.join("nemo/actions/code-arena.nemo_action"), nemo_action(ide), false),
    ];
    if let Some(d) = &p.desktop {
        files.push(file(d.join("code-arena.desktop"), app_entry(ide), true));
    }
    files
}

fn thunar_file(p: &Places) -> PathBuf {
    p.config.join("Thunar/uca.xml")
}

/// Writes them all; what was written, a line each.
pub fn linux_install(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    if !ide.is_file() {
        anyhow::bail!("{} is not there: it comes with code-arena, beside it", ide.display());
    }
    let mut done = Vec::new();
    for f in linux_files(ide, p) {
        if let Some(dir) = f.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        }
        std::fs::write(&f.path, &f.text).with_context(|| format!("writing {}", f.path.display()))?;
        #[cfg(unix)]
        if f.exec {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f.path, std::fs::Permissions::from_mode(0o755))?;
        }
        done.push(format!("Added {}", f.path.display()));
    }
    let uca = thunar_file(p);
    let before = std::fs::read_to_string(&uca).ok();
    if let Some(dir) = uca.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&uca, thunar_with(before.as_deref(), &thunar_action(ide)))
        .with_context(|| format!("writing {}", uca.display()))?;
    done.push(format!("Added {OPEN} to {}", uca.display()));
    Ok(done)
}

/// Takes away what [`linux_install`] wrote (only files that say they are ours); what was taken, a line each.
pub fn linux_uninstall(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    let mut done = Vec::new();
    for f in linux_files(ide, p) {
        let ours = std::fs::read_to_string(&f.path).is_ok_and(|t| t.contains(MADE_BY));
        if ours {
            std::fs::remove_file(&f.path).with_context(|| format!("removing {}", f.path.display()))?;
            done.push(format!("Removed {}", f.path.display()));
        }
    }
    let uca = thunar_file(p);
    if let Some(without) = std::fs::read_to_string(&uca).ok().and_then(|x| thunar_without(&x)) {
        std::fs::write(&uca, without).with_context(|| format!("writing {}", uca.display()))?;
        done.push(format!("Removed {OPEN} from {}", uca.display()));
    }
    Ok(done)
}

/// The shortcuts on Windows: the Start menu's and the desktop's.
pub fn windows_shortcuts(p: &Places) -> Vec<PathBuf> {
    let mut at = vec![p.data.join(r"Microsoft\Windows\Start Menu\Programs").join("Code Arena.lnk")];
    if let Some(d) = &p.desktop {
        at.push(d.join("Code Arena.lnk"));
    }
    at
}

/// The PowerShell that makes a shortcut at `lnk` to `ide`.
pub fn shortcut_script(lnk: &Path, ide: &Path) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let ide = ide.to_string_lossy();
    format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath = {}; $s.IconLocation = {}; \
         $s.Description = {}; $s.Save()",
        q(&lnk.to_string_lossy()),
        q(&ide),
        q(&format!("{ide},0")),
        q(COMMENT)
    )
}

/// The `reg.exe` runs that add "Open in Code Arena" to a folder's menu and to a folder's background in Explorer.
pub fn windows_reg_adds(ide: &Path) -> Vec<Vec<String>> {
    let ide = ide.to_string_lossy();
    let mut runs = Vec::new();
    for key in windows_keys() {
        let add = |sub: &str, value: Option<&str>, data: String| {
            let mut a = vec!["add".to_string(), format!("{key}{sub}")];
            match value {
                Some(v) => a.extend(["/v".into(), v.into()]),
                None => a.push("/ve".into()),
            }
            a.extend(["/d".into(), data, "/f".into()]);
            a
        };
        runs.push(add("", None, OPEN.into()));
        runs.push(add("", Some("Icon"), format!("\"{ide}\"")));
        runs.push(add(r"\command", None, format!("\"{ide}\" -C \"%V\"")));
    }
    runs
}

/// The keys of [`windows_reg_adds`], which `uninstall` deletes.
pub fn windows_keys() -> [String; 2] {
    [r"Directory\shell", r"Directory\Background\shell"].map(|k| format!(r"HKCU\Software\Classes\{k}\{WINDOWS_KEY}"))
}

fn run(program: &str, args: &[String]) -> anyhow::Result<()> {
    let out = Command::new(program).args(args).output().with_context(|| format!("running {program}"))?;
    if !out.status.success() {
        anyhow::bail!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn windows_install(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    if !ide.is_file() {
        anyhow::bail!("{} is not there: it comes with code-arena.exe, beside it", ide.display());
    }
    let mut done = Vec::new();
    for lnk in windows_shortcuts(p) {
        if let Some(dir) = lnk.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let script = shortcut_script(&lnk, ide);
        run("powershell.exe", &["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script])?;
        done.push(format!("Added {}", lnk.display()));
    }
    for args in windows_reg_adds(ide) {
        run("reg.exe", &args)?;
    }
    done.push(format!("Added {OPEN} to folders in Explorer"));
    Ok(done)
}

fn windows_uninstall(p: &Places) -> Vec<String> {
    let mut done = Vec::new();
    for lnk in windows_shortcuts(p) {
        if std::fs::remove_file(&lnk).is_ok() {
            done.push(format!("Removed {}", lnk.display()));
        }
    }
    let mut removed = false;
    for key in windows_keys() {
        removed |= run("reg.exe", &["delete".into(), key, "/f".into()]).is_ok();
    }
    if removed {
        done.push(format!("Removed {OPEN} from folders in Explorer"));
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_quote_what_the_specification_says() {
        assert_eq!(exec_line(Path::new("/opt/ca/code-arena-ide"), &["-C", "%f"]), "/opt/ca/code-arena-ide -C %f");
        assert_eq!(
            exec_line(Path::new("/home/a b/$x/code-arena-ide"), &["%F"]),
            r#""/home/a b/\$x/code-arena-ide" %F"#
        );
        assert_eq!(exec_line(Path::new("/a/100%/ide"), &[]), "/a/100%%/ide");
        assert_eq!(sh_quote("/it's here"), r"'/it'\''s here'");
    }

    #[test]
    fn thunar_keeps_the_persons_own_actions_and_holds_ours_once() {
        let ide = Path::new("/opt/a&b/code-arena-ide");
        let action = thunar_action(ide);
        assert!(action.contains("<command>'/opt/a&amp;b/code-arena-ide' -C %f</command>"), "{action}");
        let fresh = thunar_with(None, &action);
        assert!(fresh.starts_with("<?xml") && fresh.ends_with("</actions>\n"));
        let mine = "<?xml version=\"1.0\"?>\n<actions>\n<action>\n\t<name>Mine</name>\n</action>\n</actions>\n";
        let with = thunar_with(Some(mine), &action);
        let again = thunar_with(Some(&with), &action);
        assert_eq!(with, again);
        assert_eq!(with.matches(THUNAR_ID).count(), 1);
        assert!(with.contains("<name>Mine</name>"));
        assert_eq!(thunar_without(&with).as_deref(), Some(mine));
        assert_eq!(thunar_without(mine), None);
    }

    #[test]
    fn install_then_uninstall_leaves_the_desktop_as_it_was() {
        let d = tempfile::tempdir().expect("temp");
        let ide = d.path().join("bin/code-arena-ide");
        let p = Places {
            data: d.path().join("share"),
            config: d.path().join("config"),
            desktop: Some(d.path().join("Desktop")),
        };
        assert!(linux_install(&ide, &p).is_err(), "no launcher beside it");
        std::fs::create_dir_all(ide.parent().expect("dir")).expect("mkdir");
        std::fs::write(&ide, "").expect("w");
        let uca = p.config.join("Thunar/uca.xml");
        std::fs::create_dir_all(uca.parent().expect("dir")).expect("mkdir");
        let mine = "<?xml version=\"1.0\"?>\n<actions>\n<action><name>Mine</name></action>\n</actions>\n";
        std::fs::write(&uca, mine).expect("w");
        // A file of the person's own where one of ours would go is not taken away.
        let nemo = p.data.join("nemo/actions/mine.nemo_action");
        std::fs::create_dir_all(nemo.parent().expect("dir")).expect("mkdir");
        std::fs::write(&nemo, "[Nemo Action]\n").expect("w");

        let added = linux_install(&ide, &p).expect("install");
        assert_eq!(added.len(), 7, "{added:?}");
        let script = p.data.join("nautilus/scripts/Open in Code Arena");
        assert!(std::fs::read_to_string(&script).expect("r").contains(&format!("exec '{}' -C", ide.display())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&script).expect("m").permissions().mode() & 0o111, 0o111);
        }
        let entry = std::fs::read_to_string(p.data.join("applications/code-arena.desktop")).expect("r");
        assert!(entry.contains("MimeType=inode/directory;") && entry.contains(" %F\n"), "{entry}");
        assert!(std::fs::read_to_string(&uca).expect("r").contains(THUNAR_ID));

        let removed = linux_uninstall(&ide, &p).expect("uninstall");
        assert_eq!(removed.len(), 7, "{removed:?}");
        assert_eq!(std::fs::read_to_string(&uca).expect("r"), mine);
        assert!(nemo.is_file());
        assert!(!script.exists() && !p.data.join("applications/code-arena.desktop").exists());
        assert!(linux_uninstall(&ide, &p).expect("again").is_empty());
    }

    #[test]
    fn windows_gets_shortcuts_and_explorer_menu_items_for_this_user() {
        let ide = Path::new(r"C:\Users\a\Code Arena\code-arena-ide.exe");
        let p = Places { data: PathBuf::from("/appdata"), config: PathBuf::from("/c"), desktop: None };
        assert_eq!(windows_shortcuts(&p).len(), 1);
        let s = shortcut_script(Path::new(r"C:\Users\a\Desktop\Code Arena.lnk"), Path::new(r"C:\it's\ide.exe"));
        assert!(s.contains(r"CreateShortcut('C:\Users\a\Desktop\Code Arena.lnk')"), "{s}");
        assert!(s.contains(r"$s.TargetPath = 'C:\it''s\ide.exe'"), "{s}");
        let runs = windows_reg_adds(ide);
        assert_eq!(runs.len(), 6);
        assert_eq!(
            runs[2],
            [
                "add",
                r"HKCU\Software\Classes\Directory\shell\CodeArena\command",
                "/ve",
                "/d",
                r#""C:\Users\a\Code Arena\code-arena-ide.exe" -C "%V""#,
                "/f"
            ]
        );
        assert_eq!(runs[3][1], r"HKCU\Software\Classes\Directory\Background\shell\CodeArena");
        assert_eq!(runs[0][4], OPEN);
    }
}
