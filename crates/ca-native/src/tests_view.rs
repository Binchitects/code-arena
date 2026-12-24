//! The Tests view: the project's tests by file, each with how its last run ended, on its row and in the editor's
//! glyph margin.
//!
//! The session lists and runs them (`tests_list`, `tests_run`, `tests_stop`; `ide_tests.rs` in the program). The
//! list is asked for when the view is first shown, never as a folder opens. Only the rows in sight are drawn, and a
//! result changes only the rows it is about, so thousands of tests cost the window no more than a few.
//!
//! - The files are folded at first. A click or Enter opens a test at its line; the row's buttons run it, and give a
//!   failed one to the agent (**Fix with Agent** puts the failure in the chat's box, to be read before it is sent).
//! - By keyboard: the arrows, Enter, Ctrl+Enter to run the row, and the Menu key or Shift+F10 for all it can do.
//! - Debug starts the launch configuration with "test" in its name, with the test's file and line as `${file}` and
//!   `${lineNumber}`; it is said when there is none.
//! - How a test ended is said in words beside its icon, so that it hangs on no colour.
//!
//! One of the window's parts (`ext.rs` says how a part joins it).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::TextOverflow;
use floem::views::{Decorators, dyn_container, empty, h_stack, label, scroll, text_input, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::decor::{self, Mark, Tint};
use crate::ext::State;
use crate::icons::icon;
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::tree::{self, Node};
use crate::widgets::{action, popup, toast};
use crate::{chat_bridge, debug};

/// Whether the view is in the window.
pub const READY: bool = true;

/// The decorations' owner: after "debug", so that a breakpoint's glyph is the one shown on a line with both.
const OWNER: &str = "tests";
const FIX: &str = "Fix with Agent";
const RUN_AT_CURSOR: &str = "testing.runAtCursor";
const RUN_FILE: &str = "testing.runCurrentFile";
const RUN_FAILED: &str = "testing.reRunFailTests";
const CANCEL: &str = "testing.cancelRun";
const REFRESH: &str = "testing.refreshTests";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Test {
    id: String,
    name: String,
    /// From 1; 0: not known.
    line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct File {
    file: String,
    tests: Vec<Test>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Passed,
    Failed,
    /// Its own mark left it out: nothing was tried.
    Skipped,
    /// It could not be run, or did not say how it ended (or in a word that this window does not know).
    Error,
}

impl How {
    fn of(v: &Value) -> Option<How> {
        match v["status"].as_str()? {
            "passed" => Some(How::Passed),
            "failed" => Some(How::Failed),
            "skipped" => Some(How::Skipped),
            _ => Some(How::Error),
        }
    }

    /// Whether there is something to mend or to run again.
    fn bad(self) -> bool {
        matches!(self, How::Failed | How::Error)
    }

    fn word(self) -> &'static str {
        match self {
            How::Passed => "passed",
            How::Failed => "failed",
            How::Skipped => "skipped",
            How::Error => "not run",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            How::Passed => "pass",
            How::Failed => "error",
            How::Skipped => "circle-slash",
            How::Error => "warning",
        }
    }

    fn tint(self) -> Tint {
        match self {
            How::Passed => Tint::Theme(|c| c.ok),
            How::Failed => Tint::Theme(|c| c.problem_error),
            How::Skipped => Tint::Theme(|c| c.desc),
            How::Error => Tint::Theme(|c| c.warning),
        }
    }
}

/// How a test's last run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Outcome {
    how: How,
    message: String,
    /// Where it failed, when that is said.
    at: Option<(String, usize)>,
    ms: Option<u64>,
}

fn outcome_of(v: &Value) -> Option<Outcome> {
    let at = v["file"].as_str().zip(v["line"].as_u64()).map(|(f, l)| (f.to_string(), l as usize));
    Some(Outcome {
        how: How::of(v)?,
        message: v["message"].as_str().unwrap_or("").trim_end().to_string(),
        at,
        ms: v["ms"].as_u64(),
    })
}

fn files_of(m: &Value) -> Vec<File> {
    let test = |t: &Value| {
        let id = t["id"].as_str()?.to_string();
        let name = t["name"].as_str().unwrap_or(&id).to_string();
        Some(Test { name, line: t["line"].as_u64().unwrap_or(0) as usize, id })
    };
    m["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let tests = f["tests"].as_array().into_iter().flatten().filter_map(test).collect();
            Some(File { file: f["file"].as_str()?.to_string(), tests })
        })
        .collect()
}

/// What the view keeps.
#[derive(Clone, Copy)]
struct Tests {
    files: RwSignal<Rc<Vec<File>>>,
    /// Where each test is in `files`, by its id.
    places: RwSignal<Rc<HashMap<String, (usize, usize)>>>,
    results: RwSignal<im::HashMap<String, Outcome>>,
    running: RwSignal<im::HashSet<String>>,
    /// Why there is no list, or what a run could not do.
    said: RwSignal<String>,
    listing: RwSignal<bool>,
    /// A list came since the folder was opened.
    listed: RwSignal<bool>,
    open: RwSignal<HashSet<String>>,
    filter: RwSignal<String>,
    tree: tree::State,
    /// How many times the view is built now.
    views: RwSignal<u32>,
    folder: RwSignal<String>,
    /// The test Debug was asked for, until the launch configurations are known.
    debug: RwSignal<Option<(String, usize)>>,
}

impl State for Tests {
    fn new(ui: Ui) -> Tests {
        let s = ui.scope;
        Tests {
            files: s.create_rw_signal(Rc::default()),
            places: s.create_rw_signal(Rc::default()),
            results: s.create_rw_signal(im::HashMap::new()),
            running: s.create_rw_signal(im::HashSet::new()),
            said: s.create_rw_signal(String::new()),
            listing: s.create_rw_signal(false),
            listed: s.create_rw_signal(false),
            open: s.create_rw_signal(HashSet::new()),
            filter: s.create_rw_signal(String::new()),
            tree: tree::State::new(ui),
            views: s.create_rw_signal(0),
            folder: s.create_rw_signal(String::new()),
            debug: s.create_rw_signal(None),
        }
    }
}

fn state(ui: Ui) -> Tests {
    ui.state::<Tests>()
}

impl Tests {
    fn test(&self, id: &str) -> Option<(String, Test)> {
        let (f, t) = *self.places.with_untracked(|p| p.get(id).copied()).as_ref()?;
        self.files.with_untracked(|all| {
            let file = all.get(f)?;
            Some((file.file.clone(), file.tests.get(t)?.clone()))
        })
    }

    fn failed(&self, id: &str) -> Option<Outcome> {
        self.results.with_untracked(|r| r.get(id).filter(|o| o.how.bad()).cloned())
    }

    /// Everything of another folder let go.
    fn clear(&self) {
        self.files.set(Rc::default());
        self.places.set(Rc::default());
        self.results.set(im::HashMap::new());
        self.running.set(im::HashSet::new());
        self.said.set(String::new());
        self.listing.set(false);
        self.listed.set(false);
        self.open.set(HashSet::new());
    }
}

/// A row: a file (by its place in the list) or a test (by its id).
fn file_row(file: &str) -> String {
    format!("f:{file}")
}

fn test_row(id: &str) -> String {
    format!("t:{id}")
}

/// The tests a row is: a file's (those the filter keeps), or the one.
fn ids_of(ui: Ui, row: &str) -> Vec<String> {
    if let Some(id) = row.strip_prefix("t:") {
        return vec![id.to_string()];
    }
    let Some(file) = row.strip_prefix("f:") else { return Vec::new() };
    let s = state(ui);
    let filter = s.filter.with_untracked(|f| f.trim().to_lowercase());
    s.files.with_untracked(|all| {
        let Some(f) = all.iter().find(|f| f.file == file) else { return Vec::new() };
        kept(f, &filter).map(|t| t.id.clone()).collect()
    })
}

/// A file's tests that the filter (in small letters) keeps: all where it is in the file's own name.
fn kept<'a>(f: &'a File, filter: &'a str) -> impl Iterator<Item = &'a Test> {
    let whole = filter.is_empty() || f.file.to_lowercase().contains(filter);
    f.tests.iter().filter(move |t| whole || t.name.to_lowercase().contains(filter))
}

/// The rows shown: each file, and the tests of an open one. With a filter, the files with a test it keeps, all open.
fn rows(files: &[File], open: &HashSet<String>, filter: &str) -> im::Vector<Node> {
    let filter = filter.trim().to_lowercase();
    let mut out = im::Vector::new();
    for f in files {
        let mut tests = kept(f, &filter).peekable();
        if tests.peek().is_none() {
            continue;
        }
        let shown = !filter.is_empty() || open.contains(&f.file);
        out.push_back(tree::folder(&file_row(&f.file), 0, shown));
        if shown {
            out.extend(tests.map(|t| {
                // Drawn again when its name or its line is another.
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (&t.name, t.line).hash(&mut h);
                Node { stamp: h.finish(), ..tree::leaf(&test_row(&t.id), 1) }
            }));
        }
    }
    out
}

fn ask(ui: Ui, send: &Send, refresh: bool) {
    let s = state(ui);
    if !s.listing.get_untracked() {
        send(json!({"type": "tests_list", "refresh": refresh}));
    }
}

fn run(ui: Ui, send: &Send, ids: Vec<String>) {
    let s = state(ui);
    if ids.is_empty() {
        return;
    }
    if s.running.with_untracked(|r| !r.is_empty()) {
        toast::info(ui, "Tests run already: wait for them, or stop them");
        return;
    }
    // What was typed is what is tested.
    crate::save::save_all(ui, send);
    send(json!({"type": "tests_run", "ids": ids}));
}

fn open(ui: Ui, send: &Send, id: &str) {
    if let Some((file, t)) = state(ui).test(id) {
        ui.open_at(&file, t.line.max(1), send);
    }
}

/// What the agent is asked about a failed test.
fn fix_words(file: &str, t: &Test, o: &Outcome) -> String {
    let (at, line) = o.at.clone().unwrap_or((file.to_string(), t.line));
    let place = if line > 0 { format!("{at}:{line}") } else { at };
    let message = if o.message.is_empty() { "(it said nothing)" } else { &o.message };
    // A fence longer than any in the message.
    let fence = "`".repeat(message.split(|c| c != '`').map(str::len).max().unwrap_or(0).max(2) + 1);
    format!(
        "The test {} fails ({place}):\n{fence}\n{message}\n{fence}\nFind out why and fix it: the code, or the test if it is the test that is wrong.",
        t.name
    )
}

fn fix(ui: Ui, id: &str) {
    let s = state(ui);
    if let (Some((file, t)), Some(o)) = (s.test(id), s.failed(id)) {
        chat_bridge::insert_at_start(ui, &format!("{}\n\n", fix_words(&file, &t, &o)));
        ui.reveal(View::Agent);
        chat_bridge::focus(ui);
    }
}

/// Debug a test: the launch configurations asked for first.
fn debug_test(ui: Ui, send: &Send, id: &str) {
    let s = state(ui);
    if let Some((file, t)) = s.test(id) {
        s.debug.set(Some((file, t.line.max(1))));
        send(json!({"type": "run_configs", "asked": debug_key(ui)}));
    }
}

fn debug_key(ui: Ui) -> String {
    format!("tests-debug:{}", debug::session::client(ui))
}

/// The configuration that runs a test: the first with "test" as a word of its name.
fn debug_config(m: &Value) -> Option<String> {
    let all = m["configurations"].as_array()?;
    let names = all.iter().filter(|c| c["hidden"] != true).filter_map(|c| c["name"].as_str());
    let is_test = |n: &&str| {
        n.split(|c: char| !c.is_alphanumeric())
            .any(|w| ["test", "tests", "pytest", "unittest"].contains(&w.to_lowercase().as_str()))
    };
    names.into_iter().find(is_test).map(str::to_string)
}

fn menu_items(ui: Ui, send: &Send, row: &str) -> Vec<popup::Item> {
    let ids = ids_of(ui, row);
    let mut out: Vec<popup::Item> = Vec::new();
    let s1 = send.clone();
    let words = if row.starts_with("f:") { "Run Tests in File" } else { "Run Test" };
    out.push(popup::entry(words, move || run(ui, &s1, ids.clone())).into());
    if let Some(id) = row.strip_prefix("t:") {
        let (a, b, c) = (id.to_string(), id.to_string(), id.to_string());
        let (s2, s3) = (send.clone(), send.clone());
        out.push(popup::entry("Debug Test", move || debug_test(ui, &s2, &a)).into());
        out.push(popup::entry("Go to Test", move || open(ui, &s3, &b)).into());
        out.push(popup::line());
        out.push(popup::entry(FIX, move || fix(ui, &c)).enabled(state(ui).failed(id).is_some()).into());
    }
    out
}

fn took(ms: u64) -> String {
    if ms < 1000 { format!("{ms} ms") } else { format!("{:.1} s", ms as f64 / 1000.0) }
}

/// What a test's row says after its name.
fn test_words(o: Option<&Outcome>, running: bool) -> String {
    match o {
        _ if running => "running".into(),
        Some(Outcome { how, ms: Some(ms), .. }) => format!("{}, {}", how.word(), took(*ms)),
        Some(o) => o.how.word().into(),
        None => String::new(),
    }
}

/// What a file's row says: how many tests, and how many of those run passed, failed or were skipped.
fn file_words(f: &File, results: &im::HashMap<String, Outcome>) -> (Option<How>, String) {
    let (mut passed, mut failed, mut skipped, mut error) = (0, 0, 0, 0);
    for t in &f.tests {
        match results.get(&t.id).map(|o| o.how) {
            Some(How::Passed) => passed += 1,
            Some(How::Failed) => failed += 1,
            Some(How::Skipped) => skipped += 1,
            Some(How::Error) => error += 1,
            None => {}
        }
    }
    let n = f.tests.len();
    let mut words = format!("{n} {}", if n == 1 { "test" } else { "tests" });
    for (count, how) in [(failed, How::Failed), (error, How::Error), (skipped, How::Skipped), (passed, How::Passed)] {
        if count > 0 {
            words.push_str(&format!(", {count} {}", how.word()));
        }
    }
    let how = [(failed, How::Failed), (error, How::Error)].into_iter().find(|(n, _)| *n > 0).map(|(_, h)| h);
    // Passed only where all that were tried did, and at least one was.
    let whole = (passed + skipped == n).then_some(if passed > 0 { How::Passed } else { How::Skipped });
    (how.or(whole), words)
}

fn row_view(ui: Ui, node: &Node) -> AnyView {
    let t = ui.colors;
    let s = state(ui);
    // The mark, the name and the words: each row follows only what is said of it.
    let (name, look): (String, floem::reactive::Memo<(Option<How>, bool, String)>) =
        if let Some(id) = node.id.strip_prefix("t:").map(str::to_string) {
            let name = s.test(&id).map(|(_, t)| t.name).unwrap_or_default();
            let look = create_memo(move |_| {
                let running = s.running.with(|r| r.contains(&id));
                s.results.with(|r| {
                    let o = r.get(&id);
                    (o.map(|o| o.how), running, test_words(o, running))
                })
            });
            (name, look)
        } else {
            let file = node.id.strip_prefix("f:").unwrap_or_default().to_string();
            let at = s.files.with_untracked(|all| all.iter().position(|f| f.file == file));
            let look = create_memo(move |_| {
                s.files.with(|all| match at.and_then(|i| all.get(i)) {
                    Some(f) => {
                        let (how, words) = s.results.with(|r| file_words(f, r));
                        (how, false, words)
                    }
                    None => (None, false, String::new()),
                })
            });
            (file, look)
        };
    let mark = dyn_container(
        move || look.with(|(how, running, _)| (*how, *running)),
        move |(how, running)| match (running, how) {
            (true, _) => icon("loading", 16.0).into_any(),
            (false, Some(how)) => icon(how.icon(), 16.0).style(move |s| s.color(how.tint().of(&t.get()))).into_any(),
            (false, None) => icon("circle-large", 16.0).style(move |s| s.color(t.get().desc)).into_any(),
        },
    )
    .style(|s| s.flex_shrink(0.0_f32));
    h_stack((
        mark,
        label(move || name.clone()).style(|s| s.min_width(0.0).text_ellipsis()),
        label(move || look.with(|(_, _, words)| words.clone()))
            .style(move |s| s.font_size(12.0).color(t.get().desc).flex_shrink(0.0_f32)),
    ))
    .style(|s| s.gap(6.0).items_center().min_width(0.0).width_full())
    .into_any()
}

/// What stands in the list's place while there is nothing in it.
fn note(s: Tests) -> String {
    let said = s.said.get();
    if !said.is_empty() {
        said
    } else if s.listing.get() {
        "The tests are being listed…".into()
    } else if s.listed.get() && s.files.with(|f| f.is_empty()) {
        "No tests were found in this folder.".into()
    } else if s.listed.get() && s.filter.with(|f| !f.trim().is_empty()) {
        "No test's name has these words.".into()
    } else {
        String::new()
    }
}

/// How the last runs ended, over the list: "12 of 340 run, 1 failed".
fn summary(count: usize, results: &im::HashMap<String, Outcome>, running: usize) -> String {
    if count == 0 {
        return String::new();
    }
    let n = |how: How| results.values().filter(|o| o.how == how).count();
    let mut out = format!("{count} {}", if count == 1 { "test" } else { "tests" });
    if !results.is_empty() {
        out.push_str(&format!(", {} passed, {} failed", n(How::Passed), n(How::Failed)));
        if n(How::Error) > 0 {
            out.push_str(&format!(", {} not run", n(How::Error)));
        }
        if n(How::Skipped) > 0 {
            out.push_str(&format!(", {} skipped", n(How::Skipped)));
        }
    }
    if running > 0 {
        out.push_str(&format!(", {running} to go"));
    }
    out
}

pub fn view(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let s = state(ui);
    s.views.update(|n| *n += 1);
    if !s.listed.get_untracked() {
        ask(ui, &send, false);
    }
    let shown = create_memo(move |_| s.files.with(|f| s.open.with(|o| s.filter.with(|w| rows(f, o, w)))));
    let none = create_memo(move |_| shown.with(|r| r.is_empty()));
    let line = create_memo(move |_| {
        let count = s.places.with(|p| p.len());
        s.results.with(|r| summary(count, r, s.running.with(|r| r.len())))
    });
    let (acting, opening, keyed, menus) = (send.clone(), send.clone(), send.clone(), send.clone());
    let list = tree::tree(ui, s.tree, move || shown.get())
        .content(move |node| row_view(ui, node))
        .actions(move |node| {
            let row = node.id.clone();
            let send = acting.clone();
            let mut all = vec![tree::act("play", "Run", move || run(ui, &send, ids_of(ui, &row)))];
            if let Some(id) = node.id.strip_prefix("t:").map(str::to_string) {
                all.push(tree::act("sparkle", FIX, move || {
                    if state(ui).failed(&id).is_some() {
                        fix(ui, &id);
                    } else {
                        toast::info(ui, "This test has not failed");
                    }
                }));
            }
            all
        })
        .on_toggle(move |row| {
            let Some(file) = row.strip_prefix("f:") else { return };
            s.open.update(|o| {
                if !o.remove(file) {
                    o.insert(file.to_string());
                }
            });
        })
        .on_open(move |row| {
            if let Some(id) = row.strip_prefix("t:") {
                open(ui, &opening, id);
            }
        })
        .on_menu(move |row, at| {
            if let Some(row) = row {
                popup::open(ui, at, menu_items(ui, &menus, row));
            }
        })
        .on_key(move |key, m| {
            let Some(row) = s.tree.sel.with_untracked(|sel| sel.focus.clone()) else { return false };
            match key {
                Key::Named(NamedKey::Enter) if m.contains(Modifiers::CONTROL) || m.contains(Modifiers::META) => {
                    run(ui, &keyed, ids_of(ui, &row));
                    true
                }
                Key::Named(NamedKey::ContextMenu) => row_menu(ui, &keyed, &row),
                Key::Named(NamedKey::F10) if m.contains(Modifiers::SHIFT) => row_menu(ui, &keyed, &row),
                _ => false,
            }
        })
        .view();
    let small = move |s: floem::style::Style| {
        s.padding_horiz(20.0).padding_vert(3.0).font_size(12.0).line_height(1.4).color(t.get().desc)
    };
    v_stack((
        filter_box(ui),
        label(move || line.get()).style(move |s| small(s).apply_if(line.with(String::is_empty), |s| s.hide())),
        label(move || note(s)).style(move |st| {
            let hidden = !none.get() && s.said.with(String::is_empty);
            small(st).text_overflow(TextOverflow::Wrap).max_width_full().apply_if(hidden, |st| st.hide())
        }),
        list.style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).width_full().min_height(0.0)),
        message(ui),
    ))
    .on_cleanup(move || s.views.update(|n| *n = n.saturating_sub(1)))
    .style(|s| s.size_full().min_height(0.0))
    .into_any()
}

fn row_menu(ui: Ui, send: &Send, row: &str) -> bool {
    let Some(view) = state(ui).tree.view() else { return false };
    popup::open(ui, popup::At::under(view).back(view), menu_items(ui, send, row));
    true
}

fn filter_box(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let s = state(ui);
    let focused = create_rw_signal(false);
    text_input(s.filter)
        .placeholder("Filter tests by name or file")
        .on_event_cont(floem::event::EventListener::FocusGained, move |_| focused.set(true))
        .on_event_cont(floem::event::EventListener::FocusLost, move |_| focused.set(false))
        .style(move |st| {
            let c = t.get();
            let st = crate::widgets::steady_input(st, c.input_bg, None);
            st.margin_horiz(12.0)
                .margin_vert(6.0)
                .height(crate::widgets::look::H_SM + 4.0)
                .padding_horiz(6.0)
                .font_size(12.0)
                .color(c.input_fg)
                .background(c.input_bg)
                .border(1.0)
                .border_radius(crate::widgets::look::R_SM)
                .border_color(if focused.get() { c.focus } else { c.input_border })
                .cursor_color(floem::peniko::Brush::Solid(c.cursor))
        })
}

/// Under the list: what the failed test that is lit said.
fn message(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let s = state(ui);
    let words = create_memo(move |_| {
        let row = s.tree.sel.with(|sel| sel.focus.clone())?;
        let id = row.strip_prefix("t:")?;
        s.results
            .with(|r| r.get(id).filter(|o| o.how != How::Passed && !o.message.is_empty()).map(|o| o.message.clone()))
    });
    dyn_container(
        move || words.get(),
        move |words| match words {
            None => empty().into_any(),
            Some(words) => scroll(label(move || words.clone()).style(move |s| {
                s.padding(8.0)
                    .font_size(12.0)
                    .line_height(1.4)
                    .font_family(crate::widgets::MONO_FONT.clone())
                    .text_overflow(TextOverflow::Wrap)
                    .width_full()
            }))
            .style(|s| s.size_full())
            .into_any(),
        },
    )
    .style(move |s| {
        let c = t.get();
        s.width_full()
            .height_pct(35.0)
            .min_height(0.0)
            .border_top(1.0)
            .border_color(c.section_border)
            .color(c.side_fg)
            .apply_if(words.with(Option::is_none), |s| s.hide())
    })
}

/// The actions in its title: the list again, the failed ones again, Stop.
pub fn actions(ui: Ui, send: Send) -> Option<AnyView> {
    let t = ui.colors;
    let button = |name: &'static str, id: &'static str, tip: &'static str, send: Send| {
        tooltip(action(t, name, move || _ = commands::run(ui, &send, id)), move || label(move || tip))
    };
    Some(
        h_stack((
            button("debug-rerun", RUN_FAILED, "Run the failed tests again", send.clone()),
            button("debug-stop", CANCEL, "Stop the tests", send.clone()),
            button("refresh", REFRESH, "List the tests again", send),
        ))
        .into_any(),
    )
}

/// The marks of a file's tests that have run, in its editor's glyph margin.
fn marks(f: &File, results: &im::HashMap<String, Outcome>) -> Vec<Mark> {
    f.tests
        .iter()
        .filter(|t| t.line > 0)
        .filter_map(|t| {
            let o = results.get(&t.id)?;
            let mut title = format!("{}: {}", t.name, test_words(Some(o), false));
            if let Some(first) = o.message.lines().find(|l| !l.trim().is_empty()) {
                title.push_str(&format!("\n{first}"));
            }
            // No click of its own: the margin still sets a breakpoint there.
            Some(Mark::Glyph { line: t.line - 1, icon: o.how.icon(), tint: o.how.tint(), title, click: None })
        })
        .collect()
}

/// The file in the live editor and its caret's line (from 1).
fn caret(ui: Ui) -> Option<(String, usize)> {
    let (path, _) = ui.live.get_untracked()?;
    let tab = ui.tab(&path).filter(|t| t.is_file())?;
    Some((tab.file.clone(), ui.caret.get_untracked().0))
}

/// The test the caret is in: the last that begins at or before its line.
fn at_caret(files: &[File], file: &str, line: usize) -> Option<String> {
    let f = files.iter().find(|f| f.file == file)?;
    f.tests.iter().filter(|t| t.line > 0 && t.line <= line).max_by_key(|t| t.line).map(|t| t.id.clone())
}

pub fn register(ui: Ui, _send: &Send) {
    let s = state(ui);
    let any = |ui: Ui| state(ui).files.with(|f| !f.is_empty());
    commands::add(
        command(RUN_AT_CURSOR, "Test", "Run Test at Cursor", |ui, send| {
            let s = state(ui);
            let id = caret(ui).and_then(|(file, line)| s.files.with_untracked(|f| at_caret(f, &file, line)));
            run(ui, send, id.into_iter().collect());
        })
        .enabled(any),
    );
    commands::add(
        command(RUN_FILE, "Test", "Run Tests in Current File", |ui, send| {
            if let Some((file, _)) = caret(ui) {
                let s = state(ui);
                let ids = s.files.with_untracked(|all| {
                    let f = all.iter().find(|f| f.file == file)?;
                    Some(f.tests.iter().map(|t| t.id.clone()).collect::<Vec<_>>())
                });
                run(ui, send, ids.unwrap_or_default());
            }
        })
        .enabled(any),
    );
    commands::add(command(RUN_FAILED, "Test", "Rerun Failed Tests", |ui, send| {
        let ids: Vec<String> = state(ui)
            .results
            .with_untracked(|r| r.iter().filter(|(_, o)| o.how.bad()).map(|(id, _)| id.clone()).collect());
        if ids.is_empty() {
            toast::info(ui, "No test has failed");
        }
        run(ui, send, ids);
    }));
    commands::add(command(CANCEL, "Test", "Cancel Test Run", |_, send| send(json!({"type": "tests_stop"}))));
    commands::add(command(REFRESH, "Test", "Refresh Tests", |ui, send| ask(ui, send, true)));
    // The open files' marks, said again when a result comes or a file is opened.
    let open = s.files;
    let tabs = ui.scope.create_memo(move |_| {
        ui.tabs.with(|t| t.iter().filter(|t| t.is_file()).map(|t| (t.path.clone(), t.file.clone())).collect::<Vec<_>>())
    });
    ui.scope.create_effect(move |_| {
        open.track();
        s.results.track();
        tabs.with(|tabs| {
            for (path, file) in tabs {
                let marks = s.files.with_untracked(|all| {
                    let f = all.iter().find(|f| f.file == *file)?;
                    Some(s.results.with_untracked(|r| marks(f, r)))
                });
                decor::set(ui, OWNER, path, marks.unwrap_or_default());
            }
        });
    });
}

pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let s = state(ui);
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let folder = m["folder"].as_str().unwrap_or("");
            if !folder.is_empty() && s.folder.with_untracked(|f| f != folder) {
                let first = s.folder.with_untracked(String::is_empty);
                s.folder.set(folder.to_string());
                if !first {
                    s.clear();
                    if s.views.get_untracked() > 0 {
                        ask(ui, send, false);
                    }
                }
            }
        }
        // Trusted since it was refused: listed if it is looked at.
        "trust" if m["trusted"] == true && !s.listed.get_untracked() && s.views.get_untracked() > 0 => {
            ask(ui, send, false)
        }
        "tests_listing" => s.listing.set(true),
        "tests" => {
            s.listing.set(false);
            s.said.set(m["error"].as_str().unwrap_or("").to_string());
            if m["error"].is_null() {
                s.listed.set(true);
                let files = files_of(m);
                let places = files.iter().enumerate().flat_map(|(i, f)| {
                    f.tests.iter().enumerate().map(move |(j, t)| (t.id.clone(), (i, j))).collect::<Vec<_>>()
                });
                let places: HashMap<_, _> = places.collect();
                // Results of tests that are gone are let go with them.
                let results = m["results"].as_object().into_iter().flatten();
                let results = results
                    .filter(|(id, _)| places.contains_key(*id))
                    .filter_map(|(id, v)| Some((id.clone(), outcome_of(v)?)))
                    .collect();
                s.places.set(Rc::new(places));
                s.files.set(Rc::new(files));
                s.results.set(results);
            }
        }
        "tests_running" => {
            s.said.set(String::new());
            s.running
                .set(m["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect());
        }
        "tests_result" => {
            if let (Some(id), Some(o)) = (m["id"].as_str(), outcome_of(m)) {
                s.running.update(|r| _ = r.remove(id));
                s.results.update(|r| _ = r.insert(id.to_string(), o));
            }
        }
        "tests_done" => {
            // One refused because another runs ends nothing.
            if m["kind"] != "busy" {
                s.running.set(im::HashSet::new());
            }
            s.said.set(m["error"].as_str().unwrap_or("").to_string());
        }
        "run_configs" if m["asked"].as_str() == Some(debug_key(ui).as_str()) => {
            let Some((file, line)) = s.debug.get_untracked() else { return false };
            s.debug.set(None);
            match debug_config(m) {
                Some(name) => {
                    ui.open_at(&file, line, send);
                    debug::session::start_at(ui, send, &name, &file, line);
                }
                None => s.said.set(
                    "No launch configuration has the word \"test\" in its name. Add one to .vscode/launch.json; ${file} \
                     and ${lineNumber} are the test's."
                        .into(),
                ),
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let sent: Rc<RefCell<Vec<Value>>> = Rc::default();
        let to = sent.clone();
        (Ui::new(), Rc::new(move |v| to.borrow_mut().push(v)), sent)
    }

    fn list() -> Value {
        json!({"type": "tests", "count": 3, "results": {}, "files": [
            {"file": "src/a.rs", "tests": [{"id": "a::one", "line": 3, "name": "one"}, {"id": "a::two", "line": 9, "name": "two"}]},
            {"file": "src/b.rs", "tests": [{"id": "b::three", "line": 1, "name": "three"}]}]})
    }

    fn shown(ui: Ui) -> Vec<String> {
        let s = state(ui);
        let all = s.files.with_untracked(|f| s.open.with_untracked(|o| s.filter.with_untracked(|w| rows(f, o, w))));
        all.into_iter().map(|n| n.id).collect()
    }

    #[test]
    fn the_files_are_folded_at_first_and_a_filter_opens_what_it_finds() {
        let (ui, send, _) = window();
        assert!(!take(ui, &list(), &send));
        assert_eq!(shown(ui), ["f:src/a.rs", "f:src/b.rs"]);
        let s = state(ui);
        s.open.update(|o| _ = o.insert("src/a.rs".into()));
        assert_eq!(shown(ui), ["f:src/a.rs", "t:a::one", "t:a::two", "f:src/b.rs"]);
        s.filter.set("TWO".into());
        assert_eq!(shown(ui), ["f:src/a.rs", "t:a::two"]);
        assert_eq!(ids_of(ui, "f:src/a.rs"), ["a::two"], "what is run is what is shown");
        s.filter.set("b.rs".into());
        assert_eq!(shown(ui), ["f:src/b.rs", "t:b::three"]);
    }

    #[test]
    fn a_result_is_on_its_row_on_its_files_row_and_in_the_margin() {
        let (ui, send, sent) = window();
        take(ui, &list(), &send);
        run(ui, &send, vec!["a::one".into(), "a::two".into()]);
        let asked = sent.borrow().iter().find(|m| m["type"] == "tests_run").cloned().expect("asked");
        assert_eq!(asked["ids"], json!(["a::one", "a::two"]));
        take(ui, &json!({"type": "tests_running", "ids": ["a::one", "a::two"]}), &send);
        let s = state(ui);
        take(ui, &json!({"type": "tests_result", "id": "a::one", "status": "passed", "ms": 1500}), &send);
        let failed = json!({"type": "tests_result", "id": "a::two", "status": "failed", "message": "left 1\nright 2", "file": "src/a.rs", "line": 12, "ms": 4});
        take(ui, &failed, &send);
        take(ui, &json!({"type": "tests_done", "stopped": false}), &send);
        assert!(s.running.with_untracked(|r| r.is_empty()));
        let results = s.results.get_untracked();
        assert_eq!(test_words(results.get("a::one"), false), "passed, 1.5 s");
        assert_eq!(test_words(results.get("a::two"), false), "failed, 4 ms");
        let files = s.files.get_untracked();
        assert_eq!(file_words(&files[0], &results), (Some(How::Failed), "2 tests, 1 failed, 1 passed".into()));
        assert_eq!(file_words(&files[1], &results), (None, "1 test".into()));
        assert_eq!(summary(3, &results, 0), "3 tests, 1 passed, 1 failed");
        let glyphs: Vec<(usize, &str)> = marks(&files[0], &results)
            .iter()
            .filter_map(|m| match m {
                Mark::Glyph { line, icon, title, .. } => {
                    assert!(*line == 2 || title.ends_with("failed, 4 ms\nleft 1"), "{title}");
                    Some((*line, *icon))
                }
                _ => None,
            })
            .collect();
        assert_eq!(glyphs, [(2, "pass"), (8, "error")]);
        let words = fix_words("src/a.rs", &files[0].tests[1], results.get("a::two").expect("failed"));
        assert!(words.starts_with("The test two fails (src/a.rs:12):\n```\nleft 1\nright 2\n```\n"), "{words}");
        // A message with a fence of its own stays inside.
        let o = Outcome { how: How::Failed, message: "```\nx".into(), at: None, ms: None };
        assert!(fix_words("a", &files[0].tests[1], &o).contains("````\n```\nx\n````"));
        assert!(s.failed("a::one").is_none() && s.failed("a::two").is_some());
    }

    #[test]
    fn a_skipped_test_has_a_mark_of_its_own_and_is_not_one_to_mend() {
        let (ui, send, _) = window();
        take(ui, &list(), &send);
        let s = state(ui);
        let result = |id: &str, status: &str| {
            take(ui, &json!({"type": "tests_running", "ids": [id]}), &send);
            take(ui, &json!({"type": "tests_result", "id": id, "status": status, "ms": 4}), &send);
            take(ui, &json!({"type": "tests_done", "stopped": false}), &send);
            s.results.get_untracked()
        };
        let results = result("a::one", "skipped");
        assert_eq!(test_words(results.get("a::one"), false), "skipped, 4 ms");
        assert!(s.failed("a::one").is_none());
        let files = s.files.get_untracked();
        assert_eq!(file_words(&files[0], &results), (None, "2 tests, 1 skipped".into()));
        assert_eq!(summary(3, &results, 0), "3 tests, 0 passed, 0 failed, 1 skipped");
        let icons = |results: &im::HashMap<String, Outcome>| -> Vec<&'static str> {
            let all = marks(&files[0], results);
            all.iter().filter_map(|m| if let Mark::Glyph { icon, .. } = m { Some(*icon) } else { None }).collect()
        };
        assert_eq!(icons(&results), ["circle-slash"]);
        let results = result("a::two", "passed");
        assert_eq!(file_words(&files[0], &results), (Some(How::Passed), "2 tests, 1 skipped, 1 passed".into()));
        let results = result("b::three", "skipped");
        assert_eq!(file_words(&files[1], &results).0, Some(How::Skipped), "none was tried: that is no pass");
        // A word of a newer program's is not taken for a pass, nor for a test that never ends.
        let results = result("b::three", "postponed");
        assert_eq!(results.get("b::three").map(|o| o.how), Some(How::Error));
    }

    #[test]
    fn why_there_is_no_list_is_said_in_words_and_trust_asks_again() {
        let (ui, send, sent) = window();
        let s = state(ui);
        take(ui, &json!({"type": "tests", "files": [], "kind": "unknown", "error": "No such command."}), &send);
        assert_eq!(s.said.get_untracked(), "No such command.");
        assert!(!s.listed.get_untracked());
        take(ui, &json!({"type": "trust", "trusted": true}), &send);
        assert!(sent.borrow().is_empty(), "nobody looks at it");
        s.views.set(1);
        take(ui, &json!({"type": "trust", "trusted": true}), &send);
        assert_eq!(sent.borrow()[0]["type"], "tests_list");
        take(ui, &list(), &send);
        assert!(s.said.with_untracked(String::is_empty) && s.listed.get_untracked());
    }

    #[test]
    fn opening_a_folder_asks_for_nothing_and_another_lets_the_list_go() {
        let (ui, send, sent) = window();
        take(ui, &json!({"type": "state", "folder": "/w"}), &send);
        assert!(sent.borrow().is_empty());
        take(ui, &list(), &send);
        take(ui, &json!({"type": "state", "folder": "/w"}), &send);
        assert_eq!(shown(ui).len(), 2);
        take(ui, &json!({"type": "state", "folder": "/other"}), &send);
        assert!(shown(ui).is_empty() && sent.borrow().is_empty());
    }

    #[test]
    fn debug_takes_the_configuration_for_tests_with_the_tests_place() {
        let (ui, send, sent) = window();
        take(ui, &list(), &send);
        debug_test(ui, &send, "a::two");
        let asked = sent.borrow()[0].clone();
        assert_eq!(asked["type"], "run_configs");
        let reply = |names: &[&str]| {
            let all: Vec<Value> = names.iter().map(|n| json!({"name": n, "source": "launch"})).collect();
            json!({"type": "run_configs", "asked": asked["asked"], "configurations": all})
        };
        take(ui, &reply(&["Latest build", "Run"]), &send);
        assert!(state(ui).said.get_untracked().contains("launch configuration"));
        debug_test(ui, &send, "a::two");
        take(ui, &reply(&["Run", "Test: Current File"]), &send);
        let sent = sent.borrow();
        let start = sent.iter().find(|m| m["type"] == "debug_start").expect("started");
        assert_eq!(
            (&start["name"], &start["context"]),
            (&json!("Test: Current File"), &json!({"file": "src/a.rs", "line": 9}))
        );
    }

    #[test]
    fn the_test_at_the_caret_is_the_last_begun_before_it() {
        let files = files_of(&list());
        assert_eq!(at_caret(&files, "src/a.rs", 8).as_deref(), Some("a::one"));
        assert_eq!(at_caret(&files, "src/a.rs", 9).as_deref(), Some("a::two"));
        assert_eq!(at_caret(&files, "src/a.rs", 1), None);
        assert_eq!(at_caret(&files, "no.rs", 1), None);
    }

    #[test]
    fn ten_thousand_tests_are_a_row_each_only_where_their_file_is_open() {
        let (ui, send, _) = window();
        let files: Vec<Value> = (0..100)
            .map(|f| {
                let tests: Vec<Value> = (0..100)
                    .map(|i| json!({"id": format!("{f}::{i}"), "line": i + 1, "name": format!("t{i}")}))
                    .collect();
                json!({"file": format!("src/f{f:03}.rs"), "tests": tests})
            })
            .collect();
        take(ui, &json!({"type": "tests", "count": 10_000, "files": files, "results": {}}), &send);
        let s = state(ui);
        assert_eq!(s.places.with_untracked(|p| p.len()), 10_000);
        assert_eq!(shown(ui).len(), 100);
        s.open.update(|o| _ = o.insert("src/f042.rs".into()));
        assert_eq!(shown(ui).len(), 200);
        s.filter.set("t7".into());
        assert_eq!(shown(ui).len(), 100 + 100 * 11);
        assert_eq!(s.test("42::7").map(|(f, t)| (f, t.line)), Some(("src/f042.rs".into(), 8)));
    }
}
