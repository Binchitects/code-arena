//! What every window of the app is to the desktop: its icon and its application id. And the same mark drawn inside
//! the window (the title bar, the empty editor).

use std::sync::LazyLock;

use floem::views::Decorators;
use floem::window::{Icon, WindowConfig};

/// Wayland's app_id and X11's WM_CLASS: the name of the desktop entry `code-arena` installs (`code-arena.desktop`).
pub const APP_ID: &str = "code-arena";

const PNG: &[u8] = include_bytes!("../../../assets/icon/code-arena-256.png");

/// The icon, decoded once, by the first window made.
static ICON: LazyLock<Option<Icon>> = LazyLock::new(|| {
    let (rgba, width, height) = decoded()?;
    Icon::from_rgba(rgba, width, height).ok()
});

fn decoded() -> Option<(Vec<u8>, u32, u32)> {
    let picture = image::load_from_memory_with_format(PNG, image::ImageFormat::Png).ok()?.into_rgba8();
    let (width, height) = picture.dimensions();
    Some((picture.into_raw(), width, height))
}

/// A window's config with the app's icon and id: every window is made through this.
pub fn branded(config: WindowConfig) -> WindowConfig {
    let config = config.app_id(APP_ID).dock_icon(PNG);
    match ICON.clone() {
        Some(icon) => config.window_icon(icon),
        None => config,
    }
}

/// The mark's size in the title bar, and over the empty editor's heading.
pub const MARK_SMALL: u32 = 18;
pub const MARK_LARGE: u32 = 64;

/// The mark scaled once to twice each size it is drawn at, so the renderer never shrinks it by much.
static SMALL: LazyLock<Vec<u8>> = LazyLock::new(|| scaled(MARK_SMALL * 2));
static LARGE: LazyLock<Vec<u8>> = LazyLock::new(|| scaled(MARK_LARGE * 2));

/// The mark as a PNG `px` wide and high; empty (nothing drawn) if the icon cannot be read.
fn scaled(px: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    if let Ok(picture) = image::load_from_memory_with_format(PNG, image::ImageFormat::Png) {
        let small = picture.resize_exact(px, px, image::imageops::FilterType::Lanczos3);
        if small.write_to(&mut out, image::ImageFormat::Png).is_err() {
            return Vec::new();
        }
    }
    out.into_inner()
}

/// Code Arena's mark in the window, `MARK_SMALL` or `MARK_LARGE` wide.
pub fn mark(size: u32) -> impl floem::IntoView {
    let bytes: &'static [u8] = if size <= MARK_SMALL { &SMALL } else { &LARGE };
    let side = f64::from(size);
    floem::views::img(move || bytes.to_vec()).style(move |s| s.width(side).height(side).flex_shrink(0.0_f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_has_the_apps_icon_and_id() {
        let (rgba, width, height) = decoded().expect("the icon decodes");
        assert_eq!((width, height, rgba.len()), (256, 256, 256 * 256 * 4));
        assert_eq!(branded(WindowConfig::default()).identity(), (Some("code-arena"), true));
        assert_eq!(crate::window_config().identity(), (Some("code-arena"), true));
        assert!(crate::window_config().has_dock_icon());
    }

    #[test]
    fn the_mark_is_scaled_to_twice_what_it_is_drawn_at() {
        for size in [MARK_SMALL, MARK_LARGE] {
            let png = scaled(size * 2);
            let picture = image::load_from_memory(&png).expect("a PNG").into_rgba8();
            assert_eq!(picture.dimensions(), (size * 2, size * 2));
        }
    }
}
