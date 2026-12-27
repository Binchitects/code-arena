//! How a window on a host looks is this computer's to say: its theme, its fonts, its keys. The host's settings come
//! over the line with its own values for them, and what the window sets goes there.
//!
//! Nothing is changed in passing yet: the window looks as the host's settings say.

use serde_json::Value;
use tokio::sync::broadcast;

/// This computer's look, for the window of one process.
#[derive(Default)]
pub struct Look {}

impl Look {
    pub fn of(_app: &crate::app::App) -> Look {
        Look {}
    }

    /// A line of the host's on its way to the window, as the window is to have it. Every line goes through here, an
    /// answer's words among them: one that is not looked for is passed on unread.
    pub fn line(&self, line: String) -> String {
        line
    }

    /// A message of the window's on its way to the host: true when it is this computer's, done here and answered with
    /// `to_ui`.
    pub fn asked(&self, _m: &Value, _to_ui: &broadcast::Sender<String>) -> bool {
        false
    }
}
