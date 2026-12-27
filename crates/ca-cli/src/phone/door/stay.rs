//! The process phones are answered by, but for what is behind its door: its lock, its key and phones, the listeners on
//! the addresses chosen, the words of the person's own programs on 127.0.0.1, and its end. It ends when `phone.enabled`
//! goes off, on the word `stop`, and to make room for a newer program in its place.
//!
//! At rest it waits: once a minute it looks at the computer's addresses and at its program's file, and every two seconds
//! whether a settings file is another one than it was, so that phones switched off there are answered no more at once.
//!
//! What a phone has at work is not cut off for another program's sake: with phones still on, the word `stop` and a newer
//! program wait for its end. With phones off nothing is waited for. The word `room` waits for nothing: with work at hand
//! it changes nothing, so that who wants to replace the program (Scoop or winget on Windows) comes again another day.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

use ca_settings::{Env, Settings};
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::{Desk, House, Unknown, connection, house};
use crate::pet_login;
use crate::phone::addresses::{self, Chosen};
use crate::phone::cert;
use crate::phone::phones::{self, Kept};
use crate::resident::guard::{self, Heard, Verb};

/// How often it looks at what may have changed by itself.
const LOOK: Duration = Duration::from_secs(60);
/// How often it looks whether a settings file was written; and, while its end waits for what is at work, whether it is
/// over.
const GLANCE: Duration = Duration::from_secs(2);
/// How long the lines have to end, and those that wait for a word to hear it.
const LAST: Duration = Duration::from_secs(3);
/// The longest line of the person's own programs.
const MOST: u64 = 64 * 1024;

type Asks = tokio::sync::mpsc::UnboundedReceiver<(Verb, BufReader<TcpStream>)>;

/// The person's own settings, as their file has them now: no project's are read.
pub fn settings(paths: &ca_core::Paths) -> Settings {
    Settings::load(&paths.settings_file(), None, Env::from_process())
}

/// The files that can switch phones off, as they are on the disk.
fn written(paths: &ca_core::Paths) -> [Option<(u64, SystemTime)>; 2] {
    let managed = ca_settings::managed::path(&Env::from_process());
    [stamp(&paths.settings_file()), managed.as_deref().and_then(stamp)]
}

/// Whether one of those files was written, made or taken away since the last look, which this is.
fn changed(files: &mut [Option<(u64, SystemTime)>; 2], now: [Option<(u64, SystemTime)>; 2]) -> bool {
    std::mem::replace(files, now) != now
}

/// When the loop goes round again with nobody to wake it: never later than its next glance at the files.
fn next(code: Option<Instant>, look: Instant, now: Instant) -> Instant {
    code.map_or(look, |code| code.min(look)).min(now + GLANCE)
}

/// Whether the key and the phones that are kept can be read; they need not be there.
pub fn sound(data: &Path) -> Result<(), String> {
    let folder = phones::folder(data);
    Kept::read(&folder)?;
    if folder.join(cert::FILE).exists() { cert::Key::of(&folder).map(drop) } else { Ok(()) }
}

/// Runs it, with what `desk` makes behind the door: its exit code. Called from inside the program's runtime, which it
/// leaves alone: its own has one thread, and a machine that only waits for a phone holds no more. `desk` is called in
/// that one, so that it may begin its own work there.
pub fn run(desk: impl FnOnce(&ca_core::Paths) -> Arc<dyn Desk> + Send + 'static) -> i32 {
    let paths = crate::app::paths();
    if let Some(why) = crate::installed::not_inside("a process that answers phones") {
        eprintln!("{why}");
        return 1;
    }
    if !crate::phone::on(&settings(&paths)) {
        eprintln!("Phones are switched off: code-arena phone on.");
        // Started by the desktop for nothing: not again at the next login.
        let _ = pet_login::PHONE.set(false);
        return 1;
    }
    let data = paths.data.clone();
    if guard::PHONE.there(&data).is_some_and(|t| t.say(Verb::Ping).is_ok()) {
        println!("Phones are answered already.");
        return 0;
    }
    let lock = match guard::PHONE.lock(&data, Duration::from_secs(5)) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            println!("Phones are answered already.");
            return 0;
        }
        Err(e) => {
            eprintln!("Phones cannot be answered: {}: {e}", data.display());
            return 1;
        }
    };
    if crate::log::open(&data).is_some() {
        crate::log::on_panic();
    }
    // The terminal it was started from, if any, does not end it when it closes.
    #[cfg(unix)]
    let _ = nix::unistd::setsid();
    let _ = std::env::set_current_dir(&data);
    let program = Program::new();
    let path = program.path.clone();
    let thread = std::thread::Builder::new().name("phone".into()).spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        runtime.block_on(async {
            let desk = desk(&paths);
            stay(paths, desk, program).await
        })
    });
    let ended = thread.map_err(|e| e.to_string()).and_then(|t| t.join().unwrap_or(Err("it stopped by a fault".into())));
    drop(lock);
    match ended {
        Ok(End::Over) => 0,
        Ok(End::Newer) => match start(&path) {
            Ok(()) => 0,
            Err(e) => failed(&format!("the newer program that answers phones was not started: {e}")),
        },
        Err(e) => failed(&format!("Phones cannot be answered: {e}")),
    }
}

fn failed(why: &str) -> i32 {
    crate::log::line(why);
    eprintln!("{why}");
    1
}

/// The process started on its own: it outlives this one.
pub fn start(program: &Path) -> std::io::Result<()> {
    if let Some(why) = crate::installed::not_inside("a process that answers phones") {
        return Err(std::io::Error::other(why));
    }
    let mut c = Command::new(program);
    c.args(["phone", "serve"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::resident::stays(&mut c);
    let mut child = c.spawn()?;
    // Reaped when it ends before this process does.
    std::thread::spawn(move || child.wait());
    Ok(())
}

enum End {
    Over,
    /// It made room for the program that took its own's place.
    Newer,
}

async fn stay(paths: ca_core::Paths, desk: Arc<dyn Desk>, mut program: Program) -> Result<End, String> {
    let house = Arc::new(House::open(&paths.data, &crate::account::machine_name(), desk, notice)?);
    let (to, mut asks): (_, Asks) = tokio::sync::mpsc::unbounded_channel();
    let inside = house.clone();
    let open = guard::PHONE.open(&paths.data, move |heard, line| {
        match heard {
            Heard::Word(verb) => to.send((verb, line)).map_err(std::io::Error::other)?,
            Heard::Talk(first) if first["type"] == "lend_hello" => inside.desk().lends(&inside, first, line),
            Heard::Talk(_) => talk(&inside, line)?,
            // The PET's alone.
            Heard::Join(_) => {}
        }
        Ok(())
    });
    let open = open.map_err(|e| format!("{}: {e}", paths.data.display()))?;
    let mut doors = Doors::default();
    let mut at_login = None;
    let (mut look, mut last) = (Instant::now(), None);
    let (mut files, mut leaves) = (written(&paths), false);
    let (end, why) = loop {
        if changed(&mut files, written(&paths)) {
            look = Instant::now();
        }
        if look <= Instant::now() {
            let settings = settings(&paths);
            if !crate::phone::on(&settings) {
                let _ = pet_login::PHONE.set(false);
                break (End::Over, "off");
            }
            let login = settings.ide("phone.atLogin", None) == true;
            if at_login.replace(login) != Some(login) {
                at_login_as_set(login);
            }
            let chosen = addresses::chosen(&addresses::here(), &listen(&settings));
            doors.look(&house, &chosen).await;
            look = Instant::now() + LOOK;
        }
        if program.gone() {
            crate::log::line("Code Arena's program is gone: phones are answered no more");
            break (End::Over, "newer");
        }
        // Told to stop and replaced is an update by a package manager, which says the one and then does the other: the
        // newer program takes over then too, or nothing would answer phones after it.
        let replaced = program.replaced();
        if (leaves || replaced) && !house.desk().works() {
            break (if replaced { End::Newer } else { End::Over }, "newer");
        }
        if let Some(line) = last.take() {
            answer(&line, &house.status());
        }
        let next = next(house.tick(), look, Instant::now());
        tokio::select! {
            asked = asks.recv() => match asked {
                Some((Verb::Stop, line)) => {
                    let on = crate::phone::on(&settings(&paths));
                    let works = on && house.desk().works();
                    answer(&line, &json!({"ok": true, "version": ca_core::VERSION, "works": works}));
                    if !on {
                        break (End::Over, "off");
                    }
                    leaves = true;
                }
                Some((Verb::Room, line)) => {
                    let on = crate::phone::on(&settings(&paths));
                    // What a phone asked this moment may begin work: it is not taken for none.
                    let room = !on || !(house.desk().works() || house.desk().asked());
                    answer(&line, &json!({"ok": true, "version": ca_core::VERSION, "room": room}));
                    if room {
                        break (End::Over, if on { "newer" } else { "off" });
                    }
                }
                // Asked how it stands, it looks first: whoever changed a setting says this word.
                Some((Verb::Ping, line)) => (look, last) = (Instant::now(), Some(line)),
                _ => {}
            },
            () = house.changed.notified() => {}
            () = tokio::time::sleep_until(next.into()) => {}
        }
    };
    // Nobody new, and those that are in are told why.
    drop(doors);
    house.shut(why);
    let until = tokio::time::Instant::now() + LAST;
    while house.busy() && tokio::time::timeout_at(until, house.changed.notified()).await.is_ok() {}
    if let Some(line) = last {
        answer(&line, &json!({"ok": true, "version": ca_core::VERSION, "over": true}));
    }
    drop(open);
    Ok(end)
}

fn listen(settings: &Settings) -> Vec<String> {
    let all = settings.ide("phone.listen", None);
    all.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

/// The entry with the login as the setting has it. One the desktop's own settings turned off is left as it is.
pub fn at_login_as_set(on: bool) {
    pet_login::PHONE.repair();
    let done = match pet_login::PHONE.there() {
        Ok(there) if there != on => pet_login::PHONE.set(on),
        // With a CODE_ARENA_HOME, or with no program beside this one that a desktop could start.
        Err(why) if on => Err(why),
        _ => Ok(()),
    };
    if let Err(e) = done {
        crate::log::line(&format!("phones at login: {e}"));
    }
}

fn answer(line: &BufReader<TcpStream>, m: &Value) {
    let _ = line.get_ref().write_all(format!("{m}\n").as_bytes());
}

/// Said on the desktop.
fn notice(text: &str) {
    let Some((program, args)) = ca_core::desktop::command(std::env::consts::OS, "Code Arena", text) else { return };
    let mut c = Command::new(program);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::resident::quiet(&mut c);
    if let Ok(mut child) = c.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// A terminal, or the window's dialog, for as long as its connection stands.
fn talk(house: &House, mut line: BufReader<TcpStream>) -> std::io::Result<()> {
    line.get_ref().set_read_timeout(None)?;
    let mut out = line.get_ref().try_clone()?;
    let (to, says) = mpsc::channel::<String>();
    let _ = to.send(json!({"ok": true, "version": ca_core::VERSION}).to_string());
    let me = house.local_in(to);
    // It ends when the house lets go of this one, or when nobody reads.
    let writes = std::thread::Builder::new().name("phone-words-out".into()).spawn(move || {
        for m in says {
            if out.write_all(format!("{m}\n").as_bytes()).is_err() {
                let _ = out.shutdown(std::net::Shutdown::Both);
                break;
            }
        }
    });
    if writes.is_ok() {
        while let Ok(said) = guard::line(&mut line, MOST) {
            if said.is_empty() {
                break;
            }
            house.local(me, &said);
        }
    }
    house.local_out(me);
    Ok(())
}

/// The program's file as it was, to see that another took its place.
struct Program {
    path: PathBuf,
    was: Option<(u64, SystemTime)>,
    /// It was not there at the last look: one that is being put in place anew is away for a moment.
    missing: Option<Instant>,
}

impl Program {
    fn new() -> Program {
        let path = crate::own::path().unwrap_or_else(crate::ide_pets::program);
        Program { was: stamp(&path), path, missing: None }
    }

    /// Another file is there now, whole enough to be run.
    fn replaced(&self) -> bool {
        self.was.is_some() && stamp(&self.path).is_some_and(|now| Some(now) != self.was && now.0 > 0)
    }

    /// It was taken away, and nothing came in its place for as long as between two looks.
    fn gone(&mut self) -> bool {
        let there = !matches!(std::fs::metadata(&self.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if there || self.was.is_none() {
            self.missing = None;
            return false;
        }
        self.missing.get_or_insert_with(Instant::now).elapsed() >= LOOK / 2
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// The addresses that are listened on, each by itself.
#[derive(Default)]
struct Doors {
    open: BTreeMap<IpAddr, Open>,
    unknown: Arc<Unknown>,
}

/// A listener's task, which ends with this.
struct Open(tokio::task::AbortHandle);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The ports one is chosen from: below those the systems give to what dials out, so that no such line has it when this
/// process comes back.
const PORTS: std::ops::Range<u16> = 20_000..32_000;

/// How many of the addresses passed over are named: a computer with containers may have a hundred.
const LEFT: usize = 5;

impl Doors {
    /// Opens and closes what is needed for `chosen`, and says how it stands.
    async fn look(&mut self, house: &Arc<House>, chosen: &Chosen) {
        let want: HashSet<IpAddr> = chosen.listen.iter().copied().collect();
        self.open.retain(|ip, open| want.contains(ip) && !open.0.is_finished());
        let mut wrong = chosen.wrong.clone();
        let new: Vec<IpAddr> = chosen.listen.iter().copied().filter(|ip| !self.open.contains_key(ip)).collect();
        for (ip, bound) in bind(house, &new).await {
            match bound {
                Ok(listener) => {
                    let task = tokio::spawn(listens(house.clone(), listener, self.unknown.clone()));
                    self.open.insert(ip, Open(task.abort_handle()));
                }
                Err(e) => wrong.push(match e.kind() {
                    std::io::ErrorKind::AddrInUse => {
                        format!("Port {} of {ip} is taken by another program.", house.port())
                    }
                    kind if not_free(kind) => format!("Windows keeps port {} of {ip} for itself.", house.port()),
                    std::io::ErrorKind::AddrNotAvailable => format!("{ip} is not this computer's now."),
                    _ => format!("{ip}: {e}."),
                }),
            }
        }
        let addresses: Vec<IpAddr> = chosen.listen.iter().copied().filter(|ip| self.open.contains_key(ip)).collect();
        if addresses.is_empty() && wrong.is_empty() {
            wrong.push("This computer has no address at home or in a VPN: phones cannot reach it.".into());
        }
        if let Some(one) = chosen.public.first() {
            wrong = vec![format!(
                "Phones are not answered yet: this computer's address, {one}, counts as a public one. If that network is \
                 your own, name the address in the setting phone.listen."
            )];
        } else if !chosen.left.is_empty() && (addresses.is_empty() || cfg!(windows)) {
            let (some, more) = (chosen.left.len().min(LEFT), chosen.left.len().saturating_sub(LEFT));
            let more = if more == 0 { String::new() } else { format!(", and {more} more") };
            let some = chosen.left[..some].join(", ");
            wrong.push(format!("Not answered on unless phone.listen names it: {some}{more}."));
        }
        let text = (!wrong.is_empty()).then(|| wrong.join(" "));
        house.set_at(house::At { addresses, public: chosen.public.clone(), text });
    }
}

/// A listener for each address, all on the port that is kept; one is chosen when there is none yet.
async fn bind(house: &House, at: &[IpAddr]) -> Vec<(IpAddr, std::io::Result<TcpListener>)> {
    let kept = house.port();
    let mut tries = if kept == 0 { 50 } else { 1 };
    loop {
        tries -= 1;
        let port = if kept == 0 { chosen_port() } else { kept };
        let mut all = Vec::new();
        for ip in at {
            all.push((*ip, TcpListener::bind(SocketAddr::new(*ip, port)).await.inspect(ca_pty::keep_socket)));
        }
        let taken = all.iter().any(|(_, b)| b.as_ref().is_err_and(|e| not_free(e.kind())));
        if kept == 0 && (!taken || tries == 0) && all.iter().any(|(_, b)| b.is_ok()) {
            house.set_port(port);
        }
        if !taken || tries == 0 {
            return all;
        }
    }
}

/// Whether another port may do where this kept one from being bound. Windows refuses a port of a range it reserved (for
/// Hyper-V, for containers) as something forbidden.
fn not_free(kind: std::io::ErrorKind) -> bool {
    kind == std::io::ErrorKind::AddrInUse || (cfg!(windows) && kind == std::io::ErrorKind::PermissionDenied)
}

fn chosen_port() -> u16 {
    let n = house::random::<2>().map_or(0, u16::from_be_bytes);
    PORTS.start + n % (PORTS.end - PORTS.start)
}

async fn listens(house: Arc<House>, listener: TcpListener, unknown: Arc<Unknown>) {
    loop {
        match listener.accept().await {
            Ok((tcp, from)) => {
                ca_pty::keep_socket(&tcp);
                // One too many is closed here, before any work is done for it.
                if let Some(seat) = unknown.seat(from.ip()) {
                    tokio::spawn(connection(house.clone(), tcp, from.ip(), seat));
                }
            }
            // No file is left to open, or the caller went already: not asked again at once.
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Phones switched off by a file alone are off within one glance: it goes round that often, and looks at once when a
    /// file is another than it was.
    #[test]
    fn a_settings_file_that_was_written_is_seen_at_the_next_glance() {
        let now = Instant::now();
        let later = |s: u64| now + Duration::from_secs(s);
        assert_eq!(next(None, later(60), now), now + GLANCE);
        assert_eq!(next(Some(later(1)), later(60), now), later(1));
        let home = tempfile::tempdir().expect("home");
        let paths = ca_core::Paths::under(home.path());
        std::fs::create_dir_all(&paths.config).expect("config");
        let mut files = written(&paths);
        assert!(!changed(&mut files, written(&paths)));
        for text in ["{}", "{\"phone.enabled\": false}"] {
            std::fs::write(paths.settings_file(), text).expect("written");
            assert!(changed(&mut files, written(&paths)) && !changed(&mut files, written(&paths)));
        }
        std::fs::remove_file(paths.settings_file()).expect("gone");
        assert!(changed(&mut files, written(&paths)));
    }

    #[test]
    fn a_port_is_chosen_where_no_system_takes_one_for_a_line_out() {
        for _ in 0..200 {
            assert!(PORTS.contains(&chosen_port()));
        }
    }

    #[test]
    fn a_program_that_is_away_for_a_moment_is_not_gone_and_another_in_its_place_is_newer() {
        let dir = tempfile::tempdir().expect("folder");
        let path = dir.path().join("code-arena");
        std::fs::write(&path, "one").expect("written");
        let mut program = Program { was: stamp(&path), path: path.clone(), missing: None };
        assert!(!program.replaced() && !program.gone());
        std::fs::remove_file(&path).expect("removed");
        assert!(!program.gone() && !program.replaced(), "it may be put in place anew");
        program.missing = Instant::now().checked_sub(LOOK);
        assert!(program.missing.is_none() || program.gone());
        std::fs::write(&path, "another").expect("written");
        assert!(!program.gone() && program.replaced());
        std::fs::write(&path, "").expect("written");
        assert!(!program.replaced(), "it is being written");
    }

    #[test]
    fn what_is_kept_is_looked_at_before_a_start_and_nothing_is_made_by_it() {
        let data = tempfile::tempdir().expect("data");
        assert_eq!(sound(data.path()), Ok(()));
        assert!(std::fs::read_dir(data.path()).expect("read").next().is_none());
        std::fs::create_dir(phones::folder(data.path())).expect("folder");
        std::fs::write(phones::folder(data.path()).join(cert::FILE), "spoilt").expect("written");
        assert!(sound(data.path()).is_err());
    }
}
