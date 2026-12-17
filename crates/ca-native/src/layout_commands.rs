//! The layout's commands, as VS Code's View > Appearance: the panel moved to the editor's left, right or foot, Zen
//! mode, full screen, the keys into the primary side bar; and the window's title, which follows the folder. What
//! every part has (`register`, `take`) is said in `ext.rs`.
//!
//! Zen mode (Ctrl+K Z) hides every group of the dock, the activity bar and the status bar, and puts the window in
//! full screen; leaving it gives back exactly what was shown before (the groups hidden then, and full screen only if
//! it was on). What is changed while in Zen (Ctrl+B shows the side bar) is not kept past it, as in VS Code.
//!
//! Full screen (F11): Floem 0.2 has no full screen once the window is open, so the window is made to cover its
//! monitor (its bounds before are kept) and the title bar is hidden; F11 again puts the bounds back. Where a client
//! may not place its window (Wayland), the window is not where it was asked to be a moment after, and is then
//! maximized instead (and given back as it was).
//!
//! The Konami code (up up down down left right left right b a), typed where no box has the keys, throws confetti.

use std::cell::Cell;
use std::collections::HashSet;

use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::Rect;
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::views::{Decorators, empty, stack_from_iter};
use floem::{IntoView, View as _, ViewId, WindowIdExt};
use serde_json::Value;

use crate::dock::{Dir, Dock, Home, Node, Side};
use crate::layout::View;
use crate::state::{Send, Ui};

pub const ZEN: &str = "workbench.action.toggleZenMode";
pub const EXIT_ZEN: &str = "workbench.action.exitZenMode";
pub const FULL_SCREEN: &str = "workbench.action.toggleFullScreen";
pub const PANEL_BOTTOM: &str = "workbench.action.positionPanelBottom";
pub const PANEL_LEFT: &str = "workbench.action.positionPanelLeft";
pub const PANEL_RIGHT: &str = "workbench.action.positionPanelRight";
pub const FOCUS_SIDE_BAR: &str = "workbench.action.focusSideBar";
pub const FOCUS_PANEL: &str = "workbench.action.focusPanel";
pub const FOCUS_SECONDARY: &str = "workbench.action.focusAuxiliaryBar";
pub const FOCUS_NEXT_PART: &str = "workbench.action.focusNextPart";
pub const FOCUS_PREVIOUS_PART: &str = "workbench.action.focusPreviousPart";
pub const GROW: &str = "workbench.action.increaseViewSize";
pub const SHRINK: &str = "workbench.action.decreaseViewSize";
pub const MOVE_VIEW: &str = "workbench.action.moveView";
pub const PANE_LEFT: &str = "codeArena.view.movePaneLeft";
pub const PANE_RIGHT: &str = "codeArena.view.movePaneRight";
pub const PANE_BOTTOM: &str = "codeArena.view.movePaneToBottom";
pub const PANE_CENTRE: &str = "codeArena.view.movePaneToCenter";
pub const RESET_LAYOUT: &str = "codeArena.view.resetLayout";
pub const TOGGLE_EDITOR: &str = "workbench.action.toggleEditorVisibility";
/// How much Increase/Decrease Current View Size change a part by, as VS Code's.
pub const SIZE_STEP: f64 = 60.0;

/// The keys of the Konami code, in order.
const KONAMI: [&str; 10] = ["up", "up", "down", "down", "left", "right", "left", "right", "b", "a"];
/// What the toast says when the code is typed.
pub const CHEAT: &str = "Cheat code accepted \u{2014} git push --force is still not a good idea.";
/// The confetti's pieces, and how many frames (of 33 ms) it falls for.
const PIECES: usize = 70;
const FRAMES: u32 = 90;

thread_local! {
    /// A view of the main window (the confetti's layer), by which its window is found.
    static MAIN: Cell<Option<ViewId>> = const { Cell::new(None) };
    /// Where each title bar menu's title begins across the window, as laid out.
    static TITLES: Cell<[Option<f64>; 8]> = const { Cell::new([None; 8]) };
    /// The title bar menu open now has the keys (they go back to the editor when it closes).
    static BY_KEYS: Cell<bool> = const { Cell::new(false) };
    /// How far into the Konami code the keys typed are.
    static TYPED: Cell<usize> = const { Cell::new(0) };
    /// The key before was Escape, pressed in Zen mode (a second one leaves it).
    static ESCAPED: Cell<bool> = const { Cell::new(false) };
}

/// What was shown before Zen mode, given back when it ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Zen {
    pub hidden: HashSet<u32>,
    /// Whether the window was in full screen already.
    pub full: bool,
}

/// The window as it was before full screen: its bounds on the screen, and whether it was maximized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Full {
    pub bounds: Option<Rect>,
    pub maximized: bool,
}

#[derive(Clone, Copy)]
struct Layout {
    zen: RwSignal<Option<Zen>>,
    full: RwSignal<Option<Full>>,
    /// The confetti's frame; none while none falls.
    confetti: RwSignal<Option<u32>>,
}

impl crate::ext::State for Layout {
    fn new(ui: Ui) -> Layout {
        Layout {
            zen: ui.scope.create_rw_signal(None),
            full: ui.scope.create_rw_signal(None),
            confetti: ui.scope.create_rw_signal(None),
        }
    }
}

/// Whether the title bar is drawn: not in full screen.
pub fn title_bar_shown(ui: Ui) -> bool {
    ui.state::<Layout>().full.with(Option::is_none)
}

/// Whether the activity bar and the status bar are drawn: not in Zen mode.
pub fn bars_shown(ui: Ui) -> bool {
    ui.state::<Layout>().zen.with(Option::is_none)
}

/// The groups hidden, as the layout kept for the folder has them: in Zen mode, the ones hidden before it.
pub fn kept_hidden(ui: Ui) -> HashSet<u32> {
    match ui.state::<Layout>().zen.with_untracked(|z| z.as_ref().map(|z| z.hidden.clone())) {
        Some(before) => before,
        None => ui.hidden.get_untracked(),
    }
}

/// The groups hidden as a layout of `d` has them (`kept_hidden`'s other half): in Zen mode, the ones given back when
/// it ends, every group of `d` hidden until then.
pub fn set_kept_hidden(ui: Ui, d: &Dock, hidden: HashSet<u32>) {
    let zen = ui.state::<Layout>().zen;
    if zen.with_untracked(Option::is_some) {
        zen.update(|z| {
            if let Some(z) = z {
                z.hidden = hidden;
            }
        });
        set_hidden(ui, zen_hidden(d));
    } else {
        set_hidden(ui, hidden);
    }
}

pub fn in_zen(ui: Ui) -> bool {
    !bars_shown(ui)
}

pub fn in_full_screen(ui: Ui) -> bool {
    !title_bar_shown(ui)
}

/// Where the panel is against the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Bottom,
    Left,
    Right,
    /// Somewhere else (above the editor, or docked away from it).
    Elsewhere,
}

/// The panel: the group holding the first of the panel's own views (the Terminal's) that is in the tree.
pub fn panel_group(d: &Dock) -> Option<u32> {
    d.home_group(Home::Panel)
}

/// The split holding the part `id`, and its place in it.
pub(crate) fn parent_of(n: &Node, id: u32) -> Option<(&Node, usize)> {
    let Node::Split { kids, .. } = n else { return None };
    if let Some(at) = kids.iter().position(|k| k.id() == id) {
        return Some((n, at));
    }
    kids.iter().find_map(|k| parent_of(k, id))
}

/// Where the panel is: beside the editor, or under it, in the split they share.
pub fn panel_place(d: &Dock) -> Place {
    let Some(g) = panel_group(d) else { return Place::Elsewhere };
    let Some((Node::Split { dir, kids, .. }, at)) = parent_of(&d.root, g) else { return Place::Elsewhere };
    let Some(editor) = kids.iter().position(Node::has_editor) else { return Place::Elsewhere };
    match (dir, at > editor) {
        (Dir::Column, true) => Place::Bottom,
        (Dir::Row, false) => Place::Left,
        (Dir::Row, true) => Place::Right,
        _ => Place::Elsewhere,
    }
}

/// The panel moved against the editor, whole (its views, the one it shows, its number and so its size, as
/// Dock::group_moved keeps them), and its group; none when there is no panel.
pub fn panel_moved(d: &Dock, place: Place) -> Option<(Dock, u32)> {
    let side = match place {
        Place::Bottom => Side::Bottom,
        Place::Left => Side::Left,
        Place::Right => Side::Right,
        Place::Elsewhere => return None,
    };
    let g = panel_group(d)?;
    Some((d.group_moved(g, side), g))
}

/// The groups hidden in Zen mode: all of them but the centre (Workflow mode's chat is the content, as the editor's
/// area is Coding mode's; with it hidden and no tab, a switch of mode in Zen mode left the window empty, bars too).
pub fn zen_hidden(d: &Dock) -> HashSet<u32> {
    let mut groups = Vec::new();
    d.root.groups(&mut groups);
    groups.into_iter().filter(|g| *g != d.centre).collect()
}

/// How far into the Konami code a key takes the keys typed before it (at `at`); the code is whole at 10.
pub fn konami_step(at: usize, key: &str) -> usize {
    let at = if at >= KONAMI.len() { 0 } else { at };
    if KONAMI[at] == key {
        at + 1
    } else if key == "up" {
        // "up up up": the last two are still the code's start.
        if at == 2 { 2 } else { 1 }
    } else {
        0
    }
}

fn set_hidden(ui: Ui, next: HashSet<u32>) {
    if ui.hidden.with_untracked(|h| *h != next) {
        ui.hidden.set(next);
    }
}

/// The main window (none before it is open).
pub(crate) fn window() -> Option<floem::window::WindowId> {
    MAIN.with(Cell::get).and_then(|v| v.window_id())
}

/// Two bounds the same to a pixel.
fn same(a: Rect, b: Rect) -> bool {
    (a.x0 - b.x0).abs() < 1.0 && (a.y0 - b.y0).abs() < 1.0 && (a.x1 - b.x1).abs() < 1.0 && (a.y1 - b.y1).abs() < 1.0
}

pub fn toggle_full_screen(ui: Ui) {
    let full = ui.state::<Layout>().full;
    match full.get_untracked() {
        Some(was) => {
            full.set(None);
            if let Some(w) = window() {
                if !was.maximized {
                    w.maximized(false);
                }
                if let Some(b) = was.bounds {
                    w.set_window_outer_bounds(b);
                }
                if was.maximized {
                    w.maximized(true);
                }
            }
        }
        None => {
            let w = window();
            let was = Full {
                bounds: w.and_then(|w| w.bounds_on_screen_including_frame()),
                maximized: w.is_some_and(|w| w.is_maximized()),
            };
            full.set(Some(was));
            let Some(w) = w else { return };
            let Some(m) = w.monitor_bounds() else {
                w.maximized(true);
                return;
            };
            if was.maximized {
                w.maximized(false);
            }
            w.set_window_outer_bounds(m);
            // Where the window may not be placed (Wayland), it is maximized instead.
            floem::action::exec_after(std::time::Duration::from_millis(200), move |_| {
                if full.get_untracked().is_some() && !w.bounds_on_screen_including_frame().is_some_and(|b| same(b, m)) {
                    w.maximized(true);
                }
            });
        }
    }
}

pub fn toggle_zen(ui: Ui) {
    let st = ui.state::<Layout>();
    match st.zen.get_untracked() {
        Some(was) => {
            st.zen.set(None);
            set_hidden(ui, was.hidden);
            if !was.full && in_full_screen(ui) {
                toggle_full_screen(ui);
            }
        }
        None => {
            let was = Zen { hidden: ui.hidden.get_untracked(), full: in_full_screen(ui) };
            st.zen.set(Some(was));
            set_hidden(ui, ui.dock.with_untracked(zen_hidden));
            if !in_full_screen(ui) {
                toggle_full_screen(ui);
            }
        }
    }
}

fn move_panel(ui: Ui, place: Place) {
    let Some((next, group)) = ui.dock.with_untracked(|d| panel_moved(d, place)) else { return };
    if ui.dock.with_untracked(|d| *d != next) {
        ui.dock.set(next);
    }
    // The panel is shown where it went, at the size it had.
    ui.unhide(group);
}

/// Move Pane Left, Right, to the Bottom, to the Center: the part with the keys (else the editor's area) moved whole,
/// with all its tabs, to that place ([`Dock::pane_moved`]); the part there trades places with it. The views keep
/// what they made (a terminal its program, the chat its scroll): only where they are drawn changes.
pub fn move_pane(ui: Ui, part: u32, to: crate::dock::Place) {
    let next = ui.dock.with_untracked(|d| d.pane_moved(part, to));
    if ui.dock.with_untracked(|d| *d == next) {
        return;
    }
    ui.dock.set(next);
    // The part moved is shown where it went, at the size it had.
    ui.unhide(part);
}

/// Toggle Editor Area Visibility: the editor's area hidden, its tabs and what is not saved kept (a file or a diff
/// opened shows it again), or shown.
fn toggle_editor(ui: Ui) {
    if ui.hidden.with_untracked(|h| h.contains(&crate::dock::EDITOR)) {
        ui.unhide(crate::dock::EDITOR);
    } else {
        ui.hidden.update(|h| {
            h.insert(crate::dock::EDITOR);
        });
    }
}

/// Ctrl+0: the primary side bar shown, with the view it shows, and the keys in it.
fn focus_side_bar(ui: Ui) {
    let shown = ui.drawn().with_untracked(|d| match d.side_bar().and_then(|g| d.find(g)) {
        Some(Node::Tabs { active, .. }) => Some(*active),
        _ => None,
    });
    if let Some(v) = shown.or(Some(View::Files)) {
        ui.reveal(v);
    }
    if let Some(g) = ui.drawn().with_untracked(Dock::side_bar) {
        ui.focus_part(g);
    }
}

/// Focus into Panel, Focus into Secondary Side Bar: the group of that place shown, and the keys in it.
fn focus_home(ui: Ui, home: Home) {
    if let Some(g) = ui.drawn().with_untracked(|d| d.home_group(home)) {
        ui.focus_part(g);
    }
}

/// Increase/Decrease Current View Size: the part with the keys bigger or smaller; none shown has them: the editor.
fn resize_current(ui: Ui, by: f64) {
    ui.resize_part(current_part(ui), by);
}

/// The part shown with the keys (one hidden since does not count), else the editor.
pub fn current_part(ui: Ui) -> u32 {
    let order = ui.drawn().with_untracked(|d| crate::docking::part_order(d, &|g| !ui.hidden(g)));
    ui.part_with_keys().filter(|p| order.contains(p)).unwrap_or(crate::dock::EDITOR)
}

/// The main window brought to the front with the keys (a key in another window opened the palette in it).
pub fn focus_main_window() {
    if let Some(w) = window() {
        w.focus();
    }
}

/// Escape twice in Zen mode leaves it, as VS Code's Escape Escape (from the editor too); true when this key did.
/// It is not a chord of the registry, so an Escape outside Zen is not held waiting for a second.
pub fn zen_escape(ui: Ui, key: &Key, m: Modifiers) -> bool {
    let escape = matches!(key, Key::Named(NamedKey::Escape)) && m.is_empty();
    if !escape || !in_zen(ui) {
        if !matches!(key, Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super)) {
            ESCAPED.with(|e| e.set(false));
        }
        return false;
    }
    if ESCAPED.with(|e| e.replace(false)) {
        toggle_zen(ui);
        return true;
    }
    ESCAPED.with(|e| e.set(true));
    false
}

/// A key that came to the window with no box to take it: one more of the Konami code, or the code begun again.
pub fn key_seen(ui: Ui, key: &Key, m: Modifiers) {
    if m.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META) {
        return;
    }
    let name = match key {
        Key::Named(NamedKey::ArrowUp) => "up",
        Key::Named(NamedKey::ArrowDown) => "down",
        Key::Named(NamedKey::ArrowLeft) => "left",
        Key::Named(NamedKey::ArrowRight) => "right",
        Key::Character(c) if c.eq_ignore_ascii_case("b") => "b",
        Key::Character(c) if c.eq_ignore_ascii_case("a") => "a",
        Key::Named(NamedKey::Shift) => return,
        _ => "",
    };
    let at = konami_step(TYPED.with(Cell::get), name);
    TYPED.with(|t| t.set(at));
    if at == KONAMI.len() {
        TYPED.with(|t| t.set(0));
        crate::widgets::toast::info(ui, CHEAT);
        throw_confetti(ui);
    }
}

fn throw_confetti(ui: Ui) {
    let confetti = ui.state::<Layout>().confetti;
    if confetti.get_untracked().is_some() {
        return;
    }
    confetti.set(Some(0));
    fn tick(confetti: RwSignal<Option<u32>>) {
        floem::action::exec_after(std::time::Duration::from_millis(33), move |_| {
            let next = confetti.get_untracked().map(|f| f + 1).filter(|f| *f < FRAMES);
            confetti.set(next);
            if next.is_some() {
                tick(confetti);
            }
        });
    }
    tick(confetti);
}

/// A piece of confetti: where it starts across (0..1), how fast it falls and drifts, its colour.
fn piece(n: usize) -> (f64, f64, f64, Color) {
    // A small fixed scatter, the same each time.
    let h = (n as u64).wrapping_mul(2_654_435_761) % 1000;
    let across = h as f64 / 1000.0;
    let speed = 6.0 + (h % 7) as f64;
    let drift = (h % 5) as f64 - 2.0;
    let colours = [
        Color::rgb8(0x00, 0x7A, 0xCC),
        Color::rgb8(0xF1, 0x4C, 0x4C),
        Color::rgb8(0x23, 0xD1, 0x8B),
        Color::rgb8(0xF5, 0xF5, 0x43),
        Color::rgb8(0xBC, 0x3F, 0xBC),
    ];
    (across, speed, drift, colours[n % colours.len()])
}

/// The confetti's layer: over the window while it falls, hidden after. Its view is how the main window is found.
fn confetti_layer(ui: Ui) -> floem::AnyView {
    let confetti = ui.state::<Layout>().confetti;
    let pieces = (0..PIECES).map(move |n| {
        let (across, speed, drift, colour) = piece(n);
        empty().style(move |s| {
            let f = confetti.get().unwrap_or(0) as f64;
            let (w, _) = ui.window.get_untracked();
            s.absolute()
                .width(8.0)
                .height(4.0 + (n % 3) as f64 * 2.0)
                .border_radius(crate::R_MARK)
                .background(colour)
                .inset_left(across * w + drift * f)
                .inset_top(-20.0 - (n % 9) as f64 * 30.0 + speed * f)
        })
    });
    let layer = stack_from_iter(pieces).style(move |s| {
        s.absolute().inset(0.0).size_full().z_index(110).apply_if(confetti.with(Option::is_none), |s| s.hide())
    });
    MAIN.with(|m| m.set(Some(layer.id())));
    layer.into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::menus::{GO, HELP, Menu, TERMINAL, VIEW, item};
    add(command(ZEN, "View", "Toggle Zen Mode", |ui, _| toggle_zen(ui)).keys("Ctrl+K Z"));
    add(command(EXIT_ZEN, "View", "Exit Zen Mode", |ui, _| toggle_zen(ui)).when(in_zen));
    add(command(FULL_SCREEN, "View", "Toggle Full Screen", |ui, _| toggle_full_screen(ui)).keys("F11"));
    let panel = |id: &str, title: &str, place: Place| {
        command(id, "View", title, move |ui, _| move_panel(ui, place))
            .enabled(move |ui| ui.dock.with(|d| panel_group(d).is_some() && panel_place(d) != place))
    };
    add(panel(PANEL_LEFT, "Move Panel Left", Place::Left));
    add(panel(PANEL_RIGHT, "Move Panel Right", Place::Right));
    add(panel(PANEL_BOTTOM, "Move Panel To Bottom", Place::Bottom));
    add(command(FOCUS_SIDE_BAR, "View", "Focus into Primary Side Bar", |ui, _| focus_side_bar(ui)).keys("Ctrl+0"));
    add(command(FOCUS_PANEL, "View", "Focus into Panel", |ui, _| focus_home(ui, Home::Panel))
        .enabled(|ui| ui.drawn().with(|d| d.home_group(Home::Panel).is_some())));
    add(command(FOCUS_SECONDARY, "View", "Focus into Secondary Side Bar", |ui, _| focus_home(ui, Home::Secondary))
        .enabled(|ui| ui.drawn().with(|d| d.home_group(Home::Secondary).is_some())));
    // F6 and Shift+F6 are VS Code's table's (`keymap/defaults.rs`): F6 pauses a running debugger there.
    add(command(FOCUS_NEXT_PART, "View", "Focus Next Part", |ui, _| ui.focus_next_part(false)));
    add(command(FOCUS_PREVIOUS_PART, "View", "Focus Previous Part", |ui, _| ui.focus_next_part(true)));
    add(command(GROW, "View", "Increase Current View Size", |ui, _| resize_current(ui, SIZE_STEP)));
    add(command(SHRINK, "View", "Decrease Current View Size", |ui, _| resize_current(ui, -SIZE_STEP)));
    add(command(MOVE_VIEW, "View", "Move View", |ui, _| crate::docking::move_view_pick(ui)));
    use crate::dock::Place as To;
    let pane = |id: &str, title: &str, to: To| {
        command(id, "View", title, move |ui, _| move_pane(ui, current_part(ui), to))
            .enabled(move |ui| ui.dock.with(|d| d.place_of(current_part(ui)) != Some(to)))
    };
    add(pane(PANE_LEFT, "Move Pane Left", To::Left));
    add(pane(PANE_RIGHT, "Move Pane Right", To::Right));
    add(pane(PANE_BOTTOM, "Move Pane To Bottom", To::Bottom));
    add(pane(PANE_CENTRE, "Move Pane To Center", To::Centre));
    add(command(RESET_LAYOUT, "View", "Reset Layout", |ui, _| ui.reset_dock()));
    add(command(TOGGLE_EDITOR, "View", "Toggle Editor Area Visibility", |ui, _| toggle_editor(ui)));

    let open = |n: usize| {
        move |ui: Ui, _: &Send| {
            BY_KEYS.with(|b| b.set(true));
            if ui.menu.get_untracked() != Some(n) {
                ui.menu.set(Some(n));
            }
        }
    };
    for (n, (letter, name)) in MNEMONICS.into_iter().enumerate() {
        let id = format!("codeArena.menu.{name}");
        let keys = format!("Alt+{letter}");
        let (me, k) = (id.clone(), keys.clone());
        add(command(&id, "", name, open(n)).keys(&keys).when(move |ui| !taken_elsewhere(ui, &me, &k)).hidden());
    }
    add(command("workbench.action.menubarFocus", "", "Focus Application Menu", open(0)).hidden());

    // VS Code's View > Appearance, in the View menu's parts group; the others' first rows made live.
    let bar = Menu::TitleBar;
    crate::menus::add(bar(VIEW), item(crate::workbench::SHOW_COMMANDS).title("Command Palette...").group("0_commands"));
    crate::menus::add(bar(VIEW), item(FULL_SCREEN).title("Full Screen").group("2_parts").order(-2));
    crate::menus::add(bar(VIEW), item(ZEN).title("Zen Mode").group("2_parts").order(-1));
    crate::menus::add(bar(VIEW), item(PANEL_LEFT).group("2_parts").order(4));
    crate::menus::add(bar(VIEW), item(PANEL_RIGHT).group("2_parts").order(5));
    crate::menus::add(bar(VIEW), item(PANEL_BOTTOM).group("2_parts").order(6));
    crate::menus::add(bar(GO), item(crate::workbench::QUICK_OPEN).title("Go to File...").group("2_files"));
    crate::menus::add(bar(TERMINAL), item(crate::workbench::NEW_TERMINAL).title("New Terminal").group("1_new"));
    crate::menus::add(bar(TERMINAL), item(crate::workbench::KILL_TERMINAL).title("Kill Terminal").group("2_kill"));
    crate::menus::add(bar(HELP), item(crate::workbench::SHOW_COMMANDS).title("Show All Commands").group("1_welcome"));

    crate::layers::add(crate::layers::Place::Over, "confetti", 70, |ui, _| confetti_layer(ui));

    // The window's title: the folder's name and the app's, as VS Code's "${rootName} · Code Arena" (with
    // "[SSH: host]" in a window on a host).
    let folder = ui.folder;
    ui.scope.create_effect(move |last: Option<String>| {
        let title = window_title(&folder.get(), crate::remote::host(ui).as_deref());
        if last.as_ref() != Some(&title) {
            floem::action::set_window_title(title.clone());
        }
        title
    });
}

/// A title bar menu's title laid out at `x` across the window.
pub fn title_at(n: usize, x: f64) {
    TITLES.with(|t| {
        let mut all = t.get();
        if let Some(at) = all.get_mut(n) {
            *at = Some(x);
        }
        t.set(all);
    });
}

/// Where a title bar menu's title begins, once it is laid out.
pub fn title_x(n: usize) -> Option<f64> {
    TITLES.with(|t| t.get().get(n).copied().flatten())
}

/// A title bar menu opened, and took the keys.
pub fn menu_took_keys() {
    BY_KEYS.with(|b| b.set(true));
}

/// A title bar menu closed: one opened by its keys gives them back to the editor.
pub fn menu_closed(ui: Ui) {
    if BY_KEYS.with(|b| b.replace(false)) {
        crate::editor::groups::give_keys_back(ui);
    }
}

/// A row of the menu is run: the keys go where its command puts them, not back.
pub fn menu_keys_kept() {
    BY_KEYS.with(|b| b.set(false));
}

/// Whether another command bound to these keys is there now (it keeps them: Alt+R in the find widget).
fn taken_elsewhere(ui: Ui, id: &str, keys: &str) -> bool {
    crate::commands::all().iter().any(|c| c.id != id && c.keys.iter().any(|k| k == keys) && c.offered(ui))
}

/// What a key does in a title bar menu that has the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    /// The row lit now (none: none is).
    Lit(Option<usize>),
    /// The menu before (-1) or after (1) it opened in its place.
    Switch(isize),
    /// The row to run.
    Run(usize),
    Close,
    Nothing,
}

/// A key in a title bar menu whose rows that can run are `live` (a line or a dimmed row cannot), the row `lit`
/// lit: VS Code's arrows (around the ends), Home and End, Left and Right to the menus beside it, Enter or Space to
/// run, Escape to close.
pub fn menu_key(live: &[bool], lit: Option<usize>, key: &Key) -> MenuKey {
    let stops: Vec<usize> = (0..live.len()).filter(|i| live[*i]).collect();
    match key {
        Key::Named(NamedKey::ArrowDown) => {
            MenuKey::Lit(stops.iter().copied().find(|i| lit.is_none_or(|l| *i > l)).or(stops.first().copied()))
        }
        Key::Named(NamedKey::ArrowUp) => {
            MenuKey::Lit(stops.iter().rev().copied().find(|i| lit.is_none_or(|l| *i < l)).or(stops.last().copied()))
        }
        Key::Named(NamedKey::Home) => MenuKey::Lit(stops.first().copied()),
        Key::Named(NamedKey::End) => MenuKey::Lit(stops.last().copied()),
        Key::Named(NamedKey::ArrowLeft) => MenuKey::Switch(-1),
        Key::Named(NamedKey::ArrowRight) => MenuKey::Switch(1),
        Key::Named(NamedKey::Enter | NamedKey::Space) => {
            lit.filter(|l| live.get(*l) == Some(&true)).map_or(MenuKey::Nothing, MenuKey::Run)
        }
        Key::Named(NamedKey::Escape | NamedKey::Tab) => MenuKey::Close,
        _ => MenuKey::Nothing,
    }
}

/// The title bar's menus by their letters (VS Code's mnemonics: Alt+F File … Alt+H Help), opened with the keys.
const MNEMONICS: [(&str, &str); 8] = [
    ("F", "file"),
    ("E", "edit"),
    ("S", "selection"),
    ("V", "view"),
    ("G", "go"),
    ("R", "run"),
    ("T", "terminal"),
    ("H", "help"),
];

/// The window's title for a folder, of an SSH host's when `host`.
pub fn window_title(folder: &str, host: Option<&str>) -> String {
    let on = host.map(|h| format!(" [SSH: {h}]")).unwrap_or_default();
    match folder.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()) {
        Some(name) => format!("{name}{on} \u{b7} Code Arena"),
        None if !on.is_empty() => format!("{} \u{b7} Code Arena", on.trim_start()),
        None => "Code Arena".into(),
    }
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The side bar, the editor over a panel of two views, the Agent (Output is not among the views tests begin
    /// with: it is said to be there).
    fn default_dock() -> Dock {
        crate::layout::also_ready(&[View::Output]);
        Dock::of(&[View::Files, View::Terminal, View::Output, View::Agent])
    }

    #[test]
    fn the_panel_is_found_under_the_editor_and_moved_beside_it_and_back() {
        let d = default_dock();
        assert_eq!(panel_place(&d), Place::Bottom);
        let (right, g) = panel_moved(&d, Place::Right).expect("a panel");
        assert_eq!(panel_place(&right), Place::Right);
        assert_eq!(right.group_of(View::Output), Some(g));
        // Its views kept in their order, the editor between the side bar and it, the Agent at the far right.
        match right.find(g) {
            Some(Node::Tabs { views, active, .. }) => {
                assert_eq!(views, &vec![View::Terminal, View::Output]);
                assert_eq!(*active, View::Terminal);
            }
            other => panic!("{other:?}"),
        }
        match &right.root {
            Node::Split { dir: Dir::Row, kids, .. } => {
                assert_eq!(kids.len(), 4);
                assert!(matches!(kids[1], Node::Editor));
                assert_eq!(kids[2].id(), g);
            }
            other => panic!("{other:?}"),
        }
        let (left, _) = panel_moved(&right, Place::Left).expect("a panel");
        assert_eq!(panel_place(&left), Place::Left);
        assert_eq!(left.side_bar(), d.side_bar(), "the side bar stays the side bar");
        let (back, _) = panel_moved(&left, Place::Bottom).expect("a panel");
        assert_eq!(panel_place(&back), Place::Bottom);
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn the_panel_keeps_the_view_it_shows_when_moved() {
        let d = default_dock().shown(View::Output);
        let (moved, g) = panel_moved(&d, Place::Left).expect("a panel");
        assert!(matches!(moved.find(g), Some(Node::Tabs { active: View::Output, .. })));
        assert!(panel_moved(&Dock::of(&[View::Files]), Place::Left).is_none());
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn the_konami_code_is_whole_only_in_its_order() {
        let typed = |keys: &[&str]| keys.iter().fold(0, |at, k| konami_step(at, k));
        assert_eq!(typed(&KONAMI), 10);
        let mut extra = vec!["up"];
        extra.extend(KONAMI);
        assert_eq!(typed(&extra), 10, "up up up down … is the code from its second up");
        assert_eq!(typed(&["up", "up", "down", "x", "down"]), 0);
        assert_eq!(typed(&["up", "down", "up", "up", "down"]), 3);
    }

    #[test]
    fn a_title_bar_menus_keys_go_over_the_rows_that_can_run_and_around_its_ends() {
        let live = [true, false, true, true];
        let key = |k: NamedKey| Key::Named(k);
        assert_eq!(menu_key(&live, None, &key(NamedKey::ArrowDown)), MenuKey::Lit(Some(0)));
        assert_eq!(menu_key(&live, Some(0), &key(NamedKey::ArrowDown)), MenuKey::Lit(Some(2)));
        assert_eq!(menu_key(&live, Some(3), &key(NamedKey::ArrowDown)), MenuKey::Lit(Some(0)));
        assert_eq!(menu_key(&live, None, &key(NamedKey::ArrowUp)), MenuKey::Lit(Some(3)));
        assert_eq!(menu_key(&live, Some(2), &key(NamedKey::ArrowUp)), MenuKey::Lit(Some(0)));
        assert_eq!(menu_key(&live, Some(2), &key(NamedKey::End)), MenuKey::Lit(Some(3)));
        assert_eq!(menu_key(&live, Some(2), &key(NamedKey::Enter)), MenuKey::Run(2));
        assert_eq!(menu_key(&live, Some(1), &key(NamedKey::Enter)), MenuKey::Nothing);
        assert_eq!(menu_key(&live, None, &key(NamedKey::ArrowRight)), MenuKey::Switch(1));
        assert_eq!(menu_key(&live, None, &key(NamedKey::Escape)), MenuKey::Close);
        assert_eq!(menu_key(&[false], None, &key(NamedKey::ArrowDown)), MenuKey::Lit(None));
    }

    #[test]
    fn the_title_is_the_folders_name_and_the_apps() {
        assert_eq!(window_title("/tmp/work", None), "work \u{b7} Code Arena");
        assert_eq!(window_title("/tmp/work/", None), "work \u{b7} Code Arena");
        assert_eq!(window_title("", None), "Code Arena");
        // A window on an SSH host says which, as VS Code's.
        assert_eq!(window_title("/srv/app", Some("dev@box")), "app [SSH: dev@box] \u{b7} Code Arena");
        assert_eq!(window_title("", Some("dev@box")), "[SSH: dev@box] \u{b7} Code Arena");
    }

    #[test]
    fn the_editor_hidden_keeps_its_tabs_is_kept_so_and_comes_back_for_a_file_opened() {
        use crate::dock::{EDITOR, Place as To};
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        ui.take(&serde_json::json!({"type": "file", "path": "a.rs", "text": "a", "modified": 1}), &send);
        toggle_editor(ui);
        // A file's answer (the files opened again at a start come so) does not show it.
        ui.take(&serde_json::json!({"type": "file", "path": "b.rs", "text": "b", "modified": 1}), &send);
        assert!(ui.hidden(EDITOR));
        // Kept with the layout, and put back as it was; the tabs are there all the while.
        let kept = ui.layout_state();
        assert_eq!(kept["hidden"], serde_json::json!([EDITOR]));
        ui.restore_layout(&kept);
        assert!(ui.hidden(EDITOR));
        assert_eq!(ui.tabs.with_untracked(Vec::len), 2);
        // A tab chosen otherwise (closing one, a start's files) does not show it; a file opened does.
        ui.active.set(None);
        assert!(ui.hidden(EDITOR));
        ui.open("a.rs", &send);
        assert!(!ui.hidden(EDITOR));
        // A whole pane moved to the centre, and back: each keeps its number, and the chat's part takes the room.
        let chat = ui.dock.with_untracked(|d| d.beside_centre(To::Right)).expect("the secondary side bar");
        move_pane(ui, chat, To::Centre);
        assert_eq!(ui.dock.with_untracked(|d| (d.centre, d.place_of(EDITOR))), (chat, Some(To::Right)));
        move_pane(ui, EDITOR, To::Centre);
        assert_eq!(ui.dock.get_untracked(), Dock::default());
    }

    #[test]
    fn zen_mode_hides_every_part_and_gives_back_exactly_what_was_shown() {
        let ui = Ui::new();
        let panel = ui.dock.with_untracked(panel_group).expect("a panel");
        ui.hidden.update(|h| {
            h.insert(panel);
        });
        let before = ui.hidden.get_untracked();
        toggle_zen(ui);
        assert!(in_zen(ui) && in_full_screen(ui));
        assert!(!bars_shown(ui) && !title_bar_shown(ui));
        assert_eq!(ui.hidden.get_untracked(), ui.dock.with_untracked(zen_hidden));
        // Ctrl+B while in Zen shows the side bar; leaving Zen puts things back as they were before it.
        ui.toggle_group_of(View::Files);
        // What is kept for the folder while in Zen is what was shown before it.
        assert_eq!(ui.view_state()["hidden"], serde_json::json!([panel]));
        toggle_zen(ui);
        assert_eq!(ui.hidden.get_untracked(), before);
        assert!(bars_shown(ui) && title_bar_shown(ui));
    }

    #[test]
    fn escape_twice_leaves_zen_mode_and_one_escape_or_escapes_outside_it_do_not() {
        let ui = Ui::new();
        let esc = Key::Named(NamedKey::Escape);
        assert!(!zen_escape(ui, &esc, Modifiers::empty()) && !zen_escape(ui, &esc, Modifiers::empty()));
        toggle_zen(ui);
        assert!(!zen_escape(ui, &esc, Modifiers::empty()));
        // Another key between the two starts again.
        assert!(!zen_escape(ui, &Key::Character("a".into()), Modifiers::empty()));
        assert!(!zen_escape(ui, &esc, Modifiers::empty()));
        assert!(in_zen(ui));
        assert!(zen_escape(ui, &esc, Modifiers::empty()));
        assert!(!in_zen(ui));
    }

    #[test]
    fn the_panel_commands_may_run_only_where_the_panel_is_not() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let may = |id: &str| crate::commands::find(id).is_some_and(|c| c.may_run(ui));
        assert!(!may(PANEL_BOTTOM) && may(PANEL_RIGHT) && may(PANEL_LEFT));
        assert!(crate::commands::run(ui, &send, PANEL_RIGHT));
        assert_eq!(ui.dock.with_untracked(panel_place), Place::Right);
        assert!(may(PANEL_BOTTOM) && !may(PANEL_RIGHT) && may(PANEL_LEFT));
        let rows = crate::menus::rows(ui, crate::menus::Menu::TitleBar(crate::menus::VIEW));
        let right = rows.iter().find_map(|r| match r {
            crate::menus::Row::Entry { title, command, .. } if title == "Move Panel Right" => Some(command.clone()),
            _ => None,
        });
        assert_eq!(right, Some(None), "dimmed in the View menu");
    }

    #[test]
    fn a_menus_letter_opens_it_unless_another_command_there_has_the_key() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        let alt_r = || Key::Character("r".into());
        crate::commands::press(ui, &send, &alt_r(), Modifiers::ALT);
        assert_eq!(ui.menu.get_untracked(), Some(crate::menus::RUN));
        assert!(BY_KEYS.with(Cell::get));
        menu_keys_kept();
        ui.menu.set(None);
        let shown = ui.scope.create_rw_signal(true);
        crate::commands::add(
            crate::commands::command("test.regex", "", "Regex", |_, _| {})
                .keys("Alt+R")
                .when(move |_| shown.get_untracked()),
        );
        crate::commands::press(ui, &send, &alt_r(), Modifiers::ALT);
        assert_eq!(ui.menu.get_untracked(), None, "the find widget's Alt+R keeps its key while it is shown");
        shown.set(false);
        crate::commands::press(ui, &send, &alt_r(), Modifiers::ALT);
        assert_eq!(ui.menu.get_untracked(), Some(crate::menus::RUN));
        menu_keys_kept();
    }

    #[test]
    fn the_view_size_commands_change_the_part_with_the_keys_or_the_editor_once_it_is_hidden() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        register(ui, &send);
        ui.focus_part(4);
        assert!(crate::commands::run(ui, &send, GROW));
        assert_eq!(ui.size(4).get_untracked(), 290.0, "the panel, which has the keys");
        // Hidden with its keys (Ctrl+J): the editor is the part, and grows by the secondary side bar.
        ui.toggle_group_of(View::Terminal);
        assert_eq!(current_part(ui), crate::dock::EDITOR);
        assert!(crate::commands::run(ui, &send, GROW));
        assert_eq!((ui.size(4).get_untracked(), ui.size(5).get_untracked()), (290.0, 320.0));
    }

    #[test]
    fn zen_mode_leaves_full_screen_on_when_it_was_on_before() {
        let ui = Ui::new();
        toggle_full_screen(ui);
        toggle_zen(ui);
        toggle_zen(ui);
        assert!(in_full_screen(ui) && bars_shown(ui));
        toggle_full_screen(ui);
        assert!(title_bar_shown(ui));
    }
}
