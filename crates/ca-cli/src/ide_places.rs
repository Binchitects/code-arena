//! Where the IDE's own small windows were last put on the screen (the PET's now; a floating view's can take a key of
//! its own), kept for the person, not for a folder: in the data folder's `places.json`, `{"pet": {"x": 1200, "y":
//! 80}}`, written to a temporary file and renamed over the one before. A window clamps what it reads to the
//! monitors it finds when it opens; this keeps only where it was.
//!
//! - `state` carries `places{KEY: {x, y}}`: each window's place as last kept, in the screen's logical pixels.
//! - `place_keep{key, x, y}` [T]: a window's place kept. A key is a short name (`pet`, `float:files`) of at most 64
//!   letters, digits and `:._-`; at most [`MOST`] are kept. Not answered: the next `state` says it.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind};

/// The file in the data folder.
const FILE: &str = "places.json";
/// The most places kept.
pub const MOST: usize = 32;
/// The farthest a place may be from the screen's origin, either way.
const FAR: f64 = 1.0e6;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("place_keep", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) != "place_keep" {
            return false;
        }
        // Kept at once, as a folder's look is (`keep_view_state`): a file of a few lines, written when a move ends.
        if let Some((key, x, y)) = place_of(m) {
            sh.kept.of::<Places>().keep(&file_of(&sh.paths.data), &key, x, y);
        }
        true
    }

    fn state(sh: &Shared, _p: Option<&crate::session::Prepared>, v: &mut Value) {
        v["places"] = Value::Object(sh.kept.of::<Places>().all(&file_of(&sh.paths.data)));
    }
}

fn file_of(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// The places kept in the data folder now, for a face that has no session (`resident`).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn kept(data: &Path) -> Map<String, Value> {
    read(&file_of(data))
}

/// What a `place_keep` asks to keep, kept in the data folder.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn keep(data: &Path, m: &Value) {
    if let Some((key, x, y)) = place_of(m) {
        Places::default().keep(&file_of(data), &key, x, y);
    }
}

/// The places in hand, read from the file the first time they are asked for. A keep reads the file again and writes
/// it under the same lock, so two keeps write in the order they were made, each with all that was kept before it,
/// here or by another IDE under the same data folder.
#[derive(Default)]
pub struct Places(Mutex<Option<Map<String, Value>>>);

impl Places {
    fn held(&self) -> std::sync::MutexGuard<'_, Option<Map<String, Value>>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every place kept.
    pub fn all(&self, file: &Path) -> Map<String, Value> {
        self.held().get_or_insert_with(|| read(file)).clone()
    }

    /// Place `key` kept at `x`, `y` and written through. A new key past [`MOST`] is not kept.
    pub fn keep(&self, file: &Path, key: &str, x: f64, y: f64) {
        let mut held = self.held();
        let all = held.insert(read(file));
        let at = json!({"x": x, "y": y});
        if all.get(key) == Some(&at) || (!all.contains_key(key) && all.len() >= MOST) {
            return;
        }
        all.insert(key.to_string(), at);
        let text = serde_json::to_string_pretty(&Value::Object(all.clone())).unwrap_or_default();
        if let Err(e) = crate::ide_view_state::replace(file, &text) {
            crate::log::line(&format!("a window's place was not kept: {e}"));
        }
    }
}

/// The places a file holds that are places: none from a file that is not there or not an object.
fn read(file: &Path) -> Map<String, Value> {
    let Some(Value::Object(all)) = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()) else {
        return Map::new();
    };
    all.into_iter()
        .filter_map(|(k, v)| {
            let (x, y) = point(&v)?;
            fits(&k).then(|| (k, json!({"x": x, "y": y})))
        })
        .take(MOST)
        .collect()
}

/// A key a place may be kept under.
fn fits(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || ":._-".contains(c))
}

/// `{x, y}`, when both are numbers on the screen's plane.
fn point(v: &Value) -> Option<(f64, f64)> {
    let (x, y) = (v["x"].as_f64()?, v["y"].as_f64()?);
    (x.is_finite() && y.is_finite() && x.abs() <= FAR && y.abs() <= FAR).then_some((x, y))
}

/// What `place_keep` asks to keep, when it is a place.
fn place_of(m: &Value) -> Option<(String, f64, f64)> {
    let key = m["key"].as_str().filter(|k| fits(k))?;
    let (x, y) = point(m)?;
    Some((key.to_string(), x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_kept_is_read_back_by_the_next_driver_and_only_places_are_kept() {
        let data = tempfile::tempdir().expect("data");
        let file = file_of(data.path());
        let first = Places::default();
        assert!(first.all(&file).is_empty(), "nothing kept yet");
        first.keep(&file, "pet", 1200.0, 80.5);
        first.keep(&file, "float:files", -1900.0, 10.0);
        first.keep(&file, "pet", 1210.0, 90.0);
        // Another driver, later: the same places, the last of each.
        let later = Places::default().all(&file);
        assert_eq!(later.get("pet"), Some(&json!({"x": 1210.0, "y": 90.0})));
        assert_eq!(later.get("float:files"), Some(&json!({"x": -1900.0, "y": 10.0})));
        let left: Vec<_> = std::fs::read_dir(data.path()).expect("dir").flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(FILE)], "written by a rename");
        // What is not a place is not taken from a message, nor from the file.
        for m in [
            json!({"type": "place_keep", "key": "pet", "x": "1", "y": 2}),
            json!({"type": "place_keep", "key": "../pet", "x": 1, "y": 2}),
            json!({"type": "place_keep", "key": "", "x": 1, "y": 2}),
            json!({"type": "place_keep", "key": "pet", "x": 1, "y": 1.0e9}),
            json!({"type": "place_keep", "x": 1, "y": 2}),
        ] {
            assert_eq!(place_of(&m), None, "{m}");
        }
        assert_eq!(place_of(&json!({"key": "pet", "x": 3, "y": -4})), Some(("pet".into(), 3.0, -4.0)));
        std::fs::write(&file, r#"{"pet": {"x": 5, "y": 6}, "bad key": {"x": 1, "y": 1}, "w": {"x": null}}"#)
            .expect("w");
        assert_eq!(Value::Object(read(&file)), json!({"pet": {"x": 5.0, "y": 6.0}}));
        std::fs::write(&file, "not json").expect("w");
        assert!(read(&file).is_empty());
    }

    #[test]
    fn two_ides_under_one_data_folder_keep_each_other_s_places() {
        let data = tempfile::tempdir().expect("data");
        let file = file_of(data.path());
        let (one, two) = (Places::default(), Places::default());
        assert!(one.all(&file).is_empty() && two.all(&file).is_empty(), "both have read it");
        one.keep(&file, "pet", 1.0, 2.0);
        two.keep(&file, "float:files", 3.0, 4.0);
        one.keep(&file, "pet", 5.0, 6.0);
        let all = Places::default().all(&file);
        assert_eq!(all.get("pet"), Some(&json!({"x": 5.0, "y": 6.0})));
        assert_eq!(all.get("float:files"), Some(&json!({"x": 3.0, "y": 4.0})), "the other's place kept");
    }

    #[test]
    fn no_more_than_the_most_places_are_kept_but_a_kept_one_still_moves() {
        let data = tempfile::tempdir().expect("data");
        let file = file_of(data.path());
        let p = Places::default();
        for n in 0..MOST + 5 {
            p.keep(&file, &format!("float:v{n}"), n as f64, 0.0);
        }
        assert_eq!(Places::default().all(&file).len(), MOST);
        p.keep(&file, "float:v0", 99.0, 1.0);
        assert_eq!(Places::default().all(&file).get("float:v0"), Some(&json!({"x": 99.0, "y": 1.0})));
        assert!(!Places::default().all(&file).contains_key("pet"));
    }
}
