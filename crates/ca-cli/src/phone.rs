//! Phones: the computer's side of the Android app. One process (`code-arena phone serve`) answers the paired phones
//! while `phone.enabled` is on; programs with a session open lend it to that process. What is said is
//! docs/phone-protocol.md, and what phone and computer must have alike is `ca_phone::wire`.
//!
//! **While `phone.enabled` is off, and that is the default, nothing of it is there**: no code here listens, starts a
//! process or a thread, or writes a file. The door is there (`door.rs`: the process, pairing, signing in); what a phone
//! asks for behind it is not, and is told so.

use ca_settings::Settings;

pub mod addresses;
pub mod cert;
pub mod door;
#[allow(dead_code)]
pub mod flows;
#[allow(dead_code)]
pub mod follow;
#[allow(dead_code)]
pub mod lend;
#[allow(dead_code)]
pub mod list;
pub mod pair;
#[allow(dead_code)]
pub mod passes;
pub mod phones;
pub mod qr;
#[allow(dead_code)]
pub mod serve;
#[allow(dead_code)]
pub mod threads;

/// The folder in Code Arena's data for the computer's key and the paired phones. In no backup: another computer that
/// had the key would be this one to every phone (`backup.rs` looks).
pub const FOLDER: &str = "phone";

/// What `serve.rs` says for as long as it is not what stands behind the door (`door::Empty` does).
#[allow(dead_code)]
pub const NOT_YET: &str = "Phones cannot be connected in this version of Code Arena: the Android app is not there yet.";

/// Whether phones are answered: the person's `phone.enabled`, which a managed file can forbid. Every part asks this and
/// nothing else.
pub fn on(settings: &Settings) -> bool {
    settings.ide("phone.enabled", None) == true
}

#[cfg(test)]
mod tests {
    use ca_settings::Env;

    use super::*;

    #[test]
    fn only_the_person_switches_phones_on_and_off_is_the_default() {
        let dir = tempfile::tempdir().expect("folder");
        let file = |name: &str, text: &str| {
            let at = dir.path().join(name);
            std::fs::write(&at, text).expect("written");
            at
        };
        let (none, on) = (dir.path().join("none.json"), file("on.json", "{\"phone.enabled\": true}"));
        let env = || Env::from_pairs([]);
        assert!(!super::on(&Settings::load(&none, None, env())));
        assert!(super::on(&Settings::load(&on, None, env())));
        // A project's own file is not the person's.
        assert!(!super::on(&Settings::load(&none, Some(&on), env())));
        let odd = file("odd.json", "{\"phone.enabled\": \"true\"}");
        assert!(!super::on(&Settings::load(&odd, None, env())));
    }

    #[test]
    fn a_managed_file_that_forbids_phones_holds_over_the_persons_own() {
        let dir = tempfile::tempdir().expect("folder");
        let own = dir.path().join("settings.json");
        std::fs::write(&own, "{\"phone.enabled\": true}").expect("written");
        let managed = dir.path().join("managed.json");
        std::fs::write(&managed, "{\"phone.enabled\": false}").expect("written");
        let env = Env::from_pairs([("CODE_ARENA_MANAGED_SETTINGS", managed.to_str().expect("path"))]);
        let settings = Settings::load(&own, None, env);
        assert!(!on(&settings));
        assert!(settings.managed_lock("phone.enabled").is_some());
    }
}
