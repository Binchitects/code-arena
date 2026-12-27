//! `code-arena phone ...`: phones on the command line, and the way of the window's Phones dialog to the process phones
//! are answered by.
//!
//! What needs that process (a code, the question whether a phone may come in) is said to it over `guard::PHONE`. What
//! does not (the list, taking a phone away) is done here when there is none, with its lock held meanwhile. With phones
//! switched off no command leaves anything behind.

use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ca_core::Paths;
use ca_phone::wire::texts;
use ca_settings::Settings;
use clap::Subcommand;
use serde_json::{Value, json};

use crate::pet_login;
use crate::phone;
use crate::phone::cert::Key;
use crate::phone::door::{at_login_as_set, settings, sound, start};
use crate::phone::phones::{self, Kept, shown};
use crate::phone::qr::Squares;
use crate::resident::guard::{PHONE, Verb};

#[derive(Subcommand, Debug)]
pub enum PhoneSub {
    /// Lets paired phones connect to this computer.
    On,
    /// Ends it: no phone can connect, and nothing listens.
    Off,
    /// Shows a code for the Android app to read, and asks you before a phone is let in.
    Add {
        /// Only this computer's present addresses, for a phone that is paired already.
        #[arg(long)]
        again: bool,
    },
    /// The paired phones and what each may do.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Takes a phone away: it cannot connect any more.
    #[command(arg_required_else_help = true)]
    Remove {
        name: Option<String>,
        /// Every phone, with a new key for this computer: no old code or pairing holds any more.
        #[arg(long, conflicts_with = "name")]
        all: bool,
    },
    /// Whether phones can connect, where this computer listens for them, and which are connected.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// The process phones are answered by (started by the IDE, or at login).
    #[command(hide = true)]
    Serve,
    /// What an update on Windows asks of that process first, by its number: to end, if nothing is at work in it. 0: it
    /// ends. 3: it works, and stays. 1: the process of that number is not the one phones are answered by.
    #[command(hide = true)]
    MakeRoom { pid: u32 },
    /// What an update on Windows says afterwards, to the program that is there then: phones are answered again, if they
    /// are on still. Every later version has this command: the one before calls it.
    #[command(hide = true)]
    ComeBack,
}

/// How long the process has to come, or to end.
const SOON: Duration = Duration::from_secs(12);
/// How long it has for an answer.
const ANSWER: Duration = Duration::from_secs(10);
/// The longest line of its.
const LINE: u64 = 1024 * 1024;

const OFF: &str = "Phones are switched off: code-arena phone on.";

/// Its exit code.
pub fn run(sub: &PhoneSub) -> i32 {
    let paths = crate::app::paths();
    let done = match sub {
        PhoneSub::Serve => return phone::serve::run(),
        PhoneSub::On => on(&paths),
        PhoneSub::Off => off(&paths),
        PhoneSub::Add { again } => add(&paths, *again),
        PhoneSub::List { json } => list(&paths, *json),
        PhoneSub::Remove { name, all } => remove(&paths, name.as_deref().filter(|_| !all)),
        PhoneSub::Status { json } => status(&paths, *json),
        PhoneSub::MakeRoom { pid } => Ok(make_room(&paths.data, *pid)),
        PhoneSub::ComeBack => as_set(&paths).map(|()| 0),
    };
    done.unwrap_or_else(|e| {
        eprintln!("{e}");
        1
    })
}

type Done = Result<i32, String>;

/// Keeps `phone.enabled` in the person's own file.
fn write(paths: &Paths, settings: &Settings, on: bool) -> Result<(), String> {
    if let Some(why) = settings.managed_lock("phone.enabled") {
        return Err(why);
    }
    let file = paths.settings_file();
    ca_settings::settings::keep(&file, "phone.enabled", &Value::Bool(on))
        .map_err(|e| format!("{}: {e}", file.display()))
}

fn on(paths: &Paths) -> Done {
    if let Some(why) = crate::installed::not_inside("a process that answers phones") {
        return Err(why);
    }
    let was = settings(paths);
    if !phone::on(&was) {
        sound(&paths.data)?;
        write(paths, &was, true)?;
    }
    let now = settings(paths);
    if !phone::on(&now) {
        return Err("Phones are still off: phone.enabled could not be switched on.".into());
    }
    let there = comes(&paths.data)?;
    println!("Phones that are paired can connect to this computer from now on.");
    say_where(&there);
    if now.ide("phone.atLogin", None) == true {
        at_login_as_set(true);
        match pet_login::PHONE.is_on() {
            Ok(true) => println!("  at login  yes: also when no IDE is open"),
            Ok(false) => println!("  at login  no: the desktop's own settings turned it off"),
            Err(why) => println!("  at login  no. {why}"),
        }
    }
    // No port is chosen before there is an address to answer on.
    if let Some(port) = there["port"].as_u64().filter(|port| *port > 0) {
        println!("{}", firewall(port));
    }
    println!("Pair a phone: code-arena phone add");
    Ok(0)
}

fn firewall(port: u64) -> String {
    let who = match std::env::consts::OS {
        "windows" => "Windows' firewall",
        "macos" => "the firewall in System Settings, Network,",
        _ => "this computer's firewall (ufw or firewalld, where there is one)",
    };
    format!("If a phone does not find this computer, {who} may hold back port {port} (TCP).")
}

fn say_where(there: &Value) {
    let addresses: Vec<&str> = there["addresses"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !addresses.is_empty() {
        println!("  listens   {}, port {}", addresses.join(", "), there["port"]);
    }
    if let Some(text) = there["text"].as_str() {
        println!("  {}", ca_pets::names::line(text, 1000));
    }
}

fn off(paths: &Paths) -> Done {
    let was = settings(paths);
    if phone::on(&was) {
        write(paths, &was, false)?;
    }
    // An entry of its own at login goes with it, whoever had it made.
    let _ = pet_login::PHONE.set(false);
    ends(&paths.data)?;
    println!("Phones are switched off: none can connect, and nothing listens.");
    let kept = Kept::read(&phones::folder(&paths.data)).ok().flatten().map_or(0, |k| k.phones.len());
    if kept > 0 {
        let them = if kept == 1 { "The paired phone stays" } else { "The paired phones stay" };
        println!("{them} paired for the day they are on again: code-arena phone remove takes one away.");
    }
    Ok(0)
}

/// The process told to end, and waited for. Nothing is made where there is none.
fn ends(data: &Path) -> Result<(), String> {
    if let Some(there) = PHONE.there(data)
        && there.say(Verb::Stop).is_ok_and(|said| said["works"] == true)
    {
        return Err("Your phone's work goes on: the process that answers phones ends once it is over.".into());
    }
    if !data.join(PHONE.lock).exists() {
        return Ok(());
    }
    match PHONE.lock(data, SOON) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("The process that answers phones does not end.".into()),
        Err(e) => Err(format!("{}: {e}", data.display())),
    }
}

/// The process `pid` asked to end for an update, unless something is at work in it: the exit code of
/// [`PhoneSub::MakeRoom`]. Whoever answers with the file's key wrote the file, and its number with it: a program that
/// has the number of one that ended since is not taken for it, and nothing is said to it.
fn make_room(data: &Path, pid: u32) -> i32 {
    let there = PHONE.there(data).filter(|there| there.pid == Some(pid));
    match there.and_then(|there| there.say(Verb::Room).ok()).and_then(|said| said["room"].as_bool()) {
        Some(true) => 0,
        Some(false) => 3,
        None => 1,
    }
}

/// That it came at login when the program was taken away: an update by a package manager may be both, a removal and an
/// install.
const CAME: &str = "phone.login";

/// The program is taken away: nothing listens for phones any more, and nothing is started at login.
pub fn leave(data: &Path) {
    if let Err(e) = ends(data) {
        eprintln!("{e}");
    }
    if pet_login::PHONE.there() == Ok(true) && pet_login::PHONE.set(false).is_ok() {
        println!("What answers phones no longer comes when you log in.");
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(data.join(CAME), "");
    }
}

/// The program is there again: so is what [`leave`] took away, if phones are on still.
pub fn back(paths: &Paths) {
    if std::fs::remove_file(paths.data.join(CAME)).is_err() {
        return;
    }
    let now = settings(paths);
    if !phone::on(&now) || now.ide("phone.atLogin", None) != true {
        return;
    }
    at_login_as_set(true);
    println!("What answers phones comes when you log in, as before.");
    if let Err(e) = as_set(paths) {
        eprintln!("{e}");
    }
}

/// How the process stands, when there is one. Asked, it looks at the settings and the addresses first.
fn stands(data: &Path) -> Option<Value> {
    PHONE.there(data)?.say(Verb::Ping).ok().filter(|said| said["ok"] == true && said["over"] != true)
}

/// The process there, started when it is not: how it stands.
fn comes(data: &Path) -> Result<Value, String> {
    if let Some(said) = stands(data) {
        return Ok(said);
    }
    sound(data)?;
    let program = crate::own::path().unwrap_or_else(crate::ide_pets::program);
    start(&program).map_err(|e| format!("The process that answers phones could not be started: {e}"))?;
    let until = Instant::now() + SOON;
    while Instant::now() < until {
        if let Some(said) = stands(data) {
            return Ok(said);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!(
        "The process that answers phones did not come: code-arena.log in {} says more.",
        data.join("logs").display()
    ))
}

/// What a face of Code Arena does when it starts with phones on, or when the settings changed while it is open: the
/// process is started when there is none and phones are on, and one that is there looks at the settings at once. It may
/// take as long as a program needs to start: never called on a window's or a driver's own thread, and not called at
/// all while phones are and were off.
pub fn as_set(paths: &Paths) -> Result<(), String> {
    if stands(&paths.data).is_some() || !phone::on(&settings(paths)) {
        return Ok(());
    }
    comes(&paths.data).map(drop)
}

fn status(paths: &Paths, as_json: bool) -> Done {
    let settings = settings(paths);
    let on = phone::on(&settings);
    let there = stands(&paths.data);
    let kept = Kept::read(&phones::folder(&paths.data));
    let login = pet_login::PHONE.is_on();
    if as_json {
        let phones = kept.as_ref().ok().map(|k| k.as_ref().map_or(0, |k| k.phones.len()));
        println!(
            "{}",
            json!({"on": on, "atLogin": login.as_ref().ok(), "phones": phones, "process": there,
            "arenaCa": phone::serve::ca_numbers(paths)})
        );
        return Ok(0);
    }
    println!("Phones are {}.", if on { "switched on" } else { "switched off: code-arena phone on" });
    match &there {
        Some(there) => {
            let version = ca_pets::names::line(there["version"].as_str().unwrap_or("?"), 40);
            println!("  process   {} (Code Arena {version})", there["pid"]);
            say_where(there);
            println!("  phones    {} paired, {} connected", there["phones"], there["here"]);
        }
        None => {
            if on {
                println!("  process   none: code-arena phone on starts it");
            }
            println!("  phones    {} paired", kept?.map_or(0, |k| k.phones.len()));
        }
    }
    match login {
        Ok(true) => println!("  at login  yes"),
        Ok(false) => println!("  at login  no"),
        Err(why) if on => println!("  at login  no. {why}"),
        Err(_) => {}
    }
    // What the app shows of a CA it does not know, to be held against.
    for number in phone::serve::ca_numbers(paths) {
        println!("  Arena's CA  SHA-256 {number}");
    }
    if on && let Some(why) = settings.managed_lock("phone.enabled") {
        println!("  {why}");
    }
    Ok(0)
}

/// The process, spoken to for as long as this is held.
struct Talk {
    out: TcpStream,
    heard: mpsc::Receiver<Heard>,
    to: mpsc::Sender<Heard>,
    /// How often [`Talk::done`] asked.
    said: u64,
}

enum Heard {
    Said(Value),
    Typed(String),
    /// The process has gone, or its line.
    Gone,
}

impl Talk {
    fn with(data: &Path) -> Result<Talk, String> {
        let gone = |e: std::io::Error| format!("The process that answers phones did not answer: {e}");
        let there = PHONE.there(data).ok_or("Nothing answers phones here: code-arena phone on.")?;
        let line = there.talk().map_err(gone)?;
        let out = line.get_ref().try_clone().map_err(gone)?;
        let (to, heard) = mpsc::channel();
        let says = to.clone();
        std::thread::spawn(move || {
            reads(line, |m| says.send(Heard::Said(m)).is_ok());
            let _ = says.send(Heard::Gone);
        });
        Ok(Talk { out, heard, to, said: 0 })
    }

    fn say(&mut self, m: &Value) -> Result<(), String> {
        self.out.write_all(format!("{m}\n").as_bytes()).map_err(|e| format!("The process that answers phones: {e}"))
    }

    /// The next message for which `is` gives something. An error it says is the end.
    fn until<T>(&self, is: impl Fn(&Value) -> Option<T>) -> Result<T, String> {
        let end = Instant::now() + ANSWER;
        loop {
            match self.heard.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Heard::Said(m)) if m["type"] == "phone_error" => return Err(words(&m["text"])),
                Ok(Heard::Said(m)) => {
                    if let Some(found) = is(&m) {
                        return Ok(found);
                    }
                }
                Ok(Heard::Typed(_)) => {}
                Ok(Heard::Gone) | Err(_) => return Err("The process that answers phones did not answer.".into()),
            }
        }
    }

    /// Waits until everything said so far is done: an error the process has about any of it comes first. Then the phones.
    fn done(&mut self) -> Result<Vec<Value>, String> {
        self.said += 1;
        let n = self.said;
        self.say(&json!({"type": "phones", "n": n}))?;
        self.until(|m| {
            (m["type"] == "phones" && m["n"] == n).then(|| m["phones"].as_array().cloned().unwrap_or_default())
        })
    }

    /// Hands on what is typed, a line at a time.
    fn hears_the_person(&self) {
        let to = self.to.clone();
        std::thread::spawn(move || {
            let mut lines = std::io::stdin().lock().lines();
            while let Some(Ok(line)) = lines.next() {
                if to.send(Heard::Typed(line)).is_err() {
                    return;
                }
            }
        });
    }
}

/// Every message of the process', until its line ends or `each` says no.
fn reads(mut line: BufReader<TcpStream>, each: impl Fn(Value) -> bool) {
    while let Ok(text) = crate::resident::guard::line(&mut line, LINE) {
        let Ok(m) = serde_json::from_str::<Value>(&text) else { break };
        if !each(m) {
            break;
        }
    }
}

/// Words of a message's, as they may be shown.
fn words(v: &Value) -> String {
    ca_pets::names::line(v.as_str().unwrap_or_default(), 1000)
}

/// A phone that asks to be let in, as the person sees it, and the rights an answer of theirs gives; none: no.
fn question(want: &Value) -> String {
    let name = shown(want["name"].as_str().unwrap_or_default());
    let from = words(&want["address"]);
    let who = match want["digits"].as_str() {
        Some(digits) => format!(
            "{name} asks to be let in, from {from}.\n\n  Does your phone show  {}  ?\n\nIf it shows other digits, this is not your phone: answer no.",
            ca_pets::names::line(&texts::spaced(digits), 10)
        ),
        None => format!("{name} asks to be let in again, from {from}. It was not here since {}.", day(&want["seen"])),
    };
    let rights = offered(want);
    let means = |right: &str| match right {
        "look" => "  look    it reads and follows\n",
        "answer" => "  answer  it also allows once, denies, chooses and stops\n",
        _ => "  work    it also writes, begins and runs (every command and change still asks)\n",
    };
    let all: String = rights.iter().map(|r| means(r)).collect();
    let names = match rights.as_slice() {
        [some @ .., last] if !some.is_empty() => format!("{} or {last}", some.join(", ")),
        one => one.concat(),
    };
    format!("\n{who}\n\n{all}\nLet it in with: {names}? Anything else is no: ")
}

/// The rights a phone may be let in with: a paired one long away, with those it had and no more.
fn offered(want: &Value) -> Vec<&'static str> {
    let had = want["rights"].as_array();
    ["look", "answer", "work"].into_iter().filter(|r| had.is_none_or(|had| had.iter().any(|h| h == r))).collect()
}

fn answered(want: &Value, typed: &str) -> Option<&'static str> {
    offered(want).into_iter().find(|right| typed.trim().eq_ignore_ascii_case(right))
}

fn day(at: &Value) -> String {
    let time = at.as_i64().filter(|at| *at > 0).and_then(chrono::DateTime::from_timestamp_millis);
    time.map_or("never".into(), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
}

/// `phone add`: a code, and the person asked about the phone that comes with it.
fn add(paths: &Paths, again: bool) -> Done {
    if !phone::on(&settings(paths)) {
        return Err(OFF.into());
    }
    let person = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !person && !again {
        return Err("Pairing asks you whether the phone may come in: run it in a terminal.".into());
    }
    comes(&paths.data)?;
    let mut talk = Talk::with(&paths.data)?;
    talk.say(&json!({"type": "phones"}))?;
    talk.say(&json!({"type": "phone_code", "again": again}))?;
    // A phone may have asked already.
    let waits = std::cell::RefCell::new(Vec::new());
    let code = talk.until(|m| match m["type"].as_str()? {
        "phone_code" => m["text"].as_str().map(str::to_string),
        "phone_wants" => {
            waits.borrow_mut().push(m.clone());
            None
        }
        _ => None,
    })?;
    if person {
        draw(&code);
    }
    println!("{code}");
    if !person {
        return Ok(0);
    }
    if again {
        println!(
            "\nFor a phone that is paired already: read it with Code Arena on the phone, or paste the text there."
        );
        println!("Enter ends this; a phone that was away for long is asked about here.");
    } else {
        println!(
            "\nRead it with Code Arena on your phone, or paste the text there. It is good for one phone and two minutes."
        );
    }
    talk.hears_the_person();
    asks(&mut talk, waits.into_inner(), again)
}

/// The code's squares, where the terminal is wide enough for them.
fn draw(code: &str) {
    let Some(squares) = Squares::of(code) else { return };
    let wide = crossterm::terminal::size().map_or(80, |(columns, _)| usize::from(columns));
    if wide < squares.columns() {
        println!(
            "The code to photograph needs a terminal of {} columns, and this one has {wide}.\n",
            squares.columns()
        );
    } else {
        println!("{}", squares.blocks());
    }
}

/// Asks about each phone that wants to be let in, one at a time, until the code is over or used.
fn asks(talk: &mut Talk, mut waits: Vec<Value>, again: bool) -> Done {
    // The one the person is asked about, and whether they have answered.
    let mut open: Option<(Value, Option<&'static str>)> = None;
    loop {
        if open.is_none() && !waits.is_empty() {
            let want = waits.remove(0);
            print!("{}", question(&want));
            let _ = std::io::stdout().flush();
            open = Some((want, None));
        }
        match talk.heard.recv() {
            Ok(Heard::Typed(typed)) => match &mut open {
                Some((want, given @ None)) => {
                    let right = answered(want, &typed);
                    *given = Some(right.unwrap_or_default());
                    let rights: Vec<&str> = right.into_iter().collect();
                    talk.say(&json!({"type": "phone_allow", "number": want["number"], "rights": rights}))?;
                }
                Some(_) => {}
                None if again => return Ok(0),
                None => {}
            },
            Ok(Heard::Said(m)) => match m["type"].as_str().unwrap_or_default() {
                "phone_wants" => waits.push(m),
                "phone_wants_end" => {
                    waits.retain(|w| w["number"] != m["number"]);
                    let Some((want, given)) = open.take_if(|(w, _)| w["number"] == m["number"]) else { continue };
                    let name = shown(want["name"].as_str().unwrap_or_default());
                    match given {
                        Some("") => println!("{name} was not let in."),
                        Some(right) => {
                            // It may have gone, or could not be written down, while the person answered.
                            talk.done().map_err(|e| format!("{name} was not let in. {e}"))?;
                            println!("{name} is let in: {right}.");
                        }
                        None => {
                            // What is typed next was meant for this one, and answers no other: nobody else is asked
                            // about in this run.
                            println!("\n{name} does not ask any more. Run this again for another phone.");
                            return Ok(1);
                        }
                    }
                    if again || want["digits"].is_string() {
                        return Ok(i32::from(given == Some("")));
                    }
                }
                "phone_code_end" => match m["why"].as_str().unwrap_or_default() {
                    // The answer about the phone comes beside it.
                    "used" => {}
                    "two_phones" => {
                        return Err("\nTwo phones came with this code: somebody else has read it. Neither was let in. Show a new one where nobody else sees it: code-arena phone add".into());
                    }
                    "old" => return Err("\nThe code is too old now. A new one: code-arena phone add".into()),
                    _ => return Err("\nAnother code was made in its place, or phones were switched off.".into()),
                },
                "phone_error" => return Err(format!("\n{}", words(&m["text"]))),
                _ => {}
            },
            Ok(Heard::Gone) | Err(_) => return Err("\nPhones are answered no more: code-arena phone status.".into()),
        }
    }
}

/// The phones, each with whether it is connected: from the process, else from the file.
fn all(paths: &Paths) -> Result<Vec<Value>, String> {
    if stands(&paths.data).is_some() {
        return Talk::with(&paths.data)?.done();
    }
    let kept = Kept::read(&phones::folder(&paths.data))?.unwrap_or_default();
    let row = |p: &phones::Phone| json!({"id": p.id, "name": p.name, "rights": p.rights, "added": p.added, "seen": p.seen, "here": false});
    Ok(kept.phones.iter().map(row).collect())
}

fn list(paths: &Paths, as_json: bool) -> Done {
    let all = all(paths)?;
    if as_json {
        println!("{}", json!(all));
        return Ok(0);
    }
    if all.is_empty() {
        println!("No phone is paired: code-arena phone add.");
    }
    for p in &all {
        let rights: Vec<&str> = p["rights"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let seen = if p["here"] == true { "connected".into() } else { format!("last seen {}", day(&p["seen"])) };
        println!("{}  {}", shown(p["name"].as_str().unwrap_or_default()), rights.join(", "));
        println!("  paired {}, {seen}, id {}", day(&p["added"]), words(&p["id"]));
    }
    Ok(0)
}

/// `phone remove`: one, or every one with a new key for the computer.
fn remove(paths: &Paths, name: Option<&str>) -> Done {
    let folder = phones::folder(&paths.data);
    let said = |said: &str| {
        println!("{said}");
        println!(
            "Its key for Arena, if it has one, is not taken back by this: that is done in Arena, Your account, API keys, \
             the one named after the phone."
        );
        Ok(0)
    };
    if stands(&paths.data).is_some() {
        let phone = name.map(|n| Kept::read(&folder)?.unwrap_or_default().meant(n).cloned()).transpose()?;
        let mut talk = Talk::with(&paths.data)?;
        let Some(phone) = phone else {
            talk.say(&json!({"type": "phone_remove", "all": true}))?;
            talk.done()?;
            return said(ALL_GONE);
        };
        talk.say(&json!({"type": "phone_remove", "id": phone.id}))?;
        talk.done()?;
        return said(&format!("{} is taken away. It cannot connect any more.", phone.name));
    }
    if !folder.exists() {
        return Err(name.map_or("No phone was ever paired.".into(), |n| {
            format!("There is no phone {}: none was ever paired.", shown(n))
        }));
    }
    // Held, so that no process begins with what is changed here.
    let _lock = PHONE.lock(&paths.data, SOON).map_err(|e| format!("{}: {e}", paths.data.display()))?;
    let _lock = _lock.ok_or("The process that answers phones is there and does not answer.")?;
    let Some(name) = name else {
        // What cannot be read is no hindrance here: nothing of it is kept, but its port where it has one.
        let port = Kept::read(&folder).ok().flatten().map_or(0, |k| k.port);
        Kept { port, ..Kept::default() }.keep(&folder)?;
        Key::made()?.keep(&folder)?;
        return said(ALL_GONE);
    };
    let mut kept = Kept::read(&folder)?.unwrap_or_default();
    let phone = kept.meant(name)?.clone();
    kept.phones.retain(|p| p.id != phone.id);
    kept.keep(&folder)?;
    said(&format!("{} is taken away. It cannot connect any more.", phone.name))
}

const ALL_GONE: &str =
    "No phone is paired any more, and this computer has a new key: no old code and no old pairing holds.";

/// The native window's messages, those of its Phones dialog taken out of them: the words of
/// `ca_phone::wire::names::LOCAL_TO_COMPUTER`, which go to the phone process over `guard::PHONE` and never to the
/// session's driver, so that no page and no extension can say them. What the process answers is put on `to_ui`, and a
/// `phone_code` gains the code's squares there (`size` and `dark`, a text of `size` times `size` signs `0` and `1`,
/// from `phone::qr`), as the window cannot reach this crate. Nothing is begun before the dialog's first word, and
/// nothing while `phone::on` is false: each word is answered with a `phone_error` then.
///
/// With phones on and no process there, the first word starts it. When the process goes, the dialog is told a
/// `phone_error` of `phones`; its next word looks for one again, and `phones` has to be said anew to it.
#[cfg(feature = "native")]
pub fn window(
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
    to_ui: &tokio::sync::broadcast::Sender<String>,
) -> tokio::sync::mpsc::UnboundedSender<(u64, Value)> {
    dialog::between(crate::app::paths(), to_driver, to_ui.clone())
}

#[cfg(feature = "native")]
mod dialog {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use ca_phone::wire::names::{Way, find};
    use tokio::sync::broadcast;
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    use super::*;

    type Msg = (u64, Value);

    pub fn between(
        paths: Paths,
        to_driver: UnboundedSender<Msg>,
        to_ui: broadcast::Sender<String>,
    ) -> UnboundedSender<Msg> {
        let (tx, mut rx) = unbounded_channel::<Msg>();
        tokio::spawn(async move {
            let mut link: Option<mpsc::Sender<Value>> = None;
            while let Some((face, m)) = rx.recv().await {
                if m["type"].as_str().is_none_or(|t| find(Way::LocalToComputer, t).is_none()) {
                    if to_driver.send((face, m)).is_err() {
                        break;
                    }
                    continue;
                }
                if !phone::on(&settings(&paths)) {
                    // The link of before, if there was one, ends with this.
                    link = None;
                    not_done(&to_ui, &m, OFF);
                    continue;
                }
                let words = link.get_or_insert_with(|| {
                    let (words, asked) = mpsc::channel();
                    let (data, to_ui) = (paths.data.clone(), to_ui.clone());
                    let _ = std::thread::Builder::new().name("phones-dialog".into()).spawn(move || {
                        speaks(&data, &asked, &to_ui);
                    });
                    words
                });
                if let Err(mpsc::SendError(m)) = words.send(m) {
                    link = None;
                    not_done(&to_ui, &m, "The process that answers phones cannot be spoken to.");
                }
            }
        });
        tx
    }

    fn not_done(to_ui: &broadcast::Sender<String>, m: &Value, why: &str) {
        let _ = to_ui.send(json!({"type": "phone_error", "n": m["n"], "of": m["type"], "text": why}).to_string());
    }

    /// Says the dialog's words to the process, found or started at the first of them, for as long as the window lives.
    fn speaks(data: &Path, asked: &mpsc::Receiver<Value>, to_ui: &broadcast::Sender<String>) {
        let mut line: Option<Line> = None;
        for m in asked {
            // On the line there is; where that broke since the last word, on a new one, once.
            let mut why = None;
            for _ in 0..2 {
                if line.is_none() {
                    match comes(data).and_then(|_| joined(data, to_ui.clone())) {
                        Ok(joined) => line = Some(joined),
                        Err(e) => {
                            why = Some(e);
                            break;
                        }
                    }
                }
                let said = line.as_ref().is_some_and(|line| line.says(&m).is_ok());
                if said {
                    why = None;
                    break;
                }
                line = None;
                why = Some("The process that answers phones has gone. Try again.".into());
            }
            if let Some(why) = why {
                not_done(to_ui, &m, &why);
            }
        }
        if let Some(line) = line {
            let _ = line.out.shutdown(std::net::Shutdown::Both);
        }
    }

    /// The line to the process, and whether it was heard to end. That is not left to the socket: on macOS one that the
    /// other side closed can take a word still, which nobody reads and nobody answers.
    struct Line {
        out: TcpStream,
        ended: Arc<AtomicBool>,
    }

    impl Line {
        fn says(&self, m: &Value) -> std::io::Result<()> {
            if self.ended.load(Ordering::Acquire) {
                return Err(std::io::ErrorKind::NotConnected.into());
            }
            (&self.out).write_all(format!("{m}\n").as_bytes())
        }
    }

    fn joined(data: &Path, to_ui: broadcast::Sender<String>) -> Result<Line, String> {
        let gone = |e: std::io::Error| format!("The process that answers phones did not answer: {e}");
        let there = PHONE.there(data).ok_or("Nothing answers phones here.")?;
        let line = there.talk().map_err(gone)?;
        let out = line.get_ref().try_clone().map_err(gone)?;
        let ended = Arc::new(AtomicBool::new(false));
        let told_ended = ended.clone();
        std::thread::Builder::new()
            .name("phones-dialog-in".into())
            .spawn(move || {
                let end = line.get_ref().try_clone();
                reads(line, |m| to_ui.send(told(m).to_string()).is_ok());
                // A word that is said after this goes on a new line; the process hears that this one is over.
                told_ended.store(true, Ordering::Release);
                let _ = end.map(|s| s.shutdown(std::net::Shutdown::Both));
                not_done(&to_ui, &json!({"type": "phones"}), "Phones are answered no more.");
            })
            .map_err(gone)?;
        Ok(Line { out, ended })
    }

    /// A message of the process' for the window: a code with its squares.
    fn told(mut m: Value) -> Value {
        if m["type"] == "phone_code"
            && let Some(squares) = m["text"].as_str().and_then(Squares::of)
        {
            m["size"] = json!(squares.size);
            m["dark"] = json!(squares.signs());
        }
        m
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn paths(home: &Path, on: bool) -> Paths {
            let paths = Paths::under(home);
            std::fs::create_dir_all(&paths.config).expect("config");
            std::fs::write(paths.settings_file(), json!({"phone.enabled": on}).to_string()).expect("settings");
            paths
        }

        /// What the window is told next; a fault where nothing comes, not a wait without end.
        async fn heard(ui: &mut broadcast::Receiver<String>) -> Value {
            let told = tokio::time::timeout(Duration::from_secs(60), ui.recv()).await;
            serde_json::from_str(&told.expect("told in time").expect("told")).expect("json")
        }

        #[tokio::test]
        async fn with_phones_off_the_dialog_is_told_so_and_nothing_begins() {
            let home = tempfile::tempdir().expect("home");
            let paths = paths(home.path(), false);
            let (to_driver, mut driver) = unbounded_channel();
            let (to_ui, mut ui) = broadcast::channel(16);
            let window = between(paths.clone(), to_driver, to_ui);
            for word in ["phones", "phone_code", "phone_code_end", "phone_allow", "phone_rights", "phone_remove"] {
                window.send((1, json!({"type": word, "n": 7}))).expect("sent");
                let told = heard(&mut ui).await;
                assert_eq!(told, json!({"type": "phone_error", "n": 7, "of": word, "text": OFF}));
            }
            // All else is the driver's, in its order and whole.
            for m in [json!({"type": "send", "text": "phones"}), json!({"type": "phone_send"}), json!([1])] {
                window.send((3, m.clone())).expect("sent");
                assert_eq!(driver.recv().await, Some((3, m)));
            }
            assert!(driver.try_recv().is_err() && ui.try_recv().is_err());
            assert!(!paths.data.exists(), "nothing was made or looked for");
        }

        #[tokio::test]
        async fn a_word_is_said_to_the_process_with_its_key_and_a_code_comes_back_with_its_squares() {
            let home = tempfile::tempdir().expect("home");
            let paths = paths(home.path(), true);
            std::fs::create_dir_all(&paths.data).expect("data");
            // A process of its kind, which says a code to every word.
            let open = PHONE.open(&paths.data, |heard, mut line| {
                use crate::resident::guard;
                if matches!(heard, guard::Heard::Word(_)) {
                    return writeln!(line.get_ref(), "{}", json!({"ok": true}));
                }
                line.get_ref().set_read_timeout(None)?;
                writeln!(line.get_ref(), "{}", json!({"ok": true}))?;
                let said = guard::line(&mut line, 1024)?;
                let said: Value = serde_json::from_str(&said).map_err(std::io::Error::other)?;
                writeln!(line.get_ref(), "{}", json!({"type": "phone_code", "text": "abc", "n": said["n"]}))
            });
            let open = open.expect("open");
            let (to_driver, _driver) = unbounded_channel();
            let (to_ui, mut ui) = broadcast::channel(16);
            let window = between(paths, to_driver, to_ui);
            window.send((1, json!({"type": "phone_code", "n": 4}))).expect("sent");
            let told = heard(&mut ui).await;
            assert_eq!((&told["text"], &told["n"], &told["size"]), (&json!("abc"), &json!(4), &json!(21)));
            assert_eq!(told["dark"].as_str().map(str::len), Some(21 * 21));
            // It went: the dialog hears of it.
            let told = heard(&mut ui).await;
            assert_eq!((&told["type"], &told["of"]), (&json!("phone_error"), &json!("phones")));
            // The next word finds its line broken: it is said on another one, and nobody has to press twice.
            window.send((1, json!({"type": "phone_code", "n": 5}))).expect("sent");
            let told = heard(&mut ui).await;
            assert_eq!((&told["type"], &told["n"]), (&json!("phone_code"), &json!(5)), "{told}");
            drop(open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_right_that_is_named_lets_a_phone_in() {
        let new = json!({"number": 1, "digits": "493201"});
        let answered = |typed: &str| super::answered(&new, typed);
        assert_eq!(
            (answered("work"), answered(" Look \n"), answered("answer")),
            (Some("work"), Some("look"), Some("answer"))
        );
        for no in ["", "\n", "y", "yes", "no", "all", "work look", "a"] {
            assert_eq!(answered(no), None, "{no:?}");
        }
        // One long away comes in with what it had, and no more is offered.
        let away = json!({"number": 1, "rights": ["look", "answer"]});
        assert_eq!((super::answered(&away, "answer"), super::answered(&away, "work")), (Some("answer"), None));
        assert!(question(&away).contains("with: look or answer? ") && !question(&away).contains("work"));
        assert!(question(&new).contains("with: look, answer or work? "));
    }

    #[test]
    fn the_question_shows_the_digits_and_nothing_hidden_in_a_name() {
        let want = json!({"number": 1, "name": "Pixel\u{1b}[2J 8", "address": "192.168.1.31", "digits": "493201"});
        let text = question(&want);
        assert!(text.contains("Does your phone show  493 201  ?") && text.contains("192.168.1.31"), "{text}");
        assert!(!text.contains('\u{1b}'), "{text}");
        let away = question(&json!({"number": 1, "name": "Pixel 8", "address": "a", "seen": 1_795_230_600_000_i64}));
        assert!(!away.contains("Does your phone show") && away.contains("2026-1"), "{away}");
    }
}
