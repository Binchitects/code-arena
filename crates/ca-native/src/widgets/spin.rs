//! A spinner: three quarters of a ring that turns, painted as a curve of its own. Every busy mark of the window is
//! this one view (the tool cards, the status bar, the tasks, the jobs, the chat being opened, a sync), so a change
//! of how a spinner looks or turns is made here once.
//!
//! It used to be the "loading" codicon with the style's `rotate`. The GPU renderer cannot turn text: it drew the
//! turned glyph moved and blown up, a large grey arc over the chat while the agent worked. A painted curve turns
//! the same on every renderer.

use std::f64::consts::{FRAC_PI_2, TAU};

use floem::context::PaintCx;
use floem::kurbo::{Arc, Cap, Point, Stroke};
use floem::peniko::Color;
use floem::views::Decorators;
use floem::{View, ViewId};
use floem_renderer::Renderer as _;

/// The part of the ring drawn: three quarters, as the codicon's.
const SWEEP: f64 = TAU * 0.75;

/// Where the arc starts at a tick: a twelfth of a turn each tick, from the top; still (the top) when `turn` is none,
/// as when motion is reduced.
pub fn start_at(turn: Option<u64>) -> f64 {
    -FRAC_PI_2 + turn.map_or(0.0, |t| (t % 12) as f64 * TAU / 12.0)
}

/// The arc a spinner `size` pixels square draws in `r` at a tick: its line `width` apart from the arc itself.
fn arc(r: floem::kurbo::Rect, size: f64, turn: Option<u64>) -> (Arc, f64) {
    let center = Point::new(r.x0 + r.width() / 2.0, r.y0 + r.height() / 2.0);
    let width = (size / 8.0).max(1.5);
    let radius = (size / 2.0 - width).max(1.0);
    (Arc::new(center, (radius, radius), start_at(turn), SWEEP, 0.0), width)
}

struct Spinner {
    id: ViewId,
    size: f64,
    turn: Box<dyn Fn() -> Option<u64>>,
    colour: Box<dyn Fn() -> Color>,
}

impl View for Spinner {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let (arc, width) = arc(self.id.get_content_rect(), self.size, (self.turn)());
        cx.stroke(&arc, (self.colour)(), &Stroke::new(width).with_caps(Cap::Round));
    }
}

/// A spinner `size` pixels square, turned by `turn` (a tick that grows, or none to stand still), drawn in
/// `colour`. Both are read while painting: the spinner is painted again when either changes.
pub fn spinner(
    size: f64,
    turn: impl Fn() -> Option<u64> + 'static,
    colour: impl Fn() -> Color + 'static,
) -> impl floem::IntoView {
    let id = ViewId::new();
    let turn: std::rc::Rc<dyn Fn() -> Option<u64>> = std::rc::Rc::new(turn);
    let colour: std::rc::Rc<dyn Fn() -> Color> = std::rc::Rc::new(colour);
    {
        let (turn, colour) = (turn.clone(), colour.clone());
        floem::reactive::create_effect(move |_| {
            turn();
            colour();
            id.request_paint();
        });
    }
    Spinner { id, size, turn: Box::new(move || turn()), colour: Box::new(move || colour()) }
        .style(move |s| s.width(size).height(size).flex_shrink(0.0_f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spinner_turns_a_twelfth_a_tick_and_stands_at_the_top_when_still() {
        assert_eq!(start_at(None), -FRAC_PI_2);
        assert_eq!(start_at(Some(0)), -FRAC_PI_2);
        assert!((start_at(Some(3)) - 0.0).abs() < 1e-9);
        assert_eq!(start_at(Some(12)), start_at(Some(0)));
        assert_eq!(start_at(Some(25)), start_at(Some(1)));
    }

    /// The GPU renderer strokes the arc as the pieces `stroke_pieces` gives. It once cut the arc at a tolerance of 0,
    /// which is `usize::MAX` pieces: the first paint of a spinner never ended and the window stopped drawing.
    #[test]
    fn a_spinner_is_stroked_on_the_gpu_as_a_few_finite_pieces_near_its_ring() {
        use floem_vger_renderer::{Piece, stroke_pieces};
        for size in [8.0, 12.0, 14.0, 16.0, 24.0, 64.0] {
            for turn in [None, Some(0), Some(5), Some(11)] {
                let rect = floem::kurbo::Rect::new(100.0, 40.0, 100.0 + size, 40.0 + size);
                let (arc, _) = arc(rect, size, turn);
                let mut pieces = 0;
                stroke_pieces(&arc, |piece| {
                    pieces += 1;
                    assert!(pieces <= 64, "a {size} px spinner is cut into more than 64 pieces");
                    let points = match piece {
                        Piece::Line(l) => vec![l.p0, l.p1],
                        Piece::Quad(q) => vec![q.p0, q.p1, q.p2],
                    };
                    for p in points {
                        assert!(p.x.is_finite() && p.y.is_finite(), "{p:?}");
                        // On or near the ring: a control point stands off the circle, a little.
                        let off = (p - arc.center).hypot();
                        assert!(off <= arc.radii.x * 1.5 + 1.0, "{p:?} is {off} from the centre");
                    }
                });
                assert!(pieces >= 2, "a {size} px spinner is {pieces} pieces");
            }
        }
    }
}
