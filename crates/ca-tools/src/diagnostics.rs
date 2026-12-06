//! What a place that checks code (the IDE's language servers) says of a file the agent just wrote, told to the tools
//! so the model sees a mistake in the result of the edit that made it and not at the end of a build.

use std::path::Path;

/// A source of diagnostics for a file the agent wrote.
#[async_trait::async_trait]
pub trait Diagnostics: std::fmt::Debug + Send + Sync {
    /// The errors now in `path`, one per line, for the result of the call that wrote it; `None` when there are none,
    /// or the file's language has no server, or the check did not answer in time.
    async fn after_write(&self, path: &Path) -> Option<String>;
}
