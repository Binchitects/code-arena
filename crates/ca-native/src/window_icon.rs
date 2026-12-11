//! What every window of the app is to the desktop: its icon and its application id.

use std::sync::LazyLock;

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
    let config = config.app_id(APP_ID);
    match ICON.clone() {
        Some(icon) => config.window_icon(icon),
        None => config,
    }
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
    }
}
