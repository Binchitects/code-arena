//! What the language servers say is wrong in a file the agent wrote, for the result of the call that wrote it
//! (`ca_tools::diagnostics::Diagnostics`): the window's servers in the IDE, the session's own elsewhere
//! (`agent_servers`).
//!
//! The server of the file's language, when one runs and has answered initialize, is told of the new text and
//! asked nothing more: it publishes what it finds, and the errors of that (severity 1) are given with those it
//! published for the text before, so that the tool can tell them apart. Where it was not told of the file yet, it is
//! told of the text before first, and that answer waited for too. A few other files that use what changed are looked
//! at in the same time. There is no answer (`Answer::Silent`) when no server runs for the language, when it does not
//! publish within the time (1.5 s in all) and when it ends meanwhile. A call that finds no server returns at once:
//! nothing is started, read or waited for.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ca_tools::code_nav::{Problem, Severity};
use ca_tools::diagnostics::{Answer, Change, Errors};
use serde_json::Value;
use tokio::time::Instant;

use super::relay::{MOST_TEXT, Servers, Told, Watch};

/// How long the servers have to publish a file's diagnostics.
pub const WAIT: Duration = Duration::from_millis(1500);

/// How much of that the look at the text before may take.
const BEFORE: Duration = Duration::from_millis(700);

/// How long the other files are waited for once the file itself was answered: one that is as it was is not published
/// again.
const OTHERS: Duration = Duration::from_millis(400);

/// How long a server that found nothing wrong in a text of before may take to say more: some publish what they find in
/// two parts, an empty one first, and the second would be taken for what the edit did.
const SETTLE: Duration = Duration::from_millis(300);

/// The most lines given.
const MOST_LINES: usize = 10;

/// The most characters of a message.
const MOST_CHARS: usize = 200;

/// The IDE's source of diagnostics: the servers the window started.
pub struct Lsp {
    servers: Arc<Servers>,
    root: PathBuf,
    wait: Duration,
    trusted: bool,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lsp")
    }
}

impl Lsp {
    pub fn new(servers: Arc<Servers>, root: PathBuf) -> Lsp {
        Lsp { servers, root, wait: WAIT, trusted: false }
    }

    /// The person trusts the folder: its own parsers may run too.
    pub fn trusting(mut self, trusted: bool) -> Lsp {
        self.trusted = trusted;
        self
    }

    #[cfg(test)]
    pub fn waiting(mut self, wait: Duration) -> Lsp {
        self.wait = wait;
        self
    }
}

/// The text of a file a server may be told of.
async fn text_of(full: &Path) -> Option<String> {
    let meta = tokio::fs::metadata(full).await.ok()?;
    if !meta.is_file() || meta.len() > MOST_TEXT {
        return None;
    }
    super::relay::text_from(tokio::fs::read(full).await.ok()?)
}

/// The errors (severity 1; one without a severity is none) among what a server published for a file.
fn errors(file: &Path, items: &[Value]) -> Vec<Problem> {
    let told: Vec<Value> = items.iter().filter(|d| d["severity"].as_i64() == Some(1)).cloned().collect();
    super::agent::problems(file, &told).into_iter().filter(|p| p.severity == Severity::Error).collect()
}

/// What a server publishes for a text of before the edit, waited for until `until`.
async fn before(watch: &Watch, key: &str, told: &Told, until: Instant) -> Option<Vec<Value>> {
    let (seq, items) = watch.published(key, told, until).await?;
    if !items.is_empty() {
        return Some(items);
    }
    let more = watch.published(key, &Told { seq, ..*told }, until.min(Instant::now() + SETTLE)).await;
    Some(more.map_or(items, |(_, more)| more))
}

/// Another file that is looked at with the one that was written.
struct Other {
    file: PathBuf,
    key: String,
    was: Option<Vec<Problem>>,
}

impl Lsp {
    async fn look(&self, path: &Path, change: &Change<'_>) -> Option<(Errors, Vec<Errors>)> {
        let watches = self.servers.watches();
        if watches.is_empty() {
            return None;
        }
        let full = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        let lang = language(&full);
        let watch = watches.into_iter().find(|w| w.ready() && w.languages.contains(&lang))?;
        let text = text_of(&full).await?;
        let key = watch.key(&full)?;
        let until = Instant::now() + self.wait;
        let half = until.min(Instant::now() + BEFORE.min(self.wait / 2));
        // What was wrong before: published already where the server has that text, asked for where it has not.
        let window = watch.open_in_window(&key).is_some();
        let was = match change.before {
            None => Some(vec![]),
            Some(b) if window || watch.has(&key, b) => watch.last_published(&key),
            Some(b) => match watch.tell(&key, &lang, b, None) {
                Some(told) => before(&watch, &key, &told, half).await,
                None => watch.last_published(&key),
            },
        };
        let others = self.others(&watch, &full, change.users, half).await;
        let mark = watch.mark();
        let told = watch.agent_wrote(&key, &lang, &text)?;
        let (_, items) = watch.published(&key, &told, until).await?;
        if was.is_none() && change.before.is_some() && !window && !watch.versioned(&key) {
            // The text before was not answered for in time, and this does not say which of the two it is of.
            return None;
        }
        let now = Errors { now: errors(&full, &items), was: was.map(|w| errors(&full, &w)) };
        let last = until.min(Instant::now() + OTHERS);
        let anew = Told { seq: mark, version: None, fresh: true };
        let mut found = Vec::new();
        for o in others {
            // One that is not published again is as it was: nothing new in it.
            if let Some((_, items)) = watch.published(&o.key, &anew, last).await {
                found.push(Errors { now: errors(&o.file, &items), was: o.was });
            }
        }
        Some((now, found))
    }

    /// The other files as the server has them before the edit: each opened in it, and what it published.
    async fn others(&self, watch: &Watch, full: &Path, users: &[PathBuf], until: Instant) -> Vec<Other> {
        let mut asked = Vec::new();
        for file in users.iter().filter(|f| f.as_path() != full) {
            let lang = language(file);
            let Some(key) = watch.key(file).filter(|_| watch.languages.contains(&lang)) else { continue };
            if watch.open_in_window(&key).is_some() {
                asked.push((file.clone(), key, None));
            } else if let Some(text) = text_of(file).await {
                let told = if watch.has(&key, &text) { None } else { watch.tell(&key, &lang, &text, None) };
                asked.push((file.clone(), key, told));
            }
        }
        let mut out = Vec::new();
        for (file, key, told) in asked {
            let was = match told {
                Some(t) => before(watch, &key, &t, until).await,
                None => watch.last_published(&key),
            };
            let was = was.map(|w| errors(&file, &w));
            out.push(Other { file, key, was });
        }
        out
    }
}

#[async_trait::async_trait]
impl ca_tools::diagnostics::Diagnostics for Lsp {
    async fn after_write(&self, path: &Path) -> Option<String> {
        let (found, _) = self.look(path, &Change::default()).await?;
        let shown = path.strip_prefix(&self.root).unwrap_or(path);
        lines(&shown.display().to_string(), found.now)
    }

    async fn checked(&self, path: &Path, change: &Change<'_>) -> Answer {
        match self.look(path, change).await {
            Some((file, others)) => Answer::Checked { file, others },
            None => Answer::Silent,
        }
    }

    fn trusted(&self) -> bool {
        self.trusted
    }
}

/// The editor's language id of a file by its ending.
pub fn language(file: &Path) -> String {
    match ca_tools::formatters::language_of(file) {
        "plaintext" => {
            let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            match ext.as_str() {
                "sh" | "bash" | "zsh" => "shellscript".into(),
                _ => ext,
            }
        }
        id => id.into(),
    }
}

/// Errors as lines `path:line:col message`, in the order of the file.
fn lines(path: &str, mut errors: Vec<Problem>) -> Option<String> {
    errors.sort_by_key(|p| (p.line, p.col));
    let one = |p: &Problem| {
        let message = p.message.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("{path}:{}:{} {}", p.line, p.col, message.chars().take(MOST_CHARS).collect::<String>())
    };
    let out: Vec<String> = errors.iter().take(MOST_LINES).map(one).collect();
    (!out.is_empty()).then(|| out.join("\n"))
}

/// What a server's own list comes to as lines, for a test.
#[cfg(test)]
pub fn shown_lines(path: &str, items: &[Value]) -> Option<String> {
    lines(path, errors(Path::new(path), items))
}
