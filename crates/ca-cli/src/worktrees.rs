//! `code-arena worktrees`: the git worktrees sub-agents left (see docs/worktrees.md): what each holds that its folder
//! does not, and removing one.

use std::path::Path;

use anyhow::bail;
use ca_agent::worktree::left::{self, Holds, Left};

use crate::app::App;

/// The most files named of one.
const NAMED: usize = 10;

pub fn command(app: &App, args: &[String]) -> anyhow::Result<i32> {
    let under = app.paths.worktrees_dir();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] => {
            print!("{}", shown(&left::list(&under)));
            Ok(0)
        }
        ["remove", rest @ ..] => {
            let force = rest.contains(&"--force");
            let named: Vec<&&str> = rest.iter().filter(|a| **a != "--force").collect();
            let [tree] = named.as_slice() else { bail!("Say which one: code-arena worktrees remove PATH [--force]") };
            left::remove(&under, Path::new(tree), force).map_err(anyhow::Error::msg)?;
            println!("Removed.");
            Ok(0)
        }
        _ => bail!("code-arena worktrees [list] | remove PATH [--force]"),
    }
}

/// A model's words or a file's name on one line, with nothing in it that steers a terminal.
fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn shown(all: &[Left]) -> String {
    if all.is_empty() {
        return "No sub-agent's worktree is here.\n".into();
    }
    let mut out = String::new();
    for l in all {
        out.push_str(&format!(
            "{}\n  of {}: {}\n",
            plain(&crate::overview::shown(&l.tree.to_string_lossy())),
            plain(&crate::overview::shown(&l.root.to_string_lossy())),
            plain(&l.what)
        ));
        if l.at_work {
            out.push_str("  A sub-agent works in it now.\n");
            continue;
        }
        if let Some(why) = &l.kept {
            out.push_str(&format!("  Kept: {}.\n", plain(why)));
        }
        out.push_str(&match &l.holds {
            Holds::Nothing => "  Nothing in it is missing in the folder: it can go.\n".to_string(),
            Holds::Ignored => "  It holds only files git ignores.\n".into(),
            Holds::Unknown(why) => format!("  What it holds could not be told: {}.\n", plain(why)),
            Holds::Files(f) => {
                let names: Vec<String> = f.iter().take(NAMED).map(|p| plain(&ca_agent::worktree::shown(p))).collect();
                let more = if f.len() > NAMED { format!(" and {} more", f.len() - NAMED) } else { String::new() };
                format!("  Not in the folder as they are here: {}{more}\n", names.join(", "))
            }
        });
    }
    out.push_str("\nTo remove one: code-arena worktrees remove PATH (--force where it holds something).\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_shown_with_where_it_is_and_what_would_be_lost() {
        assert_eq!(shown(&[]), "No sub-agent's worktree is here.\n");
        let one = Left {
            tree: "/c/wt-1/proj".into(),
            root: "/home/me/proj".into(),
            what: "Rename the parser".into(),
            kept: Some("a.rs was changed in the folder meanwhile".into()),
            at_work: false,
            holds: Holds::Files((0..12).map(|n| format!("f{n}").into()).collect()),
        };
        let text = shown(&[one.clone(), Left { at_work: true, ..one.clone() }]);
        assert!(
            text.contains("/c/wt-1/proj\n  of /home/me/proj: Rename the parser\n  Kept: a.rs was changed"),
            "{text}"
        );
        // What a model or a file's name says is shown on its line, and steers no terminal.
        let sly = Left { what: "a\u{1b}[2J\nb".into(), holds: Holds::Files(vec!["x\u{1b}]0;t\u{7}".into()]), ..one };
        let sly = shown(&[sly]);
        assert!(sly.contains(": a [2J b\n") && !sly.contains(['\u{1b}', '\u{7}']), "{sly:?}");
        assert!(text.contains("f9 and 2 more") && text.contains("A sub-agent works in it now."), "{text}");
    }
}
