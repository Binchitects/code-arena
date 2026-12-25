//! How the card and the question's window are started on this desktop.
//!
//! On Wayland no program may put its window in a place or keep it above others, so the card is an X11 window there
//! (XWayland's) where that answers. X11 lets every program of the person's press keys in it, and so the question's
//! window is one of Wayland's own, where there is one.

use std::path::Path;
use std::process::Command;

/// The card's process, and whether its window is one of X11's.
pub fn card(program: &Path) -> Result<(Command, bool), String> {
    let mut c = Command::new(program);
    c.args(["pet", "card"]);
    // The tests' own, which has no window.
    if cfg!(debug_assertions)
        && let Some(stand_in) = std::env::var_os("CODE_ARENA_PET_CARD")
    {
        let x11 = std::env::var_os("CODE_ARENA_PET_X11").is_some();
        return Ok((Command::new(stand_in), x11));
    }
    #[cfg(target_os = "linux")]
    {
        const SCALE: &str = "WINIT_X11_SCALE_FACTOR";
        if let Some(scale) = x11() {
            c.env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET");
            // The window library reads the desktop's scale by a misspelt name (`Xfi.dpi`), and finds none.
            if let Some(scale) = scale.filter(|_| std::env::var_os(SCALE).is_none()) {
                c.env(SCALE, scale.to_string());
            }
            return Ok((c, true));
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
            return Err("The card cannot be shown: there is no desktop here to show it on.".into());
        }
    }
    Ok((c, false))
}

/// The process of the window that shows one question.
pub fn question(program: &Path) -> Command {
    if cfg!(debug_assertions)
        && let Some(stand_in) = std::env::var_os("CODE_ARENA_PET_QUESTION")
    {
        return Command::new(stand_in);
    }
    let mut c = Command::new(program);
    c.args(["pet", "card", "--question"]);
    c
}

/// Whether this desktop is Wayland's, which lets no program bring a minimized window back.
pub fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
}

/// What is written on the card's window before it is shown (`ca_native::launch_card`): above the others, on every
/// workspace, in no task bar and no pager, and without the keys as it comes. Only X11 has these; elsewhere the number
/// is not looked at.
pub fn hints(window: u64) {
    #[cfg(target_os = "linux")]
    if !wayland()
        && let Err(e) = write_hints(window)
    {
        eprintln!("the card's window has not all it asks for: {e}");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = window;
}

#[cfg(target_os = "linux")]
fn write_hints(window: u64) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    let window = u32::try_from(window)?;
    let (display, _) = x11rb::connect(None)?;
    let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(display.intern_atom(false, name.as_bytes())?.reply()?.atom)
    };
    let mut state = Vec::new();
    for name in ["ABOVE", "STICKY", "SKIP_TASKBAR", "SKIP_PAGER"] {
        state.push(atom(&format!("_NET_WM_STATE_{name}"))?);
    }
    display.change_property32(PropMode::REPLACE, window, atom("_NET_WM_STATE")?, AtomEnum::ATOM, &state)?.check()?;
    // The time of the person's last press in it: never, so it does not take the keys.
    let time = atom("_NET_WM_USER_TIME")?;
    display.change_property32(PropMode::REPLACE, window, time, AtomEnum::CARDINAL, &[0])?.check()?;
    Ok(())
}

/// Whether an X11 display answers, and its scale when it says one.
#[cfg(target_os = "linux")]
fn x11() -> Option<Option<f64>> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    std::env::var_os("DISPLAY").filter(|d| !d.is_empty())?;
    let (display, screen) = x11rb::connect(None).ok()?;
    let root = display.setup().roots.get(screen)?.root;
    let said = display
        .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, u32::MAX / 4)
        .ok()
        .and_then(|asked| asked.reply().ok());
    Some(said.and_then(|r| scale(&String::from_utf8_lossy(&r.value))))
}

/// The scale the X resources say (`Xft.dpi`, 96 being 1).
#[cfg(target_os = "linux")]
fn scale(resources: &str) -> Option<f64> {
    let dpi = resources.lines().find_map(|l| l.strip_prefix("Xft.dpi:"))?.trim().parse::<f64>().ok()?;
    (48.0..=960.0).contains(&dpi).then_some(dpi / 96.0)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_what_the_desktop_says_for_x11_programs() {
        assert_eq!(scale("Xcursor.size:\t24\nXft.dpi:\t192\nXft.hinting:\t1\n"), Some(2.0));
        assert_eq!(scale("Xft.dpi: 120"), Some(1.25));
        for no in ["", "Xft.dpi:\tmany", "Xft.dpi: 0", "Xft.dpi: 1e9", "XXft.dpi: 96"] {
            assert_eq!(scale(no), None, "{no}");
        }
    }
}
