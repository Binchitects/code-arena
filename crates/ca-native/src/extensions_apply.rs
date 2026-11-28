//! What installed extensions bring, put in force: their colour themes (joined to Preferences: Color Theme), file
//! icon themes (Preferences: File Icon Theme, drawn in the Explorer and on the tabs), snippets, languages (their
//! files and their comments), keybindings (the Extension layer, between the window's and the person's) and
//! configuration defaults. Grammars are kept by the session but not used: the window colours code with its own.
//!
//! The session lists what the extensions that are turned on bring (`ext_contributions`, asked once at start and
//! said again after every install, removal or change); the files they name are asked for one at a time
//! (`ext_file{id, path}`) as they are needed, read off the window's thread, and kept until the extension's version
//! changes. A file icon theme's pictures are asked for only when a row first shows one.
//! What every part has (`register`, `take`) is said in `ext.rs`.

mod icons;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use base64::Engine;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::{Map, Value, json};

use crate::editor::editing::Tokens;
use crate::media::Picture;
use crate::snippets::{Snippet, Source};
use crate::state::{Send, Ui};

pub use icons::{file_icon, hides_arrows, tab_icon};

/// The owner the extensions' snippets are brought under (`snippets::bring`).
const SNIPPETS: &str = "extensions";

/// What a file is asked for as.
#[derive(Clone, Debug, PartialEq)]
enum Want {
    Json,
    /// A snippets file, for this language (none: the languages its snippets say).
    Snippets(Option<String>),
    Picture,
    Font,
}

/// A file of an extension's, read.
#[derive(Clone)]
enum Got {
    Json(Rc<Value>),
    Snippets(Rc<Vec<Snippet>>),
    Picture(Rc<Picture>),
    /// A font loaded into the window's fonts: its family.
    Font(Rc<str>),
    /// It could not be read (drawn as if it were not there).
    Failed,
}

/// What is read off the window's thread, before it is made ready there.
enum Read {
    Json(Value),
    Snippets(Vec<Snippet>),
    Picture(crate::media::Decoded),
    Font(String),
    Failed,
}

/// A file by its extension's id and its path in it.
type Key = (String, String);

/// What this window has of the extensions' files.
#[derive(Default)]
struct Store {
    asked: bool,
    /// The contributions as the session said them last.
    said: Value,
    versions: HashMap<String, String>,
    files: HashMap<Key, Got>,
    pending: HashMap<Key, Want>,
    /// Colour themes made whole, by their extension and file.
    themes: HashMap<Key, ca_themes::Theme>,
}

/// This part's state.
#[derive(Clone, Copy)]
pub struct Applied {
    store: RwSignal<Rc<RefCell<Store>>>,
    /// The colour themes extensions bring, as last put in the window's list.
    themes: RwSignal<Rc<Vec<ca_themes::Theme>>>,
}

impl crate::ext::State for Applied {
    fn new(ui: Ui) -> Self {
        Applied {
            store: ui.scope.create_rw_signal(Rc::new(RefCell::new(Store::default()))),
            themes: ui.scope.create_rw_signal(Rc::new(Vec::new())),
        }
    }
}

fn store(ui: Ui) -> Rc<RefCell<Store>> {
    ui.state::<Applied>().store.get_untracked()
}

thread_local! {
    /// The comments of the languages extensions bring, by language id.
    static COMMENTS: RefCell<HashMap<String, Tokens>> = RefCell::new(HashMap::new());
    /// Texts made `'static` once each (comment tokens).
    static INTERNED: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
}

fn interned(s: &str) -> &'static str {
    INTERNED.with(|i| {
        let mut i = i.borrow_mut();
        if let Some(t) = i.get(s) {
            return *t;
        }
        let t: &'static str = Box::leak(s.to_string().into_boxed_str());
        i.insert(t);
        t
    })
}

/// The comment tokens a language an extension brings says for a file, by the file's language as its name finds it.
pub fn comments_of(path: &str) -> Option<Tokens> {
    let id = crate::language::detect(&crate::language::Associations::default(), path, String::new);
    COMMENTS.with(|c| c.borrow().get(id).copied())
}

/// A file of an extension's, when it is read; asked for once when it is not.
fn fetch(ui: Ui, send: &Send, id: &str, path: &str, want: Want) -> Option<Got> {
    let st = store(ui);
    let mut st = st.borrow_mut();
    let key = (id.to_string(), path.to_string());
    if let Some(got) = st.files.get(&key) {
        return Some(got.clone());
    }
    if let std::collections::hash_map::Entry::Vacant(e) = st.pending.entry(key) {
        e.insert(want);
        send(json!({"type": "ext_file", "id": id, "path": path}));
    }
    None
}

/// A file named relative to another's folder, as an extension's paths are (`./`, `../`).
pub fn joined(from: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = from.rsplit_once('/').map_or(vec![], |(d, _)| d.split('/').collect());
    for p in rel.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// VS Code's `uiTheme` as a theme's `type`.
pub fn kind_of(ui_theme: &str) -> &'static str {
    match ui_theme {
        "vs" => "light",
        "hc-black" => "hc",
        "hc-light" => "hcLight",
        _ => "dark",
    }
}

/// A colour theme's file made whole: what it includes first, its own colours and token colours over them (a
/// `tokenColors` that names a file takes that file's). None while a file is not read yet; those are put in
/// `missing`.
pub fn resolved(path: &str, file: &dyn Fn(&str) -> Option<Rc<Value>>, missing: &mut Vec<String>) -> Option<Value> {
    fn walk(
        path: &str,
        file: &dyn Fn(&str) -> Option<Rc<Value>>,
        missing: &mut Vec<String>,
        depth: usize,
    ) -> Option<Value> {
        let Some(own) = file(path) else {
            missing.push(path.to_string());
            return None;
        };
        let mut out = json!({"colors": {}, "tokenColors": []});
        if depth < 10
            && let Some(include) = own["include"].as_str()
        {
            out = walk(&joined(path, include), file, missing, depth + 1)?;
        }
        if let (Some(base), Some(mine)) = (out["colors"].as_object_mut(), own["colors"].as_object()) {
            base.extend(mine.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let tokens = match &own["tokenColors"] {
            Value::Array(a) => a.clone(),
            Value::String(p) if depth < 10 => {
                let other = walk(&joined(path, p), file, missing, depth + 1)?;
                other["tokenColors"].as_array().cloned().unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if let Some(base) = out["tokenColors"].as_array_mut() {
            base.extend(tokens);
        }
        for key in ["semanticHighlighting", "semanticTokenColors"] {
            if !own[key].is_null() {
                out[key] = own[key].clone();
            }
        }
        Some(out)
    }
    walk(path, file, missing, 0)
}

/// The window's theme list with the extensions' in it: the built-in ones (less those an extension's of the same
/// name takes the place of), yours, then the extensions'.
pub fn with_brought(now: &[ca_themes::Theme], brought: &[ca_themes::Theme]) -> Vec<ca_themes::Theme> {
    let names: HashSet<String> = brought.iter().map(|t| t.name().to_lowercase()).collect();
    let mut all: Vec<ca_themes::Theme> = ca_themes::built_in()
        .into_iter()
        .filter(|t| !names.contains(&t.name().to_lowercase()) && !names.contains(&t.id.to_lowercase()))
        .collect();
    all.extend(now.iter().filter(|t| t.json["from"].is_string()).cloned());
    all.extend(brought.iter().cloned());
    all
}

fn same(a: &[ca_themes::Theme], b: &[ca_themes::Theme]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.id == y.id && x.json == y.json)
}

/// The extensions' colour themes put in the window's list (the theme in force is applied again when it changes).
fn put_themes(ui: Ui) {
    let brought = ui.state::<Applied>().themes.get_untracked();
    let next = ui.themes.with_untracked(|now| with_brought(now, &brought));
    if !ui.themes.with_untracked(|now| same(now, &next)) {
        ui.themes.set(next);
    }
}

/// The colour themes made from what is read so far; the files they still need asked for.
fn make_themes(ui: Ui, send: &Send) {
    let st = store(ui);
    let said = st.borrow().said["themes"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for th in &said {
        let (ext, path, label) = (text(th, "extension"), text(th, "path"), text(th, "label"));
        let key = (ext.to_string(), path.to_string());
        if let Some(t) = st.borrow().themes.get(&key) {
            out.push(t.clone());
            continue;
        }
        let mut missing = Vec::new();
        let made = {
            let s = st.borrow();
            let file = |p: &str| match s.files.get(&(ext.to_string(), p.to_string())) {
                Some(Got::Json(v)) => Some(v.clone()),
                // A file that could not be read is an empty one, so the rest of the theme is still made.
                Some(_) => Some(Rc::new(json!({}))),
                None => None,
            };
            resolved(path, &file, &mut missing)
        };
        match made {
            Some(mut json) => {
                let name = th["id"].as_str().filter(|i| !i.is_empty()).unwrap_or(label);
                json["name"] = json!(name);
                json["type"] = json!(kind_of(text(th, "uiTheme")));
                json["extension"] = json!(ext);
                let t = ca_themes::Theme { id: format!("{ext}:{label}"), json };
                st.borrow_mut().themes.insert(key, t.clone());
                out.push(t);
            }
            None => {
                for p in missing {
                    fetch(ui, send, ext, &p, Want::Json);
                }
            }
        }
    }
    let themes = ui.state::<Applied>().themes;
    if !themes.with_untracked(|now| same(now, &out)) {
        themes.set(Rc::new(out));
    }
    put_themes(ui);
}

/// The extensions' snippets, those read so far, brought to the editor; the files still needed asked for.
fn make_snippets(ui: Ui, send: &Send) {
    let said = store(ui).borrow().said["snippets"].as_array().cloned().unwrap_or_default();
    let mut all = Vec::new();
    for s in &said {
        let want = Want::Snippets(s["language"].as_str().map(str::to_string));
        if let Some(Got::Snippets(list)) = fetch(ui, send, text(s, "extension"), text(s, "path"), want) {
            all.extend(list.iter().cloned());
        }
    }
    crate::snippets::bring(SNIPPETS, all);
}

/// A language configuration's comments (`lineComment` a token, or an object with one; `blockComment` a pair).
pub fn comments_in(config: &Value) -> Option<Tokens> {
    let c = &config["comments"];
    let line = c["lineComment"].as_str().or_else(|| c["lineComment"]["comment"].as_str()).filter(|s| !s.is_empty());
    let block = match (c["blockComment"][0].as_str(), c["blockComment"][1].as_str()) {
        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => Some((interned(a), interned(b))),
        _ => None,
    };
    (line.is_some() || block.is_some()).then(|| Tokens { line: line.map(interned), block })
}

/// The languages' configurations read so far: their comments in force.
fn make_comments(ui: Ui, send: &Send) {
    let said = store(ui).borrow().said["languages"].as_array().cloned().unwrap_or_default();
    let mut out = HashMap::new();
    for l in &said {
        let Some(path) = l["configuration"].as_str() else { continue };
        if let Some(Got::Json(c)) = fetch(ui, send, text(l, "extension"), path, Want::Json)
            && let Some(t) = comments_in(&c)
        {
            out.entry(text(l, "id").to_string()).or_insert(t);
        }
    }
    COMMENTS.with(|c| *c.borrow_mut() = out);
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

/// The languages a contributions message brings.
pub fn languages_of(said: &Value) -> Vec<crate::language::Brought> {
    said["languages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| crate::language::Brought {
            id: text(l, "id").to_string(),
            aliases: texts(&l["aliases"]),
            extensions: texts(&l["extensions"]),
            filenames: texts(&l["filenames"]),
            patterns: texts(&l["filenamePatterns"]),
        })
        .collect()
}

/// The keybindings a contributions message brings, read as keybindings.json's are (`mac`, `linux`, `win` over
/// `key`).
pub fn keys_of(said: &Value) -> Vec<crate::keymap::UserRule> {
    let rules = said["keybindings"].as_array().cloned().unwrap_or_default();
    if rules.is_empty() {
        return Vec::new();
    }
    crate::keymap::read_user(&Value::Array(rules).to_string(), crate::keymap::os()).rules
}

/// The configuration defaults a contributions message brings, merged (a later extension's over an earlier's, a
/// `[lang]` block merged key by key).
pub fn defaults_of(said: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for d in said["configurationDefaults"].as_array().into_iter().flatten() {
        for (k, v) in d["values"].as_object().into_iter().flatten() {
            match (out.get_mut(k), v) {
                (Some(Value::Object(have)), Value::Object(more)) if k.starts_with('[') => {
                    have.extend(more.iter().map(|(a, b)| (a.clone(), b.clone())));
                }
                _ => {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
    }
    out
}

/// What an extension's version is, by its id, in a contributions message.
fn versions_of(said: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (_, list) in said.as_object().into_iter().flatten() {
        for c in list.as_array().into_iter().flatten() {
            if let Some(id) = c["extension"].as_str() {
                out.insert(id.to_string(), text(c, "version").to_string());
            }
        }
    }
    out
}

/// What a contributions message brings, in force: the files kept of an extension whose version is another (or
/// that is gone) let go, the rest made again.
fn contributions(ui: Ui, m: &Value, send: &Send) {
    let st = store(ui);
    {
        let mut s = st.borrow_mut();
        let versions = versions_of(m);
        let stale = |id: &String| versions.get(id) != s.versions.get(id);
        let gone: HashSet<String> = s.versions.keys().chain(versions.keys()).filter(|id| stale(id)).cloned().collect();
        s.files.retain(|(id, _), _| !gone.contains(id));
        s.pending.retain(|(id, _), _| !gone.contains(id));
        s.themes.clear();
        s.versions = versions;
        s.said = m.clone();
    }
    crate::keymap::set_extension(keys_of(m));
    crate::settings::bring(ui, defaults_of(m));
    if crate::language::bring(languages_of(m)) {
        ui.state::<crate::language::Languages>().brought.update(|n| *n += 1);
    }
    make_themes(ui, send);
    make_snippets(ui, send);
    make_comments(ui, send);
    icons::contributions(ui, send);
}

/// A file read off the window's thread, as it was asked for.
fn read(data: &str, path: &str, want: &Want) -> Read {
    let bytes = match base64::engine::general_purpose::STANDARD.decode(data) {
        Ok(b) => b,
        Err(_) => return Read::Failed,
    };
    match want {
        Want::Json => match ca_settings::jsonc::parse(&String::from_utf8_lossy(&bytes)) {
            Ok(v) => Read::Json(v),
            Err(_) => Read::Failed,
        },
        Want::Snippets(language) => {
            match crate::snippets::list::read(&String::from_utf8_lossy(&bytes), language.as_deref(), Source::Extension)
            {
                Ok(list) => Read::Snippets(list),
                Err(_) => Read::Failed,
            }
        }
        Want::Picture => icons::picture(&bytes, path).map_or(Read::Failed, Read::Picture),
        Want::Font => icons::font(bytes, path).map_or(Read::Failed, Read::Font),
    }
}

/// A file asked for, come: read off the window's thread, then what it is part of made again.
fn came(ui: Ui, m: &Value, send: &Send) {
    let key = (text(m, "id").to_string(), text(m, "path").to_string());
    let Some(want) = store(ui).borrow_mut().pending.remove(&key) else { return };
    let (data, error) = (text(m, "data").to_string(), m["error"].as_str().map(str::to_string));
    let send = send.clone();
    let (path, kind) = (key.1.clone(), want.clone());
    let back = floem::ext_event::create_ext_action(ui.scope, move |r: Read| {
        let got = match r {
            Read::Json(v) => Got::Json(Rc::new(v)),
            Read::Snippets(l) => Got::Snippets(Rc::new(l)),
            Read::Picture(d) => {
                // The version in it: an updated extension's picture of the same path is not drawn from the old.
                let version = store(ui).borrow().versions.get(&key.0).cloned().unwrap_or_default();
                let hash = format!("ext-icon\0{}\0{version}\0{}", key.0, key.1).into_bytes();
                Got::Picture(Rc::new(Picture::of(d, 0, hash)))
            }
            Read::Font(f) => Got::Font(f.into()),
            Read::Failed => Got::Failed,
        };
        let st = store(ui);
        // An extension changed while the file was read: what was asked for another version is not kept.
        if !st.borrow().versions.contains_key(&key.0) {
            return;
        }
        st.borrow_mut().files.insert(key.clone(), got);
        match kind {
            Want::Json => {
                make_themes(ui, &send);
                make_comments(ui, &send);
                icons::came(ui, &send, &key);
            }
            Want::Snippets(_) => make_snippets(ui, &send),
            Want::Picture | Want::Font => icons::came(ui, &send, &key),
        }
    });
    std::thread::spawn(move || back(if error.is_some() { Read::Failed } else { read(&data, &path, &want) }));
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, send: &Send) {
    icons::register(ui, send);
    // The window's list made again from the session's themes: the extensions' put back in it.
    crate::ext::after("extensions_apply", |ui, m, _| {
        if m["type"] == "themes" {
            put_themes(ui);
        }
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let st = store(ui);
            if !std::mem::replace(&mut st.borrow_mut().asked, true) {
                send(json!({"type": "ext_contributions"}));
            }
        }
        "ext_contributions" => contributions(ui, m, send),
        "setting_refused" => icons::refused(ui, send, m),
        // The Extensions view asks for files too (its icons): only those asked here are taken in, and none away.
        "ext_file" => came(ui, m, send),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_joined_to_its_file_folder() {
        assert_eq!(joined("themes/night.json", "./base.json"), "themes/base.json");
        assert_eq!(joined("themes/night.json", "../common/tokens.json"), "common/tokens.json");
        assert_eq!(joined("night.json", "base.json"), "base.json");
    }

    #[test]
    fn a_theme_is_made_from_what_it_includes_its_own_over_it() {
        let files: HashMap<&str, Value> = HashMap::from([
            (
                "themes/night.json",
                json!({"include": "./base.json", "colors": {"editor.background": "#000000"},
                       "tokenColors": [{"scope": "string", "settings": {"foreground": "#00FF00"}}]}),
            ),
            (
                "themes/base.json",
                json!({"colors": {"editor.background": "#111111", "editor.foreground": "#EEEEEE"},
                       "tokenColors": "./tokens.json"}),
            ),
            ("themes/tokens.json", json!({"tokenColors": [{"scope": "comment", "settings": {"fontStyle": "italic"}}]})),
        ]);
        let file = |p: &str| files.get(p).cloned().map(Rc::new);
        let mut missing = Vec::new();
        let t = resolved("themes/night.json", &file, &mut missing).expect("whole");
        assert!(missing.is_empty());
        assert_eq!(t["colors"]["editor.background"], "#000000");
        assert_eq!(t["colors"]["editor.foreground"], "#EEEEEE");
        assert_eq!(t["tokenColors"][0]["scope"], "comment");
        assert_eq!(t["tokenColors"][1]["scope"], "string");
        assert_eq!(t["tokenColors"].as_array().map(Vec::len), Some(2));

        // A file not read yet is said, and nothing is made.
        let only = |p: &str| (p == "themes/night.json").then(|| Rc::new(files["themes/night.json"].clone()));
        let mut missing = Vec::new();
        assert!(resolved("themes/night.json", &only, &mut missing).is_none());
        assert_eq!(missing, ["themes/base.json"]);
    }

    #[test]
    fn an_extension_theme_takes_the_place_of_the_built_in_one_of_its_name() {
        let ext = ca_themes::Theme { id: "x.dracula:Dracula".into(), json: json!({"name": "Dracula", "type": "dark"}) };
        let mine = ca_themes::Theme { id: "mine".into(), json: json!({"name": "Mine", "from": "/t/mine.json"}) };
        let all = with_brought(&[mine], std::slice::from_ref(&ext));
        let dracula: Vec<&str> = all.iter().filter(|t| t.name() == "Dracula").map(|t| t.id.as_str()).collect();
        assert_eq!(dracula, ["x.dracula:Dracula"]);
        assert!(all.iter().any(|t| t.id == "mine"));
        assert_eq!(all.len(), ca_themes::built_in().len() + 1);
        assert_eq!(ca_themes::named(&all, "dracula").map(|t| t.id), Some("x.dracula:Dracula".into()));
        assert_eq!(kind_of("vs"), "light");
        assert_eq!(kind_of("hc-light"), "hcLight");
    }

    #[test]
    fn comments_defaults_keys_and_languages_are_read_from_what_extensions_bring() {
        let c = comments_in(&json!({"comments": {"lineComment": {"comment": ";;"}, "blockComment": ["#|", "|#"]}}));
        assert_eq!(c, Some(Tokens { line: Some(";;"), block: Some(("#|", "|#")) }));
        assert_eq!(comments_in(&json!({"brackets": [["(", ")"]]})), None);

        let said = json!({
            "configurationDefaults": [
                {"extension": "a.one", "values": {"editor.tabSize": 2, "[lisp]": {"editor.insertSpaces": true}}},
                {"extension": "b.two", "values": {"[lisp]": {"editor.tabSize": 8}}},
            ],
            "keybindings": [{"command": "workbench.action.files.save", "key": "ctrl+alt+s", "mac": "cmd+alt+s",
                             "when": "editorTextFocus", "extension": "a.one"}],
            "languages": [{"id": "lisp", "extensions": [".lisp", ".LSP"], "filenames": ["Lispfile"],
                           "filenamePatterns": ["*.lisp.txt"], "aliases": ["Lisp", "lisp"], "extension": "a.one"}],
        });
        let d = defaults_of(&said);
        assert_eq!(d["editor.tabSize"], 2);
        assert_eq!(d["[lisp]"], json!({"editor.insertSpaces": true, "editor.tabSize": 8}));
        let keys = keys_of(&said);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].command, "workbench.action.files.save");
        assert_eq!(keys[0].when_text, "editorTextFocus");

        assert!(crate::language::bring(languages_of(&said)));
        assert!(!crate::language::bring(languages_of(&said)), "the same list again changes nothing");
        let none = crate::language::Associations::default();
        let found = |p: &str| crate::language::detect(&none, p, String::new);
        assert_eq!(found("src/core.lisp"), "lisp");
        assert_eq!(found("A.LSP"), "lisp");
        assert_eq!(found("Lispfile"), "lisp");
        assert_eq!(found("notes.lisp.txt"), "lisp");
        assert_eq!(crate::language::name("lisp"), "Lisp");
        assert!(crate::language::rows("lisp").iter().any(|r| r.id == "lisp"));
        assert_eq!(found("main.rs"), "rust");
        let lisp = Tokens { line: Some(";;"), block: Some(("#|", "|#")) };
        COMMENTS.with(|m| m.borrow_mut().insert("lisp".into(), lisp));
        assert_eq!(crate::editor::editing::tokens_of("x/core.lisp").line, Some(";;"));
        assert_eq!(crate::editor::editing::tokens_of("main.rs").line, Some("//"));
    }

    #[test]
    fn an_extension_key_comes_after_the_window_s_and_before_the_person_s() {
        use crate::keymap::{Os, Source as From, read_user, rules, set_extension, set_user};
        let said = json!({"keybindings": [
            {"command": "test.ext.one", "key": "ctrl+alt+f9", "extension": "a.one"},
            {"command": "-test.ext.gone", "key": "ctrl+alt+f8", "extension": "a.one"},
        ]});
        set_extension(keys_of(&said));
        set_user(read_user(r#"[{"key": "ctrl+alt+f9", "command": "test.user.one"}]"#, Os::Linux).rules);
        let all = rules();
        let at = |c: &str| all.iter().position(|r| r.command == c);
        let (ext, user) = (at("test.ext.one").expect("brought"), at("test.user.one").expect("the person's"));
        assert_eq!(all[ext].source, From::Extension);
        assert!(ext < user, "the person's rule is later, so it wins");
        assert!(all.iter().all(|r| !r.command.starts_with('-')));
        let last_default = all.iter().rposition(|r| r.source == From::Default);
        assert!(last_default < Some(ext), "the window's own rules are before it, so it wins over them");
        set_extension(Vec::new());
        set_user(Vec::new());
        assert_eq!(rules().iter().position(|r| r.command == "test.ext.one"), None);
    }

    #[test]
    fn an_extension_default_stands_where_the_default_would() {
        let mut said = crate::settings::Said::default();
        said.values.insert("editor.tabSize".into(), json!(4));
        said.brought.insert("editor.tabSize".into(), json!(2));
        said.brought.insert("[lisp]".into(), json!({"editor.wordWrap": "on"}));
        assert_eq!(said.value("editor.tabSize", None), 2);
        said.sources.insert("editor.tabSize".into(), json!("/home/me/settings.json"));
        assert_eq!(said.value("editor.tabSize", None), 4, "the person's own wins");
        said.values.insert("editor.wordWrap".into(), json!("off"));
        said.sources.insert("editor.wordWrap".into(), json!("/home/me/settings.json"));
        assert_eq!(said.value("editor.wordWrap", Some("lisp")), "on", "a language's own of an extension wins");
        assert_eq!(said.value("editor.wordWrap", Some("rust")), "off");
    }
}
