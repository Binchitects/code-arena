//! The dock tree drawn: each split a row or a column of its parts with a sash between them, each group its title
//! (or its tabs) and the view it shows, the editor where the tree puts it. A view is dragged by its icon, title or
//! tab: past 5 px, Visual Studio's guide shows on the part under the pointer and at the window's edges, the place it
//! would take is shaded, and on release it docks there (Escape gives up).
//!
//! What is drawn is `ui.drawn()`: the dock kept for the folder (`ui.dock`) without the views withheld now
//! (`ui.withhold`). A withheld view keeps its place in `ui.dock`, and in what is kept for the folder, so it is back
//! where it was when it is withheld no more.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use floem::event::{Event, EventListener, EventPropagation};
use floem::kurbo::{Point, Rect};
use floem::peniko::Color;
use floem::reactive::{Memo, RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_memo};
use floem::style::Position;
use floem::views::{
    Decorators, container, dyn_container, empty, h_stack, h_stack_from_iter, label, v_stack, v_stack_from_iter,
};
use floem::{IntoView, View as _, ViewId};

use crate::dock::{self, Dir, Dock, EDITOR, Node, ROOT, Side};
use crate::icons::icon;
use crate::layout::View;
use crate::state::{Send, Ui};
use crate::widgets::{action, caps, line};

thread_local! {
    /// Each drawn part's view, by its number (the window's dock area is `ROOT`), to find what the pointer is over.
    static PARTS: RefCell<HashMap<u32, ViewId>> = RefCell::new(HashMap::new());
    /// The floating views' windows.
    static WINDOWS: RefCell<HashMap<View, floem::window::WindowId>> = RefCell::new(HashMap::new());
    /// How the window speaks to the session (a floating view's window draws its view with it).
    static SEND: RefCell<Option<Send>> = const { RefCell::new(None) };
    /// Each group's body (what it shows under its title), by its number: what a part given the keys gives them to.
    static BODIES: RefCell<HashMap<u32, ViewId>> = RefCell::new(HashMap::new());
    /// The part last given the keys by a command (F6, Focus into Panel …): the part F6 goes on from while the keys
    /// are in none (one with nothing to take them, a floating view's window).
    static AIMED: Cell<Option<u32>> = const { Cell::new(None) };
}

pub fn set_send(send: Send) {
    SEND.with(|s| *s.borrow_mut() = Some(send));
}

fn rect_of(id: u32) -> Option<Rect> {
    PARTS.with(|p| p.borrow().get(&id).map(|v| own_rect(v.layout_rect(), v.get_size())))
}

/// A part's own box in the window: where it is, at its own size. Floem's `layout_rect` also takes in all that its
/// children lay out beyond it (a toolbar wider than its view, a list cut off at its edge), so a split seemed as wide
/// as what overflowed it, and its parts were fitted ([`fit`]) and resized against room it did not have.
fn own_rect(at: Rect, size: Option<floem::kurbo::Size>) -> Rect {
    size.map_or(at, |s| Rect::from_origin_size(at.origin(), s))
}

fn keep(id: u32, view: ViewId) {
    PARTS.with(|p| p.borrow_mut().insert(id, view));
}

/// A drag going on: the view, where the pointer is, the part whose guide shows, where it would dock, what is shaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub view: View,
    pub at: Point,
    pub over: Option<(u32, Rect)>,
    pub drop: Option<(u32, Side)>,
    pub shade: Option<Rect>,
    /// Over the activity bar: the icon it would go before (none: last), and the line drawn there.
    pub bar: Option<(Option<View>, Rect)>,
}

/// The least a part may be: a side bar's 170 px across, the panel's 77 down; the editor's 220 and 70.
fn least(dir: Dir) -> f64 {
    if dir == Dir::Row { 170.0 } else { 77.0 }
}
fn editor_least(dir: Dir) -> f64 {
    if dir == Dir::Row { 220.0 } else { 70.0 }
}
/// The room kept for a part that takes it and is not the editor's area (the chat in Workflow mode): across, the
/// chat's own first width, so the parts beside it give back before it is made narrower than that.
fn centre_least(dir: Dir) -> f64 {
    if dir == Dir::Row { crate::dock::first_size(5) } else { least(dir) }
}

/// The views withheld while the window runs, and the dock as it is drawn: the kept one without them.
#[derive(Clone, Copy)]
struct Withheld {
    views: RwSignal<Vec<View>>,
    drawn: Memo<Dock>,
}

impl crate::ext::State for Withheld {
    fn new(ui: Ui) -> Withheld {
        let views = ui.scope.create_rw_signal(Vec::new());
        let drawn = ui.scope.create_memo(move |_| {
            let gone: Vec<View> = views.get();
            ui.dock.with(|d| d.without_all(&gone))
        });
        Withheld { views, drawn }
    }
}

/// What [`fit_soon`] did to fit the parts into the window, for the while only: none of it is in the layout kept.
#[derive(Clone, Copy)]
struct Narrowed {
    /// The groups hidden for want of room: the window too narrow (or too low) for them beside the editor. They are
    /// hidden as Zen mode hides: not in the groups hidden that the layout keeps (`ui.hidden`), and given back once
    /// the window has room for them again.
    groups: RwSignal<HashSet<u32>>,
    /// The parts drawn smaller than their size for want of room: the size kept, and the one drawn. The kept one is
    /// what is saved ([`Ui::kept_size`]) and what they are given back.
    squeezed: RwSignal<HashMap<u32, (f64, f64)>>,
    /// The group last shown as asked (Ctrl+B, an activity bar's click) while the window has no room for it: never
    /// hidden for want of room, the others are in its place, until the person hides it or a layout is put in place.
    asked: RwSignal<Option<u32>>,
    /// A fit is to come on the window's next turn, with the passes it may chain: the triggers before it are one, and
    /// it may chain as many passes as the one that may chain the most.
    pending: RwSignal<Option<usize>>,
    /// The editor's area aside with no tab ([`Ui::editor_idle`]).
    idle: Memo<bool>,
}

impl crate::ext::State for Narrowed {
    fn new(ui: Ui) -> Narrowed {
        // A group hidden or shown by the person (a key, its cross, Zen mode, a layout put in place): the others are
        // fitted again, so one hidden for want of room comes back in the room it left.
        let hidden = ui.hidden;
        let (tabs, drawn) = (ui.tabs, ui.drawn());
        let idle = ui.scope.create_memo(move |_| tabs.with(Vec::is_empty) && drawn.with(|d| d.centre != EDITOR));
        ui.scope.create_effect(move |first: Option<()>| {
            hidden.with(|_| ());
            idle.track();
            if first.is_some() {
                fit_soon(ui);
            }
        });
        Narrowed {
            idle,
            groups: ui.scope.create_rw_signal(HashSet::new()),
            squeezed: ui.scope.create_rw_signal(HashMap::new()),
            asked: ui.scope.create_rw_signal(None),
            pending: ui.scope.create_rw_signal(None),
        }
    }
}

impl Ui {
    /// The dock as it is drawn: the one kept (`ui.dock`) without the views withheld. Told only when it changes.
    pub fn drawn(&self) -> Memo<Dock> {
        self.state::<Withheld>().drawn
    }

    /// A view withheld (true) or given back (false) while the window runs: withheld, it is drawn nowhere and its
    /// commands are not there, and it keeps its place in the layout.
    // The parts to come call it (Memory, while the account may not use it); the window's first parts do not.
    #[allow(dead_code)]
    pub fn withhold(&self, v: View, yes: bool) {
        let views = self.state::<Withheld>().views;
        if views.with_untracked(|w| w.contains(&v)) == yes {
            return;
        }
        views.update(|w| {
            w.retain(|x| *x != v);
            if yes {
                w.push(v);
            }
        });
        // One floating in a window of its own: the window goes with it, and comes back with it.
        if self.dock.with_untracked(|d| d.floating.contains(&v)) {
            if yes {
                if let Some(w) = WINDOWS.with(|w| w.borrow_mut().remove(&v)) {
                    close_float(*self, v, w);
                }
            } else {
                open_window(*self, v);
            }
        }
    }

    /// Whether a view is in the window now: written, and not withheld.
    pub fn available(&self, v: View) -> bool {
        v.ready() && !self.state::<Withheld>().views.with(|w| w.contains(&v))
    }

    /// A part's size (across in a row, down in a column), its first one until it is resized.
    pub fn size(&self, id: u32) -> RwSignal<f64> {
        if let Some(s) = self.sizes.with_untracked(|m| m.get(&id).copied()) {
            return s;
        }
        let s = self.scope.create_rw_signal(dock::first_size(id));
        self.sizes.update(|m| {
            m.insert(id, s);
        });
        s
    }

    /// Whether a group is hidden: by the person (kept with the layout), or for want of room for the while; the
    /// editor's area also while it is [`Ui::editor_idle`].
    pub fn hidden(&self, group: u32) -> bool {
        self.hidden.with(|h| h.contains(&group))
            || self.state::<Narrowed>().groups.with(|n| n.contains(&group))
            || (group == EDITOR && self.editor_idle())
    }

    /// Whether the editor's area is beside the centre with no tab (Workflow mode's, or one moved out of the
    /// centre): then it is not drawn, and keeps no room. It is drawn again as a file or a diff opens, and goes with
    /// the last tab; where it is stays as it was.
    pub fn editor_idle(&self) -> bool {
        self.state::<Narrowed>().idle.get()
    }

    /// A group shown as asked: out of the groups hidden, and out of those hidden for want of room. Then it is the
    /// one kept in a narrow window ([`Narrowed::asked`]) and the parts are fitted again, the others hidden in its
    /// place. Each set only when it changes.
    pub fn unhide(&self, group: u32) {
        let mut shown = false;
        if self.hidden.with_untracked(|h| h.contains(&group)) {
            self.hidden.update(|h| {
                h.remove(&group);
            });
            shown = true;
        }
        let st = self.state::<Narrowed>();
        if st.groups.with_untracked(|n| n.contains(&group)) {
            st.groups.update(|n| {
                n.remove(&group);
            });
            shown = true;
        }
        if shown {
            st.asked.set(Some(group));
            fit_soon(*self);
        }
    }

    /// The editor's area shown again, as a file or a diff is opened (`Ui::open`, `compare::open_with`): one hidden
    /// kept its tabs and what is not saved. The files opened again at a start do not show it.
    pub fn show_editor(&self) {
        if self.hidden.with_untracked(|h| h.contains(&EDITOR)) {
            self.unhide(EDITOR);
        }
    }

    /// A part's size as the layout keeps it: the one it is drawn with, or the one it had before it was drawn
    /// smaller for want of room (and is given back).
    pub fn kept_size(&self, id: u32) -> f64 {
        let now = self.size(id).get_untracked();
        self.state::<Narrowed>().squeezed.with_untracked(|m| match m.get(&id) {
            Some(&(kept, drawn)) if drawn == now => kept,
            _ => now,
        })
    }

    /// Whether the view is on screen: its group shown, and it the one shown in it.
    pub fn view_shown(&self, v: View) -> bool {
        self.drawn().with(|d| {
            d.group_of(v).is_some_and(|g| {
                !self.hidden(g) && matches!(d.find(g), Some(Node::Tabs { active, .. }) if *active == v)
            })
        })
    }

    /// The view on screen: its group shown, it shown in it. The dock and the hidden groups are set only when they
    /// change, so what reads them is not told of nothing.
    pub fn reveal(&self, v: View) {
        if !self.available(v) {
            return;
        }
        let next = self.dock.with_untracked(|d| d.shown(v));
        if self.dock.with_untracked(|d| *d != next) {
            self.dock.set(next);
        }
        if let Some(g) = self.dock.with_untracked(|d| d.group_of(v)) {
            self.unhide(g);
        }
    }

    /// An activity bar's click (and a view's key): shown, or its group hidden when it is shown already.
    pub fn toggle_view(&self, v: View) {
        if self.view_shown(v) {
            self.hide_group_of(v);
        } else {
            self.reveal(v);
        }
    }

    fn hide_group_of(&self, v: View) {
        if let Some(g) = self.dock.with_untracked(|d| d.group_of(v)) {
            self.hidden.update(|h| {
                h.insert(g);
            });
        }
    }

    /// Ctrl+B, Ctrl+Alt+B, Ctrl+J: the group holding the Explorer, the Agent, the Terminal hidden or shown (one
    /// hidden for want of room is shown, and the layout kept is as it was).
    pub fn toggle_group_of(&self, v: View) {
        let Some(g) = self.dock.with_untracked(|d| d.group_of(v)) else { return };
        if self.hidden(g) {
            self.unhide(g);
        } else {
            self.hidden.update(|h| {
                h.insert(g);
            });
        }
    }

    pub fn group_shown(&self, v: View) -> bool {
        self.drawn().with(|d| d.group_of(v)).is_some_and(|g| !self.hidden(g))
    }

    pub fn dock_view(&self, v: View, target: u32, side: Side) {
        let next = self.dock.with_untracked(|d| d.docked(v, target, side));
        if self.dock.with_untracked(|d| *d != next) {
            self.dock.set(next);
        }
        self.reveal(v);
        // Docked from a window of its own: the window goes.
        if let Some(w) = WINDOWS.with(|w| w.borrow_mut().remove(&v)) {
            close_float(*self, v, w);
        }
    }

    /// The view in a window of its own, as Visual Studio floats a tool window.
    pub fn float(&self, v: View) {
        self.dock.update(|d| *d = d.floated(v));
        open_window(*self, v);
    }

    /// The floating views' windows opened (after the layout is read back).
    pub fn open_floating(&self) {
        for v in self.drawn().with_untracked(|d| d.floating.clone()) {
            open_window(*self, v);
        }
    }

    /// Reset View Locations: the mode's first layout (Workflow's or Coding's), as a layout of its own is put in
    /// place: nothing hidden, every part at its first size, no view floating. Zen mode is left first (else the
    /// groups it gives back would be the old layout's), and the editor is one group again, side by side (its tabs
    /// stay; the groups are both modes').
    pub fn reset_dock(&self) {
        if crate::layout_commands::in_zen(*self) {
            crate::layout_commands::toggle_zen(*self);
        }
        self.restore_layout(&serde_json::Value::Null);
        crate::editor::groups::change(*self, |m, order| {
            if m.groups.len() > 1 {
                m.join_all(order);
            }
            m.orient(false);
        });
    }

    /// Whether the window's content is drawn: the centre part (the chat in Workflow mode) shown, or the editor's area
    /// with a tab. Zen mode, a layout kept with the chat hidden, and an editor with no tab could leave neither: the
    /// window then drew nothing (and in Zen mode, no bar either), so no switch of mode may leave it so
    /// ([`Ui::keep_content_shown`]).
    pub fn content_shown(&self) -> bool {
        let d = self.drawn().get_untracked();
        let editor = !self.hidden.with_untracked(|h| h.contains(&EDITOR)) && !self.editor_idle();
        let centre = d.centre != EDITOR && d.find(d.centre).is_some() && !self.hidden(d.centre);
        editor || centre
    }

    /// After a switch of mode put a layout in place: the content shown at least (the centre group given back, else
    /// the editor's area), and the layout the mode starts with when the layout kept has no part to show. Run once
    /// per switch, not as a window is drawn.
    pub fn keep_content_shown(&self) {
        if !self.content_shown() {
            let (centre, has) = self.dock.with_untracked(|d| (d.centre, d.find(d.centre).is_some()));
            self.unhide(if has { centre } else { EDITOR });
        }
        if !self.content_shown() || !self.drawn().with_untracked(|d| drawn(*self, &d.root)()) {
            self.reset_dock();
        }
    }

    /// The keys given to a part of the dock (a group, or `EDITOR`), shown first if it is hidden: to the first view
    /// in it that takes them (a group's under its title; the editor's group with the keys), once it is drawn. It is
    /// then the part F6 goes on from, though nothing in it takes them. The parts are in the main window: asked from
    /// another (F6 in a floating view's), that window is brought to the front.
    pub fn focus_part(&self, part: u32) {
        AIMED.with(|a| a.set(Some(part)));
        crate::layout_commands::focus_main_window();
        if part != EDITOR {
            self.unhide(part);
        }
        if part == EDITOR && self.active.with_untracked(Option::is_some) {
            crate::editor::groups::give_keys_back(*self);
            return;
        }
        let to = if part == EDITOR {
            PARTS.with(|p| p.borrow().get(&EDITOR).copied())
        } else {
            BODIES.with(|b| b.borrow().get(&part).copied())
        };
        if let Some(to) = to {
            to.request_focus_within();
        }
    }

    /// F6 (`back`: Shift+F6): the keys to the next part shown, in the tree's order, around its end: from the part
    /// that has them, else the one last given them, else the editor.
    pub fn focus_next_part(&self, back: bool) {
        let order = self.drawn().with_untracked(|d| part_order(d, &|g| !self.hidden(g)));
        if let Some(next) = next_part(&order, self.part_with_keys(), back) {
            self.focus_part(next);
        }
    }

    /// A press in the window at `at`: the part shown there is the one F6 goes on from while the keys are in no view
    /// (a press where nothing takes them, as on an editor with no file).
    pub fn pressed_at(&self, at: Point) {
        let order = self.drawn().with_untracked(|d| part_order(d, &|g| !self.hidden(g)));
        if let Some(part) = part_at(&order, &rect_of, at) {
            AIMED.with(|a| a.set(Some(part)));
        }
    }

    /// The part of the dock the keys are in now (the one whose view has them), else the one last given them or
    /// pressed in.
    pub fn part_with_keys(&self) -> Option<u32> {
        let holding = floem::action::focused_view().and_then(|mut v| {
            let parts: HashMap<ViewId, u32> =
                PARTS.with(|p| p.borrow().iter().filter(|(id, _)| **id != ROOT).map(|(id, v)| (*v, *id)).collect());
            loop {
                if let Some(id) = parts.get(&v) {
                    return Some(*id);
                }
                v = v.parent()?;
            }
        });
        holding.or_else(|| AIMED.with(Cell::get))
    }

    /// Increase/Decrease Current View Size: the part with the keys made `by` px bigger (or smaller), as a sash
    /// would make it, never under its least (so a group is not closed by it). The part that takes the room (the
    /// editor's) grows by the one beside it giving it the room; one alone in its split, by its split.
    pub fn resize_part(&self, part: u32, by: f64) {
        let d = self.drawn().get_untracked();
        let mut part = part;
        let mut by = by;
        loop {
            let Some((Node::Split { id: split, dir, kids }, at)) = crate::layout_commands::parent_of(&d.root, part)
            else {
                return;
            };
            let flex = flex_of(*self, kids);
            let shown: Vec<bool> = kids.iter().map(|k| drawn(*self, k)()).collect();
            let target = if at != flex {
                Some(at)
            } else {
                // The nearest shown beside it, after it first.
                let after = (at + 1..kids.len()).find(|j| shown[*j]);
                let before = (0..at).rev().find(|j| shown[*j]);
                after.or(before)
            };
            let Some(target) = target else {
                part = *split;
                continue;
            };
            if target != at {
                by = -by;
            }
            let resized = kids[target].id();
            let others: f64 = kids
                .iter()
                .enumerate()
                .filter(|(j, k)| *j != flex && *j != target && shown[*j] && k.id() != resized)
                .map(|(_, k)| self.size(k.id()).get_untracked())
                .sum();
            let want = (self.size(resized).get_untracked() + by).max(least(*dir));
            resize(*self, *split, resized, *dir, kids[flex].has_editor(), others, want);
            return;
        }
    }

    /// The floating views' windows closed (their views stay floating in the dock).
    pub fn close_floating(&self) {
        for (v, w) in WINDOWS.with(|w| std::mem::take(&mut *w.borrow_mut())) {
            close_float(*self, v, w);
        }
    }
}

/// A floating view's window's first size.
const FLOAT_SIZE: (f64, f64) = (460.0, 620.0);
/// The most windows whose places are kept, and the sizes a kept place may have.
const MOST_PLACES: usize = 64;
const PLACE_SIZES: (f64, f64) = (120.0, 10_000.0);

/// Where one of the app's own windows was last: its frame's top left on the screen, in logical px (none: the system
/// places it), and the size of what is inside the frame, as the window is opened again with them. The frame's on
/// every system: what `position_on_screen_including_frame` and a move read, and where Floem puts a window's frame
/// (on macOS too). Only a window shown as it is (not minimized, not maximized) is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPlace {
    pub at: Option<Point>,
    pub size: floem::kurbo::Size,
}

/// The places of the app's own windows, by a name of each (`float.<view>` for a floating view's): kept with the
/// look shared by both modes (`windows`), and set only when one changes. That look is the folder's: a window whose
/// place is not the folder's (T1's PET) needs a home of the user's for its key, behind the same calls.
#[derive(Clone, Copy)]
struct Places {
    at: RwSignal<HashMap<String, WindowPlace>>,
}

impl crate::ext::State for Places {
    fn new(ui: Ui) -> Places {
        Places { at: ui.scope.create_rw_signal(HashMap::new()) }
    }
}

/// The name a floating view's window's place is kept by.
fn float_key(v: View) -> String {
    format!("float.{}", v.id())
}

/// Where the window named `key` was last, if it was kept.
pub fn window_place(ui: Ui, key: &str) -> Option<WindowPlace> {
    ui.state::<Places>().at.with_untracked(|m| m.get(key).copied())
}

/// The window named `key` (made `size` big at first) is now there, or now so big. A size under a window's least
/// is not its own (Windows tells a minimized window's as 0 x 0) and is not kept.
pub fn window_moved(ui: Ui, key: &str, at: Option<Point>, size: Option<floem::kurbo::Size>, first: (f64, f64)) {
    if size.is_some_and(|s| s.width < PLACE_SIZES.0 || s.height < PLACE_SIZES.0) {
        return;
    }
    let places = ui.state::<Places>().at;
    let was = places.with_untracked(|m| m.get(key).copied());
    let base = was.unwrap_or(WindowPlace { at: None, size: first.into() });
    let next = WindowPlace { at: at.or(base.at), size: size.unwrap_or(base.size) };
    if was != Some(next) && (was.is_some() || places.with_untracked(HashMap::len) < MOST_PLACES) {
        places.update(|m| {
            m.insert(key.to_string(), next);
        });
    }
}

/// Where a window is on the screen now, as the system says: its frame's top left (none where the system does not
/// say: Wayland) and its inside's size. A move is not told by every system (X11 with no window manager, Wayland),
/// so what the look keeps is read from the windows open then too. None while it is minimized or maximized: where
/// it is then (Windows: -32000, -32000 and 0 x 0) is not where it goes back to.
fn live_place(w: floem::window::WindowId) -> Option<WindowPlace> {
    use floem::WindowIdExt;
    #[cfg(test)]
    if let Some(p) = tests::LIVE.with(|l| l.borrow().get(&w).copied()) {
        return Some(p);
    }
    if !as_it_is(w) {
        return None;
    }
    let size = w.bounds_of_content_on_screen()?.size();
    Some(WindowPlace { at: w.position_on_screen_including_frame(), size })
}

/// The window shown as it is: not minimized, not maximized (what is kept of it is only told then).
fn as_it_is(w: floem::window::WindowId) -> bool {
    use floem::WindowIdExt;
    !w.is_minimized() && !w.is_maximized()
}

/// How much of a window's top (where it is held to be moved) must be on a screen for it to be put back there.
const GRIP: (f64, f64) = (100.0, 20.0);
/// How tall that top is taken to be.
const TOP: f64 = 30.0;

/// Where a kept place puts its window again: its frame's top left, while enough of the window's top is on one of
/// the screens connected now (`screens`); else none, and the system places it (a screen unplugged since, a place
/// kept wrong).
fn on_screen(p: WindowPlace, screens: &[Rect]) -> Option<Point> {
    let at = p.at?;
    let top = Rect::new(at.x, at.y, at.x + p.size.width, at.y + TOP);
    let need = (GRIP.0.min(p.size.width), GRIP.1);
    screens
        .iter()
        .any(|s| {
            let on = s.intersect(top);
            on.width() >= need.0 && on.height() >= need.1
        })
        .then_some(at)
}

/// The screens connected now, as the main window is told them (none before it is open).
fn screens() -> Vec<Rect> {
    use floem::WindowIdExt;
    crate::layout_commands::window().map(|w| w.all_monitor_bounds()).unwrap_or_default()
}

/// `now` over what was kept of a window: where the system does not say where it is, where it was is kept.
fn over(kept: Option<WindowPlace>, now: WindowPlace) -> WindowPlace {
    WindowPlace { at: now.at.or(kept.and_then(|k| k.at)), size: now.size }
}

/// A floating view's window closed, its place kept first.
fn close_float(ui: Ui, v: View, w: floem::window::WindowId) {
    if let Some(now) = live_place(w) {
        let key = float_key(v);
        window_moved(ui, &key, now.at, Some(now.size), FLOAT_SIZE);
    }
    floem::close_window(w);
}

/// What the look keeps change of: told when a window is moved or resized.
pub fn track_places(ui: Ui) {
    ui.state::<Places>().at.track();
}

/// The windows' places as the look keeps them.
pub fn kept_places(ui: Ui) -> serde_json::Value {
    let mut all = ui.state::<Places>().at.get_untracked();
    // The floating windows open now where they are now.
    for (v, w) in WINDOWS.with(|w| w.borrow().iter().map(|(v, w)| (*v, *w)).collect::<Vec<_>>()) {
        if let Some(now) = live_place(w) {
            let key = float_key(v);
            let place = over(all.get(&key).copied(), now);
            all.insert(key, place);
        }
    }
    let mut keys: Vec<(String, WindowPlace)> = all.into_iter().collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    keys.into_iter()
        .map(|(k, p)| {
            let mut o = serde_json::json!({"width": p.size.width, "height": p.size.height});
            if let Some(at) = p.at {
                o["x"] = at.x.into();
                o["y"] = at.y.into();
            }
            (k, o)
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The windows' places read back from what the look kept (`kept_places`): a size out of bounds is brought into
/// them, a place that is not numbers is left out (the system places that window).
pub fn restore_places(ui: Ui, v: &serde_json::Value) {
    let num = |x: &serde_json::Value| x.as_f64().filter(|x| x.is_finite());
    let read: HashMap<String, WindowPlace> = v
        .as_object()
        .into_iter()
        .flatten()
        .take(MOST_PLACES)
        .filter_map(|(k, p)| {
            let (w, h) = (num(&p["width"])?, num(&p["height"])?);
            let (least, most) = PLACE_SIZES;
            let at = match (num(&p["x"]), num(&p["y"])) {
                (Some(x), Some(y)) if x.abs() < 1e6 && y.abs() < 1e6 => Some(Point::new(x, y)),
                _ => None,
            };
            Some((k.clone(), WindowPlace { at, size: (w.clamp(least, most), h.clamp(least, most)).into() }))
        })
        .collect();
    let places = ui.state::<Places>().at;
    if places.with_untracked(|m| *m != read) {
        places.set(read);
    }
}

/// Where Move View may put a view: into a group of the dock (its tabs), in a group of its own beside the editor,
/// or in a window of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dest {
    Into(u32),
    Beside(Side),
    Float,
}

impl Dest {
    fn id(self) -> String {
        match self {
            Dest::Into(g) => format!("into:{g}"),
            Dest::Beside(Side::Left) => "left".into(),
            Dest::Beside(Side::Right) => "right".into(),
            Dest::Beside(_) => "below".into(),
            Dest::Float => "float".into(),
        }
    }

    fn of(id: &str) -> Option<Dest> {
        Some(match id {
            "left" => Dest::Beside(Side::Left),
            "right" => Dest::Beside(Side::Right),
            "below" => Dest::Beside(Side::Bottom),
            "float" => Dest::Float,
            _ => Dest::Into(id.strip_prefix("into:")?.parse().ok()?),
        })
    }
}

/// A group of the dock by what it is to the person: the side bars and the panel by their names, another by the
/// views it holds.
fn group_name(d: &Dock, g: u32) -> String {
    use crate::dock::Home;
    if d.side_bar() == Some(g) {
        return "Primary Side Bar".into();
    }
    if d.home_group(Home::Panel) == Some(g) {
        return "Panel".into();
    }
    if d.home_group(Home::Secondary) == Some(g) {
        return "Secondary Side Bar".into();
    }
    match d.find(g) {
        Some(Node::Tabs { views, .. }) => views.iter().map(|v| v.title()).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

/// Where a view is now, as Move View says it.
fn where_now(d: &Dock, v: View) -> String {
    match d.group_of(v) {
        Some(g) => group_name(d, g),
        None if d.floating.contains(&v) => "Floating".into(),
        None => String::new(),
    }
}

/// Where Move View offers to put `v`: every other group of the dock (its tabs), a group of its own left of, right
/// of or below the editor, and a window of its own unless it is in one; with what each is called.
pub fn destinations(d: &Dock, v: View) -> Vec<(Dest, String)> {
    let mut groups = Vec::new();
    d.root.groups(&mut groups);
    let own = d.group_of(v);
    let mut out: Vec<(Dest, String)> =
        groups.into_iter().filter(|g| Some(*g) != own).map(|g| (Dest::Into(g), group_name(d, g))).collect();
    out.push((Dest::Beside(Side::Left), "New Group Left of the Editor".into()));
    out.push((Dest::Beside(Side::Right), "New Group Right of the Editor".into()));
    out.push((Dest::Beside(Side::Bottom), "New Group Below the Editor".into()));
    if !d.floating.contains(&v) {
        out.push((Dest::Float, "New Window".into()));
    }
    out
}

impl Ui {
    /// The view put where Move View was told, through the dock's own moves.
    pub fn move_view(&self, v: View, to: Dest) {
        match to {
            Dest::Into(g) => self.dock_view(v, g, Side::Center),
            Dest::Beside(side) => self.dock_view(v, EDITOR, side),
            Dest::Float => self.float(v),
        }
    }
}

/// View: Move View, as VS Code's: a view chosen (each with where it is now), then where it goes.
pub fn move_view_pick(ui: Ui) {
    use crate::widgets::quick;
    let d = ui.drawn().get_untracked();
    let items: Vec<quick::Item> = crate::layout::VIEWS
        .into_iter()
        .filter(|v| ui.available(*v) && (d.group_of(*v).is_some() || d.floating.contains(v)))
        .map(|v| quick::item(v.id(), v.title()).description(&where_now(&d, v)).icon(v.icon()))
        .collect();
    quick::pick("Move View").placeholder("Select a view to move").items(items).open(ui, move |item| {
        let Some(v) = item.and_then(|i| View::from_id(&i.id)) else { return };
        let d = ui.drawn().get_untracked();
        let items = destinations(&d, v).into_iter().map(|(to, name)| quick::item(&to.id(), &name)).collect();
        quick::pick(&format!("Move {}", v.title())).placeholder("Select a destination for the view").items(items).open(
            ui,
            move |item| {
                if let Some(to) = item.and_then(|i| Dest::of(&i.id)) {
                    ui.move_view(v, to);
                }
            },
        );
    });
}

/// The parts F6 goes through: the editor and each group shown, in the tree's order (left to right, top to bottom).
pub fn part_order(d: &Dock, shown: &dyn Fn(u32) -> bool) -> Vec<u32> {
    fn walk(n: &Node, shown: &dyn Fn(u32) -> bool, out: &mut Vec<u32>) {
        match n {
            Node::Editor => out.push(EDITOR),
            Node::Tabs { id, .. } => {
                if shown(*id) {
                    out.push(*id);
                }
            }
            Node::Split { kids, .. } => kids.iter().for_each(|k| walk(k, shown, out)),
        }
    }
    let mut out = Vec::new();
    walk(&d.root, shown, &mut out);
    out
}

/// The part of `order` whose box (as `rect` has them) holds the point `at`.
fn part_at(order: &[u32], rect: &dyn Fn(u32) -> Option<Rect>, at: Point) -> Option<u32> {
    order.iter().copied().find(|id| rect(*id).is_some_and(|r| r.contains(at)))
}

/// The part after `from` in `order` (`back`: before it), around the ends; from none, or from one not shown, the
/// editor (else the first).
pub fn next_part(order: &[u32], from: Option<u32>, back: bool) -> Option<u32> {
    let n = order.len();
    match from.and_then(|f| order.iter().position(|p| *p == f)) {
        Some(at) if back => Some(order[(at + n - 1) % n]),
        Some(at) => Some(order[(at + 1) % n]),
        None => order.iter().copied().find(|p| *p == EDITOR).or(order.first().copied()),
    }
}

/// The dock area: the tree, drawn again only when its shape changes (a view docked), not when a tab is chosen or
/// a part resized or hidden.
pub fn tree(ui: Ui, send: Send) -> impl IntoView {
    let drawn = ui.drawn();
    // The centre with it: the part that takes the room is chosen as the tree is drawn.
    let shape = create_memo(move |_| drawn.with(|d| format!("{} C{}", shape_of(&d.root), d.centre)));
    let area = dyn_container(
        move || shape.get(),
        move |_| {
            let root = drawn.get_untracked().root;
            node_view(ui, send.clone(), root, Place::Whole).into_any()
        },
    )
    // Beside the activity bar: what is left of the window's width, however wide its parts' contents would be
    // (two editor groups of long lines pushed the Agent view out of the window).
    .style(|s| s.size_full().min_width(0.0).min_height(0.0));
    let id = area.id();
    keep(ROOT, id);
    area
}

/// The tree's shape: its parts and their views, not which view each shows.
fn shape_of(n: &Node) -> String {
    match n {
        Node::Editor => "E".into(),
        Node::Tabs { id, views, .. } => {
            format!("T{id}[{}]", views.iter().map(|v| v.id()).collect::<Vec<_>>().join(","))
        }
        Node::Split { id, dir, kids } => {
            format!("S{id}{:?}({})", dir, kids.iter().map(shape_of).collect::<Vec<_>>().join(" "))
        }
    }
}

/// Whether a part is drawn: a group not hidden, a split with any part drawn, the editor's area unless it was hidden
/// (it keeps its tabs and what is not saved; a file opened shows it again).
fn drawn(ui: Ui, n: &Node) -> impl Fn() -> bool + Clone + 'static {
    let mut groups = Vec::new();
    n.groups(&mut groups);
    let editor = n.has_editor();
    move || {
        (editor && !ui.hidden.with(|h| h.contains(&EDITOR)) && !ui.editor_idle())
            || groups.iter().any(|g| !ui.hidden(*g))
    }
}

/// The part of a split that takes the room the others leave: the one holding the centre (the editor's area, or a
/// group moved there), else the last.
fn flex_of(ui: Ui, kids: &[Node]) -> usize {
    let centre = ui.drawn().with_untracked(|d| d.centre);
    kids.iter().position(|k| k.contains(centre)).unwrap_or(kids.len().saturating_sub(1))
}

/// Where a part is against the part that takes the room (the editor's side): before it or after it, across or down;
/// it gives the part's border side and its look (a panel's under or over the editor, a side bar's beside it).
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Before(Dir),
    After(Dir),
    Whole,
}

fn node_view(ui: Ui, send: Send, n: Node, place: Place) -> impl IntoView {
    match n {
        Node::Editor => {
            let v = container(crate::editor::view(ui)).style(|s| s.size_full().min_width(0.0).min_height(0.0));
            keep(EDITOR, v.id());
            v.into_any()
        }
        Node::Tabs { id, .. } => group_view(ui, send, id, place).into_any(),
        Node::Split { id, dir, kids } => split_view(ui, send, id, dir, kids).into_any(),
    }
}

fn split_view(ui: Ui, send: Send, id: u32, dir: Dir, kids: Vec<Node>) -> impl IntoView {
    let t = ui.colors;
    // The part that takes the room left: the one holding the centre, else the last.
    let flex = flex_of(ui, &kids);
    let flex_has_editor = kids.get(flex).is_some_and(Node::has_editor);
    let shown: Vec<_> = kids.iter().map(|k| drawn(ui, k)).collect();
    let ids: Vec<u32> = kids.iter().map(Node::id).collect();
    let mut parts = Vec::new();
    for (i, k) in kids.into_iter().enumerate() {
        if i > 0 {
            // The sash resizes the part on the editor's far side of it.
            let (part, sign) = if i <= flex { (i - 1, 1.0) } else { (i, -1.0) };
            let (before, here) = (shown[..i].to_vec(), shown[i].clone());
            let size = ui.size(ids[part]);
            let resized = ids[part];
            let shown_all = shown.clone();
            let ids_all = ids.clone();
            let s = crate::widgets::sash(t, dir == Dir::Row, sign, size, move |want| {
                let others: f64 = ids_all
                    .iter()
                    .enumerate()
                    .filter(|(j, x)| *j != flex && **x != resized && shown_all[*j]())
                    .map(|(_, x)| ui.size(*x).get_untracked())
                    .sum();
                resize(ui, id, resized, dir, flex_has_editor, others, want);
            })
            .style(move |s| s.apply_if(!(here() && before.iter().any(|b| b())), |s| s.hide()));
            parts.push(s.into_any());
        }
        let here = shown[i].clone();
        let size = (i != flex).then(|| ui.size(ids[i]));
        let place = if i < flex { Place::Before(dir) } else { Place::After(dir) };
        // With the part that takes the room hidden (the editor's area hidden), the nearest shown after it takes
        // the room, else the nearest before it: no room is kept empty.
        let all = shown.clone();
        let takes = move || {
            if all[flex]() {
                return false;
            }
            let after = (flex + 1..all.len()).find(|j| all[*j]());
            after.or_else(|| (0..flex).rev().find(|j| all[*j]())) == Some(i)
        };
        let part = container(node_view(ui, send.clone(), k, place)).style(move |s| {
            let s = s.apply_if(!here(), |s| s.hide()).min_width(0.0).min_height(0.0);
            match (size, dir) {
                (None, _) => s.flex_grow(1.0_f32).flex_basis(0.0).size_full(),
                (Some(_), _) if takes() => s.flex_grow(1.0_f32).flex_basis(0.0).size_full(),
                (Some(z), Dir::Row) => s.width(z.get()).height_full().flex_shrink(0.0_f32),
                (Some(z), Dir::Column) => s.height(z.get()).width_full().flex_shrink(0.0_f32),
            }
        });
        parts.push(part.into_any());
    }
    let view = match dir {
        Dir::Row => h_stack_from_iter(parts).into_any(),
        Dir::Column => v_stack_from_iter(parts).into_any(),
    }
    .style(|s| s.size_full());
    keep(id, view.id());
    view
}

/// A part resized by its sash: at least its least (under half of it, a group closes, as VS Code snaps), at most
/// what its split has after the others and the editor's least; a double-click gives it its first size.
fn resize(ui: Ui, split: u32, part: u32, dir: Dir, editor: bool, others: f64, want: f64) {
    let size = ui.size(part);
    if want.is_nan() {
        let first = dock::FIRST_SIZES.iter().find(|(i, _)| *i == part).map(|(_, s)| *s).unwrap_or(dock::NEW_SIZE);
        size.set(first);
        return;
    }
    let is_group = ui.drawn().with_untracked(|d| matches!(d.find(part), Some(Node::Tabs { .. })));
    if want < least(dir) / 2.0 && is_group {
        ui.hidden.update(|h| {
            h.insert(part);
        });
        return;
    }
    let extent = rect_of(split).map(|r| if dir == Dir::Row { r.width() } else { r.height() }).unwrap_or(f64::MAX);
    let room = if editor { editor_least(dir) } else { least(dir) };
    let most = (extent - others - room - 4.0).max(least(dir));
    size.set(want.clamp(least(dir), most));
}

/// The parts fitted to their splits once the window has laid them out (a moment later, on its next turn): after
/// the window is resized, a layout is put in place, or a group is hidden or shown. In a split with too little room
/// for its parts even at their least, the secondary side bar, then the panel, then the side bar are hidden for want
/// of room ([`narrowed`]); a part that is a split of its own goes with the latest of the homes in it. Then in each
/// split the parts beside the one that takes the room give it back, the last first, down to their least. Neither is
/// in the layout kept: the parts come back, at the sizes they had, once there is the room. Hidden or given back,
/// the parts are laid out anew and fitted again, as many times at most as the tree is deep and one more.
pub fn fit_soon(ui: Ui) {
    soon(ui, passes(ui));
}

/// [`fit_soon`] after a layout is put in place: what was drawn smaller or shown as asked is of the one before.
pub fn fit_anew(ui: Ui) {
    let st = ui.state::<Narrowed>();
    st.squeezed.set(HashMap::new());
    st.asked.set(None);
    fit_soon(ui);
}

/// The passes one trigger may chain: one for each depth of the tree (the parts hidden in a split change the boxes
/// of the splits in it), and one to fit them.
fn passes(ui: Ui) -> usize {
    fn depth(n: &Node) -> usize {
        match n {
            Node::Split { kids, .. } => 1 + kids.iter().map(depth).max().unwrap_or(0),
            _ => 0,
        }
    }
    ui.drawn().with_untracked(|d| depth(&d.root)) + 1
}

fn soon(ui: Ui, left: usize) {
    let pending = ui.state::<Narrowed>().pending;
    if let Some(was) = pending.get_untracked() {
        if left > was {
            pending.set(Some(left));
        }
        return;
    }
    pending.set(Some(left));
    floem::action::exec_after(std::time::Duration::ZERO, move |_| {
        let left = pending.get_untracked().unwrap_or(0);
        pending.set(None);
        fit_chain(ui, &|id| rect_of(id).filter(|r| r.area() > 0.0), left, &|left| soon(ui, left));
    });
}

/// One pass of [`fit_soon`]; when it hid parts or gave them back, `again` with the passes left, if any.
fn fit_chain(ui: Ui, rect: &dyn Fn(u32) -> Option<Rect>, left: usize, again: &dyn Fn(usize)) {
    if !fit_in(ui, rect) && left > 0 {
        again(left - 1);
    }
}

/// A pass with the parts' boxes as `rect` has them: false when the groups hidden for want of room changed (the
/// parts are then not resized, their boxes being the old ones), true when they were fitted.
fn fit_in(ui: Ui, rect: &dyn Fn(u32) -> Option<Rect>) -> bool {
    let st = ui.state::<Narrowed>();
    // The group shown as asked is so until the person hides it.
    if let Some(g) = st.asked.get_untracked()
        && ui.hidden.with_untracked(|h| h.contains(&g))
    {
        st.asked.set(None);
    }
    let asked = st.asked.get_untracked();
    let d = ui.drawn().get_untracked();
    // Whose turn it is to be hidden: the secondary side bar's, the panel's, the side bar's (a group holding two
    // homes' views has the later turn); the group shown as asked has none.
    let turns: Vec<u32> = [dock::Home::Secondary, dock::Home::Panel, dock::Home::Side]
        .into_iter()
        .filter_map(|h| d.home_group(h))
        .collect();
    let mut out = HashSet::new();
    walk_narrow(ui, &d.root, rect, &Turns { turns: &turns, asked }, &mut out);
    if st.groups.with_untracked(|n| *n != out) {
        st.groups.set(out);
        return false;
    }
    walk_fit(ui, &d.root, rect);
    true
}

/// Whether a part is shown as the layout kept has it: a group the person did not hide, a split with one, the editor.
fn kept_shown(ui: Ui, n: &Node) -> bool {
    let mut groups = Vec::new();
    n.groups(&mut groups);
    let editor = n.has_editor()
        && ui.hidden.with_untracked(|h| !h.contains(&EDITOR))
        && !floem::reactive::untrack(|| ui.editor_idle());
    editor || ui.hidden.with_untracked(|h| groups.iter().any(|g| !h.contains(g)))
}

/// The groups whose turn it is to be hidden for want of room, first to last, and the one shown as asked.
struct Turns<'a> {
    turns: &'a [u32],
    asked: Option<u32>,
}

impl Turns<'_> {
    /// A part's turn: a group's own, a split's the latest of its groups'; none for one holding the group asked.
    fn of(&self, n: &Node) -> Option<usize> {
        let mut groups = Vec::new();
        n.groups(&mut groups);
        if groups.iter().any(|g| Some(*g) == self.asked) {
            return None;
        }
        groups.iter().filter_map(|g| self.turns.iter().rposition(|t| t == g)).max()
    }
}

/// The groups hidden for want of room in `n` and the splits in it, by [`narrowed`] from the layout kept (so one
/// hidden comes back once there is room again).
fn walk_narrow(ui: Ui, n: &Node, rect: &dyn Fn(u32) -> Option<Rect>, turns: &Turns, out: &mut HashSet<u32>) {
    let Node::Split { id, dir, kids } = n else { return };
    let flex = flex_of(ui, kids);
    let room = if kids[flex].has_editor() { editor_least(*dir) } else { centre_least(*dir) };
    let fixed: Vec<&Node> =
        kids.iter().enumerate().filter(|(i, k)| *i != flex && kept_shown(ui, k)).map(|(_, k)| k).collect();
    let mut gone = Vec::new();
    let mut gone_groups = Vec::new();
    // Room is kept only for a part that takes it and is shown: with it hidden, the parts beside it would be hidden
    // for nothing, and the split then not drawn at all.
    if kept_shown(ui, &kids[flex])
        && let Some(r) = rect(*id)
    {
        let extent = if *dir == Dir::Row { r.width() } else { r.height() };
        let sizes: Vec<f64> = fixed.iter().map(|k| ui.kept_size(k.id())).collect();
        let order: Vec<Option<usize>> = fixed.iter().map(|k| turns.of(k)).collect();
        for (k, hide) in fixed.iter().zip(narrowed(&sizes, &order, room, extent, least(*dir))) {
            if hide {
                k.groups(&mut gone_groups);
                gone.push(k.id());
            }
        }
    }
    for k in kids {
        if kept_shown(ui, k) && !gone.contains(&k.id()) {
            walk_narrow(ui, k, rect, turns, out);
        }
    }
    out.extend(gone_groups);
}

/// In each split, the parts beside the one that takes the room give it back, the last first, down to their least:
/// drawn smaller, their kept sizes remembered ([`Narrowed::squeezed`]) and given back once there is the room.
fn walk_fit(ui: Ui, n: &Node, rect: &dyn Fn(u32) -> Option<Rect>) {
    let Node::Split { id, dir, kids } = n else { return };
    let flex = flex_of(ui, kids);
    // No room is kept for a part that takes it and is not drawn: the others are not made smaller for nothing.
    let room = match &kids[flex] {
        k if !drawn(ui, k)() => 0.0,
        k if k.has_editor() => editor_least(*dir),
        _ => centre_least(*dir),
    };
    if let Some(r) = rect(*id) {
        let extent = if *dir == Dir::Row { r.width() } else { r.height() };
        let drawn_fixed: Vec<u32> =
            kids.iter().enumerate().filter(|(i, k)| *i != flex && drawn(ui, k)()).map(|(_, k)| k.id()).collect();
        let kept: Vec<f64> = drawn_fixed.iter().map(|k| ui.kept_size(*k)).collect();
        let squeezed = ui.state::<Narrowed>().squeezed;
        for ((k, kept), to) in drawn_fixed.iter().zip(&kept).zip(given_back(&kept, room, extent, least(*dir))) {
            let entry = (to < *kept).then_some((*kept, to));
            if squeezed.with_untracked(|m| m.get(k).copied() != entry) {
                squeezed.update(|m| match entry {
                    Some(e) => {
                        m.insert(*k, e);
                    }
                    None => {
                        m.remove(k);
                    }
                });
            }
            if ui.size(*k).get_untracked() != to {
                ui.size(*k).set(to);
            }
        }
    }
    kids.iter().for_each(|k| walk_fit(ui, k, rect));
}

/// Which of a split's parts beside the one that takes the room (at `sizes`) are hidden for want of room, the split
/// `extent` long and `room` kept for that one. None while they fit at their least: they give back what is lacking
/// ([`given_back`]). Below that, those with a turn (`turns`: the secondary side bar's first, then the panel's,
/// then the side bar's) are hidden in it until the others fit as they are, so none is made smaller to fit.
fn narrowed(sizes: &[f64], turns: &[Option<usize>], room: f64, extent: f64, least: f64) -> Vec<bool> {
    let mut out = vec![false; sizes.len()];
    if least * sizes.len() as f64 + room <= extent {
        return out;
    }
    let mut by_turn: Vec<usize> = (0..sizes.len()).filter(|i| turns[*i].is_some()).collect();
    by_turn.sort_by_key(|i| turns[*i]);
    let mut over = sizes.iter().sum::<f64>() + room - extent;
    for i in by_turn {
        if over <= 0.0 {
            break;
        }
        out[i] = true;
        over -= sizes[i];
    }
    out
}

/// The sizes of a split's parts beside the one that takes the room, once they give back what the split lacks for
/// them and the room it keeps (`extent` long): the last first, each down to its least.
fn given_back(sizes: &[f64], room: f64, extent: f64, least: f64) -> Vec<f64> {
    let mut over = sizes.iter().sum::<f64>() + room - extent;
    let mut out = sizes.to_vec();
    for s in out.iter_mut().rev() {
        if over <= 0.0 {
            break;
        }
        let to = (*s - over).max(least);
        over -= *s - to;
        *s = to;
    }
    out
}

fn group_view(ui: Ui, send: Send, id: u32, place: Place) -> impl IntoView {
    let t = ui.colors;
    // The group's views and the one it shows, told only when they change: a container built from them is built
    // again then, not at every change of the dock (Floem's dyn_container builds again whenever what it reads is set).
    let drawn = ui.drawn();
    let views = create_memo(move |_| {
        drawn.with(|d| match d.find(id) {
            Some(Node::Tabs { views, active, .. }) => (views.clone(), Some(*active)),
            _ => (Vec::new(), None),
        })
    });
    let shown = create_memo(move |_| views.with(|v| v.1));
    let side_bar = drawn.with_untracked(|d| d.side_bar()) == Some(id);
    // The title's width for its tabs (set only when it changes), and the "…" button that lists the ones that do
    // not fit.
    let room = RwSignal::new(f64::INFINITY);
    let more_id = RwSignal::new(None::<ViewId>);
    let header = dyn_container(
        move || views.get(),
        move |(views, active)| {
            let panel = matches!(place, Place::Before(Dir::Column) | Place::After(Dir::Column));
            if side_bar || (views.len() == 1 && !panel) {
                // A side bar's title (the activity bar switches its views), as VS Code's: the shown view's name.
                let Some(v) = active else { return empty().into_any() };
                let title = label(move || v.title().to_uppercase()).style(move |s| {
                    // Cut with "…" when the view's actions leave too little room, as VS Code's.
                    caps(s)
                        .padding_left(20.0)
                        .height_full()
                        .width_full()
                        .min_width(0.0)
                        .items_center()
                        .text_ellipsis()
                        .color(t.get().side_title)
                });
                handle(ui, v, title, move || {}).into_any()
            } else {
                // The tabs that fit the title's width, the shown one always; the rest under VS Code's "…".
                let widths: Vec<f64> =
                    views.iter().map(|v| crate::widgets::text_width(&v.title().to_uppercase(), 11.0) + 20.0).collect();
                let at = active.and_then(|a| views.iter().position(|v| *v == a)).unwrap_or(0);
                let fit = create_memo(move |_| fitting(&widths, room.get(), at));
                let all = views.clone();
                let more = action(t, "ellipsis", move || {
                    let shown = fit.get_untracked();
                    let items = all
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !shown.contains(i))
                        .map(|(_, v)| {
                            let v = *v;
                            crate::widgets::popup::entry(v.title(), move || ui.reveal(v)).into()
                        })
                        .collect();
                    if let Some(id) = more_id.get_untracked() {
                        crate::widgets::popup::open(ui, crate::widgets::popup::At::under(id), items);
                    }
                });
                let count = views.len();
                let more = more.style(move |s| s.apply_if(fit.with(|f| f.len()) == count, |s| s.hide()));
                more_id.set(Some(more.id()));
                let mut tabs: Vec<floem::AnyView> = views
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let on = active == Some(v);
                        let ground: fn(&crate::colors::Colors) -> Color =
                            if panel { |c| c.panel_bg } else { |c| c.side_bg };
                        let words = label(move || v.title().to_uppercase()).style(caps);
                        let tab = crate::widgets::pressed_by_keys(
                            crate::widgets::pane_tab(t, words, move || on, ground, false).into_view(),
                            move || ui.reveal(v),
                        );
                        handle(ui, v, tab, move || ui.reveal(v))
                            .style(move |s| s.apply_if(!fit.with(|f| f.contains(&i)), |s| s.hide()))
                            .into_any()
                    })
                    .collect();
                tabs.push(more.into_any());
                h_stack_from_iter(tabs).style(|s| s.height_full().items_center()).into_any()
            }
        },
    );
    // The title's actions from the menu, told again when one comes or goes: their `when` reads the parts' state (Source
    // Control's Commit waits for the first status), which a container's build does not watch.
    let title_rows = create_memo(move |_| {
        shown.get().map(|v| {
            crate::menus::rows(ui, crate::menus::Menu::ViewTitle(v))
                .into_iter()
                .filter_map(|row| match row {
                    crate::menus::Row::Entry { icon, command: Some(id), .. } if !icon.is_empty() => Some((icon, id)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    });
    let actions = {
        let send = send.clone();
        dyn_container(
            move || (shown.get(), title_rows.get()),
            move |(active, rows)| {
                let send = send.clone();
                let close = action(t, "close", move || {
                    ui.hidden.update(|h| {
                        h.insert(id);
                    })
                });
                let Some(v) = active else { return empty().into_any() };
                // The view's own actions, the ones other parts put in its title (the menu's items that have an
                // icon), then the cross that hides the group (not in the side bar, where the activity bar does it;
                // the Explorer has none, the terminal always one).
                let mut parts: Vec<floem::AnyView> = v.actions(ui, send.clone()).into_iter().collect();
                for (name, id) in rows.into_iter().flatten() {
                    let send = send.clone();
                    parts.push(
                        action(t, name, move || {
                            crate::commands::run(ui, &send, &id);
                        })
                        .into_any(),
                    );
                }
                if v != View::Files && (v == View::Terminal || !side_bar) {
                    parts.push(close.into_any());
                }
                match parts.len() {
                    0 => empty().into_any(),
                    1 => parts.remove(0),
                    _ => h_stack_from_iter(parts).style(|s| s.gap(2.0)).into_any(),
                }
            },
        )
        .style(|s| s.padding_right(8.0))
    };
    let header = header.on_resize(move |r| {
        if room.get_untracked() != r.width() {
            room.set(r.width());
        }
    });
    let title = h_stack((header.style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).height_full()), actions))
        .style(|s| s.height(35.0).width_full().items_center().selectable(false));
    // The side bar holds the activity bar when it is put at the top (hidden otherwise).
    let top = if side_bar { crate::activity_bar::top(ui, send.clone()).into_any() } else { empty().into_any() };
    let body = dyn_container(
        move || shown.get(),
        move |v| match v {
            Some(v) => v.body(ui, send.clone()),
            None => empty().into_any(),
        },
    )
    .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full());
    BODIES.with(|b| b.borrow_mut().insert(id, body.id()));
    // Its look by where it is: a panel's under or over the editor, a side bar's beside it, its border on the
    // editor's side.
    let view = v_stack((top, title, body)).style(move |s| {
        let c = t.get();
        let s = s.size_full();
        match place {
            Place::After(Dir::Column) => line(s, c.panel_border, 't').background(c.panel_bg),
            Place::Before(Dir::Column) => line(s, c.panel_border, 'b').background(c.panel_bg),
            Place::After(Dir::Row) => line(s, c.side_border, 'l').background(c.side_bg).color(c.side_fg),
            _ => line(s, c.side_border, 'r').background(c.side_bg).color(c.side_fg),
        }
    });
    keep(id, view.id());
    view
}

/// The tabs (by their widths) that fit in `room` beside the "…" button, in their order, the shown one (`active`)
/// always among them in the last place's stead when it would not be.
pub fn fitting(widths: &[f64], room: f64, active: usize) -> Vec<usize> {
    if widths.iter().sum::<f64>() <= room {
        return (0..widths.len()).collect();
    }
    let room = room - 28.0;
    let mut used = 0.0;
    let mut out: Vec<usize> = Vec::new();
    for (i, w) in widths.iter().enumerate() {
        if used + w > room {
            break;
        }
        used += w;
        out.push(i);
    }
    if active < widths.len() && !out.contains(&active) {
        while !out.is_empty() && used + widths[active] > room {
            used -= widths[out.pop().unwrap_or(0)];
        }
        out.push(active);
    }
    out
}

/// A floating view's window: its title with a button that docks it back, and the view, in the theme; closed, the
/// view docks back beside the editor.
fn open_window(ui: Ui, v: View) {
    let Some(send) = SEND.with(|s| s.borrow().clone()) else { return };
    if WINDOWS.with(|w| w.borrow().contains_key(&v)) {
        return;
    }
    // Where it was last, at the size it had.
    let key = float_key(v);
    let place = window_place(ui, &key);
    let mut config = floem::window::WindowConfig::default()
        .title(format!("{} — Code Arena", v.title()))
        .size(place.map_or(FLOAT_SIZE.into(), |p| p.size));
    if let Some(at) = place.and_then(|p| on_screen(p, &screens())) {
        config = config.position(at);
    }
    let config = crate::window_icon::branded(config);
    floem::new_window(
        move |wid| {
            WINDOWS.with(|w| w.borrow_mut().insert(v, wid));
            let t = ui.colors;
            let keys = send.clone();
            let (typed, came, went) = (send.clone(), send.clone(), send.clone());
            let title = h_stack((
                label(move || v.title().to_uppercase())
                    .style(move |s| caps(s).padding_left(20.0).color(t.get().side_title)),
                empty().style(|s| s.flex_grow(1.0_f32)),
                // The view's own actions, as in its title in the dock, then the button that docks it again.
                match v.actions(ui, send.clone()) {
                    Some(a) => a,
                    None => empty().into_any(),
                },
                action(t, "layout-sidebar-right", move || ui.dock_view(v, EDITOR, Side::Right)),
            ))
            .style(|s| s.height(35.0).width_full().items_center().gap(2.0).padding_right(8.0).selectable(false));
            let body =
                v_stack((title, v.body(ui, send).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0))));
            let (moved, resized) = (key.clone(), key.clone());
            crate::widgets::tip::window(ui.colors, body)
                // The workbench's keys work here as in the main window (Ctrl+Shift+P, F6 …).
                .on_event_cont(EventListener::KeyDown, move |e| {
                    if let Event::KeyDown(k) = e {
                        crate::workbench::key_down(ui, &keys, k, true);
                    }
                })
                // Gone back to once the palette opened from here closed: its view has the keys again.
                .on_event_cont(EventListener::WindowGotFocus, move |_| {
                    crate::workbench::give_held_back(ui, Some(wid));
                    crate::notify::used(ui, &came);
                })
                .on_event_cont(EventListener::WindowLostFocus, move |_| crate::notify::behind(ui, &went))
                .on_event_cont(EventListener::KeyUp, move |_| crate::notify::used(ui, &typed))
                .on_event_cont(EventListener::WindowMoved, move |e| {
                    if let Event::WindowMoved(at) = e
                        && as_it_is(wid)
                    {
                        window_moved(ui, &moved, Some(*at), None, FLOAT_SIZE);
                    }
                })
                .on_event_cont(EventListener::WindowResized, move |e| {
                    if let Event::WindowResized(size) = e
                        && as_it_is(wid)
                    {
                        window_moved(ui, &resized, None, Some(*size), FLOAT_SIZE);
                    }
                })
                .on_event_cont(EventListener::WindowClosed, move |_| {
                    // Closed by its frame: back in the tree (unless docked already, which closed it).
                    if WINDOWS.with(|w| w.borrow_mut().remove(&v)).is_some() {
                        ui.dock.update(|d| *d = d.docked(v, EDITOR, Side::Right));
                        ui.reveal(v);
                    }
                })
                .style(move |s| {
                    let c = t.get();
                    s.size_full()
                        .font_family(crate::widgets::UI_FONT.clone())
                        .font_size(13.0)
                        .background(c.side_bg)
                        .color(c.side_fg)
                })
        },
        Some(config),
    );
}

/// What a view is dragged by (its icon, title or tab): a click (no move past 5 px) does `click`; a drag docks it.
pub fn handle<V: IntoView + 'static>(ui: Ui, v: View, view: V, click: impl Fn() + 'static) -> impl IntoView {
    let start = RwSignal::new(None::<Point>);
    let view = view.into_view();
    let id = view.id();
    let at = move |p: Point| {
        let o = id.layout_rect().origin();
        Point::new(o.x + p.x, o.y + p.y)
    };
    view.on_event(EventListener::PointerDown, move |e| {
        if let Event::PointerDown(p) = e
            && p.button.is_primary()
        {
            start.set(Some(at(p.pos)));
            id.request_active();
        }
        EventPropagation::Continue
    })
    .on_event_stop(EventListener::PointerMove, move |e| {
        let (Event::PointerMove(p), Some(from)) = (e, start.get_untracked()) else { return };
        let now = at(p.pos);
        if ui.drag.with_untracked(|d| d.is_none()) {
            if (now - from).hypot() < 5.0 {
                return;
            }
            ui.menu.set(None);
            ui.context.set(None);
        }
        ui.drag.set(Some(aim(ui, v, now)));
    })
    .on_event_stop(EventListener::PointerUp, move |_| {
        let was = start.get_untracked();
        start.set(None);
        match ui.drag.get_untracked() {
            Some(d) => {
                ui.drag.set(None);
                match d.drop {
                    // On the activity bar: among its icons where the line showed.
                    _ if d.bar.is_some() => crate::activity_bar::dropped(ui, d.view, d.bar.and_then(|b| b.0)),
                    Some((target, side)) => ui.dock_view(d.view, target, side),
                    // Released away from every guide, as in Visual Studio: in a window of its own.
                    None if was.is_some_and(|w| (d.at - w).hypot() > 60.0) => ui.float(d.view),
                    None => {}
                }
            }
            None if was.is_some() => click(),
            None => {}
        }
    })
    .on_secondary_click_stop(move |e| {
        crate::activity_bar::open_view_menu(ui, crate::widgets::popup::At::pointer(id, e), v)
    })
}

/// What the pointer is over while a view is dragged: the window's edge guides first, then the part under it and
/// its guide.
fn aim(ui: Ui, v: View, p: Point) -> Drag {
    let mut d = Drag { view: v, at: p, over: None, drop: None, shade: None, bar: None };
    // Over the activity bar: a place among its icons, no guide.
    if let Some(place) = crate::activity_bar::aim(ui, p) {
        d.bar = Some(place);
        return d;
    }
    let Some(area) = rect_of(ROOT) else { return d };
    if let Some(side) = dock::zone(&dock::edge_guides(area), p) {
        d.drop = Some((ROOT, side));
        d.shade = Some(dock::preview(area, side, true));
    }
    let mut parts = vec![EDITOR];
    ui.drawn().with_untracked(|dk| dk.root.groups(&mut parts));
    let under = parts
        .into_iter()
        .filter(|g| *g == EDITOR || !ui.hidden(*g))
        .filter_map(|g| rect_of(g).filter(|r| r.contains(p) && r.area() > 0.0).map(|r| (g, r)))
        .min_by(|a, b| a.1.area().total_cmp(&b.1.area()));
    if let Some((g, r)) = under {
        d.over = Some((g, r));
        if d.drop.is_none()
            && let Some(side) = dock::zone(&dock::guide(r), p)
            && !(side == Side::Center && g == EDITOR)
        {
            d.drop = Some((g, side));
            d.shade = Some(dock::preview(r, side, false));
        }
    }
    d
}

/// While a view is dragged: the shade where it would go, Visual Studio's guides (on the part under the pointer and
/// at the window's edges), and the view's name under the pointer.
pub fn overlay(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let square = move |side: Side, r: Rect, edge: bool| {
        let name = match side {
            Side::Left => "arrow-left",
            Side::Right => "arrow-right",
            Side::Top => "arrow-up",
            Side::Bottom => "arrow-down",
            Side::Center => "window",
        };
        container(icon(name, 16.0)).style(move |s| {
            let c = t.get();
            let lit = ui
                .drag
                .with(|d| d.as_ref().and_then(|d| d.drop).is_some_and(|(g, sd)| sd == side && (g == ROOT) == edge));
            s.position(Position::Absolute)
                .inset_left(r.x0)
                .inset_top(r.y0)
                .width(r.width())
                .height(r.height())
                .items_center()
                .justify_center()
                .border(1.0)
                .border_radius(crate::widgets::look::R_SM)
                .border_color(c.focus)
                .background(if lit { c.focus } else { c.widget })
                .color(if lit { c.button_fg } else { c.focus })
                .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Low))
        })
    };
    // Drawn again when the part pointed at or the shade changes, not at every move of the pointer.
    let state = create_memo(move |_| {
        ui.drag.with(|d| d.as_ref().map(|d| (d.over.map(|o| o.1), d.shade, d.view, d.bar.map(|b| b.1))))
    });
    dyn_container(
        move || state.get(),
        move |state| {
            let Some((over, shade, _, bar)) = state else { return empty().into_any() };
            // Over the activity bar: only the line where the view would go among its icons.
            if let Some(r) = bar {
                return empty()
                    .style(move |s| {
                        s.position(Position::Absolute)
                            .inset_left(r.x0)
                            .inset_top(r.y0)
                            .width(r.width())
                            .height(r.height())
                            .background(t.get().activity_drop)
                    })
                    .into_any();
            }
            let mut parts: Vec<floem::AnyView> = Vec::new();
            if let Some(r) = shade {
                parts.push(
                    empty()
                        .style(move |s| {
                            let c = t.get();
                            s.position(Position::Absolute)
                                .inset_left(r.x0)
                                .inset_top(r.y0)
                                .width(r.width())
                                .height(r.height())
                                .background(c.focus.multiply_alpha(0.25))
                                .border(2.0)
                                .border_color(c.focus)
                        })
                        .into_any(),
                );
            }
            if let Some(r) = over {
                for (side, sq) in dock::guide(r) {
                    parts.push(square(side, sq, false).into_any());
                }
            }
            if let Some(area) = rect_of(ROOT) {
                for (side, sq) in dock::edge_guides(area) {
                    parts.push(square(side, sq, true).into_any());
                }
            }
            stack_of(parts).into_any()
        },
    )
    .style(move |s| {
        s.position(Position::Absolute).inset(0.0).z_index(300).apply_if(ui.drag.with(|d| d.is_none()), |s| s.hide())
    })
}

fn stack_of(parts: Vec<floem::AnyView>) -> impl IntoView {
    floem::views::stack_from_iter(parts).style(|s| s.position(Position::Absolute).inset(0.0))
}

/// The dragged view's name under the pointer.
pub fn ghost(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    label(move || ui.drag.with(|d| d.as_ref().map(|d| d.view.title().to_string()).unwrap_or_default())).style(
        move |s| {
            let c = t.get();
            let at = ui.drag.with(|d| d.as_ref().map(|d| d.at)).unwrap_or_default();
            s.position(Position::Absolute)
                .inset_left(at.x + 12.0)
                .inset_top(at.y + 12.0)
                .padding_horiz(8.0)
                .padding_vert(3.0)
                .border_radius(crate::widgets::look::R_MD)
                .background(c.list_selected)
                .color(c.list_selected_fg)
                .font_size(12.0)
                .z_index(310)
                .apply_if(ui.drag.with(|d| d.is_none()), |s| s.hide())
        },
    )
}

#[cfg(test)]
mod tests {
    use floem::kurbo::{Rect, Size};

    use super::*;

    thread_local! {
        /// Where a test says a window is now (`live_place`), in place of the system.
        pub(super) static LIVE: RefCell<HashMap<floem::window::WindowId, WindowPlace>> = RefCell::new(HashMap::new());
    }

    #[test]
    fn a_minimized_windows_place_is_not_kept_and_one_off_the_screens_is_left_to_the_system() {
        let ui = Ui::new();
        let key = float_key(View::Search);
        let place = WindowPlace { at: Some(Point::new(900.0, 120.0)), size: Size::new(500.0, 400.0) };
        window_moved(ui, &key, place.at, Some(place.size), FLOAT_SIZE);
        // Windows tells a minimized window's size as 0 x 0: not its own.
        window_moved(ui, &key, None, Some(Size::new(0.0, 0.0)), FLOAT_SIZE);
        assert_eq!(window_place(ui, &key), Some(place));
        // One screen, 1920 x 1080, and one beside it.
        let one = [Rect::new(0.0, 0.0, 1920.0, 1080.0)];
        let two = [one[0], Rect::new(1920.0, 0.0, 3840.0, 1080.0)];
        let at = |x: f64, y: f64, w: f64| WindowPlace { at: Some(Point::new(x, y)), size: Size::new(w, 400.0) };
        assert_eq!(on_screen(place, &one), place.at);
        // Where Windows puts a minimized window: never put back there.
        assert_eq!(on_screen(at(-32_000.0, -32_000.0, 500.0), &one), None);
        // On a screen unplugged since: the system places it; plugged in, there.
        assert_eq!(on_screen(at(2400.0, 100.0, 500.0), &one), None);
        assert_eq!(on_screen(at(2400.0, 100.0, 500.0), &two), Some(Point::new(2400.0, 100.0)));
        // Too little of its top on a screen to take it by; a frame's edge a little off one is kept.
        assert_eq!(on_screen(at(1850.0, 100.0, 500.0), &one), None);
        assert_eq!(on_screen(at(100.0, 1070.0, 500.0), &one), None);
        assert_eq!(on_screen(at(-7.0, 0.0, 500.0), &one), Some(Point::new(-7.0, 0.0)));
        // No screen told (none open yet): the system places it.
        assert_eq!(on_screen(place, &[]), None);
        assert_eq!(on_screen(WindowPlace { at: None, ..place }, &one), None);
    }

    #[test]
    fn a_look_read_back_has_its_own_window_places_and_not_those_of_the_windows_open_before_it() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        set_send(send.clone());
        let key = float_key(View::Search);
        // Search floating in a window now at 900, 120.
        ui.float(View::Search);
        let w = floem::window::WindowId::from(7_u64);
        WINDOWS.with(|m| m.borrow_mut().insert(View::Search, w));
        let open = WindowPlace { at: Some(Point::new(900.0, 120.0)), size: Size::new(500.0, 400.0) };
        LIVE.with(|l| l.borrow_mut().insert(w, open));
        // Another look read back (the other mode's, another folder's), Search floating at 40, 60 in it.
        let dock = ui.dock.get_untracked().to_json();
        let kept = serde_json::json!({"float.search": {"x": 40.0, "y": 60.0, "width": 300.0, "height": 500.0}});
        ui.take(&serde_json::json!({"type": "state", "view_state": {"dock": dock, "windows": kept}}), &send);
        let want = WindowPlace { at: Some(Point::new(40.0, 60.0)), size: Size::new(300.0, 500.0) };
        assert_eq!(window_place(ui, &key), Some(want), "the look's, not the window's that was open");
        assert!(!WINDOWS.with(|m| m.borrow().values().any(|x| *x == w)), "that window closed");
        LIVE.with(|l| l.borrow_mut().clear());
        WINDOWS.with(|m| m.borrow_mut().clear());
    }

    #[test]
    fn f6_goes_through_the_parts_shown_in_the_trees_order_and_around_its_ends() {
        let ui = Ui::new();
        // The coding layout: the side bar (2), the editor over the panel (4), the secondary side bar (5).
        let order = |ui: Ui| ui.drawn().with_untracked(|d| part_order(d, &|g| !ui.hidden(g)));
        assert_eq!(order(ui), [2, EDITOR, 4, 5]);
        let next = |from, back| next_part(&order(ui), from, back);
        assert_eq!(next(Some(EDITOR), false), Some(4), "the editor, then the panel, as VS Code's F6");
        assert_eq!(next(Some(5), false), Some(2), "around the end");
        assert_eq!(next(Some(2), true), Some(5), "Shift+F6 around the start");
        assert_eq!(next(Some(4), true), Some(EDITOR));
        assert_eq!(next(None, false), Some(EDITOR), "the keys in no part: the editor");
        // A part hidden is passed over; from one hidden since, the editor.
        ui.toggle_group_of(View::Terminal);
        assert_eq!(order(ui), [2, EDITOR, 5]);
        assert_eq!(next(Some(EDITOR), false), Some(5));
        assert_eq!(next(Some(4), false), Some(EDITOR));
        assert_eq!(next_part(&[], None, false), None);
        // A press in the editor where nothing takes the keys: F6 goes on from the editor, to the panel.
        let boxes = |id: u32| match id {
            2 => Some(Rect::new(48.0, 35.0, 308.0, 778.0)),
            EDITOR => Some(Rect::new(308.0, 35.0, 900.0, 548.0)),
            5 => Some(Rect::new(900.0, 35.0, 1280.0, 778.0)),
            _ => None,
        };
        let order = order(ui);
        assert_eq!(part_at(&order, &boxes, Point::new(600.0, 470.0)), Some(EDITOR));
        assert_eq!(part_at(&order, &boxes, Point::new(100.0, 100.0)), Some(2));
        assert_eq!(part_at(&order, &boxes, Point::new(20.0, 100.0)), None, "the activity bar is no part");
    }

    #[test]
    fn a_part_given_the_keys_is_shown_and_is_the_one_f6_goes_on_from() {
        let ui = Ui::new();
        ui.toggle_group_of(View::Terminal);
        assert!(ui.hidden(4));
        // Focus into Panel: shown, and F6 goes on from it (nothing in a test's window takes the keys).
        ui.focus_part(4);
        assert!(!ui.hidden(4));
        assert_eq!(ui.part_with_keys(), Some(4));
        ui.focus_next_part(false);
        assert_eq!(ui.part_with_keys(), Some(5));
        ui.focus_next_part(true);
        ui.focus_next_part(true);
        assert_eq!(ui.part_with_keys(), Some(EDITOR));
    }

    #[test]
    fn a_views_size_is_changed_from_the_keys_as_by_its_sash_and_never_down_to_closing_it() {
        let ui = Ui::new();
        let size = |id: u32| ui.size(id).get_untracked();
        ui.resize_part(2, 60.0);
        assert_eq!(size(2), 320.0, "the side bar wider");
        ui.resize_part(4, -60.0);
        assert_eq!(size(4), 170.0, "the panel lower");
        // Made smaller again and again, a part stops at its least and stays shown (a sash would close it).
        for _ in 0..10 {
            ui.resize_part(4, -60.0);
            ui.resize_part(2, -60.0);
        }
        assert_eq!((size(4), size(2)), (77.0, 170.0));
        assert!(!ui.hidden(4) && !ui.hidden(2));
        // The editor grows by the part beside it: the panel under it gives the room.
        ui.resize_part(4, 120.0);
        ui.resize_part(EDITOR, 60.0);
        assert_eq!(size(4), 137.0);
        // With the panel hidden, the editor's column is alone with the editor: the secondary side bar gives it.
        ui.toggle_group_of(View::Terminal);
        ui.resize_part(EDITOR, 60.0);
        assert_eq!((size(4), size(5)), (137.0, 320.0));
        assert!(!ui.sizes.with_untracked(|m| m.contains_key(&EDITOR)), "the editor has no size of its own");
    }

    #[test]
    fn move_view_offers_every_other_group_a_new_one_beside_the_editor_and_a_window() {
        let ui = Ui::new();
        let d = ui.drawn().get_untracked();
        let to = destinations(&d, View::Search);
        let names: Vec<(&str, Dest)> = to.iter().map(|(dest, name)| (name.as_str(), *dest)).collect();
        assert_eq!(
            names,
            [
                ("Panel", Dest::Into(4)),
                ("Secondary Side Bar", Dest::Into(5)),
                ("New Group Left of the Editor", Dest::Beside(Side::Left)),
                ("New Group Right of the Editor", Dest::Beside(Side::Right)),
                ("New Group Below the Editor", Dest::Beside(Side::Bottom)),
                ("New Window", Dest::Float),
            ],
            "not the side bar it is in"
        );
        for (dest, _) in &to {
            assert_eq!(Dest::of(&dest.id()), Some(*dest));
        }
        assert_eq!(where_now(&d, View::Search), "Primary Side Bar");
        // Taken: put there by the dock's own moves.
        ui.move_view(View::Search, Dest::Into(4));
        assert_eq!(ui.dock.with_untracked(|d| d.group_of(View::Search)), Some(4));
        assert!(ui.view_shown(View::Search));
        ui.move_view(View::Search, Dest::Float);
        let d = ui.drawn().get_untracked();
        assert!(d.floating.contains(&View::Search));
        assert_eq!(where_now(&d, View::Search), "Floating");
        assert!(!destinations(&d, View::Search).iter().any(|(to, _)| *to == Dest::Float), "in a window already");
        ui.move_view(View::Search, Dest::Beside(Side::Left));
        let d = ui.drawn().get_untracked();
        assert!(d.floating.is_empty() && d.group_of(View::Search).is_some());
        // The command asks which view first.
        let send: Send = std::rc::Rc::new(|_| {});
        crate::layout_commands::register(ui, &send);
        assert!(crate::commands::run(ui, &send, crate::layout_commands::MOVE_VIEW));
        assert!(crate::widgets::quick::is_open(ui));
        crate::widgets::quick::cancel(ui);
    }

    #[test]
    fn a_floating_windows_place_is_kept_with_the_look_and_read_back() {
        let ui = Ui::new();
        let key = float_key(View::Search);
        assert_eq!(window_place(ui, &key), None);
        // Opened at its first size, then moved and resized.
        window_moved(ui, &key, None, Some(Size::new(460.0, 620.0)), FLOAT_SIZE);
        window_moved(ui, &key, Some(Point::new(900.0, 120.0)), None, FLOAT_SIZE);
        window_moved(ui, &key, None, Some(Size::new(500.0, 400.0)), FLOAT_SIZE);
        let place = WindowPlace { at: Some(Point::new(900.0, 120.0)), size: Size::new(500.0, 400.0) };
        assert_eq!(window_place(ui, &key), Some(place));
        let kept = ui.view_state()["windows"].clone();
        let want = serde_json::json!({"float.search": {"x": 900.0, "y": 120.0, "width": 500.0, "height": 400.0}});
        assert_eq!(kept, want);
        // A start after it: read back with the look, before the floating windows are opened again.
        let next = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        next.take(&serde_json::json!({"type": "state", "view_state": {"windows": kept}}), &send);
        assert_eq!(window_place(next, &key), Some(place));
        // One kept wrong: a size brought into bounds, a place that is not numbers left to the system.
        let wrong = serde_json::json!({"float.files": {"x": "a", "y": 1, "width": 1e9, "height": 5},
            "float.agent": {"width": "wide"}});
        restore_places(next, &wrong);
        assert_eq!(window_place(next, "float.files"), Some(WindowPlace { at: None, size: Size::new(10_000.0, 120.0) }));
        assert_eq!(window_place(next, "float.agent"), None);
        assert_eq!(window_place(next, &key), None, "what is read back is all there is");
        // Where the system says where a window is, that is kept; where it does not (Wayland), where it was.
        let now = WindowPlace { at: None, size: Size::new(300.0, 200.0) };
        assert_eq!(over(Some(place), now), WindowPlace { at: place.at, size: now.size });
        let moved = WindowPlace { at: Some(Point::new(5.0, 6.0)), ..now };
        assert_eq!(over(Some(place), moved), moved);
    }

    #[test]
    fn parts_too_wide_for_the_window_give_back_the_room_from_the_split_and_not_from_what_overflows_it() {
        // A split of 805 px beside the activity bar, with the Explorer (260 px), the editor (its least, 220 px) and
        // the Agent view (356 px): 31 px too many. Floem's rect of the split also takes in what is laid out past
        // its edge, here as far as the parts reach.
        let laid_out = Rect::new(48.0, 35.0, 48.0 + 836.0, 511.0);
        let own = Size::new(805.0, 476.0);
        let parts = [260.0, 356.0];
        let before = given_back(&parts, editor_least(Dir::Row), laid_out.width(), least(Dir::Row));
        let after = given_back(&parts, editor_least(Dir::Row), own_rect(laid_out, Some(own)).width(), least(Dir::Row));
        println!("parts beside the editor in an 805 px split: {before:?} before, {after:?} now");
        // Before: nothing given back, and the Agent view ran 31 px past the split's edge.
        assert_eq!(before, parts);
        // Now the last part gives the 31 px back, and all three fit.
        assert_eq!(after, [260.0, 325.0]);
        assert_eq!(after.iter().sum::<f64>() + editor_least(Dir::Row), 805.0);
        // Where it is stays; only its size is its own.
        assert_eq!(own_rect(laid_out, Some(own)).origin(), laid_out.origin());
    }

    #[test]
    fn reset_view_locations_gives_the_first_layout_back_whole() {
        use crate::layout_commands::{in_zen, toggle_zen};
        let send: Send = std::rc::Rc::new(|_| {});
        let ui = Ui::new();
        for path in ["a.rs", "b.rs"] {
            ui.take(&serde_json::json!({"type": "file", "path": path, "text": "x\n", "modified": 1}), &send);
        }
        let groups = || crate::editor::groups::groups(ui).model.get_untracked();
        // The editor split one under the other, the side bar wider, a view docked apart, the panel hidden, and Zen.
        crate::editor::groups::split(ui, Some(true), true);
        assert_eq!((groups().groups.len(), groups().vertical), (2, true));
        let side = ui.size(2);
        side.set(333.0);
        ui.dock_view(View::Search, EDITOR, Side::Right);
        ui.toggle_group_of(View::Terminal);
        toggle_zen(ui);
        assert!(in_zen(ui));
        ui.reset_dock();
        assert_eq!(ui.dock.get_untracked(), Dock::default());
        // The size the side bar is drawn with (its signal, which the tree keeps) is its first again.
        assert_eq!(side.get_untracked(), dock::first_size(2));
        assert!(ui.hidden.get_untracked().is_empty());
        assert!(!in_zen(ui), "left");
        assert_eq!((groups().groups.len(), groups().vertical), (1, false));
        assert_eq!(ui.tabs.with_untracked(Vec::len), 2, "the tabs stay");
        // Kept so: nothing hidden, and no size but the first.
        let kept = ui.layout_state();
        assert_eq!(kept["hidden"], serde_json::json!([]));
        assert!(
            kept["sizes"]
                .as_object()
                .into_iter()
                .flatten()
                .all(|(id, s)| id.parse().is_ok_and(|id| s.as_f64() == Some(dock::first_size(id))))
        );
        // Zen mode after it hides the first layout's groups, and gives them all back.
        toggle_zen(ui);
        toggle_zen(ui);
        assert!(ui.hidden.get_untracked().is_empty());
    }

    /// The coding layout's boxes in a window `width` wide: the row beside the activity bar, the editor over the
    /// panel.
    fn window(width: f64) -> impl Fn(u32) -> Option<Rect> {
        move |id| match id {
            1 => Some(Rect::new(48.0, 35.0, width, 778.0)),
            3 => Some(Rect::new(300.0, 35.0, 600.0, 778.0)),
            _ => None,
        }
    }

    /// Fitted until it holds, as the window does after each lay-out: true once nothing changes.
    fn settle(ui: Ui, rect: &dyn Fn(u32) -> Option<Rect>) -> bool {
        fit_in(ui, rect) || fit_in(ui, rect)
    }

    #[test]
    fn parts_with_no_room_even_at_their_least_are_hidden_in_turn_and_none_is_made_smaller() {
        // The coding row: the side bar (260 px, its turn last) and the secondary side bar (380 px, its turn first)
        // beside the editor (220 px at least). Room enough at their least: none hidden, they give back.
        let (sizes, turns) = ([260.0, 380.0], [Some(2), Some(0)]);
        assert_eq!(narrowed(&sizes, &turns, 220.0, 1232.0, 170.0), [false, false]);
        assert_eq!(narrowed(&sizes, &turns, 220.0, 560.0, 170.0), [false, false], "just the room at their least");
        // A 600 px window (552 beside the activity bar): the secondary side bar goes, the side bar fits as it is.
        assert_eq!(narrowed(&sizes, &turns, 220.0, 552.0, 170.0), [false, true]);
        // A 500 px one: the side bar goes too, rather than being made smaller.
        assert_eq!(narrowed(&sizes, &turns, 220.0, 452.0, 170.0), [true, true]);
        // Workflow's row has the secondary side bar first: the turns are the same.
        assert_eq!(narrowed(&[380.0, 260.0], &[Some(0), Some(2)], 220.0, 552.0, 170.0), [true, false]);
        // The panel under the editor, in a window too low for both.
        assert_eq!(narrowed(&[230.0], &[Some(1)], 70.0, 140.0, 77.0), [true]);
        // A group of no turn (a view docked apart) is never hidden: it gives back what it can.
        assert_eq!(narrowed(&[280.0], &[None], 220.0, 300.0, 170.0), [false]);
    }

    #[test]
    fn a_narrow_window_hides_parts_for_the_while_and_the_layout_kept_is_as_it_was_after() {
        let ui = Ui::new();
        let d = ui.dock.get_untracked();
        let (side, panel, secondary) = (d.side_bar().expect("a side bar"), 4, 5);
        assert!(d.find(panel).is_some() && d.find(secondary).is_some(), "{d:?}");
        // As the window starts: fitted to a wide window, every part at its first size.
        assert!(settle(ui, &window(1280.0)));
        let kept = ui.layout_state();
        assert_eq!(kept["sizes"][secondary.to_string()], serde_json::json!(380.0));
        // 500 px: the secondary side bar, then the side bar, hidden; the panel, under the editor, stays.
        assert!(settle(ui, &window(500.0)));
        assert!(ui.hidden(secondary) && ui.hidden(side) && !ui.hidden(panel));
        assert!(!ui.group_shown(View::Files) && ui.group_shown(View::Terminal));
        assert_eq!(ui.layout_state(), kept, "kept as it was: nothing hidden, no part smaller");
        assert!(fit_in(ui, &window(500.0)), "fitted again at the same width: nothing changes");
        // 600 px: the side bar is back at its size; 1280: all of them.
        assert!(settle(ui, &window(600.0)));
        assert!(ui.hidden(secondary) && !ui.hidden(side));
        assert!(settle(ui, &window(1280.0)));
        assert!(!ui.hidden(secondary) && !ui.hidden(side));
        assert_eq!(ui.layout_state(), kept);
        // A group the person hid stays hidden at every width, and kept so.
        ui.toggle_group_of(View::Terminal);
        assert!(settle(ui, &window(500.0)) && settle(ui, &window(1280.0)));
        assert!(ui.hidden(panel) && ui.layout_state()["hidden"] == serde_json::json!([panel]));
    }

    #[test]
    fn a_part_hidden_for_want_of_room_is_shown_when_asked_and_the_layout_kept_stays_right() {
        use crate::layout_commands::{in_zen, toggle_zen};
        let ui = Ui::new();
        let side = ui.dock.with_untracked(|d| d.side_bar()).expect("a side bar");
        assert!(settle(ui, &window(1280.0)));
        let kept = ui.layout_state();
        assert!(settle(ui, &window(500.0)) && ui.hidden(side) && ui.hidden(5));
        // Ctrl+B shows the side bar there, fitted again at once, and keeps nothing.
        let armed = floem::action::timers_armed();
        ui.toggle_group_of(View::Files);
        assert_eq!(floem::action::timers_armed(), armed + 1, "fitted on the window's next turn");
        assert!(!ui.hidden(side));
        // Fitted, it stays: drawn smaller than it is kept, as there is no room for it beside the editor.
        assert!(settle(ui, &window(500.0)) && !ui.hidden(side) && ui.hidden(5));
        assert_eq!(ui.size(side).get_untracked(), 452.0 - 220.0);
        assert_eq!(ui.layout_state(), kept);
        // Ctrl+B again hides it, kept so; and shows it again.
        ui.toggle_group_of(View::Files);
        assert!(ui.hidden(side) && ui.layout_state()["hidden"] == serde_json::json!([side]));
        ui.toggle_group_of(View::Files);
        assert_eq!(ui.layout_state(), kept);
        // The activity bar's click on the Agent shows the secondary side bar: the side bar goes in its place.
        ui.toggle_view(View::Agent);
        assert!(settle(ui, &window(500.0)));
        assert!(ui.view_shown(View::Agent) && ui.hidden(side), "the one asked for is kept");
        assert_eq!(ui.layout_state(), kept);
        // At 600 px Ctrl+Alt+B the same: the chat is drawn in the room the side bar leaves, never past the window.
        assert!(settle(ui, &window(600.0)) && !ui.hidden(5) && ui.hidden(side));
        assert!(ui.size(5).get_untracked() + 220.0 <= 552.0);
        // Wide again: every part back at the size it is kept at.
        assert!(settle(ui, &window(1280.0)) && !ui.hidden(5) && !ui.hidden(side));
        assert_eq!((ui.size(5).get_untracked(), ui.size(side).get_untracked()), (380.0, 260.0));
        assert_eq!(ui.layout_state(), kept);
        // Zen mode in a narrow window, and out of it: the layout kept is the same all through, and the Agent hidden
        // by it is no longer the one asked for.
        toggle_zen(ui);
        assert!(settle(ui, &window(500.0)));
        assert_eq!(ui.layout_state(), kept);
        toggle_zen(ui);
        assert!(settle(ui, &window(500.0)));
        assert!(!in_zen(ui) && ui.hidden(5) && ui.layout_state() == kept);
    }

    #[test]
    fn a_group_the_person_hides_gives_its_room_to_one_hidden_for_want_of_it() {
        let ui = Ui::new();
        let side = ui.dock.with_untracked(|d| d.side_bar()).expect("a side bar");
        // 600 px: the side bar shown, the secondary side bar hidden for want of room.
        assert!(settle(ui, &window(600.0)) && ui.hidden(5) && !ui.hidden(side));
        let armed = floem::action::timers_armed();
        ui.toggle_group_of(View::Files);
        assert_eq!(floem::action::timers_armed(), armed + 1, "fitted again on the window's next turn");
        assert!(settle(ui, &window(600.0)) && !ui.hidden(5), "back in the room the side bar left");
        assert_eq!(ui.layout_state()["hidden"], serde_json::json!([side]));
        assert_eq!(ui.layout_state()["sizes"]["5"], serde_json::json!(380.0));
    }

    #[test]
    fn a_window_resized_step_by_step_keeps_every_size_as_it_was() {
        let ui = Ui::new();
        assert!(settle(ui, &window(1280.0)));
        let kept = ui.layout_state();
        let widths: Vec<f64> = (0..=110).map(|i| 1280.0 - 8.0 * i as f64).collect();
        for w in widths.iter().chain(widths.iter().rev()) {
            assert!(settle(ui, &window(*w)), "{w}");
            assert_eq!(ui.layout_state(), kept, "{w}");
        }
        // In between, the parts are drawn smaller, and given back.
        assert!(settle(ui, &window(850.0)));
        assert_eq!(ui.size(5).get_untracked(), 802.0 - 220.0 - 260.0);
        assert_eq!(ui.layout_state(), kept);
        assert!(settle(ui, &window(1280.0)));
        assert_eq!(ui.size(5).get_untracked(), 380.0);
        // A part the person resizes while it is drawn smaller is kept at the size given.
        assert!(settle(ui, &window(850.0)));
        ui.size(5).set(300.0);
        assert_eq!(ui.layout_state()["sizes"]["5"], serde_json::json!(300.0));
        assert!(settle(ui, &window(1280.0)));
        assert_eq!(ui.size(5).get_untracked(), 300.0);
    }

    #[test]
    fn parts_beside_one_the_person_hid_are_not_hidden_for_its_room_so_the_fit_settles() {
        let ui = Ui::new();
        // A view docked right of the panel, and its group closed: the panel is the only part drawn in that row.
        ui.dock_view(View::Search, 4, Side::Right);
        let lone = ui.dock.with_untracked(|d| d.group_of(View::Search)).expect("docked");
        let row = ui.dock.with_untracked(|d| match crate::layout_commands::parent_of(&d.root, 4) {
            Some((Node::Split { id, dir: Dir::Row, kids }, 0)) if kids.len() == 2 && kids[1].id() == lone => *id,
            other => panic!("{other:?}"),
        });
        ui.hidden.update(|h| {
            h.insert(lone);
        });
        // A narrow editor column; the row has no box once none of it is drawn, as the window lays it out.
        let rect = |id: u32| match id {
            1 => Some(Rect::new(48.0, 35.0, 1000.0, 778.0)),
            3 => Some(Rect::new(308.0, 35.0, 508.0, 778.0)),
            r if r == row => (!ui.hidden(4) || !ui.hidden(lone)).then(|| Rect::new(308.0, 548.0, 508.0, 778.0)),
            _ => None,
        };
        assert!(fit_in(ui, &rect), "settled at once");
        assert!(!ui.hidden(4) && fit_in(ui, &rect));
        // Nor is the panel made smaller to keep room for it: it gives back only what overflows the row.
        assert_eq!(ui.size(4).get_untracked(), 200.0);
    }

    #[test]
    fn one_trigger_chains_no_more_passes_than_the_tree_is_deep_and_one() {
        let ui = Ui::new();
        // Boxes that never settle: narrow, then wide, at each pass.
        let pass = std::cell::Cell::new(0_usize);
        let rect = |id: u32| window(if pass.get() % 2 == 1 { 500.0 } else { 1280.0 })(id);
        let next = std::cell::Cell::new(Some(passes(ui)));
        while let Some(left) = next.take() {
            pass.set(pass.get() + 1);
            assert!(pass.get() <= 10, "bounded");
            fit_chain(ui, &rect, left, &|l| next.set(Some(l)));
        }
        assert_eq!(pass.get(), passes(ui) + 1);
        assert_eq!(passes(ui), 3, "the coding tree: the row, the editor over the panel");
    }

    #[test]
    fn a_trigger_while_a_last_pass_is_to_come_keeps_its_own_passes_and_arms_no_second_timer() {
        let ui = Ui::new();
        let armed = floem::action::timers_armed();
        // The last pass a trigger chained is to come; the window is resized before it runs.
        soon(ui, 0);
        fit_soon(ui);
        assert_eq!(floem::action::timers_armed(), armed + 1, "one pass to come");
        assert_eq!(ui.state::<Narrowed>().pending.get_untracked(), Some(passes(ui)), "with the resize's passes");
    }

    #[test]
    fn a_part_that_is_a_split_has_the_latest_turn_of_the_homes_in_it_and_goes_whole() {
        let ui = Ui::new();
        let side = ui.dock.with_untracked(|d| d.side_bar()).expect("a side bar");
        // A view docked under the side bar: the row is [the side bar over it, the editor's column, the chat].
        ui.dock_view(View::Search, side, Side::Bottom);
        let lone = ui.dock.with_untracked(|d| d.group_of(View::Search)).expect("docked");
        assert_ne!(lone, side);
        assert!(settle(ui, &window(600.0)));
        assert!(ui.hidden(5) && !ui.hidden(side) && !ui.hidden(lone), "the chat's turn first");
        assert!(settle(ui, &window(500.0)));
        assert!(ui.hidden(side) && ui.hidden(lone), "the side bar's then, the split with it");
        assert_eq!(ui.layout_state()["hidden"], serde_json::json!([]));
        assert!(settle(ui, &window(1280.0)) && !ui.hidden(side) && !ui.hidden(lone) && !ui.hidden(5));
    }

    #[test]
    fn a_layout_put_in_place_is_fitted_to_the_window_once_laid_out() {
        let ui = Ui::new();
        // A wide window first: nothing hidden for want of room before the layout is put in place.
        assert!(settle(ui, &window(1280.0)) && !ui.hidden(5) && !ui.hidden(2));
        let armed = floem::action::timers_armed();
        let workflow = Dock::workflow(&crate::layout::ready());
        ui.restore_layout(&serde_json::json!({"dock": workflow.to_json()}));
        assert_eq!(floem::action::timers_armed(), armed + 1, "fitted on the window's next turn, once");
        // Workflow's row: the chat first, and the centre: it takes the room, the others go for want of it, the panel first.
        assert!(!ui.hidden(5) && !ui.hidden(2));
        assert!(settle(ui, &window(500.0)));
        assert!(!ui.hidden(5) && ui.hidden(2) && ui.hidden(4), "{:?}", ui.dock.get_untracked());
        assert_eq!(ui.layout_state()["hidden"], serde_json::json!([]));
    }

    #[test]
    fn a_layout_put_in_place_takes_nothing_drawn_smaller_or_shown_as_asked_from_the_one_before() {
        let ui = Ui::new();
        // 850 px: the chat drawn smaller than it is kept; 500 px: the chat shown as asked, the side bar in its place.
        assert!(settle(ui, &window(850.0)) && ui.size(5).get_untracked() < 380.0);
        assert!(settle(ui, &window(500.0)) && ui.hidden(5));
        ui.toggle_group_of(View::Agent);
        assert!(settle(ui, &window(500.0)) && !ui.hidden(5));
        // A layout of its own, whose chat is kept at the size the old one was drawn at: kept so, and hidden for want
        // of room as any.
        let (drawn, side) = (ui.size(5).get_untracked(), ui.dock.with_untracked(|d| d.side_bar()).expect("a side bar"));
        let dock = ui.dock.get_untracked().to_json();
        ui.restore_layout(&serde_json::json!({"dock": dock, "sizes": {"5": drawn}}));
        assert!(settle(ui, &window(500.0)) && ui.hidden(5) && ui.hidden(side), "nothing asked for in it");
        assert_eq!(ui.layout_state()["sizes"]["5"], serde_json::json!(drawn));
    }

    #[test]
    fn the_window_is_made_no_smaller_than_holds_the_editor_beside_the_activity_bar() {
        let least_size = crate::window_config().least_size().expect("a least size");
        let (width, height) = (least_size.width, least_size.height);
        assert_eq!((width, height), crate::MIN_WINDOW);
        assert!(width >= 48.0 + editor_least(Dir::Row) && width <= 500.0);
        // The coding row's parts at their least do not fit in it: they are hidden for want of room there.
        assert!(2.0 * least(Dir::Row) + editor_least(Dir::Row) > width - 48.0);
        // Down: the title bar (35 px) and the status bar (22), the editor and the panel at their least.
        assert!(height >= 35.0 + 22.0 + editor_least(Dir::Column) + least(Dir::Column));
    }

    #[test]
    fn a_part_gives_back_no_more_than_down_to_its_least() {
        assert_eq!(given_back(&[260.0, 200.0], 220.0, 600.0, 170.0), [210.0, 170.0]);
        assert_eq!(given_back(&[260.0, 200.0], 220.0, 500.0, 170.0), [170.0, 170.0]);
        assert_eq!(given_back(&[260.0, 356.0], 220.0, 1000.0, 170.0), [260.0, 356.0]);
    }
}
