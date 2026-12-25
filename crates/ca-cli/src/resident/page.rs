//! What the card asks that needs no session, answered by the process that stays from the person's files: its
//! settings, the themes, where it was put, the characters. A card that only lies there has no driver.

use std::path::PathBuf;

use ca_core::Paths;
use ca_settings::{Env, Settings};
use serde_json::{Value, json};

use crate::{ide_pets, ide_places, ide_settings, ide_themes};

/// Whose files are read.
#[derive(Clone, Debug)]
pub struct Person {
    pub paths: Paths,
    /// The home folder; none when `CODE_ARENA_HOME` says that all of it is elsewhere.
    pub home: Option<PathBuf>,
}

impl Person {
    pub fn here() -> Person {
        let env = Env::from_process();
        let home = if env.get("CODE_ARENA_HOME").is_some() { None } else { dirs::home_dir() };
        Person { paths: crate::app::paths(), home }
    }

    /// The person's settings as their file has them now: no project's are read.
    pub fn settings(&self) -> Settings {
        Settings::load(&self.paths.settings_file(), None, Env::from_process())
    }

    /// The folder its own tasks work in when no other is meant: beside Code Arena's data, never inside. What holds the
    /// folder a session works in is not hidden from its commands (`Sandbox::new`), and the data is.
    pub fn own_folder(&self) -> PathBuf {
        self.paths.data.with_file_name("code-arena-pet")
    }

    /// The `settings` the card's parts read theirs from.
    pub fn settings_message(&self) -> Value {
        let none = self.own_folder();
        ide_settings::message(&self.settings(), &ide_settings::Files::of(&self.paths, &none))
    }

    /// The answer to a message of the card's, or none when it is not one of these. It may take a while (a character
    /// drawn).
    pub fn answer(&self, m: &Value) -> Option<Value> {
        let settings = self.settings();
        Some(match m["type"].as_str()? {
            "hello" | "state" => json!({"type": "state", "folder": "", "version": ca_core::VERSION, "messages": [],
                "running": false, "theme": settings.string(&ca_settings::schema::COLOR_THEME),
                "places": ide_places::kept(&self.paths.data)}),
            "settings" => self.settings_message(),
            "themes" => {
                let none = self.own_folder();
                let folders = ide_themes::folders(&self.paths.config, self.home.as_deref(), &none);
                json!({"type": "themes", "items": ide_themes::all(&folders)})
            }
            "pets" | "pet_strip" => {
                let folders = ide_pets::folders(&self.paths, self.home.as_deref());
                ide_pets::shown(&folders, m, &settings)
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_of_its_own_leaves_code_arenas_data_hidden_from_its_commands() {
        let d = tempfile::tempdir().expect("temp");
        let paths = Paths { config: d.path().join("config"), data: d.path().join("data") };
        let own = Person { paths: paths.clone(), home: None }.own_folder();
        for p in [&paths.config, &paths.data, &own] {
            std::fs::create_dir_all(p).expect("made");
        }
        let private = [paths.config.clone(), paths.data.clone()];
        let kind = ca_tools::sandbox::Kind::SandboxExec;
        let s = ca_tools::sandbox::Sandbox::new(kind, true, &[own], &[], None, &private, None);
        let real = std::fs::canonicalize(&paths.data).expect("there");
        assert!(s.hidden.contains(&real), "{:?}", s.hidden);
    }
}
