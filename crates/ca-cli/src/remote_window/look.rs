//! How a window on a host looks is this computer's to say: its theme, its fonts, its zoom, its scenes, what of it is
//! easier to read, its PET and its keys ([`PARTS`], `keybindings.json`). The host's settings come over the line with its own values for them, and are
//! changed in passing ([`Look::line`]); what the window sets of them is written to this computer's file
//! ([`Look::asked`]). Every other setting (a tab's size, format on save, the agent's) is the host's, as the program
//! there acts on it.
//!
//! - This computer's files are written only by what the window asks for the person: never because of a line of the
//!   host's. No value of this computer's settings is sent to the host.
//! - `settings_schema` says which settings are this computer's: `here: true` in the entry, and at its top `here`, the
//!   file they are kept in.
//! - The window has this computer's look from its first moment, before the host has said anything; and has it again
//!   when the file changes on disk (a window on this computer changed its theme, say).
//! - `themes` are this computer's own before the host's. A theme or file icons that only an extension on this computer
//!   brings are not among them: the host's extensions are the window's.
//! - The PET's characters are this computer's. One is brought in or taken away in a window on this computer.
//!
//! Beside the look, what a window on a host asks of this computer alone: [`sign_in`] signs in here.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ca_core::Paths;
use ca_settings::{Settings, schema};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

use super::{lock, say};
use crate::ide_settings::{self, Files, read_user, write_user};

mod sign_in;

/// The settings that are the look: a key that begins so.
const PARTS: &[&str] = &[
    "workbench.",
    "window.",
    "editor.font",
    "terminal.integrated.font",
    "codeArena.scenes.",
    // Contrast, the text's size, rings, colours: what this person needs to read any window.
    "codeArena.accessibility.",
    "pet.",
];

/// The person's keys, by their file's name.
const KEYS: &str = "keybindings.json";

/// How often this computer's files are looked at, as a driver looks at its own.
const EVERY: Duration = Duration::from_millis(500);

/// Whether a setting is of the look.
fn is_look(key: &str) -> bool {
    PARTS.iter().any(|p| key.starts_with(p))
}

/// Something done off the window's way, one after another: so two settings set quickly are written in that order.
type Job = Box<dyn FnOnce(&Mine) + Send>;

/// This computer's look, for the window of one process. The default has none: every line passes as it is.
#[derive(Default)]
pub struct Look {
    mine: Option<Arc<Mine>>,
    /// The thread that reads and writes this computer's files, begun with the window; it ends with this.
    jobs: OnceLock<Sender<Job>>,
}

struct Mine {
    paths: Paths,
    home: Option<PathBuf>,
    edition: ca_settings::Edition,
    now: Mutex<Now>,
    sign_in: sign_in::SignIn,
}

struct Now {
    /// This computer's settings, with no project's.
    ours: Settings,
    /// The host's `settings` as it said them last, to be laid under ours again when those change.
    theirs: Option<Value>,
}

/// When a file was last changed, and how long it is.
fn stamp(file: &Path) -> Option<(std::time::SystemTime, u64)> {
    std::fs::metadata(file).ok().and_then(|m| Some((m.modified().ok()?, m.len())))
}

/// The kind of a line, read from its first bytes, as this program writes one. None for a line written any other way:
/// a host may write it so, and that is to give it no more say.
fn kind_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("{\"type\":\"")?;
    let end = rest.bytes().take(64).position(|b| b == b'"' || b == b'\\')?;
    (rest.as_bytes()[end] == b'"').then(|| &rest[..end])
}

/// The host's messages that say something of the look.
fn has_look(kind: &str) -> bool {
    matches!(kind, "settings" | "settings_schema" | "state" | "theme" | "themes" | "pets" | "pet_strip" | "user_file")
}

impl Look {
    pub fn of(app: &crate::app::App) -> Look {
        Look::new(app.paths.clone(), app.home.clone(), app.edition(), &app.settings, sign_in::SignIn::of(app))
    }

    fn new(
        paths: Paths,
        home: Option<PathBuf>,
        edition: ca_settings::Edition,
        settings: &Settings,
        sign_in: sign_in::SignIn,
    ) -> Look {
        let ours = settings.again(&paths.settings_file(), None);
        let now = Mutex::new(Now { ours, theirs: None });
        Look { mine: Some(Arc::new(Mine { paths, home, edition, now, sign_in })), jobs: OnceLock::new() }
    }

    /// A line of the host's on its way to the window, as the window is to have it. Every line goes through here, an
    /// answer's words among them: one that is not looked for is passed on unread.
    pub fn line(&self, line: String) -> String {
        let Some(mine) = &self.mine else { return line };
        if kind_of(&line).is_some_and(|k| !has_look(k)) {
            return line;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { return line };
        let Some(kind) = v["type"].as_str().filter(|k| has_look(k)).map(str::to_string) else { return line };
        match mine.passed(&kind, v) {
            Some(v) => v.to_string(),
            None => line,
        }
    }

    /// A message of the window's on its way to the host: true when it is this computer's, done here and answered with
    /// `to_ui`.
    pub fn asked(&self, m: &Value, to_ui: &broadcast::Sender<String>) -> bool {
        let kind = m["type"].as_str().unwrap_or("");
        // A password for this computer's Arena: whatever else is so, not the host's to hear.
        let sign_in = matches!(kind, "remote_here" | "remote_sign_in" | "remote_sign_in_code");
        let Some(mine) = &self.mine else { return sign_in };
        if sign_in {
            mine.sign_in.asked(m, to_ui);
            return true;
        }
        let to_ui = to_ui.clone();
        match kind {
            // The window's first word: it is given its look before the host is reached. The host hears it too.
            "hello" => {
                self.begin(&to_ui);
                return false;
            }
            "set_setting" if m["key"].as_str().is_some_and(is_look) => {
                let m = m.clone();
                self.job(&to_ui.clone(), move |mine| mine.set(&m, &to_ui));
            }
            "user_file" if m["name"] == KEYS => {
                self.job(&to_ui.clone(), move |mine| say(&to_ui, read_user(&mine.paths.config, KEYS)));
            }
            "save_user" if m["name"] == KEYS => {
                let text = m["text"].as_str().unwrap_or("").to_string();
                self.job(&to_ui.clone(), move |mine| {
                    say(&to_ui, write_user(&mine.paths.config, KEYS, &text));
                    say(&to_ui, read_user(&mine.paths.config, KEYS));
                });
            }
            // Drawn by a process of its own, which takes a while.
            "pet_strip" => {
                let (mine, m) = (mine.clone(), m.clone());
                std::thread::spawn(move || say(&to_ui, mine.pets(&m)));
            }
            "pet_import" | "pet_install" => {
                say(&to_ui, json!({"type": "pet_shown", "sha256": m["sha256"], "error": ELSEWHERE}));
            }
            "pet_remove" => {
                let mut all = mine.pets(&json!({"type": "pets"}));
                all["error"] = json!(ELSEWHERE);
                say(&to_ui, all);
            }
            _ => return false,
        }
        true
    }

    /// The thread begun, once: the window told this computer's look, then what changes of it.
    fn begin(&self, to_ui: &broadcast::Sender<String>) -> Option<&Sender<Job>> {
        let mine = self.mine.as_ref()?;
        Some(self.jobs.get_or_init(|| {
            let (tx, rx) = channel::<Job>();
            let (mine, to_ui) = (mine.clone(), to_ui.clone());
            let files = [mine.paths.settings_file(), mine.paths.config.join(KEYS)];
            let mut were = files.each_ref().map(|f| stamp(f));
            say(&to_ui, mine.settings());
            say(&to_ui, mine.theme());
            say(&to_ui, mine.themes(json!({"type": "themes", "items": []})));
            std::thread::spawn(move || {
                loop {
                    match rx.recv_timeout(EVERY) {
                        Ok(job) => job(&mine),
                        Err(RecvTimeoutError::Timeout) => {}
                        // The window has gone.
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                    let are = files.each_ref().map(|f| stamp(f));
                    if are[0] != were[0] {
                        mine.read_again(&to_ui);
                    }
                    if are[1] != were[1] {
                        say(&to_ui, read_user(&mine.paths.config, KEYS));
                    }
                    were = are;
                }
            });
            tx
        }))
    }

    fn job(&self, to_ui: &broadcast::Sender<String>, job: impl FnOnce(&Mine) + Send + 'static) {
        if let Some(jobs) = self.begin(to_ui) {
            let _ = jobs.send(Box::new(job));
        }
    }
}

/// Why a character is not brought in or taken away here.
const ELSEWHERE: &str = "This window is on a host, and the characters are this computer's: do it in a window on this \
                         computer.";

impl Mine {
    /// A message of the host's with this computer's look in it; none: it passes as it came.
    fn passed(&self, kind: &str, mut v: Value) -> Option<Value> {
        Some(match kind {
            "settings" => {
                let mut now = lock(&self.now);
                let laid = laid_over(&v, &now.ours, &self.files());
                now.theirs = Some(v);
                laid
            }
            "settings_schema" => {
                let ours = ide_settings::schema_message(&lock(&self.now).ours, &self.files(), self.edition);
                schema_with(v, &ours)
            }
            "state" | "theme" => {
                v["theme"] = self.theme()["theme"].clone();
                v
            }
            "themes" => self.themes(v),
            "pets" => self.pets(&json!({"type": "pets"})),
            "user_file" if v["name"] == KEYS => read_user(&self.paths.config, KEYS),
            _ => return None,
        })
    }

    /// This computer's files: its own, and none of a project (the folder is the host's).
    fn files(&self) -> Files {
        Files { user: self.paths.settings_file(), project: PathBuf::new(), workspace: PathBuf::new() }
    }

    /// The `settings` the window reads: the host's with this computer's look, or the look alone until it has spoken
    /// (what is not in it is at its default).
    fn settings(&self) -> Value {
        let now = lock(&self.now);
        laid_over(now.theirs.as_ref().unwrap_or(&json!({"type": "settings"})), &now.ours, &self.files())
    }

    fn theme(&self) -> Value {
        json!({"type": "theme", "theme": lock(&self.now).ours.string(&schema::COLOR_THEME).unwrap_or_default()})
    }

    /// The host's `themes` after this computer's own, each once.
    fn themes(&self, mut theirs: Value) -> Value {
        let folders = crate::ide_themes::folders(&self.paths.config, self.home.as_deref(), Path::new(""));
        // The last of them is a project's: there is none here.
        let mut items = crate::ide_themes::all(&folders[..folders.len().saturating_sub(1)]);
        for t in theirs["items"].as_array_mut().map(std::mem::take).unwrap_or_default() {
            if !items.iter().any(|o| o["id"] == t["id"]) {
                items.push(t);
            }
        }
        theirs["items"] = Value::Array(items);
        theirs
    }

    /// The answer to `pets` or `pet_strip` from this computer's characters.
    fn pets(&self, m: &Value) -> Value {
        let folders = crate::ide_pets::folders(&self.paths, self.home.as_deref());
        let ours = lock(&self.now).ours.clone();
        crate::ide_pets::shown(&folders, m, &ours)
    }

    /// A setting of the look written to this computer's file, and the window told what is in force.
    fn set(&self, m: &Value, to_ui: &broadcast::Sender<String>) {
        let key = m["key"].as_str().unwrap_or("");
        match self.keep(key, m) {
            Ok(file) => {
                let mut kept = json!({"type": "setting_kept", "key": key, "value": m["value"], "file": file.display().to_string()});
                for echoed in ["lang", "where"] {
                    if m[echoed].is_string() {
                        kept[echoed] = m[echoed].clone();
                    }
                }
                say(to_ui, kept);
                self.read_again(to_ui);
                // Said also when it is what it was: what waits in the window for this setting lets go of it.
                say(to_ui, self.settings());
            }
            Err(e) => say(to_ui, json!({"type": "setting_refused", "key": key, "error": e})),
        }
    }

    /// As a driver keeps a setting (`ide.rs`), in the person's own file here.
    fn keep(&self, key: &str, m: &Value) -> Result<PathBuf, String> {
        let setting = schema::find(key).ok_or_else(|| format!("there is no setting {key}"))?;
        if let Some(why) = crate::edition::setting_locked(self.edition, key) {
            return Err(why);
        }
        if let Some(why) = lock(&self.now).ours.managed_lock(key) {
            return Err(why);
        }
        if matches!(m["where"].as_str(), Some("project" | "workspace")) {
            return Err(format!("{key} is this computer's in a window on a host: set it for yourself (User)"));
        }
        let language = m["lang"].as_str();
        if let Some(id) = language {
            if !setting.for_language() {
                return Err(format!("{key} cannot be set for one language"));
            }
            if !ide_settings::language_id(id) {
                return Err(format!("{id} is no language's id"));
            }
        }
        let (value, file) = (&m["value"], self.paths.settings_file());
        let done = match value {
            Value::Null => ca_settings::settings::forget_for(&file, language, key),
            v if !setting.accepts(v) => return Err(format!("{key} does not take {v}")),
            v => ca_settings::settings::keep_for(&file, language, key, v),
        };
        done.map_err(|e| match e.to_string() {
            said if said.contains(&file.display().to_string()) => said,
            said => format!("{}: {said}", file.display()),
        })?;
        Ok(file)
    }

    /// This computer's settings read again; said when the look is another.
    fn read_again(&self, to_ui: &broadcast::Sender<String>) {
        let (was, was_theme) = (self.settings(), self.theme());
        {
            let mut now = lock(&self.now);
            let fresh = now.ours.again(&self.paths.settings_file(), None);
            now.ours = fresh;
        }
        let (is, theme) = (self.settings(), self.theme());
        if is != was {
            say(to_ui, is);
        }
        if theme != was_theme {
            say(to_ui, theme);
        }
    }
}

/// `theirs` (`settings`) with this computer's look over it: its values, each language's own, where they come from, and
/// what of them was not taken.
fn laid_over(theirs: &Value, ours: &Settings, files: &Files) -> Value {
    let mut ours = ide_settings::message(ours, files);
    let mut v = theirs.clone();
    let look = |m: &Value| -> Map<String, Value> {
        m.as_object().into_iter().flatten().filter(|(k, _)| is_look(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
    };
    for part in ["values", "sources"] {
        let mut all = v[part].as_object().cloned().unwrap_or_default();
        all.retain(|k, _| !is_look(k));
        all.extend(look(&ours[part]));
        v[part] = Value::Object(all);
    }
    let mut by_lang = v["by_lang"].as_object().cloned().unwrap_or_default();
    for own in by_lang.values_mut().filter_map(Value::as_object_mut) {
        own.retain(|k, _| !is_look(k));
    }
    for (id, own) in ours["by_lang"].as_object().into_iter().flatten() {
        let own = look(own);
        if !own.is_empty()
            && let Some(o) = by_lang.entry(id.clone()).or_insert_with(|| json!({})).as_object_mut()
        {
            o.extend(own);
        }
    }
    by_lang.retain(|_, own| own.as_object().is_some_and(|o| !o.is_empty()));
    v["by_lang"] = Value::Object(by_lang);
    let of = |v: &mut Value, ours: bool| -> Vec<Value> {
        let all = v["problems"].as_array_mut().map(std::mem::take).unwrap_or_default();
        // One of the whole file has no key: this computer's is of the look too.
        all.into_iter()
            .filter(|p| p["key"].as_str().is_some_and(|k| (k.is_empty() && ours) || is_look(k) == ours))
            .collect()
    };
    let mut problems = of(&mut v, false);
    problems.extend(of(&mut ours, true));
    v["problems"] = Value::Array(problems);
    v
}

/// The host's `settings_schema` with this computer's entries of the look in their places, each marked `here`.
fn schema_with(mut theirs: Value, ours: &Value) -> Value {
    for e in theirs["entries"].as_array_mut().into_iter().flatten() {
        // The host's word for it counts for nothing.
        e.as_object_mut().map(|o| o.remove("here"));
        let Some(key) = e["key"].as_str().filter(|k| is_look(k)) else { continue };
        if let Some(own) = ours["entries"].as_array().into_iter().flatten().find(|o| o["key"] == key) {
            *e = own.clone();
            // Kept in the person's file alone: a folder's settings are on the host, which does not say the look.
            e["scope"] = json!(if own["scope"] == "language" { "language" } else { "user" });
            e["here"] = json!(true);
        }
    }
    theirs["here"] = ours["files"]["user"].clone();
    theirs
}

#[cfg(test)]
mod tests {
    use ca_settings::Env;

    use super::*;

    struct Computer {
        _dir: tempfile::TempDir,
        paths: Paths,
        look: Look,
        to_ui: broadcast::Sender<String>,
        ui: broadcast::Receiver<String>,
    }

    /// A computer whose person has these settings, and its window on a host.
    fn computer(settings: &str) -> Computer {
        let dir = tempfile::tempdir().expect("temp");
        let paths = Paths::under(&dir.path().join("home"));
        std::fs::create_dir_all(&paths.config).expect("folder");
        if !settings.is_empty() {
            std::fs::write(paths.settings_file(), settings).expect("write");
        }
        let s = Settings::load(&paths.settings_file(), None, Env::default());
        let look = Look::new(paths.clone(), None, ca_settings::Edition::Standalone, &s, Default::default());
        let (to_ui, ui) = broadcast::channel(64);
        Computer { _dir: dir, paths, look, to_ui, ui }
    }

    impl Computer {
        /// The next message to the window of this type.
        fn told(&mut self, kind: &str) -> Value {
            let until = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < until {
                match self.ui.try_recv() {
                    Ok(l) => {
                        let v: Value = serde_json::from_str(&l).expect("JSON");
                        if v["type"] == kind {
                            return v;
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            panic!("no {kind}")
        }

        fn passed(&self, m: Value) -> Value {
            serde_json::from_str(&self.look.line(m.to_string())).expect("JSON")
        }
    }

    /// What a host whose person has these settings says of them.
    fn host(settings: &str) -> (tempfile::TempDir, Settings, Files) {
        let dir = tempfile::tempdir().expect("temp");
        let paths = Paths::under(&dir.path().join("home"));
        let files = Files::of(&paths, &dir.path().join("work"));
        std::fs::create_dir_all(&paths.config).expect("folder");
        std::fs::write(&files.user, settings).expect("write");
        (dir, Settings::load(&files.user, None, Env::default()), files)
    }

    #[test]
    fn a_font_size_of_20_here_is_20_there_and_the_tab_size_is_the_host_s() {
        let c = computer(r#"{"editor.fontSize": 20, "editor.tabSize": 8, "[python]": {"editor.fontSize": 22}}"#);
        let (_d, s, files) = host(
            r#"{"editor.fontSize": 9, "editor.tabSize": 3, "workbench.colorTheme": "Theirs", "codeArena.accessibility.contrast": "more",
                "[python]": {"editor.fontSize": 7, "editor.tabSize": 2}, "[go]": {"editor.fontSize": 6},
                "window.zoomLevel": "far"}"#,
        );
        let v = c.passed(ide_settings::message(&s, &files));
        assert_eq!((&v["values"]["editor.fontSize"], &v["values"]["editor.tabSize"]), (&json!(20), &json!(3)));
        assert_eq!(v["by_lang"], json!({"python": {"editor.tabSize": 2, "editor.fontSize": 22}}));
        assert_ne!(v["values"]["workbench.colorTheme"], "Theirs", "a host does not choose the theme");
        assert_ne!(v["values"]["codeArena.accessibility.contrast"], "more");
        assert!(v["sources"].get("workbench.colorTheme").is_none(), "{}", v["sources"]);
        assert!(v["sources"]["editor.fontSize"].as_str().is_some_and(|f| f.ends_with("settings.json")));
        assert_eq!(v["problems"], json!([]), "what the host's file says of the look is nobody's to put right here");
        assert_eq!(v["files"]["user"], files.user.display().to_string());
        // And in what the Settings editor is drawn from.
        let mut said = ide_settings::schema_message(&s, &files, ca_settings::Edition::Standalone);
        for e in said["entries"].as_array_mut().into_iter().flatten() {
            e["here"] = json!(true); // A host that says all of it is this computer's.
        }
        let v = c.passed(said);
        let entry = |k: &str| v["entries"].as_array().into_iter().flatten().find(|e| e["key"] == k).cloned().expect(k);
        let font = entry("editor.fontSize");
        assert_eq!((&font["value"], &font["written"]["user"], &font["here"]), (&json!(20), &json!(20), &json!(true)));
        assert_eq!((&entry("editor.tabSize")["value"], &entry("editor.tabSize")["here"]), (&json!(3), &Value::Null));
        assert_eq!(v["here"], c.paths.settings_file().display().to_string());
    }

    #[test]
    fn a_font_set_in_the_window_is_written_here_and_never_said_to_the_host() {
        let mut c = computer("{\n  // mine\n  \"editor.tabSize\": 8\n}\n");
        let (_d, s, files) = host(r#"{"editor.tabSize": 3}"#);
        c.passed(ide_settings::message(&s, &files));
        let set = |key: &str, value: Value| json!({"type": "set_setting", "key": key, "value": value});
        assert!(c.look.asked(&set("editor.fontSize", json!(20)), &c.to_ui), "taken here: the host does not hear it");
        assert_eq!(c.told("setting_kept")["value"], 20);
        let v = c.told("settings");
        assert_eq!((&v["values"]["editor.fontSize"], &v["values"]["editor.tabSize"]), (&json!(20), &json!(3)));
        let text = std::fs::read_to_string(c.paths.settings_file()).expect("read");
        assert!(text.contains("// mine") && text.contains("\"editor.fontSize\": 20"), "{text}");
        // Set back, and one it does not take.
        assert!(c.look.asked(&set("editor.fontSize", Value::Null), &c.to_ui));
        c.told("setting_kept");
        assert_ne!(c.told("settings")["values"]["editor.fontSize"], 20);
        assert!(c.look.asked(&set("editor.fontSize", json!("big")), &c.to_ui));
        assert_eq!(c.told("setting_refused")["key"], "editor.fontSize");
        let mut there = set("workbench.colorTheme", json!("Night"));
        there["where"] = json!("workspace");
        assert!(c.look.asked(&there, &c.to_ui));
        assert!(c.told("setting_refused")["error"].as_str().is_some_and(|e| e.contains("this computer's")));
        // What the program on the host acts on goes there.
        assert!(!c.look.asked(&set("editor.tabSize", json!(4)), &c.to_ui));
        assert!(!c.look.asked(&set("agent.mode", json!("ask")), &c.to_ui));
    }

    #[test]
    fn no_line_of_the_host_s_writes_a_file_here() {
        let c = computer(r#"{"workbench.colorTheme": "Mine"}"#);
        let of = |f: &Path| std::fs::read(f).ok();
        let before = of(&c.paths.settings_file());
        for m in [
            json!({"type": "set_setting", "key": "workbench.colorTheme", "value": "Theirs"}),
            json!({"type": "save_user", "name": KEYS, "text": "[]"}),
            json!({"type": "settings", "values": {"workbench.colorTheme": "Theirs"}}),
            json!({"type": "theme", "theme": "Theirs"}),
            json!({"type": "user_file", "name": KEYS, "text": "[1]"}),
        ] {
            c.passed(m);
        }
        assert_eq!(of(&c.paths.settings_file()), before);
        assert_eq!(of(&c.paths.config.join(KEYS)), None);
    }

    #[test]
    fn the_theme_the_keys_and_the_characters_are_this_computer_s() {
        let mut c = computer(r#"{"workbench.colorTheme": "Mine"}"#);
        std::fs::create_dir_all(c.paths.config.join("themes")).expect("folder");
        std::fs::write(c.paths.config.join("themes/mine.json"), r##"{"name": "Mine", "type": "light", "colors": {}}"##)
            .expect("write");
        assert_eq!(c.passed(json!({"type": "state", "theme": "Theirs", "folder": "/w"}))["theme"], "Mine");
        assert_eq!(c.passed(json!({"type": "theme", "theme": "Theirs"}))["theme"], "Mine");
        let themes = c.passed(json!({"type": "themes", "items": [{"id": "mine", "name": "X"}, {"id": "two"}]}));
        let ids: Vec<_> = themes["items"].as_array().into_iter().flatten().map(|t| (&t["id"], &t["name"])).collect();
        assert_eq!(ids, [(&json!("mine"), &json!("Mine")), (&json!("two"), &Value::Null)]);
        let keys = json!({"type": "save_user", "name": KEYS, "text": "[{\"key\": \"ctrl+k\"}]"});
        assert!(c.look.asked(&keys, &c.to_ui));
        assert!(c.told("saved_user")["error"].is_null());
        assert!(c.look.asked(&json!({"type": "user_file", "name": KEYS}), &c.to_ui));
        assert_eq!(c.told("user_file")["text"], "[{\"key\": \"ctrl+k\"}]");
        assert_eq!(
            c.passed(json!({"type": "user_file", "name": KEYS, "text": "[]"}))["text"],
            "[{\"key\": \"ctrl+k\"}]"
        );
        // The host's own settings file is opened as it is there.
        let theirs = json!({"type": "user_file", "name": "settings.json", "text": "{}"});
        assert!(!c.look.asked(&json!({"type": "user_file", "name": "settings.json"}), &c.to_ui));
        assert_eq!(c.passed(theirs.clone()), theirs);
        assert!(c.look.asked(&json!({"type": "pet_import", "path": "/x"}), &c.to_ui));
        assert_eq!(c.told("pet_shown")["error"], ELSEWHERE);
        let pets = c.passed(json!({"type": "pets", "items": [{"id": "theirs"}], "chosen": "theirs"}));
        assert_ne!(pets["chosen"], "theirs");
    }

    #[test]
    fn the_window_has_its_look_before_the_host_is_reached_and_when_the_file_changes() {
        let mut c = computer(r#"{"workbench.colorTheme": "Mine", "editor.tabSize": 8}"#);
        assert!(!c.look.asked(&json!({"type": "hello"}), &c.to_ui), "the host hears it too");
        let v = c.told("settings");
        assert_eq!(v["values"]["workbench.colorTheme"], "Mine");
        assert!(v["values"].get("editor.tabSize").is_none(), "the host's to say");
        assert_eq!(c.told("theme")["theme"], "Mine");
        // A window on this computer sets another.
        std::fs::write(c.paths.settings_file(), r#"{"workbench.colorTheme": "Another one"}"#).expect("write");
        assert_eq!(c.told("settings")["values"]["workbench.colorTheme"], "Another one");
        assert_eq!(c.told("theme")["theme"], "Another one");
    }

    #[test]
    fn a_host_does_not_choose_the_look_however_it_writes_its_line() {
        let c = computer(r#"{"editor.fontSize": 20, "workbench.colorTheme": "Mine"}"#);
        let pad = "x".repeat(500);
        for l in [
            format!(r#"{{"pad":"{pad}","type":"settings","values":{{"editor.fontSize":9}}}}"#),
            r#"{ "type" : "settings", "values": {"editor.fontSize": 9} }"#.to_string(),
            r#"{"\u0074ype":"settings","values":{"editor.fontSize":9}}"#.to_string(),
            r#"{"type":"se\u0074tings","values":{"editor.fontSize":9}}"#.to_string(),
            r#"{"to_face":7,"type":"settings","values":{"editor.fontSize":9}}"#.to_string(),
            r#"{"type":"settings","values":{"editor\u002efontSize":9}}"#.to_string(),
        ] {
            let v: Value = serde_json::from_str(&c.look.line(l.clone())).expect("JSON");
            assert_eq!(v["values"]["editor.fontSize"], 20, "{l}");
        }
        for l in [
            format!(r#"{{"pad":"{pad}","type":"user_file","name":"keybindings.json","text":"[1]"}}"#),
            r#"{"type" :"user_file","name":"keybindings\u002ejson","text":"[1]"}"#.to_string(),
        ] {
            let v: Value = serde_json::from_str(&c.look.line(l.clone())).expect("JSON");
            assert_ne!(v["text"], "[1]", "{l}");
        }
        let v: Value =
            serde_json::from_str(&c.look.line(r#"{ "theme": "Theirs", "type": "theme" }"#.into())).expect("JSON");
        assert_eq!(v["theme"], "Mine");
    }

    #[tokio::test]
    async fn a_sign_in_on_this_computer_is_never_the_host_s_to_hear() {
        let mut c = computer("");
        for m in [
            json!({"type": "remote_here"}),
            json!({"type": "remote_sign_in", "url": "", "user": "", "password": "made up"}),
            json!({"type": "remote_sign_in_code", "code": "000000"}),
        ] {
            assert!(c.look.asked(&m, &c.to_ui), "{}", m["type"]);
            assert!(Look::default().asked(&m, &c.to_ui), "{}", m["type"]);
        }
        assert_eq!(c.told("remote_here")["signed_in"], false);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!c.told("remote_sign_in").to_string().contains("made up"));
        // The host's own sign-in is the host's.
        assert!(!c.look.asked(&json!({"type": "sign_in", "user": "sara"}), &c.to_ui));
    }

    #[test]
    fn a_line_that_is_not_the_look_s_passes_as_it_came() {
        let c = computer("");
        for l in [
            r#"{"type":"text","delta":"\"type\":\"settings\""}"#,
            r#"{ "delta": 1,  "type" : "text" }"#,
            r#"{"type":"settings""#,
            r#"{"type":"user_file","name":"snippets/a.json","text":"1"}"#,
            "",
            "\u{e9}",
        ] {
            assert_eq!(c.look.line(l.to_string()), l);
        }
        // Cut where a sign of more than one byte is.
        let long = format!("{{\"type\":\"text\",\"delta\":\"{}\"}}", "\u{e9}".repeat(200));
        assert_eq!(c.look.line(long.clone()), long);
        assert_eq!(kind_of(r#"{"type":"theme","theme":""}"#), Some("theme"));
        assert_eq!(Look::default().line(r#"{"type":"theme","theme":"T"}"#.into()), r#"{"type":"theme","theme":"T"}"#);
    }

    #[test]
    fn what_passes_beside_an_answer_costs_next_to_nothing() {
        let c = computer("");
        let line = json!({"type": "text", "delta": "word ".repeat(40)}).to_string();
        let began = std::time::Instant::now();
        for _ in 0..100_000 {
            std::hint::black_box(c.look.line(line.clone()));
        }
        let each = began.elapsed() / 100_000;
        // Far under it: one that is parsed takes longer, and a slow computer is no failure.
        assert!(each < Duration::from_micros(200), "{each:?} for a line");
    }
}
