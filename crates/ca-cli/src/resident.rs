//! The PET's process that stays (`code-arena pet stay`): one for a person, with an icon in the tray, which goes on
//! when the IDE closes. It draws nothing and holds no session: at rest it waits on its sockets, and wakes once an hour to see whether the day's update is due (`update.auto`).
//!
//! - The IDEs that are open join it (`resident/join.rs` is their side, `ides.rs` what is said) and say how their work
//!   stands; the most urgent of them all is on the icon and on the card.
//! - The card, the character's window, is a process of its own (`code-arena pet card`): it is there while it is shown,
//!   and for [`Waits::card`] after it was hidden. It speaks the IDE's own messages; what needs no session is answered
//!   here (`page.rs`), its questions and tasks go to the PET's own driver.
//! - That driver (`code-arena ide --stdio --client pet`) is there for a question or a task alone and ends
//!   [`Waits::driver`] after. It takes the kinds [`crate::remote_face::for_pet`] lists, whatever is sent.
//! - No answer to a question is taken from the card, on any system: a question is shown whole in a window of its own
//!   (`pet card --question`). On X11, where other programs of the person's can press keys, only a pointer presses that.
//! - It tells the reminders that come due, on the desktop and on the card, whether an IDE is open or not
//!   (`ide_helper/reminders.rs` sees to it that each is told once). At rest it sleeps until the next one, and without
//!   end where none waits.
//!
//! It ends by the PET's Quit, by `code-arena pet stop`, when the PET or `pet.background` is turned off, and when it
//! has neither an icon nor a card. A tray that goes (a screen that is locked turns some desktops' off) ends nothing.

#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub mod children;
#[cfg(feature = "native")]
mod desk;
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub mod guard;
#[cfg_attr(not(feature = "native"), allow(dead_code))]
mod ides;
#[cfg(feature = "native")]
pub mod join;
#[cfg(feature = "native")]
mod page;
#[cfg(feature = "native")]
mod stay;

pub use children::{quiet, stays};
#[cfg(feature = "native")]
pub use desk::hints;
#[cfg(feature = "native")]
pub use stay::{stay, wanted};

/// The process that stays needs the parts of a build with its own window.
#[cfg(not(feature = "native"))]
pub fn stay(_login: bool) -> i32 {
    eprintln!("This Code Arena was built without its window, and so without the PET.");
    1
}

use std::path::{Path, PathBuf};
use std::process::Command;

/// The PET's own folder: its tasks work there when no other is meant, and the quick chat's talks are kept under its
/// name. Beside Code Arena's data, never inside: what holds the folder a session works in is not hidden from its
/// commands (`Sandbox::new`), and the data is.
pub fn own_folder(data: &Path) -> PathBuf {
    data.with_file_name("code-arena-pet")
}

/// A reminder was kept or taken away: the process that stays reads them again, when there is one.
pub fn ring(data: &Path) {
    if let Some(there) = guard::PET.there(data) {
        let _ = there.say(guard::Verb::Ping);
    }
}

/// The process that stays, started on its own: it outlives this one.
pub fn start(program: &Path, login: bool) -> std::io::Result<()> {
    if let Some(why) = crate::installed::not_inside("a PET that stays") {
        return Err(std::io::Error::other(why));
    }
    let mut c = Command::new(program);
    c.args(["pet", "stay"]).args(login.then_some("--login"));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    children::stays(&mut c);
    let mut child = c.spawn()?;
    // Reaped when it ends before this process does.
    std::thread::spawn(move || child.wait());
    Ok(())
}
