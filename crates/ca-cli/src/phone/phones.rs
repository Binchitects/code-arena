//! The paired phones: kept in the data folder's `phone/phones.json`, for the person alone, with the port phones are
//! answered on. Written by the phone process, and by `code-arena phone remove` when that one is not there (it holds the
//! process' lock meanwhile).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::names::{RIGHTS, Right};
use serde::{Deserialize, Serialize};

/// A paired phone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    /// `wire::keys::phone_id` of `who`.
    pub id: String,
    pub name: String,
    /// Its public keys, SPKI in DER, in base64.
    pub who: String,
    pub yes: String,
    /// `look`, `answer`, `work`.
    pub rights: Vec<String>,
    /// Milliseconds since 1970.
    pub added: i64,
    #[serde(default)]
    pub seen: i64,
}

impl Phone {
    pub fn right(&self) -> Right {
        Right::of(self.rights.iter().map(String::as_str))
    }

    /// Its key "who"; empty when the file was spoilt, and then no signature is its.
    pub fn who(&self) -> Vec<u8> {
        STANDARD.decode(&self.who).unwrap_or_default()
    }

    pub fn yes(&self) -> Vec<u8> {
        STANDARD.decode(&self.yes).unwrap_or_default()
    }

    /// When it was last here, or was paired.
    pub fn last(&self) -> i64 {
        self.seen.max(self.added)
    }
}

/// The names of `right` and of those it holds: how a phone's rights are kept and told.
pub fn named(right: Right) -> Vec<String> {
    RIGHTS.iter().filter(|name| Right::of([**name]) <= right).map(|name| name.to_string()).collect()
}

/// The file's name in the folder of phones.
pub const FILE: &str = "phones.json";
/// The most phones, as the list that is told holds.
pub const MOST: usize = 100;

/// What the file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    #[serde(default)]
    pub format: u32,
    /// Chosen once, so that a firewall's rule stays right; 0 before that.
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub phones: Vec<Phone>,
}

const FORMAT: u32 = 1;

impl Kept {
    /// None where there is no file. One that cannot be read is said and never taken for an empty one: it would be
    /// written over with the next phone.
    pub fn read(folder: &Path) -> Result<Option<Kept>, String> {
        let file = folder.join(FILE);
        let said = |e: String| format!("{}: {e}", file.display());
        match std::fs::read(&file) {
            Ok(bytes) => {
                let kept: Kept = serde_json::from_slice(&bytes).map_err(|e| said(e.to_string()))?;
                if kept.format > FORMAT {
                    return Err(said("written by a newer Code Arena".into()));
                }
                Ok(Some(kept))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(said(e.to_string())),
        }
    }

    pub fn keep(&self, folder: &Path) -> Result<(), String> {
        let file = folder.join(FILE);
        let text = serde_json::to_vec_pretty(&Kept { format: FORMAT, ..self.clone() }).map_err(|e| e.to_string())?;
        ca_core::durable::write_private(&file, &text).map_err(|e| format!("{}: {e}", file.display()))
    }

    pub fn find(&self, id: &str) -> Option<&Phone> {
        self.phones.iter().find(|p| p.id == id)
    }

    /// The phone a person means by its name or its id. More of one name are told apart by their ids.
    pub fn meant(&self, name: &str) -> Result<&Phone, String> {
        if let Some(p) = self.find(name) {
            return Ok(p);
        }
        let name = name.trim();
        let same: Vec<&Phone> = self.phones.iter().filter(|p| p.name.eq_ignore_ascii_case(name)).collect();
        match same[..] {
            [] => Err(format!("There is no phone {}: code-arena phone list says which there are.", shown(name))),
            [one] => Ok(one),
            _ => {
                let all: Vec<String> = same.iter().map(|p| format!("  {}", p.id)).collect();
                Err(format!(
                    "{} phones are called {}. Say which by its id:\n{}",
                    same.len(),
                    shown(name),
                    all.join("\n")
                ))
            }
        }
    }
}

/// Whether the phone of this name, as it is [`shown`], was taken away since or may not write any more. What cannot be
/// read lets nothing begin. Where there is no list, no phone was ever taken from it.
pub fn gone(data: &Path, name: &str) -> bool {
    match Kept::read(&folder(data)) {
        Ok(Some(kept)) => !kept.phones.iter().any(|p| shown(&p.name) == name && p.right() >= Right::Work),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// The folder of the computer's key and the phones, made for the person alone.
pub fn folder(data: &Path) -> PathBuf {
    data.join(super::FOLDER)
}

/// A phone's own words (its name) as they may be shown and kept: one line, what is hidden in them written out.
pub fn shown(name: &str) -> String {
    let line = ca_pets::names::line(name, 60);
    let line = if line.is_empty() { "A phone with no name".to_string() } else { line };
    ca_phone::wire::shape::cut(&line, 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone(id: &str, name: &str) -> Phone {
        let (id, name) = (id.to_string(), name.to_string());
        Phone { id, name, who: String::new(), yes: String::new(), rights: named(Right::Look), added: 5, seen: 0 }
    }

    #[test]
    fn a_right_is_kept_with_those_it_holds() {
        assert_eq!(named(Right::Work), ["look", "answer", "work"]);
        assert_eq!(named(Right::Look), ["look"]);
        assert!(named(Right::Nobody).is_empty());
        assert_eq!(phone("a", "b").right(), Right::Look);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_said_and_never_an_empty_list() {
        let folder = tempfile::tempdir().expect("folder");
        assert_eq!(Kept::read(folder.path()), Ok(None));
        let kept = Kept { format: 1, port: 20001, phones: vec![phone("a", "Pixel 8")] };
        kept.keep(folder.path()).expect("kept");
        assert_eq!(Kept::read(folder.path()), Ok(Some(kept)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(folder.path().join(FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for spoilt in ["", "{\"phones\": 1}", "{\"format\": 2}"] {
            std::fs::write(folder.path().join(FILE), spoilt).expect("written");
            assert!(Kept::read(folder.path()).is_err(), "{spoilt}");
        }
    }

    #[test]
    fn a_phone_is_meant_by_its_name_and_two_of_one_name_by_their_ids() {
        let phones = vec![phone("a1", "Pixel 8"), phone("b2", "Old"), phone("c3", "Pixel 8")];
        let kept = Kept { phones, ..Kept::default() };
        assert_eq!(kept.meant("old").map(|p| p.id.as_str()), Ok("b2"));
        assert_eq!(kept.meant("c3").map(|p| p.id.as_str()), Ok("c3"));
        let two = kept.meant("Pixel 8").expect_err("two");
        assert!(two.contains("a1") && two.contains("c3"), "{two}");
        assert!(kept.meant("Nokia").is_err());
    }

    #[test]
    fn a_name_is_one_line_with_nothing_hidden_in_it() {
        assert_eq!(shown(" Pixel\n8 "), "Pixel 8");
        assert_eq!(shown("a\u{202e}b\u{1b}[2J"), "a<U+202E>b<U+001B>[2J");
        assert_eq!(shown(" \n"), "A phone with no name");
        assert!(shown(&"é".repeat(64)).len() <= 64);
    }
}
