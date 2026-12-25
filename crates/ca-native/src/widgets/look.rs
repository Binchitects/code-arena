//! The window's look, in one place: the radii, the control heights, the focus ring, the lifts (shadows) and the
//! pressed state that every shared part takes from here, so a change of look is a change of this file. The colours still come from the theme (`colors.rs`,
//! VS Code's colour ids): nothing here names a colour of its own, it only derives from the theme's.
//!
//! The page in a browser takes the same scale from `web/src/generated/look.css`, which a test writes from here
//! (`page_lists.rs`).

// The scale is whole here; a view takes a token as it is moved onto it.
#![allow(dead_code)]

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

/// A small control inside another (a search box's options, a chip's cross).
pub const H_SM: f64 = 20.0;
/// A toolbar's control: an action, a picker's pill, a footer's button.
pub const H_MD: f64 = 24.0;
/// A button with words, and a one-line text box.
pub const H_LG: f64 = 28.0;
/// A row of a tree or a list.
pub const ROW: f64 = 22.0;
/// A row of a menu or a picker.
pub const ROW_MENU: f64 = 26.0;

/// The chat's column: its thread's text, the bars over its box and the box are this wide at most, centred in a wider
/// panel.
pub const COLUMN: f64 = 720.0;

/// The space between parts that belong together, between controls, and between groups of them.
pub const GAP_SM: f64 = 4.0;
pub const GAP: f64 = 8.0;
pub const GAP_LG: f64 = 12.0;
/// The space at either side of a button's words.
pub const PAD_BUTTON: f64 = 14.0;

/// Text sizes: small capitals and badges, secondary text, the window's text, a dialog's or a panel's title.
pub const TEXT_XS: f32 = 11.0;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT: f32 = 13.0;
pub const TEXT_LG: f32 = 15.0;

/// An icon in a control.
pub const ICON: f32 = 16.0;
/// How far a disabled glyph is mixed into its background.
pub const DISABLED: f64 = 0.6;

/// The focus ring's width, and with `codeArena.accessibility.focusRings` "strong".
pub const RING: f64 = 1.0;
pub const RING_STRONG: f64 = 2.0;

/// The focus ring of a control: an outline in the theme's `focusBorder`, drawn only when the keys brought the focus
/// there. The control is made with `widgets::pressable`, or is `keyboard_navigable`, and has the radius it is
/// drawn with: the outline follows it. A parent that clips needs 2 px of room round the control.
pub fn focus_ring(s: Style, c: &Colors) -> Style {
    let width = c.ring;
    s.outline_color(c.focus).focus_visible(move |s| s.outline(width))
}

/// A quiet row of the chat that opens or does something (a step's calls, its thinking, 'N earlier blocks · Show'): one
/// `ROW` high, its words small in the secondary colour, a background only under the pointer, and the focus ring.
pub fn quiet_row(s: Style, c: &Colors) -> Style {
    let hover = c.list_hover;
    let s = s
        .items_center()
        .height(ROW)
        .padding_horiz(GAP_SM)
        .border_radius(R_SM)
        .font_size(TEXT_SM)
        .color(c.desc)
        .cursor(floem::style::CursorStyle::Pointer)
        .selectable(false)
        .hover(move |s| s.background(hover));
    focus_ring(s, c)
}

/// The ring of a control filled with the accent (the primary button), where `focusBorder` would not show: the
/// window's text colour, 2 px.
pub fn focus_ring_on_accent(s: Style, c: &Colors) -> Style {
    s.outline_color(c.fg).focus_visible(|s| s.outline(RING_STRONG))
}

/// What a modal question dims the window with.
pub fn scrim() -> Color {
    Color::rgba8(0, 0, 0, 0x4D)
}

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

    // The radii and the heights grow with the part: checked as the code is compiled.
    const _: () = assert!(R_SM < R_MD && R_MD < R_LG && R_LG < R_XL);
    const _: () = assert!(H_SM < H_MD && H_MD < H_LG && RING < RING_STRONG);
}
