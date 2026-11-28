//! The window's tooltips, shown and put away as VS Code's hovers are: half a second after the pointer comes to rest
//! over the part (VS Code's `workbench.hover.delay`, not read here), next to the pointer and inside the window, and
//! gone the moment the pointer is no longer over it, or on a press, a key, the wheel, the window losing the focus, the
//! part going or a drag. One tip at most is shown in all the windows, and it never takes the pointer: what is under it
//! is clicked.
//!
//! Floem's own tooltip went only on the events it was given itself, and a pointer that left fast, or left a part in a
//! drag handle or a scroll, never gave it one: it stayed over the window and took the clicks. Here each window's root
//! (`window`) sees every move first and puts the tip away once the pointer is outside the part's rectangle, which is
//! the only work done per move, and only while a tip is shown or waits.
//!
//! - `tooltip(child, || view)` and `child.tooltip(|| view)`: the part with its tip, as Floem's were called.
//! - `window(colors, root)`: a window's root, which watches the pointer and gives the tips their colours.
//! - `hide()`: the tip put away, for the keys a focused box keeps (they never reach the root).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use floem::action::{TimerToken, add_overlay, exec_after, remove_overlay};
use floem::context::{ComputeLayoutCx, EventCx, PaintCx, UpdateCx};
use floem::event::{Event, EventPropagation};
use floem::kurbo::{Point, Rect, Size};
use floem::reactive::{RwSignal, SignalGet};
use floem::style::Style;
use floem::views::Decorators;
use floem::{AnyView, IntoView, View, ViewId};

use crate::colors::Colors;

/// How long the pointer rests over a part before its tip shows (VS Code's `workbench.hover.delay`).
pub const DELAY: Duration = Duration::from_millis(500);
/// The tip's corner from the pointer: right of it and below the cursor's arrow.
const RIGHT: f64 = 8.0;
const BELOW: f64 = 20.0;
/// The space kept from the pointer when the tip is flipped to its left or above it.
const BEFORE: f64 = 8.0;
/// The space kept from the window's edges.
const EDGE: f64 = 4.0;

/// Where a tip is in its life: waiting for its timer, shown in an overlay, or put away by a press or a key while
/// the pointer is still over its part (it shows again only once the pointer has left the part).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Phase<T, O> {
    Waiting(T),
    Shown(O),
    Quiet,
}

/// The one tip of all the windows: its part, the part's rectangle in the window, the pointer, and its phase.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Now<K, T, O> {
    pub anchor: K,
    pub rect: Rect,
    pub at: Point,
    pub phase: Phase<T, O>,
}

/// What is left to undo of a tip put away: its timer to stop, or its overlay to take off the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Undo<T, O> {
    Nothing,
    Cancel(T),
    Remove(O),
}

/// The tips' logic, without Floem: `K` names a part, `T` a timer and `O` an overlay.
#[derive(Debug)]
pub(crate) struct Hover<K, T, O> {
    pub now: Option<Now<K, T, O>>,
}

fn undo<T, O>(phase: Phase<T, O>) -> Undo<T, O> {
    match phase {
        Phase::Waiting(t) => Undo::Cancel(t),
        Phase::Shown(o) => Undo::Remove(o),
        Phase::Quiet => Undo::Nothing,
    }
}

/// Whether `inner` lies inside `outer` and is smaller (a part within another).
fn within(outer: Rect, inner: Rect) -> bool {
    inner != outer && inner.x0 >= outer.x0 && inner.y0 >= outer.y0 && inner.x1 <= outer.x1 && inner.y1 <= outer.y1
}

impl<K: Copy + PartialEq, T: Copy, O: Copy> Hover<K, T, O> {
    pub const fn new() -> Self {
        Self { now: None }
    }

    /// Whether the pointer at `at` over the part `anchor` (at `rect`) begins its wait: no tip is there, or the one
    /// there is another part's that the pointer is not over, or put away, or one around this part (the innermost
    /// part's tip is the one shown).
    pub fn wants(&self, anchor: K, rect: Rect, at: Point) -> bool {
        match &self.now {
            None => true,
            Some(n) => {
                n.anchor != anchor && (matches!(n.phase, Phase::Quiet) || !n.rect.contains(at) || within(n.rect, rect))
            }
        }
    }

    /// The tip waits for `token`, in place of the one there (whose undo is returned).
    pub fn wait(&mut self, anchor: K, rect: Rect, at: Point, token: T) -> Undo<T, O> {
        let was = self.now.replace(Now { anchor, rect, at, phase: Phase::Waiting(token) });
        was.map_or(Undo::Nothing, |n| undo(n.phase))
    }

    /// The pointer moved over the part whose tip waits: the tip shows where it is last.
    pub fn follow(&mut self, anchor: K, at: Point) {
        if let Some(n) = self.now.as_mut().filter(|n| n.anchor == anchor && matches!(n.phase, Phase::Waiting(_))) {
            n.at = at;
        }
    }

    /// The timer `token` ran out: if the tip still waits for it, `show` puts it at the pointer. True when shown.
    pub fn fire(&mut self, token: T, show: impl FnOnce(K, Point) -> O) -> bool
    where
        T: PartialEq,
    {
        match self.now.as_mut() {
            Some(n) if matches!(n.phase, Phase::Waiting(t) if t == token) => {
                n.phase = Phase::Shown(show(n.anchor, n.at));
                true
            }
            _ => false,
        }
    }

    /// Whether the tip of `anchor` is shown.
    pub fn shows(&self, anchor: K) -> bool {
        self.now.is_some_and(|n| n.anchor == anchor && matches!(n.phase, Phase::Shown(_)))
    }

    /// The pointer moved to `at` in the window: outside the part, the tip goes.
    pub fn moved(&mut self, at: Point) -> Undo<T, O> {
        match self.now {
            Some(n) if !n.rect.contains(at) => {
                self.now = None;
                undo(n.phase)
            }
            _ => Undo::Nothing,
        }
    }

    /// A press, a key, the wheel or the window losing the focus: the tip goes, and stays away while the pointer
    /// stays over its part.
    pub fn hide(&mut self) -> Undo<T, O> {
        match self.now.as_mut() {
            Some(n) => undo(std::mem::replace(&mut n.phase, Phase::Quiet)),
            None => Undo::Nothing,
        }
    }

    /// The part `anchor` went, or the pointer left it: its tip goes.
    pub fn gone(&mut self, anchor: K) -> Undo<T, O> {
        match self.now {
            Some(n) if n.anchor == anchor => {
                self.now = None;
                undo(n.phase)
            }
            _ => Undo::Nothing,
        }
    }
}

/// Where a tip of `tip`'s size goes for the pointer at `at` in a window of `window`'s size: right of the pointer
/// and below it, flipped to its left or above it where the window ends there, and kept inside the window. The tip
/// never covers the pointer while the window is taller than the tip and the space below or above it.
pub(crate) fn place(at: Point, tip: Size, window: Size) -> Point {
    let mut x = at.x + RIGHT;
    if x + tip.width > window.width - EDGE {
        x = at.x - BEFORE - tip.width;
    }
    let x = x.min(window.width - EDGE - tip.width).max(EDGE);
    let mut y = at.y + BELOW;
    if y + tip.height > window.height - EDGE {
        y = at.y - BEFORE - tip.height;
    }
    Point::new(x, y.max(EDGE))
}

thread_local! {
    static HOVER: RefCell<Hover<ViewId, TimerToken, ViewId>> = const { RefCell::new(Hover::new()) };
    static COLORS: Cell<Option<RwSignal<Colors>>> = const { Cell::new(None) };
}

fn apply(undo: Undo<TimerToken, ViewId>) {
    match undo {
        Undo::Nothing => {}
        Undo::Cancel(t) => t.cancel(),
        Undo::Remove(o) => remove_overlay(o),
    }
}

/// The tip shown, if any, put away (for the keys a focused box keeps, which the window's root never sees).
pub fn hide() {
    apply(HOVER.with_borrow_mut(|h| h.hide()));
}

/// VS Code's hover: its widget's colours, a 1 px border, a small padding and 12 px text.
fn look(s: Style, c: &Colors) -> Style {
    s.border(1.0)
        .border_color(c.hover_border)
        .border_radius(3.0)
        .padding_horiz(8.0)
        .padding_vert(4.0)
        .background(c.hover_bg)
        .color(c.hover_fg)
        .font_family(super::UI_FONT.clone())
        .font_size(12.0)
        .box_shadow_blur(8.0)
        .box_shadow_h_offset(0.0)
        .box_shadow_v_offset(2.0)
        .box_shadow_color(c.shadow)
}

/// The children of `id` laid out, the rectangle they cover returned (Floem's own way, which it keeps to itself).
fn children_layout(id: ViewId, cx: &mut ComputeLayoutCx) -> Option<Rect> {
    id.children().into_iter().filter_map(|c| cx.compute_view_layout(c)).reduce(|a, b| a.union(b))
}

/// What a part with its tip shown is told every `LOOK` to look whether the pointer is still over it.
struct Look;

/// How often a shown tip looks whether the pointer is still over its part. The pointer leaving the window gives no
/// move, and Floem tells a part it left only when the part counts as under the pointer, which it does not when a
/// view inside it keeps the moves (a drag handle does); what is under the pointer is emptied when it leaves.
const LOOK: Duration = Duration::from_millis(100);

/// Whether the part `id`, or a view inside it, is under the pointer as Floem counts it.
fn under(app: &floem::AppState, id: ViewId) -> bool {
    app.is_hovered(&id) || id.children().into_iter().any(|c| under(app, c))
}

/// A part with its tip.
pub struct Tip {
    id: ViewId,
    tip: Rc<dyn Fn() -> AnyView>,
    origin: Point,
}

/// The part `child` with the tip `tip` makes, as Floem's `tooltip` was called.
pub fn tooltip<V: IntoView + 'static, T: IntoView + 'static>(child: V, tip: impl Fn() -> T + 'static) -> Tip {
    let id = ViewId::new();
    id.set_children(vec![child.into_any()]);
    Tip { id, tip: Rc::new(move || tip().into_any()), origin: Point::ZERO }
        .on_cleanup(move || apply(HOVER.with_borrow_mut(|h| h.gone(id))))
}

/// `child.tooltip(|| view)`, as Floem's extension was called.
pub trait TipExt {
    fn tooltip<V: IntoView + 'static>(self, tip: impl Fn() -> V + 'static) -> Tip;
}

impl<T: IntoView + 'static> TipExt for T {
    fn tooltip<V: IntoView + 'static>(self, tip: impl Fn() -> V + 'static) -> Tip {
        tooltip(self, tip)
    }
}

impl View for Tip {
    fn id(&self) -> ViewId {
        self.id
    }

    fn update(&mut self, cx: &mut UpdateCx, state: Box<dyn std::any::Any>) {
        let id = self.id;
        // Looked again while shown: gone once nothing of the part is under the pointer, else looked at once more.
        if state.is::<Look>() {
            if HOVER.with_borrow(|h| h.shows(id)) {
                if under(cx.app_state(), id) {
                    exec_after(LOOK, move |_| id.update_state(Look));
                } else {
                    apply(HOVER.with_borrow_mut(|h| h.gone(id)));
                }
            }
            return;
        }
        // The timer ran out: the overlay is added here, in this window's update, so it lands in this window.
        let Ok(token) = state.downcast::<TimerToken>() else { return };
        if !under(cx.app_state(), id) {
            apply(HOVER.with_borrow_mut(|h| h.gone(id)));
            return;
        }
        let tip = self.tip.clone();
        HOVER.with_borrow_mut(|h| {
            h.fire(*token, |_, at| {
                exec_after(LOOK, move |_| id.update_state(Look));
                add_overlay(Point::ZERO, move |overlay| {
                    // The tip never takes the pointer: Floem sends the pointer past an overlay that refuses it.
                    overlay.pointer_events(false);
                    let colors = COLORS.get();
                    let content = tip().style(move |s| match colors {
                        Some(c) => look(s, &c.get()),
                        None => s,
                    });
                    Placed::new(content, at)
                })
            })
        });
    }

    fn compute_layout(&mut self, cx: &mut ComputeLayoutCx) -> Option<Rect> {
        self.origin = cx.window_origin();
        children_layout(self.id, cx)
    }

    fn event_before_children(&mut self, cx: &mut EventCx, event: &Event) -> EventPropagation {
        match event {
            Event::PointerMove(e) => {
                if cx.app_state().is_dragging() {
                    return EventPropagation::Continue;
                }
                let at = self.origin + e.pos.to_vec2();
                let rect = Rect::from_origin_size(self.origin, self.id.get_size().unwrap_or_default());
                let id = self.id;
                HOVER.with_borrow_mut(|h| {
                    if h.wants(id, rect, at) {
                        let token = exec_after(DELAY, move |t| id.update_state(t));
                        apply(h.wait(id, rect, at, token));
                    } else {
                        h.follow(id, at);
                    }
                });
            }
            Event::PointerLeave => apply(HOVER.with_borrow_mut(|h| h.gone(self.id))),
            Event::PointerDown(_) | Event::PointerWheel(_) | Event::KeyDown(_) => hide(),
            _ => {}
        }
        EventPropagation::Continue
    }
}

/// The tip in its overlay, drawn where `place` puts it once its size and the window's are known (so it is never
/// drawn first at a place it then leaves).
struct Placed {
    id: ViewId,
    at: Point,
    size: Size,
    window: Size,
}

impl Placed {
    fn new(content: impl IntoView, at: Point) -> Self {
        let id = ViewId::new();
        id.set_children(vec![content.into_any()]);
        Placed { id, at, size: Size::ZERO, window: Size::ZERO }
    }
}

impl View for Placed {
    fn id(&self) -> ViewId {
        self.id
    }

    fn compute_layout(&mut self, cx: &mut ComputeLayoutCx) -> Option<Rect> {
        let rect = children_layout(self.id, cx);
        self.size = self.id.get_size().unwrap_or_default();
        // The overlay's parent is the window's own view, the window's size.
        self.window = self.id.parent().and_then(|o| o.parent_size()).unwrap_or_default();
        rect
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let p = place(self.at, self.size, self.window);
        cx.save();
        cx.offset((p.x, p.y));
        cx.paint_children(self.id);
        cx.restore();
    }
}

/// A window's root: it sees every pointer move before the views under the pointer (which may keep it) and puts the
/// tip away once the pointer has left its part; a press, the wheel, a key it is given and the window losing the
/// focus put it away too. The tips take their colours from `colors`.
pub struct Watch {
    id: ViewId,
}

pub fn window(colors: RwSignal<Colors>, root: impl IntoView) -> Watch {
    COLORS.set(Some(colors));
    let id = ViewId::new();
    id.set_children(vec![root.into_view().style(|s| s.size_full()).into_any()]);
    Watch { id }
}

impl View for Watch {
    fn id(&self) -> ViewId {
        self.id
    }

    fn event_before_children(&mut self, _cx: &mut EventCx, event: &Event) -> EventPropagation {
        match event {
            Event::PointerMove(e) => {
                // One check while a tip is shown or waits, none otherwise.
                apply(HOVER.with_borrow_mut(|h| if h.now.is_some() { h.moved(e.pos) } else { Undo::Nothing }));
            }
            // No PointerLeave here: Floem gives the root one whenever a view under the pointer keeps the move (a
            // drag handle does), the pointer still in the window. The pointer leaving the window is seen by the
            // part (its PointerLeave, or its look every `LOOK`).
            Event::PointerDown(_)
            | Event::PointerUp(_)
            | Event::PointerWheel(_)
            | Event::KeyDown(_)
            | Event::WindowLostFocus => hide(),
            _ => {}
        }
        EventPropagation::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type H = Hover<u32, u32, u32>;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect::new(x, y, x + w, y + h)
    }

    #[test]
    fn a_tip_shows_only_once_its_wait_is_over() {
        let mut h = H::new();
        let button = rect(0.0, 90.0, 48.0, 48.0);
        assert!(h.wants(1, button, Point::new(20.0, 100.0)));
        assert_eq!(h.wait(1, button, Point::new(20.0, 100.0), 7), Undo::Nothing);
        // Moves over the part wait on: no new timer, the tip goes where the pointer is last.
        assert!(!h.wants(1, button, Point::new(23.0, 106.0)));
        h.follow(1, Point::new(23.0, 106.0));
        assert_eq!(h.now.map(|n| n.phase), Some(Phase::Waiting(7)));
        // A timer of another wait does nothing.
        assert!(!h.fire(6, |_, _| 50));
        let mut shown_at = None;
        assert!(h.fire(7, |_, at| {
            shown_at = Some(at);
            50
        }));
        assert_eq!(shown_at, Some(Point::new(23.0, 106.0)));
        assert_eq!(h.now.map(|n| n.phase), Some(Phase::Shown(50)));
        // Fired twice, it is not shown twice.
        assert!(!h.fire(7, |_, _| 51));
    }

    #[test]
    fn a_tip_goes_once_the_pointer_leaves_its_part() {
        let mut h = H::new();
        let button = rect(0.0, 90.0, 48.0, 48.0);
        h.wait(1, button, Point::new(23.0, 106.0), 7);
        h.fire(7, |_, _| 50);
        // Inside the part: it stays.
        assert_eq!(h.moved(Point::new(40.0, 130.0)), Undo::Nothing);
        assert!(h.now.is_some());
        // Anywhere outside, however fast the pointer went: its overlay is taken off.
        assert_eq!(h.moved(Point::new(600.0, 400.0)), Undo::Remove(50));
        assert!(h.now.is_none());
        // A wait the pointer leaves has its timer stopped.
        h.wait(1, button, Point::new(23.0, 106.0), 8);
        assert_eq!(h.moved(Point::new(48.0, 106.0)), Undo::Cancel(8));
        assert!(h.now.is_none());
    }

    #[test]
    fn one_tip_at_a_time() {
        let mut h = H::new();
        let a = rect(0.0, 0.0, 22.0, 22.0);
        let b = rect(22.0, 0.0, 22.0, 22.0);
        h.wait(1, a, Point::new(10.0, 10.0), 7);
        h.fire(7, |_, _| 50);
        // Another part's tip takes the place of the one shown, whose overlay goes.
        assert!(h.wants(2, b, Point::new(30.0, 10.0)));
        assert_eq!(h.wait(2, b, Point::new(30.0, 10.0), 8), Undo::Remove(50));
        assert_eq!(h.now.map(|n| n.anchor), Some(2));
        // A wait in place of a wait stops the first timer.
        assert_eq!(h.wait(1, a, Point::new(10.0, 10.0), 9), Undo::Cancel(8));
    }

    #[test]
    fn the_innermost_part_has_the_tip() {
        let mut h = H::new();
        let tab = rect(100.0, 0.0, 120.0, 35.0);
        let close = rect(196.0, 8.0, 20.0, 20.0);
        let at = Point::new(205.0, 18.0);
        // The tab is given the move first, then its close button, which takes the tip.
        assert!(h.wants(1, tab, at));
        h.wait(1, tab, at, 7);
        assert!(h.wants(2, close, at));
        assert_eq!(h.wait(2, close, at, 8), Undo::Cancel(7));
        // The next move over the button leaves the button's tip alone.
        assert!(!h.wants(1, tab, Point::new(206.0, 18.0)));
        assert!(!h.wants(2, close, Point::new(206.0, 18.0)));
        // Back on the tab itself the button's tip goes and the tab's waits.
        assert_eq!(h.moved(Point::new(150.0, 18.0)), Undo::Cancel(8));
        assert!(h.wants(1, tab, Point::new(150.0, 18.0)));
    }

    #[test]
    fn a_press_puts_the_tip_away_until_the_pointer_leaves() {
        let mut h = H::new();
        let button = rect(0.0, 0.0, 22.0, 22.0);
        h.wait(1, button, Point::new(10.0, 10.0), 7);
        h.fire(7, |_, _| 50);
        assert_eq!(h.hide(), Undo::Remove(50));
        // Still over the part, it does not wait again.
        assert!(!h.wants(1, button, Point::new(11.0, 10.0)));
        assert_eq!(h.hide(), Undo::Nothing);
        // Left and come back, it does.
        h.moved(Point::new(100.0, 100.0));
        assert!(h.wants(1, button, Point::new(11.0, 10.0)));
        // A part gone takes its tip with it, and only its own.
        h.wait(1, button, Point::new(11.0, 10.0), 8);
        assert_eq!(h.gone(2), Undo::Nothing);
        assert_eq!(h.gone(1), Undo::Cancel(8));
    }

    #[test]
    fn a_tip_is_inside_the_window_and_never_under_the_pointer() {
        let window = Size::new(800.0, 600.0);
        for tip in [Size::new(160.0, 24.0), Size::new(420.0, 60.0)] {
            for x in (0..=800).step_by(25) {
                for y in (0..=600).step_by(25) {
                    let at = Point::new(x as f64, y as f64);
                    let p = place(at, tip, window);
                    let r = Rect::from_origin_size(p, tip);
                    assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= window.width && r.y1 <= window.height, "{at:?}");
                    assert!(!r.contains(at), "the tip at {r:?} covers the pointer at {at:?}");
                }
            }
        }
        // Where there is room it is below and right of the pointer.
        assert_eq!(place(Point::new(23.0, 106.0), Size::new(160.0, 24.0), window), Point::new(31.0, 126.0));
        // At the right and bottom edges it is flipped to the pointer's left and above it.
        let p = place(Point::new(790.0, 590.0), Size::new(160.0, 24.0), window);
        assert!(p.x + 160.0 < 790.0 && p.y + 24.0 < 590.0);
    }
}
