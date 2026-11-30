//! Where the IDE's own small windows were last put on the screen, by a key of each (`pet`; a floating view's may
//! take `float:<view>`): the session's `state` says them (`places`, kept for the person by the driver's
//! `ide_places`), and `place_keep{key, x, y}` keeps one. A window opened at its place is first [`clamp`]ed to the
//! monitors there are now, so one kept on a monitor since unplugged, or a screen made smaller, opens on one that is
//! there; [`watch`] does the same once a move or a change of scale has settled, and keeps where it ended.

use std::collections::HashMap;
use std::time::Duration;

use floem::event::EventListener;
use floem::kurbo::{Point, Rect, Size};
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::views::Decorators;
use floem::{IntoView, View as _, WindowIdExt};
use serde_json::{Value, json};

use crate::state::{Send, Ui};

/// How long a window must be still before where it is counts: a drag moves it many times.
const SETTLE: Duration = Duration::from_millis(400);

/// The places as the session said them last, and as this window kept them since.
#[derive(Clone, Copy)]
pub struct Places {
    pub kept: RwSignal<HashMap<String, Point>>,
}

impl crate::ext::State for Places {
    fn new(ui: Ui) -> Self {
        Places { kept: ui.scope.create_rw_signal(HashMap::new()) }
    }
}

/// What it adds to the window's registries: nothing.
pub fn register(_ui: Ui, _send: &Send) {}

/// The places a `state` says, taken in. Left to the parts after it.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if m["type"] == "state"
        && let Some(all) = m["places"].as_object()
    {
        let said: HashMap<String, Point> =
            all.iter().filter_map(|(k, v)| Some((k.clone(), Point::new(v["x"].as_f64()?, v["y"].as_f64()?)))).collect();
        let kept = ui.state::<Places>().kept;
        if kept.with_untracked(|k| *k != said) {
            kept.set(said);
        }
    }
    false
}

/// Where window `key` was last put, if it was.
pub fn kept(ui: Ui, key: &str) -> Option<Point> {
    ui.state::<Places>().kept.with_untracked(|k| k.get(key).copied())
}

/// Window `key` kept at `at`, unless it is there already.
pub fn keep(ui: Ui, send: &Send, key: &str, at: Point) {
    let kept = ui.state::<Places>().kept;
    if kept.with_untracked(|k| k.get(key) == Some(&at)) {
        return;
    }
    kept.update(|k| {
        k.insert(key.to_string(), at);
    });
    send(json!({"type": "place_keep", "key": key, "x": at.x, "y": at.y}));
}

/// Where a window of `size` put at `at` goes so that all of it is on a monitor of `monitors` (each its logical
/// bounds): on the one it shares the most with, else the nearest, pushed in from the edges it is past (to the
/// monitor's top left when it is larger than the monitor). With no monitor known it stays where it is.
pub fn clamp(at: Point, size: Size, monitors: &[Rect]) -> Point {
    let window = Rect::from_origin_size(at, size);
    let real = monitors.iter().filter(|m| m.width() > 0.0 && m.height() > 0.0);
    let shared = |m: &Rect| {
        let i = m.intersect(window);
        if i.width() > 0.0 && i.height() > 0.0 { i.area() } else { 0.0 }
    };
    let far = |m: &Rect| {
        let c = window.center();
        let (dx, dy) = ((m.x0 - c.x).max(c.x - m.x1).max(0.0), (m.y0 - c.y).max(c.y - m.y1).max(0.0));
        dx * dx + dy * dy
    };
    let best = real.clone().max_by(|a, b| shared(a).total_cmp(&shared(b))).filter(|m| shared(m) > 0.0);
    let Some(on) = best.or_else(|| real.min_by(|a, b| far(a).total_cmp(&far(b)))) else { return at };
    Point::new(at.x.min(on.x1 - size.width).max(on.x0), at.y.min(on.y1 - size.height).max(on.y0))
}

/// Window `key`'s place on its monitors: where it was kept, clamped, else `first` given `home` (the monitor that
/// holds the main window, or that window itself when the system names no monitor; the system's first monitor when
/// neither is known), clamped. With nothing known, the screen's origin.
pub fn place_of(
    ui: Ui,
    key: &str,
    size: Size,
    monitors: &[Rect],
    home: Option<Rect>,
    first: impl Fn(Rect) -> Point,
) -> Point {
    let home = home.or_else(|| monitors.first().copied());
    let at = kept(ui, key).or_else(|| home.map(first)).unwrap_or(Point::ZERO);
    clamp(at, size, monitors)
}

/// `view`, the root of window `key`'s window: once a move or a change of scale (which resizes it) has settled, the
/// window is pulled onto a monitor if it went past one, and where it ended is kept. The count of moves lives in the
/// window's long-lived scope, a number for each window opened.
pub fn watch(ui: Ui, send: Send, key: &'static str, view: impl IntoView + 'static) -> impl IntoView {
    let moves = ui.scope.create_rw_signal(0u64);
    let view = view.into_view();
    let id = view.id();
    let settle = move || {
        let n = moves.get_untracked() + 1;
        moves.set(n);
        let send = send.clone();
        floem::action::exec_after(SETTLE, move |_| {
            if moves.get_untracked() != n {
                return;
            }
            let Some(w) = id.window_id() else { return };
            let (Some(b), monitors) = (w.bounds_on_screen_including_frame(), w.all_monitor_bounds()) else { return };
            let to = clamp(b.origin(), b.size(), &monitors);
            if to.distance(b.origin()) > 0.5 {
                w.set_outer_location(to);
            }
            keep(ui, &send, key, to);
        });
    };
    let again = settle.clone();
    view.on_event_cont(EventListener::WindowMoved, move |_| settle())
        .on_event_cont(EventListener::WindowResized, move |_| again())
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Size = Size::new(320.0, 420.0);

    #[test]
    fn a_window_is_kept_whole_on_a_monitor_there_is_now() {
        let one = [Rect::new(0.0, 0.0, 1920.0, 1080.0)];
        // On the monitor: where it is.
        assert_eq!(clamp(Point::new(1500.0, 40.0), W, &one), Point::new(1500.0, 40.0));
        // Past its right and bottom edges, or above and left of it: pushed in.
        assert_eq!(clamp(Point::new(1800.0, 900.0), W, &one), Point::new(1600.0, 660.0));
        assert_eq!(clamp(Point::new(-50.0, -20.0), W, &one), Point::new(0.0, 0.0));
        // Kept on a monitor to the right that was since unplugged: onto the one there is.
        assert_eq!(clamp(Point::new(2500.0, 100.0), W, &one), Point::new(1600.0, 100.0));
        // The screen made smaller (1920 x 1080 to 1024 x 768): on what is left of it.
        assert_eq!(
            clamp(Point::new(1500.0, 600.0), W, &[Rect::new(0.0, 0.0, 1024.0, 768.0)]),
            Point::new(704.0, 348.0)
        );
        // Two monitors, one to the left of the first at negative coordinates: it stays on the one it is on, and one
        // across the seam goes to the one it shares the most with.
        let two = [Rect::new(0.0, 0.0, 1920.0, 1080.0), Rect::new(-1280.0, 0.0, 0.0, 1024.0)];
        assert_eq!(clamp(Point::new(-900.0, 50.0), W, &two), Point::new(-900.0, 50.0));
        assert_eq!(clamp(Point::new(-100.0, 50.0), W, &two), Point::new(0.0, 50.0));
        assert_eq!(clamp(Point::new(-250.0, 50.0), W, &two), Point::new(-320.0, 50.0));
        // Below both: onto the nearest.
        assert_eq!(clamp(Point::new(-1000.0, 3000.0), W, &two), Point::new(-1000.0, 604.0));
        // Larger than its monitor: at the monitor's top left.
        assert_eq!(
            clamp(Point::new(30.0, 30.0), Size::new(800.0, 900.0), &[Rect::new(0.0, 0.0, 640.0, 480.0)]),
            Point::ZERO
        );
        // No monitor known (a platform that lists none), or only empty ones: left where it is.
        assert_eq!(clamp(Point::new(5000.0, 5000.0), W, &[]), Point::new(5000.0, 5000.0));
        assert_eq!(clamp(Point::new(5000.0, 5000.0), W, &[Rect::ZERO]), Point::new(5000.0, 5000.0));
    }

    #[test]
    fn a_place_said_by_the_session_is_read_and_one_kept_is_sent_once() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let monitors = [Rect::new(0.0, 0.0, 1920.0, 1080.0)];
        let first = |m: Rect| Point::new(m.x1 - 344.0, m.y0 + 48.0);
        // Never kept: its first place.
        assert_eq!(place_of(ui, "pet", W, &monitors, None, first), Point::new(1576.0, 48.0));
        // On two monitors, the one that holds the main window, whichever the system lists first.
        let two = [Rect::new(0.0, 0.0, 1920.0, 1080.0), Rect::new(1920.0, 0.0, 3840.0, 1080.0)];
        assert_eq!(place_of(ui, "pet", W, &two, Some(two[1]), first), Point::new(3496.0, 48.0));
        // No monitor named: in from the main window's own corner; nothing known: on the screen, not left of it.
        let main = Rect::new(100.0, 100.0, 1100.0, 900.0);
        assert_eq!(place_of(ui, "pet", W, &[], Some(main), first), Point::new(756.0, 148.0));
        assert_eq!(place_of(ui, "pet", W, &[], None, first), Point::ZERO);
        take(ui, &json!({"type": "state", "places": {"pet": {"x": 2600, "y": 70}, "bad": {"x": "1"}}}), &send);
        assert_eq!(kept(ui, "pet"), Some(Point::new(2600.0, 70.0)));
        assert_eq!(kept(ui, "bad"), None);
        // Kept where a monitor was: clamped onto the one there is.
        assert_eq!(place_of(ui, "pet", W, &monitors, None, first), Point::new(1600.0, 70.0));
        keep(ui, &send, "pet", Point::new(10.0, 20.0));
        keep(ui, &send, "pet", Point::new(10.0, 20.0));
        assert_eq!(*said.borrow(), vec![json!({"type": "place_keep", "key": "pet", "x": 10.0, "y": 20.0})]);
        assert_eq!(kept(ui, "pet"), Some(Point::new(10.0, 20.0)));
    }
}
