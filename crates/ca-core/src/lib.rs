//! Code Arena's shared ground: its version, where it keeps things, the `Secret` type that is never printed, and the
//! `Job` every kind of work is told to the faces as.

pub mod compat;
pub mod desktop;
pub mod durable;
pub mod hosts;
pub mod inside;
pub mod job;
pub mod net;
pub mod paths;
pub mod season;
pub mod secret;
pub mod tidy;

pub use paths::Paths;
pub use secret::Secret;

/// This build's version, as Cargo has it (`0.1.0`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The product's name, as people see it.
pub const PRODUCT: &str = "Code Arena";

/// Where the source is.
pub const SOURCE: &str = "https://github.com/Binchitects/code-arena";

/// The fonts a picture's text is drawn in, the first of them installed: an SVG's `sans-serif` in the window, and a
/// diagram's labels, which the driver measures in the same list so that they fit where the window draws them.
pub const SANS: &[&str] = &["Arial", "Liberation Sans", "DejaVu Sans", "Noto Sans", "Ubuntu", "Cantarell", "Segoe UI"];

/// The User-Agent every request carries: Arena keeps who runs which version by it.
pub fn user_agent() -> String {
    format!("code-arena/{VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_names_the_version() {
        assert_eq!(user_agent(), format!("code-arena/{}", env!("CARGO_PKG_VERSION")));
        assert!(user_agent().starts_with("code-arena/"));
    }
}
