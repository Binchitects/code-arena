//! No real screen, no real portal and none of the machine's programs: stand-ins of the tests' own.

use super::*;

/// Long enough for a busy machine; no test waits this long but one that fails.
const NEVER: Duration = Duration::from_secs(60);

const FEW: Limits = Limits { begins: NEVER, soon: NEVER, person: NEVER };

fn here(system: System, env: &[(&'static str, &str)]) -> Here {
    let env = env.iter().map(|(k, v)| (*k, OsString::from(v))).collect();
    Here { system, env, bus: None, limits: FEW }
}

/// A picture of two colours, so that it is no empty one.
fn png(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(width, height, |x, _| image::Rgb([if x == 0 { 200 } else { 10 }, 20, 30]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("a picture");
    out
}

fn raw(bytes: Vec<u8>) -> Raw {
    Raw { bytes, shows: WHOLE, left: None }
}

#[test]
fn there_is_a_screen_only_where_the_person_sits_at_it() {
    let linux = |env: &[(&'static str, &str)]| here(System::Linux, env).screen();
    assert_eq!(linux(&[("WAYLAND_DISPLAY", "wayland-0")]), Ok(()));
    assert_eq!(linux(&[("DISPLAY", ":0")]), Ok(()));
    assert!(linux(&[]).expect_err("a server").contains("without a desktop"));
    assert!(linux(&[("DISPLAY", "")]).is_err(), "an empty one names none");
    assert!(linux(&[("DISPLAY", ":0"), ("WSL_DISTRO_NAME", "Ubuntu")]).expect_err("WSL").contains("WSL"));
    for ssh in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
        for system in [System::Linux, System::Mac, System::Windows] {
            // X11's forwarding gives a display too.
            let why = here(system, &[(ssh, "x"), ("DISPLAY", "localhost:10.0")]).screen().expect_err("another's");
            assert!(why.contains("that computer's screen"), "{why}");
        }
    }
    assert_eq!(here(System::Mac, &[]).screen(), Ok(()));
    assert_eq!(here(System::Windows, &[]).screen(), Ok(()));
    assert!(here(System::Other, &[]).screen().is_err());
}

#[test]
fn nothing_is_run_where_there_is_no_screen() {
    let d = tempfile::tempdir().expect("temp");
    let stop = AtomicBool::new(false);
    let ask = Ask { what: What::Screen, full: false, folder: d.path(), project: d.path(), stop: &stop };
    assert!(here(System::Linux, &[("PATH", "/usr/bin")]).take(&ask).expect_err("none").contains("no screen here"));
}

#[test]
fn a_large_picture_is_brought_down_and_a_whole_one_is_left_as_it_is() {
    let large = png(3136, 400);
    let small = shaped(raw(large.clone()), false, System::Linux).expect("a picture");
    assert_eq!((small.size, small.was, small.doubt), ((1568, 200), (3136, 400), None));
    let read = image::load_from_memory(&small.png).expect("a picture still");
    assert_eq!((read.width(), read.height()), small.size);
    let whole = shaped(raw(large.clone()), true, System::Linux).expect("a picture");
    assert_eq!((whole.size, whole.png == large), ((3136, 400), true));
    let little = png(1568, 10);
    assert!(shaped(raw(little.clone()), false, System::Linux).expect("a picture").png == little, "not made anew");
}

#[test]
fn a_picture_with_nothing_on_it_is_doubted_and_what_is_none_is_said() {
    let mut empty = Vec::new();
    image::RgbImage::new(40, 30).write_to(&mut Cursor::new(&mut empty), image::ImageFormat::Png).expect("a picture");
    let doubt = |system| shaped(raw(empty.clone()), false, system).expect("a picture").doubt.expect("doubted");
    assert!(doubt(System::Linux).contains("one colour"));
    assert!(doubt(System::Mac).contains("Screen & System Audio Recording"));
    assert!(shaped(raw(b"<html>".to_vec()), false, System::Linux).expect_err("none").contains("no picture"));
}

fn told(way: &Way) -> Vec<String> {
    way.args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
}

#[test]
fn a_mac_is_asked_with_its_own_program() {
    let screen = mac(What::Screen);
    assert_eq!((screen.name.as_ref(), screen.person), ("/usr/sbin/screencapture", false));
    assert_eq!(told(&screen), ["-x", "-t", "png", FILE], "-x: no sound");
    let window = mac(What::Window);
    assert!(window.person && told(&window).contains(&"-w".into()), "the person clicks on it");
}

#[test]
fn windows_is_asked_with_its_own_powershell_at_the_screens_own_size() {
    let screen = windows(What::Screen, Some(OsStr::new(r"C:\Windows")));
    assert_eq!(screen.name, r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    assert_eq!(screen.variable, Some("CODE_ARENA_PICTURE"));
    let args = told(&screen);
    let script = args.last().expect("a script");
    assert!(!script.contains('"') && !args.contains(&FILE.to_string()), "nothing a command line would change");
    // It says it knows of scaled screens before it asks for their size.
    let at = |words: &str| script.find(words).unwrap_or_else(|| panic!("{words}: {script}"));
    assert!(at("::SetProcessDpiAwarenessContext(") < at("Add-Type -AssemblyName"));
    assert!(at("VirtualScreen") < at("CopyFromScreen") && at("CopyFromScreen") < at("$env:CODE_ARENA_PICTURE"));
    let window = windows(What::Window, None);
    assert_eq!((window.name.as_ref(), window.shows), ("powershell.exe", ACTIVE));
    assert!(
        told(&window).last().is_some_and(|s| s.contains("GetForegroundWindow()\n") && !s.contains("VirtualScreen"))
    );
}

#[test]
fn programs_of_x11_are_not_asked_under_wayland_nor_waylands_under_x11() {
    let names = |what, wayland| programs(what, wayland).iter().map(|w| w.name.to_string()).collect::<Vec<_>>();
    assert_eq!(names(What::Screen, true), ["grim", "spectacle", "gnome-screenshot"]);
    assert_eq!(names(What::Screen, false), ["spectacle", "gnome-screenshot", "maim", "scrot", "import"]);
    assert_eq!(names(What::Window, true), ["spectacle", "gnome-screenshot"]);
    assert_eq!(names(What::Window, false), ["spectacle", "gnome-screenshot", "maim", "scrot", "import"]);
    for what in [What::Screen, What::Window] {
        for way in programs(what, true).iter().chain(&programs(what, false)) {
            assert_eq!(way.args.iter().filter(|a| *a == FILE).count(), 1, "{way:?}");
        }
    }
}

/// Stand-in programs in a folder that is the whole PATH.
#[cfg(target_os = "linux")]
mod by_a_program {
    use super::*;

    struct Desk {
        _d: tempfile::TempDir,
        bin: PathBuf,
        folder: PathBuf,
        project: PathBuf,
        here: Here,
    }

    impl Desk {
        fn new(wayland: bool) -> Desk {
            let d = tempfile::tempdir().expect("temp");
            let of = |name: &str| {
                let p = d.path().join(name);
                std::fs::create_dir(&p).expect("a folder");
                p
            };
            let (bin, folder, project) = (of("bin"), of("pictures"), of("project"));
            std::fs::write(d.path().join("made.png"), png(8, 4)).expect("written");
            let path = bin.to_string_lossy().into_owned();
            let display = if wayland { "WAYLAND_DISPLAY" } else { "DISPLAY" };
            let here = here(System::Linux, &[("PATH", &path), (display, "x")]);
            Desk { bin, folder, project, here, _d: d }
        }

        /// A program of this name: `does` is what it does, `$MADE` a picture, `$RAN` a file each run leaves a line in.
        fn has(&self, name: &str, does: &str) {
            use std::os::unix::fs::PermissionsExt;
            let at = self._d.path().display();
            let text = format!(
                "#!/bin/sh\nPATH=/usr/bin:/bin\nMADE='{at}/made.png'\necho \"{name} $*\" >> '{at}/ran'\n{does}\n"
            );
            let file = self.bin.join(name);
            std::fs::write(&file, text).expect("written");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("made to run");
        }

        fn ran(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self._d.path().join("ran")).unwrap_or_default();
            text.lines().filter_map(|l| l.split(' ').next()).map(str::to_string).collect()
        }

        fn take(&self, what: What, stop: &AtomicBool) -> Result<Taken, String> {
            // A file being written by another test's fork may be busy for a moment: that is Linux's, not ours.
            loop {
                let ask = Ask { what, full: false, folder: &self.folder, project: &self.project, stop };
                match self.here.take(&ask) {
                    Err(e) if e.contains("Text file busy") => std::thread::yield_now(),
                    other => return other,
                }
            }
        }

        fn left(&self) -> usize {
            std::fs::read_dir(&self.folder).expect("the folder").count()
        }
    }

    /// Takes the last argument for the file.
    const GIVES: &str = "for f; do :; done; cp \"$MADE\" \"$f\"";

    #[test]
    fn the_first_program_that_can_gives_it_and_leaves_nothing_behind() {
        let d = Desk::new(true);
        d.has("grim", "echo 'compositor does not support wlr-screencopy' >&2; exit 1");
        d.has("gnome-screenshot", "cp \"$MADE\" \"$2\"");
        d.has("scrot", GIVES);
        let taken = d.take(What::Screen, &AtomicBool::new(false)).expect("a picture");
        assert_eq!((taken.size, taken.shows, taken.left), ((8, 4), WHOLE, None));
        assert_eq!((d.ran(), d.left()), (vec!["grim".to_string(), "gnome-screenshot".into()], 0));
    }

    #[test]
    fn what_each_program_said_is_told_when_none_gives_one() {
        let d = Desk::new(false);
        d.has("maim", "printf 'cannot see\\tit\\nmore\\n' >&2; exit 1");
        d.has("scrot", "exit 0");
        let why = d.take(What::Screen, &AtomicBool::new(false)).expect_err("none");
        assert!(why.contains("maim: cannot see it; scrot: it gave no picture"), "{why}");
    }

    #[test]
    fn where_no_program_is_there_their_names_are_told() {
        let d = Desk::new(true);
        d.has("maim", GIVES);
        let why = d.take(What::Screen, &AtomicBool::new(false)).expect_err("none");
        assert!(why.contains("grim, spectacle, gnome-screenshot.") && d.ran().is_empty(), "{why}");
    }

    #[test]
    fn a_person_who_turned_one_window_down_is_not_asked_by_the_next_program() {
        let d = Desk::new(false);
        d.has("maim", "exit 1");
        d.has("scrot", GIVES);
        let why = d.take(What::Window, &AtomicBool::new(false)).expect_err("turned down");
        assert!(why.starts_with("No picture was taken. maim: "), "{why}");
        assert_eq!(d.ran(), ["maim"]);
    }

    #[test]
    fn a_program_of_the_projects_is_not_run() {
        let mut d = Desk::new(false);
        d.has("scrot", GIVES);
        // On PATH as a tool that puts the project's folder there does it; and a link to it from elsewhere.
        d.project = d.bin.clone();
        assert!(d.take(What::Screen, &AtomicBool::new(false)).is_err());
        let links = d._d.path().join("links");
        std::fs::create_dir(&links).expect("a folder");
        std::os::unix::fs::symlink(d.bin.join("scrot"), links.join("scrot")).expect("a link");
        d.here.env.insert("PATH", links.into_os_string());
        assert!(d.take(What::Screen, &AtomicBool::new(false)).is_err() && d.ran().is_empty());
        // Nor one named by where Code Arena was started.
        assert_eq!(find("scrot", Some(OsStr::new("bin:.::")), d._d.path()), None);
    }

    #[test]
    fn a_program_that_takes_too_long_is_ended_and_so_is_one_nobody_waits_for() {
        let mut d = Desk::new(false);
        d.has("scrot", "exec sleep 600");
        d.here.limits.soon = Duration::from_millis(50);
        let began = Instant::now();
        assert!(d.take(What::Screen, &AtomicBool::new(false)).expect_err("late").contains("within"));
        d.here.limits.soon = Duration::from_secs(600);
        let stop = AtomicBool::new(false);
        let ran = d.ran().len();
        std::thread::scope(|s| {
            let asked = s.spawn(|| d.take(What::Screen, &stop));
            while d.ran().len() == ran {
                std::thread::sleep(Duration::from_millis(5));
            }
            stop.store(true, Ordering::Relaxed);
            assert_eq!(asked.join().expect("ended"), Err(STOPPED.to_string()));
        });
        assert!(began.elapsed() < Duration::from_secs(300) && d.left() == 0);
    }
}

#[cfg(target_os = "linux")]
mod by_the_portal {
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use super::super::portal::file;
    use super::*;
    use crate::bus::{BUS, BUS_PATH, Bus};
    use crate::linux::tests::{Far, daemon, place};
    use crate::wire::{Kind, Message, NO_START, Value};

    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    /// The portal's own name on the bus, which its answers come from.
    const OWN: &str = ":1.20";

    /// The picture is asked for on this bus, on a thread of its own since the bus' end is played by the test's. No
    /// program is on the PATH: what is given is the portal's.
    fn asks(address: &str, what: What, limits: Limits) -> JoinHandle<Result<Taken, String>> {
        let mut here = here(System::Linux, &[("WAYLAND_DISPLAY", "x"), ("PATH", "/nowhere")]);
        (here.bus, here.limits) = (Some(address.into()), limits);
        std::thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let none = Path::new("/nowhere");
            here.take(&Ask { what, full: false, folder: none, project: none, stop: &stop })
        })
    }

    struct Portal {
        far: Far,
        asked: Message,
        /// Where the answer is listened for.
        place: String,
    }

    impl Portal {
        /// Up to the call itself, whose answer is still to be given.
        fn asked(at: &std::os::unix::net::UnixListener) -> Portal {
            let mut far = Far::accept(at);
            let rule = far.expect("AddMatch");
            far.answer(&rule, vec![]);
            let asked = far.expect("Screenshot");
            let Some(Value::Text(rule)) = rule.body.first() else { panic!("no rule") };
            assert!(rule.contains("sender='org.freedesktop.portal.Desktop'"), "{rule}");
            let place = rule.split("path='").nth(1).and_then(|r| r.strip_suffix('\'')).expect("a path").to_string();
            Portal { far, asked, place }
        }

        fn option(&self, name: &str) -> Value {
            let Some(Value::List(_, items)) = self.asked.body.get(1) else { panic!("{:?}", self.asked) };
            let found = items.iter().find_map(|i| match i {
                Value::Entry(e) if e.0 == Value::from(name) => Some(e.1.clone()),
                _ => None,
            });
            found.expect("the option")
        }

        fn takes_it(&mut self) {
            self.far.send(Message {
                kind: Kind::Return,
                answers: Some(self.asked.serial),
                from: OWN.into(),
                body: vec![Value::Path(self.place.clone())],
                ..Message::default()
            });
        }

        fn answers(&mut self, from: &str, path: &str, body: Vec<Value>) {
            self.far.send(Message {
                kind: Kind::Signal,
                path: path.into(),
                from: from.into(),
                interface: "org.freedesktop.portal.Request".into(),
                member: "Response".into(),
                body,
                ..Message::default()
            });
        }
    }

    fn uri(file: &Path) -> Vec<Value> {
        let uri = format!("file://{}", file.display()).replace(' ', "%20");
        vec![Value::U32(0), Value::named([("uri", uri.as_str().into())])]
    }

    fn refused() -> Vec<Value> {
        vec![Value::U32(2), Value::named([])]
    }

    #[test]
    fn the_picture_is_the_portals_and_its_own_file_stays() {
        let (d, at, address) = place();
        let asked = asks(&address, What::Screen, FEW);
        let mut portal = Portal::asked(&at);
        assert_eq!((portal.asked.to.as_str(), portal.asked.path.as_str()), (PORTAL, "/org/freedesktop/portal/desktop"));
        assert_eq!(portal.asked.flags & NO_START, 0, "it is started if it does not run yet");
        assert_eq!(portal.option("interactive"), Value::Bool(false).any());
        // The place is made of our name on the bus and the token we gave.
        let Value::Any(token) = portal.option("handle_token") else { panic!("no token") };
        let Value::Text(token) = *token else { panic!("no token") };
        assert_eq!(portal.place, format!("/org/freedesktop/portal/desktop/request/1_7/{token}"));
        portal.takes_it();
        let made = d.path().join("Screenshot From 2026.png");
        std::fs::write(&made, png(2000, 1000)).expect("written");
        // What another program sends, and what is for another request, is not heard.
        portal.answers(":1.66", &portal.place.clone(), refused());
        portal.answers(OWN, "/org/freedesktop/portal/desktop/request/1_7/other", refused());
        portal.answers(OWN, &portal.place.clone(), uri(&made));
        let taken = asked.join().expect("no panic").expect("a picture");
        assert_eq!((taken.size, taken.was, taken.shows), ((1568, 784), (2000, 1000), WHOLE));
        assert_eq!(taken.left.as_deref(), Some(made.as_path()));
        assert!(made.is_file(), "the desktop's file is the person's");
    }

    #[test]
    fn a_window_is_picked_in_the_desktops_own_window() {
        let (d, at, address) = place();
        let asked = asks(&address, What::Window, FEW);
        let mut portal = Portal::asked(&at);
        assert_eq!(portal.option("interactive"), Value::Bool(true).any());
        // An older portal names another place, which is listened at too.
        portal.place = "/org/freedesktop/portal/desktop/request/its_own".into();
        portal.takes_it();
        let rule = portal.far.expect("AddMatch");
        portal.far.answer(&rule, vec![]);
        let made = d.path().join("one.png");
        std::fs::write(&made, png(8, 4)).expect("written");
        portal.answers(OWN, &portal.place.clone(), uri(&made));
        assert_eq!(asked.join().expect("no panic").expect("a picture").shows, PICKED);
    }

    #[test]
    fn a_no_is_a_no_and_no_other_way_is_tried() {
        for (body, says) in [
            (vec![Value::U32(1), Value::named([])], "turned down"),
            (refused(), "The desktop refused, or could not"),
            (vec![Value::U32(0), Value::named([])], "not where it is"),
        ] {
            let (_d, at, address) = place();
            let asked = asks(&address, What::Screen, FEW);
            let mut portal = Portal::asked(&at);
            portal.takes_it();
            portal.answers(OWN, &portal.place.clone(), body);
            let why = asked.join().expect("no panic").expect_err("a no");
            assert!(why.contains(says) && !why.contains("grim"), "{why}");
        }
    }

    #[test]
    fn only_a_desktop_without_such_a_portal_leads_to_the_programs() {
        for (error, tried) in [
            ("org.freedesktop.DBus.Error.ServiceUnknown", true),
            ("org.freedesktop.DBus.Error.UnknownMethod", true),
            ("org.freedesktop.DBus.Error.Spawn.ChildExited", true),
            ("org.freedesktop.DBus.Error.AccessDenied", false),
            ("org.freedesktop.portal.Error.NotAllowed", false),
        ] {
            let (_d, at, address) = place();
            let asked = asks(&address, What::Screen, FEW);
            let mut portal = Portal::asked(&at);
            portal.far.refuse(&portal.asked, error);
            let why = asked.join().expect("no panic").expect_err("none");
            assert_eq!(why.contains("grim"), tried, "{error}: {why}");
        }
    }

    #[test]
    fn nobody_answers_the_desktop_and_the_request_ends_with_the_connection() {
        let (_d, at, address) = place();
        let asked = asks(&address, What::Screen, Limits { person: Duration::from_millis(50), ..FEW });
        let mut portal = Portal::asked(&at);
        portal.takes_it();
        assert!(asked.join().expect("no panic").expect_err("late").contains("nobody answered"));
        assert!(portal.far.next().is_none(), "the connection is closed");
    }

    #[test]
    fn nobody_waits_for_it_any_more() {
        let (_d, at, address) = place();
        let mut here = here(System::Linux, &[("WAYLAND_DISPLAY", "x")]);
        here.bus = Some(address);
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let none = Path::new("/nowhere");
            let ask = Ask { what: What::Screen, full: false, folder: none, project: none, stop: &stop };
            let here = &here;
            let asked = s.spawn(move || here.take(&ask));
            let mut portal = Portal::asked(&at);
            portal.takes_it();
            stop.store(true, Ordering::Relaxed);
            assert_eq!(asked.join().expect("ended"), Err(STOPPED.to_string()));
            assert!(portal.far.next().is_none(), "the connection is closed, and the desktop's question with it");
        });
    }

    #[test]
    fn only_a_file_of_this_computer_is_one() {
        assert_eq!(file("file:///tmp/a%20b.png"), Some("/tmp/a b.png".into()));
        assert_eq!(file("file://localhost/tmp/a.png"), Some("/tmp/a.png".into()));
        for other in ["file://other/tmp/a.png", "https://a/b.png", "/tmp/a.png", "file://", "file:///%zz"] {
            assert_eq!(file(other), None, "{other}");
        }
    }

    /// The rule and the names as a real `dbus-daemon` takes them, where the machine has one.
    #[test]
    fn a_portal_on_a_real_bus_is_heard() {
        let Some(bus) = daemon() else {
            eprintln!("skipped: no dbus-daemon here");
            return;
        };
        let d = tempfile::tempdir().expect("temp");
        let made = d.path().join("made.png");
        std::fs::write(&made, png(8, 4)).expect("written");
        let until = Instant::now() + NEVER;
        let mut portal = Bus::open(&bus.address).expect("the bus");
        portal.ask(BUS, BUS_PATH, BUS, "RequestName", vec![PORTAL.into(), Value::U32(4)], until).expect("a name");
        // Another program on the bus, which sends the same signal first.
        let mut other = Bus::open(&bus.address).expect("the bus");
        let (say, heard) = mpsc::channel();
        let asked = asks(&bus.address, What::Screen, FEW);
        let call = loop {
            if let Some(m) = portal.next().expect("a message") {
                if m.member == "Screenshot" {
                    break m;
                }
                continue;
            }
            assert!(Instant::now() < until, "it never came");
            portal.more_within(Duration::from_millis(100)).expect("open");
        };
        let token = match call.body.get(1) {
            Some(Value::List(_, items)) => items.iter().find_map(|i| match i {
                Value::Entry(e) if e.0 == Value::from("handle_token") => match &e.1 {
                    Value::Any(v) => match &**v {
                        Value::Text(t) => Some(t.clone()),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            }),
            _ => None,
        };
        let sender = call.from.trim_start_matches(':').replace('.', "_");
        let place = format!("/org/freedesktop/portal/desktop/request/{sender}/{}", token.expect("a token"));
        let response = |body| Message {
            kind: Kind::Signal,
            // To the one who asked alone, as the portal sends it.
            to: call.from.clone(),
            path: place.clone(),
            interface: "org.freedesktop.portal.Request".into(),
            member: "Response".into(),
            body,
            ..Message::default()
        };
        other.send(response(refused())).expect("sent");
        // The bus has passed it on once it answers the sender's next call.
        other.ask(BUS, BUS_PATH, BUS, "GetId", vec![], until).expect("an answer");
        portal
            .send(Message {
                kind: Kind::Return,
                answers: Some(call.serial),
                to: call.from.clone(),
                body: vec![Value::Path(place.clone())],
                ..Message::default()
            })
            .expect("sent");
        portal.send(response(uri(&made))).expect("sent");
        say.send(asked.join().expect("no panic")).expect("said");
        assert_eq!(heard.recv().expect("said").expect("a picture").size, (8, 4));
    }
}
