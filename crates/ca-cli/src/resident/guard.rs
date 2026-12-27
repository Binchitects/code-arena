//! One process stays for a person: it holds the data folder's `pet.lock` for as long as it runs, and says in
//! `pet.instance` (which only the person may read) where it listens on 127.0.0.1 and with which key it is spoken to.
//!
//! - One word a connection, a line of at most [`MOST`] bytes:
//!   `{"key", "verb": "pet" | "stop" | "ping" | "moved" | "room"}`, answered `{"ok": true, "version", …}`. A key that is
//!   not its own is not answered.
//! - An IDE joins with `{"key", "verb": "join", "protocol", "version", "pid", "folder"}` and is answered `{"ok": true}`,
//!   or `{"ok": false, "why": "version"}` by one of another version; lines go both ways after it (`ides.rs`).
//!
//! The lock tells whether one is there (the system lets it go when a process ends, however it ends); the file is only
//! how to reach it.
//!
//! A second process of this kind has a lock and a file of its own names ([`One`]): the one phones are answered by
//! (`phone.rs`), which is no desktop's and whose connections stay ([`Heard::Talk`]).
//!
//! One can outlive the desktop it was started on: the person logs out, and their programs' bus goes on (another login
//! of theirs is open, or the new one comes within seconds). What it starts then goes to displays that are no more. So
//! the file says which desktop it is on ([`desk`]), and whoever finds it from another one tells it `moved` ([`here`]).
//! It looks for itself: when no window of its own is in sight and a display it was given answers no more, it ends as
//! soon as nothing is at work in it, and the one that asked starts its own. No word hands it a display, and none ends
//! one whose desktop is there.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::instance::{same, write_private};

/// The names one process that stays goes by in the data folder.
#[derive(Clone, Copy, Debug)]
pub struct One {
    /// Says where it listens and with which key it is spoken to.
    pub file: &'static str,
    /// Held for as long as it runs.
    pub lock: &'static str,
    /// Its listening thread.
    thread: &'static str,
    /// Whether a connection may stay and say more than a word ([`Heard::Talk`]).
    talks: bool,
}

/// The PET's.
pub const PET: One = One { file: "pet.instance", lock: "pet.lock", thread: "pet-words", talks: false };
/// The one phones are answered by.
pub const PHONE: One = One { file: "phone.instance", lock: "phone.lock", thread: "phone-words", talks: true };

/// The words between an IDE and the process that stays.
pub const PROTOCOL: u64 = 1;
/// How long a word waits for its answer, and a connection for its word.
pub const WAIT: Duration = Duration::from_secs(2);
/// The most a word may take, its key with it.
const MOST: u64 = 1024;
/// The most its answer may take: how phones stand names networks, and a computer with many containers has a hundred.
const MOST_BACK: u64 = 64 * 1024;

/// What is said to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    /// The PET shown, or hidden.
    Pet,
    /// It ends.
    Stop,
    /// How it is.
    Ping,
    /// The one who says it is on another desktop than the one this was started on.
    Moved,
    /// It ends at once so that its program can be replaced, if nothing is at work in it; else it stays, and nothing is
    /// kept of the question. Its answer says which (`room`). The one phones are answered by alone does this.
    Room,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Pet => "pet",
            Verb::Stop => "stop",
            Verb::Ping => "ping",
            Verb::Moved => "moved",
            Verb::Room => "room",
        }
    }

    fn of(word: &str) -> Option<Verb> {
        [Verb::Pet, Verb::Stop, Verb::Ping, Verb::Moved, Verb::Room].into_iter().find(|v| v.word() == word)
    }
}

/// An IDE that asks to join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joins {
    pub protocol: u64,
    pub version: String,
    pub folder: String,
}

/// What a connection with the right key said.
pub enum Heard {
    Word(Verb),
    Join(Joins),
    /// The first line of a connection that stays, without its key: `verb` is `words` (`code-arena phone`, the window's
    /// dialog), or `type` is `lend_hello` (a program that lends its session). [`One::talks`] alone hears it. It still has
    /// [`WAIT`] as its time limit for reading and writing: who keeps it takes that off.
    Talk(Value),
}

/// The lock, held until this is dropped or the process ends.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);

/// Where it is reached, as its file says.
#[derive(Clone, Debug)]
pub struct There {
    port: u16,
    key: String,
    /// The process that wrote the file; another program may have its number by now, which has not its key.
    pub pid: Option<u32>,
    pub version: String,
    /// The desktop it was started on.
    desk: Option<Vec<String>>,
}

/// What names a desktop for the programs started on it: its displays, the key to X11's, and the session's bus.
const DESK: [&str; 4] = ["WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS"];

/// The desktop this process is on, as what it starts would reach it; none where there is no display (a terminal from
/// afar), and on Windows and macOS, where a session's end takes its programs with it.
pub fn desk() -> Option<Vec<String>> {
    if !cfg!(all(unix, not(target_os = "macos"))) {
        return None;
    }
    desk_of(|name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned()))
}

fn desk_of(var: impl Fn(&str) -> Option<String>) -> Option<Vec<String>> {
    let all: Vec<String> = DESK.iter().map(|name| var(name).unwrap_or_default()).collect();
    all[..2].iter().any(|display| !display.is_empty()).then_some(all)
}

/// Whether one started on `theirs` is of no use to a process on `mine`: only one that has a desktop can say so.
fn moved(theirs: Option<&[String]>, mine: Option<&[String]>) -> bool {
    mine.is_some() && theirs != mine
}

impl There {
    fn connect(&self) -> std::io::Result<TcpStream> {
        let s = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), WAIT)?;
        s.set_read_timeout(Some(WAIT))?;
        s.set_write_timeout(Some(WAIT))?;
        Ok(s)
    }

    /// A word said to it, and its answer.
    pub fn say(&self, verb: Verb) -> std::io::Result<Value> {
        answered(self.connect()?, &json!({"key": self.key, "verb": verb.word()})).map(|(_, v)| v)
    }

    /// A connection that stays, to the one phones are answered by: what it says is read from it, without a time limit.
    pub fn talk(&self) -> std::io::Result<BufReader<TcpStream>> {
        let (reader, answer) = answered(self.connect()?, &json!({"key": self.key, "verb": "words"}))?;
        if answer["ok"] != true {
            return Err(std::io::Error::other("it does not talk"));
        }
        reader.get_ref().set_read_timeout(None)?;
        Ok(reader)
    }

    /// Joins it: the connection, with what it reads through, or its answer when it does not take this one.
    pub fn join(&self, folder: &str) -> std::io::Result<Result<BufReader<TcpStream>, Value>> {
        let word = json!({"key": self.key, "verb": "join", "protocol": PROTOCOL, "version": ca_core::VERSION,
            "pid": std::process::id(), "folder": folder});
        let (reader, answer) = answered(self.connect()?, &word)?;
        if answer["ok"] != true {
            return Ok(Err(answer));
        }
        reader.get_ref().set_read_timeout(None)?;
        Ok(Ok(reader))
    }
}

/// A word written, and the line that answers it.
fn answered(mut s: TcpStream, word: &Value) -> std::io::Result<(BufReader<TcpStream>, Value)> {
    s.write_all(format!("{word}\n").as_bytes())?;
    let mut reader = BufReader::new(s);
    let line = line(&mut reader, MOST_BACK)?;
    let v: Value = serde_json::from_str(&line).map_err(|_| std::io::Error::other("it did not take the key"))?;
    Ok((reader, v))
}

/// One line of at most `most` bytes; an empty one at the end, an error for a longer one.
pub fn line(from: &mut impl BufRead, most: u64) -> std::io::Result<String> {
    let mut line = String::new();
    from.by_ref().take(most).read_line(&mut line)?;
    if line.len() as u64 >= most && !line.ends_with('\n') {
        return Err(std::io::Error::other("a line that is too long"));
    }
    Ok(line)
}

/// Its file, which goes when this is dropped.
#[derive(Debug)]
pub struct Open {
    one: One,
    file: PathBuf,
    key: String,
}

impl Drop for Open {
    fn drop(&mut self) {
        // Another one's by now: that one stays.
        if self.one.there(self.file.parent().unwrap_or(Path::new(""))).is_some_and(|t| t.key == self.key) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

impl One {
    /// Takes the lock, waiting `within` for one that is ending; none when another process has it.
    pub fn lock(self, data: &Path, within: Duration) -> std::io::Result<Option<Lock>> {
        std::fs::create_dir_all(data)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(data.join(self.lock))?;
        let end = Instant::now() + within;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Lock(file))),
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() >= end => return Ok(None),
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
    }

    /// The one the file names, where what it starts comes to this process' desktop. One from another desktop is told so
    /// and not given when it answers that it goes (its own desktop is gone): the caller starts its own then.
    pub fn here(self, data: &Path) -> Option<There> {
        let there = self.there(data)?;
        if moved(there.desk.as_deref(), desk().as_deref())
            && there.say(Verb::Moved).is_ok_and(|said| said["goes"] == true)
        {
            return None;
        }
        Some(there)
    }

    /// The one the file names; it may have ended since.
    pub fn there(self, data: &Path) -> Option<There> {
        let v: Value = serde_json::from_slice(&std::fs::read(data.join(self.file)).ok()?).ok()?;
        Some(There {
            port: u16::try_from(v["port"].as_u64()?).ok()?,
            key: v["key"].as_str()?.to_string(),
            pid: v["pid"].as_u64().and_then(|pid| u32::try_from(pid).ok()),
            version: v["version"].as_str().unwrap_or_default().to_string(),
            desk: serde_json::from_value::<Option<Vec<String>>>(v["desk"].clone()).ok().flatten(),
        })
    }

    /// Listens, for the one that holds the lock. `heard` is called on a thread of the connection's own, answers it with
    /// what it gives back (none: the connection ends unanswered) and may keep it.
    pub fn open(
        self,
        data: &Path,
        heard: impl Fn(Heard, BufReader<TcpStream>) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> std::io::Result<Open> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = listener.local_addr()?.port();
        let key = ca_server::new_key()?;
        let file = data.join(self.file);
        let text = json!({"format": 1, "port": port, "key": key, "pid": std::process::id(), "version": ca_core::VERSION,
            "desk": desk()});
        write_private(&file, &text.to_string())?;
        let (expected, heard) = (Arc::new(key.clone()), Arc::new(heard));
        std::thread::Builder::new().name(self.thread.into()).spawn(move || {
            for s in listener.incoming().flatten() {
                ca_pty::keep_socket(&s);
                let (expected, heard) = (expected.clone(), heard.clone());
                // One that says nothing holds up no other.
                std::thread::spawn(move || {
                    if let Some((what, s)) = word_of(s, &expected, self.talks) {
                        let _ = heard(what, s);
                    }
                });
            }
        })?;
        Ok(Open { one: self, file, key })
    }
}

/// What a connection said, when it gave the key.
fn word_of(s: TcpStream, key: &str, talks: bool) -> Option<(Heard, BufReader<TcpStream>)> {
    s.set_read_timeout(Some(WAIT)).ok()?;
    s.set_write_timeout(Some(WAIT)).ok()?;
    let mut reader = BufReader::new(s);
    let mut v: Value = serde_json::from_str(&line(&mut reader, MOST).ok()?).ok()?;
    if !same(v["key"].as_str()?.as_bytes(), key.as_bytes()) {
        return None;
    }
    if talks && (v["verb"] == "words" || v["type"] == "lend_hello") {
        v.as_object_mut()?.remove("key");
        return Some((Heard::Talk(v), reader));
    }
    let what = match v["verb"].as_str()? {
        "join" => Heard::Join(Joins {
            protocol: v["protocol"].as_u64()?,
            version: v["version"].as_str()?.to_string(),
            folder: v["folder"].as_str().unwrap_or_default().to_string(),
        }),
        word => Heard::Word(Verb::of(word)?),
    };
    Some((what, reader))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    const NOW: Duration = Duration::ZERO;

    #[test]
    fn one_holds_the_lock_and_the_next_has_it_once_that_one_has_gone() {
        let data = tempfile::tempdir().expect("data");
        let first = PET.lock(data.path(), NOW).expect("asked").expect("free");
        assert!(PET.lock(data.path(), NOW).expect("asked").is_none());
        drop(first);
        // A program that another test starts at this moment has the lock's file too, until it is that program: so it is
        // waited for, as a start does.
        assert!(PET.lock(data.path(), Duration::from_secs(60)).expect("asked").is_some());
    }

    #[test]
    fn an_answer_that_names_a_hundred_networks_is_read_whole() {
        let data = tempfile::tempdir().expect("data");
        let text = "172.18.0.1 (br-0123456789ab), ".repeat(100);
        let said = text.clone();
        let _open = PHONE
            .open(data.path(), move |_, s| {
                s.get_ref().write_all(format!("{}\n", json!({"ok": true, "text": said})).as_bytes())
            })
            .expect("listens");
        let there = PHONE.there(data.path()).expect("named");
        assert_eq!(there.say(Verb::Ping).expect("answered")["text"], text);
    }

    #[test]
    fn a_desktop_is_its_displays_their_key_and_its_bus_and_only_one_that_has_a_desktop_calls_another_moved() {
        let of =
            |set: &[(&str, &str)]| desk_of(|name| set.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()));
        let first = of(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("XAUTHORITY", "/run/user/1/.auth.A")]);
        assert_eq!(first.as_ref().map(Vec::len), Some(4));
        // The same names after a new login, and another key to X11.
        let again = of(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("XAUTHORITY", "/run/user/1/.auth.B")]);
        assert!(moved(first.as_deref(), again.as_deref()) && !moved(first.as_deref(), first.as_deref()));
        assert!(moved(first.as_deref(), of(&[("DISPLAY", ":1")]).as_deref()));
        // One started with no desktop cannot show a card on this one.
        assert!(moved(None, first.as_deref()));
        // A terminal with no display (from afar) has no desktop, and so no say; neither has one with only a bus.
        for none in [of(&[]), of(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", "")]), of(&[("DBUS_SESSION_BUS_ADDRESS", "x")])]
        {
            assert_eq!(none, None);
            assert!(!moved(first.as_deref(), none.as_deref()));
        }
    }

    #[test]
    fn it_hears_its_own_words_with_its_own_key_and_nothing_else() {
        let data = tempfile::tempdir().expect("data");
        let (tx, said) = mpsc::channel();
        let open = PET
            .open(data.path(), move |heard, s| {
                let ok = match heard {
                    Heard::Word(v) => {
                        let _ = tx.send(format!("{v:?}"));
                        true
                    }
                    Heard::Join(j) => {
                        let _ = tx.send(j.folder);
                        j.protocol == PROTOCOL
                    }
                    Heard::Talk(_) => unreachable!("the PET's hears words alone"),
                };
                writeln!(s.get_ref(), "{}", json!({"ok": ok}))
            })
            .expect("open");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.path().join(PET.file)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only the person may read the key");
        }
        let at = PET.there(data.path()).expect("there");
        assert_eq!(at.version, ca_core::VERSION);
        assert_eq!(at.say(Verb::Pet).expect("heard")["ok"], true);
        assert_eq!(said.recv(), Ok("Pet".to_string()));
        assert!(at.join("/w").expect("heard").is_ok());
        assert_eq!(said.recv(), Ok("/w".to_string()));
        // Another key, an unknown word, too long a line, no message at all: each connection ends unanswered.
        assert_eq!(at.desk, desk(), "the desktop it is on is in its file");
        let other = There { key: "0".repeat(at.key.len()), ..at.clone() };
        assert!(other.say(Verb::Stop).is_err());
        let long = "x".repeat(2000);
        for word in [
            json!({"key": at.key, "verb": "shell"}),
            json!({"key": at.key, "verb": "pet", "more": long}),
            json!({"key": at.key, "verb": "join"}),
            json!({"key": at.key, "verb": "words"}),
            json!({"key": at.key, "type": "lend_hello", "lend": 1}),
            json!([1]),
        ] {
            assert!(answered(at.connect().expect("connect"), &word).is_err(), "{word:.60}");
        }
        assert!(said.try_recv().is_err());
        // One that connects and says nothing holds up no other.
        let silent = at.connect().expect("connect");
        assert!(at.say(Verb::Ping).is_ok());
        drop((silent, open));
        assert!(PET.there(data.path()).is_none(), "its file goes with it");
    }

    #[test]
    fn the_phones_process_has_names_of_its_own_and_its_connections_stay() {
        let data = tempfile::tempdir().expect("data");
        let pets = PET.lock(data.path(), NOW).expect("asked").expect("free");
        let _phones = PHONE.lock(data.path(), NOW).expect("asked").expect("the PET's is another");
        drop(pets);
        let open = PHONE
            .open(data.path(), |heard, mut s| {
                let Heard::Talk(first) = heard else { return Ok(()) };
                assert!(first["key"].is_null(), "its key goes no further");
                writeln!(s.get_ref(), "{}", json!({"ok": true}))?;
                while let Ok(more) = line(&mut s, MOST) {
                    if more.is_empty() {
                        break;
                    }
                    s.get_ref().write_all(more.as_bytes())?;
                }
                Ok(())
            })
            .expect("open");
        assert!(PET.there(data.path()).is_none());
        let at = PHONE.there(data.path()).expect("there");
        for first in [json!({"key": at.key, "verb": "words"}), json!({"key": at.key, "type": "lend_hello", "lend": 1})]
        {
            let mut s = if first["verb"] == "words" {
                at.talk().expect("heard")
            } else {
                let (s, said) = answered(at.connect().expect("connect"), &first).expect("heard");
                assert_eq!(said["ok"], true);
                s
            };
            for _ in 0..2 {
                s.get_ref().write_all(b"{\"type\":\"phones\"}\n").expect("said");
                assert_eq!(line(&mut s, MOST).expect("answered"), "{\"type\":\"phones\"}\n");
            }
        }
        let other = json!({"key": "0", "verb": "words"});
        assert!(answered(at.connect().expect("connect"), &other).is_err());
        drop(open);
        assert!(PHONE.there(data.path()).is_none());
    }
}
