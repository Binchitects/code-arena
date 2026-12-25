//! The desktop's tray behind one interface: an icon, its menu, and what the person presses there. It knows no agent,
//! no settings and no protocol of ours, and it has no unsafe code: Windows' and macOS' own calls are
//! `ca_pty::tray`'s, and Linux' tray is spoken to over the session bus, by hand.
//!
//! Each system's part is taken out by its line in `ca_pty::tray::HERE`; [`Desk::tray`] then says [`Why::NotHere`]
//! and everything else holds. The parts for Windows and macOS were written without a desktop of theirs to look at.

use std::sync::Arc;
use std::sync::mpsc;

pub use ca_pty::tray::{Heard, Item};

#[cfg(target_os = "linux")]
mod bus;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod item;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod menu;
pub mod pet;
#[cfg(any(target_os = "linux", windows, target_os = "macos", test))]
mod picture;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod wire;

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
    /// The words shown over it, and read out for it.
    pub words: String,
}

/// Why there is no tray.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// This version has none on this system.
    NotHere,
    /// The desktop could not be asked, in words.
    Failed(String),
}

#[cfg(target_os = "linux")]
use linux::Icon;

/// The icon as Windows and macOS take it: whole each time.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Debug)]
struct Icon(ca_pty::tray::Icon);

#[cfg(any(windows, target_os = "macos"))]
impl Icon {
    fn new(look: Look, items: Vec<Item>, heard: ca_pty::tray::Ear) -> Result<Icon, String> {
        ca_pty::tray::Icon::new(shown(look, items), heard).map(Icon)
    }

    fn set(&self, look: Look, items: Vec<Item>) {
        self.0.set(shown(look, items));
    }

    fn seen(&self) -> bool {
        self.0.seen()
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn shown(look: Look, items: Vec<Item>) -> ca_pty::tray::Shown {
    use ca_pty::tray::Picture;
    #[cfg(windows)]
    let pictures = picture::points(look.sign, &[16, 20, 24, 32, 40, 48, 64])
        .into_iter()
        .map(|(px, bytes)| Picture { px, bytes })
        .collect();
    // Twice the 18 points it is shown at, as the finer screens have them.
    #[cfg(target_os = "macos")]
    let pictures = picture::plain(look.sign, 36).map(|bytes| Picture { px: 36, bytes }).into_iter().collect();
    ca_pty::tray::Shown { pictures, words: look.words, items }
}

/// Nothing is ever made of it: [`Desk::tray`] says that there is none.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
#[derive(Debug)]
struct Icon;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl Icon {
    fn new(_: Look, _: Vec<Item>, _: ca_pty::tray::Ear) -> Result<Icon, String> {
        Err("no tray here".into())
    }

    fn set(&self, _: Look, _: Vec<Item>) {}

    fn seen(&self) -> bool {
        false
    }
}

/// The icon in the tray; it goes when this is dropped.
#[derive(Debug)]
pub struct Tray {
    icon: Icon,
    /// What was asked for last, so that the same again costs nothing.
    last: std::sync::Mutex<(Look, Vec<Item>)>,
}

impl Tray {
    /// Another look, another menu. Comes back at once, and the same as before does nothing.
    pub fn set(&self, look: Look, items: Vec<Item>) {
        let new = clean(look, items);
        let mut last = self.last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if *last != new {
            *last = new.clone();
            self.icon.set(new.0, new.1);
        }
    }

    /// Whether the desktop shows it. A desktop with no tray is no error: it is shown once one is there.
    pub fn seen(&self) -> bool {
        self.icon.seen()
    }
}

/// The longest row and the longest words over the icon, in characters.
const LONGEST: usize = 100;

fn clean(mut look: Look, mut items: Vec<Item>) -> (Look, Vec<Item>) {
    look.words = one_line(&look.words);
    for item in &mut items {
        if let Item::Row { text, .. } = item {
            *text = one_line(text);
        }
    }
    (look, items)
}

/// One line without the characters that are not shown: a folder's name may hold a line's end, or one that turns the
/// direction of all that follows, and make a row read as another.
fn one_line(text: &str) -> String {
    let turns =
        |c: char| matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    // Unicode's own two ends of a line are no control characters by its tables, and break a row all the same.
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let shown: String = text.chars().filter(|c| !turns(*c)).map(|c| if breaks(c) { ' ' } else { c }).collect();
    match shown.char_indices().nth(LONGEST) {
        Some((end, _)) => {
            let cut: String = shown[..end].chars().take(LONGEST - 1).collect();
            format!("{cut}…")
        }
        None => shown,
    }
}

/// The desktop's own loop, as the program's threads reach it. It ends with [`Desk::end`], or when no one holds it.
#[derive(Clone, Debug)]
pub struct Desk {
    ends: Arc<mpsc::Sender<i32>>,
}

impl Desk {
    /// An icon with its menu. `heard` is called on a thread of ours and must come back at once.
    ///
    /// The icon is seen when [`Heard::Seen`] says so, which may be at once, in seconds (a desktop still starting) or
    /// never (one with no tray). Any program of the same person can press a row: none may stand for a yes to a
    /// question.
    pub fn tray(
        &self,
        look: Look,
        items: Vec<Item>,
        heard: impl Fn(Heard) + Send + Sync + 'static,
    ) -> Result<Tray, Why> {
        if !ca_pty::tray::HERE {
            return Err(Why::NotHere);
        }
        let (look, items) = clean(look, items);
        let icon = Icon::new(look.clone(), items.clone(), Arc::new(heard)).map_err(Why::Failed)?;
        Ok(Tray { icon, last: std::sync::Mutex::new((look, items)) })
    }

    /// Ends the loop: [`main`] comes back with `code`.
    pub fn end(&self, code: i32) {
        let _ = self.ends.send(code);
    }
}

/// Whether this desktop shows a tray's icons now, without showing one: for a page of settings that says so. It may
/// take some seconds where the desktop does not answer.
pub fn shows_trays() -> bool {
    #[cfg(target_os = "linux")]
    return ca_pty::tray::HERE && linux::host();
    #[cfg(not(target_os = "linux"))]
    ca_pty::tray::HERE
}

/// Runs the desktop's loop on this thread, which must be the program's first (macOS takes no other), and `start` on
/// one of its own. Comes back with [`Desk::end`]'s code; 0 when every [`Desk`] is gone, 1 when `start` panicked.
///
/// On macOS a program whose first thread this is has no picture in the Dock from here on.
pub fn main(start: impl FnOnce(Desk) + Send + 'static) -> i32 {
    #[cfg(target_os = "macos")]
    if ca_pty::tray::HERE && ca_pty::tray::ready() {
        let waits = std::thread::spawn(move || {
            let code = wait(start);
            ca_pty::tray::leave();
            code
        });
        ca_pty::tray::run();
        return waits.join().unwrap_or(1);
    }
    wait(start)
}

fn wait(start: impl FnOnce(Desk) + Send + 'static) -> i32 {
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
    fn a_text_is_one_line_that_reads_as_it_is() {
        assert_eq!(one_line("a\nb\u{202e}c\u{0}"), "a bc ");
        assert_eq!(one_line("yes\u{2028}Quit\u{2029}no\u{61c}"), "yes Quit no");
        assert_eq!(one_line("پروژه · arena"), "پروژه · arena");
        assert_eq!(one_line(&"x".repeat(100)).chars().count(), 100);
        let cut = one_line(&"ن".repeat(101));
        assert!(cut.chars().count() == 100 && cut.ends_with('…'));
    }
}
