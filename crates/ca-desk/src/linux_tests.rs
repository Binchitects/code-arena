//! The icon against a bus and a desktop of the tests' own: one written here, which can say what no real bus would,
//! and a real `dbus-daemon` on a socket of its own where the machine has one. Never the person's own bus.

use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use super::*;
use crate::Sign;
use crate::wire::HEAD;

/// Nothing here takes this long: it is how long a test waits for what never comes before it fails.
pub(crate) const NEVER: Duration = Duration::from_secs(60);

fn look(sign: Sign) -> Look {
    Look { sign, words: "Code Arena".into() }
}

fn row(id: &str) -> Item {
    Item::Row { id: id.into(), text: id.into(), on: true, ticked: None }
}

/// What is heard, one after another.
fn ear() -> (Ear, mpsc::Receiver<Heard>) {
    let (say, heard) = mpsc::channel();
    (Arc::new(move |h| drop(say.send(h))), heard)
}

/// The bus' end of one connection.
pub(crate) struct Far {
    socket: UnixStream,
    kept: Vec<u8>,
    serial: u32,
}

impl Far {
    /// Takes the next connection as the bus does, up to the answer to its hello.
    pub(crate) fn accept(at: &UnixListener) -> Far {
        let (socket, _) = at.accept().expect("a connection");
        socket.set_read_timeout(Some(NEVER)).expect("a limit");
        let mut far = Far { socket, kept: Vec::new(), serial: 100 };
        assert_eq!(far.line().first(), Some(&0));
        far.socket.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").expect("written");
        assert_eq!(far.line(), b"BEGIN\r\n");
        let hello = far.expect("Hello");
        far.answer(&hello, vec![":1.7".into()]);
        far
    }

    fn line(&mut self) -> Vec<u8> {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            let mut one = [0];
            self.socket.read_exact(&mut one).expect("a line");
            line.push(one[0]);
        }
        line
    }

    /// The next message; none when the connection was closed.
    pub(crate) fn next(&mut self) -> Option<Message> {
        loop {
            if let Some(head) = self.kept.first_chunk::<HEAD>() {
                let length = Message::length(head).expect("a length");
                if self.kept.len() >= length {
                    let bytes: Vec<u8> = self.kept.drain(..length).collect();
                    return Some(Message::read(&bytes).expect("a message"));
                }
            }
            let mut some = [0; 4096];
            match self.socket.read(&mut some) {
                Ok(0) => return None,
                Ok(n) => self.kept.extend_from_slice(&some[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => return None,
                Err(e) => panic!("nothing came: {e}"),
            }
        }
    }

    pub(crate) fn expect(&mut self, member: &str) -> Message {
        let message = self.next().expect("still open");
        assert_eq!(message.member, member, "{message:?}");
        message
    }

    pub(crate) fn send(&mut self, mut message: Message) -> u32 {
        self.serial += 1;
        message.serial = self.serial;
        self.socket.write_all(&message.bytes()).expect("written");
        self.serial
    }

    pub(crate) fn answer(&mut self, to: &Message, body: Vec<Value>) {
        self.send(Message {
            kind: Kind::Return,
            answers: Some(to.serial),
            from: to.to.clone(),
            body,
            ..Message::default()
        });
    }

    pub(crate) fn refuse(&mut self, to: &Message, error: &str) {
        self.send(Message {
            kind: Kind::Error,
            answers: Some(to.serial),
            error: error.into(),
            from: to.to.clone(),
            ..Message::default()
        });
    }

    fn signal(&mut self, from: &str, interface: &str, member: &str, body: Vec<Value>) {
        self.send(Message {
            kind: Kind::Signal,
            path: "/x".into(),
            from: from.into(),
            interface: interface.into(),
            member: member.into(),
            body,
            ..Message::default()
        });
    }

    fn owner(&mut self, from: &str, old: &str, new: &str) {
        self.signal(from, BUS, "NameOwnerChanged", vec![WATCHER.into(), old.into(), new.into()]);
    }

    /// The icon's first words, the watcher being there under this name, or not (empty). Gives the icon's name.
    fn begin(&mut self, watcher: &str) -> String {
        let name = self.expect("RequestName");
        self.answer(&name, vec![Value::U32(1)]);
        for _ in 0..2 {
            let rule = self.expect("AddMatch");
            self.answer(&rule, vec![]);
        }
        let owner = self.expect("GetNameOwner");
        assert_eq!(owner.flags & crate::wire::NO_START, crate::wire::NO_START, "no program is started for it");
        if watcher.is_empty() {
            self.refuse(&owner, "org.freedesktop.DBus.Error.NameHasNoOwner");
        } else {
            self.answer(&owner, vec![watcher.into()]);
        }
        let Some(Value::Text(name)) = name.body.into_iter().next() else { panic!("no name") };
        name
    }

    /// The watcher takes the icon in, and says whether something shows icons.
    fn register(&mut self, watcher: &str, name: &str, host: bool) {
        let register = self.expect("RegisterStatusNotifierItem");
        assert_eq!((register.to.as_str(), register.path.as_str()), (watcher, WATCHER_PATH));
        assert_eq!(register.body, [Value::from(name)]);
        self.answer(&register, vec![]);
        self.host(host);
    }

    fn host(&mut self, there: bool) {
        let asked = self.expect("Get");
        assert_eq!(asked.body, [WATCHER.into(), "IsStatusNotifierHostRegistered".into()]);
        self.answer(&asked, vec![Value::Bool(there).any()]);
    }

    fn call(&mut self, path: &str, interface: &str, member: &str, flags: u8, body: Vec<Value>) -> u32 {
        self.send(Message {
            flags,
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            from: ":1.9".into(),
            body,
            ..Message::default()
        })
    }
}

/// A place for a bus of the test's own.
pub(crate) fn place() -> (tempfile::TempDir, UnixListener, String) {
    let d = tempfile::tempdir().expect("temp");
    let at = UnixListener::bind(d.path().join("bus")).expect("bind");
    let address = format!("unix:path={},guid=0123456789abcdef0123456789abcdef", d.path().join("bus").display());
    (d, at, address)
}

/// The icon on this bus, made on a thread of its own since the bus' end is played by the test's.
fn icon(address: &str, items: Vec<Item>, ear: Ear) -> std::thread::JoinHandle<Icon> {
    let address = address.to_string();
    static AT_ONCE: [Duration; 2] = [Duration::ZERO; 2];
    std::thread::spawn(move || Icon::on(address, look(Sign::None), items, ear, &AT_ONCE).expect("an icon"))
}

fn next(heard: &mpsc::Receiver<Heard>) -> Heard {
    heard.recv_timeout(NEVER).expect("something is heard")
}

#[test]
fn the_icon_is_seen_while_the_desktop_has_a_tray_and_comes_back_with_it() {
    let (_d, at, address) = place();
    let (ear, heard) = ear();
    let icon = icon(&address, vec![], ear);
    let mut far = Far::accept(&at);
    let icon = icon.join().expect("made");
    // No tray at first: no error, and nothing is seen.
    let name = far.begin("");
    assert!(name.starts_with("org.kde.StatusNotifierItem-"), "{name}");
    // One comes, but nothing shows icons yet; then something does.
    far.owner(BUS, "", ":1.3");
    far.register(":1.3", &name, false);
    far.signal(":1.3", WATCHER, "StatusNotifierHostRegistered", vec![]);
    far.host(true);
    assert_eq!(next(&heard), Heard::Seen(true));
    assert!(icon.seen());
    // It goes (the desktop's shell was started again), and a new one is told of the icon once more.
    far.owner(BUS, ":1.3", "");
    assert_eq!(next(&heard), Heard::Seen(false));
    assert!(!icon.seen());
    far.owner(BUS, "", ":1.20");
    far.register(":1.20", &name, true);
    assert_eq!(next(&heard), Heard::Seen(true));
    // Taken away: the connection ends, and the desktop sees the icon's name go.
    drop(icon);
    assert!(far.next().is_none());
    assert!(heard.try_recv().is_ok_and(|h| h == Heard::Seen(false)));
}

#[test]
fn only_the_bus_itself_is_believed_about_who_is_there() {
    let (_d, at, address) = place();
    let (ear, heard) = ear();
    let icon = icon(&address, vec![], ear);
    let mut far = Far::accept(&at);
    let icon = icon.join().expect("made");
    let name = far.begin(":1.3");
    far.register(":1.3", &name, true);
    assert_eq!(next(&heard), Heard::Seen(true));
    // Another program says that the tray went, that it is another, and that nothing shows icons.
    far.owner(":1.66", ":1.3", "");
    far.owner(":1.66", ":1.3", ":1.66");
    far.signal(":1.66", WATCHER, "StatusNotifierHostUnregistered", vec![]);
    // The next thing the bus hears is the answer to this, and not a word to that program.
    let serial = far.call("/", "org.freedesktop.DBus.Peer", "Ping", 0, vec![]);
    assert_eq!(far.next().expect("open").answers, Some(serial));
    assert!(icon.seen());
}

#[test]
fn a_press_and_a_new_look_go_their_ways() {
    let (_d, at, address) = place();
    let (ear, heard) = ear();
    let icon = icon(&address, vec![row("pet"), row("quit")], ear);
    let mut far = Far::accept(&at);
    let icon = icon.join().expect("made");
    far.begin("");
    let press = |number| vec![Value::I32(number), "clicked".into(), Value::I32(0).any(), Value::U32(0)];
    // One that wants an answer, one that wants none, and the icon itself.
    let serial = far.call(crate::menu::PATH, crate::menu::INTERFACE, "Event", 0, press(1));
    assert_eq!(far.next().expect("open").answers, Some(serial));
    assert_eq!(next(&heard), Heard::Chosen("pet".into()));
    far.call(crate::menu::PATH, crate::menu::INTERFACE, "Event", NO_REPLY, press(2));
    assert_eq!(next(&heard), Heard::Chosen("quit".into()));
    let serial = far.call(crate::item::PATH, crate::item::INTERFACE, "Activate", 0, vec![Value::I32(0), Value::I32(0)]);
    assert_eq!(far.next().expect("open").answers, Some(serial));
    assert_eq!(next(&heard), Heard::Pressed);
    // A wrong call is an error with a name, and the connection goes on.
    let serial = far.call("/nothing", "a.b", "Do", 0, vec![]);
    let error = far.next().expect("open");
    assert_eq!((error.kind, error.answers), (Kind::Error, Some(serial)));
    assert_eq!(error.error, "org.freedesktop.DBus.Error.UnknownObject");
    icon.set(look(Sign::Asks), vec![row("quit")]);
    let said: Vec<String> = (0..5).map(|_| far.next().expect("open").member).collect();
    assert_eq!(said, ["NewIcon", "NewAttentionIcon", "NewToolTip", "NewStatus", "LayoutUpdated"]);
    // Pressed as it was before it changed: the row is gone, and no other is pressed for it.
    let serial = far.call(crate::menu::PATH, crate::menu::INTERFACE, "Event", 0, press(1));
    let error = far.next().expect("open");
    assert_eq!((error.kind, error.answers), (Kind::Error, Some(serial)));
    assert!(heard.try_recv().is_err());
}

#[test]
fn a_malformed_message_ends_the_connection_and_the_icon_comes_back_on_a_new_one() {
    let (_d, at, address) = place();
    let (ear, heard) = ear();
    let icon = icon(&address, vec![], ear);
    let mut far = Far::accept(&at);
    let icon = icon.join().expect("made");
    let name = far.begin(":1.3");
    far.register(":1.3", &name, true);
    assert_eq!(next(&heard), Heard::Seen(true));
    far.socket.write_all(&[0xff; HEAD]).expect("written");
    assert!(far.next().is_none(), "closed");
    assert_eq!(next(&heard), Heard::Seen(false));
    let mut far = Far::accept(&at);
    let name = far.begin(":1.3");
    far.register(":1.3", &name, true);
    assert_eq!(next(&heard), Heard::Seen(true));
    // Once more, now with one that says it is longer than any may be: it is not waited for.
    let mut long = vec![b'l', 1, 0, 1];
    long.extend_from_slice(&u32::MAX.to_le_bytes());
    long.extend_from_slice(&[1; 8]);
    far.socket.write_all(&long).expect("written");
    assert!(far.next().is_none(), "closed");
    assert_eq!(next(&heard), Heard::Seen(false));
    // The waits are used up after this one, and the thread ends by itself.
    let far = Far::accept(&at);
    drop(far);
    assert_eq!(next(&heard), Heard::Over, "and it says so");
    icon.gone.recv_timeout(NEVER).expect("the thread ended");
    assert!(!icon.seen());
}

#[test]
fn an_icon_dropped_by_what_it_hears_does_not_wait_for_itself() {
    let (_d, at, address) = place();
    let kept: Arc<Mutex<Option<Icon>>> = Arc::default();
    let (say, dropped) = mpsc::channel();
    let theirs = kept.clone();
    let ear: Ear = Arc::new(move |h| {
        if h == Heard::Pressed {
            let icon = theirs.lock().expect("held").take();
            let _ = say.send(icon.is_some());
        }
    });
    let icon = icon(&address, vec![], ear);
    let mut far = Far::accept(&at);
    *kept.lock().expect("held") = Some(icon.join().expect("made"));
    far.begin("");
    far.call(crate::item::PATH, crate::item::INTERFACE, "Activate", NO_REPLY, vec![]);
    assert_eq!(dropped.recv_timeout(NEVER), Ok(true));
    assert!(far.next().is_none());
}

/// A real `dbus-daemon` on a socket and with a configuration of the test's own; none where the machine has none that
/// runs. It is ended with this.
pub(crate) struct Daemon {
    child: Child,
    pub(crate) address: String,
    _folder: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn daemon() -> Option<Daemon> {
    let folder = tempfile::tempdir().expect("temp");
    let child = daemon_in(folder.path())?;
    let address = format!("unix:path={}", folder.path().join("bus").display());
    Some(Daemon { child, address, _folder: folder })
}

/// No folder of services is named in it: nothing of the person's is ever started by it.
fn daemon_in(folder: &Path) -> Option<Child> {
    let config = format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy></busconfig>"#,
        folder.join("bus").display()
    );
    std::fs::write(folder.join("bus.conf"), config).expect("written");
    let mut child = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", folder.join("bus.conf").display()))
        .args(["--nofork", "--nopidfile", "--nosyslog", "--print-address"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .ok()?;
    let mut said = String::new();
    // It says its address once it listens there, and nothing when it cannot run.
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take()?), &mut said).ok()?;
    if said.trim().is_empty() {
        let _ = child.wait();
        return None;
    }
    Some(child)
}

/// A desktop's tray of the tests' own: the watcher and what shows the icons in one, as Ubuntu's is.
struct Host {
    bus: Bus,
    until: Instant,
}

impl Host {
    fn on(address: &str) -> Host {
        let until = Instant::now() + NEVER;
        let mut bus = Bus::open(address).expect("the bus");
        let name = vec![WATCHER.into(), Value::U32(4)];
        assert_eq!(bus.ask(BUS, BUS_PATH, BUS, "RequestName", name, until).expect("a name"), [Value::U32(1)]);
        Host { bus, until }
    }

    /// The next message that `wanted` takes.
    fn wait(&mut self, wanted: impl Fn(&Message) -> bool) -> Message {
        loop {
            while let Some(message) = self.bus.next().expect("a message") {
                if wanted(&message) {
                    return message;
                }
            }
            assert!(Instant::now() < self.until, "it never came");
            self.bus.more().expect("still open");
        }
    }

    fn answer(&mut self, to: &Message, body: Vec<Value>) {
        let (answers, to) = (Some(to.serial), to.from.clone());
        self.bus.send(Message { kind: Kind::Return, answers, to, body, ..Message::default() }).expect("sent");
    }

    /// Takes the next icon in; its name.
    fn take_in(&mut self) -> String {
        let register = self.wait(|m| m.member == "RegisterStatusNotifierItem");
        self.answer(&register, vec![]);
        let asked = self.wait(|m| m.member == "Get");
        self.answer(&asked, vec![Value::Bool(true).any()]);
        match register.body.as_slice() {
            [Value::Text(name)] => name.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn ask(&mut self, name: &str, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Vec<Value> {
        self.bus.ask(name, path, interface, member, body, self.until).expect(member)
    }
}

/// The real bus reads every message of ours before it passes it on, and closes the connection for a wrong one: that
/// this goes through is the proof that ours are right. A machine without `dbus-daemon` cannot say.
#[test]
fn a_real_bus_carries_the_icon_its_menu_and_a_press() {
    let Some(daemon) = daemon() else {
        eprintln!("skipped: no dbus-daemon that runs here");
        return;
    };
    assert!(!host_on(&daemon.address).expect("asked"), "no tray on this bus yet");
    let (ear, heard) = ear();
    let items = vec![row("pet"), Item::Line, row("پروژه")];
    let icon = Icon::on(daemon.address.clone(), look(Sign::Working), items, ear, &AGAIN).expect("an icon");
    // The tray comes after the icon, as at a login.
    let mut host = Host::on(&daemon.address);
    let name = host.take_in();
    assert_eq!(next(&heard), Heard::Seen(true));
    let (item, own) = (crate::item::INTERFACE, crate::item::PATH);
    let all = host.ask(&name, own, "org.freedesktop.DBus.Properties", "GetAll", vec![item.into()]);
    let text = format!("{all:?}");
    assert!(text.contains("IconPixmap") && text.contains("ApplicationStatus") && text.contains("/MenuBar"));
    let (menu, bar) = (crate::menu::INTERFACE, crate::menu::PATH);
    let none = || Value::List("s".into(), vec![]);
    let layout = host.ask(&name, bar, menu, "GetLayout", vec![Value::I32(0), Value::I32(-1), none()]);
    assert_eq!(crate::wire::signature(&layout), "u(ia{sv}av)");
    assert!(format!("{layout:?}").contains("پروژه"));
    for path in ["/", own, bar] {
        let xml = host.ask(&name, path, "org.freedesktop.DBus.Introspectable", "Introspect", vec![]);
        assert!(matches!(xml.as_slice(), [Value::Text(xml)] if xml.starts_with("<node>")));
    }
    let press = vec![Value::I32(3), "clicked".into(), Value::I32(0).any(), Value::U32(0)];
    host.ask(&name, bar, menu, "Event", press);
    assert_eq!(next(&heard), Heard::Chosen("پروژه".into()));
    // Another look is said to who listens.
    let rule = vec![Value::Text(format!("type='signal',sender='{name}'"))];
    host.ask(BUS, BUS_PATH, BUS, "AddMatch", rule);
    icon.set(look(Sign::Asks), vec![row("pet")]);
    let status = host.wait(|m| m.member == "NewStatus");
    assert_eq!(status.body, [Value::from("NeedsAttention")]);
    host.wait(|m| m.member == "LayoutUpdated");
    // The tray goes and another comes: the icon is told to it without a word from us.
    drop(host);
    assert_eq!(next(&heard), Heard::Seen(false));
    let mut host = Host::on(&daemon.address);
    assert_eq!(host.take_in(), name);
    assert_eq!(next(&heard), Heard::Seen(true));
    // Taken away, its name goes with it.
    drop(icon);
    let owner = || vec![Value::Text(name.clone())];
    while host.ask(BUS, BUS_PATH, BUS, "NameHasOwner", owner()) != [Value::Bool(false)] {
        assert!(Instant::now() < host.until, "its name stays");
    }
}

#[test]
fn a_session_without_a_bus_says_so_in_words() {
    let (ear, _heard) = ear();
    let gone = "unix:path=/nothing/here/bus".to_string();
    let why = Icon::on(gone, look(Sign::None), vec![], ear, &AGAIN).expect_err("no bus");
    assert!(!why.is_empty());
}
