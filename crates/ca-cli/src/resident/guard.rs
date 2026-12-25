//! One process stays for a person: it holds the data folder's `pet.lock` for as long as it runs, and says in
//! `pet.instance` (which only the person may read) where it listens on 127.0.0.1 and with which key it is spoken to.
//!
//! - One word a connection, a line of at most [`MOST`] bytes: `{"key", "verb": "pet" | "stop" | "ping"}`, answered
//!   `{"ok": true, "version", …}`. A key that is not its own is not answered.
//! - An IDE joins with `{"key", "verb": "join", "protocol", "version", "pid", "folder"}` and is answered `{"ok": true}`,
//!   or `{"ok": false, "why": "version"}` by one of another version; lines go both ways after it (`ides.rs`).
//!
//! The lock tells whether one is there (the system lets it go when a process ends, however it ends); the file is only
//! how to reach it.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::instance::{same, write_private};

pub const FILE: &str = "pet.instance";
const LOCK: &str = "pet.lock";
/// The words between an IDE and the process that stays.
pub const PROTOCOL: u64 = 1;
/// How long a word waits for its answer, and a connection for its word.
pub const WAIT: Duration = Duration::from_secs(2);
/// The most a word may take, its key with it.
const MOST: u64 = 1024;

/// What is said to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    /// The PET shown, or hidden.
    Pet,
    /// It ends.
    Stop,
    /// How it is.
    Ping,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Pet => "pet",
            Verb::Stop => "stop",
            Verb::Ping => "ping",
        }
    }

    fn of(word: &str) -> Option<Verb> {
        [Verb::Pet, Verb::Stop, Verb::Ping].into_iter().find(|v| v.word() == word)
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
}

/// The lock, held until this is dropped or the process ends.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code)] File);

/// Takes the lock, waiting `within` for one that is ending; none when another process has it.
pub fn lock(data: &Path, within: Duration) -> std::io::Result<Option<Lock>> {
    std::fs::create_dir_all(data)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(data.join(LOCK))?;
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

/// Where it is reached, as its file says.
#[derive(Clone, Debug)]
pub struct There {
    port: u16,
    key: String,
    pub version: String,
}

/// The one the file names; it may have ended since.
pub fn there(data: &Path) -> Option<There> {
    let v: Value = serde_json::from_slice(&std::fs::read(data.join(FILE)).ok()?).ok()?;
    Some(There {
        port: u16::try_from(v["port"].as_u64()?).ok()?,
        key: v["key"].as_str()?.to_string(),
        version: v["version"].as_str().unwrap_or_default().to_string(),
    })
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
    let line = line(&mut reader, MOST)?;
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
    file: PathBuf,
    key: String,
}

impl Drop for Open {
    fn drop(&mut self) {
        // Another one's by now: that one stays.
        if there(self.file.parent().unwrap_or(Path::new(""))).is_some_and(|t| t.key == self.key) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// Listens, for the one that holds the lock. `heard` is called on a thread of the connection's own, answers it with
/// what it gives back (none: the connection ends unanswered) and may keep it.
pub fn open(
    data: &Path,
    heard: impl Fn(Heard, BufReader<TcpStream>) -> std::io::Result<()> + Send + Sync + 'static,
) -> std::io::Result<Open> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    let port = listener.local_addr()?.port();
    let key = ca_server::new_key()?;
    let file = data.join(FILE);
    let text = json!({"format": 1, "port": port, "key": key, "pid": std::process::id(), "version": ca_core::VERSION});
    write_private(&file, &text.to_string())?;
    let (expected, heard) = (Arc::new(key.clone()), Arc::new(heard));
    std::thread::Builder::new().name("pet-words".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            let (expected, heard) = (expected.clone(), heard.clone());
            // One that says nothing holds up no other.
            std::thread::spawn(move || {
                if let Some((what, s)) = word_of(s, &expected) {
                    let _ = heard(what, s);
                }
            });
        }
    })?;
    Ok(Open { file, key })
}

/// What a connection said, when it gave the key.
fn word_of(s: TcpStream, key: &str) -> Option<(Heard, BufReader<TcpStream>)> {
    s.set_read_timeout(Some(WAIT)).ok()?;
    s.set_write_timeout(Some(WAIT)).ok()?;
    let mut reader = BufReader::new(s);
    let v: Value = serde_json::from_str(&line(&mut reader, MOST).ok()?).ok()?;
    if !same(v["key"].as_str()?.as_bytes(), key.as_bytes()) {
        return None;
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
        let first = lock(data.path(), NOW).expect("asked").expect("free");
        assert!(lock(data.path(), NOW).expect("asked").is_none());
        drop(first);
        assert!(lock(data.path(), NOW).expect("asked").is_some());
    }

    #[test]
    fn it_hears_its_own_words_with_its_own_key_and_nothing_else() {
        let data = tempfile::tempdir().expect("data");
        let (tx, said) = mpsc::channel();
        let open = open(data.path(), move |heard, s| {
            let ok = match heard {
                Heard::Word(v) => {
                    let _ = tx.send(format!("{v:?}"));
                    true
                }
                Heard::Join(j) => {
                    let _ = tx.send(j.folder);
                    j.protocol == PROTOCOL
                }
            };
            writeln!(s.get_ref(), "{}", json!({"ok": ok}))
        })
        .expect("open");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.path().join(FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only the person may read the key");
        }
        let at = there(data.path()).expect("there");
        assert_eq!(at.version, ca_core::VERSION);
        assert_eq!(at.say(Verb::Pet).expect("heard")["ok"], true);
        assert_eq!(said.recv(), Ok("Pet".to_string()));
        assert!(at.join("/w").expect("heard").is_ok());
        assert_eq!(said.recv(), Ok("/w".to_string()));
        // Another key, an unknown word, too long a line, no message at all: each connection ends unanswered.
        let other = There { key: "0".repeat(at.key.len()), ..at.clone() };
        assert!(other.say(Verb::Stop).is_err());
        let long = "x".repeat(2000);
        for word in [
            json!({"key": at.key, "verb": "shell"}),
            json!({"key": at.key, "verb": "pet", "more": long}),
            json!({"key": at.key, "verb": "join"}),
            json!([1]),
        ] {
            assert!(answered(at.connect().expect("connect"), &word).is_err(), "{word:.60}");
        }
        assert!(said.try_recv().is_err());
        // One that connects and says nothing holds up no other.
        let silent = at.connect().expect("connect");
        assert!(at.say(Verb::Ping).is_ok());
        drop((silent, open));
        assert!(there(data.path()).is_none(), "its file goes with it");
    }
}
