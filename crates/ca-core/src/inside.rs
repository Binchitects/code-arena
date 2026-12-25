//! Whether this program is the one inside the VS Code extension.
//!
//! The extension's package holds the program for its system, and beside it a file, [`MARKER`], that says so. A file,
//! not a variable of the environment: a variable would reach every command the agent runs, and with them a Code Arena
//! that the person installed.
//!
//! VS Code puts each version of an extension in a folder of its own and deletes the old one later. So this program
//! replaces nothing of its own, keeps no log beside it, and nothing that lasts (a menu's entry, a start at login, the
//! system's timer, a process that stays) may point into its folder.

use std::path::Path;
use std::sync::OnceLock;

/// The file beside the program, and what it holds. The Linux packages have one of this name too, in
/// `/usr/share/code-arena`, with their manager's.
pub const MARKER: &str = "installed-by";
pub const VSCODE: &str = "vscode";

/// Whether the program at `exe`, its links followed, is the one inside the extension.
pub fn vscode_at(exe: &Path) -> bool {
    std::fs::read_to_string(exe.with_file_name(MARKER)).is_ok_and(|t| t.trim() == VSCODE)
}

/// Whether this program is. Looked at once: the folder may be deleted while it runs.
pub fn vscode() -> bool {
    static IS: OnceLock<bool> = OnceLock::new();
    *IS.get_or_init(|| {
        std::env::current_exe().is_ok_and(|e| {
            // Not on Windows, where a path followed is another kind of path.
            let e = if cfg!(unix) { e.canonicalize().unwrap_or(e) } else { e };
            vscode_at(&e)
        })
    })
}

/// How this program is brought up to date, as said in brackets after "update this one".
pub fn update_words() -> &'static str {
    if vscode() { "in VS Code: it comes with the Code Arena extension" } else { "code-arena update" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_marker_beside_the_program_that_names_vs_code_says_so() {
        let folder = tempfile::tempdir().expect("folder");
        let exe = folder.path().join("code-arena");
        assert!(!vscode_at(&exe));
        std::fs::write(folder.path().join(MARKER), "apt\n").expect("written");
        assert!(!vscode_at(&exe));
        std::fs::write(folder.path().join(MARKER), "vscode\r\n").expect("written");
        assert!(vscode_at(&exe));
        assert!(!vscode() && update_words() == "code-arena update", "the tests' own program is not");
    }
}
