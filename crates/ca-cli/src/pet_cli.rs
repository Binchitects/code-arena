//! `code-arena pet ...`: the PET's words on the command line. `code-arena pet` alone is `instance::pet`, as it always
//! was. The others are named here and hidden until they do something: each says so and ends with 2.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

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
    #[command(hide = true)]
    List,
    /// Chooses a character by its id.
    #[command(hide = true)]
    Use { id: String },
    /// Brings a character in from a folder or a .capet file.
    #[command(hide = true)]
    Import {
        path: PathBuf,
        /// Without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Takes a character that was brought in away.
    #[command(hide = true)]
    Remove { id: String },
    /// Says what is wrong with a character's folder or .capet file.
    #[command(hide = true)]
    Check { path: PathBuf },
    /// Makes a folder with the beginnings of a character of your own.
    #[command(hide = true)]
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
    matches!(sub, PetSub::Stay { .. } | PetSub::Card).then(|| run(sub))
}

/// An ordinary verb: its exit code.
pub fn run(_sub: &PetSub) -> i32 {
    eprintln!("{NOT_YET}");
    2
}
