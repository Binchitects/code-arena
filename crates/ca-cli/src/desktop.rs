//! Code Arena in the desktop: its shortcuts (the desktop, the Start menu or the applications menu) and "Open in
//! Code Arena" on a folder in the system's file manager, made by `code-arena install` and taken away again by
//! `code-arena uninstall`. Each runs `code-arena-ide` (the program beside this one, which has no console) with
//! `-C FOLDER`.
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
}

impl Places {
    /// This user's folders.
    pub fn here() -> Option<Places> {
        Some(Places {
            data: dirs::data_dir()?,
            config: dirs::config_dir()?,
            desktop: dirs::desktop_dir().filter(|d| d.is_dir()),
            apps: dirs::home_dir()?.join("Applications"),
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
         Icon={ICON_NAME}\nTerminal=false\nCategories=Development;IDE;\nMimeType=inode/directory;\n\
         StartupWMClass={APP_ID}\nKeywords=code;agent;ide;arena;\n",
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
         X-KDE-Priority=TopLevel\n\n[Desktop Action openInCodeArena]\nName={OPEN}\nIcon={ICON_NAME}\n\
         Exec={}\n",
        exec_line(ide, &["-C", "%f"])
    )
}

/// Nemo's action on a folder.
pub fn nemo_action(ide: &Path) -> String {
    format!(
        "[Nemo Action]\n# {MADE_BY}\nName={OPEN}\nComment=Open this folder in Code Arena\nExec={}\n\
         Icon-Name={ICON_NAME}\nSelection=s\nExtensions=dir;\nQuote=double\n",
        exec_line(ide, &["-C", "%F"])
    )
}

/// Thunar's custom action, as one `<action>` of `uca.xml`.
pub fn thunar_action(ide: &Path) -> String {
    let command = format!("{} -C %f", sh_quote(&ide.to_string_lossy()));
    format!(
        "<action>\n\t<icon>{ICON_NAME}</icon>\n\t<name>{OPEN}</name>\n\t<unique-id>{THUNAR_ID}</unique-id>\n\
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

/// The applications menu's entry and the icon, made right at the IDE's start on Linux: without them the desktop
/// (GNOME on Wayland, which shows no icon a window sets itself) shows a window of Code Arena's with no icon. Added
/// when there is no entry and `install` was never run (the install script does not run it), once only (`once`, a
/// file in the app's data folder, says it was looked at, so that `uninstall` stays undone); written again when the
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
    match std::fs::read_to_string(&entry) {
        // As this program would write it: nothing to do.
        Ok(text) if text == app_entry(ide) => return Vec::new(),
        // The person's own.
        Ok(text) if !text.contains(MADE_BY) => {
            mark();
            return Vec::new();
        }
        // An older install's: written again below.
        Ok(_) => {}
        Err(_) if once.exists() => return Vec::new(),
        Err(_) => {}
    }
    let files: Vec<DesktopFile> = linux_files(ide, p)
        .into_iter()
        .filter(|f| f.path == entry || f.path.starts_with(hicolor(p)))
        // An icon of the person's own where ours would go is theirs.
        .filter(|f| f.path == entry || !f.path.exists() || ours(&f.path))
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
    if !cfg!(target_os = "linux") {
        return;
    }
    let (Some(p), Ok(ide)) = (Places::here(), ide_program()) else { return };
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
        runs.push(add("", Some("Icon"), format!("\"{}\",0", windows_icon_program(&ide))));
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
            apps: d.path().join("Applications"),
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
        assert!(std::fs::read_to_string(&script).expect("r").contains(&format!("exec '{}' -C", ide.display())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&script).expect("m").permissions().mode() & 0o111, 0o111);
        }
        let entry = std::fs::read_to_string(p.data.join("applications/code-arena.desktop")).expect("r");
        assert!(entry.contains("MimeType=inode/directory;") && entry.contains(" %F\n"), "{entry}");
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
        // Uninstall takes them away, and the next start does not put them back.
        assert_eq!(linux_uninstall(&ide, &p).expect("uninstall").len(), 4);
        assert!(first_start(&ide, &p, &once).is_empty());
        assert!(!p.data.join("applications/code-arena.desktop").exists());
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
        let p = Places { data: "/d".into(), config: "/c".into(), desktop: None, apps: "/a".into() };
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
        };
        assert_eq!(windows_shortcuts(&p).len(), 1);
        let s = shortcut_script(Path::new(r"C:\Users\a\Desktop\Code Arena.lnk"), Path::new(r"C:\it's\ide.exe"));
        assert!(s.contains(r"CreateShortcut('C:\Users\a\Desktop\Code Arena.lnk')"), "{s}");
        assert!(s.contains(r"$s.TargetPath = 'C:\it''s\ide.exe'"), "{s}");
        assert!(s.contains(r"$s.IconLocation = 'C:\it''s\code-arena.exe,0'"), "{s}");
        let runs = windows_reg_adds(ide);
        assert_eq!(runs[1][5], r#""C:\Users\a\Code Arena\code-arena.exe",0"#);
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
