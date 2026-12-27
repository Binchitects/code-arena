//! What this computer remembers of each host, in `remote-known.json` of the data folder (its owner's alone): the
//! host's system, the folders opened there, where its models are asked, which chats are the host's and why the last
//! connect failed. No secret is in it. `remote-hosts.json` goes on naming the hosts connected to, the latest first.
//!
//! Every window writes to the one file: a change reads it, changes it and writes it whole under a lock, so that two
//! windows lose nothing of each other's. A field this version does not know is kept as it was.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const FILE: &str = "remote-known.json";

/// The most folders kept of a host, and the most chats.
const MOST_FOLDERS: usize = 10;
const MOST_CHATS: usize = 500;
/// The most characters kept of why a connect failed.
const MOST_WHY: usize = 300;

/// One host, by its label (`Target::label`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Its system, as `uname -s` and `uname -m` said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// Where its models are asked, when the person chose (`remote_model`'s `choice`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The folders opened there, the latest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// The chats in Arena that a window on this host made or picked, by their ids, the latest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chats: Vec<String>,
    /// Why the last connect to it failed; none once it is connected to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// What another version wrote.
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

impl Known {
    pub fn opened(&mut self, folder: &str) {
        first(&mut self.folders, folder, MOST_FOLDERS);
    }

    /// The last connect failed with these words, some of which may be the host's own: a line of them is kept.
    pub fn failed(&mut self, why: &str) {
        self.failed = Some(why.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MOST_WHY).collect());
    }

    pub fn has_chat(&mut self, id: &str) {
        first(&mut self.chats, id, MOST_CHATS);
    }
}

fn first(all: &mut Vec<String>, one: &str, most: usize) {
    all.retain(|o| o != one);
    all.insert(0, one.to_string());
    all.truncate(most);
}

fn read(data: &Path) -> BTreeMap<String, Value> {
    std::fs::read(data.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// What is remembered of `host`: nothing of one never connected to.
pub fn of(data: &Path, host: &str) -> Known {
    each(data).remove(host).unwrap_or_default()
}

/// Every host something is remembered of.
pub fn each(data: &Path) -> BTreeMap<String, Known> {
    read(data).into_iter().filter_map(|(h, v)| Some((h, serde_json::from_value(v).ok()?))).collect()
}

/// What is remembered of `host` changed by `change`, and written when it is another then. It waits for a window that
/// writes just now.
pub fn change(data: &Path, host: &str, change: impl FnOnce(&mut Known)) -> std::io::Result<()> {
    std::fs::create_dir_all(data)?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(FILE).with_extension("lock"))?;
    lock.lock()?;
    let done = (|| {
        let mut all = read(data);
        let was: Known = all.get(host).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        let mut now = was.clone();
        change(&mut now);
        if now == was {
            return Ok(());
        }
        all.insert(host.to_string(), serde_json::to_value(&now)?);
        ca_core::durable::write_private(&data.join(FILE), &serde_json::to_vec_pretty(&all)?)
    })();
    // By name: a program being started has the file open for a moment.
    let _ = lock.unlock();
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_windows_that_write_at_once_lose_nothing_of_each_other_s() {
        let d = tempfile::tempdir().expect("temp");
        let data = d.path().join("data");
        std::thread::scope(|s| {
            for window in 0..2 {
                let data = &data;
                s.spawn(move || {
                    for n in 0..20 {
                        change(data, "dev@box", |k| k.has_chat(&format!("{window}-{n}"))).expect("written");
                        change(data, &format!("host{window}"), |k| k.opened(&format!("/f{n}"))).expect("written");
                    }
                });
            }
        });
        assert_eq!(of(&data, "dev@box").chats.len(), 40);
        for window in 0..2 {
            let folders = of(&data, &format!("host{window}")).folders;
            assert_eq!((folders.len(), folders[0].as_str()), (MOST_FOLDERS, "/f19"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.join(FILE)).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "its owner's alone");
        }
    }

    #[test]
    fn what_another_version_wrote_is_kept_and_an_unknown_host_is_nothing() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join(FILE), r#"{"box": {"os": "Linux", "later": [1]}, "odd": 3}"#).expect("write");
        assert_eq!(of(d.path(), "elsewhere"), Known::default());
        assert_eq!(of(d.path(), "odd"), Known::default());
        change(d.path(), "box", |k| k.model = Some("lend".into())).expect("written");
        let text = std::fs::read_to_string(d.path().join(FILE)).expect("read");
        let all: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(all["box"], serde_json::json!({"os": "Linux", "model": "lend", "later": [1]}));
        assert_eq!(all["odd"], 3);
    }
}
