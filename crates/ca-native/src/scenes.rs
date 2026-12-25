//! The small scenes of the season behind the words of an empty editor and an empty chat (`ca_core::season` says which
//! belongs to a day). None is drawn yet: a place's layer is there, takes no room and no press.

use floem::views::{Decorators, empty};
use floem::{AnyView, IntoView};
use serde_json::Value;

use crate::state::{Send, Ui};

/// An empty place a scene may stand in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The editor with no file open.
    Editor,
    /// The chat with no thread yet.
    Chat,
}

/// What lies behind the words of `place`: over its whole room, out of the layout of the words beside it.
pub fn layer(_ui: Ui, _place: Place) -> AnyView {
    empty().style(|s| s.absolute().hide()).into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}
