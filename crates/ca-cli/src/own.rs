//! This program's own path, for starting Code Arena again while an update may have replaced its file. On Linux the
//! running program's path is said as "… (deleted)" from then on, which nothing can be started by: the path is kept as
//! it was at the start, and names whatever Code Arena is there now. What must be this very program (a process that
//! speaks to this one) is started with [`crate::ide_media::native::own_program`] instead.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static START: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Keeps the path; the first thing the program does.
pub fn remember() {
    START.get_or_init(|| std::env::current_exe().ok());
}

/// The path this program was started by, as it stands: its links as they were.
pub fn started() -> Option<PathBuf> {
    remember();
    START.get().cloned().flatten()
}

/// The Code Arena that is installed where this one was started from: this one, or the one an update put there since.
pub fn path() -> Option<PathBuf> {
    started().map(|p| lasting(&p))
}

/// Homebrew's `Cellar/code-arena/VERSION/bin` is one version's: the same program by `opt/code-arena/bin`, which names
/// the newest and stays.
pub fn lasting(program: &Path) -> PathBuf {
    let text = program.to_string_lossy();
    if let Some((prefix, rest)) = text.split_once("/Cellar/code-arena/")
        && let Some((_, inside)) = rest.split_once('/')
    {
        let opt = PathBuf::from(format!("{prefix}/opt/code-arena/{inside}"));
        if opt.is_file() {
            return opt;
        }
    }
    program.to_path_buf()
}
