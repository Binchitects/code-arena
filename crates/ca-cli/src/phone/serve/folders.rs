//! The folders a new chat or task may be begun in from a phone (`phone_folders`): those the person trusts on the computer,
//! as sessions were worked in them or as they were trusted by name. A phone names no other.

use std::collections::HashSet;
use std::path::Path;

use ca_core::Paths;
use ca_session::Store;
use serde_json::{Value, json};

/// The most of them, as the message holds.
const MOST: usize = 200;

/// `phone_folders`: the last used first, each with the model its last session had.
pub fn listed(store: &Store, paths: &Paths) -> ca_session::Result<Value> {
    let mut all =
        store.folders()?.into_iter().map(|(at, model, used)| (at, Some(model), Some(used))).collect::<Vec<_>>();
    let had: HashSet<String> = all.iter().map(|f| f.0.clone()).collect();
    all.extend(named(&paths.data).into_iter().filter(|f| !had.contains(f)).map(|f| (f, None, None)));
    let good = |at: &str| crate::ide_trust::trusted(&paths.data, Path::new(at)) && Path::new(at).is_dir();
    let folders: Vec<Value> = all
        .into_iter()
        .filter(|(at, ..)| good(at))
        .take(MOST)
        .map(|(at, model, used)| {
            let name = Path::new(&at).file_name().map_or(at.clone(), |n| n.to_string_lossy().into_owned());
            json!({"path": at, "name": name, "model": model.filter(|m| !m.is_empty()), "used": used})
        })
        .collect();
    Ok(json!({"type": "phone_folders", "folders": folders}))
}

/// The folders the person's answers name (`trust.json`), whatever the answers are.
fn named(data: &Path) -> Vec<String> {
    let text = std::fs::read(data.join("trust.json")).unwrap_or_default();
    let kept: Value = serde_json::from_slice(&text).unwrap_or_default();
    kept["folders"].as_object().map(|f| f.keys().cloned().collect()).unwrap_or_default()
}

/// Whether a phone may begin something in `folder`, which must be one of [`listed`]: the model its last session had.
pub fn begins_in(store: &Store, paths: &Paths, folder: &str) -> ca_session::Result<Option<Option<String>>> {
    let all = listed(store, paths)?;
    let one = all["folders"].as_array().into_iter().flatten().find(|f| f["path"] == folder);
    Ok(one.map(|f| f["model"].as_str().map(str::to_string)))
}
