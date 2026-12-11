//! The peek widget, as VS Code's: the places a language server found (references, or several definitions) shown in
//! the editor, under the caret's line, at the editor's width. Its title names the file of the place chosen, its
//! folder and how many places there are; under it, the file at that place (an editor of its own, read only, the
//! places in it lit) and, at the right, the places by file. A click on a place shows it; a double click, or Enter,
//! goes there; F4 and Shift+F4 go through them; Escape closes it, as do another tab shown and the caret's file
//! closed. VS Code's peek pushes the lines under it down; this one covers them.
//!
//! Also here, the editor's other inline widget the language server asks for: the rename's box (`rename_box`).

use std::collections::HashSet;
use std::rc::Rc;

use floem::IntoView;
use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::reactive::{Memo, RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::CursorStyle;
use floem::text::FamilyOwned;
use floem::views::editor::Editor;
use floem::views::editor::command::CommandExecuted;
use floem::views::editor::core::buffer::rope_text::RopeText;
use floem::views::editor::core::cursor::CursorAffinity;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::keypress::KeypressMap;
use floem::views::editor::keypress::key::KeyInput;
use floem::views::editor::text::{Document, SimpleStyling, WrapMethod};
use floem::views::{
    Decorators, VirtualDirection, VirtualItemSize, container, dyn_container, empty, h_stack, label, text_editor_keys,
    v_stack, virtual_stack,
};
use serde_json::Value;

use crate::commands::{self, command};
use crate::decor::{Look, Mark, Tint};
use crate::icons::icon;
use crate::lsp::navigate::{self, Goal, Place, Renaming};
use crate::state::{Send, Ui};

pub const CLOSE: &str = "closeReferenceSearch";
pub const NEXT: &str = "goToNextReference";
pub const PREVIOUS: &str = "goToPreviousReference";

/// How many of the editor's lines the peek is high, as VS Code's at first.
const LINES: f64 = 18.0;
/// Its title's height and its rows'.
const HEAD: f64 = 22.0;
const ROW: f64 = crate::widgets::look::ROW;

/// The places shown, from where.
pub struct Shown {
    pub goal: Goal,
    pub places: Vec<Place>,
    /// The caret's offset the places were asked from, and its editor.
    pub offset: usize,
    pub editor: Editor,
}

/// The peek's state: what it shows, the place chosen, the files whose places are folded away.
#[derive(Clone, Copy)]
pub struct Peek {
    pub shown: RwSignal<Option<Rc<Shown>>>,
    pub at: RwSignal<usize>,
    pub closed: RwSignal<HashSet<String>>,
    /// The preview's editor and the file it shows.
    preview: RwSignal<Option<(String, Editor)>>,
    list: RwSignal<Option<floem::ViewId>>,
}

impl crate::ext::State for Peek {
    fn new(ui: Ui) -> Self {
        Peek {
            shown: ui.scope.create_rw_signal(None),
            at: ui.scope.create_rw_signal(0),
            closed: ui.scope.create_rw_signal(HashSet::new()),
            preview: ui.scope.create_rw_signal(None),
            list: ui.scope.create_rw_signal(None),
        }
    }
}

/// The key its preview's marks and folds are kept under, apart from the file's own editors.
fn key_of(path: &str) -> String {
    format!("peek:{path}")
}

/// Shows places in the peek, the first after the caret chosen (else the first).
pub fn show(ui: Ui, _send: &Send, goal: Goal, places: Vec<Place>, path: String, offset: usize, editor: Editor) {
    let p = ui.state::<Peek>();
    close(ui);
    let rope = editor.rope_text();
    let here = navigate::Place { path: path.clone(), from: pos(&rope, offset), to: pos(&rope, offset) };
    let at = first_after(&places, &here);
    p.closed.set(HashSet::new());
    p.at.set(at);
    p.shown.set(Some(Rc::new(Shown { goal, places, offset, editor })));
    floem::action::exec_after(std::time::Duration::from_millis(20), move |_| {
        if let Some(id) = p.list.try_get_untracked().flatten() {
            id.request_focus();
        }
    });
}

fn pos(rope: &impl RopeText, offset: usize) -> (usize, usize) {
    let v = crate::lsp::sync::position(rope.text(), offset);
    (v["line"].as_u64().unwrap_or(0) as usize, v["character"].as_u64().unwrap_or(0) as usize)
}

/// The place chosen first: the one the caret is in, else the first after it in its file, else the first.
pub fn first_after(places: &[Place], here: &Place) -> usize {
    let same = |p: &&Place| p.path == here.path;
    places
        .iter()
        .position(|p| same(&p) && p.from <= here.from && here.from <= p.to)
        .or_else(|| places.iter().position(|p| same(&p) && p.from >= here.from))
        .unwrap_or(0)
}

/// Whether the peek is shown.
pub fn is_open(ui: Ui) -> bool {
    ui.state::<Peek>().shown.with_untracked(Option::is_some)
}

/// Closes the peek; the editor it was asked from has the keys again.
pub fn close(ui: Ui) {
    let p = ui.state::<Peek>();
    let Some(s) = p.shown.get_untracked() else { return };
    p.shown.set(None);
    if let Some((path, _)) = p.preview.get_untracked() {
        crate::decor::clear(ui, "peek", &key_of(&path));
    }
    p.preview.set(None);
    if let Some(id) = s.editor.editor_view_id.try_get_untracked().flatten() {
        id.request_focus();
    }
}

/// Goes to the place chosen and closes the peek.
fn open(ui: Ui, send: &Send, at: usize) {
    let p = ui.state::<Peek>();
    let Some(place) = p.shown.with_untracked(|s| s.as_ref().and_then(|s| s.places.get(at).cloned())) else { return };
    close(ui);
    navigate::jump(ui, send, &place);
}

/// The next place (or the one before), round.
fn step(ui: Ui, by: isize) {
    let p = ui.state::<Peek>();
    let n = p.shown.with_untracked(|s| s.as_ref().map_or(0, |s| s.places.len()));
    if n == 0 {
        return;
    }
    let at = (p.at.get_untracked() as isize + by).rem_euclid(n as isize) as usize;
    p.at.set(at);
}

/// A row of the places' list: a file and how many places are in it, or a place with its line's text.
#[derive(Clone, PartialEq)]
enum Row {
    File { path: String, count: usize, open: bool },
    Place { at: usize, text: String, lit: (usize, usize) },
}

/// The list's rows: each file (in the order its first place came) and, unless it is folded, its places.
fn rows(places: &[Place], closed: &HashSet<String>, line_of: &dyn Fn(&str, usize) -> Option<String>) -> Vec<Row> {
    let mut files: Vec<&str> = Vec::new();
    for p in places {
        if !files.contains(&p.path.as_str()) {
            files.push(&p.path);
        }
    }
    let mut out = Vec::new();
    for f in files {
        let mine: Vec<usize> = (0..places.len()).filter(|i| places[*i].path == f).collect();
        let open = !closed.contains(f);
        out.push(Row::File { path: f.to_string(), count: mine.len(), open });
        if !open {
            continue;
        }
        for i in mine {
            let p = &places[i];
            let line = line_of(f, p.from.0);
            let (text, lit) = match line {
                Some(l) => said(&l, p),
                None => (format!("{}:{}", p.from.0 + 1, p.from.1 + 1), (0, 0)),
            };
            out.push(Row::Place { at: i, text, lit });
        }
    }
    out
}

/// A place's line as its row says it: from its first word, its range's bytes in what is said.
fn said(line: &str, p: &Place) -> (String, (usize, usize)) {
    let line = line.trim_end_matches(['\n', '\r']);
    let byte = |units: usize| {
        let mut left = units;
        for (i, c) in line.char_indices() {
            if left < c.len_utf16() {
                return i;
            }
            left -= c.len_utf16();
        }
        line.len()
    };
    let lead = line.len() - line.trim_start().len();
    let a = byte(p.from.1).max(lead);
    let b = if p.to.0 == p.from.0 { byte(p.to.1).max(a) } else { line.len() };
    (line[lead..].to_string(), (a - lead, b - lead))
}

/// A line of a file the peek can read (its tab's, or the copy read for it).
fn line_of(ui: Ui, path: &str, n: usize) -> Option<String> {
    let (doc, _) = navigate::have(ui, path, false)?;
    let rope = doc.rope_text();
    (n <= rope.last_line()).then(|| rope.line_content(n).to_string())
}

/// The peek's layer: drawn while places are shown.
fn layer(ui: Ui, send: Send) -> floem::AnyView {
    let p = ui.state::<Peek>();
    dyn_container(
        move || p.shown.get(),
        move |s| match s {
            Some(s) => body(ui, send.clone(), s).into_any(),
            None => empty().into_any(),
        },
    )
    .style(move |s| match p.shown.get() {
        None => s.hide(),
        Some(sh) => {
            let e = &sh.editor;
            // Its editor gone (its view built again): nothing to stand under.
            let (Some(o), Some(v)) = (e.window_origin.try_get(), e.viewport.try_get()) else { return s.hide() };
            let line_h = f64::from(e.line_height(0));
            let (_, bottom) = e.points_of_offset(sh.offset, CursorAffinity::Forward);
            // At the editor's whole width, gutter too: the first view around its text that begins left of it.
            let (x, w) = whole_width(e).unwrap_or((o.x, v.width()));
            let window = ui.window.get();
            let top = o.y + bottom.y - v.y0;
            let height = (LINES * line_h + HEAD).min((window.1 - top - 24.0).max(120.0));
            s.absolute().inset_left(x).inset_top(top).width(w).height(height)
        }
    })
    .into_any()
}

/// Where an editor begins, its gutter with it, and how wide it is (in the window).
fn whole_width(e: &Editor) -> Option<(f64, f64)> {
    let text = e.editor_view_id.get_untracked()?;
    let left = text.layout_rect().x0;
    let mut id = text.parent();
    for _ in 0..6 {
        let r = id?.layout_rect();
        if r.x0 < left - 1.0 && r.width() > 0.0 {
            return Some((r.x0, r.width()));
        }
        id = id?.parent();
    }
    None
}

/// The peek drawn: its title, the preview and the list.
fn body(ui: Ui, send: Send, s: Rc<Shown>) -> impl IntoView {
    let p = ui.state::<Peek>();
    let nav = ui.state::<navigate::Nav>();
    let t = ui.colors;
    let places = Rc::new(s.places.clone());
    // Each file without a tab asked for once, as the peek opens (the list only looks; the preview asks again).
    let mut asked: Vec<&str> = Vec::new();
    for pl in places.iter() {
        if !asked.contains(&pl.path.as_str()) {
            asked.push(&pl.path);
            navigate::doc_of(ui, &send, &pl.path);
        }
    }
    let current: Memo<Option<Place>> = {
        let places = places.clone();
        create_memo(move |_| places.get(p.at.get()).cloned())
    };
    // The title: the chosen place's file, its folder, how many places.
    let (one, many) = s.goal.words();
    let count = places.len();
    let counted = if count == 1 { format!("1 {one}") } else { format!("{count} {many}") };
    let name = move || current.get().map(|c| c.path.rsplit('/').next().unwrap_or("").to_string()).unwrap_or_default();
    let dir = move || {
        current
            .get()
            .map(|c| c.path.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default())
            .unwrap_or_default()
    };
    let head = h_stack((
        label(name).style(move |s| s.color(t.get().peek_title_fg).font_size(13.0)),
        label(dir).style(move |s| s.color(t.get().peek_title_desc).font_size(12.0).margin_left(8.0).text_ellipsis()),
        label(move || format!(" — {counted}"))
            .style(move |s| s.color(t.get().peek_title_desc).font_size(12.0).flex_grow(1.0_f32)),
        icon("close", 16.0).on_click_stop(move |_| close(ui)).style(move |s| {
            let c = t.get();
            s.padding(2.0)
                .border_radius(crate::widgets::look::R_SM)
                .cursor(CursorStyle::Pointer)
                .color(c.peek_title_fg)
                .hover(|s| s.background(c.toolbar_hover))
        }),
    ))
    .style(move |s| s.height(HEAD).items_center().padding_horiz(8.0).background(t.get().peek_title_bg).width_full());
    // The preview: built again only when the chosen place is in another file, or that file has just been read.
    let memo_send = send.clone();
    let file: Memo<(String, bool)> = create_memo(move |_| {
        let path = current.get().map(|c| c.path).unwrap_or_default();
        nav.came.track();
        let there = navigate::doc_of(ui, &memo_send, &path).is_some();
        (path, there)
    });
    let preview_send = send.clone();
    let shown_places = places.clone();
    let preview =
        dyn_container(move || file.get(), move |(path, _)| preview(ui, &preview_send, &path, &shown_places).into_any())
            .style(move |s| {
                s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).height_full().background(t.get().peek_editor_bg)
            });
    // The caret put at the chosen place, in the preview as it is.
    create_effect(move |_| {
        let Some(c) = current.get() else { return };
        p.preview.track();
        let Some((path, e)) = p.preview.get_untracked() else { return };
        if path != c.path {
            return;
        }
        if e.cursor.try_get_untracked().is_none() {
            return;
        }
        let rope = e.text();
        let at = crate::lsp::sync::offset(&rope, &serde_json::json!({"line": c.from.0, "character": c.from.1}));
        e.cursor.update(|cur| cur.set_insert(Selection::caret(at)));
        let key = key_of(&path);
        floem::action::exec_after(std::time::Duration::from_millis(10), move |_| {
            if e.cursor.try_get_untracked().is_some() {
                crate::editor::folding::center(&e, &key);
            }
        });
    });
    // The list.
    let row_list: Memo<im::Vector<Row>> = {
        let places = places.clone();
        create_memo(move |_| {
            nav.came.track();
            let lines = |f: &str, n: usize| line_of(ui, f, n);
            p.closed.with(|c| rows(&places, c, &lines)).into_iter().collect()
        })
    };
    let list_send = send.clone();
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| ROW)),
        move || row_list.get(),
        |r: &Row| match r {
            Row::File { path, open, .. } => format!("f{open}{path}"),
            Row::Place { at, text, .. } => format!("p{at}:{text}"),
        },
        move |r: Row| row_view(ui, list_send.clone(), r),
    )
    .style(|s| s.flex_col().width_full());
    let key_send = send.clone();
    let list = floem::views::scroll(list)
        .keyboard_navigable()
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            if press(ui, &key_send, &k.key.logical_key, k.modifiers) {
                EventPropagation::Stop
            } else {
                EventPropagation::Continue
            }
        })
        .style(move |s| {
            let c = t.get();
            s.width_pct(30.0).height_full().background(c.peek_result_bg).border_left(1.0).border_color(c.peek_border)
        });
    p.list.set(Some(floem::View::id(&list)));
    let main = h_stack((preview, list)).style(|s| s.width_full().flex_grow(1.0_f32).min_height(0.0));
    v_stack((head, main)).style(move |s| {
        let c = t.get();
        s.size_full()
            .border_top(2.0)
            .border_bottom(2.0)
            .border_color(c.peek_border)
            .background(c.peek_result_bg)
            .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Low))
    })
}

/// A key pressed in the list: Up, Down, Enter (go there), Escape; false when it is not the list's.
fn press(ui: Ui, send: &Send, key: &Key, m: Modifiers) -> bool {
    if !m.is_empty() && m != Modifiers::SHIFT {
        return false;
    }
    match key {
        Key::Named(NamedKey::Escape) => close(ui),
        Key::Named(NamedKey::ArrowDown) => step(ui, 1),
        Key::Named(NamedKey::ArrowUp) => step(ui, -1),
        Key::Named(NamedKey::F4) => step(ui, if m == Modifiers::SHIFT { -1 } else { 1 }),
        Key::Named(NamedKey::Enter) => open(ui, send, ui.state::<Peek>().at.get_untracked()),
        _ => return false,
    }
    true
}

fn row_view(ui: Ui, send: Send, r: Row) -> impl IntoView {
    let p = ui.state::<Peek>();
    let t = ui.colors;
    match r {
        Row::File { path, count, open } => {
            let name = path.rsplit('/').next().unwrap_or("").to_string();
            let dir = path.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
            let file = path.clone();
            h_stack((
                icon(if open { "chevron-down" } else { "chevron-right" }, 16.0),
                icon(crate::explorer::icon_of(&name, false, false), 16.0).style(|s| s.margin_left(2.0)),
                label(move || name.clone()).style(move |s| s.margin_left(6.0).color(t.get().peek_result_file)),
                label(move || dir.clone()).style(move |s| {
                    s.margin_left(6.0).font_size(12.0).color(t.get().desc).flex_grow(1.0_f32).text_ellipsis()
                }),
                label(move || count.to_string()).style(move |s| {
                    let c = t.get();
                    s.font_size(11.0)
                        .padding_horiz(6.0)
                        .border_radius(crate::PILL)
                        .background(c.badge_bg)
                        .color(c.badge_fg)
                }),
            ))
            .on_click_stop(move |_| {
                p.closed.update(|c| {
                    if !c.remove(&file) {
                        c.insert(file.clone());
                    }
                })
            })
            .style(move |s| {
                let c = t.get();
                s.height(ROW)
                    .width_full()
                    .items_center()
                    .padding_horiz(6.0)
                    .font_size(13.0)
                    .color(c.peek_result_file)
                    .cursor(CursorStyle::Pointer)
                    .hover(|s| s.background(c.list_hover))
            })
            .into_any()
        }
        Row::Place { at, text, lit } => {
            let (a, b) = (lit.0.min(text.len()), lit.1.min(text.len()));
            let (before, hit, after) = (text[..a].to_string(), text[a..b].to_string(), text[b..].to_string());
            h_stack((
                label(move || before.clone()),
                label(move || hit.clone()).style(move |s| s.background(t.get().peek_result_match)),
                label(move || after.clone()).style(|s| s.text_ellipsis().min_width(0.0)),
            ))
            .on_click_stop(move |_| p.at.set(at))
            .on_double_click_stop(move |_| open(ui, &send, at))
            .style(move |s| {
                let c = t.get();
                let here = p.at.get() == at;
                s.height(ROW)
                    .width_full()
                    .items_center()
                    .padding_left(38.0)
                    .padding_right(6.0)
                    .font_size(13.0)
                    .color(c.peek_result_line)
                    .cursor(CursorStyle::Pointer)
                    .hover(|s| s.background(c.list_hover))
                    .apply_if(here, |s| s.background(c.peek_result_sel_bg).color(c.peek_result_sel_fg))
            })
            .into_any()
        }
    }
}

/// The preview of a file at its places (lit), read only; nothing while the file is being read.
fn preview(ui: Ui, send: &Send, path: &str, places: &[Place]) -> impl IntoView {
    let p = ui.state::<Peek>();
    let t = ui.colors;
    if let Some((old, _)) = p.preview.get_untracked() {
        crate::decor::clear(ui, "peek", &key_of(&old));
    }
    let Some((doc, _)) = navigate::doc_of(ui, send, path) else {
        if p.preview.with_untracked(Option::is_some) {
            p.preview.set(None);
        }
        return empty().into_any();
    };
    let key = key_of(path);
    let colours = crate::highlight::Colours::new(doc.clone(), &key);
    colours.set_theme(crate::highlight::theme_of(&ui.theme_json()));
    let marks: Vec<Mark> = places
        .iter()
        .filter(|pl| pl.path == path)
        .map(|pl| {
            let rope = doc.rope_text();
            let col = |line: usize, units: usize| {
                let line = line.min(rope.last_line());
                let text = rope.line_content(line);
                let mut left = units;
                let mut byte = text.len();
                for (i, c) in text.char_indices() {
                    if left < c.len_utf16() {
                        byte = i;
                        break;
                    }
                    left -= c.len_utf16();
                }
                (line, byte)
            };
            let look = Look { bg: Some(Tint::Theme(|c| c.peek_editor_match)), ..Look::default() };
            Mark::Range { from: col(pl.from.0, pl.from.1), to: col(pl.to.0, pl.to.1), look, hover: None }
        })
        .collect();
    crate::decor::set(ui, "peek", &key, marks);
    let editor = Editor::new(floem::reactive::Scope::current(), crate::decor::doc(doc.clone(), &key), colours, false);
    editor.read_only.set(true);
    let map = Rc::new(KeypressMap::default());
    let ed = crate::editor::folding::view(ui, editor.clone(), &doc, &key, move |editor, press, mods| {
        if let KeyInput::Keyboard(Key::Named(NamedKey::Escape), _) = &press.key {
            close(ui);
            return CommandExecuted::Yes;
        }
        crate::editor::keys::default_key(&map, editor, press, mods)
    })
    .style(move |s| {
        use floem::views::editor::CurrentLineColor;
        use floem::views::editor::gutter::GutterClass;
        let c = t.get();
        crate::editor::editor_look(s, &c, true)
            .class(GutterClass, |s| s.set(CurrentLineColor, Some(c.peek_editor_gutter)))
    });
    p.preview.set(Some((path.to_string(), editor)));
    container(ed).style(|s| s.size_full()).into_any()
}

// ---- The rename's box ----

/// The rename's box under the word: its name in a box, all of it chosen; Enter renames, Escape leaves it.
pub fn rename_box(ui: Ui, send: Send, r: Rc<Renaming>, t: RwSignal<crate::colors::Colors>) -> impl IntoView {
    let map = Rc::new(KeypressMap::default());
    let styling = SimpleStyling::builder()
        .font_size(13)
        .line_height(20.0)
        .font_family(FamilyOwned::parse_list(&crate::widgets::UI_FONT).collect())
        .wrap(WrapMethod::None)
        .build();
    let enter_send = send.clone();
    let input = text_editor_keys(r.old.clone(), move |editor, press, mods| {
        let KeyInput::Keyboard(key, _) = &press.key else {
            return crate::editor::keys::default_key(&map, editor, press, mods);
        };
        match key {
            Key::Named(NamedKey::Escape) => {
                navigate::close_box(ui);
                CommandExecuted::Yes
            }
            Key::Named(NamedKey::Enter) => {
                let name = editor.with_untracked(|e| e.doc().text().to_string());
                navigate::commit(ui, &enter_send, &name);
                CommandExecuted::Yes
            }
            Key::Named(NamedKey::Tab) => CommandExecuted::Yes,
            _ => crate::editor::keys::default_key(&map, editor, press, mods),
        }
    })
    .styling(styling)
    .editor_style(move |s| {
        let c = t.get();
        s.hide_gutter(true).cursor_surrounding_lines(0).selection_color(c.selection).cursor_color(c.cursor)
    });
    let editor = input.editor().clone();
    let len = r.old.len();
    editor.cursor.update(|c| c.set_insert(Selection::region(0, len)));
    let focus = editor.clone();
    floem::action::exec_after(std::time::Duration::from_millis(10), move |_| {
        if let Some(id) = focus.editor_view_id.try_get_untracked().flatten() {
            id.request_focus();
        }
    });
    let width = (crate::widgets::text_width(&r.old, 13.0) + 40.0).max(220.0);
    let field = input.style(move |s| {
        let c = t.get();
        s.width(width)
            .height(crate::widgets::look::H_LG)
            .padding_horiz(4.0)
            .background(c.input_bg)
            .border(1.0)
            .border_color(c.focus)
    });
    let hint = label(|| "Enter to Rename").style(move |s| s.font_size(11.0).color(t.get().desc).margin_top(3.0));
    let (e, from) = (r.editor.clone(), r.from);
    let _ = send;
    v_stack((field, hint)).style(move |s| {
        let c = t.get();
        let (Some(o), Some(v)) = (e.window_origin.try_get(), e.viewport.try_get()) else { return s.hide() };
        let (top, bottom) = e.points_of_offset(from, CursorAffinity::Forward);
        s.absolute()
            .inset_left(o.x + top.x - v.x0 - 6.0)
            .inset_top(o.y + bottom.y - v.y0 + 2.0)
            .padding(4.0)
            .background(c.widget)
            .border(1.0)
            .border_color(c.widget_border)
            .border_radius(crate::widgets::look::R_LG)
            .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Menu))
    })
}

/// What it adds to the window's registries, once at start: its layer; its commands (Escape, F4, Shift+F4 while it is
/// shown); and it closes when another tab is shown.
pub fn register(ui: Ui, _send: &Send) {
    crate::layers::add(crate::layers::Place::Over, "editor.peek", 19, layer);
    let open = |ui: Ui| is_open(ui);
    commands::add(command(CLOSE, "", "Close", |ui, _| close(ui)).keys("escape").when(open).hidden());
    commands::add(command(NEXT, "", "Go to Next Reference", |ui, _| step(ui, 1)).keys("f4").when(open));
    commands::add(command(PREVIOUS, "", "Go to Previous Reference", |ui, _| step(ui, -1)).keys("shift+f4").when(open));
    let p = ui.state::<Peek>();
    ui.scope.create_effect(move |last: Option<Option<String>>| {
        let active = ui.active.get();
        if last.is_some_and(|l| l != active) {
            close(ui);
            let nav = ui.state::<navigate::Nav>();
            if nav.rename.with_untracked(Option::is_some) {
                nav.rename.set(None);
            }
        }
        active
    });
    let _ = p;
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, line: usize, a: usize, b: usize) -> Place {
        Place { path: path.into(), from: (line, a), to: (line, b) }
    }

    #[test]
    fn the_first_place_chosen_is_the_carets_or_the_next() {
        let places = [at("b.rs", 1, 0, 3), at("a.rs", 2, 4, 7), at("a.rs", 9, 0, 3)];
        assert_eq!(first_after(&places, &at("a.rs", 2, 5, 5)), 1, "the caret in it");
        assert_eq!(first_after(&places, &at("a.rs", 5, 0, 0)), 2, "the next in its file");
        assert_eq!(first_after(&places, &at("c.rs", 0, 0, 0)), 0);
    }

    #[test]
    fn rows_by_file_folded_and_said_from_the_first_word() {
        let places = [at("src/a.rs", 0, 8, 11), at("src/b.rs", 1, 0, 1), at("src/a.rs", 3, 2, 5)];
        let lines = |f: &str, n: usize| (f == "src/a.rs").then(|| format!("    let foo = {n};\n"));
        let all = rows(&places, &HashSet::new(), &lines);
        assert_eq!(all.len(), 5);
        assert!(matches!(&all[0], Row::File { path, count: 2, open: true } if path == "src/a.rs"));
        assert!(matches!(&all[1], Row::Place { at: 0, text, lit: (4, 7) } if text == "let foo = 0;"));
        assert!(matches!(&all[2], Row::Place { at: 2, lit: (0, 1), .. }), "a range in the indentation from the word");
        assert!(
            matches!(&all[4], Row::Place { at: 1, text, .. } if text == "2:1"),
            "not read yet: its line and column"
        );
        let closed: HashSet<String> = ["src/a.rs".to_string()].into();
        assert_eq!(rows(&places, &closed, &lines).len(), 3);
    }
}
