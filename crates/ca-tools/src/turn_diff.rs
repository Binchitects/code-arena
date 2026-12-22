//! What a turn changed, as a unified diff: each file its tools wrote as it was before the turn's first write of it
//! ([`crate::checkpoints`]) against what it holds now. No git is asked, so it is there outside a repository too.

use std::path::Path;
use std::time::Duration;

/// The longest text compared, in bytes; a longer file is named, not shown.
const MOST: usize = 1024 * 1024;
const TOO_LONG: &str = "(too long to compare here: read the file)\n";
/// How long one file's comparing may take; past it the diff is a rougher one.
const TIME: Duration = Duration::from_millis(500);

/// [`of`] with what `file` holds now, where it is a file of a length to compare: a command may since have made it a
/// folder or a pipe, whose reading would not end, or let it grow past what the memory holds.
pub fn of_file(path: &str, before: Option<&[u8]>, file: &Path) -> Option<String> {
    let head = format!("diff --git a/{path} b/{path}\n");
    match std::fs::metadata(file) {
        Err(_) => of(path, before, None),
        Ok(m) if !m.is_file() => Some(format!("{head}(not a plain file now: its change is not shown)\n")),
        Ok(m) if m.len() > MOST as u64 => Some(format!("{head}{TOO_LONG}")),
        Ok(_) => of(path, before, std::fs::read(file).ok().as_deref()),
    }
}

/// A file's change (`None`: it was not there, or is not there now); none when it holds what it held. A file that is
/// not text, or too long, is a line that says so.
pub fn of(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> Option<String> {
    if before == after {
        return None;
    }
    let (old, new) = (before.unwrap_or_default(), after.unwrap_or_default());
    let head = format!("diff --git a/{path} b/{path}\n");
    if old.contains(&0) || new.contains(&0) {
        return Some(format!("{head}(not a text file: its change is not shown)\n"));
    }
    if old.len().max(new.len()) > MOST {
        return Some(format!("{head}{TOO_LONG}"));
    }
    let (old, new) = (String::from_utf8_lossy(old), String::from_utf8_lossy(new));
    let was = before.map_or_else(|| "/dev/null".into(), |_| format!("a/{path}"));
    let is = after.map_or_else(|| "/dev/null".into(), |_| format!("b/{path}"));
    let diff = similar::TextDiff::configure().timeout(TIME).diff_lines(old.as_ref(), new.as_ref());
    Some(format!("{head}{}", diff.unified_diff().context_radius(3).header(&was, &is)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_a_new_file_and_a_file_that_went_are_diffs_and_the_same_text_is_none() {
        let d = of("src/a.rs", Some(b"one\ntwo\n"), Some(b"one\n2\n")).expect("changed");
        assert!(d.contains("--- a/src/a.rs\n+++ b/src/a.rs\n") && d.contains("\n-two\n+2\n"), "{d}");
        let new = of("n.txt", None, Some(b"fresh\n")).expect("new");
        assert!(new.contains("--- /dev/null\n+++ b/n.txt\n") && new.contains("+fresh\n"), "{new}");
        let gone = of("n.txt", Some(b"old\n"), None).expect("gone");
        assert!(gone.contains("+++ /dev/null\n") && gone.contains("-old\n"), "{gone}");
        assert_eq!(of("a", Some(b"x"), Some(b"x")), None);
    }

    #[test]
    fn a_file_that_is_no_text_or_too_long_is_named_and_not_shown() {
        assert!(of("p.png", None, Some(b"\x89PNG\0")).expect("said").contains("not a text file"));
        let long = "x\n".repeat(MOST);
        let d = of("big.txt", None, Some(long.as_bytes())).expect("said");
        assert!(d.len() < 200 && d.contains("too long"), "{}", d.len());
    }
}
