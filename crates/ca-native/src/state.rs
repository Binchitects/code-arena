//! Everything the window shows, as signals, and the session's messages taken into them as the page takes them.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use floem::reactive::{RwSignal, Scope, SignalGet, SignalUpdate, SignalWith, create_rw_signal};
use floem::views::editor::Editor;
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::text::Document;
use floem::views::editor::text_document::TextDocument;
use serde_json::{Value, json};

use crate::colors::Colors;
use crate::dock::Dock;
use crate::model::{Item, Kind};
use crate::outline::Symbol;

pub type Send = Rc<dyn Fn(Value)>;

/// Where a path is once `from` has become `to`: `from` itself, or anything in it; none when it is neither.
pub fn moved_path(path: &str, from: &str, to: &str) -> Option<String> {
    let rest = path.strip_prefix(from)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
}

/// A line the Search view found.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: String,
    pub line: usize,
    /// The part of the line shown (a long line's part around the match).
    pub text: String,
    /// Where the match is in its line, and how long it is (bytes, as the editor counts).
    pub col: usize,
    pub len: usize,
    /// Where the match is in `text`.
    pub at: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub hits: Vec<Hit>,
    pub more: bool,
    pub error: String,
}

/// A file the agent changed in this session: what it was, what it is (none: it was not there, or is gone).
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Change {
    /// VS Code's letter for it: Added, Deleted, Modified.
    pub fn letter(&self) -> &'static str {
        match (&self.before, &self.after) {
            (None, _) => "A",
            (_, None) => "D",
            _ => "M",
        }
    }
}

/// What became of an open file on disk while it has changes not saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnDisk {
    Changed,
    Gone,
}

/// An open editor: its file, its text (kept while another tab is shown), whether it has changes not saved; or a
/// file's changes, shown as a diff (its `path`, the tab's own name among the tabs, is then `changes:` and the file);
/// or a tab of a kind that is not a file's text (`editor::kinds`: its `path` is the kind's name, a colon and the
/// rest, its `file` the rest).
#[derive(Clone)]
pub struct Tab {
    pub path: String,
    pub file: String,
    pub doc: Rc<TextDocument>,
    pub dirty: RwSignal<bool>,
    pub diff: Option<Rc<Vec<crate::diff::Line>>>,
    /// Its syntax colours (and the editor's font), kept with it so a tab shown again is not parsed again.
    pub colours: Rc<crate::highlight::Colours>,
    /// The kind of tab it is, by the kind's name (`editor::kinds`); none: a file's text, or a file's changes.
    pub kind: Option<&'static str>,
}

impl Tab {
    pub fn name(&self) -> String {
        let name = self.file.rsplit('/').next().unwrap_or(&self.file).to_string();
        if self.diff.is_some() { format!("{name} (changes)") } else { name }
    }

    pub fn text(&self) -> String {
        self.doc.text().to_string()
    }

    /// Whether it is a file's text: what is saved to disk, watched on it, and follows the file when it is moved.
    pub fn is_file(&self) -> bool {
        self.diff.is_none() && self.kind.is_none()
    }
}

/// A picker of the Agent view's input: which of its menus is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Picker {
    Mode,
    Model,
    Thinking,
}

#[derive(Clone, Copy)]
pub struct Ui {
    pub colors: RwSignal<Colors>,
    pub themes: RwSignal<Vec<ca_themes::Theme>>,
    pub choice: RwSignal<String>,

    pub items: RwSignal<Vec<Item>>,
    pub next: RwSignal<u64>,
    pub running: RwSignal<bool>,
    pub model: RwSignal<String>,
    pub mode: RwSignal<String>,
    /// The models the session can be given, by their ids, and how much it thinks (`default`, `off`, or a level).
    pub models: RwSignal<Vec<String>>,
    pub thinking: RwSignal<String>,
    /// The input's picker that is open, and the item in it the keys are at.
    pub picker: RwSignal<Option<Picker>>,
    pub picker_at: RwSignal<usize>,
    /// The theme's token colours, made once for a theme (an answer's code is coloured with them).
    pub tokens: RwSignal<Rc<syntect::highlighting::Theme>>,
    pub folder: RwSignal<String>,
    pub branch: RwSignal<String>,
    pub plan: RwSignal<Option<(String, usize, usize)>>,
    pub goal: RwSignal<Option<String>>,
    pub jobs: RwSignal<Vec<(u64, String)>>,
    pub draft: RwSignal<String>,

    /// Where the views are (the dock tree), the groups hidden, and each part's size by its number.
    pub dock: RwSignal<Dock>,
    pub hidden: RwSignal<HashSet<u32>>,
    pub sizes: RwSignal<HashMap<u32, RwSignal<f64>>>,
    /// A view being dragged to dock it.
    pub drag: RwSignal<Option<crate::docking::Drag>>,
    /// The window's size (the parts' sizes are bounded by it).
    pub window: RwSignal<(f64, f64)>,
    /// The title bar's menu open, by its place.
    pub menu: RwSignal<Option<usize>>,
    /// A view's own menu (Move to…), open where it was right-clicked (in the window).
    pub context: RwSignal<Option<(crate::layout::View, f64, f64)>>,
    pub changes: RwSignal<Vec<Change>>,
    /// The shell the session's terminals run (its name, for their tabs).
    pub shell: RwSignal<String>,
    /// The terminal the panel shows, and its screen.
    pub term: RwSignal<crate::terminal::State>,
    pub term_screen: RwSignal<crate::terminal::Screen>,
    /// The window's terminals, as the tabs list shows them.
    pub terms: RwSignal<Vec<crate::terminal::Shell>>,
    /// The number the next terminal takes (none is taken twice).
    pub term_next: RwSignal<u64>,
    /// The size the panel gives a terminal, in columns and lines (0: it has not been laid out yet).
    pub term_size: RwSignal<(usize, usize)>,
    /// Counts each time the terminal is to be given the keys (one made, one chosen in the list).
    pub term_focus: RwSignal<u64>,
    pub search_query: RwSignal<String>,
    pub search_case: RwSignal<bool>,
    pub search_regex: RwSignal<bool>,
    pub search: RwSignal<Option<Found>>,
    /// A line to show in a file once its editor is drawn: the file, the line (from 1), and a number of its own so
    /// the same line asked again is gone to again.
    pub goto: RwSignal<Option<(String, usize, u64)>>,
    /// The view being dragged, and the container it is over.
    /// Where the pointer is in the window (for a menu opened by a right-click).
    pub pointer: RwSignal<(f64, f64)>,
    /// The layout kept for the folder has been read: from then on a change is kept.
    pub loaded: RwSignal<bool>,

    pub tree: RwSignal<HashMap<String, Vec<Entry>>>,
    pub expanded: RwSignal<HashSet<String>>,
    pub selected: RwSignal<String>,
    /// The Explorer's inline input: what it is for (a new file or folder, a row renamed), and what is typed in it.
    pub explorer_edit: RwSignal<Option<crate::explorer::Edit>>,
    pub explorer_text: RwSignal<String>,
    /// The file this window asked the session to make: opened once it is there.
    pub explorer_asked: RwSignal<Option<String>>,
    /// The Explorer's tree, which has the keys again after its menu or its question.
    pub explorer_tree: RwSignal<Option<floem::ViewId>>,
    pub tabs: RwSignal<Vec<Tab>>,
    pub active: RwSignal<Option<String>>,
    pub caret: RwSignal<(usize, usize)>,
    /// A line for the status bar: what was just done, or went wrong.
    pub message: RwSignal<String>,
    /// The quick input open, as it was opened: on files or on the themes (commands are the files' with ">" typed).
    pub quick: RwSignal<Option<crate::palette::Mode>>,
    pub quick_text: RwSignal<String>,
    /// The row chosen, among the rows shown.
    pub quick_at: RwSignal<usize>,
    pub quick_rows: RwSignal<Rc<Vec<crate::palette::Row>>>,
    /// The project's files, as the session listed them last.
    pub quick_files: RwSignal<Rc<crate::palette::Files>>,
    /// The theme in force when the themes were opened, gone back to when none is chosen.
    pub quick_theme: RwSignal<Option<String>>,
    /// The scope open editors' documents live in (not an effect's, which goes when the effect runs again).
    pub scope: Scope,

    /// The way to the session's driver, for the parts that are not handed it (the editor group's own keys).
    pub out: RwSignal<Option<Send>>,
    /// The editor drawn, and its tab: where the find widget and a file read again move the caret.
    pub live: RwSignal<Option<(String, Editor)>>,
    /// Counted up at each edit of an open file (the Outline and the find widget read the text again after it).
    pub edited: RwSignal<u64>,
    /// The Outline: the file it is of, and its symbols.
    pub symbols: RwSignal<(String, Rc<Vec<Symbol>>)>,
    /// The find widget: shown, what it looks for and how, where each match is in the text (from, to), and whether
    /// what it looks for cannot be read (a regular expression that is not one).
    pub find: RwSignal<bool>,
    pub find_query: RwSignal<String>,
    pub find_case: RwSignal<bool>,
    pub find_regex: RwSignal<bool>,
    pub find_hits: RwSignal<Rc<Vec<(usize, usize)>>>,
    pub find_error: RwSignal<bool>,
    /// Counted up when the find widget is asked for: its box takes the keys, with the editor's selection in it.
    pub find_asked: RwSignal<u64>,
    /// The find widget's other options: Match Whole Word, Find in Selection (and the range it looks in, taken when
    /// it was turned on), the replace row shown, what replaces, Preserve Case, and what was looked for and what
    /// replaced before (the oldest first).
    pub find_word: RwSignal<bool>,
    pub find_in_selection: RwSignal<bool>,
    pub find_scope: RwSignal<Option<(usize, usize)>>,
    pub find_replacing: RwSignal<bool>,
    pub find_replace: RwSignal<String>,
    pub find_preserve: RwSignal<bool>,
    pub find_history: RwSignal<Vec<String>>,
    pub replace_history: RwSignal<Vec<String>>,
    /// When each open file was last changed on disk, as the session said last.
    pub modified: RwSignal<HashMap<String, u64>>,
    /// The open files with changes not saved that changed on disk, or are gone from it.
    pub on_disk: RwSignal<HashMap<String, OnDisk>>,
    /// The files asked for again because they changed on disk (their text is taken, their tab is not shown).
    pub reloading: RwSignal<HashSet<String>>,
    /// The tab with changes not saved that is being closed: asked about first.
    pub closing: RwSignal<Option<String>>,
    /// The tab to close once it is saved (Save, in that question).
    pub close_saved: RwSignal<Option<String>>,
    /// The window's parts' own states, each kept by its type (`ext.rs`: `ui.state::<T>()`). A part's state goes
    /// there, never in a field here.
    pub ext: RwSignal<crate::ext::Store>,
}

impl Ui {
    pub fn new() -> Ui {
        let themes = ca_themes::built_in();
        let start = ca_themes::chosen(&themes, "", true);
        let ui = Ui {
            colors: create_rw_signal(Colors::of(&start)),
            themes: create_rw_signal(themes),
            choice: create_rw_signal(String::new()),
            items: create_rw_signal(Vec::new()),
            next: create_rw_signal(1),
            running: create_rw_signal(false),
            model: create_rw_signal(String::new()),
            mode: create_rw_signal(String::new()),
            models: create_rw_signal(Vec::new()),
            thinking: create_rw_signal(String::new()),
            picker: create_rw_signal(None),
            picker_at: create_rw_signal(0),
            tokens: create_rw_signal(Rc::new(crate::highlight::theme_of(&start.json))),
            folder: create_rw_signal(String::new()),
            branch: create_rw_signal(String::new()),
            plan: create_rw_signal(None),
            goal: create_rw_signal(None),
            jobs: create_rw_signal(Vec::new()),
            draft: create_rw_signal(String::new()),
            dock: create_rw_signal(Dock::default()),
            hidden: create_rw_signal(HashSet::new()),
            sizes: create_rw_signal(HashMap::new()),
            drag: create_rw_signal(None),
            window: create_rw_signal((1280.0, 800.0)),
            menu: create_rw_signal(None),
            context: create_rw_signal(None),
            loaded: create_rw_signal(false),
            pointer: create_rw_signal((0.0, 0.0)),
            changes: create_rw_signal(Vec::new()),
            shell: create_rw_signal(String::new()),
            term: create_rw_signal(crate::terminal::State::None),
            term_screen: create_rw_signal(crate::terminal::Screen::default()),
            terms: create_rw_signal(Vec::new()),
            term_next: create_rw_signal(crate::terminal::FIRST_ID),
            term_size: create_rw_signal((0, 0)),
            term_focus: create_rw_signal(0),
            search_query: create_rw_signal(String::new()),
            search_case: create_rw_signal(false),
            search_regex: create_rw_signal(false),
            search: create_rw_signal(None),
            goto: create_rw_signal(None),
            tree: create_rw_signal(HashMap::new()),
            expanded: create_rw_signal(HashSet::new()),
            selected: create_rw_signal(String::new()),
            explorer_edit: create_rw_signal(None),
            explorer_text: create_rw_signal(String::new()),
            explorer_asked: create_rw_signal(None),
            explorer_tree: create_rw_signal(None),
            tabs: create_rw_signal(Vec::new()),
            active: create_rw_signal(None),
            caret: create_rw_signal((1, 1)),
            message: create_rw_signal(String::new()),
            quick: create_rw_signal(None),
            quick_text: create_rw_signal(String::new()),
            quick_at: create_rw_signal(0),
            quick_rows: create_rw_signal(Rc::new(Vec::new())),
            quick_files: create_rw_signal(Rc::new(crate::palette::Files::default())),
            quick_theme: create_rw_signal(None),
            scope: Scope::new(),
            out: create_rw_signal(None),
            live: create_rw_signal(None),
            edited: create_rw_signal(0),
            symbols: create_rw_signal((String::new(), Rc::new(Vec::new()))),
            find: create_rw_signal(false),
            find_query: create_rw_signal(String::new()),
            find_case: create_rw_signal(false),
            find_regex: create_rw_signal(false),
            find_hits: create_rw_signal(Rc::new(Vec::new())),
            find_error: create_rw_signal(false),
            find_asked: create_rw_signal(0),
            find_word: create_rw_signal(false),
            find_in_selection: create_rw_signal(false),
            find_scope: create_rw_signal(None),
            find_replacing: create_rw_signal(false),
            find_replace: create_rw_signal(String::new()),
            find_preserve: create_rw_signal(false),
            find_history: create_rw_signal(Vec::new()),
            replace_history: create_rw_signal(Vec::new()),
            modified: create_rw_signal(HashMap::new()),
            on_disk: create_rw_signal(HashMap::new()),
            reloading: create_rw_signal(HashSet::new()),
            closing: create_rw_signal(None),
            close_saved: create_rw_signal(None),
            ext: create_rw_signal(crate::ext::Store::default()),
        };
        // The editor groups follow the tabs from the start, whoever opens or closes one (`editor::groups`).
        crate::editor::groups::groups(ui);
        ui
    }

    pub(crate) fn id(&self) -> u64 {
        let n = self.next.get_untracked();
        self.next.set(n + 1);
        n
    }

    pub(crate) fn push(&self, kind: Kind) {
        let id = self.id();
        self.items.update(|l| l.push(Item { id, kind }));
    }

    /// The turn's last step, which its calls and Code Arena's notices come to: the last answer after the last
    /// request (an agent's question or a message waiting may come after it), else a new one.
    pub(crate) fn current(&self) -> Item {
        self.last_step().unwrap_or_else(|| self.new_step(false))
    }

    /// The step being written: the turn's last while its words are not all said, else a new one (the words after a
    /// step's calls are the next step's).
    pub(crate) fn step(&self) -> Item {
        match self.last_step() {
            Some(i) if matches!(&i.kind, Kind::Assistant(a) if !a.ended.get_untracked()) => i,
            _ => self.new_step(false),
        }
    }

    /// The model said all its words for a step (`step_end`, before the step's calls run): the step being written
    /// ends; a step that said no words is one of its own, for its calls.
    pub(crate) fn end_step(&self) {
        match self.last_step().map(|i| i.kind) {
            Some(Kind::Assistant(a)) if !a.ended.get_untracked() => a.ended.set(true),
            _ => {
                self.new_step(true);
            }
        }
    }

    /// The last answer since the last request: found from the end, past the items that are neither.
    pub(crate) fn last_step(&self) -> Option<Item> {
        self.items.with_untracked(|l| {
            l.iter()
                .rev()
                .find(|i| matches!(i.kind, Kind::User(_) | Kind::Assistant(_)))
                .filter(|i| matches!(i.kind, Kind::Assistant(_)))
                .cloned()
        })
    }

    fn new_step(&self, ended: bool) -> Item {
        let item = Item { id: self.id(), kind: Kind::assistant(self.scope) };
        if let Kind::Assistant(a) = &item.kind {
            a.ended.set(ended);
        }
        self.items.update(|l| l.push(item.clone()));
        item
    }

    /// The theme in force, as its JSON (for the editor's syntax colours).
    pub fn theme_json(&self) -> Value {
        crate::theme_menu::theme(*self).json
    }

    /// The theme in force applied (`theme_menu.rs` says which it is: the setting, the system's, one previewed).
    pub(crate) fn apply_theme(&self) {
        let t = crate::theme_menu::theme(*self);
        // The same theme again (every `state` says it) changes nothing: what is drawn with its colours is not made
        // again, and a code block going with the thread it is in is not given lines first.
        let colors = crate::accessibility::adjusted(Colors::of(&t), crate::accessibility::seeing(*self));
        if self.colors.get_untracked() == colors {
            return;
        }
        self.colors.set(colors);
        self.tokens.set(Rc::new(crate::highlight::theme_of(&t.json)));
        crate::terminal::recolour(*self);
    }

    /// A theme shown without being kept (the theme pick's preview, and its way back).
    pub fn show_theme(&self, choice: &str) {
        self.choice.set(choice.to_string());
        self.apply_theme();
    }

    pub fn tab(&self, path: &str) -> Option<Tab> {
        self.tabs.with_untracked(|t| t.iter().find(|t| t.path == path).cloned())
    }

    /// A file opened in an editor: its tab shown, or asked of the session when it is not open yet.
    pub fn open(&self, path: &str, send: &Send) {
        self.selected.set(path.to_string());
        self.show_editor();
        // A picture, a sound or a video opens in a tab of its own, not as text.
        if crate::media::open(*self, path, send) {
            return;
        }
        if self.tab(path).is_some() {
            self.active.set(Some(path.to_string()));
        } else {
            send(json!({"type": "open", "path": path}));
        }
    }

    /// A file's changes in the compare editor: what it was before the agent beside the file (`compare`).
    pub fn open_changes(&self, c: &Change) {
        let send: Send = self.out.get_untracked().unwrap_or_else(|| Rc::new(|_| {}));
        crate::compare::open_change(*self, &send, c);
    }

    /// A file opened at a line (a search's hit).
    pub fn open_at(&self, path: &str, line: usize, send: &Send) {
        let n = self.goto.with_untracked(|g| g.as_ref().map(|g| g.2 + 1).unwrap_or(0));
        self.goto.set(Some((path.to_string(), line, n)));
        self.open(path, send);
    }

    /// A tab closed in the focused group (or the group that has it): only that group's tab when another group shows the file too, else the
    /// document (`close_document`).
    pub fn close(&self, path: &str) {
        crate::editor::groups::close_in(*self, crate::editor::groups::holder(*self, path), path);
    }

    /// A document closed in every group; one with changes not saved is shown and asked about first (Save, Don't
    /// Save, Cancel).
    pub fn close_document(&self, path: &str) {
        if self.tab(path).is_some_and(|t| t.diff.is_none() && t.dirty.get_untracked()) {
            self.active.set(Some(path.to_string()));
            self.closing.set(Some(path.to_string()));
        } else {
            self.close_now(path);
        }
    }

    /// A tab closed whatever is in it.
    pub fn close_now(&self, path: &str) {
        if self.closing.with_untracked(|c| c.as_deref() == Some(path)) {
            self.closing.set(None);
        }
        let tabs = self.tabs.get_untracked();
        let Some(at) = tabs.iter().position(|t| t.path == path) else { return };
        // Its changes not saved are let go of, and so is what hot exit kept of them.
        if tabs[at].is_file()
            && tabs[at].dirty.get_untracked()
            && let Some(send) = self.out.get_untracked()
        {
            crate::save::discarded(*self, path, &send);
        }
        self.tabs.update(|t| {
            t.remove(at);
        });
        self.modified.update(|m| {
            m.remove(path);
        });
        self.forget_on_disk(path);
        if self.active.get_untracked().as_deref() == Some(path) {
            let rest = self.tabs.get_untracked();
            self.active.set(rest.get(at.min(rest.len().saturating_sub(1))).map(|t| t.path.clone()));
        }
        // The last tab closed with the content's other part hidden would leave a window with nothing drawn.
        if self.tabs.with_untracked(Vec::is_empty) {
            self.keep_content_shown();
        }
    }

    pub fn save(&self, send: &Send) {
        if let Some(path) = self.active.get_untracked() {
            self.save_tab(&path, send);
        }
    }

    /// A tab saved as the person asks it to be (Save, the close question's Save): `save.rs`.
    pub fn save_tab(&self, path: &str, send: &Send) {
        crate::save::save(*self, path, send, crate::save::How::Asked);
    }

    /// A file read again from disk: its text is taken when it comes, its tab left where it is.
    pub fn reload(&self, path: &str, send: &Send) {
        self.reloading.update(|r| {
            r.insert(path.to_string());
        });
        send(json!({"type": "open", "path": path}));
    }

    /// What is on disk taken in place of a tab's changes not saved.
    pub fn take_disk(&self, path: &str, send: &Send) {
        if let Some(tab) = self.tab(path) {
            tab.dirty.set(false);
            crate::save::discarded(*self, path, send);
            self.reload(path, send);
        }
    }

    /// A tab's own changes kept though the file changed on disk: no more said of it.
    pub fn forget_on_disk(&self, path: &str) {
        if self.on_disk.with_untracked(|d| d.contains_key(path)) {
            self.on_disk.update(|d| {
                d.remove(path);
            });
        }
    }

    /// A tab's text made what is on disk, by the part that differs only (what is before and after it stands, and is
    /// not coloured again); the caret stays on its line.
    pub(crate) fn replace(&self, tab: &Tab, text: &str) {
        floem::reactive::batch(|| {
            self.edit_to(tab, text);
            tab.dirty.set(false);
        });
    }

    /// A tab's text made `text` by one edit of the part that differs (one undo), the caret kept on its line. The
    /// tab has changes not saved after it, as after any edit.
    pub(crate) fn edit_to(&self, tab: &Tab, text: &str) {
        let old = tab.text();
        let Some((from, to, with)) = changed(&old, text) else { return };
        let live = self.live.with_untracked(|l| l.as_ref().filter(|(p, _)| *p == tab.path).map(|(_, e)| e.clone()));
        floem::reactive::batch(|| {
            let caret = live.as_ref().map(|e| e.offset_to_line_col(e.cursor.with_untracked(|c| c.offset())));
            tab.doc.edit_single(Selection::region(from, to), with, EditType::Other);
            if let (Some(e), Some((line, col))) = (live, caret) {
                let line = line.min(e.last_line());
                let at = e.offset_of_line_col(line, col.min(e.line_end_col(line, true)));
                e.cursor.update(|c| c.set_insert(Selection::caret(at)));
            }
        });
    }

    /// The look kept for this folder: what both modes share (what is open, the draft, the parts' own choices), the
    /// mode's own layout ([`Ui::layout_state`]), and the mode it is the look of (`workbench_mode`).
    pub fn view_state(&self) -> Value {
        let mut v = self.shared_view_state();
        if let (Some(v), Value::Object(own)) = (v.as_object_mut(), self.layout_state()) {
            v.extend(own);
            v.insert("workbench_mode".into(), json!(crate::workbench_mode::now(*self).name()));
        }
        v
    }

    /// The mode's own layout: where the views are, the groups hidden, the parts' sizes. A switch of mode swaps
    /// only this.
    pub fn layout_state(&self) -> Value {
        // In Zen mode, the groups hidden before it (`layout_commands`): a start after it shows them.
        let mut hidden: Vec<u32> = crate::layout_commands::kept_hidden(*self).into_iter().collect();
        hidden.sort();
        let dock = self.dock.get_untracked();
        // The sizes of the parts there are: one of a part gone (or of the other mode's layout) is not kept.
        let parts = dock.parts();
        json!({
            "dock": dock.to_json(),
            "hidden": hidden,
            // As kept: one drawn smaller for want of room keeps the size it had.
            "sizes": self.sizes.with_untracked(|m| m.keys().copied().filter(|id| parts.contains(id)).collect::<Vec<_>>())
                .into_iter()
                .map(|id| (id.to_string(), json!(self.kept_size(id))))
                .collect::<serde_json::Map<_, _>>(),
        })
    }

    /// What both modes share of the look.
    fn shared_view_state(&self) -> Value {
        let editors: Vec<String> =
            self.tabs.with_untracked(|t| t.iter().filter(|t| t.is_file()).map(|t| t.path.clone()).collect());
        // The tabs that are not files and are kept all the same (`editor::kinds`).
        let kind_tabs = crate::editor::kinds::kept(*self);
        let active = self.active.get_untracked().filter(|a| editors.contains(a) || kind_tabs.contains(a));
        // The order they are all in: the files come one by one at the next start, the others are made at once.
        let tabs: Vec<String> = self.tabs.with_untracked(|t| {
            t.iter().map(|t| &t.path).filter(|p| editors.contains(p) || kind_tabs.contains(p)).cloned().collect()
        });
        json!({
            "editors": editors,
            "kind_tabs": kind_tabs,
            "tabs": tabs,
            "active": active,
            "groups": crate::editor::groups::kept(*self),
            "draft": self.draft.get_untracked(),
            "search": crate::search::kept(*self),
            "activity_bar": crate::activity_bar::kept(*self),
            "quick": crate::quick_modes::kept(*self),
            "scm_tree": crate::scm::tree::kept(*self),
            "breakpoints": crate::debug::editor::kept(*self),
            "debug_view": crate::run_debug::kept(*self),
            "windows": crate::docking::kept_places(*self),
        })
    }

    fn restore(&self, v: &Value, send: &Send) {
        if !v.is_object() {
            return;
        }
        // The files that were open, opened again in their order; the one shown last asked once more (the answers
        // come in the order asked, each shown as it comes), so it is the one shown.
        let editors: Vec<&str> = v["editors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        for p in &editors {
            send(json!({"type": "open", "path": p}));
        }
        if let Some(a) = v["active"].as_str().filter(|a| editors.contains(a)) {
            send(json!({"type": "open", "path": a}));
        }
        // The editor groups made again, waiting for their tabs (`editor::groups`).
        crate::editor::groups::restore(*self, v);
        // The kept tabs that are not files, each made again by its kind; one of them shown last is shown again
        // once the files have come.
        crate::editor::kinds::restore_all(*self, send, v);
        // Where the floating views' windows were, before they are opened again (the ones open now closed first,
        // their places kept with the look before this one).
        self.close_floating();
        crate::docking::restore_places(*self, &v["windows"]);
        self.restore_layout(v);
    }

    /// A mode's own layout put in place ([`Ui::layout_state`]): none kept (or one kept in the old form, three
    /// containers) is the mode's first layout. Every part's size is the one kept, or its first: no size is carried
    /// over from the layout before.
    pub fn restore_layout(&self, v: &Value) {
        let dock = match Dock::read(&v["dock"]) {
            // One kept before the centre was (1.6): in Workflow mode the chat is the centre, as its first layout
            // has it; the editor's area beside it then keeps no room while it has no tab.
            Some(d)
                if v["dock"].get("centre").is_none()
                    && crate::workbench_mode::now(*self) == crate::workbench_mode::Mode::Workflow =>
            {
                d.with_chat_centre()
            }
            Some(d) => d,
            None => crate::workbench_mode::first_dock(*self),
        };
        let mut groups = Vec::new();
        dock.root.groups(&mut groups);
        let parts = dock.parts();
        let hidden = v["hidden"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_u64().map(|x| x as u32))
            // The editor's area may be hidden too (1.6 shows it all the same).
            .filter(|g| groups.contains(g) || *g == crate::dock::EDITOR)
            .collect();
        crate::layout_commands::set_kept_hidden(*self, &dock, hidden);
        self.close_floating();
        self.dock.set(dock);
        self.open_floating();
        let kept: HashMap<u32, f64> = v["sizes"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(id, size)| Some((id.parse::<u32>().ok()?, size.as_f64().filter(|x| x.is_finite())?)))
            .filter(|(id, _)| parts.contains(id))
            .collect();
        let made: Vec<u32> = self.sizes.with_untracked(|m| m.keys().copied().collect());
        for id in made.into_iter().filter(|id| !kept.contains_key(id)) {
            let first = crate::dock::first_size(id);
            if self.size(id).get_untracked() != first {
                self.size(id).set(first);
            }
        }
        for (id, x) in kept {
            self.size(id).set(x.clamp(77.0, 4000.0));
        }
        // Fitted to the window once laid out, as after a resize: what has no room in it is hidden for the while.
        crate::docking::fit_anew(*self);
    }

    /// A folder in the Explorer opened or closed; its entries asked for the first time it opens.
    pub fn toggle_folder(&self, path: &str, send: &Send) {
        let open = self.expanded.with_untracked(|e| e.contains(path));
        self.expanded.update(|e| {
            if open {
                e.remove(path);
            } else {
                e.insert(path.to_string());
            }
        });
        if !open && self.tree.with_untracked(|t| !t.contains_key(path)) {
            send(json!({"type": "ls", "path": path}));
        }
    }

    /// A file or a folder was moved: its open editors, the selection and the open folders follow it (and all that
    /// was in it, when it is a folder).
    pub fn moved(&self, from: &str, to: &str) {
        let now = |p: &str| moved_path(p, from, to);
        // Its groups first: the tab renamed is then still in them.
        crate::editor::groups::moved(*self, from, to);
        self.tabs.update(|tabs| {
            for t in tabs.iter_mut().filter(|t| t.is_file()) {
                if let Some(n) = now(&t.path) {
                    t.path = n.clone();
                    t.file = n;
                }
            }
        });
        if let Some(n) = self.active.get_untracked().as_deref().and_then(now) {
            self.active.set(Some(n));
        }
        if let Some(n) = now(&self.selected.get_untracked()) {
            self.selected.set(n);
        }
        self.expanded.update(|e| *e = e.drain().map(|p| now(&p).unwrap_or(p)).collect());
        self.tree.update(|t| *t = t.drain().map(|(p, v)| (now(&p).unwrap_or(p), v)).collect());
    }

    /// A file or a folder was deleted: its editors close (and those of all that was in it).
    pub fn gone(&self, path: &str) {
        let inside = |p: &str| moved_path(p, path, "").is_some();
        let open: Vec<String> = self.tabs.with_untracked(|tabs| {
            tabs.iter().filter(|t| t.is_file() && inside(&t.path)).map(|t| t.path.clone()).collect()
        });
        for p in open {
            self.close_document(&p);
        }
        if inside(&self.selected.get_untracked()) {
            self.selected.set(String::new());
        }
        self.expanded.update(|e| e.retain(|p| !inside(p)));
        self.tree.update(|t| t.retain(|p, _| !inside(p)));
    }

    /// One message from the session, as the page takes it: the window's parts are given it first (`ext::take`), then
    /// what is the whole window's is taken in here (the session's state, the theme), then the parts that asked to
    /// be called after are (`ext::after`).
    pub fn take(&self, m: &Value, send: &Send) {
        if crate::ext::take(*self, m, send) {
            return;
        }
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        match m["type"].as_str().unwrap_or("") {
            "state" => {
                self.model.set(s("model"));
                self.mode.set(s("mode"));
                self.thinking.set(s("thinking"));
                self.models.set(
                    m["models"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                );
                self.folder.set(s("folder"));
                self.branch.set(s("branch"));
                self.running.set(m["running"] == true);
                self.shell.set(s("shell"));
                self.choice.set(s("theme"));
                self.apply_theme();
                self.items.set(crate::agent::stream::thread_of(*self, m));
                if !self.loaded.get_untracked() {
                    self.restore(&m["view_state"], send);
                    self.loaded.set(true);
                    if let Some(path) = crate::start_file() {
                        self.open(&path, send);
                    }
                }
                send(json!({"type": "themes"}));
                send(json!({"type": "ls", "path": ""}));
            }
            "status" => {
                // Said while a turn runs, the model and the thinking are those chosen for the next one (the pickers
                // show them): the ones in force are still what the window shown is of.
                let next = crate::agent::pickers::of_the_next_turn(*self, m);
                if !next {
                    self.model.set(s("model"));
                }
                self.mode.set(s("mode"));
                if m["thinking"].is_string() && !next {
                    self.thinking.set(s("thinking"));
                }
                self.running.set(m["running"] == true);
                if m["branch"].is_string() {
                    self.branch.set(s("branch"));
                }
            }
            "theme" => {
                self.choice.set(s("theme"));
                self.apply_theme();
            }
            "themes" => {
                let mut all = ca_themes::built_in();
                for t in m["items"].as_array().into_iter().flatten() {
                    if let Some(id) = t["id"].as_str() {
                        all.push(ca_themes::Theme { id: id.into(), json: t.clone() });
                    }
                }
                self.themes.set(all);
                self.apply_theme();
            }
            "behind" => {
                send(json!({"type": "state"}));
                // On a host, a new driver (the link made again) knows nothing of what the window watches. A local
                // window's driver is the one it had: what it watches stays watched.
                if self.loaded.get_untracked() && crate::remote::is_on_host(*self) {
                    crate::look_again(*self, send);
                }
            }
            crate::inbox::THREAD_BEHIND => send(json!({"type": "state"})),
            _ => {}
        }
        crate::ext::taken(*self, m, send);
    }
}

/// Where two texts differ: the part of the old one to replace (from, to) and what to put there; none when they are
/// the same.
pub fn changed<'a>(old: &str, new: &'a str) -> Option<(usize, usize, &'a str)> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) {
        start -= 1;
    }
    let most = a.len().min(b.len()) - start;
    let mut end = a.iter().rev().zip(b.iter().rev()).take(most).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(old.len() - end) {
        end -= 1;
    }
    Some((start, old.len() - end, &new[start..new.len() - end]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::View;

    fn asked() -> (Send, Rc<std::cell::RefCell<Vec<Value>>>) {
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = asked.clone();
        (Rc::new(move |v: Value| to.borrow_mut().push(v)), asked)
    }

    #[test]
    fn two_texts_differ_by_their_changed_part_only() {
        assert_eq!(changed("abc", "abc"), None);
        assert_eq!(changed("one\ntwo\nthree\n", "one\n2\nthree\n"), Some((4, 7, "2")));
        assert_eq!(changed("aaa", "aa"), Some((2, 3, "")));
        assert_eq!(changed("aa", "aaa"), Some((2, 2, "a")));
        assert_eq!(changed("", "x"), Some((0, 0, "x")));
        // Never cut inside a character.
        assert_eq!(changed("é", "è"), Some((0, 2, "è")));
    }

    #[test]
    fn a_file_changed_on_disk_is_read_again_or_said_to_have_changed() {
        let ui = Ui::new();
        let (send, asked) = asked();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\ntwo\n", "modified": 5}), &send);
        ui.take(&json!({"type": "file", "path": "b.rs", "text": "b\n", "modified": 5}), &send);
        assert_eq!(ui.active.get_untracked().as_deref(), Some("b.rs"));
        // The same stamp: nothing to do.
        ui.take(&json!({"type": "stats", "items": [{"path": "a.rs", "modified": 5}]}), &send);
        assert!(asked.borrow().is_empty());
        // No changes of its own: read again, and its text taken without its tab being shown for it.
        ui.take(&json!({"type": "stats", "items": [{"path": "a.rs", "modified": 9}]}), &send);
        assert_eq!(*asked.borrow(), [json!({"type": "open", "path": "a.rs"})]);
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n2\n", "modified": 9}), &send);
        let a = ui.tab("a.rs").expect("open");
        assert_eq!(a.text(), "one\n2\n");
        assert!(!a.dirty.get_untracked());
        assert_eq!(ui.active.get_untracked().as_deref(), Some("b.rs"));
        // With changes of its own: said, its text left alone, until the person takes the disk's.
        a.doc.edit_single(Selection::caret(0), "mine ", EditType::InsertChars);
        assert!(a.dirty.get_untracked());
        ui.take(&json!({"type": "stats", "items": [{"path": "a.rs", "modified": 12}]}), &send);
        assert_eq!(ui.on_disk.get_untracked().get("a.rs"), Some(&OnDisk::Changed));
        assert_eq!(asked.borrow().len(), 1);
        ui.take_disk("a.rs", &send);
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "theirs\n", "modified": 12}), &send);
        assert_eq!(a.text(), "theirs\n");
        assert!(ui.on_disk.get_untracked().is_empty());
        // Gone from the disk: said too.
        ui.take(&json!({"type": "stats", "items": [{"path": "b.rs", "gone": true}]}), &send);
        assert_eq!(ui.on_disk.get_untracked().get("b.rs"), Some(&OnDisk::Gone));
        // One's own save is not a change: its stamp is the one known.
        ui.take(&json!({"type": "saved", "path": "b.rs", "modified": 20}), &send);
        assert!(ui.on_disk.get_untracked().is_empty());
        ui.take(&json!({"type": "stats", "items": [{"path": "b.rs", "modified": 20}]}), &send);
        // (A save also asks quick diff's index text: only the reads are counted.)
        assert_eq!(asked.borrow().iter().filter(|m| m["type"] == "open").count(), 2);
        // Read again and not readable: said, and the file opens as any other the next time it is asked for.
        ui.take(&json!({"type": "stats", "items": [{"path": "b.rs", "modified": 30}]}), &send);
        ui.take(&json!({"type": "file", "path": "b.rs", "error": "not text"}), &send);
        assert!(ui.reloading.get_untracked().is_empty());
        ui.close("b.rs");
        ui.take(&json!({"type": "file", "path": "b.rs", "text": "b again\n", "modified": 30}), &send);
        assert_eq!(ui.active.get_untracked().as_deref(), Some("b.rs"));
    }

    #[test]
    fn a_tab_with_changes_not_saved_is_asked_about_before_it_closes() {
        let ui = Ui::new();
        let (send, asked) = asked();
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "one\n", "modified": 5}), &send);
        ui.take(&json!({"type": "file", "path": "b.rs", "text": "b\n", "modified": 5}), &send);
        ui.close("b.rs");
        assert!(ui.tab("b.rs").is_none(), "nothing to lose: closed");
        let a = ui.tab("a.rs").expect("open");
        a.doc.edit_single(Selection::caret(0), "mine ", EditType::InsertChars);
        ui.close("a.rs");
        assert_eq!(ui.closing.get_untracked().as_deref(), Some("a.rs"));
        assert!(ui.tab("a.rs").is_some());
        // Save: closed once the session says it is saved.
        ui.close_saved.set(ui.closing.get_untracked());
        ui.closing.set(None);
        ui.save_tab("a.rs", &send);
        assert_eq!(
            asked.borrow().last(),
            Some(&json!({"type": "save", "path": "a.rs", "text": "mine one\n", "modified": 5}))
        );
        ui.take(&json!({"type": "saved", "path": "a.rs", "modified": 6}), &send);
        assert!(ui.tab("a.rs").is_none());
        assert_eq!(ui.active.get_untracked(), None);
    }

    #[test]
    fn the_look_kept_comes_back_as_it_was() {
        let ui = Ui::new();
        ui.dock_view(View::Search, crate::dock::EDITOR, crate::dock::Side::Right);
        ui.size(2).set(333.0);
        ui.toggle_group_of(View::Terminal);
        let kept = ui.view_state();
        let again = Ui::new();
        let (send, asked) = asked();
        again.restore(&kept, &send);
        assert_eq!(again.dock.get_untracked(), ui.dock.get_untracked());
        assert_eq!(again.size(2).get_untracked(), 333.0);
        assert!(!again.group_shown(View::Terminal), "hidden, as it was");
        // An old layout (three containers): the default dock; the files open again in their order, the one shown
        // last asked once more so it is the one shown.
        let old = json!({"editors": ["a.rs", "b.rs"], "active": "a.rs", "layout": {"primary": ["files"]}});
        let fresh = Ui::new();
        fresh.restore(&old, &send);
        assert_eq!(fresh.dock.get_untracked(), crate::dock::Dock::default());
        let opened: Vec<_> = asked.borrow().iter().filter_map(|v| v["path"].as_str().map(str::to_string)).collect();
        assert_eq!(opened, ["a.rs", "b.rs", "a.rs"]);
    }

    #[test]
    fn only_the_sizes_of_the_parts_there_are_are_kept() {
        use crate::dock::{EDITOR, Side};
        let ui = Ui::new();
        ui.size(2).set(333.0);
        // A view docked in a group of its own, that group resized, then the view put in the side bar's tabs: the
        // group is gone, and its size with it.
        ui.dock_view(View::Search, EDITOR, Side::Right);
        let g = ui.dock.with_untracked(|d| d.group_of(View::Search)).expect("there");
        ui.size(g).set(300.0);
        ui.dock_view(View::Search, 2, Side::Center);
        assert!(ui.dock.with_untracked(|d| d.find(g).is_none()));
        let sizes = ui.layout_state()["sizes"].clone();
        assert_eq!(sizes["2"], json!(333.0));
        assert!(sizes.get(g.to_string()).is_none(), "{sizes}");
        // A size kept for a part that is not there is not taken back.
        let again = Ui::new();
        again.restore_layout(&json!({"sizes": {"2": 300.0, "77": 500.0}}));
        assert_eq!(again.size(2).get_untracked(), 300.0);
        assert!(again.sizes.with_untracked(|m| !m.contains_key(&77)));
        assert!(again.layout_state()["sizes"].get("77").is_none());
    }

    #[test]
    fn the_session_says_its_models_and_how_much_it_thinks() {
        let ui = Ui::new();
        let send: Send = Rc::new(|_| {});
        ui.take(
            &json!({"type": "state", "model": "m-large", "mode": "ask", "thinking": "default",
                    "models": ["m-small", "m-large"]}),
            &send,
        );
        assert_eq!(ui.models.get_untracked(), ["m-small", "m-large"]);
        assert_eq!(ui.thinking.get_untracked(), "default");
        // A status names the three in force, not the models there are.
        ui.take(&json!({"type": "status", "model": "m-small", "mode": "plan", "thinking": "high"}), &send);
        assert_eq!(ui.thinking.get_untracked(), "high");
        assert_eq!(ui.mode.get_untracked(), "plan");
        assert_eq!(ui.models.get_untracked().len(), 2);
    }

    fn sender() -> (Send, Rc<std::cell::RefCell<Vec<Value>>>) {
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = asked.clone();
        (Rc::new(move |v: Value| to.borrow_mut().push(v)), asked)
    }

    #[test]
    fn open_editors_follow_a_file_that_is_moved_and_close_with_one_that_is_deleted() {
        let ui = Ui::new();
        let (send, _asked) = sender();
        for p in ["src/a.rs", "src/in/b.rs", "srcs.rs"] {
            ui.take(&json!({"type": "file", "path": p, "text": "x"}), &send);
        }
        ui.expanded.set(["src".to_string(), "src/in".to_string()].into());
        ui.take(&json!({"type": "ls", "path": "src/in", "entries": [{"name": "b.rs", "dir": false}]}), &send);
        ui.selected.set("src/in/b.rs".into());
        // A folder renamed: all that is in it follows; a name that only begins as it does stays.
        ui.take(&json!({"type": "renamed", "path": "src", "to": "lib"}), &send);
        let paths = || ui.tabs.with_untracked(|t| t.iter().map(|t| t.path.clone()).collect::<Vec<_>>());
        assert_eq!(paths(), ["lib/a.rs", "lib/in/b.rs", "srcs.rs"]);
        assert_eq!(ui.tab("lib/a.rs").map(|t| t.file), Some("lib/a.rs".to_string()));
        assert_eq!(ui.active.get_untracked().as_deref(), Some("srcs.rs"));
        assert_eq!(ui.selected.get_untracked(), "lib/in/b.rs");
        assert!(ui.expanded.with_untracked(|e| e.contains("lib/in") && e.contains("lib") && e.len() == 2));
        assert!(ui.tree.with_untracked(|t| t.contains_key("lib/in") && !t.contains_key("src/in")));
        ui.active.set(Some("lib/a.rs".into()));
        ui.take(&json!({"type": "renamed", "path": "lib/a.rs", "to": "lib/c.rs"}), &send);
        assert_eq!(ui.active.get_untracked().as_deref(), Some("lib/c.rs"));
        // One that could not be moved: said, and nothing follows.
        ui.take(&json!({"type": "renamed", "path": "srcs.rs", "to": "x.rs", "error": "already there"}), &send);
        assert!(ui.message.get_untracked().contains("already there") && ui.tab("srcs.rs").is_some());
        // A folder deleted: its editors close, and the one shown is another.
        ui.take(&json!({"type": "deleted", "path": "lib", "kept": "/data/deleted/1/lib"}), &send);
        assert_eq!(paths(), ["srcs.rs"]);
        assert_eq!(ui.active.get_untracked().as_deref(), Some("srcs.rs"));
        assert!(ui.selected.get_untracked().is_empty() && ui.expanded.with_untracked(|e| e.is_empty()));
        assert!(ui.message.get_untracked().contains("/data/deleted/1/lib"));
    }

    #[test]
    fn the_file_this_window_asked_for_is_opened_once_made_and_another_faces_is_not() {
        let ui = Ui::new();
        let (send, asked) = sender();
        ui.take(&json!({"type": "created", "path": "theirs.rs", "dir": false}), &send);
        assert!(asked.borrow().is_empty(), "made by another face: not opened here");
        ui.explorer_asked.set(Some("src/new.rs".into()));
        ui.take(&json!({"type": "created", "path": "src/new.rs", "dir": false}), &send);
        assert_eq!(*asked.borrow(), [json!({"type": "open", "path": "src/new.rs"})]);
        assert_eq!(ui.selected.get_untracked(), "src/new.rs");
        assert!(ui.explorer_asked.get_untracked().is_none());
        ui.explorer_asked.set(Some("src/new.rs".into()));
        ui.take(&json!({"type": "created", "path": "src/new.rs", "dir": false, "error": "already there"}), &send);
        assert!(ui.message.get_untracked().contains("already there"));
        assert_eq!(asked.borrow().len(), 1);
    }

    #[test]
    fn a_view_shown_hidden_and_its_group_toggled() {
        let ui = Ui::new();
        assert!(ui.view_shown(View::Files));
        ui.toggle_view(View::Search);
        assert!(ui.view_shown(View::Search) && !ui.view_shown(View::Files));
        ui.toggle_view(View::Search);
        assert!(!ui.group_shown(View::Search), "clicked again: its group hidden");
        ui.reveal(View::Changes);
        assert!(ui.view_shown(View::Changes));
    }
}
