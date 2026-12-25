//! `code-arena phone` in a version that has no app yet: every command says so, and leaves nothing behind.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn phone(home: &Path, words: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.arg("phone").args(words).current_dir(home).env("CODE_ARENA_HOME", home.join("own"));
    c.output().expect("run")
}

fn files(under: &Path) -> Vec<PathBuf> {
    let Ok(all) = std::fs::read_dir(under) else { return Vec::new() };
    all.flatten()
        .map(|e| e.path())
        .flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] })
        .filter(|p| p.to_string_lossy().contains("phone"))
        .collect()
}

#[test]
fn every_command_says_that_it_is_not_there_yet_and_changes_nothing() {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("own/config");
    std::fs::create_dir_all(&config).expect("config");
    // Switched on by hand: nothing begins by it either.
    let settings = "{\"phone.enabled\": true}\n";
    std::fs::write(config.join("settings.json"), settings).expect("settings");
    for words in [
        &["on"][..],
        &["off"],
        &["add"],
        &["add", "--again"],
        &["list"],
        &["list", "--json"],
        &["remove", "Pixel 8"],
        &["remove", "--all"],
        &["status"],
        &["status", "--json"],
        &["serve"],
    ] {
        let out = phone(home.path(), words);
        assert!(!out.status.success(), "{words:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("not there yet"), "{words:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{words:?}");
    }
    assert!(files(home.path()).is_empty(), "{:?}", files(home.path()));
    assert_eq!(std::fs::read_to_string(config.join("settings.json")).expect("read"), settings);
}
