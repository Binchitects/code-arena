//! The tray's calls to Windows and macOS (`ca-desk` has the interface, and Linux' tray needs none of them), and the
//! words all three have for a menu and what is heard from it.
//!
//! Both were written without a desktop of theirs to look at. Each system's tray is one line of `default` in this
//! crate's `Cargo.toml` (`tray-linux`, `tray-macos`, `tray-windows`). With that line gone [`HERE`] is false there, and
//! macOS' or Windows' part is not compiled at all, nor what it alone needs: a part that does not hold on a real machine,
//! or does not even build there, is taken out by that one line, and `none` stands in for it.

#[cfg(all(target_os = "macos", feature = "tray-macos"))]
mod macos;
// Compiled for the tests everywhere, so that what stands in for a part is known to build before it is needed.
#[cfg(any(test, not(any(all(target_os = "macos", feature = "tray-macos"), all(windows, feature = "tray-windows")))))]
#[cfg_attr(test, allow(dead_code))]
mod none;
#[cfg(all(windows, feature = "tray-windows"))]
mod windows;

#[cfg(all(target_os = "macos", feature = "tray-macos"))]
pub use macos::{Icon, leave, ready, run};
#[cfg(not(any(all(target_os = "macos", feature = "tray-macos"), all(windows, feature = "tray-windows"))))]
pub use none::{Icon, leave, ready, run};
#[cfg(all(windows, feature = "tray-windows"))]
pub use windows::Icon;

/// Whether this system's tray is used: its line in `Cargo.toml` is there.
pub const HERE: bool = cfg!(any(
    all(target_os = "linux", feature = "tray-linux"),
    all(target_os = "macos", feature = "tray-macos"),
    all(windows, feature = "tray-windows"),
));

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
    /// The icon itself was pressed. Not every desktop says so: macOS and Ubuntu's GNOME open the menu instead.
    Pressed,
    /// This row of the menu.
    Chosen(String),
    /// The icon is seen now, or no longer (a desktop's tray may come and go).
    Seen(bool),
    /// The desktop is asked for no icon any more, and nothing is heard after this (Linux: the session's bus went, and
    /// went again and again).
    Over,
}

/// Where what is heard goes: called on the tray's own thread, it must come back at once.
pub type Ear = std::sync::Arc<dyn Fn(Heard) + Send + Sync>;

/// One picture, as wide as it is high.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub px: u32,
    /// On Windows its points, red, green, blue and alpha, from the top left on; on macOS a PNG file.
    pub bytes: Vec<u8>,
}

/// All that is shown: the icon in its sizes (macOS takes the first), the words over it, its menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub pictures: Vec<Picture>,
    pub words: String,
    pub items: Vec<Item>,
}

/// The words as Windows takes them: 127 units at most and a zero, no character cut in two.
#[cfg(any(all(windows, feature = "tray-windows"), test))]
fn tip(words: &str) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut at = 0;
    for c in words.chars() {
        let mut two = [0u16; 2];
        let units = c.encode_utf16(&mut two);
        if at + units.len() > 127 {
            break;
        }
        out[at..at + units.len()].copy_from_slice(units);
        at += units.len();
    }
    out
}

/// A row's text as Windows' menus take it: `&` underlines the next letter there, and a tab begins a second column.
#[cfg(any(all(windows, feature = "tray-windows"), test))]
fn label(text: &str) -> Vec<u16> {
    text.replace('&', "&&").replace(['\t', '\0'], " ").encode_utf16().chain([0]).collect()
}

/// The picture to take for `want` points: the smallest that is no smaller, else the largest.
#[cfg(any(all(windows, feature = "tray-windows"), test))]
fn nearest(pictures: &[Picture], want: u32) -> Option<&Picture> {
    let large_enough = pictures.iter().filter(|p| p.px >= want).min_by_key(|p| p.px);
    large_enough.or_else(|| pictures.iter().max_by_key(|p| p.px)).filter(|p| {
        let side = p.px as usize;
        side > 0 && p.bytes.len() == side * side * 4
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_that_is_taken_out_makes_no_icon_and_has_no_loop() {
        let icon = none::Icon::new(Shown::default(), std::sync::Arc::new(|_| {}));
        assert!(icon.is_err_and(|why| why.contains("no tray")));
        // `ca_desk::main` runs the desktop's loop only where it is ready for it.
        assert!(!none::ready());
        none::run();
        none::leave();
    }

    #[test]
    fn words_too_long_for_windows_are_cut_between_characters() {
        let short = tip("Code Arena");
        assert_eq!(String::from_utf16_lossy(&short[..10]), "Code Arena");
        assert_eq!(short[10], 0);
        // 126 units, then a character of two: it does not fit with the zero after it.
        let long = tip(&format!("{}🍎🍎", "x".repeat(126)));
        assert_eq!(long[125], u16::from(b'x'));
        assert_eq!(long[126], 0);
        assert_eq!(long[127], 0);
    }

    #[test]
    fn a_rows_text_is_shown_as_it_is() {
        let text = |s: &str| String::from_utf16_lossy(&label(s));
        assert_eq!(text("this & that"), "this && that\0");
        assert_eq!(text("a\tb"), "a b\0");
    }

    #[test]
    fn the_picture_is_the_next_larger_or_the_largest() {
        let of = |px: u32| Picture { px, bytes: vec![0; (px * px * 4) as usize] };
        let have = [of(32), of(16), of(24)];
        assert_eq!(nearest(&have, 16).map(|p| p.px), Some(16));
        assert_eq!(nearest(&have, 20).map(|p| p.px), Some(24));
        assert_eq!(nearest(&have, 64).map(|p| p.px), Some(32));
        assert_eq!(nearest(&[], 16), None);
        // One whose points are not all there is none: Windows would read past its end.
        assert_eq!(nearest(&[Picture { px: 16, bytes: vec![0; 10] }], 16), None);
    }
}
