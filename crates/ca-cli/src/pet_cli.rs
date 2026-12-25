//! `code-arena pet ...`: the PET's words on the command line. `code-arena pet` alone is `instance::pet`, as it always
//! was. Those hidden do nothing yet: each says so and ends with 2.

use std::path::{Path, PathBuf};

use ca_pets::{Fault, Folders, names, said};
use clap::{Subcommand, ValueEnum};
use serde_json::Value;

use crate::app::App;
use crate::ide_pets;

#[derive(Subcommand, Debug)]
pub enum PetSub {
    /// Turns the PET on.
    #[command(hide = true)]
    On,
    /// Turns the PET off, and ends its process.
    #[command(hide = true)]
    Off,
    /// Ends the PET's process; it comes again with the next IDE.
    #[command(hide = true)]
    Stop,
    /// How the PET is: on or off, its process, its tray icon, what it shows.
    #[command(hide = true)]
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Whether the PET comes when you log in to the desktop.
    #[command(hide = true)]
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
    Card,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub enum Login {
    On,
    Off,
    Status,
}

const NOT_YET: &str = "This version of Code Arena cannot do that yet: only code-arena pet itself, which shows or \
                       hides the PET of the IDE open now.";

/// The verbs that are processes with a desktop's loop, run on the program's first thread: their exit code. None: the
/// verb is an ordinary one ([`run`]).
pub fn first_thread(sub: &PetSub) -> Option<i32> {
    matches!(sub, PetSub::Stay { .. } | PetSub::Card).then(not_yet)
}

fn not_yet() -> i32 {
    eprintln!("{NOT_YET}");
    2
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
        _ => return not_yet(),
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
    if let Some(why) =
        crate::edition::setting_locked(app.edition(), CHARACTER).or_else(|| app.settings.managed_lock(CHARACTER))
    {
        return Err(why);
    }
    let file = app.paths.config.join("settings.json");
    ca_settings::settings::keep(&file, CHARACTER, &Value::from(id)).map_err(|e| format!("{}: {e}", file.display()))?;
    match id {
        "none" => println!("No character is shown from now on."),
        id => println!("{id} is the PET's character from now on."),
    }
    Ok(())
}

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
