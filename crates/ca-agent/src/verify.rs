//! Work not checked: a turn that wrote code, ran nothing after the last change, and works in a project that has a
//! command to check it with. At the end of such a turn the model is sent back once to run that command and say what
//! it gave. Notes, data files and projects with no command to run never send it back.

use std::path::{Path, PathBuf};

/// The extensions of files that are code: a change to one is a change a test can show a fault in.
const CODE: &[&str] = &[
    "rs", "py", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "c", "h", "cc", "cpp", "hpp", "cs", "rb",
    "php", "swift", "scala", "lua", "zig", "ex", "exs", "dart",
];

/// Tools that run a command (or a program that may run one).
const RUNS: &[&str] = &["run_shell", "run_code"];

/// Whether a file is code, by its extension.
pub fn is_code(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e.to_ascii_lowercase().as_str()))
}

/// The command that checks the project at `root`, from the file that marks how it is tested: `Cargo.toml`, a
/// pytest setting or test files (`python3 -m pytest -q`, `python3 -m unittest` where only unittest-style files
/// are), `package.json` with a test script, `go.mod`. None when nothing marks one.
pub fn test_command(root: &Path) -> Option<String> {
    if root.join("Cargo.toml").is_file() {
        return Some("cargo test".into());
    }
    if root.join("package.json").is_file()
        && let Ok(text) = std::fs::read_to_string(root.join("package.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        && v["scripts"]["test"].as_str().is_some_and(|t| !t.trim().is_empty() && !t.contains("no test specified"))
    {
        return Some("npm test --silent".into());
    }
    if root.join("go.mod").is_file() {
        return Some("go test ./...".into());
    }
    let pyproject = std::fs::read_to_string(root.join("pyproject.toml")).unwrap_or_default();
    if root.join("pytest.ini").is_file() || pyproject.contains("pytest") || root.join("conftest.py").is_file() {
        return Some("python3 -m pytest -q".into());
    }
    if has_python_tests(root) {
        return Some(if uses_pytest(root) { "python3 -m pytest -q" } else { "python3 -m unittest" }.into());
    }
    None
}

/// Files named `test_*.py` in the folder and in `tests` (one level down, no deeper).
fn python_tests(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in [root.to_path_buf(), root.join("tests"), root.join("test")] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("test_") && n.ends_with(".py") && e.path().is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

fn has_python_tests(root: &Path) -> bool {
    !python_tests(root).is_empty()
}

/// The tests are written for pytest (plain functions, its fixtures or marks) and not for unittest alone.
fn uses_pytest(root: &Path) -> bool {
    python_tests(root).iter().any(|p| {
        std::fs::read_to_string(p)
            .is_ok_and(|t| t.contains("import pytest") || t.contains("from pytest") || !t.contains("unittest"))
    })
}

/// What a turn did, as far as checking its work goes.
#[derive(Debug, Default)]
pub struct Tracker {
    /// The code files written since the last run, in the order first written.
    pending: Vec<PathBuf>,
    /// The model was sent back already in this turn.
    sent: bool,
}

impl Tracker {
    /// One call, in the order it ran: a command (or a program) clears what was written before it; a write of a code
    /// file adds to it. `wrote`: the files it wrote.
    pub fn call(&mut self, tool: &str, wrote: &[PathBuf]) {
        if RUNS.contains(&tool) {
            self.pending.clear();
        }
        for p in wrote {
            if is_code(p) && !self.pending.contains(p) {
                self.pending.push(p.clone());
            }
        }
    }

    /// Code was written since the last run.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The note that sends the model back, once: code was written since the last run, `command` checks the project,
    /// the model can run one (`can_run`) and the mode is not plan mode.
    pub fn nudge(&mut self, command: Option<&str>, can_run: bool, planning: bool) -> Option<String> {
        let command = command?;
        if self.sent || self.pending.is_empty() || !can_run || planning {
            return None;
        }
        self.sent = true;
        let n = self.pending.len();
        Some(format!(
            "(Code Arena: you changed {n} {} and ran nothing after the last change. Run `{command}` and say what it gave, or say why you did not.)",
            if n == 1 { "file" } else { "files" }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("temp");
        for (name, body) in files {
            let p = d.path().join(name);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, body).expect("write");
        }
        d
    }

    #[test]
    fn the_command_follows_the_file_that_marks_the_project() {
        let at = |files: &[(&str, &str)]| test_command(dir(files).path());
        assert_eq!(at(&[("Cargo.toml", "[package]")]).as_deref(), Some("cargo test"));
        assert_eq!(at(&[("go.mod", "module x")]).as_deref(), Some("go test ./..."));
        assert_eq!(at(&[("package.json", r#"{"scripts":{"test":"jest"}}"#)]).as_deref(), Some("npm test --silent"));
        assert_eq!(at(&[("package.json", r#"{"scripts":{"build":"tsc"}}"#)]), None, "no test script");
        assert_eq!(
            at(&[("package.json", r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#)]),
            None
        );
        assert_eq!(at(&[("pytest.ini", "[pytest]")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(at(&[("pyproject.toml", "[tool.pytest.ini_options]")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(
            at(&[("tests/test_a.py", "import unittest\nclass T(unittest.TestCase): pass")]).as_deref(),
            Some("python3 -m unittest")
        );
        assert_eq!(at(&[("test_b.py", "def test_x():\n    assert 1")]).as_deref(), Some("python3 -m pytest -q"));
        assert_eq!(at(&[("main.py", "print(1)"), ("NOTES.md", "x")]), None, "no marker, no command");
        assert_eq!(at(&[]), None);
        // Nested: a marker below the root is not the project's.
        assert_eq!(at(&[("sub/Cargo.toml", "[package]")]), None);
    }

    #[test]
    fn only_code_counts() {
        for f in ["a.rs", "x/b.PY", "c.ts", "d.go"] {
            assert!(is_code(Path::new(f)), "{f}");
        }
        for f in ["NOTES.md", "FINAL.txt", "data.json", "x.csv", "Makefile", "a.toml"] {
            assert!(!is_code(Path::new(f)), "{f}");
        }
    }

    fn wrote(t: &mut Tracker, tool: &str, files: &[&str]) {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        t.call(tool, &files);
    }

    #[test]
    fn code_written_and_not_run_is_sent_back_once() {
        let mut t = Tracker::default();
        wrote(&mut t, "write_file", &["/p/a.py"]);
        wrote(&mut t, "edit_file", &["/p/b.py", "/p/a.py"]);
        let n = t.nudge(Some("python3 -m unittest"), true, false).expect("nudged");
        assert_eq!(
            n,
            "(Code Arena: you changed 2 files and ran nothing after the last change. Run `python3 -m unittest` and say what it gave, or say why you did not.)"
        );
        assert_eq!(t.nudge(Some("python3 -m unittest"), true, false), None, "at most once in a turn");
    }

    #[test]
    fn a_run_after_the_last_change_spares_the_turn_and_a_change_after_a_run_does_not() {
        let mut t = Tracker::default();
        wrote(&mut t, "write_file", &["/p/a.py"]);
        wrote(&mut t, "run_shell", &[]);
        assert_eq!(t.nudge(Some("cargo test"), true, false), None);
        wrote(&mut t, "write_file", &["/p/a.py"]);
        let n = t.nudge(Some("cargo test"), true, false).expect("changed after the run");
        assert!(n.starts_with("(Code Arena: you changed 1 file and ran nothing"), "{n}");
    }

    #[test]
    fn notes_no_command_no_shell_and_plan_mode_never_send_it_back() {
        let mut t = Tracker::default();
        wrote(&mut t, "write_file", &["/p/NOTES.md", "/p/FINAL.txt", "/p/data.json"]);
        assert_eq!(t.nudge(Some("cargo test"), true, false), None, "no code written");
        let mut t = Tracker::default();
        assert_eq!(t.nudge(Some("cargo test"), true, false), None, "a read-only turn");
        wrote(&mut t, "write_file", &["/p/a.rs"]);
        assert_eq!(t.nudge(None, true, false), None, "nothing to run");
        assert_eq!(t.nudge(Some("cargo test"), false, false), None, "no tool to run it with");
        assert_eq!(t.nudge(Some("cargo test"), true, true), None, "plan mode");
        assert!(t.nudge(Some("cargo test"), true, false).is_some(), "none of those spent it");
    }
}
