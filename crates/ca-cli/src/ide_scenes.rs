//! The scene of a page's day, for its empty places (`ca_core::season`; docs/scenes.md): the native window works that
//! out by itself. And whether the person wants none, which is the same in every face.
//!
//! - `scene_ask{day, hour, zone, languages}`: the page's own day, hour, time zone and languages, which are neither
//!   kept nor logged. Answered to it alone with `scene{day}`, and with a scene also `id`, `name`, `art`, `toy` (whether
//!   it can be played with) and `chosen` (whether it is one the person picked).
//! - `scene_not_today{day, id}`: none for the rest of that day; `until: "told"`: none until `until: "now"`. It is kept in
//!   the data folder's `scenes.json` and told to every face: `scene_quiet{not}`, and `scenes{not}` in `state`: the day,
//!   `told`, or empty.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ca_core::season::{self, Choice, Day, Where};
use ca_settings::Settings;
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send, send_to};

/// The file in the data folder: `{"day": "2027-03-18", "id": "nowruz"}`, or `{"until": "told"}`.
const FILE: &str = "scenes.json";
/// The most languages of a page that are looked at.
const LANGUAGES: usize = 16;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("scene_ask", Rule::Turn), ("scene_not_today", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let file = file_of(&sh.paths.data);
        match kind(m) {
            "scene_ask" => {
                let not = sh.kept.of::<Quiet>().read(&file);
                send_to(&sh.out, asked_by(m), scene(m, &crate::ide_settings::current(sh), &not));
            }
            "scene_not_today" => {
                if let Some(not) = sh.kept.of::<Quiet>().keep(&file, m) {
                    send(&sh.out, json!({"type": "scene_quiet", "not": not}));
                }
            }
            _ => return false,
        }
        true
    }

    fn state(sh: &Shared, _p: Option<&crate::session::Prepared>, v: &mut Value) {
        v["scenes"] = json!({"not": sh.kept.of::<Quiet>().read(&file_of(&sh.paths.data))});
    }
}

fn file_of(data: &Path) -> PathBuf {
    data.join(FILE)
}

/// What the person said last, in the file. It is read each time: another IDE under the same data folder may have
/// written it.
#[derive(Default)]
struct Quiet(Mutex<()>);

impl Quiet {
    /// The day the person wants no scene, `told`, or empty.
    fn read(&self, file: &Path) -> String {
        let kept = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
        if kept["until"] == "told" {
            return "told".into();
        }
        kept["day"].as_str().and_then(Day::parse).map(|d| d.to_string()).unwrap_or_default()
    }

    /// What `scene_not_today` says, kept; what it is now, or none when it said nothing that can be kept.
    fn keep(&self, file: &Path, m: &Value) -> Option<String> {
        let kept = match m["until"].as_str() {
            Some("told") => json!({"until": "told"}),
            Some("now") => json!({}),
            Some(_) => return None,
            None => {
                let day = m["day"].as_str().and_then(Day::parse)?;
                let id = m["id"].as_str().and_then(season::find).map(|s| s.id);
                json!({"day": day.to_string(), "id": id})
            }
        };
        let _one = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = crate::ide_view_state::replace(file, &format!("{kept:#}\n")) {
            crate::log::line(&format!("that no scene is wanted was not kept: {e}"));
        }
        Some(match m["until"].as_str() {
            Some("now") => String::new(),
            Some(until) => until.into(),
            None => kept["day"].as_str().unwrap_or_default().into(),
        })
    }
}

/// The `scene` a page is answered.
fn scene(m: &Value, settings: &Settings, not: &str) -> Value {
    let mut out = json!({"type": "scene", "day": m["day"]});
    let text = |v: Value| v.as_str().unwrap_or("").to_string();
    let show = text(settings.ide("codeArena.scenes.show", None));
    let Some(day) = m["day"].as_str().and_then(Day::parse) else { return out };
    if show == "off" || not == "told" || not == day.to_string() {
        return out;
    }
    let choice = Choice {
        region: text(settings.ide("codeArena.scenes.region", None)),
        days: match settings.ide("codeArena.scenes.days", None) {
            Value::Array(days) => days.into_iter().map(text).collect(),
            _ => Vec::new(),
        },
        pick: text(settings.ide("codeArena.scenes.pick", None)),
    };
    let at = Where {
        zone: text(m["zone"].clone()),
        country: String::new(),
        languages: m["languages"].as_array().into_iter().flatten().take(LANGUAGES).cloned().map(text).collect(),
    };
    let hour = m["hour"].as_u64().map_or(0, |h| h.min(23) as u8);
    let Some(today) = season::on(day, hour, &at, &choice) else { return out };
    let Some(art) = season::art::json(today.scene.id) else { return out };
    out["id"] = json!(today.scene.id);
    out["name"] = json!(today.scene.name);
    out["art"] = art;
    out["toy"] = json!(show != "still" && !today.still);
    out["chosen"] = json!(choice.pick.trim() == today.scene.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(text: &str) -> Settings {
        let home = tempfile::tempdir().expect("home");
        let file = home.path().join("settings.json");
        std::fs::write(&file, text).expect("settings");
        Settings::load(&file, None, ca_settings::Env::from_pairs([]))
    }

    #[test]
    fn a_page_is_told_the_scene_of_its_own_day_and_place() {
        let ask = |day: &str, zone: &str| json!({"type": "scene_ask", "day": day, "hour": 9, "zone": zone, "languages": ["en-US"]});
        let on = settings("{}");
        let said = scene(&ask("2027-03-21", "Asia/Tehran"), &on, "");
        assert_eq!(
            (&said["id"], &said["name"], &said["day"]),
            (&json!("nowruz"), &json!("Nowruz"), &json!("2027-03-21"))
        );
        assert_eq!((&said["toy"], &said["chosen"]), (&json!(true), &json!(false)));
        assert!(said["art"]["pieces"][0]["svg"].as_str().is_some_and(|s| s.starts_with("<svg")));
        assert!(said.to_string().len() < 64 * 1024, "small enough to be sent at once");
        // Nothing where there is none, on the day the person wants none, and once they said so.
        let none = |said: &Value| said["id"].is_null() && said["art"].is_null() && said["type"] == "scene";
        assert!(none(&scene(&ask("2027-05-10", "Asia/Tehran"), &on, "")));
        assert!(none(&scene(&ask("2027-03-21", "Asia/Tehran"), &on, "2027-03-21")));
        assert!(!none(&scene(&ask("2027-03-21", "Asia/Tehran"), &on, "2027-03-20")));
        assert!(none(&scene(&ask("2027-03-21", "Asia/Tehran"), &on, "told")));
        assert!(none(&scene(&json!({"type": "scene_ask"}), &on, "")));
        assert!(none(&scene(&ask("2027-02-30", "Asia/Tehran"), &on, "")));
    }

    #[test]
    fn the_persons_settings_hold_for_a_page_too() {
        let ask = json!({"day": "2027-03-21", "hour": 9, "zone": "Asia/Tehran", "languages": []});
        let id = |text: &str| scene(&ask, &settings(text), "")["id"].clone();
        assert_eq!(id(r#"{"codeArena.scenes.show": "off"}"#), Value::Null);
        assert_eq!(id(r#"{"codeArena.scenes.region": "DE"}"#), Value::Null);
        assert_eq!(id(r#"{"codeArena.scenes.days": ["-nowruz"]}"#), Value::Null);
        assert_eq!(scene(&ask, &settings(r#"{"codeArena.scenes.show": "still"}"#), "")["toy"], false);
        let picked = scene(&ask, &settings(r#"{"codeArena.scenes.pick": "winter"}"#), "");
        assert_eq!((&picked["id"], &picked["chosen"], &picked["toy"]), (&json!("winter"), &json!(true), &json!(true)));
    }

    #[test]
    fn that_no_scene_is_wanted_is_kept_for_the_next_driver_until_the_person_says_otherwise() {
        let data = tempfile::tempdir().expect("data");
        let file = file_of(data.path());
        let quiet = Quiet::default();
        assert_eq!(quiet.read(&file), "");
        let day = json!({"type": "scene_not_today", "day": "2027-03-21", "id": "nowruz"});
        assert_eq!(quiet.keep(&file, &day).as_deref(), Some("2027-03-21"));
        assert_eq!(Quiet::default().read(&file), "2027-03-21");
        assert_eq!(quiet.keep(&file, &json!({"until": "told"})).as_deref(), Some("told"));
        assert_eq!(Quiet::default().read(&file), "told");
        // What says no day and nothing else changes nothing.
        for m in [json!({}), json!({"day": "soon"}), json!({"until": "later"}), json!({"day": 3})] {
            assert_eq!(quiet.keep(&file, &m), None, "{m}");
        }
        assert_eq!(quiet.read(&file), "told");
        assert_eq!(quiet.keep(&file, &json!({"until": "now", "day": "2027-03-22"})).as_deref(), Some(""));
        assert_eq!(Quiet::default().read(&file), "");
        // A file that is not ours to read is as none.
        std::fs::write(&file, "not json").expect("w");
        assert_eq!(quiet.read(&file), "");
    }
}
