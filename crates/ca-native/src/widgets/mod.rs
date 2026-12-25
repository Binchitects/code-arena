//! The workbench's small parts drawn as VS Code draws them: its action buttons (24 px, rounded, a hover background),
//! its buttons, its section and view titles, and the sash a part is resized by. Its larger shared parts are this
//! file's children: the quick pick (`quick`), the dialogs (`dialog`), the toasts and the notifications' list
//! (`toast`), the tree of many rows (`tree`), the menu opened at a place (`popup`) and the
//! tooltips (`tip`).

use std::cell::Cell;
use std::rc::Rc;

use floem::action::add_overlay;
use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::{Point, Size};
use floem::peniko::Color;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate};
use floem::style::{CursorStyle, Style};
use floem::text::{Attrs, AttrsList, FamilyOwned, TextLayout, Weight};
use floem::views::{Decorators, container, empty, label};
use floem::{AnyView, IntoView, View, ViewId};

use crate::colors::Colors;
use crate::icons::icon;
use crate::state::Ui;

pub mod dialog;
pub mod form;
pub mod look;
pub mod popup;
pub mod quick;
pub mod spin;
pub mod tip;
pub mod toast;
pub mod tree;

/// VS Code's fonts on each system, the first of them this machine has (the text drawn takes one family only).
pub(crate) const UI_FONTS: &[&str] =
    &["Segoe UI", "SF Pro Text", "Ubuntu Sans", "Ubuntu", "Cantarell", "Noto Sans", "DejaVu Sans"];
pub(crate) const MONO_FONTS: &[&str] =
    &["Consolas", "Menlo", "Droid Sans Mono", "DejaVu Sans Mono", "Ubuntu Mono", "Liberation Mono"];

fn installed(names: &[&str], or: &str) -> String {
    let fonts = floem::text::FONT_SYSTEM.lock();
    let has = |n: &str| fonts.db().faces().any(|f| f.families.iter().any(|(name, _)| name == n));
    names.iter().find(|n| has(n)).map(|n| n.to_string()).unwrap_or_else(|| or.to_string())
}

pub static UI_FONT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| installed(UI_FONTS, "sans-serif"));
pub static MONO_FONT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| installed(MONO_FONTS, "monospace"));

/// Whether this machine has an italic face of normal width: text asked in italics without one has no font to be
/// drawn with (the text system finds none and stops the window), so it is drawn upright then.
pub static ITALIC: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
    let fonts = floem::text::FONT_SYSTEM.lock();
    fonts.db().faces().any(|f| f.style == floem::text::Style::Italic && f.stretch == floem::text::Stretch::Normal)
});

/// The weight VS Code gives headings (600), or bold where the UI font has no semibold face: asked for a weight its
/// family lacks, the text system picks the nearest weight of any family, so headings came out in the mono font.
pub static SEMIBOLD: std::sync::LazyLock<floem::text::Weight> = std::sync::LazyLock::new(|| {
    let ui = UI_FONT.as_str();
    let fonts = floem::text::FONT_SYSTEM.lock();
    let has = fonts
        .db()
        .faces()
        .any(|f| f.weight == floem::text::Weight::SEMIBOLD && f.families.iter().any(|(name, _)| name == ui));
    if has { floem::text::Weight::SEMIBOLD } else { floem::text::Weight::BOLD }
});

pub type Theme = RwSignal<Colors>;

/// A control worked by the pointer and by the keys: Tab and Shift+Tab reach it, Enter and Space press it as a click
/// does. A click does not give it the keys, so they stay with the part it is in. Give it a ring with
/// `look::focus_ring`. A part that takes every key itself (a `cover`, a dialog) must move its own focus.
pub fn pressable(view: impl IntoView, on: impl Fn() + 'static) -> impl IntoView {
    pressable_by(view, move |_| on())
}

/// What pressed a control: a click of the pointer's, or Enter or Space on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Pointer,
    Keys,
}

/// `pressable`, told what pressed it each time.
pub fn pressable_by(view: impl IntoView, on: impl Fn(By) + 'static) -> impl IntoView {
    let view = view.into_view();
    view.id().tab_focusable();
    // A press takes the keys off the view that had them (Floem's rule), and no part holds them here; the view that
    // had them is noted as the press comes, and given them again once the click is done.
    let had = Rc::new(Cell::new(None));
    let noted = had.clone();
    view.on_event_cont(EventListener::PointerDown, move |_| noted.set(floem::action::focused_view()))
        .on_click_stop(move |e| {
            // Floem clicks with the pointer's release, or with the key that presses.
            on(if matches!(e, Event::KeyDown(_)) { By::Keys } else { By::Pointer });
            keep_keys(had.take());
        })
        .on_event(EventListener::KeyDown, |e| match e {
            // Floem has pressed it already; the key goes no further, to a binding of the workbench's.
            Event::KeyDown(k) if presses(&k.key.logical_key) => EventPropagation::Stop,
            _ => EventPropagation::Continue,
        })
}

thread_local! {
    /// The inputs of the palette and of the quick picks: a press elsewhere closes them, so it does not give them the
    /// keys back (`keep_keys`).
    static MODAL_INPUTS: std::cell::RefCell<Vec<ViewId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Notes an input that closes on a press elsewhere (its keys are not given back to it).
pub fn modal_input(id: ViewId) {
    MODAL_INPUTS.with(|m| {
        let mut m = m.borrow_mut();
        if !m.contains(&id) {
            // The quick pick builds its input afresh each time: the old ones are gone.
            if m.len() >= 8 {
                m.remove(0);
            }
            m.push(id);
        }
    });
}

/// The view that had the keys when a button was pressed has them again, if nothing took them meanwhile (the click's
/// action may have: a menu, a dialog) and it is still shown: a button of the title bar or of a toolbar leaves the
/// terminal, the editor or the box typed in as it was.
fn keep_keys(had: Option<ViewId>) {
    let Some(view) = had else { return };
    if MODAL_INPUTS.with(|m| m.borrow().contains(&view)) {
        return;
    }
    floem::action::exec_after(std::time::Duration::ZERO, move |_| {
        if floem::action::focused_view().is_none() && !view.is_hidden_recursive() {
            view.request_focus();
        }
    });
}

/// Whether a key is one that presses the control it is on: Floem presses on these with any modifiers held, so a
/// chord of them goes no further either, or it would do two things.
fn presses(key: &Key) -> bool {
    matches!(key, Key::Named(NamedKey::Enter | NamedKey::Space))
}

/// An action's 24 px rounded square, with its ring.
fn square(s: Style, c: &Colors) -> Style {
    let s = s
        .width(look::H_MD)
        .height(look::H_MD)
        .items_center()
        .justify_center()
        .border_radius(look::R_MD)
        .cursor(CursorStyle::Pointer);
    look::focus_ring(s, c)
}

/// The theme's hover and a firmer pressed background.
fn hovered(s: Style, c: &Colors) -> Style {
    let hover = c.toolbar_hover;
    s.hover(move |s| s.background(hover)).active(move |s| s.background(look::pressed(hover)))
}

/// A toolbar action: a 16 px codicon in a 24 px rounded square, with the theme's hover and a firmer pressed background.
pub fn action(t: Theme, name: &'static str, on: impl Fn() + 'static) -> impl IntoView {
    action_by(t, name, move |_| on())
}

/// `action`, told what pressed it each time.
pub fn action_by(t: Theme, name: &'static str, on: impl Fn(By) + 'static) -> impl IntoView {
    pressable_by(container(icon(name, look::ICON)), on).style(move |s| {
        let c = t.get();
        hovered(square(s, &c), &c).color(c.icon)
    })
}

/// The same, greyed out while `dim` says so (as VS Code draws a disabled action), still pressable to say why.
pub fn action_dim(
    t: Theme,
    name: &'static str,
    dim: impl Fn() -> bool + 'static,
    on: impl Fn() + 'static,
) -> impl IntoView {
    let dim = std::rc::Rc::new(dim);
    let shade = dim.clone();
    // Mixed into the side bar's background, since a glyph's own transparency is not drawn by every renderer.
    let glyph = icon(name, look::ICON).style(move |s| {
        let c = t.get();
        s.color(if shade() { mix(c.icon, c.side_bg, look::DISABLED) } else { c.icon })
    });
    pressable(container(glyph), on).style(move |s| {
        let c = t.get();
        square(s, &c).apply_if(!dim(), |s| hovered(s, &c))
    })
}

/// The same, drawn only while `on` is true (the action lit, as the layout buttons when their part is shown).
pub fn action_lit(t: Theme, name: impl Fn() -> &'static str + 'static, on: impl Fn() + 'static) -> impl IntoView {
    let shown = floem::views::dyn_container(name, move |n| icon(n, look::ICON));
    pressable(container(shown), on).style(move |s| {
        let c = t.get();
        hovered(square(s, &c), &c).color(c.icon)
    })
}

/// An option of a search box (Match Case, Use Regular Expression): a 20 px square, lit while it is on.
pub fn toggle(t: Theme, name: &'static str, on: RwSignal<bool>, tip: &'static str) -> impl IntoView {
    let button = pressable(container(icon(name, look::ICON)), move || on.update(|b| *b = !*b))
        .style(move |s| toggle_look(s, &t.get(), on.get()));
    crate::widgets::tip::tooltip(button, move || label(move || tip))
}

fn toggle_look(s: Style, c: &Colors, lit: bool) -> Style {
    let s = s
        .width(look::H_SM)
        .height(look::H_SM)
        .items_center()
        .justify_center()
        .border(1.0)
        .border_radius(look::R_SM)
        .font_size(look::TEXT_SM)
        .cursor(CursorStyle::Pointer)
        .selectable(false)
        // The theme's inputOption.active* while it is on.
        .border_color(if lit { c.option_border } else { Color::TRANSPARENT })
        .background(if lit { c.option_bg } else { Color::TRANSPARENT })
        .color(if lit { c.option_fg } else { c.input_fg });
    look::focus_ring(hovered(s, c), c)
}

/// A button: the primary one (`button.background`) or the secondary.
pub fn button(t: Theme, text: &'static str, primary: bool, on: impl Fn() + 'static) -> impl IntoView {
    pressable(label(move || text), on).style(move |s| button_look(s, &t.get(), primary))
}

fn button_look(s: Style, c: &Colors, primary: bool) -> Style {
    let (bg, fg, hover) = if primary {
        (c.button_bg, c.button_fg, c.button_hover)
    } else {
        (c.button2_bg, c.button2_fg, c.button2_hover)
    };
    // A 1 px button.border, rounded as the other controls, a little taller than VS Code's for a surer target.
    let s = s
        .height(look::H_LG)
        .items_center()
        .justify_center()
        .padding_horiz(look::PAD_BUTTON)
        .border(1.0)
        .border_color(c.button_border)
        .border_radius(look::R_MD)
        .font_size(look::TEXT)
        .background(bg)
        .color(fg)
        .cursor(CursorStyle::Pointer)
        .selectable(false)
        .hover(move |s| s.background(hover))
        .active(move |s| s.background(mix(hover, Color::rgb8(0, 0, 0), 0.18)));
    if primary { look::focus_ring_on_accent(s, c) } else { look::focus_ring(s, c) }
}

/// VS Code's small uppercase titles (the side bar's "EXPLORER", a panel's tabs): 11 px.
pub fn caps(s: Style) -> Style {
    s.font_size(11.0).selectable(false)
}

/// A tab of a pane, as VS Code's workbench draws the panel's (TERMINAL, OUTPUT), a view's and an editor's scopes
/// (the settings editor's User and Workspace): no box, its `words` in `panelTitle.inactiveForeground` laid on
/// `ground` (a text's own transparency is not drawn by every renderer) and brighter under the pointer, the shown one
/// (`on`) in `panelTitle.activeForeground` over a 1 px `panelTitle.activeBorder` line as wide as its words. Its words
/// are centred on the header's middle, where its title and actions are, the line under them; it is as tall as its
/// header (35 px in a pane's), with 10 px at either side, all of it the target, and takes the keys with the focus
/// ring. A strip with a line of its own under it (the settings editor's) has its tabs at its `edge`: their line on
/// it. What a click or a key does is the caller's (`pressable`, or a drag handle and `pressed_by_keys`).
pub fn pane_tab(
    t: Theme,
    words: impl IntoView + 'static,
    on: impl Fn() -> bool + 'static,
    ground: fn(&Colors) -> Color,
    edge: bool,
) -> impl IntoView {
    let on = Rc::new(on);
    let lit = on.clone();
    let words = words.into_view();
    let underline = empty().style(move |s| {
        let c = t.get();
        s.height(1.0).width_full().background(if lit() { c.panel_title_border } else { Color::TRANSPARENT })
    });
    // The line's room (gap and line) is given above the words as well, so that the words sit on the middle; at the
    // `edge`, the line is the tab's foot, on the strip's own line.
    let inner =
        floem::views::v_stack((words, underline)).style(move |s| s.gap(4.0).padding_top(if edge { 0.0 } else { 5.0 }));
    let view = container(inner);
    view.id().tab_focusable();
    view.style(move |s| {
        let c = t.get();
        let active = c.panel_title;
        let s = s
            .height_full()
            .flex_shrink(0.0_f32)
            .flex_col()
            .items_center()
            .apply_if(!edge, |s| s.justify_center())
            .apply_if(edge, |s| s.justify_end())
            .padding_horiz(10.0)
            .border_radius(look::R_SM)
            .cursor(CursorStyle::Pointer)
            .selectable(false);
        let s = if on() {
            s.color(active)
        } else {
            s.color(laid(c.panel_title_inactive, ground(&c))).hover(move |s| s.color(active))
        };
        look::focus_ring(s, &c)
    })
}

/// A colour with an alpha of its own as it looks laid on `ground`, opaque.
pub fn laid(c: Color, ground: Color) -> Color {
    let solid = |c: Color| Color::rgb8(c.r, c.g, c.b);
    mix(solid(c), solid(ground), 1.0 - f64::from(c.a) / 255.0)
}

/// Enter or Space on a view that takes the keys does `on` (for a tab whose click is a drag handle's).
pub fn pressed_by_keys<V: View + 'static>(view: V, on: impl Fn() + 'static) -> V {
    view.on_event(EventListener::KeyDown, move |e| match e {
        Event::KeyDown(k) if presses(&k.key.logical_key) && k.modifiers.is_empty() => {
            on();
            EventPropagation::Stop
        }
        _ => EventPropagation::Continue,
    })
}

/// A text input's own background and border kept while it is pointed at or has the keys: floem's theme turns a
/// hovered input near white (its light grey text then hard to read) and a focused one's border purple. `border` is
/// the border's colour while it has the keys, as the input has none of its own when it is None.
pub fn steady_input(s: Style, background: Color, border: Option<Color>) -> Style {
    s.hover(|s| s.background(background)).focus(|s| {
        let s = s.hover(|s| s.background(background));
        match border {
            Some(c) => s.border_color(c),
            None => s.border(0.0),
        }
    })
}

/// A view drawn only inside its own bounds: floem's text input draws a placeholder longer than itself on past its
/// border, over what is beside it.
pub fn clipped(view: impl IntoView + 'static) -> Clipped {
    let id = ViewId::new();
    id.set_children(vec![view.into_any()]);
    Clipped { id }
}

pub struct Clipped {
    id: ViewId,
}

impl View for Clipped {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut floem::context::PaintCx) {
        let Some(size) = self.id.get_size() else { return };
        cx.save();
        cx.clip(&floem::kurbo::Rect::from_origin_size(Point::ZERO, size));
        cx.paint_children(self.id);
        cx.restore();
    }
}

pub fn bold(s: Style) -> Style {
    s.font_weight(Weight::BOLD)
}

/// A sash: the 6 px strip between two parts that resizes them, lit in `sash.hoverBorder` while it is pointed at or
/// dragged. It follows the pointer exactly: `to` gets the size the part would have, its size when the drag began
/// and how far the pointer has gone since (across when `vertical`, else down, `sign` -1 when the part grows the
/// other way), in the window's pixels.
pub fn sash(t: Theme, vertical: bool, sign: f64, size: RwSignal<f64>, to: impl Fn(f64) + 'static) -> impl IntoView {
    let to = std::rc::Rc::new(to);
    let again = to.clone();
    let down = RwSignal::new(None::<(f64, f64)>);
    let lit = RwSignal::new(false);
    let view = empty();
    let id = view.id();
    // Where the pointer is in the window: the sash's own place in it and the pointer's in the sash.
    let at = move |p: floem::kurbo::Point| {
        let o = id.layout_rect().origin();
        if vertical { o.x + p.x } else { o.y + p.y }
    };
    view.on_event_stop(EventListener::PointerDown, move |e| {
        if let Event::PointerDown(p) = e {
            down.set(Some((at(p.pos), size.get_untracked())));
            id.request_active();
        }
    })
    .on_event_stop(EventListener::PointerMove, move |e| {
        if let (Event::PointerMove(p), Some((from, start))) = (e, down.get_untracked()) {
            to(start + sign * (at(p.pos) - from));
        }
    })
    .on_event_stop(EventListener::PointerUp, move |_| down.set(None))
    .on_double_click_stop(move |_| again(f64::NAN))
    .on_event_cont(EventListener::PointerEnter, move |_| lit.set(true))
    .on_event_cont(EventListener::PointerLeave, move |_| lit.set(false))
    .style(move |s| {
        let c = t.get();
        let on = lit.get() || down.get().is_some();
        let s = if vertical {
            s.width(6.0).height_full().margin_horiz(-3.0).cursor(CursorStyle::ColResize)
        } else {
            s.height(6.0).width_full().margin_vert(-3.0).cursor(CursorStyle::RowResize)
        };
        s.z_index(10).background(if on { c.sash } else { Color::TRANSPARENT })
    })
}

/// A part's 1 px border on one side, in its colour.
pub fn line(s: Style, colour: Color, side: char) -> Style {
    let s = s.border_color(colour);
    match side {
        'l' => s.border_left(1.0),
        'r' => s.border_right(1.0),
        't' => s.border_top(1.0),
        _ => s.border_bottom(1.0),
    }
}

/// A colour between two others: `a` at 0, `b` at 1. For a dimmed text on a known background (a text's own
/// transparency is not drawn by every renderer).
pub fn mix(a: Color, b: Color, t: f64) -> Color {
    let of = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t.clamp(0.0, 1.0)).round() as u8;
    Color::rgba8(of(a.r, b.r), of(a.g, b.g), of(a.b, b.b), of(a.a, b.a))
}

/// The size of the window a view is in (a view may float in a window of its own); the main window's when no view
/// is given, or it is not laid out yet.
pub fn window_size(ui: Ui, of: Option<ViewId>) -> Size {
    let mut top = of;
    while let Some(p) = top.and_then(|t| t.parent()) {
        top = Some(p);
    }
    let size = top.and_then(|t| t.get_size()).filter(|s| s.width > 0.0 && s.height > 0.0);
    size.or_else(|| if of.is_none() { crate::pet::asked_in() } else { None }).unwrap_or_else(|| {
        let (w, h) = ui.window.get_untracked();
        Size::new(w, h)
    })
}

/// How wide a text is drawn in the window's font at a size.
pub fn text_width(text: &str, size: f32) -> f64 {
    let family: Vec<FamilyOwned> = FamilyOwned::parse_list(&UI_FONT).collect();
    let mut layout = TextLayout::new();
    layout.set_text(text, AttrsList::new(Attrs::new().family(&family).font_size(size)));
    layout.size().width
}

/// What gives a cover its keys back (a press takes them from whatever had them).
pub type Keep = Rc<dyn Fn()>;

/// A layer over the whole of the window an event is being taken in (an overlay of the window's, so it is over
/// every part of it and has the pointer first), with `body` in it: for a menu opened at a place and for a dialog.
/// The layer has the keys while it is there, each given to `key` and none going on to the workbench's own; a press
/// that no part of the body takes is a press outside it, and calls `outside` (each solid part of the body is made
/// with `solid`, which takes the press). `size` is the window's, and the layer goes with the main window when that
/// is given another size ([`cover_size`]). It is outside the workbench's own view, so it sets its font and colours
/// itself. Removed with Floem's `remove_overlay` and the id this gives.
pub fn cover(
    ui: Ui,
    size: Size,
    dim: bool,
    key: impl Fn(&Key, Modifiers) + 'static,
    outside: impl Fn() + 'static,
    body: impl FnOnce(Keep) -> AnyView + 'static,
) -> ViewId {
    let t = ui.colors;
    let then = ui.window.get_untracked();
    add_overlay(Point::ZERO, move |_| {
        let me = Rc::new(Cell::new(None::<ViewId>));
        let keep: Keep = {
            let me = me.clone();
            Rc::new(move || {
                if let Some(id) = me.get() {
                    id.request_focus();
                }
            })
        };
        let layer = container(body(keep)).keyboard_navigable();
        let id = layer.id();
        me.set(Some(id));
        id.request_focus();
        layer
            .on_event_stop(EventListener::KeyDown, move |e| {
                if let Event::KeyDown(k) = e {
                    key(&k.key.logical_key, k.modifiers);
                }
            })
            .on_event_stop(EventListener::PointerDown, move |_| outside())
            // Nothing under it is pointed at or scrolled while it is there.
            .on_event_stop(EventListener::PointerMove, |_| {})
            .on_event_stop(EventListener::PointerWheel, |_| {})
            .style(move |s| {
                let c = t.get();
                let size = cover_size(size, then, ui.window.get());
                // A little short of the window: an overlay that reaches the window's edge is drawn moved.
                s.width(size.width - 6.0)
                    .height(size.height - 6.0)
                    .font_family(UI_FONT.clone())
                    .font_size(13.0)
                    .color(c.fg)
                    .apply_if(dim, |s| s.background(look::scrim()))
            })
    })
}

/// The size of a cover made at `made` while the main window was `then` and is `now`. One made over the main window
/// goes with it: a desktop gives a window just opened another size (GNOME fills the screen with one nearly as large),
/// and the first start's question is open by then. Left at its first size it did not dim the whole window, and where
/// it was higher than the window it was drawn moved, so that no press met what it showed. A cover in a view's own
/// window keeps the size it was made with.
fn cover_size(made: Size, then: (f64, f64), now: (f64, f64)) -> Size {
    if made == Size::new(then.0, then.1) && now.0 > 0.0 && now.1 > 0.0 { Size::new(now.0, now.1) } else { made }
}

/// A solid part of a cover's body (a menu, a dialog's box): a press on it is not a press outside, and the cover
/// keeps its keys.
pub fn solid(part: impl IntoView + 'static, keep: Keep) -> impl IntoView {
    part.into_view().on_event_stop(EventListener::PointerDown, move |_| keep())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cover_over_the_main_window_goes_with_it_and_one_in_a_views_own_window_keeps_its_size() {
        let asked = (1280.0, 800.0);
        // The first start's question: open before the desktop gave the window its size.
        assert_eq!(cover_size(Size::new(1280.0, 800.0), asked, (1366.0, 736.0)), Size::new(1366.0, 736.0));
        assert_eq!(cover_size(Size::new(1280.0, 800.0), asked, asked), Size::new(1280.0, 800.0));
        // A view in a window of its own: the main window's size is not its own.
        assert_eq!(cover_size(Size::new(640.0, 480.0), asked, (1366.0, 736.0)), Size::new(640.0, 480.0));
        // A window not laid out says nothing.
        assert_eq!(cover_size(Size::new(1280.0, 800.0), asked, (0.0, 0.0)), Size::new(1280.0, 800.0));
    }

    #[test]
    fn a_colour_between_two_is_nearer_the_one_it_is_mixed_towards() {
        let (fg, bg) = (Color::rgb8(204, 204, 204), Color::rgb8(37, 37, 38));
        assert_eq!(mix(fg, bg, 0.0), fg);
        assert_eq!(mix(fg, bg, 1.0), bg);
        assert_eq!(mix(fg, bg, 0.6), Color::rgb8(104, 104, 104));
        assert_eq!(mix(fg, bg, 7.0), bg, "no further than the other colour");
        assert_eq!(mix(Color::rgba8(0, 0, 0, 0), Color::rgba8(0, 0, 0, 255), 0.5).a, 128);
    }

    #[test]
    fn the_shared_controls_are_reached_by_the_keys_and_show_where_they_are() {
        use floem::reactive::create_rw_signal;
        use floem::style::{Height, Outline, OutlineColor, StyleSelector};

        let t = create_rw_signal(Colors::of(&ca_themes::chosen(&ca_themes::built_in(), "code-arena-dark", true)));
        let on = || {};
        let controls: [AnyView; 4] = [
            action(t, "close", on).into_any(),
            action_dim(t, "close", || true, on).into_any(),
            action_lit(t, || "close", on).into_any(),
            button(t, "Save", true, on).into_any(),
        ];
        for view in &controls {
            assert!(view.id().asked_tab_focus(), "Tab does not reach it");
        }
        let c = t.get_untracked();
        for s in [square(Style::new(), &c), toggle_look(Style::new(), &c, false), button_look(Style::new(), &c, false)]
        {
            assert_eq!(s.get(Outline).0.width, 0.0, "no ring without the keys");
            let keys = s.apply_selectors(&[StyleSelector::FocusVisible]);
            assert_eq!(keys.get(Outline).0.width, look::RING);
            assert_eq!(keys.get(OutlineColor), floem::peniko::Brush::Solid(c.focus));
        }
        let primary = button_look(Style::new(), &c, true);
        assert_eq!(primary.get(Height), floem::unit::PxPctAuto::Px(look::H_LG));
        assert_ne!(primary.get(OutlineColor), floem::peniko::Brush::Solid(c.button_bg), "a ring that shows");
    }

    #[test]
    fn the_shared_parts_take_their_radii_and_shadows_from_the_look() {
        let sources = [
            ("dialog.rs", include_str!("dialog.rs")),
            ("form.rs", include_str!("form.rs")),
            ("popup.rs", include_str!("popup.rs")),
            ("quick.rs", include_str!("quick.rs")),
            ("tip.rs", include_str!("tip.rs")),
            ("toast.rs", include_str!("toast.rs")),
            ("tree.rs", include_str!("tree.rs")),
            ("../palette.rs", include_str!("../palette.rs")),
        ];
        for (name, source) in sources {
            for (at, line) in source.lines().enumerate() {
                let radius = line.split("border_radius(").nth(1);
                assert!(
                    !radius.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())),
                    "{name}:{}: {line}",
                    at + 1
                );
                assert!(!line.contains("box_shadow_blur("), "{name}:{}: a shadow of its own: {line}", at + 1);
            }
        }
    }

    #[test]
    fn the_keys_that_press_a_control_stop_at_it() {
        assert!(presses(&Key::Named(NamedKey::Enter)) && presses(&Key::Named(NamedKey::Space)));
        assert!(!presses(&Key::Named(NamedKey::Escape)) && !presses(&Key::Named(NamedKey::Tab)));
    }

    #[test]
    fn a_text_box_asks_for_its_carets_blink_only_with_the_focus_and_once_at_a_time() {
        use floem::action::timers_armed;
        use floem::reactive::create_rw_signal;

        // The Problems filter, the commit message and the Search box sit on screen unfocused, painted with the rest
        // of the window: each paint used to arm a repaint half a second on, so the window never went still.
        let boxes: Vec<_> = (0..4).map(|_| floem::views::text_input(create_rw_signal(String::new()))).collect();
        let start = timers_armed();
        for _ in 0..10 {
            boxes.iter().for_each(|b| b.ask_for_blink(false));
        }
        let unfocused = timers_armed() - start;
        println!("blink timers armed by 10 paints of 4 unfocused text boxes: {unfocused}");
        assert_eq!(unfocused, 0, "unfocused text boxes keep the window repainting");
        // The one with the focus blinks with one timer, however often it is painted before the blink comes.
        for _ in 0..10 {
            boxes[0].ask_for_blink(true);
        }
        let focused = timers_armed() - start;
        println!("blink timers armed by 10 paints of the focused one: {focused}");
        assert_eq!(focused, 1, "each paint of the focused box arms its own timer");
    }
}
