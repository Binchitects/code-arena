//! The Browser view, beside the Terminal in the panel (dockable as the others are): the folder's browser, the one the
//! agent's browser tools drive (`ide_browser.rs` in the driver), as the person sees and uses it. Its current page is
//! drawn as the browser sends pictures of it (a screencast), so what the agent does there shows as it happens; a
//! click, a scroll or a key there goes to the page, an address typed in its bar opens it (the browser started when
//! none runs), and back, forward and reload are in the bar too. With more than one page, a row under the bar picks
//! the one shown, which is also the one the agent's tools act on.
//!
//! Only the latest picture is ever drawn: one that comes while another waits to be decoded takes its place (as one
//! waiting in the inbox does, `inbox.rs`), each is decoded off the window's thread, and the driver is told it was
//! drawn (`browser_drawn`) only once it is in place (or could not be decoded), so the browser sends the next only
//! then. The window does no work for a picture beyond drawing the latest one. Each picture has a key of its own, and
//! none is kept while the view is hidden or another page is shown, so an old one is never drawn under a new address.
//!
//! Messages: `browser_view{on, width, height, face}`, `browser_drawn{seq}`, `browser_input{...}`, `browser_go{url |
//! action}` and `browser_select{page}` out; `browser_frame`, `browser_pages`, `browser_error` and `state`'s
//! `browser` in.

use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use base64::Engine;
use floem::context::PaintCx;
use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::kurbo::Rect;
use floem::peniko::{self, Blob};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, h_stack, label, text_input, v_stack};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer as _;
use serde_json::{Value, json};

use crate::ext::State;
use crate::state::{Send, Ui};
use crate::widgets::action;
use crate::widgets::tip::tooltip;

/// Whether the view is in the window.
pub const READY: bool = true;

/// What the view says while no page is open.
pub const EMPTY: &str = "No page is open. Type an address above (http://localhost:5173), or ask the agent to open one.";

/// The window's own number among the driver's faces: the frames are sent to it alone.
const FACE: u64 = 0;

/// A picture of the page, decoded: its pixels, and the page's viewport it shows (CSS pixels).
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub css: (f64, f64),
    image: peniko::Image,
    hash: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub n: u64,
    pub url: String,
    pub title: String,
}

/// The view's state for the window.
#[derive(Clone, Copy)]
pub struct Browser {
    pub running: RwSignal<bool>,
    pub pages: RwSignal<Vec<Shown>>,
    pub current: RwSignal<Option<u64>>,
    /// The address in the bar: the page's, unless the person is typing one.
    pub address: RwSignal<String>,
    pub typing: RwSignal<bool>,
    pub shot: RwSignal<Option<Rc<Shot>>>,
    pub error: RwSignal<Option<String>>,
    /// How many of the view are drawn (a floating copy too), and the size of the place pictures are drawn in.
    pub views: RwSignal<u32>,
    pub size: RwSignal<(u32, u32)>,
}

impl State for Browser {
    fn new(ui: Ui) -> Browser {
        Browser {
            running: ui.scope.create_rw_signal(false),
            pages: ui.scope.create_rw_signal(Vec::new()),
            current: ui.scope.create_rw_signal(None),
            address: ui.scope.create_rw_signal(String::new()),
            typing: ui.scope.create_rw_signal(false),
            shot: ui.scope.create_rw_signal(None),
            error: ui.scope.create_rw_signal(None),
            views: ui.scope.create_rw_signal(0),
            size: ui.scope.create_rw_signal((0, 0)),
        }
    }
}

impl Browser {
    fn url(&self) -> Option<String> {
        let c = self.current.get_untracked()?;
        self.pages.with_untracked(|p| p.iter().find(|p| p.n == c).map(|p| p.url.clone()))
    }
}

/// The view's own content: the bar, the pages when more than one, and the page.
pub fn view(ui: Ui, send: Send) -> AnyView {
    let st = ui.state::<Browser>();
    st.views.update(|n| *n += 1);
    let on_page = send.clone();
    let body = dyn_container(
        move || st.running.get() && st.current.get().is_some(),
        move |open| if open { Frame::view(ui, on_page.clone()).into_any() } else { empty(ui).into_any() },
    )
    .on_resize(move |r| {
        // In steps, so a sash dragged does not start the cast again at every pixel.
        let step = |v: f64| ((v / 16.0).round() * 16.0).max(16.0) as u32;
        let size = (step(r.width()), step(r.height()));
        if st.size.get_untracked() != size {
            st.size.set(size);
        }
    })
    .style(|s| s.flex_grow(1.0_f32).min_height(0.0).width_full());
    v_stack((bar(ui, send.clone()), tabs(ui, send.clone()), problem(ui), body))
        .on_cleanup(move || st.views.update(|n| *n = n.saturating_sub(1)))
        .style(|s| s.size_full().min_height(0.0))
        .into_any()
}

fn empty(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    container(label(|| EMPTY).style(move |s| {
        s.font_size(13.0).line_height(1.4).color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0)
    }))
    .style(|s| s.size_full().min_height(0.0).padding_horiz(20.0).padding_vert(10.0))
}

/// Back, forward, reload, and the address.
fn bar(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let st = ui.state::<Browser>();
    let go = |send: &Send, action: &'static str| {
        let send = send.clone();
        move || send(json!({"type": "browser_go", "action": action}))
    };
    let typed = send.clone();
    let field = text_input(st.address)
        .placeholder("Address")
        .on_event_cont(EventListener::FocusGained, move |_| st.typing.set(true))
        .on_event_cont(EventListener::FocusLost, move |_| {
            st.typing.set(false);
            // What was typed and not gone to: the page's own again.
            if let Some(u) = st.url() {
                st.address.set(u);
            }
        })
        .on_event(EventListener::KeyDown, move |e| {
            let Event::KeyDown(k) = e else { return EventPropagation::Continue };
            if k.key.logical_key != Key::Named(NamedKey::Enter) {
                return EventPropagation::Continue;
            }
            let url = st.address.get_untracked().trim().to_string();
            if !url.is_empty() {
                st.error.set(None);
                typed(json!({"type": "browser_go", "url": url}));
            }
            EventPropagation::Stop
        })
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .min_width(0.0)
                .height(crate::widgets::look::H_LG)
                .padding_horiz(6.0)
                .border(1.0)
                .border_radius(crate::widgets::look::R_MD)
                .border_color(if st.typing.get() { c.focus } else { c.input_border })
                .background(c.input_bg)
                .color(c.input_fg)
                .cursor_color(floem::peniko::Brush::Solid(c.cursor));
            crate::widgets::steady_input(s, c.input_bg, Some(c.focus))
        });
    // In a box that takes the rest of the bar: a field's own width is a share of its box (else about 20 letters).
    let field = container(crate::keymap::tracked(field, crate::keymap::Focus::Input))
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    h_stack((
        tooltip(action(t, "arrow-left", go(&send, "back")), || label(|| "Back")),
        tooltip(action(t, "arrow-right", go(&send, "forward")), || label(|| "Forward")),
        tooltip(action(t, "refresh", go(&send, "reload")), || label(|| "Reload")),
        field,
    ))
    .style(|s| s.width_full().items_center().gap(4.0).padding_horiz(8.0).padding_vert(4.0))
}

/// The pages, when there is more than one: the one shown is the one the agent acts on.
fn tabs(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let st = ui.state::<Browser>();
    dyn_stack(
        move || if st.pages.with(Vec::len) > 1 { st.pages.get() } else { vec![] },
        |p| (p.n, p.url.clone(), p.title.clone()),
        move |p| {
            let send = send.clone();
            let n = p.n;
            let name = if p.title.is_empty() { p.url.clone() } else { p.title.clone() };
            let name: String = name.chars().take(40).collect();
            label(move || format!("{n}. {name}"))
                .on_click_stop(move |_| send(json!({"type": "browser_select", "page": n})))
                .style(move |s| {
                    let c = t.get();
                    let on = st.current.get() == Some(n);
                    s.font_size(12.0)
                        .padding_horiz(8.0)
                        .padding_vert(2.0)
                        .border_radius(crate::widgets::look::R_MD)
                        .cursor(CursorStyle::Pointer)
                        .color(if on { c.fg } else { c.desc })
                        .apply_if(on, |s| s.background(c.toolbar_hover))
                        .hover(|s| s.background(c.toolbar_hover))
                })
        },
    )
    .style(|s| s.width_full().gap(4.0).padding_horiz(8.0).flex_wrap(floem::style::FlexWrap::Wrap))
}

/// What went wrong, the last time the person went somewhere.
fn problem(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let st = ui.state::<Browser>();
    label(move || st.error.get().unwrap_or_default()).style(move |s| {
        let c = t.get();
        s.font_size(12.0)
            .padding_horiz(10.0)
            .color(c.error)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
            .apply_if(st.error.with(Option::is_none), |s| s.hide())
    })
}

/// Where the picture is drawn in a place of `w` × `h`: as large as fits, never larger than itself, in the middle.
pub fn placed(shot: (u32, u32), w: f64, h: f64) -> Rect {
    let (dw, dh) = crate::media::fitted(f64::from(shot.0), f64::from(shot.1), w, h);
    let (x, y) = ((w - dw) / 2.0, (h - dh) / 2.0);
    Rect::new(x, y, x + dw, y + dh)
}

/// A point of the view as the page's CSS pixels, when it is on the picture.
pub fn on_page(at: (f64, f64), drawn: Rect, css: (f64, f64)) -> Option<(f64, f64)> {
    if drawn.width() <= 0.0 || drawn.height() <= 0.0 || !drawn.contains(floem::kurbo::Point::new(at.0, at.1)) {
        return None;
    }
    let x = (at.0 - drawn.x0) / drawn.width() * css.0;
    let y = (at.1 - drawn.y0) / drawn.height() * css.1;
    Some(((x * 10.0).round() / 10.0, (y * 10.0).round() / 10.0))
}

/// The modifiers held, as the driver names them.
fn mods(m: Modifiers) -> Vec<&'static str> {
    let mut all = vec![];
    for (bit, name) in
        [(Modifiers::ALT, "alt"), (Modifiers::CONTROL, "ctrl"), (Modifiers::META, "meta"), (Modifiers::SHIFT, "shift")]
    {
        if m.contains(bit) {
            all.push(name);
        }
    }
    all
}

/// A key as `browser_press` names it (`Enter`, `a`, `F5`); none for a modifier alone or a key the page is not sent.
pub fn key_name(key: &Key) -> Option<String> {
    Some(match key {
        Key::Character(c) => c.to_string(),
        Key::Named(n) => match n {
            NamedKey::Enter => "Enter",
            NamedKey::Tab => "Tab",
            NamedKey::Escape => "Escape",
            NamedKey::Backspace => "Backspace",
            NamedKey::Delete => "Delete",
            NamedKey::ArrowUp => "ArrowUp",
            NamedKey::ArrowDown => "ArrowDown",
            NamedKey::ArrowLeft => "ArrowLeft",
            NamedKey::ArrowRight => "ArrowRight",
            NamedKey::Home => "Home",
            NamedKey::End => "End",
            NamedKey::PageUp => "PageUp",
            NamedKey::PageDown => "PageDown",
            NamedKey::Insert => "Insert",
            NamedKey::Space => " ",
            NamedKey::F1 => "F1",
            NamedKey::F2 => "F2",
            NamedKey::F3 => "F3",
            NamedKey::F4 => "F4",
            NamedKey::F5 => "F5",
            NamedKey::F6 => "F6",
            NamedKey::F7 => "F7",
            NamedKey::F8 => "F8",
            NamedKey::F9 => "F9",
            NamedKey::F10 => "F10",
            NamedKey::F11 => "F11",
            NamedKey::F12 => "F12",
            _ => return None,
        }
        .to_string(),
        _ => return None,
    })
}

/// The view that draws the latest picture and sends what the person does on it to the page.
struct Frame {
    id: ViewId,
    shot: RwSignal<Option<Rc<Shot>>>,
}

impl Frame {
    fn view(ui: Ui, send: Send) -> impl IntoView {
        let st = ui.state::<Browser>();
        let id = ViewId::new();
        let frame = Frame { id, shot: st.shot };
        // Drawn again when another picture is in place.
        create_effect(move |_| {
            st.shot.track();
            id.request_paint();
        });
        let at = move |pos: floem::kurbo::Point| -> Option<(f64, f64)> {
            let s = st.shot.get_untracked()?;
            let r = id.get_content_rect();
            on_page((pos.x, pos.y), placed((s.width, s.height), r.width(), r.height()), s.css)
        };
        let (down, up, moved, wheel, keys, released) =
            (send.clone(), send.clone(), send.clone(), send.clone(), send.clone(), send);
        let last_move = Rc::new(std::cell::Cell::new(Instant::now()));
        // The button held since it was pressed on the picture, and the last point on the picture.
        let held = Rc::new(std::cell::Cell::new(None::<&'static str>));
        let last = Rc::new(std::cell::Cell::new((0.0, 0.0)));
        let (held_up, held_move, last_up, last_move_at) = (held.clone(), held.clone(), last.clone(), last.clone());
        frame
            .keyboard_navigable()
            .on_event(EventListener::PointerDown, move |e| {
                let Event::PointerDown(p) = e else { return EventPropagation::Continue };
                id.request_focus();
                let Some((x, y)) = at(p.pos) else { return EventPropagation::Stop };
                held.set(Some(button(p.button)));
                last.set((x, y));
                // Its release comes here wherever it is, out of the view or the window too.
                id.request_active();
                down(json!({"type": "browser_input", "kind": "mouse", "event": "down", "x": x, "y": y,
                    "button": button(p.button), "clicks": p.count.max(1), "modifiers": mods(p.modifiers)}));
                EventPropagation::Stop
            })
            .on_event(EventListener::PointerUp, move |e| {
                let Event::PointerUp(p) = e else { return EventPropagation::Continue };
                let was = held_up.take();
                // Let go off the picture: the page is told at the last point on it, so it holds no button.
                let Some((x, y)) = at(p.pos).or(was.map(|_| last_up.get())) else { return EventPropagation::Stop };
                up(json!({"type": "browser_input", "kind": "mouse", "event": "up", "x": x, "y": y,
                    "button": button(p.button), "clicks": p.count.max(1), "modifiers": mods(p.modifiers)}));
                EventPropagation::Stop
            })
            .on_event_cont(EventListener::PointerMove, move |e| {
                let Event::PointerMove(p) = e else { return };
                let holding = held_move.get();
                // At most one a frame's time apart (a drag's every one while a button is held is still too many).
                if last_move.get().elapsed().as_millis() < if holding.is_some() { 16 } else { 50 } {
                    return;
                }
                if let Some((x, y)) = at(p.pos) {
                    last_move.set(Instant::now());
                    last_move_at.set((x, y));
                    // A move with a button held drags (a slider, a selection): the page is told which.
                    let mut m = json!({"type": "browser_input", "kind": "mouse", "event": "move", "x": x, "y": y,
                        "modifiers": mods(p.modifiers)});
                    if let Some(b) = holding {
                        m["button"] = json!(b);
                    }
                    moved(m);
                }
            })
            .on_event(EventListener::PointerWheel, move |e| {
                let Event::PointerWheel(w) = e else { return EventPropagation::Continue };
                if let Some((x, y)) = at(w.pos) {
                    wheel(json!({"type": "browser_input", "kind": "wheel", "x": x, "y": y,
                        "dx": w.delta.x, "dy": w.delta.y}));
                }
                EventPropagation::Stop
            })
            .on_event(EventListener::KeyDown, move |e| {
                let Event::KeyDown(k) = e else { return EventPropagation::Continue };
                // The workbench's own keys stay the workbench's, as the terminal leaves them.
                if crate::keys_hook::terminal(ui, &k.key.logical_key, k.modifiers) {
                    return EventPropagation::Continue;
                }
                let Some(key) = key_name(&k.key.logical_key) else { return EventPropagation::Continue };
                keys(json!({"type": "browser_input", "kind": "key", "event": "down", "key": key,
                    "modifiers": mods(k.modifiers)}));
                EventPropagation::Stop
            })
            .on_event(EventListener::KeyUp, move |e| {
                let Event::KeyUp(k) = e else { return EventPropagation::Continue };
                let Some(key) = key_name(&k.key.logical_key) else { return EventPropagation::Continue };
                released(json!({"type": "browser_input", "kind": "key", "event": "up", "key": key,
                    "modifiers": mods(k.modifiers)}));
                EventPropagation::Stop
            })
            .style(|s| s.size_full().min_size(0.0, 0.0).cursor(CursorStyle::Default))
    }
}

fn button(b: floem::pointer::PointerButton) -> &'static str {
    match b {
        floem::pointer::PointerButton::Secondary => "right",
        floem::pointer::PointerButton::Auxiliary => "middle",
        _ => "left",
    }
}

impl View for Frame {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let Some(s) = self.shot.get_untracked() else { return };
        let place = self.id.get_content_rect();
        let r = placed((s.width, s.height), place.width(), place.height());
        cx.save();
        cx.offset(((place.x0 + r.x0).round(), (place.y0 + r.y0).round()));
        cx.draw_img(
            floem_renderer::Img { img: s.image.clone(), hash: &s.hash },
            Rect::new(0.0, 0.0, r.width(), r.height()),
        );
        cx.restore();
        // The GPU renderer had no room for it: it makes room before the next frame, asked for here, which draws it.
        if floem_vger_renderer::take_missed() {
            let id = self.id;
            floem::action::exec_after(std::time::Duration::ZERO, move |_| id.request_paint());
        }
    }
}

/// What became of a picture sent to be decoded.
#[derive(Debug, PartialEq)]
enum Decoded {
    /// Its width, height and RGBA pixels.
    Pixels(u32, u32, Vec<u8>),
    /// It could not be read (not a JPEG, or empty).
    Unreadable,
    /// A newer one took its place before it was begun.
    PassedOver,
}

impl Decoded {
    /// Whether the driver is told it was drawn, so the browser sends the next: a picture drawn, or one that could not
    /// be (the browser sends nothing more until it is told; one passed over is told by the newer one's word).
    fn told(&self) -> bool {
        !matches!(self, Decoded::PassedOver)
    }
}

/// A key of its own for each picture, in the whole program, marked as a live one: the GPU renderer keeps a picture by
/// its key, so a key used again (each cast numbers its frames from 1) would draw the picture kept under it; and it
/// draws live pictures from one place of its atlas written over in place (`floem_vger_renderer::LIVE`), where a new
/// place for each would fill the atlas in a few.
fn picture_key() -> Vec<u8> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    [floem_vger_renderer::LIVE, n.to_string().as_bytes()].concat()
}

/// A picture to decode: the latest one only waits (one that comes takes the place of one not yet begun).
struct Job {
    data: String,
    done: Box<dyn FnOnce(Decoded) + std::marker::Send>,
}

/// The one picture waiting to be decoded, and what wakes the thread that decodes them.
static WAITING: (Mutex<Option<Job>>, Condvar) = (Mutex::new(None), Condvar::new());
static DECODER: std::sync::Once = std::sync::Once::new();

fn waiting() -> std::sync::MutexGuard<'static, Option<Job>> {
    WAITING.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// Decodes a picture off the window's thread: `done` is told what became of it.
fn decode_latest(data: String, done: impl FnOnce(Decoded) + std::marker::Send + 'static) {
    DECODER.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let job = {
                    let mut w = waiting();
                    while w.is_none() {
                        w = WAITING.1.wait(w).unwrap_or_else(|e| e.into_inner());
                    }
                    w.take()
                };
                let Some(job) = job else { continue };
                let made = base64::engine::general_purpose::STANDARD
                    .decode(job.data.as_bytes())
                    .ok()
                    .and_then(|b| image::load_from_memory_with_format(&b, image::ImageFormat::Jpeg).ok())
                    .map_or(Decoded::Unreadable, |p| {
                        let p = p.into_rgba8();
                        Decoded::Pixels(p.width(), p.height(), p.into_raw())
                    });
                (job.done)(made);
            }
        });
    });
    let before = waiting().replace(Job { data, done: Box::new(done) });
    WAITING.1.notify_one();
    // Told it was passed over, so what waits for it ends.
    if let Some(old) = before {
        (old.done)(Decoded::PassedOver);
    }
}

/// What it adds to the window's registries, once at start (nothing: the view's command is the layout's), and the
/// cast asked for while the view is drawn, at its size.
pub fn register(ui: Ui, send: &Send) {
    let st = ui.state::<Browser>();
    let send = send.clone();
    create_effect(move |was: Option<bool>| {
        let on = st.views.get() > 0;
        let (w, h) = st.size.get();
        if on && w > 0 && h > 0 {
            send(json!({"type": "browser_view", "on": true, "width": w, "height": h, "face": FACE}));
        } else if was == Some(true) {
            send(json!({"type": "browser_view", "on": false, "face": FACE}));
        }
        // Hidden, the page may change unseen: its last picture is not shown again under another address.
        if !on {
            st.shot.set(None);
        }
        on
    });
}

fn pages_of(ui: Ui, v: &Value) {
    let st = ui.state::<Browser>();
    let pages: Vec<Shown> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Shown {
            n: p["n"].as_u64().unwrap_or(0),
            url: p["url"].as_str().unwrap_or("").to_string(),
            title: p["title"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    let running = v["running"] == true;
    if st.running.get_untracked() != running {
        st.running.set(running);
    }
    if !running {
        st.shot.set(None);
    }
    if st.pages.with_untracked(|p| *p != pages) {
        st.pages.set(pages);
    }
    let current = v["current"].as_u64();
    if st.current.get_untracked() != current {
        st.current.set(current);
        // Another page's picture is not shown under this one's address.
        st.shot.set(None);
    }
    if !st.typing.get_untracked()
        && let Some(u) = st.url()
        && st.address.with_untracked(|a| *a != u)
    {
        st.address.set(u);
    }
}

/// The session's messages that are this part's.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = ui.state::<Browser>();
    match m["type"].as_str().unwrap_or("") {
        "state" => pages_of(ui, &m["browser"]),
        "browser_pages" => pages_of(ui, m),
        "browser_error" => st.error.set(m["text"].as_str().map(str::to_string)),
        "browser_frame" => {
            let seq = m["seq"].as_u64().unwrap_or(0);
            let page = m["page"].as_u64();
            let css = (m["width"].as_f64().unwrap_or(0.0), m["height"].as_f64().unwrap_or(0.0));
            let data = m["data"].as_str().unwrap_or("").to_string();
            let send = send.clone();
            let done = floem::ext_event::create_ext_action(ui.scope, move |made: Decoded| {
                if !made.told() {
                    return;
                }
                // Shown only while the view is, and of the page it shows (one decoded after either changed is not).
                if let Decoded::Pixels(width, height, rgba) = made
                    && st.views.get_untracked() > 0
                    && st.current.get_untracked() == page
                {
                    let image = peniko::Image::new(Blob::new(Arc::new(rgba)), peniko::Format::Rgba8, width, height);
                    st.shot.set(Some(Rc::new(Shot { width, height, css, image, hash: picture_key() })));
                }
                // In place, or not to be: the next picture may come.
                send(json!({"type": "browser_drawn", "seq": seq}));
            });
            decode_latest(data, done);
            return true;
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::View;

    #[test]
    fn the_view_is_in_the_panel() {
        assert!(View::Browser.written());
        assert_eq!(crate::dock::home_of(View::Browser).0, crate::dock::Home::Panel);
    }

    #[test]
    fn a_point_of_the_picture_is_the_same_point_of_the_page() {
        // A 1280 × 800 page drawn at 640 × 400 in a 700 × 500 place: in its middle.
        let r = placed((640, 400), 700.0, 500.0);
        assert_eq!((r.x0, r.y0, r.width(), r.height()), (30.0, 50.0, 640.0, 400.0));
        assert_eq!(on_page((30.0, 50.0), r, (1280.0, 800.0)), Some((0.0, 0.0)));
        assert_eq!(on_page((350.0, 250.0), r, (1280.0, 800.0)), Some((640.0, 400.0)));
        assert_eq!(on_page((10.0, 250.0), r, (1280.0, 800.0)), None, "beside the picture");
        // A picture larger than its place is made smaller, its points still the page's.
        let small = placed((1024, 640), 512.0, 320.0);
        assert_eq!(on_page((256.0, 160.0), small, (1280.0, 800.0)), Some((640.0, 400.0)));
    }

    #[test]
    fn keys_are_named_as_the_page_is_sent_them() {
        assert_eq!(key_name(&Key::Character("a".into())).as_deref(), Some("a"));
        assert_eq!(key_name(&Key::Named(NamedKey::Enter)).as_deref(), Some("Enter"));
        assert_eq!(key_name(&Key::Named(NamedKey::F5)).as_deref(), Some("F5"));
        assert_eq!(key_name(&Key::Named(NamedKey::Shift)), None);
        assert_eq!(mods(Modifiers::CONTROL | Modifiers::SHIFT), ["ctrl", "shift"]);
    }

    #[test]
    fn a_picture_waiting_is_passed_over_for_a_newer_one() {
        let (tx, rx) = std::sync::mpsc::channel();
        // Not a picture: its decoding says so.
        let first = tx.clone();
        decode_latest("bm90IGEganBlZw==".into(), move |d| {
            let _ = first.send(("first", d));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("told");
        // Unreadable, and still told drawn: else the browser would send no next picture.
        assert_eq!(got, ("first", Decoded::Unreadable));
        assert!(got.1.told());
        // Two at once: the second takes the first's place unless the first was begun already; each is told once.
        let (a, b) = (tx.clone(), tx);
        decode_latest(String::new(), move |d| {
            let _ = a.send(("a", d));
        });
        decode_latest(String::new(), move |d| {
            let _ = b.send(("b", d));
        });
        let mut told: Vec<(&str, Decoded)> =
            (0..2).filter_map(|_| rx.recv_timeout(std::time::Duration::from_secs(5)).ok()).collect();
        told.sort_unstable_by_key(|t| t.0);
        assert_eq!(told.iter().map(|t| t.0).collect::<Vec<_>>(), ["a", "b"]);
        // The second is decoded (and unreadable); the first, when it was passed over, is not told drawn.
        assert_eq!(told[1].1, Decoded::Unreadable);
        assert!(matches!(told[0].1, Decoded::Unreadable | Decoded::PassedOver));
        assert_eq!(told[0].1.told(), told[0].1 == Decoded::Unreadable);
    }

    #[test]
    fn no_two_pictures_have_one_key_whatever_their_casts() {
        // Each cast numbers its frames from 1: the keys are the program's own, never a frame's number.
        let keys: std::collections::HashSet<Vec<u8>> = (0..1000).map(|_| picture_key()).collect();
        assert_eq!(keys.len(), 1000);
        // Each a live one, which the GPU renderer draws from one place of its atlas.
        assert!(keys.iter().all(|k| k.starts_with(floem_vger_renderer::LIVE)));
    }
}
