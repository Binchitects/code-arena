//! The desktop's tray behind one interface: an icon, its menu, and what the person presses there. It knows no agent,
//! no settings and no protocol of ours, and it has no unsafe code: Windows' and macOS' own calls are
//! `ca_pty::tray`'s.
//!
//! No system has a tray here yet: [`Desk::tray`] says so, and everything else holds.

use std::sync::Arc;
use std::sync::mpsc;

/// The sign on the icon, told by its shape and not by its colour alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sign {
    #[default]
    None,
    /// Something waits for the person's word.
    Asks,
    Working,
    Failed,
}

/// How the icon looks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub sign: Sign,
    /// The words shown over it.
    pub words: String,
}

/// A row of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A line between two groups.
    Line,
    Row {
        /// What [`Heard::Chosen`] says of it.
        id: String,
        text: String,
        /// It can be pressed.
        on: bool,
        /// A row that is on or off, and which.
        ticked: Option<bool>,
    },
}

/// What came from the tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// The icon itself was pressed.
    Pressed,
    /// This row of the menu.
    Chosen(String),
    /// The icon is seen now, or no longer (a desktop's tray may come and go).
    Seen(bool),
}

/// Why there is no tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// This version has none on this system.
    NotHere,
    /// The desktop could not be asked, in words.
    Failed(String),
}

/// The icon in the tray; it goes when this is dropped.
#[derive(Debug)]
pub struct Tray {
    // Made only here, once a system has one.
    _here: (),
}

impl Tray {
    /// Another look, another menu.
    pub fn set(&self, look: Look, items: Vec<Item>) {
        let _ = (look, items);
    }

    /// Whether the desktop shows it. A desktop with no tray is no error: it is shown once one is there.
    pub fn seen(&self) -> bool {
        false
    }
}

/// The desktop's own loop, as the program's threads reach it. It ends with [`Desk::end`], or when no one holds it.
#[derive(Clone, Debug)]
pub struct Desk {
    ends: Arc<mpsc::Sender<i32>>,
}

impl Desk {
    /// An icon with its menu. `heard` is called on a thread of ours and must come back at once.
    pub fn tray(
        &self,
        look: Look,
        items: Vec<Item>,
        heard: impl Fn(Heard) + Send + Sync + 'static,
    ) -> Result<Tray, Why> {
        let _ = (look, items, heard);
        Err(Why::NotHere)
    }

    /// Ends the loop: [`main`] comes back with `code`.
    pub fn end(&self, code: i32) {
        let _ = self.ends.send(code);
    }
}

/// Runs the desktop's loop on this thread, which must be the program's first (macOS takes no other), and `start` on
/// one of its own. Comes back with [`Desk::end`]'s code; 0 when every [`Desk`] is gone, 1 when `start` panicked.
pub fn main(start: impl FnOnce(Desk) + Send + 'static) -> i32 {
    let (ends, ended) = mpsc::channel();
    let started = std::thread::spawn(move || start(Desk { ends: Arc::new(ends) }));
    ended.recv().unwrap_or_else(|_| i32::from(started.join().is_err()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_ends_with_the_code_it_is_given_or_once_nobody_holds_it() {
        assert_eq!(main(|desk| desk.end(3)), 3);
        assert_eq!(main(drop), 0);
        // Held by another thread after `start` came back: it goes on until that one ends it.
        let code = main(|desk| {
            std::thread::spawn(move || desk.end(4));
        });
        assert_eq!(code, 4);
    }

    #[test]
    fn a_system_with_no_tray_yet_says_so() {
        let code = main(|desk| {
            let tray = desk.tray(Look::default(), vec![Item::Line], |_| {});
            desk.end(i32::from(!matches!(tray, Err(Why::NotHere))));
        });
        assert_eq!(code, 0);
    }
}
