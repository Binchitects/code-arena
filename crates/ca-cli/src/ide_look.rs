//! The window's theme for a page: the theme in force with its colours, and one chosen there. A file a page saves that
//! is too long for one message comes here too, in parts ([`parts`]).
//!
//! - `look_ask{dark, high_contrast}` [T] says how the page's system is, and is answered with `look` (below) for that
//!   page alone; the page is told again whenever a setting makes its look another (and not when one does not). With `preview: NAME` it is
//!   answered with that theme (`look{preview}`), for a picker, and nothing is kept.
//! - `look_choose{theme}` [T] writes what the window's theme picker writes: `workbench.colorTheme` by the theme's name,
//!   then `window.autoDetectColorScheme` off when it was on. The page is answered `look` at once, with the theme it
//!   chose; a name no theme has is `refused{of, reason}`. Any face may choose: each of them may write those two
//!   settings itself (`set_setting`), so there is nothing here to keep from one.
//!
//! `look{theme, id, kind, colors, tokenColors, names, follows, accessible}`: `theme` is the name, `kind` is dark,
//! light, hc or hcLight, `colors` and `tokenColors` are VS Code's with the hard-to-read ones raised as the window
//! raises them, `names` every theme there is to choose (`{name, kind, from?}`), `follows` whether it goes with the
//! system, and `accessible` what the accessibility settings ask of a page: `{contrast, focus, colors, motion}`, each
//! true or false.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use ca_settings::Settings;
use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Shared, asked_by, kind, send_to};
use crate::ide_files::Side;

mod parts;

/// The faces told again when a setting changes, at most: the newest stay.
const MOST_FACES: usize = 64;

/// How a page's system is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct System {
    dark: bool,
    contrast: bool,
}

/// The pages that asked, and a theme chosen that the settings do not say yet (a turn may hold them back).
#[derive(Default)]
struct Looks {
    faces: BTreeMap<u64, System>,
    /// What each face was last told, as a sum of the message: the same again is not said.
    told: BTreeMap<u64, u64>,
    chosen: Option<String>,
}

#[derive(Default)]
struct Kept(Mutex<Looks>);

impl Kept {
    fn looks(&self) -> MutexGuard<'_, Looks> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The settings a look is made of.
struct Said {
    auto: bool,
    setting: String,
    dark: String,
    light: String,
    follow_contrast: bool,
    accessible: Value,
}

fn said(s: &Settings) -> Said {
    let text = |v: Value| v.as_str().unwrap_or("").to_string();
    Said {
        auto: s.ide("window.autoDetectColorScheme", None) == true,
        setting: s.string(&ca_settings::schema::COLOR_THEME).unwrap_or_default(),
        dark: text(s.ide("workbench.preferredDarkColorTheme", None)),
        light: text(s.ide("workbench.preferredLightColorTheme", None)),
        follow_contrast: s.ide("window.autoDetectHighContrast", None) == true,
        accessible: json!({
            "contrast": s.ide("codeArena.accessibility.contrast", None) == "more",
            "focus": s.ide("codeArena.accessibility.focusRings", None) == "strong",
            "colors": s.ide("codeArena.accessibility.colorBlindColors", None) == true,
            "motion": s.ide("workbench.reduceMotion", None) == "on",
        }),
    }
}

/// The theme a page of such a system shows: one chosen and not kept yet; else, while the theme goes with the system,
/// high contrast when the system asks for it; else the one the window shows. A theme the person chose by name stays
/// theirs on a system that asks for more contrast too, as in the window.
fn in_force(all: &[ca_themes::Theme], said: &Said, chosen: Option<&str>, system: System) -> ca_themes::Theme {
    let name = match chosen {
        Some(c) => c,
        None if system.contrast && said.follow_contrast && said.auto => {
            if system.dark {
                "Dark High Contrast"
            } else {
                "Light High Contrast"
            }
        }
        None => ca_themes::in_force(said.auto, system.dark, &said.setting, &said.dark, &said.light),
    };
    ca_themes::chosen(all, name, system.dark)
}

fn message(all: &[ca_themes::Theme], theme: &ca_themes::Theme, said: &Said, chosen: bool) -> Value {
    let names: Vec<Value> = all
        .iter()
        .map(|t| {
            let mut n = json!({"name": t.name(), "kind": t.kind()});
            if t.json["from"].is_string() {
                n["from"] = t.json["from"].clone();
            }
            n
        })
        .collect();
    json!({
        "type": "look",
        "theme": theme.name(),
        "id": theme.id,
        "kind": theme.kind(),
        "colors": theme.json["colors"],
        "tokenColors": theme.json["tokenColors"],
        "names": names,
        "follows": said.auto && !chosen,
        "accessible": said.accessible,
    })
}

/// Every theme there is: the built-in ones, then the person's own.
fn themes(folders: &[(String, PathBuf)]) -> Vec<ca_themes::Theme> {
    let own = crate::ide_themes::all(folders)
        .into_iter()
        .map(|json| ca_themes::Theme { id: json["id"].as_str().unwrap_or_default().to_string(), json });
    ca_themes::built_in().into_iter().chain(own).collect()
}

/// Reads the themes off the driver's loop (their folders may be slow), then answers.
fn with_themes(sh: &Shared, answer: impl FnOnce(&Shared, &[ca_themes::Theme]) + Send + 'static) {
    let sh = sh.clone();
    tokio::task::spawn_blocking(move || {
        let all = themes(&crate::ide_themes::folders(&sh.paths.config, sh.home.as_deref(), sh.workspace.root()));
        answer(&sh, &all);
    });
}

/// Says the look to these faces as it is when they are told: the state is held meanwhile, so of two answers made at
/// once the later one is the newer. A face that asked (`to`) is answered whatever it was told before; the others
/// hear only a look that is another than their last, so a setting that changes no look costs a page nothing.
fn tell(sh: &Shared, all: &[ca_themes::Theme], to: Option<u64>) {
    let kept = sh.kept.of::<Kept>();
    let mut looks = kept.looks();
    let said = said(&crate::ide_settings::current(sh));
    for (face, look) in looks_to_say(&mut looks, all, &said, to) {
        send_to(&sh.out, Some(face), look);
    }
}

fn looks_to_say(looks: &mut Looks, all: &[ca_themes::Theme], said: &Said, to: Option<u64>) -> Vec<(u64, Value)> {
    use std::hash::{Hash, Hasher};
    let mut out = Vec::new();
    // Faces of the same system get the same look: made once.
    let mut made: Vec<(System, Value, u64)> = Vec::new();
    let faces: Vec<(u64, System)> =
        looks.faces.iter().filter(|(f, _)| to.is_none_or(|t| t == **f)).map(|(f, s)| (*f, *s)).collect();
    for (face, system) in faces {
        if !made.iter().any(|(s, _, _)| *s == system) {
            let theme = in_force(all, said, looks.chosen.as_deref(), system);
            let look = message(all, &theme, said, looks.chosen.is_some());
            let mut sum = std::collections::hash_map::DefaultHasher::new();
            look.to_string().hash(&mut sum);
            made.push((system, look, sum.finish()));
        }
        let Some((_, look, sum)) = made.iter().find(|(s, _, _)| *s == system) else { continue };
        if looks.told.insert(face, *sum) != Some(*sum) || to == Some(face) {
            out.push((face, look.clone()));
        }
    }
    out
}

/// The settings changed: the pages that asked are told their look again.
pub fn changed(sh: &Shared) {
    if !sh.kept.of::<Kept>().looks().faces.is_empty() {
        with_themes(sh, |sh, all| tell(sh, all, None));
    }
}

fn ask(sh: &Shared, m: &Value) {
    let face = asked_by(m);
    if let Some(name) = m["preview"].as_str() {
        let (name, dark) = (name.to_string(), m["dark"] == true);
        with_themes(sh, move |sh, all| {
            let theme = ca_themes::chosen(all, &name, dark);
            let mut look = message(all, &theme, &said(&crate::ide_settings::current(sh)), true);
            look["preview"] = json!(name);
            send_to(&sh.out, face, look);
        });
        return;
    }
    // The driver itself asks nothing.
    let Some(face) = face else { return };
    {
        let kept = sh.kept.of::<Kept>();
        let mut looks = kept.looks();
        looks.faces.insert(face, System { dark: m["dark"] == true, contrast: m["high_contrast"] == true });
        while looks.faces.len() > MOST_FACES {
            if let Some((gone, _)) = looks.faces.pop_first() {
                looks.told.remove(&gone);
            }
        }
    }
    with_themes(sh, move |sh, all| tell(sh, all, Some(face)));
}

fn choose(sh: &Shared, m: &Value) {
    let (asked, face) = (m["theme"].as_str().unwrap_or("").to_string(), asked_by(m));
    with_themes(sh, move |sh, all| {
        let Some(theme) = ca_themes::named(all, &asked) else {
            let reason = format!("No theme is named \"{asked}\".");
            send_to(&sh.out, face, json!({"type": "refused", "of": "look_choose", "reason": reason}));
            return;
        };
        let name = theme.name().to_string();
        sh.kept.of::<Kept>().looks().chosen = Some(name.clone());
        tell(sh, all, None);
        // In the order the window writes them: the theme before following the system is turned off, so the setting
        // from before is never the one in force in between.
        sh.post(json!({"type": "set_setting", "key": ca_settings::schema::COLOR_THEME.key, "value": name}));
        if said(&crate::ide_settings::current(sh)).auto {
            sh.post(json!({"type": "set_setting", "key": "window.autoDetectColorScheme", "value": false}));
        }
        sh.post(json!({"type": "_look_kept", "theme": name}));
    });
}

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("look_ask", Rule::Turn),
        ("look_choose", Rule::Turn),
        ("_look_kept", Rule::Queue),
        ("save_part", Rule::Side),
    ];

    fn side(side: &Side, m: &Value) -> bool {
        parts::take(side, m);
        true
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "look_ask" => ask(sh, m),
            _ => choose(sh, m),
        }
        true
    }

    /// The settings of a theme chosen were written, or refused (a turn kept them back till now): what they say holds.
    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        let sh = ctx.sh.clone();
        {
            let kept = sh.kept.of::<Kept>();
            let mut looks = kept.looks();
            // Another was chosen since: its own turn comes.
            if looks.chosen.as_deref() == m["theme"].as_str() {
                looks.chosen = None;
            }
        }
        changed(&sh);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(auto: bool, setting: &str) -> Said {
        Said {
            auto,
            setting: setting.into(),
            dark: "Code Arena Dark".into(),
            light: "Code Arena Light".into(),
            follow_contrast: true,
            accessible: json!({}),
        }
    }

    #[test]
    fn a_page_with_the_settings_untouched_gets_the_windows_theme_as_its_system_is() {
        let s = said(&Settings::default());
        let all = ca_themes::built_in();
        let of = |dark, contrast| in_force(&all, &s, None, System { dark, contrast }).name().to_string();
        assert_eq!(of(true, false), "Code Arena Dark");
        assert_eq!(of(false, false), "Code Arena Light");
        assert_eq!(of(true, true), "Dark High Contrast");
        assert_eq!(of(false, true), "Light High Contrast");
    }

    #[test]
    fn a_theme_chosen_by_name_stays_on_a_system_that_asks_for_more_contrast() {
        let all = ca_themes::built_in();
        let loud = System { dark: true, contrast: true };
        // What choosing one writes: the theme's name, and following the system off.
        assert_eq!(in_force(&all, &with(false, "Nord"), None, loud).name(), "Nord");
        assert_eq!(in_force(&all, &with(true, "Nord"), Some("Nord"), loud).name(), "Nord");
        // Following the system again, it is the system's contrast again; not with the setting for it off.
        assert_eq!(in_force(&all, &with(true, "Nord"), None, loud).name(), "Dark High Contrast");
        let quiet = Said { follow_contrast: false, ..with(true, "Nord") };
        assert_eq!(in_force(&all, &quiet, None, loud).name(), "Code Arena Dark");
    }

    #[test]
    fn a_page_is_told_a_look_once_and_again_only_when_it_is_another_or_asked_for() {
        let all = ca_themes::built_in();
        let mut looks = Looks::default();
        looks.faces.insert(1, System { dark: true, contrast: false });
        looks.faces.insert(2, System { dark: false, contrast: false });
        let faces = |said: &[(u64, Value)]| {
            said.iter().map(|(f, m)| (*f, m["theme"].as_str().unwrap_or("").to_string())).collect::<Vec<_>>()
        };
        let auto = with(true, "");
        let first = looks_to_say(&mut looks, &all, &auto, None);
        assert_eq!(faces(&first), [(1, "Code Arena Dark".to_string()), (2, "Code Arena Light".to_string())]);
        // A setting that changes no look: nothing is said. The face that asks is answered all the same.
        assert!(looks_to_say(&mut looks, &all, &auto, None).is_empty());
        assert_eq!(faces(&looks_to_say(&mut looks, &all, &auto, Some(2))), [(2, "Code Arena Light".to_string())]);
        // Another theme for the light system only: only that page hears of it.
        let other = Said { light: "Nord Light".into(), ..with(true, "") };
        assert_eq!(faces(&looks_to_say(&mut looks, &all, &other, None)), [(2, "Nord Light".to_string())]);
        // An accessibility setting is part of the look.
        let still = Said { accessible: json!({"motion": true}), ..other };
        assert_eq!(looks_to_say(&mut looks, &all, &still, None).len(), 2);
    }

    #[test]
    fn a_theme_by_an_older_name_and_one_chosen_and_not_kept_yet_are_shown() {
        let all = ca_themes::built_in();
        let dark = System { dark: true, contrast: false };
        assert_eq!(in_force(&all, &with(false, "Default Dark Modern"), None, dark).name(), "Dark Modern");
        assert_eq!(in_force(&all, &with(false, "GitHub Dark Default"), None, dark).name(), "GitHub Dark");
        assert_eq!(in_force(&all, &with(true, ""), Some("Nord Light"), dark).name(), "Nord Light");
    }

    #[test]
    fn every_built_in_theme_is_offered_by_name_and_drawn_with_its_colours_made_readable() {
        let all = themes(&[]);
        let s = with(false, "Solarized Light");
        let theme = in_force(&all, &s, None, System::default());
        let m = message(&all, &theme, &s, false);
        assert_eq!(m["names"].as_array().map(Vec::len), Some(34));
        assert_eq!((&m["type"], &m["theme"], &m["kind"]), (&json!("look"), &json!("Solarized Light"), &json!("light")));
        assert_eq!(m["colors"], ca_themes::chosen(&all, "Solarized Light", true).json["colors"]);
        assert!(m["tokenColors"].as_array().is_some_and(|t| !t.is_empty()));
    }
}
