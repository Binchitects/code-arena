//! Code Arena in the desktop: its shortcuts (the desktop, the Start menu or the applications menu) and "Open in
//! Code Arena" on a folder in the system's file manager, made by `code-arena install` and taken away again by
//! `code-arena uninstall`. Each runs `code-arena-ide` (the program beside this one, which has no console) with
//! `-C FOLDER`, or with a file, which it opens in the file's folder. The same entries are offered on files.
//!
//! The Linux packages ship the system's own copies of these ([`system_files`], kept under `packaging/linux`), and a
//! file of this user's that still starts an older copy hides them, so it is replaced ([`repair`]) and `doctor` says
//! so ([`stale_said`]).
//!
//! A program file carries an icon only on Windows (build.rs puts it there), so elsewhere `install` is also what gives
//! Code Arena its icon.
//!
//! On Windows: two shortcuts (`.lnk`, made by PowerShell's WScript.Shell) and the folder's and the folder
//! background's menu item in Explorer (under `HKCU\Software\Classes`, made by `reg.exe`), all for this user only.
//! On Linux: the applications menu's entry and the desktop's, and one item each for GNOME Files (a script), Dolphin
//! (a service menu), Nemo (an action), Caja (a script) and Thunar (a custom action in `uca.xml`, which holds the
//! person's own too: only ours is added or taken out), and the icon in the `hicolor` theme.
//! On macOS: `Code Arena.app` in `~/Applications`, whose launcher starts `code-arena-ide` by its full path.
//! The files are made from the pure functions below.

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
/// The icon's name in the Linux desktop's files (the `hicolor` theme's file name without its ending).
const ICON_NAME: &str = "code-arena";

const ICON_SVG: &str = include_str!("../../../assets/icon/code-arena.svg");
const ICON_48: &[u8] = include_bytes!("../../../assets/icon/code-arena-48.png");
const ICON_256: &[u8] = include_bytes!("../../../assets/icon/code-arena-256.png");
const ICON_ICNS: &[u8] = include_bytes!("../../../assets/icon/code-arena.icns");
/// The macOS app's `Info.plist`, which `scripts/package.sh` fills in the same way.
const INFO_PLIST: &str = include_str!("../assets/Info.plist");
/// The app's identifier in it.
const BUNDLE_ID: &str = "io.github.binchitects.code-arena";

/// Where the desktop's files go: this user's folders.
#[derive(Debug, Clone)]
pub struct Places {
    /// `~/.local/share` (`$XDG_DATA_HOME`); `%APPDATA%` on Windows.
    pub data: PathBuf,
    /// `~/.config` (`$XDG_CONFIG_HOME`).
    pub config: PathBuf,
    /// The desktop folder, when there is one.
    pub desktop: Option<PathBuf>,
    /// `~/Applications`, where macOS keeps this user's own apps.
    pub apps: PathBuf,
    /// `/usr/share`, where the Linux packages put the system's entries.
    pub system: PathBuf,
}

impl Places {
    /// This user's folders.
    pub fn here() -> Option<Places> {
        Some(Places {
            data: dirs::data_dir()?,
            config: dirs::config_dir()?,
            desktop: dirs::desktop_dir().filter(|d| d.is_dir()),
            apps: dirs::home_dir()?.join("Applications"),
            system: PathBuf::from("/usr/share"),
        })
    }
}

/// A file of the desktop's: where, what it holds, and whether it is to be run (a script, a launcher).
#[derive(Debug, PartialEq)]
pub struct DesktopFile {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub exec: bool,
}

/// `code-arena install` and `code-arena uninstall`.
pub fn command(install: bool) -> anyhow::Result<i32> {
    if let Some(why) = crate::installed::not_inside("an entry in the desktop") {
        anyhow::bail!("{why}");
    }
    let places = Places::here().context("this user's folders could not be found")?;
    let ide = ide_program()?;
    let done = if cfg!(windows) {
        if install { windows_install(&ide, &places)? } else { windows_uninstall(&places) }
    } else if cfg!(target_os = "macos") {
        if install { mac_install(&ide, &places)? } else { mac_uninstall(&ide, &places)? }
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
pub(crate) fn ide_program() -> anyhow::Result<PathBuf> {
    let me = std::env::current_exe().context("this program's own path")?;
    let name = if cfg!(windows) { "code-arena-ide.exe" } else { "code-arena-ide" };
    // A link to code-arena is followed on Unix. Windows' canonical form (`\\?\C:\…`) is not one Explorer and
    // shortcuts take, so there the path is kept as it is, unless the program is a link with nothing beside it
    // (winget's), and then the form's prefix is cut.
    let me = if cfg!(windows) {
        match me.canonicalize() {
            Ok(real) if !me.with_file_name(name).is_file() => {
                PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\"))
            }
            _ => me,
        }
    } else {
        me.canonicalize().unwrap_or(me)
    };
    Ok(lasting(&me.with_file_name(name)))
}

/// Homebrew's `Cellar/code-arena/VERSION/bin` goes at the next upgrade: the same program by `opt/code-arena/bin`,
/// which stays.
fn lasting(program: &Path) -> PathBuf {
    let text = program.to_string_lossy();
    if let Some((prefix, rest)) = text.split_once("/Cellar/code-arena/")
        && let Some((_, inside)) = rest.split_once('/')
    {
        let opt = PathBuf::from(format!("{prefix}/opt/code-arena/{inside}"));
        if opt.is_file() {
            return opt;
        }
    }
    program.to_path_buf()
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

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The first line of every file made here, so that `uninstall` takes away only its own.
pub(crate) const MADE_BY: &str = "Made by code-arena install; code-arena uninstall takes it away.";

/// What "Open With" offers Code Arena on: folders, and the text files of code and settings.
const MIME_TYPES: &str = "inode/directory;text/plain;text/markdown;text/x-csrc;text/x-chdr;text/x-c++src;\
text/x-c++hdr;text/x-java;text/x-python;text/x-go;text/rust;text/css;text/x-log;application/json;application/toml;\
application/xml;application/yaml;application/x-yaml;application/javascript;application/x-shellscript;";

/// The applications menu's entry (the desktop's is the same file): Code Arena, which opens a folder or a file given
/// to it ("Open With") or its last folder.
pub fn app_entry(ide: &Path) -> String {
    format!(
        "[Desktop Entry]\n# {MADE_BY}\nType=Application\nName=Code Arena\nComment={COMMENT}\nExec={}\n\
         Icon={ICON_NAME}\nTerminal=false\nCategories=Development;IDE;\nMimeType={MIME_TYPES}\n\
         StartupWMClass={APP_ID}\nKeywords=code;agent;ide;arena;\n",
        exec_line(ide, &["%F"]),
    )
}

/// The script GNOME Files and Caja run from their Scripts menu: what is chosen, else the folder shown.
pub fn folder_script(ide: &Path) -> String {
    format!(
        "#!/bin/sh\n# {MADE_BY}\n# The folder or file chosen, or the folder shown when nothing is.\n\
         exec {} \"${{1:-.}}\"\n",
        sh_quote(&ide.to_string_lossy())
    )
}

/// Dolphin's service menu item on folders and files.
pub fn dolphin_menu(ide: &Path) -> String {
    format!(
        "[Desktop Entry]\n# {MADE_BY}\nType=Service\nMimeType=inode/directory;all/allfiles;\nActions=openInCodeArena;\n\
         X-KDE-Priority=TopLevel\n\n[Desktop Action openInCodeArena]\nName={OPEN}\nIcon={ICON_NAME}\n\
         Exec={}\n",
        exec_line(ide, &["%f"])
    )
}

/// Nemo's action on a folder or a file.
pub fn nemo_action(ide: &Path) -> String {
    format!(
        "[Nemo Action]\n# {MADE_BY}\nName={OPEN}\nComment={OPEN}\nExec={}\n\
         Icon-Name={ICON_NAME}\nSelection=s\nExtensions=any;\nQuote=double\n",
        exec_line(ide, &["%F"])
    )
}

/// Thunar's custom action, as one `<action>` of `uca.xml`.
pub fn thunar_action(ide: &Path) -> String {
    let command = format!("{} %f", sh_quote(&ide.to_string_lossy()));
    format!(
        "<action>\n\t<icon>{ICON_NAME}</icon>\n\t<name>{OPEN}</name>\n\t<unique-id>{THUNAR_ID}</unique-id>\n\
         \t<command>{}</command>\n\t<description>{OPEN}</description>\n\
         \t<patterns>*</patterns>\n\t<directories/>\n\t<text-files/>\n\t<other-files/>\n</action>\n",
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

/// The icon's SVG with the line that says it is ours.
fn marked_svg() -> String {
    ICON_SVG.replacen('\n', &format!("\n<!-- {MADE_BY} -->\n"), 1)
}

/// A PNG with a `tEXt` comment saying it is ours, put after its header (the signature and `IHDR`, 33 bytes).
fn marked_png(png: &[u8]) -> Vec<u8> {
    let mut chunk = b"tEXtComment\0".to_vec();
    chunk.extend(MADE_BY.as_bytes());
    // A chunk is its data's length, its type and data, then their CRC-32.
    let crc = !chunk.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg()))
    });
    let (head, rest) = png.split_at(png.len().min(33));
    [head, &(chunk.len() as u32 - 4).to_be_bytes(), &chunk, &crc.to_be_bytes(), rest].concat()
}

/// The `hicolor` icon theme of this user's.
fn hicolor(p: &Places) -> PathBuf {
    p.data.join("icons/hicolor")
}

/// Every file of the desktop's on Linux (Thunar's apart, which is shared).
pub fn linux_files(ide: &Path, p: &Places) -> Vec<DesktopFile> {
    let file = |path: PathBuf, bytes: Vec<u8>, exec: bool| DesktopFile { path, bytes, exec };
    let text = |path: PathBuf, text: String, exec: bool| file(path, text.into_bytes(), exec);
    let script = OPEN.to_string();
    let icons = hicolor(p);
    let mut files = vec![
        file(icons.join("48x48/apps").join(format!("{ICON_NAME}.png")), marked_png(ICON_48), false),
        file(icons.join("256x256/apps").join(format!("{ICON_NAME}.png")), marked_png(ICON_256), false),
        text(icons.join("scalable/apps").join(format!("{ICON_NAME}.svg")), marked_svg(), false),
        text(p.data.join("applications").join(format!("{APP_ID}.desktop")), app_entry(ide), false),
        text(p.data.join("nautilus/scripts").join(&script), folder_script(ide), true),
        text(p.config.join("caja/scripts").join(&script), folder_script(ide), true),
        text(p.data.join("kio/servicemenus/code-arena.desktop"), dolphin_menu(ide), true),
        text(p.data.join("nemo/actions/code-arena.nemo_action"), nemo_action(ide), false),
    ];
    if let Some(d) = &p.desktop {
        files.push(text(d.join("code-arena.desktop"), app_entry(ide), true));
    }
    files
}

/// What a Linux package puts under `/usr/share` for `ide` (its `/usr/bin/code-arena-ide`): the menu's entry and the
/// file managers' items that have a system-wide place (Dolphin, Nemo), each by its path there. GNOME Files, Caja and
/// Thunar have none that needs no other package: they offer Code Arena under "Open With", by the entry's types. The
/// copies kept in `packaging/linux/share` are checked against these.
#[cfg(test)]
pub fn system_files(ide: &Path) -> [(&'static str, String); 3] {
    let owned = |text: String| text.replace(MADE_BY, "Code Arena's package made this; removing it takes it away.");
    [
        ("applications/code-arena.desktop", owned(app_entry(ide))),
        ("kio/servicemenus/code-arena.desktop", owned(dolphin_menu(ide))),
        ("nemo/actions/code-arena.nemo_action", owned(nemo_action(ide))),
    ]
}

/// The word the shell reads at the start of `text`, when [`sh_quote`] wrote it.
fn sh_unquote(text: &str) -> Option<String> {
    let mut rest = text.strip_prefix('\'')?;
    let mut out = String::new();
    loop {
        let (word, after) = rest.split_once('\'')?;
        out.push_str(word);
        match after.strip_prefix(r"\''") {
            Some(more) => {
                out.push('\'');
                rest = more;
            }
            None => return Some(out),
        }
    }
}

/// The program at the start of an `Exec` line, as [`exec_line`] writes it.
fn exec_program(line: &str) -> Option<String> {
    let Some(quoted) = line.strip_prefix('"') else {
        return line.split_whitespace().next().map(|w| w.replace("%%", "%"));
    };
    let mut out = String::new();
    let mut chars = quoted.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out.replace("%%", "%")),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// The program a file of ours starts: an entry's or a menu's `Exec`, a script's `exec`, or our action's command in
/// Thunar's file. None for a file that starts none (an icon).
fn program_of(text: &str) -> Option<PathBuf> {
    if let Some(at) = text.find(&format!("<unique-id>{THUNAR_ID}</unique-id>")) {
        let command = text[at..].split_once("<command>")?.1.split_once("</command>")?.0;
        let plain = command.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
        return sh_unquote(&plain).map(PathBuf::from);
    }
    text.lines()
        .find_map(|l| {
            l.strip_prefix("Exec=").and_then(exec_program).or_else(|| l.strip_prefix("exec ").and_then(sh_unquote))
        })
        .map(PathBuf::from)
}

/// Why a file of ours is to be replaced: its program is not there, or is an older copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stale {
    Gone,
    Older(String),
}

/// Whether `program`, which a file of ours starts, is stale beside `ide` of `version`. `probe` says a program's
/// version; one that does not say is left alone.
fn stale(program: &Path, ide: &Path, version: &str, probe: &dyn Fn(&Path) -> Option<String>) -> Option<Stale> {
    if program == ide {
        return None;
    }
    if !program.exists() {
        return Some(Stale::Gone);
    }
    let theirs = probe(program)?;
    crate::ide_update::newer(version, &theirs).then_some(Stale::Older(theirs))
}

/// This user's files made here that start a stale copy: the file, the program it starts and why.
pub fn stale_files(
    ide: &Path,
    version: &str,
    p: &Places,
    probe: &dyn Fn(&Path) -> Option<String>,
) -> Vec<(PathBuf, PathBuf, Stale)> {
    let mut paths: Vec<PathBuf> = linux_files(ide, p).into_iter().map(|f| f.path).collect();
    paths.push(mac_files(ide, p)[2].path.clone());
    paths.retain(|path| ours(path));
    // Thunar's file is the person's: only our action in it is looked at.
    paths.push(thunar_file(p));
    paths
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            if path == thunar_file(p) && !text.contains(THUNAR_ID) {
                return None;
            }
            let program = program_of(&text)?;
            stale(&program, ide, version, probe).map(|why| (path, program, why))
        })
        .collect()
}

/// Whether the package's entry in the system's folder starts `ide`.
fn system_has(ide: &Path, p: &Places) -> bool {
    std::fs::read_to_string(p.system.join("applications").join(format!("{APP_ID}.desktop")))
        .is_ok_and(|t| program_of(&t).as_deref() == Some(ide))
}

/// This user's stale files replaced on Linux, so that an older copy no longer answers for this one: written again for
/// `ide`, or, where the package's own file in the system's folder starts `ide`, taken away so that it shows. Only
/// files that say they are ours are touched. The files changed.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn repair(ide: &Path, version: &str, p: &Places, probe: &dyn Fn(&Path) -> Option<String>) -> Vec<PathBuf> {
    if !ide.is_file() || in_build_folder(ide) {
        return Vec::new();
    }
    let found = stale_files(ide, version, p, probe);
    if found.is_empty() {
        return Vec::new();
    }
    let packaged = system_has(ide, p);
    let twins = [
        p.data.join("applications").join(format!("{APP_ID}.desktop")),
        p.data.join("kio/servicemenus/code-arena.desktop"),
        p.data.join("nemo/actions/code-arena.nemo_action"),
    ];
    let mut changed = Vec::new();
    let files = linux_files(ide, p);
    for (path, ..) in found {
        if path == thunar_file(p) {
            let before = std::fs::read_to_string(&path).ok();
            if std::fs::write(&path, thunar_with(before.as_deref(), &thunar_action(ide))).is_ok() {
                changed.push(path);
            }
        } else if packaged && twins.contains(&path) {
            if std::fs::remove_file(&path).is_ok() {
                // The package's icons show too, once this user's older ones are gone.
                if path == twins[0] {
                    for icon in files.iter().filter(|f| f.path.starts_with(hicolor(p)) && ours(&f.path)) {
                        if std::fs::remove_file(&icon.path).is_ok() {
                            changed.push(icon.path.clone());
                        }
                    }
                }
                changed.push(path);
            }
        } else if let Some(f) = files.iter().find(|f| f.path == path)
            && std::fs::write(&path, &f.bytes).is_ok()
        {
            changed.push(path);
        }
    }
    if !changed.is_empty() {
        touch(&hicolor(p));
        touch(&p.data.join("applications"));
    }
    changed
}

/// The version the `code-arena` beside `ide` says, waited for a few seconds at most.
fn version_of(ide: &Path) -> Option<String> {
    let cli = ide.with_file_name(if cfg!(windows) { "code-arena.exe" } else { "code-arena" });
    let mut child = Command::new(cli)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut said = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut said).ok()?;
    said.lines().next()?.split_whitespace().last().map(str::to_string)
}

/// `doctor`'s lines on this user's shortcuts and menu items that start an older copy, or one that is gone.
pub fn stale_said() -> Vec<String> {
    let (Some(p), Ok(ide)) = (Places::here(), ide_program()) else { return Vec::new() };
    stale_files(&ide, ca_core::VERSION, &p, &version_of)
        .into_iter()
        .map(|(path, program, why)| {
            let why = match why {
                Stale::Gone => "which is not there".to_string(),
                Stale::Older(v) => format!("an older copy ({v})"),
            };
            format!("warning: {} starts {}, {why}: run code-arena install", path.display(), program.display())
        })
        .collect()
}

/// Writes each file, its folders made; a line each.
fn write_files(files: Vec<DesktopFile>) -> anyhow::Result<Vec<String>> {
    let mut done = Vec::new();
    for f in files {
        if let Some(dir) = f.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        }
        std::fs::write(&f.path, &f.bytes).with_context(|| format!("writing {}", f.path.display()))?;
        #[cfg(unix)]
        if f.exec {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f.path, std::fs::Permissions::from_mode(0o755))?;
        }
        done.push(format!("Added {}", f.path.display()));
    }
    Ok(done)
}

/// Whether the file at `path` is one made here.
fn ours(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.windows(MADE_BY.len()).any(|w| w == MADE_BY.as_bytes()))
}

/// A folder's time set to now, which tells an icon cache or the Finder that what it holds has changed.
fn touch(dir: &Path) {
    let _ = std::fs::File::open(dir).and_then(|d| d.set_modified(std::time::SystemTime::now()));
}

fn thunar_file(p: &Places) -> PathBuf {
    p.config.join("Thunar/uca.xml")
}

/// The application id the window gives the desktop (Wayland's app_id, X11's WM_CLASS): the entry's file name and its
/// `StartupWMClass`, by which GNOME on Wayland, which shows no icon a window sets itself, finds the window's icon.
pub const APP_ID: &str = "code-arena";

/// Whether a program is a build's (in a cargo `target` folder beside a `Cargo.toml`), not an installed one.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
fn in_build_folder(program: &Path) -> bool {
    program.ancestors().any(|a| {
        a.file_name().is_some_and(|n| n == "target") && a.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
    })
}

/// [`app_entry`] as no menu shows it: after `uninstall`, a window still needs an entry to have an icon.
fn hidden_entry(ide: &Path) -> String {
    app_entry(ide) + "NoDisplay=true\n"
}

/// The applications menu's entry and the icon, made right at the IDE's start on Linux: without them the desktop
/// (GNOME on Wayland, which shows no icon a window sets itself) shows a window of Code Arena's with no icon. Added
/// when there is no entry and `install` was never run (the install script does not run it), once only (`once`, a
/// file in the app's data folder, says it was looked at, so that `uninstall` stays undone in the menu: after it, the
/// entry written is one no menu shows, only for the window's icon); written again when the
/// entry is one an older `install` made that no longer says what this one would (an older Code Arena's
/// `Icon=utilities-terminal`, another program's path). An entry of the person's own is left as it is, a build's
/// program (in a cargo `target` folder) never written in, and only those files are made (no shortcut on the
/// desktop, no file manager's menu); `uninstall` takes them away. What was written.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn first_start(ide: &Path, p: &Places, once: &Path) -> Vec<PathBuf> {
    let entry = p.data.join("applications").join(format!("{APP_ID}.desktop"));
    if !ide.is_file() || in_build_folder(ide) {
        return Vec::new();
    }
    let mark = || {
        if let Some(dir) = once.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(once, "The desktop's entry and icon were looked at; code-arena install adds them.\n");
    };
    let hidden = match std::fs::read_to_string(&entry) {
        // As this program would write it: nothing to do.
        Ok(text) if text == app_entry(ide) || text == hidden_entry(ide) => return Vec::new(),
        // The person's own.
        Ok(text) if !text.contains(MADE_BY) => {
            mark();
            return Vec::new();
        }
        // Another copy's that is as new: its own. A stale one was [`repair`]'s before this.
        Ok(text) if program_of(&text).is_some_and(|x| x != ide && x.exists()) => {
            mark();
            return Vec::new();
        }
        // An older install's: written again below, shown or not as it was.
        Ok(text) => text.contains("\nNoDisplay=true\n"),
        // The package's entry is there: one of this user's would only hide it later.
        Err(_) if system_has(ide, p) => {
            mark();
            return Vec::new();
        }
        // Taken away by the person: not put back in the menu.
        Err(_) => once.exists(),
    };
    let files: Vec<DesktopFile> = linux_files(ide, p)
        .into_iter()
        .filter(|f| f.path == entry || f.path.starts_with(hicolor(p)))
        // An icon of the person's own where ours would go is theirs.
        .filter(|f| f.path == entry || !f.path.exists() || ours(&f.path))
        .map(|mut f| {
            if hidden && f.path == entry {
                f.bytes = hidden_entry(ide).into_bytes();
            }
            f
        })
        .collect();
    let written: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
    if write_files(files).is_err() {
        return Vec::new();
    }
    mark();
    touch(&hicolor(p));
    touch(&p.data.join("applications"));
    written
}

/// [`first_start`] for this user and the `code-arena-ide` beside this program, its once-file in `data` (the app's
/// data folder); said in the log, never stopping the window.
#[cfg(feature = "native")]
pub fn register_at_first_start(data: &Path) {
    if !cfg!(target_os = "linux") || ca_core::inside::vscode() {
        return;
    }
    let (Some(p), Ok(ide)) = (Places::here(), ide_program()) else { return };
    for path in repair(&ide, ca_core::VERSION, &p, &version_of) {
        crate::log::line(&format!("replaced an older copy's {}", path.display()));
    }
    for path in first_start(&ide, &p, &data.join("desktop-entry-looked-at")) {
        crate::log::line(&format!(
            "added {} for the desktop's icon (code-arena uninstall takes it away)",
            path.display()
        ));
    }
}

/// Writes them all; what was written, a line each.
pub fn linux_install(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    if !ide.is_file() {
        anyhow::bail!("{} is not there: it comes with code-arena, beside it", ide.display());
    }
    let mut done = write_files(linux_files(ide, p))?;
    touch(&hicolor(p));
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
        if ours(&f.path) {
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

/// The macOS app's folder.
/// What the launcher does first: an app started from the Finder or the Dock has only `/usr/bin:/bin:/usr/sbin:/sbin`,
/// so the agent's shell would not find cargo, node or a Homebrew tool. This is the system's own list of paths
/// (`path_helper`) and the places tools usually are, after what is there.
const MAC_PATH: &str = "eval \"$(/usr/libexec/path_helper -s 2>/dev/null)\"\n\
PATH=\"$PATH:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:$HOME/.cargo/bin:$HOME/.local/bin\"\nexport PATH\n";

fn mac_app(p: &Places) -> PathBuf {
    p.apps.join("Code Arena.app")
}

/// The app's files: its `Info.plist` (the first, which says the app is ours), its icon, and the launcher, which starts
/// `ide` in the home folder (the Finder starts an app in `/`, which would be opened as the folder to work in).
pub fn mac_files(ide: &Path, p: &Places) -> [DesktopFile; 3] {
    let contents = mac_app(p).join("Contents");
    let plist = INFO_PLIST.replace("@VERSION@", env!("CARGO_PKG_VERSION")).replacen(
        '\n',
        &format!("\n<!-- {MADE_BY} -->\n"),
        1,
    );
    let launcher = format!(
        "#!/bin/sh\n# {MADE_BY}\n{MAC_PATH}cd \"$HOME\" 2>/dev/null\nexec {} \"$@\"\n",
        sh_quote(&ide.to_string_lossy())
    );
    [
        DesktopFile { path: contents.join("Info.plist"), bytes: plist.into_bytes(), exec: false },
        DesktopFile { path: contents.join("Resources/code-arena.icns"), bytes: ICON_ICNS.to_vec(), exec: false },
        DesktopFile { path: contents.join("MacOS/code-arena-launcher"), bytes: launcher.into_bytes(), exec: true },
    ]
}

/// Makes `Code Arena.app` in `~/Applications`, and takes away the Linux files that 1.3 wrote on macOS.
pub fn mac_install(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    if !ide.is_file() {
        anyhow::bail!("{} is not there: it comes with code-arena, beside it", ide.display());
    }
    // An app of that name that is not Code Arena is not written into.
    let plist = mac_app(p).join("Contents/Info.plist");
    if mac_app(p).exists() && !std::fs::read_to_string(&plist).is_ok_and(|t| t.contains(BUNDLE_ID)) {
        anyhow::bail!("{} is another app: move it away first", mac_app(p).display());
    }
    let mut done = linux_uninstall(ide, p)?;
    write_files(mac_files(ide, p).into())?;
    touch(&mac_app(p));
    done.push(format!("Added {}", mac_app(p).display()));
    Ok(done)
}

/// Takes away the app [`mac_install`] made (only its own three files, then the folders left empty), and 1.3's files.
pub fn mac_uninstall(ide: &Path, p: &Places) -> anyhow::Result<Vec<String>> {
    let mut done = linux_uninstall(ide, p)?;
    let files = mac_files(ide, p);
    if ours(&files[0].path) {
        for f in &files {
            if f.path.exists() {
                std::fs::remove_file(&f.path).with_context(|| format!("removing {}", f.path.display()))?;
            }
        }
        let contents = mac_app(p).join("Contents");
        for dir in [contents.join("MacOS"), contents.join("Resources"), contents, mac_app(p)] {
            // A folder that holds something else stays.
            let _ = std::fs::remove_dir(dir);
        }
        done.push(format!("Removed {}", mac_app(p).display()));
    }
    Ok(done)
}

/// The program beside `ide` whose icon the shortcuts and menus show: `code-arena.exe`. A self-update replaces that
/// one and leaves `code-arena-ide.exe` as it was installed, which before 1.4 had no icon. (Cut as text: the path is
/// Windows', also where the tests run.)
fn windows_icon_program(ide: &str) -> String {
    let dir = ide.rfind(['\\', '/']).map_or("", |at| &ide[..=at]);
    format!("{dir}code-arena.exe")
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
        q(&format!("{},0", windows_icon_program(&ide))),
        q(COMMENT)
    )
}

/// The `reg.exe` runs that add "Open in Code Arena" to a folder's menu, a folder's background and a file's menu in
/// Explorer.
pub fn windows_reg_adds(ide: &Path) -> Vec<Vec<String>> {
    let ide = ide.to_string_lossy();
    let mut runs = Vec::new();
    for (key, what) in windows_keys().into_iter().zip([r#"-C "%V""#, r#"-C "%V""#, r#""%1""#]) {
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
        runs.push(add("", Some("Icon"), format!("\"{}\",0", windows_icon_program(&ide))));
        runs.push(add(r"\command", None, format!("\"{ide}\" {what}")));
    }
    runs
}

/// The keys of [`windows_reg_adds`], which `uninstall` deletes.
pub fn windows_keys() -> [String; 3] {
    [r"Directory\shell", r"Directory\Background\shell", r"*\shell"]
        .map(|k| format!(r"HKCU\Software\Classes\{k}\{WINDOWS_KEY}"))
}

pub(crate) fn run(program: &str, args: &[String]) -> anyhow::Result<()> {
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
    done.push(format!("Added {OPEN} to folders and files in Explorer"));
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
        done.push(format!("Removed {OPEN} from folders and files in Explorer"));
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
        assert!(action.contains("<command>'/opt/a&amp;b/code-arena-ide' %f</command>"), "{action}");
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
            apps: d.path().join("Applications"),
            system: d.path().join("usr/share"),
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
        assert_eq!(added.len(), 10, "{added:?}");
        let icons = p.data.join("icons/hicolor");
        for (file, size) in [("48x48/apps/code-arena.png", 48), ("256x256/apps/code-arena.png", 256)] {
            let picture = image::open(icons.join(file)).expect("a PNG that still decodes");
            assert_eq!((picture.width(), picture.height()), (size, size));
        }
        let svg = std::fs::read_to_string(icons.join("scalable/apps/code-arena.svg")).expect("r");
        assert!(svg.starts_with("<svg ") && svg.contains(MADE_BY), "{svg}");
        let script = p.data.join("nautilus/scripts/Open in Code Arena");
        assert!(
            std::fs::read_to_string(&script).expect("r").contains(&format!("exec '{}' \"${{1:-.}}\"", ide.display()))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&script).expect("m").permissions().mode() & 0o111, 0o111);
        }
        let entry = std::fs::read_to_string(p.data.join("applications/code-arena.desktop")).expect("r");
        assert!(entry.contains("MimeType=inode/directory;text/plain;") && entry.contains(" %F\n"), "{entry}");
        assert!(entry.contains("\nIcon=code-arena\n"), "{entry}");
        for menu in [dolphin_menu(&ide), nemo_action(&ide), thunar_action(&ide)] {
            assert!(menu.contains("code-arena</icon>") || menu.contains("=code-arena\n"), "{menu}");
        }
        // The person's own picture where one of ours was is theirs.
        let own = icons.join("48x48/apps/code-arena.png");
        std::fs::write(&own, ICON_48).expect("w");
        assert!(std::fs::read_to_string(&uca).expect("r").contains(THUNAR_ID));

        let removed = linux_uninstall(&ide, &p).expect("uninstall");
        assert_eq!(removed.len(), 9, "{removed:?}");
        assert!(own.is_file() && !icons.join("256x256/apps/code-arena.png").exists());
        assert_eq!(std::fs::read_to_string(&uca).expect("r"), mine);
        assert!(nemo.is_file());
        assert!(!script.exists() && !p.data.join("applications/code-arena.desktop").exists());
        assert!(linux_uninstall(&ide, &p).expect("again").is_empty());
    }

    #[test]
    fn the_first_start_adds_the_entry_and_icon_once_and_uninstall_takes_them() {
        let d = tempfile::tempdir().expect("temp");
        let ide = d.path().join("bin/code-arena-ide");
        let p = Places {
            data: d.path().join("share"),
            config: d.path().join("config"),
            desktop: Some(d.path().join("Desktop")),
            apps: d.path().join("Applications"),
            system: d.path().join("usr/share"),
        };
        let once = d.path().join("data/desktop-entry-looked-at");
        assert!(first_start(&ide, &p, &once).is_empty(), "no launcher beside it");
        assert!(!once.exists(), "looked at again once there is one");
        std::fs::create_dir_all(ide.parent().expect("dir")).expect("mkdir");
        std::fs::write(&ide, "").expect("w");
        let added = first_start(&ide, &p, &once);
        assert_eq!(added.len(), 4, "the entry and three icons: {added:?}");
        let entry = std::fs::read_to_string(p.data.join("applications/code-arena.desktop")).expect("entry");
        assert!(entry.contains("\nIcon=code-arena\n") && entry.contains("\nStartupWMClass=code-arena\n"), "{entry}");
        assert!(p.data.join("icons/hicolor/256x256/apps/code-arena.png").is_file());
        assert!(!d.path().join("Desktop/code-arena.desktop").exists() && !p.data.join("nautilus").exists());
        // Uninstall takes them away; the next start puts back only what gives the window its icon, in no menu.
        assert_eq!(linux_uninstall(&ide, &p).expect("uninstall").len(), 4);
        assert_eq!(first_start(&ide, &p, &once).len(), 4);
        let entry = std::fs::read_to_string(p.data.join("applications/code-arena.desktop")).expect("entry");
        assert!(entry.ends_with("\nNoDisplay=true\n"), "{entry}");
        assert!(first_start(&ide, &p, &once).is_empty());
        // An entry as install writes it is left as it is.
        let again = d.path().join("data2/desktop-entry-looked-at");
        linux_install(&ide, &p).expect("install");
        assert!(first_start(&ide, &p, &again).is_empty());
        // An older install's, with no icon of Code Arena's, is made right, its icons added.
        let entry_path = p.data.join("applications/code-arena.desktop");
        let old = app_entry(&ide).replace("Icon=code-arena", "Icon=utilities-terminal");
        std::fs::write(&entry_path, &old).expect("w");
        std::fs::remove_file(p.data.join("icons/hicolor/256x256/apps/code-arena.png")).expect("rm");
        assert_eq!(first_start(&ide, &p, &again).len(), 4);
        assert_eq!(std::fs::read_to_string(&entry_path).expect("r"), app_entry(&ide));
        assert!(p.data.join("icons/hicolor/256x256/apps/code-arena.png").is_file());
        // The person's own entry is theirs.
        std::fs::write(&entry_path, "[Desktop Entry]\nName=Mine\n").expect("w");
        assert!(first_start(&ide, &p, &again).is_empty());
        assert_eq!(std::fs::read_to_string(&entry_path).expect("r"), "[Desktop Entry]\nName=Mine\n");
        // A build's program is never written into the desktop.
        let build = d.path().join("checkout");
        std::fs::create_dir_all(build.join("target/release")).expect("mkdir");
        std::fs::write(build.join("Cargo.toml"), "").expect("w");
        let built = build.join("target/release/code-arena-ide");
        std::fs::write(&built, "").expect("w");
        assert!(in_build_folder(&built) && !in_build_folder(&ide));
        assert!(first_start(&built, &p, &d.path().join("data3/x")).is_empty());
    }

    #[test]
    fn the_entry_is_named_by_the_windows_application_id() {
        let entry = app_entry(Path::new("/opt/code-arena/code-arena-ide"));
        assert!(entry.contains(&format!("\nStartupWMClass={APP_ID}\n")), "{entry}");
        let p =
            Places { data: "/d".into(), config: "/c".into(), desktop: None, apps: "/a".into(), system: "/s".into() };
        let ide = Path::new("/opt/code-arena/code-arena-ide");
        assert!(
            linux_files(ide, &p)
                .iter()
                .any(|f| f.path == Path::new("/d/applications").join(format!("{APP_ID}.desktop")))
        );
        #[cfg(feature = "native")]
        assert_eq!(ca_native::APP_ID, APP_ID, "the window's id is the entry's name");
    }

    #[test]
    fn macos_gets_an_app_of_its_own_and_loses_the_linux_files() {
        let d = tempfile::tempdir().expect("temp");
        let ide = d.path().join("bin/code-arena-ide");
        let p = Places {
            data: d.path().join("support"),
            config: d.path().join("support"),
            desktop: Some(d.path().join("Desktop")),
            apps: d.path().join("Applications"),
            system: d.path().join("usr/share"),
        };
        std::fs::create_dir_all(ide.parent().expect("dir")).expect("mkdir");
        std::fs::write(&ide, "").expect("w");
        // What 1.3's install wrote on macOS.
        linux_install(&ide, &p).expect("1.3");
        let added = mac_install(&ide, &p).expect("install");
        assert!(!p.data.join("applications/code-arena.desktop").exists(), "{added:?}");
        assert!(!d.path().join("Desktop/code-arena.desktop").exists());
        let app = d.path().join("Applications/Code Arena.app");
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).expect("plist");
        assert!(plist.starts_with("<?xml") && plist.contains(BUNDLE_ID) && !plist.contains('@'), "{plist}");
        assert!(plist.contains(&format!("<string>{}</string>", env!("CARGO_PKG_VERSION"))));
        assert_eq!(std::fs::read(app.join("Contents/Resources/code-arena.icns")).expect("icns"), ICON_ICNS);
        let launcher = app.join("Contents/MacOS/code-arena-launcher");
        let script = std::fs::read_to_string(&launcher).expect("launcher");
        assert!(script.ends_with(&format!("cd \"$HOME\" 2>/dev/null\nexec '{}' \"$@\"\n", ide.display())), "{script}");
        assert!(
            script.contains("path_helper") && script.contains("/opt/homebrew/bin") && script.contains(".cargo/bin"),
            "{script}"
        );
        assert!(plist.contains("LSArchitecturePriority") && plist.find("arm64") < plist.find("x86_64"), "{plist}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&launcher).expect("m").permissions().mode() & 0o111, 0o111);
        }
        mac_install(&ide, &p).expect("again, over itself");
        assert_eq!(mac_uninstall(&ide, &p).expect("uninstall").len(), 1);
        assert!(!app.exists());
        // Another app of that name is neither written into nor taken away.
        std::fs::create_dir_all(app.join("Contents")).expect("mkdir");
        std::fs::write(app.join("Contents/Info.plist"), "<plist/>").expect("w");
        assert!(mac_install(&ide, &p).is_err());
        assert!(mac_uninstall(&ide, &p).expect("uninstall").is_empty());
        assert!(app.join("Contents/Info.plist").is_file());
    }

    #[test]
    fn the_web_page_has_the_icon() {
        let page = include_str!("../../../web/index.html");
        assert!(page.contains(r#"<link rel="icon" type="image/svg+xml" href="/favicon.svg" />"#), "{page}");
        let favicon = include_str!("../../../web/public/favicon.svg");
        assert_eq!(favicon, ICON_SVG, "copy assets/icon/code-arena.svg to web/public/favicon.svg");
    }

    #[test]
    fn windows_gets_shortcuts_and_explorer_menu_items_for_this_user() {
        let ide = Path::new(r"C:\Users\a\Code Arena\code-arena-ide.exe");
        let p = Places {
            data: PathBuf::from("/appdata"),
            config: PathBuf::from("/c"),
            desktop: None,
            apps: PathBuf::from("/a"),
            system: PathBuf::from("/s"),
        };
        assert_eq!(windows_shortcuts(&p).len(), 1);
        let s = shortcut_script(Path::new(r"C:\Users\a\Desktop\Code Arena.lnk"), Path::new(r"C:\it's\ide.exe"));
        assert!(s.contains(r"CreateShortcut('C:\Users\a\Desktop\Code Arena.lnk')"), "{s}");
        assert!(s.contains(r"$s.TargetPath = 'C:\it''s\ide.exe'"), "{s}");
        assert!(s.contains(r"$s.IconLocation = 'C:\it''s\code-arena.exe,0'"), "{s}");
        let runs = windows_reg_adds(ide);
        assert_eq!(runs[1][5], r#""C:\Users\a\Code Arena\code-arena.exe",0"#);
        assert_eq!(runs.len(), 9);
        assert_eq!(runs[6][1], r"HKCU\Software\Classes\*\shell\CodeArena");
        assert!(runs[8][4].ends_with(r#"code-arena-ide.exe" "%1""#), "{:?}", runs[8]);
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

    #[test]
    fn the_packages_files_are_these() {
        let kept = [
            include_str!("../../../packaging/linux/share/applications/code-arena.desktop"),
            include_str!("../../../packaging/linux/share/kio/servicemenus/code-arena.desktop"),
            include_str!("../../../packaging/linux/share/nemo/actions/code-arena.nemo_action"),
        ];
        for ((name, text), kept) in system_files(Path::new("/usr/bin/code-arena-ide")).iter().zip(kept) {
            assert_eq!(text, kept, "packaging/linux/share/{name} is out of date");
        }
    }

    #[test]
    fn every_files_program_is_read_back() {
        let ide = Path::new("/a b/it's 100% \"$x\"/code-arena-ide");
        for text in [app_entry(ide), dolphin_menu(ide), nemo_action(ide), folder_script(ide), thunar_action(ide)] {
            assert_eq!(program_of(&text).as_deref(), Some(ide), "{text}");
        }
    }

    #[test]
    fn an_older_copys_files_are_replaced_and_no_others() {
        let d = tempfile::tempdir().expect("temp");
        let p = Places {
            data: d.path().join("share"),
            config: d.path().join("config"),
            desktop: None,
            apps: d.path().join("Applications"),
            system: d.path().join("usr/share"),
        };
        let program = |dir: &str| {
            let ide = d.path().join(dir).join("code-arena-ide");
            std::fs::create_dir_all(ide.parent().expect("dir")).expect("mkdir");
            std::fs::write(&ide, "").expect("w");
            ide
        };
        let (old, new) = (program("old"), program("new"));
        let probe = |ide: &Path| Some(if ide.parent()?.ends_with("old") { "2.3.0" } else { "2.8.0" }.to_string());
        linux_install(&old, &p).expect("the older copy's install");
        // The person's own file where one of ours was.
        let script = p.data.join("nautilus/scripts").join(OPEN);
        std::fs::write(&script, "#!/bin/sh\nexec '/mine' \"$1\"\n").expect("w");
        assert!(repair(&old, "2.3.0", &p, &probe).is_empty(), "its own");
        assert!(repair(&program("older"), "2.0.0", &p, &probe).is_empty(), "a newer copy's are left");
        assert_eq!(stale_files(&new, "2.8.0", &p, &probe).len(), 5);
        assert_eq!(repair(&new, "2.8.0", &p, &probe).len(), 5);
        let entry = p.data.join("applications/code-arena.desktop");
        assert_eq!(std::fs::read_to_string(&entry).expect("r"), app_entry(&new));
        assert!(std::fs::read_to_string(thunar_file(&p)).expect("r").contains(&*new.to_string_lossy()));
        assert!(std::fs::read_to_string(&script).expect("r").contains("/mine"));
        assert!(stale_files(&new, "2.8.0", &p, &probe).is_empty());
        // With the package's entry in place, the older ones are taken away for it to show.
        linux_install(&old, &p).expect("again");
        let system = p.system.join("applications/code-arena.desktop");
        std::fs::create_dir_all(system.parent().expect("dir")).expect("mkdir");
        std::fs::write(&system, app_entry(&new)).expect("w");
        repair(&new, "2.8.0", &p, &probe);
        assert!(!entry.exists() && !p.data.join("icons/hicolor/48x48/apps/code-arena.png").exists());
        assert!(!p.data.join("nemo/actions/code-arena.nemo_action").exists());
        assert!(first_start(&new, &p, &d.path().join("once")).is_empty() && !entry.exists());
        // A program that is gone needs no version.
        std::fs::remove_file(&old).expect("rm");
        linux_install(&new, &p).expect("new");
        std::fs::write(&entry, app_entry(&old)).expect("w");
        assert_eq!(stale_files(&new, "2.8.0", &p, &probe)[0].2, Stale::Gone);
    }
}
