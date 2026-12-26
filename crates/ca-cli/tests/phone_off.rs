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

/// The program taken away and put there again, as a package manager does at every update: with phones off nothing of
/// phones is made, started, kept or said. An entry at login that was left over goes, and does not come back.
#[cfg(target_os = "linux")]
#[test]
fn with_phones_off_taking_the_program_away_and_putting_it_back_starts_and_makes_nothing() {
    let dir = tempfile::tempdir().expect("home");
    let own = |name: &str| dir.path().join(name);
    std::fs::create_dir_all(own("config/code-arena")).expect("config");
    std::fs::create_dir_all(own("bin")).expect("bin");
    // The two programs side by side, as every package has them. A process of its own writes them: a file that is open
    // for writing in this one, and so in whatever another test starts just then, cannot be run.
    for (built, name) in
        [(env!("CARGO_BIN_EXE_code-arena"), "code-arena"), (env!("CARGO_BIN_EXE_code-arena-ide"), "code-arena-ide")]
    {
        assert!(Command::new("cp").arg(built).arg(own("bin").join(name)).status().expect("cp runs").success());
    }
    let run = |word: &str| {
        let mut c = Command::new(own("bin/code-arena"));
        c.arg(word).env_remove("CODE_ARENA_HOME").env("HOME", dir.path()).env("XDG_CONFIG_HOME", own("config"));
        c.env("XDG_DATA_HOME", own("data")).env("NO_COLOR", "1").stdin(Stdio::null());
        let out = c.current_dir(dir.path()).output().expect("runs");
        assert!(out.status.success(), "{word}: {out:?}");
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).to_lowercase()
    };
    let settings = own("config/code-arena/settings.json");
    for text in ["{}\n", "{\"phone.enabled\": false, \"phone.atLogin\": true}\n"] {
        std::fs::write(&settings, text).expect("settings");
        for word in ["uninstall", "install", "uninstall", "install"] {
            let said = run(word);
            assert!(!said.contains("phone"), "{word}: {said}");
            assert!(files(dir.path()).is_empty(), "{word}: {:?}", files(dir.path()));
        }
        assert_eq!(std::fs::read_to_string(&settings).expect("read"), text);

        let entry = own("config/autostart/code-arena-phone.desktop");
        std::fs::create_dir_all(entry.parent().expect("a folder")).expect("autostart");
        std::fs::write(&entry, "[Desktop Entry]\nType=Application\nExec=true\n").expect("an entry");
        assert!(run("uninstall").contains("no longer comes when you log in"));
        assert!(!entry.exists());
        let said = run("install");
        assert!(!said.contains("phone"), "{said}");
        assert!(files(dir.path()).is_empty(), "{:?}", files(dir.path()));
    }
}
