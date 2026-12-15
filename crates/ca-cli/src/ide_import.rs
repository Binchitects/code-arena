//! The IDE's import of the person's setup from another editor on this computer (`import.rs` does the work and keeps
//! its rules: read-only toward the other editor, nothing of the person's overwritten, no secret).
//!
//! - `import_scan{first?}` [T] is answered with `import_plan{first, editors:[{id, name, path, items}], asked?}`: the
//!   editors found and what each has, item by item (`{id, kind, label, will, why, left}`). With `first` it is the
//!   first-run question, asked once: once asked, it is answered with `asked: true` and no editors.
//! - `import_apply{editor, items}` [T] copies those items of that editor's and is answered with
//!   `import_done{editor, done, kept, failed}`; the settings files are looked at again by `ide_settings`.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::import::{Target, apply, config_base, editors, first_time, plan};

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("import_scan", Rule::Turn), ("import_apply", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let k = kind(m).to_string();
        if !Self::MESSAGES.iter().any(|(name, _)| *name == k) {
            return false;
        }
        let (home, out, m) = (sh.home.clone().or_else(dirs::home_dir), sh.out.clone(), m.clone());
        let to = Target { config: sh.paths.config.clone(), data: sh.paths.data.clone() };
        // The other editors' files are read on a thread of the pool's, never on the driver's loop.
        tokio::task::spawn_blocking(move || send(&out, answer(home.as_deref(), &to, &k, &m)));
        true
    }
}

/// A message's reply.
fn answer(home: Option<&std::path::Path>, to: &Target, k: &str, m: &Value) -> Value {
    match k {
        "import_scan" => {
            let first = m["first"] == true;
            if first && !first_time(&to.data) {
                return json!({"type": "import_plan", "first": true, "asked": true, "editors": []});
            }
            let editors = home.map(|h| plan(h, to)).unwrap_or_default();
            json!({"type": "import_plan", "first": first, "editors": editors})
        }
        _ => {
            let id = m["editor"].as_str().unwrap_or("");
            let items: Vec<String> =
                m["items"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
            let found = home.map(|h| editors(h, &config_base(h))).unwrap_or_default();
            match found.iter().find(|e| e.id == id) {
                Some(ed) => {
                    let mut r = apply(ed, to, &items).json();
                    r["type"] = json!("import_done");
                    r["editor"] = json!(id);
                    r
                }
                None => json!({"type": "import_done", "editor": id, "done": [], "kept": [],
                               "failed": [format!("{id} is not on this computer")]}),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_run_question_is_answered_once_and_an_unknown_editor_is_said() {
        let d = tempfile::tempdir().expect("temp");
        let to = Target { config: d.path().join("config"), data: d.path().join("data") };
        let home = d.path().join("home");
        let first = answer(Some(&home), &to, "import_scan", &json!({"first": true}));
        assert_eq!((first["first"].as_bool(), first["asked"].as_bool()), (Some(true), None), "{first}");
        let again = answer(Some(&home), &to, "import_scan", &json!({"first": true}));
        assert_eq!(again, json!({"type": "import_plan", "first": true, "asked": true, "editors": []}));
        let asked = answer(Some(&home), &to, "import_scan", &json!({}));
        assert_eq!(asked["first"], json!(false), "asked from the palette: always answered");
        let r = answer(Some(&home), &to, "import_apply", &json!({"editor": "nope", "items": ["settings"]}));
        assert!(r["failed"][0].as_str().is_some_and(|f| f.contains("nope")), "{r}");
    }
}
