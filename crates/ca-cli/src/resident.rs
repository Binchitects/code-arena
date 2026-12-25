//! The PET's process that stays (`code-arena pet stay`): one for a person, with an icon in the tray, which goes on
//! when the IDE closes. It draws nothing and holds no session: at rest it waits on its sockets and has no timer.
//!
//! - The IDEs that are open join it (`resident/join.rs` is their side, `ides.rs` what is said) and say how their work
//!   stands; the most urgent of them all is on the icon and on the card.
//! - The card, the character's window, is a process of its own (`code-arena pet card`): it is there while it is shown,
//!   and for [`Waits::card`] after it was hidden. It speaks the IDE's own messages; what needs no session is answered
//!   here (`page.rs`), its questions and tasks go to the PET's own driver.
//! - That driver (`code-arena ide --stdio --client pet`) is there for a question or a task alone and ends
//!   [`Waits::driver`] after. It takes the kinds [`crate::remote_face::for_pet`] lists, whatever is sent.
//! - On an X11 card (also under XWayland) other programs of the person's can press keys: an answer that comes from it
//!   is dropped, and a question is shown whole in a window of its own (`pet card --question`), which only a pointer
//!   presses.
//!
//! It ends by the PET's Quit, by `code-arena pet stop`, when the PET or `pet.background` is turned off, and when it
//! has neither an icon nor a card. A tray that goes (a screen that is locked turns some desktops' off) ends nothing.

#[cfg_attr(not(feature = "native"), allow(dead_code))]
mod children;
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

use std::path::Path;
use std::process::Command;

/// The process that stays, started on its own: it outlives this one.
pub fn start(program: &Path, login: bool) -> std::io::Result<()> {
    let mut c = Command::new(program);
    c.args(["pet", "stay"]).args(login.then_some("--login"));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    children::quiet(&mut c);
    let mut child = c.spawn()?;
    // Reaped when it ends before this process does.
    std::thread::spawn(move || child.wait());
    Ok(())
}
