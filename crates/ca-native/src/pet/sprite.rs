//! The character on the PET's card, beside what it says of the work: the frames the driver drew (`pet_strip`), played in
//! bouts by one timer (`player.rs`) that is gone with the window, and a line with a mark that says the state in words,
//! which is the window's own whatever character is chosen. The pictures `choose.rs` shows are asked for here too.
//!
//! The frames are asked for as large as they are drawn, in the screen's own pixels, and are kept for a while; until new
//! ones are there the ones before stay. Where nothing draws characters (`pet_strip{error}`) there is none, and the line
//! is there alone.

mod player;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use ca_pets::Play;
use ca_pets::state::State;
use floem::action::{TimerToken, exec_after};
use floem::context::PaintCx;
use floem::event::{Event, EventListener};
use floem::kurbo::{Point, Rect, Size};
use floem::peniko::{self, Blob};
use floem::reactive::{
    Memo, RwSignal, Scope, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo,
};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, h_stack, label, v_stack};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer as _;
use player::{Motion, Player};
use serde_json::{Value, json};

use super::{Pet, show_main};
use crate::colors::Colors;
use crate::icons::icon;
use crate::jobs::Job;
use crate::settings;
use crate::state::{Send, Ui};
use crate::widgets::{action, bold, look, pressable};

/// How tall it is while a question is shown under it.
const SMALL: f64 = 48.0;
/// What the key of a strip begins with of which only the frame it stands in is kept.
const STANDS: &str = "stands ";
/// How many strips are kept, and how many bytes of pictures: the ones of long ago go first.
const MOST_KEPT: usize = 48;
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// One colour each: a look's name under `look`, a single colour under its id, as `pet.colors` has them.
pub(super) type Paints = BTreeMap<String, String>;

/// A strip to be asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wanted {
    pub id: String,
    pub state: State,
    /// Its frames' height in the screen's own pixels.
    pub px: u32,
    pub paints: Paints,
    /// A line of this colour around it.
    pub outline: Option<String>,
    /// Only the frame it stands in.
    pub stands: bool,
}

impl Wanted {
    fn message(&self) -> Value {
        let mut m = json!({"type": "pet_strip", "id": self.id, "state": self.state.name(), "px": self.px,
            "colors": self.paints, "outline": self.outline});
        m["key"] = json!(self.key());
        m
    }

    /// What tells its reply from another's.
    fn key(&self) -> String {
        let all = (&self.id, self.state.name(), self.px, &self.paints, &self.outline);
        format!("{}{all:?}", if self.stands { STANDS } else { "" })
    }
}

/// A strip as the window draws it.
#[derive(Debug, PartialEq)]
pub(super) struct Strip {
    frames: Vec<Picture>,
    ms: Vec<u32>,
    play: Play,
    still: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Picture {
    image: peniko::Image,
    /// Its own key, for a picture that stays where it is.
    hash: Vec<u8>,
}

/// What became of a strip asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Got {
    Asked,
    There(Rc<Strip>),
    /// Why there is none.
    Not(String),
}

/// A character tried on in the dialog, before it is kept.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tried {
    pub id: String,
    pub paints: Paints,
    pub name: String,
}

/// This part's state, `choose.rs`' too.
#[derive(Clone, Copy)]
pub(super) struct Pets {
    /// The characters there are, as the driver said them last.
    pub all: RwSignal<Rc<Vec<Value>>>,
    /// The one chosen by the settings, by its id; empty: none is.
    pub chosen: Memo<String>,
    /// The one tried on.
    pub tried: RwSignal<Option<Tried>>,
    /// The state of the work and how many are in it.
    now: RwSignal<(State, u32)>,
    strips: RwSignal<Vec<(String, Got)>>,
    /// Whether the system says motion is reduced: none until it said so, or where it does not say.
    system_still: RwSignal<Option<bool>>,
    asked_system: RwSignal<bool>,
}

impl crate::ext::State for Pets {
    fn new(ui: Ui) -> Pets {
        let all: RwSignal<Rc<Vec<Value>>> = ui.scope.create_rw_signal(Rc::new(Vec::new()));
        let setting = settings::memo(ui, "pet.character", || None);
        Pets {
            all,
            chosen: ui.scope.create_memo(move |_| all.with(|all| in_force(all, setting.get().as_str().unwrap_or("")))),
            tried: ui.scope.create_rw_signal(None),
            now: ui.scope.create_rw_signal((State::Idle, 0)),
            strips: ui.scope.create_rw_signal(Vec::new()),
            system_still: ui.scope.create_rw_signal(None),
            asked_system: ui.scope.create_rw_signal(false),
        }
    }
}

/// The character shown for a setting: the one it names when it can be shown, else the first built in; none for "none".
fn in_force(all: &[Value], setting: &str) -> String {
    let can = |i: &&Value| i["error"].is_null() && i["new"] != true;
    let of = |id: &str| all.iter().filter(can).find(|i| i["id"] == id);
    let one = match setting {
        "none" => None,
        "" => all.first(),
        id => of(id).or(all.first()),
    };
    one.and_then(|i| i["id"].as_str()).unwrap_or_default().to_string()
}

/// The colours kept for a character.
pub(super) fn paints_of(colors: &Value, id: &str) -> Paints {
    let own = colors[id].as_object().into_iter().flatten();
    own.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

/// A colour as packs have it, for the outline.
fn hex_of(c: peniko::Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// The line around a character: only a high contrast theme has it.
pub(super) fn outline(ui: Ui) -> Option<String> {
    let c = ui.colors.get();
    crate::theme_menu::theme(ui).kind().starts_with("hc").then(|| hex_of(c.fg))
}

/// What came of a strip asked for, followed.
pub(super) fn got(ui: Ui, want: &Wanted) -> Option<Got> {
    let key = want.key();
    ui.state::<Pets>().strips.with(|all| all.iter().find(|(k, _)| *k == key).map(|(_, g)| g.clone()))
}

/// Asks the driver for a strip, unless it was asked already.
pub(super) fn ask(ui: Ui, send: &Send, want: &Wanted) {
    let (s, key) = (ui.state::<Pets>(), want.key());
    if s.strips.with_untracked(|all| all.iter().any(|(k, _)| *k == key)) {
        return;
    }
    s.strips.update(|all| {
        if all.len() >= MOST_KEPT {
            all.remove(0);
        }
        all.push((key, Got::Asked));
    });
    send(want.message());
}

/// A strip's PNG cut into its frames.
fn cut(data: &str, cell: (u32, u32), hash: &str, only: Option<usize>) -> Option<Vec<Picture>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let all = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.into_rgba8();
    let (w, h) = cell;
    if w == 0 || h == 0 || all.height() != h || all.width() % w != 0 {
        return None;
    }
    let one = |i: u32| {
        let frame = image::imageops::crop_imm(&all, i * w, 0, w, h).to_image();
        Picture {
            image: peniko::Image::new(Blob::new(Arc::new(frame.into_raw())), peniko::Format::Rgba8, w, h),
            hash: format!("pet:{hash}:{i}").into_bytes(),
        }
    };
    let frames = all.width() / w;
    match only {
        Some(i) => (u32::try_from(i).ok()? < frames).then(|| vec![one(i as u32)]),
        None => Some((0..frames).map(one).collect()),
    }
}

/// A strip as the driver sent it, read. Off the window's thread.
fn read(m: &Value) -> Result<(Vec<Picture>, Vec<u32>, Play, usize), String> {
    let cannot = || "Its picture could not be read.".to_string();
    let side = |i: usize| m["cell"][i].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(cannot);
    let ms: Vec<u32> = m["ms"].as_array().into_iter().flatten().filter_map(|n| Some(n.as_u64()? as u32)).collect();
    let still = m["still"].as_u64().unwrap_or(0) as usize;
    let stands = m["key"].as_str().is_some_and(|k| k.starts_with(STANDS));
    let hash = m["hash"].as_str().unwrap_or_default();
    let frames = cut(m["data"].as_str().unwrap_or_default(), (side(0)?, side(1)?), hash, stands.then_some(still));
    let frames = frames.ok_or_else(cannot)?;
    if stands {
        return Ok((frames, vec![200], Play::Once, 0));
    }
    if frames.len() != ms.len() || still >= ms.len() {
        return Err(cannot());
    }
    Ok((frames, ms, Play::parse(m["play"].as_str().unwrap_or_default()).unwrap_or(Play::Once), still))
}

fn put(ui: Ui, key: &str, got: Got) {
    ui.state::<Pets>().strips.update(|all| {
        // One asked for so long ago that it was dropped is not kept.
        if let Some(slot) = all.iter_mut().find(|(k, _)| k == key) {
            slot.1 = got;
        }
        thin(all, key);
    });
}

/// Drops the oldest strips past [`MOST_BYTES`], but for the one of this key. A view goes on with the one it holds.
fn thin(all: &mut Vec<(String, Got)>, but: &str) {
    let bytes = |got: &Got| match got {
        Got::There(s) => s.frames.iter().map(|f| f.image.data.data().len()).sum(),
        _ => 0,
    };
    let mut sum: usize = all.iter().map(|(_, g)| bytes(g)).sum();
    all.retain(|(key, got)| {
        let goes = sum > MOST_BYTES && key != but && bytes(got) > 0;
        if goes {
            sum -= bytes(got);
        }
        !goes
    });
}

/// The driver's messages of the characters, taken in.
pub(super) fn take(ui: Ui, m: &Value) -> bool {
    let s = ui.state::<Pets>();
    match m["type"].as_str().unwrap_or("") {
        "pets" => {
            let all = m["items"].as_array().cloned().unwrap_or_default();
            if s.all.with_untracked(|was| **was != all) {
                s.all.set(Rc::new(all));
            }
        }
        "pet_now" => {
            let state = m["state"].as_str().and_then(State::parse).filter(|s| s.said()).unwrap_or(State::Idle);
            let now = (state, m["count"].as_u64().unwrap_or(0) as u32);
            if s.now.get_untracked() != now {
                s.now.set(now);
            }
        }
        "pet_strip" => {
            let key = m["key"].as_str().unwrap_or("").to_string();
            if let Some(e) = m["error"].as_str() {
                put(ui, &key, Got::Not(e.to_string()));
                return true;
            }
            let done = floem::ext_event::create_ext_action(ui.scope, move |read: Result<_, String>| {
                put(
                    ui,
                    &key,
                    match read {
                        Ok((frames, ms, play, still)) => Got::There(Rc::new(Strip { frames, ms, play, still })),
                        Err(e) => Got::Not(e),
                    },
                );
            });
            let m = m.clone();
            std::thread::spawn(move || done(read(&m)));
        }
        _ => return false,
    }
    true
}

/// The view that draws a frame, in the middle of its place and never larger than that.
struct Drawn {
    id: ViewId,
    strip: RwSignal<Option<Rc<Strip>>>,
    frame: RwSignal<usize>,
    /// How many of the screen's pixels are one of the window's, known once it is painted.
    scale: RwSignal<f64>,
    /// It changes all the time: the renderer keeps one place for it (`floem_vger_renderer::LIVE`).
    live: bool,
}

impl View for Drawn {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let (scale, now) = (self.scale, cx.scale());
        if (scale.get_untracked() - now).abs() > f64::EPSILON {
            // Not while it is painted: what follows it lays the window out again.
            exec_after(std::time::Duration::ZERO, move |_| {
                if scale.try_get_untracked().is_some() {
                    scale.set(now);
                }
            });
        }
        let Some(strip) = self.strip.get_untracked() else { return };
        let Some(p) = strip.frames.get(self.frame.get_untracked()).or(strip.frames.first()) else { return };
        let place = self.id.get_content_rect();
        let (w, h) = (f64::from(p.image.width), f64::from(p.image.height));
        let by = (place.width() / w).min(place.height() / h);
        let (w, h) = (w * by, h * by);
        let key = if self.live { [floem_vger_renderer::LIVE, &p.hash].concat() } else { p.hash.clone() };
        cx.save();
        cx.offset(((place.x0 + (place.width() - w) / 2.0).round(), (place.y1 - h).round()));
        cx.draw_img(floem_renderer::Img { img: p.image.clone(), hash: &key }, Rect::new(0.0, 0.0, w, h));
        cx.restore();
        if self.live && floem_vger_renderer::take_missed() {
            let id = self.id;
            exec_after(std::time::Duration::ZERO, move |_| id.request_paint());
        }
    }
}

fn drawn(strip: RwSignal<Option<Rc<Strip>>>, frame: RwSignal<usize>, scale: RwSignal<f64>, live: bool) -> Drawn {
    let id = ViewId::new();
    create_effect(move |_| {
        strip.track();
        frame.track();
        id.request_paint();
    });
    Drawn { id, strip, frame, scale, live }
}

/// A character standing, `tall` pixels high: `want` says which (its pixels are found here); none, and one that cannot be
/// drawn, is an empty place.
pub(super) fn standing(
    ui: Ui,
    send: &Send,
    tall: f64,
    want: impl Fn() -> Option<(String, State, Paints)> + 'static,
) -> AnyView {
    let scope = Scope::current();
    let (strip, frame, scale) = (scope.create_rw_signal(None), scope.create_rw_signal(0), scope.create_rw_signal(0.0));
    let send = send.clone();
    let wanted = create_memo(move |_| {
        let (scale, (id, state, paints)) = (scale.get(), want()?);
        let px = (tall * scale).round() as u32;
        (px > 0).then(|| Wanted { id, state, px, paints, outline: outline(ui), stands: true })
    });
    create_effect(move |_| {
        if let Some(w) = wanted.get() {
            floem::reactive::untrack(|| ask(ui, &send, &w));
        }
    });
    create_effect(move |_| match wanted.get().map(|w| got(ui, &w)) {
        Some(Some(Got::There(s))) => strip.set(Some(s)),
        None | Some(Some(Got::Not(_))) => strip.set(None),
        // Not there yet, or kept no more: the one shown stays.
        _ => {}
    });
    drawn(strip, frame, scale, false).style(move |s| s.size(tall, tall).flex_shrink(0.0_f32)).into_any()
}

/// The picture that came with a pack's page, standing, `tall` pixels high.
pub(super) fn sent(preview: &Value, tall: f64) -> AnyView {
    let mut m = preview.clone();
    if m.is_object() {
        // Its frame is all that is wanted: one picture, read where it is shown.
        m["key"] = json!(STANDS);
        // The renderer keeps a picture by its key: another picture has another.
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::hash::DefaultHasher::new();
        m["data"].as_str().unwrap_or_default().hash(&mut h);
        m["hash"] = json!(format!("page {:x}", h.finish()));
    }
    let strip = read(&m).ok().map(|(frames, ms, play, still)| Rc::new(Strip { frames, ms, play, still }));
    let scope = Scope::current();
    let none = strip.is_none();
    drawn(scope.create_rw_signal(strip), scope.create_rw_signal(0), scope.create_rw_signal(1.0), false)
        .style(move |s| s.size(tall, tall).flex_shrink(0.0_f32).apply_if(none, |s| s.hide()))
        .into_any()
}

/// How the work stands, in words, and the mark beside them: a shape of its own for each state, so that the colour alone
/// says nothing.
fn words(state: State, count: u32) -> (&'static str, String) {
    match state {
        State::Asks if count > 1 => ("bell", format!("{count} wait for your answer")),
        State::Asks => ("bell", "Waits for your answer".into()),
        State::Failed => ("error", "Something failed".into()),
        State::Done => ("pass", "Done".into()),
        State::Working if count > 1 => ("sync", format!("{count} at work")),
        State::Working => ("sync", "At work".into()),
        State::Thinking => ("light-bulb", "Thinking".into()),
        State::Sleeping => ("clock", "Asleep".into()),
        _ => ("check", "Nothing to do".into()),
    }
}

fn mark_color(state: State, c: &Colors) -> peniko::Color {
    match state {
        State::Asks => c.warning,
        State::Failed => c.error,
        State::Done => c.ok,
        State::Working | State::Thinking => c.link,
        _ => c.icon,
    }
}

/// Whether the folder's own settings file, not the person's, says how much the workbench moves: then what the person
/// asked for is not known here.
fn folder_says_motion(ui: Ui) -> bool {
    ui.state::<settings::Settings>().said.with(|s| {
        let from = s.sources.get("workbench.reduceMotion").and_then(Value::as_str).unwrap_or_default();
        !from.is_empty() && (from == s.project_file || from == s.workspace_file)
    })
}

/// The character's timer: one at a time, and none once it is dropped.
#[derive(Clone, Default)]
struct Timer(Rc<Cell<Option<TimerToken>>>);

impl Timer {
    fn stop(&self) {
        if let Some(t) = self.0.take() {
            t.cancel();
        }
    }
}

/// Plays a strip on: the frame now, and the next one when its time is over. `ended`: it stands for good.
fn step(timer: Timer, frame: RwSignal<usize>, mut player: Player, ended: Rc<dyn Fn()>) {
    let (now, wait) = player.next();
    if frame.get_untracked() != now {
        frame.set(now);
    }
    match wait {
        Some(wait) => {
            let next = timer.clone();
            let token = exec_after(wait, move |token| {
                // Only the timer armed last goes on: another strip may have taken its place as it ran out.
                if next.0.get() == Some(token) {
                    next.0.set(None);
                    step(next, frame, player, ended);
                }
            });
            timer.0.set(Some(token));
        }
        None => ended(),
    }
}

/// What the character is called over its line. `tried`: the name in the dialog while one is tried on; `own`: the
/// person's (`pet.name`); `of_pack`: the one its pack gives it. `asked`: a question is shown under it, and then no words
/// of a pack stand over the question's own: only a name the person wrote.
fn called(tried: Option<String>, own: String, of_pack: Option<String>, asked: bool) -> String {
    let of_pack = of_pack.filter(|_| !asked).unwrap_or_default();
    match tried {
        Some(typed) if !typed.is_empty() => typed,
        Some(_) => of_pack,
        None if own.is_empty() => of_pack,
        None => own,
    }
}

/// The character, over the quick task. `busy`: the jobs the card lists (while one waits on a question the character
/// is small, so that it never lies over the question).
pub(super) fn view(ui: Ui, busy: Memo<Vec<Job>>) -> AnyView {
    match ui.out.get_untracked() {
        Some(send) => shown(ui, busy, send, None),
        None => floem::views::empty().style(|s| s.hide()).into_any(),
    }
}

/// How tall the character stands (`pet.size`).
fn tall_of(size: &Value) -> f64 {
    match size.as_str() {
        Some("small") => 96.0,
        Some("large") => 192.0,
        _ => 144.0,
    }
}

/// How large the window is with the character and its badge alone.
pub(super) fn rest_size(ui: Ui) -> Size {
    let s = ui.state::<Pets>();
    let tall = if s.chosen.get().is_empty() && !s.all.with(|all| all.is_empty()) {
        0.0
    } else {
        tall_of(&settings::setting(ui, "pet.size", None)) + 8.0
    };
    Size::new((tall + 16.0).max(168.0), tall + 32.0)
}

/// The character and its badge alone; a press opens the rest of the PET, and it is moved by dragging any of it.
pub(super) fn rest(ui: Ui, send: Send, opens: impl Fn() + 'static) -> AnyView {
    let none = create_memo(|_| Vec::new());
    shown(ui, none, send, Some(Rc::new(opens)))
}

/// A state's name, in words.
pub(super) fn said(state: &str) -> String {
    words(State::parse(state).unwrap_or(State::Idle), 1).1
}

/// `rest`: the character and its badge alone, and what a press does then.
fn shown(ui: Ui, busy: Memo<Vec<Job>>, send: Send, rest: Option<Rc<dyn Fn()>>) -> AnyView {
    let (s, t) = (ui.state::<Pets>(), ui.colors);
    let scope = Scope::current();
    let strip = scope.create_rw_signal(None::<Rc<Strip>>);
    let (frame, scale) = (scope.create_rw_signal(0_usize), scope.create_rw_signal(0.0_f64));
    // It waves when it comes, and when it is pressed with nothing to say.
    let greets = scope.create_rw_signal(true);
    send(json!({"type": "pets"}));
    if !s.asked_system.get_untracked() {
        s.asked_system.set(true);
        let told = floem::ext_event::create_ext_action(ui.scope, move |still: Option<bool>| s.system_still.set(still));
        std::thread::spawn(move || told(crate::scenes::less_motion_of_system()));
    }

    let size = settings::memo(ui, "pet.size", || None);
    let motion = settings::memo(ui, "pet.motion", || None);
    let colors = settings::memo(ui, "pet.colors", || None);
    let named = settings::memo(ui, "pet.name", || None);
    let speaks = settings::memo(ui, "pet.speaks", || None);
    let asked_here = create_memo(move |_| busy.with(|all| all.iter().any(|j| j.state == "waiting")));
    let tall = create_memo(move |_| if asked_here.get() { SMALL } else { tall_of(&size.get()) });
    let who = create_memo(move |_| match s.tried.get() {
        Some(t) => (t.id, t.paints),
        None => {
            let id = s.chosen.get();
            let paints = paints_of(&colors.get(), &id);
            (id, paints)
        }
    });
    let motion = create_memo(move |_| {
        let system = player::known(s.system_still.get(), folder_says_motion(ui));
        let motion = Motion::of(motion.get().as_str().unwrap_or(""), crate::accessibility::still(ui), system);
        let p = ui.state::<Pet>();
        match motion {
            _ if p.hidden_card() => Motion::Still,
            Motion::Calm | Motion::Lively if p.rests.get() => Motion::Once,
            motion => motion,
        }
    });
    let state = create_memo(move |_| match s.now.get().0 {
        State::Idle | State::Sleeping if greets.get() && motion.get() != Motion::Still => State::Greets,
        state => state,
    });
    let wanted = create_memo(move |_| {
        let ((id, paints), px) = (who.get(), (tall.get() * scale.get()).round() as u32);
        (px > 0 && !id.is_empty() && id != "none").then(|| Wanted {
            id,
            state: state.get(),
            px,
            paints,
            outline: outline(ui),
            stands: false,
        })
    });
    let asks = send.clone();
    create_effect(move |_| {
        if let Some(w) = wanted.get() {
            floem::reactive::untrack(|| ask(ui, &asks, &w));
        }
    });
    // The strip shown is the last one there: the one before stays while another is drawn.
    create_effect(move |_| match wanted.get().map(|w| got(ui, &w)) {
        None => strip.set(None),
        // A wave that could not be drawn is over: what it stands for is asked for next.
        Some(Some(Got::Not(_))) if state.get_untracked() == State::Greets => greets.set(false),
        Some(Some(Got::Not(_))) => strip.set(None),
        Some(Some(Got::There(now)))
            if strip.with_untracked(|was| was.as_ref().is_none_or(|w| !Rc::ptr_eq(w, &now))) =>
        {
            strip.set(Some(now));
        }
        _ => {}
    });
    let timer = Timer::default();
    let plays = timer.clone();
    create_effect(move |_| {
        let (now, motion) = (strip.get(), motion.get());
        plays.stop();
        let Some(now) = now else { return };
        floem::reactive::untrack(|| {
            let of = state.get_untracked();
            let player = Player::new(&now.ms, now.play, now.still, of, motion);
            let ended: Rc<dyn Fn()> = Rc::new(move || {
                if of == State::Greets && greets.get_untracked() {
                    greets.set(false);
                }
            });
            step(plays.clone(), frame, player, ended);
        });
    });

    let name = create_memo(move |_| {
        let tried = s.tried.get().map(|t| t.name);
        let own = named.get().as_str().map(str::trim).unwrap_or_default().to_string();
        let id = who.get().0;
        let of_pack =
            s.all.with(|all| all.iter().find(|i| i["id"] == id).and_then(|i| i["name"].as_str().map(str::to_string)));
        called(tried, own, of_pack, asked_here.get())
    });
    let pressed = send.clone();
    let opens = rest.clone();
    let picture = pressable(drawn(strip, frame, scale, true).style(|s| s.size_full()), move || {
        if let Some(opens) = &opens {
            return opens();
        }
        match s.now.get_untracked().0 {
            State::Asks | State::Failed | State::Done => {
                pressed(json!({"type": "pet_seen"}));
                show_main(ui);
            }
            _ => greets.set(true),
        }
    })
    .into_view()
    .style(move |s| {
        let c = t.get();
        let s =
            s.size(tall.get(), tall.get()).flex_shrink(0.0_f32).cursor(CursorStyle::Pointer).border_radius(look::R_LG);
        look::focus_ring(s, &c)
            // Kept as a place of no size until it is known that there is a picture: it is painted, and so knows its scale.
            .apply_if(strip.with(Option::is_none), |s| s.size(1.0, 1.0))
    });
    // In words of the window's own, on a ground of their own when `pet.speaks` has the state: the character says it.
    let loud = create_memo(move |_| {
        let state = s.now.get().0.name();
        speaks.get().as_array().is_some_and(|all| all.iter().any(|s| s == state))
    });
    let mark = floem::views::dyn_container(
        move || words(s.now.get().0, 0).0,
        move |glyph| icon(glyph, 14.0).style(move |st| st.color(mark_color(s.now.get().0, &t.get()))).into_any(),
    );
    let line = h_stack((
        mark,
        label(move || {
            let (state, count) = s.now.get();
            words(state, count).1
        })
        .style(|s| s.min_width(0.0).flex_shrink(1.0_f32).text_overflow(TextOverflow::Wrap)),
    ))
    .style(move |s| {
        let c = t.get();
        let s = s.gap(6.0).items_center().max_width_full().min_width(0.0).font_size(12.0).color(c.side_fg);
        s.apply_if(loud.get(), |s| {
            s.padding_horiz(8.0)
                .padding_vert(5.0)
                .border(1.0)
                .border_radius(look::R_LG)
                .border_color(mark_color(ui.state::<Pets>().now.get().0, &c))
                .background(c.widget)
        })
    });
    if rest.is_some() {
        let all = v_stack((picture, line)).style(|s| {
            s.size_full().gap(4.0).items_center().justify_center().padding(4.0).selectable(false)
        });
        return dragged(all.into_any()).on_cleanup(move || timer.stop()).into_any();
    }
    let choose = send;
    let head = h_stack((
        label(move || name.get()).style(move |s| {
            bold(s)
                .flex_grow(1.0_f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .text_overflow(TextOverflow::Ellipsis)
                .apply_if(name.with(String::is_empty), |s| s.hide())
        }),
        action(t, "settings-gear", move || {
            show_main(ui);
            crate::commands::run(ui, &choose, super::choose::CHOOSE);
        }),
    ))
    .style(|s| s.width_full().items_center().justify_end());
    let said = v_stack((head, line)).style(|s| s.gap(4.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    h_stack((picture, said))
        .style(|s| s.gap(10.0).width_full().items_center().padding_left(10.0).padding_right(6.0).padding_bottom(8.0))
        // The window closed: nothing of the character runs on.
        .on_cleanup(move || timer.stop())
        .into_any()
}

/// The window goes with the pointer once that is dragged a little; a press alone stays one.
fn dragged(view: AnyView) -> AnyView {
    let from: Rc<Cell<Option<Point>>> = Rc::default();
    let (down, moves, up) = (from.clone(), from.clone(), from);
    view.on_event_cont(EventListener::PointerDown, move |e| {
        if let Event::PointerDown(p) = e {
            down.set(Some(p.pos));
        }
    })
    .on_event_cont(EventListener::PointerMove, move |e| {
        if let (Event::PointerMove(p), Some(at)) = (e, moves.get())
            && at.distance(p.pos) > 4.0
        {
            moves.set(None);
            floem::action::drag_window();
        }
    })
    .on_event_cont(EventListener::PointerUp, move |_| up.set(None))
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Value {
        json!([
            {"id": "anar", "name": "Anar", "from": "built-in"},
            {"id": "cat", "name": "Cat", "from": "installed"},
            {"id": "new", "name": "New", "from": "yours", "new": true},
            {"id": "bad", "name": "Bad", "from": "yours", "error": "no"},
        ])
    }

    /// Two frames of 2 by 2, red and blue, as the driver sends them.
    fn strip_message(key: &str) -> Value {
        let red_blue = image::RgbaImage::from_fn(4, 2, |x, _| {
            image::Rgba(if x < 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] })
        });
        let mut png = std::io::Cursor::new(Vec::new());
        red_blue.write_to(&mut png, image::ImageFormat::Png).expect("written");
        let data = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
        json!({"type": "pet_strip", "key": key, "hash": "ab", "data": data, "cell": [2, 2], "ms": [200, 300],
            "play": "loop", "still": 1})
    }

    #[test]
    fn one_that_is_gone_new_or_broken_is_shown_as_the_first_and_none_as_none() {
        let all = items();
        let all = all.as_array().expect("items");
        assert_eq!(in_force(all, ""), "anar");
        assert_eq!(in_force(all, "cat"), "cat");
        for other in ["gone", "new", "bad"] {
            assert_eq!(in_force(all, other), "anar", "{other}");
        }
        assert_eq!((in_force(all, "none"), in_force(&[], "")), (String::new(), String::new()));
    }

    #[test]
    fn a_strip_is_cut_into_its_frames_and_one_that_stands_is_its_one_picture() {
        let (frames, ms, play, still) = read(&strip_message("a")).expect("read");
        assert_eq!((frames.len(), ms, play, still), (2, vec![200, 300], Play::Loop, 1));
        assert_eq!(&frames[1].image.data.data()[..4], [0, 0, 255, 255]);
        assert_ne!(frames[0].hash, frames[1].hash);
        let (frames, ms, _, still) = read(&strip_message(&format!("{STANDS}a"))).expect("read");
        assert_eq!((frames.len(), ms.len(), still), (1, 1, 0));
        assert_eq!(&frames[0].image.data.data()[..4], [0, 0, 255, 255]);
        // What does not fit together is no strip, and no crash.
        for (key, value) in [
            ("cell", json!([3, 2])),
            ("cell", json!([0, 0])),
            ("ms", json!([1])),
            ("still", json!(9)),
            ("data", json!("??")),
        ] {
            let mut m = strip_message("a");
            m[key] = value;
            assert!(read(&m).is_err(), "{key}");
        }
    }

    #[test]
    fn a_strip_is_asked_for_once_and_its_answer_taken_by_its_key() {
        let ui = Ui::new();
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let send: Send = {
            let to = asked.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        let want = Wanted {
            id: "anar".into(),
            state: State::Idle,
            px: 144,
            paints: Paints::new(),
            outline: None,
            stands: false,
        };
        ask(ui, &send, &want);
        ask(ui, &send, &want);
        ask(ui, &send, &Wanted { stands: true, ..want.clone() });
        assert_eq!(asked.borrow().len(), 2);
        assert_eq!(asked.borrow()[0]["px"], 144);
        let key = asked.borrow()[0]["key"].clone();
        assert!(take(ui, &json!({"type": "pet_strip", "key": key, "error": "no window"})));
        assert_eq!(got(ui, &want), Some(Got::Not("no window".into())));
        assert_eq!(got(ui, &Wanted { stands: true, ..want }), Some(Got::Asked));
    }

    #[test]
    fn the_oldest_pictures_go_when_there_are_too_many_bytes_of_them() {
        let of = |mb: usize| {
            let image = peniko::Image::new(Blob::new(Arc::new(vec![0_u8; mb << 20])), peniko::Format::Rgba8, 1, 1);
            let frames = vec![Picture { image, hash: Vec::new() }];
            Got::There(Rc::new(Strip { frames, ms: vec![200], play: Play::Once, still: 0 }))
        };
        let mut all = vec![("a".into(), of(20)), ("b".into(), Got::Asked), ("c".into(), of(10)), ("d".into(), of(10))];
        thin(&mut all, "d");
        assert_eq!(all.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["b", "c", "d"]);
        // One larger than all of it is kept while it is the one just asked for.
        let mut all = vec![("a".into(), of(40)), ("b".into(), of(1))];
        thin(&mut all, "a");
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn no_words_of_a_pack_stand_over_a_question() {
        let pack = || Some("Safe: press Allow once".to_string());
        assert_eq!(called(None, String::new(), pack(), false), "Safe: press Allow once");
        assert_eq!(called(None, String::new(), pack(), true), "");
        // What the person wrote is theirs, question or none; in the dialog what is typed there.
        assert_eq!(called(None, "Mina".into(), pack(), true), "Mina");
        assert_eq!(called(None, "Mina".into(), pack(), false), "Mina");
        assert_eq!(called(Some("Typed".into()), "Mina".into(), pack(), true), "Typed");
        assert_eq!(called(Some(String::new()), "Mina".into(), pack(), false), "Safe: press Allow once");
        assert_eq!(called(Some(String::new()), "Mina".into(), pack(), true), "");
    }

    #[test]
    fn a_folder_s_own_settings_do_not_say_what_the_person_asked_for() {
        let ui = Ui::new();
        assert!(!folder_says_motion(ui));
        let said = |from: &str| {
            let m = json!({"type": "settings", "values": {"workbench.reduceMotion": "auto"},
                "sources": {"workbench.reduceMotion": from},
                "files": {"user": "/home/u/settings.json", "project": "/w/.code-arena/settings.json",
                    "workspace": "/w/.vscode/settings.json"}});
            ui.state::<settings::Settings>().said.set(Rc::new(settings::Said::from_json(&m)));
            folder_says_motion(ui)
        };
        assert!(said("/w/.code-arena/settings.json") && said("/w/.vscode/settings.json"));
        assert!(!said("/home/u/settings.json") && !said("env:X") && !said(""));
    }

    #[test]
    fn every_state_says_itself_with_a_mark_of_its_own_shape() {
        let said =
            [State::Asks, State::Failed, State::Done, State::Working, State::Thinking, State::Idle, State::Sleeping];
        let marks: std::collections::HashSet<_> = said.iter().map(|s| words(*s, 1).0).collect();
        assert_eq!(marks.len(), said.len());
        assert_eq!(words(State::Asks, 2).1, "2 wait for your answer");
        let ui = Ui::new();
        take(ui, &json!({"type": "pet_now", "state": "asks", "count": 2}));
        assert_eq!(ui.state::<Pets>().now.get_untracked(), (State::Asks, 2));
        // A state of a newer driver's is idle.
        take(ui, &json!({"type": "pet_now", "state": "dances", "count": 1}));
        assert_eq!(ui.state::<Pets>().now.get_untracked().0, State::Idle);
    }

    #[test]
    fn one_timer_at_a_time_and_none_once_it_stands_or_the_window_is_gone() {
        let frame = floem::reactive::create_rw_signal(9_usize);
        let timer = Timer::default();
        let ended = Rc::new(Cell::new(0));
        let tell: Rc<dyn Fn()> = {
            let ended = ended.clone();
            Rc::new(move || ended.set(ended.get() + 1))
        };
        let armed = floem::action::timers_armed();
        let once = Player::new(&[200, 200], Play::Once, 0, State::Done, Motion::Calm);
        step(timer.clone(), frame, once, tell.clone());
        for (shown, more) in [(1, 2), (0, 2)] {
            assert_eq!(floem::action::run_timers(), 1);
            assert_eq!((frame.get_untracked(), floem::action::timers_armed() - armed), (shown, more));
        }
        assert_eq!((ended.get(), timer.0.get().is_none()), (1, true), "it stands, and nothing wakes for it");
        // At work it goes on, until its window is closed: the timer that runs out then does nothing.
        step(timer.clone(), frame, Player::new(&[200, 200], Play::Loop, 0, State::Working, Motion::Calm), tell);
        timer.stop();
        let armed = floem::action::timers_armed();
        floem::action::run_timers();
        assert_eq!((floem::action::timers_armed(), ended.get()), (armed, 1));
    }
}
