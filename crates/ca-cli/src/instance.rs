//! One native IDE answers for the person's desktop: the first one opened holds the guard, the data folder's
//! `ide.instance` (only the person may read it): the port on 127.0.0.1 it listens on, a secret key, its process and
//! its folder. A later launch says one fixed word to it with that key, and nothing else is heard:
//!
//! - `code-arena pet` says `pet`: the holder shows its PET, or hides it (`{"type": "pet_toggle"}` to its window).
//!   With no IDE open it says so and ends with 1.
//! - `code-arena ide` (the native window, a new session) on the folder the holder works in says `show`: the holder
//!   comes to the front (`{"type": "window_show"}`) and the launch ends. On another folder, or taking up a session
//!   (`-c`, `--resume`), it runs on its own, as before, without the guard (its PET is the holder's); with no holder,
//!   it holds the guard itself.
//!
//! The folder the guard names is the one the holder works in now: Open Folder (any switch to another folder)
//! writes it again ([`moved`]).
//!
//! Whether a holder is there is found by speaking to it, not by its process: a file whose holder does not answer
//! was left by one that ended, and is taken over. A holder lets the guard go as soon as it begins to end ([`leaving`]:
//! the IDE's Exit, before what it started is stopped), so a launch meanwhile opens a window of its own.
//!
//! An IDE that started without the guard (another holder was there) does not take it up later when that holder
//! ends: `code-arena pet` then finds no IDE, and a launch on its folder opens a window of its own, until it is
//! opened again.
//!
//! A window on an SSH host holds a guard of its own besides, one for each host and folder it answers for
//! ([`Keys`]: `ide-ssh-HASH.instance`, HASH that of `ssh://host/folder`): a launch on the same host and folder
//! raises it whatever window holds `ide.instance` (the PET's alone).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

/// The guard's file in the data folder.
const FILE: &str = "ide.instance";
/// How long a launch waits for the holder, to connect and to answer.
const WAIT: Duration = Duration::from_secs(2);
/// The most a word may take, its key with it.
const MOST: u64 = 1024;

/// What a later launch may say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    /// The PET shown, or hidden.
    Pet,
    /// The main window brought to the front.
    Show,
    /// Nothing: whether the holder is there.
    Ping,
}

impl Verb {
    fn word(self) -> &'static str {
        match self {
            Verb::Pet => "pet",
            Verb::Show => "show",
            Verb::Ping => "ping",
        }
    }

    fn of(word: &str) -> Option<Verb> {
        [Verb::Pet, Verb::Show, Verb::Ping].into_iter().find(|v| v.word() == word)
    }

    /// What the holder's window is told, none for a ping.
    pub fn message(self) -> Option<Value> {
        match self {
            Verb::Pet => Some(json!({"type": "pet_toggle"})),
            Verb::Show => Some(json!({"type": "window_show"})),
            Verb::Ping => None,
        }
    }
}

/// What a native launch found.
pub enum Claim {
    /// This IDE holds the guard; what the later launches say goes to the `heard` given to [`claim`].
    Held(Guard),
    /// The holder works in this folder: it was told to come to the front.
    Shown,
    /// The holder works in another folder (or the guard could not be taken): this IDE runs on its own.
    Elsewhere,
}

/// The guard held: its file goes when it is dropped, unless another IDE has taken it over since.
pub struct Guard {
    file: PathBuf,
    key: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut held = held();
        if held.get(&self.file).is_some_and(|h| h.key == self.key)
            && let Some(h) = held.remove(&self.file)
        {
            h.open.store(false, Ordering::SeqCst);
        }
        drop(held);
        if read(&self.file).is_some_and(|h| h.key == self.key) {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

/// A guard this process holds.
struct Own {
    key: String,
    port: u16,
    /// Whether its listener still answers: not once the IDE ends.
    open: Arc<AtomicBool>,
}

/// The guards this process holds, by their file.
fn held() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Own>> {
    static HELD: std::sync::LazyLock<Mutex<HashMap<PathBuf, Own>>> = std::sync::LazyLock::new(Default::default);
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// The IDE that holds the guard of `data` (this process) begins to end: the guard is let go now, not once its
/// window and what it started have ended (seconds later), so a launch meanwhile is not sent to a window that goes.
/// Its listener answers no more, and its file goes. Nothing when this process holds none.
pub fn leaving(data: &Path) {
    let file = data.join(FILE);
    let Some(own) = held().remove(&file) else { return };
    own.open.store(false, Ordering::SeqCst);
    if read(&file).is_some_and(|h| h.key == own.key) {
        let _ = std::fs::remove_file(&file);
    }
}

/// The holder as its file says.
struct Holder {
    port: u16,
    key: String,
    folder: String,
}

fn read(file: &Path) -> Option<Holder> {
    let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    Some(Holder {
        port: u16::try_from(v["port"].as_u64()?).ok()?,
        key: v["key"].as_str()?.to_string(),
        folder: v["folder"].as_str().unwrap_or("").to_string(),
    })
}

/// A native launch on `folder` (as the system names it, made absolute): told to the holder when it works there and
/// the launch is a new session (`new`), else the guard taken when no holder answers.
pub fn claim(data: &Path, folder: &Path, new: bool, heard: impl Fn(Verb) + Send + Sync + 'static) -> Claim {
    claim_at(data, &data.join(FILE), folder, new, heard)
}

fn claim_at(data: &Path, file: &Path, folder: &Path, new: bool, heard: impl Fn(Verb) + Send + Sync + 'static) -> Claim {
    let file = file.to_path_buf();
    let folder = folder.display().to_string();
    if let Some(h) = read(&file) {
        let verb = if new && h.folder == folder { Verb::Show } else { Verb::Ping };
        if say(&h, verb).is_ok() {
            return if verb == Verb::Show { Claim::Shown } else { Claim::Elsewhere };
        }
    }
    match hold(data, &file, &folder, heard) {
        Ok(g) => Claim::Held(g),
        Err(e) => {
            crate::log::line(&format!("the IDE's guard was not taken: {e}"));
            Claim::Elsewhere
        }
    }
}

/// The guard's file of a window on an SSH host for `key` (`ssh://host/folder`).
fn keyed_file(data: &Path, key: &Path) -> PathBuf {
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(key.display().to_string().as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    data.join(format!("ide-ssh-{hash}.instance"))
}

/// What a window on an SSH host is told by a launch on a host and folder it answers for.
pub type Heard = Arc<dyn Fn(Verb) + Send + Sync>;

/// The guards a window on an SSH host holds, one per host and folder it answers for (its folder, and `~` while
/// that is the host's home).
pub struct Keys {
    data: PathBuf,
    heard: Heard,
    held: Mutex<Vec<(PathBuf, Guard)>>,
}

/// What a launch on a host and folder found.
pub enum KeyClaim {
    /// No window answers for it: this one does now.
    Held(Keys),
    /// One does, and was told to come to the front.
    Shown,
    /// One does and the launch takes up a session (it runs on its own), or the guard could not be taken.
    Elsewhere,
}

/// A launch of a window on an SSH host on `key` (`ssh://host/folder`): told to the window that answers for it when
/// the launch is a new session (`new`), else its guard taken.
pub fn claim_key(data: &Path, key: &Path, new: bool, heard: Heard) -> KeyClaim {
    let h = heard.clone();
    match claim_at(data, &keyed_file(data, key), key, new, move |v| h(v)) {
        Claim::Held(g) => {
            KeyClaim::Held(Keys { data: data.to_path_buf(), heard, held: Mutex::new(vec![(key.to_path_buf(), g)]) })
        }
        Claim::Shown => KeyClaim::Shown,
        Claim::Elsewhere => KeyClaim::Elsewhere,
    }
}

impl Keys {
    /// The keys this window answers for now: the guards of the others let go, those of the new taken when no
    /// other window holds them.
    pub fn keep(&self, keys: &[PathBuf]) {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|(k, _)| keys.contains(k));
        for k in keys {
            if held.iter().any(|(h, _)| h == k) {
                continue;
            }
            let h = self.heard.clone();
            // Asked as a session taken up asks: a window that answers for it is pinged, never raised.
            if let Claim::Held(g) = claim_at(&self.data, &keyed_file(&self.data, k), k, false, move |v| h(v)) {
                held.push((k.clone(), g));
            }
        }
    }

    /// The keys it holds now.
    #[cfg(all(test, target_os = "linux"))]
    pub fn held(&self) -> Vec<PathBuf> {
        self.held.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, _)| k.clone()).collect()
    }
}

/// The holder (this process, when it holds the guard of `data`) works in `folder` now: its file says so.
pub fn moved(data: &Path, folder: &Path) {
    let file = data.join(FILE);
    let Some((key, port)) = held().get(&file).map(|h| (h.key.clone(), h.port)) else { return };
    // As a launch names it: made absolute by the system.
    let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()).display().to_string();
    if read(&file).is_some_and(|h| h.key == key && h.folder != folder) {
        let _ = write_private(&file, &content(port, &key, &folder));
    }
}

fn content(port: u16, key: &str, folder: &str) -> String {
    json!({"port": port, "key": key, "pid": std::process::id(), "folder": folder}).to_string()
}

/// `verb` said to the holder: the folder it works in, or why it was not heard.
pub fn signal(data: &Path, verb: Verb) -> Result<String, String> {
    let h = read(&data.join(FILE)).ok_or("No Code Arena IDE is open.")?;
    say(&h, verb).map_err(|e| format!("No Code Arena IDE answered ({e})."))?;
    Ok(h.folder)
}

/// `code-arena pet`: the PET of the IDE open now shown, or hidden.
pub fn pet(data: &Path) -> anyhow::Result<i32> {
    match signal(data, Verb::Pet) {
        Ok(_) => Ok(0),
        Err(e) => {
            eprintln!(
                "{e} Open it with code-arena ide, then this shows its PET (an IDE opened while another was open \
                 shows its own only from View: Toggle PET)."
            );
            Ok(1)
        }
    }
}

fn say(h: &Holder, verb: Verb) -> std::io::Result<()> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, h.port)), WAIT)?;
    s.set_read_timeout(Some(WAIT))?;
    s.set_write_timeout(Some(WAIT))?;
    writeln!(s, "{}", json!({"key": h.key, "verb": verb.word()}))?;
    let mut answer = String::new();
    BufReader::new(s.take(MOST)).read_line(&mut answer)?;
    match serde_json::from_str::<Value>(&answer) {
        Ok(v) if v["ok"] == true => Ok(()),
        _ => Err(std::io::Error::other("it did not take the key")),
    }
}

/// The guard taken: a listener on 127.0.0.1 and the file that names it. Each connection is heard on its own thread
/// (for [`WAIT`] at most), so one that says nothing holds up no other.
fn hold(
    data: &Path,
    file: &Path,
    folder: &str,
    heard: impl Fn(Verb) + Send + Sync + 'static,
) -> std::io::Result<Guard> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    let port = listener.local_addr()?.port();
    let key = ca_server::new_key()?;
    std::fs::create_dir_all(data)?;
    write_private(file, &content(port, &key, folder))?;
    let open = Arc::new(AtomicBool::new(true));
    held().insert(file.to_path_buf(), Own { key: key.clone(), port, open: open.clone() });
    let (expected, heard) = (Arc::new(key.clone()), Arc::new(heard));
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let (expected, heard, open) = (expected.clone(), heard.clone(), open.clone());
            std::thread::spawn(move || {
                if let Some(verb) = heard_on(s, &expected, &open).filter(|v| *v != Verb::Ping) {
                    heard(verb);
                }
            });
        }
    });
    Ok(Guard { file: file.to_path_buf(), key })
}

/// What a connection said, when it gave the key and the IDE does not end (`open`); answered `{ok}` then, and
/// `{ok: false}` once it ends, so the launch goes on by itself.
fn heard_on(mut s: TcpStream, key: &str, open: &AtomicBool) -> Option<Verb> {
    s.set_read_timeout(Some(WAIT)).ok()?;
    s.set_write_timeout(Some(WAIT)).ok()?;
    let mut line = String::new();
    BufReader::new((&s).take(MOST)).read_line(&mut line).ok()?;
    let v: Value = serde_json::from_str(&line).ok()?;
    let verb = Verb::of(v["verb"].as_str()?)?;
    if !same(v["key"].as_str()?.as_bytes(), key.as_bytes()) {
        return None;
    }
    let ok = open.load(Ordering::SeqCst);
    writeln!(s, "{}", json!({"ok": ok})).ok()?;
    ok.then_some(verb)
}

/// Whether two keys are the same, in a time that does not say how much of them is.
pub(crate) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// `text` written to `file`, readable by the person only: to a new file beside it, renamed over it, so a launch
/// reading it meanwhile finds the one before or this one whole.
pub(crate) fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    let tmp = file.with_extension("instance.tmp");
    let _ = std::fs::remove_file(&tmp);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn heard() -> (impl Fn(Verb) + Send + Sync + 'static, mpsc::Receiver<Verb>) {
        let (tx, rx) = mpsc::channel();
        (move |v| tx.send(v).unwrap_or(()), rx)
    }

    #[test]
    fn the_first_ide_holds_the_guard_and_a_later_launch_tells_it_rather_than_open_a_second() {
        let data = tempfile::tempdir().expect("data");
        let (w, x) = (Path::new("/w"), Path::new("/x"));
        assert!(signal(data.path(), Verb::Pet).is_err(), "no IDE open: nothing to tell");
        let (h, said) = heard();
        let Claim::Held(guard) = claim(data.path(), w, true, h) else { panic!("the first holds it") };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.path().join(FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only the person may read the key");
        }
        // `code-arena pet`: the holder hears it, and says where it works.
        assert_eq!(signal(data.path(), Verb::Pet).as_deref(), Ok("/w"));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Pet));
        // A second window on the same folder: the first comes to the front instead.
        let (h2, said2) = heard();
        assert!(matches!(claim(data.path(), w, true, h2), Claim::Shown));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Show));
        // On another folder: it runs on its own, and the guard stays the first's (a ping tells the first nothing).
        let (h3, _) = heard();
        assert!(matches!(claim(data.path(), x, true, h3), Claim::Elsewhere));
        // A session taken up on the same folder (`-c`) runs on its own too: it is not a second window of that one.
        let (h4, _) = heard();
        assert!(matches!(claim(data.path(), w, false, h4), Claim::Elsewhere));
        assert_eq!(signal(data.path(), Verb::Pet).as_deref(), Ok("/w"));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Pet));
        assert!(said.try_recv().is_err(), "the pings were not passed on");
        // Open Folder in the holder: the guard names the folder it works in now.
        moved(data.path(), x);
        assert_eq!(signal(data.path(), Verb::Ping).as_deref(), Ok("/x"));
        let (h5, _) = heard();
        assert!(matches!(claim(data.path(), x, true, h5), Claim::Shown));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Show));
        assert!(said2.try_recv().is_err());
        // Its key is needed: one that is not it is not heard.
        let mut h = read(&data.path().join(FILE)).expect("holder");
        h.key = "0".repeat(h.key.len());
        assert!(say(&h, Verb::Pet).is_err());
        assert!(said.recv_timeout(Duration::from_millis(200)).is_err());
        drop(guard);
        assert!(!data.path().join(FILE).exists(), "its file goes with it");
    }

    #[test]
    fn a_guard_whose_holder_has_ended_is_taken_over_and_not_removed_by_the_one_before() {
        let data = tempfile::tempdir().expect("data");
        // A file left by an IDE that ended: its port answers no more.
        let gone = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("bind");
        let port = gone.local_addr().expect("addr").port();
        drop(gone);
        let left = json!({"port": port, "key": "k", "pid": 1, "folder": "/w"}).to_string();
        std::fs::write(data.path().join(FILE), left).expect("w");
        let (h, said) = heard();
        // Taken over by a session taken up (`-c`) as by a new one: whoever comes first while none answers holds it.
        let Claim::Held(first) = claim(data.path(), Path::new("/w"), false, h) else { panic!("taken over") };
        assert_eq!(signal(data.path(), Verb::Pet).as_deref(), Ok("/w"));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Pet));
        // Taken over again (its file written anew by another): the first's going leaves the new one's file.
        let (h2, _) = heard();
        let second = hold(data.path(), &data.path().join(FILE), "/x", h2).expect("held");
        drop(first);
        assert_eq!(signal(data.path(), Verb::Ping).as_deref(), Ok("/x"));
        moved(data.path(), Path::new("/y"));
        assert_eq!(signal(data.path(), Verb::Ping).as_deref(), Ok("/y"), "the one that holds it now names its folder");
        drop(second);
        assert!(read(&data.path().join(FILE)).is_none());
    }

    #[test]
    fn a_holder_that_ends_lets_the_guard_go_and_a_launch_on_its_folder_opens_its_own() {
        let data = tempfile::tempdir().expect("data");
        let w = Path::new("/w");
        let (h, said) = heard();
        let Claim::Held(first) = claim(data.path(), w, true, h) else { panic!("the first holds it") };
        let old = read(&data.path().join(FILE)).expect("holder");
        // Exit begun: its window and what it started end seconds later, the guard still in hand till then.
        leaving(data.path());
        assert!(!data.path().join(FILE).exists(), "its file goes at once");
        assert!(say(&old, Verb::Show).is_err(), "it answers no more: a launch is not sent to a window that goes");
        assert!(said.recv_timeout(Duration::from_millis(200)).is_err());
        let (h2, said2) = heard();
        let Claim::Held(second) = claim(data.path(), w, true, h2) else { panic!("a launch meanwhile holds it") };
        drop(first);
        assert_eq!(signal(data.path(), Verb::Pet).as_deref(), Ok("/w"), "the first's going leaves the second's");
        assert_eq!(said2.recv_timeout(WAIT), Ok(Verb::Pet));
        // And once the guard is dropped (the window gone): the next launch on that folder holds it, not Shown.
        drop(second);
        let (h3, _) = heard();
        assert!(matches!(claim(data.path(), w, true, h3), Claim::Held(_)));
    }

    #[test]
    fn a_connection_that_says_nothing_holds_up_no_other() {
        let data = tempfile::tempdir().expect("data");
        let (h, said) = heard();
        let Claim::Held(_guard) = claim(data.path(), Path::new("/w"), true, h) else { panic!("held") };
        let port = read(&data.path().join(FILE)).expect("holder").port;
        // Two peers that connect and say nothing: heard one after the other, they would hold the holder past WAIT.
        let silent: Vec<TcpStream> =
            (0..2).map(|_| TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect")).collect();
        assert_eq!(signal(data.path(), Verb::Pet).as_deref(), Ok("/w"));
        assert_eq!(said.recv_timeout(WAIT), Ok(Verb::Pet));
        let (h2, _) = heard();
        assert!(matches!(claim(data.path(), Path::new("/w"), true, h2), Claim::Shown), "not taken for gone");
        drop(silent);
    }
}
