//! The files of a folder as a worktree starts and ends with them: which are there, what kind each is, and copying one.
//! No link is followed: what a link leads to is not the folder's.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What is at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Nothing, or a way to it that is no folder (a link or a file is in a folder's place).
    Nothing,
    File {
        exec: bool,
    },
    Link(PathBuf),
    Folder,
    /// A socket, a pipe, a device.
    Other,
}

/// What is at `rel` below `top`.
pub fn look(top: &Path, rel: &Path) -> Found {
    let parts: Vec<Component<'_>> = rel.components().collect();
    if parts.is_empty() || !parts.iter().all(|c| matches!(c, Component::Normal(_))) {
        return Found::Nothing;
    }
    let mut at = top.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        at.push(part);
        let Ok(m) = std::fs::symlink_metadata(&at) else { return Found::Nothing };
        if i + 1 < parts.len() {
            if !m.is_dir() {
                return Found::Nothing;
            }
            continue;
        }
        return if m.file_type().is_symlink() {
            std::fs::read_link(&at).map_or(Found::Other, Found::Link)
        } else if m.is_dir() {
            Found::Folder
        } else if m.is_file() {
            Found::File { exec: executable(&m) }
        } else {
            Found::Other
        };
    }
    Found::Nothing
}

fn executable(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        false
    }
}

/// Lets a file be run by whoever may read it, or by nobody.
pub fn set_executable(path: &Path, exec: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)?.permissions().mode();
        let mode = if exec { mode | ((mode & 0o444) >> 2) } else { mode & !0o111 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, exec);
        Ok(())
    }
}

/// A link at `at` to `target`.
pub fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, at)
    }
    #[cfg(windows)]
    {
        let leads = at.parent().map_or_else(|| target.to_path_buf(), |p| p.join(target));
        if leads.is_dir() {
            std::os::windows::fs::symlink_dir(target, at)
        } else {
            std::os::windows::fs::symlink_file(target, at)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, at);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// A file or a link as it was: a file's bytes by the name git gives them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    File { exec: bool, id: String },
    Link(PathBuf),
}

/// Files by their path below the top.
pub type Files = BTreeMap<PathBuf, Entry>;

/// `rel` copied from `from` to `to` as it is: whether there was a file or a link to copy.
pub fn copy(from: &Path, to: &Path, rel: &Path) -> std::io::Result<bool> {
    let found = look(from, rel);
    let (src, dst) = (from.join(rel), to.join(rel));
    if matches!(found, Found::File { .. } | Found::Link(_))
        && let Some(dir) = dst.parent()
    {
        std::fs::create_dir_all(dir)?;
    }
    match found {
        Found::File { .. } => match std::fs::copy(&src, &dst) {
            Ok(_) => Ok(true),
            // Gone since it was listed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        },
        Found::Link(target) => link(&target, &dst).map(|()| true),
        _ => Ok(false),
    }
}

/// The folders that hold `rel`, taken away while they are empty, up to `top`.
pub fn clear_empty(top: &Path, rel: &Path) {
    for dir in rel.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
        // Refused where something is left in it.
        if std::fs::remove_dir(top.join(dir)).is_err() {
            break;
        }
    }
}
