//! Whether a newer version of the app is out: asked once a day when the app comes to the front, where GitHub's
//! `releases/latest` leads, with the app's version and nothing of the person; no redirect is followed. Lane E's. Nothing
//! is asked yet.

use std::sync::Arc;

use crate::Core;

/// The switch "Look for new versions" in the kept copy; it is on unless it says `off`.
pub const SWITCH: &str = "newer";

/// The app came to the front.
pub async fn front(_core: &Arc<Core>) {}
