//! `code-arena pet ...`: the PET's words on the command line. `code-arena pet` alone is `instance::pet`, as it always
//! was. `on`, `off`, `stop` and `status` speak to the process that stays (`resident`), `login` is `pet_login`'s, and
//! `stay` and `card`, the two processes themselves, are hidden: nobody types them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ca_pets::{Fault, Folders, names, said};
use clap::{Subcommand, ValueEnum};
use serde_json::{Value, json};

use crate::app::App;
use crate::ide_pets;
use crate::resident::guard;

#[derive(Subcommand, Debug)]
pub enum PetSub {
    /// Turns the PET on.
    On,
    /// Turns the PET off, and ends its process.
    Off,
    /// Ends the PET's process; it comes again with the next IDE.
    Stop,
    /// How the PET is: on or off, its process, its tray icon, what it shows.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Whether the PET comes when you log in to the desktop.
    Login { how: Login },
    /// The PET's characters.
    List,
    /// Chooses a character by its id ("none": no character).
    Use { id: String },
    /// Brings a character in from a folder or a .capet file.
    Import {
        path: PathBuf,
        /// Without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Takes a character that was brought in away.
    Remove { id: String },
    /// Says what is wrong with a character's folder or .capet file.
    Check { path: PathBuf },
    /// Makes a folder with the beginnings of a character of your own.
    New { folder: PathBuf },
    /// The process that stays (started by the IDE, or at login).
    #[command(hide = true)]
    Stay {
        /// Started by the desktop at login.
        #[arg(long)]
        login: bool,
    },
    /// The PET's card, a window of its own (started by the process that stays).
    #[command(hide = true)]
    Card {
        /// The window that shows one question whole.
        #[arg(long)]
        question: bool,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum Login {
    On,
    Off,
    Status,
}

/// The verbs that are processes with a desktop's loop, run on the program's first thread: their exit code. None: the
/// verb is an ordinary one ([`run`]).
pub fn first_thread(sub: &PetSub) -> Option<i32> {
    match sub {
        PetSub::Stay { login } => Some(match crate::installed::not_inside("a PET that stays") {
            Some(why) => {
                eprintln!("{why}");
                1
            }
            None => crate::resident::stay(*login),
        }),
        PetSub::Card { question } => Some(card(*question)),
        // A question of the process that stays: no session is read for it.
        PetSub::Stop => Some(stop(&crate::app::paths().data)),
        _ => None,
    }
}

#[cfg(feature = "native")]
fn card(question: bool) -> i32 {
    crate::ide_media::native::own_program();
    ca_native::launch_card(question, crate::resident::hints)
}

#[cfg(not(feature = "native"))]
fn card(_question: bool) -> i32 {
    crate::resident::stay(false)
}

/// An ordinary verb: its exit code.
pub fn run(app: &App, sub: &PetSub) -> i32 {
    let folders = ide_pets::folders(&app.paths, app.home.as_deref());
    let done = match sub {
        PetSub::List => {
            print!("{}", list(&folders, &app.settings.ide("pet.character", None)));
            Ok(())
        }
        PetSub::Use { id } => choose(app, &folders, id),
        PetSub::Import { path, yes } => import(&folders, path, *yes),
        PetSub::Remove { id } => ca_pets::remove(&folders, id).map_err(|f| said(&f)).map(|()| {
            println!("{} is taken away.", names::line(id, 64));
        }),
        PetSub::Check { path } => {
            ca_pets::look(&folders, &ide_pets::program(), path).map_err(|f| all(&f)).map(|page| {
                print!("{}", ide_pets::page(&page.report));
                println!("No fault was found.");
            })
        }
        PetSub::New { folder } => ca_pets::example(folder).map(|id| {
            let at = folder.display();
            println!("{at} holds a character to begin with, {id}. Its README.md says what is what.");
            println!("  code-arena pet check {at}");
        }),
        PetSub::On => return on(app),
        PetSub::Off => write(app, ENABLED, &Value::Bool(false)).map(|()| {
            stop(&app.paths.data);
            println!("The PET is off.");
            // Off, nothing of it is started at a login either; `on` brings that back.
            aside(&app.paths.data, OFF);
        }),
        PetSub::Status { json } => return status(app, *json),
        PetSub::Login { how } => {
            // The person's own word on it: what `off` kept in mind for `on` counts no more.
            if !matches!(how, Login::Status) {
                let _ = std::fs::remove_file(app.paths.data.join(OFF));
            }
            return crate::pet_login::command(*how);
        }
        // The first thread's ([`first_thread`]).
        PetSub::Stop | PetSub::Stay { .. } | PetSub::Card { .. } => return 1,
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

const CHARACTER: &str = "pet.character";

/// Every fault on a line of its own.
fn all(faults: &[Fault]) -> String {
    faults.iter().map(|f| names::line(&said(f), 500)).collect::<Vec<_>>().join("\n")
}

/// The characters, the one chosen marked.
fn list(folders: &Folders, chosen: &Value) -> String {
    let found = ca_pets::find(folders);
    let first = found.first().map(|f| f.id.clone()).unwrap_or_default();
    let chosen = chosen.as_str().filter(|c| !c.is_empty()).unwrap_or(&first);
    let mut out = String::new();
    for f in &found {
        let text = |k: &str| names::line(f.item[k].as_str().unwrap_or_default(), 300);
        let mark = if f.id == chosen && f.item["error"].is_null() { '*' } else { ' ' };
        out += &format!("{mark} {:<16} {} {}, {}", f.id, text("name"), text("version"), ide_pets::place(f.from));
        match f.item["error"].as_str() {
            Some(e) => out += &format!(": cannot be used. {}", names::line(e, 500)),
            None if f.new => out += ": look at it first (code-arena pet import FOLDER)",
            None => {}
        }
        out.push('\n');
    }
    if chosen == "none" {
        out += "No character is shown (pet.character is \"none\").\n";
    } else if !found.iter().any(|f| f.id == chosen) {
        out += &format!("The one chosen, {}, is not here: {first} is shown.\n", names::line(chosen, 64));
    }
    out
}

/// Writes the choice in the person's settings; an IDE that is open takes it from there.
fn choose(app: &App, folders: &Folders, id: &str) -> Result<(), String> {
    if id != "none" {
        let found = ca_pets::find(folders);
        let shown = names::line(id, 64);
        let Some(f) = found.iter().find(|f| f.id == id && f.item["error"].is_null()) else {
            let why = found.iter().find(|f| f.id == id).and_then(|f| f.item["error"].as_str());
            return Err(why.map_or_else(
                || format!("There is no character {shown}: code-arena pet list says which there are."),
                |e| names::line(e, 500),
            ));
        };
        if let Some(at) = f.at.as_deref().filter(|_| f.new) {
            let at = names::line(&at.display().to_string(), 500);
            return Err(format!("{shown} is new here. Look at what it holds first: code-arena pet import {at}"));
        }
    }
    write(app, CHARACTER, &Value::from(id))?;
    match id {
        "none" => println!("No character is shown from now on."),
        id => println!("{id} is the PET's character from now on."),
    }
    Ok(())
}

/// Keeps a setting in the person's own file.
fn write(app: &App, key: &str, value: &Value) -> Result<(), String> {
    if let Some(why) = crate::edition::setting_locked(app.edition(), key).or_else(|| app.settings.managed_lock(key)) {
        return Err(why);
    }
    let file = app.paths.config.join("settings.json");
    ca_settings::settings::keep(&file, key, value).map_err(|e| format!("{}: {e}", file.display()))
}

/// How long the process that stays has to end, or to come.
const SOON: Duration = Duration::from_secs(12);

/// Turned on, and shown: by an IDE that is open or by the process that stays.
fn on(app: &App) -> i32 {
    if let Err(e) = write(app, ENABLED, &Value::Bool(true)) {
        eprintln!("{e}");
        return 1;
    }
    println!("The PET is on.");
    returns(&app.paths.data, OFF);
    if app.settings.ide("pet.background", None) != true {
        println!("It comes with the IDE, and goes with it (pet.background is off).");
        return 0;
    }
    comes(&app.paths.data, true)
}

/// The process that stays shown, or started when there is none.
pub fn comes(data: &Path, quiet: bool) -> i32 {
    if !cfg!(feature = "native") {
        return crate::resident::stay(false);
    }
    if guard::PET.here(data).is_some_and(|t| t.say(guard::Verb::Ping).is_ok()) {
        if !quiet {
            println!("The PET is here already.");
        }
        return 0;
    }
    if let Err(e) = crate::resident::start(&ide_pets::program(), false) {
        eprintln!("The PET could not be started: {e}");
        return 1;
    }
    let until = Instant::now() + SOON;
    while Instant::now() < until {
        if let Some(said) = guard::PET.there(data).and_then(|t| t.say(guard::Verb::Ping).ok()) {
            return match said["why"].as_str() {
                Some(why) => {
                    eprintln!("{why}");
                    1
                }
                None => 0,
            };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("The PET did not come: code-arena.log in {} says more.", data.join("logs").display());
    1
}

/// `code-arena pet`: shown or hidden, by the process that stays, else by the IDE that is open; with neither it comes
/// where it is wanted.
pub fn toggle(app: &App) -> anyhow::Result<i32> {
    let data = &app.paths.data;
    if guard::PET.here(data).is_some_and(|t| t.say(guard::Verb::Pet).is_ok()) {
        return Ok(0);
    }
    let wanted = app.settings.ide("pet.enabled", None) == true
        && app.settings.ide("pet.background", None) == true
        && cfg!(feature = "native");
    if wanted && crate::instance::signal(data, crate::instance::Verb::Ping).is_err() {
        return Ok(comes(data, true));
    }
    crate::instance::pet(data)
}

/// That it came at login when the program was taken away: an update by a package manager may be both, a removal and an
/// install.
const CAME: &str = "pet.login";
/// That it came at login when the PET was turned off. Its own mark: an install in between (an update runs one) brings
/// nothing back for a PET that is off.
const OFF: &str = "pet.login-off";

/// The program is taken away: its process ended, its start at login gone.
pub fn leave(data: &Path) {
    stop(data);
    aside(data, CAME);
}

/// Its start at login is taken away, and kept in mind under `mark` for [`returns`].
fn aside(data: &Path, mark: &str) {
    if crate::pet_login::is_on() == Ok(true) && crate::pet_login::set(false).is_ok() {
        println!("The PET no longer comes when you log in.");
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(data.join(mark), "");
    }
}

/// The program is there again: so is its start at login, when [`leave`] took it away.
pub fn back(data: &Path) {
    returns(data, CAME);
}

/// The desktop started the PET at a login and it is off (turned off in the settings, where `off` was not said): its
/// start at login goes as with `off`, so that nothing is started at the next one.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn off_at_login(data: &Path) {
    aside(data, OFF);
}

/// The PET stays again: so does its start at login, when it went because the PET was off.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn on_again(data: &Path) {
    returns(data, OFF);
}

fn returns(data: &Path, mark: &str) {
    if std::fs::remove_file(data.join(mark)).is_ok() && crate::pet_login::set(true).is_ok() {
        println!("The PET comes when you log in, as before.");
    }
}

/// Ends the process that stays, and waits until its program's file is nobody's.
pub fn stop(data: &Path) -> i32 {
    let there = guard::PET.there(data).is_some_and(|t| t.say(guard::Verb::Stop).is_ok());
    if !data.is_dir() {
        return 0;
    }
    match guard::PET.lock(data, if there { SOON } else { Duration::ZERO }) {
        Ok(Some(_)) => 0,
        Ok(None) => {
            eprintln!("The PET's process does not end.");
            1
        }
        Err(e) => {
            eprintln!("{}: {e}", data.display());
            1
        }
    }
}

fn status(app: &App, as_json: bool) -> i32 {
    let on = app.settings.ide("pet.enabled", None) == true;
    let said = guard::PET.there(&app.paths.data).and_then(|t| t.say(guard::Verb::Ping).ok());
    let login = crate::pet_login::is_on();
    if as_json {
        let all = json!({"on": on, "background": app.settings.ide("pet.background", None) == true,
            "login": login.as_ref().ok(), "process": said});
        println!("{all}");
        return 0;
    }
    println!("The PET is {}.", if on { "on" } else { "off: code-arena pet on" });
    match &said {
        None => println!("  process   none"),
        Some(s) => {
            println!("  process   {} (Code Arena {})", s["pid"], names::line(s["version"].as_str().unwrap_or("?"), 40));
            println!("  card      {}", names::line(s["card"].as_str().unwrap_or("?"), 40));
            println!("  tray      {}", if s["tray"] == true { "its icon is shown" } else { "no icon is shown" });
            println!("  state     {}, {} IDE open", names::line(s["state"].as_str().unwrap_or("?"), 40), s["ides"]);
            if let Some(why) = s["why"].as_str() {
                println!("  {}", names::line(why, 300));
            }
        }
    }
    match login {
        Ok(on) => println!("  at login  {}", if on { "yes" } else { "no" }),
        Err(why) => println!("  at login  no. {why}"),
    }
    0
}

const ENABLED: &str = "pet.enabled";

/// Shows a pack's page, asks, and brings it in.
fn import(folders: &Folders, path: &Path, yes: bool) -> Result<(), String> {
    let program = ide_pets::program();
    let page = ca_pets::look(folders, &program, path).map_err(|f| all(&f))?;
    print!("{}", ide_pets::page(&page.report));
    if !yes {
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err("Nothing was brought in: with nobody to ask, --yes says that it may be.".into());
        }
        eprint!("Bring it in? [y/N] ");
        let mut said = String::new();
        std::io::stdin().read_line(&mut said).map_err(|e| e.to_string())?;
        if !matches!(said.trim().to_lowercase().as_str(), "y" | "yes") {
            return Err("Nothing was brought in.".into());
        }
    }
    let id = ca_pets::install(folders, &program, path, &page.sha256).map_err(|f| all(&f))?;
    println!("{id} is here now. To have it: code-arena pet use {id}");
    Ok(())
}
