//! A picture of the person's screen, taken once when it is asked for: by the desktop's own portal on Linux (which asks
//! the person itself where it is set to), else by a program that is there; by `screencapture` on macOS, by PowerShell
//! and .NET on Windows. Whoever calls this has the person's word for it already: nothing here asks.
//!
//! What each system is asked for is made by plain functions, so that all of it is tested on any system. The parts for
//! Windows and macOS were written without a screen of theirs to look at.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Screen,
    /// The window the person picks where the desktop lets them, else the active one.
    Window,
}

/// One picture asked for.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub what: What,
    /// As large as the screen is, not brought down to [`LONGER_SIDE`].
    pub full: bool,
    /// Where a program puts its file until it is read; nothing is left there.
    pub folder: &'a Path,
    /// The project: a program inside it is not run.
    pub project: &'a Path,
    /// Set when nobody waits for it any more.
    pub stop: &'a AtomicBool,
}

/// The picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub png: Vec<u8>,
    pub size: (u32, u32),
    /// How large it was before it was brought down.
    pub was: (u32, u32),
    /// What it shows, in words ("the whole screen").
    pub shows: &'static str,
    /// The file the desktop itself made of it, which is the person's and stays.
    pub left: Option<PathBuf>,
    /// What may be wrong with it, in words.
    pub doubt: Option<&'static str>,
}

/// The longer side of a picture that is not asked for whole, in pixels: what models read well.
pub const LONGER_SIDE: u32 = 1568;

/// The largest file taken for a picture.
const MOST_BYTES: u64 = 64 * 1024 * 1024;

/// The systems told apart here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    Linux,
    Mac,
    Windows,
    Other,
}

impl System {
    const OWN: System = if cfg!(target_os = "linux") {
        System::Linux
    } else if cfg!(target_os = "macos") {
        System::Mac
    } else if cfg!(windows) {
        System::Windows
    } else {
        System::Other
    };
}

/// What tells whose screen it is, whether there is one, and what can take its picture.
const NAMES: &[&str] =
    &["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "WSL_DISTRO_NAME", "DISPLAY", "WAYLAND_DISPLAY", "PATH", "SystemRoot"];

/// Where Code Arena runs, as far as a screen goes.
#[derive(Clone, Debug)]
pub struct Here {
    system: System,
    env: BTreeMap<&'static str, OsString>,
    /// The session bus' address.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    bus: Option<String>,
    limits: Limits,
}

/// How long each step may take.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Limits {
    /// The portal takes the call, started for it if need be.
    begins: Duration,
    /// A picture nobody is asked about.
    soon: Duration,
    /// The person picks a window, or answers the desktop's question.
    person: Duration,
}

const LIMITS: Limits =
    Limits { begins: Duration::from_secs(30), soon: Duration::from_secs(30), person: Duration::from_secs(120) };

impl Here {
    /// This process' own place.
    pub fn own() -> Here {
        #[cfg(target_os = "linux")]
        let bus = crate::bus::address();
        #[cfg(not(target_os = "linux"))]
        let bus = None;
        let env = NAMES.iter().filter_map(|name| Some((*name, std::env::var_os(name)?))).collect();
        Here { system: System::OWN, env, bus, limits: LIMITS }
    }

    /// A place with these variables and no others, on this system: for the tests of the crates that use this one.
    #[doc(hidden)]
    pub fn with(vars: &[(&'static str, &str)]) -> Here {
        let bus = vars.iter().find(|(name, _)| *name == "DBUS_SESSION_BUS_ADDRESS").map(|(_, at)| (*at).to_string());
        let env = vars.iter().map(|(name, value)| (*name, OsString::from(value))).collect();
        Here { system: System::OWN, env, bus, limits: LIMITS }
    }

    fn var(&self, name: &str) -> Option<&OsStr> {
        self.env.get(name).map(OsString::as_os_str).filter(|v| !v.is_empty())
    }

    /// Whether the person has a screen here of which a picture can be taken; else why not, in words.
    pub fn screen(&self) -> Result<(), &'static str> {
        if ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].iter().any(|k| self.var(k).is_some()) {
            return Err("Code Arena runs on another computer here, over SSH: it would be that computer's screen, not \
                 the one the person sits at, so no picture is taken.");
        }
        match self.system {
            System::Mac | System::Windows => Ok(()),
            System::Linux if self.var("WSL_DISTRO_NAME").is_some() => Err(
                "Code Arena runs in WSL here, which cannot take a picture of Windows' screen. Code Arena for Windows can.",
            ),
            System::Linux if self.var("WAYLAND_DISPLAY").or(self.var("DISPLAY")).is_some() => Ok(()),
            System::Linux => Err("There is no screen here: Code Arena runs without a desktop (a server, a container \
                                  or a plain console), so no picture is taken."),
            System::Other => Err("Code Arena takes no picture of the screen on this system."),
        }
    }

    /// Takes the picture and waits for it: seconds at most, or as long as the person takes to pick or to answer the
    /// desktop. For a thread that may wait.
    pub fn take(&self, ask: &Ask) -> Result<Taken, String> {
        self.screen()?;
        let raw = match self.system {
            System::Linux => self.linux(ask),
            System::Mac => self.by_program(ask, &[mac(ask.what)]),
            System::Windows => self.by_program(ask, &[windows(ask.what, self.var("SystemRoot"))]),
            System::Other => return Err("There is none.".into()),
        }?;
        if ask.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        shaped(raw, ask.full, self.system)
    }

    #[cfg(target_os = "linux")]
    fn linux(&self, ask: &Ask) -> Result<Raw, String> {
        use portal::Went;
        let no_portal = match &self.bus {
            Some(address) => match portal::take(address, ask, self.limits) {
                Went::Taken(raw) => return Ok(raw),
                // The person's word, or the desktop's: no other way is tried around it.
                Went::Not(why) => return Err(why),
                Went::NoPortal(why) => why,
            },
            None => "there is no session bus".into(),
        };
        if ask.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        let ways = programs(ask.what, self.var("WAYLAND_DISPLAY").is_some());
        self.by_program(ask, &ways).map_err(|why| match why.is_empty() {
            true => format!(
                "This desktop gives no picture of the screen by itself ({no_portal}), and none of the programs that take \
                 one is installed: {}.",
                ways.iter().map(|w| w.name.as_ref()).collect::<Vec<_>>().join(", ")
            ),
            false => why,
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn linux(&self, _: &Ask) -> Result<Raw, String> {
        Err("There is none.".into())
    }

    /// The first of these ways that gives a picture. An empty error: none of them is here.
    fn by_program(&self, ask: &Ask, ways: &[Way]) -> Result<Raw, String> {
        let mut why = Vec::new();
        for way in ways {
            let Some(program) = find(&way.name, self.var("PATH"), ask.project) else { continue };
            let file = Leftover(ask.folder.join(format!(".screen-{}-{}.png", std::process::id(), number())));
            let limit = if way.person { self.limits.person } else { self.limits.soon };
            match run(&program, way, &file.0, limit, ask.stop) {
                Ok(()) => return Ok(Raw { bytes: read(&file.0)?, shows: way.shows, left: None }),
                Err(Ended::Failed(e)) => why.push(format!("{}: {e}", way.name)),
                Err(Ended::Stopped) => return Err(STOPPED.into()),
                Err(Ended::Late) => {
                    return Err(format!("{} gave no picture within {} s.", way.name, limit.as_secs()));
                }
            }
            // The person was asked to pick: another program would ask them again.
            if ask.what == What::Window {
                break;
            }
        }
        if why.is_empty() {
            return Err(String::new());
        }
        let mut said = format!("No picture was taken. {}", why.join("; "));
        if self.system == System::Mac {
            said.push_str(&format!(" {MAC_MAY}"));
        }
        Err(said)
    }
}

const STOPPED: &str = "It was stopped: no picture was taken.";

/// How a Mac is told to let Code Arena see the screen.
const MAC_MAY: &str = "macOS lets a program see the screen only once the person allows it: System Settings, Privacy & \
                       Security, Screen & System Audio Recording, there the program Code Arena runs in (the terminal, \
                       or Code Arena), which is then started again.";

/// A picture as it was got.
#[derive(Debug)]
struct Raw {
    bytes: Vec<u8>,
    shows: &'static str,
    left: Option<PathBuf>,
}

/// A program that takes a picture into a file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Way {
    /// Its name on PATH, or its whole path.
    name: Cow<'static, str>,
    /// What it is told; [`FILE`] stands for the picture's file.
    args: Vec<OsString>,
    shows: &'static str,
    /// The person picks: it waits for them.
    person: bool,
    /// The file is named in this variable.
    variable: Option<&'static str>,
}

/// Where the picture's file is named among the arguments.
const FILE: &str = "{file}";

const WHOLE: &str = "the whole screen";
const PICKED: &str = "the window or the part the person picked";
const ACTIVE: &str = "the active window";

fn way(name: &'static str, args: &[&str], shows: &'static str) -> Way {
    let args = args.iter().map(OsString::from).collect();
    Way { name: name.into(), args, shows, person: shows == PICKED, variable: None }
}

/// The programs that take a picture on Linux, the likeliest to do it well first. Those of X11 see only black, or only
/// X11's windows, under Wayland, and are not asked there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn programs(what: What, wayland: bool) -> Vec<Way> {
    let (both, x11) = match what {
        What::Screen => (
            vec![
                way("spectacle", &["-b", "-n", "-f", "-o", FILE], WHOLE),
                way("gnome-screenshot", &["-f", FILE], WHOLE),
            ],
            vec![
                way("maim", &[FILE], WHOLE),
                way("scrot", &[FILE], WHOLE),
                way("import", &["-window", "root", FILE], WHOLE),
            ],
        ),
        What::Window => (
            vec![
                way("spectacle", &["-b", "-n", "-a", "-o", FILE], ACTIVE),
                way("gnome-screenshot", &["-w", "-f", FILE], ACTIVE),
            ],
            vec![
                way("maim", &["-s", FILE], PICKED),
                way("scrot", &["-s", FILE], PICKED),
                way("import", &[FILE], PICKED),
            ],
        ),
    };
    match (wayland, what) {
        (true, What::Screen) => [vec![way("grim", &[FILE], WHOLE)], both].concat(),
        // grim takes no window.
        (true, What::Window) => both,
        (false, _) => [both, x11].concat(),
    }
}

/// macOS' own program: no sound, and for a window the person clicks on it.
fn mac(what: What) -> Way {
    const PROGRAM: &str = "/usr/sbin/screencapture";
    match what {
        What::Screen => way(PROGRAM, &["-x", "-t", "png", FILE], "the main screen"),
        What::Window => way(PROGRAM, &["-x", "-o", "-w", "-t", "png", FILE], PICKED),
    }
}

/// Windows' own PowerShell and .NET, at the screens' own size (a program that does not say it knows of scaled screens is
/// given a smaller, cut picture). `~` stands for the double quote C# wants, which a command line would lose.
fn windows(what: What, root: Option<&OsStr>) -> Way {
    // The file is named in a variable, so no name can be read as part of the script.
    const BEFORE: &str = "$ErrorActionPreference = 'Stop'\n\
        $calls = '[DllImport(~user32.dll~)] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);\n\
        [DllImport(~user32.dll~)] public static extern bool SetProcessDPIAware();\n\
        [DllImport(~user32.dll~)] public static extern IntPtr GetForegroundWindow();\n\
        [DllImport(~user32.dll~)] public static extern bool GetWindowRect(IntPtr h, out RECT r);\n\
        public struct RECT { public int L; public int T; public int R; public int B; }'\n\
        Add-Type -Namespace Shot -Name Win -MemberDefinition $calls.Replace('~', [string][char]34)\n\
        try { $aware = [Shot.Win]::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch { $aware = $false }\n\
        if (-not $aware) { [void][Shot.Win]::SetProcessDPIAware() }\n\
        Add-Type -AssemblyName System.Drawing, System.Windows.Forms\n";
    const SCREEN: &str = "$v = [System.Windows.Forms.SystemInformation]::VirtualScreen\n\
        $x = $v.X; $y = $v.Y; $w = $v.Width; $h = $v.Height\n";
    const WINDOW: &str = "$r = New-Object 'Shot.Win+RECT'\n\
        $of = [Shot.Win]::GetForegroundWindow()\n\
        if ($of -eq [IntPtr]::Zero -or -not [Shot.Win]::GetWindowRect($of, [ref]$r)) { throw 'no window is active' }\n\
        $x = $r.L; $y = $r.T; $w = $r.R - $r.L; $h = $r.B - $r.T\n";
    const AFTER: &str = "$b = New-Object System.Drawing.Bitmap($w, $h)\n\
        $g = [System.Drawing.Graphics]::FromImage($b)\n\
        $g.CopyFromScreen($x, $y, 0, 0, $b.Size)\n\
        $b.Save($env:CODE_ARENA_PICTURE, [System.Drawing.Imaging.ImageFormat]::Png)\n";
    let (middle, shows) = match what {
        What::Screen => (SCREEN, WHOLE),
        What::Window => (WINDOW, ACTIVE),
    };
    let script = format!("{BEFORE}{middle}{AFTER}");
    let args = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script];
    let mut way = way("powershell.exe", &args, shows);
    way.variable = Some("CODE_ARENA_PICTURE");
    // Its whole path, so that no other program of the name is run.
    if let Some(root) = root {
        let path = format!(r"{}\System32\WindowsPowerShell\v1.0\powershell.exe", root.to_string_lossy());
        way.name = path.into();
    }
    way
}

/// The program of this name as the system would find it on `path`; one in a folder named by where we started, or
/// inside the project, is not taken.
fn find(name: &str, path: Option<&OsStr>, project: &Path) -> Option<PathBuf> {
    let whole = Path::new(name);
    if whole.is_absolute() {
        return Some(whole.to_path_buf());
    }
    let project = project.canonicalize().unwrap_or_else(|_| project.to_path_buf());
    // The whole disk as the project would leave no program at all.
    let inside = |p: &Path| project.parent().is_some() && p.starts_with(&project);
    let theirs = |p: &Path| inside(p) || p.canonicalize().is_ok_and(|real| inside(&real));
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| runs(p) && !theirs(p))
}

#[cfg(unix)]
fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(path: &Path) -> bool {
    path.is_file()
}

/// A number no other picture of this process has.
fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A program's file, gone once it was read or nobody wants it.
struct Leftover(PathBuf);

impl Drop for Leftover {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// How a program ended that gave no picture.
enum Ended {
    Failed(String),
    Late,
    Stopped,
}

/// How long is waited between two looks at whether it is there, or nobody wants it any more.
const LOOK: Duration = Duration::from_millis(25);

/// Runs it, and it goes when it takes too long or nobody waits for it.
fn run(program: &Path, way: &Way, file: &Path, limit: Duration, stop: &AtomicBool) -> Result<(), Ended> {
    use std::process::{Command, Stdio};
    let failed = |e: std::io::Error| Ended::Failed(e.to_string());
    let mut command = Command::new(program);
    command.args(way.args.iter().map(|a| if a == FILE { file.as_os_str() } else { a.as_os_str() }));
    if let Some(name) = way.variable {
        command.env(name, file);
    }
    #[cfg(windows)]
    // CREATE_NO_WINDOW: a console of its own that is never shown, nor in the picture.
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    let said = child.stderr.take().map(words);
    let until = Instant::now() + limit;
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if stop.load(Ordering::Relaxed) => break Err(Ended::Stopped),
            Ok(None) if Instant::now() >= until => break Err(Ended::Late),
            Ok(None) => std::thread::sleep(LOOK),
            Err(e) => break Err(failed(e)),
        }
    };
    let status = match ended {
        Ok(status) => status,
        Err(why) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(why);
        }
    };
    if status.success() && file.is_file() {
        return Ok(());
    }
    // What it started may hold its end open: its words are not waited for long.
    let said = said.and_then(|s| s.recv_timeout(Duration::from_secs(1)).ok()).unwrap_or_default();
    Err(Ended::Failed(match (said.is_empty(), status.success()) {
        (false, _) => said,
        (true, true) => "it gave no picture".into(),
        (true, false) => format!("it ended with {status}"),
    }))
}

/// What a program says of its failure, its first line, read as it comes so that it never waits for us.
fn words(from: std::process::ChildStderr) -> std::sync::mpsc::Receiver<String> {
    use std::io::Read;
    let (say, heard) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut from = from;
        let mut first = Vec::new();
        let _ = from.by_ref().take(4096).read_to_end(&mut first);
        let line = String::from_utf8_lossy(&first).lines().map(str::trim).find(|l| !l.is_empty()).map(crate::one_line);
        let _ = say.send(line.unwrap_or_default());
        let _ = std::io::copy(&mut from, &mut std::io::sink());
    });
    heard
}

/// A picture's file, within bounds.
fn read(file: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let cannot = |e: std::io::Error| format!("The picture could not be read from {}: {e}", file.display());
    let open = std::fs::File::open(file).map_err(cannot)?;
    let about = open.metadata().map_err(cannot)?;
    if !about.is_file() {
        return Err(format!("{} is no file: no picture was taken.", file.display()));
    }
    let mut bytes = Vec::new();
    open.take(MOST_BYTES + 1).read_to_end(&mut bytes).map_err(cannot)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(format!("The picture is over {} MB.", MOST_BYTES / 1024 / 1024));
    }
    Ok(bytes)
}

/// The picture as it is given: looked at, and brought down unless it is asked for whole.
fn shaped(raw: Raw, full: bool, system: System) -> Result<Taken, String> {
    let bad = |e: image::ImageError| format!("What was given is no picture that can be read: {e}");
    let mut reader = image::ImageReader::with_format(Cursor::new(&raw.bytes), image::ImageFormat::Png);
    reader.limits(image::Limits::default());
    let picture = reader.decode().map_err(bad)?;
    let was = (picture.width(), picture.height());
    let doubt = one_colour(&picture).then_some(match system {
        System::Mac => MAC_MAY,
        _ => "It is one colour all over: the desktop may keep the screen from being taken this way.",
    });
    let taken = |png, size| Taken { png, size, was, shows: raw.shows, left: raw.left.clone(), doubt };
    if full || was.0.max(was.1) <= LONGER_SIDE {
        return Ok(taken(raw.bytes, was));
    }
    let small = picture.resize(LONGER_SIDE, LONGER_SIDE, image::imageops::FilterType::CatmullRom);
    // A screen has nothing behind it: without the fourth value the file is smaller.
    let clear = small.color().has_alpha() && small.to_rgba8().pixels().any(|p| p.0[3] != 255);
    let small = if clear { small } else { image::DynamicImage::ImageRgb8(small.into_rgb8()) };
    let mut png = Vec::new();
    small.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(bad)?;
    let size = (small.width(), small.height());
    Ok(taken(png, size))
}

/// Whether nothing is seen on it.
fn one_colour(picture: &image::DynamicImage) -> bool {
    use image::GenericImageView;
    let first = picture.get_pixel(0, 0);
    picture.pixels().all(|(_, _, p)| p == first)
}

#[cfg(target_os = "linux")]
mod portal {
    //! The desktop's portal, asked over the session bus. It answers with a place of the bus' at which its real answer
    //! comes later, once the person has said what they want.

    use std::path::PathBuf;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use super::{Ask, Limits, PICKED, Raw, STOPPED, WHOLE, What, number, read};
    use crate::bus::{BUS, BUS_PATH, Bus, SOON};
    use crate::wire::{Kind, Message, Value};

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const REQUEST: &str = "org.freedesktop.portal.Request";

    /// How asking it went.
    pub enum Went {
        Taken(Raw),
        /// It was refused, or it did not come: said in words, and nothing else is tried.
        Not(String),
        /// Nobody here takes such a call: another way may be tried.
        NoPortal(String),
    }

    pub fn take(address: &str, ask: &Ask, limits: Limits) -> Went {
        let mut bus = match Bus::open(address) {
            Ok(bus) => bus,
            Err(e) => return Went::NoPortal(e.to_string()),
        };
        // The bus names the places of our requests by our own name, so the answer is listened for before it can come.
        let token = format!("code_arena_{}_{}", std::process::id(), number());
        let sender = bus.name.trim_start_matches(':').replace('.', "_");
        let place = format!("{PATH}/request/{sender}/{token}");
        let rule = |place: &str| {
            format!("type='signal',sender='{PORTAL}',interface='{REQUEST}',member='Response',path='{place}'")
        };
        let listen = |bus: &mut Bus, place: &str| {
            bus.ask(BUS, BUS_PATH, BUS, "AddMatch", vec![rule(place).as_str().into()], Instant::now() + SOON)
        };
        if let Err(e) = listen(&mut bus, &place) {
            return Went::NoPortal(e.to_string());
        }
        let options = Value::named([
            ("handle_token", Value::from(token.as_str())),
            // The desktop's own window, in which the person picks.
            ("interactive", Value::Bool(ask.what == What::Window)),
        ]);
        // No NO_START: the portal is a program the bus starts when it is first needed.
        let asked = bus.send(Message {
            to: PORTAL.into(),
            path: PATH.into(),
            interface: "org.freedesktop.portal.Screenshot".into(),
            member: "Screenshot".into(),
            body: vec!["".into(), options],
            ..Message::default()
        });
        let asked = match asked {
            Ok(serial) => serial,
            Err(e) => return Went::NoPortal(e.to_string()),
        };
        let answer = match wait(&mut bus, ask, limits.begins, |m| m.answers == Some(asked)) {
            Ok(m) => m,
            Err(Not::Stopped) => return Went::Not(STOPPED.into()),
            Err(Not::Late) => return Went::NoPortal("its portal does not answer".into()),
            Err(Not::Lost(e)) => return Went::NoPortal(e),
        };
        if answer.kind != Kind::Return {
            let why = answer.error.strip_prefix("org.freedesktop.DBus.Error.").unwrap_or(&answer.error);
            let none = ["ServiceUnknown", "NameHasNoOwner", "UnknownMethod", "UnknownInterface", "UnknownObject"];
            let slow = ["TimedOut", "Timeout", "NoReply"];
            if none.contains(&why) || slow.contains(&why) || why.starts_with("Spawn.") {
                return Went::NoPortal("it has no portal for it".into());
            }
            return Went::Not(format!("The desktop did not take the picture: {}", crate::one_line(&answer.error)));
        }
        // An older portal names the place itself.
        let place = match answer.body.first() {
            Some(Value::Path(given)) if *given != place => {
                if let Err(e) = listen(&mut bus, given) {
                    return Went::Not(format!("The desktop's answer could not be waited for: {e}"));
                }
                given.clone()
            }
            _ => place,
        };
        // Any program on the bus can send us a signal: this one is the portal's, by the name that took the call.
        let theirs = |m: &Message| {
            m.kind == Kind::Signal
                && m.member == "Response"
                && m.interface == REQUEST
                && m.path == place
                && m.from == answer.from
        };
        let response = match wait(&mut bus, ask, limits.person, theirs) {
            Ok(m) => m,
            Err(Not::Stopped) => return Went::Not(STOPPED.into()),
            Err(Not::Late) => {
                return Went::Not(format!(
                    "The desktop gave no picture within {} s: it may have asked, and nobody answered.",
                    limits.person.as_secs()
                ));
            }
            Err(Not::Lost(e)) => return Went::Not(format!("The desktop went away before it gave the picture: {e}")),
        };
        match response.body.as_slice() {
            [Value::U32(0), Value::List(_, items)] => match uri(items).and_then(file) {
                Some(file) => match read(&file) {
                    // The person picks in the desktop's window, and may pick the whole screen there.
                    Ok(bytes) => {
                        let shows = if ask.what == What::Window { PICKED } else { WHOLE };
                        Went::Taken(Raw { bytes, shows, left: Some(file) })
                    }
                    Err(why) => Went::Not(why),
                },
                None => Went::Not("The desktop said it took the picture, and not where it is.".into()),
            },
            [Value::U32(1), ..] => Went::Not("It was turned down in the desktop's window: no picture was taken.".into()),
            _ => Went::Not(
                "The desktop refused, or could not take one: no picture was taken. If it was once told not to let Code \
                 Arena take pictures of the screen, its settings have that under the programs' permissions."
                    .into(),
            ),
        }
    }

    enum Not {
        Late,
        Stopped,
        Lost(String),
    }

    /// The first message this is true of. The request ends with the connection, so what nobody waits for is not taken
    /// later.
    fn wait(bus: &mut Bus, ask: &Ask, limit: Duration, is: impl Fn(&Message) -> bool) -> Result<Message, Not> {
        let until = Instant::now() + limit;
        loop {
            while let Some(message) = bus.next().map_err(|e| Not::Lost(e.to_string()))? {
                if is(&message) {
                    return Ok(message);
                }
            }
            if ask.stop.load(Ordering::Relaxed) {
                return Err(Not::Stopped);
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Not::Late);
            }
            bus.more_within(left.min(Duration::from_millis(100))).map_err(|e| Not::Lost(e.to_string()))?;
        }
    }

    fn uri(items: &[Value]) -> Option<&str> {
        items.iter().find_map(|item| match item {
            Value::Entry(e) if e.0 == Value::from("uri") => match &e.1 {
                Value::Any(v) => match &**v {
                    Value::Text(uri) => Some(uri.as_str()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
    }

    /// The file of a `file://` address of this computer.
    pub(super) fn file(uri: &str) -> Option<PathBuf> {
        let path = uri.strip_prefix("file://")?;
        let path = path.strip_prefix("localhost").unwrap_or(path);
        path.starts_with('/').then(|| crate::bus::plain(path)).flatten().map(PathBuf::from)
    }
}

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
