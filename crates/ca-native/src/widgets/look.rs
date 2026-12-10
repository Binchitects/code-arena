//! The window's look, in one place: the radii, the lifts (shadows) and the pressed state that every shared part
//! takes from here, so a change of look is a change of this file. The colours still come from the theme (`colors.rs`,
//! VS Code's colour ids): nothing here names a colour of its own, it only derives from the theme's.
//!
//! The web page's design layer (`web/src/style.css`) uses the same scale, so the two windows look alike.

use floem::peniko::Color;
use floem::style::Style;

use crate::colors::Colors;

/// A small control's corner: a toggle, a menu row, a tab's close button.
pub const R_SM: f64 = 4.0;
/// A control's corner: an action, a button, an input.
pub const R_MD: f64 = 6.0;
/// A card's, a menu's, a tooltip's.
pub const R_LG: f64 = 8.0;
/// A floating panel's: the quick pick, a dialog, a toast.
pub const R_XL: f64 = 12.0;

/// How high a part floats over the window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lift {
    /// A tooltip.
    Low,
    /// A menu, a toast.
    Menu,
    /// The quick pick, a dialog.
    Panel,
}

/// A part lifted: a soft shadow below it (blur, spread and drop by how high it floats), in the theme's `widget.shadow`.
pub fn lift(s: Style, c: &Colors, how: Lift) -> Style {
    let (blur, spread, drop) = match how {
        Lift::Low => (8.0, 0.0, 2.0),
        Lift::Menu => (16.0, 0.0, 4.0),
        Lift::Panel => (28.0, 1.0, 8.0),
    };
    s.box_shadow_blur(blur)
        .box_shadow_spread(spread)
        .box_shadow_h_offset(0.0)
        .box_shadow_v_offset(drop)
        .box_shadow_color(c.shadow)
}

/// The background of a control while it is pressed: the hover's own colour, firmer.
pub fn pressed(hover: Color) -> Color {
    Color::rgba8(hover.r, hover.g, hover.b, firmer(hover.a))
}

/// An alpha raised by about 60 %, up to opaque: a hover's translucent grey one step darker.
fn firmer(a: u8) -> u8 {
    (u16::from(a) * 8 / 5).min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pressed_control_is_firmer_than_a_hovered_one() {
        assert_eq!(firmer(0x50), 0x80);
        assert_eq!(firmer(200), 255);
        assert_eq!(firmer(0), 0);
        let p = pressed(Color::rgba8(90, 93, 94, 0x50));
        assert_eq!((p.r, p.g, p.b, p.a), (90, 93, 94, 0x80));
    }

    // The radii grow with the part: checked as the code is compiled.
    const _: () = assert!(R_SM < R_MD && R_MD < R_LG && R_LG < R_XL);
}
