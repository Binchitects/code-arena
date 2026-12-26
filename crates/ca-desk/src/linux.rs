//! The icon on Linux: a program of its own on the session bus, which the desktop's tray reads. One thread holds the
//! connection. It sleeps until the bus or we have something to say: at rest there is no timer.
//!
//! No tray on the desktop (GNOME without an extension) is no error: the icon is told of as soon as one is there.

use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use ca_pty::tray::Ear;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use crate::bus::{self, BUS, BUS_PATH, Bus};
use crate::item::Face;
use crate::wire::{Kind, Message, NO_REPLY, Value};
use crate::{Heard, Item, Look};

/// Who knows of all icons, on every desktop that shows them.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// A bus that closed the connection is tried again after these waits, one after another, and then no more: the
/// session it belonged to is over.
const AGAIN: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(300),
];
/// After so long a connection was a good one, and the waits begin anew.
const GOOD: Duration = Duration::from_secs(600);

/// The icon; it goes when this is dropped.
#[derive(Debug)]
pub struct Icon {
    shared: Arc<Shared>,
    wake: UnixStream,
    thread: ThreadId,
    gone: mpsc::Receiver<()>,
}

#[derive(Debug, Default)]
struct Shared {
    asked: Mutex<Asked>,
    seen: AtomicBool,
}

/// What the thread is to do when it is woken: only the last look counts.
#[derive(Debug, Default)]
struct Asked {
    new: Option<(Look, Vec<Item>)>,
    leave: bool,
}

impl Icon {
    pub fn new(look: Look, items: Vec<Item>, heard: Ear) -> Result<Icon, String> {
        let address = bus::address().ok_or("this session has no bus (DBUS_SESSION_BUS_ADDRESS is not set)")?;
        Icon::on(address, look, items, heard, &AGAIN)
    }

    pub fn on(
        address: String,
        look: Look,
        items: Vec<Item>,
        heard: Ear,
        again: &'static [Duration],
    ) -> Result<Icon, String> {
        let bus = Bus::open(&address).map_err(|e| e.to_string())?;
        let (wake, woken) = UnixStream::pair().map_err(|e| e.to_string())?;
        for end in [&wake, &woken] {
            end.set_nonblocking(true).map_err(|e| e.to_string())?;
        }
        let shared = Arc::new(Shared::default());
        let (end, gone) = mpsc::channel();
        let stay = Stay { face: Face::new(look, items), shared: shared.clone(), woken, heard };
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || {
                stay.run(bus, &address, again);
                let _ = end.send(());
            })
            .map_err(|e| e.to_string())?;
        Ok(Icon { shared, wake, thread: thread.thread().id(), gone })
    }

    pub fn set(&self, look: Look, items: Vec<Item>) {
        self.tell(|asked| asked.new = Some((look, items)));
    }

    pub fn seen(&self) -> bool {
        self.shared.seen.load(Ordering::Relaxed)
    }

    fn tell(&self, what: impl FnOnce(&mut Asked)) {
        what(&mut self.shared.asked.lock().unwrap_or_else(PoisonError::into_inner));
        // Full means that it is awake already.
        let _ = (&self.wake).write(&[1]);
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        self.tell(|asked| asked.leave = true);
        // So that the icon is gone when this comes back; not on its own thread, nor for ever when what is heard
        // there waits for us.
        if std::thread::current().id() != self.thread {
            let _ = self.gone.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// Whether the desktop shows a tray now. Asked once, answered within seconds.
pub fn host() -> bool {
    bus::address().is_some_and(|address| host_on(&address).unwrap_or(false))
}

fn host_on(address: &str) -> std::io::Result<bool> {
    let until = Instant::now() + bus::SOON;
    let mut bus = Bus::open(address)?;
    if bus.ask(BUS, BUS_PATH, BUS, "NameHasOwner", vec![WATCHER.into()], until)? != [Value::Bool(true)] {
        return Ok(false);
    }
    let asked = vec![WATCHER.into(), "IsStatusNotifierHostRegistered".into()];
    let answer = bus.ask(WATCHER, WATCHER_PATH, "org.freedesktop.DBus.Properties", "Get", asked, until);
    // One that does not know the question shows icons: it is there for nothing else.
    Ok(answer.map_or(true, |a| a != [Value::Bool(false).any()]))
}

/// Why the connection is no longer served.
enum End {
    /// We are done.
    Left,
    /// The bus is gone, or said what is no message.
    Lost,
}

/// What is asked of the bus and not answered yet, by the number of the call.
#[derive(Default)]
struct Open {
    name: Option<u32>,
    owner: Option<u32>,
    register: Option<u32>,
    host: Option<u32>,
}

/// What is known of the desktop's tray over one connection.
#[derive(Default)]
struct Tray {
    /// The name this icon goes by, once the bus gave it.
    ours: String,
    /// The watcher's own name; empty when there is none.
    owner: String,
    registered: bool,
    open: Open,
}

/// The thread's own.
struct Stay {
    face: Face,
    shared: Arc<Shared>,
    woken: UnixStream,
    heard: Ear,
}

impl Stay {
    fn run(mut self, first: Bus, address: &str, again: &[Duration]) {
        let (mut bus, mut waits) = (Some(first), again.iter());
        loop {
            if let Some(mut bus) = bus.take() {
                let since = Instant::now();
                let end = self.serve(&mut bus);
                self.see(false);
                if matches!(end, Ok(End::Left)) {
                    return;
                }
                if since.elapsed() >= GOOD {
                    waits = again.iter();
                }
            }
            let Some(wait) = waits.next() else { return (self.heard)(Heard::Over) };
            if self.sleep(*wait) {
                return;
            }
            bus = Bus::open(address).ok();
        }
    }

    /// Waits so long; true when we are done meanwhile.
    fn sleep(&mut self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            // Rounded up, so that the last part of a millisecond is no busy loop.
            let left = PollTimeout::try_from(left.as_millis() + 1).unwrap_or(PollTimeout::MAX);
            let _ = poll(&mut [PollFd::new(self.woken.as_fd(), PollFlags::POLLIN)], left);
            // Another look meanwhile is what the desktop is told first later on.
            let asked = self.asked();
            if let Some((look, items)) = asked.new {
                self.face.set(look, items);
            }
            if asked.leave || Instant::now() >= until {
                return asked.leave;
            }
        }
    }

    fn asked(&mut self) -> Asked {
        // First the bytes, then what they are about: what is asked after this wakes again.
        while matches!((&self.woken).read(&mut [0; 64]), Ok(n) if n > 0) {}
        std::mem::take(&mut *self.shared.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn see(&self, seen: bool) {
        if self.shared.seen.swap(seen, Ordering::Relaxed) != seen {
            (self.heard)(Heard::Seen(seen));
        }
    }

    /// One connection, from its first words to its end.
    fn serve(&mut self, bus: &mut Bus) -> std::io::Result<End> {
        bus.at_rest()?;
        let mut tray = Tray::default();
        self.begin(bus, &mut tray)?;
        loop {
            while let Some(message) = bus.next()? {
                self.take(bus, &mut tray, message)?;
            }
            let readable = {
                let mut both =
                    [PollFd::new(bus.as_fd(), PollFlags::POLLIN), PollFd::new(self.woken.as_fd(), PollFlags::POLLIN)];
                match poll(&mut both, PollTimeout::NONE) {
                    Err(nix::errno::Errno::EINTR) => continue,
                    other => other?,
                };
                both[0].any().unwrap_or(true)
            };
            let asked = self.asked();
            if asked.leave {
                return Ok(End::Left);
            }
            if let Some((look, items)) = asked.new {
                for (path, interface, member, body) in self.face.set(look, items) {
                    bus.send(Message {
                        kind: Kind::Signal,
                        flags: NO_REPLY,
                        path: path.into(),
                        interface: interface.into(),
                        member: member.into(),
                        body,
                        ..Message::default()
                    })?;
                }
            }
            if readable && bus.more().is_err() {
                return Ok(End::Lost);
            }
        }
    }

    /// Takes a name for the icon, asks to be told of the watcher's coming and going, and then whether it is there
    /// now: in this order nothing between the two is missed.
    fn begin(&self, bus: &mut Bus, tray: &mut Tray) -> std::io::Result<()> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        tray.ours =
            format!("org.kde.StatusNotifierItem-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        const DO_NOT_QUEUE: u32 = 4;
        let name = vec![tray.ours.as_str().into(), Value::U32(DO_NOT_QUEUE)];
        tray.open.name = Some(bus.call(BUS, BUS_PATH, BUS, "RequestName", name)?);
        for rule in [
            format!("type='signal',sender='{BUS}',interface='{BUS}',member='NameOwnerChanged',arg0='{WATCHER}'"),
            format!("type='signal',sender='{WATCHER}',interface='{WATCHER}',path='{WATCHER_PATH}'"),
        ] {
            bus.call(BUS, BUS_PATH, BUS, "AddMatch", vec![Value::Text(rule)])?;
        }
        tray.open.owner = Some(bus.call(BUS, BUS_PATH, BUS, "GetNameOwner", vec![WATCHER.into()])?);
        Ok(())
    }

    /// One message of the bus'.
    fn take(&mut self, bus: &mut Bus, tray: &mut Tray, message: Message) -> std::io::Result<()> {
        match message.kind {
            Kind::Call => self.answer(bus, message),
            Kind::Return | Kind::Error => self.answered(bus, tray, &message),
            Kind::Signal => self.signal(bus, tray, &message),
            Kind::Other(_) => Ok(()),
        }
    }

    fn answer(&mut self, bus: &mut Bus, call: Message) -> std::io::Result<()> {
        let mut heard = Vec::new();
        let answer = self.face.answer(&call, &mut heard);
        if call.flags & NO_REPLY == 0 {
            let mut reply =
                Message { flags: NO_REPLY, answers: Some(call.serial), to: call.from, ..Message::default() };
            match answer {
                Ok(body) => (reply.kind, reply.body) = (Kind::Return, body),
                Err((name, words)) => {
                    (reply.kind, reply.error, reply.body) = (Kind::Error, name.into(), vec![Value::Text(words)]);
                }
            }
            bus.send(reply)?;
        }
        heard.into_iter().for_each(|h| (self.heard)(h));
        Ok(())
    }

    fn answered(&mut self, bus: &mut Bus, tray: &mut Tray, message: &Message) -> std::io::Result<()> {
        let (to, done) = (message.answers, message.kind == Kind::Return);
        let first = message.body.first();
        if tray.open.name.take_if(|n| Some(*n) == to).is_some() {
            // 1: it is ours. Else (a sandbox that lets no one take a name) the connection's own does as well.
            if !(done && first == Some(&Value::U32(1))) {
                tray.ours = bus.name.clone();
            }
        } else if tray.open.owner.take_if(|n| Some(*n) == to).is_some() {
            if let (true, Some(Value::Text(owner))) = (done, first) {
                return self.watcher(bus, tray, owner.clone());
            }
        } else if tray.open.register.take_if(|n| Some(*n) == to).is_some() {
            tray.registered = done;
            if done {
                self.ask_host(bus, tray)?;
            }
        } else if tray.open.host.take_if(|n| Some(*n) == to).is_some() {
            // One that does not know the question shows icons: it is there for nothing else.
            self.see(tray.registered && !(done && first == Some(&Value::Bool(false).any())));
        }
        Ok(())
    }

    fn signal(&mut self, bus: &mut Bus, tray: &mut Tray, message: &Message) -> std::io::Result<()> {
        // Any program can send us a signal of any name: whose it is, is what the bus itself wrote on it.
        if message.from == BUS && message.interface == BUS && message.member == "NameOwnerChanged" {
            if let [Value::Text(name), Value::Text(_), Value::Text(new)] = message.body.as_slice()
                && name == WATCHER
            {
                return self.watcher(bus, tray, new.clone());
            }
        } else if message.interface == WATCHER
            && message.from == tray.owner
            && tray.registered
            && message.member.starts_with("StatusNotifierHost")
        {
            self.ask_host(bus, tray)?;
        }
        Ok(())
    }

    /// The watcher is there under this name of the bus', or gone (empty): a new one knows no icon.
    fn watcher(&self, bus: &mut Bus, tray: &mut Tray, owner: String) -> std::io::Result<()> {
        if tray.owner == owner {
            return Ok(());
        }
        tray.owner = owner;
        tray.registered = false;
        tray.open.register = None;
        tray.open.host = None;
        self.see(false);
        if !tray.owner.is_empty() {
            // Only the name is said: every desktop looks at `item::PATH` then.
            let ours = vec![tray.ours.as_str().into()];
            let register = bus.call(&tray.owner, WATCHER_PATH, WATCHER, "RegisterStatusNotifierItem", ours)?;
            tray.open.register = Some(register);
        }
        Ok(())
    }

    /// The watcher may be there and nothing that shows icons: KDE has them apart.
    fn ask_host(&self, bus: &mut Bus, tray: &mut Tray) -> std::io::Result<()> {
        let asked = vec![WATCHER.into(), "IsStatusNotifierHostRegistered".into()];
        let host = bus.call(&tray.owner, WATCHER_PATH, "org.freedesktop.DBus.Properties", "Get", asked)?;
        tray.open.host = Some(host);
        Ok(())
    }
}

#[cfg(test)]
#[path = "linux_tests.rs"]
pub(crate) mod tests;
