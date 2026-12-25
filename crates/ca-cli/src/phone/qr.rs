//! The pairing code's text as a QR code: its squares, drawn by the window's dialog, and as blocks for a terminal.
//! Nothing is drawn yet.

/// The squares of a code, row by row, dark is true, without the empty border it needs around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Squares {
    /// Of one side.
    pub size: usize,
    pub dark: Vec<bool>,
}
