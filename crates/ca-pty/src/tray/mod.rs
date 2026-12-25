//! The tray's calls to Windows and macOS (`ca-desk` has the interface, and Linux' tray needs none of them). Not
//! written yet.

/// Whether this system's tray is used: one line each, so that a part that does not hold on a real machine is taken
/// out by it.
#[cfg(windows)]
pub const HERE: bool = false;
#[cfg(target_os = "macos")]
pub const HERE: bool = false;
#[cfg(not(any(windows, target_os = "macos")))]
pub const HERE: bool = false;
