//! A connection to the person's session bus: found, opened, and messages sent and read on it.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::wire::{Bad, HEAD, Kind, MOST, Message, NO_START, Value};

pub const BUS: &str = "org.freedesktop.DBus";
pub const BUS_PATH: &str = "/org/freedesktop/DBus";

/// The bus answers the first words within this, or it is none. (In tests a busy machine is no reason to fail.)
pub const SOON: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 5 });

/// Where the session bus is, by its variable, else in the place systemd gives it.
pub fn address() -> Option<String> {
    let said = |v: std::result::Result<String, std::env::VarError>| v.ok().filter(|v| !v.is_empty());
    said(std::env::var("DBUS_SESSION_BUS_ADDRESS"))
        .or_else(|| Some(format!("unix:path={}/bus", said(std::env::var("XDG_RUNTIME_DIR"))?)))
}

/// One way to a bus.
#[derive(Debug, PartialEq, Eq)]
enum Way {
    Path(String),
    Abstract(String),
}

/// The ways an address names, in its order; those over a network or through a program are not taken.
fn ways(address: &str) -> Vec<Way> {
    let one = |part: &str| {
        let mut keys = part.strip_prefix("unix:")?.split(',').filter_map(|k| k.split_once('='));
        keys.find_map(|(key, value)| match key {
            "path" => Some(Way::Path(plain(value)?)),
            "abstract" => Some(Way::Abstract(plain(value)?)),
            _ => None,
        })
    };
    address.split(';').filter_map(one).collect()
}

/// `%2F` and its like as the characters they are.
pub fn plain(value: &str) -> Option<String> {
    let (mut out, mut rest) = (Vec::new(), value.as_bytes());
    while let Some((first, after)) = rest.split_first() {
        if *first == b'%' {
            let two = std::str::from_utf8(after.get(..2)?).ok()?;
            out.push(u8::from_str_radix(two, 16).ok()?);
            rest = &after[2..];
        } else {
            out.push(*first);
            rest = after;
        }
    }
    String::from_utf8(out).ok()
}

fn connect(way: &Way) -> Result<UnixStream> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::SocketAddr;
    match way {
        Way::Path(path) => UnixStream::connect(path),
        Way::Abstract(name) => UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?),
    }
}

/// The connection.
#[derive(Debug)]
pub struct Bus {
    socket: UnixStream,
    /// What was read and is no whole message yet.
    kept: Vec<u8>,
    serial: u32,
    /// The name the bus gave us (`:1.42`).
    pub name: String,
}

impl AsFd for Bus {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl Bus {
    /// Opens the first of the address' ways that answers, and says hello.
    pub fn open(address: &str) -> Result<Bus> {
        let mut why = Error::new(ErrorKind::Unsupported, "the session bus' address names no socket of this computer");
        for way in ways(address) {
            match connect(&way).and_then(Bus::greet) {
                Ok(bus) => return Ok(bus),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    /// Says who we are (the socket's other end asks the system whether it is true), then hello.
    fn greet(mut socket: UnixStream) -> Result<Bus> {
        let until = Instant::now() + SOON;
        socket.set_write_timeout(Some(SOON))?;
        let hex: String = nix::unistd::geteuid().to_string().bytes().map(|b| format!("{b:02x}")).collect();
        socket.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            // It says nothing after this line before it hears from us, so nothing is lost by reading byte by byte.
            let mut one = [0];
            soon(&socket, until)?;
            let read = match socket.read(&mut one) {
                // A signal to this process, as when a child of it ends: nothing was read.
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                read => read?,
            };
            if line.len() > 512 || read == 0 {
                return Err(Error::new(ErrorKind::InvalidData, "what answers there is no session bus"));
            }
            line.push(one[0]);
        }
        if !line.starts_with(b"OK ") {
            return Err(Error::new(ErrorKind::PermissionDenied, "the session bus does not take us for the person"));
        }
        socket.write_all(b"BEGIN\r\n")?;
        let mut bus = Bus { socket, kept: Vec::new(), serial: 0, name: String::new() };
        let answer = bus.ask(BUS, BUS_PATH, BUS, "Hello", vec![], until)?;
        match answer.as_slice() {
            [Value::Text(name)] => bus.name = name.clone(),
            _ => return Err(Error::new(ErrorKind::InvalidData, "the session bus gave us no name")),
        }
        Ok(bus)
    }

    /// Sends it, with a number of its own, which is given back.
    pub fn send(&mut self, mut message: Message) -> Result<u32> {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        message.serial = self.serial;
        self.socket.write_all(&message.bytes())?;
        Ok(self.serial)
    }

    /// Calls a method; the answer comes among the other messages, with this number. No program is started for it.
    pub fn call(&mut self, to: &str, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Result<u32> {
        self.send(Message {
            flags: NO_START,
            to: to.into(),
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            body,
            ..Message::default()
        })
    }

    /// Calls a method and waits for the answer. For the beginning only: what else comes meanwhile is dropped.
    pub fn ask(
        &mut self,
        to: &str,
        path: &str,
        interface: &str,
        member: &str,
        body: Vec<Value>,
        until: Instant,
    ) -> Result<Vec<Value>> {
        let serial = self.call(to, path, interface, member, body)?;
        loop {
            while let Some(message) = self.next()? {
                if message.answers == Some(serial) {
                    return match message.kind {
                        Kind::Return => Ok(message.body),
                        _ => Err(Error::other(format!("{member}: {}", message.error))),
                    };
                }
            }
            soon(&self.socket, until)?;
            self.more()?;
        }
    }

    /// Reads what there is, once; waits when there is nothing yet. An error when the bus closed the connection.
    pub fn more(&mut self) -> Result<()> {
        let mut some = [0; 16 * 1024];
        match self.socket.read(&mut some) {
            Ok(0) => Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                self.kept.extend_from_slice(&some[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// As [`Bus::more`], waiting no longer than this for it; nothing may have come then.
    pub fn more_within(&mut self, limit: Duration) -> Result<()> {
        self.socket.set_read_timeout(Some(limit.max(Duration::from_millis(1))))?;
        match self.more() {
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(()),
            other => other,
        }
    }

    /// The next whole message of those read. After a malformed one nothing more can be read: where the next begins
    /// is not known.
    pub fn next(&mut self) -> std::result::Result<Option<Message>, Bad> {
        let Some(head) = self.kept.first_chunk::<HEAD>() else { return Ok(None) };
        let length = Message::length(head)?;
        if self.kept.len() < length {
            return Ok(None);
        }
        let message = Message::read(&self.kept[..length])?;
        self.kept.drain(..length);
        if self.kept.is_empty() && self.kept.capacity() > MOST / 8 {
            self.kept = Vec::new();
        }
        Ok(Some(message))
    }

    /// From here on a read waits as long as it takes: it is made only when there is something.
    pub fn at_rest(&self) -> Result<()> {
        self.socket.set_read_timeout(None)
    }
}

/// The next read comes back by `until`.
fn soon(socket: &UnixStream, until: Instant) -> Result<()> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(ErrorKind::TimedOut.into());
    }
    socket.set_read_timeout(Some(left))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_as_the_bus_writes_it() {
        assert_eq!(ways("unix:path=/run/user/1000/bus"), [Way::Path("/run/user/1000/bus".into())]);
        let many =
            "tcp:host=x,port=1;unix:guid=00,abstract=/tmp/dbus-a%2cb;unix:path=%2ftmp%2fb,guid=1;unix:tmpdir=/tmp";
        assert_eq!(ways(many), [Way::Abstract("/tmp/dbus-a,b".into()), Way::Path("/tmp/b".into())]);
        assert_eq!(ways("unix:path=%2"), []);
        assert_eq!(ways("unix:path=%zz"), []);
        assert_eq!(ways(""), []);
    }

    #[test]
    fn a_place_with_no_bus_says_why() {
        let d = tempfile::tempdir().expect("temp");
        let at =
            |path: &std::path::Path| Bus::open(&format!("unix:path={}", path.display())).expect_err("no bus").kind();
        assert_eq!(at(&d.path().join("none")), ErrorKind::NotFound);
        assert_eq!(Bus::open("tcp:host=x").expect_err("none").kind(), ErrorKind::Unsupported);
        // Something that takes the connection and closes it.
        let path = d.path().join("other");
        let other = std::os::unix::net::UnixListener::bind(&path).expect("bind");
        let closes = std::thread::spawn(move || drop(other.accept()));
        let why = Bus::open(&format!("unix:path={}", path.display())).expect_err("no bus");
        let closed = [ErrorKind::InvalidData, ErrorKind::ConnectionReset, ErrorKind::BrokenPipe];
        assert!(closed.contains(&why.kind()), "{why:?}");
        closes.join().expect("closed");
    }
}
