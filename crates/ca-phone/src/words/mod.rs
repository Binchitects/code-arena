//! Every sentence the app says, from the kinds of the errors and never from their texts: those tell a person to run a
//! command, which nobody can do on a phone. A file a lane; this one has what all of them say.

pub mod arena;
pub mod line;
pub mod lists;

/// What a button says that the app has no code for yet. None of these is in a version that is given out.
pub const NOT_YET: &str = "This is not there yet in this version of the app.";
pub const FAULT: &str = "The app had a fault and started once more. What you wrote is kept.";
pub const DOWN: &str = "The app had a fault again and stopped. Press Start again; what you wrote is kept.";
pub const TOO_LONG: &str = "That was too long for the app, and nothing of it was sent.";
pub const NOT_KEPT: &str = "This phone could not write to its storage. Is it full?";
