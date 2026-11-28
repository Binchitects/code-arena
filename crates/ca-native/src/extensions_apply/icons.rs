//! File icon themes: Preferences: File Icon Theme (`workbench.iconTheme`) picks Code Arena's own icons (by the
//! kind of file), none, or one an extension brings. An extension's is read as VS Code reads it: its
//! `iconDefinitions` (a picture, SVG or PNG, or a font's character in its colour), and which one each file or folder
//! takes by its name, its extension (the longest first: `spec.ts` before `ts`), its language, or the defaults;
//! its `light` part over the rest in a light theme; `hidesExplorerArrows` takes the Explorer's arrows away. Only the
//! theme in force is read, and each of its pictures when a row first shows it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use floem::prelude::*;
use floem::reactive::{Memo, RwSignal, create_memo};
use floem::views::empty;
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::{Got, Key, Want, fetch, store, text};
use crate::commands::{add, command};
use crate::icons::icon;
use crate::media::{Decoded, Picture};
use crate::state::{Send, Ui};
use crate::widgets::quick;

/// VS Code's command.
pub const SELECT: &str = "workbench.action.selectIconTheme";

/// Code Arena's own icons, the setting's default.
pub const OWN: &str = "code-arena";

/// How large a picture is kept: twice the 16 px it is drawn at, for a dense screen.
const DRAWN: u32 = 32;

/// Which icon each kind of entry takes, as one part of an icon theme says (the whole, or its `light` part).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sets {
    file: Option<String>,
    folder: Option<String>,
    folder_expanded: Option<String>,
    file_extensions: HashMap<String, String>,
    file_names: HashMap<String, String>,
    folder_names: HashMap<String, String>,
    folder_names_expanded: HashMap<String, String>,
    language_ids: HashMap<String, String>,
}

impl Sets {
    fn of(v: &Value) -> Sets {
        let one = |k: &str| v[k].as_str().map(str::to_string);
        let map = |k: &str| -> HashMap<String, String> {
            v[k].as_object()
                .into_iter()
                .flatten()
                .filter_map(|(a, b)| Some((a.to_lowercase(), b.as_str()?.to_string())))
                .collect()
        };
        Sets {
            file: one("file"),
            folder: one("folder"),
            folder_expanded: one("folderExpanded"),
            file_extensions: map("fileExtensions"),
            file_names: map("fileNames"),
            folder_names: map("folderNames"),
            folder_names_expanded: map("folderNamesExpanded"),
            language_ids: map("languageIds"),
        }
    }

    /// This part with another's over it (the `light` part over the whole).
    fn under(mut self, over: Sets) -> Sets {
        self.file = over.file.or(self.file);
        self.folder = over.folder.or(self.folder);
        self.folder_expanded = over.folder_expanded.or(self.folder_expanded);
        self.file_extensions.extend(over.file_extensions);
        self.file_names.extend(over.file_names);
        self.folder_names.extend(over.folder_names);
        self.folder_names_expanded.extend(over.folder_names_expanded);
        self.language_ids.extend(over.language_ids);
        self
    }

    /// The icon an entry takes: a folder by its name, then the folders'; a file by its name, its extensions
    /// (longest first), its language, then the files'.
    fn pick(&self, name: &str, dir: bool, open: bool, language: &str) -> Option<&String> {
        let lower = name.to_lowercase();
        if dir {
            let named = if open { self.folder_names_expanded.get(&lower) } else { None };
            return named
                .or_else(|| self.folder_names.get(&lower))
                .or(if open { self.folder_expanded.as_ref() } else { None })
                .or(self.folder.as_ref());
        }
        if let Some(i) = self.file_names.get(&lower) {
            return Some(i);
        }
        let mut rest = lower.as_str();
        while let Some((_, after)) = rest.split_once('.') {
            if let Some(i) = self.file_extensions.get(after) {
                return Some(i);
            }
            rest = after;
        }
        self.language_ids.get(language).or(self.file.as_ref())
    }
}

/// One of a theme's icons: a picture (its path in the extension), or a font's character.
#[derive(Clone, Debug, PartialEq)]
pub enum Def {
    Picture(String),
    Glyph { character: String, color: Option<String>, font: Option<String>, size: Option<f32> },
}

/// An icon theme made ready: its icons, which each entry takes in a dark and in a light theme, its fonts' files by
/// their ids (the first is the one a character with none names), whether the Explorer's arrows are hidden.
#[derive(Debug, Default, PartialEq)]
pub struct Theme {
    pub extension: String,
    pub defs: HashMap<String, Def>,
    dark: Sets,
    light: Sets,
    pub fonts: Vec<(String, String)>,
    pub hides_arrows: bool,
}

/// A font's character as VS Code's themes write it: the character, or `\e001`.
fn character(s: &str) -> String {
    match s.strip_prefix('\\').and_then(|hex| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32) {
        Some(c) => c.to_string(),
        None => s.to_string(),
    }
}

/// A size as a theme writes it (`16px`, `150%` of the 16 px row), in pixels.
fn size_of(s: &str) -> Option<f32> {
    if let Some(p) = s.strip_suffix('%') {
        return p.trim().parse::<f32>().ok().map(|p| 16.0 * p / 100.0);
    }
    s.trim_end_matches("px").trim().parse().ok()
}

impl Theme {
    /// The theme file of `extension` at `path`: its paths made the extension's (relative to the file's folder).
    pub fn of(extension: &str, path: &str, v: &Value) -> Theme {
        let mut defs = HashMap::new();
        for (id, d) in v["iconDefinitions"].as_object().into_iter().flatten() {
            let def = if let Some(p) = d["iconPath"].as_str() {
                Def::Picture(super::joined(path, p))
            } else if let Some(c) = d["fontCharacter"].as_str() {
                Def::Glyph {
                    character: character(c),
                    color: d["fontColor"].as_str().map(str::to_string),
                    font: d["fontId"].as_str().map(str::to_string),
                    size: d["fontSize"].as_str().and_then(size_of),
                }
            } else {
                continue;
            };
            defs.insert(id.clone(), def);
        }
        let fonts = v["fonts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| {
                let src = f["src"].as_array()?.iter().find_map(|s| s["path"].as_str())?;
                Some((text(f, "id").to_string(), super::joined(path, src)))
            })
            .collect();
        let dark = Sets::of(v);
        let light = dark.clone().under(Sets::of(&v["light"]));
        Theme { extension: extension.into(), defs, dark, light, fonts, hides_arrows: v["hidesExplorerArrows"] == true }
    }

    /// The icon an entry takes, in a light theme or a dark one.
    pub fn icon(&self, name: &str, dir: bool, open: bool, language: &str, light: bool) -> Option<&Def> {
        let sets = if light { &self.light } else { &self.dark };
        sets.pick(name, dir, open, language).and_then(|id| self.defs.get(id))
    }
}

/// What a row draws for an entry.
#[derive(Clone, PartialEq)]
enum Look {
    Codicon(&'static str),
    Picture(Option<Rc<Picture>>),
    Glyph { character: String, family: Option<Rc<str>>, color: Option<Color>, size: f32 },
    Blank,
}

/// Each picture's signal, by its extension and path.
type Pictures = HashMap<Key, RwSignal<Option<Rc<Picture>>>>;

/// This part's state.
#[derive(Clone, Copy)]
struct Icons {
    /// The icon theme set (`workbench.iconTheme`), and the one previewed in the picker.
    setting: Memo<String>,
    preview: RwSignal<Option<String>>,
    /// The extension's icon theme in force, made ready; none for Code Arena's own or none.
    theme: RwSignal<Option<Rc<Theme>>>,
    /// Each picture's own signal, so one picture read tells only the rows that show it.
    pictures: RwSignal<Rc<RefCell<Pictures>>>,
    /// Told when a font is loaded.
    fonts: RwSignal<u64>,
    send: RwSignal<Option<Send>>,
}

impl crate::ext::State for Icons {
    fn new(ui: Ui) -> Self {
        let said = crate::settings::memo(ui, "workbench.iconTheme", || None);
        Icons {
            setting: ui.scope.create_memo(move |_| match said.get() {
                Value::String(s) => s,
                _ => String::new(),
            }),
            preview: ui.scope.create_rw_signal(None),
            theme: ui.scope.create_rw_signal(None),
            pictures: ui.scope.create_rw_signal(Rc::new(RefCell::new(HashMap::new()))),
            fonts: ui.scope.create_rw_signal(0),
            send: ui.scope.create_rw_signal(None),
        }
    }
}

/// The icon theme in force: the one previewed, else the setting. Followed.
fn chosen(ui: Ui) -> String {
    let s = ui.state::<Icons>();
    s.preview.get().unwrap_or_else(|| s.setting.get())
}

/// The icon themes extensions bring, as the session listed them last.
fn brought(ui: Ui) -> Vec<Value> {
    store(ui).borrow().said["iconThemes"].as_array().cloned().unwrap_or_default()
}

/// The extension's icon theme in force made from its file, when it is read; asked for when it is not.
fn make(ui: Ui, send: &Send) {
    let s = ui.state::<Icons>();
    let id = s.preview.get_untracked().unwrap_or_else(|| s.setting.get_untracked());
    let made = brought(ui).into_iter().find(|t| text(t, "id") == id).and_then(|t| {
        let (ext, path) = (text(&t, "extension"), text(&t, "path"));
        match fetch(ui, send, ext, path, Want::Json)? {
            Got::Json(v) => Some(Rc::new(Theme::of(ext, path, &v))),
            _ => None,
        }
    });
    let same = s.theme.with_untracked(|now| match (now, &made) {
        (Some(a), Some(b)) => Rc::ptr_eq(a, b) || (a.extension == b.extension && **a == **b),
        (None, None) => true,
        _ => false,
    });
    if !same {
        if let Some(t) = &made {
            for (_, path) in &t.fonts {
                fetch(ui, send, &t.extension, path, Want::Font);
            }
        }
        s.theme.set(made);
    }
}

/// The contributions are another: the icon theme in force made again.
pub(super) fn contributions(ui: Ui, send: &Send) {
    let s = ui.state::<Icons>();
    s.pictures.get_untracked().borrow_mut().clear();
    s.theme.set(None);
    make(ui, send);
}

/// A file asked for came: the theme, a picture or a font.
pub(super) fn came(ui: Ui, send: &Send, key: &Key) {
    let s = ui.state::<Icons>();
    let got = store(ui).borrow().files.get(key).cloned();
    match got {
        Some(Got::Json(_)) => make(ui, send),
        Some(Got::Picture(p)) => {
            if let Some(sig) = s.pictures.get_untracked().borrow().get(key) {
                sig.set(Some(p));
            }
        }
        Some(Got::Font(_) | Got::Failed) => s.fonts.update(|n| *n += 1),
        _ => {}
    }
}

/// A picture's signal, made (and the picture asked for) the first time a row needs it.
fn picture_of(ui: Ui, extension: &str, path: &str) -> Option<Rc<Picture>> {
    let s = ui.state::<Icons>();
    let key = (extension.to_string(), path.to_string());
    let all = s.pictures.get_untracked();
    let sig = all.borrow().get(&key).copied();
    let sig = match sig {
        Some(sig) => sig,
        None => {
            let had = match store(ui).borrow().files.get(&key) {
                Some(Got::Picture(p)) => Some(p.clone()),
                _ => None,
            };
            let sig = ui.scope.create_rw_signal(had.clone());
            all.borrow_mut().insert(key, sig);
            if had.is_none()
                && let Some(send) = s.send.get_untracked()
            {
                fetch(ui, &send, extension, path, Want::Picture);
            }
            sig
        }
    };
    sig.get()
}

/// The family a theme's font was loaded as: none while it is read, an error when it cannot be (a WOFF font, or no
/// font of that id).
fn family_of(ui: Ui, t: &Theme, font: Option<&str>) -> Result<Option<Rc<str>>, &'static str> {
    let path = match font {
        Some(id) => t.fonts.iter().find(|(f, _)| f == id),
        None => t.fonts.first(),
    }
    .ok_or("no such font")?;
    match store(ui).borrow().files.get(&(t.extension.clone(), path.1.clone())) {
        Some(Got::Font(f)) => Ok(Some(f.clone())),
        Some(_) => Err("it cannot be read"),
        None => Ok(None),
    }
}

/// What an entry looks like now. Followed: the theme, the light or dark, the picture, the fonts.
fn look(ui: Ui, path: &str, dir: bool, open: bool) -> Look {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let s = ui.state::<Icons>();
    let id = chosen(ui);
    if id.is_empty() {
        return Look::Blank;
    }
    let Some(t) = s.theme.get() else {
        // Code Arena's own; an extension's not read yet looks so too.
        return Look::Codicon(crate::explorer::icon_of(name, dir, open));
    };
    let light = !ui.colors.with(|c| c.dark);
    let language = if dir { "" } else { crate::language::detect(&Default::default(), path, String::new) };
    match t.icon(name, dir, open, language, light) {
        Some(Def::Picture(p)) => Look::Picture(picture_of(ui, &t.extension, p)),
        Some(Def::Glyph { character, color, font, size }) => {
            s.fonts.track();
            let Ok(family) = family_of(ui, &t, font.as_deref()) else {
                // A font that cannot be read: Code Arena's own icon instead of an empty place.
                return Look::Codicon(crate::explorer::icon_of(name, dir, open));
            };
            Look::Glyph {
                character: character.clone(),
                family,
                color: color.as_deref().and_then(Color::parse),
                size: size.unwrap_or(16.0),
            }
        }
        None => Look::Blank,
    }
}

fn drawn(l: Look) -> AnyView {
    let place = |v: AnyView| container(v).style(|s| s.size(16.0, 16.0).items_center().justify_center()).into_any();
    match l {
        Look::Codicon(name) => icon(name, 16.0).into_any(),
        Look::Picture(Some(p)) => place(crate::media::drawn(p, true).style(|s| s.size(16.0, 16.0)).into_any()),
        Look::Glyph { character, family: Some(family), color, size } => place(
            label(move || character.clone())
                .style(move |s| {
                    let s = s.font_family(family.to_string()).font_size(size).line_height(1.0).selectable(false);
                    match color {
                        Some(c) => s.color(c),
                        None => s,
                    }
                })
                .into_any(),
        ),
        _ => empty().style(|s| s.size(16.0, 16.0)).into_any(),
    }
}

/// The icon of a file or folder in the Explorer, by the icon theme in force.
pub fn file_icon(ui: Ui, path: &str, dir: bool, open: bool) -> AnyView {
    let path = path.to_string();
    let l = create_memo(move |_| look(ui, &path, dir, open));
    dyn_container(move || l.get(), drawn).into_any()
}

/// A file's icon on its tab: only with an extension's icon theme (Code Arena's tabs name a file without one).
pub fn tab_icon(ui: Ui, path: &str) -> AnyView {
    let path = path.to_string();
    let l = create_memo(move |_| {
        let s = ui.state::<Icons>();
        if s.theme.with(Option::is_none) { Look::Blank } else { look(ui, &path, false, false) }
    });
    dyn_container(move || l.get(), drawn)
        .style(move |s| s.margin_right(4.0).apply_if(l.with(|l| *l == Look::Blank), |s| s.hide()))
        .into_any()
}

/// Whether the icon theme in force hides the Explorer's arrows. Followed.
pub fn hides_arrows(ui: Ui) -> bool {
    ui.state::<Icons>().theme.with(|t| t.as_ref().is_some_and(|t| t.hides_arrows))
}

/// A picture of an icon read: drawn at 32 px, its transparency kept (an SVG drawn, a PNG made smaller).
pub(super) fn picture(bytes: &[u8], path: &str) -> Result<Decoded, String> {
    let rgba = if path.to_lowercase().ends_with(".svg") {
        use resvg::{tiny_skia, usvg};
        let tree = usvg::Tree::from_data(bytes, &crate::media::svg_options()).map_err(|e| e.to_string())?;
        let size = tree.size();
        let scale = DRAWN as f32 / size.width().max(size.height()).max(1.0);
        let (w, h) = ((size.width() * scale).round().max(1.0) as u32, (size.height() * scale).round().max(1.0) as u32);
        let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("too large to draw")?;
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        let px = pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        image::RgbaImage::from_raw(w, h, px).ok_or("it could not be drawn")?
    } else {
        let p = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
        let p = if p.width().max(p.height()) > DRAWN { p.thumbnail(DRAWN, DRAWN) } else { p };
        p.into_rgba8()
    };
    let (width, height) = rgba.dimensions();
    Ok(Decoded { width, height, drawn: (width, height), rgba: rgba.into_raw() })
}

/// A theme's font loaded into the window's fonts: the family its characters are drawn in. WOFF is not read.
pub(super) fn font(bytes: Vec<u8>, path: &str) -> Result<String, String> {
    let lower = path.to_lowercase();
    if lower.ends_with(".woff") || lower.ends_with(".woff2") {
        return Err("WOFF fonts are not read, only TTF and OTF ones".into());
    }
    let mut fonts = floem::text::FONT_SYSTEM.lock();
    let db = fonts.db_mut();
    let before = db.len();
    db.load_font_data(bytes);
    let family = db.faces().skip(before).find_map(|f| f.families.first().map(|(n, _)| n.clone()));
    family.ok_or_else(|| "it is not a font".to_string())
}

/// Preferences: File Icon Theme: None, Code Arena's, then the extensions', the one hovered shown at once.
fn pick(ui: Ui, send: &Send) {
    let s = ui.state::<Icons>();
    let current = s.setting.get_untracked();
    let mark = |id: &str| if id == current { "current" } else { "" };
    let mut items = vec![
        quick::item("", "None").description(format!("Disable File Icons {}", mark("")).trim()),
        quick::item(OWN, "Code Arena").description(mark(OWN)).group("file icon themes"),
    ];
    for t in brought(ui) {
        let id = text(&t, "id");
        let label = t["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(id);
        items.push(quick::item(id, label).description(mark(id)).group("file icon themes"));
    }
    let send = send.clone();
    let (ahead, after) = (send.clone(), send.clone());
    quick::pick("Select File Icon Theme (Up/Down Keys to Preview)")
        .placeholder("Select File Icon Theme (Up/Down Keys to Preview)")
        .items(items)
        .active(&current)
        .on_active(move |item| {
            let shown = item.map(|i| i.id.clone());
            if s.preview.get_untracked() != shown {
                s.preview.set(shown);
                make(ui, &ahead);
            }
        })
        .open(ui, move |picked| {
            // The one picked stays shown until the settings say it; the one in force again, nothing is held.
            let held = match picked {
                Some(i) if i.id != current => {
                    send(json!({"type": "set_setting", "key": "workbench.iconTheme", "value": i.id}));
                    Some(i.id)
                }
                _ => None,
            };
            if s.preview.get_untracked() != held {
                s.preview.set(held);
            }
            make(ui, &after);
        });
}

/// The picker and the theme in force followed.
pub(super) fn register(ui: Ui, send: &Send) {
    let s = ui.state::<Icons>();
    s.send.set(Some(send.clone()));
    add(command(SELECT, "Preferences", "File Icon Theme", pick));
    let send = send.clone();
    ui.scope.create_effect(move |_| {
        let now = s.setting.get();
        // A theme picked is let go once the settings give it.
        if s.preview.get_untracked().as_deref() == Some(now.as_str()) {
            s.preview.set(None);
        }
        make(ui, &send);
    });
}

/// A file icon theme the settings refused to keep: the one picked is let go, and the setting's shown again.
pub(super) fn refused(ui: Ui, send: &Send, m: &Value) {
    let s = ui.state::<Icons>();
    if m["key"] == "workbench.iconTheme" && s.preview.get_untracked().is_some() {
        s.preview.set(None);
        make(ui, send);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme() -> Theme {
        Theme::of(
            "acme.icons",
            "dist/icons.json",
            &json!({
                "iconDefinitions": {
                    "_file": {"iconPath": "./file.svg"},
                    "_folder": {"iconPath": "../art/folder.svg"},
                    "_folder_open": {"iconPath": "./folder-open.svg"},
                    "_ts": {"iconPath": "./ts.svg"},
                    "_spec": {"iconPath": "./spec.svg"},
                    "_src": {"iconPath": "./src.svg"},
                    "_pkg": {"fontCharacter": "\\e001", "fontColor": "#cc3e44", "fontSize": "150%"},
                    "_py": {"iconPath": "./python.svg"},
                    "_ts_light": {"iconPath": "./ts-light.svg"},
                },
                "fonts": [{"id": "seti", "src": [{"path": "./seti.ttf", "format": "truetype"}]}],
                "file": "_file",
                "folder": "_folder",
                "folderExpanded": "_folder_open",
                "folderNames": {"src": "_src"},
                "fileExtensions": {"ts": "_ts", "spec.ts": "_spec"},
                "fileNames": {"package.json": "_pkg"},
                "languageIds": {"python": "_py"},
                "light": {"fileExtensions": {"ts": "_ts_light"}},
                "hidesExplorerArrows": true,
            }),
        )
    }

    fn picture(t: &Theme, name: &str, dir: bool, open: bool, language: &str, light: bool) -> String {
        match t.icon(name, dir, open, language, light) {
            Some(Def::Picture(p)) => p.clone(),
            Some(Def::Glyph { character, .. }) => character.chars().map(|c| format!("glyph {:x}", c as u32)).collect(),
            None => "none".into(),
        }
    }

    #[test]
    fn an_entry_takes_its_name_then_its_longest_extension_then_its_language_then_the_default() {
        let t = theme();
        assert_eq!(picture(&t, "Package.json", false, false, "json", false), "glyph e001");
        assert_eq!(picture(&t, "a.spec.ts", false, false, "typescript", false), "dist/spec.svg");
        assert_eq!(picture(&t, "main.ts", false, false, "typescript", false), "dist/ts.svg");
        assert_eq!(picture(&t, "run", false, false, "python", false), "dist/python.svg");
        assert_eq!(picture(&t, "notes.txt", false, false, "plaintext", false), "dist/file.svg");
        // Folders: by name (open or closed), else the folders'.
        assert_eq!(picture(&t, "src", true, true, "", false), "dist/src.svg");
        assert_eq!(picture(&t, "docs", true, false, "", false), "art/folder.svg");
        assert_eq!(picture(&t, "docs", true, true, "", false), "dist/folder-open.svg");
        // The light part over the rest in a light theme.
        assert_eq!(picture(&t, "main.ts", false, false, "typescript", true), "dist/ts-light.svg");
        assert_eq!(picture(&t, "a.spec.ts", false, false, "typescript", true), "dist/spec.svg");
        assert!(t.hides_arrows);
        assert_eq!(t.fonts, [("seti".to_string(), "dist/seti.ttf".to_string())]);
        assert!(matches!(t.defs.get("_pkg"), Some(Def::Glyph { size: Some(24.0), .. })));
    }

    #[test]
    fn an_icon_picture_keeps_its_transparency() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect x="0" y="0" width="8" height="16" fill="#ff0000"/></svg>"##;
        let d = super::picture(svg, "a.svg").expect("drawn");
        assert_eq!(d.drawn, (32, 32));
        assert_eq!(&d.rgba[0..4], &[255, 0, 0, 255]);
        let last = d.rgba.len() - 4;
        assert_eq!(d.rgba[last + 3], 0, "the right half is see-through");
        assert!(super::font(vec![1, 2, 3], "a.woff").is_err_and(|e| e.contains("WOFF")));
    }
}
