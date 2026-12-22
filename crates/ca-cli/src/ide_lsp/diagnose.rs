//! What the language servers say is wrong in a file the agent wrote, for the result of the call that wrote it
//! (`ca_tools::diagnostics::Diagnostics`, in the IDE's tool context).
//!
//! The server of the file's language, when one runs and has answered initialize, is told of the new text and
//! asked nothing more: it publishes what it finds, and the errors of that (severity 1) are given as
//! `path:line:col message` lines, at most ten, each message on one line and cut at 200 characters. There is no
//! answer (`None`) when none runs for the language, when it does not publish within the time (1.5 s), when it ends
//! meanwhile, and when no error is found. A call that finds no server returns at once: nothing is started, read or
//! waited for.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::relay::{MOST_TEXT, Servers};

/// How long the servers have to publish a file's diagnostics.
pub const WAIT: Duration = Duration::from_millis(1500);

/// The most lines given.
const MOST_LINES: usize = 10;

/// The most characters of a message.
const MOST_CHARS: usize = 200;

/// The IDE's source of diagnostics: the servers the window started.
pub struct Lsp {
    servers: Arc<Servers>,
    root: PathBuf,
    wait: Duration,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lsp")
    }
}

impl Lsp {
    pub fn new(servers: Arc<Servers>, root: PathBuf) -> Lsp {
        Lsp { servers, root, wait: WAIT }
    }

    #[cfg(test)]
    pub fn waiting(mut self, wait: Duration) -> Lsp {
        self.wait = wait;
        self
    }
}

#[async_trait::async_trait]
impl ca_tools::diagnostics::Diagnostics for Lsp {
    async fn after_write(&self, path: &Path) -> Option<String> {
        let watches = self.servers.watches();
        if watches.is_empty() {
            return None;
        }
        let full = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        let language = language(&full);
        let watch = watches.into_iter().find(|w| w.ready() && w.languages.contains(&language))?;
        let meta = tokio::fs::metadata(&full).await.ok()?;
        if !meta.is_file() || meta.len() > MOST_TEXT {
            return None;
        }
        let text = String::from_utf8(tokio::fs::read(&full).await.ok()?).ok()?;
        let items = watch.errors(&full, &language, text, self.wait).await?;
        let shown = full.strip_prefix(&self.root).unwrap_or(&full);
        lines(&shown.display().to_string(), &items)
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

/// The errors among a server's diagnostics as lines `path:line:col message`, in the order of the file.
pub fn lines(path: &str, items: &[Value]) -> Option<String> {
    let mut errors: Vec<(u64, u64, String)> = items
        .iter()
        .filter(|d| d["severity"].as_i64() == Some(1))
        .map(|d| {
            let at = &d["range"]["start"];
            let message: String = d["message"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
            (at["line"].as_u64().unwrap_or(0), at["character"].as_u64().unwrap_or(0), message)
        })
        .collect();
    if errors.is_empty() {
        return None;
    }
    errors.sort_by_key(|e| (e.0, e.1));
    let out: Vec<String> = errors
        .into_iter()
        .take(MOST_LINES)
        .map(|(line, col, m)| {
            format!("{path}:{}:{} {}", line + 1, col + 1, m.chars().take(MOST_CHARS).collect::<String>())
        })
        .collect();
    Some(out.join("\n"))
}
