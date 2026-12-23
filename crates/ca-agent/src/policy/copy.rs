//! The rules for a sub-agent that works in a copy of the folder (its worktree): a rule that names the folder by its
//! whole path holds for the same file of the copy.

use std::path::{Path, PathBuf};

use super::{Decision, Policy};

#[derive(Debug)]
pub(super) struct CopyOf {
    /// Each way the copy may be named, with the folder named the same way.
    names: Vec<(String, String)>,
}

impl CopyOf {
    /// The call's subject with the copy's paths as the folder's; none where it names none.
    pub(super) fn in_the_folder(&self, subject: &str) -> Option<String> {
        self.names.iter().find(|(copy, _)| subject.contains(copy)).map(|(copy, folder)| subject.replace(copy, folder))
    }
}

/// What holds of a call judged as it is written and as it would be in the folder. A refusal of either holds. What lets
/// a file's call pass there lets it pass here; a command is let pass only as it is written, which is what the person
/// was shown.
pub(super) fn both(tool: &str, written: Decision, there: Decision) -> Decision {
    match (written, there) {
        (Decision::Refuse(why), _) | (_, Decision::Refuse(why)) => Decision::Refuse(why),
        (_, Decision::Run) if tool != "run_shell" => Decision::Run,
        (written, _) => written,
    }
}

impl Policy {
    /// From now on its calls are made in `copy`, which stands for `folder`.
    pub(crate) fn stands_for(&mut self, copy: &Path, folder: &Path) {
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let plain = |p: &Path| text(&crate::code_mode::plain(PathBuf::from(p)));
        let slashes = |p: &Path| plain(p).replace('\\', "/");
        let mut names =
            vec![(text(copy), text(folder)), (plain(copy), plain(folder)), (slashes(copy), slashes(folder))];
        names.dedup();
        self.copy_of = Some(std::sync::Arc::new(CopyOf { names }));
    }
}

#[cfg(test)]
mod tests {
    use ca_tools::Kind;
    use serde_json::json;

    use super::super::{Mode, Rules};
    use super::*;

    #[test]
    fn a_rule_that_names_the_folder_holds_for_the_same_file_of_its_copy() {
        let rules = Rules::from_setting(&json!({
            "deny": ["edit_file(/p/gen/*)", "edit_file(locked/*)", "run_shell(cat /p/gen/*)"],
            "allow": ["edit_file(/p/docs/*)", "run_shell(cat /p/docs/*)"],
        }));
        let mut p = Policy::new(Mode::Ask, rules);
        p.stands_for(Path::new("/w/p"), Path::new("/p"));
        let edit = |s: &str| p.decide("edit_file", Kind::Edit, s);
        assert!(matches!(edit("/w/p/gen/a.rs"), Decision::Refuse(_)));
        assert!(matches!(edit("locked/a.rs"), Decision::Refuse(_)));
        assert_eq!(edit("/w/p/docs/a.md"), Decision::Run);
        assert_eq!(edit("/w/p/src/a.rs"), Decision::Ask);
        let run = |s: &str| p.decide("run_shell", Kind::Shell, s);
        assert!(matches!(run("cat /w/p/gen/a.rs"), Decision::Refuse(_)));
        assert_eq!(run("cat /w/p/docs/a.md"), Decision::Ask, "a command passes only as it is written");
    }
}
