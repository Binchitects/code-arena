//! What a place that checks code (the language servers) says of a file the agent just wrote, told to the tools so the
//! model sees a mistake in the result of the edit that made it and not at the end of a build.

use std::path::{Path, PathBuf};

use crate::code_nav::Problem;

/// What an edit did to a file, for the one who checks it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Change<'a> {
    /// The file's whole text before; none for a new file.
    pub before: Option<&'a str>,
    /// Other files that use what the edit changed (whole paths): they may be wrong now too.
    pub users: &'a [PathBuf],
}

/// The errors of a file after an edit, and those it had before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Errors {
    pub now: Vec<Problem>,
    /// None where nobody could say in time what was wrong before.
    pub was: Option<Vec<Problem>>,
}

/// What a check came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Nobody checks files of this language, or no answer came in time: nothing is known of the file.
    Silent,
    /// Errors in the checker's own words, one per line; none: the file was looked at and has none.
    Lines(Vec<String>),
    /// The file was looked at: its errors, and those of the other files that were asked about.
    Checked { file: Errors, others: Vec<Errors> },
}

/// A source of diagnostics for a file the agent wrote.
#[async_trait::async_trait]
pub trait Diagnostics: std::fmt::Debug + Send + Sync {
    /// The errors now in `path`, one per line, for the result of the call that wrote it; `None` when there are none.
    async fn after_write(&self, path: &Path) -> Option<String>;

    /// What is wrong in `path` after an edit, told apart from what was wrong before, and from no answer at all.
    async fn checked(&self, path: &Path, _change: &Change<'_>) -> Answer {
        let said = self.after_write(path).await.unwrap_or_default();
        Answer::Lines(said.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
    }

    /// Whether the person trusts the folder: only then is a parser of the project's own (its `typescript`) run.
    fn trusted(&self) -> bool {
        false
    }

    /// The person answered anew whether they trust the folder: the servers of an untrusted one stop, and one that was
    /// refused for want of trust is looked for again.
    fn trust_changed(&self) {}

    /// The server that is installed for a file asked about and did not start for want of trust alone: once.
    fn waits_for_trust(&self) -> Option<String> {
        None
    }
}
