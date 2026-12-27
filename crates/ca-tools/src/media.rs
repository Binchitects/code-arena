//! Where the tools keep the pictures and traces they make: `.code-arena/media`, where the window shows them and git does
//! not see them.

use std::path::{Path, PathBuf};

use ca_workspace::Workspace;

/// The folder the project's `.code-arena` is in.
fn base(ws: &Workspace) -> &Path {
    if ws.in_repository() { ws.root() } else { ws.cwd() }
}

/// Where they are kept.
pub fn media_dir(ws: &Workspace) -> PathBuf {
    base(ws).join(".code-arena").join("media")
}

/// A file's name as the person reads it, from the project's folder where it is in there.
pub(crate) fn shown_path(path: &Path, ws: &Workspace) -> String {
    path.strip_prefix(base(ws)).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// The folder, made where it is not there. What is in it is shown and kept, never committed: a picture may show anything.
pub(crate) fn made_dir(ws: &Workspace) -> Result<PathBuf, String> {
    let dir = media_dir(ws);
    let cannot = |e: std::io::Error| format!("{} could not be made: {e}", dir.display());
    std::fs::create_dir_all(&dir).map_err(cannot)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n").map_err(cannot)?;
    }
    Ok(dir)
}

/// A file name of its own in the media folder.
pub(crate) fn media_file(ws: &Workspace, stem: &str, ext: &str) -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let dir = made_dir(ws)?;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(dir.join(format!("{stem}-{ms}-{n}.{ext}")))
}
