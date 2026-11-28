//! Format Document, Format Selection and Format Document With…, formatting on save, and the status bar's formatter,
//! as VS Code's. The session finds and runs the formatters (`ide_format.rs`): `formatters{path, language, id}` lists
//! a language's, with the one in use (`editor.defaultFormatter`, else the first that runs), and
//! `format{path, text, language, formatter?, range?, options, id}` answers `formatted` with the whole text formatted
//! or with why not. A formatted text is put in by one edit of the part that differs, so it is one undo and the caret
//! stays on its line; it is dropped when the tab's text moved on while the formatter ran.
//!
//! Format on save (`editor.formatOnSave`, a language's own value winning) is done for a save asked for (Save, Save
//! All, closing with Save), never for Save without Formatting nor auto save: the file is sent to be saved once its
//! formatter answered, or as it is after `codeArena.formatOnSaveTimeout`. A folder that is not trusted is refused by
//! the session, and `trust.rs` says so with its Trust button.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::Duration;

use floem::prelude::*;
use floem::style::CursorStyle;
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::icons::icon;
use crate::state::{Send, Tab, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{quick, toast};

pub const FORMAT_DOCUMENT: &str = "editor.action.formatDocument";
pub const FORMAT_SELECTION: &str = "editor.action.formatSelection";
pub const FORMAT_WITH: &str = "editor.action.formatDocument.multiple";

/// A formatter as the session lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formatter {
    pub id: String,
    pub name: String,
    /// Where it was found: "project", "global", "settings"; none when it was not.
    pub source: Option<String>,
    pub version: Option<String>,
    pub available: bool,
    pub reason: Option<String>,
    pub hint: Option<String>,
}

impl Formatter {
    fn of(v: &Value) -> Formatter {
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        Formatter {
            id: text("id").unwrap_or_default(),
            name: text("name").or_else(|| text("id")).unwrap_or_default(),
            source: text("source"),
            version: text("version"),
            available: v["available"].as_bool().unwrap_or(false),
            reason: text("reason"),
            hint: text("hint"),
        }
    }
}

/// A language's formatters and the id of the one in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub items: Vec<Formatter>,
    pub default: Option<String>,
}

impl Listing {
    pub fn of(m: &Value) -> Listing {
        Listing {
            items: m["items"].as_array().into_iter().flatten().map(Formatter::of).collect(),
            default: m["default"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        }
    }

    /// The formatter in use, when there is one.
    pub fn current(&self) -> Option<&Formatter> {
        let id = self.default.as_deref()?;
        self.items.iter().find(|f| f.id == id)
    }
}

/// Why a text was sent to be formatted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// Format Document, Format Selection, Format Document With….
    Asked,
    /// Format on save: the file is saved once it is answered.
    Save,
}

/// A text on its way to its formatter.
#[derive(Clone, Debug)]
struct Job {
    path: String,
    /// The hash of the text sent: an answer for another text is dropped.
    hash: u64,
    why: Why,
    /// The range sent, for Format Selection.
    range: Option<Value>,
}

/// What a listing was asked for, besides the status bar.
#[derive(Clone, Debug)]
enum Then {
    /// The status bar's item.
    Status,
    /// Format Document With…'s picker, for this file.
    With(String),
}

/// What formatting keeps while the window is open.
#[derive(Clone, Copy)]
struct Formats {
    /// Counted up for each request: its id.
    next: RwSignal<u64>,
    /// The texts sent to be formatted, by their request's id.
    jobs: RwSignal<HashMap<String, Job>>,
    /// The listings asked for, by their request's id.
    asked: RwSignal<HashMap<String, Then>>,
    /// Each language's formatters, as last listed.
    listings: RwSignal<HashMap<String, Listing>>,
}

impl crate::ext::State for Formats {
    fn new(ui: Ui) -> Self {
        Formats {
            next: ui.scope.create_rw_signal(0),
            jobs: ui.scope.create_rw_signal(HashMap::new()),
            asked: ui.scope.create_rw_signal(HashMap::new()),
            listings: ui.scope.create_rw_signal(HashMap::new()),
        }
    }
}

fn hash_of(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn next_id(ui: Ui, kind: &str) -> String {
    let s = ui.state::<Formats>();
    let n = s.next.get_untracked() + 1;
    s.next.set(n);
    format!("{kind}{n}")
}

/// A byte offset of `text` taken back to the start of the character it is in, and to the text's end at most.
fn floor(text: &str, offset: usize) -> usize {
    let mut at = offset.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// A byte offset of `text` as the session's ranges say it: its 0-based line and its column in characters.
pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..floor(text, offset)];
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count(), before[start..].chars().count())
}

/// The range Format Selection sends for a selection of `text` from `a` to `b` (byte offsets, either way round): the
/// selection, or the caret's whole line when nothing is selected, as VS Code's.
pub fn range_of(text: &str, a: usize, b: usize) -> Value {
    let (mut from, mut to) = (floor(text, a.min(b)), floor(text, a.max(b)));
    if from == to {
        from = text[..from].rfind('\n').map_or(0, |i| i + 1);
        to = text[to..].find('\n').map_or(text.len(), |i| to + i);
    }
    let point = |o| {
        let (line, character) = position(text, o);
        json!({"line": line, "character": character})
    };
    json!({"start": point(from), "end": point(to)})
}

/// The file tab shown now, when it is a file's text.
fn file_shown(ui: Ui) -> Option<Tab> {
    let path = ui.active.get_untracked()?;
    ui.tab(&path).filter(|t| t.is_file() && t.kind.is_none())
}

/// Whether the tab shown is a file's text, followed.
fn shown(ui: Ui) -> bool {
    crate::editor::kinds::text_shown(ui) && ui.active.with(|a| a.as_ref().is_some_and(|p| !p.starts_with("untitled:")))
}

/// A text sent to be formatted: the whole of it, or a range, by the formatter in use or one named.
fn request(ui: Ui, send: &Send, tab: &Tab, range: Option<Value>, formatter: Option<&str>, why: Why) -> String {
    let id = next_id(ui, "format");
    let text = tab.text();
    let lang = crate::language::now(ui, &tab.path);
    let indent = crate::indent::indent(ui, &tab.path);
    let mut m = json!({
        "type": "format",
        "path": tab.path,
        "text": text,
        "language": lang,
        "options": {"tabSize": indent.size, "insertSpaces": indent.spaces},
        "id": id,
    });
    if let Some(range) = &range {
        m["range"] = range.clone();
    }
    if let Some(f) = formatter {
        m["formatter"] = json!(f);
    }
    ui.state::<Formats>().jobs.update(|j| {
        j.insert(id.clone(), Job { path: tab.path.clone(), hash: hash_of(&text), why, range });
    });
    send(m);
    id
}

/// Format Document: the file shown, by the formatter in use.
pub fn format_document(ui: Ui, send: &Send) {
    if let Some(tab) = file_shown(ui) {
        request(ui, send, &tab, None, None, Why::Asked);
    }
}

/// Format Selection: what is selected in the file shown (the caret's line when nothing is).
pub fn format_selection(ui: Ui, send: &Send) {
    let Some(tab) = file_shown(ui) else { return };
    let live = ui.live.with_untracked(|l| l.as_ref().filter(|(p, _)| *p == tab.path).map(|(_, e)| e.clone()));
    let Some(e) = live else { return };
    let (a, b) = e.cursor.with_untracked(|c| c.get_selection().unwrap_or((c.offset(), c.offset())));
    let range = range_of(&tab.text(), a, b);
    request(ui, send, &tab, Some(range), None, Why::Asked);
}

/// Format on save, for a save asked for: true when the file's text was sent to its formatter, and is saved (by
/// `save::write`) once it is answered or its time is up; false to save it now.
pub fn before_save(ui: Ui, tab: &Tab, send: &Send) -> bool {
    let lang = crate::language::now(ui, &tab.path);
    if !tab.is_file() || !crate::settings::flag(ui, "editor.formatOnSave", Some(lang)) {
        return false;
    }
    // A language known to have no formatter that runs is saved at once, as VS Code saves it.
    let s = ui.state::<Formats>();
    let none = s.listings.with_untracked(|l| l.get(lang).is_some_and(|l| !l.items.iter().any(|f| f.available)));
    if none && !crate::lsp::actions::can_format(ui, &tab.path) {
        return false;
    }
    // A save asked for again while the first waits takes its place.
    s.jobs.update(|j| j.retain(|_, job| !(job.why == Why::Save && job.path == tab.path)));
    let id = request(ui, send, tab, None, None, Why::Save);
    let wait = crate::settings::number(ui, "codeArena.formatOnSaveTimeout", None).max(100.0) as u64;
    floem::action::exec_after(Duration::from_millis(wait), move |_| give_up(ui, &id, wait));
    true
}

/// The time of a format on save is up: its file is saved as it is, and its answer, when it comes, dropped.
fn give_up(ui: Ui, id: &str, waited: u64) {
    let s = ui.state::<Formats>();
    let Some(job) = s.jobs.with_untracked(|j| j.get(id).cloned()) else { return };
    s.jobs.update(|j| {
        j.remove(id);
    });
    toast::warning(ui, &format!("Aborted format on save after {waited}ms"));
    if let Some(send) = ui.out.get_untracked() {
        crate::save::write(ui, &job.path, &send, crate::save::How::Asked);
    }
}

/// What a formatter's error is said as: its words, and where in the file when it said so.
pub fn error_text(m: &Value) -> String {
    let name = m["name"].as_str().or(m["formatter"].as_str()).filter(|s| !s.is_empty());
    let error = m["error"].as_str().unwrap_or("The formatter failed.");
    let mut text = match name {
        Some(n) => format!("{n}: {error}"),
        None => error.to_string(),
    };
    if let Some(line) = m["line"].as_u64() {
        text.push_str(&format!(" (Ln {line}"));
        if let Some(col) = m["col"].as_u64() {
            text.push_str(&format!(", Col {col}"));
        }
        text.push(')');
    }
    text
}

/// A formatter's answer: its text put in when the tab still has the text sent, and the file saved after when it
/// was for a save; an error said (a refusal for a folder not trusted is `trust.rs`'s to say).
fn formatted(ui: Ui, m: &Value, send: &Send) {
    let s = ui.state::<Formats>();
    let id = m["id"].as_str().unwrap_or("");
    let Some(job) = s.jobs.with_untracked(|j| j.get(id).cloned()) else { return };
    s.jobs.update(|j| {
        j.remove(id);
    });
    // The project has no formatter for it: its language server formats it, when it can (the job waits for its
    // answer, which comes back here).
    if m["kind"] == "not_found"
        && m["error"].is_string()
        && crate::lsp::actions::format_instead(ui, send, &job.path, job.range.as_ref(), id)
    {
        s.jobs.update(|j| {
            j.insert(id.to_string(), job);
        });
        return;
    }
    let tab = ui.tab(&job.path);
    match (m["error"].as_str(), m["text"].as_str(), &tab) {
        (Some(_), _, _) => {
            let kind = m["kind"].as_str().unwrap_or("");
            match (kind, job.why) {
                ("not_trusted", _) => {}
                // Format on save without a formatter saves quietly, as VS Code's.
                ("not_found", Why::Save) => {}
                ("not_found", Why::Asked) => {
                    let lang = tab.as_ref().map_or("", |t| crate::language::now(ui, &t.path));
                    let name = crate::language::name(lang).to_string();
                    toast::info(ui, &format!("There is no formatter for '{name}' files installed."));
                }
                _ => {
                    toast::error(ui, &error_text(m));
                }
            }
        }
        (None, Some(text), Some(tab)) if hash_of(&tab.text()) == job.hash => {
            let old = tab.text();
            // The document's own line ending is kept: a formatter that writes "\r\n" for its "\n" changes nothing.
            let text = if old.contains('\r') { text.to_string() } else { text.replace("\r\n", "\n") };
            if text != old {
                ui.edit_to(tab, &text);
            }
        }
        _ => {}
    }
    if job.why == Why::Save {
        crate::save::write(ui, &job.path, send, crate::save::How::Asked);
    }
}

/// A language's formatters asked for, for the status bar or a picker.
fn list(ui: Ui, send: &Send, path: &str, then: Then) {
    let id = next_id(ui, "formatters");
    ui.state::<Formats>().asked.update(|a| {
        a.insert(id.clone(), then);
    });
    send(json!({"type": "formatters", "path": path, "language": crate::language::now(ui, path), "id": id}));
}

/// The message that makes `id` the formatter of `lang`'s files, in the person's settings.
pub fn default_message(id: &str, lang: &str) -> Value {
    json!({"type": "set_setting", "key": "editor.defaultFormatter", "value": id, "where": "user", "lang": lang})
}

/// The rows of a picker of formatters: each by name, the one in use and those that cannot run said so.
fn rows(listing: &Listing) -> Vec<quick::Item> {
    listing
        .items
        .iter()
        .map(|f| {
            let mut row = quick::item(&f.id, &f.name);
            if listing.default.as_deref() == Some(&f.id) {
                row = row.description("(default)");
            }
            if !f.available {
                row = row.detail(f.reason.as_deref().unwrap_or("It cannot run."));
            }
            row
        })
        .collect()
}

/// Format Document With…: the formatters of the file's language, then Configure Default Formatter….
fn pick_with(ui: Ui, send: &Send, path: String, listing: Listing) {
    let mut items = rows(&listing);
    items.push(quick::item("configure", "Configure Default Formatter...").group(" "));
    let send = send.clone();
    let active = listing.default.clone().unwrap_or_default();
    quick::pick("").back_to_editor(ui).placeholder("Select a formatter").items(items).active(&active).open(
        ui,
        move |picked| {
            let Some(picked) = picked else { return };
            match picked.id.as_str() {
                "configure" => configure(ui, &send, &path, &listing),
                id => {
                    if let Some(tab) = ui.tab(&path) {
                        request(ui, &send, &tab, None, Some(id), Why::Asked);
                    }
                }
            }
        },
    );
}

/// Configure Default Formatter…: the formatter picked kept as the language's `editor.defaultFormatter`.
fn configure(ui: Ui, send: &Send, path: &str, listing: &Listing) {
    let lang = crate::language::now(ui, path);
    let send = send.clone();
    let placeholder = format!("Select a default formatter for '{}' files", crate::language::name(lang));
    let active = listing.default.clone().unwrap_or_default();
    quick::pick("").back_to_editor(ui).placeholder(&placeholder).items(rows(listing)).active(&active).open(
        ui,
        move |picked| {
            if let Some(picked) = picked {
                send(default_message(&picked.id, lang));
            }
        },
    );
}

/// A language's formatters listed: kept for the status bar, and a picker opened when one was asked for.
fn formatters(ui: Ui, m: &Value, send: &Send) {
    let s = ui.state::<Formats>();
    let id = m["id"].as_str().unwrap_or("");
    let then = s.asked.with_untracked(|a| a.get(id).cloned());
    if then.is_some() {
        s.asked.update(|a| {
            a.remove(id);
        });
    }
    let listing = Listing::of(m);
    if let Some(lang) = m["language"].as_str()
        && s.listings.with_untracked(|l| l.get(lang) != Some(&listing))
    {
        s.listings.update(|l| {
            l.insert(lang.to_string(), listing.clone());
        });
    }
    if let Some(Then::With(path)) = then {
        if listing.items.is_empty() {
            let name = crate::language::name(crate::language::now(ui, &path)).to_string();
            toast::info(ui, &format!("There is no formatter for '{name}' files installed."));
        } else {
            pick_with(ui, send, path, listing);
        }
    }
}

/// What the status bar's item says: the name, whether it can run, and its tooltip.
pub fn status_of(listing: &Listing) -> Option<(String, bool, String)> {
    let f = listing.current()?;
    let tip = if f.available {
        let mut tip = format!("Formatter: {}", f.name);
        if let Some(v) = &f.version {
            tip.push_str(&format!(" {v}"));
        }
        if let Some(s) = &f.source {
            tip.push_str(&format!(" ({s})"));
        }
        tip
    } else {
        let mut tip = format!("{} cannot run", f.name);
        if let Some(r) = &f.reason {
            tip.push_str(&format!(": {r}"));
        }
        if let Some(h) = &f.hint {
            tip.push_str(&format!("\n{h}"));
        }
        tip
    };
    Some((f.name.clone(), f.available, tip))
}

/// The status bar's item: the formatter of the file shown, in italic when it cannot run; it picks another.
fn status(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let s = ui.state::<Formats>();
    let shown = ui.scope.create_memo(move |_| {
        if !shown(ui) {
            return None;
        }
        let path = ui.active.get()?;
        Some(crate::language::id(ui, &path).to_string())
    });
    let said = ui.scope.create_memo(move |_| {
        let lang = shown.get()?;
        s.listings.with(|l| l.get(&lang).and_then(status_of))
    });
    let item = h_stack((
        icon("check-all", 14.0),
        label(move || said.with(|s| s.as_ref().map(|(n, _, _)| n.clone()).unwrap_or_default())),
    ))
    .style(|s| s.gap(4.0).items_center())
    .on_click_stop(move |_| format_with(ui, &send));
    tooltip(item, move || label(move || said.with(|s| s.as_ref().map(|(_, _, t)| t.clone()).unwrap_or_default())))
        .style(move |s| {
            let runs = said.with(|s| s.as_ref().map(|(_, a, _)| *a));
            crate::statusbar::item(t, s)
                .cursor(CursorStyle::Pointer)
                .apply_if(runs.is_none(), |s| s.hide())
                .apply_if(runs == Some(false) && *crate::widgets::ITALIC, |s| s.font_style(floem::text::Style::Italic))
        })
        .into_any()
}

/// Format Document With…: the language's formatters listed, then picked from.
pub fn format_with(ui: Ui, send: &Send) {
    if let Some(tab) = file_shown(ui) {
        list(ui, send, &tab.path, Then::With(tab.path.clone()));
    }
}

/// The status bar's listing asked for again, for the file shown.
fn refresh(ui: Ui, send: &Send) {
    if let Some(tab) = file_shown(ui) {
        list(ui, send, &tab.path, Then::Status);
    }
}

/// What it adds to the window's registries, once at start: the commands, the editor's right-click items, the
/// status bar's formatter, and its listing asked for as the file shown changes.
pub fn register(ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::menus::{Menu, add as menu, item};
    let enabled = |ui: Ui| file_shown(ui).is_some();
    add(command(FORMAT_DOCUMENT, "", "Format Document", format_document).when(shown).enabled(enabled));
    add(command(FORMAT_SELECTION, "", "Format Selection", format_selection).when(shown).enabled(enabled));
    add(command(FORMAT_WITH, "", "Format Document With...", format_with).when(shown).enabled(enabled));
    for (at, id) in [FORMAT_DOCUMENT, FORMAT_WITH, FORMAT_SELECTION].into_iter().enumerate() {
        menu(Menu::EditorContext, item(id).group("1_modification").order(at as i32 + 1));
    }
    crate::statusbar::add("status.formatter", crate::statusbar::Side::Right, 250, status);
    // A file shown of a language not listed yet: its formatters asked for once.
    let s = ui.state::<Formats>();
    let lang = ui.scope.create_memo(move |_| {
        let path = ui.active.get().filter(|_| shown(ui))?;
        Some(crate::language::id(ui, &path).to_string())
    });
    ui.scope.create_effect(move |_| {
        let Some(lang) = lang.get() else { return };
        if !s.listings.with_untracked(|l| l.contains_key(&lang))
            && let Some(send) = ui.out.get_untracked()
        {
            refresh(ui, &send);
        }
    });
}

/// The session's messages of formatting taken in: a formatter's answer and a listing. Settings and trust changed:
/// the listing asked for again. Nothing is taken away from the parts after it (`trust.rs` says a refusal).
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "formatted" => formatted(ui, m, send),
        "formatters" => formatters(ui, m, send),
        "settings" | "trust" => {
            // The other languages' listings go (their formatters or default may have changed): each is asked for
            // again when a file of it is shown.
            let s = ui.state::<Formats>();
            let keep = file_shown(ui).map(|t| crate::language::now(ui, &t.path).to_string());
            if s.listings.with_untracked(|l| l.keys().any(|k| Some(k) != keep.as_ref())) {
                s.listings.update(|l| l.retain(|k, _| Some(k) == keep.as_ref()));
            }
            refresh(ui, send);
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use floem::views::editor::core::editor::EditType;
    use floem::views::editor::core::selection::Selection;
    use floem::views::editor::text::Document;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = Rc::new(move |v: Value| to.borrow_mut().push(v));
        ui.out.set(Some(send.clone()));
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "fn  main(){}\n", "modified": 5}), &send);
        ui.active.set(Some("a.rs".into()));
        (ui, send, asked)
    }

    fn of(asked: &Rc<RefCell<Vec<Value>>>, kind: &str) -> Vec<Value> {
        asked.borrow().iter().filter(|m| m["type"] == kind).cloned().collect()
    }

    fn format_on_save(ui: Ui, send: &Send) {
        let values = json!({"editor.formatOnSave": true});
        ui.take(
            &json!({"type": "settings", "values": values, "by_lang": {}, "sources": {}, "problems": [], "files": {}}),
            send,
        );
    }

    #[test]
    fn a_position_is_its_line_and_its_column_in_characters() {
        let text = "ab\nçé x\nz";
        assert_eq!(position(text, 0), (0, 0));
        assert_eq!(position(text, 3), (1, 0));
        // "çé" is four bytes and two characters.
        assert_eq!(position(text, 7), (1, 2));
        assert_eq!(position(text, 8), (1, 3));
        assert_eq!(position(text, 100), (2, 1));
        let r = range_of(text, 8, 3);
        assert_eq!(r, json!({"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}}));
        // Nothing selected: the caret's line, without its line ending.
        let r = range_of(text, 4, 4);
        assert_eq!(r, json!({"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 4}}));
    }

    #[test]
    fn format_document_puts_the_answer_in_as_one_edit_and_drops_one_for_an_older_text() {
        let (ui, send, asked) = window();
        format_document(ui, &send);
        let sent = of(&asked, "format");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["language"], "rust");
        assert_eq!(sent[0]["options"], json!({"tabSize": 4, "insertSpaces": true}));
        assert!(sent[0]["range"].is_null());
        let id = sent[0]["id"].clone();
        ui.take(&json!({"type": "formatted", "path": "a.rs", "id": id, "text": "fn main() {}\n", "formatter": "rustfmt", "name": "rustfmt"}), &send);
        let tab = ui.tab("a.rs").expect("open");
        assert_eq!(tab.text(), "fn main() {}\n");
        assert!(tab.dirty.get_untracked());
        // Typed in while the formatter ran: its answer is dropped.
        format_document(ui, &send);
        let id = of(&asked, "format")[1]["id"].clone();
        tab.doc.edit_single(Selection::caret(0), "// x\n", EditType::InsertChars);
        ui.take(&json!({"type": "formatted", "path": "a.rs", "id": id, "text": "other\n"}), &send);
        assert_eq!(tab.text(), "// x\nfn main() {}\n");
    }

    #[test]
    fn format_on_save_sends_the_file_once_its_formatter_answered() {
        let (ui, send, asked) = window();
        format_on_save(ui, &send);
        crate::save::save(ui, "a.rs", &send, crate::save::How::Asked);
        assert!(of(&asked, "save").is_empty(), "waits for the formatter");
        let id = of(&asked, "format")[0]["id"].clone();
        ui.take(&json!({"type": "formatted", "path": "a.rs", "id": id, "text": "fn main() {}\n"}), &send);
        assert_eq!(of(&asked, "save")[0]["text"], "fn main() {}\n");
        // An error saves it as it is.
        crate::save::save(ui, "a.rs", &send, crate::save::How::Asked);
        let id = of(&asked, "format")[1]["id"].clone();
        ui.take(&json!({"type": "formatted", "path": "a.rs", "id": id, "error": "bad", "kind": "failed", "line": 1, "col": 2}), &send);
        assert_eq!(of(&asked, "save").len(), 2);
    }

    #[test]
    fn a_format_on_save_whose_time_is_up_saves_as_it_is_and_its_late_answer_is_dropped() {
        let (ui, send, asked) = window();
        format_on_save(ui, &send);
        crate::save::save(ui, "a.rs", &send, crate::save::How::Asked);
        let id = of(&asked, "format")[0]["id"].as_str().expect("id").to_string();
        give_up(ui, &id, 1500);
        assert_eq!(of(&asked, "save")[0]["text"], "fn  main(){}\n");
        ui.take(&json!({"type": "formatted", "path": "a.rs", "id": id, "text": "fn main() {}\n"}), &send);
        assert_eq!(ui.tab("a.rs").expect("open").text(), "fn  main(){}\n");
        assert_eq!(of(&asked, "save").len(), 1);
    }

    #[test]
    fn save_without_formatting_and_auto_save_never_format() {
        let (ui, send, asked) = window();
        format_on_save(ui, &send);
        crate::save::save(ui, "a.rs", &send, crate::save::How::AsItIs);
        crate::save::save(ui, "a.rs", &send, crate::save::How::Auto);
        crate::save::save(ui, "a.rs", &send, crate::save::How::Exiting);
        assert!(of(&asked, "format").is_empty());
        assert_eq!(of(&asked, "save").len(), 3);
    }

    #[test]
    fn a_refusal_for_a_folder_not_trusted_is_left_to_trust_and_an_error_says_where() {
        let (ui, send, asked) = window();
        format_document(ui, &send);
        let id = of(&asked, "format")[0]["id"].clone();
        let m = json!({"type": "formatted", "path": "a.rs", "id": id, "error": "not trusted", "kind": "not_trusted"});
        assert!(!take(ui, &m, &send));
        let m = json!({"error": "unexpected token", "name": "Prettier", "line": 3, "col": 7});
        assert_eq!(error_text(&m), "Prettier: unexpected token (Ln 3, Col 7)");
    }

    #[test]
    fn settings_changed_drop_the_listings_of_the_languages_not_shown() {
        let (ui, send, asked) = window();
        ui.take(&json!({"type": "formatters", "language": "python", "items": [], "default": null}), &send);
        assert!(ui.state::<Formats>().listings.with_untracked(|l| l.contains_key("python")));
        format_on_save(ui, &send);
        assert!(!ui.state::<Formats>().listings.with_untracked(|l| l.contains_key("python")));
        // The file shown is listed again.
        assert_eq!(of(&asked, "formatters").last().expect("asked")["language"], "rust");
    }

    #[test]
    fn the_status_says_the_formatter_in_use_and_why_it_cannot_run() {
        let m = json!({"items": [
            {"id": "rustfmt", "name": "rustfmt", "source": "global", "version": "1.8.0", "available": true},
            {"id": "prettier", "name": "Prettier", "available": false, "reason": "the folder is not trusted", "hint": "Trust it."},
        ], "default": "prettier"});
        let mut listing = Listing::of(&m);
        let (name, runs, tip) = status_of(&listing).expect("shown");
        assert_eq!((name.as_str(), runs), ("Prettier", false));
        assert_eq!(tip, "Prettier cannot run: the folder is not trusted\nTrust it.");
        listing.default = Some("rustfmt".into());
        assert_eq!(status_of(&listing).expect("shown").2, "Formatter: rustfmt 1.8.0 (global)");
        listing.default = None;
        assert!(status_of(&listing).is_none());
        assert_eq!(
            default_message("ruff", "python"),
            json!({"type": "set_setting", "key": "editor.defaultFormatter", "value": "ruff", "where": "user", "lang": "python"})
        );
    }
}
