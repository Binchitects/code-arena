//! `code-arena phone` with phones off, which is how Code Arena comes: every command says so, and leaves nothing behind.
//! What the commands do with phones on is `phone_door.rs`'s.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn phone(home: &Path, words: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.arg("phone").args(words).current_dir(home).env("CODE_ARENA_HOME", home.join("own")).stdin(Stdio::null());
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
fn with_phones_off_no_command_starts_or_makes_anything() {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("own/config");
    std::fs::create_dir_all(&config).expect("config");
    // The default, and switched off by hand.
    for settings in ["{}\n", "{\"phone.enabled\": false}\n"] {
        std::fs::write(config.join("settings.json"), settings).expect("settings");
        for (words, ok, says) in [
            (&["off"][..], true, "nothing listens"),
            (&["add"], false, "code-arena phone on"),
            (&["add", "--again"], false, "code-arena phone on"),
            (&["list"], true, "No phone is paired"),
            (&["list", "--json"], true, "[]"),
            (&["remove", "Pixel 8"], false, "no phone"),
            (&["remove", "--all"], false, "No phone"),
            (&["status"], true, "switched off"),
            (&["status", "--json"], true, "\"on\":false"),
            (&["serve"], false, "switched off"),
        ] {
            let out = phone(home.path(), words);
            assert_eq!(out.status.success(), ok, "{words:?}: {out:?}");
            let (said, no) = if ok { (&out.stdout, &out.stderr) } else { (&out.stderr, &out.stdout) };
            assert!(String::from_utf8_lossy(said).contains(says), "{words:?}: {out:?}");
            assert!(no.is_empty(), "{words:?}: {out:?}");
        }
        assert!(files(home.path()).is_empty(), "{:?}", files(home.path()));
        assert_eq!(std::fs::read_to_string(config.join("settings.json")).expect("read"), settings);
    }
}
