//! Resolve with Agent: the conflicts of the merge, rebase or cherry-pick under way given to the agent, from the Merge
//! Changes of Source Control (its group, a folder, a file), from a conflict's CodeLens in the editor, from the merge
//! editor and from the palette. It sends `/resolve PATH` as the person would type it: the driver knows what is in
//! conflict, leaves to the person what is not text, and lets nothing be staged or committed.

use floem::reactive::{SignalGet, SignalWith};

use crate::commands::{self, command};
use crate::state::{Send, Ui};
use crate::widgets::toast;

/// The command the lens's entry runs: the file in the editor with the keys.
pub const ID: &str = "git.resolveWithAgent";
pub const TITLE: &str = "Resolve with Agent";

/// Whether a file is `at`, or in it (a folder; empty: all of the project).
fn within(file: &str, at: &str) -> bool {
    at.is_empty() || file == at || file.strip_prefix(at).is_some_and(|r| r.starts_with('/'))
}

/// The agent asked to resolve what is in conflict in a file or a folder of the project (empty: all of it). It works on
/// the files as they are on the disk, so changes of theirs that are not saved come first.
pub fn ask(ui: Ui, send: &Send, at: &str) {
    let unsaved = ui.tabs.with_untracked(|tabs| {
        let mut of = tabs.iter().filter(|t| t.is_file() && t.dirty.get_untracked() && within(&t.path, at));
        of.next().map(|t| t.path.clone())
    });
    if let Some(file) = unsaved {
        toast::warning(ui, &format!("{file} has changes that are not saved. Save it, then {TITLE} again."));
        return;
    }
    crate::chat_bridge::ask_now(ui, send, format!("/resolve {at}").trim_end());
}

pub fn register(_ui: Ui, _send: &Send) {
    commands::add(
        command(ID, "Git", TITLE, |ui, send| {
            if let Some(file) = crate::merge_editor::file_of(ui) {
                ask(ui, send, &file);
            }
        })
        .when(|ui| crate::merge_editor::file_of(ui).is_some()),
    );
    commands::add(command("git.resolveAllWithAgent", "Git", "Resolve All Conflicts with Agent", |ui, send| {
        ask(ui, send, &crate::scm::repos::selected(ui));
    }));
}

/// The session's messages that are this part's: none.
pub fn take(_ui: Ui, _m: &serde_json::Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::within;

    #[test]
    fn a_folder_has_its_files_and_not_those_of_one_named_like_it() {
        assert!(within("src/a.rs", "") && within("src/a.rs", "src") && within("src/a.rs", "src/a.rs"));
        assert!(!within("src2/a.rs", "src") && !within("src/a.rs.bak", "src/a.rs"));
    }
}
